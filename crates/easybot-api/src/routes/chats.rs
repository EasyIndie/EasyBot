//! 聊天信息路由

use crate::AppState;
use crate::response::ApiError;
use axum::{
    Json,
    extract::{Extension, Path, State},
};
use easybot_core::auth::target_actions;
use easybot_core::types::error::GatewayError;

/// 获取指定平台的聊天列表
#[utoipa::path(
    get,
    path = "/api/v1/chats/{platform}",
    tag = "Chats",
    params(
        ("platform" = String, Path, description = "Platform identifier")
    ),
    responses(
        (status = 200, description = "List of chats", body = serde_json::Value),
    )
)]
pub async fn list_chats(
    State(state): State<AppState>,
    Extension(actor): Extension<easybot_core::auth::AuthInfo>,
    Path(platform): Path<String>,
) -> Result<Json<serde_json::Value>, ApiError> {
    // Phase 1 简化：通过会话管理器获取活跃聊天
    let sessions = state.session_manager.list(None);
    let is_global = easybot_core::auth::permissions::has_global_target_access(&actor);
    let grants = if is_global {
        Vec::new()
    } else {
        state
            .auth_manager
            .list_target_grants(&actor.subject_id)
            .await
            .map_err(|error| ApiError(GatewayError::StorageError(error)))?
    };
    let chats: Vec<serde_json::Value> = sessions
        .iter()
        .filter(|session| {
            // 路径参数既可以是 bot id（路由身份），也可以是 transport 类型（历史用法）
            (session.routing_id() == platform || session.platform == platform)
                && (is_global
                    || grants.iter().any(|grant| {
                        // 授权按 bot id 判定（同平台多实例下 platform 会重叠）
                        (grant.bot_id == "*" || grant.bot_id == session.routing_id())
                            && (grant.chat_id == "*" || grant.chat_id == session.chat_id)
                            && grant
                                .actions
                                .iter()
                                .any(|action| action == target_actions::SESSIONS_READ)
                    }))
        })
        .map(|s| {
            serde_json::json!({
                "chatId": s.chat_id,
                "name": s.custom_name.clone().or(s.source.chat_name.clone()),
                "type": format!("{:?}", s.source.chat_type),
            })
        })
        .collect();

    Ok(Json(serde_json::json!({ "chats": chats })))
}

/// 获取指定聊天的详细信息
#[utoipa::path(
    get,
    path = "/api/v1/chats/{platform}/{chat_id}",
    tag = "Chats",
    params(
        ("platform" = String, Path, description = "Platform identifier"),
        ("chat_id" = String, Path, description = "Chat ID"),
    ),
    responses(
        (status = 200, description = "Chat info", body = serde_json::Value),
    )
)]
pub async fn get_chat(
    State(state): State<AppState>,
    Extension(actor): Extension<easybot_core::auth::AuthInfo>,
    Path((platform, chat_id)): Path<(String, String)>,
) -> Result<Json<serde_json::Value>, ApiError> {
    // 路径首段是路由身份（bot id）；写成平台名时按「该平台唯一实例」解析，
    // 多实例则报错（与 /messages/send 同一套规则，避免授权判定错位）。
    let bot_id = match state.adapter_manager.resolve_target_bot_id(&platform).await {
        Ok(Some(bot_id)) => bot_id,
        Ok(None) => platform.clone(),
        Err(hint) => return Err(ApiError(GatewayError::InvalidRequest(hint))),
    };
    if !easybot_core::auth::permissions::has_global_target_access(&actor) {
        match state
            .auth_manager
            .target_authorized(
                &actor.subject_id,
                &bot_id,
                &chat_id,
                target_actions::SESSIONS_READ,
            )
            .await
        {
            Ok(true) => {}
            Ok(false) => {
                return Err(ApiError(GatewayError::Forbidden(format!(
                    "subject is not authorized for {bot_id}:{chat_id}"
                ))));
            }
            Err(error) => return Err(ApiError(GatewayError::StorageError(error))),
        }
    }
    let key = format!("{}:{}", bot_id, chat_id);
    match state.session_manager.get(&key) {
        Some(session) => Ok(Json(serde_json::json!({
            "chatId": session.chat_id,
            "name": session.custom_name.clone().or(session.source.chat_name.clone()),
            "type": format!("{:?}", session.source.chat_type),
            "available": true,
        }))),
        None => Ok(Json(serde_json::json!({
            "chatId": chat_id,
            "available": false,
            "error": "No active session for this chat",
        }))),
    }
}
