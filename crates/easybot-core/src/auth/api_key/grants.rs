//! 目标授权（subject × platform:chat_id × action）。

use super::*;

impl ApiKeyManager {
    /// 创建目标授权：`subject × bot_id × chat_id × actions`。
    ///
    /// `bot_id` 是**路由身份**（`bot.yaml` 的 id），`platform` 是其 transport 类型。
    /// RFC-0002 D3：`bot_id` 不允许 `'*'`（禁止 wildcard 权限蔓延）；
    /// `chat_id` 仍允许 `'*'`（同一 bot 内的会话范围）。
    pub async fn create_target_grant(
        &self,
        subject_id: &str,
        bot_id: &str,
        platform: &str,
        chat_id: &str,
        actions: Vec<String>,
        created_by: &str,
    ) -> Result<TargetGrant, String> {
        let pool = self
            .pool
            .as_ref()
            .ok_or_else(|| "target authorization requires durable storage".to_string())?;
        let bot_id = bot_id.trim().to_ascii_lowercase();
        let platform = platform.trim().to_ascii_lowercase();
        let chat_id = chat_id.trim();
        if subject_id.trim().is_empty() || bot_id.is_empty() || chat_id.is_empty() {
            return Err("subject_id, bot_id and chat_id are required".into());
        }
        if bot_id == "*" {
            return Err(
                "wildcard bot grants are forbidden; enumerate bot ids instead (RFC-0002 D3)".into(),
            );
        }
        if bot_id.len() > 64 || platform.len() > 64 || chat_id.len() > 255 {
            return Err("bot_id/platform/chat_id exceeds policy limits".into());
        }
        if actions.is_empty() || actions.len() > target_actions::ALL.len() {
            return Err("at least one target action is required".into());
        }
        let unique: std::collections::HashSet<_> = actions.iter().collect();
        if unique.len() != actions.len()
            || actions
                .iter()
                .any(|action| !target_actions::ALL.contains(&action.as_str()))
        {
            return Err("target actions are invalid or duplicated".into());
        }
        let subject_exists =
            sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM api_keys WHERE subject_id = ?1")
                .bind(subject_id)
                .fetch_one(pool)
                .await
                .map_err(|error| error.to_string())?;
        if subject_exists == 0 {
            return Err("subject does not exist".into());
        }
        let grant = TargetGrant {
            id: Uuid::now_v7().to_string(),
            subject_id: subject_id.to_string(),
            bot_id,
            platform,
            chat_id: chat_id.to_string(),
            actions,
            created_at: chrono::Utc::now().timestamp_millis(),
            created_by: created_by.to_string(),
        };
        let actions_json = serde_json::to_string(&grant.actions).map_err(|e| e.to_string())?;
        sqlx::query(
            "INSERT INTO target_grants(id,subject_id,bot_id,platform,chat_id,actions,created_at,created_by) \
             VALUES (?1,?2,?3,?4,?5,?6,?7,?8)",
        )
        .bind(&grant.id)
        .bind(&grant.subject_id)
        .bind(&grant.bot_id)
        .bind(&grant.platform)
        .bind(&grant.chat_id)
        .bind(actions_json)
        .bind(grant.created_at)
        .bind(&grant.created_by)
        .execute(pool)
        .await
        .map_err(|error| error.to_string())?;
        Ok(grant)
    }

    pub async fn list_target_grants(&self, subject_id: &str) -> Result<Vec<TargetGrant>, String> {
        let pool = self
            .pool
            .as_ref()
            .ok_or_else(|| "target authorization requires durable storage".to_string())?;
        use sqlx::Row as _;
        let rows = sqlx::query(
            "SELECT id,subject_id,bot_id,platform,chat_id,actions,created_at,created_by \
             FROM target_grants WHERE subject_id = ?1 ORDER BY bot_id,chat_id,id",
        )
        .bind(subject_id)
        .fetch_all(pool)
        .await
        .map_err(|error| error.to_string())?;
        rows.into_iter()
            .map(|row| {
                let actions_json: String = row.try_get("actions").map_err(|e| e.to_string())?;
                Ok(TargetGrant {
                    id: row.try_get("id").map_err(|e| e.to_string())?,
                    subject_id: row.try_get("subject_id").map_err(|e| e.to_string())?,
                    bot_id: row.try_get("bot_id").map_err(|e| e.to_string())?,
                    platform: row.try_get("platform").map_err(|e| e.to_string())?,
                    chat_id: row.try_get("chat_id").map_err(|e| e.to_string())?,
                    actions: serde_json::from_str(&actions_json).map_err(|e| e.to_string())?,
                    created_at: row.try_get("created_at").map_err(|e| e.to_string())?,
                    created_by: row.try_get("created_by").map_err(|e| e.to_string())?,
                })
            })
            .collect()
    }

    pub async fn delete_target_grant(
        &self,
        subject_id: &str,
        grant_id: &str,
    ) -> Result<bool, String> {
        let pool = self
            .pool
            .as_ref()
            .ok_or_else(|| "target authorization requires durable storage".to_string())?;
        sqlx::query("DELETE FROM target_grants WHERE id = ?1 AND subject_id = ?2")
            .bind(grant_id)
            .bind(subject_id)
            .execute(pool)
            .await
            .map(|result| result.rows_affected() == 1)
            .map_err(|error| error.to_string())
    }

    /// 删除某个 subject 的全部 Target 授权。
    ///
    /// **只在该 subject 已经没有任何凭据时调用**（见 `delete_key`）：轮换出来的新
    /// Key 与旧 Key 共享同一个 `subject_id`，此时删旧 Key 不能连带删授权，
    /// 否则用户会看到「轮换后授权丢失」。
    pub async fn delete_target_grants_for_subject(&self, subject_id: &str) -> Result<u64, String> {
        let Some(pool) = self.pool.as_ref() else {
            return Ok(0);
        };
        sqlx::query("DELETE FROM target_grants WHERE subject_id = ?1")
            .bind(subject_id)
            .execute(pool)
            .await
            .map(|result| result.rows_affected())
            .map_err(|error| error.to_string())
    }

    /// 删除指向某个 bot 实例的全部 Target 授权（删除 bot 时调用）。
    ///
    /// 留着这些行有两个问题：授权表里会指向一个不存在的实例（排障时误导），
    /// 且同名 bot 之后被重建时会**继承**旧权限。
    pub async fn delete_target_grants_for_bot(&self, bot_id: &str) -> Result<u64, String> {
        let Some(pool) = self.pool.as_ref() else {
            return Ok(0);
        };
        sqlx::query("DELETE FROM target_grants WHERE bot_id = ?1")
            .bind(bot_id.trim().to_ascii_lowercase())
            .execute(pool)
            .await
            .map(|result| result.rows_affected())
            .map_err(|error| error.to_string())
    }

    /// 目标授权判定：`bot_id` 精确匹配（D3 禁止 wildcard bot），`chat_id` 支持 `'*'`。
    pub async fn target_authorized(
        &self,
        subject_id: &str,
        bot_id: &str,
        chat_id: &str,
        action: &str,
    ) -> Result<bool, String> {
        if !target_actions::ALL.contains(&action) {
            return Err("unknown target action".into());
        }
        let pool = self
            .pool
            .as_ref()
            .ok_or_else(|| "target authorization requires durable storage".to_string())?;
        let rows: Vec<String> = sqlx::query_scalar(
            "SELECT actions FROM target_grants WHERE subject_id = ?1 \
             AND bot_id = ?2 AND (chat_id = ?3 OR chat_id = '*')",
        )
        .bind(subject_id)
        .bind(bot_id.trim().to_ascii_lowercase())
        .bind(chat_id.trim())
        .fetch_all(pool)
        .await
        .map_err(|error| error.to_string())?;
        Ok(rows.into_iter().any(|json| {
            serde_json::from_str::<Vec<String>>(&json)
                .is_ok_and(|actions| actions.iter().any(|candidate| candidate == action))
        }))
    }
    /// 把历史 wildcard 目标授权（`platform='*'` / `bot_id='*'`）展开为**每个现有 bot 一行**。
    ///
    /// RFC-0002 D3：`bot_id = '*'` 已禁止；升级时若库里存在通配行，则一次性展开并删除，
    /// 避免「新 bot 上线后旧 key 自动获得权限」的权限蔓延。返回被展开的行数。
    ///
    /// `bots` 为 `(bot_id, platform_type)` 列表（来自 `bots.yaml`）。
    pub async fn expand_wildcard_target_grants(
        &self,
        bots: &[(String, String)],
    ) -> Result<u64, String> {
        let pool = self
            .pool
            .as_ref()
            .ok_or_else(|| "target authorization requires durable storage".to_string())?;
        if bots.is_empty() {
            return Ok(0);
        }

        use sqlx::Row as _;
        let rows = sqlx::query(
            "SELECT id,subject_id,platform,chat_id,actions,created_at,created_by \
             FROM target_grants WHERE platform = '*' OR bot_id = '*'",
        )
        .fetch_all(pool)
        .await
        .map_err(|error| error.to_string())?;
        if rows.is_empty() {
            return Ok(0);
        }

        let mut expanded = 0u64;
        for row in rows {
            let id: String = row.try_get("id").map_err(|e| e.to_string())?;
            let subject_id: String = row.try_get("subject_id").map_err(|e| e.to_string())?;
            let chat_id: String = row.try_get("chat_id").map_err(|e| e.to_string())?;
            let actions: String = row.try_get("actions").map_err(|e| e.to_string())?;
            let created_at: i64 = row.try_get("created_at").map_err(|e| e.to_string())?;
            let created_by: String = row.try_get("created_by").map_err(|e| e.to_string())?;

            for (bot_id, platform) in bots {
                sqlx::query(
                    "INSERT OR IGNORE INTO target_grants \
                     (id,subject_id,bot_id,platform,chat_id,actions,created_at,created_by) \
                     VALUES (?1,?2,?3,?4,?5,?6,?7,?8)",
                )
                .bind(Uuid::now_v7().to_string())
                .bind(&subject_id)
                .bind(bot_id)
                .bind(platform)
                .bind(&chat_id)
                .bind(&actions)
                .bind(created_at)
                .bind(&created_by)
                .execute(pool)
                .await
                .map_err(|error| error.to_string())?;
                expanded += 1;
            }

            sqlx::query("DELETE FROM target_grants WHERE id = ?1")
                .bind(&id)
                .execute(pool)
                .await
                .map_err(|error| error.to_string())?;
        }

        let _ = self
            .record_audit(
                "system:migration",
                "target_grant.wildcard_expanded",
                "target_grants",
                serde_json::json!({ "expanded_rows": expanded, "bots": bots.len() }),
            )
            .await;

        Ok(expanded)
    }
}
