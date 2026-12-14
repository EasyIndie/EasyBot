#![allow(missing_docs)]

//! 个人微信 (WeChat) 平台适配器
//!
//! 使用腾讯官方 iLink Bot API 实现个人微信消息收发。
//! 协议文档：https://ilinkai.weixin.qq.com
//!
//! 凭据文件：`~/.easybot/.wechat-credentials.json`（扫码登录后自动保存，避免重复扫码）
//!
//! # 配置
//! ```yaml
//! wechat:
//!   enabled: true
//!   # 可选：预填凭据到配置中（免二次扫码）
//!   extra:
//!     bot_token: "<saved_bot_token>"
//!     ilink_bot_id: "<saved_bot_id>"
//!     ilink_user_id: "<saved_user_id>"
//!     baseurl: "https://ilinkai.weixin.qq.com"
//! ```
//!
//! # 登录流程
//! 首次启动时终端打印 QR 码，微信扫码确认后自动保存凭据到 `~/.easybot/.wechat-credentials.json`。
//! 后续启动会自动读取凭据，无需重复扫码。
//!
//! # 已知限制
//! - 仅支持 DM（一对一聊天），不支持群聊
//! - 不支持 Markdown、贴纸、小程序消息

use std::borrow::Cow;
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;

use async_trait::async_trait;
use easybot_core::bus::EventBus;
use easybot_core::types::adapter::*;
use easybot_core::types::error::GatewayError;
use easybot_core::types::message::*;

mod crypto;
use crypto::{
    ContextTokenEntry, WeChatCredentials, aes_128_ecb_encrypt, aes_padded_size, base64_encode_uin,
    build_cdn_upload_url, encode_aes_key_for_api, generate_filekey, load_context_tokens_in,
    load_credentials_from_disk_in, load_sync_buf_in, md5_hex, resolve_media_data,
    save_context_tokens_in, save_credentials_to_disk_in, save_sync_buf_in,
};

/// iLink Bot API 基础 URL
const ILINK_API: &str = "https://ilinkai.weixin.qq.com";

/// iLink Bot API channel 版本号（v2，与官方 openclaw-weixin SDK 保持一致）
const CHANNEL_VERSION: &str = "2.2.0";

/// 长轮询超时（秒）
const LONGPOLL_TIMEOUT: u64 = 35;

/// iLink 媒体类型常量
const MEDIA_TYPE_IMAGE: i32 = 1;
const MEDIA_TYPE_VIDEO: i32 = 2;
const MEDIA_TYPE_FILE: i32 = 3;
const MEDIA_TYPE_VOICE: i32 = 4;

/// iLink 消息项类型常量
const ITEM_TYPE_IMAGE: i32 = 2;
const ITEM_TYPE_VOICE: i32 = 3;
const ITEM_TYPE_FILE: i32 = 4;
const ITEM_TYPE_VIDEO: i32 = 5;

/// CDN 上传基础 URL
const CDN_BASE_URL: &str = "https://novac2c.cdn.weixin.qq.com/c2c";

/// context_token 有效期（毫秒）。iLink 会话凭据约 60-160s 过期，
/// 超过该时长发送时可能被静默拒绝，需降级处理。
const CONTEXT_TOKEN_TTL_MS: i64 = 60_000;

/// context_tokens 映射容量上限（保留最近 N 个聊天的令牌，防无界增长）
const CONTEXT_TOKENS_MAX: usize = 500;

/// session 过期 (-14) 连续次数上限：超过则判定会话彻底失效，
/// 清除凭据触发重新扫码登录（与 401 路径一致），避免永不自愈。
const SESSION_EXPIRED_MAX_CONSECUTIVE: u32 = 3;

/// context_tokens 防抖落盘间隔（秒）：令牌变更先标记脏位，由周期任务合并写盘
const CONTEXT_TOKENS_PERSIST_INTERVAL_SECS: u64 = 10;

// ── iLink API 响应类型 ──

/// QR 码响应
#[derive(Debug, serde::Deserialize)]
#[allow(dead_code)]
struct QrCodeResponse {
    ret: i64,
    errmsg: Option<String>,
    qrcode: Option<String>,
    #[serde(rename = "qrcode_img_content")]
    qrcode_img: Option<String>,
}

/// QR 码状态响应
#[derive(Debug, serde::Deserialize)]
#[allow(dead_code)]
struct QrCodeStatusResponse {
    ret: i64,
    errmsg: Option<String>,
    status: Option<String>,
    #[serde(default)]
    bot_token: Option<String>,
    #[serde(default)]
    ilink_bot_id: Option<String>,
    #[serde(default)]
    ilink_user_id: Option<String>,
    #[serde(default)]
    baseurl: Option<String>,
}

/// 长轮询消息响应（实际 API 无 ret 字段，直接返回数据）
///
/// 注意：session 过期时 API 返回 `{"errcode":-14,"errmsg":"session timeout"}`，
/// 此时 msgs 为空。poll_messages() 需主动检查 errcode，否则会误认为"无消息"循环轮询。
#[derive(Debug, serde::Deserialize)]
struct GetUpdatesResponse {
    #[serde(default)]
    msgs: Vec<WeixinMessage>,
    #[serde(default)]
    get_updates_buf: Option<String>,
    #[serde(default)]
    sync_buf: Option<String>,
    /// API 错误码，0 或缺失表示成功；-14 表示 session 过期
    #[serde(default)]
    errcode: i64,
    /// 外部资料显示部分响应使用 `{"ret":0,"msgs":...}`，与 errcode 双字段容错。
    /// 任一非 0（尤其 -14）都应进入对应错误分支，避免漏判会话过期。
    #[serde(default)]
    ret: i64,
    #[serde(default)]
    errmsg: Option<String>,
}

/// 微信消息（iLink Bot API 实际格式）
#[derive(Debug, serde::Deserialize)]
#[allow(dead_code)]
struct WeixinMessage {
    /// 消息 ID 可能为整数或字符串（不同版本格式不一致），与发送响应同一 flexible 反序列化
    #[serde(default, deserialize_with = "deserialize_flexible_id")]
    message_id: Option<String>,
    #[serde(default)]
    from_user_id: String,
    #[serde(default)]
    to_user_id: String,
    #[serde(default)]
    message_type: i64,
    #[serde(default)]
    create_time_ms: i64,
    #[serde(default)]
    item_list: Vec<WeixinMessageItem>,
    #[serde(default)]
    session_id: String,
    #[serde(default)]
    group_id: String,
    /// 消息上下文令牌（回复时必须回传）
    #[serde(default)]
    context_token: Option<String>,
}

/// 消息内容项
#[derive(Debug, serde::Deserialize)]
struct WeixinMessageItem {
    #[serde(rename = "type")]
    item_type: i64,
    #[serde(default)]
    text_item: Option<WeixinTextItem>,
    #[serde(default)]
    image_item: Option<WeixinImageItem>,
    #[serde(default)]
    file_item: Option<WeixinFileItem>,
    /// 语音项（item_type = 3），未定义时 serde 默认忽略，避免入站语音被掏空
    #[serde(default)]
    voice_item: Option<WeixinVoiceItem>,
    /// 视频项（item_type = 5）
    #[serde(default)]
    video_item: Option<WeixinVideoItem>,
}

#[derive(Debug, serde::Deserialize)]
struct WeixinTextItem {
    text: String,
}

#[derive(Debug, serde::Deserialize)]
#[allow(dead_code)]
struct WeixinImageItem {
    #[serde(default)]
    md5sum: Option<String>,
    #[serde(default)]
    file_size: Option<i64>,
    #[serde(default)]
    file_name: Option<String>,
    #[serde(default)]
    aes_key: Option<String>,
    #[serde(default)]
    file_url: Option<String>,
    #[serde(default)]
    height: Option<i64>,
    #[serde(default)]
    width: Option<i64>,
}

#[derive(Debug, serde::Deserialize)]
#[allow(dead_code)]
struct WeixinFileItem {
    #[serde(default)]
    md5sum: Option<String>,
    #[serde(default)]
    file_size: Option<i64>,
    #[serde(default)]
    file_name: Option<String>,
    #[serde(default)]
    aes_key: Option<String>,
    #[serde(default)]
    file_url: Option<String>,
}

/// 语音消息项（item_type = 3）
#[derive(Debug, serde::Deserialize)]
#[allow(dead_code)]
struct WeixinVoiceItem {
    #[serde(default)]
    md5sum: Option<String>,
    #[serde(default)]
    file_size: Option<i64>,
    #[serde(default)]
    file_url: Option<String>,
    #[serde(default)]
    aes_key: Option<String>,
    #[serde(default)]
    play_length: Option<i64>,
    /// 语音转写文本（如 API 已提供，放入 MediaAttachment.caption）
    #[serde(default)]
    text: Option<String>,
}

/// 视频消息项（item_type = 5）
#[derive(Debug, serde::Deserialize)]
#[allow(dead_code)]
struct WeixinVideoItem {
    #[serde(default)]
    md5sum: Option<String>,
    #[serde(default)]
    file_size: Option<i64>,
    #[serde(default)]
    file_name: Option<String>,
    #[serde(default)]
    file_url: Option<String>,
    #[serde(default)]
    aes_key: Option<String>,
    #[serde(default)]
    video_size: Option<i64>,
    #[serde(default)]
    play_length: Option<i64>,
    #[serde(default)]
    height: Option<i64>,
    #[serde(default)]
    width: Option<i64>,
}

/// 发送消息响应
///
/// iLink send API 可能返回空的 {}，或包含 ret/errmsg（错误时），
/// 或包含 message_id/seq（成功时）。
/// message_id 可能为整数或字符串，使用自定义反序列化器兼容两种格式。
#[derive(Debug, serde::Deserialize)]
#[allow(dead_code)]
struct SendMessageResponse {
    #[serde(default)]
    ret: Option<i64>,
    #[serde(default)]
    errmsg: Option<String>,
    #[serde(default, deserialize_with = "deserialize_flexible_id")]
    message_id: Option<String>,
    #[serde(default)]
    msg_id: Option<i64>,
    #[serde(default)]
    local_id: Option<String>,
    #[serde(default)]
    msg_id_str: Option<String>,
    #[serde(default)]
    seq: Option<i64>,
}

/// 反序列化可能为整数或字符串的 message_id 字段。
/// iLink API 在不同版本中返回格式不一致（v1 返回字符串，v2 返回整数）。
fn deserialize_flexible_id<'de, D>(deserializer: D) -> Result<Option<String>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    use serde::Deserialize as _;
    use serde::de::Error;
    let value: Option<serde_json::Value> = Option::deserialize(deserializer)?;
    match value {
        None => Ok(None),
        Some(serde_json::Value::String(s)) => Ok(Some(s)),
        Some(serde_json::Value::Number(n)) => Ok(Some(n.to_string())),
        Some(v) => Err(Error::custom(format!(
            "expected string or number for message_id, got {}",
            v
        ))),
    }
}

/// Upload URL 响应
#[derive(Debug, serde::Deserialize)]
#[allow(dead_code)]
struct UploadUrlResponse {
    #[serde(default)]
    ret: i64,
    #[serde(default)]
    errmsg: Option<String>,
    #[serde(default)]
    upload_param: Option<String>,
    #[serde(default)]
    upload_full_url: Option<String>,
}

// ── 适配器 ──

/// 长轮询单次调查结果
#[derive(Debug)]
enum PollOutcome {
    /// HTTP 超时，无消息
    Timeout,
    /// 收到消息，包含新游标和消息列表
    Messages(String, Vec<WeixinMessage>),
    /// API 返回 errcode=-14，会话过期（暂停后重试，凭据依然有效）
    SessionExpired(String),
    /// bot_token 已过期/无效（HTTP 401 或 API 返回 ret 表示凭据失效）
    /// 需要清除凭据并触发重新扫码登录
    TokenExpired(String),
}

/// 个人微信适配器
pub struct WeChatAdapter {
    platform_name: String,
    /// 宿主注入的实例身份（RFC-0002）：路由身份 id + 实例级数据目录。
    /// `None` 表示单实例/旧路径，事件里不带 `bot_id`（回退为 platform）。
    instance: Option<AdapterInstance>,
    /// 实例级数据目录（凭据/游标/context_tokens 的落盘位置）。
    /// `None` 时回退旧布局 `{config_root}/wechat`（单实例/直接使用适配器）。
    data_dir: Option<std::path::PathBuf>,
    display_name: String,
    config: Option<AdapterConfig>,
    state: AdapterState,
    bot_info: Option<BotInfo>,
    capabilities: Vec<Capability>,
    messages_in: AtomicU64,
    messages_out: AtomicU64,
    errors: AtomicU64,
    event_bus: Option<Arc<EventBus>>,
    http_client: std::sync::OnceLock<reqwest::Client>,
    cdn_client: std::sync::OnceLock<reqwest::Client>,
    /// iLink Bot Token（登录后获取）
    bot_token: tokio::sync::RwLock<Option<String>>,
    /// 长轮询游标（持久化到磁盘）
    sync_buf: Arc<tokio::sync::RwLock<String>>,
    /// 取消信号
    cancel_tx: Option<tokio::sync::broadcast::Sender<()>>,
    /// Background liveness heartbeat (updated by the longpoll task)
    heartbeat: Heartbeat,
    /// iLink Bot ID
    ilink_bot_id: tokio::sync::RwLock<Option<String>>,
    /// iLink User ID
    ilink_user_id: tokio::sync::RwLock<Option<String>>,
    /// 每条聊天的上下文令牌（持久化到磁盘，peer_id → 令牌条目）
    context_tokens: Arc<tokio::sync::RwLock<HashMap<String, ContextTokenEntry>>>,
    /// 扫码登录的当前状态（管理后台轮询它来画二维码，用户不用看终端/日志）
    ///
    /// 用同步锁：`PlatformAdapter::login_challenge(&self)` 是同步方法，
    /// tokio 的 `RwLock::try_read()` 在有排队写者时会返回 `WouldBlock`，
    /// 轮询期间容易读到 `None`（表现为「页面上一直没有二维码」）。
    login: Arc<std::sync::RwLock<Option<LoginChallenge>>>,
}

impl WeChatAdapter {
    /// 当前实例的数据目录（多实例隔离；未注入时回退旧布局 `{root}/wechat`）。
    fn instance_data_dir(&self) -> std::path::PathBuf {
        self.data_dir
            .clone()
            .unwrap_or_else(|| crypto::config_root().join("wechat"))
    }

    pub fn new() -> Self {
        Self {
            platform_name: "wechat".to_string(),
            instance: None,
            data_dir: None,
            display_name: "个人微信".to_string(),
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
                    name: CapabilityName::Audio,
                    supported: true,
                    limits: None,
                },
                Capability {
                    name: CapabilityName::Video,
                    supported: true,
                    limits: None,
                },
                Capability {
                    name: CapabilityName::Document,
                    supported: true,
                    limits: None,
                },
            ],
            messages_in: AtomicU64::new(0),
            messages_out: AtomicU64::new(0),
            errors: AtomicU64::new(0),
            event_bus: None,
            http_client: std::sync::OnceLock::new(),
            cdn_client: std::sync::OnceLock::new(),
            bot_token: tokio::sync::RwLock::new(None),
            sync_buf: Arc::new(tokio::sync::RwLock::new(String::new())),
            cancel_tx: None,
            heartbeat: Heartbeat::new(),
            ilink_bot_id: tokio::sync::RwLock::new(None),
            ilink_user_id: tokio::sync::RwLock::new(None),
            context_tokens: Arc::new(tokio::sync::RwLock::new(HashMap::new())),
            login: Arc::new(std::sync::RwLock::new(None)),
        }
    }

    /// 更新扫码状态（供 QR 轮询循环调用）。锁只持有极短时间，不跨 await。
    async fn set_login(&self, challenge: Option<LoginChallenge>) {
        if let Ok(mut guard) = self.login.write() {
            *guard = challenge;
        }
    }

    pub fn set_event_bus(&mut self, event_bus: Arc<EventBus>) {
        self.event_bus = Some(event_bus);
    }

    fn client(&self) -> &reqwest::Client {
        self.http_client.get_or_init(|| {
            reqwest::Client::builder()
                .timeout(Duration::from_secs(60)) // 长轮询需要较长超时
                .build()
                .expect("Failed to create HTTP client")
        })
    }

    /// 返回 CDN 上传专用 HTTP 客户端（HTTP/1.1 + 长超时，延迟初始化并缓存复用）
    fn cdn_http_client(&self) -> &reqwest::Client {
        self.cdn_client.get_or_init(|| {
            reqwest::Client::builder()
                .http1_only()
                .timeout(Duration::from_secs(120))
                .build()
                .expect("Failed to create CDN HTTP client")
        })
    }

    /// 返回 API 基础 URL（支持通过 config.base_url 覆盖）
    fn api_base_url(&self) -> &str {
        self.config
            .as_ref()
            .and_then(|c| c.base_url.as_deref())
            .unwrap_or(ILINK_API)
    }

    /// 构建 iLink API 请求的认证头
    fn auth_headers(&self, token: &str) -> reqwest::header::HeaderMap {
        use reqwest::header;
        let mut headers = header::HeaderMap::new();
        headers.insert(
            header::CONTENT_TYPE,
            header::HeaderValue::from_static("application/json"),
        );
        let auth_value = header::HeaderValue::from_str(&format!("Bearer {}", token))
            .unwrap_or_else(|_| header::HeaderValue::from_static("Bearer invalid"));
        headers.insert(header::AUTHORIZATION, auth_value);
        headers.insert(
            header::HeaderName::from_static("authorizationtype"),
            header::HeaderValue::from_static("ilink_bot_token"),
        );
        // X-WECHAT-UIN：防重放，随机 uint32 base64
        let uin = uuid::Uuid::new_v4().as_u64_pair().0 as u32;
        let uin_value = header::HeaderValue::from_str(&base64_encode_uin(uin))
            .unwrap_or_else(|_| header::HeaderValue::from_static("0"));
        headers.insert(header::HeaderName::from_static("x-wechat-uin"), uin_value);
        headers
    }

    /// 上传媒体文件到 iLink CDN 并返回加密参数
    ///
    /// 完整上传流程：
    /// 1. 获取文件数据（URL 下载或 base64 解码）
    /// 2. 生成随机 AES key + filekey
    /// 3. 调用 getuploadurl 获取 CDN 上传地址
    /// 4. AES-128-ECB 加密文件内容
    /// 5. POST 到 CDN，提取 x-encrypted-param 下载密钥
    /// 6. 返回构建 media item 所需的字段
    async fn upload_media_to_cdn(
        &self,
        media: &MediaAttachment,
        chat_id: &str,
        media_type: i32,
    ) -> Result<serde_json::Value, GatewayError> {
        let token = self.bot_token.read().await.clone().ok_or_else(|| {
            GatewayError::Internal("Not authenticated (no bot_token)".to_string())
        })?;
        let client = self.client();

        // 1. 获取文件数据
        let file_data = resolve_media_data(media, client).await?;

        // 2. 生成 AES key 和 filekey
        let aes_key = uuid::Uuid::new_v4();
        let aes_key_bytes: [u8; 16] = *aes_key.as_bytes();
        let filekey = generate_filekey();

        // 3. 计算元数据
        let rawsize = file_data.len() as u64;
        let rawfilemd5 = md5_hex(&file_data);
        let filesize = aes_padded_size(file_data.len()) as u64;

        // 4. 获取上传 URL
        let upload_url = format!("{}/ilink/bot/getuploadurl", self.api_base_url());

        let aeskey_hex: String = aes_key_bytes.iter().map(|b| format!("{:02x}", b)).collect();

        let upload_req_body = serde_json::json!({
            "base_info": {
                "channel_version": CHANNEL_VERSION
            },
            "filekey": filekey,
            "media_type": media_type,
            "to_user_id": chat_id,
            "rawsize": rawsize,
            "rawfilemd5": rawfilemd5,
            "filesize": filesize,
            "no_need_thumb": true,
            "aeskey": aeskey_hex,
        });

        let raw_resp = client
            .post(&upload_url)
            .headers(self.auth_headers(&token))
            .json(&upload_req_body)
            .send()
            .await
            .map_err(|e| GatewayError::Transient(format!("getuploadurl request failed: {}", e)))?;

        let resp_text = tokio::time::timeout(Duration::from_secs(30), raw_resp.text())
            .await
            .map_err(|_| GatewayError::Internal("getuploadurl read timeout (30s)".to_string()))?
            .map_err(|e| GatewayError::Internal(format!("getuploadurl read failed: {}", e)))?;

        tracing::debug!(
            "WeChat getuploadurl response: {}",
            &resp_text[..resp_text.len().min(500)]
        );

        let upload_resp: UploadUrlResponse = serde_json::from_str(&resp_text).map_err(|e| {
            GatewayError::Internal(format!(
                "getuploadurl parse failed: {} (body: {})",
                e,
                &resp_text[..resp_text.len().min(200)]
            ))
        })?;

        if upload_resp.ret != 0 {
            return Err(GatewayError::Internal(format!(
                "getuploadurl API error (ret={}): {}",
                upload_resp.ret,
                upload_resp.errmsg.unwrap_or_default()
            )));
        }

        // 5. 确定 CDN 上传 URL
        let cdn_url = if let Some(ref full_url) = upload_resp.upload_full_url {
            full_url.clone()
        } else if let Some(ref param) = upload_resp.upload_param {
            build_cdn_upload_url(CDN_BASE_URL, param, &filekey)
        } else {
            return Err(GatewayError::Internal(
                "getuploadurl response missing both upload_full_url and upload_param".to_string(),
            ));
        };

        tracing::debug!(
            "WeChat CDN upload URL: {}...",
            &cdn_url[..cdn_url.len().min(150)]
        );

        // 6. AES-128-ECB 加密文件
        let ciphertext = aes_128_ecb_encrypt(&file_data, &aes_key_bytes);

        tracing::debug!(
            "WeChat media encrypted: raw={} bytes, padded={} bytes",
            file_data.len(),
            ciphertext.len(),
        );

        // 7. 上传到 CDN（使用专用 HTTP/1.1 客户端，避免 HTTP/2 兼容性问题；缓存复用）
        let cdn_client = self.cdn_http_client();

        tracing::debug!(
            "WeChat CDN upload: url_len={}, body_len={}",
            cdn_url.len(),
            ciphertext.len(),
        );

        let cdn_resp = cdn_client
            .post(&cdn_url)
            .header("Content-Type", "application/octet-stream")
            .body(ciphertext.clone())
            .send()
            .await
            .map_err(|e| GatewayError::Transient(format!("CDN upload failed: {}", e)))?;

        let cdn_status = cdn_resp.status();

        // Log all response headers for debugging（脱敏 x-encrypted-param 下载密钥）
        let resp_headers: Vec<String> = cdn_resp
            .headers()
            .iter()
            .map(|(k, v)| {
                if k.as_str().eq_ignore_ascii_case("x-encrypted-param") {
                    format!("{}: [REDACTED]", k)
                } else {
                    format!("{}: {:?}", k, v)
                }
            })
            .collect();
        tracing::debug!(
            "WeChat CDN response: status={}, headers=[{}]",
            cdn_status.as_u16(),
            resp_headers.join(", ")
        );

        if !cdn_status.is_success() {
            let cdn_body =
                match tokio::time::timeout(Duration::from_secs(10), cdn_resp.text()).await {
                    Ok(Ok(body)) => body,
                    _ => String::new(),
                };
            tracing::warn!(
                "WeChat CDN upload failed: status={}, body_len={}",
                cdn_status.as_u16(),
                cdn_body.len()
            );
            return Err(GatewayError::Internal(format!(
                "CDN upload HTTP {}: {}",
                cdn_status.as_u16(),
                &cdn_body[..cdn_body.len().min(200)]
            )));
        }

        let encrypt_query_param = cdn_resp
            .headers()
            .get("x-encrypted-param")
            .and_then(|v| v.to_str().ok())
            .map(|s| s.to_string())
            .ok_or_else(|| {
                GatewayError::Internal(
                    "CDN upload response missing x-encrypted-param header".to_string(),
                )
            })?;

        // 8. 编码 aes_key
        let aes_key_for_api = encode_aes_key_for_api(&aes_key_bytes);

        tracing::info!(
            "WeChat media upload success: type={}, rawsize={}, filekey={}",
            media_type,
            rawsize,
            filekey
        );

        // 9. 构建 media 子对象（各消息类型共用）
        Ok(serde_json::json!({
            "media": {
                "encrypt_query_param": encrypt_query_param,
                "aes_key": aes_key_for_api,
                "encrypt_type": 1,
            },
            "mid_size": ciphertext.len(),
            "rawfilemd5": rawfilemd5,
            "rawsize": rawsize,
        }))
    }

    /// 发送文本消息的低层 HTTP 调用。返回原始解析后的响应。
    /// 由 send() 调用，发送方可在会话过期时剥离 context_token 重试。
    async fn send_text_http(
        &self,
        url: &str,
        token: &str,
        chat_id: &str,
        text: &str,
        context_token: Option<&str>,
    ) -> Result<SendMessageResponse, GatewayError> {
        let client_id = format!(
            "easybot:{}:{}",
            chrono::Utc::now().timestamp_millis(),
            uuid::Uuid::new_v4().as_simple()
        );

        let mut body = serde_json::json!({
            "msg": {
                "from_user_id": "",
                "to_user_id": chat_id,
                "client_id": client_id,
                "message_type": 2,
                "message_state": 2,
                "item_list": [{
                    "type": 1,
                    "text_item": { "text": text }
                }]
            },
            "base_info": { "channel_version": CHANNEL_VERSION }
        });

        if let Some(ct) = context_token {
            body["msg"]["context_token"] = serde_json::Value::String(ct.to_string());
        }

        self.send_http_post(url, token, &body, "send").await
    }

    /// 通用 HTTP POST 调用，包含状态检查和 JSON 解析。
    /// `label` 用于错误信息的区分（如 "send" / "send_media"）。
    async fn send_http_post(
        &self,
        url: &str,
        token: &str,
        body: &serde_json::Value,
        label: &str,
    ) -> Result<SendMessageResponse, GatewayError> {
        let client = self.client();
        let raw_resp = client
            .post(url)
            .headers(self.auth_headers(token))
            .json(body)
            .send()
            .await
            .map_err(|e| GatewayError::Transient(format!("WeChat {} HTTP failed: {}", label, e)))?;

        let status = raw_resp.status();
        let resp_text = raw_resp
            .text()
            .await
            .map_err(|e| GatewayError::Internal(format!("WeChat {} read failed: {}", label, e)))?;

        if !status.is_success() {
            return Err(GatewayError::Internal(format!(
                "WeChat {} HTTP {}: {}",
                label,
                status.as_u16(),
                &resp_text[..resp_text.len().min(200)]
            )));
        }

        serde_json::from_str(&resp_text).map_err(|e| {
            GatewayError::Internal(format!(
                "WeChat {} parse failed: {} (body: {})",
                label,
                e,
                &resp_text[..resp_text.len().min(200)]
            ))
        })
    }

    /// 发送媒体消息的低层 HTTP 调用。返回原始解析后的响应。
    /// 由 send_media() 调用，发送方可在会话过期时剥离 context_token 重试。
    async fn send_media_http(
        &self,
        url: &str,
        token: &str,
        body: serde_json::Value,
    ) -> Result<SendMessageResponse, GatewayError> {
        self.send_http_post(url, token, &body, "send_media").await
    }
}
/// 将 URL 生成为 Unicode 半块字符 QR 码并打印到终端。
///
/// 用户可直接用手机微信扫描终端中的二维码，无需打开浏览器。
/// 如果 QR 生成失败（数据过长等），回退到打印纯文本 URL。
fn display_qr_code_url(url: &str) {
    match qrcode::QrCode::new(url.as_bytes()) {
        Ok(code) => {
            let qr_str = code
                .render::<qrcode::render::unicode::Dense1x2>()
                .dark_color(qrcode::render::unicode::Dense1x2::Dark)
                .light_color(qrcode::render::unicode::Dense1x2::Light)
                .build();
            tracing::info!(
                "请使用手机微信扫描二维码登录（也可在管理后台「Bots」页点该实例的「扫码登录」在网页上扫）"
            );
            println!("\n{}", qr_str);
        }
        Err(e) => {
            tracing::warn!("无法生成二维码 ({}), 请手动打开以下链接:", e);
            println!("\n    {}\n", url);
        }
    }
}

#[async_trait]
impl PlatformAdapter for WeChatAdapter {
    fn login_challenge(&self) -> Option<LoginChallenge> {
        self.login.read().ok().and_then(|guard| guard.clone())
    }

    fn set_instance(&mut self, instance: AdapterInstance) {
        self.data_dir = Some(instance.data_dir.clone());
        // 宿主注入的登录单元格（connect() 期间就能被 /bots/{id}/login 读到）
        self.login = instance.login.clone();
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
        self.config = Some(config);

        // 尝试从配置中恢复凭据
        let extra = self
            .config
            .as_ref()
            .ok_or_else(|| GatewayError::Internal("config not set after init".into()))?
            .extra
            .clone();
        if let Some(token) = extra.get("bot_token").and_then(|v| v.as_str()) {
            *self.bot_token.write().await = Some(token.to_string());
        }
        if let Some(bot_id) = extra.get("ilink_bot_id").and_then(|v| v.as_str()) {
            *self.ilink_bot_id.write().await = Some(bot_id.to_string());
        }
        if let Some(user_id) = extra.get("ilink_user_id").and_then(|v| v.as_str()) {
            *self.ilink_user_id.write().await = Some(user_id.to_string());
        }

        // 如果配置中没有但磁盘上有保存的凭据，自动加载
        let data_dir = self.instance_data_dir();
        if self.bot_token.read().await.is_none()
            && let Some(creds) = load_credentials_from_disk_in(&data_dir)
        {
            tracing::info!("个人微信适配器：从磁盘加载保存的凭据");
            *self.bot_token.write().await = Some(creds.bot_token);
            *self.ilink_bot_id.write().await = Some(creds.ilink_bot_id);
            *self.ilink_user_id.write().await = Some(creds.ilink_user_id);
        }

        // 从磁盘恢复持久化状态（context_tokens 和 sync_buf）
        *self.sync_buf.write().await = load_sync_buf_in(&data_dir);
        *self.context_tokens.write().await = load_context_tokens_in(&data_dir);
        if !self.sync_buf.read().await.is_empty() {
            tracing::info!(
                "个人微信适配器：从磁盘恢复 sync_buf ({} 字节)",
                self.sync_buf.read().await.len()
            );
        }
        let token_count = self.context_tokens.read().await.len();
        if token_count > 0 {
            tracing::info!(
                "个人微信适配器：从磁盘恢复 {} 条聊天上下文令牌",
                token_count
            );
        }

        self.state = AdapterState::Starting;
        Ok(InitResult {
            ok: true,
            error: None,
        })
    }

    async fn connect(&mut self) -> Result<ConnectResult, GatewayError> {
        let client = self.client();

        // 如果没有 bot_token，执行 QR 码登录
        if self.bot_token.read().await.is_none() {
            tracing::info!("个人微信适配器：需要扫码登录");

            let poll_start = std::time::Instant::now();
            const QR_TOTAL_TIMEOUT: Duration = Duration::from_secs(300);
            const POLL_ITERATIONS: u32 = 120;

            // 外层循环：获取 QR 码并轮询，过期/超时时自动刷新
            let (bot_token, ilink_bot_id, ilink_user_id, baseurl) = 'qr_loop: loop {
                // 5 分钟总超时守卫
                if poll_start.elapsed() > QR_TOTAL_TIMEOUT {
                    return Err(GatewayError::Internal(
                        "扫码登录超时（5分钟），请重新启动适配器".to_string(),
                    ));
                }

                // 获取 QR 码
                let qr_url = format!(
                    "{}/ilink/bot/get_bot_qrcode?bot_type=3",
                    self.api_base_url()
                );
                let qr_resp: QrCodeResponse = client
                    .get(&qr_url)
                    .send()
                    .await
                    .map_err(|e| GatewayError::Transient(format!("Failed to get QR code: {}", e)))?
                    .json()
                    .await
                    .map_err(|e| {
                        GatewayError::Internal(format!("Failed to parse QR response: {}", e))
                    })?;

                if qr_resp.ret != 0 {
                    // API 错误，短暂等待后重试
                    tracing::warn!("获取二维码失败 (ret {}), 2 秒后重试...", qr_resp.ret);
                    tokio::time::sleep(Duration::from_secs(2)).await;
                    continue 'qr_loop;
                }

                let qrcode = qr_resp
                    .qrcode
                    .ok_or_else(|| GatewayError::Internal("API 返回的二维码为空".to_string()))?;

                // 发布给管理后台：内容取「可被前端渲染」的那一份（URL 优先）
                let qr_content = qr_resp
                    .qrcode_img
                    .as_deref()
                    .filter(|img| img.starts_with("http"))
                    .map(str::to_string)
                    .unwrap_or_else(|| qrcode.clone());
                self.set_login(Some(LoginChallenge::waiting(qr_content.clone())))
                    .await;

                // 显示 QR 码（URL → 终端 QR；旧格式 → ASCII 直接打印）
                match &qr_resp.qrcode_img {
                    Some(img) if img.starts_with("http://") || img.starts_with("https://") => {
                        display_qr_code_url(img);
                    }
                    Some(img) => {
                        tracing::info!("扫描以下二维码登录个人微信：");
                        println!("\n{}", img);
                    }
                    None => {
                        tracing::debug!("API 未返回二维码图片 (token={})", qrcode);
                    }
                }
                // SECURITY: Log qrcode_token at DEBUG level only — it is a session token
                tracing::debug!(
                    "微信登录 qrcode_token={}，扫码后凭据将自动保存到 ~/.easybot/.wechat-credentials.json",
                    qrcode
                );

                // 轮询扫码状态（每个 QR 码最多 POLL_ITERATIONS 秒）
                let status_url = format!(
                    "{}/ilink/bot/get_qrcode_status?qrcode={}",
                    self.api_base_url(),
                    qrcode
                );
                let mut logged_wait = false;
                let mut logged_scanned = false;

                for _ in 0..POLL_ITERATIONS {
                    // 内层也检查总超时
                    if poll_start.elapsed() > QR_TOTAL_TIMEOUT {
                        self.set_login(Some(
                            LoginChallenge::waiting(qr_content.clone()).with_status(
                                LoginStatus::Failed,
                                Some("扫码登录超时（5 分钟）：点「重新连接」再试一次".to_string()),
                            ),
                        ))
                        .await;
                        return Err(GatewayError::Internal(
                            "扫码登录超时（5分钟），请在管理后台点「修复」重新获取二维码"
                                .to_string(),
                        ));
                    }

                    tokio::time::sleep(Duration::from_secs(1)).await;
                    let status_resp: QrCodeStatusResponse = client
                        .get(&status_url)
                        .send()
                        .await
                        .map_err(|e| {
                            GatewayError::Transient(format!("QR status poll failed: {}", e))
                        })?
                        .json()
                        .await
                        .map_err(|e| {
                            GatewayError::Internal(format!("QR status parse failed: {}", e))
                        })?;

                    match status_resp.status.as_deref() {
                        Some("confirmed") => {
                            self.set_login(Some(
                                LoginChallenge::waiting(qr_content.clone()).with_status(
                                    LoginStatus::Confirmed,
                                    Some("登录成功，凭据已保存".to_string()),
                                ),
                            ))
                            .await;
                            // 成功：手机上确认
                            break 'qr_loop (
                                status_resp.bot_token,
                                status_resp.ilink_bot_id,
                                status_resp.ilink_user_id,
                                status_resp.baseurl,
                            );
                        }
                        Some("scaned") => {
                            if !logged_scanned {
                                tracing::info!("微信已扫码，请在手机上确认");
                                logged_scanned = true;
                            }
                            self.set_login(Some(
                                LoginChallenge::waiting(qr_content.clone()).with_status(
                                    LoginStatus::Scanned,
                                    Some("已扫码，请在手机上确认登��".to_string()),
                                ),
                            ))
                            .await;
                        }
                        Some("wait") | None => {
                            if !logged_wait {
                                tracing::info!("等待扫码...");
                                logged_wait = true;
                            }
                        }
                        Some("expired") => {
                            tracing::info!("二维码已过期，正在刷新...");
                            self.set_login(Some(
                                LoginChallenge::waiting(qr_content.clone()).with_status(
                                    LoginStatus::Expired,
                                    Some("二维码已过期，正在自动刷新".to_string()),
                                ),
                            ))
                            .await;
                            continue 'qr_loop;
                        }
                        other => {
                            tracing::debug!("扫码状态未知: {:?}", other);
                        }
                    }
                }

                // POLL_ITERATIONS 次循环结束仍未确认 — 超时，自动刷新
                tracing::info!("扫码等待超时，正在刷新二维码...");
            };

            // 保存凭据（内存）
            let bot_token = bot_token.ok_or_else(|| {
                GatewayError::Internal("扫码登录失败：未获取到 bot_token".to_string())
            })?;
            *self.bot_token.write().await = Some(bot_token.clone());
            if let Some(id) = ilink_bot_id {
                *self.ilink_bot_id.write().await = Some(id.clone());
            }
            if let Some(uid) = ilink_user_id {
                *self.ilink_user_id.write().await = Some(uid.clone());
            }
            if let Some(ref url) = baseurl {
                tracing::info!("个人微信登录成功，baseurl: {}", url);
            }

            // 持久化凭据到磁盘（下次自动加载）
            let saved_baseurl = baseurl.unwrap_or_else(|| ILINK_API.to_string());
            let creds = WeChatCredentials {
                bot_token: self.bot_token.read().await.clone().unwrap_or_default(),
                ilink_bot_id: self.ilink_bot_id.read().await.clone().unwrap_or_default(),
                ilink_user_id: self.ilink_user_id.read().await.clone().unwrap_or_default(),
                baseurl: saved_baseurl,
            };
            save_credentials_to_disk_in(&self.instance_data_dir(), &creds);

            // 注意：凭据可以持久化到配置文件中，方便下次自动登录
            tracing::info!("个人微信适配器：扫码登录成功");
        }

        // 设置 bot_info
        let bot_id = self
            .ilink_bot_id
            .read()
            .await
            .clone()
            .unwrap_or_else(|| "wechat_bot".to_string());
        self.bot_info = Some(BotInfo {
            name: "个人微信".to_string(),
            username: Some(bot_id.clone()),
            id: bot_id,
        });

        self.state = AdapterState::Connected;
        tracing::info!("个人微信适配器已连接");

        self.heartbeat.record_connection();

        // 启动长轮询消息接收
        if let Some(ref event_bus) = self.event_bus {
            let (cancel_tx, cancel_rx) = tokio::sync::broadcast::channel(1);
            self.cancel_tx = Some(cancel_tx);

            let eb = event_bus.clone();
            let client = self.client().clone();
            let token = self.bot_token.read().await.clone().unwrap_or_default();
            let buf = self.sync_buf.read().await.clone();
            let base_url = self
                .config
                .as_ref()
                .and_then(|c| c.base_url.clone())
                .unwrap_or_else(|| ILINK_API.to_string());

            let ctx_tokens = self.context_tokens.clone();
            let sync_buf = self.sync_buf.clone();
            let hb = self.heartbeat.clone();
            let data_dir = self.instance_data_dir();
            let instance_id = self.instance.as_ref().map(|i| i.id.clone());
            tokio::spawn(async move {
                longpoll_loop(
                    client,
                    token,
                    buf,
                    base_url,
                    eb,
                    cancel_rx,
                    ctx_tokens,
                    sync_buf,
                    hb,
                    data_dir,
                    instance_id,
                )
                .await;
            });
        }

        Ok(ConnectResult::ok(self.bot_info.clone()))
    }

    async fn disconnect(&mut self) -> Result<(), GatewayError> {
        if let Some(cancel_tx) = &self.cancel_tx {
            let _ = cancel_tx.send(());
        }
        self.cancel_tx = None;
        self.state = AdapterState::Stopped;
        tracing::info!("个人微信适配器已断开");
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
                .bot_token
                .try_read()
                .map(|g| g.is_some())
                .unwrap_or(false),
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
        let token = self.bot_token.read().await.clone().ok_or_else(|| {
            GatewayError::Internal("Not authenticated (no bot_token)".to_string())
        })?;
        let url = format!("{}/ilink/bot/sendmessage", self.api_base_url());

        // 查每条聊天的 context_token（持久化）
        let ctx_entry = {
            let tokens = self.context_tokens.read().await;
            tokens.get(&params.chat_id).cloned()
        };
        let ctx_token = ctx_entry.as_ref().map(|e| e.token.clone());
        let ctx_stale = ctx_entry.as_ref().map(context_token_stale).unwrap_or(false);

        tracing::debug!(
            "WeChat send: to_user_id={}, has_ctx={}, text={}",
            params.chat_id,
            ctx_token.is_some(),
            &params.message.text[..params.message.text.len().min(100)]
        );

        // W3: context_token 有效期约 60-160s，长任务后可能已过期。
        // 无刷新端点时保守处理：仍带 token 尝试一次，靠 -14/-2 降级重试兜底；
        // 若 API 返回空响应 {}（静默丢失特征）则让失败可见，不盲目当成功。
        if ctx_stale {
            tracing::warn!(
                "WeChat send: context_token 捕获超过 {}ms，可能已过期（将依赖 -14 降级重试）",
                CONTEXT_TOKEN_TTL_MS
            );
        }

        // 第一次尝试：带 context_token 发送
        let mut used_retry_without_token = false;
        let mut resp = self
            .send_text_http(
                &url,
                &token,
                &params.chat_id,
                &params.message.text,
                ctx_token.as_deref(),
            )
            .await;

        // 如果 response 是 -14（会话过期）且有 context_token，剥离它重试一次
        if let Ok(ref r) = resp
            && (r.ret == Some(-14) || r.ret == Some(-2))
            && ctx_token.is_some()
        {
            tracing::warn!("WeChat send 遇到会话上下文过期 (ret=-14/-2)，剥离 context_token 重试");
            // 清除该聊天的过期 token
            {
                let mut tokens = self.context_tokens.write().await;
                tokens.remove(&params.chat_id);
                let tokens_clone = tokens.clone();
                drop(tokens);
                let dir = self.instance_data_dir();
                tokio::task::spawn_blocking(move || {
                    save_context_tokens_in(&dir, &tokens_clone);
                });
            }
            drop(resp); // 释放 borrow，允许重新赋值
            // 无 token 重试一次（降级模式，iLink 接受无 token 发送）
            used_retry_without_token = true;
            resp = self
                .send_text_http(&url, &token, &params.chat_id, &params.message.text, None)
                .await;
        }

        let resp = match resp {
            Ok(r) => r,
            Err(e) => {
                self.errors.fetch_add(1, Ordering::Relaxed);
                tracing::warn!("WeChat send 失败: {}", e);
                if let Some(bus) = &self.event_bus {
                    bus.publish_send_result(
                        easybot_core::types::event::event_types::MESSAGE_FAILED,
                        "wechat",
                        &params.chat_id,
                        &SendResult::fail(e.to_string(), false),
                    );
                }
                return Err(e);
            }
        };

        // W3（修正）：空响应 {} 是 iLink 文档化的成功响应，无论 token 是否过期都视为成功。
        // 原先的实现把"过期 token + 空 {}"判为失败（retryable=true），但空 {} 表示 API 已
        // 接收发送（与 -14 的 token 失效语义不同），且 CONTEXT_TOKEN_TTL_MS=60s 是保守值、
        // 真实有效期 60-160s——过期窗口内发送的多数消息实际已投递 → 误报失败触发上游重试
        // → 用户收到重复消息。此处仅在 token 过期时打 WARN 提示歧义，不报失败、不触发重试。
        if ctx_stale && !used_retry_without_token {
            let empty_success = resp.message_id.is_none()
                && resp.msg_id_str.is_none()
                && resp.msg_id.is_none()
                && resp.local_id.is_none()
                && resp.seq.is_none()
                && resp.ret.is_none();
            if empty_success {
                tracing::warn!(
                    "WeChat send 返回空响应 {{}} 且 context_token 已过期（TTL={}ms，真实有效期更长）：\
                     空响应按成功处理（iLink 文档语义），若消息实际未到达请人工核对",
                    CONTEXT_TOKEN_TTL_MS,
                );
            }
        }

        // ret 存在且非 0 时报告错误
        if let Some(ret) = resp.ret
            && ret != 0
        {
            self.errors.fetch_add(1, Ordering::Relaxed);
            let err_detail = resp.errmsg.as_deref().unwrap_or("unknown error");
            tracing::warn!("WeChat send API error: ret={}, errmsg={}", ret, err_detail);
            let fail = SendResult::fail(
                format!("WeChat API error (ret={}): {}", ret, err_detail),
                false,
            );
            if let Some(bus) = &self.event_bus {
                bus.publish_send_result(
                    easybot_core::types::event::event_types::MESSAGE_FAILED,
                    "wechat",
                    &params.chat_id,
                    &fail,
                );
            }
            return Ok(fail);
        }

        self.messages_out.fetch_add(1, Ordering::Relaxed);

        let msg_id = resp
            .message_id
            .or(resp.msg_id_str)
            .or(resp.msg_id.map(|id| id.to_string()))
            .or(resp.local_id)
            .or(resp.seq.map(|s| s.to_string()));

        let send_result = SendResult {
            success: true,
            message_id: msg_id,
            timestamp: Some(chrono::Utc::now().timestamp_millis()),
            error: None,
            error_code: None,
            retryable: false,
        };
        if let Some(bus) = &self.event_bus {
            bus.publish_send_result(
                easybot_core::types::event::event_types::MESSAGE_SENT,
                "wechat",
                &params.chat_id,
                &send_result,
            );
        }
        Ok(send_result)
    }

    async fn send_media(&self, params: SendMediaParams) -> Result<SendResult, GatewayError> {
        let token = self.bot_token.read().await.clone().ok_or_else(|| {
            GatewayError::Internal("Not authenticated (no bot_token)".to_string())
        })?;

        // 将 MediaType 映射到 iLink media_type
        let (media_type, item_type) = match params.media.media_type {
            MediaType::Image => (MEDIA_TYPE_IMAGE, ITEM_TYPE_IMAGE),
            MediaType::Video => (MEDIA_TYPE_VIDEO, ITEM_TYPE_VIDEO),
            MediaType::Audio => (MEDIA_TYPE_VOICE, ITEM_TYPE_VOICE),
            MediaType::Document | MediaType::Sticker | MediaType::Animation => {
                (MEDIA_TYPE_FILE, ITEM_TYPE_FILE)
            }
        };

        // 上传到 CDN
        let upload_result = self
            .upload_media_to_cdn(&params.media, &params.chat_id, media_type)
            .await?;

        // 查每条聊天的 context_token（持久化）
        let ctx_entry = {
            let tokens = self.context_tokens.read().await;
            tokens.get(&params.chat_id).cloned()
        };
        let ctx_token = ctx_entry.as_ref().map(|e| e.token.clone());
        let ctx_stale = ctx_entry.as_ref().map(context_token_stale).unwrap_or(false);

        // W3: 与 send() 同理，token 可能已过期。无刷新端点时保守处理，
        // 空响应 {} + 过期 token → 让失败可见，不盲目当成功。
        if ctx_stale {
            tracing::warn!(
                "WeChat send_media: context_token 捕获超过 {}ms，可能已过期（将依赖 -14 降级重试）",
                CONTEXT_TOKEN_TTL_MS
            );
        }

        // 构建消息体
        let url = format!("{}/ilink/bot/sendmessage", self.api_base_url());
        let client_id = format!(
            "easybot:{}:{}",
            chrono::Utc::now().timestamp_millis(),
            uuid::Uuid::new_v4().as_simple()
        );

        // 构建对应类型的 item
        let item = match item_type {
            ITEM_TYPE_IMAGE => {
                let mut img_item = serde_json::json!({
                    "type": ITEM_TYPE_IMAGE,
                    "image_item": {
                        "media": upload_result["media"].clone(),
                        "mid_size": upload_result["mid_size"],
                    }
                });
                if let Some(ref name) = params.media.filename {
                    img_item["image_item"]["file_name"] = serde_json::Value::String(name.clone());
                }
                if let Some(size) = params.media.file_size {
                    img_item["image_item"]["file_size"] = serde_json::json!(size);
                }
                img_item
            }
            ITEM_TYPE_VIDEO => {
                let mut vid_item = serde_json::json!({
                    "type": ITEM_TYPE_VIDEO,
                    "video_item": {
                        "media": upload_result["media"].clone(),
                        "video_size": upload_result["mid_size"],
                        "video_md5": upload_result["rawfilemd5"],
                        "play_length": params.media.duration.unwrap_or(0.0) as i64,
                    }
                });
                if let Some(ref name) = params.media.filename {
                    vid_item["video_item"]["file_name"] = serde_json::Value::String(name.clone());
                }
                vid_item
            }
            ITEM_TYPE_VOICE => {
                serde_json::json!({
                    "type": ITEM_TYPE_VOICE,
                    "voice_item": {
                        "media": upload_result["media"].clone(),
                        "encode_type": 6,
                        "bits_per_sample": 16,
                        "sample_rate": 24000,
                        "playtime": params.media.duration.unwrap_or(0.0) as i64,
                    }
                })
            }
            _ => {
                serde_json::json!({
                    "type": ITEM_TYPE_FILE,
                    "file_item": {
                        "media": upload_result["media"].clone(),
                        "file_name": params.media.filename.as_deref().unwrap_or("file"),
                        "len": upload_result["rawsize"],
                    }
                })
            }
        };

        let mut body = serde_json::json!({
            "msg": {
                "from_user_id": "",
                "to_user_id": params.chat_id,
                "client_id": client_id,
                "message_type": 2,
                "message_state": 2,
                "item_list": [item],
            },
            "base_info": {
                "channel_version": CHANNEL_VERSION
            }
        });

        if let Some(ref ct) = ctx_token {
            body["msg"]["context_token"] = serde_json::Value::String(ct.clone());
        }

        tracing::debug!(
            "WeChat send_media: to_user_id={}, media_type={:?}, filename={:?}",
            params.chat_id,
            params.media.media_type,
            params.media.filename,
        );

        // 第一次尝试：带 context_token 发送
        let mut used_retry_without_token = false;
        let mut resp = self.send_media_http(&url, &token, body.clone()).await;

        // 如果 response 是 -14 或 -2（上下文过期）且有 context_token，剥离它重试一次
        if let Ok(ref r) = resp
            && (r.ret == Some(-14) || r.ret == Some(-2))
            && ctx_token.is_some()
        {
            tracing::warn!(
                "WeChat send_media 遇到会话上下文过期 (ret=-14/-2)，剥离 context_token 重试"
            );
            // 清除该聊天的过期 token
            {
                let mut tokens = self.context_tokens.write().await;
                tokens.remove(&params.chat_id);
                let tokens_clone = tokens.clone();
                drop(tokens);
                let dir = self.instance_data_dir();
                tokio::task::spawn_blocking(move || {
                    save_context_tokens_in(&dir, &tokens_clone);
                });
            }
            // 删除 body 中的 context_token，无 token 重试
            if let Some(obj) = body["msg"].as_object_mut() {
                obj.remove("context_token");
            }
            used_retry_without_token = true;
            drop(resp);
            resp = self.send_media_http(&url, &token, body).await;
        }

        let resp = match resp {
            Ok(r) => r,
            Err(e) => {
                self.errors.fetch_add(1, Ordering::Relaxed);
                tracing::warn!("WeChat send_media 失败: {}", e);
                if let Some(bus) = &self.event_bus {
                    bus.publish_send_result(
                        easybot_core::types::event::event_types::MESSAGE_FAILED,
                        "wechat",
                        &params.chat_id,
                        &SendResult::fail(e.to_string(), false),
                    );
                }
                return Err(e);
            }
        };

        // W3（修正）：同 send()——空响应 {} 按成功处理，过期 token 时仅打 WARN 提示歧义。
        // 误报失败（retryable=true）会让已投递的消息被上游重试 → 用户收到重复消息。
        if ctx_stale && !used_retry_without_token {
            let empty_success = resp.message_id.is_none()
                && resp.msg_id_str.is_none()
                && resp.msg_id.is_none()
                && resp.local_id.is_none()
                && resp.seq.is_none()
                && resp.ret.is_none();
            if empty_success {
                tracing::warn!(
                    "WeChat send_media 返回空响应 {{}} 且 context_token 已过期（TTL={}ms）：\
                     空响应按成功处理（iLink 文档语义），若媒体消息实际未到达请人工核对",
                    CONTEXT_TOKEN_TTL_MS,
                );
            }
        }

        if let Some(ret) = resp.ret
            && ret != 0
        {
            self.errors.fetch_add(1, Ordering::Relaxed);
            let err_detail = resp.errmsg.as_deref().unwrap_or("unknown error");
            tracing::warn!(
                "WeChat send_media API error: ret={}, errmsg={}",
                ret,
                err_detail
            );
            let fail = SendResult::fail(
                format!("WeChat API error (ret={}): {}", ret, err_detail),
                false,
            );
            if let Some(bus) = &self.event_bus {
                bus.publish_send_result(
                    easybot_core::types::event::event_types::MESSAGE_FAILED,
                    "wechat",
                    &params.chat_id,
                    &fail,
                );
            }
            return Ok(fail);
        }

        self.messages_out.fetch_add(1, Ordering::Relaxed);

        let msg_id = resp
            .message_id
            .or(resp.msg_id_str)
            .or(resp.msg_id.map(|id| id.to_string()))
            .or(resp.local_id)
            .or(resp.seq.map(|s| s.to_string()));

        let send_result = SendResult {
            success: true,
            message_id: msg_id,
            timestamp: Some(chrono::Utc::now().timestamp_millis()),
            error: None,
            error_code: None,
            retryable: false,
        };
        if let Some(bus) = &self.event_bus {
            bus.publish_send_result(
                easybot_core::types::event::event_types::MESSAGE_SENT,
                "wechat",
                &params.chat_id,
                &send_result,
            );
        }
        Ok(send_result)
    }

    async fn get_chat_info(&self, chat_id: &str) -> Result<ChatInfo, GatewayError> {
        Ok(ChatInfo {
            chat_id: chat_id.to_string(),
            name: None,
            chat_type: ChatType::Dm, // 个人微信仅支持 DM
            member_count: None,
        })
    }

    async fn list_chats(&self, _filter: Option<ChatFilter>) -> Result<Vec<ChatInfo>, GatewayError> {
        Ok(Vec::new()) // iLink API 不提供会话列表
    }
}

impl Default for WeChatAdapter {
    fn default() -> Self {
        Self::new()
    }
}

// ── 长轮询后台任务 ──

#[allow(clippy::too_many_arguments)]
async fn longpoll_loop(
    client: reqwest::Client,
    token: String,
    initial_buf: String,
    base_url: String,
    event_bus: Arc<EventBus>,
    mut cancel_rx: tokio::sync::broadcast::Receiver<()>,
    context_tokens: Arc<tokio::sync::RwLock<HashMap<String, ContextTokenEntry>>>,
    sync_buf: Arc<tokio::sync::RwLock<String>>,
    heartbeat: Heartbeat,
    data_dir: std::path::PathBuf,
    instance_id: Option<String>,
) {
    let url = format!("{}/ilink/bot/getupdates", base_url);
    let mut buf = initial_buf;
    let mut consecutive_failures: u32 = 0;
    // W5: 单独统计连续 -14 次数，超过上限判定会话彻底失效，清除凭据触发重新扫码
    let mut session_expired_count: u32 = 0;
    // W7: 防抖落盘 — 令牌变更只标记脏位，由周期任务合并写盘，避免每条消息全量重写
    let tokens_dirty = Arc::new(AtomicBool::new(false));
    let mut persist_interval =
        tokio::time::interval(Duration::from_secs(CONTEXT_TOKENS_PERSIST_INTERVAL_SECS));

    loop {
        tokio::select! {
            _ = cancel_rx.recv() => {
                // W7（修正）：停止前落盘最后一批脏 token，避免丢失 stop 前 <10s
                // 捕获的 context_token（此前 cancel 路径直接 break，脏位从不写盘）。
                if tokens_dirty.swap(false, Ordering::Relaxed) {
                    let tokens_snapshot = context_tokens.read().await.clone();
                    let dir = data_dir.clone();
                    tokio::task::spawn_blocking(move || {
                        save_context_tokens_in(&dir, &tokens_snapshot);
                    });
                }
                tracing::info!("个人微信长轮询已停止");
                break;
            }
            _ = persist_interval.tick() => {
                // W7: 防抖合并写入 context_tokens（最多每 10s 全量写一次）
                if tokens_dirty.swap(false, Ordering::Relaxed) {
                    let tokens_snapshot = context_tokens.read().await.clone();
                    let dir = data_dir.clone();
                    tokio::task::spawn_blocking(move || {
                        save_context_tokens_in(&dir, &tokens_snapshot);
                    });
                }
            }
            result = poll_messages(&client, &url, &token, &buf) => {
                match result {
                    Ok(PollOutcome::Messages(new_buf, msgs)) => {
                        heartbeat.beat_success();
                        consecutive_failures = 0;
                        session_expired_count = 0;

                        // 收集用户消息携带的 context_tokens（W1: 非用户消息跳过）。
                        // 只标记脏位，由上面的周期任务合并写盘。
                        for msg in &msgs {
                            if is_user_message(msg)
                                && let Some(ref ct) = msg.context_token
                            {
                                insert_context_token(
                                    &mut *context_tokens.write().await,
                                    msg.from_user_id.clone(),
                                    ct.clone(),
                                );
                                tokens_dirty.store(true, Ordering::Relaxed);
                            }
                        }

                        // 只在新游标有变化时才写 sync_buf
                        if new_buf != buf {
                            buf = new_buf.clone();
                            *sync_buf.write().await = new_buf.clone();
                            let persist_buf = new_buf.clone();
                            let dir = data_dir.clone();
                            tokio::task::spawn_blocking(move || {
                                save_sync_buf_in(&dir, &persist_buf);
                            });
                        }

                        // 处理消息（写 I/O 已移出此循环）
                        for msg in msgs {
                            if let Some(inbound) = convert_message(msg, instance_id.as_deref()) {
                                let event = easybot_core::types::event::GatewayEvent::new(
                                    easybot_core::types::event::event_types::MESSAGE_INBOUND,
                                    "wechat",
                                    serde_json::to_value(&inbound).unwrap_or_default(),
                                );
                                event_bus.publish_inbound(event).await;
                            }
                        }
                    }
                    Ok(PollOutcome::Timeout) => {
                        heartbeat.beat_success();
                        consecutive_failures = 0;
                        session_expired_count = 0;
                    }
                    Ok(PollOutcome::SessionExpired(msg)) => {
                        session_expired_count += 1;
                        if session_expired_count >= SESSION_EXPIRED_MAX_CONSECUTIVE {
                            // W5: 连续多次 -14，说明会话过期后长时间无法自愈（扫码状态丢失等）。
                            // 转 TokenExpired 同等处理：清除凭据，下次启动触发重新扫码登录。
                            tracing::error!(
                                "个人微信连续 {} 次 session 过期 (-14)（消息: {}），判定会话彻底失效，清除凭据触发重新扫码",
                                session_expired_count, msg
                            );
                            crypto::clear_credentials_from_disk_in(&data_dir);
                            break;
                        }
                        tracing::warn!(
                            "WeChat session 过期 (errcode=-14): {} — 暂停 10 分钟后继续轮询 (第 {} 次)",
                            msg, session_expired_count
                        );
                        // 暂停 10 分钟，期间每 60 秒打一次 heartbeat
                        // 防止健康监测误判为断连而触发重连
                        let pause = Duration::from_secs(600);
                        let beat_interval = Duration::from_secs(60);
                        let deadline = tokio::time::Instant::now() + pause;
                        'session_pause: loop {
                            tokio::select! {
                                _ = tokio::time::sleep(beat_interval) => {
                                    heartbeat.beat(); // 保持健康状态，防止健康监测触发重连
                                    if tokio::time::Instant::now() >= deadline {
                                        break 'session_pause;
                                    }
                                }
                                _ = cancel_rx.recv() => {
                                    tracing::info!("暂停期间收到取消信号，退出长轮询");
                                    return;
                                }
                            }
                        }
                        consecutive_failures = 0;
                    }
                    Ok(PollOutcome::TokenExpired(msg)) => {
                        tracing::error!(
                            "个人微信 bot_token 已过期: {} — 清除凭据，下次启动需要重新扫码登录",
                            msg
                        );
                        // 清除磁盘上的过期凭据，防止健康监测自动重连时重复使用
                        // 清除后健康监测会触发 restart → init() 找不到凭据 → connect() 触发新 QR 登录
                        crypto::clear_credentials_from_disk_in(&data_dir);
                        break;
                    }
                    Err(e) => {
                        consecutive_failures += 1;
                        tracing::warn!("个人微信长轮询错误 (第{}次): {}", consecutive_failures, e);

                        // 连续 30 次失败退出循环（约 15-20 分钟），但不清除凭据。
                        // 凭据留在磁盘上，健康监测机制可以自动重连而无需重新扫码。
                        if consecutive_failures >= 30 {
                            tracing::error!(
                                "个人微信长轮询连续失败 {} 次，退出。凭据保留在磁盘上等待健康监测自动重连",
                                consecutive_failures
                            );
                            break;
                        }

                        // 发送心跳告知健康监测器"后台任务仍在运行并重试中"
                        heartbeat.beat();

                        // 指数退避重试（1s→2s→...→30s cap，+jitter）
                        let delay = easybot_core::util::backoff_with_jitter(consecutive_failures);
                        tokio::time::sleep(delay).await;
                    }
                }
            }
        }
    }
}

async fn poll_messages(
    client: &reqwest::Client,
    url: &str,
    token: &str,
    buf: &str,
) -> Result<PollOutcome, GatewayError> {
    let body = serde_json::json!({
        "get_updates_buf": buf,
        "base_info": {
            "channel_version": CHANNEL_VERSION,
        },
    });

    let raw_resp = client
        .post(url)
        .header("Content-Type", "application/json")
        .header("Authorization", format!("Bearer {}", token))
        .header("AuthorizationType", "ilink_bot_token")
        .header(
            "X-Wechat-Uin",
            base64_encode_uin(uuid::Uuid::new_v4().as_u64_pair().0 as u32),
        )
        .json(&body)
        .timeout(Duration::from_secs(LONGPOLL_TIMEOUT + 10))
        .send()
        .await
        .map_err(|e| GatewayError::Transient(format!("Longpoll request failed: {}", e)))?;

    // 检测 bot_token 过期 — iLink API 返回 401 Unauthorized
    if raw_resp.status() == reqwest::StatusCode::UNAUTHORIZED {
        return Ok(PollOutcome::TokenExpired(
            "bot_token 已过期/失效（HTTP 401），需要重新扫码登录".to_string(),
        ));
    }

    let resp_text = raw_resp
        .text()
        .await
        .map_err(|e| GatewayError::Internal(format!("Longpoll read body failed: {}", e)))?;

    tracing::debug!(
        "WeChat poll_messages raw response: {}",
        &resp_text[..resp_text.len().min(500)]
    );

    let resp: GetUpdatesResponse = match serde_json::from_str(&resp_text) {
        Ok(r) => r,
        Err(e) => {
            // W8: 整批解析失败时回退到逐条容错解析——保留成功条目、跳过坏条目，
            // 避免单条畸形消息（如 message_id 类型异常、未知字段类型）拖垮整个长轮询、
            // 游标不推进导致消息积压。
            tracing::warn!("Longpoll 整批解析失败 ({}), 回退逐条容错解析", e);
            parse_getupdates_lenient(&resp_text)
        }
    };

    // W6: errcode 与 ret 双字段容错。外部资料显示部分响应为 `{"ret":0,"msgs":...}`，
    // 只解析 errcode 会漏判会话过期（-14）。
    let api_code = if resp.errcode != 0 {
        resp.errcode
    } else {
        resp.ret
    };
    if api_code != 0 {
        let msg = resp.errmsg.unwrap_or_default();
        if api_code == -14 {
            // -14 表示 session 过期，但 bot_token 本身仍然有效
            // 返回 SessionExpired 信号，由调用方暂停后重试
            return Ok(PollOutcome::SessionExpired(msg));
        }
        // 其他错误码，计入失败计数
        tracing::warn!(
            "WeChat API 返回错误: errcode={}, ret={}, errmsg={}",
            resp.errcode,
            resp.ret,
            msg
        );
        return Err(GatewayError::Internal(format!(
            "WeChat API error: errcode={}, ret={}, errmsg={}",
            resp.errcode, resp.ret, msg
        )));
    }

    let new_buf = resp
        .get_updates_buf
        .or(resp.sync_buf)
        .unwrap_or_else(|| buf.to_string());
    if resp.msgs.is_empty() {
        Ok(PollOutcome::Timeout)
    } else {
        Ok(PollOutcome::Messages(new_buf, resp.msgs))
    }
}

/// 宽松解析 getupdates 响应：整批解析失败时逐条提取有效消息。
///
/// 保留成功条目、跳过坏条目（记录告警），并尽量恢复 errcode/ret/游标，
/// 避免单条畸形消息导致整批丢弃、游标不推进。
fn parse_getupdates_lenient(resp_text: &str) -> GetUpdatesResponse {
    let mut result = GetUpdatesResponse {
        msgs: Vec::new(),
        get_updates_buf: None,
        sync_buf: None,
        errcode: 0,
        ret: 0,
        errmsg: None,
    };
    let root: serde_json::Value = match serde_json::from_str(resp_text) {
        Ok(v) => v,
        Err(_) => return result,
    };
    if let Some(v) = root.get("errcode").and_then(|v| v.as_i64()) {
        result.errcode = v;
    }
    if let Some(v) = root.get("ret").and_then(|v| v.as_i64()) {
        result.ret = v;
    }
    result.errmsg = root
        .get("errmsg")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string());
    result.get_updates_buf = root
        .get("get_updates_buf")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string());
    result.sync_buf = root
        .get("sync_buf")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string());
    if let Some(msgs) = root.get("msgs").and_then(|v| v.as_array()) {
        let mut kept = 0usize;
        let mut dropped = 0usize;
        for m in msgs {
            match serde_json::from_value::<WeixinMessage>(m.clone()) {
                Ok(msg) => {
                    result.msgs.push(msg);
                    kept += 1;
                }
                Err(e) => {
                    dropped += 1;
                    tracing::warn!("getupdates 单条消息解析失败, 跳过: {}", e);
                }
            }
        }
        if dropped > 0 {
            tracing::warn!(
                "getupdates 容错解析: 保留 {} 条, 跳过 {} 条畸形消息",
                kept,
                dropped
            );
        }
    }
    result
}

/// iLink 消息类型：1 = USER（用户消息）。BOT 消息/机器人自身回显为其他值。
/// message_type 缺失时 serde 默认 0，保持容错视为用户消息（不过滤）。
fn is_user_message(msg: &WeixinMessage) -> bool {
    msg.message_type == 1 || msg.message_type == 0
}

/// 判断 context_token 是否已超过有效期（可能已过期）
fn context_token_stale(entry: &ContextTokenEntry) -> bool {
    let now = chrono::Utc::now().timestamp_millis();
    now - entry.captured_at > CONTEXT_TOKEN_TTL_MS
}

/// 插入 context_token 并维持容量上限（超限时逐出捕获时间最早的条目）
fn insert_context_token(
    tokens: &mut HashMap<String, ContextTokenEntry>,
    peer: String,
    token: String,
) {
    tokens.insert(
        peer,
        ContextTokenEntry {
            token,
            captured_at: chrono::Utc::now().timestamp_millis(),
        },
    );
    if tokens.len() > CONTEXT_TOKENS_MAX
        && let Some(oldest) = tokens
            .iter()
            .min_by_key(|(_, e)| e.captured_at)
            .map(|(k, _)| k.clone())
    {
        tokens.remove(&oldest);
    }
}

/// 将 iLink 消息转换为 InboundMessage
fn convert_message(msg: WeixinMessage, instance_id: Option<&str>) -> Option<InboundMessage> {
    // W1: 仅处理用户消息。BOT 消息、机器人自身回显（message_type != 1/0）
    // 不发布为 message.inbound，避免把机器人自己的输出又当输入循环处理。
    if !is_user_message(&msg) {
        return None;
    }

    let is_text_message = msg.item_list.first().map(|i| i.item_type) == Some(1);

    let text = if is_text_message {
        msg.item_list
            .first()
            .and_then(|item| item.text_item.as_ref().map(|t| t.text.clone()))
            .unwrap_or_default()
    } else {
        // 非文本消息（图片/语音/文件/视频）不填充占位文本，
        // 下游通过 msg_type 和 media 字段判断消息类型
        String::new()
    };

    let is_group = !msg.group_id.is_empty();

    let media: Option<Vec<MediaAttachment>> =
        msg.item_list.first().and_then(|item| match item.item_type {
            2 => item.image_item.as_ref().map(|img| {
                vec![MediaAttachment {
                    media_type: MediaType::Image,
                    url: img.file_url.clone(),
                    data: None,
                    mime_type: "image/jpeg".to_string(),
                    filename: img.file_name.clone(),
                    caption: None,
                    thumbnail_url: None,
                    file_size: img.file_size.map(|s| s as u64),
                    duration: None,
                }]
            }),
            4 => item.file_item.as_ref().map(|f| {
                vec![MediaAttachment {
                    media_type: MediaType::Document,
                    url: f.file_url.clone(),
                    data: None,
                    mime_type: "application/octet-stream".to_string(),
                    filename: f.file_name.clone(),
                    caption: None,
                    thumbnail_url: None,
                    file_size: f.file_size.map(|s| s as u64),
                    duration: None,
                }]
            }),
            // W4: 语音（item_type=3）与视频（item_type=5）此前 media 恒为 None，
            // 因为 voice_item/video_item 字段未定义被 serde 忽略。补上提取分支。
            3 => item.voice_item.as_ref().map(|v| {
                vec![MediaAttachment {
                    media_type: MediaType::Audio,
                    url: v.file_url.clone(),
                    data: None,
                    mime_type: "audio/amr".to_string(),
                    filename: None,
                    // 语音转写文本（如 API 已提供）放入 caption
                    caption: v.text.clone(),
                    thumbnail_url: None,
                    file_size: v.file_size.map(|s| s as u64),
                    duration: v.play_length.map(|s| s as f64),
                }]
            }),
            5 => item.video_item.as_ref().map(|v| {
                vec![MediaAttachment {
                    media_type: MediaType::Video,
                    url: v.file_url.clone(),
                    data: None,
                    mime_type: "video/mp4".to_string(),
                    filename: v.file_name.clone(),
                    caption: None,
                    thumbnail_url: None,
                    file_size: v.file_size.map(|s| s as u64),
                    duration: v.play_length.map(|s| s as f64),
                }]
            }),
            _ => None,
        });

    let msg_id = msg.message_id.clone().unwrap_or_default();
    // 修复：群聊时使用 group_id 作为 chat_id
    let chat_id = if is_group {
        msg.group_id.clone()
    } else {
        msg.from_user_id.clone()
    };

    Some(InboundMessage {
        id: msg_id,
        platform: Cow::Borrowed("wechat"),
        bot_id: instance_id.map(str::to_string),
        msg_type: match msg.item_list.first().map(|i| i.item_type) {
            Some(1) => MessageType::Text,
            Some(2) => MessageType::Image,
            Some(3) => MessageType::Audio,
            Some(4) => MessageType::File,
            Some(5) => MessageType::Video,
            _ => MessageType::Unknown,
        },
        text: if is_text_message && !text.is_empty() {
            Some(text)
        } else {
            None
        },
        sender: MessageSender {
            id: msg.from_user_id.clone(),
            name: Some(msg.from_user_id.clone()),
            username: None,
            avatar_url: None,
            is_bot: false,
            role: if is_group {
                Some(SenderRole::Member)
            } else {
                None
            },
            language_code: None,
        },
        recipient: Some(msg.to_user_id),
        chat_id,
        chat_name: None,
        chat_type: if is_group {
            ChatType::Group
        } else {
            ChatType::Dm
        },
        guild_id: None,
        thread_id: None,
        root_id: None,
        timestamp: msg.create_time_ms,
        media,
        command: None,
        callback: None,
        reply_to: None,
        mentions: None,
        mentioned: None,
        // W2: 不把 context_token 写入 metadata —— 它是 iLink 回复所需的实时会话凭据，
        // 写进 metadata 会随消息历史 API / raw_payload 泄漏。token 由 context_tokens
        // 映射单独管理（peer_id → 令牌条目）。
        metadata: Some(
            serde_json::to_string(&serde_json::json!({
                "session_id": msg.session_id,
            }))
            .unwrap_or_default(),
        ),
    })
}

// ── 单元测试 ──

#[cfg(test)]
mod tests {
    use super::crypto::{pkcs7_pad, url_encode_for_cdn};
    use super::*;

    /// 平台无关的生命周期契约（init 幂等、disconnect 幂等、健康语义、
    /// 状态摘要一致性等）统一由 adapter-kit 的 conformance 套件覆盖。
    #[tokio::test]
    async fn conformance() {
        easybot_adapter_kit::conformance::run_all(
            || Box::new(WeChatAdapter::new()),
            easybot_adapter_kit::conformance::sample_config_with_extra(
                serde_json::json!({"bot_token": "conformance-token"}),
            ),
        )
        .await;
    }

    #[test]
    fn test_create_adapter() {
        let adapter = WeChatAdapter::new();
        assert_eq!(adapter.platform_name(), "wechat");
        assert_eq!(adapter.state(), AdapterState::Created);
        assert!(!adapter.capabilities.is_empty());
    }

    #[tokio::test]
    async fn test_init() {
        let mut adapter = WeChatAdapter::new();
        let result = adapter
            .init(AdapterConfig {
                enabled: Some(true),
                token: None,
                api_key: None,
                base_url: None,
                extra: serde_json::json!({}),
            })
            .await
            .unwrap();
        assert!(result.ok);
    }

    #[tokio::test]
    async fn test_init_with_saved_credentials() {
        let mut adapter = WeChatAdapter::new();
        let result = adapter
            .init(AdapterConfig {
                enabled: Some(true),
                token: None,
                api_key: None,
                base_url: None,
                extra: serde_json::json!({
                    "bot_token": "saved_token",
                    "ilink_bot_id": "saved_bot",
                    "ilink_user_id": "saved_user",
                }),
            })
            .await
            .unwrap();
        assert!(result.ok);
        assert_eq!(
            adapter.bot_token.read().await.clone(),
            Some("saved_token".to_string())
        );
    }

    #[test]
    fn test_base64_encode_uin() {
        let encoded = base64_encode_uin(12345);
        assert!(!encoded.is_empty());
    }

    #[test]
    fn test_default() {
        let adapter = WeChatAdapter::default();
        assert_eq!(adapter.platform_name(), "wechat");
    }

    #[test]
    fn test_convert_text_message() {
        let msg = WeixinMessage {
            message_id: Some("12345".to_string()),
            from_user_id: "user@im.wechat".to_string(),
            to_user_id: "bot@im.wechat".to_string(),
            message_type: 1,
            create_time_ms: 1700000000000,
            session_id: "session_abc".to_string(),
            group_id: "".to_string(),
            context_token: None,
            item_list: vec![WeixinMessageItem {
                item_type: 1,
                text_item: Some(WeixinTextItem {
                    text: "你好".to_string(),
                }),
                image_item: None,
                file_item: None,
                voice_item: None,
                video_item: None,
            }],
        };

        let inbound = convert_message(msg, None).unwrap();
        assert_eq!(inbound.id, "12345");
        assert_eq!(inbound.text.as_deref(), Some("你好"));
        assert_eq!(inbound.chat_type, ChatType::Dm);
        assert_eq!(inbound.chat_type, ChatType::Dm);
        assert_eq!(inbound.sender.id, "user@im.wechat");
        assert_eq!(inbound.timestamp, 1700000000000);
        let meta_str = inbound.metadata.unwrap();
        let meta: serde_json::Value = serde_json::from_str(&meta_str).unwrap();
        assert_eq!(
            meta.get("session_id").and_then(|v| v.as_str()),
            Some("session_abc")
        );
        // W2: context_token 不得写入 metadata（会话凭据泄漏）
        assert!(
            meta.get("context_token").is_none(),
            "context_token must not leak into metadata"
        );
    }

    #[test]
    fn test_convert_image_message() {
        let msg = WeixinMessage {
            message_id: Some("67890".to_string()),
            from_user_id: "user@im.wechat".to_string(),
            to_user_id: "bot@im.wechat".to_string(),
            message_type: 1,
            create_time_ms: 1700000000000,
            session_id: "sess2".to_string(),
            group_id: "".to_string(),
            context_token: None,
            item_list: vec![WeixinMessageItem {
                item_type: 2,
                text_item: None,
                image_item: Some(WeixinImageItem {
                    md5sum: Some("abc".to_string()),
                    file_size: Some(1024),
                    file_name: Some("photo.jpg".to_string()),
                    aes_key: None,
                    file_url: Some("https://cdn.url/img".to_string()),
                    height: None,
                    width: None,
                }),
                file_item: None,
                voice_item: None,
                video_item: None,
            }],
        };

        let inbound = convert_message(msg, None).unwrap();
        // 非文本消息不再填充占位文本
        assert!(inbound.text.is_none());
        assert!(inbound.media.is_some());
        let media_type = &inbound.media.as_ref().unwrap().first().unwrap().media_type;
        assert!(
            matches!(media_type, MediaType::Image),
            "expected Image media type, got {:?}",
            media_type
        );
    }

    #[test]
    fn test_convert_file_message() {
        let msg = WeixinMessage {
            message_id: Some("111".to_string()),
            from_user_id: "user@im.wechat".to_string(),
            to_user_id: "bot@im.wechat".to_string(),
            message_type: 1,
            create_time_ms: 1700000000000,
            session_id: "".to_string(),
            group_id: "".to_string(),
            context_token: None,
            item_list: vec![WeixinMessageItem {
                item_type: 4,
                text_item: None,
                image_item: None,
                file_item: Some(WeixinFileItem {
                    md5sum: None,
                    file_size: Some(2048),
                    file_name: Some("report.pdf".to_string()),
                    aes_key: None,
                    file_url: Some("https://cdn.url/file".to_string()),
                }),
                voice_item: None,
                video_item: None,
            }],
        };

        let inbound = convert_message(msg, None).unwrap();
        // 非文本消息 text 应为 None，文件名在 metadata 中
        assert!(inbound.text.is_none());
        assert!(inbound.media.is_some());
        let media = inbound.media.as_ref().unwrap().first().unwrap();
        assert_eq!(media.filename.as_deref(), Some("report.pdf"));
        assert!(
            matches!(media.media_type, MediaType::Document),
            "expected Document media type, got {:?}",
            media.media_type
        );
    }

    #[test]
    fn test_convert_group_message() {
        let msg = WeixinMessage {
            message_id: Some("222".to_string()),
            from_user_id: "member@im.wechat".to_string(),
            to_user_id: "bot@im.wechat".to_string(),
            message_type: 1,
            create_time_ms: 1700000000000,
            session_id: "".to_string(),
            group_id: "group@im.wechat".to_string(),
            context_token: None,
            item_list: vec![WeixinMessageItem {
                item_type: 1,
                text_item: Some(WeixinTextItem {
                    text: "群聊消息".to_string(),
                }),
                image_item: None,
                file_item: None,
                voice_item: None,
                video_item: None,
            }],
        };

        let inbound = convert_message(msg, None).unwrap();
        assert_eq!(inbound.text.as_deref(), Some("群聊消息"));
        assert_eq!(inbound.chat_type, ChatType::Group);
        assert_eq!(inbound.chat_type, ChatType::Group);
    }

    #[tokio::test]
    async fn test_send_before_connect_errors() {
        let adapter = WeChatAdapter::new();
        let result = adapter
            .send(SendTextParams {
                chat_id: "user@im.wechat".to_string(),
                message: OutboundMessage {
                    text: "hi".to_string(),
                    parse_mode: ParseMode::None,
                },
                reply_to: None,
                metadata: None,
            })
            .await;
        assert!(result.is_err());
        assert!(
            result
                .unwrap_err()
                .to_string()
                .contains("Not authenticated")
        );
    }

    #[tokio::test]
    async fn test_runtime_config_after_init() {
        let mut adapter = WeChatAdapter::new();
        adapter
            .init(AdapterConfig {
                enabled: Some(true),
                token: None,
                api_key: None,
                base_url: None,
                extra: serde_json::json!({"bot_token": "test"}),
            })
            .await
            .unwrap();
        let rc = adapter.runtime_config();
        assert!(rc.enabled);
        assert!(rc.token_configured);
    }

    #[tokio::test]
    async fn test_get_chat_info_always_dm() {
        let adapter = WeChatAdapter::new();
        let info = adapter.get_chat_info("user@im.wechat").await.unwrap();
        assert_eq!(info.chat_type, ChatType::Dm);
        assert_eq!(info.chat_id, "user@im.wechat");
    }

    #[tokio::test]
    async fn test_set_event_bus() {
        let bus = Arc::new(EventBus::new());
        let mut adapter = WeChatAdapter::new();
        adapter.set_event_bus(bus.clone());
        assert_eq!(adapter.platform_name(), "wechat");
    }

    #[test]
    fn test_convert_unknown_message_type() {
        let msg = WeixinMessage {
            message_id: Some("1".to_string()),
            from_user_id: "u@im.wx".to_string(),
            to_user_id: "b@im.bot".to_string(),
            message_type: 99,
            create_time_ms: 1000,
            session_id: "".to_string(),
            group_id: "".to_string(),
            context_token: None,
            item_list: vec![],
        };
        // W1: 非用户消息（BOT/自身回显，message_type != 1/0）应被过滤，不发布为 inbound
        assert!(
            convert_message(msg, None).is_none(),
            "non-USER message should be filtered out"
        );
    }

    #[test]
    fn test_convert_empty_item_list() {
        let msg = WeixinMessage {
            message_id: None,
            from_user_id: "u@im.wx".to_string(),
            to_user_id: "b@im.bot".to_string(),
            message_type: 1,
            create_time_ms: 2000,
            session_id: "".to_string(),
            group_id: "".to_string(),
            context_token: None,
            item_list: vec![],
        };
        let inbound = convert_message(msg, None).unwrap();
        assert_eq!(inbound.id, "");
        // 空 item_list 视为非文本消息，text 应为 None
        assert!(inbound.text.is_none());
    }

    /// W1: message_type 缺失（serde default = 0）时应保持容错，不误过滤
    #[test]
    fn test_convert_missing_message_type_tolerated() {
        let msg = WeixinMessage {
            message_id: Some("3".to_string()),
            from_user_id: "u@im.wx".to_string(),
            to_user_id: "b@im.bot".to_string(),
            message_type: 0,
            create_time_ms: 3000,
            session_id: "".to_string(),
            group_id: "".to_string(),
            context_token: None,
            item_list: vec![WeixinMessageItem {
                item_type: 1,
                text_item: Some(WeixinTextItem {
                    text: "缺字段容错".to_string(),
                }),
                image_item: None,
                file_item: None,
                voice_item: None,
                video_item: None,
            }],
        };
        let inbound = convert_message(msg, None).expect("message_type=0 should be tolerated");
        assert_eq!(inbound.text.as_deref(), Some("缺字段容错"));
    }

    /// W4: 入站语音（item_type=3）应提取出 Audio media，不再被掏空
    #[test]
    fn test_convert_voice_message_media() {
        let msg = WeixinMessage {
            message_id: Some("4".to_string()),
            from_user_id: "u@im.wx".to_string(),
            to_user_id: "b@im.bot".to_string(),
            message_type: 1,
            create_time_ms: 4000,
            session_id: "".to_string(),
            group_id: "".to_string(),
            context_token: None,
            item_list: vec![WeixinMessageItem {
                item_type: 3,
                text_item: None,
                image_item: None,
                file_item: None,
                voice_item: Some(WeixinVoiceItem {
                    md5sum: None,
                    file_size: Some(4096),
                    file_url: Some("https://cdn.url/voice.amr".to_string()),
                    aes_key: None,
                    play_length: Some(5),
                    text: Some("语音转写".to_string()),
                }),
                video_item: None,
            }],
        };
        let inbound = convert_message(msg, None).unwrap();
        let media = inbound.media.as_ref().expect("voice should produce media");
        assert!(
            matches!(media[0].media_type, MediaType::Audio),
            "expected Audio media, got {:?}",
            media[0].media_type
        );
        assert_eq!(media[0].file_size, Some(4096));
        // 语音转写文本放入 caption
        assert_eq!(media[0].caption.as_deref(), Some("语音转写"));
    }

    /// W4: 入站视频（item_type=5）应提取出 Video media
    #[test]
    fn test_convert_video_message_media() {
        let msg = WeixinMessage {
            message_id: Some("5".to_string()),
            from_user_id: "u@im.wx".to_string(),
            to_user_id: "b@im.bot".to_string(),
            message_type: 1,
            create_time_ms: 5000,
            session_id: "".to_string(),
            group_id: "".to_string(),
            context_token: None,
            item_list: vec![WeixinMessageItem {
                item_type: 5,
                text_item: None,
                image_item: None,
                file_item: None,
                voice_item: None,
                video_item: Some(WeixinVideoItem {
                    md5sum: None,
                    file_size: Some(8192),
                    file_name: Some("clip.mp4".to_string()),
                    file_url: Some("https://cdn.url/clip.mp4".to_string()),
                    aes_key: None,
                    video_size: Some(8192),
                    play_length: Some(10),
                    height: None,
                    width: None,
                }),
            }],
        };
        let inbound = convert_message(msg, None).unwrap();
        let media = inbound.media.as_ref().expect("video should produce media");
        assert!(
            matches!(media[0].media_type, MediaType::Video),
            "expected Video media, got {:?}",
            media[0].media_type
        );
        assert_eq!(media[0].filename.as_deref(), Some("clip.mp4"));
    }

    #[test]
    fn test_deserialize_weixin_message_from_json() {
        let json = r#"{
            "message_id": 7472251148840494728,
            "from_user_id": "user@im.wechat",
            "to_user_id": "bot@im.bot",
            "message_type": 1,
            "create_time_ms": 1781523501518,
            "item_list": [{
                "type": 1,
                "text_item": { "text": "你好" }
            }]
        }"#;
        let msg: WeixinMessage = serde_json::from_str(json).unwrap();
        assert_eq!(msg.from_user_id, "user@im.wechat");
        assert_eq!(msg.message_type, 1);
        assert_eq!(msg.item_list.len(), 1);
    }

    #[test]
    fn test_deserialize_image_weixin_message() {
        let json = r#"{
            "message_id": 123,
            "from_user_id": "user@im.wechat",
            "to_user_id": "bot@im.bot",
            "message_type": 2,
            "create_time_ms": 1000,
            "item_list": [{
                "type": 2,
                "image_item": {
                    "md5sum": "abc123",
                    "file_size": 2048,
                    "file_name": "photo.jpg",
                    "file_url": "https://cdn.url/photo"
                }
            }]
        }"#;
        let msg: WeixinMessage = serde_json::from_str(json).unwrap();
        assert_eq!(msg.message_type, 2);
        let item = &msg.item_list[0];
        assert!(item.image_item.is_some());
        let img = item.image_item.as_ref().unwrap();
        assert_eq!(img.file_name.as_deref(), Some("photo.jpg"));
        assert_eq!(img.file_size, Some(2048));
    }

    #[test]
    fn test_deserialize_empty_getupdates_response() {
        let json = r#"{"msgs":[],"sync_buf":"CAAY","get_updates_buf":"CgkI"}"#;
        let resp: GetUpdatesResponse = serde_json::from_str(json).unwrap();
        assert!(resp.msgs.is_empty());
        assert_eq!(resp.get_updates_buf.as_deref(), Some("CgkI"));
        assert_eq!(resp.sync_buf.as_deref(), Some("CAAY"));
    }

    /// W6: getupdates 响应使用 ret 字段（{"ret":0,"msgs":...}）时必须正确解析
    #[test]
    fn test_deserialize_getupdates_with_ret_field() {
        let json = r#"{"ret":0,"msgs":[],"get_updates_buf":"CgkI"}"#;
        let resp: GetUpdatesResponse = serde_json::from_str(json).unwrap();
        assert_eq!(resp.ret, 0);
        assert_eq!(resp.errcode, 0);
        // ret 与 errcode 双字段容错：任一非 0 都应进入错误分支
        let json2 = r#"{"ret":-14,"errmsg":"session timeout"}"#;
        let resp2: GetUpdatesResponse = serde_json::from_str(json2).unwrap();
        assert_eq!(resp2.ret, -14);
    }

    /// W10: 入站 message_id 为字符串时也应兼容（flexible 反序列化）
    #[test]
    fn test_deserialize_message_id_as_string() {
        let json = r#"{
            "message_id": "7472251148840494728",
            "from_user_id": "user@im.wechat",
            "to_user_id": "bot@im.bot",
            "message_type": 1,
            "create_time_ms": 1000,
            "item_list": []
        }"#;
        let msg: WeixinMessage = serde_json::from_str(json).unwrap();
        assert_eq!(msg.message_id.as_deref(), Some("7472251148840494728"));
    }

    /// W10: 入站 message_id 为整数时也应兼容
    #[test]
    fn test_deserialize_message_id_as_number() {
        let json = r#"{
            "message_id": 7472251148840494728,
            "from_user_id": "user@im.wechat",
            "to_user_id": "bot@im.bot",
            "message_type": 1,
            "create_time_ms": 1000,
            "item_list": []
        }"#;
        let msg: WeixinMessage = serde_json::from_str(json).unwrap();
        assert_eq!(msg.message_id.as_deref(), Some("7472251148840494728"));
    }

    /// W8: 整批解析失败时回退逐条容错解析，保留有效消息、跳过畸形条目
    #[test]
    fn test_parse_getupdates_lenient_keeps_valid_msgs() {
        let json = r#"{
            "get_updates_buf": "CgkI",
            "msgs": [
                {"message_id": 1, "from_user_id": "a@im.wx", "message_type": 1, "item_list": [{"type": 1, "text_item": {"text": "ok"}}]},
                {"message_id": "bad", "message_type": "not-a-number", "from_user_id": "broken"},
                {"message_id": 3, "from_user_id": "c@im.wx", "message_type": 1, "item_list": [{"type": 1, "text_item": {"text": "hi"}}]}
            ]
        }"#;
        let resp = parse_getupdates_lenient(json);
        // 保留 2 条有效消息，跳过 1 条畸形
        assert_eq!(resp.msgs.len(), 2);
        assert_eq!(resp.get_updates_buf.as_deref(), Some("CgkI"));
    }

    /// W8: 整个响应非 JSON 时返回空结果（调用方按无消息处理，游标不前进但长轮询不崩）
    #[test]
    fn test_parse_getupdates_lenient_non_json() {
        let resp = parse_getupdates_lenient("not json at all");
        assert!(resp.msgs.is_empty());
        assert_eq!(resp.errcode, 0);
        assert_eq!(resp.ret, 0);
    }

    /// W6: -14 出现在 ret 字段时也应判定为会话过期
    #[test]
    fn test_poll_ret_minus14_detected_as_session_expired() {
        let json = r#"{"ret":-14,"errmsg":"session timeout"}"#;
        let resp: GetUpdatesResponse = serde_json::from_str(json).unwrap();
        let api_code = if resp.errcode != 0 {
            resp.errcode
        } else {
            resp.ret
        };
        assert_eq!(api_code, -14);
    }

    /// W7: context_tokens 容量上限生效（超限逐出捕获时间最早的条目）
    #[test]
    fn test_insert_context_token_caps_at_limit() {
        let mut tokens: HashMap<String, ContextTokenEntry> = HashMap::new();
        // 先填满上限：peer0 的 captured_at 最小（最旧）
        for i in 0..CONTEXT_TOKENS_MAX {
            tokens.insert(
                format!("peer{}", i),
                ContextTokenEntry {
                    token: format!("tok{}", i),
                    captured_at: i as i64,
                },
            );
        }
        // 插入第 501 条 → 超限，最旧的 peer0 应被逐出
        insert_context_token(&mut tokens, "overflow".to_string(), "tok-ovf".to_string());
        assert!(tokens.len() <= CONTEXT_TOKENS_MAX, "map must stay bounded");
        assert!(
            !tokens.contains_key("peer0"),
            "oldest entry should be evicted"
        );
        assert!(
            tokens.contains_key("overflow"),
            "new entry should be present"
        );
    }

    /// W3: context_token 过期检测（超过 CONTEXT_TOKEN_TTL_MS 判定过期）
    #[test]
    fn test_context_token_stale_detection() {
        let now = chrono::Utc::now().timestamp_millis();
        let fresh = ContextTokenEntry {
            token: "t".to_string(),
            captured_at: now,
        };
        assert!(!context_token_stale(&fresh));
        let stale = ContextTokenEntry {
            token: "t".to_string(),
            captured_at: now - CONTEXT_TOKEN_TTL_MS - 1,
        };
        assert!(context_token_stale(&stale));
    }

    #[test]
    fn test_credentials_serialization_roundtrip() {
        let creds = WeChatCredentials {
            bot_token: "token123@im.bot:secret".to_string(),
            ilink_bot_id: "bot123@im.bot".to_string(),
            ilink_user_id: "user123@im.wechat".to_string(),
            baseurl: "https://ilinkai.weixin.qq.com".to_string(),
        };
        let json = serde_json::to_string(&creds).unwrap();
        let deserialized: WeChatCredentials = serde_json::from_str(&json).unwrap();
        assert_eq!(deserialized.bot_token, creds.bot_token);
        assert_eq!(deserialized.ilink_bot_id, creds.ilink_bot_id);
        assert_eq!(deserialized.ilink_user_id, creds.ilink_user_id);
        assert_eq!(deserialized.baseurl, creds.baseurl);
    }

    #[test]
    fn test_base64_encode_uin_zero() {
        let encoded = base64_encode_uin(0);
        assert_eq!(encoded, "AAAAAA==");
    }

    #[test]
    fn test_base64_encode_uin_max() {
        let encoded = base64_encode_uin(u32::MAX);
        assert!(!encoded.is_empty());
        assert_eq!(encoded.len(), 8);
    }

    #[tokio::test]
    async fn test_send_media_before_connect_errors() {
        let adapter = WeChatAdapter::new();
        let result = adapter
            .send_media(SendMediaParams {
                chat_id: "user@im.wechat".to_string(),
                media: MediaAttachment {
                    media_type: MediaType::Image,
                    url: Some("https://example.com/img.jpg".to_string()),
                    data: None,
                    mime_type: "image/jpeg".to_string(),
                    filename: Some("test.jpg".to_string()),
                    caption: None,
                    thumbnail_url: None,
                    file_size: Some(1024),
                    duration: None,
                },
                reply_to: None,
                text: None,
            })
            .await;
        assert!(result.is_err());
        assert!(
            result
                .unwrap_err()
                .to_string()
                .contains("Not authenticated")
        );
    }

    // ── AES-128-ECB 加密工具函数测试 ──

    #[test]
    fn test_pkcs7_pad_empty() {
        let data = b"";
        let padded = pkcs7_pad(data, 16);
        assert_eq!(padded.len(), 16);
        assert!(padded.iter().all(|&b| b == 16));
    }

    #[test]
    fn test_pkcs7_pad_exact_block() {
        let data = b"1234567890123456"; // exactly 16 bytes
        let padded = pkcs7_pad(data, 16);
        assert_eq!(padded.len(), 32);
        assert_eq!(&padded[..16], data);
        assert!(padded[16..].iter().all(|&b| b == 16));
    }

    #[test]
    fn test_pkcs7_pad_partial_block() {
        let data = b"hello"; // 5 bytes
        let padded = pkcs7_pad(data, 16);
        assert_eq!(padded.len(), 16);
        assert_eq!(&padded[..5], data);
        assert!(padded[5..].iter().all(|&b| b == 11));
    }

    #[test]
    fn test_aes_128_ecb_encrypt_decrypt_roundtrip() {
        use aes::cipher::{BlockCipherDecrypt, KeyInit};

        let key: [u8; 16] = [
            0x01, 0x02, 0x03, 0x04, 0x05, 0x06, 0x07, 0x08, 0x09, 0x0a, 0x0b, 0x0c, 0x0d, 0x0e,
            0x0f, 0x10,
        ];
        let plaintext = b"Hello, WeChat media encryption test!";

        let ciphertext = aes_128_ecb_encrypt(plaintext, &key);
        assert!(ciphertext.len() >= plaintext.len());
        assert_ne!(ciphertext, plaintext);

        // Decrypt and verify
        let cipher = aes::Aes128::new_from_slice(&key).unwrap();
        let mut decrypted = Vec::new();
        for chunk in ciphertext.chunks(16) {
            let mut block = aes::cipher::Block::<aes::Aes128>::default();
            block.copy_from_slice(chunk);
            cipher.decrypt_block(&mut block);
            decrypted.extend_from_slice(&block);
        }

        // Remove PKCS7 padding
        let pad_len = *decrypted.last().unwrap() as usize;
        assert!(pad_len > 0 && pad_len <= 16);
        let decrypted_len = decrypted.len() - pad_len;
        assert_eq!(&decrypted[..decrypted_len], plaintext);
    }

    #[test]
    fn test_aes_padded_size() {
        assert_eq!(aes_padded_size(0), 16);
        assert_eq!(aes_padded_size(1), 16);
        assert_eq!(aes_padded_size(15), 16);
        assert_eq!(aes_padded_size(16), 32);
        assert_eq!(aes_padded_size(100), 112);
    }

    #[test]
    fn test_encode_aes_key_for_api_format() {
        // The key encoding must be base64(hex_string_bytes), not base64(raw_bytes)
        let key: [u8; 16] = [
            0x00, 0x01, 0x02, 0x03, 0x04, 0x05, 0x06, 0x07, 0x08, 0x09, 0x0a, 0x0b, 0x0c, 0x0d,
            0x0e, 0x0f,
        ];
        let encoded = encode_aes_key_for_api(&key);
        // hex string: "000102030405060708090a0b0c0d0e0f"
        // base64 of that hex string
        assert!(!encoded.is_empty());
        // Verify it's valid base64
        use base64::Engine;
        let decoded = base64::engine::general_purpose::STANDARD
            .decode(&encoded)
            .unwrap();
        // Decoded should be the 32-char hex string
        let hex_str = std::str::from_utf8(&decoded).unwrap();
        assert_eq!(hex_str.len(), 32);
        assert!(hex_str.chars().all(|c| c.is_ascii_hexdigit()));
    }

    #[test]
    fn test_encode_aes_key_for_api_decodable_by_wechat_client() {
        // Simulate WeChat client's decode chain:
        // base64_decode → 32 ASCII hex chars → bytes.fromhex() → 16-byte AES key
        use base64::Engine;
        let original_key: [u8; 16] = [
            0xab, 0xcd, 0xef, 0x01, 0x23, 0x45, 0x67, 0x89, 0xfe, 0xdc, 0xba, 0x98, 0x76, 0x54,
            0x32, 0x10,
        ];
        let encoded = encode_aes_key_for_api(&original_key);

        // Client side decode
        let decoded = base64::engine::general_purpose::STANDARD
            .decode(&encoded)
            .unwrap();
        let hex_str = std::str::from_utf8(&decoded).unwrap();
        let recovered_key: Vec<u8> = (0..hex_str.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&hex_str[i..i + 2], 16).unwrap())
            .collect();
        assert_eq!(recovered_key.len(), 16);
        assert_eq!(recovered_key.as_slice(), &original_key);
    }

    #[test]
    fn test_md5_hex() {
        let data = b"hello world";
        let hash = md5_hex(data);
        assert_eq!(hash.len(), 32);
        assert_eq!(hash, "5eb63bbbe01eeed093cb22bb8f5acdc3");
    }

    #[test]
    fn test_generate_filekey() {
        let fk1 = generate_filekey();
        let fk2 = generate_filekey();
        assert_eq!(fk1.len(), 32);
        assert_eq!(fk2.len(), 32);
        assert_ne!(fk1, fk2);
        assert!(fk1.chars().all(|c| c.is_ascii_hexdigit()));
    }

    #[test]
    fn test_build_cdn_upload_url() {
        let url = build_cdn_upload_url(
            "https://novac2c.cdn.weixin.qq.com/c2c",
            "abc+def/ghi==",
            "0123456789abcdef0123456789abcdef",
        );
        assert!(url.starts_with("https://novac2c.cdn.weixin.qq.com/c2c/upload"));
        assert!(url.contains("encrypted_query_param="));
        assert!(url.contains("filekey=0123456789abcdef0123456789abcdef"));
        // + and / and = should be percent-encoded
        assert!(!url.contains("+"));
        assert!(!url.contains("=") || url.contains("%3D"));
    }

    #[test]
    fn test_url_encode_for_cdn() {
        let input = "abc+def/ghi==xyz?&";
        let encoded = url_encode_for_cdn(input);
        assert!(!encoded.contains('+'));
        assert!(!encoded.contains('/'));
        assert!(!encoded.contains("=="));
        assert!(!encoded.contains('?'));
        assert!(!encoded.contains('&'));
    }
}
