//! 会话管理器实现
//!
//! 提供内存中的会话管理功能，可选支持 SQLite 持久化。
//! DashMap 提供快速读取，持久化写入委托给 SessionStore。

use crate::storage::SessionStore;
use crate::types::session::{ResetPolicy, Session, SessionFilter, SessionSource};
use dashmap::DashMap;
use std::sync::Arc;

/// 默认构造会话使用的重置策略
const DEFAULT_RESET_POLICY: ResetPolicy = ResetPolicy::Never;

/// 会话管理器
///
/// 管理所有活跃会话的生命周期。
/// - 快速读取：DashMap（O(1) 查找）
/// - 写入持久化：可选的 SessionStore
pub struct SessionManager {
    sessions: DashMap<String, Session>,
    store: Option<Arc<dyn SessionStore>>,
    /// 内存会话上限（`None` = 无上限）。
    ///
    /// 多 bot 后会话数 = bot 数 × 活跃聊天数（相乘），无上限会让常驻内存随
    /// 租户规模线性增长（RFC-0002 §6.3 #3）。超限时按 `updated_at` 最旧优先
    /// **仅从内存淘汰**：DB 行不动，重启会重新加载，历史消息不受影响。
    max_sessions: Option<usize>,
}

impl SessionManager {
    /// 创建纯内存会话管理器（无持久化）
    pub fn new() -> Self {
        Self {
            sessions: DashMap::new(),
            store: None,
            max_sessions: None,
        }
    }

    /// 创建带持久化存储的会话管理器
    pub fn with_store(store: Arc<dyn SessionStore>) -> Self {
        Self {
            sessions: DashMap::new(),
            store: Some(store),
            max_sessions: None,
        }
    }

    /// 设置内存会话上限（builder 风格）。`None` / `Some(0)` 表示不限制。
    pub fn with_max_sessions(mut self, max_sessions: Option<usize>) -> Self {
        self.max_sessions = max_sessions.filter(|limit| *limit > 0);
        self
    }

    /// 当前内存中的会话数（诊断/指标用）。
    pub fn len(&self) -> usize {
        self.sessions.len()
    }

    /// 内存中是否没有任何会话。
    pub fn is_empty(&self) -> bool {
        self.sessions.is_empty()
    }

    /// 按 `updated_at` 最旧优先淘汰，直到不超过上限。
    ///
    /// 只在 `len() > limit` 时做一次全表扫描（O(n log n)），正常水位下零开销。
    /// 返回被淘汰的会话数。
    fn enforce_memory_limit(&self) -> usize {
        let Some(limit) = self.max_sessions else {
            return 0;
        };
        let len = self.sessions.len();
        if len <= limit {
            return 0;
        }
        let excess = len - limit;
        let mut ages: Vec<(String, i64)> = self
            .sessions
            .iter()
            .map(|entry| (entry.key().clone(), entry.value().updated_at))
            .collect();
        ages.sort_by_key(|(_, updated_at)| *updated_at);

        let mut evicted = 0;
        for (key, _) in ages.into_iter().take(excess) {
            if self.sessions.remove(&key).is_some() {
                evicted += 1;
            }
        }
        if evicted > 0 {
            tracing::warn!(
                evicted,
                limit,
                "session memory limit reached — evicted oldest sessions from memory \
                 (database rows are preserved; raise storage.maxSessions or shorten TTL)"
            );
        }
        evicted
    }

    /// 从存储层加载所有会话到 DashMap
    ///
    /// 应在启动时调用，将持久化的会话恢复到内存中。
    pub async fn load_from_store(&self) -> Result<usize, crate::storage::StoreError> {
        if let Some(ref store) = self.store {
            let sessions = store.load_all_sessions().await?;
            let count = sessions.len();
            for session in sessions {
                self.sessions.insert(session.key.clone(), session);
            }
            let evicted = self.enforce_memory_limit();
            if evicted > 0 {
                tracing::warn!(
                    evicted,
                    "startup session load exceeded the memory limit — oldest sessions kept in DB only"
                );
            }
            Ok(count)
        } else {
            Ok(0)
        }
    }

    /// 获取或创建会话
    ///
    /// 使用 DashMap::entry() 原子化 get-or-insert，消除 check-then-act 竞态条件。
    /// 如果配置了持久化存储，创建/更新操作会同步写入。
    pub async fn get_or_create(&self, key: &str, source: SessionSource) -> Session {
        use dashmap::mapref::entry::Entry;

        let entry = self.sessions.entry(key.to_string());
        match entry {
            Entry::Occupied(mut occupied) => {
                occupied.get_mut().updated_at = chrono::Utc::now().timestamp_millis();
                let session = occupied.get().clone();
                drop(occupied);
                // 持久化更新
                if let Some(ref store) = self.store
                    && let Err(e) = store.upsert_session(&session).await
                {
                    tracing::error!(error = %e, session_key = %session.key, "持久化会话更新失败");
                }
                session
            }
            Entry::Vacant(vacant) => {
                let now = chrono::Utc::now().timestamp_millis();
                let session = Session {
                    key: key.to_string(),
                    platform: source.platform.clone(),
                    chat_id: source.chat_id.clone(),
                    thread_id: None,
                    created_at: now,
                    updated_at: now,
                    source,
                    reset_policy: DEFAULT_RESET_POLICY,
                    metadata: serde_json::json!({}),
                    last_message: None,
                    last_message_at: None,
                    custom_name: None,
                };
                vacant.insert(session.clone());
                // 新会话可能让内存超过上限 → 淘汰最旧的（DB 行保留）
                self.enforce_memory_limit();
                // 持久化新会话
                if let Some(ref store) = self.store
                    && let Err(e) = store.upsert_session(&session).await
                {
                    tracing::error!(error = %e, session_key = %session.key, "持久化新会话失败");
                }
                session
            }
        }
    }

    /// 获取会话（同步，仅读 DashMap）
    pub fn get(&self, key: &str) -> Option<Session> {
        self.sessions.get(key).map(|e| e.value().clone())
    }

    /// 删除会话
    ///
    /// 从 DashMap 和持久化存储中同时删除。
    pub async fn delete(&self, key: &str) -> bool {
        let removed = self.sessions.remove(key).is_some();
        if removed
            && let Some(ref store) = self.store
            && let Err(e) = store.delete_session(key).await
        {
            tracing::error!(error = %e, session_key = %key, "持久化删除会话失败");
        }
        removed
    }

    /// 列出会话（同步，仅读 DashMap）
    pub fn list(&self, filter: Option<SessionFilter>) -> Vec<Session> {
        let mut results: Vec<Session> = self.sessions.iter().map(|e| e.value().clone()).collect();

        // 按更新时间降序排列（最近活跃的在前）
        results.sort_by_key(|b| std::cmp::Reverse(b.updated_at));

        // 应用过滤条件
        if let Some(f) = filter {
            if let Some(platform) = f.platform {
                results.retain(|s| s.platform == platform);
            }
            if let Some(active_mins) = f.active_within_minutes {
                let cutoff =
                    chrono::Utc::now().timestamp_millis() - (active_mins as i64 * 60 * 1000);
                results.retain(|s| s.updated_at >= cutoff);
            }
            if let Some(limit) = f.limit {
                results.truncate(limit);
            }
            if let Some(offset) = f.offset {
                if offset < results.len() {
                    results.drain(0..offset);
                } else {
                    results.clear();
                }
            }
        }

        results
    }

    /// 获取会话数量（同步）
    pub fn count(&self) -> usize {
        self.sessions.len()
    }

    /// 获取底层 SessionStore 的引用（用于 TTL 清理等后台任务）
    pub fn store_ref(&self) -> Option<Arc<dyn SessionStore>> {
        self.store.clone()
    }

    /// 从 DashMap 中删除 updated_at 早于 before 的过期会话（内存清理）
    ///
    /// 配合 RetentionWorker 的数据库 TTL 清理使用，确保内存中不堆积过期会话。
    /// 返回删除的条目数。
    pub fn prune_expired(&self, before: i64) -> usize {
        let mut count = 0;
        self.sessions.retain(|_key, session| {
            if session.updated_at < before {
                count += 1;
                false
            } else {
                true
            }
        });
        count
    }

    /// 更新会话的最近消息记录
    ///
    /// 在收到入站消息时调用，记录消息摘要和时间戳。
    pub async fn update_last_message(
        &self,
        key: &str,
        text: Option<String>,
        timestamp: i64,
    ) -> Option<Session> {
        if let Some(mut entry) = self.sessions.get_mut(key) {
            let session = entry.value_mut();
            session.last_message = text.map(|t| {
                // 取前 100 个字符作为摘要
                if t.len() > 100 {
                    format!("{}...", &t[..97])
                } else {
                    t
                }
            });
            session.last_message_at = Some(timestamp);
            let cloned = session.clone();
            if let Some(ref store) = self.store
                && let Err(e) = store.upsert_session(&cloned).await
            {
                tracing::error!(error = %e, session_key = %cloned.key, "持久化会话最近消息失败");
            }
            Some(cloned)
        } else {
            None
        }
    }

    /// 更新会话 source 字段（专用于 enrichment）
    ///
    /// 异步调用，不阻塞主处理路径。更新 user_username、user_role、user_name 和 chat_name。
    pub async fn update_source_fields(
        &self,
        key: &str,
        enriched: SessionSource,
    ) -> Option<Session> {
        if let Some(mut entry) = self.sessions.get_mut(key) {
            let session = entry.value_mut();
            session.updated_at = chrono::Utc::now().timestamp_millis();
            // 仅在富化值非空时更新
            if enriched.user_username.is_some() {
                session.source.user_username = enriched.user_username.clone();
            }
            if enriched.user_role.is_some() {
                session.source.user_role = enriched.user_role.clone();
            }
            if enriched.user_name.is_some() {
                session.source.user_name = enriched.user_name.clone();
            }
            if enriched.chat_name.is_some() {
                session.source.chat_name = enriched.chat_name.clone();
            }
            let cloned = session.clone();
            // 仅在确有字段变更时才持久化，避免高频场景下每次富化都写 DB
            if (enriched.user_username.is_some()
                || enriched.user_role.is_some()
                || enriched.user_name.is_some()
                || enriched.chat_name.is_some())
                && let Some(ref store) = self.store
                && let Err(e) = store.upsert_session(&cloned).await
            {
                tracing::error!(error = %e, session_key = %cloned.key, "持久化富化会话失败");
            }
            Some(cloned)
        } else {
            None
        }
    }

    /// SECURITY: Maximum size for session metadata (4KB) to prevent storage bloat.
    const MAX_SESSION_METADATA_SIZE: usize = 4096;

    /// 更新会话
    ///
    /// 更新 DashMap 中的会话，并持久化到存储。
    pub async fn update(&self, key: &str, mutation: SessionMutation) -> Option<Session> {
        if let Some(mut entry) = self.sessions.get_mut(key) {
            let session = entry.value_mut();
            session.updated_at = chrono::Utc::now().timestamp_millis();
            if let Some(policy) = mutation.reset_policy {
                session.reset_policy = policy;
            }
            if let Some(meta) = mutation.metadata {
                // SECURITY: Validate metadata size to prevent storage bloat
                let meta_json = serde_json::to_string(&meta).unwrap_or_default();
                if meta_json.len() > Self::MAX_SESSION_METADATA_SIZE {
                    tracing::warn!(
                        session_key = %key,
                        size = meta_json.len(),
                        "Rejected oversized session metadata (max {} bytes)",
                        Self::MAX_SESSION_METADATA_SIZE
                    );
                    return None;
                }
                session.metadata = meta;
            }
            // 自定义显示名：Some(None)=清空（回退自动推导链），Some(Some(name))=设值
            if let Some(name) = mutation.custom_name {
                session.custom_name = name;
            }
            let cloned = session.clone();
            // 持久化更新
            if let Some(ref store) = self.store
                && let Err(e) = store.upsert_session(&cloned).await
            {
                tracing::error!(error = %e, session_key = %cloned.key, "持久化会话变更失败");
            }
            Some(cloned)
        } else {
            None
        }
    }
}

impl Default for SessionManager {
    fn default() -> Self {
        Self::new()
    }
}

/// 会话变更参数
#[derive(Default)]
pub struct SessionMutation {
    pub reset_policy: Option<ResetPolicy>,
    pub metadata: Option<serde_json::Value>,
    /// 自定义显示名变更。外层 None=不改；Some(None)=清空（回退自动推导链）；Some(Some(name))=设值。
    pub custom_name: Option<Option<String>>,
}

impl SessionMutation {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_custom_name(mut self, name: Option<String>) -> Self {
        self.custom_name = Some(name);
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::message::ChatType;

    fn make_source(platform: &str, chat_id: &str) -> SessionSource {
        SessionSource {
            platform: platform.to_string(),
            bot_id: None,
            chat_id: chat_id.to_string(),
            chat_name: None,
            chat_type: ChatType::Dm,
            user_id: None,
            user_name: None,
            is_bot: false,
            user_username: None,
            user_role: None,
        }
    }

    #[tokio::test]
    async fn test_get_or_create() {
        let mgr = SessionManager::new();
        let key = "telegram:12345";
        let source = make_source("telegram", "12345");

        let session = mgr.get_or_create(key, source).await;
        assert_eq!(session.key, key);
        assert_eq!(session.platform, "telegram");

        // 再次获取应返回同一会话
        let session2 = mgr
            .get_or_create(key, make_source("telegram", "12345"))
            .await;
        assert_eq!(session2.created_at, session.created_at);
    }

    #[tokio::test]
    async fn test_delete() {
        let mgr = SessionManager::new();
        mgr.get_or_create("test:1", make_source("test", "1")).await;
        assert!(mgr.delete("test:1").await);
        assert!(!mgr.delete("nonexistent").await);
    }

    #[tokio::test]
    async fn test_list_filter_by_platform() {
        let mgr = SessionManager::new();
        mgr.get_or_create("telegram:1", make_source("telegram", "1"))
            .await;
        mgr.get_or_create("discord:2", make_source("discord", "2"))
            .await;

        let filter = SessionFilter {
            platform: Some("telegram".to_string()),
            ..Default::default()
        };
        let results = mgr.list(Some(filter));
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].platform, "telegram");
    }

    #[tokio::test]
    async fn test_concurrent_get_or_create() {
        let mgr = Arc::new(SessionManager::new());
        let mut handles = Vec::new();

        for _ in 0..50 {
            let mgr = mgr.clone();
            handles.push(tokio::spawn(async move {
                let s = mgr
                    .get_or_create("concurrent:1", make_source("test", "1"))
                    .await;
                assert_eq!(s.key, "concurrent:1");
            }));
        }

        for h in handles {
            h.await.unwrap();
        }

        assert_eq!(mgr.count(), 1, "single session should exist");
        assert!(
            mgr.get("concurrent:1").is_some(),
            "session should be findable"
        );
    }

    #[tokio::test]
    async fn test_concurrent_read_during_write() {
        // 验证并发读写不 panic（DashMap 保证内部安全）
        let mgr = Arc::new(SessionManager::new());
        mgr.get_or_create("rw:1", make_source("test", "1")).await;

        let mgr_w = mgr.clone();
        let mgr_r = mgr.clone();
        let write_handle = tokio::spawn(async move {
            for i in 0..100 {
                let source = make_source("test", &i.to_string());
                mgr_w.get_or_create(&format!("rw:{}", i), source).await;
            }
        });

        let read_handle = tokio::spawn(async move {
            for _ in 0..100 {
                let _ = mgr_r.list(None);
                let _ = mgr_r.count();
                tokio::task::yield_now().await;
            }
        });

        let (w, r) = tokio::join!(write_handle, read_handle);
        w.unwrap();
        r.unwrap();
        // 验证最终的 state 一致
        assert!(mgr.count() >= 1, "should have at least 1 session");
    }

    #[tokio::test]
    async fn test_update_custom_name() {
        let mgr = SessionManager::new();
        mgr.get_or_create("telegram:12345", make_source("telegram", "12345"))
            .await;

        // 设置自定义名
        let updated = mgr
            .update(
                "telegram:12345",
                SessionMutation::new().with_custom_name(Some("公司客服群".to_string())),
            )
            .await
            .expect("session should exist");
        assert_eq!(updated.custom_name.as_deref(), Some("公司客服群"));
        assert_eq!(
            mgr.get("telegram:12345").unwrap().custom_name.as_deref(),
            Some("公司客服群"),
            "custom_name should be persisted in manager state"
        );

        // 清空自定义名（Some(None)）→ 回退自动推导链
        let updated = mgr
            .update(
                "telegram:12345",
                SessionMutation::new().with_custom_name(None),
            )
            .await
            .expect("session should exist");
        assert_eq!(
            updated.custom_name, None,
            "clearing sets custom_name back to None"
        );

        // 不存在的会话 → None
        let missing = mgr
            .update(
                "telegram:nope",
                SessionMutation::new().with_custom_name(Some("x".into())),
            )
            .await;
        assert!(missing.is_none());
    }
}

#[cfg(test)]
mod memory_limit_tests {
    use super::*;
    use crate::types::message::ChatType;

    fn source(platform: &str, chat_id: &str) -> SessionSource {
        SessionSource {
            platform: platform.to_string(),
            bot_id: Some(platform.to_string()),
            chat_id: chat_id.to_string(),
            chat_name: None,
            chat_type: ChatType::Dm,
            user_id: None,
            user_name: None,
            is_bot: false,
            user_username: None,
            user_role: None,
        }
    }

    /// RFC-0002 §6.3 #3：内存会话上限 —— 超限时最旧优先淘汰，DB 行不受影响。
    #[tokio::test]
    async fn memory_limit_evicts_oldest_sessions_and_keeps_newest() {
        let mgr = SessionManager::new().with_max_sessions(Some(3));

        for i in 0..6 {
            let key = Session::build_key("telegram", &format!("chat-{i}"), None);
            mgr.get_or_create(&key, source("telegram", &format!("chat-{i}")))
                .await;
            // 保证 updated_at 单调递增，淘汰顺序可判定
            tokio::time::sleep(std::time::Duration::from_millis(2)).await;
        }

        assert_eq!(mgr.len(), 3, "memory sessions must be capped at 3");
        // 最新的 3 个仍在
        for i in 3..6 {
            let key = Session::build_key("telegram", &format!("chat-{i}"), None);
            assert!(mgr.get(&key).is_some(), "newest session {i} must survive");
        }
        // 最旧的 3 个已被淘汰
        for i in 0..3 {
            let key = Session::build_key("telegram", &format!("chat-{i}"), None);
            assert!(
                mgr.get(&key).is_none(),
                "oldest session {i} must be evicted"
            );
        }
    }

    /// 上限为 None / Some(0) 时不限制
    #[tokio::test]
    async fn no_limit_keeps_all_sessions() {
        for cap in [None, Some(0)] {
            let mgr = SessionManager::new().with_max_sessions(cap);
            for i in 0..50 {
                let key = format!("telegram:{i}");
                mgr.get_or_create(&key, source("telegram", &i.to_string()))
                    .await;
            }
            assert_eq!(mgr.len(), 50, "cap={cap:?} must not evict");
        }
    }

    /// 被淘汰的会话在 DB 中仍可读（内存淘汰不删数据）
    #[tokio::test]
    async fn eviction_keeps_database_rows() {
        use crate::storage::sqlite::{SqliteSessionStore, run_migrations};
        use sqlx::sqlite::SqlitePool;

        let pool = SqlitePool::connect(":memory:").await.unwrap();
        run_migrations(&pool).await.unwrap();
        let store: Arc<dyn SessionStore> = Arc::new(SqliteSessionStore::new(pool));
        let mgr = SessionManager::with_store(store.clone()).with_max_sessions(Some(2));

        for i in 0..4 {
            let key = format!("telegram:{i}");
            mgr.get_or_create(&key, source("telegram", &i.to_string()))
                .await;
            tokio::time::sleep(std::time::Duration::from_millis(2)).await;
        }

        assert_eq!(mgr.len(), 2, "memory capped");
        assert_eq!(
            store.count_sessions().await.unwrap(),
            4,
            "database rows must be preserved after memory eviction"
        );
    }
}
