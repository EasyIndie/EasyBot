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
use easybot_core::adapter::{BotPatch, BotView};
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
        Self {
            id: view.config.id,
            platform: view.config.platform,
            enabled: view.config.enabled,
            token_configured: view.config.token.is_some(),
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

    let types: Vec<BotPlatformItem> = types
        .into_iter()
        .map(|(platform, display_name)| BotPlatformItem {
            instances: counts.get(&platform).copied().unwrap_or(0),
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
    /// 主凭据（写入 `bots.yaml`，权限 0600；建议用 `${VAR}` 引用）
    pub token: Option<String>,
    /// 从文件读取主凭据（Docker secrets 场景，优先于 `token`）
    pub token_file: Option<String>,
    pub api_key: Option<String>,
    pub base_url: Option<String>,
    /// 平台特有参数
    pub extra: Option<serde_json::Value>,
    /// 实例级数据目录（相对配置根目录；缺省 `bots/{id}`）
    pub data_dir: Option<String>,
    #[serde(default)]
    pub tags: Vec<String>,
}

impl CreateBotRequest {
    fn into_config(self) -> BotConfig {
        BotConfig {
            id: self.id,
            platform: self.platform,
            enabled: self.enabled.unwrap_or(true),
            token: self.token,
            token_file: self.token_file,
            api_key: self.api_key,
            base_url: self.base_url,
            extra: self.extra.unwrap_or(serde_json::Value::Null),
            data_dir: self.data_dir,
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
    /// 新的 tokenFile（`clear_token` 也会清空它）
    pub token_file: Option<String>,
    /// 显式清空主凭据
    #[serde(default)]
    pub clear_token: bool,
    pub api_key: Option<String>,
    #[serde(default)]
    pub clear_api_key: bool,
    pub base_url: Option<String>,
    pub extra: Option<serde_json::Value>,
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
    state.bot_admin.delete(&id).await.map_err(backend_error)?;

    state
        .auth_manager
        .record_audit(
            &actor.id,
            "bot.deleted",
            &format!("bot:{id}"),
            serde_json::json!({}),
        )
        .await
        .ok();

    Ok(Json(serde_json::json!({ "deleted": true, "id": id })))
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
