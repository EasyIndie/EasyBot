//! `easybot doctor` / `easybot status`：部署体检与运行态查看。
//!
//! - `doctor`：**离线**检查（配置/权限/凭据/存储/端口/nofile/插件签名），
//!   一次性列出所有问题与修复建议；`--json` 供 CI。
//! - `status`：**在线**读取运行中实例（`/health` + `/bots`），需要 API Key。

use crate::tr;
use easybot_core::config::{BotConfig, BotsFile, EasyBotPaths};
use std::path::Path;

/// 体检结果等级
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Level {
    Ok,
    Warn,
    Error,
}

impl Level {
    fn as_str(self) -> &'static str {
        match self {
            Level::Ok => "OK",
            Level::Warn => "WARN",
            Level::Error => "ERROR",
        }
    }
    fn icon(self) -> &'static str {
        match self {
            Level::Ok => "✓",
            Level::Warn => "!",
            Level::Error => "✗",
        }
    }
}

#[derive(Debug)]
pub struct Check {
    pub name: &'static str,
    pub level: Level,
    pub detail: String,
    pub hint: Option<String>,
}

impl Check {
    fn ok(name: &'static str, detail: impl Into<String>) -> Self {
        Self {
            name,
            level: Level::Ok,
            detail: detail.into(),
            hint: None,
        }
    }
    fn warn(name: &'static str, detail: impl Into<String>, hint: impl Into<String>) -> Self {
        Self {
            name,
            level: Level::Warn,
            detail: detail.into(),
            hint: Some(hint.into()),
        }
    }
    fn error(name: &'static str, detail: impl Into<String>, hint: impl Into<String>) -> Self {
        Self {
            name,
            level: Level::Error,
            detail: detail.into(),
            hint: Some(hint.into()),
        }
    }
}

/// 内置适配器的平台名（用于判断 bots.yaml 里的 platform 是否有实现）
const BUILTIN_PLATFORMS: &[&str] = &["telegram", "discord", "feishu", "qq", "wechat"];

/// 执行全部体检项，返回 `(checks, has_error)`
pub async fn run_doctor(paths: &EasyBotPaths, json: bool) -> anyhow::Result<bool> {
    let mut checks = Vec::new();

    // 1) gateway.yaml 存在性
    checks.push(if paths.config_file.exists() {
        Check::ok("config_file", paths.config_file.display().to_string())
    } else {
        Check::warn(
            "config_file",
            tr!("{} 不存在（将使用内置默认值）", paths.config_file.display()),
            tr!("运行 `easybot --init` 生成默认配置"),
        )
    });

    let config = if paths.config_file.exists() {
        easybot_core::config::load_config(&paths.config_file)
            .await
            .ok()
    } else {
        None
    };

    // 2) gateway.yaml / gateway.local.yaml 残留 adapters:
    let legacy = easybot_core::config::legacy_adapter_platforms_in_file(&paths.config_file)
        .await
        .unwrap_or_default();
    checks.push(if legacy.is_empty() {
        Check::ok("legacy_adapters", "no adapters: section")
    } else {
        Check::error(
            "legacy_adapters",
            tr!(
                "gateway.yaml 仍包含 adapters:（{}）—— 自 RFC-0002 起会拒绝启动",
                format!("{legacy:?}")
            ),
            tr!("运行 `easybot bots import` 后删除 adapters: 段"),
        )
    });

    // 3) bots.yaml 解析 + 校验（含 tokenFile）
    let mut model: Option<BotsFile> = None;
    let bots_check = match BotsFile::load(&paths.bots_file) {
        Ok(file) => {
            let enabled = file.enabled().count();
            model = Some(file.clone());
            if file.bots.is_empty() {
                Check::warn(
                    "bots_yaml",
                    tr!("bots.yaml 存在但没有 bot 定义"),
                    tr!("在管理后台 Bots 页新建，或 `easybot bots add --id … --platform …`"),
                )
            } else {
                Check::ok(
                    "bots_yaml",
                    tr!("{} 个 bot（{} 启用）", file.bots.len(), enabled),
                )
            }
        }
        Err(easybot_core::config::BotsError::Io { ref source, .. })
            if source.kind() == std::io::ErrorKind::NotFound =>
        {
            Check::warn(
                "bots_yaml",
                tr!("{} 不存在", paths.bots_file.display()),
                tr!("在管理后台 Bots 页新建，或 `easybot bots import` / `easybot bots add …`"),
            )
        }
        Err(error) => Check::error(
            "bots_yaml",
            error.to_string(),
            tr!("修复 bots.yaml（`easybot doctor` 会列出全部校验问题）"),
        ),
    };
    checks.push(bots_check);

    // 4) bots.yaml 权限
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if let Ok(meta) = std::fs::metadata(&paths.bots_file) {
            let mode = meta.permissions().mode() & 0o777;
            checks.push(if mode & 0o077 == 0 {
                Check::ok("bots_yaml_permissions", format!("{mode:o}"))
            } else {
                Check::error(
                    "bots_yaml_permissions",
                    tr!("权限 {} 过宽（可能含凭据）", format!("{mode:o}")),
                    format!("chmod 600 {}", paths.bots_file.display()),
                )
            });
        }
    }

    // 5) 每个 bot：platform 是否有实现 / 凭据 / dataDir
    if let Some(model) = model.as_ref() {
        let plugin_platforms = installed_plugin_platforms(&paths.plugins_dir);
        for bot in &model.bots {
            checks.push(check_bot_platform(bot, &plugin_platforms));
            checks.push(check_bot_credential(bot));
            checks.push(check_bot_data_dir(paths, bot));
        }
        checks.push(check_nofile(model.bots.len()));
    }

    // 6) 存储：SQLite 可写 + schema 版本
    if let Some(cfg) = config.as_ref() {
        checks.push(check_storage(paths, cfg).await);
    }

    // 7) 管理后台密码
    let password_set = std::env::var("EASYBOT_ADMIN_PASSWORD")
        .map(|v| !v.is_empty())
        .unwrap_or(false)
        || config
            .as_ref()
            .and_then(|c| {
                Some(c.server.admin_password.as_str())
                    .map(|p| !p.is_empty() && p != "change-me-in-production")
            })
            .unwrap_or(false);
    checks.push(if password_set {
        Check::ok("admin_password", tr!("已配置"))
    } else {
        Check::warn(
            "admin_password",
            tr!("未配置管理后台密码（/admin 登录会被拒绝）"),
            tr!("设置 EASYBOT_ADMIN_PASSWORD 或 server.adminPassword"),
        )
    });

    // 8) 端口占用
    if let Some(cfg) = config.as_ref() {
        checks.push(check_port(&cfg.server.host, cfg.server.port));
        checks.push(check_tls(&cfg.server.tls));
    }

    let has_error = checks.iter().any(|c| c.level == Level::Error);
    if json {
        let items: Vec<serde_json::Value> = checks
            .iter()
            .map(|c| {
                serde_json::json!({
                    "name": c.name,
                    "level": c.level.as_str(),
                    "detail": c.detail,
                    "hint": c.hint,
                })
            })
            .collect();
        println!("{}", serde_json::to_string_pretty(&items)?);
    } else {
        println!("EasyBot doctor — {}", paths.home.display());
        for c in &checks {
            println!(
                "  {} [{:<5}] {:<22} {}",
                c.level.icon(),
                c.level.as_str(),
                c.name,
                c.detail
            );
            if let Some(hint) = &c.hint {
                println!("{}", tr!("        ↳ 修复：{}", hint));
            }
        }
        let errors = checks.iter().filter(|c| c.level == Level::Error).count();
        let warns = checks.iter().filter(|c| c.level == Level::Warn).count();
        println!(
            "\n{}",
            tr!(
                "{} 项错误 / {} 项警告 / {} 项检查",
                errors,
                warns,
                checks.len()
            )
        );
    }
    Ok(has_error)
}

fn installed_plugin_platforms(plugins_dir: &Path) -> Vec<String> {
    let mut platforms = Vec::new();
    let Ok(entries) = std::fs::read_dir(plugins_dir) else {
        return platforms;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        let manifest = path.join("plugin.yaml");
        let Ok(content) = std::fs::read_to_string(&manifest) else {
            continue;
        };
        // 只读 name 字段（避免依赖 plugin-system 特性的类型）
        if let Ok(value) = serde_yaml::from_str::<serde_yaml::Value>(&content)
            && let Some(name) = value.get("name").and_then(|n| n.as_str())
        {
            platforms.push(name.to_string());
        }
    }
    platforms
}

fn check_bot_platform(bot: &BotConfig, plugins: &[String]) -> Check {
    if BUILTIN_PLATFORMS.contains(&bot.platform.as_str())
        || plugins.iter().any(|p| p == &bot.platform)
    {
        Check::ok("bot.platform", format!("{} → {}", bot.id, bot.platform))
    } else {
        Check::error(
            "bot.platform",
            tr!(
                "{}: 平台 '{}' 未注册（无内置支持/插件）",
                bot.id,
                bot.platform
            ),
            tr!("安装对应插件，或修正 platform 拼写"),
        )
    }
}

fn check_bot_credential(bot: &BotConfig) -> Check {
    let credential_free = matches!(bot.platform.as_str(), "wechat");
    if bot.token.is_some() || bot.api_key.is_some() || bot.token_file.is_some() || credential_free {
        Check::ok("bot.credential", tr!("{}: 已配置", bot.id))
    } else {
        Check::warn(
            "bot.credential",
            tr!("{}: 未配置凭据（连接会失败）", bot.id),
            tr!("在 Bots 页填写 token，或 `easybot bots set … --token-env VAR`"),
        )
    }
}

fn check_bot_data_dir(paths: &EasyBotPaths, bot: &BotConfig) -> Check {
    let dir = bot
        .data_dir
        .as_deref()
        .map(std::path::PathBuf::from)
        .map(|p| {
            if p.is_absolute() {
                p
            } else {
                paths.home.join(p)
            }
        })
        .unwrap_or_else(|| paths.home.join("bots").join(&bot.id));
    match std::fs::create_dir_all(&dir) {
        Ok(()) => Check::ok("bot.data_dir", format!("{}: {}", bot.id, dir.display())),
        Err(e) => Check::error(
            "bot.data_dir",
            tr!("{}: 无法创建 {}（{}）", bot.id, dir.display(), e),
            tr!("检查目录权限，或在 bots.yaml 改 dataDir"),
        ),
    }
}

fn check_nofile(bot_count: usize) -> Check {
    #[cfg(unix)]
    {
        // 每个 bot 约 5–10 个 fd（socket/TLS/文件）
        let needed = (bot_count.max(1) * 10 + 256) as u64;
        if let Ok(limit) = rlimit_nofile() {
            return if limit < needed {
                Check::warn(
                    "nofile",
                    tr!(
                        "ulimit -n = {}，{} 个 bot 建议 ≥ {}",
                        limit,
                        bot_count,
                        needed
                    ),
                    tr!("提高 LimitNOFILE / ulimit -n（多 bot 场景常见瓶颈）"),
                )
            } else {
                Check::ok("nofile", tr!("ulimit -n = {}（建议 ≥ {}）", limit, needed))
            };
        }
    }
    // Windows 没有 /proc/self/limits（句柄上限由 CRT/系统管理）
    #[cfg(not(unix))]
    let _ = bot_count;
    Check::ok("nofile", "skip")
}

#[cfg(unix)]
fn rlimit_nofile() -> Result<u64, ()> {
    // 通过 /proc 读取 soft limit，避免引入 libc 依赖
    let content = std::fs::read_to_string("/proc/self/limits").map_err(|_| ())?;
    for line in content.lines() {
        if line.starts_with("Max open files") {
            let soft = line.split_whitespace().nth(3).ok_or(())?;
            return soft.parse::<u64>().map_err(|_| ());
        }
    }
    Err(())
}

async fn check_storage(
    paths: &EasyBotPaths,
    cfg: &easybot_core::types::config::GatewayConfig,
) -> Check {
    if cfg.storage.storage_type == "postgres" {
        return match easybot_core::storage::postgres::create_pool(
            &cfg.storage.connection_string,
            cfg.storage.pool_size,
        )
        .await
        {
            Ok(pool) => match easybot_core::storage::migration::get_current_version_pg(&pool).await
            {
                Ok(version) => compare_schema(version),
                Err(e) => Check::error(
                    "storage",
                    tr!("PostgreSQL 版本读取失败: {}", e),
                    tr!("检查 DATABASE_URL 权限"),
                ),
            },
            Err(e) => Check::error(
                "storage",
                tr!("PostgreSQL 连接失败: {}", e),
                tr!("检查 DATABASE_URL / 网络 / 凭据"),
            ),
        };
    }

    let db_path = if cfg.storage.path.trim().is_empty() {
        paths.db_path.clone()
    } else {
        std::path::PathBuf::from(&cfg.storage.path)
    };
    match easybot_core::storage::sqlite::create_pool(&db_path).await {
        Ok(pool) => match easybot_core::storage::migration::get_current_version(&pool).await {
            Ok(version) => compare_schema(version),
            Err(e) => Check::error(
                "storage",
                tr!("SQLite 版本读取失败: {}", e),
                tr!("检查数据库文件权限"),
            ),
        },
        Err(e) => Check::error(
            "storage",
            tr!("SQLite 无法打开 {}: {}", db_path.display(), e),
            tr!("检查目录权限 / 磁盘空间"),
        ),
    }
}

fn compare_schema(version: i64) -> Check {
    let expected = easybot_core::storage::migration::SCHEMA_VERSION;
    if version == expected {
        Check::ok("storage", format!("schema v{version}"))
    } else if version < expected {
        Check::warn(
            "storage",
            tr!(
                "schema v{} < 二进制期望 v{}（启动时会自动迁移）",
                version,
                expected
            ),
            tr!("备份后启动网关即可自动迁移"),
        )
    } else {
        Check::error(
            "storage",
            tr!(
                "schema v{} > 二进制期望 v{}（数据库比程序新）",
                version,
                expected
            ),
            tr!("升级二进制，或从备份恢复数据库"),
        )
    }
}

/// TLS 监听方式：应用监听器仅支持 HTTP，TLS 由受信反向代理终止。
fn check_tls(tls: &easybot_core::types::config::TlsConfig) -> Check {
    if !tls.enabled {
        return Check::ok("tls", tr!("HTTP 监听（TLS 由受信反向代理终止）"));
    }
    if tls.cert_file.trim().is_empty() || tls.key_file.trim().is_empty() {
        return Check::error(
            "tls",
            tr!("server.tls.enabled 需要 certFile 与 keyFile"),
            tr!("在 gateway.yaml 配置 server.tls.certFile / keyFile"),
        );
    }
    let cert_ok = std::path::Path::new(&tls.cert_file).is_file();
    let key_ok = std::path::Path::new(&tls.key_file).is_file();
    if cert_ok && key_ok {
        Check::ok("tls", tr!("HTTPS 监听（证书 {}）", tls.cert_file))
    } else {
        Check::error(
            "tls",
            tr!("TLS 证书或私钥文件不存在"),
            tr!("检查 server.tls.certFile / keyFile 路径"),
        )
    }
}

fn check_port(host: &str, port: u16) -> Check {
    let bind_host = if host == "0.0.0.0" || host.is_empty() {
        "127.0.0.1"
    } else {
        host
    };
    match std::net::TcpListener::bind((bind_host, port)) {
        Ok(listener) => {
            drop(listener);
            Check::ok("port", tr!("{}:{} 可绑定", bind_host, port))
        }
        Err(e) if e.kind() == std::io::ErrorKind::AddrInUse => Check::warn(
            "port",
            tr!("{}:{} 已被占用", bind_host, port),
            tr!("若网关已在运行则正常；否则改 server.port"),
        ),
        Err(e) => Check::error(
            "port",
            tr!("{}:{} 绑定失败: {}", bind_host, port, e),
            tr!("检查 server.host / 防火墙 / 权限（<1024 端口需 CAP_NET_BIND_SERVICE）"),
        ),
    }
}

/// `easybot status`：读取运行中实例（需要 API Key）。
pub async fn run_status(
    paths: &EasyBotPaths,
    api_url: Option<String>,
    api_key: Option<String>,
    json: bool,
) -> anyhow::Result<()> {
    let key = api_key
        .or_else(|| std::env::var("EASYBOT_API_KEY").ok())
        .filter(|k| !k.is_empty())
        .ok_or_else(|| {
            anyhow::anyhow!(tr!(
                "status 需要管理 API Key：--api-key <KEY> 或 EASYBOT_API_KEY\n（`easybot api-key create --name ops --permissions adaptersread`）"
            ))
        })?;

    let base = match api_url {
        Some(url) => url,
        None => {
            let config = easybot_core::config::load_config(&paths.config_file)
                .await
                .ok();
            let (host, port) = config
                .map(|c| (c.server.host, c.server.port))
                .unwrap_or_else(|| ("127.0.0.1".to_string(), 8080));
            let host = if host == "0.0.0.0" || host.is_empty() {
                "127.0.0.1".to_string()
            } else {
                host
            };
            format!("http://{host}:{port}")
        }
    };
    let base = format!("{}/api/v1", base.trim_end_matches('/'));
    let http = reqwest::Client::new();

    let health: serde_json::Value = http
        .get(format!("{base}/health"))
        .bearer_auth(&key)
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    let bots: serde_json::Value = http
        .get(format!("{base}/bots?limit=500"))
        .bearer_auth(&key)
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;

    if json {
        println!(
            "{}",
            serde_json::to_string_pretty(&serde_json::json!({ "health": health, "bots": bots }))?
        );
        return Ok(());
    }

    println!(
        "EasyBot {} — status={} uptime={}s",
        health
            .get("version")
            .and_then(|v| v.as_str())
            .unwrap_or("?"),
        health.get("status").and_then(|v| v.as_str()).unwrap_or("?"),
        health.get("uptime").and_then(|v| v.as_u64()).unwrap_or(0),
    );
    let list = bots
        .get("bots")
        .and_then(|b| b.as_array())
        .cloned()
        .unwrap_or_default();
    if list.is_empty() {
        println!("{}", tr!("（没有 bot 实例）"));
        return Ok(());
    }
    println!(
        "\n{:<24} {:<12} {:<14} {:<10} LAST ERROR",
        "BOT ID", "PLATFORM", "STATE", "HEALTH"
    );
    for bot in list {
        let field = |k: &str| {
            bot.get(k)
                .and_then(|v| v.as_str())
                .unwrap_or("-")
                .to_string()
        };
        println!(
            "{:<24} {:<12} {:<14} {:<10} {}",
            field("id"),
            field("platform"),
            field("state"),
            field("health"),
            field("last_error"),
        );
    }
    Ok(())
}
