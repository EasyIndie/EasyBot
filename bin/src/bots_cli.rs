//! `easybot bots` 子命令：bot 实例定义（`bots.yaml`）的离线管理（RFC-0002）。
//!
//! 定位：
//! - `import` —— 一次性迁移：把旧版 `gateway.yaml` 的 `adapters:` 段与
//!   凭据环境变量转换成 `bots.yaml`。**只写 `${VAR}` 引用，绝不把密钥写入文件**。
//! - `add` / `set` / `rm` —— 离线增删改（容器里 `docker exec easybot easybot bots add …`）。
//!   **默认离线**：写入 `bots.yaml`，运行中的实例需重启（或走 Bots 页）生效；
//!   加 `--hot` 则调用本地管理 API 立即生效（需 `--api-key` 或 `EASYBOT_API_KEY`）。
//! - `list` —— 打印已配置 bot（凭据脱敏）。
//! - `path` —— 打印 `bots.yaml` 路径（脚本/容器 init 用）。

use crate::tr;
use anyhow::Context;
use easybot_core::config::{BOTS_FILE_NAME, BotsFile, EasyBotPaths};

/// `easybot bots` 子命令
#[derive(Clone, clap::Subcommand)]
pub enum BotsCmd {
    /// 从旧 adapters: 段 / 凭据环境变量生成 bots.yaml（只写 ${VAR} 引用）
    Import {
        /// 覆盖已存在的 bots.yaml
        #[arg(long)]
        force: bool,
        /// 仅打印将要写入的内容，不落盘
        #[arg(long)]
        dry_run: bool,
    },
    /// 新建 bot（离线写 bots.yaml；--hot 走管理 API 立即生效）
    Add {
        /// 路由身份（小写 `[a-z0-9_-]{1,32}`，全局唯一、创建后不可修改）
        #[arg(long)]
        id: String,
        /// transport 类型（telegram/discord/feishu/qq/wechat/插件名）
        #[arg(long)]
        platform: String,
        /// 主凭据字面量（不推荐：会写入文件；优先 `--token-env` / `--token-file`）
        #[arg(long)]
        token: Option<String>,
        /// 从该环境变量名写 `${VAR}` 引用（推荐）
        #[arg(long)]
        token_env: Option<String>,
        /// 从文件读取凭据（Docker secrets；写入 `tokenFile`）
        #[arg(long)]
        token_file: Option<String>,
        /// 自定义 API 基址
        #[arg(long)]
        base_url: Option<String>,
        /// 实例数据目录（缺省 bots/<id>）
        #[arg(long)]
        data_dir: Option<String>,
        /// 创建后不启用（默认启用）
        #[arg(long)]
        disabled: bool,
        /// 通过管理 API 立即生效
        #[arg(long)]
        hot: bool,
        /// 管理 API 基址（默认取配置的 host:port）
        #[arg(long)]
        api_url: Option<String>,
        /// 管理 API Key（也可用 EASYBOT_API_KEY）
        #[arg(long)]
        api_key: Option<String>,
    },
    /// 修改已有 bot（离线写 bots.yaml；--hot 走管理 API）
    Set {
        /// bot id
        id: String,
        /// 启用/停用（与 --disable 互斥）
        #[arg(long)]
        enable: bool,
        /// 停用该 bot
        #[arg(long, conflicts_with = "enable")]
        disable: bool,
        /// 覆盖主凭据为 `${VAR}` 引用
        #[arg(long)]
        token_env: Option<String>,
        /// 覆盖平台标识 `extra.app_id`（飞书/QQ 换账号时需要；不是密钥）
        #[arg(long)]
        app_id: Option<String>,
        /// 覆盖 tokenFile
        #[arg(long)]
        token_file: Option<String>,
        /// 清空凭据
        #[arg(long)]
        clear_token: bool,
        /// 覆盖 dataDir
        #[arg(long)]
        data_dir: Option<String>,
        /// 通过管理 API 立即生效（不重启）
        #[arg(long)]
        hot: bool,
        /// 管理 API 基址（默认取配置的 host:port）
        #[arg(long)]
        api_url: Option<String>,
        /// 管理 API Key（也可用 EASYBOT_API_KEY）
        #[arg(long)]
        api_key: Option<String>,
    },
    /// 删除 bot（离线移除定义；运行中的实例需重启或先 stop）
    Rm {
        /// bot id
        id: String,
        /// 跳过确认
        #[arg(long, short = 'y')]
        yes: bool,
        /// 通过管理 API 立即生效（不重启）
        #[arg(long)]
        hot: bool,
        /// 管理 API 基址（默认取配置的 host:port）
        #[arg(long)]
        api_url: Option<String>,
        /// 管理 API Key（也可用 EASYBOT_API_KEY）
        #[arg(long)]
        api_key: Option<String>,
    },
    /// 列出已配置的 bot（凭据脱敏）
    List,
    /// 打印 bots.yaml 路径
    Path,
}

/// 处理 `easybot bots ...`
pub async fn handle(cmd: BotsCmd, dir: Option<String>) -> anyhow::Result<()> {
    let home = easybot_core::config::resolve_home(dir.map(std::path::PathBuf::from));
    let paths = EasyBotPaths::new(home)?;

    match cmd {
        BotsCmd::Add {
            id,
            platform,
            token,
            token_env,
            token_file,
            base_url,
            data_dir,
            disabled,
            hot,
            api_url,
            api_key,
        } => {
            let bot = easybot_core::config::BotConfig {
                id: id.clone(),
                platform: platform.clone(),
                enabled: !disabled,
                token: token.or_else(|| token_env.map(|var| format!("${{{var}}}"))),
                token_file,
                api_key: None,
                base_url,
                extra: serde_json::Value::Null,
                data_dir,
                locale: None,
                tags: Vec::new(),
            };
            if hot {
                let client = ApiClient::new(&paths, api_url, api_key).await?;
                client.create(&bot).await
            } else {
                let mut model = load_model(&paths).await?;
                if model.get(&id).is_some() {
                    anyhow::bail!("bot '{id}' already exists");
                }
                model.bots.push(bot);
                model.save(&paths.bots_file)?;
                println!("{}", tr!("✓ 已写入 {}", paths.bots_file.display()));
                println!(
                    "{}",
                    tr!("  运行中的实例需重启，或在管理后台 Bots 页热生效（也可加 --hot）。")
                );
                Ok(())
            }
        }
        BotsCmd::Set {
            id,
            enable,
            disable,
            token_env,
            app_id,
            token_file,
            clear_token,
            data_dir,
            hot,
            api_url,
            api_key,
        } => {
            if hot {
                let client = ApiClient::new(&paths, api_url, api_key).await?;
                let patch = serde_json::json!({
                    "enabled": if enable { Some(true) } else if disable { Some(false) } else { None },
                    "token": token_env.map(|var| format!("${{{var}}}")),
                    "tokenFile": token_file,
                    "clearToken": clear_token,
                    "dataDir": data_dir,
                });
                client.patch(&id, patch).await
            } else {
                let mut model = load_model(&paths).await?;
                let bot = model
                    .get_mut(&id)
                    .ok_or_else(|| anyhow::anyhow!("bot '{id}' not found"))?;
                if enable {
                    bot.enabled = true;
                }
                if disable {
                    bot.enabled = false;
                }
                if clear_token {
                    bot.token = None;
                    bot.token_file = None;
                } else {
                    if let Some(var) = token_env {
                        bot.token = Some(format!("${{{var}}}"));
                        bot.token_file = None;
                    }
                    if let Some(file) = token_file {
                        bot.token_file = Some(file);
                    }
                }
                if let Some(app_id) = app_id {
                    // app_id 是标识符（非密钥），存在 extra.app_id（与 Web 页一致）
                    if !bot.extra.is_object() {
                        bot.extra = serde_json::json!({});
                    }
                    if let Some(object) = bot.extra.as_object_mut() {
                        object.insert("app_id".to_string(), serde_json::Value::String(app_id));
                    }
                }
                if let Some(dir) = data_dir {
                    bot.data_dir = Some(dir);
                }
                model.save(&paths.bots_file)?;
                println!(
                    "{}",
                    tr!("✓ 已更新 {}（写入 {}）", id, paths.bots_file.display())
                );
                println!(
                    "{}",
                    tr!("  运行中的实例需重启，或加 --hot / 用 Bots 页热生效。")
                );
                Ok(())
            }
        }
        BotsCmd::Rm {
            id,
            yes,
            hot,
            api_url,
            api_key,
        } => {
            if !yes {
                anyhow::bail!("refusing to delete bot '{id}' without --yes");
            }
            if hot {
                let client = ApiClient::new(&paths, api_url, api_key).await?;
                client.delete(&id).await
            } else {
                let mut model = load_model(&paths).await?;
                if model.get(&id).is_none() {
                    anyhow::bail!("bot '{id}' not found");
                }
                model.bots.retain(|bot| bot.id != id);
                model.save(&paths.bots_file)?;
                println!(
                    "{}",
                    tr!("✓ 已从 {} 移除 {}", paths.bots_file.display(), id)
                );
                println!(
                    "{}",
                    tr!(
                        "  运行中的实例请先 `easybot bots set {} --disable`（或重启网关）。",
                        id
                    )
                );
                Ok(())
            }
        }
        BotsCmd::Path => {
            println!("{}", paths.bots_file.display());
            Ok(())
        }
        BotsCmd::List => list(&paths),
        BotsCmd::Import { force, dry_run } => import(&paths, force, dry_run).await,
    }
}

fn list(paths: &EasyBotPaths) -> anyhow::Result<()> {
    if !paths.bots_file.exists() {
        println!(
            "No {} found at {}",
            BOTS_FILE_NAME,
            paths.bots_file.display()
        );
        println!("Run `easybot bots import` to migrate from legacy config.");
        return Ok(());
    }
    // 用**未替换**的原始模型展示凭据来源：`${VAR}` 引用或 tokenFile 路径，
    // 这样在变量未设置时也能看出「已配置」，且绝不打印密钥本身。
    let raw = std::fs::read_to_string(&paths.bots_file)?;
    let file: BotsFile = serde_yaml::from_str(&raw)
        .map_err(|e| anyhow::anyhow!("parse {}: {e}", paths.bots_file.display()))?;
    if file.bots.is_empty() {
        println!("No bots configured in {}", paths.bots_file.display());
        return Ok(());
    }
    println!(
        "{:<24} {:<12} {:<8} {:<30} DATA DIR",
        "ID", "PLATFORM", "ENABLED", "CREDENTIAL"
    );
    for bot in &file.bots {
        let credential = if let Some(file_ref) = bot.token_file.as_deref() {
            format!("file:{file_ref}")
        } else if let Some(token) = bot.token.as_deref() {
            if token.trim().is_empty() {
                "-".to_string()
            } else if token.starts_with("${") {
                token.to_string()
            } else {
                "*** (literal)".to_string()
            }
        } else {
            "-".to_string()
        };
        println!(
            "{:<24} {:<12} {:<8} {:<30} {}",
            bot.id,
            bot.platform,
            if bot.enabled { "yes" } else { "no" },
            match credential.strip_prefix("file:") {
                // 保留 `file:` 语义 + 尾部文件名（路径本身很长时截头）
                Some(path) => format!("file:{}", truncate_tail(path, 24)),
                None => truncate(&credential, 30),
            },
            bot.data_dir.as_deref().unwrap_or("(default)"),
        );
    }
    Ok(())
}

/// 列宽截断（仅用于表格输出）
/// 截断并**保留尾部**（路径场景：`…/telegram-work.token` 比 `file:/tmp/tmp.X…` 有用）
pub(crate) fn truncate_tail(value: &str, max: usize) -> String {
    let len = value.chars().count();
    if len <= max {
        value.to_string()
    } else {
        let skip = len.saturating_sub(max.saturating_sub(1));
        format!("…{}", value.chars().skip(skip).collect::<String>())
    }
}

pub(crate) fn truncate(value: &str, max: usize) -> String {
    if value.chars().count() <= max {
        value.to_string()
    } else {
        format!(
            "{}…",
            value
                .chars()
                .take(max.saturating_sub(1))
                .collect::<String>()
        )
    }
}

async fn import(paths: &EasyBotPaths, force: bool, dry_run: bool) -> anyhow::Result<()> {
    if paths.bots_file.exists() && !force && !dry_run {
        anyhow::bail!(
            "{} already exists; use `--force` to overwrite (or `--dry-run` to preview)",
            paths.bots_file.display()
        );
    }

    // 旧配置里的 `adapters:` 段（GatewayConfig 已不含该字段 → 读原始 YAML）
    let mut platforms: Vec<String> =
        easybot_core::config::legacy_adapter_platforms_in_file(&paths.config_file).await?;
    for platform in
        easybot_core::config::legacy_adapter_platforms_in_file(&paths.local_config_file).await?
    {
        if !platforms.contains(&platform) {
            platforms.push(platform);
        }
    }

    // 旧版「设环境变量即启用」的平台：凭据变量齐全的也一并迁移
    for (platform, vars) in easybot_core::config::bots::LEGACY_CREDENTIAL_VARS {
        let all_set = vars
            .iter()
            .all(|var| std::env::var(var).map(|v| !v.is_empty()).unwrap_or(false));
        if all_set && !platforms.iter().any(|p| p == platform) {
            platforms.push((*platform).to_string());
        }
    }

    if platforms.is_empty() {
        anyhow::bail!(
            "nothing to import: no legacy `adapters:` entries in {} and no credential env vars set.\n\
             Create bots manually via the admin UI (Bots page) instead.",
            paths.config_file.display()
        );
    }

    // 平台集合来自 HashMap，排序保证输出与文件内容可复现
    platforms.sort();
    let file = BotsFile::import_legacy(&platforms);
    let yaml = file
        .to_yaml()
        .context("failed to serialize migrated bot definitions")?;

    println!("Migrating {} platform(s): {:?}", platforms.len(), platforms);
    println!("--- {} ---", paths.bots_file.display());
    print!("{yaml}");

    if dry_run {
        println!("[dry-run] nothing written");
        return Ok(());
    }

    file.save(&paths.bots_file)?;
    println!(
        "\nWrote {} (mode 0600).\nNext: remove the `adapters:` section from gateway.yaml — \
         it is rejected at startup since RFC-0002. Then start EasyBot; tokens are read from \
         the environment via the ${{VAR}} references above.",
        paths.bots_file.display()
    );
    Ok(())
}

/// 读取 bots.yaml（不存在时视为空模型，便于 `add` 首次创建）。
async fn load_model(paths: &EasyBotPaths) -> anyhow::Result<BotsFile> {
    match BotsFile::load(&paths.bots_file) {
        Ok(file) => Ok(file),
        Err(easybot_core::config::BotsError::Io { ref source, .. })
            if source.kind() == std::io::ErrorKind::NotFound =>
        {
            Ok(BotsFile::default())
        }
        Err(error) => Err(error.into()),
    }
}

/// 管理 API 客户端（`--hot` 模式）：把离线命令变成热生效。
struct ApiClient {
    base: String,
    key: String,
    http: reqwest::Client,
}

impl ApiClient {
    async fn new(
        paths: &EasyBotPaths,
        api_url: Option<String>,
        api_key: Option<String>,
    ) -> anyhow::Result<Self> {
        let key = api_key
            .or_else(|| std::env::var("EASYBOT_API_KEY").ok())
            .filter(|key| !key.is_empty())
            .ok_or_else(|| {
                anyhow::anyhow!(tr!(
                    "--hot 需要管理 API Key：--api-key <KEY> 或环境变量 EASYBOT_API_KEY\n（可在管理后台 API Key 页创建，或 `easybot api-key create`）"
                ))
            })?;

        let base = match api_url {
            Some(url) => url,
            None => {
                // 从 gateway.yaml 取 host/port（与运行中的实例保持一致）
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

        Ok(Self {
            base: format!("{}/api/v1", base.trim_end_matches('/')),
            key,
            http: reqwest::Client::new(),
        })
    }

    async fn create(&self, bot: &easybot_core::config::BotConfig) -> anyhow::Result<()> {
        let body = serde_json::json!({
            "id": bot.id,
            "platform": bot.platform,
            "enabled": bot.enabled,
            "token": bot.token,
            "tokenFile": bot.token_file,
            "baseUrl": bot.base_url,
            "dataDir": bot.data_dir,
        });
        let resp = self
            .http
            .post(format!("{}/bots", self.base))
            .bearer_auth(&self.key)
            .json(&body)
            .send()
            .await?;
        self.expect_ok(resp, &tr!("bot '{}' 已创建（热生效）", bot.id))
            .await
    }

    async fn patch(&self, id: &str, patch: serde_json::Value) -> anyhow::Result<()> {
        let resp = self
            .http
            .patch(format!("{}/bots/{id}", self.base))
            .bearer_auth(&self.key)
            .json(&patch)
            .send()
            .await?;
        self.expect_ok(resp, &tr!("bot '{}' 已更新（热生效）", id))
            .await
    }

    async fn delete(&self, id: &str) -> anyhow::Result<()> {
        let resp = self
            .http
            .delete(format!("{}/bots/{id}", self.base))
            .bearer_auth(&self.key)
            .send()
            .await?;
        self.expect_ok(resp, &tr!("bot '{}' 已删除（热生效）", id))
            .await
    }

    async fn expect_ok(&self, resp: reqwest::Response, success: &str) -> anyhow::Result<()> {
        let status = resp.status();
        if status.is_success() {
            println!("✓ {success}");
            return Ok(());
        }
        let body: serde_json::Value = resp.json().await.unwrap_or_default();
        anyhow::bail!(
            "{}",
            tr!(
                "管理 API 返回 {}: {}",
                status,
                body.get("error")
                    .and_then(|e| e.get("message"))
                    .and_then(|m| m.as_str())
                    .unwrap_or("unknown error")
            )
        )
    }
}
