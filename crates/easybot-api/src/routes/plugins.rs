//! 插件管理路由（plugin-system 特性）
//!
//! 已装插件列表（含加载失败原因）、市场目录搜索、安装（含发布者信任确认）、
//! 卸载、启停。权限：读操作 `PluginsRead`，管理操作 `PluginsManage`。
//!
//! 信任语义对齐 CLI/`PluginManager`：首次安装未受信任发布者的插件时返回
//! `needs_trust_confirmation`（非错误），UI 弹确认后带 `trust: true` 重试；
//! `trust: true` **不自动**写入 `.trust`（显式信任走 CLI/API 未来接口）。

use crate::AppState;
use crate::response::ApiError;
use axum::Json;
use axum::extract::{Extension, Path, Query, State};
use easybot_core::auth::AuthInfo;
use easybot_core::plugin::manager::{InstallRequest, PluginManager};
use easybot_core::plugin::registry::types::PluginChannel;
use easybot_core::types::error::GatewayError;
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use utoipa::ToSchema;

/// 能力三轴证据（API 视图，E1）
#[derive(Serialize, ToSchema)]
pub struct CapabilityEvidenceItem {
    /// 能力规范名（如 `message_edit`）
    #[schema(example = "message_edit")]
    pub name: String,
    /// 插件声明（握手）
    pub declared: bool,
    /// Conformance 结论：`passed` / `failed` / `untested`
    #[schema(example = "passed")]
    pub conformance: String,
    /// Conformance 证据来源：`official` / `author` / `none`
    #[schema(example = "official")]
    pub conformance_source: String,
    /// Runtime 结论：`verified` / `failed` / `unknown`
    #[schema(example = "verified")]
    pub runtime: String,
    /// Runtime 证据时间（epoch 毫秒；无证据为 None）
    pub runtime_verified_at: Option<i64>,
}

/// 协议/能力协商结果（API 视图，E2）
#[derive(Serialize, ToSchema)]
pub struct NegotiationItem {
    /// 宿主协议区间下界
    pub host_min: u32,
    /// 宿主协议区间上界
    pub host_max: u32,
    /// 插件协议区间下界
    pub plugin_min: u32,
    /// 插件协议区间上界
    pub plugin_max: u32,
    /// 最终协商版本
    pub negotiated_protocol: u32,
    /// 必需能力
    pub required_capabilities: Vec<String>,
    /// 缺失的必需能力（非空 → 未加载）
    pub missing_required: Vec<String>,
    /// 降级的可选能力
    pub degraded_optional: Vec<String>,
}

/// 已安装插件列表项（镜像 `InstalledPlugin`，含加载失败原因）
#[derive(Serialize, ToSchema)]
pub struct PluginItem {
    #[schema(example = "slack")]
    pub name: String,
    /// 插件类型：`adapter`（缺省）| `rules`（声明式规则包）
    #[schema(example = "adapter")]
    pub kind: String,
    pub display_name: Option<String>,
    pub description: Option<String>,
    #[schema(example = "1.0.0")]
    pub version: String,
    pub sdk_version: u32,
    pub enabled: bool,
    /// 是否存在 `plugin.sig.json`
    pub signed: bool,
    /// 签名是否通过校验（None = 未签名无法校验）
    pub signature_valid: Option<bool>,
    /// 发布者标识（签名文件优先，其次 manifest.author）
    pub publisher: Option<String>,
    /// 已加载时的平台名（未加载为 None）
    pub platform: Option<String>,
    /// 加载失败原因（未加载且非禁用时）
    pub load_error: Option<String>,
    /// 能力三轴证据（按能力维度；E1）
    pub capabilities: Vec<CapabilityEvidenceItem>,
    /// 协议/能力协商结果（来自握手缓存；E2）
    pub negotiation: Option<NegotiationItem>,
    /// 市场最新版本（来自 `.update.json` 缓存；E6）
    pub latest_version: Option<String>,
    /// 是否存在更新（E6）
    pub has_update: bool,
    /// 最新版本变更日志（E6）
    pub changelog: Option<String>,
    /// 实际发布/适用的 target 平台（E6）
    pub targets: Vec<String>,
}

fn conformance_str(c: easybot_core::plugin::capability::ConformanceStatus) -> &'static str {
    use easybot_core::plugin::capability::ConformanceStatus as S;
    match c {
        S::Passed => "passed",
        S::Failed => "failed",
        S::Untested => "untested",
    }
}

fn conformance_source_str(s: easybot_core::plugin::capability::ConformanceSource) -> &'static str {
    use easybot_core::plugin::capability::ConformanceSource as S;
    match s {
        S::Official => "official",
        S::Author => "author",
        S::None => "none",
    }
}

fn runtime_str(r: easybot_core::plugin::capability::RuntimeStatus) -> &'static str {
    use easybot_core::plugin::capability::RuntimeStatus as R;
    match r {
        R::Verified => "verified",
        R::Failed => "failed",
        R::Unknown => "unknown",
    }
}

impl From<easybot_core::plugin::capability::CapabilityEvidence> for CapabilityEvidenceItem {
    fn from(e: easybot_core::plugin::capability::CapabilityEvidence) -> Self {
        Self {
            name: e.name,
            declared: e.declared,
            conformance: conformance_str(e.conformance).to_string(),
            conformance_source: conformance_source_str(e.conformance_source).to_string(),
            runtime: runtime_str(e.runtime).to_string(),
            runtime_verified_at: e.runtime_verified_at,
        }
    }
}

impl From<easybot_core::plugin::capability::NegotiationOutcome> for NegotiationItem {
    fn from(n: easybot_core::plugin::capability::NegotiationOutcome) -> Self {
        Self {
            host_min: n.host_min,
            host_max: n.host_max,
            plugin_min: n.plugin_min,
            plugin_max: n.plugin_max,
            negotiated_protocol: n.negotiated_protocol,
            required_capabilities: n.required_capabilities,
            missing_required: n.missing_required,
            degraded_optional: n.degraded_optional,
        }
    }
}

impl From<easybot_core::plugin::manager::InstalledPlugin> for PluginItem {
    fn from(p: easybot_core::plugin::manager::InstalledPlugin) -> Self {
        Self {
            name: p.name,
            kind: p.kind,
            display_name: p.display_name,
            description: p.description,
            version: p.version,
            sdk_version: p.sdk_version,
            enabled: p.enabled,
            signed: p.signed,
            signature_valid: p.signature_valid,
            publisher: p.publisher,
            platform: p.platform,
            load_error: p.load_error,
            capabilities: p.capabilities.into_iter().map(Into::into).collect(),
            negotiation: p.negotiation.map(Into::into),
            latest_version: p.latest_version,
            has_update: p.has_update,
            changelog: p.changelog,
            targets: p.targets,
        }
    }
}

/// 市场目录列表项
#[derive(Serialize, ToSchema)]
pub struct CatalogItem {
    #[schema(example = "slack")]
    pub name: String,
    #[schema(example = "easybot")]
    pub publisher: String,
    pub display_name: Option<String>,
    pub description: Option<String>,
    pub tags: Vec<String>,
    /// 发布者是否通过官方验证（徽标；**只证身份，不证安全**）
    pub verified: bool,
    /// 源码仓库（owner/repo）
    pub repo: String,
    /// 版本列表（`?with_versions=true` 时填充；否则为空）
    #[serde(default)]
    pub versions: Vec<String>,
    /// 渠道（同上）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub channel: Option<String>,
    /// 最新版本实际发布的 target 平台（同上）
    #[serde(default)]
    pub targets: Vec<String>,
}

impl From<easybot_core::plugin::registry::types::PluginSource> for CatalogItem {
    fn from(s: easybot_core::plugin::registry::types::PluginSource) -> Self {
        Self {
            name: s.name,
            publisher: s.publisher,
            display_name: s.display_name,
            description: s.description,
            tags: s.tags,
            verified: s.verified,
            repo: format!("{}/{}", s.owner, s.repo),
            versions: Vec::new(),
            channel: None,
            targets: Vec::new(),
        }
    }
}

/// GET /api/v1/plugins 响应
#[derive(Serialize, ToSchema)]
pub struct PluginsListResponse {
    pub plugins: Vec<PluginItem>,
}

/// GET /api/v1/plugins/catalog 响应
#[derive(Serialize, ToSchema)]
pub struct CatalogResponse {
    pub plugins: Vec<CatalogItem>,
}

/// GET /api/v1/plugins/catalog 查询参数
#[derive(Deserialize, ToSchema)]
pub struct CatalogQuery {
    pub query: Option<String>,
    /// 是否拉取版本/渠道/targets 元数据（默认 false 以保证列表快速/离线可用）
    #[serde(default)]
    pub with_versions: Option<bool>,
}

/// POST /api/v1/plugins/install 请求体
#[derive(Deserialize, ToSchema)]
pub struct PluginInstallRequest {
    /// 插件限定名（`publisher/name` 或裸 `name`）
    pub name: String,
    /// 发布渠道：stable | beta（默认 stable）
    #[serde(default = "default_channel")]
    pub channel: String,
    /// 接受发布者信任确认（跳过 needs_trust；**不自动**写入 .trust）
    #[serde(default)]
    pub trust: bool,
}

fn default_channel() -> String {
    "stable".to_string()
}

/// POST /api/v1/plugins/install 响应
#[derive(Serialize, ToSchema)]
pub struct PluginInstallResponse {
    pub ok: bool,
    pub name: String,
    pub publisher: String,
    #[schema(example = "1.0.0")]
    pub version: String,
    /// 是否为升级（覆盖已安装版本）
    pub upgraded: bool,
    /// 需要用户确认发布者信任（非错误；UI 弹确认后带 `trust: true` 重试）
    pub needs_trust_confirmation: bool,
    /// 安装后立即加载成功的平台名（`null` = 未加载：插件被禁用或加载失败）
    pub platform: Option<String>,
    /// 安装后加载失败的原因（安装成功但没跑起来）
    pub load_error: Option<String>,
}

/// 获取已安装插件列表
#[utoipa::path(
    get,
    path = "/api/v1/plugins",
    tag = "Plugins",
    responses(
        (status = 200, description = "List of installed plugins (including load-failure reasons)", body = PluginsListResponse)
    )
)]
pub async fn list_plugins(
    State(state): State<AppState>,
) -> Result<Json<PluginsListResponse>, ApiError> {
    let manager = plugin_manager(&state)?;
    let plugins = manager
        .list_installed()
        .await
        .into_iter()
        .map(Into::into)
        .collect();
    Ok(Json(PluginsListResponse { plugins }))
}

/// 搜索市场目录（多源合并去重，5min 缓存由注册表实现）
#[utoipa::path(
    get,
    path = "/api/v1/plugins/catalog",
    tag = "Plugins",
    params(
        ("query" = Option<String>, Query, description = "Search keyword (name/description/tags)"),
        ("with_versions" = Option<bool>, Query, description = "Include versions/channel/targets metadata (slower: fetches releases)"),
    ),
    responses(
        (status = 200, description = "Marketplace catalog entries", body = CatalogResponse)
    )
)]
pub async fn catalog_plugins(
    State(state): State<AppState>,
    Query(query): Query<CatalogQuery>,
) -> Result<Json<CatalogResponse>, ApiError> {
    let manager = plugin_manager(&state)?;
    let plugins = if query.with_versions.unwrap_or(false) {
        manager
            .search_catalog_with_versions(query.query.as_deref(), PluginChannel::Stable)
            .await
            .into_iter()
            .map(|(source, versions)| {
                let latest =
                    easybot_core::plugin::install::pick_version(&versions, PluginChannel::Stable);
                let mut item: CatalogItem = source.into();
                item.versions = versions.iter().map(|v| v.version.clone()).collect();
                if let Some(l) = latest {
                    item.channel = Some(
                        match l.channel {
                            PluginChannel::Stable => "stable",
                            PluginChannel::Beta => "beta",
                        }
                        .to_string(),
                    );
                    let mut targets: Vec<String> = l.artifacts.keys().cloned().collect();
                    targets.sort();
                    item.targets = targets;
                }
                item
            })
            .collect()
    } else {
        manager
            .search_catalog(query.query.as_deref())
            .await
            .into_iter()
            .map(Into::into)
            .collect()
    };
    Ok(Json(CatalogResponse { plugins }))
}

/// 安装插件（市场下载 或 离线 `--file` 不在 API 提供，走 CLI）
#[utoipa::path(
    post,
    path = "/api/v1/plugins/install",
    tag = "Plugins",
    request_body = PluginInstallRequest,
    responses(
        (status = 200, description = "Install result (may require trust confirmation)", body = PluginInstallResponse),
        (status = 400, description = "Invalid request / plugin error"),
        (status = 409, description = "Already installed or downgrade"),
    )
)]
pub async fn install_plugin(
    State(state): State<AppState>,
    Extension(actor): Extension<AuthInfo>,
    Json(req): Json<PluginInstallRequest>,
) -> Result<Json<PluginInstallResponse>, ApiError> {
    let manager = plugin_manager(&state)?;
    state
        .auth_manager
        .record_audit(
            &actor.id,
            "plugin.install.requested",
            &req.name,
            serde_json::json!({"channel": req.channel}),
        )
        .await
        .map_err(|error| ApiError(GatewayError::Internal(error)))?;

    let core_req = InstallRequest {
        qualified: req.name.clone(),
        channel: parse_channel(&req.channel),
        trust: req.trust,
        ..Default::default()
    };
    // 安装包含市场下载（GitHub）；给一个上限，避免网络/子进程问题把请求永久挂住
    let install_result = match tokio::time::timeout(
        std::time::Duration::from_secs(180),
        manager.install(core_req),
    )
    .await
    {
        Ok(result) => result,
        Err(_) => {
            return Err(ApiError(GatewayError::localized(
                500,
                "PLUGIN_INSTALL_TIMEOUT",
                "plugin_install_timeout",
                "Plugin installation timed out (180s): check network or logs",
                serde_json::Value::Null,
            )));
        }
    };
    match install_result {
        Ok(outcome) => {
            state
                .auth_manager
                .record_audit(
                    &actor.id,
                    "plugin.install.completed",
                    &outcome.name,
                    serde_json::json!({
                        "ok": !outcome.needs_trust,
                        "publisher": outcome.publisher,
                        "version": outcome.version,
                        "needs_trust_confirmation": outcome.needs_trust,
                    }),
                )
                .await
                .map_err(|error| ApiError(GatewayError::Internal(error)))?;
            Ok(Json(PluginInstallResponse {
                ok: !outcome.needs_trust,
                name: outcome.name,
                publisher: outcome.publisher,
                version: outcome.version,
                upgraded: outcome.upgraded,
                needs_trust_confirmation: outcome.needs_trust,
                platform: outcome.platform,
                load_error: outcome.load_error,
            }))
        }
        Err(e) => Err(plugin_error(e)),
    }
}

/// 卸载插件
#[utoipa::path(
    delete,
    path = "/api/v1/plugins/{name}",
    tag = "Plugins",
    params(
        ("name" = String, Path, description = "Plugin name"),
    ),
    responses(
        (status = 200, description = "Uninstall result"),
        (status = 404, description = "Plugin not found"),
    )
)]
pub async fn uninstall_plugin(
    State(state): State<AppState>,
    Extension(actor): Extension<AuthInfo>,
    Path(name): Path<String>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let manager = plugin_manager(&state)?;
    // 卸载要停子进程 + 删目录；加超时，避免任何内部阻塞让请求永远挂住
    match tokio::time::timeout(std::time::Duration::from_secs(30), manager.uninstall(&name)).await {
        Ok(result) => result.map_err(plugin_error)?,
        Err(_) => {
            return Err(ApiError(GatewayError::localized(
                500,
                "PLUGIN_UNINSTALL_TIMEOUT",
                "plugin_uninstall_timeout",
                "Plugin uninstall timed out (30s): plugin process may not respond, check logs",
                serde_json::Value::Null,
            )));
        }
    }
    state
        .auth_manager
        .record_audit(
            &actor.id,
            "plugin.uninstall.completed",
            &name,
            serde_json::json!({}),
        )
        .await
        .map_err(|error| ApiError(GatewayError::Internal(error)))?;
    Ok(Json(serde_json::json!({ "ok": true, "name": name })))
}

/// 启用插件（写 `enabled:true`，下次启动生效）
#[utoipa::path(
    post,
    path = "/api/v1/plugins/{name}/enable",
    tag = "Plugins",
    params(
        ("name" = String, Path, description = "Plugin name"),
    ),
    responses(
        (status = 200, description = "Enable result"),
        (status = 404, description = "Plugin not found"),
    )
)]
pub async fn enable_plugin(
    State(state): State<AppState>,
    Extension(actor): Extension<AuthInfo>,
    Path(name): Path<String>,
) -> Result<Json<serde_json::Value>, ApiError> {
    set_enabled(state, actor, name, true).await
}

/// 禁用插件（写 `enabled:false` 并立即停止适配器）
#[utoipa::path(
    post,
    path = "/api/v1/plugins/{name}/disable",
    tag = "Plugins",
    params(
        ("name" = String, Path, description = "Plugin name"),
    ),
    responses(
        (status = 200, description = "Disable result"),
        (status = 404, description = "Plugin not found"),
    )
)]
pub async fn disable_plugin(
    State(state): State<AppState>,
    Extension(actor): Extension<AuthInfo>,
    Path(name): Path<String>,
) -> Result<Json<serde_json::Value>, ApiError> {
    set_enabled(state, actor, name, false).await
}

async fn set_enabled(
    state: AppState,
    actor: AuthInfo,
    name: String,
    enabled: bool,
) -> Result<Json<serde_json::Value>, ApiError> {
    let manager = plugin_manager(&state)?;
    let event = if enabled {
        "plugin.enable.completed"
    } else {
        "plugin.disable.completed"
    };
    // 启用包含「加载插件 → 注册工厂 → 启动实例」，加超时避免卡死请求
    match tokio::time::timeout(
        std::time::Duration::from_secs(60),
        manager.set_enabled(&name, enabled),
    )
    .await
    {
        Ok(result) => {
            result.map_err(plugin_error)?;
        }
        Err(_) => {
            let (key, message, code) = if enabled {
                (
                    "plugin_enable_timeout",
                    "Plugin enable timed out (60s): check logs",
                    "PLUGIN_ENABLE_TIMEOUT",
                )
            } else {
                (
                    "plugin_disable_timeout",
                    "Plugin disable timed out (60s): check logs",
                    "PLUGIN_DISABLE_TIMEOUT",
                )
            };
            return Err(ApiError(GatewayError::localized(
                500,
                code,
                key,
                message,
                serde_json::Value::Null,
            )));
        }
    }
    state
        .auth_manager
        .record_audit(
            &actor.id,
            event,
            &name,
            serde_json::json!({"enabled": enabled}),
        )
        .await
        .map_err(|error| ApiError(GatewayError::Internal(error)))?;
    Ok(Json(
        serde_json::json!({ "ok": true, "name": name, "enabled": enabled }),
    ))
}

/// 获取插件管理器（未注入时返回 400）
fn plugin_manager(state: &AppState) -> Result<Arc<PluginManager>, ApiError> {
    state.plugin_manager.clone().ok_or_else(|| {
        ApiError(GatewayError::InvalidRequest(
            "Plugin system is not enabled (rebuild with --features plugin-system)".into(),
        ))
    })
}

/// 解析发布渠道（缺省 stable）
fn parse_channel(s: &str) -> PluginChannel {
    match s.to_ascii_lowercase().as_str() {
        "beta" => PluginChannel::Beta,
        _ => PluginChannel::Stable,
    }
}

/// 将插件管理器错误映射为 API 错误
///
/// 所有 `PluginManagerError` 消息均由服务端产生，可安全返回给已认证的管理端。
fn plugin_error(e: easybot_core::plugin::error::PluginManagerError) -> ApiError {
    let gateway_error = match &e {
        easybot_core::plugin::error::PluginManagerError::NotFound(_) => {
            GatewayError::InvalidRequest(e.to_string())
        }
        easybot_core::plugin::error::PluginManagerError::AlreadyInstalled(_)
        | easybot_core::plugin::error::PluginManagerError::DowngradeNotAllowed { .. } => {
            GatewayError::Conflict(e.to_string())
        }
        _ => GatewayError::InvalidRequest(e.to_string()),
    };
    ApiError(gateway_error)
}

/// 单个插件的更新检查结果（E6）
#[derive(Serialize, ToSchema)]
pub struct CheckUpdateItem {
    /// 插件名
    #[schema(example = "hello-adapter")]
    pub name: String,
    /// 市场最新版本（缓存值）
    pub latest_version: Option<String>,
    /// 是否存在更新
    pub has_update: bool,
    /// 检查失败原因（网络/目录不可达时逐插件报告）
    pub error: Option<String>,
}

/// `POST /api/v1/plugins/check-update` 响应
#[derive(Serialize, ToSchema)]
pub struct CheckUpdateResponse {
    pub plugins: Vec<CheckUpdateItem>,
}

/// 刷新市场更新信息缓存（E6）
#[utoipa::path(
    post,
    path = "/api/v1/plugins/check-update",
    tag = "Plugins",
    responses(
        (status = 200, description = "Update check results (writes .update.json cache per plugin)", body = CheckUpdateResponse)
    )
)]
pub async fn check_update(
    State(state): State<AppState>,
) -> Result<Json<CheckUpdateResponse>, ApiError> {
    let manager = plugin_manager(&state)?;
    let results = manager.refresh_update_cache(None).await;
    let installed = manager.list_installed().await;
    let map: std::collections::HashMap<String, (Option<String>, bool)> = installed
        .into_iter()
        .map(|p| (p.name, (p.latest_version, p.has_update)))
        .collect();
    let plugins = results
        .into_iter()
        .map(|(name, res)| {
            let (latest, has_update) = map.get(&name).cloned().unwrap_or((None, false));
            match res {
                Ok(cache) => CheckUpdateItem {
                    name,
                    latest_version: Some(cache.latest_version),
                    has_update,
                    error: None,
                },
                Err(e) => CheckUpdateItem {
                    name,
                    latest_version: latest,
                    has_update,
                    error: Some(e),
                },
            }
        })
        .collect();
    Ok(Json(CheckUpdateResponse { plugins }))
}

/// 撤销列表状态（#279）
#[derive(Serialize, ToSchema)]
pub struct RevocationStatusResponse {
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

/// `POST /api/v1/plugins/revocations/refresh` 响应
#[derive(Serialize, ToSchema)]
pub struct RevocationRefreshResponse {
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

impl From<easybot_core::plugin::manager::RevocationStatus> for RevocationStatusResponse {
    fn from(s: easybot_core::plugin::manager::RevocationStatus) -> Self {
        Self {
            accepted_sequence: s.accepted_sequence,
            generated_at: s.generated_at,
            expires_at: s.expires_at,
            stale: s.stale,
            revoked_count: s.revoked_count,
        }
    }
}

/// 当前撤销列表状态（#279）
#[utoipa::path(
    get,
    path = "/api/v1/plugins/revocations",
    tag = "Plugins",
    responses(
        (status = 200, description = "Current revocation list status", body = RevocationStatusResponse)
    )
)]
pub async fn get_revocations(
    State(state): State<AppState>,
) -> Result<Json<RevocationStatusResponse>, ApiError> {
    let manager = plugin_manager(&state)?;
    Ok(Json(manager.revocation_status().into()))
}

/// 刷新官方签名撤销列表（拉取 plugins.revocationListUrl → 验签 → 防回滚应用；#279）
#[utoipa::path(
    post,
    path = "/api/v1/plugins/revocations/refresh",
    tag = "Plugins",
    responses(
        (status = 200, description = "Refreshed revocation list", body = RevocationRefreshResponse),
        (status = 400, description = "Not configured / invalid URL / signature verification failed")
    )
)]
pub async fn refresh_revocations(
    State(state): State<AppState>,
    Extension(actor): Extension<AuthInfo>,
) -> Result<Json<RevocationRefreshResponse>, ApiError> {
    let manager = plugin_manager(&state)?;
    state
        .auth_manager
        .record_audit(
            &actor.id,
            "plugins.revocations.refresh",
            "revocations",
            serde_json::json!({}),
        )
        .await
        .map_err(|error| ApiError(GatewayError::Internal(error)))?;
    let outcome = manager.refresh_revocations().await.map_err(plugin_error)?;
    Ok(Json(RevocationRefreshResponse {
        accepted_sequence: outcome.accepted_sequence,
        added: outcome.added,
        generated_at: outcome.generated_at,
        expires_at: outcome.expires_at,
        stale: outcome.stale,
    }))
}
