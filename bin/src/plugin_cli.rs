//! `easybot plugin` 子命令：插件市场与管理（T12）
//!
//! 市场安装（GitHub Releases + ed25519 验签 + 发布者信任）、本地管理
//! （list/inspect/enable/disable/uninstall）、显式更新（默认 pin 当前版本）。
//!
//! 信任语义（对齐 VS Code 1.97）：`--yes` 跳过首次安装的信任确认但**不自动**
//! 写入 `.trust`；显式 `plugin trust <publisher>` 才加入。更新默认显式、
//! 默认 pin 当前版本，`--latest`/`--channel` 才跨版本。

use crate::tr;
use clap::Subcommand;
use easybot_core::plugin::registry::types::PluginChannel;
use easybot_core::plugin::{InstallRequest, PluginManager, UpdateOptions};
use easybot_core::types::config::GatewayConfig;
use std::path::PathBuf;
use std::sync::Arc;
use tokio::sync::RwLock;

use crate::plugin_scaffold::{ScaffoldOptions, scaffold};

/// `easybot plugin` 子命令
#[derive(Subcommand)]
pub enum PluginCmd {
    /// 创建插件工程脚手架（生成独立可构建的适配器项目）
    New {
        /// 插件名（kebab-case，如 my-adapter；同时用作平台名与 Cargo 包名）
        name: String,
        /// 目标父目录（默认当前目录；工程建在 <target-dir>/<name>/）
        #[arg(long)]
        target_dir: Option<PathBuf>,
        /// 作者署名（写入 plugin.yaml / LICENSE）
        #[arg(long)]
        author: Option<String>,
    },
    /// 列出已安装插件（--json 输出机读 JSON：含能力证据与协商结果）
    List {
        /// 以 JSON 输出全部字段（版本/签名/能力三轴证据/协商/更新/targets）
        #[arg(long)]
        json: bool,
    },
    /// 检查插件更新（刷新 .update.json 缓存；E6）
    CheckUpdate,
    /// 搜索市场目录（catalog.json，多注册源合并去重）
    Search {
        /// 关键字（缺省列出全部）
        query: Option<String>,
    },
    /// 查看插件详情（已装版本 + 市场版本）
    Info { name: String },
    /// 安装插件（支持 `publisher/name` 限定；首次安装未信任发布者需确认）
    Install {
        name: String,
        /// 发布渠道：stable | beta
        #[arg(long, default_value = "stable")]
        channel: String,
        /// 接受发布者信任确认（不自动写入 .trust）
        #[arg(long)]
        yes: bool,
        /// 离线安装源目录（含 plugin.yaml + 库文件 + plugin.sig.json）
        #[arg(long)]
        file: Option<PathBuf>,
    },
    /// 卸载插件
    Uninstall { name: String },
    /// 启用插件（下次启动生效）
    Enable { name: String },
    /// 禁用插件（立即停止适配器）
    Disable { name: String },
    /// 更新插件（默认 pin 当前版本；--latest 跨版本）
    Update {
        name: String,
        /// 跨到渠道最新版本
        #[arg(long)]
        latest: bool,
        /// 发布渠道：stable | beta
        #[arg(long)]
        channel: Option<String>,
    },
    /// 信任发布者（写入 `{home}/plugins/.trust`）
    Trust {
        publisher: String,
        /// 发布者验证公钥（base64）
        #[arg(long)]
        public_key: String,
    },
    /// 检查插件（清单/签名状态/加载错误）
    Inspect { name: String },
    /// 撤销发布者的一把公钥（本地撤销记录 + .trust revoked；E3）
    Revoke {
        /// 发布者标识
        publisher: String,
        /// 要撤销的公钥（base64）
        #[arg(long)]
        public_key: String,
    },
    /// 应用密钥轮换（双重证明验过后：新钥生效、旧钥撤销；E3）
    Rotate {
        /// 发布者标识
        publisher: String,
        /// 轮换声明 JSON 文件
        #[arg(long)]
        statement: PathBuf,
        /// 旧公钥（base64）
        #[arg(long)]
        old_key: String,
        /// 新公钥（base64）
        #[arg(long)]
        new_key: String,
    },
    /// 刷新官方撤销列表（从 plugins.revocationListUrl 拉取并验签应用；#279）
    RevocationsRefresh,
    /// 导入官方签名的撤销列表（验签 + 防回滚；E3）
    RevocationsImport {
        /// 撤销列表 JSON 文件
        file: PathBuf,
        /// 官方公钥（base64）
        #[arg(long)]
        official_key: String,
    },
    /// 运行 Conformance 契约测试并生成 evidence（E7）
    Conformance {
        /// 已安装插件名
        name: String,
        /// 写出 conformance.json 证据到插件目录
        #[arg(long)]
        write: bool,
        /// 证据来源（author = 作者自测；默认 author；official 仅官方 CI 用）
        #[arg(long, default_value = "author")]
        source: String,
    },
    /// 打包离线 Bundle（.zip，含清单签名与逐平台产物；E4）
    Pack {
        /// 已安装插件名
        name: String,
        /// 输出 zip 路径
        #[arg(long)]
        out: Option<PathBuf>,
        /// 发布者标识（缺省按公钥在 trustedPublishers 中反查）
        #[arg(long)]
        publisher: Option<String>,
        /// 发布者私钥（base64；缺省读 EASYBOT_BUNDLE_SIGNING_KEY）
        #[arg(long)]
        key: Option<String>,
        /// 追加其它平台产物：<triple>=<入口文件路径>（可重复）
        #[arg(long = "artifact")]
        artifacts: Vec<String>,
    },
}

/// 分发到各子命令处理器
pub async fn run(cmd: &PluginCmd, dir: Option<String>) -> anyhow::Result<()> {
    // 脚手架不依赖市场/宿主状态，先于 manager 构造处理（避免无谓加载配置）。
    if let PluginCmd::New {
        name,
        target_dir,
        author,
    } = cmd
    {
        scaffold(&ScaffoldOptions {
            name: name.clone(),
            target_dir: target_dir.clone(),
            author: author.clone(),
        })?;
        return Ok(());
    }

    let home = easybot_core::config::resolve_home(dir.map(PathBuf::from));
    let paths = easybot_core::config::EasyBotPaths::new(home.clone())?;
    easybot_core::config::load_env(&paths)?;
    let config = load_merged_config(&paths).await;

    // 插件目录与宿主解析一致（`plugins.directory` 死字段接线）；CLI 非生产模式
    let plugins_dir = easybot_core::config::resolve_plugins_dir(&config.plugins.directory, &home);
    let manager = PluginManager::new(
        plugins_dir,
        Arc::new(RwLock::new(config.plugins.clone())),
        Arc::new(easybot_core::adapter::AdapterManager::new()),
        Arc::new(easybot_core::bus::EventBus::new()),
        false,
    )
    .await;

    match cmd {
        PluginCmd::New { .. } => unreachable!("handled before manager construction"),
        PluginCmd::List { json } => list_plugins(&manager, *json).await,
        PluginCmd::CheckUpdate => check_update(&manager).await,
        PluginCmd::Search { query } => search_catalog(&manager, query.as_deref()).await,
        PluginCmd::Info { name } => show_info(&manager, name).await,
        PluginCmd::Install {
            name,
            channel,
            yes,
            file,
        } => install(&manager, name, channel, *yes, file.as_ref()).await,
        PluginCmd::Uninstall { name } => uninstall(&manager, name).await,
        PluginCmd::Enable { name } => set_enabled(&manager, name, true).await,
        PluginCmd::Disable { name } => set_enabled(&manager, name, false).await,
        PluginCmd::Update {
            name,
            latest,
            channel,
        } => update(&manager, name, *latest, channel.as_deref()).await,
        PluginCmd::Trust {
            publisher,
            public_key,
        } => trust(&manager, publisher, public_key).await,
        PluginCmd::Inspect { name } => inspect(&manager, name).await,
        PluginCmd::Revoke {
            publisher,
            public_key,
        } => revoke(&manager, publisher, public_key).await,
        PluginCmd::Rotate {
            publisher,
            statement,
            old_key,
            new_key,
        } => rotate(&manager, publisher, statement, old_key, new_key).await,
        PluginCmd::RevocationsImport { file, official_key } => {
            import_revocations(&manager, file, official_key).await
        }
        PluginCmd::RevocationsRefresh => refresh_revocations(&manager).await,
        PluginCmd::Conformance {
            name,
            write,
            source,
        } => conformance(&manager, name, *write, source).await,
        PluginCmd::Pack {
            name,
            out,
            publisher,
            key,
            artifacts,
        } => {
            pack(
                &manager,
                name,
                out.as_deref(),
                publisher.as_deref(),
                key.as_deref(),
                artifacts,
            )
            .await
        }
    }
}

// ══════════════════════════════════════════════════════════════════
// 子命令实现
// ══════════════════════════════════════════════════════════════════

/// 能力三轴证据 + 协商结果的文本输出（inspect / info 共用）
fn print_evidence(p: &easybot_core::plugin::manager::InstalledPlugin) {
    use easybot_core::plugin::capability::{ConformanceSource, ConformanceStatus, RuntimeStatus};
    if let Some(n) = &p.negotiation {
        println!(
            "  negotiation: protocol v{} (host {}..{}, plugin {}..{}){}",
            n.negotiated_protocol,
            n.host_min,
            n.host_max,
            n.plugin_min,
            n.plugin_max,
            if n.is_ok() { "" } else { " — FAILED" }
        );
        if !n.missing_required.is_empty() {
            println!(
                "    missing required capabilities: {}",
                n.missing_required.join(", ")
            );
        }
        if !n.degraded_optional.is_empty() {
            println!(
                "    degraded optional capabilities: {}",
                n.degraded_optional.join(", ")
            );
        }
    }
    if p.capabilities.is_empty() {
        return;
    }
    println!("  capabilities (declared / conformance / runtime):");
    for c in &p.capabilities {
        let conf = match c.conformance {
            ConformanceStatus::Passed => "passed",
            ConformanceStatus::Failed => "failed",
            ConformanceStatus::Untested => "untested",
        };
        let src = match c.conformance_source {
            ConformanceSource::Official => "official",
            ConformanceSource::Author => "author",
            ConformanceSource::None => "none",
        };
        let rt = match c.runtime {
            RuntimeStatus::Verified => "verified",
            RuntimeStatus::Failed => "failed",
            RuntimeStatus::Unknown => "unknown",
        };
        println!(
            "    {:<18} declared={:<5} conformance={}({}) runtime={}",
            c.name,
            if c.declared { "yes" } else { "no" },
            conf,
            src,
            rt
        );
    }
}

async fn list_plugins(manager: &PluginManager, json: bool) -> anyhow::Result<()> {
    let installed = manager.list_installed().await;
    if json {
        println!("{}", serde_json::to_string_pretty(&installed)?);
        return Ok(());
    }
    if installed.is_empty() {
        println!("No plugins installed.");
        println!("  Run `easybot plugin search <query>` to browse the marketplace.");
        return Ok(());
    }
    println!(
        "{:<22} {:<10} {:<4} {:<8} {:<9} {:<16} STATUS",
        "NAME", "VERSION", "SDK", "ENABLED", "SIGNATURE", "PUBLISHER"
    );
    for p in &installed {
        let signed = match (p.signed, p.signature_valid) {
            (false, _) => "none".to_string(),
            (true, Some(true)) => "valid".into(),
            (true, Some(false)) => "invalid".into(),
            (true, None) => "unverified".into(),
        };
        let mut status = if p.kind == "rules" {
            "rules pack".to_string()
        } else if let Some(plat) = &p.platform {
            format!("loaded as {plat}")
        } else if p.enabled {
            p.load_error
                .as_deref()
                .map_or_else(|| "not loaded".into(), |e| format!("error: {e}"))
        } else {
            "disabled".into()
        };
        if p.has_update {
            status.push_str(&format!(
                " · update {} available",
                p.latest_version.as_deref().unwrap_or("?")
            ));
        }
        if !p.targets.is_empty() {
            status.push_str(&format!(" · targets: {}", p.targets.join(",")));
        }
        println!(
            "{:<22} {:<10} {:<4} {:<8} {:<9} {:<16} {}",
            p.name,
            p.version,
            p.sdk_version,
            p.enabled,
            signed,
            p.publisher.as_deref().unwrap_or("-"),
            status
        );
        if let Some(c) = &p.changelog {
            for line in c.lines().take(5) {
                println!("    changelog: {line}");
            }
        }
    }
    Ok(())
}

async fn search_catalog(manager: &PluginManager, query: Option<&str>) -> anyhow::Result<()> {
    let results = manager.search_catalog(query).await;
    if results.is_empty() {
        println!(
            "No plugins found{}",
            query.map(|q| format!(" for '{q}'")).unwrap_or_default()
        );
        println!(
            "  Check network access to the market catalog, or `easybot plugin list` for installed plugins."
        );
        return Ok(());
    }
    for s in &results {
        let badge = if s.verified {
            "✓ verified"
        } else {
            "community"
        };
        println!("{}/{}  [{badge}]", s.publisher, s.name);
        if let Some(d) = &s.display_name {
            println!("  {d}");
        }
        if let Some(desc) = &s.description {
            println!("  {desc}");
        }
        if !s.tags.is_empty() {
            println!("  tags: {}", s.tags.join(", "));
        }
        println!(
            "  install: easybot plugin install {}/{}",
            s.publisher, s.name
        );
        println!();
    }
    Ok(())
}

async fn show_info(manager: &PluginManager, name: &str) -> anyhow::Result<()> {
    let info = match manager.plugin_info(name).await {
        Ok(i) => i,
        Err(e) => {
            anyhow::bail!("cannot fetch info for '{name}': {e}");
        }
    };
    let s = &info.source;
    println!("{}/{}", s.publisher, s.name);
    if let Some(d) = &s.display_name {
        println!("  display name: {d}");
    }
    if let Some(desc) = &s.description {
        println!("  description: {desc}");
    }
    println!("  repo: {}/{}", s.owner, s.repo);
    println!("  verified: {}", s.verified);
    if !s.tags.is_empty() {
        println!("  tags: {}", s.tags.join(", "));
    }
    match &info.installed_version {
        Some(v) => println!("  installed: v{v}"),
        None => println!("  installed: (not installed)"),
    }
    if info.installed_version.is_some()
        && let Some(p) = manager
            .list_installed()
            .await
            .into_iter()
            .find(|p| p.name == s.name)
    {
        print_evidence(&p);
    }
    println!("  releases:");
    for v in &info.versions {
        let marker = if Some(&v.version) == info.installed_version.as_ref() {
            "  ← installed"
        } else {
            ""
        };
        let mut targets: Vec<String> = v.artifacts.keys().cloned().collect();
        targets.sort();
        println!(
            "    v{}  [{}]  sdk={}  targets={}{}",
            v.version,
            channel_label(v.channel),
            v.sdk_version,
            targets.join(","),
            marker
        );
        if let Some(c) = &v.changelog {
            for line in c.lines().take(3) {
                println!("      changelog: {line}");
            }
        }
    }
    Ok(())
}

async fn install(
    manager: &PluginManager,
    name: &str,
    channel: &str,
    yes: bool,
    file: Option<&PathBuf>,
) -> anyhow::Result<()> {
    let req = InstallRequest {
        qualified: name.to_string(),
        channel: parse_channel(channel),
        trust: yes,
        file: file.cloned(),
        ..Default::default()
    };
    let outcome = manager.install(req).await?;
    if outcome.needs_trust {
        anyhow::bail!(
            "plugin '{name}' is published by '{}', which is not in your trusted publishers.\n  Run again with `--yes` to confirm this install (does NOT auto-trust the publisher).\n  To permanently trust: `easybot plugin trust {} --public-key <base64>`",
            outcome.publisher,
            outcome.publisher
        );
    }
    let verb = if outcome.upgraded {
        "Updated"
    } else {
        "Installed"
    };
    println!("✓ {verb} {} v{}", outcome.name, outcome.version);
    // 规则包（kind: rules）是非生产允许未签名的声明式数据，不能一律宣称已验签
    if outcome.platform.is_some() {
        println!("  This install is signature-verified.");
    }
    Ok(())
}

async fn uninstall(manager: &PluginManager, name: &str) -> anyhow::Result<()> {
    manager.uninstall(name).await?;
    println!("✓ Uninstalled {name}");
    Ok(())
}

async fn set_enabled(manager: &PluginManager, name: &str, enabled: bool) -> anyhow::Result<()> {
    manager.set_enabled(name, enabled).await?;
    if enabled {
        println!("✓ Enabled {name} (takes effect on next start)");
    } else {
        println!("✓ Disabled {name} (adapter stopped)");
    }
    Ok(())
}

async fn update(
    manager: &PluginManager,
    name: &str,
    latest: bool,
    channel: Option<&str>,
) -> anyhow::Result<()> {
    let opts = UpdateOptions {
        latest,
        channel: channel.map(parse_channel),
    };
    let outcome = manager.update(name, opts).await?;
    if outcome.needs_trust {
        // 发布者换了公钥（密钥轮换/泄露）：同发布者信任不再成立，需显式重新信任
        anyhow::bail!(
            "update of '{name}' requires re-trusting publisher '{}' (its signing key changed).\n  This may indicate key rotation — verify the new key first, then:\n  `easybot plugin trust {} --public-key <base64>`",
            outcome.publisher,
            outcome.publisher
        );
    }
    println!(
        "✓ Updated {} → v{} (signature-verified)",
        outcome.name, outcome.version
    );
    Ok(())
}

async fn trust(manager: &PluginManager, publisher: &str, public_key: &str) -> anyhow::Result<()> {
    manager.trust_publisher(publisher, public_key).await?;
    println!("✓ Trusted publisher {publisher}");
    println!("  Trust entries are stored per-user in `{{home}}/plugins/.trust`.");
    Ok(())
}

async fn inspect(manager: &PluginManager, name: &str) -> anyhow::Result<()> {
    let installed = manager.list_installed().await;
    let Some(p) = installed.into_iter().find(|p| p.name == name) else {
        anyhow::bail!("plugin '{name}' is not installed");
    };
    println!(
        "Plugin: {}/{}",
        p.publisher.as_deref().unwrap_or("-"),
        p.name
    );
    println!("  version: v{}  (sdk {})", p.version, p.sdk_version);
    println!("  enabled: {}", p.enabled);
    match (p.signed, p.signature_valid) {
        (false, _) => println!("  signature: none"),
        (true, Some(true)) => println!("  signature: valid"),
        (true, Some(false)) => println!("  signature: INVALID"),
        (true, None) => println!("  signature: present (unverified)"),
    }
    if p.kind == "rules" {
        // 规则包由 RulesEngine 热加载，不是适配器平台（没有 platform 字段）
        println!(
            "  loaded: {} (rules pack; managed by RulesEngine)",
            if p.enabled { "yes" } else { "no (disabled)" }
        );
    } else if let Some(plat) = &p.platform {
        println!("  loaded: yes (as {plat})");
    } else if let Some(e) = &p.load_error {
        println!("  loaded: no — {e}");
    } else {
        println!("  loaded: no");
    }
    print_evidence(&p);
    Ok(())
}

// ══════════════════════════════════════════════════════════════════
// 内部工具
// ══════════════════════════════════════════════════════════════════

fn parse_channel(s: &str) -> PluginChannel {
    match s.to_ascii_lowercase().as_str() {
        "beta" => PluginChannel::Beta,
        _ => PluginChannel::Stable,
    }
}

fn channel_label(c: PluginChannel) -> &'static str {
    match c {
        PluginChannel::Stable => "stable",
        PluginChannel::Beta => "beta",
    }
}

/// 加载基础配置并合并 `gateway.local.yaml`（plugins 段：registries / trusted_publishers）
async fn load_merged_config(paths: &easybot_core::config::EasyBotPaths) -> GatewayConfig {
    let mut config = easybot_core::config::load_config(&paths.config_file)
        .await
        .unwrap_or_default();
    if paths.local_config_file.exists()
        && let Ok(local_val) =
            easybot_core::config::load_config_value(&paths.local_config_file).await
    {
        let base_val = serde_yaml::to_value(&config).unwrap_or_default();
        let mut merged = base_val;
        easybot_core::config::merge_configs(&mut merged, local_val);
        if let Ok(c) = serde_yaml::from_value::<GatewayConfig>(merged) {
            config = c;
        }
    }
    config
}

/// 打包全平台离线 Bundle（E4）
async fn pack(
    manager: &PluginManager,
    name: &str,
    out: Option<&std::path::Path>,
    publisher: Option<&str>,
    key_b64: Option<&str>,
    extras: &[String],
) -> anyhow::Result<()> {
    use easybot_core::plugin::bundle::pack_dir_with_artifacts;
    use easybot_core::plugin::signing::{encode_public_key, parse_signing_key};

    let dir = manager.plugins_dir().join(name);
    if !dir.is_dir() {
        anyhow::bail!(tr!("插件未安装：{}（{} 不存在）", name, dir.display()));
    }
    let manifest_text = std::fs::read_to_string(dir.join("plugin.yaml"))?;
    let manifest: easybot_core::plugin::manifest::PluginManifest =
        serde_yaml::from_str(&manifest_text)?;

    let key_b64 = key_b64
        .map(|s| s.to_string())
        .or_else(|| std::env::var("EASYBOT_BUNDLE_SIGNING_KEY").ok())
        .ok_or_else(|| {
            anyhow::anyhow!(tr!("缺少发布者私钥：--key 或 EASYBOT_BUNDLE_SIGNING_KEY"))
        })?;
    let signing_key = parse_signing_key(key_b64.trim())?;

    let publisher = match publisher {
        Some(p) => p.to_string(),
        None => manifest.author.clone().ok_or_else(|| {
            anyhow::anyhow!(tr!(
                "无法确定发布者：请用 --publisher 指定（plugin.yaml 无 author）"
            ))
        })?,
    };

    let triple = easybot_core::updater::types::current_target_triple()?;
    let mut extra_artifacts = Vec::new();
    for spec in extras {
        let (t, p) = spec
            .split_once('=')
            .ok_or_else(|| anyhow::anyhow!(tr!("--artifact 需为 <triple>=<path>：{}", spec)))?;
        extra_artifacts.push((t.to_string(), PathBuf::from(p)));
    }

    let bytes = pack_dir_with_artifacts(&dir, &publisher, &signing_key, triple, &extra_artifacts)?;
    let out_path = out
        .map(|p| p.to_path_buf())
        .unwrap_or_else(|| PathBuf::from(format!("{}-{}.zip", manifest.name, manifest.version)));
    std::fs::write(&out_path, &bytes)?;

    println!(
        "{}",
        tr!(
            "已打包 Bundle: {} ({} 字节, {} 个平台)",
            out_path.display(),
            bytes.len(),
            extra_artifacts.len() + 1
        )
    );
    println!("{}", tr!("  发布者: {}", publisher));
    println!(
        "{}",
        tr!(
            "  公钥: {}",
            encode_public_key(&signing_key.verifying_key())
        )
    );
    println!(
        "{}",
        tr!(
            "  离线安装: easybot plugin install {} --file {}",
            name,
            out_path.display()
        )
    );
    Ok(())
}

/// 运行 Conformance 契约测试并（可选）写出 evidence（E7）
async fn conformance(
    manager: &PluginManager,
    name: &str,
    write: bool,
    source: &str,
) -> anyhow::Result<()> {
    use easybot_adapter_kit::conformance::{run_all, sample_config};
    use easybot_core::plugin::IpcPluginAdapter;
    use easybot_core::plugin::capability::{
        CAPABILITY_MODEL_VERSION, ConformanceEvidenceDoc, ConformanceResult, ConformanceSource,
        ConformanceStatus, HandshakeCache, capability_key, parse_capabilities,
    };
    use easybot_core::plugin::manifest::PluginManifest;

    let dir = manager.plugins_dir().join(name);
    if !dir.is_dir() {
        anyhow::bail!(tr!("插件未安装：{}（{} 不存在）", name, dir.display()));
    }
    let manifest: PluginManifest =
        serde_yaml::from_str(&std::fs::read_to_string(dir.join("plugin.yaml"))?)?;
    let entry = manifest
        .command_path(&dir)
        .or_else(|_| manifest.library_path(&dir))
        .map_err(|e| anyhow::anyhow!("{e}"))?;
    if !entry.exists() {
        anyhow::bail!(tr!("入口不存在：{}", entry.display()));
    }

    let platform = manifest.name.clone();
    let display = manifest
        .display_name
        .clone()
        .unwrap_or_else(|| manifest.name.clone());
    // 预热：spawn 一次完成握手并写 .handshake.json（capabilities 在 init 后才可知；
    // conformance 的 `capabilities` 检查在 init 前运行，依赖该缓存预热）
    {
        use easybot_core::types::adapter::PlatformAdapter;
        let mut warm = Box::new(IpcPluginAdapter::new(
            entry.clone(),
            platform.clone(),
            display.clone(),
            None,
        ));
        if warm.init(sample_config()).await.is_ok() {
            let _ = warm.disconnect().await;
        }
    }
    let entry_for_factory = entry.clone();
    let platform_for_factory = platform.clone();
    let display_for_factory = display.clone();
    let handle = tokio::spawn(async move {
        run_all(
            move || {
                Box::new(IpcPluginAdapter::new(
                    entry_for_factory.clone(),
                    platform_for_factory.clone(),
                    display_for_factory.clone(),
                    None,
                ))
            },
            sample_config(),
        )
        .await;
    });
    let passed = handle.await.is_ok();

    let declared = HandshakeCache::load(&dir)
        .map(|h| h.capabilities)
        .unwrap_or_default();
    let (known, _) = parse_capabilities(&declared);
    let status = if passed {
        ConformanceStatus::Passed
    } else {
        ConformanceStatus::Failed
    };
    let doc = ConformanceEvidenceDoc {
        schema_version: 1,
        plugin: manifest.name.clone(),
        version: manifest.version.clone(),
        conformance_version: CAPABILITY_MODEL_VERSION.to_string(),
        source: match source {
            "official" => ConformanceSource::Official,
            _ => ConformanceSource::Author,
        },
        results: known
            .iter()
            .map(|c| ConformanceResult {
                capability: capability_key(c).to_string(),
                status,
            })
            .collect(),
    };
    if write {
        std::fs::write(
            dir.join("conformance.json"),
            serde_json::to_string_pretty(&doc)?,
        )?;
    }
    if !passed {
        anyhow::bail!(tr!("conformance 未通过：{}（见上方断言信息）", name));
    }
    println!(
        "{}",
        tr!(
            "conformance 通过：{}（{} 项能力，来源 {}）{}",
            name,
            doc.results.len(),
            source,
            if write {
                tr!("；已写 conformance.json")
            } else {
                String::new()
            }
        )
    );
    Ok(())
}

/// 撤销发布者公钥（E3）
async fn revoke(manager: &PluginManager, publisher: &str, public_key: &str) -> anyhow::Result<()> {
    manager.revoke_key(publisher, public_key.trim()).await?;
    println!(
        "{}",
        tr!(
            "已撤销 {} 的公钥（本地撤销记录 + .trust revoked）",
            publisher
        )
    );
    Ok(())
}

/// 应用密钥轮换（E3 双重证明）
async fn rotate(
    manager: &PluginManager,
    publisher: &str,
    statement_path: &std::path::Path,
    old_key: &str,
    new_key: &str,
) -> anyhow::Result<()> {
    let text = std::fs::read_to_string(statement_path)?;
    let stmt: easybot_core::plugin::signing::rotation::RotationStatement =
        serde_json::from_str(&text)?;
    manager
        .rotate_key(publisher, old_key.trim(), new_key.trim(), &stmt)
        .await?;
    println!(
        "{}",
        tr!("轮换已应用：{} 新钥生效，旧钥已标记撤销", publisher)
    );
    Ok(())
}

/// 导入官方签名撤销列表（E3）
async fn import_revocations(
    manager: &PluginManager,
    file: &std::path::Path,
    official_key: &str,
) -> anyhow::Result<()> {
    let text = std::fs::read_to_string(file)?;
    let list: easybot_core::plugin::signing::revocation::RevocationList =
        serde_json::from_str(&text)?;
    let outcome = manager.import_revocation_list(&list, official_key.trim())?;
    println!(
        "{}",
        tr!(
            "撤销列表已导入：序号 {}，新增 {} 条撤销记录",
            outcome.accepted_sequence,
            outcome.added
        )
    );
    Ok(())
}

/// 检查插件更新（E6）：刷新 .update.json 缓存并打印每个插件的更新状态
async fn check_update(manager: &PluginManager) -> anyhow::Result<()> {
    let results = manager.refresh_update_cache(None).await;
    if results.is_empty() {
        println!("No plugins installed.");
        return Ok(());
    }
    let installed = manager.list_installed().await;
    let map: std::collections::HashMap<String, _> =
        installed.into_iter().map(|p| (p.name.clone(), p)).collect();
    for (name, res) in results {
        match res {
            Ok(cache) => {
                let has_update = map.get(&name).map(|p| p.has_update).unwrap_or(false);
                if has_update {
                    println!(
                        "{name}: update available v{} (installed v{})",
                        cache.latest_version,
                        map.get(&name).map(|p| p.version.as_str()).unwrap_or("?")
                    );
                } else {
                    println!("{name}: up to date (latest v{})", cache.latest_version);
                }
                if let Some(c) = &cache.changelog {
                    for line in c.lines().take(3) {
                        println!("    changelog: {line}");
                    }
                }
            }
            Err(e) => println!("{name}: check failed: {e}"),
        }
    }
    Ok(())
}

/// 刷新官方撤销列表（#279）
async fn refresh_revocations(manager: &PluginManager) -> anyhow::Result<()> {
    let outcome = manager.refresh_revocations().await?;
    println!(
        "{}",
        tr!(
            "撤销列表已刷新：序号 {}（新增 {} 条），expiresAt={}，stale={}",
            outcome.accepted_sequence,
            outcome.added,
            outcome.expires_at.as_deref().unwrap_or("-"),
            outcome.stale
        )
    );
    Ok(())
}
