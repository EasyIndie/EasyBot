//! API 路由集成测试
//!
//! 使用 create_router() + tower::ServiceExt::oneshot() 进行 HTTP 级测试。
//! 不绑定真实端口，直接测试 axum Router。

use axum::{
    body::Body,
    http::{Request, StatusCode},
};
use http_body_util::BodyExt;
use serde_json::Value;
use tower::ServiceExt;

mod common;

/// 辅助：构造 HTTP 请求
fn build_req(method: &str, path: &str, api_key: Option<&str>, body: Option<&str>) -> Request<Body> {
    let mut builder = Request::builder()
        .method(method)
        .uri(path)
        .header("Content-Type", "application/json");

    if let Some(key) = api_key {
        builder = builder.header("Authorization", format!("Bearer {}", key));
    }

    if let Some(b) = body {
        builder.body(Body::from(b.to_string())).unwrap()
    } else {
        builder.body(Body::empty()).unwrap()
    }
}

/// 发送请求并解析响应为 (StatusCode, JSON Value)
async fn send_request(
    state: easybot_api::AppState,
    method: &str,
    path: &str,
    api_key: Option<&str>,
    body: Option<&str>,
) -> (StatusCode, Value) {
    let app = easybot_api::server::create_router(state);
    let req = build_req(method, path, api_key, body);
    let resp = app.oneshot(req).await.unwrap();
    let status = resp.status();
    let body_bytes = resp.into_body().collect().await.unwrap().to_bytes();
    let json: Value = serde_json::from_slice(&body_bytes).unwrap_or(Value::Null);
    (status, json)
}

/// 辅助：GET 请求
async fn get(state: easybot_api::AppState, path: &str, key: Option<&str>) -> (StatusCode, Value) {
    send_request(state, "GET", path, key, None).await
}

/// 辅助：POST 请求
async fn post(
    state: easybot_api::AppState,
    path: &str,
    key: Option<&str>,
    body: Option<&str>,
) -> (StatusCode, Value) {
    send_request(state, "POST", path, key, body).await
}

// ── 健康检查（公共路由，无需认证）──

#[tokio::test]
async fn test_health_returns_ok() {
    let (state, _key) = common::test_app_state().await;
    let (status, json) = get(state, "/api/v1/health", None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(json["status"], "degraded");
    assert_eq!(json["adapters"]["total"], 0);
    assert_eq!(json["adapters"]["connected"], 0);
    assert_eq!(json["sessions"]["active"], 0);
    assert!(json["version"].is_string());
}

#[tokio::test]
async fn test_health_snapshot() {
    let (state, _key) = common::test_app_state().await;
    let (_, mut json) = get(state, "/api/v1/health", None).await;
    // uptime 是动态值，固定为 0 后比对其余字段
    json["uptime"] = Value::Number(0.into());
    insta::assert_json_snapshot!("health_response", json);
}

#[tokio::test]
async fn test_health_no_auth_needed() {
    let (state, _key) = common::test_app_state().await;
    let (status, _) = get(state, "/api/v1/health", None).await;
    assert_eq!(status, StatusCode::OK);
}

// ── 版本更新检查 ──

#[tokio::test]
async fn test_update_check_returns_structure() {
    let (state, key) = common::test_app_state().await;
    let (status, json) = get(state, "/api/v1/system/update-check", Some(&key)).await;

    // 即使 GitHub API 不可达，也应返回 200 并包含版本信息
    assert_eq!(status, StatusCode::OK);
    assert_eq!(json["current_version"], "0.0.57");
    assert!(json["schema_version"].is_number());
    assert!(json["update_available"].is_boolean());
    assert!(json["requires_db_migration"].is_boolean());
}

#[tokio::test]
async fn test_admin_login_rejects_oversized_body_before_json_allocation() {
    let (state, _) = common::test_app_state().await;
    let body = format!(r#"{{"password":"{}"}}"#, "x".repeat(8 * 1024));
    let (status, _) = send_request(state, "POST", "/admin/login", None, Some(&body)).await;
    assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE);
}

#[tokio::test]
async fn test_api_key_creation_rejects_oversized_body_before_json_allocation() {
    let (state, key) = common::test_app_state().await;
    let body = format!(
        r#"{{"name":"customer","permissions":["{}"]}}"#,
        "x".repeat(64 * 1024)
    );
    let (status, _) =
        send_request(state, "POST", "/api/v1/api-keys", Some(&key), Some(&body)).await;
    assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE);
}

#[tokio::test]
async fn test_audit_query_rejects_limits_outside_documented_contract() {
    let (state, key) = common::test_app_state().await;
    for limit in ["0", "1001"] {
        let (status, json) = get(
            state.clone(),
            &format!("/api/v1/audit-events?limit={limit}"),
            Some(&key),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{json}");
        assert_eq!(json["error"]["code"], "INVALID_REQUEST");
    }
}

#[tokio::test]
async fn test_api_key_history_query_rejects_unbounded_pagination() {
    let (state, key) = common::test_app_state().await;
    for query in ["limit=0", "limit=1001", "offset=10000001"] {
        let (status, json) = get(
            state.clone(),
            &format!("/api/v1/api-keys?{query}"),
            Some(&key),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{json}");
    }
}

// ── 认证测试 ──

#[tokio::test]
async fn test_protected_route_returns_401_without_key() {
    let (state, _) = common::test_app_state().await;
    let (status, json) = get(state, "/api/v1/bots", None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert!(
        json["error"]["message"].is_string()
            || json["message"].is_string()
            || json["error_code"].is_string(),
        "Expected error message in response, got: {:#?}",
        json
    );
}

#[tokio::test]
async fn test_protected_route_returns_401_with_invalid_key() {
    let (state, _) = common::test_app_state().await;
    let (status, _) = send_request(state, "GET", "/api/v1/bots", Some("invalid-key"), None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

// ── 适配器路由 ──

#[tokio::test]
async fn test_list_bots_with_valid_key_and_platform_types() {
    let (state, key) = common::test_app_state().await;
    let (status, json) = get(state.clone(), "/api/v1/bots", Some(&key)).await;
    assert_eq!(status, StatusCode::OK);
    assert!(json["bots"].is_array(), "bots should be an array");

    // 已注册类型（新建 bot 的下拉数据源）
    let (status, json) = get(state, "/api/v1/bots/platforms", Some(&key)).await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        json["types"].is_array(),
        "platform types should be an array"
    );
}

#[tokio::test]
async fn test_adapter_status_nonexistent_returns_404() {
    let (state, key) = common::test_app_state().await;
    let (status, _) = get(state, "/api/v1/adapters/nonexistent/status", Some(&key)).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

// ── 会话路由 ──

#[tokio::test]
async fn test_list_sessions_empty() {
    let (state, key) = common::test_app_state().await;
    let (status, json) = get(state, "/api/v1/sessions", Some(&key)).await;
    assert_eq!(status, StatusCode::OK);
    // 空会话列表
    assert!(json["sessions"].is_array() || json.is_array());
}

#[tokio::test]
async fn test_get_nonexistent_session() {
    let (state, key) = common::test_app_state().await;
    let (status, _) = get(state, "/api/v1/sessions/tg:nonexistent", Some(&key)).await;
    // 可以是 404 或 200 with null
    assert!(
        status == StatusCode::OK || status == StatusCode::NOT_FOUND,
        "expected 200 or 404, got {}",
        status
    );
}

// ── 消息路由 ──

#[tokio::test]
async fn test_send_message_with_invalid_target() {
    let (state, key) = common::test_app_state().await;
    let body = r#"{"target": "", "text": "hello"}"#;
    let (status, _) = post(state, "/api/v1/messages/send", Some(&key), Some(body)).await;
    // 空 target 应该返回客户端错误
    assert!(
        status.is_client_error(),
        "expected client error, got {}",
        status
    );
}

#[tokio::test]
async fn test_message_history_empty() {
    let (state, key) = common::test_app_state().await;
    let (status, json) = get(
        state,
        "/api/v1/messages?platform=telegram&chat_id=empty",
        Some(&key),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(json["messages"].is_array() || json.is_array());
}

#[tokio::test]
async fn test_message_history_rejects_unbounded_limit() {
    let (state, key) = common::test_app_state().await;
    let (status, _) = get(
        state,
        "/api/v1/messages?limit=18446744073709551615",
        Some(&key),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}

// ── 聊天路由 ──

#[tokio::test]
async fn test_list_chats_empty() {
    let (state, key) = common::test_app_state().await;
    let (status, _) = get(state, "/api/v1/chats/telegram", Some(&key)).await;
    assert!(status.is_success() || status == StatusCode::NOT_FOUND);
}

// ── 配置路由 ──

#[tokio::test]
async fn test_get_config() {
    let (state, key) = common::test_app_state().await;
    let (status, json) = get(state, "/api/v1/config", Some(&key)).await;
    assert_eq!(status, StatusCode::OK);
    assert!(json["server"].is_object() || json["api"].is_object() || json.as_object().is_some());
}

#[tokio::test]
async fn test_config_update_rejects_non_object_body() {
    let (state, key) = common::test_app_state().await;
    let (status, _) = send_request(state, "PUT", "/api/v1/config", Some(&key), Some("[]")).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn test_valid_config_update_requires_reviewed_restart() {
    let (state, key) = common::test_app_state().await;
    let (status, body) = send_request(
        state,
        "PUT",
        "/api/v1/config",
        Some(&key),
        Some(r#"{"logging":{"level":"warn"}}"#),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
}

#[tokio::test]
async fn test_config_update_rejects_body_before_large_json_allocation() {
    let (state, key) = common::test_app_state().await;
    let body = format!(r#"{{"logging":{{"level":"{}"}}}}"#, "x".repeat(300 * 1024));
    let (status, _) = send_request(state, "PUT", "/api/v1/config", Some(&key), Some(&body)).await;
    assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE);
}

#[tokio::test]
async fn test_log_query_rejects_unbounded_inputs() {
    let (state, key) = common::test_app_state().await;
    let (status, _) = get(state, "/api/v1/logs?limit=501", Some(&key)).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}

// ── 404 测试 ──

#[tokio::test]
async fn test_unknown_route_returns_404() {
    let (state, key) = common::test_app_state().await;
    let (status, _) = get(state, "/api/v1/unknown-route-xyz", Some(&key)).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

// ── 插件路由（plugin-system 特性）──

/// 权限中间件 + 路由登记验证：
/// - 无 plugins 权限 → 403
/// - 仅 pluginsread → GET 通过（handler 因未注入 PluginManager 返回 400）
/// - 安装需要 PluginsManage（pluginsread 不足 → 403）
#[cfg(feature = "plugin-system")]
#[tokio::test]
async fn test_plugins_routes_enforce_permissions() {
    let (state, admin_key) = common::test_app_state().await;
    let (_, reader_key) = state
        .auth_manager
        .create_key("plugin-reader", vec!["pluginsread".into()], None)
        .await
        .unwrap();

    // 仅 pluginsread：GET 通过权限检查，handler 因未注入管理器返回 400
    let (status, json) = get(state.clone(), "/api/v1/plugins", Some(&reader_key)).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(json["error"]["code"], "INVALID_REQUEST");

    // 无插件权限的 key：403
    let (_, no_perm_key) = state
        .auth_manager
        .create_key("no-plugin-perm", vec!["messagesread".into()], None)
        .await
        .unwrap();
    let (status, _) = get(state.clone(), "/api/v1/plugins", Some(&no_perm_key)).await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    // 安装需要 PluginsManage：pluginsread 不足 → 403
    let (status, _) = post(
        state.clone(),
        "/api/v1/plugins/install",
        Some(&reader_key),
        Some(r#"{"name":"slack"}"#),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    // 管理员（*）可到达安装 handler（未注入管理器 → 400）
    let (status, json) = post(
        state,
        "/api/v1/plugins/install",
        Some(&admin_key),
        Some(r#"{"name":"slack"}"#),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(json["error"]["code"], "INVALID_REQUEST");
}

// ── 规则包 API（E13 / B2）──

#[tokio::test]
async fn test_rules_endpoints_require_auth() {
    let (state, _key) = common::test_app_state().await;
    let (status, _) = get(state.clone(), "/api/v1/rules", None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let (status, _) = get(state.clone(), "/api/v1/rules/hits", None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let (status, _) = post(state, "/api/v1/rules/reload", None, None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn test_rules_disabled_by_default() {
    let (state, key) = common::test_app_state().await;
    let (status, json) = get(state.clone(), "/api/v1/rules", Some(&key)).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(json["enabled"], false);
    assert_eq!(json["packs"].as_array().unwrap().len(), 0);
    let (status, json) = get(state, "/api/v1/rules/hits", Some(&key)).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(json["hits"].as_array().unwrap().len(), 0);
}

#[tokio::test]
async fn test_rules_list_hits_and_reload_with_engine() {
    let (mut state, key) = common::test_app_state().await;
    let root = std::env::temp_dir().join(format!(
        "eb-api-rules-{}-{}",
        std::process::id(),
        uuid::Uuid::new_v4()
    ));
    // 隔离基目录：RulesEngine 会扫描 rules_dir 父目录下的 kind: rules 插件包（避免并行测试在系统临时目录里留下的规则包被误加载）
    let dir = root.join("rules");
    let pack_dir = dir.join("audit/rules");
    std::fs::create_dir_all(&pack_dir).unwrap();
    std::fs::write(
        pack_dir.join("audit.yaml"),
        r#"
name: audit
version: 1.0.0
rulesSchemaVersion: 1
mode: observe
rules:
  - id: log-all
    on: inbound
    actions:
      - type: log
        message: "saw {text}"
"#,
    )
    .unwrap();
    let engine = std::sync::Arc::new(easybot_core::rules::RulesEngine::new(&dir));
    engine.load_now();
    // 写入一条命中
    engine.run_observe(&easybot_core::types::event::GatewayEvent::new(
        easybot_core::types::event::event_types::MESSAGE_INBOUND,
        "test",
        serde_json::json!({"text": "hi", "chat_id": "c1"}),
    ));
    state.rules_engine = Some(engine);

    let (status, json) = get(state.clone(), "/api/v1/rules", Some(&key)).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(json["enabled"], true);
    assert_eq!(json["packs"][0]["name"], "audit");
    assert_eq!(json["packs"][0]["mode"], "observe");

    let (status, json) = get(
        state.clone(),
        "/api/v1/rules/hits?limit=10&pack=audit",
        Some(&key),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(json["hits"][0]["pack"], "audit");
    assert_eq!(json["hits"][0]["outcome"], "applied");

    // 不匹配的 pack 过滤 → 空
    let (status, json) = get(state.clone(), "/api/v1/rules/hits?pack=nope", Some(&key)).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(json["hits"].as_array().unwrap().len(), 0);

    // 重载
    let (status, json) = post(state, "/api/v1/rules/reload", Some(&key), None).await;
    assert_eq!(status, StatusCode::OK);
    assert!(json["generation"].as_u64().unwrap() >= 2);

    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(feature = "plugin-system")]
#[tokio::test]
async fn test_plugins_check_update_requires_plugin_system() {
    let (state, key) = common::test_app_state().await;
    // 未注入 plugin_manager → 明确错误（不是 panic）
    let (status, _) = post(state, "/api/v1/plugins/check-update", Some(&key), None).await;
    assert!(
        status == StatusCode::BAD_REQUEST || status == StatusCode::NOT_FOUND,
        "unexpected status {status}"
    );
}

// ── 撤销列表 API（#279）──

#[tokio::test]
async fn test_plugin_revocations_require_auth() {
    let (state, _key) = common::test_app_state().await;
    let (status, _) = get(state.clone(), "/api/v1/plugins/revocations", None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let (status, _) = post(state, "/api/v1/plugins/revocations/refresh", None, None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

#[cfg(feature = "plugin-system")]
#[tokio::test]
async fn test_plugin_revocations_without_manager_is_error() {
    let (state, key) = common::test_app_state().await;
    let (status, _) = get(state.clone(), "/api/v1/plugins/revocations", Some(&key)).await;
    assert!(
        status == StatusCode::BAD_REQUEST || status == StatusCode::NOT_FOUND,
        "unexpected status {status}"
    );
    let (status, _) = post(
        state,
        "/api/v1/plugins/revocations/refresh",
        Some(&key),
        None,
    )
    .await;
    assert!(
        status == StatusCode::BAD_REQUEST || status == StatusCode::NOT_FOUND,
        "unexpected status {status}"
    );
}

#[tokio::test]
async fn test_structured_api_error_exposes_code_message_key_and_params() {
    let (state, key) = common::test_app_state().await;

    // 1) 空 name → 400 + 稳定 code + details.messageKey
    let (status, json) = send_request(
        state.clone(),
        "POST",
        "/api/v1/api-keys",
        Some(&key),
        Some(r#"{"name":"","permissions":[]}"#),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{json}");
    assert_eq!(json["error"]["code"], "API_KEY_NAME_EMPTY");
    assert_eq!(json["error"]["details"]["messageKey"], "api_key_name_empty");
    // 英文 fallback message 仍保留（兼容旧客户端）
    assert!(json["error"]["message"].as_str().unwrap().contains("name"));

    // 2) 未知权限 → code + params.permission
    let (status, json) = send_request(
        state,
        "POST",
        "/api/v1/api-keys",
        Some(&key),
        Some(r#"{"name":"demo","permissions":["bogus"]}"#),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{json}");
    assert_eq!(json["error"]["code"], "API_KEY_PERMISSION_UNKNOWN");
    assert_eq!(
        json["error"]["details"]["messageKey"],
        "api_key_permission_unknown"
    );
    assert_eq!(json["error"]["details"]["params"]["permission"], "bogus");
}

#[tokio::test]
async fn test_api_key_role_template_create_list_rotate_and_errors() {
    let (state, key) = common::test_app_state().await;

    // 1) /api-key-types 暴露内置角色模板
    let (status, types) = get(state.clone(), "/api/v1/api-keys/types", Some(&key)).await;
    assert_eq!(status, StatusCode::OK, "{types}");
    let roles = types["roles"].as_array().expect("roles array");
    assert!(roles.iter().any(|r| r["name"] == "viewer"));
    assert!(roles.iter().any(|r| r["name"] == "admin"));

    // 2) role 创建：权限按角色展开，role 持久化并可回显
    let (status, created) = send_request(
        state.clone(),
        "POST",
        "/api/v1/api-keys",
        Some(&key),
        Some(r#"{"name":"viewer-key","role":"viewer"}"#),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{created}");
    let expected = easybot_core::auth::roles::role_permissions("viewer").unwrap();
    let got: Vec<String> = created["permissions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap().to_string())
        .collect();
    assert_eq!(got, expected);
    assert_eq!(created["role"], "viewer");

    let (_, list) = get(state.clone(), "/api/v1/api-keys?limit=1000", Some(&key)).await;
    let listed = list
        .as_array()
        .unwrap()
        .iter()
        .find(|k| k["id"] == created["id"])
        .expect("created key listed");
    assert_eq!(listed["role"], "viewer");

    // 3) 轮换保留 role / subject_id
    let expires = chrono::Utc::now().timestamp_millis() + 86_400_000;
    let (status, rotated) = send_request(
        state.clone(),
        "POST",
        &format!(
            "/api/v1/api-keys/{}/rotate",
            created["id"].as_str().unwrap()
        ),
        Some(&key),
        Some(&format!(r#"{{"expires_at":{expires}}}"#)),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{rotated}");
    assert_eq!(rotated["role"], "viewer");
    assert_eq!(rotated["subject_id"], created["subject_id"]);
    assert_eq!(rotated["permissions"], created["permissions"]);

    // 4) role 与 permissions 互斥 → 400 + details
    let (status, json) = send_request(
        state.clone(),
        "POST",
        "/api/v1/api-keys",
        Some(&key),
        Some(r#"{"name":"conflict","role":"viewer","permissions":["messagesread"]}"#),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(json["error"]["code"], "API_KEY_ROLE_CONFLICT");
    assert_eq!(
        json["error"]["details"]["messageKey"],
        "api_key_role_conflict"
    );
    assert_eq!(json["error"]["details"]["params"]["role"], "viewer");

    // 5) 未知角色 → 400 + allowed 列表
    let (status, json) = send_request(
        state,
        "POST",
        "/api/v1/api-keys",
        Some(&key),
        Some(r#"{"name":"bad-role","role":"root"}"#),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(json["error"]["code"], "API_KEY_ROLE_UNKNOWN");
    assert_eq!(
        json["error"]["details"]["messageKey"],
        "api_key_role_unknown"
    );
    assert_eq!(json["error"]["details"]["params"]["role"], "root");
    assert!(
        json["error"]["details"]["params"]["allowed"]
            .as_array()
            .unwrap()
            .iter()
            .any(|v| v == "admin")
    );
}
