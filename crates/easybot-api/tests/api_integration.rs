//! API 路由层集成测试
//!
//! 启动 axum 测试服务器，通过 HTTP 请求验证所有路由端点的请求/响应流程。
//! 使用真实 AppState（内存 SQLite、空适配器管理器），覆盖：
//! - 公共路由（无需认证：/health）
//! - 受保护路由（需 Bearer Token：适配器、消息、会话等）
//! - 认证/鉴权流程
//! - 输入验证（非法参数、边界值）
//! - 错误路径（平台不存在、目标格式错误等）

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use easybot_core::storage::{MessageFilter, MessageRole, OutboundDelivery, StoredMessage};
use serde_json::Value;
use sha2::{Digest, Sha256};

mod common;

/// URL 辅助函数：拼接 base URL 和路径
fn url(base: &SocketAddr, path: &str) -> String {
    format!("http://{}{}", base, path)
}

/// 启动测试服务器，返回 (state, api_key, addr)
async fn test_server() -> (easybot_api::AppState, String, SocketAddr) {
    let (state, key) = common::test_app_state().await;
    let router = easybot_api::server::create_router(state.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("Failed to bind test server");
    let addr = listener.local_addr().unwrap();

    tokio::spawn(async move {
        axum::serve(listener, router).await.unwrap();
    });

    // 等待服务器就绪
    tokio::time::sleep(Duration::from_millis(50)).await;

    (state, key, addr)
}

async fn test_server_with_metrics() -> (easybot_api::AppState, String, SocketAddr) {
    let (mut state, key) = common::test_app_state().await;
    state.metrics = Some(Arc::new(easybot_api::metrics::MetricsRegistry::new()));
    let router = easybot_api::server::create_router(state.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    tokio::time::sleep(Duration::from_millis(50)).await;
    (state, key, addr)
}

/// 测试服务器：API 文档按**默认（安全）**配置——`openapi_public=false`、
/// `probe_details=false`，用于验证 #240 的收敛行为。
async fn test_server_secure_defaults() -> (easybot_api::AppState, String, SocketAddr) {
    let (mut state, key) = common::test_app_state().await;
    let mut config = (*state.config).clone();
    config.api.openapi_public = false;
    config.api.probe_details = false;
    state.config = Arc::new(config);
    let router = easybot_api::server::create_router(state.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    tokio::time::sleep(Duration::from_millis(50)).await;
    (state, key, addr)
}

/// #242：页面的 CSP 必须是 nonce 模式，且**头部 nonce 与 HTML 里的 nonce 一致**。
///
/// 这条断言守的是「收紧 CSP 但不能把自己锁死」：去掉 `'unsafe-inline'` 后，
/// 只要 handler 忘了 stamp，所有脚本都会被浏览器拒绝执行（页面看起来像挂了）。
#[tokio::test]
async fn admin_page_csp_uses_matching_nonce() {
    let (_state, _key, addr) = test_server().await;

    let resp = client().get(url(&addr, "/admin")).send().await.unwrap();
    assert_eq!(resp.status(), 200);

    let csp = resp
        .headers()
        .get("content-security-policy")
        .expect("CSP header must be present")
        .to_str()
        .unwrap()
        .to_string();
    let script_src = csp
        .split(';')
        .map(str::trim)
        .find(|directive| directive.starts_with("script-src"))
        .expect("script-src directive must exist");
    assert!(
        !script_src.contains("unsafe-inline"),
        "script-src must not allow inline scripts: {script_src}"
    );
    assert!(
        !script_src.contains("http://") && !script_src.contains("https://"),
        "script-src must not allowlist external hosts: {script_src}"
    );
    let nonce = script_src
        .split_whitespace()
        .find_map(|token| token.strip_prefix("'nonce-"))
        .and_then(|rest| rest.strip_suffix('\''))
        .expect("script-src must carry a nonce");

    let body = resp.text().await.unwrap();
    assert!(
        !body.contains("__CSP_NONCE__"),
        "served HTML still contains the nonce placeholder (handler forgot to stamp)"
    );
    assert!(
        body.contains(&format!(r#"<script nonce="{nonce}">"#)),
        "every inline <script> must carry the response nonce"
    );
    // 内联事件属性会被 nonce CSP 拒绝执行，页面里不应再出现
    assert!(
        !body.contains(" onclick=") && !body.contains(" oninput="),
        "inline event handler attributes are blocked by CSP and must be gone"
    );
}

#[tokio::test]
async fn security_defaults_hide_openapi_and_probe_details() {
    let (_state, key, addr) = test_server_secure_defaults().await;

    // 1) 匿名访问规格：401（不泄漏任何 schema）
    let anon = client()
        .get(url(&addr, "/openapi.json"))
        .send()
        .await
        .unwrap();
    assert_eq!(
        anon.status(),
        401,
        "anonymous /openapi.json must be rejected by default"
    );

    // 2) 带 api-key 仍可拿到规格（自动化工具/契约测试需要）
    let authed: Value = authed_client(&key)
        .get(url(&addr, "/openapi.json"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(
        authed["paths"].get("/api/v1/bots").is_some(),
        "authenticated spec must contain the routes"
    );

    // 3) `/swagger` 不再挂 Swagger UI（它的外链脚本没有 nonce，与 CSP 不兼容，
    //    加载出来只会白屏）。现在固定返回一页说明，指引到管理后台的「API 文档」，
    //    并且**不含任何 swagger-ui 资源引用**。
    let swagger = client().get(url(&addr, "/swagger")).send().await.unwrap();
    assert_eq!(
        swagger.status(),
        200,
        "/swagger must serve an explanation page"
    );
    let swagger_body = swagger.text().await.unwrap();
    assert!(
        !swagger_body.contains("swagger-ui"),
        "no Swagger UI assets may be referenced (CSP blocks them): {swagger_body}"
    );
    assert!(
        swagger_body.contains("/admin") && swagger_body.contains("API 文档"),
        "explanation page must point at the admin API-docs tab, got: {swagger_body}"
    );

    // 首页 = 管理后台登录页：未登录时给登录门面，且文档入口在页面内（不再有落地页）
    let home = client().get(url(&addr, "/")).send().await.unwrap();
    assert_eq!(home.status(), 200, "home page must be served");
    let home_html = home.text().await.unwrap();
    for (needle, why) in [
        ("login-overlay", "首页应当是登录门面"),
        ("login-hero", "登录门面需要 hero 区（logo + 标题 + 副标题）"),
        ("login-tagline", "登录门面需要副标题"),
        ("login-password", "登录门面需要密码输入框"),
        ("login-foot", "登录门面需要页脚（版本 / 仓库）"),
    ] {
        assert!(
            home_html.contains(needle),
            "home page missing {needle}: {why}"
        );
    }
    assert!(
        !home_html.contains("href=\"/swagger\""),
        "home page must not link to the retired /swagger"
    );
    assert!(
        !home_html.contains("login-foot\"><a href=\"/docs\""),
        "登录门面不应放文档入口（文档入口在管理后台 header）"
    );
    assert!(
        !home_html.contains("__SWAGGER_CARD__") && !home_html.contains("__LOGO__"),
        "no template placeholders may leak into the response"
    );
    assert!(
        !home_html.contains("swagger-ui"),
        "no Swagger UI assets may be referenced (CSP blocks them)"
    );

    // 4) 公共探针不泄漏版本号与 uptime
    let live: Value = client()
        .get(url(&addr, "/api/v1/live"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(live["status"], "alive");
    assert!(
        live.get("version").is_none(),
        "version must not leak by default: {live}"
    );
    assert!(
        live.get("uptime").is_none(),
        "uptime must not leak by default: {live}"
    );
}

#[tokio::test]
async fn openapi_public_opt_in_restores_public_spec() {
    // 测试夹具显式开启（本地开发语义）：规格与 Swagger UI 都可用
    let (_state, _key, addr) = test_server().await;
    let resp = client()
        .get(url(&addr, "/openapi.json"))
        .send()
        .await
        .expect("public openapi.json when opted in");
    assert_eq!(resp.status(), 200);

    let swagger = client().get(url(&addr, "/swagger")).send().await.unwrap();
    assert_eq!(swagger.status(), 200, "swagger UI mounted when opted in");

    // 4) probe_details=true 时版本号可见（内网监控场景）
    let live: Value = client()
        .get(url(&addr, "/api/v1/live"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(live["status"], "alive");
    assert!(
        live.get("version").is_some(),
        "probe_details=true exposes version"
    );
}

/// 与 `test_server` 相同，但把消息存储标记为内存回退（非持久化）。
async fn test_server_with_ephemeral_storage() -> (easybot_api::AppState, String, SocketAddr) {
    let (mut state, key) = common::test_app_state().await;
    state.storage_ephemeral = true;
    let router = easybot_api::server::create_router(state.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    tokio::time::sleep(Duration::from_millis(50)).await;
    (state, key, addr)
}

/// 带 Bearer Token 认证的 HTTP 客户端
fn authed_client(key: &str) -> reqwest::Client {
    let mut headers = reqwest::header::HeaderMap::new();
    headers.insert(
        reqwest::header::AUTHORIZATION,
        format!("Bearer {}", key).parse().unwrap(),
    );
    reqwest::Client::builder()
        .default_headers(headers)
        .build()
        .unwrap()
}

/// 无认证的 HTTP 客户端
fn client() -> reqwest::Client {
    reqwest::Client::new()
}

#[tokio::test]
async fn test_target_grants_are_managed_by_subject_and_enforced_on_send() {
    let (state, admin_key, addr) = test_server().await;
    let (_, customer_key) = state
        .auth_manager
        .create_key(
            "isolated-customer",
            vec![
                "messagessend".into(),
                "messagesread".into(),
                "sessionsread".into(),
                "adaptersread".into(),
            ],
            None,
        )
        .await
        .unwrap();
    let customer = state
        .auth_manager
        .authenticate(&customer_key)
        .await
        .unwrap();
    let admin = authed_client(&admin_key);
    let created = admin
        .post(url(
            &addr,
            &format!("/api/v1/subjects/{}/target-grants", customer.subject_id),
        ))
        .json(&serde_json::json!({
            "platform":"qq",
            "chat_id":"group-a",
            "actions":["messages:send", "messages:read", "sessions:read"]
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(created.status(), 200);

    let allowed_target_without_adapter = authed_client(&customer_key)
        .post(url(&addr, "/api/v1/messages/send"))
        .json(&serde_json::json!({"target":"qq:group-a","text":"allowed"}))
        .send()
        .await
        .unwrap();
    assert_ne!(allowed_target_without_adapter.status(), 403);

    let forbidden = authed_client(&customer_key)
        .post(url(&addr, "/api/v1/messages/send"))
        .json(&serde_json::json!({"target":"qq:group-b","text":"secret"}))
        .send()
        .await
        .unwrap();
    assert_eq!(forbidden.status(), 403);

    let forbidden_history = authed_client(&customer_key)
        .get(url(&addr, "/api/v1/messages?platform=qq&chat_id=group-b"))
        .send()
        .await
        .unwrap();
    assert_eq!(forbidden_history.status(), 403);

    let forbidden_chat = authed_client(&customer_key)
        .get(url(&addr, "/api/v1/chats/qq/group-b"))
        .send()
        .await
        .unwrap();
    assert_eq!(forbidden_chat.status(), 403);
}

#[tokio::test]
async fn test_delivery_journal_query_and_manual_reconciliation_are_audited() {
    let (state, key, addr) = test_server().await;
    let actor = state.auth_manager.authenticate(&key).await.unwrap();
    state
        .message_store
        .prepare_outbound_delivery(&OutboundDelivery {
            id: "pending-delivery-api-test".into(),
            actor_id: actor.id.clone(),
            idempotency_key: Some("customer-operation-123".into()),
            platform: "telegram".into(),
            bot_id: "telegram".into(),
            chat_id: "customer-chat".into(),
            request_json: serde_json::json!({"text": "uncertain delivery"}),
            created_at: chrono::Utc::now().timestamp_millis(),
        })
        .await
        .unwrap();

    let http = authed_client(&key);
    let before: Value = http
        .get(url(&addr, "/api/v1/messages/deliveries"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(before["deliveries"][0]["state"], "pending");

    let response = http
        .post(url(
            &addr,
            "/api/v1/messages/deliveries/pending-delivery-api-test/reconcile",
        ))
        .json(&serde_json::json!({
            "resolution": "succeeded",
            "evidence": "Telegram history search found platform message tg-12345"
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 200);

    let duplicate = http
        .post(url(
            &addr,
            "/api/v1/messages/deliveries/pending-delivery-api-test/reconcile",
        ))
        .json(&serde_json::json!({
            "resolution": "failed",
            "evidence": "A second conclusion must never overwrite the first conclusion"
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(duplicate.status(), 409);

    let after: Value = http
        .get(url(&addr, "/api/v1/messages/deliveries"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(after["deliveries"][0]["state"], "succeeded");
    assert_eq!(
        after["deliveries"][0]["reconciliation_evidence"],
        "Telegram history search found platform message tg-12345"
    );
    let audit = state.auth_manager.list_audit_events(10).await;
    assert!(
        audit
            .iter()
            .any(|event| event.action == "message.delivery.reconcile.completed")
    );
}

// ── 公共路由 ──

#[tokio::test]
async fn test_health_endpoint_returns_200() {
    let (_state, _key, addr) = test_server().await;

    let resp = client()
        .get(url(&addr, "/api/v1/health"))
        .send()
        .await
        .expect("Health check request failed");

    assert_eq!(resp.status(), 200, "Health endpoint should return 200");
    assert_eq!(resp.headers()["cache-control"], "no-store, max-age=0");
    assert_eq!(resp.headers()["x-frame-options"], "DENY");
    assert_eq!(resp.headers()["referrer-policy"], "no-referrer");
    assert!(resp.headers().contains_key("content-security-policy"));
    let request_id = resp.headers()["x-request-id"].to_str().unwrap();
    assert!(uuid::Uuid::parse_str(request_id).is_ok());
    let body: Value = resp.json().await.expect("Response should be valid JSON");
    assert_eq!(body["status"], "degraded", "No adapters → degraded");
    assert!(body["version"].is_string(), "Version should be present");
    assert!(body["uptime"].is_number(), "Uptime should be a number");
    assert_eq!(body["adapters"]["total"], 0, "No adapters registered");
    assert_eq!(body["adapters"]["connected"], 0);
}

#[tokio::test]
async fn test_cors_allows_idempotency_and_exposes_commercial_response_headers() {
    let (_state, _key, addr) = test_server().await;
    let preflight = client()
        .request(
            reqwest::Method::OPTIONS,
            url(&addr, "/api/v1/messages/send"),
        )
        .header("Origin", "http://localhost:3000")
        .header("Access-Control-Request-Method", "POST")
        .header(
            "Access-Control-Request-Headers",
            "authorization,content-type,idempotency-key",
        )
        .send()
        .await
        .unwrap();
    assert_eq!(preflight.status(), 200);
    let allowed = preflight.headers()["access-control-allow-headers"]
        .to_str()
        .unwrap()
        .to_ascii_lowercase();
    assert!(allowed.contains("idempotency-key"));

    let response = client()
        .get(url(&addr, "/api/v1/health"))
        .header("Origin", "http://localhost:3000")
        .send()
        .await
        .unwrap();
    let exposed = response.headers()["access-control-expose-headers"]
        .to_str()
        .unwrap()
        .to_ascii_lowercase();
    assert!(exposed.contains("idempotency-replayed"));
    assert!(exposed.contains("x-request-id"));
    assert!(exposed.contains("x-ratelimit-remaining"));
}

#[tokio::test]
async fn test_liveness_and_readiness_are_public_and_distinct() {
    let (_state, _key, addr) = test_server().await;
    let live = client()
        .get(url(&addr, "/api/v1/live"))
        .send()
        .await
        .unwrap();
    assert_eq!(live.status(), 200);
    assert_eq!(live.json::<Value>().await.unwrap()["status"], "alive");

    let ready = client()
        .get(url(&addr, "/api/v1/ready"))
        .send()
        .await
        .unwrap();
    assert_eq!(ready.status(), 200);
    let body = ready.json::<Value>().await.unwrap();
    assert_eq!(body["status"], "ready");
    assert_eq!(body["storage"], "ready");
    assert_eq!(body["message_storage"], "ready");
    assert_eq!(body["metering"], "ready");
    assert_eq!(body["quota"], "ready");
    assert_eq!(body["delivery_journal"], "ready");
    assert_eq!(body["pending_deliveries"], 0);
    assert_eq!(body["stale_pending_deliveries"], 0);
    assert_eq!(body["unpublished_delivery_events"], 0);
}

#[tokio::test]
async fn test_ephemeral_storage_is_reported_as_degraded() {
    let (_state, _key, addr) = test_server_with_ephemeral_storage().await;

    // 内存回退库不得被 readiness 报告为 ready，否则运维无法发现数据未落盘。
    let ready = client()
        .get(url(&addr, "/api/v1/ready"))
        .send()
        .await
        .unwrap();
    assert_eq!(ready.status(), 503, "ephemeral storage must not be ready");
    let body = ready.json::<Value>().await.unwrap();
    assert_eq!(body["status"], "degraded");
    assert_eq!(body["message_storage"], "ephemeral");

    let health = client()
        .get(url(&addr, "/api/v1/health"))
        .send()
        .await
        .unwrap();
    assert_eq!(health.status(), 200);
    assert_eq!(health.json::<Value>().await.unwrap()["status"], "degraded");
}

// ── 认证/鉴权 ──

#[tokio::test]
async fn test_protected_route_requires_auth() {
    let (_state, _key, addr) = test_server().await;

    // 不带 Authorization 头
    let resp = client()
        .get(url(&addr, "/api/v1/bots"))
        .send()
        .await
        .expect("Request failed");

    assert_eq!(resp.status(), 401, "Should require authentication");
}

#[tokio::test]
async fn test_nested_api_routes_enforce_fine_grained_permissions() {
    let (state, _admin_key, addr) = test_server().await;
    let (_, restricted_key) = state
        .auth_manager
        .create_key("adapter-viewer", vec!["adaptersread".into()], None)
        .await
        .unwrap();
    let client = authed_client(&restricted_key);

    assert_eq!(
        client
            .get(url(&addr, "/api/v1/bots"))
            .send()
            .await
            .unwrap()
            .status(),
        200
    );
    for path in [
        "/api/v1/config",
        "/api/v1/sessions",
        "/api/v1/api-keys",
        "/api/v1/logs",
        "/api/v1/system",
    ] {
        assert_eq!(
            client.get(url(&addr, path)).send().await.unwrap().status(),
            403,
            "restricted key unexpectedly accessed {path}"
        );
    }
    assert_eq!(
        client
            .post(url(&addr, "/api/v1/messages/send"))
            .json(&serde_json::json!({"target":"telegram:1","text":"no"}))
            .send()
            .await
            .unwrap()
            .status(),
        403
    );
}

#[tokio::test]
async fn test_api_key_rotation_revokes_old_key_and_preserves_policy() {
    let (state, admin_key, addr) = test_server().await;
    let expires_at = chrono::Utc::now().timestamp_millis() + 24 * 60 * 60 * 1_000;
    let created = authed_client(&admin_key)
        .post(url(&addr, "/api/v1/api-keys"))
        .json(&serde_json::json!({
            "name": "rotating-customer",
            "permissions": ["adaptersread", "messagesread", "messagessend"],
            "requests_per_minute": 4,
            "expires_at": expires_at
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(created.status(), 200);
    let original: Value = created.json().await.unwrap();
    let original_id = original["id"].as_str().unwrap();
    let original_key = original["key"].as_str().unwrap();
    let original_auth = state.auth_manager.authenticate(original_key).await.unwrap();
    for expected_remaining in [3, 2] {
        let response = authed_client(original_key)
            .get(url(&addr, "/api/v1/bots"))
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), 200);
        assert_eq!(
            response.headers()["x-ratelimit-remaining"],
            expected_remaining.to_string()
        );
    }
    state
        .message_store
        .prepare_outbound_delivery(&OutboundDelivery {
            id: "delivery-created-before-rotation".into(),
            actor_id: original_auth.subject_id.clone(),
            idempotency_key: Some("rotation-operation-123".into()),
            platform: "telegram".into(),
            bot_id: "telegram".into(),
            chat_id: "rotating-chat".into(),
            request_json: serde_json::json!({"text": "uncertain before rotation"}),
            created_at: 1,
        })
        .await
        .unwrap();
    state
        .auth_manager
        .reserve_idempotency(
            &original_auth.subject_id,
            "rotation-operation-123",
            "request-hash",
        )
        .await
        .unwrap();

    let replacement_expiry = expires_at + 60_000;
    let rotated = authed_client(&admin_key)
        .post(url(
            &addr,
            &format!("/api/v1/api-keys/{original_id}/rotate"),
        ))
        .json(&serde_json::json!({"expires_at": replacement_expiry}))
        .send()
        .await
        .unwrap();
    assert_eq!(rotated.status(), 200);
    let replacement: Value = rotated.json().await.unwrap();
    assert!(
        replacement["permissions"]
            .as_array()
            .unwrap()
            .iter()
            .any(|permission| permission == "adaptersread")
    );
    assert_eq!(replacement["requests_per_minute"], 4);
    assert_eq!(replacement["expires_at"], replacement_expiry);

    assert_eq!(
        authed_client(original_key)
            .get(url(&addr, "/api/v1/bots"))
            .send()
            .await
            .unwrap()
            .status(),
        401
    );
    let replacement_key = replacement["key"].as_str().unwrap();
    let replacement_auth = state
        .auth_manager
        .authenticate(replacement_key)
        .await
        .unwrap();
    assert_ne!(replacement_auth.id, original_auth.id);
    assert_eq!(replacement_auth.subject_id, original_auth.subject_id);
    let deliveries: Value = authed_client(replacement_key)
        .get(url(&addr, "/api/v1/messages/deliveries"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(
        deliveries["deliveries"][0]["id"],
        "delivery-created-before-rotation"
    );
    let reconciled = authed_client(replacement_key)
        .post(url(
            &addr,
            "/api/v1/messages/deliveries/delivery-created-before-rotation/reconcile",
        ))
        .json(&serde_json::json!({
            "resolution": "failed",
            "evidence": "Platform history confirmed that no message was created"
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(reconciled.status(), 200);
    let replacement_quota = authed_client(replacement_key)
        .get(url(&addr, "/api/v1/bots"))
        .send()
        .await
        .unwrap();
    assert_eq!(replacement_quota.status(), 429);
    assert_eq!(replacement_quota.headers()["x-ratelimit-remaining"], "0");
    assert!(matches!(
        state
            .auth_manager
            .reserve_idempotency(
                &replacement_auth.subject_id,
                "rotation-operation-123",
                "request-hash",
            )
            .await
            .unwrap(),
        easybot_core::auth::IdempotencyReservation::InProgress
    ));
    let audit = state.auth_manager.list_audit_events(20).await;
    assert!(
        audit
            .iter()
            .any(|event| event.action == "api_key.rotation.prepared")
    );
    assert!(audit.iter().any(|event| event.action == "api_key.rotated"));
}

#[tokio::test]
async fn test_admin_login_issues_expiring_memory_session() {
    let (state, _dev_key) = common::test_app_state().await;
    let router = easybot_api::server::create_router(state.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });

    let response = client()
        .post(url(&addr, "/admin/login"))
        .json(&serde_json::json!({"password":"easybot"}))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 200);
    let body: Value = response.json().await.unwrap();
    let auth = state
        .auth_manager
        .authenticate(body["key"].as_str().unwrap())
        .await
        .unwrap();
    assert!(easybot_core::auth::permissions::has_global_target_access(
        &auth
    ));
    let history = authed_client(body["key"].as_str().unwrap())
        .get(url(&addr, "/api/v1/messages?limit=1"))
        .send()
        .await
        .unwrap();
    assert_eq!(history.status(), 200);
    assert!(
        state
            .auth_manager
            .list_keys()
            .await
            .iter()
            .all(|key| key.id != auth.id && key.name != "admin-session")
    );
    let second_login: Value = client()
        .post(url(&addr, "/admin/login"))
        .json(&serde_json::json!({"password":"easybot"}))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_ne!(second_login["key"], body["key"]);
    let inventory: Value = authed_client(second_login["key"].as_str().unwrap())
        .get(url(&addr, "/api/v1/api-keys?limit=100&offset=0"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(
        inventory
            .as_array()
            .unwrap()
            .iter()
            .all(|key| key["name"] != "admin-session")
    );
    assert!(
        state
            .auth_manager
            .list_audit_events(10)
            .await
            .iter()
            .any(|event| event.action == "admin.session.issued")
    );
    let second_session = second_login["key"].as_str().unwrap();
    let logout = authed_client(second_session)
        .post(url(&addr, "/api/v1/admin/logout"))
        .send()
        .await
        .unwrap();
    assert_eq!(logout.status(), 200);
    assert!(
        state
            .auth_manager
            .authenticate(second_session)
            .await
            .is_err()
    );
}

#[tokio::test]
async fn test_invalid_auth_returns_401() {
    let (_state, _key, addr) = test_server().await;

    let resp = client()
        .get(url(&addr, "/api/v1/bots"))
        .header(reqwest::header::AUTHORIZATION, "Bearer invalid-key")
        .send()
        .await
        .expect("Request failed");

    assert_eq!(resp.status(), 401, "Invalid key should be rejected");
}

#[tokio::test]
async fn test_authenticated_requests_are_metered_by_key_id() {
    let (state, key, addr) = test_server_with_metrics().await;
    let key_id = state.auth_manager.list_keys().await[0].id.clone();

    let ok = authed_client(&key)
        .get(url(&addr, "/api/v1/bots"))
        .send()
        .await
        .unwrap();
    assert_eq!(ok.status(), 200);
    let unauthorized = client()
        .get(url(&addr, "/api/v1/bots"))
        .send()
        .await
        .unwrap();
    assert_eq!(unauthorized.status(), 401);

    let rendered = state.metrics.as_ref().unwrap().render();
    assert!(rendered.contains(&format!(
        "api_key_requests_total{{key_id=\"{key_id}\",status_class=\"2xx\"}} 1"
    )));
    assert!(rendered.contains("api_auth_failures_total{reason=\"missing_header\"} 1"));
    assert!(!rendered.contains(&key));

    let (_, metrics_key) = state
        .auth_manager
        .create_key("prometheus", vec!["metricsread".into()], None)
        .await
        .unwrap();
    let metrics_response = authed_client(&metrics_key)
        .get(url(&addr, "/api/v1/metrics"))
        .send()
        .await
        .unwrap();
    assert_eq!(metrics_response.status(), 200);

    let (_, unprivileged_key) = state
        .auth_manager
        .create_key("unprivileged", vec!["adaptersread".into()], None)
        .await
        .unwrap();
    let forbidden = authed_client(&unprivileged_key)
        .get(url(&addr, "/api/v1/metrics"))
        .send()
        .await
        .unwrap();
    assert_eq!(forbidden.status(), 403);
}

#[tokio::test]
async fn test_probe_exclusion_follows_configured_base_path() {
    // `api.base_path` 可配置：探针名单必须跟着配置走，否则改过基础路径的
    // 部署会重新被 healthcheck 污染（日志降噪一直有这个小漏洞）。
    let (mut state, _key) = common::test_app_state().await;
    let mut config = (*state.config).clone();
    config.api.base_path = "/v1".to_string();
    state.config = Arc::new(config);
    state.metrics = Some(Arc::new(easybot_api::metrics::MetricsRegistry::new()));
    let router = easybot_api::server::create_router(state.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    tokio::time::sleep(Duration::from_millis(50)).await;

    let live = client().get(url(&addr, "/v1/live")).send().await.unwrap();
    assert_eq!(live.status(), 200);

    let rendered = state.metrics.as_ref().unwrap().render();
    assert!(
        rendered.contains("probe_requests_total{path=\"/v1/live\",status=\"200\"} 1"),
        "自定义 base_path 下的探针应记到独立指标: {rendered}"
    );
    assert!(
        !rendered.contains("http_requests_total{method=\"GET\",path=\"/v1/live\""),
        "自定义 base_path 下的探针不得计入业务指标: {rendered}"
    );
}

#[tokio::test]
async fn test_admin_session_polls_are_not_billed_as_api_usage() {
    // #247 同类问题：管理后台的页面轮询（日志页 1s / 指标页 10s）用的是登录后
    // 签发的**临时管理会话**（ephemeral key，不在 Key 清单里）。它们既不该进
    // `api_key_requests_total`（per-key 指标），也不该写 `api_usage_*` 用量账本——
    // 否则 `GET /api/v1/usage` 对账会多出一批“不存在的 Key”，每天 86,400 行。
    let (state, _admin_key, addr) = test_server_with_metrics().await;
    let expires_at = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64
        + 60 * 60 * 1_000;
    let (session_id, session_key) = state
        .auth_manager
        .create_ephemeral_key("admin-session", vec!["*".into()], expires_at)
        .await
        .unwrap();

    for path in ["/api/v1/bots", "/api/v1/logs", "/api/v1/metrics"] {
        let response = authed_client(&session_key)
            .get(url(&addr, path))
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), 200, "{path} 应由临时会话访问成功");
    }

    let rendered = state.metrics.as_ref().unwrap().render();
    assert!(
        !rendered.contains(&format!("api_key_requests_total{{key_id=\"{session_id}\"")),
        "临时管理会话不得计入 per-key 指标: {rendered}"
    );

    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64;
    let records = state
        .auth_manager
        .usage_records(0, now + 60_000, None, None, 100, 0)
        .await
        .unwrap();
    assert!(
        records.iter().all(|record| record.key_id != session_id),
        "临时管理会话不得写入用量账本: {records:?}"
    );
}

#[tokio::test]
async fn test_probe_requests_are_metered_separately() {
    // #247：Docker healthcheck（30s）与后台轮询不得计入 `http_requests_total`，
    // 否则真实请求量被压成零头，延迟直方图也被 ~0ms 探针样本稀释。
    let (state, key, addr) = test_server_with_metrics().await;

    let live = client()
        .get(url(&addr, "/api/v1/live"))
        .send()
        .await
        .expect("probe request failed");
    assert_eq!(live.status(), 200);

    // 后台日志页 1s 轮询（全库最频繁的一条）同样只能落在探针指标上。
    let logs = authed_client(&key)
        .get(url(&addr, "/api/v1/logs?since=0&limit=1"))
        .send()
        .await
        .expect("logs polling request failed");
    assert_eq!(logs.status(), 200);

    let business = authed_client(&key)
        .get(url(&addr, "/api/v1/bots"))
        .send()
        .await
        .expect("business request failed");
    assert_eq!(business.status(), 200);

    let rendered = state.metrics.as_ref().unwrap().render();
    assert!(
        rendered.contains("probe_requests_total{path=\"/api/v1/live\",status=\"200\"} 1"),
        "probe 请求应记到独立计数器: {rendered}"
    );
    assert!(
        rendered.contains("probe_requests_total{path=\"/api/v1/logs\",status=\"200\"} 1"),
        "日志页轮询应记到独立计数器: {rendered}"
    );
    assert!(
        !rendered.contains("http_requests_total{method=\"GET\",path=\"/api/v1/live\""),
        "探针路径不得计入 http_requests_total: {rendered}"
    );
    assert!(
        !rendered
            .contains("http_request_duration_seconds_count{method=\"GET\",path=\"/api/v1/live\"}"),
        "探针路径不得计入延迟直方图: {rendered}"
    );
    assert!(
        rendered
            .contains("http_requests_total{method=\"GET\",path=\"/api/v1/bots\",status=\"200\"} 1"),
        "业务请求必须照旧记账: {rendered}"
    );
}

#[tokio::test]
async fn test_durable_usage_export_is_reconciled_and_permission_scoped() {
    let (state, admin_key, addr) = test_server().await;
    let (customer_id, customer_key) = state
        .auth_manager
        .create_key("billed-customer", vec!["adaptersread".into()], None)
        .await
        .unwrap();
    let (_, billing_key) = state
        .auth_manager
        .create_key("billing-export", vec!["billingread".into()], None)
        .await
        .unwrap();

    for _ in 0..2 {
        let response = authed_client(&customer_key)
            .get(url(&addr, "/api/v1/bots"))
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), 200);
    }
    let subject_id = state
        .auth_manager
        .authenticate(&customer_key)
        .await
        .unwrap()
        .subject_id;
    let replacement_expiry = chrono::Utc::now().timestamp_millis() + 24 * 60 * 60 * 1_000;
    let rotated = authed_client(&admin_key)
        .post(url(
            &addr,
            &format!("/api/v1/api-keys/{customer_id}/rotate"),
        ))
        .json(&serde_json::json!({"expires_at": replacement_expiry}))
        .send()
        .await
        .unwrap();
    assert_eq!(rotated.status(), 200);
    let replacement: Value = rotated.json().await.unwrap();
    assert_eq!(replacement["subject_id"], subject_id);
    let replacement_id = replacement["id"].as_str().unwrap().to_string();
    let replacement_key = replacement["key"].as_str().unwrap().to_string();
    let response = authed_client(&replacement_key)
        .get(url(&addr, "/api/v1/bots"))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 200);

    let now = chrono::Utc::now().timestamp_millis();
    let export = authed_client(&billing_key)
        .get(url(
            &addr,
            &format!(
                "/api/v1/usage?from={}&to={}&key_id={customer_id}",
                now - 3_600_000,
                now + 3_600_000
            ),
        ))
        .send()
        .await
        .unwrap();
    assert_eq!(export.status(), 200);
    let body: Value = export.json().await.unwrap();
    assert_eq!(body["total_requests"], 2);
    assert_eq!(body["records"][0]["key_id"], customer_id);
    assert_eq!(body["records"][0]["subject_id"], subject_id);
    assert_eq!(body["records"][0]["status_class"], 2);

    let subject_export = authed_client(&billing_key)
        .get(url(
            &addr,
            &format!(
                "/api/v1/usage?from={}&to={}&subject_id={subject_id}&limit=1",
                now - 3_600_000,
                now + 3_600_000
            ),
        ))
        .send()
        .await
        .unwrap();
    assert_eq!(subject_export.status(), 200);
    let subject_body: Value = subject_export.json().await.unwrap();
    assert_eq!(subject_body["total_requests"], 3);
    assert_eq!(subject_body["records"].as_array().unwrap().len(), 1);
    assert_eq!(
        subject_body["page_requests"],
        subject_body["records"][0]["request_count"]
    );
    assert_eq!(subject_body["truncated"], true);
    assert_eq!(subject_body["next_offset"], 1);
    let second_page: Value = authed_client(&billing_key)
        .get(url(
            &addr,
            &format!(
                "/api/v1/usage?from={}&to={}&subject_id={subject_id}&limit=1&offset=1",
                now - 3_600_000,
                now + 3_600_000
            ),
        ))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(second_page["total_requests"], 3);
    assert_eq!(second_page["truncated"], false);
    let key_ids = subject_body["records"]
        .as_array()
        .unwrap()
        .iter()
        .chain(second_page["records"].as_array().unwrap())
        .map(|record| record["key_id"].as_str().unwrap())
        .collect::<std::collections::HashSet<_>>();
    assert!(key_ids.contains(customer_id.as_str()));
    assert!(key_ids.contains(replacement_id.as_str()));

    let forbidden = authed_client(&replacement_key)
        .get(url(
            &addr,
            &format!(
                "/api/v1/usage?from={}&to={}",
                now - 3_600_000,
                now + 3_600_000
            ),
        ))
        .send()
        .await
        .unwrap();
    assert_eq!(forbidden.status(), 403);
}

#[tokio::test]
async fn test_financial_event_ledger_is_idempotent_conflict_safe_and_scoped() {
    let (state, _admin_key, addr) = test_server().await;
    let (_, writer) = state
        .auth_manager
        .create_key("payment-bridge", vec!["billingwrite".into()], None)
        .await
        .unwrap();
    let (_, reader) = state
        .auth_manager
        .create_key("finance-reader", vec!["billingread".into()], None)
        .await
        .unwrap();
    let now = chrono::Utc::now().timestamp_millis();
    let event = serde_json::json!({
        "provider":"stripe", "event_id":"evt_test_1", "event_type":"payment_succeeded",
        "object_id":"pi_test_1", "customer_ref":"customer-42", "amount_minor":9900,
        "currency":"USD", "occurred_at":now
    });
    let created = authed_client(&writer)
        .post(url(&addr, "/api/v1/billing/events"))
        .json(&event)
        .send()
        .await
        .unwrap();
    assert_eq!(created.status(), 200);
    assert_eq!(
        created.json::<Value>().await.unwrap()["disposition"],
        "created"
    );
    let duplicate = authed_client(&writer)
        .post(url(&addr, "/api/v1/billing/events"))
        .json(&event)
        .send()
        .await
        .unwrap();
    assert_eq!(duplicate.status(), 200);
    assert_eq!(
        duplicate.json::<Value>().await.unwrap()["disposition"],
        "duplicate"
    );
    let mut conflict = event.clone();
    conflict["amount_minor"] = 10000.into();
    let conflict_response = authed_client(&writer)
        .post(url(&addr, "/api/v1/billing/events"))
        .json(&conflict)
        .send()
        .await
        .unwrap();
    assert_eq!(conflict_response.status(), 409);

    for (event_id, event_type, object_id) in [
        ("evt_refund_1", "refund_succeeded", "re_test_1"),
        ("evt_dispute_1", "chargeback_opened", "dp_test_1"),
    ] {
        let mut followup = event.clone();
        followup["event_id"] = event_id.into();
        followup["event_type"] = event_type.into();
        followup["object_id"] = object_id.into();
        let response = authed_client(&writer)
            .post(url(&addr, "/api/v1/billing/events"))
            .json(&followup)
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), 200);
    }

    let listed = authed_client(&reader)
        .get(url(
            &addr,
            &format!(
                "/api/v1/billing/events?from={}&to={}&customer_ref=customer-42",
                now - 1000,
                now + 1000
            ),
        ))
        .send()
        .await
        .unwrap();
    assert_eq!(listed.status(), 200);
    let body: Value = listed.json().await.unwrap();
    let events = body["events"].as_array().unwrap();
    assert_eq!(events.len(), 3);
    assert!(
        events
            .iter()
            .any(|item| item["event_type"] == "refund_succeeded")
    );
    assert!(
        events
            .iter()
            .any(|item| item["event_type"] == "chargeback_opened")
    );
    let forbidden = authed_client(&reader)
        .post(url(&addr, "/api/v1/billing/events"))
        .json(&event)
        .send()
        .await
        .unwrap();
    assert_eq!(forbidden.status(), 403);
}

#[tokio::test]
async fn test_per_key_quota_returns_headers_and_429() {
    let (state, _key, addr) = test_server().await;
    let (_, quota_key) = state
        .auth_manager
        .create_key_with_quota("starter-plan", vec!["adaptersread".into()], None, Some(2))
        .await
        .unwrap();
    let client = authed_client(&quota_key);

    let first = client.get(url(&addr, "/api/v1/bots")).send().await.unwrap();
    assert_eq!(first.status(), 200);
    assert_eq!(first.headers()["x-ratelimit-limit"], "2");
    assert_eq!(first.headers()["x-ratelimit-remaining"], "1");

    let second = client.get(url(&addr, "/api/v1/bots")).send().await.unwrap();
    assert_eq!(second.status(), 200);
    assert_eq!(second.headers()["x-ratelimit-remaining"], "0");

    let limited = client.get(url(&addr, "/api/v1/bots")).send().await.unwrap();
    assert_eq!(limited.status(), 429);
    assert!(limited.headers().contains_key("retry-after"));
    assert_eq!(limited.headers()["x-ratelimit-remaining"], "0");
}

#[tokio::test]
async fn test_audit_ledger_records_management_actions_and_enforces_permission() {
    let (state, admin_key, addr) = test_server().await;
    let created = authed_client(&admin_key)
        .post(url(&addr, "/api/v1/api-keys"))
        .json(&serde_json::json!({
            "name": "audited-customer",
            "permissions": ["messagesread"],
            "requests_per_minute": 100
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(created.status(), 200);

    let response = authed_client(&admin_key)
        .get(url(&addr, "/api/v1/audit-events?limit=10"))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 200);
    let body: Value = response.json().await.unwrap();
    assert_eq!(body["integrity_valid"], true);
    assert_eq!(body["events"][0]["action"], "api_key.created");
    assert!(body["events"][0]["metadata"].get("key").is_none());

    let config_update = authed_client(&admin_key)
        .put(url(&addr, "/api/v1/config"))
        .json(&serde_json::json!({"logging":{"level":"warn"}}))
        .send()
        .await
        .unwrap();
    let config_status = config_update.status();
    let config_body = config_update.text().await.unwrap();
    assert_eq!(config_status, 409, "{config_body}");
    let adapter_start = authed_client(&admin_key)
        .post(url(&addr, "/api/v1/adapters/nonexistent/start"))
        .json(&serde_json::json!({}))
        .send()
        .await
        .unwrap();
    // 平台无实例 → 404（审计仍需成对出现，见下方断言）
    assert_eq!(adapter_start.status(), 404);
    let actions = state
        .auth_manager
        .list_audit_events(20)
        .await
        .into_iter()
        .map(|event| event.action)
        .collect::<Vec<_>>();
    for expected in [
        "config.update.rejected",
        "adapter.start.requested",
        "adapter.start.completed",
    ] {
        assert!(
            actions.iter().any(|action| action == expected),
            "missing {expected}"
        );
    }

    let (_, restricted) = state
        .auth_manager
        .create_key("no-audit", vec!["adaptersread".into()], None)
        .await
        .unwrap();
    let forbidden = authed_client(&restricted)
        .get(url(&addr, "/api/v1/audit-events"))
        .send()
        .await
        .unwrap();
    assert_eq!(forbidden.status(), 403);
}

/// 回归（同平台多 bot）：授权给 bot A 的 subject 不能看到 bot B 的同一 chat 会话。
///
/// 旧实现用 `grant.platform == session.platform` 过滤 —— 两个 bot 的 platform 相同，
/// 于是「授权了 A」被当成「授权了 B」（跨实例越权）。身份必须是 bot_id。
#[tokio::test]
async fn sessions_list_scopes_grants_by_bot_id_not_platform() {
    use easybot_core::types::message::ChatType;
    use easybot_core::types::session::SessionSource;

    let (state, _admin_key, addr) = test_server().await;

    // 同一个平台、同一个 chat，两个 bot 实例各一条会话
    for bot_id in ["feishu_work", "feishu_home"] {
        state
            .session_manager
            .get_or_create(
                &format!("{bot_id}:oc_shared"),
                SessionSource {
                    platform: "feishu".into(),
                    bot_id: Some(bot_id.into()),
                    chat_id: "oc_shared".into(),
                    chat_name: Some("shared group".into()),
                    chat_type: ChatType::Group,
                    user_id: None,
                    user_name: None,
                    is_bot: false,
                    user_username: None,
                    user_role: None,
                },
            )
            .await;
    }

    // 只授权 feishu_work
    let (_, subject_key) = state
        .auth_manager
        .create_key("bot-scoped-reader", vec!["sessionsread".into()], None)
        .await
        .unwrap();
    let subject_id = state
        .auth_manager
        .authenticate(&subject_key)
        .await
        .unwrap()
        .subject_id;
    state
        .auth_manager
        .create_target_grant(
            &subject_id,
            "feishu_work",
            "feishu",
            "oc_shared",
            vec!["sessions:read".into()],
            "admin",
        )
        .await
        .unwrap();

    let visible: Value = authed_client(&subject_key)
        .get(url(&addr, "/api/v1/sessions"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let keys: Vec<String> = visible["sessions"]
        .as_array()
        .expect("sessions array")
        .iter()
        .map(|s| s["key"].as_str().unwrap_or_default().to_string())
        .collect();

    assert!(
        keys.iter().any(|key| key == "feishu_work:oc_shared"),
        "granted bot's session must be visible: {keys:?}"
    );
    assert!(
        !keys.iter().any(|key| key == "feishu_home:oc_shared"),
        "other bot's session must NOT be visible (platform-level leak): {keys:?}"
    );
}

#[tokio::test]
async fn test_privacy_export_and_cascade_delete_remove_message_payloads() {
    use easybot_core::storage::{MessageFilter, MessageRole, OutboundDelivery, StoredMessage};
    use easybot_core::types::message::ChatType;
    use easybot_core::types::session::SessionSource;

    let (state, key, addr) = test_server().await;
    let session_key = "telegram:privacy-user";
    state
        .session_manager
        .get_or_create(
            session_key,
            SessionSource {
                platform: "telegram".into(),
                bot_id: Some("telegram".into()),
                chat_id: "privacy-user".into(),
                chat_name: Some("Private User".into()),
                chat_type: ChatType::Dm,
                user_id: Some("subject-1".into()),
                user_name: Some("Data Subject".into()),
                is_bot: false,
                user_username: None,
                user_role: None,
            },
        )
        .await;
    state
        .message_store
        .store_message(&StoredMessage {
            id: "privacy-message-1".into(),
            session_key: session_key.into(),
            platform: "telegram".into(),
            bot_id: "telegram".into(),
            chat_id: "privacy-user".into(),
            role: MessageRole::User,
            text: Some("personal data".into()),
            raw_data: serde_json::json!({"sensitive":"payload"}),
            timestamp: 1,
            created_at: 1,
        })
        .await
        .unwrap();
    let actor = state.auth_manager.authenticate(&key).await.unwrap();
    for (id, chat_id, text) in [
        (
            "privacy-delivery-1",
            "privacy-user",
            "personal outbound data",
        ),
        (
            "unrelated-delivery",
            "another-user",
            "must survive deletion",
        ),
    ] {
        state
            .message_store
            .prepare_outbound_delivery(&OutboundDelivery {
                id: id.into(),
                actor_id: actor.id.clone(),
                idempotency_key: None,
                platform: "telegram".into(),
                bot_id: "telegram".into(),
                chat_id: chat_id.into(),
                request_json: serde_json::json!({"text": text}),
                created_at: 1,
            })
            .await
            .unwrap();
    }

    let export = authed_client(&key)
        .get(url(&addr, "/api/v1/sessions/telegram:privacy-user/export"))
        .send()
        .await
        .unwrap();
    assert_eq!(export.status(), 200);
    let exported: Value = export.json().await.unwrap();
    assert_eq!(exported["messages"][0]["raw_data"]["sensitive"], "payload");
    assert_eq!(
        exported["outbound_deliveries"][0]["request_json"]["text"],
        "personal outbound data"
    );

    let deleted = authed_client(&key)
        .delete(url(&addr, "/api/v1/sessions/telegram:privacy-user"))
        .send()
        .await
        .unwrap();
    assert_eq!(deleted.status(), 200);
    let body: Value = deleted.json().await.unwrap();
    assert_eq!(body["deleted_messages"], 1);
    assert_eq!(body["deleted_deliveries"], 1);
    assert!(state.session_manager.get(session_key).is_none());
    let remaining = state
        .message_store
        .list_messages(&MessageFilter {
            session_key: Some(session_key.into()),
            ..Default::default()
        })
        .await
        .unwrap();
    assert!(remaining.is_empty());
    assert!(
        state
            .message_store
            .list_outbound_deliveries_by_session("telegram", "privacy-user", 10, 0)
            .await
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        state
            .message_store
            .list_outbound_deliveries_by_session("telegram", "another-user", 10, 0)
            .await
            .unwrap()
            .len(),
        1,
        "privacy deletion must not affect another chat"
    );
    assert!(
        state
            .auth_manager
            .list_audit_events(10)
            .await
            .iter()
            .any(|event| event.action == "privacy.session.deleted")
    );
}

// ── 适配器端点 ──

#[tokio::test]
async fn test_adapter_status_not_found() {
    let (_state, key, addr) = test_server().await;
    let client = authed_client(&key);

    let resp = client
        .get(url(&addr, "/api/v1/adapters/nonexistent/status"))
        .send()
        .await
        .expect("Request failed");

    assert_eq!(resp.status(), 404);
    let body: Value = resp.json().await.unwrap();
    assert_eq!(body["error"], "PLATFORM_NOT_FOUND");
}

#[tokio::test]
async fn test_start_nonexistent_adapter() {
    let (_state, key, addr) = test_server().await;
    let client = authed_client(&key);

    let resp = client
        .post(url(&addr, "/api/v1/adapters/nonexistent/start"))
        .json(&serde_json::json!({}))
        .send()
        .await
        .expect("Request failed");

    // 未注册/没有实例的平台：404 NOT_FOUND（旧实现会「用空凭据起一个适配器」）
    assert_eq!(resp.status(), 404);
    let body: Value = resp.json().await.unwrap();
    assert_eq!(body["error"]["code"], "NOT_FOUND");
}

#[tokio::test]
async fn test_stop_nonexistent_adapter() {
    let (_state, key, addr) = test_server().await;
    let client = authed_client(&key);

    let resp = client
        .post(url(&addr, "/api/v1/adapters/nonexistent/stop"))
        .json(&serde_json::json!({}))
        .send()
        .await
        .expect("Request failed");

    // 现在 `/adapters/{platform}` 按 transport 类型解析 bots.yaml 里的实例：
    // 该平台没有任何实例时返回 404（旧实现会「用空凭据起一个适配器」，
    // 停止一个不存在的适配器还返回 ok，掩盖了平台名写错的问题）。
    assert_eq!(resp.status(), 404, "unknown platform must be 404");
    let body: Value = resp.json().await.unwrap();
    assert_eq!(body["error"]["code"], "NOT_FOUND");
}

// ── 发送消息（错误路径）──

#[tokio::test]
async fn test_send_message_invalid_target_format() {
    let (_state, key, addr) = test_server().await;
    let client = authed_client(&key);

    let resp = client
        .post(url(&addr, "/api/v1/messages/send"))
        .json(&serde_json::json!({
            "target": "invalid-format-without-colon",
            "text": "Hello"
        }))
        .send()
        .await
        .expect("Request failed");

    assert_eq!(resp.status(), 400, "Invalid target should be 400");
    let body: Value = resp.json().await.unwrap();
    assert_eq!(body["error"]["code"], "INVALID_REQUEST");
}

#[tokio::test]
async fn test_send_message_adapter_not_connected() {
    let (_state, key, addr) = test_server().await;
    let client = authed_client(&key);

    let resp = client
        .post(url(&addr, "/api/v1/messages/send"))
        .json(&serde_json::json!({
            "target": "telegram:12345",
            "text": "Hello"
        }))
        .send()
        .await
        .expect("Request failed");

    // Adapter not connected → 503 (Service Unavailable)
    assert_eq!(resp.status(), 503, "No adapter → 503");
    let body: Value = resp.json().await.unwrap();
    assert_eq!(body["error"]["code"], "ADAPTER_NOT_CONNECTED");
}

#[tokio::test]
async fn test_send_message_replays_persisted_idempotent_response_and_rejects_reuse() {
    let (state, key, addr) = test_server().await;
    let key_id = state.auth_manager.list_keys().await[0].id.clone();
    let request = easybot_api::routes::messages::SendMessageRequest {
        target: "telegram:12345".into(),
        text: "commercial-once".into(),
        parse_mode: None,
        media: None,
        media_group: None,
        keyboard: None,
        reply_to: None,
        metadata: None,
    };
    let request_hash = Sha256::digest(serde_json::to_vec(&request).unwrap())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<String>();
    let idem_key = "order-request-123";
    assert_eq!(
        state
            .auth_manager
            .reserve_idempotency(&key_id, idem_key, &request_hash)
            .await
            .unwrap(),
        easybot_core::auth::IdempotencyReservation::Acquired
    );
    state
        .auth_manager
        .complete_idempotency(
            &key_id,
            idem_key,
            &request_hash,
            200,
            r#"{"id":"platform-message-1","status":"sent"}"#,
        )
        .await
        .unwrap();

    let replay = authed_client(&key)
        .post(url(&addr, "/api/v1/messages/send"))
        .header("Idempotency-Key", idem_key)
        .json(&request)
        .send()
        .await
        .unwrap();
    assert_eq!(replay.status(), 200);
    assert_eq!(replay.headers()["idempotency-replayed"], "true");
    assert_eq!(
        replay.json::<Value>().await.unwrap()["id"],
        "platform-message-1"
    );

    let conflict = authed_client(&key)
        .post(url(&addr, "/api/v1/messages/send"))
        .header("Idempotency-Key", idem_key)
        .json(&serde_json::json!({"target":"telegram:12345","text":"changed"}))
        .send()
        .await
        .unwrap();
    assert_eq!(conflict.status(), 409);
}

#[tokio::test]
async fn test_send_message_empty_target() {
    let (_state, key, addr) = test_server().await;
    let client = authed_client(&key);

    let resp = client
        .post(url(&addr, "/api/v1/messages/send"))
        .json(&serde_json::json!({
            "target": "",
            "text": "Hello"
        }))
        .send()
        .await
        .expect("Request failed");

    assert_eq!(resp.status(), 400);
}

#[tokio::test]
async fn test_send_message_text_too_long() {
    let (_state, key, addr) = test_server().await;
    let client = authed_client(&key);

    let long_text = "A".repeat(20000);

    let resp = client
        .post(url(&addr, "/api/v1/messages/send"))
        .json(&serde_json::json!({
            "target": "telegram:12345",
            "text": long_text
        }))
        .send()
        .await
        .expect("Request failed");

    assert_eq!(resp.status(), 400);
    let body: Value = resp.json().await.unwrap();
    assert_eq!(body["error"]["code"], "MESSAGE_TOO_LONG");
}

// ── 批量发送 ──

#[tokio::test]
async fn test_batch_send_too_many_targets() {
    let (_state, key, addr) = test_server().await;
    let client = authed_client(&key);

    let targets: Vec<String> = (0..101).map(|i| format!("telegram:{}", i)).collect();

    let resp = client
        .post(url(&addr, "/api/v1/messages/batch-send"))
        .json(&serde_json::json!({
            "targets": targets,
            "text": "broadcast"
        }))
        .send()
        .await
        .expect("Request failed");

    assert_eq!(resp.status(), 400);
}

#[tokio::test]
async fn test_batch_send_with_invalid_target() {
    let (_state, key, addr) = test_server().await;
    let client = authed_client(&key);

    let resp = client
        .post(url(&addr, "/api/v1/messages/batch-send"))
        .json(&serde_json::json!({
            "targets": ["invalid-target"],
            "text": "broadcast"
        }))
        .send()
        .await
        .expect("Request failed");

    assert_eq!(resp.status(), 400);
    let body: Value = resp.json().await.unwrap();
    assert_eq!(body["error"]["code"], "INVALID_REQUEST");
}

#[tokio::test]
async fn test_batch_send_rejects_duplicate_targets_and_replays_idempotent_result() {
    let (state, key, addr) = test_server().await;
    let duplicate = authed_client(&key)
        .post(url(&addr, "/api/v1/messages/batch-send"))
        .json(&serde_json::json!({
            "targets":["telegram:1","telegram:1"], "text":"duplicate"
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(duplicate.status(), 400);

    let request = easybot_api::routes::messages::BatchSendRequest {
        targets: vec!["telegram:1".into(), "telegram:2".into()],
        text: "commercial-batch-once".into(),
        parse_mode: None,
    };
    let hash = Sha256::digest(serde_json::to_vec(&request).unwrap())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<String>();
    let key_id = state.auth_manager.list_keys().await[0].id.clone();
    let idem = "batch-request-123";
    assert_eq!(
        state
            .auth_manager
            .reserve_idempotency(&key_id, idem, &hash)
            .await
            .unwrap(),
        easybot_core::auth::IdempotencyReservation::Acquired
    );
    state.auth_manager.complete_idempotency(&key_id, idem, &hash, 200,
        r#"{"total":2,"results":{"telegram:1":{"status":"sent"},"telegram:2":{"status":"sent"}}}"#)
        .await.unwrap();
    let replay = authed_client(&key)
        .post(url(&addr, "/api/v1/messages/batch-send"))
        .header("Idempotency-Key", idem)
        .json(&request)
        .send()
        .await
        .unwrap();
    assert_eq!(replay.status(), 200);
    assert_eq!(replay.headers()["idempotency-replayed"], "true");
    assert_eq!(replay.json::<Value>().await.unwrap()["total"], 2);
}

#[tokio::test]
async fn test_batch_send_skips_unauthorized_targets_and_sends_authorized_ones() {
    let (state, admin_key, addr) = test_server().await;
    let (_, customer_key) = state
        .auth_manager
        .create_key(
            "batch-customer",
            vec![
                "messagessend".into(),
                "messagesread".into(),
                "sessionsread".into(),
                "adaptersread".into(),
            ],
            None,
        )
        .await
        .unwrap();
    let customer = state
        .auth_manager
        .authenticate(&customer_key)
        .await
        .unwrap();
    // 只授权 qq:group-a，qq:group-b 无权限
    authed_client(&admin_key)
        .post(url(
            &addr,
            &format!("/api/v1/subjects/{}/target-grants", customer.subject_id),
        ))
        .json(&serde_json::json!({
            "platform":"qq",
            "chat_id":"group-a",
            "actions":["messages:send", "messages:read", "sessions:read"]
        }))
        .send()
        .await
        .unwrap();

    let resp = authed_client(&customer_key)
        .post(url(&addr, "/api/v1/messages/batch-send"))
        .json(&serde_json::json!({
            "targets": ["qq:group-a", "qq:group-b"],
            "text": "broadcast"
        }))
        .send()
        .await
        .unwrap();

    // 整体 200，未被无权限目标拖垮
    assert_eq!(resp.status(), 200);
    let body: Value = resp.json().await.unwrap();
    assert_eq!(body["total"], 2);
    // 无权限目标单独记录为 failed，不包含 "not authorized" 之外的投递错误
    assert_eq!(body["results"]["qq:group-b"]["status"], "failed");
    assert_eq!(
        body["results"]["qq:group-b"]["error"],
        "subject is not authorized for qq:group-b"
    );
    // 有权限目标不应被判为未授权（其最终状态取决于平台 adapter，不在此断言）
    assert_ne!(
        body["results"]["qq:group-a"]["error"].as_str(),
        Some("subject is not authorized for qq:group-a")
    );
}

#[tokio::test]
async fn test_batch_send_all_targets_unauthorized_returns_403() {
    let (state, _admin_key, addr) = test_server().await;
    let (_, customer_key) = state
        .auth_manager
        .create_key(
            "batch-customer-no-grants",
            vec![
                "messagessend".into(),
                "messagesread".into(),
                "sessionsread".into(),
                "adaptersread".into(),
            ],
            None,
        )
        .await
        .unwrap();

    let resp = authed_client(&customer_key)
        .post(url(&addr, "/api/v1/messages/batch-send"))
        .json(&serde_json::json!({
            "targets": ["qq:group-a", "qq:group-b"],
            "text": "broadcast"
        }))
        .send()
        .await
        .unwrap();

    assert_eq!(resp.status(), 403);
}

// ── 编辑/删除消息（错误路径）──

#[tokio::test]
async fn test_edit_message_invalid_target() {
    let (_state, key, addr) = test_server().await;
    let client = authed_client(&key);

    let resp = client
        .put(url(&addr, "/api/v1/messages/12345"))
        .json(&serde_json::json!({
            "target": "invalid",
            "text": "updated"
        }))
        .send()
        .await
        .expect("Request failed");

    assert_eq!(resp.status(), 400);
    let body: Value = resp.json().await.unwrap();
    assert_eq!(body["error"]["code"], "INVALID_REQUEST");
}

#[tokio::test]
async fn test_edit_message_nonexistent_platform() {
    let (_state, key, addr) = test_server().await;
    let client = authed_client(&key);

    let resp = client
        .put(url(&addr, "/api/v1/messages/12345"))
        .json(&serde_json::json!({
            "target": "nonexistent:123",
            "text": "updated"
        }))
        .send()
        .await
        .expect("Request failed");

    // Nonexistent platform → 503 (AdapterNotConnected maps to 503)
    assert_eq!(resp.status(), 503);
    let body: Value = resp.json().await.unwrap();
    assert_eq!(body["error"]["code"], "ADAPTER_NOT_CONNECTED");
}

#[tokio::test]
async fn test_delete_message_invalid_target() {
    let (_state, key, addr) = test_server().await;
    let client = authed_client(&key);

    let resp = client
        .delete(url(&addr, "/api/v1/messages/12345"))
        .json(&serde_json::json!({
            "target": ""
        }))
        .send()
        .await
        .expect("Request failed");

    assert_eq!(resp.status(), 400);
}

// ── 消息历史 ──

#[tokio::test]
async fn test_message_history_empty() {
    let (_state, key, addr) = test_server().await;
    let client = authed_client(&key);

    let resp = client
        .get(url(
            &addr,
            "/api/v1/messages?platform=telegram&chat_id=empty",
        ))
        .send()
        .await
        .expect("Request failed");

    assert_eq!(resp.status(), 200);
    let body: Value = resp.json().await.unwrap();
    assert!(body["messages"].is_array(), "messages should be an array");
    assert_eq!(body["messages"].as_array().unwrap().len(), 0);
    assert!(
        !body["has_more"].as_bool().unwrap_or(true),
        "has_more should be false"
    );
}

#[tokio::test]
async fn test_message_history_with_filter_params() {
    let (_state, key, addr) = test_server().await;
    let client = authed_client(&key);

    let resp = client
        .get(url(
            &addr,
            "/api/v1/messages?platform=telegram&chat_id=empty&limit=10",
        ))
        .send()
        .await
        .expect("Request failed");

    assert_eq!(resp.status(), 200);
    let body: Value = resp.json().await.unwrap();
    assert!(body["messages"].is_array());
}

#[tokio::test]
async fn test_message_history_rejects_limit_above_contract() {
    let (_state, key, addr) = test_server().await;
    let response = authed_client(&key)
        .get(url(&addr, "/api/v1/messages?limit=201"))
        .send()
        .await
        .expect("Request failed");
    assert_eq!(response.status(), 400);
}

// ── 会话端点 ──

#[tokio::test]
async fn test_sessions_list_empty() {
    let (_state, key, addr) = test_server().await;
    let client = authed_client(&key);

    let resp = client
        .get(url(&addr, "/api/v1/sessions"))
        .send()
        .await
        .expect("Request failed");

    assert_eq!(resp.status(), 200);
    let body: Value = resp.json().await.unwrap();
    assert!(body["sessions"].is_array(), "sessions should be an array");
}

#[tokio::test]
async fn test_session_rename_roundtrip() {
    use easybot_core::types::message::ChatType;
    use easybot_core::types::session::SessionSource;

    let (state, key, addr) = test_server().await;
    let client = authed_client(&key);
    let session_key = "telegram:rename-user";
    state
        .session_manager
        .get_or_create(
            session_key,
            SessionSource {
                platform: "telegram".into(),
                bot_id: Some("telegram".into()),
                chat_id: "rename-user".into(),
                chat_name: Some("Auto Name".into()),
                chat_type: ChatType::Dm,
                user_id: Some("subject-1".into()),
                user_name: Some("Peer".into()),
                is_bot: false,
                user_username: None,
                user_role: None,
            },
        )
        .await;
    let put = |name: &str| {
        client
            .put(url(&addr, &format!("/api/v1/sessions/{session_key}")))
            .json(&serde_json::json!({ "custom_name": name }))
            .send()
    };

    // 1. 设置自定义名 → 200，返回的会话与 manager 状态一致
    let resp = put("My Renamed Session").await.unwrap();
    assert_eq!(resp.status(), 200);
    let body: Value = resp.json().await.unwrap();
    assert_eq!(body["session"]["custom_name"], "My Renamed Session");
    assert_eq!(
        state
            .session_manager
            .get(session_key)
            .unwrap()
            .custom_name
            .as_deref(),
        Some("My Renamed Session")
    );

    // 2. 清空（空字符串）→ 200，custom_name 回退为 null
    let resp = put("").await.unwrap();
    assert_eq!(resp.status(), 200);
    let body: Value = resp.json().await.unwrap();
    assert!(body["session"]["custom_name"].is_null());

    // 3. 不存在的会话 → 404
    let resp = client
        .put(url(&addr, "/api/v1/sessions/telegram:does-not-exist"))
        .json(&serde_json::json!({ "custom_name": "x" }))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 404);
    let body: Value = resp.json().await.unwrap();
    assert_eq!(body["error"], "NOT_FOUND");

    // 4. 超长（>128）→ 400
    let resp = put(&"a".repeat(129)).await.unwrap();
    assert_eq!(resp.status(), 400);

    // 5. /chats 优先显示自定义名
    assert_eq!(put("客服群").await.unwrap().status(), 200);
    let chats = client
        .get(url(&addr, "/api/v1/chats/telegram/rename-user"))
        .send()
        .await
        .unwrap();
    assert_eq!(chats.status(), 200);
    let chats_body: Value = chats.json().await.unwrap();
    assert_eq!(chats_body["name"], "客服群");
}

// ── 配置端点 ──

#[tokio::test]
async fn test_get_config_returns_config() {
    let (_state, key, addr) = test_server().await;
    let client = authed_client(&key);

    let resp = client
        .get(url(&addr, "/api/v1/config"))
        .send()
        .await
        .expect("Request failed");

    assert_eq!(resp.status(), 200);
    let body: Value = resp.json().await.unwrap();
    assert!(
        body.get("server").is_some() || body.get("api").is_some(),
        "Config should have top-level fields"
    );
}

// ── 系统信息 ──

#[tokio::test]
async fn test_system_info_returns_system_data() {
    let (_state, key, addr) = test_server().await;
    let client = authed_client(&key);

    let resp = client
        .get(url(&addr, "/api/v1/system"))
        .send()
        .await
        .expect("Request failed");

    assert_eq!(resp.status(), 200);
    let body: Value = resp.json().await.unwrap();
    assert!(body.get("cpu").is_some() || body.get("memory").is_some());
}

// ── 日志端点 ──

#[tokio::test]
async fn test_logs_endpoint_returns_logs() {
    let (_state, key, addr) = test_server().await;
    let client = authed_client(&key);

    let resp = client
        .get(url(&addr, "/api/v1/logs"))
        .send()
        .await
        .expect("Request failed");

    assert_eq!(resp.status(), 200);
}

// ── API Key 管理 ──

#[tokio::test]
async fn test_list_api_key_types() {
    let (_state, key, addr) = test_server().await;
    let client = authed_client(&key);

    let resp = client
        .get(url(&addr, "/api/v1/api-keys/types"))
        .send()
        .await
        .expect("Request failed");

    assert_eq!(resp.status(), 200);
}

#[tokio::test]
async fn test_list_api_keys() {
    let (_state, key, addr) = test_server().await;
    let client = authed_client(&key);

    let resp = client
        .get(url(&addr, "/api/v1/api-keys"))
        .send()
        .await
        .expect("Request failed");

    assert_eq!(resp.status(), 200);
    let body: Value = resp.json().await.unwrap();
    assert!(body.is_array());
    assert!(
        !body.as_array().unwrap().is_empty(),
        "Should have at least the test key"
    );
}

#[tokio::test]
async fn test_internal_management_credential_names_are_reserved() {
    let (_state, admin_key, addr) = test_server().await;
    let response = authed_client(&admin_key)
        .post(url(&addr, "/api/v1/api-keys"))
        .json(&serde_json::json!({"name":"admin-session","permissions":["messagesread"]}))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 400);
}

// ── bot 实例管理（RFC-0002 §4.10） ──────────────────────

#[tokio::test]
async fn test_bots_list_is_paginated_and_empty_by_default() {
    let (_state, key, addr) = test_server().await;
    let client = authed_client(&key);

    let resp = client
        .get(url(&addr, "/api/v1/bots?limit=10&offset=0"))
        .send()
        .await
        .expect("Request failed");

    assert_eq!(resp.status(), 200);
    let body: Value = resp.json().await.unwrap();
    assert!(body["bots"].is_array(), "bots should be an array");
    assert_eq!(body["total"], 0);
    assert_eq!(body["limit"], 10);
    assert_eq!(body["offset"], 0);

    // limit 越界 → 400
    let bad = client
        .get(url(&addr, "/api/v1/bots?limit=1000"))
        .send()
        .await
        .expect("Request failed");
    assert_eq!(bad.status(), 400);
}

#[tokio::test]
async fn test_create_bot_rejects_unregistered_platform() {
    let (_state, key, addr) = test_server().await;
    let client = authed_client(&key);

    // 测试用 AppState 未注册任何适配器工厂 → 平台冲突（409）
    let resp = client
        .post(url(&addr, "/api/v1/bots"))
        .json(&serde_json::json!({
            "id": "ghost",
            "platform": "not-registered"
        }))
        .send()
        .await
        .expect("Request failed");

    assert_eq!(resp.status(), 409, "unregistered platform must conflict");
    let body: Value = resp.json().await.unwrap();
    assert!(
        body["error"]["message"]
            .as_str()
            .unwrap_or_default()
            .contains("not registered"),
        "error should explain the missing platform: {body}"
    );

    // 未创建任何 bot
    let list: Value = client
        .get(url(&addr, "/api/v1/bots"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(list["total"], 0);
}

#[tokio::test]
async fn test_bots_list_supports_pagination_fields() {
    let (_state, key, addr) = test_server().await;
    let client = authed_client(&key);

    let resp = client
        .get(url(&addr, "/api/v1/bots?limit=5"))
        .send()
        .await
        .expect("Request failed");

    assert_eq!(resp.status(), 200);
    let body: Value = resp.json().await.unwrap();
    assert!(body["bots"].is_array());
    assert_eq!(body["limit"], 5);
    assert_eq!(body["offset"], 0);
    assert_eq!(body["total"], 0);
}

// ── 批量删除会话（多选批量操作）──────────────────────────────

#[tokio::test]
async fn batch_delete_sessions_reports_counts_and_skips() {
    use easybot_core::types::message::ChatType;
    use easybot_core::types::session::SessionSource;

    let (state, key, addr) = test_server().await;
    let client = authed_client(&key);

    // 两个会话，各自带一条消息
    for chat in ["batch-a", "batch-b"] {
        let session_key = format!("telegram:{chat}");
        state
            .session_manager
            .get_or_create(
                &session_key,
                SessionSource {
                    platform: "telegram".into(),
                    bot_id: Some("telegram".into()),
                    chat_id: chat.into(),
                    chat_name: None,
                    chat_type: ChatType::Dm,
                    user_id: None,
                    user_name: None,
                    is_bot: false,
                    user_username: None,
                    user_role: None,
                },
            )
            .await;
        state
            .message_store
            .store_message(&StoredMessage {
                id: format!("batch-message-{chat}"),
                session_key: session_key.clone(),
                platform: "telegram".into(),
                bot_id: "telegram".into(),
                chat_id: chat.into(),
                role: MessageRole::User,
                text: Some("hi".into()),
                raw_data: Value::Null,
                timestamp: 1,
                created_at: 1,
            })
            .await
            .unwrap();
    }

    let body: Value = client
        .post(url(&addr, "/api/v1/sessions/batch-delete"))
        .json(&serde_json::json!({
            "keys": ["telegram:batch-a", "telegram:batch-b", "telegram:does-not-exist"]
        }))
        .send()
        .await
        .expect("request failed")
        .json()
        .await
        .unwrap();

    assert_eq!(
        body["deleted"], 2,
        "two real sessions must be deleted: {body}"
    );
    assert_eq!(body["deleted_messages"], 2);
    let skipped = body["skipped"].as_array().unwrap();
    assert_eq!(
        skipped.len(),
        1,
        "unknown key must be reported, not silently dropped"
    );
    assert_eq!(skipped[0]["key"], "telegram:does-not-exist");

    // 会话与其消息一起消失（存在性一致，用户要求 5）
    assert!(state.session_manager.get("telegram:batch-a").is_none());
    let remaining = state
        .message_store
        .list_messages(&MessageFilter {
            session_key: Some("telegram:batch-a".into()),
            ..Default::default()
        })
        .await
        .unwrap();
    assert!(
        remaining.is_empty(),
        "messages of a deleted session must be gone"
    );
}

#[tokio::test]
async fn batch_delete_sessions_rejects_empty_and_oversized_batches() {
    let (_state, key, addr) = test_server().await;
    let client = authed_client(&key);

    let empty = client
        .post(url(&addr, "/api/v1/sessions/batch-delete"))
        .json(&serde_json::json!({"keys": []}))
        .send()
        .await
        .unwrap();
    assert_eq!(empty.status(), 400);

    let oversized: Vec<String> = (0..201).map(|i| format!("telegram:{i}")).collect();
    let too_many = client
        .post(url(&addr, "/api/v1/sessions/batch-delete"))
        .json(&serde_json::json!({"keys": oversized}))
        .send()
        .await
        .unwrap();
    assert_eq!(too_many.status(), 400);
}

// ── API Key 调试（服务端模拟，不需要明文）────────────────────

#[tokio::test]
async fn api_key_debug_simulates_without_key_material() {
    let (state, key, addr) = test_server().await;
    let client = authed_client(&key);

    // 创建一个只有消息读权限的 Key（明文只在创建响应里出现一次，这里用来校验「不回显」）
    let created: Value = client
        .post(url(&addr, "/api/v1/api-keys"))
        .json(&serde_json::json!({
            "name": "debug-target",
            "permissions": ["messagesread"],
            "requests_per_minute": 30
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let debug_id = created["id"].as_str().unwrap().to_string();
    let raw = created["key"].as_str().unwrap_or("").to_string();
    assert!(
        !debug_id.is_empty(),
        "created key id must be present: {created}"
    );

    // 1) 有权限的接口 → 放行
    let allowed: Value = client
        .post(url(&addr, &format!("/api/v1/api-keys/{debug_id}/debug")))
        .json(&serde_json::json!({"method": "GET", "path": "/api/v1/messages"}))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(allowed["allowed"], true, "{allowed}");
    assert_eq!(allowed["required_permission"], "messagesread");
    assert!(
        allowed["checks"]
            .as_array()
            .unwrap()
            .iter()
            .all(|check| check["ok"] == true),
        "all checks should pass: {allowed}"
    );
    // 响应里不得出现任何密钥材料
    if !raw.is_empty() {
        assert!(
            !allowed.to_string().contains(&raw),
            "debug response must never echo the key material"
        );
    }

    // 2) 缺权限的接口 → 拒绝，且说明缺哪个权限
    let denied: Value = client
        .post(url(&addr, &format!("/api/v1/api-keys/{debug_id}/debug")))
        .json(&serde_json::json!({"method": "POST", "path": "/api/v1/messages/send"}))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(denied["allowed"], false, "{denied}");
    let permission_check = denied["checks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|check| check["name"] == "permission")
        .expect("permission check must be present");
    assert_eq!(permission_check["ok"], false);
    assert!(
        permission_check["detail"]
            .as_str()
            .unwrap()
            .contains("messagessend"),
        "detail must name the missing permission: {permission_check}"
    );

    // 3) 不存在的 Key → 404
    let missing = client
        .post(url(&addr, "/api/v1/api-keys/no-such-key/debug"))
        .json(&serde_json::json!({"method": "GET", "path": "/api/v1/messages"}))
        .send()
        .await
        .unwrap();
    assert_eq!(missing.status(), 404);

    // 4) 调试不产生副作用：Key 依然存在
    assert!(
        state
            .auth_manager
            .find_key_info(&debug_id)
            .await
            .unwrap()
            .is_some()
    );
}

// ── 删除 bot：会话/消息/授权一起消失 ───────────────────────

#[tokio::test]
async fn deleting_bot_purges_sessions_messages_and_grants() {
    use easybot_core::config::{BotConfig, BotsFile};
    use easybot_core::types::message::ChatType;
    use easybot_core::types::session::SessionSource;

    let (state, key, addr) = test_server().await;
    let client = authed_client(&key);

    // 直接用 bot 管理写入一个实例（enabled: false，避免需要真实适配器）
    let bots_file = state.bot_admin.bots_file().to_path_buf();
    let bot = BotConfig {
        id: "purge-me".into(),
        platform: "telegram".into(),
        enabled: false,
        token: Some("123456:test-token".into()),
        token_file: None,
        api_key: None,
        base_url: None,
        extra: Value::Null,
        data_dir: None,
        locale: None,
        tags: Vec::new(),
    };
    BotsFile::new(vec![bot.clone()]).save(&bots_file).unwrap();
    state
        .adapter_manager
        .set_bots(BotsFile::new(vec![bot]))
        .await;

    // 该实例的会话 + 消息
    state
        .session_manager
        .get_or_create(
            "purge-me:purge-chat",
            SessionSource {
                platform: "telegram".into(),
                bot_id: Some("purge-me".into()),
                chat_id: "purge-chat".into(),
                chat_name: None,
                chat_type: ChatType::Dm,
                user_id: None,
                user_name: None,
                is_bot: false,
                user_username: None,
                user_role: None,
            },
        )
        .await;
    if let Some(store) = state.session_manager.store_ref()
        && let Some(session) = state.session_manager.get("purge-me:purge-chat")
    {
        store.upsert_session(&session).await.unwrap();
    }
    state
        .message_store
        .store_message(&StoredMessage {
            id: "purge-message".into(),
            session_key: "purge-me:purge-chat".into(),
            platform: "telegram".into(),
            bot_id: "purge-me".into(),
            chat_id: "purge-chat".into(),
            role: MessageRole::User,
            text: Some("secret".into()),
            raw_data: Value::Null,
            timestamp: 1,
            created_at: 1,
        })
        .await
        .unwrap();

    // 指向该 bot 的授权（删除后不应留下指向不存在实例的行）
    let subject = state
        .auth_manager
        .authenticate(&key)
        .await
        .unwrap()
        .subject_id;
    let grant = state
        .auth_manager
        .create_target_grant(
            &subject,
            "purge-me",
            "telegram",
            "purge-chat",
            vec!["messages:send".into()],
            "test",
        )
        .await
        .unwrap();
    let grant_id = grant.id;

    let resp = client
        .delete(url(&addr, "/api/v1/bots/purge-me"))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 200);
    let body: Value = resp.json().await.unwrap();
    assert_eq!(body["deleted"], true);
    assert_eq!(body["purged"]["sessions"], 1, "{body}");
    assert_eq!(body["purged"]["messages"], 1, "{body}");
    assert!(body["purged"]["grants"].as_u64().unwrap() >= 1, "{body}");

    // 会话/消息/授权都不在了
    assert!(state.session_manager.get("purge-me:purge-chat").is_none());
    let leftover = state
        .message_store
        .list_messages(&MessageFilter {
            bot_id: Some("purge-me".into()),
            ..Default::default()
        })
        .await
        .unwrap();
    assert!(
        leftover.is_empty(),
        "messages of a deleted bot must be gone"
    );
    let grants = state
        .auth_manager
        .list_target_grants(&subject)
        .await
        .unwrap();
    assert!(
        grants.iter().all(|grant| grant.id != grant_id),
        "target grants pointing at the deleted bot must be removed"
    );
    // 计数只反映 bots.yaml（此实例已删除）
    let summary = state.adapter_manager.instance_summary().await;
    assert_eq!(summary.configured, 0);
    // bots.yaml 里也不再有它
    assert!(
        BotsFile::load(&bots_file)
            .unwrap()
            .get("purge-me")
            .is_none()
    );
}

/// 轮换必须保留 Target 授权：授权属于 **subject**，不属于单把凭据。
/// 回归 #（用户报告「APIKey 轮换后授权丢失」），同时锁住「新 Key 仍能通过
/// target 授权校验」这一行为。
#[tokio::test]
async fn rotation_preserves_target_grants_and_keeps_the_replacement_authorized() {
    let (state, admin_key, addr) = test_server().await;
    let customer = state
        .auth_manager
        .create_key(
            "rotating-customer",
            vec!["messagesread".into(), "messagessend".into()],
            None,
        )
        .await
        .unwrap();
    let customer = state.auth_manager.authenticate(&customer.1).await.unwrap();

    let created = authed_client(&admin_key)
        .post(url(
            &addr,
            &format!("/api/v1/subjects/{}/target-grants", customer.subject_id),
        ))
        .json(&serde_json::json!({
            "bot_id": "qq",
            "platform": "qq",
            "chat_id": "group-a",
            "actions": ["messages:send"]
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(created.status(), 200);

    let rotated = authed_client(&admin_key)
        .post(url(
            &addr,
            &format!("/api/v1/api-keys/{}/rotate", customer.id),
        ))
        .json(&serde_json::json!({
            "expires_at": chrono::Utc::now().timestamp_millis() + 3_600_000
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(rotated.status(), 200);
    let replacement: Value = rotated.json().await.unwrap();
    assert_eq!(
        replacement["subject_id"], customer.subject_id,
        "replacement must share the subject identity"
    );
    let replacement_key = replacement["key"].as_str().unwrap().to_string();

    // 授权仍然挂在同一个 subject 上
    let grants: Value = authed_client(&admin_key)
        .get(url(
            &addr,
            &format!("/api/v1/subjects/{}/target-grants", customer.subject_id),
        ))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(
        grants.as_array().map(|items| items.len()),
        Some(1),
        "rotation must not drop the subject's target grants: {grants}"
    );

    // 新凭据必须仍被 target 授权放行（未授权目标依旧 403）
    let allowed = authed_client(&replacement_key)
        .post(url(&addr, "/api/v1/messages/send"))
        .json(&serde_json::json!({"target": "qq:group-a", "text": "after rotation"}))
        .send()
        .await
        .unwrap();
    assert_ne!(allowed.status(), 403);
    let forbidden = authed_client(&replacement_key)
        .post(url(&addr, "/api/v1/messages/send"))
        .json(&serde_json::json!({"target": "qq:group-b", "text": "nope"}))
        .send()
        .await
        .unwrap();
    assert_eq!(forbidden.status(), 403);
}
