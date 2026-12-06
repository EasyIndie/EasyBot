//! 会话模型
//!
//! 定义会话（Session）的数据结构，用于持久化对话上下文。
//! 会话以 session_key（platform:chatId[:threadId]）作为唯一标识。

use crate::types::message::{ChatType, SenderRole};
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

/// 会话
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct Session {
    /// 会话键，格式 "platform:chatId" 或 "platform:chatId:threadId"
    pub key: String,
    /// 平台标识
    pub platform: String,
    /// 聊天 ID
    pub chat_id: String,
    /// 话题 ID（可选）
    pub thread_id: Option<String>,
    /// 创建时间戳（毫秒）
    pub created_at: i64,
    /// 最后更新时间戳（毫秒）
    pub updated_at: i64,
    /// 会话来源信息
    pub source: SessionSource,
    /// 重置策略
    #[serde(default)]
    pub reset_policy: ResetPolicy,
    /// 自定义元数据
    #[serde(default)]
    pub metadata: serde_json::Value,
    /// 最近一条消息（文本摘要）
    #[serde(default)]
    pub last_message: Option<String>,
    /// 最近一条消息的时间戳（毫秒）
    #[serde(default)]
    pub last_message_at: Option<i64>,
    /// 用户自定义会话显示名（非空时优先于 source.chat_name 展示；空/None 时回退自动推导链）
    #[serde(default)]
    pub custom_name: Option<String>,
}

impl Session {
    /// 路由身份（bot 实例 id）。
    ///
    /// 会话 key 的首段就是 bot id；旧数据可能没有 `source.bot_id`，此时回退
    /// `platform`（RFC-0002 之前 bot id 与平台名相同）。
    ///
    /// **授权/过滤必须用它，不能用 `platform`（transport 类型）**：同平台两个 bot
    /// 在同一个群里会产生两条 `platform` 相同的会话，用 transport 判定会把
    /// 「授权了 bot A」误当成「授权了 bot B」。
    pub fn routing_id(&self) -> &str {
        if let Some(bot_id) = self.source.bot_id.as_deref()
            && !bot_id.is_empty()
        {
            return bot_id;
        }
        self.key
            .split(':')
            .next()
            .filter(|segment| !segment.is_empty())
            .unwrap_or(self.platform.as_str())
    }
}

/// 会话来源
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct SessionSource {
    /// 平台标识（transport 类型，如 `telegram`）
    pub platform: String,
    /// bot 实例 id（路由身份；`None` = 旧数据，回退为 `platform`）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bot_id: Option<String>,
    /// 聊天 ID
    pub chat_id: String,
    /// 聊天名称
    pub chat_name: Option<String>,
    /// 聊天类型
    pub chat_type: ChatType,
    /// 用户 ID
    pub user_id: Option<String>,
    /// 用户名
    pub user_name: Option<String>,
    /// 是否为机器人
    pub is_bot: bool,
    /// 平台特有用户名/句柄
    pub user_username: Option<String>,
    /// 发送者角色
    pub user_role: Option<SenderRole>,
}

impl SessionSource {
    /// 路由身份：`bot_id`，缺省回退 `platform`（单 bot 兼容）。
    pub fn routing_id(&self) -> &str {
        self.bot_id.as_deref().unwrap_or(&self.platform)
    }
}

/// 会话重置策略
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema, Default, PartialEq)]
pub enum ResetPolicy {
    /// 从不重置
    #[default]
    Never,
    /// 1 小时后重置
    After1h,
    /// 24 小时后重置
    After24h,
    /// 50 条消息后重置
    After50Msgs,
    /// 每天重置
    Daily,
    /// 手动重置
    Manual,
}

impl Session {
    /// 计算会话键：`{routing_id}:{chatId}[:{threadId}]`
    ///
    /// 首段是**路由身份**（`bot_id`，单 bot 部署下等于 `platform`），不是 transport 类型；
    /// 参见 RFC-0002 §4.3（第三段已被 `thread_id` 占用，不能再追加 bot 段）。
    ///
    /// SECURITY: Rejects colon characters in platform, chat_id, and thread_id
    /// to prevent delimiter injection that could cause key collisions.
    pub fn build_key(platform: &str, chat_id: &str, thread_id: Option<&str>) -> String {
        // Sanitize: replace colons to prevent key confusion
        let safe_platform = platform.replace(':', "_");
        let safe_chat_id = chat_id.replace(':', "_");
        match thread_id {
            Some(tid) if !tid.is_empty() => {
                let safe_tid = tid.replace(':', "_");
                format!("{}:{}:{}", safe_platform, safe_chat_id, safe_tid)
            }
            _ => format!("{}:{}", safe_platform, safe_chat_id),
        }
    }
}

/// 会话过滤器
#[derive(Debug, Default)]
pub struct SessionFilter {
    /// transport 类型过滤
    pub platform: Option<String>,
    /// bot 实例（路由身份）过滤
    pub bot_id: Option<String>,
    pub active_within_minutes: Option<u64>,
    pub limit: Option<usize>,
    pub offset: Option<usize>,
}
