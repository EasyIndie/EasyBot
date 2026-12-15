//! Bot 实例管理路由（RFC-0002 §4.10）
//!
//! bot 的唯一真值是 `{config_dir}/bots.yaml`：这些接口直接读写该文件并**热生效**
//! （创建后立即连接、更新先停后起、删除即停），不需要重启网关。
//!
//! 与 `/adapters` 的分工：
//! - `/adapters`：按 **transport 类型** 展示状态（只读为主，兼容旧路径启停）；
//! - `/bots`：按 **实例（bot_id）** 增删改查与启停。

use crate::AppState;
use crate::response::ApiError;
use axum::{
    Json,
    extract::{Extension, Path, Query, State},
    http::StatusCode,
};
use easybot_core::adapter::{BotPatch, BotView, CleanupOptions, CleanupReport};
use easybot_core::config::BotConfig;
use easybot_core::types::error::GatewayError;
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};

/// 分页参数
#[derive(Debug, Deserialize, IntoParams)]
pub struct PaginationParams {
    /// 每页条数（默认 100，上限 500）
    pub limit: Option<usize>,
    /// 偏移量
    pub offset: Option<usize>,
    /// 按 transport 类型过滤
    pub platform: Option<String>,
}

/// Bot 列表项
#[derive(Debug, Serialize, ToSchema)]
pub struct BotItem {
    /// 路由身份（会话 key / target 首段）
    #[schema(example = "telegram-work")]
    pub id: String,
    /// transport 类型
    #[schema(example = "telegram")]
    pub platform: String,
    /// 是否启用（`false` 表示配置保留但不启动）
    pub enabled: bool,
    /// 是否已配置主凭据（值永不回显）
    pub token_configured: bool,
    /// 主凭据存放位置：`managed`（本程序托管 `secrets/bot-<id>.token`）/
    /// `file`（运维自己的 tokenFile）/ `env`（`${VAR}`）/ `inline`（写在 bots.yaml，
    /// 不推荐）/ `none`。**不含任何密钥内容**。
    #[schema(example = "managed")]
    pub token_source: String,
    /// 平台标识（`extra.app_id`：飞书/QQ 的 AppID；其它平台为 null）
    #[schema(example = "102345678")]
    pub app_id: Option<String>,
    /// 实例级数据目录
    pub data_dir: String,
    /// 标签（预留：按标签批量授权）
    pub tags: Vec<String>,
    /// 适配器状态
    #[schema(example = "Connected")]
    pub state: String,
    pub connected: bool,
    /// 传输层健康：Healthy / Degraded / Down
    pub health: Option<String>,
    pub last_error: Option<String>,
    pub permanent_failure: bool,
    pub retry_attempt: u32,
    pub next_retry_in_ms: Option<u64>,
    /// 最近一条消息的时间戳（毫秒，Unix epoch）；`None` = 从未收发过。
    /// 空闲（长时间无消息）是 bot 的常态，因此单独展示，不参与健康判定。
    pub last_message_at: Option<i64>,
}

/// 读取单个 bot（脱敏）
#[utoipa::path(
    get,
    path = "/api/v1/bots/{id}",
    tag = "Bots",
    params(("id" = String, Path, description = "bot id（路由身份）")),
    responses(
        (status = 200, description = "Bot instance (credentials redacted)", body = BotItem),
        (status = 404, description = "Bot not found", body = easybot_core::types::error::ApiErrorResponse),
    )
)]
pub async fn get_bot(
    State(state): State<AppState>,
    Extension(actor): Extension<easybot_core::auth::AuthInfo>,
    Path(id): Path<String>,
) -> Result<Json<BotItem>, ApiError> {
    // 权限在路由层（AdaptersRead）已校验；这里只做存在性判断
    let _ = &actor;
    let view = state
        .bot_admin
        .get(&id)
        .await
        .map_err(|error| match error {
            easybot_core::adapter::BotAdminError::NotFound(_) => {
                ApiError(GatewayError::PlatformNotFound(id.clone()))
            }
            other => ApiError(GatewayError::Internal(other.to_string())),
        })?;
    let mut items = vec![BotItem::from(view)];
    fill_last_message_at(&state, &mut items).await;
    Ok(Json(items.remove(0)))
}

impl From<BotView> for BotItem {
    fn from(view: BotView) -> Self {
        // 先取出复合字段，避免部分 move 后再借用 config
        let app_id = view.config.extra_identifier("app_id");
        // 先算好（拿到 id/platform 之后 config 被 partially moved）
        let token_source = view.config.token_source().to_string();
        Self {
            id: view.config.id,
            platform: view.config.platform,
            enabled: view.config.enabled,
            // tokenFile 同样是「已配置」：加载时会解析成 token，但刚写完文件的
            // 视图里 token 可能是空的（值只在文件里），不能因此显示「缺凭据」。
            token_configured: view.config.token.is_some() || view.config.token_file.is_some(),
            token_source,
            app_id,
            data_dir: view.data_dir.display().to_string(),
            tags: view.config.tags,
            state: format!("{:?}", view.state),
            connected: view.connected,
            health: view.health.map(|health| format!("{health:?}")),
            last_error: view.last_error,
            permanent_failure: view.reconnect.permanent_failure,
            retry_attempt: view.reconnect.retry_attempt,
            next_retry_in_ms: view.reconnect.next_retry_in_ms,
            // 由 handler 用 `last_message_at_by_bot()` 填充（见 list_bots/get_bot）
            last_message_at: None,
        }
    }
}

/// 给列表/详情填充「最近一条消息时间」（一次聚合查询，避免 N+1）
async fn fill_last_message_at(state: &AppState, items: &mut [BotItem]) {
    if items.is_empty() {
        return;
    }
    match state.message_store.last_message_at_by_bot().await {
        Ok(map) => {
            for item in items.iter_mut() {
                item.last_message_at = map.get(&item.id).copied();
            }
        }
        Err(error) => {
            // 只是展示信息，失败不影响列表
            tracing::debug!("last_message_at_by_bot failed: {error}");
        }
    }
}

/// 已注册的 transport 类型（管理后台「新建 bot」的下拉数据源）
#[derive(Serialize, ToSchema)]
pub struct BotPlatformsResponse {
    pub types: Vec<BotPlatformItem>,
    pub total: usize,
}

/// 一个**已注册**的 transport 类型
///
/// 注意与 `GET /bots`（**实例**）的区别：这里是进程已注册的工厂
/// （内置 5 平台 + 已加载插件）。平台下拉必须用它 —— 按实例推会导致
/// 「0 个 bot → 下拉为空 → 无法创建第一个 bot」的死锁。
#[derive(Serialize, ToSchema)]
pub struct BotPlatformItem {
    /// transport 类型（即 `platform`）
    #[schema(example = "telegram")]
    pub platform: String,
    /// 展示名
    #[schema(example = "Telegram")]
    pub display_name: String,
    /// 该类型下已配置的 bot 实例数（含未启动）
    pub instances: usize,
    /// 提供该平台的插件名（内置平台为 `null`）。
    ///
    /// 管理后台据此解释「为什么这个平台出现在列表里」（装了插件），
    /// 而不是让用户猜。
    pub plugin: Option<String>,
}

/// 列出已注册的 transport 类型（含每类型已配置实例数）
///
/// 与 `GET /bots` 的区别：那里是运行实例，这里是**类型**，
/// 因此在「一个 bot 都还没创建」时也能拿到可选项。
#[utoipa::path(
    get,
    path = "/api/v1/bots/platforms",
    tag = "Bots",
    responses(
        (status = 200, description = "Registered adapter types (not instances)", body = BotPlatformsResponse)
    )
)]
pub async fn list_bot_platforms(State(state): State<AppState>) -> Json<BotPlatformsResponse> {
    let mut types = state.adapter_manager.registry().list_platforms().await;
    types.sort_by(|a, b| a.0.cmp(&b.0));

    // 每个类型下已配置的实例数（来自 bots.yaml，而不是「已启动」）
    let mut counts: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
    for bot in state.adapter_manager.bots().await.bots {
        *counts.entry(bot.platform).or_default() += 1;
    }

    // 插件名 → 平台（装了插件但还没建实例时，提示卡要说清楚来源）
    #[cfg(feature = "plugin-system")]
    let plugin_by_platform: std::collections::HashMap<String, String> = match &state.plugin_manager
    {
        Some(manager) => manager
            .list_installed()
            .await
            .into_iter()
            .filter_map(|plugin| plugin.platform.map(|platform| (platform, plugin.name)))
            .collect(),
        None => Default::default(),
    };
    #[cfg(not(feature = "plugin-system"))]
    let plugin_by_platform: std::collections::HashMap<String, String> =
        std::collections::HashMap::new();

    let types: Vec<BotPlatformItem> = types
        .into_iter()
        .map(|(platform, display_name)| BotPlatformItem {
            instances: counts.get(&platform).copied().unwrap_or(0),
            plugin: plugin_by_platform.get(&platform).cloned(),
            platform,
            display_name,
        })
        .collect();

    Json(BotPlatformsResponse {
        total: types.len(),
        types,
    })
}

/// Bot 列表响应（分页）
#[derive(Debug, Serialize, ToSchema)]
pub struct BotListResponse {
    pub bots: Vec<BotItem>,
    pub total: usize,
    pub limit: usize,
    pub offset: usize,
}

/// 创建 bot 请求
#[derive(Debug, Deserialize, ToSchema)]
pub struct CreateBotRequest {
    /// 路由身份（`[A-Za-z0-9_-]{1,32}`，全局唯一）
    #[schema(example = "telegram-work")]
    pub id: String,
    /// transport 类型（`telegram`/`discord`/`feishu`/`qq`/`wechat`/插件名）
    #[schema(example = "telegram")]
    pub platform: String,
    /// 是否立即启动（默认 true）
    #[serde(default)]
    pub enabled: Option<bool>,
    /// 主凭据（Bot Token / App Secret）。
    ///
    /// 服务端会把它落成独立密钥文件 `secrets/bot-<id>.token`（0600），
    /// `bots.yaml` 里只留 `tokenFile` —— 配置文件可以安全备份/截图。
    pub token: Option<String>,
    /// 平台标识（飞书/QQ 的 AppID），写入 `extra.app_id`
    #[serde(alias = "appId")]
    pub app_id: Option<String>,
    /// 从文件读取主凭据（Docker secrets 场景，优先于 `token`）
    ///
    /// 兼容 `tokenFile`（历史前端/脚本用 camelCase，服务端原先静默忽略）。
    #[serde(alias = "tokenFile")]
    pub token_file: Option<String>,
    #[serde(alias = "apiKey")]
    pub api_key: Option<String>,
    #[serde(alias = "baseUrl")]
    pub base_url: Option<String>,
    /// 平台特有参数
    pub extra: Option<serde_json::Value>,
    /// 实例级数据目录（相对配置根目录；缺省 `bots/{id}`）
    #[serde(alias = "dataDir")]
    pub data_dir: Option<String>,
    #[serde(default)]
    pub tags: Vec<String>,
}

impl CreateBotRequest {
    fn into_config(self) -> BotConfig {
        let mut extra = self.extra.unwrap_or(serde_json::Value::Null);
        if let Some(app_id) = self.app_id.as_deref().map(str::trim)
            && !app_id.is_empty()
        {
            if !extra.is_object() {
                extra = serde_json::Value::Object(serde_json::Map::new());
            }
            if let Some(map) = extra.as_object_mut() {
                map.insert(
                    "app_id".to_string(),
                    serde_json::Value::String(app_id.to_string()),
                );
            }
        }
        BotConfig {
            id: self.id,
            platform: self.platform,
            enabled: self.enabled.unwrap_or(true),
            token: self.token,
            token_file: self.token_file,
            api_key: self.api_key,
            base_url: self.base_url,
            extra,
            data_dir: self.data_dir,
            locale: None,
            tags: self.tags,
        }
    }
}

/// 更新 bot 请求（未提供的字段保持不变）
#[derive(Debug, Deserialize, ToSchema)]
pub struct UpdateBotRequest {
    /// 只用于「显式拒绝改名」：bot_id 创建后不可修改（会话 key / target 前缀 /
    /// 授权粒度都基于它）。传了且与原值不同 → 400；传了相同的值则忽略。
    pub id: Option<String>,
    pub platform: Option<String>,
    pub enabled: Option<bool>,
    /// 新的主凭据；不传 = 保持原值
    pub token: Option<String>,
    /// 新的 tokenFile（`clearToken` 也会清空它）
    #[serde(alias = "tokenFile")]
    pub token_file: Option<String>,
    /// 显式清空主凭据
    #[serde(default, alias = "clearToken")]
    pub clear_token: bool,
    #[serde(alias = "apiKey")]
    pub api_key: Option<String>,
    #[serde(default, alias = "clearApiKey")]
    pub clear_api_key: bool,
    #[serde(alias = "baseUrl")]
    pub base_url: Option<String>,
    /// 平台标识（飞书/QQ 的 AppID）；传空串 = 删除
    #[serde(alias = "appId")]
    pub app_id: Option<String>,
    pub extra: Option<serde_json::Value>,
    #[serde(alias = "dataDir")]
    pub data_dir: Option<String>,
    pub tags: Option<Vec<String>>,
}

impl UpdateBotRequest {
    fn into_patch(self) -> BotPatch {
        BotPatch {
            platform: self.platform,
            enabled: self.enabled,
            token: self.token,
            token_file: self.token_file,
            clear_token: self.clear_token,
            api_key: self.api_key,
            clear_api_key: self.clear_api_key,
            base_url: self.base_url,
            extra: self.extra,
            app_id: self.app_id,
            data_dir: self.data_dir,
            tags: self.tags,
        }
    }
}

fn backend_error(error: easybot_core::adapter::BotAdminError) -> ApiError {
    use easybot_core::adapter::BotAdminError;
    match error {
        BotAdminError::NotFound(id) => {
            ApiError(GatewayError::PlatformNotFound(format!("bot '{id}'")))
        }
        BotAdminError::Conflict(message) => ApiError(GatewayError::Conflict(message)),
        BotAdminError::Invalid(issues) => ApiError(GatewayError::InvalidRequest(issues.join("; "))),
        // 适配器拒绝配置（缺凭据等）是客户端问题，不是 500
        BotAdminError::InitFailed(message) => ApiError(GatewayError::InvalidRequest(message)),
        BotAdminError::Backend(message) => ApiError(GatewayError::Internal(message)),
    }
}

/// 列出 bot（分页 + 平台过滤；凭据永不回显）
#[utoipa::path(
    get,
    path = "/api/v1/bots",
    tag = "Bots",
    // 用内联元组而不是 `params(PaginationParams)`：utoipa 对该宏展开会触发
    // rustc 的 unused_qualifications 误报（-D warnings 下会红）。
    params(
        ("limit" = Option<usize>, Query, description = "Page size (default 100, max 500)"),
        ("offset" = Option<usize>, Query, description = "Pagination offset"),
        ("platform" = Option<String>, Query, description = "Filter by transport type"),
    ),
    responses(
        (status = 200, description = "Bot instances (paginated)", body = BotListResponse),
        (status = 400, description = "Invalid pagination parameters"),
    )
)]
pub async fn list_bots(
    State(state): State<AppState>,
    Query(params): Query<PaginationParams>,
) -> Result<Json<BotListResponse>, ApiError> {
    let limit = params.limit.unwrap_or(100);
    if !(1..=500).contains(&limit) {
        return Err(ApiError(GatewayError::InvalidRequest(
            "limit must be between 1 and 500".into(),
        )));
    }
    let offset = params.offset.unwrap_or(0);
    let (bots, total) = state
        .bot_admin
        .list(params.platform.as_deref(), limit, offset)
        .await
        .map_err(backend_error)?;

    let mut items: Vec<BotItem> = bots.into_iter().map(BotItem::from).collect();
    fill_last_message_at(&state, &mut items).await;

    Ok(Json(BotListResponse {
        bots: items,
        total,
        limit,
        offset,
    }))
}

/// 创建 bot（写 `bots.yaml` 并立即启动；启动失败自动回滚）
#[utoipa::path(
    post,
    path = "/api/v1/bots",
    tag = "Bots",
    request_body = CreateBotRequest,
    responses(
        (status = 202, description = "Bot created; connection is starting", body = BotItem),
        (status = 400, description = "Invalid bot definition"),
        (status = 409, description = "Bot id or platform conflict"),
    )
)]
pub async fn create_bot(
    State(state): State<AppState>,
    Extension(actor): Extension<easybot_core::auth::AuthInfo>,
    Json(req): Json<CreateBotRequest>,
) -> Result<(StatusCode, Json<BotItem>), ApiError> {
    let bot = req.into_config();
    let id = bot.id.clone();
    let created = state.bot_admin.create(bot).await.map_err(backend_error)?;

    state
        .auth_manager
        .record_audit(
            &actor.id,
            "bot.created",
            &format!("bot:{id}"),
            serde_json::json!({ "platform": created.config.platform }),
        )
        .await
        .ok();

    Ok((StatusCode::ACCEPTED, Json(BotItem::from(created))))
}

/// 更新 bot（运行中先停后起；失败回滚）
#[utoipa::path(
    patch,
    path = "/api/v1/bots/{id}",
    tag = "Bots",
    params(("id" = String, Path, description = "Bot instance id")),
    request_body = UpdateBotRequest,
    responses(
        (status = 200, description = "Bot updated", body = BotItem),
        (status = 400, description = "Invalid bot definition"),
        (status = 404, description = "Bot not found"),
    )
)]
pub async fn update_bot(
    State(state): State<AppState>,
    Extension(actor): Extension<easybot_core::auth::AuthInfo>,
    Path(id): Path<String>,
    Json(req): Json<UpdateBotRequest>,
) -> Result<Json<BotItem>, ApiError> {
    // bot_id 不可变：显式报错，而不是让客户端以为改成功了
    if let Some(requested) = req.id.as_deref()
        && !requested.eq_ignore_ascii_case(&id)
    {
        return Err(ApiError(GatewayError::InvalidRequest(format!(
            "bot id is immutable ('{id}'): delete and recreate the bot instead \
             (session keys and target prefixes are derived from it)"
        ))));
    }
    let updated = state
        .bot_admin
        .update(&id, req.into_patch())
        .await
        .map_err(backend_error)?;

    state
        .auth_manager
        .record_audit(
            &actor.id,
            "bot.updated",
            &format!("bot:{id}"),
            serde_json::json!({ "platform": updated.config.platform }),
        )
        .await
        .ok();

    Ok(Json(BotItem::from(updated)))
}

/// 删除 bot（停止实例；会话与消息按 TTL 保留）
#[utoipa::path(
    delete,
    path = "/api/v1/bots/{id}",
    tag = "Bots",
    params(("id" = String, Path, description = "Bot instance id")),
    responses(
        (status = 200, description = "Bot deleted"),
        (status = 404, description = "Bot not found"),
    )
)]
pub async fn delete_bot(
    State(state): State<AppState>,
    Extension(actor): Extension<easybot_core::auth::AuthInfo>,
    Path(id): Path<String>,
) -> Result<Json<serde_json::Value>, ApiError> {
    // 删除前先拿快照：删完之后 model 里已经没有这条记录，平台名/数据目录都查不到了
    let model = state.adapter_manager.bots().await;
    let platform = model.get(&id).map(|bot| bot.platform.clone());

    state.bot_admin.delete(&id).await.map_err(backend_error)?;

    // bot 已删除 → 它的会话/消息/投递记录/授权也必须消失。
    // 只删配置不删数据，管理后台会一直显示「已删除 bot 的会话」，且授权表指向
    // 一个不存在的实例（同名 bot 之后重建会继承旧权限）。
    let purge = purge_bot_records(&state, &id).await;

    // Prometheus 序列不会自己消失：删掉该实例的 status label，否则 Metrics 页
    // 一直显示已删除的实例、`sum(adapter_status)` 也偏高。
    if let (Some(metrics), Some(platform)) = (state.metrics.as_ref(), platform.as_ref()) {
        metrics.forget_adapter(platform, &id);
    }

    state
        .auth_manager
        .record_audit(
            &actor.id,
            "bot.deleted",
            &format!("bot:{id}"),
            serde_json::json!({
                "platform": platform,
                "deleted_sessions": purge.sessions,
                "deleted_messages": purge.messages,
                "deleted_deliveries": purge.deliveries,
                "deleted_grants": purge.grants,
            }),
        )
        .await
        .ok();

    Ok(Json(serde_json::json!({
        "deleted": true,
        "id": id,
        "purged": {
            "sessions": purge.sessions,
            "messages": purge.messages,
            "deliveries": purge.deliveries,
            "grants": purge.grants,
        },
        "errors": purge.errors,
    })))
}

/// 删除某个 bot 的相关数据行（会话 → 消息 → 投递记录 → 目标授权）。
#[derive(Debug, Default)]
struct PurgeReport {
    sessions: usize,
    messages: u64,
    deliveries: u64,
    grants: u64,
    errors: Vec<String>,
}

async fn purge_bot_records(state: &AppState, bot_id: &str) -> PurgeReport {
    let mut report = PurgeReport::default();

    // 1) 会话：**内存 + 库** 两个来源的并集
    //    - 内存里可能有尚未落盘的新会话（只查库会漏）；
    //    - 库里可能有内存已淘汰的历史会话（只查内存会漏）。
    let mut keys: Vec<String> = state
        .session_manager
        .list(None)
        .into_iter()
        .filter(|session| session.routing_id() == bot_id)
        .map(|session| session.key)
        .collect();
    if let Some(store) = state.session_manager.store_ref()
        && let Ok(sessions) = store
            .list_sessions(&easybot_core::types::session::SessionFilter {
                bot_id: Some(bot_id.to_string()),
                limit: None,
                ..Default::default()
            })
            .await
    {
        for session in sessions {
            if !keys.contains(&session.key) {
                keys.push(session.key);
            }
        }
    }
    for key in &keys {
        state.session_manager.delete(key).await;
        report.sessions += 1;
    }

    // 2) 消息：按 bot_id 列删除（含会话已被删、只留下消息的孤儿行）
    match state.message_store.delete_messages_by_bot(bot_id).await {
        Ok(count) => report.messages += count,
        Err(error) => report.errors.push(format!("messages: {error}")),
    }

    // 3) 出站投递记录：里面有请求体（含消息原文）与投递结果，删除 bot 后必须一起清
    match state
        .message_store
        .delete_outbound_deliveries_by_bot(bot_id)
        .await
    {
        Ok(count) => report.deliveries += count,
        Err(error) => report.errors.push(format!("deliveries: {error}")),
    }

    // 4) Target 授权
    match state
        .auth_manager
        .delete_target_grants_for_bot(bot_id)
        .await
    {
        Ok(count) => report.grants += count,
        Err(error) => report.errors.push(format!("grants: {error}")),
    }

    report
}

/// 启动 bot（幂等）
#[utoipa::path(
    post,
    path = "/api/v1/bots/{id}/start",
    tag = "Bots",
    params(("id" = String, Path, description = "Bot instance id")),
    responses((status = 202, description = "Bot starting", body = BotItem))
)]
pub async fn start_bot(
    State(state): State<AppState>,
    Extension(actor): Extension<easybot_core::auth::AuthInfo>,
    Path(id): Path<String>,
) -> Result<(StatusCode, Json<BotItem>), ApiError> {
    let started = state.bot_admin.start(&id).await.map_err(backend_error)?;
    state
        .auth_manager
        .record_audit(
            &actor.id,
            "bot.started",
            &format!("bot:{id}"),
            serde_json::json!({}),
        )
        .await
        .ok();
    Ok((StatusCode::ACCEPTED, Json(BotItem::from(started))))
}

/// 停止 bot（配置保留）
#[utoipa::path(
    post,
    path = "/api/v1/bots/{id}/stop",
    tag = "Bots",
    params(("id" = String, Path, description = "Bot instance id")),
    responses((status = 200, description = "Bot stopped", body = BotItem))
)]
pub async fn stop_bot(
    State(state): State<AppState>,
    Extension(actor): Extension<easybot_core::auth::AuthInfo>,
    Path(id): Path<String>,
) -> Result<Json<BotItem>, ApiError> {
    let stopped = state.bot_admin.stop(&id).await.map_err(backend_error)?;
    state
        .auth_manager
        .record_audit(
            &actor.id,
            "bot.stopped",
            &format!("bot:{id}"),
            serde_json::json!({}),
        )
        .await
        .ok();
    Ok(Json(BotItem::from(stopped)))
}

/// 清理请求（默认 dry-run：只返回候选清单，不动文件）
#[derive(Debug, Deserialize, ToSchema)]
pub struct CleanupBotsRequest {
    /// 只统计不删除（默认 true）
    #[serde(default, alias = "dryRun")]
    pub dry_run: Option<bool>,
    /// 清理 `enabled: false` 的实例（默认 true）
    #[serde(default)]
    pub disabled: Option<bool>,
    /// 清理需要凭据却从未配置凭据的实例（默认 true；微信用扫码登录，不算）
    #[serde(default, alias = "missingCredentials")]
    pub missing_credentials: Option<bool>,
}

/// 一条清理候选
#[derive(Debug, Serialize, ToSchema)]
pub struct CleanupCandidateItem {
    pub id: String,
    pub platform: String,
    /// `disabled` = 已停用；`missing_credentials` = 缺凭据
    #[schema(example = "disabled")]
    pub reason: String,
}

/// 清理结果
#[derive(Debug, Serialize, ToSchema)]
pub struct CleanupBotsResponse {
    /// 命中的实例（dry-run 时即「将要删除」）
    pub candidates: Vec<CleanupCandidateItem>,
    /// 实际删除数量（dry-run 恒为 0）
    pub removed: usize,
    pub dry_run: bool,
}

impl CleanupBotsResponse {
    /// `dry_run` 由调用方显式传入：不能用 `removed == 0` 推断
    /// （真实执行时若没有候选，removed 也是 0，会被误报成预览）。
    fn from_report(report: CleanupReport, dry_run: bool) -> Self {
        Self {
            candidates: report
                .candidates
                .into_iter()
                .map(|candidate| CleanupCandidateItem {
                    id: candidate.id,
                    platform: candidate.platform,
                    reason: candidate.reason.as_str().to_string(),
                })
                .collect(),
            removed: report.removed,
            dry_run,
        }
    }
}

/// 修复单个 bot（重读磁盘配置 → 停止 → 重新初始化并连接）
///
/// 用于「改了凭据没生效 / 运行态卡住 / 永久失败后想再试一次」。
#[utoipa::path(
    post,
    path = "/api/v1/bots/{id}/repair",
    tag = "Bots",
    params(("id" = String, Path, description = "bot id（路由身份）")),
    responses(
        (status = 200, description = "Bot repaired (restarted with on-disk config)", body = BotItem),
        (status = 400, description = "Configuration rejected by the adapter", body = easybot_core::types::error::ApiErrorResponse),
        (status = 404, description = "Bot not found", body = easybot_core::types::error::ApiErrorResponse),
    )
)]
pub async fn repair_bot(
    State(state): State<AppState>,
    Extension(actor): Extension<easybot_core::auth::AuthInfo>,
    Path(id): Path<String>,
) -> Result<Json<BotItem>, ApiError> {
    let _ = &actor;
    let view = state.bot_admin.repair(&id).await.map_err(backend_error)?;
    Ok(Json(BotItem::from(view)))
}

/// 清理无用的 bot 实例（默认 dry-run）
///
/// 只处理两类确定无用的实例：`enabled: false`、需要凭据却从未配置凭据。
/// 会话/消息按 TTL 保留，不级联删除。
#[utoipa::path(
    post,
    path = "/api/v1/bots/cleanup",
    tag = "Bots",
    request_body = CleanupBotsRequest,
    responses(
        (status = 200, description = "Cleanup preview or result", body = CleanupBotsResponse),
    )
)]
pub async fn cleanup_bots(
    State(state): State<AppState>,
    Extension(actor): Extension<easybot_core::auth::AuthInfo>,
    Json(request): Json<CleanupBotsRequest>,
) -> Result<Json<CleanupBotsResponse>, ApiError> {
    let _ = &actor;
    let options = CleanupOptions {
        disabled: request.disabled.unwrap_or(true),
        missing_credentials: request.missing_credentials.unwrap_or(true),
        dry_run: request.dry_run.unwrap_or(true),
    };
    let dry_run = options.dry_run;
    let report = state
        .bot_admin
        .cleanup(options)
        .await
        .map_err(backend_error)?;
    Ok(Json(CleanupBotsResponse::from_report(report, dry_run)))
}

/// 二维码登录状态（微信个人号需要用户扫码；其它平台无此项）
#[derive(Debug, Serialize, ToSchema)]
pub struct BotLoginResponse {
    /// 该平台是否需要用户扫码登录
    pub supported: bool,
    /// 当前状态：`waiting` / `scanned` / `confirmed` / `expired` / `failed`；
    /// 无挑战时为 `idle`
    #[schema(example = "waiting")]
    pub status: String,
    /// 二维码内容（登录 URL）；`status=idle` 时为空
    pub content: Option<String>,
    /// 服务端渲染好的二维码 SVG（直接插入页面即可，无需前端库）
    pub qr_svg: Option<String>,
    /// 给用户看的提示语
    pub hint: Option<String>,
    /// 状态更新时间（毫秒时间戳）
    pub updated_at: Option<i64>,
}

/// 把二维码内容渲染成内联 SVG（失败返回 None，前端回退显示 content 文本）
///
/// 自己按模块矩阵拼 SVG（而不是引入 `qrcode` 的 svg feature）：
/// 输出只有 `<rect>`，体积小、颜色跟随主题，且不改变 workspace 的依赖特性。
/// 每个暗模块按**连续水平段**合并成一个矩形，避免上千个 `<rect>`。
pub(crate) fn render_qr_svg(content: &str) -> Option<String> {
    use qrcode::{Color, QrCode};

    const QUIET_ZONE: usize = 2;
    let code = QrCode::new(content.as_bytes()).ok()?;
    let width = code.width();
    let colors = code.to_colors();
    let total = width + QUIET_ZONE * 2;

    let mut rects = String::new();
    for y in 0..width {
        let mut x = 0;
        while x < width {
            if colors[y * width + x] != Color::Dark {
                x += 1;
                continue;
            }
            let start = x;
            while x < width && colors[y * width + x] == Color::Dark {
                x += 1;
            }
            let run = x - start;
            let _ = std::fmt::Write::write_fmt(
                &mut rects,
                format_args!(
                    r#"<rect x="{}" y="{}" width="{}" height="1"/>"#,
                    start + QUIET_ZONE,
                    y + QUIET_ZONE,
                    run
                ),
            );
        }
    }

    Some(format!(
        concat!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {total} {total}" "#,
            r#"width="220" height="220" shape-rendering="crispEdges" role="img" "#,
            r#"aria-label="登录二维码">"#,
            r##"<rect width="{total}" height="{total}" fill="#ffffff"/>"##,
            r##"<g fill="#0f0f1a">{rects}</g></svg>"##,
        ),
        total = total,
        rects = rects,
    ))
}

/// 查询 bot 的扫码登录状态（微信个人号专用）
///
/// 管理后台用它把二维码画在页面上并轮询状态，用户不需要读终端/日志。
/// 非扫码平台返回 `supported: false`（不报错，前端据此隐藏入口）。
#[utoipa::path(
    get,
    path = "/api/v1/bots/{id}/login",
    tag = "Bots",
    params(("id" = String, Path, description = "bot id（路由身份）")),
    responses(
        (status = 200, description = "Login challenge (QR code) state", body = BotLoginResponse),
        (status = 404, description = "Bot not found", body = easybot_core::types::error::ApiErrorResponse),
    )
)]
pub async fn get_bot_login(
    State(state): State<AppState>,
    Extension(actor): Extension<easybot_core::auth::AuthInfo>,
    Path(id): Path<String>,
) -> Result<Json<BotLoginResponse>, ApiError> {
    let _ = &actor;
    // 存在性检查（不存在 → 404，而不是静默 supported:false）
    let view = state
        .bot_admin
        .get(&id)
        .await
        .map_err(|error| match error {
            easybot_core::adapter::BotAdminError::NotFound(_) => {
                ApiError(GatewayError::PlatformNotFound(id.clone()))
            }
            other => ApiError(GatewayError::Internal(other.to_string())),
        })?;

    let challenge = state.adapter_manager.login_challenge(&id).await;
    let Some(challenge) = challenge else {
        return Ok(Json(BotLoginResponse {
            supported: view.config.platform == "wechat",
            status: "idle".to_string(),
            content: None,
            qr_svg: None,
            hint: (view.config.platform == "wechat").then(|| {
                if view.connected {
                    "已登录（无需扫码）".to_string()
                } else {
                    "正在生成二维码…（长时间没出现时点「重新获取二维码」）".to_string()
                }
            }),
            updated_at: None,
        }));
    };

    Ok(Json(BotLoginResponse {
        supported: true,
        status: challenge.status.as_str().to_string(),
        qr_svg: render_qr_svg(&challenge.content),
        content: Some(challenge.content),
        hint: challenge.hint,
        updated_at: Some(challenge.updated_at_ms),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn qr_svg_is_self_contained_svg_with_rects() {
        let svg = render_qr_svg("https://example.com/login?token=abc").expect("should render");
        assert!(svg.starts_with("<svg "), "{svg:.60}");
        assert!(svg.ends_with("</svg>"));
        assert!(svg.contains("viewBox="));
        // 每个暗模块 → 至少一个 <rect>
        assert!(svg.matches("<rect ").count() > 20, "二维码应有多个模块");
        // 不引入外部资源（前端 CSP / 离线可用）
        assert!(!svg.contains("http://") || svg.contains("http://www.w3.org/2000/svg"));
        assert!(!svg.contains("<script"));
    }

    #[test]
    fn qr_svg_handles_empty_content_gracefully() {
        // 空内容不会 panic：要么渲染成「空二维码」，要么返回 None —— 两者都可接受，
        // 前端另有「暂无二维码」占位。
        if let Some(svg) = render_qr_svg("") {
            assert!(svg.contains("<svg"));
        }
    }
}
