#![allow(missing_docs)]

//! QQ 频道机器人适配器
//!
//! 使用 QQ 频道机器人 API（WebSocket Gateway + HTTP API）实现消息收发。
//! 架构类似 Discord 适配器：
//! - Gateway WebSocket 用于接收消息（AT_MESSAGE_CREATE 等事件）
//! - HTTP REST API 用于发送消息
//!
//! # API 参考文档
//!
//! - 官方文档: <https://bot.q.qq.com/wiki/develop/api-v2/>
//! - 富媒体消息（上传文件 + 发送）: <https://bot.q.qq.com/wiki/develop/api-v2/server-inter/message/send-receive/rich-media.html>
//! - 消息类型: <https://bot.q.qq.com/wiki/develop/api-v2/server-inter/message/type-guide.html>
//! - 事件列表: <https://bot.q.qq.com/wiki/develop/api-v2/server-inter/message/send-receive/event.html>
//! - QQ 开放平台: <https://q.qq.com/>
//!
//! # 文件上传注意事项
//!
//! QQ Bot API v2 的文件上传端点（`/v2/groups/{id}/files` 和 `/v2/users/{id}/files`）
//! 使用 **JSON body** 方式上传，参数为 `file_data`（base64 编码），而非 multipart/form-data。
//!
//! 上传后可选择:
//! - `srv_send_msg=true` — 上传后自动发送（占用主动消息频次），返回消息 ID
//! - `srv_send_msg=false` — 仅上传获取 `file_info`，再用 `msg_type: 7` 手动发送
//!
//! `msg_type: 7` 的 body 不能带空 `content` 字段（已知 Bug 会渲染多余空行）。

mod auth;
mod gateway;
mod types;

use parking_lot::Mutex;
use std::collections::{HashMap, VecDeque};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use easybot_core::bus::EventBus;
use easybot_core::types::adapter::*;
use easybot_core::types::error::GatewayError;
use easybot_core::types::event::event_types;
use easybot_core::types::message::*;
use tokio::sync::broadcast;
use types::*;

/// QQ API 基础 URL（正式环境，官方统一地址 api.bot.qq.com）
const QQ_API: &str = "https://api.bot.qq.com";
/// QQ 鉴权 API 基础 URL（正式环境）
const QQ_AUTH_API: &str = "https://bots.qq.com";
/// chat_id → ChatType 路由缓存上限（对齐 CLAUDE.md：适配器缓存必须有大小上限）
const CHAT_TYPE_CACHE_LIMIT: usize = 10_000;
/// (group_openid, member_openid) → 群成员详情缓存上限
const MEMBER_CACHE_LIMIT: usize = 10_000;
/// 群成员详情正缓存 TTL（10 分钟）
const MEMBER_CACHE_TTL_SECS: u64 = 600;
/// 群成员详情负缓存 TTL（30 秒，失败风暴防护）
const MEMBER_CACHE_NEGATIVE_TTL_SECS: u64 = 30;

use auth::QqTokenStore;

/// QQ 频道机器人适配器
pub struct QqAdapter {
    platform_name: String,
    /// 宿主注入的实例身份（RFC-0002）：路由身份 id + 实例级数据目录。
    /// `None` 表示单实例/旧路径，事件里不带 `bot_id`（回退为 platform）。
    instance: Option<AdapterInstance>,
    display_name: String,
    config: Option<AdapterConfig>,
    state: AdapterState,
    bot_info: Option<BotInfo>,
    capabilities: Vec<Capability>,
    messages_in: Arc<AtomicU64>,
    messages_out: AtomicU64,
    errors: AtomicU64,
    event_bus: Option<Arc<EventBus>>,
    cancel_tx: Option<broadcast::Sender<()>>,
    heartbeat: Heartbeat,
    http_client: std::sync::OnceLock<reqwest::Client>,
    bot_user_id: Option<String>,
    token_store: Option<QqTokenStore>,
    /// Tracks chat_id → ChatType mapping, populated from inbound messages.
    /// Used to route outbound messages directly to the correct endpoint.
    /// Bounded LRU cache: 超限时逐出最久未活跃条目（而非全量清空）。
    chat_types: Arc<Mutex<ChatTypeCache>>,
    /// (group_openid, member_openid) → 群成员详情缓存（昵称/角色）。
    /// TTL 淘汰 + 容量上限：把成员详情 API 调用从"每条群消息一次"摊薄到 TTL 窗口。
    member_cache: Arc<Mutex<MemberDetailCache>>,
}

/// chat_id → ChatType 路由缓存，带 LRU 逐出上限。
///
/// 由入站消息填充，用于出站消息直接路由到正确端点。
/// 超限时仅逐出最久未活跃条目，保留其余路由知识（原实现 `clear()` 会丢失全部路由）。
pub(crate) struct ChatTypeCache {
    map: HashMap<String, ChatType>,
    /// 活跃顺序（队尾 = 最近活跃，用于 LRU 逐出）。
    order: VecDeque<String>,
    limit: usize,
}

impl ChatTypeCache {
    pub(crate) fn new(limit: usize) -> Self {
        Self {
            map: HashMap::new(),
            order: VecDeque::new(),
            limit,
        }
    }

    pub(crate) fn get(&self, chat_id: &str) -> Option<ChatType> {
        self.map.get(chat_id).copied()
    }

    /// 插入/更新条目（LRU：已存在条目移到队尾视为最近活跃）；
    /// 超限时仅逐出最久未活跃条目。
    pub(crate) fn insert(&mut self, chat_id: String, chat_type: ChatType) {
        if let Some(pos) = self.order.iter().position(|k| *k == chat_id) {
            self.order.remove(pos);
        }
        self.map.insert(chat_id.clone(), chat_type);
        self.order.push_back(chat_id);
        while self.order.len() > self.limit {
            if let Some(oldest) = self.order.pop_front() {
                self.map.remove(&oldest);
            }
        }
    }

    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.map.len()
    }
}

/// 群成员详情缓存条目
struct MemberCacheEntry {
    username: Option<String>,
    role: Option<String>,
    expires_at: Instant,
}

/// (group_openid, member_openid) → 群成员详情缓存，带 TTL 淘汰 + 容量上限。
///
/// 用于 `enrich_source`：把成员详情 API 调用从"每条群消息一次"摊薄到 TTL 窗口；
/// 失败结果也短缓存（负缓存）避免失败风暴。对齐 CLAUDE.md 缓存约束。
pub(crate) struct MemberDetailCache {
    map: HashMap<(String, String), MemberCacheEntry>,
    limit: usize,
}

impl MemberDetailCache {
    pub(crate) fn new(limit: usize) -> Self {
        Self {
            map: HashMap::new(),
            limit,
        }
    }

    /// 取条目，过期视为未命中
    fn get(&self, key: &(String, String)) -> Option<&MemberCacheEntry> {
        self.map.get(key).filter(|e| e.expires_at > Instant::now())
    }

    fn insert(&mut self, key: (String, String), entry: MemberCacheEntry) {
        self.map.insert(key, entry);
        self.evict();
    }

    /// 超限时先清过期条目，仍超限则逐出最早过期的一条，保证容量有界
    fn evict(&mut self) {
        if self.map.len() <= self.limit {
            return;
        }
        let now = Instant::now();
        self.map.retain(|_, e| e.expires_at > now);
        if self.map.len() <= self.limit {
            return;
        }
        if let Some(oldest) = self
            .map
            .iter()
            .min_by_key(|(_, e)| e.expires_at)
            .map(|(k, _)| k.clone())
        {
            self.map.remove(&oldest);
        }
    }
}

/// 从 `extra` 取一个**标识符**字段并转成字符串。
///
/// `bots.yaml` 里的 `extra.app_id` 经常被写成裸数字（QQ 的 AppID 就是纯数字），
/// YAML 会把它解析成 number —— 此前 `as_str()` 会判为「未配置」，报错信息还误导
/// （"需要配置 extra.app_id"，明明配了）。这里同时接受 String 与 Number。
fn extra_identifier(extra: &serde_json::Value, key: &str) -> Option<String> {
    match extra.get(key)? {
        serde_json::Value::String(s) if !s.trim().is_empty() => Some(s.trim().to_string()),
        serde_json::Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

impl QqAdapter {
    /// 终端用户语言（`bots.yaml` 每 bot `locale` → `extra.locale`；缺省 zh-CN）。
    fn user_locale(&self) -> &'static str {
        self.config
            .as_ref()
            .map(|config| easybot_core::i18n::locale_from_extra(&config.extra))
            .unwrap_or("zh-CN")
    }

    pub fn new() -> Self {
        Self {
            platform_name: "qq".to_string(),
            instance: None,
            display_name: "QQ".to_string(),
            config: None,
            state: AdapterState::Created,
            bot_info: None,
            capabilities: vec![
                Capability {
                    name: CapabilityName::Text,
                    supported: true,
                    limits: None,
                },
                Capability {
                    name: CapabilityName::Image,
                    supported: true,
                    limits: None,
                },
                Capability {
                    name: CapabilityName::Markdown,
                    supported: true,
                    limits: None,
                },
                Capability {
                    name: CapabilityName::Group,
                    supported: true,
                    limits: None,
                },
                Capability {
                    name: CapabilityName::Thread,
                    supported: true,
                    limits: None,
                },
                Capability {
                    name: CapabilityName::MessageEdit,
                    supported: true,
                    limits: None,
                },
                Capability {
                    name: CapabilityName::MessageDelete,
                    supported: true,
                    limits: None,
                },
                Capability {
                    name: CapabilityName::Interactive,
                    supported: true,
                    limits: None,
                },
                Capability {
                    name: CapabilityName::ChatList,
                    supported: true,
                    limits: None,
                },
            ],
            messages_in: Arc::new(AtomicU64::new(0)),
            messages_out: AtomicU64::new(0),
            errors: AtomicU64::new(0),
            event_bus: None,
            cancel_tx: None,
            heartbeat: Heartbeat::new(),
            http_client: std::sync::OnceLock::new(),
            bot_user_id: None,
            token_store: None,
            chat_types: Arc::new(Mutex::new(ChatTypeCache::new(CHAT_TYPE_CACHE_LIMIT))),
            member_cache: Arc::new(Mutex::new(MemberDetailCache::new(MEMBER_CACHE_LIMIT))),
        }
    }

    pub fn set_event_bus(&mut self, event_bus: Arc<EventBus>) {
        self.event_bus = Some(event_bus);
    }

    /// 返回 API 基础 URL（支持通过 config.base_url 覆盖）
    fn api_base_url(&self) -> &str {
        self.config
            .as_ref()
            .and_then(|c| c.base_url.as_deref())
            .unwrap_or(QQ_API)
    }

    /// 返回鉴权 API 基础 URL（支持通过 config.extra["auth_base_url"] 覆盖）
    fn auth_base_url(&self) -> &str {
        self.config
            .as_ref()
            .and_then(|c| c.extra.get("auth_base_url").and_then(|v| v.as_str()))
            .unwrap_or(QQ_AUTH_API)
    }

    fn client(&self) -> &reqwest::Client {
        self.http_client.get_or_init(|| {
            reqwest::Client::builder()
                .timeout(Duration::from_secs(15))
                .build()
                .expect("Failed to create HTTP client")
        })
    }

    /// 发送 QQ API 请求：token 无效/过期时经 core 公共机制刷新一次并重试一次。
    /// （统一收敛 401 / code 11244 / 11242 的检测与刷新，见 auth::is_token_invalid_error）
    async fn send_api_request<T: serde::de::DeserializeOwned + Send>(
        &self,
        method: reqwest::Method,
        path: &str,
        body: Option<&serde_json::Value>,
    ) -> Result<T, GatewayError> {
        let store = self.token_store.as_ref().ok_or_else(|| {
            GatewayError::ConfigError(
                "Token store not initialized (call connect() first)".to_string(),
            )
        })?;
        easybot_core::http::send_with_token_retry(
            &store.inner,
            auth::is_token_invalid_error,
            |token| {
                let method = method.clone();
                let auth = auth::qq_auth_header(&token);
                // async move：auth/method 移入 future，借用 self/path/body
                Box::pin(async move { self.send_api_request_raw(&auth, method, path, body).await })
            },
        )
        .await
    }

    /// 发送原始的 QQ API 请求（无 token 重试）
    async fn send_api_request_raw<T: serde::de::DeserializeOwned>(
        &self,
        token: &str,
        method: reqwest::Method,
        path: &str,
        body: Option<&serde_json::Value>,
    ) -> Result<T, GatewayError> {
        let client = self.client();
        let url = format!("{}{}", self.api_base_url(), path);
        let mut req = client
            .request(method.clone(), &url)
            .header("Authorization", token);
        if let Some(b) = body {
            req = req.json(b);
        }
        let resp = req
            .send()
            .await
            // 网络层失败（DNS/超时/拒连）是瞬态错误——健康监控应退避重试，不得永久停用。
            .map_err(|e| {
                GatewayError::Transient(format!("QQ {} {} failed: {}", method, path, e))
            })?;
        if !resp.status().is_success() {
            let s = resp.status();
            let b = resp.text().await.unwrap_or_default();
            return Err(GatewayError::Internal(auth::qq_api_error_msg(
                method.as_str(),
                path,
                s.as_u16(),
                &b,
            )));
        }
        resp.json::<T>().await.map_err(|e| {
            GatewayError::Internal(format!("QQ {} {} parse failed: {}", method, path, e))
        })
    }

    /// QQ API GET
    async fn api_get<T: serde::de::DeserializeOwned + Send>(
        &self,
        path: &str,
    ) -> Result<T, GatewayError> {
        self.send_api_request(reqwest::Method::GET, path, None)
            .await
    }

    /// QQ API POST
    async fn api_post<T: serde::de::DeserializeOwned + Send>(
        &self,
        path: &str,
        body: &serde_json::Value,
    ) -> Result<T, GatewayError> {
        self.send_api_request(reqwest::Method::POST, path, Some(body))
            .await
    }

    /// QQ API PATCH
    async fn api_patch<T: serde::de::DeserializeOwned + Send>(
        &self,
        path: &str,
        body: &serde_json::Value,
    ) -> Result<T, GatewayError> {
        self.send_api_request(reqwest::Method::PATCH, path, Some(body))
            .await
    }

    /// QQ API DELETE（不期望 JSON body，仅验证状态码）。
    /// 与 send_api_request 同走 core 公共的"token 失效 → 刷新 → 重试一次"机制。
    async fn api_delete(&self, path: &str) -> Result<(), GatewayError> {
        let store = self.token_store.as_ref().ok_or_else(|| {
            GatewayError::ConfigError(
                "Token store not initialized (call connect() first)".to_string(),
            )
        })?;
        easybot_core::http::send_with_token_retry(
            &store.inner,
            auth::is_token_invalid_error,
            |token| {
                let auth = auth::qq_auth_header(&token);
                Box::pin(async move { self.api_delete_raw(&auth, path).await })
            },
        )
        .await
    }

    /// 发送原始 DELETE 请求（无 token 重试）
    async fn api_delete_raw(&self, token: &str, path: &str) -> Result<(), GatewayError> {
        let client = self.client();
        let url = format!("{}{}", self.api_base_url(), path);
        let resp = client
            .delete(&url)
            .header("Authorization", token)
            .send()
            .await
            .map_err(|e| GatewayError::Transient(format!("QQ DELETE {} failed: {}", path, e)))?;
        if !resp.status().is_success() {
            let s = resp.status();
            let b = resp.text().await.unwrap_or_default();
            return Err(GatewayError::Internal(auth::qq_api_error_msg(
                "DELETE",
                path,
                s.as_u16(),
                &b,
            )));
        }
        Ok(())
    }
}

/// 从 MIME 类型推导 QQ 文件上传所需的 file_type 参数
/// 1=image, 2=video, 3=voice(音频), 4=file(文档/通用/文本/压缩包)
fn mime_to_file_type(mime_type: &str) -> u32 {
    let mime = mime_type.to_ascii_lowercase();
    if mime.starts_with("image/") {
        1
    } else if mime.starts_with("video/") {
        2
    } else if mime.starts_with("audio/") {
        3
    } else {
        4 // 文档/octet-stream/文本/压缩包等 → 文件类型
    }
}

// ── 消息发送（自动判断频道/群聊） ──

impl QqAdapter {
    /// 模拟「已收到入站消息」以预置会话类型（集成测试用；生产路径由
    /// `gateway.rs` 的入站解析写入同一张缓存）。
    #[doc(hidden)]
    pub fn set_chat_type(&self, chat_id: &str, chat_type: ChatType) {
        self.chat_types
            .lock()
            .insert(chat_id.to_string(), chat_type);
    }

    /// 判断错误是否为"资源不存在"（级联到下一个端点），
    /// 如果是鉴权/限流/其他错误则立即返回，不级联。
    ///
    /// 判定表（含 `11255` / `err_code 40011028`）与解析逻辑锁步维护在
    /// `auth::is_not_found_response` / `auth::is_not_found_error`。
    fn is_not_found_error(e: &GatewayError) -> bool {
        auth::is_not_found_error(e)
    }

    /// 发送消息到 QQ，根据已知的 chat type 直接路由到正确端点。
    ///
    /// 优先查 chat_types 映射表（由入站消息自动填充），避免盲目的三级回退。
    /// 仅在 chat type 未知时（如首次主动发消息给新会话）回退到级联尝试。
    async fn try_send(
        &self,
        chat_id: &str,
        body: &serde_json::Value,
    ) -> Result<QqSendMessageResponse, GatewayError> {
        // Fast path: route directly based on known chat type
        // Lock scope: release before any .await to keep the future Send
        let known_type = { self.chat_types.lock().get(chat_id) };
        if let Some(chat_type) = known_type {
            let path = match chat_type {
                ChatType::Channel => format!("/channels/{}/messages", chat_id),
                ChatType::Group => format!("/v2/groups/{}/messages", chat_id),
                ChatType::Dm => format!("/v2/users/{}/messages", chat_id),
                ChatType::Thread => {
                    // QQ does not use Thread type — fall through to cascade
                    tracing::debug!(
                        "QQ unexpected chat_type Thread for {}, falling back to cascade",
                        chat_id
                    );
                    return self.try_send_cascade(chat_id, body).await;
                }
            };
            return self.api_post::<QqSendMessageResponse>(&path, body).await;
        }

        // Slow path: chat type unknown — cascade through all endpoints
        // (first outbound message to a chat we haven't received an inbound message from)
        self.try_send_cascade(chat_id, body).await
    }

    /// Fallback: cascade through channel → group → C2C endpoints.
    /// Only used when the chat type is not yet known.
    async fn try_send_cascade(
        &self,
        chat_id: &str,
        body: &serde_json::Value,
    ) -> Result<QqSendMessageResponse, GatewayError> {
        // Try channel endpoint first
        let channel_path = format!("/channels/{}/messages", chat_id);
        match self
            .api_post::<QqSendMessageResponse>(&channel_path, body)
            .await
        {
            Ok(resp) => return Ok(resp),
            Err(e) => {
                if Self::is_not_found_error(&e) {
                    tracing::debug!(
                        "QQ chat_id {} is not a channel, trying group endpoint",
                        chat_id
                    );
                } else {
                    return Err(e);
                }
            }
        }
        // Try group endpoint (v2 API)
        let group_path = format!("/v2/groups/{}/messages", chat_id);
        match self
            .api_post::<QqSendMessageResponse>(&group_path, body)
            .await
        {
            Ok(resp) => return Ok(resp),
            Err(e) => {
                if Self::is_not_found_error(&e) {
                    tracing::debug!("QQ chat_id {} is not a group, trying C2C endpoint", chat_id);
                } else {
                    return Err(e);
                }
            }
        }
        // Try C2C endpoint (v2 API)
        let c2c_path = format!("/v2/users/{}/messages", chat_id);
        self.api_post::<QqSendMessageResponse>(&c2c_path, body)
            .await
    }

    /// 未知 chat_type 时级联尝试删除/撤回（频道 → 群 → C2C）。
    async fn try_delete_cascade(
        &self,
        chat_id: &str,
        message_id: &str,
    ) -> Result<(), GatewayError> {
        let channel_path = format!("/channels/{}/messages/{}", chat_id, message_id);
        match self.api_delete(&channel_path).await {
            Ok(()) => return Ok(()),
            Err(e) => {
                if Self::is_not_found_error(&e) {
                    tracing::debug!("QQ delete: {} is not a channel, trying group", chat_id);
                } else {
                    return Err(e);
                }
            }
        }
        let group_path = format!("/v2/groups/{}/messages/{}", chat_id, message_id);
        match self.api_delete(&group_path).await {
            Ok(()) => return Ok(()),
            Err(e) => {
                if Self::is_not_found_error(&e) {
                    tracing::debug!("QQ delete: {} is not a group, trying C2C", chat_id);
                } else {
                    return Err(e);
                }
            }
        }
        let c2c_path = format!("/v2/users/{}/messages/{}", chat_id, message_id);
        self.api_delete(&c2c_path).await
    }

    /// 通用文件上传（JSON body，base64 file_data）
    ///
    /// 向 QQ API 上传文件，使用 JSON body + base64 编码文件数据。
    /// API 文档: https://bot.q.qq.com/wiki/develop/api-v2/server-inter/message/send-receive/rich-media.html
    /// 上传文件到 QQ（JSON body + base64 file_data）
    ///
    /// 使用 JSON body 上传文件，兼容 C2C 和群聊端点。
    /// API 文档: https://bot.q.qq.com/wiki/develop/api-v2/server-inter/message/send-receive/rich-media.html
    async fn upload_file_via_json(
        &self,
        endpoint_type: &str,
        chat_id: &str,
        file_data: Vec<u8>,
        mime_type: &str,
        srv_send_msg: bool,
    ) -> Result<QqFileUploadResponse, GatewayError> {
        let path = format!("/v2/{}/{}/files", endpoint_type, chat_id);
        let file_type = mime_to_file_type(mime_type);
        use base64::Engine;
        let b64 = base64::engine::general_purpose::STANDARD.encode(&file_data);
        let body = serde_json::json!({
            "file_type": file_type,
            "srv_send_msg": srv_send_msg,
            "file_data": b64,
        });
        self.api_post::<QqFileUploadResponse>(&path, &body).await
    }

    /// 使用 msg_type: 7 发送媒体消息（通过已上传的 file_info）
    ///
    /// 先上传文件获取 file_info，再发送 msg_type: 7 消息。
    /// 使用 JSON body + base64 file_data（QQ Bot API 群聊端点必需此格式）。
    async fn send_media_via_upload(
        &self,
        chat_id: &str,
        endpoint_type: &str,
        file_data: Vec<u8>,
        _filename: &str,
        mime_type: &str,
        text: Option<String>,
    ) -> Result<QqSendMessageResponse, GatewayError> {
        // Step 1: Upload file to get file_info
        let uploaded = self
            .upload_file_via_json(endpoint_type, chat_id, file_data.clone(), mime_type, false)
            .await;

        let uploaded = match uploaded {
            Ok(resp) => resp,
            Err(e) => {
                // srv_send_msg=false upload failed → fall back to srv_send_msg=true (no text)
                tracing::warn!(
                    "QQ two-step upload (srv_send_msg=false) failed: {}, \
                     falling back to direct upload (srv_send_msg=true, no text)",
                    e
                );
                return self
                    .upload_file_via_json(endpoint_type, chat_id, file_data, mime_type, true)
                    .await
                    .map(|resp| QqSendMessageResponse {
                        id: resp
                            .id
                            .unwrap_or_else(|| format!("file:{}", resp.file_uuid)),
                        timestamp: resp.timestamp,
                    });
            }
        };

        // Step 2: Send msg_type: 7 with the file_info
        // QQ 已知 Bug: msg_type:7 带空 content 字段会渲染多余空行，只当有文本时才加
        let content = text
            .filter(|t| !t.is_empty())
            .map(|t| t.replace('[', "【").replace(']', "】"));
        let mut msg_body = serde_json::json!({
            "msg_type": 7,
            "media": { "file_info": uploaded.file_info },
        });
        if let Some(ref c) = content {
            msg_body["content"] = serde_json::json!(c);
        }

        let msg_path = format!("/v2/{}/{}/messages", endpoint_type, chat_id);
        match self
            .api_post::<QqSendMessageResponse>(&msg_path, &msg_body)
            .await
        {
            Ok(resp) => Ok(resp),
            Err(e) => {
                tracing::warn!(
                    "QQ msg_type 7 send failed: {}, falling back to direct upload",
                    e
                );
                self.upload_file_via_json(endpoint_type, chat_id, file_data, mime_type, true)
                    .await
                    .map(|resp| QqSendMessageResponse {
                        id: resp
                            .id
                            .unwrap_or_else(|| format!("file:{}", resp.file_uuid)),
                        timestamp: resp.timestamp,
                    })
            }
        }
    }

    /// 从 MediaAttachment 解析文件数据、文件名和 MIME 类型。
    /// 优先 base64 解码，其次 URL 下载。含 25MB 大小限制。
    /// 提取为共享方法消除 send_c2c_media_upload_only 和 send_group_media_upload 中的重复。
    async fn resolve_upload_media(
        client: &reqwest::Client,
        media: &MediaAttachment,
        label: &str,
    ) -> Result<(Vec<u8>, String, String), GatewayError> {
        if let Some(data_b64) = &media.data {
            use base64::Engine;
            let decoded = base64::engine::general_purpose::STANDARD
                .decode(data_b64)
                .map_err(|e| {
                    GatewayError::Internal(format!("QQ {}: base64 decode failed: {}", label, e))
                })?;
            let fname = media.filename.clone().unwrap_or_else(|| "file".to_string());
            Ok((decoded, fname, media.mime_type.clone()))
        } else if let Some(file_url) = &media.url {
            // SECURITY: 统一走 kit —— SSRF 校验 + 流式 25 MB 上限 + 60s 超时。
            // 此前只校验 `Content-Length`（chunked 响应可绕过），随后 `resp.bytes()` 无界。
            let downloaded = easybot_adapter_kit::media::download_full(client, file_url)
                .await
                .map_err(|e| {
                    GatewayError::Internal(format!("QQ {}: download failed: {}", label, e))
                })?;
            let fname = media
                .filename
                .clone()
                .or_else(|| file_url.split('/').next_back().map(|s| s.to_string()))
                .unwrap_or_else(|| "file".to_string());
            let ct = downloaded
                .content_type
                .unwrap_or_else(|| "application/octet-stream".to_string());
            Ok((downloaded.bytes, fname, ct))
        } else {
            Err(GatewayError::Internal(format!(
                "No media data or URL provided for QQ {}",
                label,
            )))
        }
    }

    /// 从 URL/base64 获取文件数据后上传到聊天（自动尝试 C2C 和群聊端点）
    ///
    /// 直接使用 QQ 文件上传端点（srv_send_msg=true），
    /// QQ 服务器会自动将文件作为消息发送给用户。
    /// 适用于 C2C 不支持 msg_type: 1/2 的场景。
    async fn send_c2c_media_upload_only(
        &self,
        chat_id: &str,
        media: &MediaAttachment,
        text: Option<String>,
    ) -> Result<QqSendMessageResponse, GatewayError> {
        let (file_data, filename, mime_type) =
            Self::resolve_upload_media(&self.client().clone(), media, "upload").await?;

        // Try C2C upload first, then group upload as fallback
        let mut last_error = None;
        for endpoint_type in &["users", "groups"] {
            let result = if text.as_ref().is_some_and(|t| !t.is_empty()) {
                self.send_media_via_upload(
                    chat_id,
                    endpoint_type,
                    file_data.clone(),
                    &filename,
                    &mime_type,
                    text.clone(),
                )
                .await
            } else {
                self.upload_file_via_json(
                    endpoint_type,
                    chat_id,
                    file_data.clone(),
                    &mime_type,
                    true,
                )
                .await
                .map(|resp| QqSendMessageResponse {
                    id: resp
                        .id
                        .unwrap_or_else(|| format!("file:{}", resp.file_uuid)),
                    timestamp: resp.timestamp,
                })
            };
            match result {
                Ok(resp) => return Ok(resp),
                Err(e) => {
                    tracing::debug!(
                        "QQ media upload to {} failed ({}), trying next endpoint",
                        endpoint_type,
                        e.error_code()
                    );
                    last_error = Some(e);
                }
            }
        }
        Err(last_error.unwrap_or_else(|| {
            GatewayError::Internal("QQ upload: all endpoints failed".to_string())
        }))
    }

    /// Upload media and send via msg_type: 7 to a known Group chat.
    ///
    /// v2 group endpoint does not support msg_type: 1 (image embed) or
    /// msg_type: 2 (markdown, requires template permission). This method
    /// downloads/decodes the media, uploads to the group file endpoint,
    /// and sends with msg_type: 7.
    async fn send_group_media_upload(
        &self,
        chat_id: &str,
        media: &MediaAttachment,
        text: Option<String>,
    ) -> Result<SendResult, GatewayError> {
        let (file_data, filename, mime_type) =
            Self::resolve_upload_media(&self.client().clone(), media, "group_upload").await?;

        // Try group endpoint first, then C2C as fallback
        let mut last_error = None;
        for endpoint_type in &["groups", "users"] {
            let upload_result = if text.as_ref().is_some_and(|t| !t.is_empty()) {
                self.send_media_via_upload(
                    chat_id,
                    endpoint_type,
                    file_data.clone(),
                    &filename,
                    &mime_type,
                    text.clone(),
                )
                .await
            } else {
                self.upload_file_via_json(
                    endpoint_type,
                    chat_id,
                    file_data.clone(),
                    &mime_type,
                    true,
                )
                .await
                .map(|resp| QqSendMessageResponse {
                    id: resp
                        .id
                        .unwrap_or_else(|| format!("file:{}", resp.file_uuid)),
                    timestamp: resp.timestamp,
                })
            };
            match upload_result {
                Ok(resp) => {
                    self.messages_out.fetch_add(1, Ordering::Relaxed);
                    let send_result = SendResult {
                        success: true,
                        message_id: Some(resp.id),
                        timestamp: resp.timestamp.and_then(|t| t.parse::<i64>().ok()),
                        error: None,
                        error_code: None,
                        retryable: false,
                    };
                    if let Some(bus) = &self.event_bus {
                        bus.publish_send_result(
                            event_types::MESSAGE_SENT,
                            "qq",
                            chat_id,
                            &send_result,
                        );
                    }
                    return Ok(send_result);
                }
                Err(e) => {
                    tracing::debug!(
                        "QQ group media upload to {} failed ({}), trying next",
                        endpoint_type,
                        e.error_code()
                    );
                    last_error = Some(e);
                }
            }
        }
        self.errors.fetch_add(1, Ordering::Relaxed);
        Err(last_error.unwrap_or_else(|| {
            GatewayError::Internal("QQ group upload: all endpoints failed".to_string())
        }))
    }
}
#[async_trait]
impl PlatformAdapter for QqAdapter {
    fn set_instance(&mut self, instance: AdapterInstance) {
        self.instance = Some(instance);
    }

    fn platform_name(&self) -> &str {
        &self.platform_name
    }
    fn display_name(&self) -> &str {
        &self.display_name
    }
    fn capabilities(&self) -> &[Capability] {
        &self.capabilities
    }

    async fn init(&mut self, config: AdapterConfig) -> Result<InitResult, GatewayError> {
        let has_app_id = extra_identifier(&config.extra, "app_id").is_some();
        let has_token = config.token.is_some();

        if !has_app_id || !has_token {
            return Ok(InitResult {
                ok: false,
                error: Some("QQ 适配器需要配置 extra.app_id 和 token (注意: token 字段需填写 AppSecret, 不再使用旧的静态 Bot Token)".to_string()),
            });
        }

        self.config = Some(config);
        self.state = AdapterState::Starting;
        Ok(InitResult {
            ok: true,
            error: None,
        })
    }

    async fn connect(&mut self) -> Result<ConnectResult, GatewayError> {
        let config = self
            .config
            .as_ref()
            .ok_or_else(|| GatewayError::ConfigError("Adapter not initialized".to_string()))?;
        let app_id = extra_identifier(&config.extra, "app_id").ok_or_else(|| {
            GatewayError::ConfigError("Missing 'app_id' in qq config.extra".to_string())
        })?;
        let client_secret = config.token.as_deref().ok_or_else(|| {
            GatewayError::ConfigError("Missing 'token' (client_secret) for qq".to_string())
        })?;

        // auth_base_url 支持通过 config.extra["auth_base_url"] 覆盖（测试/代理场景）
        let auth_base_url = self.auth_base_url().to_string();

        // 创建 TokenStore 并获取 access token
        let token_store =
            QqTokenStore::new(app_id.to_string(), client_secret.to_string(), auth_base_url);
        if let Err(e) = token_store.refresh().await {
            // 网络/解析层失败（Transient）→ 重连应重试；凭据被拒（AuthFailed）→ 永久停用。
            return Ok(match &e {
                GatewayError::Transient(_) => ConnectResult::failed(
                    format!("QQ getAppAccessToken request failed: {}", e),
                    Some(ConnectErrorKind::Transient),
                ),
                _ => ConnectResult::failed(
                    format!("QQ auth failed (getAppAccessToken): {}", e),
                    Some(ConnectErrorKind::Permanent),
                ),
            });
        }

        // 先设置 token_store，以便 api_get 等方法使用
        let ts_clone = token_store.clone();
        self.token_store = Some(token_store);

        let bot_user: QqUser = match self.api_get("/users/@me").await {
            Ok(u) => u,
            Err(e) => {
                self.token_store = None;
                // 网络层失败 → 瞬态；API 返回 401/403（凭据问题）→ 永久。
                return Ok(match &e {
                    GatewayError::Transient(_) => ConnectResult::failed(
                        format!("QQ /users/@me request failed: {}", e),
                        Some(ConnectErrorKind::Transient),
                    ),
                    _ => ConnectResult::failed(
                        format!("QQ auth failed: {}", e),
                        Some(ConnectErrorKind::Permanent),
                    ),
                });
            }
        };

        let bot_id = bot_user.id.clone();
        let bot_info = BotInfo {
            name: bot_user.username.clone(),
            username: Some(bot_user.username),
            id: bot_id.clone(),
        };

        self.state = AdapterState::Connected;
        self.bot_info = Some(bot_info.clone());
        self.bot_user_id = Some(bot_id.clone());
        tracing::info!(
            "QQ adapter connected: {} (id={})",
            bot_info.name,
            bot_info.id
        );
        self.heartbeat.record_connection();

        if let Some(ref event_bus) = self.event_bus {
            let (cancel_tx, cancel_rx) = broadcast::channel(1);
            self.cancel_tx = Some(cancel_tx);
            let eb = event_bus.clone();
            let msg_in = self.messages_in.clone();
            let base_url = self
                .config
                .as_ref()
                .and_then(|c| c.base_url.clone())
                .unwrap_or_else(|| QQ_API.to_string());
            let hb = self.heartbeat.clone();
            let chat_types = self.chat_types.clone();
            // 可选覆盖 Gateway intent 订阅集（config.extra["intents"]，数字位掩码）。
            // 公域机器人可设为 `1<<30 | 1<<25`（PUBLIC_GUILD_MESSAGES | GROUP_AND_C2C_EVENT）。
            // 缺省时 gateway_loop 使用默认保守集（群/C2C + 私域频道消息），
            // 并会在 Identify 被拒（close 4013/4014）时自动翻转公/私域频道 intent 位重试一次。
            let intents_override = self
                .config
                .as_ref()
                .and_then(|c| c.extra.get("intents"))
                .and_then(|v| v.as_u64())
                .map(|v| v as u32);
            let instance_id = self.instance.as_ref().map(|i| i.id.clone());
            tokio::spawn(async move {
                Self::gateway_loop(
                    ts_clone,
                    base_url,
                    eb,
                    bot_id,
                    cancel_rx,
                    msg_in,
                    hb,
                    chat_types,
                    intents_override,
                    instance_id,
                )
                .await;
            });
        }

        Ok(ConnectResult::ok(Some(bot_info)))
    }

    async fn disconnect(&mut self) -> Result<(), GatewayError> {
        if let Some(cancel_tx) = &self.cancel_tx {
            let _ = cancel_tx.send(());
        }
        self.cancel_tx = None;
        self.state = AdapterState::Stopped;
        tracing::info!("QQ adapter disconnected");
        Ok(())
    }

    fn state(&self) -> AdapterState {
        self.state.clone()
    }

    fn heartbeat_age_ms(&self) -> Option<i64> {
        Some(self.heartbeat.age_ms())
    }

    fn heartbeat_success_age_ms(&self) -> Option<i64> {
        Some(self.heartbeat.last_success_age_ms())
    }

    async fn health(&self) -> HealthReport {
        HealthReport {
            status: self.health_status(),
            connected: self.state == AdapterState::Connected,
            last_connected_at: None,
            last_error_at: self.heartbeat.last_error_at(),
            last_error: self.heartbeat.last_error_str(),
            messages_in: self.messages_in.load(Ordering::Relaxed),
            messages_out: self.messages_out.load(Ordering::Relaxed),
            errors: self.errors.load(Ordering::Relaxed),
            uptime: self.heartbeat.uptime_secs().into(),
        }
    }

    fn runtime_config(&self) -> AdapterRuntimeConfig {
        AdapterRuntimeConfig {
            enabled: self
                .config
                .as_ref()
                .map(|c| c.enabled != Some(false))
                .unwrap_or(false),
            token_configured: self
                .config
                .as_ref()
                .and_then(|c| c.token.as_ref())
                .is_some(),
            extra: self
                .config
                .as_ref()
                .map(|c| c.extra.clone())
                .unwrap_or_default(),
        }
    }

    fn status_summary(&self) -> AdapterStatusSummary {
        AdapterStatusSummary {
            platform: self.platform_name.clone(),
            bot_id: self.instance.as_ref().map(|i| i.id.clone()),
            display_name: self.display_name.clone(),
            state: self.state.clone(),
            connected: self.state == AdapterState::Connected,
            health: Some(self.health_status()),
            last_error: self.heartbeat.last_error_str(),
            uptime: self.heartbeat.uptime_secs().into(),
            messages_in: self.messages_in.load(Ordering::Relaxed),
            messages_out: self.messages_out.load(Ordering::Relaxed),
        }
    }

    async fn send(&self, params: SendTextParams) -> Result<SendResult, GatewayError> {
        let body = if let Some(ref reply_to) = params.reply_to {
            serde_json::json!({
                "content": params.message.text,
                "msg_type": 0,
                "msg_id": reply_to,
            })
        } else {
            serde_json::json!({ "content": params.message.text, "msg_type": 0 })
        };
        let send_result = match self.try_send(&params.chat_id, &body).await {
            Ok(resp) => {
                self.messages_out.fetch_add(1, Ordering::Relaxed);
                SendResult {
                    success: true,
                    message_id: Some(resp.id),
                    timestamp: resp.timestamp.and_then(|t| t.parse::<i64>().ok()),
                    error: None,
                    error_code: None,
                    retryable: false,
                }
            }
            Err(e) => {
                self.errors.fetch_add(1, Ordering::Relaxed);
                SendResult::fail(e.to_string(), true)
            }
        };
        if let Some(bus) = &self.event_bus {
            bus.publish_send_result(
                if send_result.success {
                    event_types::MESSAGE_SENT
                } else {
                    event_types::MESSAGE_FAILED
                },
                "qq",
                &params.chat_id,
                &send_result,
            );
        }
        Ok(send_result)
    }

    async fn send_media(&self, params: SendMediaParams) -> Result<SendResult, GatewayError> {
        let known_type = self.chat_types.lock().get(&params.chat_id);

        // Group (v2 API): use file upload + msg_type: 7.
        // v2 group endpoint does NOT support msg_type: 1 (image embed) or
        // msg_type: 2 (markdown, requires template permission). The content
        // field is always parsed as markdown by the QQ API, so msg_type: 7
        // is the only reliable way to send media to groups.
        if known_type == Some(ChatType::Group) {
            return self
                .send_group_media_upload(&params.chat_id, &params.media, params.text.clone())
                .await;
        }

        // If we know this is a C2C chat, use direct C2C upload path
        if params.media.url.is_none()
            && params.media.data.is_some()
            && known_type != Some(ChatType::Channel)
            && known_type != Some(ChatType::Group)
        {
            match self
                .send_c2c_media_upload_only(&params.chat_id, &params.media, params.text.clone())
                .await
            {
                Ok(resp) => {
                    self.messages_out.fetch_add(1, Ordering::Relaxed);
                    let send_result = SendResult {
                        success: true,
                        message_id: Some(resp.id),
                        timestamp: resp.timestamp.and_then(|t| t.parse::<i64>().ok()),
                        error: None,
                        error_code: None,
                        retryable: false,
                    };
                    if let Some(bus) = &self.event_bus {
                        bus.publish_send_result(
                            event_types::MESSAGE_SENT,
                            "qq",
                            &params.chat_id,
                            &send_result,
                        );
                    }
                    return Ok(send_result);
                }
                Err(c2c_err) => {
                    // C2C 上传失败 — chat_id 可能是频道/群聊而非 C2C 用户 openid。
                    // 降级到下方的 try_send 链路继续尝试。
                    tracing::debug!(
                        "QQ C2C media upload failed, falling through to try_send: {}",
                        c2c_err
                    );
                }
            }
        }

        // 当 URL 为空时，用 base64 data 构造 data URL（用于 try_send 的 msg_type 2/1 路径）
        let image_url = params
            .media
            .url
            .clone()
            .or_else(|| {
                params
                    .media
                    .data
                    .as_ref()
                    .map(|data| format!("data:{};base64,{}", params.media.mime_type, data))
            })
            .unwrap_or_default();
        let text_content = params.text.clone().unwrap_or_default();

        // Dm (v2 API): use msg_type: 1 (image embed with URL).
        // v2 C2C endpoint interprets msg_type: 2 as markdown, not rich media.
        if known_type == Some(ChatType::Dm) {
            let img_body = serde_json::json!({
                "msg_type": 1,
                "content": "",
                "image": image_url,
            });
            let send_result = match self.try_send(&params.chat_id, &img_body).await {
                Ok(resp) => {
                    self.messages_out.fetch_add(1, Ordering::Relaxed);
                    SendResult {
                        success: true,
                        message_id: Some(resp.id),
                        timestamp: resp.timestamp.and_then(|t| t.parse::<i64>().ok()),
                        error: None,
                        error_code: None,
                        retryable: false,
                    }
                }
                Err(e) => {
                    self.errors.fetch_add(1, Ordering::Relaxed);
                    SendResult::fail(e.to_string(), true)
                }
            };
            if let Some(bus) = &self.event_bus {
                bus.publish_send_result(
                    if send_result.success {
                        event_types::MESSAGE_SENT
                    } else {
                        event_types::MESSAGE_FAILED
                    },
                    "qq",
                    &params.chat_id,
                    &send_result,
                );
            }
            return Ok(send_result);
        }

        // Channel or unknown: try msg_type: 2 (rich media with text, channel API)
        let body = serde_json::json!({
            "content": text_content,
            "image": image_url,
            "msg_type": 2,
        });
        let send_result = match self.try_send(&params.chat_id, &body).await {
            Ok(resp) => {
                self.messages_out.fetch_add(1, Ordering::Relaxed);
                SendResult {
                    success: true,
                    message_id: Some(resp.id),
                    timestamp: resp.timestamp.and_then(|t| t.parse::<i64>().ok()),
                    error: None,
                    error_code: None,
                    retryable: false,
                }
            }
            Err(e) => {
                let err_str = e.to_string();
                // 群聊（未缓存 chat_type）走 msg_type: 2 级联时，群端点返回
                // 40034011（无效 markdown content）/ 40034127（无 markdown 模板权限）。
                // 该 chat_id 实为群聊且不支持 markdown 富媒体 → 降级到群文件上传。
                if err_str.contains("40034011") || err_str.contains("40034127") {
                    tracing::warn!(
                        "QQ group does not support msg_type: 2 (markdown), \
                         downgrading to group file upload: {}",
                        err_str
                    );
                    return self
                        .send_group_media_upload(
                            &params.chat_id,
                            &params.media,
                            params.text.clone(),
                        )
                        .await;
                }
                // C2C 私聊不支持 msg_type: 2（11255），降级为纯图片 msg_type: 1
                if err_str.contains("11255")
                    || (err_str.contains("/v2/users/") && err_str.contains("parse failed"))
                {
                    tracing::warn!(
                        "QQ C2C does not support msg_type: 2, retrying with msg_type: 1 (image only)"
                    );
                    let img_body = serde_json::json!({
                        "msg_type": 1,
                        "content": "",
                        "image": image_url,
                    });
                    match self.try_send(&params.chat_id, &img_body).await {
                        Ok(resp) => {
                            self.messages_out.fetch_add(1, Ordering::Relaxed);
                            SendResult {
                                success: true,
                                message_id: Some(resp.id),
                                timestamp: resp.timestamp.and_then(|t| t.parse::<i64>().ok()),
                                error: None,
                                error_code: None,
                                retryable: false,
                            }
                        }
                        Err(e2) => {
                            let err2_str = e2.to_string();
                            // 群聊/频道场景：try_send 可能回退到 C2C 端点返回 11255
                            // 此时不再重试 C2C 文件上传（Branch 1 已经试过且失败了）
                            self.errors.fetch_add(1, Ordering::Relaxed);
                            SendResult::fail(err2_str, true)
                        }
                    }
                } else {
                    self.errors.fetch_add(1, Ordering::Relaxed);
                    SendResult::fail(err_str, true)
                }
            }
        };
        if let Some(bus) = &self.event_bus {
            bus.publish_send_result(
                if send_result.success {
                    event_types::MESSAGE_SENT
                } else {
                    event_types::MESSAGE_FAILED
                },
                "qq",
                &params.chat_id,
                &send_result,
            );
        }
        Ok(send_result)
    }

    async fn send_interactive(
        &self,
        params: SendInteractiveParams,
    ) -> Result<SendResult, GatewayError> {
        // 构建 QQ 键盘
        let keyboard = QqKeyboard {
            content: QqKeyboardContent {
                rows: params
                    .keyboard
                    .rows
                    .iter()
                    .enumerate()
                    .map(|(row_idx, row)| QqKeyboardRow {
                        buttons: row
                            .buttons
                            .iter()
                            .enumerate()
                            .map(|(btn_idx, btn)| {
                                let id = format!("btn_{}_{}", row_idx, btn_idx);
                                let (action_type, data) = if let Some(ref url) = btn.url {
                                    // URL 跳转
                                    (0u32, url.clone())
                                } else {
                                    // 回调（at 机器人）
                                    (2u32, btn.callback_data.clone().unwrap_or_default())
                                };
                                QqKeyboardButton {
                                    id,
                                    render_data: QqButtonRenderData {
                                        label: btn.text.clone(),
                                        visited_label: btn.text.clone(),
                                        style: 1, // 蓝色主按钮
                                    },
                                    action: QqButtonAction {
                                        action_type,
                                        permission: QqButtonPermission {
                                            permission_type: 2, // 所有人可点击
                                        },
                                        data,
                                        enter: false,
                                    },
                                }
                            })
                            .collect(),
                    })
                    .collect(),
            },
        };

        let mut body = serde_json::json!({
            "content": params.text,
            "msg_type": 0,
            "keyboard": serde_json::to_value(&keyboard).unwrap_or_default(),
        });

        if let Some(ref reply_to) = params.reply_to {
            body["msg_id"] = serde_json::Value::String(reply_to.clone());
        }

        let send_result = match self.try_send(&params.chat_id, &body).await {
            Ok(resp) => {
                self.messages_out.fetch_add(1, Ordering::Relaxed);
                SendResult {
                    success: true,
                    message_id: Some(resp.id),
                    timestamp: resp.timestamp.and_then(|t| t.parse::<i64>().ok()),
                    error: None,
                    error_code: None,
                    retryable: false,
                }
            }
            Err(e) => {
                self.errors.fetch_add(1, Ordering::Relaxed);
                SendResult::fail(e.to_string(), true)
            }
        };
        if let Some(bus) = &self.event_bus {
            bus.publish_send_result(
                if send_result.success {
                    event_types::MESSAGE_SENT
                } else {
                    event_types::MESSAGE_FAILED
                },
                "qq",
                &params.chat_id,
                &send_result,
            );
        }
        Ok(send_result)
    }

    async fn edit_message(&self, params: EditMessageParams) -> Result<EditResult, GatewayError> {
        // QQ v2 仅支持频道消息编辑（PATCH /channels/{id}/messages/{mid}）；
        // 群聊/单聊（C2C）只有撤回（DELETE）端点，不支持编辑。
        let known_type = self.chat_types.lock().get(&params.chat_id);
        if let Some(t) = known_type
            && t != ChatType::Channel
        {
            let locale = self.user_locale();
            let label = match t {
                ChatType::Group => easybot_core::i18n::tr(locale, "群聊"),
                ChatType::Dm => easybot_core::i18n::tr(locale, "单聊"),
                _ => easybot_core::i18n::tr(locale, "该聊天类型"),
            };
            return Ok(EditResult {
                success: false,
                updated_at: None,
                error: Some(easybot_core::i18n::tr_args(
                    locale,
                    "QQ {}不支持编辑消息（仅支持撤回）",
                    &[label.as_str()],
                )),
            });
        }
        let path = format!(
            "/channels/{}/messages/{}",
            params.chat_id, params.message_id
        );
        let body = serde_json::json!({ "content": params.message.text });
        match self.api_patch::<QqSendMessageResponse>(&path, &body).await {
            Ok(_) => Ok(EditResult {
                success: true,
                updated_at: Some(chrono::Utc::now().timestamp_millis()),
                error: None,
            }),
            Err(e) => Ok(EditResult {
                success: false,
                updated_at: None,
                error: Some(e.to_string()),
            }),
        }
    }

    async fn delete_message(
        &self,
        chat_id: &str,
        message_id: &str,
    ) -> Result<DeleteResult, GatewayError> {
        // 按 chat_type 路由：频道 → 频道删除；群/私聊 → v2 撤回消息。
        // chat_type 未知时级联尝试（频道 → 群 → C2C）。
        let known_type = self.chat_types.lock().get(chat_id);
        let result = match known_type {
            Some(ChatType::Channel) => {
                self.api_delete(&format!("/channels/{}/messages/{}", chat_id, message_id))
                    .await
            }
            Some(ChatType::Group) => {
                self.api_delete(&format!("/v2/groups/{}/messages/{}", chat_id, message_id))
                    .await
            }
            Some(ChatType::Dm) => {
                self.api_delete(&format!("/v2/users/{}/messages/{}", chat_id, message_id))
                    .await
            }
            _ => self.try_delete_cascade(chat_id, message_id).await,
        };
        match result {
            Ok(_) => Ok(DeleteResult {
                success: true,
                error: None,
            }),
            Err(e) => Ok(DeleteResult {
                success: false,
                error: Some(e.to_string()),
            }),
        }
    }

    async fn get_chat_info(&self, chat_id: &str) -> Result<ChatInfo, GatewayError> {
        // 按 chat_type 路由：频道 → /channels/{id}；群/私聊 → QQ v2 无详情端点，
        // 返回基础信息；无法确定时回退到频道端点（旧行为），正确标注为 Channel。
        let known_type = self.chat_types.lock().get(chat_id);
        match known_type {
            Some(ChatType::Channel) => {
                let info: QqChannelInfo = self.api_get(&format!("/channels/{}", chat_id)).await?;
                Ok(ChatInfo {
                    chat_id: info.id,
                    name: Some(info.name),
                    chat_type: ChatType::Channel,
                    member_count: None,
                })
            }
            Some(ChatType::Group) => Ok(ChatInfo {
                chat_id: chat_id.to_string(),
                name: None,
                chat_type: ChatType::Group,
                member_count: None,
            }),
            Some(ChatType::Dm) => Ok(ChatInfo {
                chat_id: chat_id.to_string(),
                name: None,
                chat_type: ChatType::Dm,
                member_count: None,
            }),
            _ => {
                let info: QqChannelInfo = self.api_get(&format!("/channels/{}", chat_id)).await?;
                Ok(ChatInfo {
                    chat_id: info.id,
                    name: Some(info.name),
                    chat_type: ChatType::Channel,
                    member_count: None,
                })
            }
        }
    }

    async fn list_chats(&self, filter: Option<ChatFilter>) -> Result<Vec<ChatInfo>, GatewayError> {
        let want_group = filter
            .as_ref()
            .and_then(|f| f.chat_type.as_ref())
            .map(|t| *t == ChatType::Group)
            .unwrap_or(true);

        if !want_group {
            // QQ API 仅支持列出频道服务器，没有 DM/群聊列表端点
            return Ok(Vec::new());
        }

        match self.api_get::<Vec<QqGuild>>("/users/@me/guilds").await {
            Ok(guilds) => {
                let chats = guilds
                    .into_iter()
                    .map(|g| ChatInfo {
                        chat_id: g.id,
                        name: Some(g.name),
                        chat_type: ChatType::Group,
                        member_count: None,
                    })
                    .collect();
                Ok(chats)
            }
            Err(e) => {
                tracing::warn!("QQ list_chats: failed to get guilds: {}", e);
                Ok(Vec::new())
            }
        }
    }

    // ── 会话富化 ──

    async fn enrich_source(
        &self,
        source: &easybot_core::types::session::SessionSource,
    ) -> Option<easybot_core::types::session::SessionSource> {
        // 仅对群聊消息尝试富化：chat_id=group_openid, user_id=member_openid
        if source.chat_type == ChatType::Group {
            let group_openid = &source.chat_id;
            let member_openid = source.user_id.as_ref()?;
            let key = (group_openid.clone(), member_openid.clone());

            // 命中缓存（含负缓存：失败后 30s 内不重试）直接复用结果
            {
                let cache = self.member_cache.lock();
                if let Some(entry) = cache.get(&key) {
                    let mut enriched = source.clone();
                    if let Some(nick) = &entry.username {
                        enriched.user_name = Some(nick.clone());
                    }
                    if let Some(role_str) = &entry.role {
                        enriched.user_role = Self::parse_member_role(Some(role_str));
                    }
                    return Some(enriched);
                }
            }

            let path = format!("/v2/groups/{}/members/{}", group_openid, member_openid);
            match self.api_get::<serde_json::Value>(&path).await {
                Ok(member_info) => {
                    // 实际字段为 username / member_role（旧代码误读 nickname/role，从未生效）
                    let username = member_info
                        .get("username")
                        .or_else(|| member_info.get("nickname"))
                        .and_then(|v| v.as_str())
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(|s| s.to_string());
                    let role = member_info
                        .get("member_role")
                        .or_else(|| member_info.get("role"))
                        .and_then(|v| v.as_str())
                        .filter(|s| !s.is_empty())
                        .map(|s| s.to_string());
                    self.member_cache.lock().insert(
                        key,
                        MemberCacheEntry {
                            username: username.clone(),
                            role: role.clone(),
                            expires_at: Instant::now() + Duration::from_secs(MEMBER_CACHE_TTL_SECS),
                        },
                    );
                    let mut enriched = source.clone();
                    if let Some(nick) = username {
                        enriched.user_name = Some(nick);
                    }
                    if let Some(role_str) = role {
                        enriched.user_role = Self::parse_member_role(Some(&role_str));
                    }
                    Some(enriched)
                }
                Err(_) => {
                    // 负缓存：失败短缓存，避免失败风暴
                    self.member_cache.lock().insert(
                        key,
                        MemberCacheEntry {
                            username: None,
                            role: None,
                            expires_at: Instant::now()
                                + Duration::from_secs(MEMBER_CACHE_NEGATIVE_TTL_SECS),
                        },
                    );
                    None
                }
            }
        } else {
            None
        }
    }
}

impl Default for QqAdapter {
    fn default() -> Self {
        Self::new()
    }
}

// ── 单元测试 ──

#[cfg(test)]
mod tests {
    use super::*;

    /// 平台无关的生命周期契约（init 幂等、disconnect 幂等、健康语义、
    /// 状态摘要一致性等）统一由 adapter-kit 的 conformance 套件覆盖。
    #[tokio::test]
    async fn conformance() {
        easybot_adapter_kit::conformance::run_all(
            || Box::new(QqAdapter::new()),
            easybot_adapter_kit::conformance::sample_config_with_extra(
                serde_json::json!({"app_id": "102000000"}),
            ),
        )
        .await;
    }

    #[tokio::test]
    async fn edit_message_uses_bot_locale() {
        use easybot_core::types::message::{EditMessageParams, OutboundMessage};

        let mut adapter = QqAdapter::new();
        let mut config = easybot_adapter_kit::conformance::sample_config_with_extra(
            serde_json::json!({"app_id": "102000000", "locale": "en-US"}),
        );
        config.token = Some("dummy-client-secret".into());
        adapter.init(config).await.unwrap();
        adapter
            .chat_types
            .lock()
            .insert("group-1".to_string(), ChatType::Group);

        let params = EditMessageParams {
            chat_id: "group-1".to_string(),
            message_id: "msg-1".to_string(),
            message: OutboundMessage {
                text: "hi".to_string(),
                parse_mode: Default::default(),
            },
            keyboard: None,
        };
        let result = adapter.edit_message(params).await.unwrap();
        assert!(!result.success);
        let error = result.error.unwrap_or_default();
        assert!(
            error.contains("does not support editing messages"),
            "expected English error, got: {error}"
        );
        assert!(
            error.contains("group chat"),
            "expected localized label, got: {error}"
        );

        // 默认（未配置 locale）走中文
        let mut zh = QqAdapter::new();
        let mut zh_config = easybot_adapter_kit::conformance::sample_config_with_extra(
            serde_json::json!({"app_id": "102000000"}),
        );
        zh_config.token = Some("dummy-client-secret".into());
        zh.init(zh_config).await.unwrap();
        zh.chat_types
            .lock()
            .insert("group-1".to_string(), ChatType::Group);
        let params = EditMessageParams {
            chat_id: "group-1".to_string(),
            message_id: "msg-1".to_string(),
            message: OutboundMessage {
                text: "hi".to_string(),
                parse_mode: Default::default(),
            },
            keyboard: None,
        };
        let error = zh
            .edit_message(params)
            .await
            .unwrap()
            .error
            .unwrap_or_default();
        assert!(
            error.contains("群聊"),
            "default locale should be zh-CN: {error}"
        );
    }

    /// 回归：`bots.yaml` 里 `extra.app_id` 写成**裸数字**（QQ AppID 就是纯数字，
    /// YAML 会解析成 number）时，init 不能判为"未配置"。
    #[tokio::test]
    async fn numeric_app_id_in_extra_is_accepted() {
        let mut adapter = QqAdapter::new();
        let mut config = easybot_adapter_kit::conformance::sample_config_with_extra(
            serde_json::json!({"app_id": 102000000_u64}),
        );
        config.token = Some("dummy-client-secret".into());
        let result = adapter.init(config).await.expect("init should not error");
        assert!(
            result.ok,
            "numeric app_id must be accepted: {:?}",
            result.error
        );
    }

    #[test]
    fn test_create_adapter() {
        let adapter = QqAdapter::new();
        assert_eq!(adapter.platform_name(), "qq");
        assert_eq!(adapter.state(), AdapterState::Created);
    }

    #[test]
    fn test_display_name() {
        let adapter = QqAdapter::new();
        assert_eq!(adapter.display_name(), "QQ");
    }

    #[test]
    fn test_default() {
        let adapter = QqAdapter::default();
        assert_eq!(adapter.platform_name(), "qq");
    }

    #[test]
    fn test_def_state_created() {
        let adapter = QqAdapter::new();
        assert_eq!(adapter.state(), AdapterState::Created);
    }

    #[tokio::test]
    async fn test_runtime_config_after_init() {
        let mut adapter = QqAdapter::new();
        adapter
            .init(AdapterConfig {
                enabled: Some(true),
                token: Some("secret".to_string()),
                api_key: None,
                base_url: None,
                extra: serde_json::json!({"app_id": "123"}),
            })
            .await
            .unwrap();
        let r = adapter.runtime_config();
        assert!(r.enabled);
        assert!(r.token_configured);
    }

    #[tokio::test]
    async fn test_send_before_connect() {
        let adapter = QqAdapter::new();
        let result = adapter
            .send(SendTextParams {
                chat_id: "123".to_string(),
                message: OutboundMessage {
                    text: "hello".to_string(),
                    parse_mode: ParseMode::None,
                },
                reply_to: None,
                metadata: None,
            })
            .await
            .unwrap();
        assert!(!result.success);
    }

    #[tokio::test]
    async fn test_get_chat_info_uninitialized() {
        let adapter = QqAdapter::new();
        let result = adapter.get_chat_info("123").await;
        assert!(result.is_err(), "Expected error when not initialized");
    }

    #[test]
    fn test_mime_to_file_type() {
        // 图片/视频保持原映射；audio → 3(voice)；其余 → 4(file)
        assert_eq!(mime_to_file_type("image/png"), 1);
        assert_eq!(mime_to_file_type("image/jpeg"), 1);
        assert_eq!(mime_to_file_type("video/mp4"), 2);
        assert_eq!(mime_to_file_type("audio/mpeg"), 3);
        assert_eq!(mime_to_file_type("audio/ogg"), 3);
        assert_eq!(mime_to_file_type("application/pdf"), 4);
        assert_eq!(mime_to_file_type("application/octet-stream"), 4);
        assert_eq!(mime_to_file_type("text/plain"), 4);
        assert_eq!(mime_to_file_type("application/zip"), 4);
        // 大小写不敏感
        assert_eq!(mime_to_file_type("IMAGE/JPEG"), 1);
    }

    #[test]
    fn test_chat_type_cache_lru_eviction() {
        let mut cache = ChatTypeCache::new(3);
        cache.insert("a".to_string(), ChatType::Dm);
        cache.insert("b".to_string(), ChatType::Group);
        cache.insert("c".to_string(), ChatType::Channel);
        assert_eq!(cache.len(), 3);

        // 超限：仅逐出最旧条目 a，保留其余路由知识
        cache.insert("d".to_string(), ChatType::Dm);
        assert_eq!(cache.len(), 3);
        assert_eq!(cache.get("a"), None);
        assert_eq!(cache.get("b"), Some(ChatType::Group));
        assert_eq!(cache.get("c"), Some(ChatType::Channel));
        assert_eq!(cache.get("d"), Some(ChatType::Dm));

        // LRU：更新已存在条目时移到队尾（b 变为最近活跃）
        cache.insert("b".to_string(), ChatType::Dm);
        cache.insert("e".to_string(), ChatType::Group);
        // 顺序: c, d, b, e → 逐出 c
        assert_eq!(cache.len(), 3);
        assert_eq!(cache.get("c"), None);
        assert_eq!(cache.get("b"), Some(ChatType::Dm));
        assert_eq!(cache.get("d"), Some(ChatType::Dm));
        assert_eq!(cache.get("e"), Some(ChatType::Group));
    }

    #[tokio::test]
    async fn test_init_missing_config() {
        let mut adapter = QqAdapter::new();
        let r = adapter
            .init(AdapterConfig {
                enabled: Some(true),
                token: None,
                api_key: None,
                extra: serde_json::json!({}),
                base_url: None,
            })
            .await
            .unwrap();
        assert!(!r.ok);
    }

    #[tokio::test]
    async fn test_init_valid_config() {
        let mut adapter = QqAdapter::new();
        let r = adapter
            .init(AdapterConfig {
                enabled: Some(true),
                token: Some("tk".into()),
                api_key: None,
                base_url: None,
                extra: serde_json::json!({"app_id": "123"}),
            })
            .await
            .unwrap();
        assert!(r.ok);
    }

    #[test]
    fn test_token_store_new_needs_refresh() {
        let store = QqTokenStore::new("app123".into(), "secret".into(), QQ_AUTH_API.to_string());
        // 新创建的 store 还没有 token，需要 refresh
        assert!(store.needs_refresh());
    }

    #[test]
    fn test_token_store_clone() {
        let store = QqTokenStore::new("app123".into(), "secret".into(), QQ_AUTH_API.to_string());
        let cloned = store.clone();
        // 两个实例共享同一个 CachedTokenStore 状态
        assert!(store.needs_refresh());
        assert!(cloned.needs_refresh());
    }

    // ── Gateway dispatch 测试 ──

    #[tokio::test]
    async fn test_handle_dispatch_at_message() {
        let event_bus = Arc::new(EventBus::new());
        let mut rx = event_bus.subscribe(event_types::MESSAGE_INBOUND);
        let messages_in = AtomicU64::new(0);

        let data = serde_json::json!({
            "id": "msg001",
            "channel_id": "ch123",
            "guild_id": "guild456",
            "content": "Hello from QQ channel",
            "author": {"id": "user_001", "username": "TestUser", "bot": false},
            "timestamp": "2026-06-01T12:00:00+00:00"
        });
        let payload = GatewayPayload {
            op: 0,
            d: Some(data),
            s: Some(100),
            t: Some("AT_MESSAGE_CREATE".to_string()),
        };

        QqAdapter::handle_dispatch(
            "AT_MESSAGE_CREATE",
            &payload,
            &event_bus,
            "bot_id_001",
            &messages_in,
            &Arc::new(Mutex::new(ChatTypeCache::new(CHAT_TYPE_CACHE_LIMIT))),
            None,
        )
        .await;

        let event = rx.try_recv().ok();
        assert!(
            event.is_some(),
            "Expected MESSAGE_INBOUND event for AT_MESSAGE_CREATE"
        );
        if let Some(e) = event {
            assert_eq!(e.event_type, "message.inbound");
            assert_eq!(e.source, "qq");
            assert_eq!(e.data["chat_type"], "Channel");
        }
        assert_eq!(messages_in.load(Ordering::Relaxed), 1);
    }

    #[tokio::test]
    async fn test_handle_dispatch_group_at() {
        let event_bus = Arc::new(EventBus::new());
        let mut rx = event_bus.subscribe(event_types::MESSAGE_INBOUND);
        let messages_in = AtomicU64::new(0);

        let data = serde_json::json!({
            "id": "gmsg001",
            "group_openid": "GROUP_OPENID_001",
            "content": "@bot hello group",
            "author": {"member_openid": "MEMBER_001", "member_role": "admin", "username": "小明"},
            "timestamp": "2026-06-01T12:00:00+00:00"
        });
        let payload = GatewayPayload {
            op: 0,
            d: Some(data),
            s: Some(101),
            t: Some("GROUP_AT_MESSAGE_CREATE".to_string()),
        };

        QqAdapter::handle_dispatch(
            "GROUP_AT_MESSAGE_CREATE",
            &payload,
            &event_bus,
            "bot_id",
            &messages_in,
            &Arc::new(Mutex::new(ChatTypeCache::new(CHAT_TYPE_CACHE_LIMIT))),
            None,
        )
        .await;

        let event = rx.try_recv().ok();
        assert!(
            event.is_some(),
            "Expected MESSAGE_INBOUND for group message"
        );
        if let Some(e) = event {
            assert_eq!(e.data["chat_type"], "Group");
            assert_eq!(e.data["chat_id"], "GROUP_OPENID_001");
            // author.username 群昵称应作为 sender.name 展示
            assert_eq!(e.data["sender"]["name"], "小明");
        }
        assert_eq!(messages_in.load(Ordering::Relaxed), 1);
    }

    #[tokio::test]
    async fn test_handle_dispatch_group_message_create_mentioned() {
        let event_bus = Arc::new(EventBus::new());
        let mut rx = event_bus.subscribe(event_types::MESSAGE_INBOUND);
        let messages_in = AtomicU64::new(0);

        // 2026 新版全量群消息，其中 @了机器人
        let data = serde_json::json!({
            "id": "ROBOT1.0_gmsg001",
            "group_openid": "GROUP_OPENID_NEW001",
            "content": "@bot hello everyone",
            "author": {"member_openid": "MEMBER_002", "username": "小红"},
            "timestamp": "2026-06-01T12:00:00+00:00",
            "mentions": [
                {"is_you": true, "scope": "single", "username": "EasyBot"}
            ],
            "message_scene": {"source": "default", "ext": ["msg_idx=REFIDX_001"]},
            "message_type": 0
        });
        let payload = GatewayPayload {
            op: 0,
            d: Some(data),
            s: Some(200),
            t: Some("GROUP_MESSAGE_CREATE".to_string()),
        };

        QqAdapter::handle_dispatch(
            "GROUP_MESSAGE_CREATE",
            &payload,
            &event_bus,
            "bot_id",
            &messages_in,
            &Arc::new(Mutex::new(ChatTypeCache::new(CHAT_TYPE_CACHE_LIMIT))),
            None,
        )
        .await;

        let event = rx.try_recv().ok();
        assert!(
            event.is_some(),
            "Expected MESSAGE_INBOUND for GROUP_MESSAGE_CREATE"
        );
        if let Some(e) = event {
            assert_eq!(e.data["chat_type"], "Group");
            assert_eq!(e.data["chat_id"], "GROUP_OPENID_NEW001");
            assert_eq!(e.data["mentioned"], true);
            // metadata contains mentions info
            assert!(e.data["mentions"].is_array());
            // 群昵称作为 sender.name 展示
            assert_eq!(e.data["sender"]["name"], "小红");
        }
        assert_eq!(messages_in.load(Ordering::Relaxed), 1);
    }

    #[tokio::test]
    async fn test_handle_dispatch_group_message_create_not_mentioned() {
        let event_bus = Arc::new(EventBus::new());
        let mut rx = event_bus.subscribe(event_types::MESSAGE_INBOUND);
        let messages_in = AtomicU64::new(0);

        // 2026 新版全量群消息，没有 @机器人
        let data = serde_json::json!({
            "id": "ROBOT1.0_gmsg002",
            "group_openid": "GROUP_OPENID_NEW002",
            "content": "just a regular message",
            // username 为空串时应回退到 member_openid
            "author": {"member_openid": "MEMBER_003", "username": ""},
            "timestamp": "2026-06-01T12:01:00+00:00",
            "mentions": [],
            "message_type": 0
        });
        let payload = GatewayPayload {
            op: 0,
            d: Some(data),
            s: Some(201),
            t: Some("GROUP_MESSAGE_CREATE".to_string()),
        };

        QqAdapter::handle_dispatch(
            "GROUP_MESSAGE_CREATE",
            &payload,
            &event_bus,
            "bot_id",
            &messages_in,
            &Arc::new(Mutex::new(ChatTypeCache::new(CHAT_TYPE_CACHE_LIMIT))),
            None,
        )
        .await;

        let event = rx.try_recv().ok();
        assert!(
            event.is_some(),
            "Expected MESSAGE_INBOUND even for non-@ group message"
        );
        if let Some(e) = event {
            assert_eq!(e.data["chat_type"], "Group");
            assert_eq!(e.data["chat_id"], "GROUP_OPENID_NEW002");
            assert_eq!(e.data["mentioned"], false);
            // 空串昵称回退到 member_openid
            assert_eq!(e.data["sender"]["name"], "MEMBER_003");
        }
        assert_eq!(messages_in.load(Ordering::Relaxed), 1);
    }

    #[tokio::test]
    async fn test_handle_dispatch_c2c() {
        let event_bus = Arc::new(EventBus::new());
        let mut rx = event_bus.subscribe(event_types::MESSAGE_INBOUND);
        let messages_in = AtomicU64::new(0);

        let data = serde_json::json!({
            "id": "c2cmsg001",
            "content": "private message hello",
            "author": {"user_openid": "USER_OPENID_001"},
            "timestamp": "2026-06-01T12:00:00+00:00"
        });
        let payload = GatewayPayload {
            op: 0,
            d: Some(data),
            s: Some(102),
            t: Some("C2C_MESSAGE_CREATE".to_string()),
        };

        QqAdapter::handle_dispatch(
            "C2C_MESSAGE_CREATE",
            &payload,
            &event_bus,
            "bot_id",
            &messages_in,
            &Arc::new(Mutex::new(ChatTypeCache::new(CHAT_TYPE_CACHE_LIMIT))),
            None,
        )
        .await;

        let event = rx.try_recv().ok();
        assert!(event.is_some(), "Expected MESSAGE_INBOUND for C2C message");
        if let Some(e) = event {
            assert_eq!(e.data["chat_type"], "Dm");
            assert_eq!(e.data["chat_type"], "Dm");
            assert_eq!(e.data["chat_id"], "USER_OPENID_001");
        }
        assert_eq!(messages_in.load(Ordering::Relaxed), 1);
    }

    #[tokio::test]
    async fn test_handle_dispatch_self_filter_channel() {
        let event_bus = Arc::new(EventBus::new());
        let mut rx = event_bus.subscribe(event_types::MESSAGE_INBOUND);
        let messages_in = AtomicU64::new(0);

        let data = serde_json::json!({
            "id": "selfmsg",
            "channel_id": "ch123",
            "content": "I am the bot",
            "author": {"id": "bot_self", "username": "MyBot", "bot": true},
            "timestamp": "2026-06-01T12:00:00+00:00"
        });
        let payload = GatewayPayload {
            op: 0,
            d: Some(data),
            s: Some(103),
            t: Some("AT_MESSAGE_CREATE".to_string()),
        };

        QqAdapter::handle_dispatch(
            "AT_MESSAGE_CREATE",
            &payload,
            &event_bus,
            "bot_self",
            &messages_in,
            &Arc::new(Mutex::new(ChatTypeCache::new(CHAT_TYPE_CACHE_LIMIT))),
            None,
        )
        .await;

        let event = rx.try_recv().ok();
        assert!(event.is_none(), "Self messages should be filtered out");
        assert_eq!(messages_in.load(Ordering::Relaxed), 0);
    }

    #[tokio::test]
    async fn test_handle_dispatch_ignored_event() {
        let event_bus = Arc::new(EventBus::new());
        let mut rx = event_bus.subscribe(event_types::MESSAGE_INBOUND);
        let messages_in = AtomicU64::new(0);

        let data = serde_json::json!({"dummy": true});
        let payload = GatewayPayload {
            op: 0,
            d: Some(data),
            s: Some(104),
            t: Some("MESSAGE_REACTION_UPDATE".to_string()),
        };

        QqAdapter::handle_dispatch(
            "MESSAGE_REACTION_UPDATE",
            &payload,
            &event_bus,
            "bot_id",
            &messages_in,
            &Arc::new(Mutex::new(ChatTypeCache::new(CHAT_TYPE_CACHE_LIMIT))),
            None,
        )
        .await;

        let event = rx.try_recv().ok();
        assert!(event.is_none(), "Unknown event type should not publish");
        assert_eq!(messages_in.load(Ordering::Relaxed), 0);
    }

    #[tokio::test]
    async fn test_handle_dispatch_missing_data() {
        let event_bus = Arc::new(EventBus::new());
        let mut rx = event_bus.subscribe(event_types::MESSAGE_INBOUND);
        let messages_in = AtomicU64::new(0);

        let payload = GatewayPayload::<serde_json::Value> {
            op: 0,
            d: None,
            s: Some(105),
            t: Some("AT_MESSAGE_CREATE".to_string()),
        };

        QqAdapter::handle_dispatch(
            "AT_MESSAGE_CREATE",
            &payload,
            &event_bus,
            "bot_id",
            &messages_in,
            &Arc::new(Mutex::new(ChatTypeCache::new(CHAT_TYPE_CACHE_LIMIT))),
            None,
        )
        .await;

        let event = rx.try_recv().ok();
        assert!(event.is_none(), "Missing data should not publish event");
        assert_eq!(messages_in.load(Ordering::Relaxed), 0);
    }

    #[tokio::test]
    async fn test_handle_dispatch_malformed_data() {
        let event_bus = Arc::new(EventBus::new());
        let mut rx = event_bus.subscribe(event_types::MESSAGE_INBOUND);
        let messages_in = AtomicU64::new(0);

        // missing required fields (author, timestamp)
        let data = serde_json::json!({
            "id": "partial_msg",
            "content": "partial"
        });
        let payload = GatewayPayload {
            op: 0,
            d: Some(data),
            s: Some(106),
            t: Some("AT_MESSAGE_CREATE".to_string()),
        };

        QqAdapter::handle_dispatch(
            "AT_MESSAGE_CREATE",
            &payload,
            &event_bus,
            "bot_id",
            &messages_in,
            &Arc::new(Mutex::new(ChatTypeCache::new(CHAT_TYPE_CACHE_LIMIT))),
            None,
        )
        .await;

        let event = rx.try_recv().ok();
        assert!(event.is_none(), "Malformed data should not publish event");
        assert_eq!(messages_in.load(Ordering::Relaxed), 0);
    }

    #[tokio::test]
    async fn test_handle_dispatch_c2c_self_not_filtered() {
        // C2C 和 group 消息没有 bot 字段，无法通过 id 过滤自身
        // 验证即使 bot_id 出现在 user_openid 中，消息仍被处理
        let event_bus = Arc::new(EventBus::new());
        let mut rx = event_bus.subscribe(event_types::MESSAGE_INBOUND);
        let messages_in = AtomicU64::new(0);

        let data = serde_json::json!({
            "id": "c2c_self",
            "content": "hello from self",
            "author": {"user_openid": "bot_self"},
            "timestamp": "2026-06-01T12:00:00+00:00"
        });
        let payload = GatewayPayload {
            op: 0,
            d: Some(data),
            s: Some(107),
            t: Some("C2C_MESSAGE_CREATE".to_string()),
        };

        QqAdapter::handle_dispatch(
            "C2C_MESSAGE_CREATE",
            &payload,
            &event_bus,
            "bot_self",
            &messages_in,
            &Arc::new(Mutex::new(ChatTypeCache::new(CHAT_TYPE_CACHE_LIMIT))),
            None,
        )
        .await;

        let event = rx.try_recv().ok();
        // C2C 没有 bot 字段，不会被过滤
        assert!(event.is_some(), "C2C messages should not be self-filtered");
        assert_eq!(messages_in.load(Ordering::Relaxed), 1);
    }
}
