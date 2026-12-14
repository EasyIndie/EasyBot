//! 规则包（Rules）管理与命中日志路由（E13 / #273）
//!
//! - `GET /api/v1/rules`：当前规则快照元信息（包列表 / 错误 / 代次）
//! - `GET /api/v1/rules/hits`：命中日志（有界环形缓冲，新 → 旧）
//! - `POST /api/v1/rules/reload`：立即重载规则（解析 → 校验 → 原子替换快照）
//!
//! 会话认证复用既有权限：读 → `PluginsRead`，写 → `PluginsManage`。

use axum::Json;
use axum::extract::{Query, State};
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use crate::AppState;
use crate::response::ApiError;

/// 规则包信息（API 视图）
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct RulePackItem {
    /// 来源路径（相对 rules 目录）
    #[schema(example = "auto-reply/auto-reply.yaml")]
    pub source: String,
    /// 包名
    #[schema(example = "auto-reply")]
    pub name: String,
    /// 版本
    #[schema(example = "1.0.0")]
    pub version: String,
    /// 模式：guard / transform / observe
    #[schema(example = "transform")]
    pub mode: String,
    /// 失败策略：open / closed
    #[schema(example = "open")]
    pub fail_policy: String,
    /// fail-closed 是否已授权
    pub fail_closed_authorized: bool,
    /// 规则数
    pub rules: usize,
    /// 预算（毫秒）
    pub budget_ms: Option<u64>,
}

/// 规则包错误（API 视图）
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct RulePackErrorItem {
    /// 来源路径
    pub source: String,
    /// 错误信息（含行/列或字段定位）
    pub message: String,
}

/// `GET /api/v1/rules` 响应
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct RulesResponse {
    /// 快照代次（每次成功加载递增）
    pub generation: u64,
    /// 已加载的规则包
    pub packs: Vec<RulePackItem>,
    /// 解析/校验失败的包
    pub errors: Vec<RulePackErrorItem>,
    /// 是否启用（无引擎时为 false）
    pub enabled: bool,
}

/// 命中日志条目（API 视图）
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct RuleHitItem {
    /// 时间戳（epoch 毫秒）
    pub timestamp: i64,
    /// 规则包
    pub pack: String,
    /// 规则 id
    pub rule: String,
    /// 动作类型
    pub action: String,
    /// 模式
    pub mode: String,
    /// 方向
    pub direction: String,
    /// chat_id
    pub chat_id: Option<String>,
    /// 结果
    pub outcome: String,
}

/// `GET /api/v1/rules/hits` 响应
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct RuleHitsResponse {
    /// 命中记录（新 → 旧）
    pub hits: Vec<RuleHitItem>,
}

/// 命中日志查询参数
#[derive(Debug, Deserialize, ToSchema)]
pub struct RuleHitsQuery {
    /// 最多返回条数（默认 50，最大 500）
    pub limit: Option<usize>,
    /// 按规则包过滤
    pub pack: Option<String>,
}

fn snapshot_to_response(info: easybot_core::rules::SnapshotInfo, enabled: bool) -> RulesResponse {
    RulesResponse {
        generation: info.generation,
        packs: info
            .packs
            .into_iter()
            .map(|p| RulePackItem {
                source: p.source,
                name: p.name,
                version: p.version,
                mode: p.mode,
                fail_policy: p.fail_policy,
                fail_closed_authorized: p.fail_closed_authorized,
                rules: p.rules,
                budget_ms: p.budget_ms,
            })
            .collect(),
        errors: info
            .errors
            .into_iter()
            .map(|e| RulePackErrorItem {
                source: e.source,
                message: e.message,
            })
            .collect(),
        enabled,
    }
}

/// 当前规则快照
#[utoipa::path(
    get,
    path = "/api/v1/rules",
    tag = "Rules",
    responses(
        (status = 200, description = "Current rules snapshot (packs, errors, generation)", body = RulesResponse)
    )
)]
pub async fn list_rules(State(state): State<AppState>) -> Json<RulesResponse> {
    match &state.rules_engine {
        Some(engine) => Json(snapshot_to_response(engine.snapshot_info(), true)),
        None => Json(RulesResponse {
            generation: 0,
            packs: Vec::new(),
            errors: Vec::new(),
            enabled: false,
        }),
    }
}

/// 规则命中日志
#[utoipa::path(
    get,
    path = "/api/v1/rules/hits",
    tag = "Rules",
    params(
        ("limit" = Option<usize>, Query, description = "Max hits to return (default 50, max 500)"),
        ("pack" = Option<String>, Query, description = "Filter by rules pack name"),
    ),
    responses(
        (status = 200, description = "Rule hit log (newest first)", body = RuleHitsResponse)
    )
)]
pub async fn list_rule_hits(
    State(state): State<AppState>,
    Query(q): Query<RuleHitsQuery>,
) -> Json<RuleHitsResponse> {
    let Some(engine) = &state.rules_engine else {
        return Json(RuleHitsResponse { hits: Vec::new() });
    };
    let limit = q.limit.unwrap_or(50).clamp(1, 500);
    let hits = engine
        .hits()
        .recent(if q.pack.is_some() { 500 } else { limit })
        .into_iter()
        .filter(|h| q.pack.as_deref().map(|p| h.pack == p).unwrap_or(true))
        .take(limit)
        .map(|h| RuleHitItem {
            timestamp: h.timestamp,
            pack: h.pack,
            rule: h.rule,
            action: h.action,
            mode: h.mode,
            direction: h.direction,
            chat_id: h.chat_id,
            outcome: h.outcome,
        })
        .collect();
    Json(RuleHitsResponse { hits })
}

/// 立即重载规则（解析 → 校验 → 原子替换快照；坏配置保留上一版本）
#[utoipa::path(
    post,
    path = "/api/v1/rules/reload",
    tag = "Rules",
    responses(
        (status = 200, description = "Reloaded rules snapshot", body = RulesResponse)
    )
)]
pub async fn reload_rules(State(state): State<AppState>) -> Result<Json<RulesResponse>, ApiError> {
    match &state.rules_engine {
        Some(engine) => {
            let info = engine.load_now();
            Ok(Json(snapshot_to_response(info, true)))
        }
        None => Err(ApiError(
            easybot_core::types::error::GatewayError::InvalidRequest(
                "rules engine is not enabled".into(),
            ),
        )),
    }
}
