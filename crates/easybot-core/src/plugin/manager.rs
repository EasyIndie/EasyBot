//! 插件管理器
//!
//! 编排插件生命周期：安装/更新/卸载/启停，市场目录查询，发布者信任。
//!
//! # 信任语义（对齐 VS Code 1.97）
//!
//! - 首次安装**未受信任**发布者的插件需确认（`install` 返回 `needs_trust`，
//!   CLI/UI 弹确认后带 `trust: true` 重试）
//! - `--yes` / `trust: true` 跳过确认，但**不自动**加入 `.trust`
//!   （显式 `plugin trust <publisher>` 才写入 `{plugins_dir}/.trust`）
//! - 信任 = 配置 `trusted_publishers`（官方内置 + 覆盖） ∪ 用户 `.trust`，
//!   按**发布者**粒度，公钥指纹匹配
//!
//! # 事务性
//!
//! 安装：解析 → ABI/requires 预检 → 下载（sha256）→ 验签 → 全部通过后
//! 原子 `rename` 进 `plugins/{name}/`（临时目录与目标同文件系统）。
//! 安装/卸载/启停经内部 `Mutex` 串行化，与启动 `load_all` 互斥。

use super::error::PluginManagerError;
use super::install::{
    build_signature, check_abi, check_easybot_range, default_command_name, make_executable,
    parse_manifest_yaml, pick_version, place_installed, resolve_source, split_qualified,
    synthesize_manifest, validate_artifact_url, validate_library_name, validate_name,
};
use super::loader::{PluginError, PluginLoadPolicy, PluginLoadResult, PluginLoader};
use super::manifest::PluginManifest;
use super::registry::PluginRegistry;
use super::registry::github::GitHubRegistry;
use super::registry::types::{PluginChannel, PluginSource, PluginVersionMeta};
use super::signing::trust::{CompositePublisherTrust, PublisherTrust, TrustStore};
use super::signing::{
    PluginSignature, SIGNATURE_SCHEMA_VERSION, SigningError, parse_public_key, verify_artifact,
};
use crate::adapter::AdapterManager;
use crate::bus::EventBus;
use crate::types::config::PluginConfig;
use crate::updater::types::{current_target_triple, is_newer_than};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tokio::sync::{Mutex, RwLock};

/// 已安装插件（API/UI 展示用）
#[derive(Debug, Clone, serde::Serialize)]
pub struct InstalledPlugin {
    pub name: String,
    /// 插件类型：`adapter`（缺省）| `rules`（声明式规则包）
    pub kind: String,
    pub display_name: Option<String>,
    pub description: Option<String>,
    pub version: String,
    pub sdk_version: u32,
    pub enabled: bool,
    /// 是否存在 `plugin.sig.json`
    pub signed: bool,
    /// 签名是否通过校验（`None` = 未签名无法校验）
    pub signature_valid: Option<bool>,
    /// 发布者标识（签名文件优先，其次 manifest.author）
    pub publisher: Option<String>,
    /// 已加载时的平台名（未加载为 `None`）
    pub platform: Option<String>,
    /// 加载失败原因（未加载且非禁用时）
    pub load_error: Option<String>,
    /// 能力三轴证据（按能力维度；E1）
    pub capabilities: Vec<super::capability::CapabilityEvidence>,
    /// 协议/能力协商结果（来自握手缓存；E2）
    pub negotiation: Option<easybot_plugin_protocol::NegotiationOutcome>,
    /// 市场最新版本（来自 `.update.json` 缓存；E6）
    pub latest_version: Option<String>,
    /// 是否存在更新（本地版本 vs 缓存；E6）
    pub has_update: bool,
    /// 最新版本变更日志（`.update.json`；E6）
    pub changelog: Option<String>,
    /// 该插件实际发布/适用的 target 平台（`.update.json` 或当前宿主 triple）
    pub targets: Vec<String>,
}

/// 撤销列表状态（#279；API/CLI 展示）
#[derive(Debug, Clone, serde::Serialize)]
pub struct RevocationStatus {
    /// 已接受最高序号
    pub accepted_sequence: u64,
    /// 已接受列表生成时间（RFC 3339）
    pub generated_at: Option<String>,
    /// 已接受列表过期时间（RFC 3339）
    pub expires_at: Option<String>,
    /// 当前是否过期
    pub stale: bool,
    /// 已生效撤销记录数（本地 + 远端并集）
    pub revoked_count: usize,
}

/// 撤销列表刷新结果（#279）
#[derive(Debug, Clone, serde::Serialize)]
pub struct RevocationRefreshOutcome {
    /// 已接受最高序号
    pub accepted_sequence: u64,
    /// 本次新增撤销记录数
    pub added: usize,
    /// 列表生成时间
    pub generated_at: Option<String>,
    /// 列表过期时间
    pub expires_at: Option<String>,
    /// 刷新后是否过期
    pub stale: bool,
}

/// 安装请求
#[derive(Debug, Clone)]
pub struct InstallRequest {
    /// 插件限定名（`publisher/name` 或裸 `name`）
    pub qualified: String,
    /// 发布渠道（默认 stable）
    pub channel: PluginChannel,
    /// 接受发布者信任确认（跳过 `needs_trust`；**不自动**写入 `.trust`）
    pub trust: bool,
    /// 允许降级安装（默认拒绝）
    pub allow_downgrade: bool,
    /// 离线安装源目录（含 `plugin.yaml` + 入口可执行文件 + 可选 `plugin.sig.json`）
    pub file: Option<PathBuf>,
}

impl Default for InstallRequest {
    fn default() -> Self {
        Self {
            qualified: String::new(),
            channel: PluginChannel::Stable,
            trust: false,
            allow_downgrade: false,
            file: None,
        }
    }
}

/// 安装结果
#[derive(Debug, Clone)]
pub struct InstallOutcome {
    pub name: String,
    pub publisher: String,
    pub version: String,
    /// 需要用户确认发布者信任（未受信任且未给 `trust`）——非错误，UI 弹确认后重试
    pub needs_trust: bool,
    /// 是否为升级（覆盖已安装版本）
    pub upgraded: bool,
    /// 安装后立即加载成功的平台名（`None` = 未加载：插件被禁用或加载失败）
    pub platform: Option<String>,
    /// 安装后加载失败的原因（**安装本身成功**，只是没跑起来）
    pub load_error: Option<String>,
}

/// 更新选项
#[derive(Debug, Clone, Default)]
pub struct UpdateOptions {
    /// 跨到最新版本（默认 pin 当前版本）
    pub latest: bool,
    /// 渠道（默认 stable；`latest` 时按此渠道选最新）
    pub channel: Option<PluginChannel>,
}

/// 市场插件详情
#[derive(Debug, Clone)]
pub struct PluginInfo {
    pub source: PluginSource,
    pub versions: Vec<PluginVersionMeta>,
    pub installed_version: Option<String>,
}

/// 插件管理器
pub struct PluginManager {
    plugins_dir: PathBuf,
    /// 注册源（多源合并，Taps 模型）；热重载时经 `set_registries` 重建
    registries: RwLock<Vec<Arc<dyn PluginRegistry>>>,
    trust_store: Arc<std::sync::RwLock<TrustStore>>,
    trust_path: PathBuf,
    /// 撤销存储（`{plugins_dir}/.revocations.json`，E3 接线）
    revocations: Arc<std::sync::RwLock<super::signing::revocation::RevocationStore>>,
    revocations_path: PathBuf,
    config: Arc<RwLock<PluginConfig>>,
    loader: Arc<PluginLoader>,
    adapter_manager: Arc<AdapterManager>,
    event_bus: Arc<EventBus>,
    /// 生产模式（严格门禁：签名 / 发布者信任 / 撤销列表过期策略）
    production: bool,
    /// 插件名 → 平台名（`load_all` 时记录，供 disable/uninstall 停止适配器）
    platforms: RwLock<HashMap<String, String>>,
    /// 插件名 → 加载失败原因
    load_failures: RwLock<HashMap<String, String>>,
    /// 串行化安装/卸载/启停/更新（与启动 `load_all` 互斥）
    op_lock: Arc<Mutex<()>>,
    /// 验签结果缓存：插件目录 → (入口 mtime, 入口大小, 结果)。
    ///
    /// `list_installed()` 每次都要读入口文件并做 ed25519 验签（单插件 ~100ms，
    /// 多插件线性增长）。文件没变就不必重算 —— 用 mtime+size 作为指纹，安装/更新
    /// 会替换文件，指纹随之变化。
    signature_cache: RwLock<HashMap<PathBuf, (u64, u64, SignatureStatus)>>,
}

/// 验签结果：`(有签名, 签名是否有效, 发布者)`
type SignatureStatus = (bool, Option<bool>, Option<String>);

impl PluginManager {
    /// 创建插件管理器
    ///
    /// 加载策略：dev（`production=false`）用 lenient——有签名验签、无签名仅告警；
    /// prod 由配置决定：`allow_untrusted=false` 时 strict（强制签名 + 发布者信任），
    /// `allow_untrusted=true` 时退化为"有签名验、无签名放行"。`verify_signatures`
    /// 配置关闭时跳过签名校验（死字段接线）。
    #[allow(clippy::too_many_arguments)]
    pub async fn new(
        plugins_dir: PathBuf,
        config: Arc<RwLock<PluginConfig>>,
        adapter_manager: Arc<AdapterManager>,
        event_bus: Arc<EventBus>,
        production: bool,
    ) -> Self {
        let trust_path = plugins_dir.join(".trust");
        let trust_store = Arc::new(std::sync::RwLock::new(TrustStore::load(&trust_path)));
        let revocations_path = plugins_dir.join(".revocations.json");
        let revocations = Arc::new(std::sync::RwLock::new(
            super::signing::revocation::RevocationStore::load(&revocations_path),
        ));
        let cfg = config.read().await;

        let policy = if production && !cfg.allow_untrusted {
            // prod 且不允许未受信任：强制签名 + 发布者信任（配置 trusted_publishers ∪ .trust）
            PluginLoadPolicy::strict(Some(Arc::new(CompositePublisherTrust::new(
                trust_store.clone(),
                cfg.trusted_publishers.clone(),
            ))))
        } else {
            PluginLoadPolicy {
                verify_signatures: cfg.verify_signatures,
                require_signatures: false,
                trust: None,
            }
        };
        let loader = Arc::new(PluginLoader::with_policy(plugins_dir.clone(), policy));
        let registries = build_registries(&cfg);
        drop(cfg);
        Self {
            plugins_dir,
            registries: RwLock::new(registries),
            trust_store,
            trust_path,
            revocations,
            revocations_path,
            config,
            loader,
            adapter_manager,
            event_bus,
            production,
            platforms: RwLock::new(HashMap::new()),
            load_failures: RwLock::new(HashMap::new()),
            op_lock: Arc::new(Mutex::new(())),
            signature_cache: RwLock::new(HashMap::new()),
        }
    }

    /// 按配置重建注册源（热重载 `plugins.registries` 后调用）
    pub async fn set_registries(&self, config: &PluginConfig) {
        *self.registries.write().await = build_registries(config);
    }

    /// 直接替换注册源列表（测试注入 / 运行时自定义）
    pub async fn set_registry_sources(&self, regs: Vec<Arc<dyn PluginRegistry>>) {
        *self.registries.write().await = regs;
    }

    pub fn plugins_dir(&self) -> &Path {
        &self.plugins_dir
    }

    pub fn loader(&self) -> &PluginLoader {
        &self.loader
    }

    pub fn trust_store(&self) -> &Arc<std::sync::RwLock<TrustStore>> {
        &self.trust_store
    }

    /// 将已加载插件注册为适配器工厂（启动时 `load_all` 后调用）
    pub async fn register_loaded(&self) {
        self.loader
            .register_all(self.adapter_manager.registry(), self.event_bus.clone())
            .await;
    }

    /// 扫描并加载全部插件，记录 插件名 → 平台名 映射与加载失败原因
    pub async fn load_all(&self) -> (Vec<PluginLoadResult>, Vec<(PathBuf, PluginError)>) {
        let (named, failed) = self.loader.load_all_with_names().await;

        let mut platforms = HashMap::new();
        for (dir_name, result) in &named {
            platforms.insert(dir_name.clone(), result.platform_name.clone());
        }
        // Runtime Verification 证据（E1 / A3）：加载（握手+初始化）成功即记为探测通过
        for (dir_name, _) in &named {
            self.record_runtime_evidence(dir_name).await;
        }
        // Runtime Verification 证据（E1 / A3）：加载（握手+初始化）成功即记为探测通过
        for (dir_name, _) in &named {
            self.record_runtime_evidence(dir_name).await;
        }
        let mut failures = HashMap::new();
        for (path, err) in &failed {
            if let Some(name) = path.file_name().map(|n| n.to_string_lossy().into_owned())
                && !name.starts_with('.')
            {
                failures.insert(name, err.to_string());
            }
        }

        *self.platforms.write().await = platforms;
        *self.load_failures.write().await = failures;
        (
            named.into_iter().map(|(_, result)| result).collect(),
            failed,
        )
    }

    /// 列出已安装插件（含签名状态与加载失败原因，不启动插件进程）
    /// 读入口文件做验签，结果按 (mtime, size) 缓存（文件变了才重算）。
    async fn cached_signature_status(
        &self,
        dir: &Path,
        manifest: &PluginManifest,
    ) -> SignatureStatus {
        let entry = manifest.command_path(dir).ok();
        let fingerprint = if manifest.is_rules() {
            // 规则包签名覆盖内容摘要：指纹取内容摘要哈希 + 签名文件长度
            let digest = super::signing::rulepack::rules_pack_digest(dir).unwrap_or_default();
            let h = digest
                .bytes()
                .fold(0u64, |acc, b| acc.wrapping_mul(31).wrapping_add(b as u64));
            let sig_len = std::fs::metadata(dir.join("plugin.sig.json"))
                .map(|m| m.len())
                .unwrap_or(0);
            (h, sig_len)
        } else {
            entry
                .as_deref()
                .and_then(|path| std::fs::metadata(path).ok())
                .map(|meta| {
                    let mtime = meta
                        .modified()
                        .ok()
                        .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
                        .map(|d| d.as_nanos() as u64)
                        .unwrap_or(0);
                    (mtime, meta.len())
                })
                .unwrap_or((0, 0))
        };

        if let Some((mtime, size, status)) = self.signature_cache.read().await.get(dir).cloned()
            && (mtime, size) == fingerprint
        {
            return status;
        }

        let status = inspect_signature(dir, manifest);
        self.signature_cache.write().await.insert(
            dir.to_path_buf(),
            (fingerprint.0, fingerprint.1, status.clone()),
        );
        status
    }

    pub async fn list_installed(&self) -> Vec<InstalledPlugin> {
        let mut out = Vec::new();
        let entries = match std::fs::read_dir(&self.plugins_dir) {
            Ok(entries) => entries,
            Err(_) => return out,
        };
        let platforms = self.platforms.read().await;
        let failures = self.load_failures.read().await;

        for entry in entries.flatten() {
            let path = entry.path();
            if !path.is_dir() {
                continue;
            }
            let name = match path.file_name().map(|n| n.to_string_lossy().into_owned()) {
                Some(n) => n,
                None => continue,
            };
            if name.starts_with('.') {
                continue;
            }
            let manifest_path = path.join("plugin.yaml");
            if !manifest_path.exists() {
                continue;
            }

            // 清单解析（失败仍展示，标 load_error）
            let manifest = match parse_manifest_yaml(
                &std::fs::read_to_string(&manifest_path).unwrap_or_default(),
            ) {
                Ok(m) => m,
                Err(e) => {
                    out.push(InstalledPlugin {
                        name,
                        kind: "adapter".to_string(),
                        display_name: None,
                        description: None,
                        version: String::new(),
                        sdk_version: 0,
                        enabled: true,
                        signed: path.join("plugin.sig.json").exists(),
                        signature_valid: None,
                        publisher: None,
                        platform: None,
                        load_error: Some(format!("manifest parse error: {e}")),
                        capabilities: Vec::new(),
                        negotiation: None,
                        latest_version: None,
                        has_update: false,
                        changelog: None,
                        targets: Vec::new(),
                    });
                    continue;
                }
            };

            // 签名状态（读入口文件验签，不启动插件进程；结果按文件指纹缓存）
            let (signed, signature_valid, publisher) =
                self.cached_signature_status(&path, &manifest).await;

            // 平台/加载失败映射：`load_all` 按**目录名**记录，市场安装目录名 ==
            // manifest.name；手动放置插件目录名可能与 manifest.name 不一致 →
            // 先按 manifest.name 查，未命中回退目录名。
            let lookup = [manifest.name.as_str(), name.as_str()];
            let platform = lookup.iter().find_map(|n| platforms.get(*n)).cloned();
            let load_error = lookup.iter().find_map(|n| failures.get(*n)).cloned();

            // 能力三轴证据（E1）：握手缓存 + conformance.json（独立证据）+ runtime 记录
            let handshake = super::capability::HandshakeCache::load(&path);
            let declared = handshake
                .as_ref()
                .map(|h| h.capabilities.clone())
                .unwrap_or_default();
            let conformance = super::capability::load_conformance_evidence(&path);
            let evidence_doc = super::capability::load_runtime_evidence(&self.plugins_dir);
            let env = super::capability::RuntimeEnv::current(Vec::new());
            let digest = crate::plugin::install::entry_digest(&path, &manifest).unwrap_or_default();
            let runtime = super::capability::find_runtime_record(
                &evidence_doc,
                &manifest.name,
                &manifest.version,
                &digest,
                &env,
            );
            let capabilities = super::capability::merge_capability_evidence(
                &declared,
                conformance.as_ref(),
                runtime,
            );
            let negotiation = handshake.as_ref().and_then(|h| h.negotiation.clone());

            // 市场更新信息（E6）：只读本地缓存（离线可用）
            let update = super::update_cache::UpdateCache::load(&path);
            let latest_version = update.as_ref().map(|u| u.latest_version.clone());
            let has_update = update
                .as_ref()
                .map(|u| u.has_update_over(&manifest.version))
                .unwrap_or(false);
            let changelog = update.as_ref().and_then(|u| u.changelog.clone());
            let targets = update
                .as_ref()
                .map(|u| u.targets.clone())
                .filter(|t| !t.is_empty())
                .unwrap_or_else(|| {
                    current_target_triple()
                        .map(|t| vec![t.to_string()])
                        .unwrap_or_default()
                });

            out.push(InstalledPlugin {
                name: manifest.name.clone(),
                kind: if manifest.is_rules() {
                    "rules".to_string()
                } else {
                    "adapter".to_string()
                },
                display_name: manifest.display_name.clone(),
                description: manifest.description.clone(),
                version: manifest.version.clone(),
                sdk_version: manifest.sdk_version,
                enabled: manifest.is_enabled(),
                signed,
                signature_valid,
                publisher: publisher.or_else(|| manifest.author.clone()),
                platform,
                load_error,
                capabilities,
                negotiation,
                latest_version,
                has_update,
                changelog,
                targets,
            });
        }
        out
    }

    /// 刷新市场更新信息缓存（E6）
    ///
    /// 逐个已安装插件查询市场最新版本，写 `{plugin_dir}/.update.json`（含支持平台与
    /// 变更日志）。**离线可用**：列表只读缓存；本方法才打网络，失败逐插件报告。
    pub async fn refresh_update_cache(
        &self,
        only: Option<&str>,
    ) -> Vec<(String, Result<super::update_cache::UpdateCache, String>)> {
        let mut out = Vec::new();
        let installed = self.list_installed().await;
        let regs = self.registries.read().await.clone();
        for p in installed {
            if let Some(filter) = only
                && p.name != filter
            {
                continue;
            }
            let res: Result<super::update_cache::UpdateCache, String> = async {
                let (registry, source) = resolve_source(&regs, None, &p.name)
                    .await
                    .map_err(|e| e.to_string())?;
                let versions = registry
                    .versions_for(&source, 50)
                    .await
                    .map_err(|e| e.to_string())?;
                let meta = pick_version(&versions, PluginChannel::Stable)
                    .ok_or_else(|| "no stable version available".to_string())?;
                let mut targets: Vec<String> = meta.artifacts.keys().cloned().collect();
                targets.sort();
                let cache = super::update_cache::UpdateCache {
                    schema_version: 1,
                    latest_version: meta.version.clone(),
                    channel: meta.channel,
                    targets,
                    changelog: meta.changelog.clone(),
                    checked_at: chrono::Utc::now().timestamp_millis(),
                };
                cache
                    .save(&self.plugins_dir.join(&p.name))
                    .map_err(|e| e.to_string())?;
                Ok(cache)
            }
            .await;
            out.push((p.name, res));
        }
        out
    }

    /// 市场目录 + 版本元数据（E6/A5）：`with_versions` 时逐源拉版本列表（失败降级为空）
    pub async fn search_catalog_with_versions(
        &self,
        query: Option<&str>,
        channel: PluginChannel,
    ) -> Vec<(PluginSource, Vec<PluginVersionMeta>)> {
        let sources = self.search_catalog(query).await;
        let regs = self.registries.read().await.clone();
        let mut out = Vec::with_capacity(sources.len());
        for source in sources {
            let versions = match resolve_source(&regs, Some(&source.publisher), &source.name).await
            {
                Ok((registry, _)) => registry
                    .versions_for(&source, 20)
                    .await
                    .unwrap_or_default()
                    .into_iter()
                    .filter(|v| v.channel == channel)
                    .collect(),
                Err(_) => Vec::new(),
            };
            out.push((source, versions));
        }
        out
    }

    /// 搜索市场目录（多源合并；`query` 过滤名称/描述/标签）
    pub async fn search_catalog(&self, query: Option<&str>) -> Vec<PluginSource> {
        let regs = self.registries.read().await.clone();
        let mut all = Vec::new();
        for reg in &regs {
            match reg.catalog().await {
                Ok(catalog) => all.extend(catalog.plugins),
                Err(e) => tracing::warn!("plugin catalog fetch failed: {e}"),
            }
        }
        // 按 publisher/name 去重（首源优先）
        let mut seen = HashSet::new();
        all.retain(|p| seen.insert(format!("{}/{}", p.publisher, p.name)));

        if let Some(q) = query.map(|s| s.trim()).filter(|s| !s.is_empty()) {
            let q = q.to_lowercase();
            all.retain(|p| {
                p.name.to_lowercase().contains(&q)
                    || p.display_name
                        .as_deref()
                        .unwrap_or("")
                        .to_lowercase()
                        .contains(&q)
                    || p.description
                        .as_deref()
                        .unwrap_or("")
                        .to_lowercase()
                        .contains(&q)
                    || p.tags.iter().any(|t| t.to_lowercase().contains(&q))
            });
        }
        all
    }

    /// 市场插件详情（源码条目 + 版本列表 + 已装版本）
    pub async fn plugin_info(&self, qualified: &str) -> Result<PluginInfo, PluginManagerError> {
        let (publisher, name) = split_qualified(qualified);
        validate_name(&name)?;
        let regs = self.registries.read().await.clone();
        let (registry, source) = resolve_source(&regs, publisher.as_deref(), &name).await?;
        let versions = registry.versions_for(&source, 50).await?;
        let installed = self.read_installed_manifest(&name).await?;
        Ok(PluginInfo {
            source,
            versions,
            installed_version: installed.map(|m| m.version),
        })
    }

    /// 安装插件（市场下载 或 离线 `--file`）
    pub async fn install(&self, req: InstallRequest) -> Result<InstallOutcome, PluginManagerError> {
        let _guard = self.op_lock.lock().await;

        if let Some(file) = &req.file {
            let is_zip = file
                .extension()
                .and_then(|e| e.to_str())
                .map(|e| e.eq_ignore_ascii_case("zip"))
                .unwrap_or(false);
            if is_zip {
                // 规则包 ZIP（市场/离线共用：plugin.yaml + rules/**/*.yaml + plugin.sig.json）
                // 与适配器全平台 Bundle 共存：Bundle 的清单签名校验优先，失败且清单为 kind: rules 时按规则包处理。
                let bytes = std::fs::read(file)?;
                if super::bundle::verify_bundle_integrity(&bytes).is_err()
                    && let Ok(entries) = super::bundle::zip_read(&bytes)
                    && entries
                        .get("plugin.yaml")
                        .map(|b| {
                            parse_manifest_yaml(&String::from_utf8_lossy(b))
                                .map(|m| m.is_rules())
                                .unwrap_or(false)
                        })
                        .unwrap_or(false)
                {
                    return self.install_rules_zip(&bytes, &req, None).await;
                }
                return self.install_from_bundle(file, &req).await;
            }
            return self.install_from_file(file, &req).await;
        }

        let (publisher, name) = split_qualified(&req.qualified);
        validate_name(&name)?;

        let regs = self.registries.read().await.clone();
        let (registry, source) = resolve_source(&regs, publisher.as_deref(), &name).await?;
        let versions = registry.versions_for(&source, 50).await?;
        let meta = pick_version(&versions, req.channel).ok_or_else(|| {
            PluginManagerError::Other(format!(
                "no '{}' release of plugin '{}' found",
                channel_label(req.channel),
                name
            ))
        })?;

        self.install_meta(
            registry,
            &source,
            meta,
            req.trust,
            req.allow_downgrade,
            false,
        )
        .await
    }

    /// 更新插件（默认 pin 当前版本；`--latest`/`--channel` 跨版本）
    pub async fn update(
        &self,
        name: &str,
        opts: UpdateOptions,
    ) -> Result<InstallOutcome, PluginManagerError> {
        let _guard = self.op_lock.lock().await;
        // 支持 `publisher/name` 限定名（与 install / info 一致；已安装校验用裸名）
        let (publisher, name) = split_qualified(name);
        validate_name(&name)?;
        let installed = self
            .read_installed_manifest(&name)
            .await?
            .ok_or_else(|| PluginManagerError::NotFound(name.clone()))?;

        let regs = self.registries.read().await.clone();
        let (registry, source) = resolve_source(&regs, publisher.as_deref(), &name).await?;
        let versions = registry.versions_for(&source, 50).await?;
        let channel = opts.channel.unwrap_or(PluginChannel::Stable);

        let meta = if opts.latest {
            let m = pick_version(&versions, channel).ok_or_else(|| {
                PluginManagerError::Other(format!(
                    "no '{}' release of plugin '{}' found",
                    channel_label(channel),
                    name
                ))
            })?;
            if m.version == installed.version {
                return Err(PluginManagerError::AlreadyInstalled(name.clone()));
            }
            m
        } else {
            // 默认 pin 当前版本：重新拉取同版本产物（重建/修复刷新）
            versions
                .iter()
                .find(|v| v.version == installed.version)
                .ok_or_else(|| PluginManagerError::VersionNotFound {
                    name: name.clone(),
                    version: installed.version.clone(),
                })?
        };

        // 已装插件更新：同密钥信任视为已授予；发布者换了公钥（密钥轮换/泄露）→
        // `is_publisher_trusted` 判定未受信任 → 返回 `needs_trust` 由 CLI/UI 显式确认。
        // `trust=false`：更新**不自动**写入 `.trust`（对齐"一次性确认"信任语义）。
        self.install_meta(registry, &source, meta, false, false, true)
            .await
    }

    /// 卸载插件（停止+注销运行中的适配器后删除目录）
    pub async fn uninstall(&self, name: &str) -> Result<(), PluginManagerError> {
        let _guard = self.op_lock.lock().await;
        self.signature_cache.write().await.clear();
        validate_name(name)?;
        let dir = self.plugins_dir.join(name);
        if !dir.exists() {
            return Err(PluginManagerError::NotFound(name.to_string()));
        }

        // 注意：不能写成 `if let Some(p) = self.platforms.read().await.get(name).cloned() {…}` ——
        // `if let` 的临时值（读锁守卫）会活到整个 body，而 `stop_adapter` 里要取
        // **写锁**，于是「卸载一个正在运行的插件」会永久死锁（`DELETE /plugins/{name}` 挂住，
        // 并把 `op_lock` 一起占死，之后所有插件操作都无响应）。
        let platform = { self.platforms.read().await.get(name).cloned() };
        if let Some(platform) = platform {
            self.stop_adapter(name, &platform).await?;
        }
        std::fs::remove_dir_all(&dir)?;
        Ok(())
    }

    /// 启用/禁用插件（**立即生效**，无需重启网关）
    ///
    /// - 禁用：写 `enabled:false` 并立即 stop+unregister（适配器停止）；
    /// - 启用：写 `enabled:true` → 重新加载插件目录（含启动验签，策略与启动扫描一致）
    ///   → 注册工厂 → 启动适配器。任一步失败则回滚清单并返回错误。
    pub async fn set_enabled(&self, name: &str, enabled: bool) -> Result<bool, PluginManagerError> {
        let _guard = self.op_lock.lock().await;
        let dir = self.plugins_dir.join(name);
        let manifest_path = dir.join("plugin.yaml");
        if !manifest_path.exists() {
            return Err(PluginManagerError::NotFound(name.to_string()));
        }
        let content = std::fs::read_to_string(&manifest_path)?;
        let mut manifest = parse_manifest_yaml(&content)?;
        manifest.enabled = Some(enabled);

        // 规则包只切换 enabled 开关（无适配器可启停）
        if manifest.is_rules() {
            let yaml = serde_yaml::to_string(&manifest)?;
            let tmp = dir.join("plugin.yaml.tmp");
            std::fs::write(&tmp, yaml)?;
            std::fs::rename(&tmp, &manifest_path)?;
            return Ok(enabled);
        }

        // temp + rename 原子改写（防半写损坏清单）
        let yaml = serde_yaml::to_string(&manifest)?;
        let tmp = dir.join("plugin.yaml.tmp");
        std::fs::write(&tmp, yaml)?;
        std::fs::rename(&tmp, &manifest_path)?;

        if !enabled {
            // 注意：不能写成 `if let Some(p) = self.platforms.read().await.get(name) {…}` ——
            // `if let` 的临时值（读锁守卫）会活到整个 body，而 `stop_adapter` 里要取
            // **写锁**，于是运行中的插件执行 `plugin disable` 会永久死锁。
            let platform = { self.platforms.read().await.get(name).cloned() };
            if let Some(platform) = platform {
                self.stop_adapter(name, &platform).await?;
            }
            return Ok(false);
        }

        // ── 热启用 ──
        match self.enable_now(name, &dir).await {
            Ok(()) => Ok(true),
            Err(e) => {
                // 回滚清单，避免「清单说启用、实际没运行」
                manifest.enabled = Some(false);
                if let Ok(yaml) = serde_yaml::to_string(&manifest) {
                    let tmp = dir.join("plugin.yaml.tmp");
                    if std::fs::write(&tmp, yaml).is_ok() {
                        let _ = std::fs::rename(&tmp, &manifest_path);
                    }
                }
                Err(e)
            }
        }
    }

    /// 加载插件目录 → 注册工厂 → 启动适配器（`set_enabled(true)` 的实现）。
    async fn enable_now(&self, name: &str, dir: &Path) -> Result<(), PluginManagerError> {
        let result = self.loader.load_dir(dir).await?;
        let platform = result.platform_name.clone();
        let display_name = result.display_name.clone();

        // 与启动扫描一致的验签策略已在 loader 内部执行（`--production` 下未签名直接拒绝）。
        if !self
            .loader
            .register_platform(
                self.adapter_manager.registry(),
                self.event_bus.clone(),
                &platform,
            )
            .await
        {
            self.loader.unload(&platform).await;
            return Err(PluginManagerError::StopFailed {
                platform,
                detail: "plugin loaded but factory registration failed".to_string(),
            });
        }

        // 多实例语义（RFC-0002 §4.8）：plugin enable = 启动该插件类型下
        // **所有 enabled 的 bot**（每个 bot 一个进程）。`bots.yaml` 是唯一真值；
        // 若该平台在 bots.yaml 里没有任何条目，则退化为「默认 bot」
        // （`bot_id == platform`），保持旧部署可用。
        let bots = self.adapter_manager.bots().await;
        let instances: Vec<crate::config::BotConfig> = bots
            .bots
            .iter()
            .filter(|bot| bot.platform == platform && bot.enabled)
            .cloned()
            .collect();
        let instances = if instances.is_empty() {
            vec![crate::config::BotConfig {
                id: platform.clone(),
                platform: platform.clone(),
                enabled: true,
                token: None,
                token_file: None,
                api_key: None,
                base_url: None,
                extra: serde_json::Value::Null,
                data_dir: None,
                locale: None,
                tags: Vec::new(),
            }]
        } else {
            instances
        };

        let mut started = Vec::with_capacity(instances.len());
        for bot in &instances {
            let config = bot.to_adapter_config();
            match self.adapter_manager.start(&bot.id, config).await {
                Ok(result) if result.ok => started.push(bot.id.clone()),
                Ok(result) => {
                    self.rollback_plugin_start(&platform, &started).await;
                    return Err(PluginManagerError::StopFailed {
                        platform,
                        detail: result.error.unwrap_or_else(|| "adapter init failed".into()),
                    });
                }
                Err(e) => {
                    self.rollback_plugin_start(&platform, &started).await;
                    return Err(PluginManagerError::StopFailed {
                        platform,
                        detail: format!("bot '{}': {e}", bot.id),
                    });
                }
            }
        }

        self.platforms
            .write()
            .await
            .insert(name.to_string(), platform.clone());
        self.load_failures.write().await.remove(name);
        tracing::info!(
            "Plugin '{}' enabled and started live as '{}' ({})",
            name,
            platform,
            display_name
        );
        Ok(())
    }

    /// 回滚一次「插件启用」已启动的 bot 实例（任一实例失败时保证不留半启用状态）。
    async fn rollback_plugin_start(&self, platform: &str, started: &[String]) {
        for bot_id in started {
            let _ = self.adapter_manager.stop(bot_id).await;
        }
        self.adapter_manager.registry().unregister(platform).await;
        self.loader.unload(platform).await;
    }

    /// 写入 Runtime Verification 证据（E1 / A3）：插件加载（握手+初始化）成功后的探测记录
    ///
    /// 绑定：插件版本 + 入口文件摘要、宿主版本、OS/架构、权限集合（当前无）、探测器版本。
    /// 同版本号不同二进制 → 摘要变化 → 旧记录不复用。
    async fn record_runtime_evidence(&self, name: &str) {
        use super::capability::{
            HandshakeCache, RuntimeEnv, RuntimeEvidenceRecord, RuntimeResult, RuntimeStatus,
            capability_key, load_runtime_evidence, parse_capabilities, save_runtime_evidence,
            upsert_runtime_record,
        };
        let dir = self.plugins_dir.join(name);
        let Ok(Some(manifest)) = self.read_installed_manifest(name).await else {
            return;
        };
        let Some(digest) = super::install::entry_digest(&dir, &manifest) else {
            return;
        };
        let declared = HandshakeCache::load(&dir)
            .map(|h| h.capabilities)
            .unwrap_or_default();
        let (known, _) = parse_capabilities(&declared);
        let results: Vec<RuntimeResult> = known
            .iter()
            .map(|c| RuntimeResult {
                capability: capability_key(c).to_string(),
                status: RuntimeStatus::Verified,
            })
            .collect();
        let env = RuntimeEnv::current(Vec::new());
        let record = RuntimeEvidenceRecord {
            plugin: manifest.name.clone(),
            plugin_version: manifest.version.clone(),
            plugin_digest: digest,
            host_version: env.host_version,
            os: env.os,
            arch: env.arch,
            permissions: env.permissions,
            probe_version: env.probe_version,
            verified_at: chrono::Utc::now().timestamp_millis(),
            results,
        };
        let mut doc = load_runtime_evidence(&self.plugins_dir);
        upsert_runtime_record(&mut doc, record);
        if let Err(e) = save_runtime_evidence(&self.plugins_dir, &doc) {
            tracing::debug!(error = %e, "failed to save runtime evidence");
        }
    }

    /// 显式信任发布者（写入 `{plugins_dir}/.trust`）
    ///
    /// 先校验公钥格式（ed25519 base64），防止坏数据进 `.trust`。
    pub async fn trust_publisher(
        &self,
        publisher: &str,
        public_key_b64: &str,
    ) -> Result<(), SigningError> {
        parse_public_key(public_key_b64)?;
        let mut trust = self
            .trust_store
            .write()
            .map_err(|_| SigningError::Other("trust store lock poisoned".to_string()))?;
        trust.add(publisher, public_key_b64);
        // 确保 plugins 目录存在（市场安装前目录可能尚未创建）
        std::fs::create_dir_all(&self.plugins_dir)?;
        trust.save(&self.trust_path)
    }

    /// 撤销这把公钥（写入 `.trust` 状态 + 本地撤销记录 `.revocations.json`，E3）
    pub async fn revoke_key(
        &self,
        publisher: &str,
        public_key_b64: &str,
    ) -> Result<(), PluginManagerError> {
        parse_public_key(public_key_b64)?;
        let mut trust = self
            .trust_store
            .write()
            .map_err(|_| SigningError::Other("trust store lock poisoned".to_string()))?;
        trust.revoke(publisher, public_key_b64);
        std::fs::create_dir_all(&self.plugins_dir)?;
        trust.save(&self.trust_path)?;
        drop(trust);
        let mut rev = self
            .revocations
            .write()
            .map_err(|_| SigningError::Other("revocation store lock poisoned".to_string()))?;
        rev.add_local(super::signing::revocation::RevocationRecord {
            publisher: publisher.to_string(),
            key_fingerprint: super::signing::public_key_fingerprint(public_key_b64),
            revoked_at: chrono::Utc::now().to_rfc3339(),
            reason: "local revocation".to_string(),
        });
        rev.save(&self.revocations_path)
            .map_err(|e| PluginManagerError::Other(e.to_string()))
    }

    /// 应用密钥轮换（双重证明验过后：新钥生效，旧钥标记已撤销）
    pub async fn rotate_key(
        &self,
        publisher: &str,
        old_public_key_b64: &str,
        new_public_key_b64: &str,
        statement: &super::signing::rotation::RotationStatement,
    ) -> Result<(), PluginManagerError> {
        statement
            .verify_with(old_public_key_b64, new_public_key_b64)
            .map_err(|e| PluginManagerError::Other(format!("rotation statement: {e}")))?;
        if statement.publisher_id != publisher {
            return Err(PluginManagerError::Other(
                "rotation statement publisherId mismatch".into(),
            ));
        }
        parse_public_key(new_public_key_b64)?;
        let mut trust = self
            .trust_store
            .write()
            .map_err(|_| SigningError::Other("trust store lock poisoned".to_string()))?;
        trust.apply_rotation(publisher, old_public_key_b64, new_public_key_b64);
        std::fs::create_dir_all(&self.plugins_dir)?;
        trust.save(&self.trust_path)?;
        Ok(())
    }

    /// 导入官方签名的撤销列表（验签 + 防回滚 + 记录单调）
    pub fn import_revocation_list(
        &self,
        list: &super::signing::revocation::RevocationList,
        official_public_key_b64: &str,
    ) -> Result<super::signing::revocation::ApplyOutcome, PluginManagerError> {
        list.verify(official_public_key_b64)
            .map_err(|e| PluginManagerError::Other(format!("revocation list: {e}")))?;
        let mut rev = self
            .revocations
            .write()
            .map_err(|_| SigningError::Other("revocation store lock poisoned".to_string()))?;
        let outcome = rev
            .apply_remote(list)
            .map_err(|e| PluginManagerError::Other(format!("revocation list: {e}")))?;
        std::fs::create_dir_all(&self.plugins_dir)?;
        rev.save(&self.revocations_path)
            .map_err(|e| PluginManagerError::Other(e.to_string()))?;
        Ok(outcome)
    }

    /// 该公钥是否已撤销（本地 `.trust` + `.revocations.json`）
    pub fn is_key_revoked(&self, publisher: &str, public_key_b64: &str) -> bool {
        let fp = super::signing::public_key_fingerprint(public_key_b64);
        let in_revocations = self
            .revocations
            .read()
            .map(|r| r.is_revoked(publisher, &fp))
            .unwrap_or(false);
        if in_revocations {
            return true;
        }
        self.trust_store
            .read()
            .map(|t| t.is_revoked(publisher, public_key_b64))
            .unwrap_or(false)
    }

    /// 撤销列表当前状态（#279；API/CLI 展示）
    pub fn revocation_status(&self) -> RevocationStatus {
        let r = self.revocations.read().unwrap();
        RevocationStatus {
            accepted_sequence: r.accepted_sequence,
            generated_at: r.generated_at.clone(),
            expires_at: r.expires_at.clone(),
            stale: r.is_stale(chrono::Utc::now()),
            revoked_count: r.records.len(),
        }
    }

    /// 刷新官方签名撤销列表（#279）：HTTP 拉取 → 验签 → 防回滚应用 → 落盘
    pub async fn refresh_revocations(
        &self,
    ) -> Result<RevocationRefreshOutcome, PluginManagerError> {
        let cfg = self.config.read().await.clone();
        let url = cfg.revocation_list_url.clone().ok_or_else(|| {
            PluginManagerError::Other("plugins.revocationListUrl is not configured".into())
        })?;
        let lowered = url.to_ascii_lowercase();
        let allowed = lowered.starts_with("https://")
            || lowered.starts_with("http://127.0.0.1")
            || lowered.starts_with("http://localhost");
        if !allowed {
            return Err(PluginManagerError::InvalidArtifactUrl(url));
        }
        let client = reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(15))
            .build()
            .map_err(|e| PluginManagerError::Other(format!("http client: {e}")))?;
        let resp = client
            .get(&url)
            .send()
            .await
            .map_err(|e| PluginManagerError::Other(format!("fetch revocation list: {e}")))?;
        if !resp.status().is_success() {
            return Err(PluginManagerError::Other(format!(
                "fetch revocation list: HTTP {}",
                resp.status()
            )));
        }
        let text = resp
            .text()
            .await
            .map_err(|e| PluginManagerError::Other(format!("read revocation list: {e}")))?;
        let list: super::signing::revocation::RevocationList = serde_json::from_str(&text)
            .map_err(|e| PluginManagerError::Other(format!("invalid revocation list: {e}")))?;
        let keys = self.revocation_verifier_keys(&cfg);
        if keys.is_empty() {
            return Err(PluginManagerError::Other(format!(
                "no trusted public key for revocation publisher '{}' (plugins.trustedPublishers)",
                cfg.revocation_publisher
            )));
        }
        if !keys.iter().any(|k| list.verify(k).is_ok()) {
            return Err(PluginManagerError::Other(
                "revocation list signature verification failed".into(),
            ));
        }
        let mut rev = self.revocations.write().unwrap();
        let outcome = rev
            .apply_remote(&list)
            .map_err(|e| PluginManagerError::Other(format!("revocation list: {e}")))?;
        std::fs::create_dir_all(&self.plugins_dir)?;
        rev.save(&self.revocations_path)
            .map_err(|e| PluginManagerError::Other(e.to_string()))?;
        let stale = rev.is_stale(chrono::Utc::now());
        Ok(RevocationRefreshOutcome {
            accepted_sequence: outcome.accepted_sequence,
            added: outcome.added,
            generated_at: rev.generated_at.clone(),
            expires_at: rev.expires_at.clone(),
            stale,
        })
    }

    /// 撤销列表验签公钥候选：配置 `trustedPublishers[revocationPublisher]` + 本地 `.trust` 中
    /// 该发布者的活动公钥。
    fn revocation_verifier_keys(&self, cfg: &PluginConfig) -> Vec<String> {
        let mut keys = Vec::new();
        if let Some(k) = cfg.trusted_publishers.get(&cfg.revocation_publisher) {
            keys.push(k.clone());
        }
        if let Ok(store) = self.trust_store.read() {
            for e in &store.publishers {
                if e.publisher == cfg.revocation_publisher
                    && e.status == super::signing::trust::KeyStatus::Active
                    && let Some(k) = &e.public_key
                    && !keys.contains(k)
                {
                    keys.push(k.clone());
                }
            }
        }
        keys
    }

    /// 撤销列表过期策略（#279）：生产模式始终拒绝；非生产默认拒绝，可由
    /// `plugins.allowStaleRevocations=true` 放行（带告警）；本地已确认撤销记录永不受影响。
    fn ensure_revocations_fresh(&self, cfg: &PluginConfig) -> Result<(), PluginManagerError> {
        let stale = self
            .revocations
            .read()
            .map(|r| r.is_stale(chrono::Utc::now()))
            .unwrap_or(false);
        if !stale {
            return Ok(());
        }
        if self.production {
            return Err(PluginManagerError::StaleRevocationList);
        }
        if cfg.allow_stale_revocations {
            tracing::warn!(
                "revocation list is stale; proceeding because plugins.allowStaleRevocations=true"
            );
            return Ok(());
        }
        Err(PluginManagerError::StaleRevocationList)
    }

    /// 读取已安装插件的清单（未安装返回 `None`）
    pub async fn read_installed_manifest(
        &self,
        name: &str,
    ) -> Result<Option<PluginManifest>, PluginManagerError> {
        let dir = self.plugins_dir.join(name);
        let manifest_path = dir.join("plugin.yaml");
        if !manifest_path.exists() {
            return Ok(None);
        }
        let content = std::fs::read_to_string(&manifest_path)?;
        Ok(Some(parse_manifest_yaml(&content)?))
    }

    /// 市场安装规则包（`easybot-plugin.json` 含 `kind: rules` / `artifacts.rules`）
    ///
    /// 制品是 store-only ZIP（`plugin.yaml` + `rules/**/*.yaml` + `plugin.sig.json`）。
    /// 下载后校验 sha256（由 registry.download 完成），解包后复用 install_rules_pack：
    /// DSL 校验 + RulePackSignature（摘要+验签+撤销+发布者信任）与离线安装完全一致。
    async fn install_rules_pack_meta(
        &self,
        registry: Arc<dyn PluginRegistry>,
        source: &PluginSource,
        meta: &PluginVersionMeta,
        trust: bool,
        allow_downgrade: bool,
        allow_same_version: bool,
    ) -> Result<InstallOutcome, PluginManagerError> {
        use super::registry::types::RULES_ARTIFACT_KEY;
        let name = source.name.clone();
        validate_name(&name)?;

        if let Some(req) = &meta.requires
            && let Some(range) = &req.easybot
            && !check_easybot_range(range, env!("CARGO_PKG_VERSION"))
        {
            return Err(PluginManagerError::EasyBotVersionRequirement {
                name: name.clone(),
                range: range.clone(),
                current: env!("CARGO_PKG_VERSION").to_string(),
            });
        }

        let artifact = meta
            .artifacts
            .get(RULES_ARTIFACT_KEY)
            .or_else(|| {
                (meta.artifacts.len() == 1)
                    .then(|| meta.artifacts.values().next())
                    .flatten()
            })
            .ok_or_else(|| {
                PluginManagerError::Other(format!(
                    "rules pack '{name}' metadata has no '{RULES_ARTIFACT_KEY}' artifact"
                ))
            })?;

        let installed = self.read_installed_manifest(&name).await?;
        if let Some(inst) = &installed {
            if inst.version == meta.version && !allow_same_version {
                return Err(PluginManagerError::AlreadyInstalled(name.clone()));
            }
            if !allow_downgrade && is_newer_than(&inst.version, &meta.version) {
                return Err(PluginManagerError::DowngradeNotAllowed {
                    name: name.clone(),
                    installed: inst.version.clone(),
                    available: meta.version.clone(),
                });
            }
        }

        validate_artifact_url(&artifact.url)?;
        let zip_name = artifact
            .library
            .clone()
            .unwrap_or_else(|| format!("{name}-rules.zip"));
        validate_library_name(&zip_name)?;

        let staging = self.marketplace_tmp().await?;
        let zip_path = staging.join(&zip_name);
        let result = async {
            registry
                .download(artifact, &zip_path)
                .await
                .map_err(PluginManagerError::Registry)?;
            let bytes = std::fs::read(&zip_path)?;
            let req = InstallRequest {
                qualified: name.clone(),
                channel: meta.channel,
                trust,
                allow_downgrade,
                file: None,
            };
            self.install_rules_zip(&bytes, &req, Some((&name, &meta.version)))
                .await
        }
        .await;
        let _ = std::fs::remove_dir_all(&staging);
        let outcome = result?;

        let mut targets: Vec<String> = meta.artifacts.keys().cloned().collect();
        targets.sort();
        let update_cache = super::update_cache::UpdateCache {
            schema_version: 1,
            latest_version: meta.version.clone(),
            channel: meta.channel,
            targets,
            changelog: meta.changelog.clone(),
            checked_at: chrono::Utc::now().timestamp_millis(),
        };
        let _ = update_cache.save(&self.plugins_dir.join(&name));
        self.signature_cache.write().await.clear();
        Ok(outcome)
    }

    /// 从规则包 ZIP 解包到临时目录并复用 install_rules_pack。
    /// `expected` 为市场安装时元数据声明的 (name, version)，必须与包内 plugin.yaml 一致。
    async fn install_rules_zip(
        &self,
        bytes: &[u8],
        req: &InstallRequest,
        expected: Option<(&str, &str)>,
    ) -> Result<InstallOutcome, PluginManagerError> {
        let entries = super::bundle::zip_read(bytes)
            .map_err(|e| PluginManagerError::Bundle(e.to_string()))?;
        let manifest_bytes = entries.get("plugin.yaml").ok_or_else(|| {
            PluginManagerError::Other("rules pack zip missing plugin.yaml".into())
        })?;
        let manifest = parse_manifest_yaml(&String::from_utf8_lossy(manifest_bytes))?;
        validate_name(&manifest.name)?;
        if !manifest.is_rules() {
            return Err(PluginManagerError::Other(format!(
                "zip is not a rules pack (kind != rules): {}",
                manifest.name
            )));
        }
        if let Some((name, version)) = expected
            && (manifest.name != name || manifest.version != version)
        {
            return Err(PluginManagerError::Other(format!(
                "rules pack metadata mismatch: archive is {}/{} but registry says {name}/{version}",
                manifest.name, manifest.version
            )));
        }
        let tmp = self
            .plugins_dir
            .join(format!(".rules-zip-{}", uuid::Uuid::new_v4()));
        if tmp.exists() {
            let _ = std::fs::remove_dir_all(&tmp);
        }
        std::fs::create_dir_all(&tmp)?;
        let result = async {
            for (rel, data) in &entries {
                let dest = tmp.join(rel);
                if let Some(parent) = dest.parent() {
                    std::fs::create_dir_all(parent)?;
                }
                std::fs::write(&dest, data)?;
            }
            self.install_rules_pack(&tmp, &manifest, req).await
        }
        .await;
        let _ = std::fs::remove_dir_all(&tmp);
        result
    }

    /// 离线安装规则包（`kind: rules`，E8/A4）
    ///
    /// 规则包是**声明式数据**（无可执行代码）：不跑 ABI/二进制校验，不动适配器；
    /// 但**必须**通过 Rules 校验器：`rules/*.yaml` 非空且全部通过 `parse_and_validate`。
    async fn install_rules_pack(
        &self,
        dir: &Path,
        manifest: &PluginManifest,
        req: &InstallRequest,
    ) -> Result<InstallOutcome, PluginManagerError> {
        let rules_dir = dir.join("rules");
        let entries: Vec<PathBuf> = std::fs::read_dir(&rules_dir)
            .map_err(|_| {
                PluginManagerError::Other(format!(
                    "rules pack '{}' missing rules/ directory",
                    manifest.name
                ))
            })?
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.extension().and_then(|e| e.to_str()) == Some("yaml"))
            .collect();
        if entries.is_empty() {
            return Err(PluginManagerError::Other(format!(
                "rules pack '{}' has no rules/*.yaml",
                manifest.name
            )));
        }
        for f in &entries {
            let text = std::fs::read_to_string(f)?;
            crate::rules::validate::parse_and_validate(&text).map_err(|e| {
                PluginManagerError::Other(format!(
                    "rules pack '{}' file {}: {e}",
                    manifest.name,
                    f.display()
                ))
            })?;
        }

        // 签名与发布者信任（规则包签名覆盖 plugin.yaml + rules/**/*.yaml 的规范化摘要）
        //
        // - 有 plugin.sig.json：验签（摘要 + ed25519）→ 撤销 → 信任确认（与适配器插件同语义）
        // - 无签名：生产模式必须显式允许未信任（plugins.allowUntrusted=true）才放行；
        //   开发/非生产模式允许（规则包是声明式数据，安装时已过 DSL 校验器）
        let cfg = self.config.read().await.clone();
        let sig_path = dir.join("plugin.sig.json");
        let mut publisher = manifest.author.clone().unwrap_or_default();
        if sig_path.exists() {
            let sig = crate::plugin::signing::rulepack::RulePackSignature::from_file(&sig_path)?;
            if sig.name != manifest.name || sig.version != manifest.version {
                return Err(PluginManagerError::Other(format!(
                    "rules pack signature metadata mismatch: signed {}/{} but manifest is {}/{}",
                    sig.name, sig.version, manifest.name, manifest.version
                )));
            }
            sig.verify_pack(dir)?;
            if self.is_key_revoked(&sig.publisher, &sig.public_key) {
                return Err(PluginManagerError::RevokedKey(sig.publisher.clone()));
            }
            let trusted = self
                .is_publisher_trusted(&sig.publisher, &sig.public_key)
                .await;
            if !trusted && !req.trust {
                return Ok(InstallOutcome {
                    name: manifest.name.clone(),
                    publisher: sig.publisher.clone(),
                    version: manifest.version.clone(),
                    needs_trust: true,
                    upgraded: false,
                    platform: None,
                    load_error: None,
                });
            }
            publisher = sig.publisher.clone();
        } else if self.production && !cfg.allow_untrusted {
            return Err(PluginManagerError::SignatureRequired(manifest.name.clone()));
        }
        self.ensure_revocations_fresh(&cfg)?;

        // 已安装 → 降级/同版本保护
        let installed = self.read_installed_manifest(&manifest.name).await?;
        if let Some(inst) = &installed
            && !req.allow_downgrade
            && is_newer_than(&inst.version, &manifest.version)
        {
            return Err(PluginManagerError::DowngradeNotAllowed {
                name: manifest.name.clone(),
                installed: inst.version.clone(),
                available: manifest.version.clone(),
            });
        }

        // 复制到 staging 后原子落位（与适配器插件的落位语义一致）
        let staging = self
            .plugins_dir
            .join(format!(".rules-staging-{}", uuid::Uuid::new_v4()));
        copy_dir_recursive(dir, &staging)?;
        let dest = self.plugins_dir.join(&manifest.name);
        if dest.exists() {
            std::fs::remove_dir_all(&dest)?;
        }
        if let Err(e) = std::fs::rename(&staging, &dest) {
            let _ = std::fs::remove_dir_all(&staging);
            return Err(PluginManagerError::Io(e));
        }

        Ok(InstallOutcome {
            name: manifest.name.clone(),
            publisher,
            version: manifest.version.clone(),
            needs_trust: false,
            upgraded: installed.is_some(),
            platform: None,
            load_error: None,
        })
    }

    /// 离线安装 Bundle（`.zip`，E4）：校验完整性 + 发布者信任 → 只取当前平台产物 → 复用目录安装流水线
    async fn install_from_bundle(
        &self,
        path: &Path,
        req: &InstallRequest,
    ) -> Result<InstallOutcome, PluginManagerError> {
        let bytes = std::fs::read(path)?;
        let verified = super::bundle::verify_bundle_integrity(&bytes)
            .map_err(|e| PluginManagerError::Bundle(e.to_string()))?;
        let manifest = &verified.manifest;

        if self.is_key_revoked(&manifest.publisher, &manifest.public_key) {
            return Err(PluginManagerError::RevokedKey(manifest.publisher.clone()));
        }
        // 发布者信任（离线**不绕过**）：未信任且未确认 → needs_trust；确认后仅本次生效
        let cfg = self.config.read().await.clone();
        let composite =
            CompositePublisherTrust::new(self.trust_store.clone(), cfg.trusted_publishers.clone());
        let trusted = composite.is_trusted(&manifest.publisher, &manifest.public_key);
        if !trusted && !req.trust {
            return Ok(InstallOutcome {
                name: manifest.name.clone(),
                publisher: manifest.publisher.clone(),
                version: manifest.version.clone(),
                needs_trust: true,
                upgraded: false,
                platform: None,
                load_error: None,
            });
        }
        if !trusted && !cfg.allow_untrusted {
            return Err(PluginManagerError::UntrustedPublisher(
                manifest.publisher.clone(),
            ));
        }
        self.ensure_revocations_fresh(&cfg)?;

        // 只解压当前平台产物
        let triple = current_target_triple()?;
        let artifact = manifest
            .select_artifact(triple)
            .map_err(|e| PluginManagerError::Bundle(e.to_string()))?;
        let artifact_bytes = verified
            .artifact_bytes(triple)
            .map_err(|e| PluginManagerError::Bundle(e.to_string()))?;

        // 解到临时目录，复用目录安装流水线（ABI/requires/签名/原子落位）
        let tmp = std::env::temp_dir().join(format!(
            "easybot-bundle-{}-{}",
            manifest.name,
            uuid::Uuid::new_v4()
        ));
        std::fs::create_dir_all(&tmp)?;
        let result = async {
            // plugin.yaml（优先取包内原文，否则由清单合成）
            // **command 以本平台产物名为准**（与市场安装的 `default_command_name` 语义一致：
            // Windows 是 `{name}.exe`；bundle 里手写 plugin.yaml 的 command 可能不含 .exe）
            let yaml = match verified.entries.get("plugin.yaml") {
                Some(raw) => {
                    let text = String::from_utf8_lossy(raw);
                    match parse_manifest_yaml(&text) {
                        Ok(mut m) => {
                            m.command = Some(artifact.command.clone());
                            serde_yaml::to_string(&m)
                                .map(String::into_bytes)
                                .unwrap_or_else(|_| raw.clone())
                        }
                        Err(_) => raw.clone(),
                    }
                }
                None => format!(
                    "name: {}\nversion: {}\nsdk_version: 1\ncommand: {}\n",
                    manifest.name, manifest.version, artifact.command
                )
                .into_bytes(),
            };
            std::fs::write(tmp.join("plugin.yaml"), yaml)?;
            std::fs::write(tmp.join(&artifact.command), artifact_bytes)?;
            if let Some(c) = verified.entries.get("conformance.json") {
                std::fs::write(tmp.join("conformance.json"), c)?;
            }
            // plugin.sig.json（与包内产物签名一致）
            let sig = PluginSignature {
                schema_version: SIGNATURE_SCHEMA_VERSION,
                name: manifest.name.clone(),
                version: manifest.version.clone(),
                publisher: manifest.publisher.clone(),
                artifact: artifact.command.clone(),
                signature: artifact.signature.clone().unwrap_or_default(),
                public_key: manifest.public_key.clone(),
            };
            sig.write_to(&tmp.join("plugin.sig.json"))?;
            let _ = make_executable(&tmp.join(&artifact.command));
            self.install_from_file(&tmp, req).await
        }
        .await;
        let _ = std::fs::remove_dir_all(&tmp);
        result
    }

    /// 离线安装：本地目录（`plugin.yaml` + 库 + 可选签名）走同一验签/ABI 流水线，仅跳过下载
    async fn install_from_file(
        &self,
        dir: &Path,
        req: &InstallRequest,
    ) -> Result<InstallOutcome, PluginManagerError> {
        let manifest_path = dir.join("plugin.yaml");
        if !manifest_path.exists() {
            return Err(PluginManagerError::NotFound(format!(
                "manifest not found: {}",
                manifest_path.display()
            )));
        }
        let content = std::fs::read_to_string(&manifest_path)?;
        let manifest = parse_manifest_yaml(&content)?;
        validate_name(&manifest.name)?;
        // 规则包（kind: rules，E8/A4）：声明式数据，不走 ABI/二进制/适配器加载路径
        if manifest.is_rules() {
            return self.install_rules_pack(dir, &manifest, req).await;
        }
        // 入口名只允许裸文件名（与市场安装一致；比 `command_path` 的绝对路径/`..` 检查更早、更严）
        if let Some(entry) = manifest.command.as_ref().or(manifest.library.as_ref()) {
            validate_library_name(entry)?;
        }
        check_abi(&manifest.name, manifest.sdk_version)?;

        // requires.easybot 兼容范围校验（离线 `--file` 读 plugin.yaml 的 requires）
        if let Some(req) = &manifest.requires
            && let Some(range) = &req.easybot
            && !check_easybot_range(range, env!("CARGO_PKG_VERSION"))
        {
            return Err(PluginManagerError::EasyBotVersionRequirement {
                name: manifest.name.clone(),
                range: range.clone(),
                current: env!("CARGO_PKG_VERSION").to_string(),
            });
        }

        // 源目录内的入口文件（`command` / 旧式 `library` / 缺省 `{name}[.exe]`）
        let lib_path = manifest
            .command_path(dir)
            .map_err(PluginManagerError::Other)?;
        if !lib_path.exists() {
            return Err(PluginManagerError::Loader(PluginError::EntryNotFound(
                lib_path,
            )));
        }

        // 验签 + 信任（有 plugin.sig.json 时）
        let mut signature: Option<PluginSignature> = None;
        let sig_path = dir.join("plugin.sig.json");
        if sig_path.exists() {
            let sig = PluginSignature::from_file(&sig_path)?;
            sig.verify_library(&lib_path)?;

            if self.is_key_revoked(&sig.publisher, &sig.public_key) {
                return Err(PluginManagerError::RevokedKey(sig.publisher.clone()));
            }
            let trusted = self
                .is_publisher_trusted(&sig.publisher, &sig.public_key)
                .await;
            if !trusted && !req.trust {
                return Ok(InstallOutcome {
                    name: manifest.name.clone(),
                    publisher: sig.publisher.clone(),
                    version: manifest.version.clone(),
                    needs_trust: true,
                    upgraded: false,
                    platform: None,
                    load_error: None,
                });
            }
            // 一次性确认：不写入 `.trust`（显式 `plugin trust <publisher>` 才写）
            signature = Some(sig);
        } else if !self.config.read().await.allow_untrusted {
            return Err(PluginManagerError::SignatureRequired(manifest.name));
        }

        // 撤销列表过期策略（#279）
        {
            let cfg = self.config.read().await.clone();
            self.ensure_revocations_fresh(&cfg)?;
        }

        // 已安装 → 降级/同版本保护
        let installed = self.read_installed_manifest(&manifest.name).await?;
        if let Some(inst) = &installed
            && !req.allow_downgrade
            && is_newer_than(&inst.version, &manifest.version)
        {
            return Err(PluginManagerError::DowngradeNotAllowed {
                name: manifest.name.clone(),
                installed: inst.version.clone(),
                available: manifest.version.clone(),
            });
        }

        // 复制到 staging 后原子落位
        //
        // 缺省入口名按**宿主 triple** 推导：进程外插件是 `{name}`（Windows `{name}.exe`），
        // 与 `PluginManifest::command_path()` 的缺省推导一致，否则加载期
        // （入口定位 + 入口字节验签）找不到文件。
        // 落位文件名：优先 manifest.library（旧式）/ manifest.command（进程外插件，
        // 可能带平台后缀，如 bundle 安装的 `{name}-{triple}[.exe]`），否则按宿主 triple 缺省推导。
        // 之前漏掉 manifest.command → bundle/自定义 command 的插件落位成缺省名，
        // 与 plugin.yaml command / plugin.sig.json artifact 不一致（验签显示 invalid）。
        let library_file = manifest
            .library
            .clone()
            .or_else(|| manifest.command.clone())
            .unwrap_or_else(|| {
                let triple = current_target_triple()
                    .map(|s| s.to_string())
                    .unwrap_or_else(|_| "unknown".to_string());
                default_command_name(&manifest.name, &triple)
            });
        validate_library_name(&library_file)?;
        let staging = self.marketplace_tmp().await?;
        let staging_lib = staging.join(&library_file);
        if let Err(e) = std::fs::copy(&lib_path, &staging_lib) {
            let _ = std::fs::remove_dir_all(&staging);
            return Err(PluginManagerError::Io(e));
        }
        // 进程外插件：入口可执行文件需补执行位
        let _ = make_executable(&staging_lib);

        let result = place_installed(
            &self.plugins_dir,
            &manifest.name,
            &staging,
            &manifest,
            signature.as_ref(),
            installed.is_some(),
        );
        if result.is_err() {
            let _ = std::fs::remove_dir_all(&staging);
        }
        result?;

        // 与市场安装一致：落位后立即加载（离线 `--file` 安装也无需重启）
        let (platform, load_error) = self.activate_after_install(&manifest.name).await;
        Ok(InstallOutcome {
            name: manifest.name.clone(),
            publisher: manifest.author.clone().unwrap_or_default(),
            version: manifest.version.clone(),
            needs_trust: false,
            upgraded: installed.is_some(),
            platform,
            load_error,
        })
    }

    /// 市场安装核心流水线（下载 + 验签 + 信任确认 + 原子落位）
    #[allow(clippy::too_many_arguments)]
    async fn install_meta(
        &self,
        registry: Arc<dyn PluginRegistry>,
        source: &PluginSource,
        meta: &PluginVersionMeta,
        trust: bool,
        allow_downgrade: bool,
        allow_same_version: bool,
    ) -> Result<InstallOutcome, PluginManagerError> {
        let name = source.name.clone();

        // 规则包（kind: rules 或无平台产物、使用保留键 artifacts.rules 的 ZIP 制品）：
        // 不走 ABI / 平台 triple 选择，解包后复用离线规则包安装流水线（DSL 校验 + RulePackSignature + 信任）。
        let is_rules = meta
            .kind
            .as_deref()
            .is_some_and(|k| k.eq_ignore_ascii_case("rules"))
            || meta
                .artifacts
                .contains_key(super::registry::types::RULES_ARTIFACT_KEY);
        if is_rules {
            return self
                .install_rules_pack_meta(
                    registry,
                    source,
                    meta,
                    trust,
                    allow_downgrade,
                    allow_same_version,
                )
                .await;
        }

        // 预检：ABI / requires.easybot / 平台产物
        check_abi(&name, meta.sdk_version)?;
        if let Some(req) = &meta.requires
            && let Some(range) = &req.easybot
            && !check_easybot_range(range, env!("CARGO_PKG_VERSION"))
        {
            return Err(PluginManagerError::EasyBotVersionRequirement {
                name: name.clone(),
                range: range.clone(),
                current: env!("CARGO_PKG_VERSION").to_string(),
            });
        }
        let triple = current_target_triple()?;
        let artifact =
            meta.artifacts
                .get(triple)
                .ok_or_else(|| PluginManagerError::UnsupportedPlatform {
                    name: name.clone(),
                    triple: triple.to_string(),
                })?;

        // 已安装 → 同版本/降级保护
        let installed = self.read_installed_manifest(&name).await?;
        if let Some(inst) = &installed {
            if inst.version == meta.version && !allow_same_version {
                return Err(PluginManagerError::AlreadyInstalled(name.clone()));
            }
            if !allow_downgrade && is_newer_than(&inst.version, &meta.version) {
                return Err(PluginManagerError::DowngradeNotAllowed {
                    name: name.clone(),
                    installed: inst.version.clone(),
                    available: meta.version.clone(),
                });
            }
        }

        // 下载 + 验签 + 信任确认（临时目录与 plugins_dir 同文件系统，rename 原子）
        //
        // 元数据（URL/入口文件名）来自不可信市场端 → 下载前先做防御性校验：
        // - `artifact.url` 只允许 https + GitHub 主机（防 SSRF 与跨源下载）
        // - `library` 只允许裸文件名（防路径穿越；下载前就拒绝，避免把文件写进
        //    staging 之外的路径）
        validate_artifact_url(&artifact.url)?;
        let library_file = artifact
            .library
            .clone()
            .unwrap_or_else(|| default_command_name(&name, triple));
        validate_library_name(&library_file)?;
        let staging = self.marketplace_tmp().await?;
        let lib_path = staging.join(&library_file);

        let mut signature: Option<PluginSignature> = None;
        if let (Some(sig_b64), Some(pk_b64)) = (
            artifact.signature.as_deref(),
            artifact.public_key.as_deref(),
        ) {
            if let Err(e) = registry.download(artifact, &lib_path).await {
                let _ = std::fs::remove_dir_all(&staging);
                return Err(PluginManagerError::Registry(e));
            }
            let data = match std::fs::read(&lib_path) {
                Ok(d) => d,
                Err(e) => {
                    let _ = std::fs::remove_dir_all(&staging);
                    return Err(PluginManagerError::Io(e));
                }
            };
            verify_artifact(&data, sig_b64, pk_b64).map_err(PluginManagerError::Signing)?;

            // 信任确认（验签通过后判定；`trust=true` 仅一次性放行，**不写入** `.trust`）
            // 已撤销的密钥直接拒绝（不再走 needs_trust 确认）
            if self.is_key_revoked(&source.publisher, pk_b64) {
                let _ = std::fs::remove_dir_all(&staging);
                return Err(PluginManagerError::RevokedKey(source.publisher.clone()));
            }
            let trusted = self.is_publisher_trusted(&source.publisher, pk_b64).await;
            if !trusted && !trust {
                let _ = std::fs::remove_dir_all(&staging);
                return Ok(InstallOutcome {
                    name,
                    publisher: source.publisher.clone(),
                    version: meta.version.clone(),
                    needs_trust: true,
                    upgraded: installed.is_some(),
                    platform: None,
                    load_error: None,
                });
            }
            signature = Some(build_signature(
                source,
                meta,
                &library_file,
                sig_b64,
                pk_b64,
            ));
        } else {
            // 无签名/公钥：无法验签 → 按 allow_untrusted 决定
            if let Err(e) = registry.download(artifact, &lib_path).await {
                let _ = std::fs::remove_dir_all(&staging);
                return Err(PluginManagerError::Registry(e));
            }
            if !self.config.read().await.allow_untrusted {
                let _ = std::fs::remove_dir_all(&staging);
                return Err(PluginManagerError::SignatureRequired(name));
            }
            tracing::warn!(
                publisher = %source.publisher,
                name = %name,
                "installing unsigned plugin (plugins.allowUntrusted)"
            );
        }

        // 撤销列表过期策略（#279）
        {
            let cfg = self.config.read().await.clone();
            self.ensure_revocations_fresh(&cfg)?;
        }

        // 进程外插件：落位前补执行位（Unix）
        let _ = make_executable(&lib_path);
        let manifest = synthesize_manifest(source, meta, artifact);
        let result = place_installed(
            &self.plugins_dir,
            &source.name,
            &staging,
            &manifest,
            signature.as_ref(),
            installed.is_some(),
        );
        if result.is_err() {
            let _ = std::fs::remove_dir_all(&staging);
        }
        result?;

        self.signature_cache.write().await.clear();

        // 更新信息缓存（E6）：记录该版本实际发布的平台与变更日志，列表可离线展示
        let mut targets: Vec<String> = meta.artifacts.keys().cloned().collect();
        targets.sort();
        let update_cache = super::update_cache::UpdateCache {
            schema_version: 1,
            latest_version: meta.version.clone(),
            channel: meta.channel,
            targets,
            changelog: meta.changelog.clone(),
            checked_at: chrono::Utc::now().timestamp_millis(),
        };
        let _ = update_cache.save(&self.plugins_dir.join(&name));

        // 安装只是把文件落位；不加载的话用户在「插件」页看到的是「已启用但未加载」，
        // 必须重启网关才生效 —— 与 `plugin enable` 的「立即生效」语义不一致。
        let (platform, load_error) = self.activate_after_install(&name).await;

        Ok(InstallOutcome {
            name,
            publisher: source.publisher.clone(),
            version: meta.version.clone(),
            needs_trust: false,
            upgraded: installed.is_some(),
            platform,
            load_error,
        })
    }

    /// 安装/更新后的即时加载：清单 `enabled: true` 时执行与 `plugin enable` 相同的
    /// 「加载 → 验签 → 注册工厂 → 启动该平台下已配置的 bot」流程。
    ///
    /// 返回 `(平台名, 失败原因)`；两者互斥。加载失败**不回滚安装**（文件已通过
    /// 校验并落位，用户可在页面上看到原因后重试/禁用）。
    async fn activate_after_install(&self, name: &str) -> (Option<String>, Option<String>) {
        let dir = self.plugins_dir.join(name);
        let manifest_path = dir.join("plugin.yaml");
        let manifest = match std::fs::read_to_string(&manifest_path)
            .ok()
            .and_then(|content| parse_manifest_yaml(&content).ok())
        {
            Some(manifest) => manifest,
            None => {
                return (
                    None,
                    Some("安装完成但读不到 plugin.yaml，无法立即加载".to_string()),
                );
            }
        };
        // 规则包（kind: rules）：不注册平台/不加载适配器（由 RulesEngine 读取）
        if manifest.is_rules() {
            return (None, None);
        }
        if !manifest.enabled.unwrap_or(true) {
            return (None, None);
        }

        match self.enable_now(name, &dir).await {
            Ok(()) => {
                self.record_runtime_evidence(name).await;
                let platform = self.platforms.read().await.get(name).cloned();
                (platform, None)
            }
            Err(error) => {
                tracing::warn!(plugin = name, %error, "plugin installed but failed to load");
                (None, Some(error.to_string()))
            }
        }
    }

    /// 发布者是否受信任：配置 `trusted_publishers`（公钥精确匹配） ∪ 用户 `.trust`
    async fn is_publisher_trusted(&self, publisher: &str, public_key_b64: &str) -> bool {
        // 撤销优先（E3）：本地撤销列表或 .trust revoked 状态命中 → 永不受信任
        if self.is_key_revoked(publisher, public_key_b64) {
            return false;
        }
        let cfg = self.config.read().await;
        if cfg
            .trusted_publishers
            .get(publisher)
            .is_some_and(|pk| pk == public_key_b64)
        {
            return true;
        }
        drop(cfg);
        self.trust_store
            .read()
            .map(|t| t.is_trusted(publisher, public_key_b64))
            .unwrap_or(false)
    }

    /// 停止并注销插件适配器（卸载/禁用时）
    async fn stop_adapter(&self, name: &str, platform: &str) -> Result<(), PluginManagerError> {
        self.adapter_manager
            .stop(platform)
            .await
            .map_err(|e| PluginManagerError::StopFailed {
                platform: platform.to_string(),
                detail: e.to_string(),
            })?;
        self.adapter_manager.registry().unregister(platform).await;
        self.loader.unload(platform).await;
        self.platforms.write().await.remove(name);
        Ok(())
    }

    /// 创建/清空安装暂存目录（plugins 目录内隐藏目录，rename 与目标同文件系统）
    async fn marketplace_tmp(&self) -> Result<PathBuf, PluginManagerError> {
        std::fs::create_dir_all(&self.plugins_dir)?;
        let dir = self.plugins_dir.join(".marketplace");
        if dir.exists() {
            std::fs::remove_dir_all(&dir)?;
        }
        std::fs::create_dir_all(&dir)?;
        Ok(dir)
    }
}

/// 由配置构建注册源列表
fn build_registries(config: &PluginConfig) -> Vec<Arc<dyn PluginRegistry>> {
    let mut out: Vec<Arc<dyn PluginRegistry>> = Vec::new();
    for rc in &config.registries {
        match rc.kind.as_str() {
            "github" => {
                out.push(Arc::new(GitHubRegistry::with_catalog(&rc.owner, &rc.repo)));
            }
            other => {
                tracing::warn!(kind = other, "unsupported plugin registry kind, skipping");
            }
        }
    }
    out
}

fn channel_label(channel: PluginChannel) -> &'static str {
    match channel {
        PluginChannel::Stable => "stable",
        PluginChannel::Beta => "beta",
    }
}

/// 读取插件目录的签名状态（读入口文件验签，不启动插件进程）
fn inspect_signature(
    path: &Path,
    manifest: &PluginManifest,
) -> (bool, Option<bool>, Option<String>) {
    let sig_path = path.join("plugin.sig.json");
    if !sig_path.exists() {
        return (false, None, None);
    }
    if manifest.is_rules() {
        let sig = match super::signing::rulepack::RulePackSignature::from_file(&sig_path) {
            Ok(s) => s,
            Err(_) => return (true, Some(false), None),
        };
        let valid = sig.name == manifest.name
            && sig.version == manifest.version
            && sig.verify_pack(path).is_ok();
        return (true, Some(valid), Some(sig.publisher));
    }
    let sig = match PluginSignature::from_file(&sig_path) {
        Ok(s) => s,
        Err(_) => return (true, Some(false), None),
    };
    let entry_path = manifest.command_path(path).ok();
    let valid = entry_path.map(|lp| sig.verify_library(&lp).is_ok());
    (true, valid, Some(sig.publisher))
}

/// 生产模式签名扫描：返回所有"未验签"插件 `(name, reason)`
///
/// 判定为已验证（不加入结果）当且仅当：
/// 1. 有 `plugin.yaml` + `plugin.sig.json`
/// 2. 入口文件存在且验签通过
/// 3. 签名发布者的公钥受信任（配置 `trusted_publishers` 精确匹配 ∪ 用户 `.trust`）
///
/// 跳过点目录与非插件目录（松散文件如误放的 `.so` 不算插件）。缺清单/缺库/缺签名/
/// 验签失败/发布者未信任均计为未验证。供 `bin/main.rs` 生产门禁调用——dev 恒
/// lenient，不调用此函数。同步于 [`PluginManager::install`] 的验签+信任语义。
pub fn scan_unverified(
    plugins_dir: &Path,
    config: &PluginConfig,
    trust_store: &TrustStore,
) -> Vec<(String, String)> {
    let mut unverified: Vec<(String, String)> = Vec::new();
    let Ok(entries) = std::fs::read_dir(plugins_dir) else {
        return unverified; // 目录不存在 → 无插件
    };
    for entry in entries.flatten() {
        let dir = entry.path();
        if !dir.is_dir() {
            continue;
        }
        let Some(name) = dir.file_name().and_then(|n| n.to_str()).map(str::to_string) else {
            continue;
        };
        if name.starts_with('.') {
            continue; // .marketplace / .trust 等
        }

        let manifest = match std::fs::read_to_string(dir.join("plugin.yaml"))
            .map_err(|_| "missing plugin.yaml".to_string())
            .and_then(|content| {
                parse_manifest_yaml(&content).map_err(|e| format!("invalid plugin.yaml: {e}"))
            }) {
            Ok(m) => m,
            Err(reason) => {
                unverified.push((name, reason));
                continue;
            }
        };
        // 禁用插件不加载 → 无需验签（否则生产启动会因故意禁用的未签名插件误拒）
        if !manifest.is_enabled() {
            continue;
        }
        // 规则包（kind: rules）：签名覆盖内容摘要（plugin.yaml + rules/**/*.yaml），
        // 不走入口可执行文件路径。
        if manifest.is_rules() {
            let sig = match super::signing::rulepack::RulePackSignature::from_file(
                &dir.join("plugin.sig.json"),
            )
            .map_err(|_| "missing or invalid plugin.sig.json".to_string())
            {
                Ok(s) => s,
                Err(reason) => {
                    unverified.push((name, reason));
                    continue;
                }
            };
            if sig.name != manifest.name || sig.version != manifest.version {
                unverified.push((name, "rules pack signature metadata mismatch".to_string()));
                continue;
            }
            if let Err(e) = sig.verify_pack(&dir) {
                unverified.push((name, format!("signature verification failed: {e}")));
                continue;
            }
            let trusted = config
                .trusted_publishers
                .get(&sig.publisher)
                .is_some_and(|pk| pk == &sig.public_key)
                || trust_store.is_trusted(&sig.publisher, &sig.public_key);
            if !trusted {
                unverified.push((
                    name,
                    format!("publisher '{}' is not trusted", sig.publisher),
                ));
            }
            continue;
        }
        let entry_path = match manifest.command_path(&dir) {
            Ok(lp) => lp,
            Err(e) => {
                unverified.push((name, format!("invalid entry path: {e}")));
                continue;
            }
        };
        if !entry_path.exists() {
            unverified.push((name, format!("missing entry {}", entry_path.display())));
            continue;
        }

        let sig = match PluginSignature::from_file(&dir.join("plugin.sig.json"))
            .map_err(|_| "missing or invalid plugin.sig.json".to_string())
        {
            Ok(s) => s,
            Err(reason) => {
                unverified.push((name, reason));
                continue;
            }
        };
        if let Err(e) = sig.verify_library(&entry_path) {
            unverified.push((name, format!("signature verification failed: {e}")));
            continue;
        }

        // 发布者公钥受信任（配置 `trusted_publishers` 精确匹配 ∪ 用户 `.trust`）
        let trusted = config
            .trusted_publishers
            .get(&sig.publisher)
            .is_some_and(|pk| pk == &sig.public_key)
            || trust_store.is_trusted(&sig.publisher, &sig.public_key);
        if !trusted {
            unverified.push((
                name,
                format!("publisher '{}' is not trusted", sig.publisher),
            ));
        }
    }
    unverified
}

#[cfg(test)]
mod tests;

/// 递归复制目录（规则包落位用；E8/A4）
fn copy_dir_recursive(src: &Path, dst: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dst)?;
    for entry in std::fs::read_dir(src)? {
        let entry = entry?;
        let path = entry.path();
        let target = dst.join(entry.file_name());
        if path.is_dir() {
            copy_dir_recursive(&path, &target)?;
        } else {
            std::fs::copy(&path, &target)?;
        }
    }
    Ok(())
}
