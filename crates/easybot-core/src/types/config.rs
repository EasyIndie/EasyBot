//! 配置模型
#![allow(missing_docs)]
//!
//! 定义网关配置的结构体，与 YAML 配置文件对应。
//! 支持环境变量引用（${VAR_NAME}）和分层配置合并。

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use utoipa::ToSchema;

/// 网关主配置
#[derive(Debug, Clone, Default, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct GatewayConfig {
    /// 服务器配置
    #[serde(default)]
    pub server: ServerConfig,

    /// 外部 API 配置
    #[serde(default)]
    pub api: ApiConfig,

    /// 存储配置
    #[serde(default)]
    pub storage: StorageConfig,

    /// 日志配置
    #[serde(default)]
    pub logging: LoggingConfig,

    /// Webhook 配置
    #[serde(default)]
    pub webhooks: Vec<WebhookConfig>,

    /// 插件系统配置
    #[serde(default)]
    pub plugins: PluginConfig,
}

/// 插件系统配置（`plugins:` 段）
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct PluginConfig {
    /// 插件目录（相对配置目录或绝对路径；默认 `plugins`）
    #[serde(default = "default_plugin_directory")]
    pub directory: String,

    /// 启动时自动加载插件
    #[serde(default = "default_true")]
    pub auto_load: bool,

    /// 校验插件签名。dev 下无签名仅告警；生产模式下强制要求签名。
    #[serde(default = "default_true")]
    pub verify_signatures: bool,

    /// 允许未受信任发布者/未签名插件（生产门禁豁免；默认 false）。
    /// 开启等同于信任全部插件，仅应在受控环境（离线部署/开发）使用。
    #[serde(default)]
    pub allow_untrusted: bool,

    /// 受信任发布者公钥（发布者标识 → base64 ed25519 验证公钥）。
    /// 官方发布者公钥随版本内置（`default_trusted_publishers`）；用户可通过
    /// `.trust` 文件追加对单个发布者的信任（`easybot plugin trust <publisher>`）。
    #[serde(default = "default_trusted_publishers")]
    pub trusted_publishers: HashMap<String, String>,

    /// 插件注册源列表（Homebrew Taps 模型；官方市场为默认源）。
    /// 多源目录合并查询，`publisher/name` 唯一限定插件。
    #[serde(default = "default_registries")]
    pub registries: Vec<RegistryConfig>,

    /// 官方签名撤销列表的 URL（#279）。为空 = 仅支持本地 `plugin revocations-import`。
    /// 列表为 `RevocationList` JSON（签名 + 序号单调防回滚）。
    #[serde(default)]
    pub revocation_list_url: Option<String>,

    /// 校验撤销列表签名的发布者（取其 `trustedPublishers` 公钥；默认 EasyIndie）
    #[serde(default = "default_revocation_publisher")]
    pub revocation_publisher: String,

    /// 非生产模式下允许在撤销列表过期时继续安装（默认拒绝；生产模式始终拒绝，
    /// 且任何模式都不能覆盖本地已确认的撤销记录）
    #[serde(default)]
    pub allow_stale_revocations: bool,
}

fn default_revocation_publisher() -> String {
    "EasyIndie".to_string()
}

impl Default for PluginConfig {
    fn default() -> Self {
        Self {
            directory: default_plugin_directory(),
            auto_load: default_true(),
            verify_signatures: default_true(),
            allow_untrusted: false,
            trusted_publishers: default_trusted_publishers(),
            registries: default_registries(),
            revocation_list_url: None,
            revocation_publisher: default_revocation_publisher(),
            allow_stale_revocations: false,
        }
    }
}

/// 插件注册源（Taps 模型）
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct RegistryConfig {
    /// 注册源名称（用于日志/UI 展示）
    #[serde(default)]
    pub name: String,

    /// 注册源类型（v1 仅 `github`；`static` 供离线目录桩扩展）
    #[serde(default = "default_registry_kind")]
    pub kind: String,

    /// GitHub 目录仓库所属组织/用户
    #[serde(default)]
    pub owner: String,

    /// GitHub 目录仓库名
    #[serde(default)]
    pub repo: String,

    /// 完整基础 URL（kind=github 时可选，默认 GitHub API）
    #[serde(default)]
    pub url: String,
}

fn default_plugin_directory() -> String {
    "plugins".to_string()
}

fn default_true() -> bool {
    true
}

fn default_registry_kind() -> String {
    "github".to_string()
}

fn default_registries() -> Vec<RegistryConfig> {
    vec![RegistryConfig {
        name: "official".into(),
        kind: "github".into(),
        owner: "EasyIndie".into(),
        repo: "EasyBot-Registry".into(),
        url: String::new(),
    }]
}

/// 官方发布者公钥（发布者标识 → base64 ed25519 验证公钥）。
/// 随版本内置，安装官方插件无需额外信任；社区发布者经
/// `plugin trust <publisher>` 或配置覆盖显式登记。
/// 注意：仅登记公钥（验证密钥），非凭据；与 `easybot-plugin-sign` 的
/// STANDARD base64 编码一致（含 `=` 填充），否则字符串精确匹配会失败。
fn default_trusted_publishers() -> HashMap<String, String> {
    HashMap::from([(
        "EasyIndie".to_string(),
        // easybot-hello-adapter 发布者密钥（2026-08-13 登记；泄露即从此列表移除）。
        // 注意：2026-08-13 首登公钥 `3d2n...issQ=` 对应私钥在 CI secret 中因
        // base64 padding 损坏无法使用，已更换为 `rNLow...ldtg=`（未发布任何产物）。
        "rNLowg/ZHXoUKgbHiOfD55PIDT2f0F0EdyUaZnSldtg=".to_string(),
    )])
}

/// 服务器配置
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct ServerConfig {
    #[serde(default = "default_host")]
    pub host: String,

    #[serde(default = "default_port")]
    pub port: u16,

    #[serde(default)]
    pub tls: TlsConfig,

    /// CORS 允许的 Origins（生产环境白名单，debug 模式忽略）
    #[serde(default = "default_cors_origins")]
    pub cors_allowed_origins: Vec<String>,

    /// 管理后台登录密码（可通过 EASYBOT_ADMIN_PASSWORD 环境变量覆盖）
    #[serde(default = "default_admin_password")]
    pub admin_password: String,

    /// Windows NSSM 服务名（`easybot update`/`rollback` 的 data-safety 用它检测
    /// 服务是否运行中，防止运行中回滚导致旧 DB 覆盖活动库）。用 `manage-service.ps1`
    /// 标准安装时服务名固定为 `EasyBot`，无需配置；**自定义 NSSM 服务名部署时必须
    /// 同步设置**，否则回滚保护检测不到运行中的服务。
    #[serde(default = "default_service_name")]
    pub service_name: String,
}

fn default_cors_origins() -> Vec<String> {
    vec!["http://localhost:3000".into()]
}

fn default_host() -> String {
    "127.0.0.1".to_string()
}
fn default_port() -> u16 {
    8080
}

fn default_admin_password() -> String {
    // SECURITY: No default password. If not set via EASYBOT_ADMIN_PASSWORD
    // or gateway.yaml, the admin panel is disabled (login always fails).
    // The startup warning in main.rs alerts operators when this is unset.
    String::new()
}

fn default_service_name() -> String {
    // `manage-service.ps1 install` 注册的 NSSM 服务名固定为 EasyBot。
    "EasyBot".to_string()
}

/// TLS 配置
#[derive(Debug, Clone, Default, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct TlsConfig {
    #[serde(default)]
    pub enabled: bool,

    #[serde(default)]
    pub cert_file: String,

    #[serde(default)]
    pub key_file: String,
}

/// Prometheus 指标配置
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct MetricsConfig {
    #[serde(default = "default_metrics_enabled")]
    pub enabled: bool,
    /// 指标端点路径
    #[serde(default = "default_metrics_path")]
    pub path: String,
}

fn default_metrics_enabled() -> bool {
    true
}
fn default_metrics_path() -> String {
    "/metrics".to_string()
}

impl Default for MetricsConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            path: "/metrics".to_string(),
        }
    }
}

/// 速率限制配置
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct RateLimitConfig {
    #[serde(default = "default_rl_enabled")]
    pub enabled: bool,
    /// 每分钟允许的请求数
    #[serde(default = "default_rl_requests")]
    pub requests_per_minute: u64,
    /// 突发大小（1 秒内允许的峰值请求）
    #[serde(default = "default_rl_burst")]
    pub burst_size: u32,
}

fn default_rl_enabled() -> bool {
    true
}
fn default_rl_requests() -> u64 {
    60
}
fn default_rl_burst() -> u32 {
    10
}

impl Default for RateLimitConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            requests_per_minute: 60,
            burst_size: 10,
        }
    }
}

/// API 配置
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct ApiConfig {
    #[serde(default = "default_api_base_path")]
    pub base_path: String,

    #[serde(default)]
    pub websocket: WebSocketConfig,

    #[serde(default)]
    pub rate_limit: RateLimitConfig,

    #[serde(default)]
    pub metrics: MetricsConfig,

    /// 是否在 WebSocket 事件中透传各平台的原始 payload（metadata 字段）。
    /// 开发/调试时开启便于排查适配问题，生产环境建议关闭。
    #[serde(default)]
    pub raw_payload_enabled: bool,

    /// 是否**公开** OpenAPI 规格（`/openapi.json` + `/swagger`）。
    ///
    /// 默认 `false`：`/openapi.json` 需要 Bearer api-key，`/swagger` 不挂载。
    /// 公网实例上公开规格等于把完整攻击面清单（52 条管理路径）免费交给扫描器，
    /// 因此只在受信网络/本地开发时打开。
    #[serde(default)]
    pub openapi_public: bool,

    /// 是否在公开探针 `/api/v1/live` 中返回版本号与 uptime。
    ///
    /// 默认 `false`：探针只回 `{"status":"alive"}`。版本号会配合公开的 CHANGELOG
    /// 直接定位已知问题，uptime 还能暴露"什么时候重启过"，需要时（内网监控）再打开。
    #[serde(default)]
    pub probe_details: bool,
}

/// API 基础路径默认值
fn default_api_base_path() -> String {
    "/api/v1".to_string()
}

impl Default for ApiConfig {
    fn default() -> Self {
        Self {
            base_path: default_api_base_path(),
            websocket: WebSocketConfig::default(),
            rate_limit: RateLimitConfig::default(),
            metrics: MetricsConfig::default(),
            raw_payload_enabled: false,
            openapi_public: false,
            probe_details: false,
        }
    }
}

/// WebSocket 配置
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct WebSocketConfig {
    /// 并发客户端上限（超出时新连接被拒绝）
    #[serde(default = "default_ws_max_clients")]
    pub max_clients: usize,

    #[serde(default = "default_ws_heartbeat")]
    pub heartbeat_interval_secs: u64,
}

fn default_ws_max_clients() -> usize {
    1000
}
fn default_ws_heartbeat() -> u64 {
    30
}

impl Default for WebSocketConfig {
    fn default() -> Self {
        Self {
            max_clients: 1000,
            heartbeat_interval_secs: 30,
        }
    }
}

/// TTL 保留策略配置
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct RetentionConfig {
    /// 消息保留天数（默认 90）
    #[serde(default = "default_message_ttl_days")]
    pub message_ttl_days: u64,
    /// 会话保留天数（默认 365）
    #[serde(default = "default_session_ttl_days")]
    pub session_ttl_days: u64,
    /// 清理间隔秒数（默认 3600 = 1 小时）
    #[serde(default = "default_cleanup_interval_secs")]
    pub cleanup_interval_secs: u64,
}

fn default_message_ttl_days() -> u64 {
    90
}
fn default_session_ttl_days() -> u64 {
    365
}
fn default_cleanup_interval_secs() -> u64 {
    3600
}

impl Default for RetentionConfig {
    fn default() -> Self {
        Self {
            message_ttl_days: 90,
            session_ttl_days: 365,
            cleanup_interval_secs: 3600,
        }
    }
}

/// 存储配置
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct StorageConfig {
    #[serde(default = "default_storage_type")]
    pub storage_type: String,

    #[serde(default)]
    pub path: String,

    #[serde(default)]
    pub connection_string: String,

    /// PostgreSQL 连接池大小（仅 postgres 类型有效）
    #[serde(default = "default_pool_size")]
    pub pool_size: u32,

    /// TTL 保留策略
    #[serde(default)]
    pub retention: RetentionConfig,

    /// 内存会话上限（`null` / 0 = 不限制）。
    ///
    /// 多 bot 后会话数 = bot 数 × 活跃聊天数；超限时最旧的会话**仅从内存淘汰**，
    /// 数据库行与历史消息保留（RFC-0002 §6.3 #3）。100 bot 级部署建议设为
    /// 20000–50000，配合 `retention.sessionTtlDays` 一起收敛。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_sessions: Option<usize>,
}

fn default_storage_type() -> String {
    "sqlite".to_string()
}
fn default_pool_size() -> u32 {
    10
}

impl Default for StorageConfig {
    fn default() -> Self {
        Self {
            storage_type: "sqlite".to_string(),
            path: String::new(),
            connection_string: String::new(),
            pool_size: 10,
            retention: RetentionConfig::default(),
            max_sessions: None,
        }
    }
}

/// 日志配置
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct LoggingConfig {
    #[serde(default = "default_log_level")]
    pub level: String,

    #[serde(default = "default_log_format")]
    pub format: String,

    #[serde(default = "default_log_output")]
    pub output: String,

    /// 日志时间戳的时区：`local`（跟随 `TZ`，RFC3339 带偏移）/ `utc`（默认 `Z` 结尾）。
    ///
    /// `local` 依赖系统时区库：Docker 镜像已内置 tzdata；裸机/systemd/Windows 用 OS 的。
    /// 无法解析时区时会退回 UTC，不会失败。也可用 `EASYBOT_LOG_TIMEZONE` 覆盖。
    #[serde(default = "default_log_timezone")]
    pub timezone: String,

    /// `output: "file"` 时的文件位置与轮转策略
    #[serde(default)]
    pub file: FileLoggingConfig,
}

/// 文件日志的文件位置与轮转策略（仅 `logging.output: "file"` 生效）
///
/// 轮转按**大小**触发（logrotate 风格）：当前写入 `easybot.log`，写满后依次
/// 重命名为 `easybot.log.1`、`.2` …，超过 `maxFiles` 的最旧文件被删除；
/// `compress: true` 时轮转产物为 `.gz`。
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct FileLoggingConfig {
    /// 日志文件路径。空 = `{config_dir}/logs/easybot.log`；相对路径按 `config_dir` 解析。
    #[serde(default)]
    pub path: String,

    /// 单个文件大小上限（MB）。`0` = 不按大小轮转（仅受外部/系统限制）。
    #[serde(
        default = "default_log_max_size_mb",
        rename = "maxSizeMB",
        alias = "maxSizeMb"
    )]
    pub max_size_mb: u64,

    /// 保留的轮转文件个数（不含正在写入的那个）。`0` = 轮转时直接丢弃。
    #[serde(default = "default_log_max_files")]
    pub max_files: usize,

    /// 轮转后的旧文件是否 gzip 压缩
    #[serde(default)]
    pub compress: bool,
}

fn default_log_level() -> String {
    "info".to_string()
}
fn default_log_format() -> String {
    "text".to_string()
}
fn default_log_output() -> String {
    "stdout".to_string()
}
fn default_log_timezone() -> String {
    "local".to_string()
}
fn default_log_max_size_mb() -> u64 {
    50
}
fn default_log_max_files() -> usize {
    5
}

impl Default for FileLoggingConfig {
    fn default() -> Self {
        Self {
            path: String::new(),
            max_size_mb: default_log_max_size_mb(),
            max_files: default_log_max_files(),
            compress: false,
        }
    }
}

impl Default for LoggingConfig {
    fn default() -> Self {
        Self {
            level: "info".to_string(),
            format: "text".to_string(),
            output: "stdout".to_string(),
            timezone: default_log_timezone(),
            file: FileLoggingConfig::default(),
        }
    }
}

/// Webhook 配置
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct WebhookConfig {
    pub name: String,
    pub url: String,
    pub secret: Option<String>,
    pub events: Vec<String>,
    /// 按 transport 类型过滤（`telegram`/`discord`/…）；空 = 全部
    pub platforms: Option<Vec<String>>,
    /// 按 bot 实例过滤（RFC-0002 路由身份）；空 = 全部
    #[serde(default)]
    pub bots: Option<Vec<String>>,
}

impl Default for ServerConfig {
    fn default() -> Self {
        Self {
            host: default_host(),
            port: default_port(),
            tls: TlsConfig::default(),
            cors_allowed_origins: default_cors_origins(),
            admin_password: default_admin_password(),
            service_name: default_service_name(),
        }
    }
}

#[cfg(test)]
mod logging_tests {
    use super::*;

    #[test]
    fn logging_defaults_keep_utc_compatible_rotation() {
        let cfg = LoggingConfig::default();
        assert_eq!(cfg.level, "info");
        assert_eq!(cfg.format, "text");
        assert_eq!(cfg.output, "stdout");
        // 默认跟随 TZ；容器里没有 tzdata 时 chrono 会退回 UTC，不会失败
        assert_eq!(cfg.timezone, "local");
        assert_eq!(cfg.file.max_size_mb, 50);
        assert_eq!(cfg.file.max_files, 5);
        assert!(!cfg.file.compress);
    }

    #[test]
    fn logging_parses_timezone_and_file_rotation() {
        let yaml = r#"
logging:
  level: "debug"
  output: "file"
  timezone: "utc"
  file:
    path: "/var/log/easybot/easybot.log"
    maxSizeMB: 10
    maxFiles: 2
    compress: true
"#;
        let cfg: GatewayConfig = serde_yaml::from_str(yaml).expect("parse config");
        assert_eq!(cfg.logging.level, "debug");
        assert_eq!(cfg.logging.output, "file");
        assert_eq!(cfg.logging.timezone, "utc");
        assert_eq!(
            cfg.logging.file.path,
            "/var/log/easybot/easybot.log".to_string()
        );
        assert_eq!(cfg.logging.file.max_size_mb, 10);
        assert_eq!(cfg.logging.file.max_files, 2);
        assert!(cfg.logging.file.compress);
    }

    #[test]
    fn logging_accepts_max_size_mb_alias() {
        // serde 的 camelCase 会把 max_size_mb 变成 maxSizeMb；配置里两种写法都要认
        let yaml = r#"
logging:
  file:
    maxSizeMb: 7
"#;
        let cfg: GatewayConfig = serde_yaml::from_str(yaml).expect("parse config");
        assert_eq!(cfg.logging.file.max_size_mb, 7);
        // 未写 timezone 时按默认 local，而不是解析失败
        assert_eq!(cfg.logging.timezone, "local");
    }

    #[test]
    fn logging_omitted_section_uses_defaults() {
        let cfg: GatewayConfig = serde_yaml::from_str("server:\n  port: 8080\n").expect("parse");
        assert_eq!(cfg.logging.output, "stdout");
        assert_eq!(cfg.logging.file.max_files, 5);
    }
}
