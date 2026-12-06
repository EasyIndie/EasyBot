//! 管理审计账本（链式哈希）。

use super::*;

/// 审计追加的最大尝试次数：并发写入者（多实例/后台任务）会在读取头与更新之间
/// 插入事件，导致乐观更新 0 行命中；重试用最新头重算哈希，不丢事件。
const AUDIT_APPEND_ATTEMPTS: usize = 4;

impl ApiKeyManager {
    /// Append a tamper-evident audit event. Metadata must already be redacted.
    ///
    /// `previous_hash` 以**数据库**为准（事务内读取 `audit_chain_state`），而不是
    /// 进程内的 `audit_head` 缓存：
    ///
    /// - 数据库可能被「进程之外」改写：备份还原 / 回滚演练 / 运维直接换文件，
    ///   此时缓存头过期 → 乐观 `UPDATE ... WHERE head_hash = <stale>` 命中 0 行；
    /// - 多实例部署（PostgreSQL）也各自持有缓存，必然互相踩。
    ///
    /// 这两种情况都表现为**所有审计写入失败 → 管理员登录 500**
    /// （登录必须先写审计）。以库为真值后陈旧缓存不再致命；并发追加时用
    /// 乐观更新 + 有限重试（拿最新头重算哈希）。
    pub async fn record_audit(
        &self,
        actor_id: &str,
        action: &str,
        resource: &str,
        metadata: serde_json::Value,
    ) -> Result<AuditEvent, String> {
        let _guard = self.audit_lock.lock().await;
        let metadata_json = serde_json::to_string(&metadata).map_err(|e| e.to_string())?;

        if let Some(pool) = &self.pool {
            let mut last_error = String::new();
            for _ in 0..AUDIT_APPEND_ATTEMPTS {
                let timestamp = chrono::Utc::now().timestamp_millis();
                let id = Uuid::new_v4().to_string();
                let mut transaction = pool.begin().await.map_err(|e| e.to_string())?;

                // 事务内读库里的头（缺省 GENESIS）——不信任内存缓存
                let previous_hash = sqlx::query_scalar::<_, String>(
                    "SELECT head_hash FROM audit_chain_state WHERE singleton = 1",
                )
                .fetch_optional(&mut *transaction)
                .await
                .map_err(|e| e.to_string())?
                .unwrap_or_else(|| "GENESIS".to_string());

                let event_hash = audit_hash(
                    &id,
                    timestamp,
                    actor_id,
                    action,
                    resource,
                    &metadata_json,
                    &previous_hash,
                );
                let event = AuditEvent {
                    id,
                    timestamp,
                    actor_id: actor_id.to_string(),
                    action: action.to_string(),
                    resource: resource.to_string(),
                    metadata: metadata.clone(),
                    previous_hash: previous_hash.clone(),
                    event_hash: event_hash.clone(),
                };
                sqlx::query("INSERT INTO audit_events (id, timestamp, actor_id, action, resource, metadata_json, previous_hash, event_hash) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)")
                    .bind(&event.id).bind(event.timestamp).bind(&event.actor_id).bind(&event.action)
                    .bind(&event.resource).bind(&metadata_json).bind(&event.previous_hash).bind(&event.event_hash)
                    .execute(&mut *transaction).await.map_err(|e| e.to_string())?;
                let updated = sqlx::query(
                    "UPDATE audit_chain_state SET head_hash = ?1, event_count = event_count + 1 WHERE singleton = 1 AND head_hash = ?2",
                )
                .bind(&event.event_hash)
                .bind(&event.previous_hash)
                .execute(&mut *transaction)
                .await
                .map_err(|e| e.to_string())?;
                if updated.rows_affected() == 1 {
                    transaction.commit().await.map_err(|e| e.to_string())?;
                    *self.audit_head.write().await = Some(event.event_hash.clone());
                    return Ok(event);
                }
                // 另一个写入者在我们读取与更新之间追加了事件：回滚并用最新头重试
                drop(transaction);
                last_error =
                    format!("audit chain head moved during append (anchor {previous_hash})");
            }
            return Err(last_error);
        }

        // 内存模式（测试 / 嵌入式）
        let timestamp = chrono::Utc::now().timestamp_millis();
        let id = Uuid::new_v4().to_string();
        let previous_hash = self
            .audit_events
            .read()
            .await
            .last()
            .map(|event| event.event_hash.clone())
            .unwrap_or_else(|| "GENESIS".to_string());
        let event_hash = audit_hash(
            &id,
            timestamp,
            actor_id,
            action,
            resource,
            &metadata_json,
            &previous_hash,
        );
        let event = AuditEvent {
            id,
            timestamp,
            actor_id: actor_id.to_string(),
            action: action.to_string(),
            resource: resource.to_string(),
            metadata,
            previous_hash,
            event_hash,
        };
        self.audit_events.write().await.push(event.clone());
        Ok(event)
    }

    pub async fn list_audit_events(&self, limit: usize) -> Vec<AuditEvent> {
        self.query_audit_events(limit).await.unwrap_or_default()
    }

    pub async fn query_audit_events(&self, limit: usize) -> Result<Vec<AuditEvent>, String> {
        if let Some(pool) = &self.pool {
            let rows = sqlx::query(
                "SELECT id, timestamp, actor_id, action, resource, metadata_json, previous_hash, event_hash FROM audit_events ORDER BY timestamp DESC, rowid DESC LIMIT ?1",
            )
            .bind(limit.min(1_000) as i64)
            .fetch_all(pool)
            .await
            .map_err(|error| error.to_string())?;
            return rows
                .into_iter()
                .map(|row| audit_event_from_row(&row))
                .collect();
        }
        Ok(self
            .audit_events
            .read()
            .await
            .iter()
            .rev()
            .take(limit.min(1_000))
            .cloned()
            .collect())
    }

    pub async fn verify_audit_chain(&self) -> bool {
        let _guard = self.audit_lock.lock().await;
        if let Some(pool) = &self.pool {
            let mut rows = sqlx::query(
                "SELECT id, timestamp, actor_id, action, resource, metadata_json, previous_hash, event_hash FROM audit_events ORDER BY timestamp, rowid",
            )
            .fetch(pool);
            let mut previous = "GENESIS".to_string();
            let mut count = 0_i64;
            loop {
                let row = match rows.try_next().await {
                    Ok(Some(row)) => row,
                    Ok(None) => break,
                    Err(error) => {
                        tracing::error!(%error, "failed to stream audit ledger for verification");
                        return false;
                    }
                };
                let event = match audit_event_from_row(&row) {
                    Ok(event) => event,
                    Err(error) => {
                        tracing::error!(%error, "invalid persisted audit event");
                        return false;
                    }
                };
                if !audit_event_follows(&event, &previous) {
                    return false;
                }
                previous = event.event_hash;
                count += 1;
            }
            let anchor = sqlx::query_as::<_, (String, i64)>(
                "SELECT head_hash, event_count FROM audit_chain_state WHERE singleton = 1",
            )
            .fetch_optional(pool)
            .await;
            return matches!(anchor, Ok(Some((head, anchor_count))) if head == previous && anchor_count == count);
        }
        let events = self.audit_events.read().await;
        let mut previous = "GENESIS".to_string();
        for event in events.iter() {
            if !audit_event_follows(event, &previous) {
                return false;
            }
            previous = event.event_hash.clone();
        }
        true
    }
}
