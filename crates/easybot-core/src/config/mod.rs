//! 配置加载
//!
//! 负责从文件加载 YAML 配置、解析环境变量引用、配置合并。
//! 支持从 .env 文件加载环境变量（优先级低于 shell export）。

mod home;
pub use home::*;

/// Bot 实例配置（`bots.yaml`）—— bot 定义的唯一真值（RFC-0002 D1/D2/D3）。
pub mod bots;
pub use bots::{BOTS_FILE_NAME, BotConfig, BotsError, BotsFile, SECRETS_DIR, write_secret_file};

pub mod service;
pub use service::*;

use crate::types::config::GatewayConfig;
use regex::Regex;
use std::path::Path;
use tracing::info;

/// Validate security-sensitive settings before exposing EasyBot as a service.
///
/// This deliberately returns every problem in one pass so deployment pipelines
/// can report an actionable checklist instead of failing one setting at a time.
pub fn validate_production_config(
    config: &GatewayConfig,
    admin_password: &str,
    allow_plaintext: bool,
    debug_cors: bool,
    debug_logging: bool,
) -> Result<(), Vec<String>> {
    let mut errors = Vec::new();

    // 传输安全门禁：内置 TLS（server.tls.enabled + certFile/keyFile）满足要求；
    // 否则必须显式确认 HTTP 仅用于可信反代后的内部跳转（EASYBOT_ALLOW_PLAINTEXT=true）。
    if config.server.tls.enabled {
        if config.server.tls.cert_file.trim().is_empty()
            || config.server.tls.key_file.trim().is_empty()
        {
            errors.push("server.tls.enabled requires non-empty certFile and keyFile".to_string());
        }
    } else if !allow_plaintext {
        errors.push(
            "the application listener is HTTP-only unless server.tls.enabled; terminate TLS at a \
             trusted reverse proxy or configure server.tls, and set EASYBOT_ALLOW_PLAINTEXT=true \
             to acknowledge the private HTTP hop"
                .to_string(),
        );
    }
    if debug_cors {
        errors.push("EASYBOT_DEBUG_CORS is forbidden in production".to_string());
    }
    if debug_logging {
        errors.push(
            "--debug is forbidden in production because logs may expose customer metadata"
                .to_string(),
        );
    }
    if admin_password.chars().count() < 12 {
        errors.push("admin password must contain at least 12 characters".to_string());
    }
    if !config.api.rate_limit.enabled {
        errors.push("API rate limiting must be enabled".to_string());
    }
    if config.api.rate_limit.requests_per_minute == 0 {
        errors.push("API rate limit must be greater than zero".to_string());
    }
    if config.api.raw_payload_enabled {
        errors.push("raw platform payload forwarding must be disabled".to_string());
    }
    if !config.api.metrics.enabled {
        errors.push("Prometheus metrics must be enabled".to_string());
    }
    if !(1..=10_000).contains(&config.api.websocket.max_clients) {
        errors.push("WebSocket max_clients must be between 1 and 10000".to_string());
    }
    if !(5..=300).contains(&config.api.websocket.heartbeat_interval_secs) {
        errors.push("WebSocket heartbeat interval must be between 5 and 300 seconds".to_string());
    }
    if config.server.cors_allowed_origins.is_empty() {
        errors.push("at least one explicit CORS origin is required".to_string());
    }
    for origin in &config.server.cors_allowed_origins {
        let origin = origin.trim().to_ascii_lowercase();
        if origin == "*" || origin == "null" {
            errors.push("wildcard/null CORS origins are forbidden".to_string());
        }
        if origin.starts_with("http://")
            && !origin.starts_with("http://localhost")
            && !origin.starts_with("http://127.0.0.1")
        {
            errors.push(format!("CORS origin must use HTTPS: {origin}"));
        }
    }
    for webhook in &config.webhooks {
        if !webhook.url.to_ascii_lowercase().starts_with("https://") {
            errors.push(format!(
                "production webhook must use HTTPS: {}",
                webhook.url
            ));
        }
    }

    errors.sort();
    errors.dedup();
    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors)
    }
}

/// 把 `api:` 段里文档惯用的 snake_case 键改成结构体期望的 camelCase。
///
/// 背景：`ApiConfig` 是 `rename_all = "camelCase"`，但脚手架模板、`docs/01`、
/// 测试环境配置里都写 `raw_payload_enabled` / `openapi_public` / `probe_details`。
/// serde 默认**静默忽略**未知键，表现为「按文档配了却不生效」；
/// 而改用 `#[serde(alias = ...)]` 又会在 `gateway.local.yaml` 深合并时
/// 产生 `openapiPublic` + `openapi_public` 两个键 → `duplicate field` → 整份
/// 本地覆盖被丢弃。因此在**解析前改写键名**，两条路径都安全。
pub fn normalize_api_keys(value: &mut serde_yaml::Value) {
    const ALIASES: [(&str, &str); 4] = [
        ("base_path", "basePath"),
        ("raw_payload_enabled", "rawPayloadEnabled"),
        ("openapi_public", "openapiPublic"),
        ("probe_details", "probeDetails"),
    ];
    let Some(api) = value
        .as_mapping_mut()
        .and_then(|root| root.get_mut(serde_yaml::Value::from("api")))
        .and_then(|api| api.as_mapping_mut())
    else {
        return;
    };
    for (snake, camel) in ALIASES {
        let snake_key = serde_yaml::Value::from(snake);
        let camel_key = serde_yaml::Value::from(camel);
        if api.contains_key(&camel_key) {
            // 两种写法同时出现时以 camelCase 为准（与结构体一致），丢弃别名键
            api.remove(&snake_key);
            continue;
        }
        if let Some(found) = api.remove(&snake_key) {
            api.insert(camel_key, found);
        }
    }
}

/// 从**原始 YAML** 中读取旧版 `adapters:` 段声明的平台名。
///
/// `GatewayConfig` 已经不再包含 `adapters` 字段（RFC-0002：bot 定义只在 `bots.yaml`），
/// 但旧配置里残留该段时必须**明确报错**而不是被 serde 静默忽略 —— 否则用户会看到
/// 「启动了但一个 bot 都没有」。`gateway.yaml` 与 `gateway.local.yaml` 都要检查。
pub fn legacy_adapter_platforms(value: &serde_yaml::Value) -> Vec<String> {
    value
        .get("adapters")
        .and_then(|adapters| adapters.as_mapping())
        .map(|mapping| {
            mapping
                .keys()
                .filter_map(|key| key.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

/// 同 [`legacy_adapter_platforms`]，但直接读文件（不存在视为无）。
pub async fn legacy_adapter_platforms_in_file(
    path: &Path,
) -> Result<Vec<String>, crate::types::error::GatewayError> {
    if !tokio::fs::try_exists(path).await.unwrap_or(false) {
        return Ok(Vec::new());
    }
    let value = load_config_value(path).await?;
    Ok(legacy_adapter_platforms(&value))
}

/// 加载配置文件
///
/// 从指定路径加载 YAML 配置，解析环境变量引用。
/// 支持递归的 ${VAR_NAME} 和 $VAR_NAME 语法。
pub async fn load_config(path: &Path) -> Result<GatewayConfig, crate::types::error::GatewayError> {
    let content = tokio::fs::read_to_string(path).await.map_err(|e| {
        crate::types::error::GatewayError::ConfigError(format!(
            "failed to read config file {}: {}",
            path.display(),
            e
        ))
    })?;

    // 解析环境变量引用
    let resolved = resolve_env_vars(&content);

    let mut value: serde_yaml::Value = serde_yaml::from_str(&resolved).map_err(|e| {
        crate::types::error::GatewayError::ConfigError(format!("failed to parse config: {}", e))
    })?;
    normalize_api_keys(&mut value);
    let config: GatewayConfig = serde_yaml::from_value(value).map_err(|e| {
        crate::types::error::GatewayError::ConfigError(format!("failed to parse config: {}", e))
    })?;

    validate_webhooks(&config)?;

    info!("Loaded config from {}", path.display());
    Ok(config)
}

/// 加载配置文件为原始 YAML Value（不反序列化为结构体）。
///
/// 供 `gateway.local.yaml` 等覆盖层在合并前使用：只解析环境变量引用、保持原始映射。
/// 不要像 `load_config` 那样先反序列化进 `GatewayConfig` —— 缺失键会被 serde 默认值
/// 补齐（例如 `server.host` 默认 `127.0.0.1`），再序列化回去就成了"显式字段"，
/// 合并时会覆盖基础配置的同名键（2026-08-14 生产故障根因）。
pub async fn load_config_value(
    path: &Path,
) -> Result<serde_yaml::Value, crate::types::error::GatewayError> {
    let content = tokio::fs::read_to_string(path).await.map_err(|e| {
        crate::types::error::GatewayError::ConfigError(format!(
            "failed to read config file {}: {}",
            path.display(),
            e
        ))
    })?;

    // 解析环境变量引用
    let resolved = resolve_env_vars(&content);

    let mut value: serde_yaml::Value = serde_yaml::from_str(&resolved).map_err(|e| {
        crate::types::error::GatewayError::ConfigError(format!("failed to parse config: {}", e))
    })?;
    // 覆盖层同样规范化：否则 snake_case 键会在深合并时与 base 的 camelCase 键并存
    normalize_api_keys(&mut value);
    Ok(value)
}

/// 校验配置中的 webhook URL（防 SSRF）。
///
/// 基础配置在 `load_config` 加载时校验；`gateway.local.yaml` 合并后的最终配置也需
/// 再次校验，因为本地覆盖可能新增 webhook。
pub fn validate_webhooks(config: &GatewayConfig) -> Result<(), crate::types::error::GatewayError> {
    for wh in &config.webhooks {
        validate_webhook_url(&wh.url)?;
    }
    Ok(())
}

/// SECURITY: Validate webhook URL to prevent SSRF.
///
/// Rejects non-HTTP(S) schemes and common internal target patterns.
pub fn validate_webhook_url(url: &str) -> Result<(), crate::types::error::GatewayError> {
    validate_url_for_ssrf(url).map_err(|_| {
        crate::types::error::GatewayError::ConfigError(format!(
            "Webhook URL targets an internal/blocked host: {}",
            url
        ))
    })
}

/// SSRF validation error — URL targets an internal/blocked host.
#[derive(Debug)]
pub struct SsrError;

impl std::fmt::Display for SsrError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "URL targets a blocked internal host")
    }
}

impl std::error::Error for SsrError {}

/// SECURITY: Validate a URL to prevent SSRF attacks.
///
/// Returns `Err(SsrError)` if the URL targets a known internal/blocked host.
/// Used by both webhook config and media download paths.
pub fn validate_url_for_ssrf(url: &str) -> Result<(), SsrError> {
    let lower = url.to_lowercase();
    // Reject non-HTTP(S) schemes
    if !lower.starts_with("https://") && !lower.starts_with("http://") {
        return Err(SsrError);
    }

    // Reject common SSRF targets
    let blocked_hosts: [&str; 5] = [
        "localhost",
        "127.0.0.1",
        "0.0.0.0",
        "169.254.169.254",          // AWS metadata
        "metadata.google.internal", // GCP metadata
    ];

    let host_with_path = if let Some(h) = lower.strip_prefix("https://") {
        h
    } else if let Some(h) = lower.strip_prefix("http://") {
        h
    } else {
        return Err(SsrError);
    };

    let host = host_with_path.split('/').next().unwrap_or(host_with_path);
    let host_clean = host.split(':').next().unwrap_or(host);

    if blocked_hosts.contains(&host_clean) {
        return Err(SsrError);
    }

    Ok(())
}

/// 合并配置
///
/// 将 local YAML 值递归合并到 base 中。
pub fn merge_configs(base: &mut serde_yaml::Value, local: serde_yaml::Value) {
    // 空文档（例如只含注释的 gateway.local.yaml）会解析为 Value::Null。此时应视为
    // “无覆盖”并直接返回；否则会落入下方 `(base, local) => *base = local` 分支，
    // 把整个基础配置替换为 Null，反序列化后所有字段回落默认值
    // （如 server.port 由 8081 静默变回 8080）。
    if local.is_null() {
        return;
    }
    match (base, local) {
        (base @ serde_yaml::Value::Mapping(_), serde_yaml::Value::Mapping(local_map)) => {
            // SAFETY: Already matched as Mapping in the outer pattern
            let Some(base_map) = base.as_mapping_mut() else {
                tracing::warn!(
                    "merge_configs: invariant violation — Mapping match but as_mapping_mut failed"
                );
                return;
            };
            for (key, value) in local_map {
                if base_map.contains_key(&key) && base_map[&key].is_mapping() && value.is_mapping()
                {
                    // 递归合并嵌套对象
                    merge_configs(&mut base_map[&key], value);
                } else {
                    base_map.insert(key, value);
                }
            }
        }
        (base, local) => *base = local,
    }
}

/// 从 home 目录读取 Windows NSSM 服务名（`server.serviceName`）。
///
/// updater 的 data-safety 用它检测服务是否运行中（防运行中回滚覆盖活动库）。
/// **尽力而为（best-effort）**：读取 `gateway.yaml` + `gateway.local.yaml`，按配置
/// 合并语义叠加后取 `server.serviceName`；任一文件缺失/解析失败/键不存在时回退
/// 默认 `EasyBot`（`manage-service.ps1 install` 注册的服务名）。
///
/// 同步实现（`Updater::new` 在 async 上下文之外构造）。服务名不依赖 `${VAR}`
/// 替换，故不做环境变量解析。
pub fn resolve_service_name_from_home(home: &Path) -> String {
    const DEFAULT_SERVICE_NAME: &str = "EasyBot";

    let Some(mut merged) = read_config_value_sync(&home.join("gateway.yaml")) else {
        return DEFAULT_SERVICE_NAME.to_string();
    };
    if let Some(local) = read_config_value_sync(&home.join("gateway.local.yaml")) {
        merge_configs(&mut merged, local);
    }
    merged
        .get("server")
        .and_then(|s| s.get("serviceName"))
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .unwrap_or(DEFAULT_SERVICE_NAME)
        .to_string()
}

/// 同步读取并解析单个 YAML 配置文件（供 `resolve_service_name_from_home` 用）。
fn read_config_value_sync(path: &Path) -> Option<serde_yaml::Value> {
    let content = std::fs::read_to_string(path).ok()?;
    serde_yaml::from_str(&content).ok()
}

/// 从配置主目录加载 `.env` 文件
///
/// 将 `.env` 中的变量注入进程环境，但不会覆盖已存在的环境变量。
/// 这意味着 shell `export`、Docker `environment:` 等方式设置的变量
/// 优先级高于 `.env` 文件中的同名变量。
///
/// 若 `.env` 文件不存在，静默返回 Ok(())。
pub fn load_env(paths: &EasyBotPaths) -> Result<(), crate::types::error::GatewayError> {
    let env_path = &paths.env_path;
    if !env_path.exists() {
        tracing::info!(".env file not found at {}, skipping", env_path.display());
    } else {
        load_dotenv_file(env_path)?;
    }

    load_secret_files()?;
    Ok(())
}

fn load_dotenv_file(env_path: &Path) -> Result<(), crate::types::error::GatewayError> {
    // SECURITY: Check file permissions on Unix (should be 0600)
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if let Ok(metadata) = std::fs::metadata(env_path) {
            let mode = metadata.permissions().mode();
            // Check if group or other have read access
            if mode & 0o077 != 0 {
                tracing::warn!(
                    ".env file {} has overly permissive permissions ({:o}). \
                     Run: chmod 600 {}",
                    env_path.display(),
                    mode & 0o777,
                    env_path.display()
                );
            }
        }
    }

    // dotenvy::from_path 默认不覆盖已存在的环境变量
    dotenvy::from_path(env_path).map_err(|e| {
        crate::types::error::GatewayError::ConfigError(format!(
            "failed to load .env file {}: {}",
            env_path.display(),
            e
        ))
    })?;

    tracing::info!("Loaded environment variables from {}", env_path.display());
    Ok(())
}

/// Load deployment secrets from files without exposing their values through
/// the container environment. Only the documented allowlist is accepted.
fn load_secret_files() -> Result<(), crate::types::error::GatewayError> {
    const SECRET_VARS: &[&str] = &[
        "EASYBOT_ADMIN_PASSWORD",
        "DATABASE_URL",
        "TELEGRAM_BOT_TOKEN",
        "DISCORD_BOT_TOKEN",
        "FEISHU_APP_ID",
        "FEISHU_APP_SECRET",
        "QQ_APP_ID",
        "QQ_CLIENT_SECRET",
    ];

    for variable in SECRET_VARS {
        let file_variable = format!("{variable}_FILE");
        let Ok(path) = std::env::var(&file_variable) else {
            continue;
        };
        if path.trim().is_empty() {
            continue;
        }
        if std::env::var_os(variable).is_some() {
            return Err(crate::types::error::GatewayError::ConfigError(format!(
                "{variable} and {file_variable} are mutually exclusive"
            )));
        }
        let metadata = std::fs::symlink_metadata(&path).map_err(|e| {
            crate::types::error::GatewayError::ConfigError(format!(
                "failed to inspect {file_variable} path {path}: {e}"
            ))
        })?;
        if metadata.file_type().is_symlink() || !metadata.is_file() {
            return Err(crate::types::error::GatewayError::ConfigError(format!(
                "{file_variable} must reference a regular file, not a symlink"
            )));
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            if metadata.permissions().mode() & 0o077 != 0 {
                return Err(crate::types::error::GatewayError::ConfigError(format!(
                    "{file_variable} path must not grant group or other permissions"
                )));
            }
        }
        if metadata.len() > 64 * 1024 {
            return Err(crate::types::error::GatewayError::ConfigError(format!(
                "{file_variable} exceeds the 64 KiB secret size limit"
            )));
        }
        let value = std::fs::read_to_string(&path).map_err(|e| {
            crate::types::error::GatewayError::ConfigError(format!(
                "failed to read {file_variable} path {path}: {e}"
            ))
        })?;
        let value = value.trim_end_matches(['\r', '\n']);
        if value.is_empty() || value.contains(['\0', '\r', '\n']) {
            return Err(crate::types::error::GatewayError::ConfigError(format!(
                "{file_variable} must contain a non-empty single-line text secret"
            )));
        }
        let escaped = value
            .replace('\\', "\\\\")
            .replace('$', "\\$")
            .replace('"', "\\\"");
        dotenvy::from_read(format!("{variable}=\"{escaped}\"\n").as_bytes()).map_err(|e| {
            crate::types::error::GatewayError::ConfigError(format!(
                "failed to load {file_variable}: {e}"
            ))
        })?;
    }
    Ok(())
}

/// 生成 `.env.example` 文件内容
///
/// 列出所有已知环境变量及说明，供用户复制为 `.env` 后填入令牌和密钥。
pub fn generate_env_example() -> String {
    r#"# EasyBot 环境变量（此文件只放**密钥**）
#
# 复制为 .env（0600）后填入令牌/密码；.env 已在 .gitignore 中。
# Shell export / Docker environment 优先于本文件的值。
#
# bot 定义在 {配置目录}/bots.yaml —— 这里不声明 bot，也没有「设了环境变量就自动启用」。
# bots.yaml 里可用 ${VAR} 引用这里的变量；更推荐直接用管理后台（Bots 页）或
# `easybot bots set`，密钥会落到 {配置目录}/secrets/bot-<id>.token（0600）。
#
# 独立运行:
#   easybot --init            # 生成 gateway.yaml / .env / bots.yaml（TTY 下引导建第一个 bot）
#   vim {配置目录}/.env        # 填密钥（可选：也可以在 Web 页直接填）
#   easybot doctor            # 体检
#   easybot --debug
#
# Docker Compose:
#   cp .env.example .env && vim .env && docker compose up -d
#   首启若检测到凭据且没有 bots.yaml，会一次性生成（EASYBOT_BOOTSTRAP_BOTS=0 关闭）；
#   之后请在管理后台「Bots」页维护。
#   Compose 默认只把 EasyBot 发布到宿主机 127.0.0.1。

# Telegram Bot Token（从 @BotFather 获取）
# TELEGRAM_BOT_TOKEN=123456:ABC-DEF1234ghIkl-zyx57W2v1u123ew11

# Discord Bot Token
# DISCORD_BOT_TOKEN=your_discord_bot_token

# 飞书/Lark 应用凭据
# FEISHU_APP_ID=cli_xxxxxxxxxxxx
# FEISHU_APP_SECRET=xxxxxxxxxxxxxxxxxxxxxxxx

# QQ 机器人凭据（AppId 作为 app_id，AppSecret 作为 token）
# QQ_APP_ID=your_qq_app_id
# QQ_CLIENT_SECRET=your_qq_client_secret

# 个人微信：无凭据。新建 platform: wechat 的 bot 后扫码登录即可。

# 管理后台登录密码（生产环境至少 12 个字符）
# EASYBOT_ADMIN_PASSWORD=replace-with-a-long-random-password

# PostgreSQL（可选；默认 SQLite）
# DATABASE_URL=postgresql://user:password@localhost:5432/easybot

# 日志时间戳时区：local（跟随 TZ，RFC3339 带偏移）/ utc（Z 结尾）。默认 local。
# EASYBOT_LOG_TIMEZONE=local

# 容器时区（镜像内置 tzdata）
# TZ=Asia/Shanghai

# 调试/接线开关（对应 gateway.yaml 的 api.*，二选一即可）
# EASYBOT_RAW_PAYLOAD_ENABLED=true     # WebSocket 事件透传平台原始 payload
# EASYBOT_OPENAPI_PUBLIC=true          # 公开 /openapi.json 与 /swagger（仅本地/内网）
# EASYBOT_PROBE_DETAILS=true           # /live 与 /health 返回 version/uptime

# 生产环境安全门禁：--production 或 EASYBOT_ENV=production（强制签名/密码/限流等检查）
# EASYBOT_ENV=production

# 仅当可信反向代理已终止 TLS 时启用；不要用于公网明文服务
# EASYBOT_ALLOW_PLAINTEXT=true

# Compose：宿主机端口与绑定地址（仅编排层使用，不是应用配置）
# EASYBOT_BIND_ADDRESS=127.0.0.1
# EASYBOT_PORT=8080
"#
    .to_string()
}

/// 解析内容中的环境变量引用
///
/// 支持语法:
/// - ${VAR_NAME}
/// - $VAR_NAME
///
/// 跳过 YAML 注释行（以 # 开头，可含前导空格），防止注释中的 ${...} 被误解析。
fn resolve_env_vars(content: &str) -> String {
    resolve_env_vars_with(content, |name| std::env::var(name).ok())
}

/// 同 [`resolve_env_vars`]，但由调用方提供变量查找函数（可测试、可注入）。
///
/// 语法：`${VAR_NAME}` / `$VAR_NAME`；以 `#` 开头的注释行不替换
/// （避免注释里的 `${...}` 被误解析）。未定义的变量替换为空串。
pub(crate) fn resolve_env_vars_with(
    content: &str,
    resolve: impl Fn(&str) -> Option<String>,
) -> String {
    let re = Regex::new(r"\$\{([^}]+)\}|\$([A-Za-z_][A-Za-z0-9_]*)").unwrap();
    content
        .lines()
        .map(|line| {
            // 跳过注释行
            if line.trim_start().starts_with('#') {
                return line.to_string();
            }
            re.replace_all(line, |caps: &regex::Captures| {
                let var_name = caps
                    .get(1)
                    .or_else(|| caps.get(2))
                    .map(|m| m.as_str())
                    .unwrap_or("");
                resolve(var_name).unwrap_or_else(|| {
                    tracing::warn!(
                        "Environment variable '{}' not set, using empty string",
                        var_name
                    );
                    String::new()
                })
            })
            .to_string()
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// 生成默认配置/// 生成默认配置
pub fn generate_default_config() -> String {
    r#"# EasyBot 默认配置（由 `easybot --init` 生成）
#
# 文件分工（RFC-0002 之后）：
#   gateway.yaml          ← 本文件：服务端/存储/日志/插件等**全局**配置
#   gateway.local.yaml    ← 本机覆盖（不进版本控制）
#   bots.yaml             ← **bot 实例的唯一真值**（管理后台「Bots」页 / `easybot bots`）
#   .env / 环境变量        ← 只放密钥（bots.yaml 用 ${VAR} 引用；也可用 secrets/ 文件）
#
# 注意：旧版的 `adapters:` 段与「设了凭据环境变量就自动启用」已取消（v0.0.48）。
# gateway.yaml 里出现 `adapters:` 会直接拒绝启动。
#
# 配置文件支持环境变量引用语法：${VAR_NAME}（未设置时展开为空字符串）

server:
  host: "127.0.0.1"              # 生产环境改 0.0.0.0（或用反代）
  port: 8080
  # 管理后台登录密码；也可用 EASYBOT_ADMIN_PASSWORD 环境变量（或 *_FILE）。
  # 留空 = 禁用管理后台登录；生产环境建议 ≥ 12 个字符。
  adminPassword: ""
  # Windows NSSM 服务名（easybot update/rollback 的回滚保护检测用）。
  serviceName: "EasyBot"
  # TLS：默认由受信反向代理终止（Caddy/nginx）。可选内置 TLS（HTTPS 监听）：
  #   tls:
  #     enabled: true
  #     certFile: "certs/fullchain.pem"   # PEM 证书链
  #     keyFile: "certs/privkey.pem"      # PEM 私钥（建议 0600）
  # 未启用内置 TLS 时，生产环境仍需 EASYBOT_ALLOW_PLAINTEXT=true 确认 HTTP 仅用于反代后的内网跳转。

api:
  basePath: "/api/v1"
  websocket:
    maxClients: 1000             # 并发 WebSocket 客户端上限
    heartbeatIntervalSecs: 30    # 心跳间隔（秒，5–300）
  # Prometheus 指标：端点是 {basePath}{metrics.path} → 默认 /api/v1/metrics
  # （**不是** /metrics），且需要 Bearer api-key（MetricsRead 权限）。
  #   metrics:
  #     enabled: true
  #     path: "/metrics"         # 相对 basePath 的路径
  # 透传各平台原始 payload 到 WebSocket 事件（仅调试用，默认关闭）
  # rawPayloadEnabled: ${EASYBOT_RAW_PAYLOAD_ENABLED:-false}
  # 公开 OpenAPI 规格（/openapi.json + /swagger）。默认 false：
  #   /openapi.json 需要 Bearer api-key；/swagger 不挂载。
  # 只在本地开发 / 受信网络打开 —— 公开规格等于把完整攻击面交给扫描器。
  # openapiPublic: ${EASYBOT_OPENAPI_PUBLIC:-false}
  # 在 /api/v1/live 与 /health 中返回 version / schema_version / uptime。
  # 默认 false（公网探针不泄漏精确版本号）；内网监控可打开。
  # probeDetails: ${EASYBOT_PROBE_DETAILS:-false}
  # 速率限制（按 API Key / IP 滑动窗口）
  # rateLimit:
  #   enabled: true
  #   requestsPerMinute: 60
  #   burstSize: 10

storage:
  storageType: "sqlite"          # sqlite / postgres（postgres 用 connectionString 或 DATABASE_URL）
  path: ""                       # 空 = {配置目录}/data/gateway.db
  connectionString: ""
  poolSize: 10                   # 仅 postgres
  # maxSessions: 20000           # 内存会话上限（多 bot 大部署建议显式设置）
  retention:
    messageTtlDays: 90           # 消息保留天数
    sessionTtlDays: 365          # 会话保留天数
    cleanupIntervalSecs: 3600    # 清理 + WAL checkpoint 间隔

logging:
  level: "info"                  # debug / info / warn / error
  format: "text"                 # text / json
  output: "stdout"               # stdout / file
  timezone: "local"              # local（RFC3339 带偏移）/ utc（Z 结尾）
  # file:                        # 仅 output: "file" 时生效（按大小轮转）
  #   path: ""                   # 空 = {配置目录}/logs/easybot.log
  #   maxSizeMB: 50              # 单文件上限；0 = 不按大小轮转
  #   maxFiles: 5
  #   compress: true

# ── Webhook（事件外发，可选）────────────────────────────────
# webhooks:
#   - name: "my-service"
#     url: "https://example.com/webhook"
#     secret: "${WEBHOOK_SECRET}"
#     events: ["message.inbound"]
#     bots: ["telegram-work"]        # 只外发指定 bot 的事件（可选）

# ── 插件系统（市场 + 开发者工作流）──────────────────────────
# 插件目录默认为 {config_dir}/plugins；可在 gateway.local.yaml 覆盖。
# 生产模式（--production / EASYBOT_ENV=production）要求插件已签名且发布者受信任。
plugins:
  directory: "plugins"
  autoLoad: true
  verifySignatures: true
  allowUntrusted: false
  # 官方撤销列表（#279）：签名 JSON（generatedAt/expiresAt/sequenceNumber/records/signature）；
  # 刷新：easybot plugin revocations-refresh（配置 URL 后宿主启动也会每 6h 后台刷新）
  # revocationListUrl: "https://raw.githubusercontent.com/EasyIndie/EasyBot-Registry/main/revocations.json"
  revocationPublisher: "EasyIndie"
  allowStaleRevocations: false   # 非生产模式下允许过期列表继续安装（生产模式始终拒绝）
  # 受信任发布者公钥（发布者标识 → base64 ed25519 公钥）。
  # 官方发布者公钥随版本内置；社区发布者通过 PR 登记，或用户显式信任：
  #   easybot plugin trust <publisher> --public-key "<base64 公钥>"
  trustedPublishers:
    EasyIndie: "rNLowg/ZHXoUKgbHiOfD55PIDT2f0F0EdyUaZnSldtg="
  # 插件注册源（Taps 模型）：可添加任意第三方目录仓库作为社区源
  registries:
    - name: "official"
      kind: "github"
      owner: "EasyIndie"
      repo: "EasyBot-Registry"
"#
    .to_string()
}

/// 生成 `gateway.local.yaml` 示例内容
///
/// 只承载 **非 bot** 的配置覆盖。bot 定义不在这里 —— 见 `{config_dir}/bots.yaml`
/// （RFC-0002 D1/D2：单一真值，不再有凭据环境变量自动检测）。
/// 该文件不会上传到版本控制（已写入 .gitignore）。
pub fn generate_local_config_example() -> String {
    r#"# EasyBot 本地配置覆盖（高级用法）
#
# 此文件只用于覆盖 gateway.yaml 中的非 bot 配置。
#
# 机器人（bot）不在这里配置：bot 定义的唯一真值是 bots.yaml，
# 请用管理界面（Bots 页）或 `easybot bots` 命令维护。
# 旧版的 adapters: 段与「设环境变量即自动启用」已取消
# （见 docs/other/rfc-0002-multi-bot-instances.md）。
#
# 高级场景:
#   - 覆盖服务器端口: server.port: 9090
#   - 调整日志级别: logging.level: debug

# ── 服务端覆盖 ─────────────────────────────
# server:
#   port: 9090
"#
    .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Mutex, MutexGuard, OnceLock};

    // Environment variables are process-global. Keep tests that call `load_env`
    // serialized so temporary *_FILE variables cannot leak into another test.
    static ENV_LOCK: OnceLock<Mutex<()>> = OnceLock::new();

    fn env_lock() -> MutexGuard<'static, ()> {
        ENV_LOCK
            .get_or_init(|| Mutex::new(()))
            .lock()
            .expect("environment test lock poisoned")
    }

    #[test]
    fn test_resolve_env_vars() {
        // SAFETY: 测试环境，单线程执行
        unsafe { std::env::set_var("TEST_VAR", "hello") };
        let result = resolve_env_vars("prefix_${TEST_VAR}_suffix");
        assert_eq!(result, "prefix_hello_suffix");
        // SAFETY: 测试环境，单线程执行
        unsafe { std::env::remove_var("TEST_VAR") };
    }

    #[test]
    fn test_resolve_env_vars_missing() {
        let result = resolve_env_vars("${MISSING_VAR}");
        assert_eq!(result, "");
    }

    #[test]
    fn test_resolve_env_vars_skips_comments() {
        // SAFETY: 测试环境，单线程执行
        unsafe { std::env::set_var("MY_VAR", "hello") };
        // 注释行中的 ${MY_VAR} 不应被解析
        let content = "# ${MY_VAR}\nkey: \"${MY_VAR}\"\n# secret: \"${WEBHOOK_SECRET}\"\n";
        let result = resolve_env_vars(content);
        // 注释行保持原样
        assert!(
            result.starts_with("# ${MY_VAR}"),
            "comment line should not be resolved"
        );
        assert!(
            result.contains("# secret: \"${WEBHOOK_SECRET}\""),
            "comment line should not be resolved"
        );
        // 非注释行正常解析
        assert!(
            result.contains("key: \"hello\""),
            "non-comment line should be resolved"
        );
        // SAFETY: 测试环境，单线程执行
        unsafe { std::env::remove_var("MY_VAR") };
    }

    #[test]
    fn test_merge_configs() {
        let mut base: serde_yaml::Value = serde_yaml::from_str(
            r#"
server:
  port: 8080
  host: "0.0.0.0"
adapters:
  telegram:
    enabled: false
"#,
        )
        .unwrap();

        let local: serde_yaml::Value = serde_yaml::from_str(
            r#"
server:
  port: 9090
adapters:
  telegram:
    enabled: true
    token: "test-token"
"#,
        )
        .unwrap();

        merge_configs(&mut base, local);

        assert_eq!(base["server"]["port"], 9090);
        assert_eq!(base["server"]["host"], "0.0.0.0"); // 未覆盖
        assert_eq!(base["adapters"]["telegram"]["enabled"], true);
        assert_eq!(base["adapters"]["telegram"]["token"], "test-token");
    }

    #[test]
    fn test_merge_configs_preserves_enabled_false_through_deserialize() {
        // 模拟用户场景：
        //   gateway.yaml: adapter 有 token 但无 enabled（auto-detect）
        //   gateway.local.yaml: enabled: false（显式禁用）
        // 合并后反序列化回 GatewayConfig，AdapterConfig.enabled 应为 Some(false)
        let base_yaml = r#"
server:
  port: 8080
adapters:
  telegram:
    token: "${TELEGRAM_BOT_TOKEN}"
"#;
        let local_yaml = r#"
adapters:
  telegram:
    enabled: false
"#;

        let base_val: serde_yaml::Value =
            serde_yaml::from_str(base_yaml).expect("base yaml should parse");
        let local_val: serde_yaml::Value =
            serde_yaml::from_str(local_yaml).expect("local yaml should parse");

        let mut merged = base_val.clone();
        merge_configs(&mut merged, local_val);

        // 验证 merged Value 包含 enabled: false
        assert_eq!(merged["adapters"]["telegram"]["enabled"], false);
        assert_eq!(
            merged["adapters"]["telegram"]["token"],
            "${TELEGRAM_BOT_TOKEN}"
        );

        // `GatewayConfig` 已不含 adapters 字段（RFC-0002），但残留段必须能被**检测到**
        // —— 启动时会据此拒绝，避免「静默忽略 → 一个 bot 都没起」。
        assert_eq!(
            legacy_adapter_platforms(&merged),
            vec!["telegram".to_string()],
            "legacy adapters: 段必须可被检测"
        );

        // 反序列化不该因为多出 adapters: 而失败（未知字段被忽略），
        // 这样 helper 的报错信息才是唯一提示来源。
        let config: GatewayConfig =
            serde_yaml::from_value(merged).expect("merged value should deserialize");
        assert_eq!(config.server.port, 8080);
    }

    #[test]
    fn test_merge_local_raw_value_preserves_base_server_host() {
        // 回归（2026-08-14 生产故障）：gateway.local.yaml 只写 adapters 时，不得把
        // server.host 覆盖为结构体 serde 默认值 127.0.0.1。base 经 load_config 等价
        // 反序列化（显式 server.host 0.0.0.0），local 经 load_config_value 等价原始
        // Value 解析（不注入默认值），合并后 server.host 应保留 0.0.0.0。
        let base: GatewayConfig = serde_yaml::from_str(
            r#"
server:
  host: "0.0.0.0"
  port: 8080
"#,
        )
        .expect("base should parse");

        // 模拟 load_config_value：仅解析为原始 Value，不反序列化结构体
        let local: serde_yaml::Value = serde_yaml::from_str(
            r#"
adapters:
  wechat:
    enabled: false
"#,
        )
        .expect("local should parse");

        let base_val = serde_yaml::to_value(&base).unwrap();
        let mut merged = base_val;
        merge_configs(&mut merged, local);
        let config: GatewayConfig =
            serde_yaml::from_value(merged.clone()).expect("merged should parse");

        assert_eq!(
            config.server.host, "0.0.0.0",
            "base server.host 不得被默认值覆盖"
        );
        assert_eq!(config.server.port, 8080);
        assert_eq!(
            legacy_adapter_platforms(&merged),
            vec!["wechat".to_string()],
            "local 覆盖里的 legacy adapters: 也要能被检测（启动时会报错）"
        );
    }

    #[test]
    fn test_merge_configs_null_local_is_noop() {
        // 回归：只含注释的 gateway.local.yaml 解析为 Value::Null。若 merge_configs
        // 落入 `(base, local) => *base = local` 分支，会把整个基础配置替换为 Null，
        // 反序列化后所有字段回落默认值（server.port 8080）。Null local 必须是 no-op。
        let base = serde_yaml::from_str::<serde_yaml::Value>("server:\n  port: 9090\n")
            .expect("base should parse");
        let mut merged = base;
        merge_configs(&mut merged, serde_yaml::Value::Null);
        let config: GatewayConfig = serde_yaml::from_value(merged).expect("merged should parse");
        assert_eq!(
            config.server.port, 9090,
            "Null local 不得把端口重置为默认值"
        );
    }

    #[tokio::test]
    async fn test_load_config_value_no_default_injection() {
        // 回归：load_config_value 返回的原始 Value 只含文件里的键；若误用 load_config
        // 反序列化会注入 serde 默认值（server.host=127.0.0.1），合并时覆盖基础配置。
        let dir =
            std::env::temp_dir().join(format!("easybot-config-test-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("gateway.local.yaml");
        std::fs::write(&path, "adapters:\n  wechat:\n    enabled: false\n").unwrap();

        let value = load_config_value(&path).await.expect("load should succeed");

        assert!(
            value.get("server").is_none(),
            "原始 Value 不应注入 server 默认键: {value:?}"
        );
        assert_eq!(
            value["adapters"]["wechat"]["enabled"],
            serde_yaml::Value::Bool(false)
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_admin_password_accepts_camelcase_yaml_key() {
        // 回归保护：gateway.yaml 中的 adminPassword（camelCase）必须正确映射到
        // Rust 字段 server.admin_password（snake_case）。该映射由 ServerConfig 上的
        // #[serde(rename_all = "camelCase")] 提供，防止未来改动误删此属性。
        let yaml = r#"
server:
  host: "127.0.0.1"
  port: 8080
  adminPassword: "543859230"
"#;
        let config: GatewayConfig = serde_yaml::from_str(yaml).expect("yaml should parse");
        assert_eq!(config.server.admin_password, "543859230");
    }

    #[test]
    fn test_service_name_accepts_camelcase_yaml_key() {
        // 回归保护：gateway.yaml 中的 serviceName（camelCase）必须正确映射到
        // Rust 字段 server.service_name（snake_case），且未配置时回退默认 "EasyBot"。
        let yaml = r#"
server:
  host: "127.0.0.1"
  port: 8080
  serviceName: "EasyBotTest"
"#;
        let config: GatewayConfig = serde_yaml::from_str(yaml).expect("yaml should parse");
        assert_eq!(config.server.service_name, "EasyBotTest");

        let minimal: GatewayConfig =
            serde_yaml::from_str("server:\n  host: \"127.0.0.1\"\n").expect("yaml should parse");
        assert_eq!(minimal.server.service_name, "EasyBot");
    }

    #[test]
    fn test_resolve_service_name_from_home_custom() {
        let dir = std::env::temp_dir().join(format!("easybot-svcname-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("gateway.yaml"),
            "server:\n  host: \"127.0.0.1\"\n  serviceName: \"EasyBotTest\"\n",
        )
        .unwrap();

        assert_eq!(resolve_service_name_from_home(&dir), "EasyBotTest");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_resolve_service_name_from_home_local_overrides_base() {
        // gateway.local.yaml 合并后覆盖 base 的同名 serviceName
        let dir =
            std::env::temp_dir().join(format!("easybot-svcname-local-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("gateway.yaml"),
            "server:\n  host: \"127.0.0.1\"\n  serviceName: \"EasyBot\"\n",
        )
        .unwrap();
        std::fs::write(
            dir.join("gateway.local.yaml"),
            "server:\n  serviceName: \"EasyBot-Prod\"\n",
        )
        .unwrap();

        assert_eq!(resolve_service_name_from_home(&dir), "EasyBot-Prod");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_resolve_service_name_from_home_default() {
        // 文件缺失 / 键缺失 → 回退默认 EasyBot
        let dir =
            std::env::temp_dir().join(format!("easybot-svcname-none-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!(resolve_service_name_from_home(&dir), "EasyBot");
        std::fs::write(dir.join("gateway.yaml"), "server:\n  host: \"127.0.0.1\"\n").unwrap();
        assert_eq!(resolve_service_name_from_home(&dir), "EasyBot");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_load_env_creates_variables() {
        let _env_lock = env_lock();
        use std::fs;
        let dir = std::env::temp_dir().join("easybot_env_test_basic");
        let _ = fs::create_dir_all(&dir);
        fs::write(dir.join(".env"), "TEST_ENV_VAR=from_file\n").unwrap();

        let paths = EasyBotPaths::new(dir.clone()).unwrap();
        assert!(load_env(&paths).is_ok());
        assert_eq!(std::env::var("TEST_ENV_VAR").unwrap(), "from_file");

        // SAFETY: 测试环境，单线程执行
        unsafe { std::env::remove_var("TEST_ENV_VAR") };
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_load_env_missing_file_returns_ok() {
        let _env_lock = env_lock();
        let dir = std::env::temp_dir().join("easybot_env_test_missing");
        let paths = EasyBotPaths::new(dir.clone()).unwrap();
        // .env 不存在 -> 应静默返回 Ok
        assert!(load_env(&paths).is_ok());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_load_env_does_not_override_existing() {
        let _env_lock = env_lock();
        use std::fs;
        let dir = std::env::temp_dir().join("easybot_env_test_override");
        let _ = fs::create_dir_all(&dir);
        // .env 中说 "file_value"
        fs::write(dir.join(".env"), "OVERRIDE_ME=file_value\n").unwrap();

        // 但环境变量已被设置为 "shell_value"
        // SAFETY: 测试环境，单线程执行
        unsafe { std::env::set_var("OVERRIDE_ME", "shell_value") };

        let paths = EasyBotPaths::new(dir.clone()).unwrap();
        assert!(load_env(&paths).is_ok());
        // dotenvy 默认不覆盖已有变量
        assert_eq!(std::env::var("OVERRIDE_ME").unwrap(), "shell_value");

        // SAFETY: 测试环境，单线程执行
        unsafe { std::env::remove_var("OVERRIDE_ME") };
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_load_env_reads_secret_file() {
        let _env_lock = env_lock();
        use std::fs;
        let dir =
            std::env::temp_dir().join(format!("easybot_secret_file_test_{}", std::process::id()));
        let _ = fs::create_dir_all(&dir);
        let secret = dir.join("telegram_token");
        fs::write(&secret, "token-from-file\n").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&secret, fs::Permissions::from_mode(0o600)).unwrap();
        }
        // SAFETY: this test owns these variables for the duration of the call.
        unsafe {
            std::env::remove_var("TELEGRAM_BOT_TOKEN");
            std::env::set_var("TELEGRAM_BOT_TOKEN_FILE", &secret);
        }

        let paths = EasyBotPaths::new(dir.clone()).unwrap();
        assert!(load_env(&paths).is_ok());
        assert_eq!(
            std::env::var("TELEGRAM_BOT_TOKEN").unwrap(),
            "token-from-file"
        );

        unsafe {
            std::env::remove_var("TELEGRAM_BOT_TOKEN");
            std::env::remove_var("TELEGRAM_BOT_TOKEN_FILE");
        }
        let _ = fs::remove_dir_all(&dir);
    }

    /// 仓库里 `gateway.yaml` 必须与 `--init` 生成的模板**完全一致**。
    ///
    /// 历史问题：仓库根有一份手写 `gateway.yaml`，`--init` 另有 `generate_default_config()`，
    /// 两者长期漂移 —— 仓库那份更新了 bots.yaml 模型，脚手架那份还在教「设环境变量即自动启用」，
    /// 于是 `easybot --init` 生成的配置照做反而不生效。
    #[test]
    fn repo_gateway_yaml_matches_init_template() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../gateway.yaml");
        let on_disk = std::fs::read_to_string(&path).expect("repo gateway.yaml should exist");
        assert_eq!(
            on_disk,
            generate_default_config(),
            "gateway.yaml drifted from generate_default_config(); run `easybot --init --dir <tmp>` and copy gateway.yaml"
        );
    }

    /// 同理：`.env.example` 必须与 `generate_env_example()` 一致（`--init` 写的是 `.env`）。
    #[test]
    fn repo_env_example_matches_generator() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.env.example");
        let on_disk = std::fs::read_to_string(&path).expect("repo .env.example should exist");
        assert_eq!(
            on_disk,
            generate_env_example(),
            ".env.example drifted from generate_env_example()"
        );
    }

    /// 模板不得再出现已废弃的能力（否则用户照模板配置会「配了不生效」）。
    #[test]
    fn templates_do_not_advertise_removed_features() {
        let config = generate_default_config();
        // 注释里允许提到这些词（用于说明「已取消/不支持」），只检查**生效的配置行**
        let effective: String = config
            .lines()
            .filter(|line| !line.trim_start().starts_with('#'))
            .collect::<Vec<_>>()
            .join("\n");
        for obsolete in [
            "adapters:", // v0.0.48 取消：出现即拒绝启动
            "sslMode",   // 从未被读取（已删除字段）
            "certFile",  // TLS 不由本监听器终止
        ] {
            assert!(
                !effective.contains(obsolete),
                "gateway.yaml 模板（非注释部分）仍包含已废弃配置 `{obsolete}`"
            );
        }
        // 「设环境变量就自动启用」是旧模型，模板不得再这样描述
        assert!(
            !config.contains("无需在配置文件中声明适配器"),
            "gateway.yaml 模板仍在描述「环境变量自动启用」的历史模型"
        );
        // websocket 段只允许 maxClients / heartbeatIntervalSecs
        let ws_block: Vec<&str> = config
            .lines()
            .skip_while(|line| !line.trim_start().starts_with("websocket:"))
            .take(4)
            .collect();
        assert!(
            !ws_block.iter().any(|line| line.contains("enabled")),
            "websocket.enabled 从未被读取，不得出现在模板里: {ws_block:?}"
        );

        let env = generate_env_example();
        for obsolete in ["WECHAT_BOT_TOKEN", "EASYBOT_RAW_PAYLOAD=", "即可自动启用"] {
            assert!(
                !env.contains(obsolete),
                ".env.example 仍包含已废弃内容 `{obsolete}`"
            );
        }
    }

    /// 模板必须能被自己的结构体解析（防止模板写错键名，例如 `sslMode` 之类的笔误）。
    #[test]
    fn default_config_template_roundtrips() {
        let value: serde_yaml::Value = serde_yaml::from_str(&generate_default_config())
            .expect("template should be valid YAML");
        let parsed: GatewayConfig =
            serde_yaml::from_value(value).expect("template should deserialize into GatewayConfig");
        let defaults = GatewayConfig::default();
        assert_eq!(parsed.server.port, defaults.server.port);
        assert_eq!(parsed.api.base_path, defaults.api.base_path);
        assert_eq!(parsed.storage.storage_type, defaults.storage.storage_type);
        assert_eq!(parsed.logging.level, defaults.logging.level);
        assert_eq!(parsed.plugins.directory, defaults.plugins.directory);
        assert!(
            legacy_adapter_platforms(&serde_yaml::from_str(&generate_default_config()).unwrap())
                .is_empty(),
            "模板不得包含 adapters:"
        );
    }

    #[test]
    fn test_generate_env_example_contains_expected_vars() {
        let content = generate_env_example();
        assert!(content.contains("TELEGRAM_BOT_TOKEN"));
        assert!(content.contains("DISCORD_BOT_TOKEN"));
        assert!(content.contains("FEISHU_APP_ID"));
        assert!(content.contains("FEISHU_APP_SECRET"));
        assert!(content.contains("QQ_CLIENT_SECRET"));
        assert!(content.contains("QQ_APP_ID"));
        assert!(content.contains("DATABASE_URL"));
    }

    #[test]
    fn test_generate_env_example_contains_allow_plaintext() {
        let content = generate_env_example();
        assert!(content.contains("EASYBOT_ALLOW_PLAINTEXT"));
    }

    #[test]
    fn test_generate_env_example_contains_admin_password() {
        let content = generate_env_example();
        assert!(content.contains("EASYBOT_ADMIN_PASSWORD"));
    }

    #[test]
    fn test_generate_env_example_does_not_enable_plaintext_by_default() {
        let content = generate_env_example();
        assert!(
            !content
                .lines()
                .any(|line| line == "EASYBOT_ALLOW_PLAINTEXT=true")
        );
    }

    #[test]
    fn test_generate_local_config_example_points_to_bots_yaml() {
        let content = generate_local_config_example();
        // RFC-0002 D1/D2：适配器不再写在 gateway.local.yaml，而是 bots.yaml（唯一真值）
        assert!(
            content.contains("bots.yaml"),
            "template must point to bots.yaml, got:
{content}"
        );
        assert!(
            !content.lines().any(|line| line.trim_start() == "adapters:"),
            "legacy adapters: section must be gone"
        );
        assert!(content.contains("本地配置覆盖"));
        assert!(content.contains("server:"));
    }

    #[test]
    fn production_config_accepts_hardened_reverse_proxy_deployment() {
        let mut config = GatewayConfig::default();
        config.server.cors_allowed_origins = vec!["https://console.example.com".into()];

        assert!(
            validate_production_config(&config, "a-strong-admin-password", true, false, false)
                .is_ok()
        );
    }

    #[test]
    fn production_config_reports_all_unsafe_settings() {
        let mut config = GatewayConfig::default();
        config.server.cors_allowed_origins = vec!["*".into(), "http://console.example.com".into()];
        config.api.rate_limit.enabled = false;
        config.api.raw_payload_enabled = true;

        let errors = validate_production_config(&config, "short", false, true, true).unwrap_err();
        assert!(errors.iter().any(|e| e.contains("HTTP-only")));
        assert!(errors.iter().any(|e| e.contains("12 characters")));
        assert!(errors.iter().any(|e| e.contains("rate limiting")));
        assert!(errors.iter().any(|e| e.contains("raw platform payload")));
        assert!(errors.iter().any(|e| e.contains("wildcard/null")));
        assert!(errors.iter().any(|e| e.contains("must use HTTPS")));
        assert!(errors.iter().any(|e| e.contains("DEBUG_CORS")));
        assert!(errors.iter().any(|e| e.contains("--debug")));
    }

    #[test]
    fn production_config_native_tls_gate() {
        let mut base = GatewayConfig::default();
        base.server.cors_allowed_origins = vec!["https://console.example.com".into()];

        // 1) 未启用内置 TLS 且未确认给反代 → 拒绝
        let errors =
            validate_production_config(&base, "a-strong-admin-password", false, false, false)
                .unwrap_err();
        assert!(errors.iter().any(|e| e.contains("HTTP-only")));

        // 2) 启用内置 TLS 但缺 certFile/keyFile → 拒绝
        let mut config = base.clone();
        config.server.tls.enabled = true;
        let errors =
            validate_production_config(&config, "a-strong-admin-password", true, false, false)
                .unwrap_err();
        assert!(errors.iter().any(|e| e.contains("certFile")));

        // 3) 启用内置 TLS 且配置了 certFile/keyFile（无需 ALLOW_PLAINTEXT）→ 通过
        config.server.tls.cert_file = "/etc/easybot/certs/fullchain.pem".into();
        config.server.tls.key_file = "/etc/easybot/certs/privkey.pem".into();
        validate_production_config(&config, "a-strong-admin-password", false, false, false)
            .expect("native TLS satisfies the production transport gate");
    }
}
