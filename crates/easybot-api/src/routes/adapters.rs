//! 按 **transport 类型** 启停/查询 bot 实例（`/api/v1/adapters/{platform}/...`）
//!
//! 为什么保留这组端点（与 `/bots/{id}/...` 不重复）：
//! - `/bots/{id}` 需要先知道 bot id，适合管理后台/精确操作；
//! - 运维脚本、e2e、健康检查往往只知道「平台」（telegram/discord/…），
//!   且要在**不读 bots.yaml** 的前提下控制，所以要按类型批量操作。
//!
//! 凭据来源：**bots.yaml**（RFC-0002 单一真值）。此前这里从 `GatewayConfig.adapters`
//! 取凭据 —— 该字段早已废弃，导致「按平台启动」用空 token 起一个必然失败的适配器，
//! 而且不落任何实例记录。现在按平台解析实例，逐个启停（幂等）。

use crate::AppState;
use crate::response::ApiError;
use axum::{
    Json,
    extract::{Extension, Path, State},
    http::StatusCode,
};
use easybot_core::config::BotConfig;
use easybot_core::types::error::GatewayError;

/// 该 transport 类型下的 bot 实例（按 id 排序，输出可复现）。
///
/// 没有实例时返回 `Err(响应体)`：调用方直接把它作为 200 响应返回，
/// 保持与既有脚本（只检查 `ok` 字段）兼容，同时给出可操作的提示。
async fn platform_bots(state: &AppState, platform: &str) -> Result<Vec<BotConfig>, ApiError> {
    let mut bots: Vec<BotConfig> = state
        .adapter_manager
        .bots()
        .await
        .bots
        .into_iter()
        .filter(|bot| bot.platform == platform)
        .collect();
    bots.sort_by(|a, b| a.id.cmp(&b.id));
    if bots.is_empty() {
        return Err(ApiError(GatewayError::NotFound(format!(
            "platform '{platform}' 下没有 bot 实例；先在 Bots 页/`easybot bots add` 创建，\
             或按实例精确操作 /api/v1/bots/{{id}}/..."
        ))));
    }
    Ok(bots)
}

/// 启动某平台下的全部实例（幂等）。
#[utoipa::path(
    post,
    path = "/api/v1/adapters/{platform}/start",
    tag = "Adapters",
    summary = "Start all bot instances of a transport type",
    params(
        ("platform" = String, Path, description = "transport 类型（telegram/discord/feishu/qq/wechat/插件名）")
    ),
    responses(
        (status = 200, description = "Start result", body = serde_json::Value),
    )
)]
pub async fn start_adapter(
    State(state): State<AppState>,
    Extension(actor): Extension<easybot_core::auth::AuthInfo>,
    Path(platform): Path<String>,
) -> Result<Json<serde_json::Value>, ApiError> {
    state
        .auth_manager
        .record_audit(
            &actor.id,
            "adapter.start.requested",
            &format!("adapter:{platform}"),
            serde_json::json!({}),
        )
        .await
        .map_err(|error| ApiError(GatewayError::Internal(error)))?;

    let bots = match platform_bots(&state, &platform).await {
        Ok(bots) => bots,
        Err(error) => {
            // 审计必须成对：requested → completed(ok:false)，否则审计账本里
            // 「有人尝试启动但没成」就丢了（这类记录是排障/入侵排查的关键）。
            state
                .auth_manager
                .record_audit(
                    &actor.id,
                    "adapter.start.completed",
                    &format!("adapter:{platform}"),
                    serde_json::json!({"ok": false, "reason": "no bot instance for platform"}),
                )
                .await
                .map_err(|error| ApiError(GatewayError::Internal(error)))?;
            return Err(error);
        }
    };
    let response = {
        {
            let mut started = Vec::new();
            let mut failed = Vec::new();
            for bot in &bots {
                match state
                    .adapter_manager
                    .start(&bot.id, bot.to_adapter_config())
                    .await
                {
                    Ok(result) if result.ok => started.push(bot.id.clone()),
                    Ok(result) => failed.push(serde_json::json!({
                        "id": bot.id,
                        "error": result.error.as_ref().map(|_| "Adapter failed to start"),
                    })),
                    Err(error) => {
                        tracing::warn!(
                            bot_id = %bot.id,
                            detail = %crate::log_collector::redact_sensitive_text(&error.to_string()),
                            "adapter start failed"
                        );
                        failed.push(serde_json::json!({
                            "id": bot.id,
                            "error": "Adapter failed to start",
                        }));
                    }
                }
            }
            if failed.is_empty() {
                serde_json::json!({
                    "ok": true,
                    "pending": false,
                    "platform": platform,
                    "started": started,
                })
            } else {
                serde_json::json!({
                    "ok": false,
                    "platform": platform,
                    "started": started,
                    "failed": failed,
                    "error": "Adapter failed to start",
                })
            }
        }
    };

    state
        .auth_manager
        .record_audit(
            &actor.id,
            "adapter.start.completed",
            &format!("adapter:{platform}"),
            serde_json::json!({"ok":response["ok"],"pending":response["pending"]}),
        )
        .await
        .map_err(|error| ApiError(GatewayError::Internal(error)))?;
    Ok(Json(response))
}

/// 停止某平台下的全部实例（幂等）。
#[utoipa::path(
    post,
    path = "/api/v1/adapters/{platform}/stop",
    tag = "Adapters",
    summary = "Stop all bot instances of a transport type",
    params(
        ("platform" = String, Path, description = "transport 类型")
    ),
    responses(
        (status = 200, description = "Stop result", body = serde_json::Value),
    )
)]
pub async fn stop_adapter(
    State(state): State<AppState>,
    Extension(actor): Extension<easybot_core::auth::AuthInfo>,
    Path(platform): Path<String>,
) -> Result<Json<serde_json::Value>, ApiError> {
    state
        .auth_manager
        .record_audit(
            &actor.id,
            "adapter.stop.requested",
            &format!("adapter:{platform}"),
            serde_json::json!({}),
        )
        .await
        .map_err(|error| ApiError(GatewayError::Internal(error)))?;

    let bots = platform_bots(&state, &platform).await?;
    let response = {
        {
            let mut stopped = Vec::new();
            let mut failed = Vec::new();
            for bot in &bots {
                match state.adapter_manager.stop(&bot.id).await {
                    Ok(()) => stopped.push(bot.id.clone()),
                    Err(error) => {
                        tracing::warn!(
                            bot_id = %bot.id,
                            detail = %crate::log_collector::redact_sensitive_text(&error.to_string()),
                            "adapter stop failed"
                        );
                        failed.push(
                            serde_json::json!({ "id": bot.id, "error": "Adapter failed to stop" }),
                        );
                    }
                }
            }
            if failed.is_empty() {
                serde_json::json!({ "ok": true, "platform": platform, "stopped": stopped })
            } else {
                serde_json::json!({
                    "ok": false,
                    "platform": platform,
                    "stopped": stopped,
                    "failed": failed,
                    "error": "Adapter failed to stop",
                })
            }
        }
    };

    state
        .auth_manager
        .record_audit(
            &actor.id,
            "adapter.stop.completed",
            &format!("adapter:{platform}"),
            serde_json::json!({"ok":response["ok"]}),
        )
        .await
        .map_err(|error| ApiError(GatewayError::Internal(error)))?;
    Ok(Json(response))
}

/// 某平台的运行时状态。
///
/// - 恰好一个实例：返回该实例的 `AdapterStatusSummary`（结构同旧版）；
/// - 多个实例：返回聚合（`connected` = 任一连接）+ `bots` 明细；
/// - 没有实例：404。
#[utoipa::path(
    get,
    path = "/api/v1/adapters/{platform}/status",
    tag = "Adapters",
    summary = "Runtime status of a transport type (aggregated when multi-instance)",
    params(
        ("platform" = String, Path, description = "transport 类型")
    ),
    responses(
        (status = 200, description = "Adapter status details", body = serde_json::Value),
        (status = 404, description = "No bot instance for this platform"),
    )
)]
pub async fn adapter_status(
    State(state): State<AppState>,
    Path(platform): Path<String>,
) -> (StatusCode, Json<serde_json::Value>) {
    let bots = match platform_bots(&state, &platform).await {
        Ok(bots) => bots,
        Err(_) => {
            return (
                StatusCode::NOT_FOUND,
                Json(serde_json::json!({
                    "error": "PLATFORM_NOT_FOUND",
                    "message": format!("platform '{platform}' 下没有 bot 实例"),
                    "hint": "用 /api/v1/bots 查看实例列表",
                })),
            );
        }
    };

    if bots.len() == 1 {
        return match state.adapter_manager.get_status(&bots[0].id).await {
            Some(summary) => (
                StatusCode::OK,
                Json(serde_json::to_value(summary).unwrap_or_default()),
            ),
            None => (
                StatusCode::OK,
                Json(serde_json::json!({
                    "platform": platform,
                    "bot_id": bots[0].id,
                    "connected": false,
                    "state": "Stopped",
                })),
            ),
        };
    }

    let mut details = Vec::new();
    let mut any_connected = false;
    for bot in &bots {
        let summary = state.adapter_manager.get_status(&bot.id).await;
        let connected = summary.as_ref().map(|s| s.connected).unwrap_or(false);
        any_connected |= connected;
        details.push(serde_json::json!({
            "bot_id": bot.id,
            "connected": connected,
            "state": summary.as_ref().map(|s| format!("{:?}", s.state)).unwrap_or_else(|| "Stopped".into()),
            "health": summary.as_ref().and_then(|s| s.health.as_ref().map(|h| format!("{h:?}"))),
            "last_error": summary.as_ref().and_then(|s| s.last_error.clone()),
        }));
    }
    (
        StatusCode::OK,
        Json(serde_json::json!({
            "platform": platform,
            "connected": any_connected,
            "instances": details,
        })),
    )
}
