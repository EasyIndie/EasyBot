//! 持久化存储抽象层
#![allow(missing_docs)]
//!
//! 定义存储 trait 和共享模型，支持 SQLite 和未来 PostgreSQL 后端。
//! SessionManager 使用 SessionStore 做持久化写入；
//! MessageStore 用于消息历史存储。

pub mod migration;
pub mod postgres;
pub mod retention;
pub mod sqlite;

use crate::types::message::{InboundMessage, SendResult};
use crate::types::session::{Session, SessionFilter};
use async_trait::async_trait;
use serde::{Deserialize, Serialize};

// ── StoreError ──

/// 存储层统一错误
#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error("Database error: {0}")]
    Database(String),

    #[error("Not found: {0}")]
    NotFound(String),

    #[error("Serialization error: {0}")]
    Serialization(String),
}

impl From<sqlx::Error> for StoreError {
    fn from(e: sqlx::Error) -> Self {
        StoreError::Database(e.to_string())
    }
}

impl From<serde_json::Error> for StoreError {
    fn from(e: serde_json::Error) -> Self {
        StoreError::Serialization(e.to_string())
    }
}

// ── SessionStore Trait ──

/// 会话存储接口
#[async_trait]
pub trait SessionStore: Send + Sync {
    /// 创建或更新会话
    async fn upsert_session(&self, session: &Session) -> Result<(), StoreError>;

    /// 获取单个会话
    async fn get_session(&self, key: &str) -> Result<Option<Session>, StoreError>;

    /// 删除会话
    async fn delete_session(&self, key: &str) -> Result<bool, StoreError>;

    /// 列出会话（支持过滤）
    async fn list_sessions(&self, filter: &SessionFilter) -> Result<Vec<Session>, StoreError>;

    /// 统计会话数量
    async fn count_sessions(&self) -> Result<i64, StoreError>;

    /// 加载所有会话（启动时使用）
    async fn load_all_sessions(&self) -> Result<Vec<Session>, StoreError>;

    /// 删除 updated_at 早于 before 的过期会话
    /// 返回删除的行数。默认实现返回 0（不执行清理）。
    async fn delete_expired_sessions(&self, _before: i64) -> Result<u64, StoreError> {
        Ok(0)
    }
}

// ── MessageStore Trait ──

/// 消息存储接口
#[async_trait]
pub trait MessageStore: Send + Sync {
    /// Verify that the backing message database is reachable.
    async fn storage_ready(&self) -> bool {
        self.list_messages(&MessageFilter {
            limit: Some(1),
            ..MessageFilter::default()
        })
        .await
        .is_ok()
    }

    /// Persist an outbound delivery intent before contacting the external platform.
    async fn prepare_outbound_delivery(
        &self,
        _delivery: &OutboundDelivery,
    ) -> Result<(), StoreError> {
        Err(StoreError::Database(
            "outbound delivery journal is not supported by this store".into(),
        ))
    }

    /// Atomically store the final platform result and its message-history row.
    async fn finalize_outbound_delivery(
        &self,
        _delivery_id: &str,
        _state: OutboundDeliveryState,
        _result: &serde_json::Value,
        _message: Option<&StoredMessage>,
    ) -> Result<(), StoreError> {
        Err(StoreError::Database(
            "outbound delivery journal is not supported by this store".into(),
        ))
    }

    async fn unpublished_outbound_events(
        &self,
        _limit: usize,
    ) -> Result<Vec<OutboundEvent>, StoreError> {
        Ok(Vec::new())
    }

    async fn mark_outbound_event_published(&self, _delivery_id: &str) -> Result<(), StoreError> {
        Ok(())
    }

    async fn list_outbound_deliveries(
        &self,
        _actor_id: &str,
        _limit: usize,
    ) -> Result<Vec<OutboundDeliveryRecord>, StoreError> {
        Ok(Vec::new())
    }

    async fn reconcile_outbound_delivery(
        &self,
        _delivery_id: &str,
        _actor_id: &str,
        _state: OutboundDeliveryState,
        _evidence: &str,
        _reconciled_by: &str,
    ) -> Result<bool, StoreError> {
        Ok(false)
    }

    async fn list_outbound_deliveries_by_session(
        &self,
        _platform: &str,
        _chat_id: &str,
        _limit: usize,
        _offset: usize,
    ) -> Result<Vec<OutboundDeliveryRecord>, StoreError> {
        Ok(Vec::new())
    }

    async fn delete_outbound_deliveries_by_session(
        &self,
        _bot_id: &str,
        _chat_id: &str,
    ) -> Result<u64, StoreError> {
        Ok(0)
    }

    /// 删除某个 bot 实例的全部出站投递记录（删除 bot 时调用）。
    async fn delete_outbound_deliveries_by_bot(&self, _bot_id: &str) -> Result<u64, StoreError> {
        Ok(0)
    }

    async fn delete_expired_outbound_deliveries(&self, _before: i64) -> Result<u64, StoreError> {
        Ok(0)
    }

    async fn outbound_delivery_stats(
        &self,
        _stale_before: i64,
    ) -> Result<OutboundDeliveryStats, StoreError> {
        Ok(OutboundDeliveryStats::default())
    }

    /// 存储一条消息
    async fn store_message(&self, msg: &StoredMessage) -> Result<(), StoreError>;

    /// 批量存储消息
    async fn store_messages(&self, msgs: &[StoredMessage]) -> Result<(), StoreError>;

    /// 列出消息（支持过滤/分页）
    async fn list_messages(&self, filter: &MessageFilter)
    -> Result<Vec<StoredMessage>, StoreError>;

    /// 每个 bot 最近一条消息的时间戳（毫秒）。
    ///
    /// 管理后台用它展示「最近消息 3 分钟前」——空闲（长时间无消息）是 bot 的常态，
    /// 需要有别于健康状态的独立展示。默认实现遍历最近消息（无 SQL 的游戏规则，
    /// 只为非 SQL 存储兜底）。
    async fn last_message_at_by_bot(
        &self,
    ) -> Result<std::collections::HashMap<String, i64>, StoreError> {
        let mut out = std::collections::HashMap::new();
        let recent = self
            .list_messages(&MessageFilter {
                limit: Some(1000),
                ..MessageFilter::default()
            })
            .await?;
        for msg in recent {
            // bot_id 是 String（历史行已回填为 platform），空串表示无归属
            let ts = msg.created_at;
            if !msg.bot_id.is_empty() {
                out.entry(msg.bot_id.clone())
                    .and_modify(|cur: &mut i64| *cur = (*cur).max(ts))
                    .or_insert(ts);
            }
        }
        Ok(out)
    }

    /// 删除单条消息
    async fn delete_message(&self, id: &str) -> Result<bool, StoreError>;

    /// Delete all message bodies and raw payloads belonging to one session.
    async fn delete_messages_by_session(&self, session_key: &str) -> Result<u64, StoreError>;

    /// 删除某个 bot 实例的全部消息（删除 bot 时调用）。
    ///
    /// 默认实现返回 0：非 SQL 存储没有 bot 维度索引，由调用方逐会话删除兜底。
    async fn delete_messages_by_bot(&self, _bot_id: &str) -> Result<u64, StoreError> {
        Ok(0)
    }

    /// 清理「会话已不存在」的孤儿消息（一致性兜底）。
    ///
    /// 会话被删（手动删除 / TTL 过期 / bot 删除）后，它的消息必须一起消失；
    /// 历史版本留下的孤儿行由这里回收。`grace_before` 之前创建的行才删 ——
    /// 正在写入的消息可能先于 `sessions` 行出现，不能立刻删掉。
    async fn delete_orphan_messages(&self, _grace_before: i64) -> Result<u64, StoreError> {
        Ok(0)
    }

    /// 删除 created_at 早于 before 的过期消息
    /// 返回删除的行数。默认实现返回 0（不执行清理）。
    async fn delete_expired_messages(&self, _before: i64) -> Result<u64, StoreError> {
        Ok(0)
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum OutboundDeliveryState {
    Succeeded,
    Failed,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OutboundDelivery {
    pub id: String,
    pub actor_id: String,
    pub idempotency_key: Option<String>,
    /// transport 类型
    pub platform: String,
    /// 路由身份（bot 实例 id）
    pub bot_id: String,
    pub chat_id: String,
    pub request_json: serde_json::Value,
    pub created_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OutboundEvent {
    pub delivery_id: String,
    pub platform: String,
    pub bot_id: String,
    pub chat_id: String,
    pub state: OutboundDeliveryState,
    pub result_json: serde_json::Value,
    pub completed_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OutboundDeliveryRecord {
    pub id: String,
    pub actor_id: String,
    pub idempotency_key: Option<String>,
    pub platform: String,
    pub bot_id: String,
    pub chat_id: String,
    pub request_json: serde_json::Value,
    pub state: String,
    pub result_json: Option<serde_json::Value>,
    pub created_at: i64,
    pub completed_at: Option<i64>,
    pub reconciliation_evidence: Option<String>,
    pub reconciled_by: Option<String>,
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct OutboundDeliveryStats {
    pub pending: u64,
    pub stale_pending: u64,
    pub unpublished_events: u64,
}

// ── StoredMessage ──

/// 消息方向
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub enum MessageRole {
    /// 用户发送的（入站）
    User,
    /// 机器人回复的（出站）
    Assistant,
}

/// 已存储的消息
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StoredMessage {
    /// 消息 ID（平台 ID 或合成 ID）
    pub id: String,
    /// 关联的会话键
    pub session_key: String,
    /// 平台标识（transport 类型）
    pub platform: String,
    /// bot 实例 id（路由身份；旧数据回填为 platform）
    pub bot_id: String,
    /// 聊天 ID
    pub chat_id: String,
    /// 消息方向
    pub role: MessageRole,
    /// 文本内容（提取用于查询）
    pub text: Option<String>,
    /// 完整原始消息 JSON
    pub raw_data: serde_json::Value,
    /// 原始消息时间戳（毫秒）
    pub timestamp: i64,
    /// 存储时间戳（毫秒）
    pub created_at: i64,
}

impl StoredMessage {
    /// 从入站消息构建
    pub fn from_inbound(msg: &InboundMessage) -> Self {
        // 会话 key / 消息 id 均按**路由身份**（bot_id）构造，避免同平台多 bot 撞车
        let routing_id = msg.routing_id();
        let session_key = Session::build_key(routing_id, &msg.chat_id, msg.thread_id.as_deref());
        let raw = serde_json::to_value(msg).unwrap_or_default();
        Self {
            id: format!("inbound:{}:{}", routing_id, msg.id),
            session_key,
            platform: msg.platform.to_string(),
            bot_id: routing_id.to_string(),
            chat_id: msg.chat_id.clone(),
            role: MessageRole::User,
            text: msg.text.clone(),
            raw_data: raw,
            timestamp: msg.timestamp,
            created_at: chrono::Utc::now().timestamp_millis(),
        }
    }

    /// 从出站发送结果构建
    ///
    /// `bot_id` 是路由身份（target 首段），`platform` 是 transport 类型；
    /// 二者在单 bot 部署下相同，多 bot 时必须分别记录。
    pub fn from_outbound(
        bot_id: &str,
        platform: &str,
        chat_id: &str,
        thread_id: Option<&str>,
        text: &str,
        result: &SendResult,
    ) -> Self {
        let session_key = Session::build_key(bot_id, chat_id, thread_id);
        let raw = serde_json::json!({
            "text": text,
            "result": result,
            "platform": platform,
            "botId": bot_id,
            "chat_id": chat_id,
        });
        Self {
            // Platform message IDs are not guaranteed to be globally unique
            // (and mocks/legacy platforms may reuse them across chats). Keep
            // them in raw_data.result, but always allocate an independent
            // local record ID so one outbound send can never overwrite another.
            id: format!("outbound:{}", uuid::Uuid::now_v7()),
            session_key,
            platform: platform.to_string(),
            bot_id: bot_id.to_string(),
            chat_id: chat_id.to_string(),
            role: MessageRole::Assistant,
            text: Some(text.to_string()),
            raw_data: raw,
            timestamp: result
                .timestamp
                .unwrap_or_else(|| chrono::Utc::now().timestamp_millis()),
            created_at: chrono::Utc::now().timestamp_millis(),
        }
    }
}

// ── MessageFilter ──

/// 消息查询过滤器
#[derive(Debug, Default)]
pub struct MessageFilter {
    /// 按会话键过滤
    pub session_key: Option<String>,
    /// 按平台过滤（transport 类型）
    pub platform: Option<String>,
    /// 按 bot 实例过滤（路由身份）
    pub bot_id: Option<String>,
    /// 按聊天 ID 过滤
    pub chat_id: Option<String>,
    /// 分页大小
    pub limit: Option<usize>,
    /// 分页偏移（基于 ID 的 offset，配合 before 使用游标分页）
    pub offset: Option<usize>,
    /// 返回此时间戳之前的消息（游标分页）
    pub before: Option<i64>,
}
