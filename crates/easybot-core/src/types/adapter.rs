//! 平台适配器接口
//!
//! 定义 PlatformAdapter trait，所有 IM 平台连接器必须实现此接口。
//! 包含适配器生命周期、能力声明、消息发送、健康检查等。

use std::sync::Arc;
use std::sync::atomic::{AtomicI64, AtomicU32, Ordering};

use crate::types::error::GatewayError;
use crate::types::message::*;
use async_trait::async_trait;
use utoipa::ToSchema;

/// 适配器能力名称
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, ToSchema, PartialEq)]
pub enum CapabilityName {
    Text,
    Image,
    Audio,
    Video,
    Document,
    Interactive,
    Streaming,
    Voice,
    Markdown,
    Html,
    CodeBlock,
    Thread,
    Topic,
    Group,
    ChatList,
    MessageEdit,
    MessageDelete,
    TypingIndicator,
}

/// 适配器能力声明
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, ToSchema)]
pub struct Capability {
    pub name: CapabilityName,
    pub supported: bool,
    pub limits: Option<CapabilityLimits>,
}

/// 能力限制
#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize, ToSchema)]
pub struct CapabilityLimits {
    pub max_text_length: Option<usize>,
    pub max_file_size: Option<u64>,
    pub max_buttons: Option<usize>,
}

/// 适配器状态
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, ToSchema, PartialEq)]
pub enum AdapterState {
    Created,
    Starting,
    Connecting,
    Connected,
    Reconnecting,
    Failed,
    Stopped,
}

/// 健康状态
#[derive(Debug, Clone, serde::Serialize, ToSchema, PartialEq)]
pub enum HealthStatus {
    Healthy,
    Degraded,
    Down,
}

/// 健康报告
#[derive(Debug, Clone, serde::Serialize, ToSchema)]
pub struct HealthReport {
    pub status: HealthStatus,
    pub connected: bool,
    pub last_connected_at: Option<i64>,
    pub last_error_at: Option<i64>,
    pub last_error: Option<String>,
    pub messages_in: u64,
    pub messages_out: u64,
    pub errors: u64,
    pub uptime: Option<u64>,
}

/// 连接失败分类：适配器在 `connect()` 内已能判断时填写，
/// 穿透重连路径以避免字符串启发式把网络层失败误判为永久凭据错误。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConnectErrorKind {
    /// 网络/临时性失败——重连应重试（退避），不得停用适配器。
    Transient,
    /// 凭据被拒（401/403/业务拒绝）——不应重试。
    Permanent,
}

/// 连接结果
#[derive(Debug)]
pub struct ConnectResult {
    pub ok: bool,
    pub error: Option<String>,
    pub bot_info: Option<BotInfo>,
    /// 连接失败的分类信号（仅当适配器能确定时填写；`None` = 未知，回退启发式）。
    pub error_kind: Option<ConnectErrorKind>,
}

impl ConnectResult {
    /// 构造成功结果。
    pub fn ok(bot_info: Option<BotInfo>) -> Self {
        Self {
            ok: true,
            error: None,
            bot_info,
            error_kind: None,
        }
    }

    /// 构造失败结果，并显式标记失败分类。
    ///
    /// - `Some(ConnectErrorKind::Transient)`：网络/临时失败，健康监控会退避重试。
    /// - `Some(ConnectErrorKind::Permanent)`：凭据被拒，健康监控会停用适配器（不再重试）。
    /// - `None`：无法确定，回退到 `classify_error` 启发式。
    pub fn failed(error: String, error_kind: Option<ConnectErrorKind>) -> Self {
        Self {
            ok: false,
            error: Some(error),
            bot_info: None,
            error_kind,
        }
    }
}

/// 初始化结果
#[derive(Debug)]
pub struct InitResult {
    pub ok: bool,
    pub error: Option<String>,
}

/// 机器人基本信息
#[derive(Debug, Clone, serde::Serialize, ToSchema)]
pub struct BotInfo {
    pub name: String,
    pub username: Option<String>,
    pub id: String,
}

/// 适配器配置（来源自配置文件）
///
/// `enabled` 支持三态：
/// - `None`（默认）：自动检测 — 凭据环境变量已设置则启用；
///   无凭据要求的适配器（如个人微信）**默认不启用**，需显式 `Some(true)`
/// - `Some(true)`：强制启用，即使未检测到凭据
/// - `Some(false)`：强制禁用，即使凭据已设置
#[derive(Clone, serde::Serialize, serde::Deserialize, ToSchema)]
pub struct AdapterConfig {
    #[serde(default)]
    pub enabled: Option<bool>,
    pub token: Option<String>,
    pub api_key: Option<String>,
    /// 自定义 API 基础 URL（用于测试或代理场景，默认使用平台官方 API）
    #[serde(default)]
    pub base_url: Option<String>,
    #[serde(default)]
    pub extra: serde_json::Value,
}

// SECURITY: Manual Debug impl that redacts credential fields
impl std::fmt::Debug for AdapterConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AdapterConfig")
            .field("enabled", &self.enabled)
            .field(
                "token",
                &if self.token.is_some() {
                    Some("***REDACTED***")
                } else {
                    None
                },
            )
            .field(
                "api_key",
                &if self.api_key.is_some() {
                    Some("***REDACTED***")
                } else {
                    None
                },
            )
            .field("base_url", &self.base_url)
            .field("extra", &self.extra)
            .finish()
    }
}

impl AdapterConfig {
    /// 创建一个仅指定 enabled 状态的最小配置
    pub fn with_enabled(enabled: bool) -> Self {
        Self {
            enabled: Some(enabled),
            token: None,
            api_key: None,
            base_url: None,
            extra: serde_json::Value::default(),
        }
    }
}

/// Default liveness threshold: if the background task hasn't emitted a
/// heartbeat in 120 seconds, the adapter is considered Degraded.
pub const DEFAULT_LIVENESS_THRESHOLD_MS: i64 = 120_000;

/// Default "stuck retry loop" threshold: an adapter that has recorded this
/// many consecutive failures (via [`Heartbeat::record_failure`]) with no
/// intervening success is reported `Down` by [`PlatformAdapter::health_status`],
/// so the health monitor intervenes even though the background task is still
/// alive (liveness fresh). Catches permanent failures that a retry loop keeps
/// retrying forever (e.g. an expired token that never refreshes).
pub const DEFAULT_FAILURE_LOOP_THRESHOLD: u32 = 20;

/// Utility for tracking background task liveness and message-stream health.
///
/// Maintains two independent signals:
///
/// | Signal | Method | Updated on | Consumer | Purpose |
/// |---|---|---|---|---|
/// | **Liveness** | [`beat`](Self::beat) | Every iteration (success, error, retry) | Health monitor | "Is the task alive?" |
/// | **Stream health** | [`beat_success`](Self::beat_success) | Only on successful message receipt | `health_status()` → frontend | "Is the message stream flowing?" |
///
/// This separation prevents the health monitor from killing a recovering
/// adapter (liveness stays fresh during retries) while still letting the
/// admin panel show `Degraded` when no messages are actually flowing
/// (stream-health goes stale during network outages).
///
/// Thread-safe and cheap to clone (wraps `Arc<AtomicI64>` internally).
#[derive(Clone, Debug)]
pub struct Heartbeat {
    last_beat_ms: Arc<AtomicI64>,
    /// Timestamp of the last *successful* message receipt / poll.  Used by
    /// `health_status()` to report transport-level health to the frontend.
    last_success_at_ms: Arc<AtomicI64>,
    started_at_ms: Arc<AtomicI64>,
    last_connected_at: Arc<AtomicI64>,
    last_error_at: Arc<AtomicI64>,
    last_error: Arc<std::sync::Mutex<Option<String>>>,
    /// Consecutive failures since the last successful receive/poll.  Reset by
    /// [`beat_success`](Self::beat_success).  Used to detect a "stuck retry
    /// loop" — a task that keeps beating liveness while never succeeding.
    consecutive_failures: Arc<AtomicU32>,
}

impl Heartbeat {
    /// Create a new heartbeat tracker, initialised to "now".
    pub fn new() -> Self {
        let now = chrono::Utc::now().timestamp_millis();
        Self {
            last_beat_ms: Arc::new(AtomicI64::new(now)),
            last_success_at_ms: Arc::new(AtomicI64::new(now)),
            started_at_ms: Arc::new(AtomicI64::new(now)),
            last_connected_at: Arc::new(AtomicI64::new(0)),
            last_error_at: Arc::new(AtomicI64::new(0)),
            last_error: Arc::new(std::sync::Mutex::new(None)),
            consecutive_failures: Arc::new(AtomicU32::new(0)),
        }
    }

    /// Record a **liveness** beat.  Call this from the background task on
    /// every iteration — success, error, or retry.  Keeps the health
    /// monitor from killing a recovering adapter.
    ///
    /// For stream-health tracking use [`beat_success`](Self::beat_success).
    pub fn beat(&self) {
        self.last_beat_ms
            .store(chrono::Utc::now().timestamp_millis(), Ordering::Relaxed);
    }

    /// Record a **message-stream** beat.  Call this ONLY when the adapter
    /// successfully receives a message / completes a poll iteration without
    /// errors.  This is what `health_status()` uses to decide `Healthy` vs
    /// `Degraded` for the frontend.
    pub fn beat_success(&self) {
        let now = chrono::Utc::now().timestamp_millis();
        self.last_success_at_ms.store(now, Ordering::Relaxed);
        // A successful receive also implies liveness — update liveness beat
        // so callers don't need to call both methods.
        self.last_beat_ms.store(now, Ordering::Relaxed);
        // A success breaks any consecutive-failure streak.
        self.consecutive_failures.store(0, Ordering::Relaxed);
    }

    /// Record a failure on the background task's error/retry path.
    ///
    /// Combined with [`beat`](Self::beat) (which keeps liveness fresh during
    /// retries), this lets [`health_status`](crate::types::adapter::PlatformAdapter::health_status)
    /// detect a **stuck retry loop**: the task is alive but repeatedly failing
    /// and never succeeding, which otherwise looks Healthy and never gets
    /// health-monitor intervention.  Call this on genuine errors (auth
    /// rejection, permanent 5xx, exhausted retries) — the count resets to 0
    /// on the next [`beat_success`](Self::beat_success).
    pub fn record_failure(&self) {
        self.consecutive_failures.fetch_add(1, Ordering::Relaxed);
    }

    /// Number of consecutive failures since the last successful receive/poll.
    pub fn consecutive_failures(&self) -> u32 {
        self.consecutive_failures.load(Ordering::Relaxed)
    }

    /// How many milliseconds have elapsed since the last liveness beat.
    /// Used by the health monitor to detect dead background tasks.
    pub fn age_ms(&self) -> i64 {
        let now = chrono::Utc::now().timestamp_millis();
        now.saturating_sub(self.last_beat_ms.load(Ordering::Relaxed))
    }

    /// How many milliseconds have elapsed since the last *successful*
    /// message receipt.  Used by `health_status()` to report transport
    /// health to the frontend.
    pub fn last_success_age_ms(&self) -> i64 {
        let now = chrono::Utc::now().timestamp_millis();
        now.saturating_sub(self.last_success_at_ms.load(Ordering::Relaxed))
    }

    /// Uptime in seconds since this Heartbeat was created.
    pub fn uptime_secs(&self) -> u64 {
        let now = chrono::Utc::now().timestamp_millis();
        let elapsed = now.saturating_sub(self.started_at_ms.load(Ordering::Relaxed));
        (elapsed as u64) / 1000
    }

    /// Record a successful connection (sets last_connected_at to now).
    pub fn record_connection(&self) {
        self.last_connected_at
            .store(chrono::Utc::now().timestamp_millis(), Ordering::Relaxed);
    }

    /// Record an error (sets last_error_at and last_error).
    pub fn record_error(&self, error: impl Into<String>) {
        self.last_error_at
            .store(chrono::Utc::now().timestamp_millis(), Ordering::Relaxed);
        if let Ok(mut guard) = self.last_error.lock() {
            *guard = Some(error.into());
        }
    }

    /// Get last successful connection timestamp (millis since epoch), if any.
    pub fn last_connected_at(&self) -> Option<i64> {
        let val = self.last_connected_at.load(Ordering::Relaxed);
        if val > 0 { Some(val) } else { None }
    }

    /// Get last error timestamp (millis since epoch), if any.
    pub fn last_error_at(&self) -> Option<i64> {
        let val = self.last_error_at.load(Ordering::Relaxed);
        if val > 0 { Some(val) } else { None }
    }

    /// Get last error message, if any.
    pub fn last_error_str(&self) -> Option<String> {
        self.last_error.lock().ok().and_then(|g| g.clone())
    }
}

impl Default for Heartbeat {
    fn default() -> Self {
        Self::new()
    }
}

/// 适配器运行时配置状态
#[derive(Debug, Clone, serde::Serialize, ToSchema)]
pub struct AdapterRuntimeConfig {
    pub enabled: bool,
    pub token_configured: bool,
    pub extra: serde_json::Value,
}

/// 适配器状态摘要（对外 API 使用）
#[derive(Debug, Clone, serde::Serialize, ToSchema)]
pub struct AdapterStatusSummary {
    /// transport 类型（`platform_name()` 的返回值）
    pub platform: String,
    /// 路由身份（`bots.yaml` 的 `id`）；适配器未注入时为 `None`，
    /// 由 `AdapterManager` 用 map 键补齐
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bot_id: Option<String>,
    pub display_name: String,
    pub state: AdapterState,
    pub connected: bool,
    pub health: Option<HealthStatus>,
    pub last_error: Option<String>,
    pub uptime: Option<u64>,
    pub messages_in: u64,
    pub messages_out: u64,
}

/// 重连/重试状态（由健康监测器维护，供 API/前端区分"自动恢复中"与"永久停用"）
///
/// 与 [`AdapterStatusSummary`] 分离：状态摘要由适配器自身报告，而重连进度属于
/// 健康监测器的编排状态。瞬态失败后适配器会按退避自动重试（`permanent_failure=false`），
/// 凭据拒绝等永久失败则停止重试（`permanent_failure=true`），两者对前端含义完全不同。
#[derive(Debug, Clone, Default, serde::Serialize, ToSchema)]
pub struct ReconnectInfo {
    /// 是否永久停用（凭据拒绝等，健康监测器不再自动重试，需人工介入）
    pub permanent_failure: bool,
    /// 连续失败重试次数（恢复后清零）
    pub retry_attempt: u32,
    /// 距下次自动重试的毫秒数；`None` 表示当前无排定的重试
    pub next_retry_in_ms: Option<u64>,
}

/// 适配器实例信息
///
/// 由宿主（`AdapterManager`）在 `init()` 前注入。一个 `platform` 类型可对应
/// 多个实例（`bots.yaml` 中同一 `platform` 的多条记录），实例 id 是路由身份：
/// 会话 key 首段、target 前段、授权粒度、指标 label、数据目录名。
#[derive(Debug, Clone)]
pub struct AdapterInstance {
    /// 实例 id（`bots.yaml` 的 `id`；单 bot 部署下等于 `platform`）
    pub id: String,
    /// transport 类型（= [`PlatformAdapter::platform_name`]）
    pub platform: String,
    /// 实例级可写数据目录（游标/凭据/插件状态；已按配置解析为绝对路径）
    pub data_dir: std::path::PathBuf,
    /// 「需要用户参与的登录进度」的共享出口（宿主注入）。
    ///
    /// 为什么单独开一个单元格而不是读适配器字段：扫码登录发生在 `connect()`
    /// **内部**（阻塞直到扫码完成），此时适配器还没被放进 manager 的 adapters map，
    /// 宿主无法通过适配器实例查询。把状态写进这个共享单元格，`GET /bots/{id}/login`
    /// 在连接过程中也能立刻拿到二维码。
    pub login: Arc<std::sync::RwLock<Option<LoginChallenge>>>,
}

/// 只比较**实例身份**（id / platform / data_dir）。
///
/// `login` 是运行时的登录进度单元格，不属于身份；它也不实现 `PartialEq`。
impl PartialEq for AdapterInstance {
    fn eq(&self, other: &Self) -> bool {
        self.id == other.id && self.platform == other.platform && self.data_dir == other.data_dir
    }
}

impl Eq for AdapterInstance {}

impl AdapterInstance {
    /// 创建一个独立的登录单元格（测试 / 无宿主场景）。
    pub fn new_login_cell() -> Arc<std::sync::RwLock<Option<LoginChallenge>>> {
        Arc::new(std::sync::RwLock::new(None))
    }
}

/// 需要用户参与的登录进度（目前只有微信扫码登录）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoginStatus {
    /// 二维码已就绪，等待扫码。
    Waiting,
    /// 已扫码，等待手机上确认。
    Scanned,
    /// 已确认，凭据已保存（随后会正常连接）。
    Confirmed,
    /// 本轮二维码过期，正在自动刷新。
    Expired,
    /// 登录失败（需要人工处理）。
    Failed,
}

impl LoginStatus {
    /// 稳定的对外字符串（API/前端用）。
    pub fn as_str(self) -> &'static str {
        match self {
            LoginStatus::Waiting => "waiting",
            LoginStatus::Scanned => "scanned",
            LoginStatus::Confirmed => "confirmed",
            LoginStatus::Expired => "expired",
            LoginStatus::Failed => "failed",
        }
    }
}

/// 一次「扫码/确认」类登录的当前状态。
///
/// 适配器把最新状态放在这里，管理后台据此渲染二维码并轮询，
/// 用户不需要再去翻服务端日志或终端。
#[derive(Debug, Clone)]
pub struct LoginChallenge {
    /// 二维码内容（通常是 iLink 返回的登录 URL）。
    pub content: String,
    pub status: LoginStatus,
    /// 最近一次更新（毫秒时间戳）。
    pub updated_at_ms: i64,
    /// 给用户看的一句提示（例如「二维码已过期，正在刷新」）。
    pub hint: Option<String>,
}

impl LoginChallenge {
    /// 构造一个「等待扫码」的挑战。
    pub fn waiting(content: impl Into<String>) -> Self {
        Self {
            content: content.into(),
            status: LoginStatus::Waiting,
            updated_at_ms: now_ms(),
            hint: None,
        }
    }

    /// 覆盖状态（保持同一份二维码内容）。
    pub fn with_status(mut self, status: LoginStatus, hint: Option<String>) -> Self {
        self.status = status;
        self.hint = hint;
        self.updated_at_ms = now_ms();
        self
    }
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or_default()
}

/// 平台适配器 Trait
///
/// 所有 IM 平台连接器必须实现此 trait。
/// 所有方法均为异步，使用 tokio 运行时。
#[async_trait]
pub trait PlatformAdapter: Send + Sync {
    // ── 元数据 ──

    /// 平台唯一标识，如 "telegram"
    fn platform_name(&self) -> &str;

    /// 人类可读的平台显示名
    fn display_name(&self) -> &str;

    /// 能力列表
    fn capabilities(&self) -> &[Capability];

    /// 设置事件总线（在 init() 前由管理器调用）
    /// 默认实现为空操作；需要发布 IM 消息到总线的适配器应覆盖此方法。
    fn set_event_bus(&mut self, _bus: Arc<crate::bus::EventBus>) {}

    /// 注入实例身份（在 `init()` 前由管理器调用）。
    ///
    /// 默认实现为空操作；需要多实例路由的适配器应覆盖并保存
    /// （最小要求：构造 `InboundMessage` 时把 `bot_id` 填为 `instance.id`）。
    fn set_instance(&mut self, _instance: AdapterInstance) {}

    // ── 生命周期 ──

    /// 初始化适配器，检查配置但不建立网络连接
    async fn init(&mut self, config: AdapterConfig) -> Result<InitResult, GatewayError>;

    /// 连接到 IM 平台并开始接收消息
    async fn connect(&mut self) -> Result<ConnectResult, GatewayError>;

    /// 断开连接，清理资源
    async fn disconnect(&mut self) -> Result<(), GatewayError>;

    /// 当前适配器状态
    fn state(&self) -> AdapterState;

    /// 返回是否已连接
    fn is_connected(&self) -> bool {
        self.state() == AdapterState::Connected
    }

    /// 仅重启后台传输任务（WebSocket / 长轮询），不重新鉴权。
    ///
    /// 健康监测器用于瞬态网络故障（WiFi 断连等）的快速恢复。
    /// 与 `disconnect()` + `connect()` 不同，此方法跳过鉴权步骤，
    /// 仅取消并重建后台传输任务。
    ///
    /// # 返回值语义
    /// - `Ok(true)`：传输重启成功，适配器已恢复正常
    /// - `Ok(false)`：适配器不支持轻量重启，健康监测器应回退到完整 stop+start
    /// - `Err(e)`：尝试重启但失败，健康监测器应根据错误类型决定下一步
    ///
    /// 默认返回 `Ok(false)`——有内置重试循环且心跳在错误时也更新的适配器无需覆盖。
    ///
    /// # 新适配器错误分类约定
    /// 健康监测器按 [`GatewayError`] 变体结构化分类（`AuthFailed/Unauthorized/Forbidden`
    /// → 永久，`Transient/RequestTimeout/RateLimited` → 瞬态），启发式只兜底。因此：
    /// - **reqwest `send()` / 连接层失败必须用 [`GatewayError::Transient`] 包裹**，
    ///   不要压成 `Internal(String)`——否则瞬态网络错误可能被启发式误判为永久，
    ///   导致适配器被永久停用。
    /// - `connect()` 失败用 [`ConnectResult::failed`] 标记分类（网络 → `Transient`，
    ///   凭据被拒 → `Permanent`，未知 → `None` 回退启发式）。
    async fn retry_transport(&mut self) -> Result<bool, GatewayError> {
        Ok(false)
    }

    /// 需要用户参与的登录进度（二维码扫码等），没有则返回 `None`。
    ///
    /// 管理后台用 `GET /api/v1/bots/{id}/login` 轮询它，把二维码画在页面上，
    /// 这样非技术用户不必去读日志/终端。默认 `None`（大多数平台是纯 token 鉴权）。
    fn login_challenge(&self) -> Option<LoginChallenge> {
        None
    }

    /// Returns the age of the last background liveness heartbeat in milliseconds.
    ///
    /// Returns `None` when the adapter does not support heartbeat tracking
    /// (the default).  Adapters that return `Some` should store a
    /// [`Heartbeat`] and forward to [`Heartbeat::age_ms`].
    ///
    /// This is used by the **health monitor** to decide whether the
    /// background task is still alive.  Adapters should call
    /// [`Heartbeat::beat`] on every iteration (including error/retry paths)
    /// to prevent false-positive kills.
    fn heartbeat_age_ms(&self) -> Option<i64> {
        None
    }

    /// Returns the age of the last *successful* message receipt in
    /// milliseconds.  Unlike [`heartbeat_age_ms`](Self::heartbeat_age_ms),
    /// this is only updated when the adapter actually receives a message
    /// (or completes a successful poll iteration).
    ///
    /// 供管理后台展示「最近一条消息距今多久」等诊断信息使用。
    /// [health_status](Self::health_status) 的默认实现**不再**用它来降级
    /// （空闲不是故障）。Falls back to `heartbeat_age_ms()` by default.
    fn heartbeat_success_age_ms(&self) -> Option<i64> {
        self.heartbeat_age_ms()
    }

    /// Returns the number of consecutive failures recorded by the background
    /// task, reset on each successful receive (via [`Heartbeat::beat_success`]).
    ///
    /// Used by [`health_status`](Self::health_status) to detect a **stuck
    /// retry loop**: a task that keeps beating liveness (so `heartbeat_age_ms`
    /// stays fresh) while repeatedly failing and never succeeding — which
    /// otherwise looks `Healthy` and never triggers health-monitor recovery.
    /// Adapters that call [`Heartbeat::record_failure`] on their error paths
    /// should override this to return `Some(count)`. Default `None` keeps the
    /// existing behaviour for adapters that don't track failures yet.
    fn heartbeat_failure_count(&self) -> Option<u32> {
        None
    }

    /// Compute the canonical health status from adapter state and failure
    /// counters.
    ///
    /// 判定语义（**空闲不是故障**）：
    /// - `Connected` + 无失败记录 => `Healthy`（一个长期没人说话的 bot 也是正常的）
    /// - `Connected` + 有失败但仍在重试 => `Degraded`（需要关注，但连接还在）
    /// - 卡死的重试循环（连续失败 ≥ 阈值）=> `Down`
    /// - 心跳过期（后台任务已死）/ 未连接 => `Down`
    ///
    /// 早期版本把「120 秒没收到消息」判为 `Degraded`，导致所有安静的 bot
    /// （Discord/飞书/QQ 常态）在管理后台显示「传输异常」——已废弃。
    /// 需要「最近消息距今多久」的展示请用 `heartbeat_success_age_ms()`。
    ///
    /// Override this if your adapter needs custom health logic.
    fn health_status(&self) -> HealthStatus {
        if self.state() == AdapterState::Connected {
            // Check task liveness first: if the background task hasn't
            // sent a liveness heartbeat, the adapter is Down regardless
            // of stream health (e.g., WebSocket disconnected, polling loop
            // exited after exhausting internal retries).
            if let Some(age_ms) = self.heartbeat_age_ms()
                && age_ms > DEFAULT_LIVENESS_THRESHOLD_MS
            {
                return HealthStatus::Down;
            }
            // Stuck retry loop: the task is alive (liveness fresh) but has
            // recorded many consecutive failures with no intervening success.
            // Report Down so the health monitor intervenes instead of letting
            // a permanent failure retry forever while looking "alive".
            if let Some(failures) = self.heartbeat_failure_count()
                && failures >= DEFAULT_FAILURE_LOOP_THRESHOLD
            {
                return HealthStatus::Down;
            }
            // 有失败但仍在重试 → Degraded（连接还在，只是传输层反复出错）
            if let Some(failures) = self.heartbeat_failure_count()
                && failures > 0
            {
                return HealthStatus::Degraded;
            }
            // 连接正常且无失败记录 → Healthy。
            // 注意：**空闲**（长时间没有消息）不算异常，不能据此降级。
            HealthStatus::Healthy
        } else {
            HealthStatus::Down
        }
    }

    /// 健康检查
    async fn health(&self) -> HealthReport;

    // ── 消息发送 ──

    /// 发送文本消息（必须实现）
    async fn send(&self, params: SendTextParams) -> Result<SendResult, GatewayError>;

    /// 发送媒体消息（可选）
    async fn send_media(&self, _params: SendMediaParams) -> Result<SendResult, GatewayError> {
        Err(GatewayError::capability_not_supported("send_media"))
    }

    /// 发送媒体组 / 相册（可选）
    ///
    /// 一次发送多张媒体（如 Telegram `sendMediaGroup`）。默认不支持。
    async fn send_media_group(
        &self,
        _params: SendMediaGroupParams,
    ) -> Result<SendResult, GatewayError> {
        Err(GatewayError::capability_not_supported("send_media_group"))
    }

    /// 发送交互式消息（可选）
    async fn send_interactive(
        &self,
        _params: SendInteractiveParams,
    ) -> Result<SendResult, GatewayError> {
        Err(GatewayError::capability_not_supported("send_interactive"))
    }

    /// 发送输入指示器（可选）
    async fn send_typing(&self, _chat_id: &str) -> Result<(), GatewayError> {
        Err(GatewayError::capability_not_supported("send_typing"))
    }

    /// 应答按钮回调（可选）
    ///
    /// 平台（如 Telegram）要求收到 `callback.received` 后尽快应答以关闭按钮
    /// 加载态，否则按钮保持旋转直到超时。默认返回 `CapabilityNotSupported`。
    async fn answer_callback_query(
        &self,
        _params: AnswerCallbackParams,
    ) -> Result<(), GatewayError> {
        Err(GatewayError::capability_not_supported(
            "answer_callback_query",
        ))
    }

    // ── 流式消息 ──

    /// 流式草稿发送（可选）
    ///
    /// 首次调用时不传 `message_id`，适配器发送初始消息并返回 `message_id`。
    /// 后续调用传入 `message_id` 更新草稿内容，实现流式输出效果。
    /// 流式结束后通过 `edit_message` 或再次调用 `send_draft` 定型最终内容。
    async fn send_draft(&self, _params: SendDraftParams) -> Result<DraftResult, GatewayError> {
        Err(GatewayError::capability_not_supported("send_draft"))
    }

    // ── 消息管理 ──

    /// 编辑消息（可选）
    async fn edit_message(&self, _params: EditMessageParams) -> Result<EditResult, GatewayError> {
        Err(GatewayError::capability_not_supported("edit_message"))
    }

    /// 删除消息（可选）
    async fn delete_message(
        &self,
        _chat_id: &str,
        _message_id: &str,
    ) -> Result<DeleteResult, GatewayError> {
        Err(GatewayError::capability_not_supported("delete_message"))
    }

    // ── 查询 ──

    /// 获取聊天信息
    async fn get_chat_info(&self, chat_id: &str) -> Result<ChatInfo, GatewayError>;

    /// 列出聊天列表（可选）
    async fn list_chats(&self, _filter: Option<ChatFilter>) -> Result<Vec<ChatInfo>, GatewayError> {
        Err(GatewayError::capability_not_supported("list_chats"))
    }

    // ── 配置 ──

    /// 返回运行时配置状态
    fn runtime_config(&self) -> AdapterRuntimeConfig;

    // ── 状态 ──

    /// 返回适配器状态摘要（用于管理 API）
    fn status_summary(&self) -> AdapterStatusSummary;

    // ── 会话富化 ──

    /// 富化会话来源信息（可选）
    ///
    /// 会话创建后异步调用，适配器可通过此方法利用平台 API 补充
    /// 用户名、用户角色等 session source 信息。
    /// 默认实现直接返回 None（不进行富化）。
    async fn enrich_source(
        &self,
        _source: &crate::types::session::SessionSource,
    ) -> Option<crate::types::session::SessionSource> {
        None
    }

    // ── 重连状态持久化 ──

    /// 返回当前重连游标状态（如 Telegram getUpdates offset）。
    ///
    /// 健康监测器在适配器停止/替换前调用并暂存；重新启动时经
    /// [`restore_cursor_state`](Self::restore_cursor_state) 交还，避免重启后
    /// 重复拉取历史消息。默认返回 `None`（不支持持久化）。
    async fn cursor_state(&self) -> Option<serde_json::Value> {
        None
    }

    /// 恢复重连游标状态。在 `connect()` 之前由管理器调用。
    async fn restore_cursor_state(&self, _state: serde_json::Value) {}
}

/// 简化能力声明宏
///
/// 统一使用元组语法 `(Name, supported)` 或 `(Name, supported, limits: { key: val })`。
///
/// ```ignore
/// use easybot_core::capabilities;
///
/// let caps = capabilities![
///     (Text, true),
///     (Image, true),
///     (Interactive, false),
///     (Document, true, limits: { max_file_size: 50 * 1024 * 1024 }),
/// ];
/// ```
#[macro_export]
macro_rules! capabilities {
    // (Name, supported, limits: { key: val, ... })
    ($(($name:ident, $supported:expr, limits: { $($limit_key:ident: $limit_val:expr),* $(,)? })),* $(,)?) => {{
        let mut caps = Vec::new();
        $(
            let mut limits = easybot_core::types::adapter::CapabilityLimits::default();
            $(limits.$limit_key = Some($limit_val);)*
            caps.push(easybot_core::types::adapter::Capability {
                name: easybot_core::types::adapter::CapabilityName::$name,
                supported: $supported,
                limits: Some(limits),
            });
        )*
        caps
    }};
    // (Name, supported)
    ($(($name:ident, $supported:expr)),* $(,)?) => {{
        let mut caps = Vec::new();
        $(
            caps.push(easybot_core::types::adapter::Capability {
                name: easybot_core::types::adapter::CapabilityName::$name,
                supported: $supported,
                limits: None,
            });
        )*
        caps
    }};
}
