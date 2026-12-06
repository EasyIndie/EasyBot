//! 会话管理路由

use crate::AppState;
use crate::response::ApiError;
use axum::{
    Json,
    extract::{Extension, Path, Query, State},
    http::StatusCode,
};
use easybot_core::auth::target_actions;
use easybot_core::session::SessionMutation;
use easybot_core::storage::MessageFilter;
use easybot_core::types::error::GatewayError;
use easybot_core::types::session::SessionFilter;
use serde::Deserialize;
use utoipa::ToSchema;

/// 校验 subject 对某会话（bot 实例 + chat）是否有 action 权限。
///
/// `bot_id` 必须是**路由身份**（`Session::routing_id()`），不是 transport 类型：
/// 同平台多实例共享 chat_id，用 `platform` 判定会跨实例越权。
async fn require_session_target(
    state: &AppState,
    actor: &easybot_core::auth::AuthInfo,
    bot_id: &str,
    chat_id: &str,
    action: &str,
) -> Result<(), ApiError> {
    if easybot_core::auth::permissions::has_global_target_access(actor) {
        return Ok(());
    }
    match state
        .auth_manager
        .target_authorized(&actor.subject_id, bot_id, chat_id, action)
        .await
    {
        Ok(true) => Ok(()),
        Ok(false) => Err(ApiError(GatewayError::Forbidden(format!(
            "subject is not authorized for {bot_id}:{chat_id}"
        )))),
        Err(error) => Err(ApiError(GatewayError::StorageError(error))),
    }
}

/// 获取会话列表
#[utoipa::path(
    get,
    path = "/api/v1/sessions",
    tag = "Sessions",
    responses(
        (status = 200, description = "List of active sessions", body = serde_json::Value),
    )
)]
pub async fn list_sessions(
    State(state): State<AppState>,
    Extension(actor): Extension<easybot_core::auth::AuthInfo>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let sessions = state.session_manager.list(Some(SessionFilter {
        platform: None,
        bot_id: None,
        active_within_minutes: None,
        limit: Some(100),
        offset: None,
    }));
    let sessions: Vec<_> = if easybot_core::auth::permissions::has_global_target_access(&actor) {
        sessions
    } else {
        let grants = state
            .auth_manager
            .list_target_grants(&actor.subject_id)
            .await
            .map_err(|error| ApiError(GatewayError::StorageError(error)))?;
        sessions
            .into_iter()
            .filter(|session| {
                grants.iter().any(|grant| {
                    // 按**路由身份**（bot id）判定：同平台多实例下 `platform` 会重叠
                    (grant.bot_id == "*" || grant.bot_id == session.routing_id())
                        && (grant.chat_id == "*" || grant.chat_id == session.chat_id)
                        && grant
                            .actions
                            .iter()
                            .any(|action| action == target_actions::SESSIONS_READ)
                })
            })
            .collect()
    };

    Ok(Json(serde_json::json!({
        "sessions": sessions,
        "total": sessions.len(),
    })))
}

/// 获取会话详情
#[utoipa::path(
    get,
    path = "/api/v1/sessions/{key}",
    tag = "Sessions",
    params(
        ("key" = String, Path, description = "Session key in 'platform:chatId' format")
    ),
    responses(
        (status = 200, description = "Session details", body = serde_json::Value),
        (status = 404, description = "Session not found"),
    )
)]
pub async fn get_session(
    State(state): State<AppState>,
    Extension(actor): Extension<easybot_core::auth::AuthInfo>,
    Path(key): Path<String>,
) -> Result<(StatusCode, Json<serde_json::Value>), ApiError> {
    match state.session_manager.get(&key) {
        Some(session) => {
            require_session_target(
                &state,
                &actor,
                session.routing_id(),
                &session.chat_id,
                target_actions::SESSIONS_READ,
            )
            .await?;
            Ok((
                StatusCode::OK,
                Json(serde_json::to_value(session).unwrap_or_default()),
            ))
        }
        None => Ok((
            StatusCode::NOT_FOUND,
            Json(serde_json::json!({
                "error": "NOT_FOUND",
                "message": format!("Session '{}' not found", key),
            })),
        )),
    }
}

/// 更新会话（用户自定义显示名）
#[utoipa::path(
    put,
    path = "/api/v1/sessions/{key}",
    tag = "Sessions",
    params(
        ("key" = String, Path, description = "Session key in 'platform:chatId' format")
    ),
    request_body = UpdateSessionRequest,
    responses(
        (status = 200, description = "Session updated", body = serde_json::Value),
        (status = 400, description = "Invalid custom_name"),
        (status = 404, description = "Session not found"),
    )
)]
pub async fn update_session(
    State(state): State<AppState>,
    Extension(actor): Extension<easybot_core::auth::AuthInfo>,
    Path(key): Path<String>,
    Json(req): Json<UpdateSessionRequest>,
) -> Result<(StatusCode, Json<serde_json::Value>), ApiError> {
    // 1. 会话必须存在（同时提取 platform/chat_id 用于 target 权限检查）
    let Some(session) = state.session_manager.get(&key) else {
        return Ok((
            StatusCode::NOT_FOUND,
            Json(serde_json::json!({
                "error": "NOT_FOUND",
                "message": format!("Session '{}' not found", key),
            })),
        ));
    };
    // 2. 权限：改名属于会话管理操作（与删除会话同级）
    require_session_target(
        &state,
        &actor,
        session.routing_id(),
        &session.chat_id,
        target_actions::SESSIONS_MANAGE,
    )
    .await?;
    // 3. 校验：custom_name 必填；trim 后空 = 清空（回退自动推导链）；非空 ≤128 字符
    let Some(raw) = req.custom_name else {
        return Err(ApiError(GatewayError::InvalidRequest(
            "custom_name is required".into(),
        )));
    };
    let custom_name = {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            None
        } else if trimmed.chars().count() > 128 {
            return Err(ApiError(GatewayError::InvalidRequest(
                "custom_name exceeds 128 characters".into(),
            )));
        } else {
            Some(trimmed.to_string())
        }
    };
    // 4. 应用变更（并发删除竞态 → update 返回 None → 404）
    let Some(updated) = state
        .session_manager
        .update(&key, SessionMutation::new().with_custom_name(custom_name))
        .await
    else {
        return Ok((
            StatusCode::NOT_FOUND,
            Json(serde_json::json!({
                "error": "NOT_FOUND",
                "message": format!("Session '{}' not found", key),
            })),
        ));
    };
    // 5. 审计
    state
        .auth_manager
        .record_audit(
            &actor.id,
            "privacy.session.renamed",
            &format!("session:{key}"),
            serde_json::json!({"custom_name": updated.custom_name}),
        )
        .await
        .map_err(|error| ApiError(GatewayError::Internal(error)))?;
    // 6. 返回更新后的会话（前端据此重建该行）
    Ok((
        StatusCode::OK,
        Json(serde_json::json!({
            "ok": true,
            "session": serde_json::to_value(updated).unwrap_or_default(),
        })),
    ))
}

/// 批量删除请求
#[derive(Debug, Deserialize, ToSchema)]
pub struct BatchDeleteRequest {
    /// 会话 key 列表（首段是 bot 实例 id）
    pub keys: Vec<String>,
}

/// 批量删除结果
#[derive(Debug, serde::Serialize, ToSchema)]
pub struct BatchDeleteResponse {
    pub deleted: usize,
    pub deleted_messages: u64,
    pub deleted_deliveries: u64,
    /// 未删除的 key 与原因（授权不足 / 不存在）
    pub skipped: Vec<serde_json::Value>,
}

/// 批量删除会话
///
/// 逐条复用单条删除的全部语义（含 Target 授权校验），单条失败不影响其它条目 ——
/// 返回 `skipped` 说明哪些没删以及原因，前端据此保留对应行。
#[utoipa::path(
    post,
    path = "/api/v1/sessions/batch-delete",
    tag = "Sessions",
    request_body = BatchDeleteRequest,
    responses(
        (status = 200, body = BatchDeleteResponse),
        (status = 400, description = "Empty key list or too many keys"),
    )
)]
pub async fn batch_delete_sessions(
    State(state): State<AppState>,
    Extension(actor): Extension<easybot_core::auth::AuthInfo>,
    Json(request): Json<BatchDeleteRequest>,
) -> Result<Json<BatchDeleteResponse>, ApiError> {
    // 上限防止一次请求锁库过久（前端分页一页 50，留足余量）
    const MAX_BATCH: usize = 200;
    let keys: Vec<String> = request
        .keys
        .into_iter()
        .map(|key| key.trim().to_string())
        .filter(|key| !key.is_empty())
        .collect();
    if keys.is_empty() {
        return Err(ApiError(GatewayError::InvalidRequest(
            "keys must not be empty".into(),
        )));
    }
    if keys.len() > MAX_BATCH {
        return Err(ApiError(GatewayError::InvalidRequest(format!(
            "at most {MAX_BATCH} sessions per batch (got {})",
            keys.len()
        ))));
    }

    let mut response = BatchDeleteResponse {
        deleted: 0,
        deleted_messages: 0,
        deleted_deliveries: 0,
        skipped: Vec::new(),
    };

    for key in keys {
        match delete_session_inner(&state, &actor, &key, true).await {
            Ok((messages, deliveries)) => {
                response.deleted += 1;
                response.deleted_messages += messages;
                response.deleted_deliveries += deliveries;
            }
            Err(reason) => {
                // 对外给稳定的机器可读码（内部哨兵/错误文本只用于日志，不返回前端）
                let code = if reason == NOT_FOUND {
                    "not_found"
                } else if reason.contains("Forbidden") {
                    "forbidden"
                } else {
                    "failed"
                };
                tracing::debug!(%key, %reason, "session batch delete skipped");
                response
                    .skipped
                    .push(serde_json::json!({"key": key, "reason": code}))
            }
        }
    }

    // 一次审计记录整批操作（逐条审计会把账本刷满，且信息量并不更多）
    state
        .auth_manager
        .record_audit(
            &actor.id,
            "privacy.sessions.batch_deleted",
            "sessions",
            serde_json::json!({
                "deleted": response.deleted,
                "skipped": response.skipped.len(),
                "deleted_messages": response.deleted_messages,
                "deleted_deliveries": response.deleted_deliveries,
            }),
        )
        .await
        .map_err(|error| ApiError(GatewayError::Internal(error)))?;

    Ok(Json(response))
}

/// 删除会话
#[utoipa::path(
    delete,
    path = "/api/v1/sessions/{key}",
    tag = "Sessions",
    params(
        ("key" = String, Path, description = "Session key to delete")
    ),
    responses(
        (status = 200, description = "Delete result", body = serde_json::Value),
        (status = 404, description = "Session not found"),
    )
)]
pub async fn delete_session(
    State(state): State<AppState>,
    Extension(actor): Extension<easybot_core::auth::AuthInfo>,
    Path(key): Path<String>,
) -> Result<(StatusCode, Json<serde_json::Value>), ApiError> {
    let existing_session = state.session_manager.get(&key);
    // 授权校验放在 inner 里（批量删除必须走同一条路径，否则会出现
    // 「批量删能删掉单条删不掉的东西」这类越权）
    match delete_session_inner(&state, &actor, &key, false).await {
        Ok((deleted_messages, deleted_deliveries)) => Ok((
            StatusCode::OK,
            Json(serde_json::json!({
                "ok": true,
                "deleted_messages": deleted_messages,
                "deleted_deliveries": deleted_deliveries
            })),
        )),
        Err(reason) if reason == NOT_FOUND => {
            let _ = existing_session;
            Ok((
                StatusCode::NOT_FOUND,
                Json(serde_json::json!({
                    "error": format!("Session '{}' not found", key),
                })),
            ))
        }
        Err(reason) => Err(ApiError(GatewayError::InvalidRequest(reason))),
    }
}

/// 「会话不存在」的哨兵原因（handler 据此返回 404 而不是 400）。
const NOT_FOUND: &str = "__session_not_found__";

/// 删除一个会话的全部痕迹：授权校验 → 消息 → 投递记录 → 会话行 → 审计。
///
/// 返回 `(deleted_messages, deleted_deliveries)`；`Err(NOT_FOUND)` 表示没有任何
/// 可删的东西，`Err(其他)` 是拒绝原因（授权不足等）。
///
/// `batch` 为 true 时跳过逐条 `requested` 审计（整批只记一条，见
/// `batch_delete_sessions`），避免一次批量操作把审计账本刷满。
async fn delete_session_inner(
    state: &AppState,
    actor: &easybot_core::auth::AuthInfo,
    key: &str,
    batch: bool,
) -> Result<(u64, u64), String> {
    let existing_session = state.session_manager.get(key);
    if let Some(session) = existing_session.as_ref() {
        require_session_target(
            state,
            actor,
            session.routing_id(),
            &session.chat_id,
            target_actions::SESSIONS_MANAGE,
        )
        .await
        .map_err(|error| error.to_string())?;
    } else if let Some((bot_id, rest)) = key.split_once(':') {
        // 会话 key 的首段就是路由身份（bot id）
        let chat_id = rest.split(':').next().unwrap_or_default();
        require_session_target(
            state,
            actor,
            bot_id,
            chat_id,
            target_actions::SESSIONS_MANAGE,
        )
        .await
        .map_err(|error| error.to_string())?;
    } else {
        return Err("invalid session key".to_string());
    }
    let session_existed = existing_session.is_some();
    if !batch {
        state
            .auth_manager
            .record_audit(
                &actor.id,
                "privacy.session.delete.requested",
                &format!("session:{key}"),
                serde_json::json!({"existed":session_existed}),
            )
            .await
            .map_err(|error| error.to_string())?;
    }
    let deleted_messages = state
        .message_store
        .delete_messages_by_session(key)
        .await
        .map_err(|error| error.to_string())?;
    let (platform, chat_id) = existing_session
        .as_ref()
        .map(|session| (session.platform.as_str(), session.chat_id.as_str()))
        .or_else(|| key.split_once(':'))
        .unwrap_or(("", ""));
    let deleted_deliveries = if platform.is_empty() || chat_id.is_empty() {
        0
    } else {
        state
            .message_store
            .delete_outbound_deliveries_by_session(platform, chat_id)
            .await
            .map_err(|error| error.to_string())?
    };
    let deleted_session = state.session_manager.delete(key).await;
    if !(session_existed || deleted_session || deleted_messages > 0 || deleted_deliveries > 0) {
        return Err(NOT_FOUND.to_string());
    }
    if !batch {
        state
            .auth_manager
            .record_audit(
                &actor.id,
                "privacy.session.deleted",
                &format!("session:{key}"),
                serde_json::json!({
                    "deleted_messages":deleted_messages,
                    "deleted_deliveries":deleted_deliveries
                }),
            )
            .await
            .map_err(|error| error.to_string())?;
    }
    Ok((deleted_messages, deleted_deliveries))
}

#[derive(Deserialize)]
pub struct ExportQuery {
    pub limit: Option<usize>,
    pub before: Option<i64>,
    pub offset: Option<usize>,
    pub delivery_offset: Option<usize>,
}

/// 更新会话请求（当前仅支持自定义显示名）
#[derive(Deserialize, ToSchema)]
pub struct UpdateSessionRequest {
    /// 自定义显示名。非空时优先于自动推导名称展示；传空字符串清空并回退自动推导链。
    #[schema(example = "公司客服群")]
    pub custom_name: Option<String>,
}

/// Export one page of all personal data associated with a session.
#[utoipa::path(
    get,
    path = "/api/v1/sessions/{key}/export",
    tag = "Privacy",
    params(
        ("key" = String, Path),
        ("limit" = Option<usize>, Query),
        ("before" = Option<i64>, Query),
        ("offset" = Option<usize>, Query)
        ,("delivery_offset" = Option<usize>, Query)
    ),
    responses((status = 200, body = serde_json::Value), (status = 404))
)]
pub async fn export_session_data(
    State(state): State<AppState>,
    Extension(actor): Extension<easybot_core::auth::AuthInfo>,
    Path(key): Path<String>,
    Query(query): Query<ExportQuery>,
) -> Result<Json<serde_json::Value>, ApiError> {
    state
        .auth_manager
        .record_audit(
            &actor.id,
            "privacy.session.export.requested",
            &format!("session:{key}"),
            serde_json::json!({
                "limit":query.limit,
                "before":query.before,
                "offset":query.offset,
                "delivery_offset":query.delivery_offset
            }),
        )
        .await
        .map_err(|error| ApiError(GatewayError::Internal(error)))?;
    let session = state
        .session_manager
        .get(&key)
        .ok_or_else(|| ApiError(GatewayError::ChatNotFound(key.clone())))?;
    require_session_target(
        &state,
        &actor,
        session.routing_id(),
        &session.chat_id,
        target_actions::SESSIONS_READ,
    )
    .await?;
    let limit = query.limit.unwrap_or(500).clamp(1, 1_000);
    let messages = state
        .message_store
        .list_messages(&MessageFilter {
            session_key: Some(key.clone()),
            limit: Some(limit + 1),
            before: query.before,
            offset: query.offset,
            ..Default::default()
        })
        .await
        .map_err(|error| ApiError(GatewayError::StorageError(error.to_string())))?;
    let truncated = messages.len() > limit;
    let page: Vec<_> = messages.into_iter().take(limit).collect();
    let next_before = truncated
        .then(|| page.last().map(|message| message.timestamp))
        .flatten();
    let next_offset = truncated.then_some(query.offset.unwrap_or(0) + limit);
    let delivery_offset = query.delivery_offset.unwrap_or(0);
    let deliveries = state
        .message_store
        .list_outbound_deliveries_by_session(
            session.routing_id(),
            &session.chat_id,
            limit + 1,
            delivery_offset,
        )
        .await
        .map_err(|error| ApiError(GatewayError::StorageError(error.to_string())))?;
    let deliveries_truncated = deliveries.len() > limit;
    let delivery_page: Vec<_> = deliveries.into_iter().take(limit).collect();
    let next_delivery_offset =
        deliveries_truncated.then_some(delivery_offset.saturating_add(limit));
    state
        .auth_manager
        .record_audit(
            &actor.id,
            "privacy.session.exported",
            &format!("session:{key}"),
            serde_json::json!({
                "message_records":page.len(),
                "delivery_records":delivery_page.len()
            }),
        )
        .await
        .map_err(|error| ApiError(GatewayError::Internal(error)))?;
    Ok(Json(serde_json::json!({
        "exported_at": chrono::Utc::now().timestamp_millis(),
        "session": session,
        "messages": page,
        "outbound_deliveries": delivery_page,
        "deliveries_truncated": deliveries_truncated,
        "next_delivery_offset": next_delivery_offset,
        "truncated": truncated,
        "next_before": next_before,
        "next_offset": next_offset
    })))
}
