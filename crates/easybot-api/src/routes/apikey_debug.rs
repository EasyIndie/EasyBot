//! API Key 调试（**服务端模拟**，不需要明文 Key）。
//!
//! 为什么不复用「把 Key 粘进面板」的做法（旧实现）：
//! - 明文 Key 只显示一次，历史 Key 的明文服务端也不持有 → 用户根本贴不出来；
//! - 让用户把生产密钥粘进浏览器 = 一次 XSS 或截图就泄漏；
//! - 面板要回答的问题（「这个 Key 还能用吗 / 打这个接口会被拒吗 / 能发到哪个会话」）
//!   服务端本来就知道答案，不需要密钥材料。
//!
//! 因此这里只做**判定**：认证状态 → 过期 → 接口权限 → Target 授权 → 配额，
//! 逐项给出结论和原因，**不产生任何副作用**（不发消息、不改数据）。

use crate::AppState;
use crate::response::ApiError;
use axum::{
    Json,
    extract::{Extension, Path, State},
    http::Method,
};
use easybot_core::auth::target_actions;
use easybot_core::types::error::GatewayError;
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

/// 调试请求：模拟「该 Key 请求 method+path」。
#[derive(Debug, Deserialize, ToSchema)]
pub struct DebugRequest {
    /// HTTP 方法（默认 GET）
    #[schema(example = "POST")]
    pub method: Option<String>,
    /// API 路径（可带 `/api/v1` 前缀）
    #[schema(example = "/api/v1/messages/send")]
    pub path: Option<String>,
    /// Target（`botId:chatId`）；给了才会校验 Target 授权
    #[schema(example = "telegram-prod:123456")]
    pub target: Option<String>,
    /// 想看的目标 action（默认取路径推导出的权限对应 action）
    pub action: Option<String>,
}

/// 单项判定结果。
#[derive(Debug, Serialize, ToSchema)]
pub struct DebugCheck {
    /// 检查项（`key.status` / `key.expiry` / `permission` / `target` / `quota`）
    pub name: String,
    /// 是否通过
    pub ok: bool,
    /// 人类可读结论
    pub detail: String,
}

/// 调试响应。
#[derive(Debug, Serialize, ToSchema)]
pub struct DebugResponse {
    /// 被调试的 Key（不含任何密钥材料）
    pub key: DebugKeyView,
    /// 逐项判定
    pub checks: Vec<DebugCheck>,
    /// 综合结论：`true` = 该请求会被放行
    pub allowed: bool,
    /// 命中的权限名（路径不在鉴权表内时为 null）
    pub required_permission: Option<String>,
    /// 该 Key 拥有的权限
    pub permissions: Vec<String>,
}

/// 被调试 Key 的展示信息。
#[derive(Debug, Serialize, ToSchema)]
pub struct DebugKeyView {
    pub id: String,
    pub name: String,
    pub prefix: String,
    pub subject_id: String,
    pub revoked: bool,
    pub expired: bool,
    pub expires_at: Option<i64>,
    pub last_used_at: Option<i64>,
}

fn check(name: &str, ok: bool, detail: impl Into<String>) -> DebugCheck {
    DebugCheck {
        name: name.to_string(),
        ok,
        detail: detail.into(),
    }
}

/// 从 target 里拆出 `(bot_id, chat_id)`。
fn split_target(target: &str) -> Option<(&str, &str)> {
    let (bot, rest) = target.split_once(':')?;
    let chat = rest.split(':').next().unwrap_or_default();
    if bot.is_empty() || chat.is_empty() {
        return None;
    }
    Some((bot, chat))
}

/// POST /api/v1/api-keys/{id}/debug — 模拟该 Key 的一次请求（无副作用）
#[utoipa::path(
    post,
    path = "/api/v1/api-keys/{id}/debug",
    tag = "API Keys",
    params(("id" = String, Path, description = "API key id")),
    request_body = DebugRequest,
    responses(
        (status = 200, body = DebugResponse),
        (status = 404, description = "API key not found"),
    )
)]
pub async fn debug_api_key(
    State(state): State<AppState>,
    Extension(actor): Extension<easybot_core::auth::AuthInfo>,
    Path(id): Path<String>,
    Json(request): Json<DebugRequest>,
) -> Result<Json<DebugResponse>, ApiError> {
    // 只有能管理 API Key 的主体能调试别人/自己的 Key（中间件已按路径校验，
    // 这里再显式判一次：调试会暴露「某个 Key 拥有哪些权限」这类元信息）。
    easybot_core::auth::permissions::require_permission(
        &actor,
        easybot_core::auth::permissions::Permission::ApiKeysManage,
    )
    .map_err(ApiError)?;

    let key = state
        .auth_manager
        .find_key_info(&id)
        .await
        .map_err(|error| ApiError(GatewayError::StorageError(error)))?
        .ok_or_else(|| ApiError(GatewayError::NotFound(format!("api key '{id}' not found"))))?;

    let now = chrono::Utc::now().timestamp_millis();
    let expired = key.expires_at.is_some_and(|expires| expires <= now);
    let mut checks = Vec::new();

    // 1) Key 状态
    checks.push(if key.revoked {
        check("key.status", false, "该 Key 已吊销，任何请求都会 401")
    } else {
        check("key.status", true, "Key 处于有效状态")
    });

    // 2) 过期
    match key.expires_at {
        None => checks.push(check("key.expiry", true, "永不过期")),
        Some(expires) if expired => checks.push(check(
            "key.expiry",
            false,
            format!("已于 {} 过期", format_ms(expires)),
        )),
        Some(expires) => checks.push(check(
            "key.expiry",
            true,
            format!("有效期至 {}", format_ms(expires)),
        )),
    }

    // 3) 接口权限（与真实鉴权同一张表）
    let method = request
        .method
        .as_deref()
        .unwrap_or("GET")
        .to_ascii_uppercase();
    let path = request.path.as_deref().unwrap_or("/api/v1/health");
    let route_path = path.strip_prefix("/api/v1").unwrap_or(path);
    let parsed_method = Method::from_bytes(method.as_bytes()).unwrap_or(Method::GET);
    let required = crate::server::required_permission(&parsed_method, route_path);
    if let Some(permission) = required {
        let name = easybot_core::auth::permissions::permission_canonical_name(permission);
        // 权限名比对不区分大小写、忽略分隔符（与 require_permission 一致）
        let target_name: String = name
            .chars()
            .filter(|c| c.is_ascii_alphanumeric())
            .map(|c| c.to_ascii_lowercase())
            .collect();
        let has_wildcard = key.permissions.iter().any(|item| item == "*");
        let has_permission = has_wildcard
            || key.permissions.iter().any(|item| {
                let normalized: String = item
                    .chars()
                    .filter(|c| c.is_ascii_alphanumeric())
                    .map(|c| c.to_ascii_lowercase())
                    .collect();
                normalized == target_name
            });
        checks.push(if has_permission {
            check(
                "permission",
                true,
                format!("{method} {route_path} 需要 '{name}'，该 Key 具备"),
            )
        } else {
            check(
                "permission",
                false,
                format!("{method} {route_path} 需要 '{name}'，该 Key 不具备（会返回 403）"),
            )
        });
    } else {
        checks.push(check(
            "permission",
            true,
            format!("{method} {route_path} 不在鉴权表内（无需接口权限）"),
        ));
    }

    // 4) Target 授权（可选）
    if let Some(target) = request
        .target
        .as_deref()
        .map(str::trim)
        .filter(|t| !t.is_empty())
    {
        let action = request
            .action
            .as_deref()
            .map(str::to_string)
            .unwrap_or_else(|| target_actions::MESSAGES_SEND.to_string());
        if !target_actions::ALL.contains(&action.as_str()) {
            checks.push(check(
                "target",
                false,
                format!(
                    "未知 target action '{action}'，可选：{}",
                    target_actions::ALL.join(", ")
                ),
            ));
        } else if let Some((bot_id, chat_id)) = split_target(target) {
            // 平台名 + 唯一实例的兼容解析（与 /messages/send 一致，不猜测多实例）
            let resolved = match state.adapter_manager.resolve_target_bot_id(bot_id).await {
                Ok(Some(resolved)) => resolved,
                Ok(None) => {
                    checks.push(check(
                        "target",
                        false,
                        format!("未知 bot 实例 '{bot_id}'（首段必须是 bot id，可用 GET /api/v1/bots 查看）"),
                    ));
                    return Ok(Json(DebugResponse {
                        key: key_view(&key, expired),
                        checks,
                        allowed: false,
                        required_permission: required.map(|p| {
                            easybot_core::auth::permissions::permission_canonical_name(p)
                                .to_string()
                        }),
                        permissions: key.permissions,
                    }));
                }
                Err(message) => {
                    checks.push(check("target", false, message));
                    return Ok(Json(DebugResponse {
                        key: key_view(&key, expired),
                        checks,
                        allowed: false,
                        required_permission: required.map(|p| {
                            easybot_core::auth::permissions::permission_canonical_name(p)
                                .to_string()
                        }),
                        permissions: key.permissions,
                    }));
                }
            };
            let global = key.permissions.iter().any(|item| item == "*");
            match state
                .auth_manager
                .target_authorized(&key.subject_id, &resolved, chat_id, &action)
                .await
            {
                Ok(true) => checks.push(check(
                    "target",
                    true,
                    format!("{resolved}:{chat_id} 已授权 '{action}'"),
                )),
                Ok(false) if global => checks.push(check(
                    "target",
                    true,
                    "该 Key 具备全目标权限（'*'），无需逐条 Target 授权",
                )),
                Ok(false) => checks.push(check(
                    "target",
                    false,
                    format!("{resolved}:{chat_id} 没有 '{action}' 授权（会返回 403）"),
                )),
                Err(error) => checks.push(check("target", false, format!("授权查询失败：{error}"))),
            }
        } else {
            checks.push(check(
                "target",
                false,
                "target 格式应为 `botId:chatId`（首段是 bot 实例 id，不是平台名）",
            ));
        }
    }

    // 5) 配额
    match key.requests_per_minute {
        Some(limit) => checks.push(check(
            "quota",
            true,
            format!("每分钟最多 {limit} 次请求（超出返回 429）"),
        )),
        None => checks.push(check("quota", true, "未设置每分钟配额")),
    }

    let allowed = checks.iter().all(|item| item.ok);
    Ok(Json(DebugResponse {
        key: key_view(&key, expired),
        checks,
        allowed,
        required_permission: required
            .map(|p| easybot_core::auth::permissions::permission_canonical_name(p).to_string()),
        permissions: key.permissions,
    }))
}

fn key_view(key: &easybot_core::auth::ApiKeyInfo, expired: bool) -> DebugKeyView {
    DebugKeyView {
        id: key.id.clone(),
        name: key.name.clone(),
        prefix: key.prefix.clone(),
        subject_id: key.subject_id.clone(),
        revoked: key.revoked,
        expired,
        expires_at: key.expires_at,
        last_used_at: key.last_used_at,
    }
}

fn format_ms(ms: i64) -> String {
    chrono::DateTime::from_timestamp_millis(ms)
        .map(|dt| dt.format("%Y-%m-%d %H:%M").to_string())
        .unwrap_or_else(|| ms.to_string())
}
