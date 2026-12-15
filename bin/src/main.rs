//! EasyBot - 即时通信网关
//!
//! 独立运行的网关服务，连接多种 IM 平台，对外提供 API 接口。
//!
//! 使用:
//!   easybot --config ./gateway.yaml
//!   easybot --dir ~/.easybot
//!   easybot init

use clap::{Parser, Subcommand};
use easybot_core::types::event::{GatewayEvent, event_types};
use std::sync::Arc;

mod bots_cli;
mod doctor;
mod i18n;
mod logging;

#[cfg(feature = "plugin-system")]
mod plugin_cli;
#[cfg(feature = "plugin-system")]
mod plugin_scaffold;
#[cfg(feature = "plugin-system")]
mod plugin_scaffold_template;

/// EasyBot 命令行参数
#[derive(Parser)]
#[command(name = "easybot", version, about = "EasyBot - IM Gateway Service")]
struct Cli {
    /// 更新相关的子命令（独立运行，不启动网关）
    #[command(subcommand)]
    command: Option<Commands>,

    /// 配置文件路径。仅指定 gateway.yaml 的位置；.env、gateway.local.yaml、数据/日志
    /// 始终从 --dir / EASYBOT_HOME / 默认目录解析，不随 --config 变化。
    #[arg(short, long)]
    config: Option<String>,

    /// 数据目录（默认为 ~/.easybot/ 或平台标准目录）。
    /// 对 update / check-update / rollback / plugin 子命令同样生效；
    /// home 解析优先级：--dir > EASYBOT_HOME > 平台默认目录。
    #[arg(long, global = true)]
    dir: Option<String>,

    /// 初始化配置目录
    #[arg(long)]
    init: bool,

    /// 调试模式（启用 DEBUG 日志）
    #[arg(short, long)]
    debug: bool,

    /// 强制执行生产环境安全门禁（也可设置 EASYBOT_ENV=production）
    #[arg(long)]
    production: bool,

    /// 输出语言（zh-CN | en-US；也可用 EASYBOT_LANG；默认 zh-CN）
    #[arg(long, global = true)]
    lang: Option<String>,
}

/// EasyBot 子命令
#[derive(Subcommand)]
enum Commands {
    /// Check for available updates (show version diff + migration plan)
    CheckUpdate,
    /// Download and install the latest version
    Update {
        /// Skip confirmation prompt
        #[arg(long)]
        yes: bool,
    },
    /// Rollback to the previous version
    Rollback {
        /// Skip confirmation prompt
        #[arg(long)]
        yes: bool,
    },
    /// bot 实例管理（bots.yaml：导入/新增/修改/删除/列表；RFC-0002）
    Bots {
        #[command(subcommand)]
        cmd: bots_cli::BotsCmd,
    },
    /// 部署体检：配置/权限/凭据/存储/端口/nofile（离线，可 --json）
    Doctor {
        /// 输出 JSON（CI 用）
        #[arg(long)]
        json: bool,
    },
    /// 查看运行中实例状态（需要管理 API Key）
    Status {
        /// 管理 API 基址（默认取配置的 host:port）
        #[arg(long)]
        api_url: Option<String>,
        /// 管理 API Key（也可用 EASYBOT_API_KEY）
        #[arg(long)]
        api_key: Option<String>,
        /// 输出 JSON
        #[arg(long)]
        json: bool,
    },
    /// API Key 管理（离线创建，明文只打印一次）
    ApiKey {
        #[command(subcommand)]
        cmd: ApiKeyCmd,
    },
    /// 插件市场与管理（安装/更新/信任/检查；需 plugin-system 特性）
    #[cfg(feature = "plugin-system")]
    Plugin {
        #[command(subcommand)]
        cmd: plugin_cli::PluginCmd,
    },
}

/// 打印启动时实际执行的数据库迁移清单（显式确认，U4）
///
/// `applied` 为 `run_migrations` 返回的本次实际执行列表；
/// 为空说明无待迁移（或迁移在另一池已执行），静默即可。
fn confirm_applied_migrations(applied: &[easybot_core::storage::migration::AppliedMigration]) {
    if applied.is_empty() {
        return;
    }
    tracing::info!("✓ 数据库迁移完成：{} 条", applied.len());
    for m in applied {
        tracing::info!("  v{}: {}", m.version, m.description);
    }
}

/// 删除指定目录中超过 `cutoff` 时间的 easybot 日志文件。
///
/// 现状是「按大小轮转」(`easybot.log` + `.1`/`.1.gz` …)，大小与份数已由
/// `logging.file.maxSizeMB/maxFiles` 兜住；这里保留 30 天清扫，主要用来清理
/// 升级前遗留的 `easybot.YYYY-MM-DD.log` 与任何异常残留。活跃文件（`active`）永不删除。
fn cleanup_old_logs(
    log_dir: &std::path::Path,
    cutoff: std::time::SystemTime,
    active: Option<&std::path::Path>,
) -> std::io::Result<()> {
    let dir = match std::fs::read_dir(log_dir) {
        Ok(d) => d,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e),
    };
    let mut deleted = 0u32;
    for entry in dir.flatten() {
        let path = entry.path();
        // 只处理 easybot 日志文件（命名以 easybot 开头且以 .log 结尾，或者是无扩展名的日期文件）
        let is_log = path
            .file_name()
            .and_then(|n| n.to_str())
            .map(|n| n.starts_with("easybot"))
            .unwrap_or(false);
        if !is_log {
            continue;
        }
        // 正在写入的文件不参与清理（空闲进程的 mtime 也可能很旧）
        if active.is_some_and(|a| a == path) {
            continue;
        }
        match entry.metadata().and_then(|m| m.modified()) {
            Ok(modified) if modified < cutoff => {
                if let Err(e) = std::fs::remove_file(&path) {
                    tracing::warn!("Failed to remove old log file {}: {}", path.display(), e);
                } else {
                    deleted += 1;
                }
            }
            Err(e) => {
                tracing::warn!("Failed to stat log file {}: {}", path.display(), e);
            }
            _ => {}
        }
    }
    if deleted > 0 {
        tracing::info!(
            "Cleaned {} old log files from {}",
            deleted,
            log_dir.display()
        );
    }
    Ok(())
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let cli = Cli::parse();
    i18n::init(cli.lang.as_deref());

    // ── 处理更新相关子命令（独立运行，不启动网关）──
    match &cli.command {
        Some(Commands::CheckUpdate) => {
            return handle_check_update(cli.dir.clone()).await;
        }
        Some(Commands::Update { yes }) => {
            return handle_update(cli.dir.clone(), *yes).await;
        }
        Some(Commands::Bots { cmd }) => {
            return bots_cli::handle(cmd.clone(), cli.dir.clone()).await;
        }
        Some(Commands::Doctor { json }) => {
            return handle_doctor(cli.dir.clone(), *json).await;
        }
        Some(Commands::Status {
            api_url,
            api_key,
            json,
        }) => {
            return handle_status(cli.dir.clone(), api_url.clone(), api_key.clone(), *json).await;
        }
        Some(Commands::ApiKey { cmd }) => {
            return handle_api_key(cmd.clone(), cli.dir.clone()).await;
        }
        Some(Commands::Rollback { yes }) => {
            return handle_rollback(cli.dir.clone(), *yes).await;
        }
        #[cfg(feature = "plugin-system")]
        Some(Commands::Plugin { cmd }) => {
            return plugin_cli::run(cmd, cli.dir.clone()).await;
        }
        None => {}
    }

    // 创建内存日志收集器（不依赖配置，提前创建供管理后台使用）
    let log_collector = Arc::new(easybot_api::log_collector::LogCollector::new(5000));

    // 处理 init 命令（独立运行，无需加载配置）
    if cli.init {
        // handle_init 内部使用 print_tree() 和 println!，无需 tracing
        return handle_init(cli).await;
    }

    // 解析配置根目录
    let home = easybot_core::config::resolve_home(cli.dir.map(std::path::PathBuf::from));
    let paths = easybot_core::config::EasyBotPaths::new(home.clone())?;
    // 日志系统尚未初始化，用 eprintln 输出启动信息
    eprintln!("EasyBot home: {}", home.display());

    // 在加载任何配置之前，先从配置主目录加载 .env 文件。
    // Shell export / Docker environment 优先于 .env（dotenvy 默认行为）。
    easybot_core::config::load_env(&paths)?;

    // 加载配置
    let mut config = if let Some(config_path) = &cli.config {
        easybot_core::config::load_config(std::path::Path::new(config_path)).await?
    } else if paths.config_file.exists() {
        easybot_core::config::load_config(&paths.config_file).await?
    } else {
        eprintln!(
            "[warn] No configuration file found at {}. Using defaults.",
            paths.config_file.display()
        );
        eprintln!("[info] Run `easybot --init` to create a default configuration.");
        easybot_core::types::config::GatewayConfig::default()
    };

    // ── bot 实例定义（bots.yaml 是唯一真值；RFC-0002 D1/D2）────────────
    // 旧 `gateway.yaml` 的 `adapters:` 段与运行期凭据环境变量自动检测均已取消。
    let bots = load_bots_or_bail(&paths).await?;

    // ── 根据配置初始化 tracing 日志系统 ─────────────────────────
    // CLI --debug 优先于配置文件中的 level
    let log_level = if cli.debug {
        "debug".to_string()
    } else {
        config.logging.level.clone()
    };
    let log_format = config.logging.format.clone();
    let log_output = config.logging.output.clone();

    use tracing_subscriber::Layer;
    use tracing_subscriber::Registry;
    use tracing_subscriber::fmt;
    use tracing_subscriber::fmt::writer::BoxMakeWriter;
    use tracing_subscriber::layer::SubscriberExt;
    use tracing_subscriber::util::SubscriberInitExt;

    // 保留文件日志的 WorkerGuard 直到进程退出，确保日志刷新
    let _file_log_guard: std::sync::Mutex<Option<tracing_appender::non_blocking::WorkerGuard>> =
        std::sync::Mutex::new(None);

    let filter = logging::build_filter(&log_level, std::env::var("RUST_LOG").ok().as_deref());
    // 内存收集器必须与控制台共用同一过滤器，否则会把所有依赖库的 TRACE/DEBUG
    // 吸入环形缓冲并把全局最大级别抬到 TRACE（详见 bin/src/logging.rs）。
    let collector_filter =
        logging::build_filter(&log_level, std::env::var("RUST_LOG").ok().as_deref());
    // 文件日志配置要活到 config 被移交给 AppState 之后（下面的保留策略日志要用）
    let file_log_cfg = config.logging.file.clone();
    // 文件日志路径：配置为空时用 {config_dir}/logs/easybot.log，相对路径按 config_dir 解析
    let log_file_path = {
        let configured = config.logging.file.path.trim();
        if configured.is_empty() {
            paths.logs_dir.join("easybot.log")
        } else {
            let candidate = std::path::Path::new(configured);
            if candidate.is_absolute() {
                candidate.to_path_buf()
            } else {
                home.join(candidate)
            }
        }
    };

    let raw_make_writer: BoxMakeWriter = match log_output.as_str() {
        "stdout" => BoxMakeWriter::new(std::io::stdout),
        "file" => {
            // 按大小轮转（logrotate 风格）：单文件上限 + 保留份数 + 可选 gzip。
            // 旧实现是 tracing_appender 的 DAILY 轮转，没有大小上限，长期运行仍会写满磁盘。
            let rotation = logging::RotationConfig {
                path: log_file_path.clone(),
                max_bytes: file_log_cfg.max_size_mb.saturating_mul(1024 * 1024),
                max_files: file_log_cfg.max_files,
                compress: file_log_cfg.compress,
            };
            match logging::SizeRotatingWriter::new(rotation) {
                Ok(writer) => {
                    let (non_blocking, guard) = tracing_appender::non_blocking(writer);
                    if let Ok(mut guard_holder) = _file_log_guard.lock() {
                        *guard_holder = Some(guard);
                    }
                    BoxMakeWriter::new(non_blocking)
                }
                Err(e) => {
                    eprintln!(
                        "[warn] Failed to create log file appender at {} (falling back to stderr): {e}",
                        log_file_path.display()
                    );
                    BoxMakeWriter::new(std::io::stderr)
                }
            }
        }
        _ => BoxMakeWriter::new(std::io::stderr),
    };

    // 最后一道出口做脱敏：适配器的 error 里常带请求 URL（Telegram 的 token 就在路径里），
    // 逐个调用点加脱敏必然漏，这里统一拦住（stdout / 文件 / JSON 全覆盖）。
    let make_writer = BoxMakeWriter::new(logging::RedactingMakeWriter::new(raw_make_writer));

    // 时间戳时区：`EASYBOT_LOG_TIMEZONE`（utc/local）优先于 logging.timezone
    let log_timezone = std::env::var("EASYBOT_LOG_TIMEZONE")
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| config.logging.timezone.clone());
    let timer = logging::log_timer(&log_timezone);

    // 时间戳要跟随 logging.timezone：ChronoLocal 输出 `+08:00` 偏移，ChronoUtc 输出 `Z`。
    // 两种 timer 是不同的泛型参数，所以用宏避免把 4 种组合各写一遍。
    macro_rules! init_subscriber {
        ($timer:expr) => {{
            if log_format == "json" {
                Registry::default()
                    .with(
                        fmt::layer()
                            .json()
                            .with_timer($timer)
                            .with_writer(make_writer)
                            .with_filter(filter),
                    )
                    .with((*log_collector).clone().with_filter(collector_filter))
                    .init();
            } else {
                Registry::default()
                    .with(
                        fmt::layer()
                            .with_timer($timer)
                            .with_writer(make_writer)
                            .with_filter(filter),
                    )
                    .with((*log_collector).clone().with_filter(collector_filter))
                    .init();
            }
        }};
    }

    match timer {
        logging::LogTimer::Local => init_subscriber!(fmt::time::ChronoLocal::rfc_3339()),
        // 保持升级前的形态：`2026-11-23T12:10:40.951998Z`（6 位小数 + Z），
        // 而不是 rfc_3339() 的 `+00:00`，避免已有日志解析规则失效。
        logging::LogTimer::Utc => init_subscriber!(fmt::time::ChronoUtc::new(
            "%Y-%m-%dT%H:%M:%S%.6fZ".to_string()
        )),
    }

    tracing::info!(
        "EasyBot configured: level={}, output={}, format={}",
        log_level,
        log_output,
        log_format
    );

    // 合并 gateway.local.yaml（存在时覆盖基础配置）
    if paths.local_config_file.exists() {
        match easybot_core::config::load_config_value(&paths.local_config_file).await {
            Ok(local_val) => {
                // 通过 YAML Value 进行递归合并
                let base_val = serde_yaml::to_value(&config).unwrap_or_default();
                let mut merged = base_val.clone();
                easybot_core::config::merge_configs(&mut merged, local_val);
                match serde_yaml::from_value::<easybot_core::types::config::GatewayConfig>(merged) {
                    Ok(c) => {
                        // 合并后再次校验 webhook（本地覆盖可能新增 webhook）
                        match easybot_core::config::validate_webhooks(&c) {
                            Ok(()) => {
                                tracing::info!(
                                    "Merged local overrides from {}",
                                    paths.local_config_file.display()
                                );
                                config = c;
                            }
                            Err(e) => {
                                tracing::warn!(
                                    "Merged local config failed webhook validation: {}. Using base config only.",
                                    e
                                );
                            }
                        }
                    }
                    Err(e) => {
                        tracing::warn!(
                            "Failed to merge local config: {}. Using base config only.",
                            e
                        );
                    }
                }
            }
            Err(e) => {
                tracing::warn!(
                    "Failed to load local config {}: {}",
                    paths.local_config_file.display(),
                    e
                );
            }
        }
    }

    // 解析插件目录（`plugins.directory` 死字段接线）。这是唯一权威来源：
    // 生产门禁扫描 / `PluginManager` 加载 / CLI 均使用同一解析结果。
    let plugins_dir =
        easybot_core::config::resolve_plugins_dir(&config.plugins.directory, &paths.home);

    let production_mode = cli.production
        || std::env::var("EASYBOT_ENV").is_ok_and(|value| value.eq_ignore_ascii_case("production"));
    if production_mode {
        let admin_password = std::env::var("EASYBOT_ADMIN_PASSWORD")
            .unwrap_or_else(|_| config.server.admin_password.clone());
        let allow_plaintext = std::env::var("EASYBOT_ALLOW_PLAINTEXT")
            .is_ok_and(|value| value.eq_ignore_ascii_case("true"));
        let debug_cors = std::env::var_os("EASYBOT_DEBUG_CORS").is_some();
        if let Err(errors) = easybot_core::config::validate_production_config(
            &config,
            &admin_password,
            allow_plaintext,
            debug_cors,
            cli.debug,
        ) {
            anyhow::bail!(
                "production readiness check failed:\n- {}",
                errors.join("\n- ")
            );
        }
        if let Err(reason) = scan_plugins_for_production(&config, &paths, &plugins_dir) {
            anyhow::bail!("{reason}");
        }
        tracing::info!("Production readiness configuration check passed");
    }

    // 初始化 rustls CryptoProvider
    // rustls 0.23 在同时启用 aws-lc-rs 和 ring 两个 crypto 后端时无法自动选择，
    // 必须显式安装默认 CryptoProvider，否则 tokio-tungstenite 的 WSS 连接会 panic。
    // 两个后端分别由 reqwest 和 tokio-tungstenite 的依赖树拉入，属于正常现象。
    if let Err(e) = rustls::crypto::aws_lc_rs::default_provider().install_default() {
        tracing::warn!("rustls CryptoProvider install failed: {:?}", e);
    }

    // 创建核心组件
    // 消息管线（入站/出站 Guard/Transform，E10）：所有入站消息经 `publish_inbound` 进入总线，
    // 出站在 `AdapterManager::send_message` 内处理。规则引擎会在后续热替换 hook 集合。
    let message_pipeline = Arc::new(easybot_core::pipeline::MessagePipeline::new());
    let event_bus = Arc::new(easybot_core::bus::EventBus::new());
    event_bus.set_pipeline(message_pipeline.clone());

    // 初始化持久化存储
    let db_path = if !config.storage.path.is_empty() {
        let p = std::path::PathBuf::from(&config.storage.path);
        // 安全检查：拒绝含 .. 的路径穿越
        if p.components().any(|c| c == std::path::Component::ParentDir) {
            anyhow::bail!("storage.path 包含非法 '..' 组件: {}", config.storage.path);
        }
        // 相对路径解析到 EasyBot 配置目录下
        if p.is_relative() {
            paths.home.join(p)
        } else {
            // 绝对路径：显式记录
            tracing::info!("使用自定义绝对路径 storage.path: {}", p.display());
            p
        }
    } else {
        paths.db_path.clone()
    };
    // 写回 config，使 API 返回的配置始终反映运行时实际路径
    config.storage.path = db_path.to_string_lossy().to_string();
    let mut auth_pool: Option<sqlx::SqlitePool> = None;
    let mut retention_pool: Option<sqlx::SqlitePool> = None;
    // 消息/会话存储是否降级为非持久化的内存库；用于让 /health、/ready 如实
    // 报告降级，而不是在数据无法落盘时仍显示健康。
    let mut storage_ephemeral = false;
    let (message_store, session_manager) = match config.storage.storage_type.as_str() {
        "postgres" => {
            let conn_str = if !config.storage.connection_string.is_empty() {
                config.storage.connection_string.clone()
            } else {
                "postgresql://localhost:5432/easybot".to_string()
            };
            // 写回 config（如使用了默认值），使 API 返回的配置始终反映实际连接串
            config.storage.connection_string = conn_str.clone();
            match easybot_core::storage::postgres::create_pool(&conn_str, config.storage.pool_size)
                .await
            {
                Ok(pool) => {
                    let applied = easybot_core::storage::postgres::run_migrations(&pool)
                        .await
                        .map_err(|e| anyhow::anyhow!("PostgreSQL migration failed: {}", e))?;
                    confirm_applied_migrations(&applied);

                    // 校验 schema 版本
                    let pg_ver = easybot_core::storage::migration::get_current_version_pg(&pool)
                        .await
                        .map_err(|e| anyhow::anyhow!("Failed to check schema version: {}", e))?;
                    if pg_ver > 0 && pg_ver != easybot_core::storage::migration::SCHEMA_VERSION {
                        anyhow::bail!(
                            "Schema version mismatch: database is v{}, binary expects v{}. \
                             Run `easybot update` to upgrade.",
                            pg_ver,
                            easybot_core::storage::migration::SCHEMA_VERSION
                        );
                    }

                    // 脱敏连接字符串：仅日志 host/db，隐藏 user:password
                    let safe_conn = conn_str.split('@').next_back().unwrap_or(&conn_str);
                    tracing::info!("PostgreSQL storage initialized: {}", safe_conn);

                    let store: Arc<dyn easybot_core::storage::SessionStore> = Arc::new(
                        easybot_core::storage::postgres::PgSessionStore::new(pool.clone()),
                    );
                    let msg_store: Arc<dyn easybot_core::storage::MessageStore> =
                        Arc::new(easybot_core::storage::postgres::PgMessageStore::new(pool));

                    let sm = Arc::new(
                        easybot_core::session::SessionManager::with_store(store)
                            .with_max_sessions(config.storage.max_sessions),
                    );
                    let loaded = sm
                        .load_from_store()
                        .await
                        .map_err(|e| anyhow::anyhow!("Failed to load sessions: {}", e))?;
                    tracing::info!("Loaded {} sessions from database", loaded);

                    (msg_store, sm)
                }
                Err(e) => {
                    return Err(anyhow::anyhow!("PostgreSQL connection failed: {}", e));
                }
            }
        }
        "sqlite" => {
            match easybot_core::storage::sqlite::create_pool(&db_path).await {
                Ok(pool) => {
                    let applied = easybot_core::storage::sqlite::run_migrations(&pool)
                        .await
                        .map_err(|e| anyhow::anyhow!("Migration failed: {}", e))?;
                    confirm_applied_migrations(&applied);

                    // 校验 schema 版本
                    let sqlite_ver = easybot_core::storage::migration::get_current_version(&pool)
                        .await
                        .map_err(|e| anyhow::anyhow!("Failed to check schema version: {}", e))?;
                    if sqlite_ver > 0
                        && sqlite_ver != easybot_core::storage::migration::SCHEMA_VERSION
                    {
                        anyhow::bail!(
                            "Schema version mismatch: database is v{}, binary expects v{}. \
                             Run `easybot update` to upgrade.",
                            sqlite_ver,
                            easybot_core::storage::migration::SCHEMA_VERSION
                        );
                    }

                    tracing::info!("SQLite storage initialized: {}", db_path.display());

                    // 使用独立连接池：Session 读取不阻塞 Message 写入（反之亦然）
                    // WAL 模式虽已支持并发读写，分离池可避免写入长事务阻塞会话查询
                    let session_pool = easybot_core::storage::sqlite::create_shared_pool(&db_path)
                        .await
                        .unwrap_or_else(|_| pool.clone());
                    // 会话池重复执行迁移（幂等，主池已执行过则返回空列表）；仅日志确认
                    if let Ok(applied) =
                        easybot_core::storage::sqlite::run_migrations(&session_pool).await
                    {
                        confirm_applied_migrations(&applied);
                    }

                    auth_pool = Some(pool.clone());
                    retention_pool = Some(pool.clone());
                    let store: Arc<dyn easybot_core::storage::SessionStore> = Arc::new(
                        easybot_core::storage::sqlite::SqliteSessionStore::new(session_pool),
                    );
                    let msg_store: Arc<dyn easybot_core::storage::MessageStore> =
                        Arc::new(easybot_core::storage::sqlite::SqliteMessageStore::new(pool));

                    let sm = Arc::new(
                        easybot_core::session::SessionManager::with_store(store)
                            .with_max_sessions(config.storage.max_sessions),
                    );
                    let loaded = sm
                        .load_from_store()
                        .await
                        .map_err(|e| anyhow::anyhow!("Failed to load sessions: {}", e))?;
                    tracing::info!("Loaded {} sessions from database", loaded);

                    (msg_store, sm)
                }
                Err(e) => {
                    // 降级到内存库前必须让用户看到：进程会继续运行，但消息历史
                    // 与 outbound journal 不会落盘，重启即丢失。给出可操作指引
                    // （常见根因是 DB 文件属主与容器运行用户不一致导致 chmod
                    // EPERM），避免运维只能靠翻日志才发现数据未落盘。
                    tracing::error!(
                        path = %db_path.display(),
                        error = %e,
                        "Failed to open SQLite database; falling back to a NON-PERSISTENT \
                         in-memory database. Message history and the outbound delivery journal \
                         will be LOST on restart. If the file exists but could not be secured, \
                         check that its owner matches the runtime user (the container image \
                         runs as uid 10001), e.g. `chown 10001:10001 {}` (including its \
                         -wal/-shm siblings).",
                        db_path.display()
                    );
                    storage_ephemeral = true;
                    // 使用内存数据库作为回退，并执行与持久化路径相同的 schema
                    // 迁移，使 API/消息持久化至少可用，而不是持续报
                    // `no such table: messages` / `outbound_deliveries`。
                    let pool = easybot_core::storage::sqlite::create_pool(std::path::Path::new(
                        ":memory:",
                    ))
                    .await
                    .expect("In-memory SQLite should always work");
                    if let Err(migration_error) =
                        easybot_core::storage::sqlite::run_migrations(&pool).await
                    {
                        tracing::error!(
                            error = %migration_error,
                            "Failed to migrate the in-memory fallback database; \
                             the gateway will run without message/session tables"
                        );
                    }
                    let msg_store: Arc<dyn easybot_core::storage::MessageStore> =
                        Arc::new(easybot_core::storage::sqlite::SqliteMessageStore::new(pool));
                    (
                        msg_store,
                        Arc::new(
                            easybot_core::session::SessionManager::new()
                                .with_max_sessions(config.storage.max_sessions),
                        ),
                    )
                }
            }
        }
        _ => {
            tracing::error!(
                storage_type = %config.storage.storage_type,
                "Unknown storage type; falling back to a NON-PERSISTENT in-memory database. \
                 Message history and the outbound delivery journal will be LOST on restart."
            );
            storage_ephemeral = true;
            // 写回 config，使 API 返回的配置始终反映实际使用的存储类型
            config.storage.storage_type = "sqlite".to_string();
            let pool = easybot_core::storage::sqlite::create_pool(std::path::Path::new(":memory:"))
                .await
                .expect("In-memory SQLite should always work");
            if let Err(migration_error) = easybot_core::storage::sqlite::run_migrations(&pool).await
            {
                tracing::error!(
                    error = %migration_error,
                    "Failed to migrate the in-memory fallback database; \
                     the gateway will run without message/session tables"
                );
            }
            let msg_store: Arc<dyn easybot_core::storage::MessageStore> =
                Arc::new(easybot_core::storage::sqlite::SqliteMessageStore::new(pool));
            (
                msg_store,
                Arc::new(easybot_core::session::SessionManager::new()),
            )
        }
    };

    // API keys require durable storage even when messages/sessions use PostgreSQL.
    // Keep the credential database separate so its Argon2 hashes and plan quotas
    // are never silently lost on restart.
    if auth_pool.is_none() {
        let auth_db_path = paths.data_dir.join("auth.db");
        let pool = easybot_core::storage::sqlite::create_pool(&auth_db_path)
            .await
            .map_err(|error| anyhow::anyhow!("Authentication database failed: {error}"))?;
        let applied = easybot_core::storage::sqlite::run_migrations(&pool)
            .await
            .map_err(|error| anyhow::anyhow!("Authentication migration failed: {error}"))?;
        confirm_applied_migrations(&applied);
        tracing::info!(path = %auth_db_path.display(), "Dedicated authentication database initialized");
        auth_pool = Some(pool);
    }

    let adapter_manager = Arc::new(
        easybot_core::adapter::AdapterManager::new()
            .with_event_bus(event_bus.clone())
            // bot 的 dataDir 相对配置根目录解析（RFC-0002 §4.1）
            .with_data_root(home.clone()),
    );
    // 初始化自引用，使后台任务能安全持有 Arc<AdapterManager>
    easybot_core::adapter::AdapterManager::init_self_ref(&adapter_manager).await;
    let auth_manager = Arc::new(easybot_core::auth::ApiKeyManager::new(auth_pool));
    auth_manager.load_from_db().await;

    // RFC-0002 D3：`bot_id = '*'` 的通配目标授权已禁止；升级时把存量通配行
    // 一次性展开为「每个现有 bot 一行」，避免新 bot 上线后旧 key 自动获得权限。
    {
        let bot_pairs: Vec<(String, String)> = bots
            .bots
            .iter()
            .map(|bot| (bot.id.clone(), bot.platform.clone()))
            .collect();
        match auth_manager.expand_wildcard_target_grants(&bot_pairs).await {
            Ok(0) => {}
            Ok(count) => tracing::warn!(
                "Expanded {count} wildcard target grant row(s) into per-bot grants (RFC-0002 D3)"
            ),
            Err(error) => tracing::error!("Failed to expand wildcard target grants: {error}"),
        }
    }

    // 注册内置适配器
    register_builtin_adapters(&adapter_manager, event_bus.clone()).await;

    // 加载并注册插件适配器，构建插件管理器（市场管理 API 用）
    //
    // 加载顺序约束：插件适配器工厂必须在 `start_all()` 之前注册，否则自动检测/
    // 健康监测遗漏插件适配器。`PluginManager::load_all` + `register_loaded` 即完成
    // 注册；构造时必须先于 `start_all`（下方 tokio::spawn）。插件注册表/信任配置
    // 变更需重启生效（v1 无热重载）。
    #[cfg(feature = "plugin-system")]
    let plugin_manager = {
        use easybot_core::plugin::manager::PluginManager;
        let manager = Arc::new(
            PluginManager::new(
                plugins_dir.clone(),
                Arc::new(tokio::sync::RwLock::new(config.plugins.clone())),
                adapter_manager.clone(),
                event_bus.clone(),
                production_mode,
            )
            .await,
        );
        if config.plugins.auto_load {
            if plugins_dir.exists() {
                tracing::info!("Loading plugins from {}", plugins_dir.display());
                let (succeeded, failed) = manager.load_all().await;
                manager.register_loaded().await;
                for result in &succeeded {
                    tracing::info!(
                        "Registered plugin adapter: {} ({})",
                        result.platform_name,
                        result.display_name
                    );
                }
                for (path, error) in &failed {
                    tracing::warn!("Failed to load plugin from {}: {}", path.display(), error);
                }
            } else {
                tracing::info!(
                    "No plugins directory at {}, skipping plugin loading",
                    plugins_dir.display()
                );
            }
        } else {
            tracing::info!("plugins.auto_load is false — skipping plugin loading at startup");
        }
        Some(manager)
    };
    #[cfg(not(feature = "plugin-system"))]
    let _plugin_manager: Option<()> = None;

    // 解析管理后台密码（优先级：EASYBOT_ADMIN_PASSWORD > gateway.yaml > 默认值）
    // ConfigManager.new() 内部也会应用此覆盖，确保热重载路径一致。
    let admin_password = std::env::var("EASYBOT_ADMIN_PASSWORD")
        .unwrap_or_else(|_| config.server.admin_password.clone());
    if admin_password.is_empty() {
        tracing::warn!(
            "管理后台密码未设置！请设置 EASYBOT_ADMIN_PASSWORD 环境变量或在 gateway.yaml 中配置 server.adminPassword。\n\
             未设置密码时管理后台登录将始终被拒绝。"
        );
    }

    // 启动会话桥接器（入站消息 → 自动创建会话 → 异步富化）
    easybot_core::session::SessionBridge::start(
        event_bus.clone(),
        session_manager.clone(),
        Some(adapter_manager.clone()),
    );

    // 启动消息持久化器（入站消息 → SQLite）
    easybot_core::session::MessagePersister::start(event_bus.clone(), message_store.clone());

    // 启动 Webhook 事件转发器
    easybot_core::webhook::WebhookDispatcher::start(event_bus.clone(), config.webhooks.clone());

    // 提取 TTL 清理所需数据（后续 config/session_manager 将被消费）
    let ttl_session_store = session_manager.store_ref();
    let ttl_session_ttl_days = config.storage.retention.session_ttl_days;
    let ttl_cleanup_interval_secs = config.storage.retention.cleanup_interval_secs;
    let ttl_config = easybot_core::storage::retention::RetentionConfig {
        message_ttl_days: config.storage.retention.message_ttl_days,
        session_ttl_days: ttl_session_ttl_days,
        cleanup_interval_secs: ttl_cleanup_interval_secs,
    };

    // 创建指标注册表
    let metrics_registry = if config.api.metrics.enabled {
        let reg = Arc::new(easybot_api::metrics::MetricsRegistry::new());
        // 真实路径是 `{api.base_path}{api.metrics.path}`（默认 `/api/v1/metrics`），
        // 而且**需要 Bearer api-key**。此前这里只打印 `metrics.path`（`/metrics`），
        // 照日志配 Prometheus 会一直拿到 404（issue #241）。
        tracing::info!(
            "Prometheus metrics enabled at {}{} (requires Bearer api-key; scrape config: docs/01 user-guide.md「可观测性」)",
            config.api.base_path,
            config.api.metrics.path
        );
        Some(reg)
    } else {
        tracing::info!("Prometheus metrics disabled");
        None
    };

    // 提前暂存 bot 模型（config 稍后会被移动进 AppState）
    let bots_for_start = bots.clone();

    // 提前暂存 session_manager 引用（稍后被移动进 AppState，但 DashMap 清理需要它）
    let sm_for_prune = session_manager.clone();

    // Runtime components use a coherent startup snapshot. Configuration
    // changes are applied through a reviewed restart, not partial hot reload.
    let config_manager = easybot_api::config_manager::ConfigManager::new(config.clone());

    // 构建应用状态
    // 运行时覆盖（EASYBOT_ADMIN_PASSWORD / EASYBOT_PORT）必须在绑定端口之前生效；
    // ConfigManager 内部也会再应用一次（幂等），保证两处看到同一份值。
    easybot_api::config_manager::ConfigManager::apply_runtime_overrides(&mut config);
    let server_config = config.server.clone();
    // 仅在 plugin-system 构建下会可变（注入 plugin_manager）；禁用时无需 mut
    #[allow(unused_mut)]
    let mut app_state = easybot_api::AppState::new(
        event_bus.clone(),
        adapter_manager.clone(),
        session_manager,
        message_store.clone(),
        auth_manager,
        config,
        config_manager,
        metrics_registry,
        log_collector,
        admin_password,
    );
    app_state.storage_ephemeral = storage_ephemeral;
    // bot CRUD 必须读写真实的配置目录（`--dir` / EASYBOT_HOME 解析结果）
    app_state.set_bots_file(paths.bots_file.clone());
    app_state.set_admin_auth_path(paths.secrets_dir.join("admin_password.hash"));

    // 注入插件管理器（/api/v1/plugins* 路由与市场管理用）
    #[cfg(feature = "plugin-system")]
    {
        // 官方撤销列表后台刷新（#279 后续）：配置了 revocationListUrl 时启动即拉取一次，
        // 之后每 6h 刷新；失败只告警（安装路径仍由 ensure_revocations_fresh 做过期门禁）。
        if app_state.config.plugins.revocation_list_url.is_some()
            && let Some(pm) = plugin_manager.clone()
        {
            tokio::spawn(async move {
                let interval = std::time::Duration::from_secs(6 * 3600);
                loop {
                    match pm.refresh_revocations().await {
                        Ok(outcome) => tracing::info!(
                            accepted_sequence = outcome.accepted_sequence,
                            added = outcome.added,
                            "revocation list refreshed"
                        ),
                        Err(e) => {
                            tracing::warn!(error = %e, "revocation list refresh failed")
                        }
                    }
                    tokio::time::sleep(interval).await;
                }
            });
            tracing::info!("Revocation list background refresh task started (interval: 6h)");
        }
        app_state.plugin_manager = plugin_manager;
    }

    // 规则引擎（声明式规则包，E8–E13）：`{plugins_dir}/rules/<pack>/rules/*.yaml`
    // 解析 → 校验 → 原子替换快照；Guard/Transform 注册到消息管线，Observe 异步订阅并热加载。
    let rules_engine = {
        use easybot_core::rules::RulesEngine;
        let engine = Arc::new(RulesEngine::new(plugins_dir.join("rules")));
        engine.set_trusted_publishers(app_state.config.plugins.trusted_publishers.keys().cloned());
        let info = engine.load_now();
        for e in &info.errors {
            tracing::warn!(source = %e.source, error = %e.message, "rules pack validation error");
        }
        tracing::info!(
            packs = info.packs.len(),
            errors = info.errors.len(),
            generation = info.generation,
            dir = %engine.rules_dir().display(),
            "rules engine loaded"
        );
        engine.attach(
            message_pipeline.clone(),
            event_bus.clone(),
            Some(adapter_manager.clone()),
        );
        engine.start();
        engine
    };
    app_state.rules_engine = Some(rules_engine);

    // ── 启动指标事件监听器（自动更新消息计数和适配器状态）──
    if let Some(ref metrics) = app_state.metrics {
        // 先用配置里的全部 bot 零初始化 adapter_status：失败的 bot 不会发 connected/disconnected
        // 事件，零初始化保证 Prometheus 仍有 bot="<id>" 0 的序列（否则整条消失，sum 也不准）。
        for bot in &bots_for_start.bots {
            metrics.set_adapter_connected(&bot.platform, &bot.id, false);
        }
        easybot_api::metrics::start_metrics_event_listener(metrics.clone(), event_bus.clone());
        easybot_api::metrics::start_integrity_metrics_refresher(
            metrics.clone(),
            app_state.auth_manager.clone(),
        );
        tracing::info!("Metrics event listener + integrity refresher started");
    }

    // ── 生产环境安全检查：内置 TLS 或显式确认前置 TLS 代理 ──
    if server_config.tls.enabled {
        tracing::info!("内置 TLS 已启用：应用监听器将终止 HTTPS（server.tls.certFile/keyFile）");
    } else if !cfg!(debug_assertions) {
        tracing::warn!(
            "EasyBot 应用监听器仅支持 HTTP。必须由可信反向代理终止 TLS，\n\
             并设置 EASYBOT_ALLOW_PLAINTEXT=true 确认仅私网代理到应用的 HTTP 跳转"
        );
        if !std::env::var("EASYBOT_ALLOW_PLAINTEXT")
            .is_ok_and(|value| value.eq_ignore_ascii_case("true"))
        {
            anyhow::bail!(
                "release 构建必须部署在可信 TLS 反向代理后，并设置 EASYBOT_ALLOW_PLAINTEXT=true"
            );
        }
        tracing::info!("已确认 TLS 由可信反向代理终止；应用 HTTP 监听器不得暴露公网");
    }

    // 打印管理后台链接
    tracing::info!(
        "🌐 Admin dashboard: http://{}:{}/admin",
        server_config.host,
        server_config.port,
    );

    // 启动 API 服务器（支持优雅关闭）
    let server = easybot_api::server::Server::new(app_state.clone(), server_config);

    let shutdown = Arc::new(tokio::sync::Notify::new());
    let sig = shutdown.clone();
    let server_handle = server
        .start(async move {
            sig.notified().await;
        })
        .await?;

    // 后台启动适配器和健康监控（不阻塞 HTTP 服务）
    let am = adapter_manager.clone();
    let cfg = bots_for_start;
    tokio::spawn(async move {
        let start_result = am.start_all(&cfg).await;
        if !start_result.succeeded.is_empty() {
            tracing::info!("Started adapters: {:?}", start_result.succeeded);
        }
        if !start_result.failed.is_empty() {
            tracing::warn!("Failed adapters: {:?}", start_result.failed);
        }
        am.start_health_monitor(tokio::time::Duration::from_secs(30))
            .await;
        tracing::info!("Adapter health monitor started");
    });

    // 启动 TTL 保留清理 worker（服务器启动后运行，避免启动时争用）
    if let Some(session_store) = ttl_session_store {
        let _jh = easybot_core::storage::retention::RetentionWorker::start(
            message_store,
            session_store,
            ttl_config,
        );
    } else {
        tracing::info!("No session store available, TTL retention disabled");
    }

    // 启动 SQLite 维护后台任务（WAL checkpoint + 增量 VACUUM）
    if let Some(ref pool) = retention_pool {
        let pool = pool.clone();
        let interval = std::time::Duration::from_secs(ttl_cleanup_interval_secs);
        tokio::spawn(async move {
            tokio::time::sleep(interval).await; // 与 RetentionWorker 相同的首次延迟
            loop {
                tokio::time::sleep(interval).await;
                // WAL checkpoint: 归零 WAL 文件，防止无限增长
                if let Err(e) = sqlx::query("PRAGMA wal_checkpoint(TRUNCATE)")
                    .execute(&pool)
                    .await
                {
                    tracing::warn!("WAL checkpoint failed: {}", e);
                }
                // 增量 VACUUM: 将已标记的空闲页归还给文件系统，防止数据库文件长期膨胀
                if let Err(e) = sqlx::query("PRAGMA incremental_vacuum")
                    .execute(&pool)
                    .await
                {
                    tracing::warn!("Incremental vacuum failed: {}", e);
                }
            }
        });
        tracing::info!("SQLite maintenance task started (interval: {:?})", interval);
    }

    // 启动 SessionManager 内存清理任务（配合 RetentionWorker 的数据库 TTL）
    let sm_prune = sm_for_prune.clone();
    tokio::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_secs(ttl_cleanup_interval_secs)).await;
        loop {
            let cutoff = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_millis() as i64
                - (ttl_session_ttl_days as i64 * 86_400_000);
            let count = sm_prune.prune_expired(cutoff);
            if count > 0 {
                tracing::info!("Cleaned {} stale sessions from memory", count);
            }
            tokio::time::sleep(std::time::Duration::from_secs(ttl_cleanup_interval_secs)).await;
        }
    });

    // 启动日志文件清理后台任务（删除超过 30 天的旧日志，防止无限堆积）
    if log_output == "file" {
        let log_dir = paths.logs_dir.clone();
        let active_log = log_file_path.clone();
        let cleanup_interval = std::time::Duration::from_secs(86_400); // 每天清理一次
        tokio::spawn(async move {
            tokio::time::sleep(cleanup_interval).await;
            loop {
                tokio::time::sleep(cleanup_interval).await;
                let cutoff =
                    std::time::SystemTime::now() - std::time::Duration::from_secs(30 * 86_400); // 30 天
                if let Err(e) = cleanup_old_logs(&log_dir, cutoff, Some(&active_log)) {
                    tracing::warn!("Log cleanup failed: {}", e);
                }
            }
        });
        tracing::info!(
            "Log retention: size rotation ({} MB x {}, compress: {}) + 30-day sweep every 24h",
            file_log_cfg.max_size_mb,
            file_log_cfg.max_files,
            file_log_cfg.compress
        );
    }

    // 发布网关启动事件
    event_bus.publish(GatewayEvent::new(
        event_types::GATEWAY_STARTED,
        "gateway",
        serde_json::json!({"version": env!("CARGO_PKG_VERSION")}),
    ));

    // 等待关闭信号
    tracing::info!("EasyBot started. Waiting for shutdown signal.");
    shutdown_signal().await?;
    tracing::info!("Shutting down...");

    // 发布网关关闭事件
    event_bus.publish(GatewayEvent::new(
        event_types::GATEWAY_STOPPING,
        "gateway",
        serde_json::json!({"reason": "user_interrupt"}),
    ));

    // 触发优雅关闭：停止接受新连接，等待现有请求完成
    shutdown.notify_waiters();
    let _ = server_handle.await;

    // 停止所有适配器（释放长连接、取消轮询）
    adapter_manager.stop_all().await;
    tracing::info!("EasyBot stopped.");

    Ok(())
}

/// Wait for the platform's normal service-stop signal. Containers and systemd
/// use SIGTERM, while interactive shells use SIGINT/Ctrl+C.
#[cfg(unix)]
async fn shutdown_signal() -> std::io::Result<()> {
    use tokio::signal::unix::{SignalKind, signal};
    let mut terminate = signal(SignalKind::terminate())?;
    tokio::select! {
        result = tokio::signal::ctrl_c() => result,
        _ = terminate.recv() => Ok(()),
    }
}

#[cfg(not(unix))]
async fn shutdown_signal() -> std::io::Result<()> {
    // Windows 上没有 SIGTERM。NSSM 停止控制台程序默认发 Ctrl+C（现有 ctrl_c 已覆盖）；
    // 同时监听 Ctrl+Break / 控制台关闭 / 系统关机，让 NSSM 的替代停止方式
    // 与系统关机都能触发同一套优雅关闭流程。
    use tokio::signal::windows::{ctrl_break, ctrl_close, ctrl_shutdown};
    let mut brk = ctrl_break()?;
    let mut close = ctrl_close()?;
    let mut shutdown = ctrl_shutdown()?;
    tokio::select! {
        result = tokio::signal::ctrl_c() => result,
        _ = brk.recv() => Ok(()),
        _ = close.recv() => Ok(()),
        _ = shutdown.recv() => Ok(()),
    }
}

/// 处理 init 命令：创建默认配置目录
/// 加载 `bots.yaml`（bot 定义的唯一真值）。
///
/// 启动门槛（RFC-0002 D1/D2）：
/// - `gateway.yaml` 仍含 `adapters:` → 拒绝启动（两套真值必然漂移）；
/// - `bots.yaml` 缺失但检测到旧凭据环境变量 → 拒绝启动并提示 `easybot bots import`；
/// - 两者都没有（全新部署）→ 创建空文件并继续（0 个 bot，打 warn）。
async fn load_bots_or_bail(
    paths: &easybot_core::config::EasyBotPaths,
) -> anyhow::Result<easybot_core::config::BotsFile> {
    use easybot_core::config::{BotsError, BotsFile};

    // 旧 `adapters:` 段（gateway.yaml 或 gateway.local.yaml）→ 拒绝启动。
    // 注意：GatewayConfig 已不含该字段，因此必须检查**原始 YAML**，
    // 否则 serde 静默忽略，用户只会看到「起了但一个 bot 都没有」。
    let mut legacy = easybot_core::config::legacy_adapter_platforms_in_file(&paths.config_file)
        .await
        .unwrap_or_default();
    for platform in easybot_core::config::legacy_adapter_platforms_in_file(&paths.local_config_file)
        .await
        .unwrap_or_default()
    {
        if !legacy.contains(&platform) {
            legacy.push(platform);
        }
    }
    if !legacy.is_empty() {
        let platforms = legacy;
        anyhow::bail!(
            "`gateway.yaml` 中仍存在 `adapters:` 段（{platforms:?}），但自 RFC-0002 起 bot 定义
             的唯一真值是 `{}`。请执行：

    easybot bots import

             然后删除 `gateway.yaml` 中的 `adapters:` 段。
             文档：docs/other/rfc-0002-multi-bot-instances.md",
            paths.bots_file.display()
        );
    }

    match BotsFile::load(&paths.bots_file) {
        Ok(file) => {
            if file.bots.is_empty() {
                eprintln!(
                    "[warn] {} 里没有任何 bot —— 网关将不启动任何平台连接（管理后台 Bots 页可添加）",
                    paths.bots_file.display()
                );
            }
            Ok(file)
        }
        Err(BotsError::Io { ref source, .. }) if source.kind() == std::io::ErrorKind::NotFound => {
            let detected: Vec<&str> = easybot_core::config::bots::LEGACY_CREDENTIAL_VARS
                .iter()
                .filter(|(_, vars)| {
                    vars.iter()
                        .all(|v| std::env::var(v).map(|val| !val.is_empty()).unwrap_or(false))
                })
                .map(|(platform, _)| *platform)
                .collect();
            if !detected.is_empty() {
                // RFC-0002 D2 的「运行期不做凭据环境变量自动检测」针对的是**每次启动**。
                // 首启（无 bots.yaml）做**一次性 bootstrap**：把检测到的平台写成
                // `${VAR}` 引用，让 Docker/裸机都不必先手工迁移才能起来。
                // 严格「配置文件先行」的部署可设 EASYBOT_BOOTSTRAP_BOTS=0 关闭。
                if std::env::var("EASYBOT_BOOTSTRAP_BOTS").is_ok_and(|v| v == "0") {
                    anyhow::bail!(
                        "检测到旧版凭据环境变量（平台：{detected:?}），但未找到 {}，\
                         且 EASYBOT_BOOTSTRAP_BOTS=0 关闭了自动引导。请手动执行：\n\n\
                             easybot bots import\n",
                        paths.bots_file.display()
                    );
                }
                let imported = BotsFile::import_legacy(detected.iter().copied());
                imported.save(&paths.bots_file)?;
                // 此时 tracing 尚未初始化 → 用 stderr 直出，避免提示被静默丢弃
                eprintln!(
                    "[warn] 未找到 {}，已按检测到的凭据环境变量（{:?}）生成初始 bot 定义。",
                    paths.bots_file.display(),
                    detected
                );
                eprintln!(
                    "[warn] 这是一次性引导：之后 bot 只以 bots.yaml 为准（管理后台 Bots 页可增删改）。"
                );
                eprintln!(
                    "[warn] 如不希望自动引导：EASYBOT_BOOTSTRAP_BOTS=0 + 手动 `easybot bots import`。"
                );
                return Ok(imported);
            }
            let empty = BotsFile::default();
            empty.save(&paths.bots_file)?;
            // tracing 尚未初始化 → stderr
            eprintln!(
                "[info] 已创建空的 bot 定义文件：{}（用 Bots 页或 `easybot bots add` 添加 bot）",
                paths.bots_file.display()
            );
            Ok(empty)
        }
        Err(error) => Err(error.into()),
    }
}

/// `--init` 的交互式向导：按需创建第一个 bot（TTY only）。
///
/// 只写 `${VAR}` 引用（密钥仍放 `.env`），因此可以安全地引导用户直接粘贴 token。
async fn init_wizard(paths: &easybot_core::config::EasyBotPaths) -> anyhow::Result<()> {
    use std::io::Write as _;

    const PLATFORMS: &[(&str, &str, &str)] = &[
        ("telegram", "Telegram", "TELEGRAM_BOT_TOKEN"),
        ("discord", "Discord", "DISCORD_BOT_TOKEN"),
        ("feishu", "飞书", "FEISHU_APP_SECRET"),
        ("qq", "QQ", "QQ_CLIENT_SECRET"),
        ("wechat", "个人微信（扫码，无凭据）", ""),
    ];

    println!("\n是否现在创建第一个 bot？[y/N] ");
    let mut answer = String::new();
    std::io::stdin().read_line(&mut answer)?;
    if !matches!(answer.trim(), "y" | "Y" | "yes") {
        println!("  已跳过。之后可用管理后台「Bots」页或 `easybot bots add`。");
        return Ok(());
    }

    println!("选择平台：");
    for (i, (_, label, _)) in PLATFORMS.iter().enumerate() {
        println!("  {}) {label}", i + 1);
    }
    print!("编号 [1]: ");
    std::io::stdout().flush()?;
    let mut choice = String::new();
    std::io::stdin().read_line(&mut choice)?;
    let index = choice.trim().parse::<usize>().unwrap_or(1);
    let (platform, label, env_var) = *PLATFORMS
        .get(index.saturating_sub(1))
        .unwrap_or(&PLATFORMS[0]);

    print!("bot id [{}]: ", platform);
    std::io::stdout().flush()?;
    let mut id = String::new();
    std::io::stdin().read_line(&mut id)?;
    let id = id.trim();
    let id = if id.is_empty() { platform } else { id };

    let mut bot = easybot_core::config::BotConfig {
        id: id.to_string(),
        platform: platform.to_string(),
        enabled: true,
        token: None,
        token_file: None,
        api_key: None,
        base_url: None,
        extra: serde_json::Value::Null,
        data_dir: None,
        locale: None,
        tags: Vec::new(),
    };

    if !env_var.is_empty() {
        print!("粘贴 {label} 的凭据（直接回车跳过，稍后可写 secrets/ 或在 Web 页填）: ");
        std::io::stdout().flush()?;
        let mut secret = String::new();
        std::io::stdin().read_line(&mut secret)?;
        let secret = secret.trim();
        if !secret.is_empty() {
            // 与 Web 页 / `bots set` 一致：密钥落到 secrets/bot-<id>.token（0600），
            // bots.yaml 只留相对路径 tokenFile。这样「换凭据」永远只有一个去处。
            let managed = easybot_core::config::BotConfig::managed_secret_path(&bot.id);
            let target = paths.secrets_dir.join(format!("bot-{}.token", bot.id));
            easybot_core::config::write_secret_file(&paths.secrets_dir, &target, secret)
                .map_err(|error| anyhow::anyhow!("写入 {} 失败: {error}", target.display()))?;
            println!(
                "  ✓ 已写入 {}（0600），bots.yaml 引用 tokenFile: {managed}",
                target.display()
            );
            bot.token_file = Some(managed);
        }
    }

    let mut model = easybot_core::config::BotsFile::load(&paths.bots_file).unwrap_or_default();
    model.bots.retain(|existing| existing.id != bot.id);
    model.bots.push(bot.clone());
    model.save(&paths.bots_file)?;
    println!(
        "  ✓ 已创建 bot '{}'（platform={}）→ {}",
        bot.id,
        bot.platform,
        paths.bots_file.display()
    );
    println!("  启动后可在 /admin 的 Bots 页继续增删改。");
    Ok(())
}

async fn handle_init(cli: Cli) -> anyhow::Result<()> {
    let home = easybot_core::config::resolve_home(cli.dir.map(std::path::PathBuf::from));
    let paths = easybot_core::config::EasyBotPaths::new(home.clone())?;

    if !paths.config_file.exists() {
        let default_config = easybot_core::config::generate_default_config();
        tokio::fs::write(&paths.config_file, &default_config).await?;
        tracing::info!(
            "Created default configuration: {}",
            paths.config_file.display()
        );

        // 同时创建 .env（若不存在）— 所有变量注释掉，用户取消注释即可使用
        let env_path = &paths.env_path;
        if !env_path.exists() {
            let env_content = easybot_core::config::generate_env_example();
            tokio::fs::write(env_path, &env_content).await?;
            tracing::info!("Created .env: {}", env_path.display());
        }

        // 同时创建 bots.yaml（若不存在）——bot 定义的唯一真值（RFC-0002）
        if !paths.bots_file.exists() {
            let empty = easybot_core::config::BotsFile::default();
            empty.save(&paths.bots_file)?;
            tracing::info!("Created bot definitions: {}", paths.bots_file.display());
        }

        // 同时创建 gateway.local.yaml（若不存在）
        // 所有适配器以注释形式列出，用户取消注释即可启用
        if !paths.local_config_file.exists() {
            let local_config = easybot_core::config::generate_local_config_example();
            tokio::fs::write(&paths.local_config_file, &local_config).await?;
            tracing::info!(
                "Created local config: {}",
                paths.local_config_file.display()
            );
        }

        // 生成平台特定服务管理文件（配置 + 管理脚本）
        for (svc_path, content) in easybot_core::config::generate_service_files(&paths) {
            if !svc_path.exists() {
                tokio::fs::write(&svc_path, &content).await?;
                // Unix: 让 .sh 脚本可执行
                #[cfg(unix)]
                if svc_path.extension().is_some_and(|e| e == "sh") {
                    use std::os::unix::fs::PermissionsExt;
                    if let Ok(perm) = std::fs::metadata(&svc_path).map(|m| m.permissions()) {
                        let mut perm = perm;
                        perm.set_mode(0o755);
                        let _ = std::fs::set_permissions(&svc_path, perm);
                    }
                }
                tracing::info!("Created: {}", svc_path.display());
            }
        }

        println!("\nEasyBot initialized at:");
        paths.print_tree();
        println!("\nNext steps:");
        println!(
            "  1. Edit {} — fill in your tokens (referenced from bots.yaml as ${{VAR}})",
            paths.env_path.display()
        );
        println!(
            "  2. Add your bot(s) in {} or via the admin UI (Bots page)",
            paths.bots_file.display()
        );
        println!("  3. Run `easybot --debug` to start locally");
        println!("  4. 体检：`easybot doctor`；查看运行态：`easybot status --api-key <KEY>`");

        // 交互式引导（仅 TTY）：直接按平台创建 bot，避免"--init 之后不知道下一步"。
        // 非交互环境（容器 / CI）保持完全静默，只在提示里给出 `bots add` 命令。
        let interactive = std::io::IsTerminal::is_terminal(&std::io::stdin())
            && std::io::IsTerminal::is_terminal(&std::io::stdout())
            && std::env::var("EASYBOT_NO_WIZARD").is_err();
        if interactive {
            if let Err(error) = init_wizard(&paths).await {
                println!("\n  （引导已跳过：{error}）");
            }
        } else {
            println!(
                "     非交互环境：用 `easybot bots add --id <ID> --platform <P> --token-env <VAR>` 建 bot"
            );
        }

        // 按平台显示服务安装指引
        if cfg!(target_os = "linux") {
            println!();
            println!("  3. Install as systemd service (recommended for production):");
            let bin_path = std::env::current_exe()
                .map(|p| p.display().to_string())
                .unwrap_or_else(|_| "/usr/local/bin/easybot".to_string());
            println!("     Binary: {}", bin_path);
            println!(
                "     cd {} && sudo ./easybot.sh install",
                paths.home.display()
            );
            println!("     sudo ./easybot.sh status");
            println!("     sudo ./easybot.sh logs");
            println!("     sudo ./easybot.sh uninstall");
            println!();
            println!("  Production: run with --production after configuring TLS/CORS/password.");
            println!("  Set EASYBOT_ALLOW_PLAINTEXT=true only behind a trusted TLS proxy.");
        } else if cfg!(target_os = "macos") {
            println!();
            println!("  3. Install as launchd service (recommended for production):");
            println!("     cd {} && ./easybot.sh install", paths.home.display());
            println!("     ./easybot.sh status");
            println!("     ./easybot.sh logs");
            println!("     ./easybot.sh uninstall");
            println!();
            println!("  Production: run with --production after configuring TLS/CORS/password.");
            println!("  Set EASYBOT_ALLOW_PLAINTEXT=true only behind a trusted TLS proxy.");
        } else if cfg!(target_os = "windows") {
            println!();
            println!(
                "  3. Install as Windows Service (recommended for production, admin required):"
            );
            println!("     Prerequisite: NSSM (choco install nssm, or https://nssm.cc)");
            println!("     cd {}", paths.home.display());
            println!("     PowerShell -ExecutionPolicy Bypass -File manage-service.ps1 install");
            println!("     PowerShell -ExecutionPolicy Bypass -File manage-service.ps1 status");
            println!("     PowerShell -ExecutionPolicy Bypass -File manage-service.ps1 logs");
            println!("     PowerShell -ExecutionPolicy Bypass -File manage-service.ps1 uninstall");
            println!();
            println!("  Production: run with --production after configuring TLS/CORS/password.");
            println!("  Set EASYBOT_ALLOW_PLAINTEXT=true only behind a trusted TLS proxy.");
        }

        println!();
        println!("Docker Compose users:");
        println!("  cp .env.example .env && vim .env && docker compose up -d");
    } else {
        tracing::info!(
            "Configuration already exists: {}",
            paths.config_file.display()
        );
        println!("\nEasyBot is already initialized at:");
        println!("  {}", home.display());
        println!(
            "\nEdit {} to update configuration.",
            paths.config_file.display()
        );
    }

    Ok(())
}

/// 生产模式插件门禁：签名扫描
///
/// 取代旧的"目录非空即拒绝"。prod 启动时逐个插件目录验签 + 检查发布者公钥信任；
/// 全部通过（或无插件）则放行。有未验签插件且 `!allow_untrusted` → 拒绝并提示
/// 走市场重装或设 `plugins.allowUntrusted: true`。dev 恒 lenient，不调用此函数。
#[cfg(feature = "plugin-system")]
fn scan_plugins_for_production(
    config: &easybot_core::types::config::GatewayConfig,
    _paths: &easybot_core::config::EasyBotPaths,
    plugins_dir: &std::path::Path,
) -> Result<(), String> {
    use easybot_core::plugin::signing::trust::TrustStore;

    let trust_store = TrustStore::load(&plugins_dir.join(".trust"));
    let unverified =
        easybot_core::plugin::scan_unverified(plugins_dir, &config.plugins, &trust_store);
    if unverified.is_empty() {
        return Ok(());
    }
    if config.plugins.allow_untrusted {
        for (name, reason) in &unverified {
            tracing::warn!(
                "plugin {name} is unverified ({reason}); allow_untrusted=true permits it in production"
            );
        }
        return Ok(());
    }
    let details: Vec<String> = unverified
        .iter()
        .map(|(name, reason)| format!("- {name}: {reason}"))
        .collect();
    Err(format!(
        "production mode refuses {} unverified plugin(s):\n{}\nReinstall via `easybot plugin install <name>` (requires a trusted publisher), or set `plugins.allowUntrusted: true` to override",
        unverified.len(),
        details.join("\n")
    ))
}

/// 插件系统未启用时的生产门禁（保持旧的"非空即拒绝"语义）
#[cfg(not(feature = "plugin-system"))]
fn scan_plugins_for_production(
    _config: &easybot_core::types::config::GatewayConfig,
    _paths: &easybot_core::config::EasyBotPaths,
    plugins_dir: &std::path::Path,
) -> Result<(), String> {
    if std::fs::read_dir(plugins_dir).is_ok_and(|mut entries| entries.next().is_some()) {
        return Err(format!(
            "production mode refuses dynamic plugins because the plugin-system feature is not enabled; empty {} or rebuild with --features plugin-system",
            plugins_dir.display()
        ));
    }
    Ok(())
}

/// 注册单个内置适配器的宏
///
/// 消除 5 个适配器注册代码的重复模式：创建 factory → 注册到 registry → 日志输出。
// 全部 adapter feature 关闭时宏无展开点 → 允许 unused_macros
#[allow(unused_macros)]
macro_rules! register_adapter {
    ($registry:expr, $eb:expr, $platform:literal, $display:literal, $ty:ty) => {{
        let eb_cloned = $eb.clone();
        let factory: easybot_core::adapter::AdapterFactory = std::sync::Arc::new(move |config| {
            let eb = eb_cloned.clone();
            Box::pin(async move {
                // trait 只在宏展开处需要（文件级 import 在无 adapter feature 时会告警）
                use easybot_core::PlatformAdapter as _;
                let mut adapter = <$ty>::new();
                adapter.set_event_bus(eb);
                let init_result = adapter
                    .init(config)
                    .await
                    .map_err(|e| format!("{} init failed: {}", $platform, e))?;
                if !init_result.ok {
                    return Err(init_result
                        .error
                        .unwrap_or_else(|| "unknown init error".to_string()));
                }
                let boxed: Box<dyn easybot_core::PlatformAdapter> = Box::new(adapter);
                Ok(boxed)
            })
        });
        // RFC-0002 D2：不再登记凭据环境变量；是否启动完全由 bots.yaml 决定
        $registry.register($platform, $display, factory).await;
        tracing::info!("Registered built-in adapter type: {}", $platform);
    }};
}

/// 注册内置适配器工厂
async fn register_builtin_adapters(
    adapter_manager: &easybot_core::adapter::AdapterManager,
    event_bus: Arc<easybot_core::bus::EventBus>,
) {
    // （全部 adapter feature 关闭）时无任何注册调用
    #[allow(unused_variables)]
    let registry = adapter_manager.registry();

    #[cfg(feature = "adapter-telegram")]
    register_adapter!(
        registry,
        event_bus,
        "telegram",
        "Telegram",
        easybot_adapter_telegram::TelegramAdapter
    );

    #[cfg(feature = "adapter-discord")]
    register_adapter!(
        registry,
        event_bus,
        "discord",
        "Discord",
        easybot_adapter_discord::DiscordAdapter
    );

    #[cfg(feature = "adapter-feishu")]
    register_adapter!(
        registry,
        event_bus,
        "feishu",
        "飞书",
        easybot_adapter_feishu::FeishuAdapter
    );

    #[cfg(feature = "adapter-qq")]
    register_adapter!(
        registry,
        event_bus,
        "qq",
        "QQ",
        easybot_adapter_qq::QqAdapter
    );

    #[cfg(feature = "adapter-wechat")]
    register_adapter!(
        registry,
        event_bus,
        "wechat",
        "个人微信",
        easybot_adapter_wechat::WeChatAdapter
    );

    #[cfg(not(any(
        feature = "adapter-telegram",
        feature = "adapter-discord",
        feature = "adapter-feishu",
        feature = "adapter-qq",
        feature = "adapter-wechat"
    )))]
    {
        let _ = event_bus;
        tracing::warn!(
            "No adapters enabled (compile with features to enable: adapter-telegram, adapter-discord, adapter-feishu, adapter-qq, adapter-wechat)"
        );
    }
}

// ══════════════════════════════════════════════════════════════════
// 更新命令处理函数
// ══════════════════════════════════════════════════════════════════

/// 处理 `easybot check-update` 命令
async fn handle_check_update(dir_override: Option<String>) -> anyhow::Result<()> {
    let home =
        easybot_core::config::resolve_home(dir_override.clone().map(std::path::PathBuf::from));
    let mut updater = easybot_core::updater::Updater::new(home);

    match updater.check_update().await {
        Ok(plan) => {
            println!("✓ Current version: v{}", plan.current_version);
            println!("✓ Latest version:  v{}", plan.target_version);
            if !plan.breaking_changes.is_empty() {
                println!("\n  ⚠ Breaking changes:");
                for c in &plan.breaking_changes {
                    println!("    • {}", c);
                }
            }
            if plan.requires_db_migration {
                println!("\n  📦 Database migrations:");
                for m in &plan.db_migrations {
                    println!("    • v{}: {}", m.version, m.description);
                }
            }
            if !plan.plugin_incompatible.is_empty() {
                println!("\n  ⚠ Incompatible plugins: {:?}", plan.plugin_incompatible);
            }
            if plan.binary_size > 0 {
                let size_mb = plan.binary_size as f64 / 1_000_000.0;
                println!("\n  📥 Download size: {:.1} MB", size_mb);
            }
            // RFC-0002：升级后 bot 定义必须来自 bots.yaml；旧配置需要一次性迁移
            let home =
                easybot_core::config::resolve_home(dir_override.map(std::path::PathBuf::from));
            let paths = easybot_core::config::EasyBotPaths::new(home)?;
            let bots_yaml = paths.bots_file.exists();
            let legacy_adapters =
                easybot_core::config::legacy_adapter_platforms_in_file(&paths.config_file)
                    .await
                    .map(|platforms| !platforms.is_empty())
                    .unwrap_or(false);
            if !bots_yaml || legacy_adapters {
                println!("\n  ⚠ 升级前需迁移 bot 配置（RFC-0002）：");
                if legacy_adapters {
                    println!("    • gateway.yaml 仍含 `adapters:`（新版本会拒绝启动）");
                }
                if !bots_yaml {
                    println!("    • 未找到 bots.yaml（bot 定义的唯一真值）");
                }
                println!(
                    "    修复：`easybot bots import`（只写 ${{VAR}} 引用）→ 删除 adapters: → 重启"
                );
            }
            println!("\n  Run `easybot update` to install, then `easybot doctor` to verify.");
            Ok(())
        }
        Err(e) => match &e {
            easybot_core::updater::types::UpdateError::AlreadyUpToDate(v) => {
                println!("✓ Already up to date (v{})", v);
                Ok(())
            }
            easybot_core::updater::types::UpdateError::RateLimited => {
                eprintln!("✗ GitHub API rate limited. Set GITHUB_TOKEN env var.");
                Ok(())
            }
            _ => {
                eprintln!("✗ Update check failed: {}", e);
                Ok(())
            }
        },
    }
}

/// 处理 `easybot update` 命令
async fn handle_update(dir_override: Option<String>, yes: bool) -> anyhow::Result<()> {
    let home = easybot_core::config::resolve_home(dir_override.map(std::path::PathBuf::from));
    let mut updater = easybot_core::updater::Updater::new(home.clone());

    println!("• Checking for updates...");
    let plan = match updater.check_update().await {
        Ok(p) => p,
        Err(e) => match &e {
            easybot_core::updater::types::UpdateError::AlreadyUpToDate(v) => {
                println!("✓ Already up to date (v{})", v);
                return Ok(());
            }
            _ => {
                eprintln!("✗ {}", e);
                return Ok(());
            }
        },
    };

    println!(
        "  Current: v{} → Latest: v{}",
        plan.current_version, plan.target_version
    );

    println!("• Running pre-flight checks...");
    let precheck = updater.run_precheck().await;

    if precheck.is_docker {
        eprintln!("✗ Running inside Docker. Use `docker compose pull` instead.");
        return Ok(());
    }
    if precheck.is_dev_mode {
        eprintln!("✗ Development mode. Auto-update not supported.");
        return Ok(());
    }
    if !precheck.disk_space_ok {
        eprintln!("✗ Insufficient disk space.");
        return Ok(());
    }
    if !precheck.permissions_ok {
        eprintln!("✗ Permission denied. Try running with sudo.");
        return Ok(());
    }
    if precheck.is_offline {
        eprintln!("✗ Offline mode.");
        return Ok(());
    }

    if !plan.breaking_changes.is_empty() {
        println!("\n  ⚠ Breaking changes:");
        for c in &plan.breaking_changes {
            println!("    • {}", c);
        }
    }
    if plan.requires_db_migration {
        println!("\n  📦 Database migrations to apply:");
        for m in &plan.db_migrations {
            println!("    • v{}: {}", m.version, m.description);
        }
    }

    if !yes {
        println!("\n  Type 'yes' to continue: ");
        use std::io::Write;
        std::io::stdout().flush()?;
        let mut input = String::new();
        std::io::stdin().read_line(&mut input)?;
        if input.trim().to_lowercase() != "yes" {
            println!("✗ Update cancelled.");
            return Ok(());
        }
    }

    println!("\n• Applying update...");
    match updater.perform_update().await {
        Ok(result) => {
            println!(
                "\n✓ Update complete: v{} → v{}",
                result.old_version, result.new_version
            );
            if result.migrations_applied > 0 {
                println!(
                    "  ✓ {} database migration(s) prepared; they will run on next startup",
                    result.migrations_applied
                );
            }
            if result.swap_scheduled {
                // Windows：二进制交换延迟到本进程退出后，由分离辅助脚本完成
                let marker = result
                    .swap_marker
                    .map(|p| p.display().to_string())
                    .unwrap_or_else(|| "<marker>".into());
                println!("\n  ⚠ Windows deferred swap scheduled:");
                println!("    • 二进制替换将在本进程退出后完成，结果见:");
                println!("      {marker}");
                println!("    • 请先停止服务再启动，让交换脚本独占 exe：");
                println!("      nssm stop EasyBot");
                println!("      （等待 marker 内容变为 OK 后再启动）");
                println!("      nssm start EasyBot");
            } else {
                println!("\n  ──────────────────────────────────────");
                println!("  Restart EasyBot to apply the update:");
                println!("    systemctl restart easybot      (systemd)");
                println!("    launchctl kickstart -k gui/$(id -u)/com.easybot.gateway  (launchd)");
                println!("    nssm restart EasyBot            (Windows NSSM)");
                println!("    docker compose restart           (Docker)");
                println!("  ──────────────────────────────────────");
            }
            println!("\n  To rollback: easybot rollback");
            Ok(())
        }
        Err(e) => {
            eprintln!("✗ Update failed: {}", e);
            Ok(())
        }
    }
}

/// 处理 `easybot rollback` 命令
async fn handle_rollback(dir_override: Option<String>, yes: bool) -> anyhow::Result<()> {
    let home = easybot_core::config::resolve_home(dir_override.map(std::path::PathBuf::from));
    let updater = easybot_core::updater::Updater::new(home);

    if !yes {
        println!("⚠ This will revert the binary and database to the previous version.");
        println!("  Type 'yes' to continue: ");
        use std::io::Write;
        std::io::stdout().flush()?;
        let mut input = String::new();
        std::io::stdin().read_line(&mut input)?;
        if input.trim().to_lowercase() != "yes" {
            println!("✗ Rollback cancelled.");
            return Ok(());
        }
    }

    println!("• Rolling back...");
    match updater.rollback().await {
        Ok(()) => {
            println!("\n✓ Rollback complete. Restart EasyBot to apply.");
            Ok(())
        }
        Err(e) => {
            eprintln!("✗ Rollback failed: {}", e);
            Ok(())
        }
    }
}

// ══════════════════════════════════════════════════════════════════
// doctor / status / api-key 子命令
// ══════════════════════════════════════════════════════════════════

/// `easybot api-key` 子命令
#[derive(Clone, clap::Subcommand)]
enum ApiKeyCmd {
    /// 创建 API Key（明文只打印一次）
    Create {
        /// 名称（用于审计/列表）
        #[arg(long)]
        name: String,
        /// 权限（逗号分隔；`*` = 全部）。如 `messages:send,adaptersread`
        #[arg(long, default_value = "*")]
        permissions: String,
        /// 有效期（如 `30d` / `12h` / `0` = 永久）
        #[arg(long, default_value = "0")]
        expires: String,
        /// 每分钟请求配额（可选）
        #[arg(long)]
        requests_per_minute: Option<u32>,
        /// 内置角色模板（admin/operator/developer/viewer）；指定后忽略 --permissions
        #[arg(long)]
        role: Option<String>,
    },
}

/// `easybot doctor`
async fn handle_doctor(dir: Option<String>, json: bool) -> anyhow::Result<()> {
    let home = easybot_core::config::resolve_home(dir.map(std::path::PathBuf::from));
    let paths = easybot_core::config::EasyBotPaths::new(home)?;
    easybot_core::config::load_env(&paths).ok();
    let has_error = doctor::run_doctor(&paths, json).await?;
    if has_error {
        std::process::exit(1);
    }
    Ok(())
}

/// `easybot status`
async fn handle_status(
    dir: Option<String>,
    api_url: Option<String>,
    api_key: Option<String>,
    json: bool,
) -> anyhow::Result<()> {
    let home = easybot_core::config::resolve_home(dir.map(std::path::PathBuf::from));
    let paths = easybot_core::config::EasyBotPaths::new(home)?;
    doctor::run_status(&paths, api_url, api_key, json).await
}

/// `easybot api-key create`（离线，直接写数据库）
async fn handle_api_key(cmd: ApiKeyCmd, dir: Option<String>) -> anyhow::Result<()> {
    let ApiKeyCmd::Create {
        name,
        permissions,
        expires,
        requests_per_minute,
        role,
    } = cmd;

    let home = easybot_core::config::resolve_home(dir.map(std::path::PathBuf::from));
    let paths = easybot_core::config::EasyBotPaths::new(home)?;
    easybot_core::config::load_env(&paths)?;
    // 确保配置文件存在且可解析（存储路径/连接串的其它校验交给网关启动）
    let _config = easybot_core::config::load_config(&paths.config_file).await?;

    // 角色模板（RBAC-lite）：指定 --role 时展开为权限集合（忽略 --permissions）
    let (permissions, role) = match role.as_deref().map(str::trim).filter(|r| !r.is_empty()) {
        Some(role_name) => {
            let perms =
                easybot_core::auth::roles::role_permissions(role_name).ok_or_else(|| {
                    anyhow::anyhow!(
                        "unknown role '{role_name}' (valid: {})",
                        easybot_core::auth::roles::role_names().join(", ")
                    )
                })?;
            (perms, Some(role_name.to_ascii_lowercase()))
        }
        None => {
            // 解析权限（接受 `messages:send` / `MessagesSend` / `messagessend`）
            let perms: Vec<String> = permissions
                .split(',')
                .map(|p| easybot_core::auth::permissions::parse_permission_name(p.trim()))
                .collect::<Result<Vec<_>, _>>()
                .map_err(|e| anyhow::anyhow!(e))?;
            (perms, None)
        }
    };
    let expires_at = parse_expiry(&expires)?;

    // API Key 存在**独立**的 SQLite 库（{data}/auth.db），与网关启动逻辑一致：
    // 即使消息/会话用 PostgreSQL，凭据库也保持本地独立（便于轮换/备份）。
    let auth_db_path = paths.data_dir.join("auth.db");
    let pool = easybot_core::storage::sqlite::create_pool(&auth_db_path).await?;
    easybot_core::storage::sqlite::run_migrations(&pool).await?;
    let manager = easybot_core::auth::ApiKeyManager::new(Some(pool));

    let (id, raw_key) = manager
        .create_key_with_role(
            &name,
            permissions.clone(),
            expires_at,
            requests_per_minute,
            role.clone(),
        )
        .await
        .map_err(|e| anyhow::anyhow!("create key failed: {e}"))?;

    println!("✓ API Key 已创建（明文只显示这一次）");
    println!("  id:          {id}");
    if let Some(role) = &role {
        println!("  role:        {role}");
    }
    println!("  permissions: {}", permissions.join(","));
    match expires_at {
        Some(ts) => println!("  expires_at:  {ts}"),
        None => println!("  expires_at:  never"),
    }
    if let Some(quota) = requests_per_minute {
        println!("  quota:       {quota} req/min");
    }
    println!("\n{raw_key}\n");
    println!("用法：export EASYBOT_API_KEY=<上面的值>");
    Ok(())
}

/// 解析 `30d` / `12h` / `90m` / `0`（永久）为毫秒时间戳。
fn parse_expiry(value: &str) -> anyhow::Result<Option<i64>> {
    let trimmed = value.trim();
    if trimmed.is_empty() || trimmed == "0" || trimmed.eq_ignore_ascii_case("never") {
        return Ok(None);
    }
    let (num, unit) = trimmed.split_at(trimmed.len().saturating_sub(1));
    let amount: i64 = num
        .parse()
        .map_err(|_| anyhow::anyhow!("invalid --expires '{value}' (use e.g. 30d, 12h, 0)"))?;
    let seconds = match unit {
        "d" => amount * 86_400,
        "h" => amount * 3_600,
        "m" => amount * 60,
        "s" => amount,
        _ => anyhow::bail!("invalid --expires unit '{unit}' (use d/h/m/s)"),
    };
    let now_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0);
    Ok(Some(now_ms + seconds * 1_000))
}
