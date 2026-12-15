//! API 服务器
//!
//! 基于 axum 构建的 HTTP 服务器，提供 REST API 和 WebSocket 端点。

use axum::{
    Router,
    extract::State,
    http::{HeaderMap, Method, Request, header},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{delete, get, post, put},
};
use std::future::Future;
use std::sync::Arc;
use tower_http::cors::{AllowOrigin, CorsLayer};
use tower_http::limit::RequestBodyLimitLayer;
use tower_http::trace::TraceLayer;
use tracing::info;
use utoipa::OpenApi;

use crate::AppState;
use crate::openapi::ApiDoc;
use crate::response::ApiError;
use crate::routes;
use easybot_core::auth::permissions::{Permission, require_permission};
use easybot_core::types::error::GatewayError;

/// API 服务器
pub struct Server {
    state: AppState,
    config: Arc<easybot_core::types::config::ServerConfig>,
}

impl Server {
    /// 创建服务器实例
    pub fn new(state: AppState, config: easybot_core::types::config::ServerConfig) -> Self {
        Self {
            state,
            config: Arc::new(config),
        }
    }

    /// 构建路由器（委托给公共函数）
    fn build_router(&self) -> Router {
        create_router(self.state.clone())
    }

    /// Bearer Token 认证中间件
    ///
    /// 从 Authorization 头中提取 Bearer token，通过 ApiKeyManager 验证。
    /// 验证通过后将 AuthInfo 注入请求扩展，供下游处理器使用。
    /// 验证失败返回 401。
    async fn auth_middleware(
        State(state): State<AppState>,
        req: Request<axum::body::Body>,
        next: Next,
    ) -> Response {
        let auth_header = req
            .headers()
            .get(header::AUTHORIZATION)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.strip_prefix("Bearer "));

        match auth_header {
            Some(key) => match state.auth_manager.authenticate(key).await {
                Ok(auth_info) => {
                    // 只有**持久（客户）凭据**参与计费：临时管理会话（管理后台登录后
                    // 签发的 ephemeral key）不写用量账本、不计 per-key 指标。
                    // 否则日志页 1s / 指标页 10s / 概览页 5s 的页面轮询会以
                    // “Key 清单里不存在的 key_id”身份每天写 86,400 行账本，
                    // 既污染 `GET /api/v1/usage` 对账，也制造无谓写事务（#247 同类）。
                    let durable = auth_info.durable;
                    if durable && !state.auth_manager.metering_ready() {
                        tracing::error!(key_id = %auth_info.id, "rejecting authenticated request because durable usage metering is unavailable");
                        return ApiError(GatewayError::StorageError(
                            "durable usage metering is unavailable".into(),
                        ))
                        .into_response();
                    }
                    let mut req = req;
                    let key_id = auth_info.id.clone();
                    let subject_id = auth_info.subject_id.clone();
                    req.extensions_mut().insert(auth_info);
                    let response = next.run(req).await;
                    if durable {
                        if let Some(ref metrics) = state.metrics {
                            metrics.record_api_key_request(&key_id, response.status().as_u16());
                        }
                        if let Err(error) = state
                            .auth_manager
                            .record_usage(&key_id, &subject_id, response.status().as_u16())
                            .await
                        {
                            tracing::error!(key_id, %error, "failed to persist authenticated API usage");
                        }
                    }
                    response
                }
                Err(_) => {
                    if let Some(ref metrics) = state.metrics {
                        metrics.record_auth_failure("invalid_key");
                    }
                    ApiError(GatewayError::AuthFailed("Invalid API key".into())).into_response()
                }
            },
            None => {
                if let Some(ref metrics) = state.metrics {
                    metrics.record_auth_failure("missing_header");
                }
                ApiError(GatewayError::AuthFailed(
                    "Missing or invalid Authorization header. Expected: Bearer <api-key>".into(),
                ))
                .into_response()
            }
        }
    }

    /// 权限检查中间件
    ///
    /// 在认证中间件之后运行，根据请求路径和方法判断所需权限，
    /// 从 request extensions 中读取 AuthInfo 进行权限校验。
    /// 认证失败返回 401，权限不足返回 403。
    async fn permission_middleware(
        State(state): State<AppState>,
        req: Request<axum::body::Body>,
        next: Next,
    ) -> Response {
        let auth = match req.extensions().get::<easybot_core::auth::AuthInfo>() {
            Some(auth) => auth.clone(),
            None => {
                return ApiError(GatewayError::AuthFailed("Authentication required".into()))
                    .into_response();
            }
        };

        // SECURITY: Use prefix-based matching against the API base path.
        // Strip the base path prefix to get the route path, then match exactly.
        let base = "/api/v1";
        let path = req.uri().path().to_string();
        // Axum strips the nesting prefix before route middleware runs. Accept
        // both forms so authorization cannot silently disappear depending on
        // router composition. This middleware is attached only to protected
        // API routes, so a prefix-free path is still an API path.
        let route_path = path.strip_prefix(base).unwrap_or(&path);

        // The metrics path is configurable. Handle it before the static route
        // table so no custom metrics endpoint can accidentally fall through as
        // an authenticated-but-unprivileged route.
        let configured_metrics_path = state.config.api.metrics.path.as_str();
        let full_metrics_path = format!("{base}{configured_metrics_path}");
        if req.method() == Method::GET
            && (route_path == configured_metrics_path || path == full_metrics_path)
        {
            return match require_permission(&auth, Permission::MetricsRead) {
                Ok(()) => next.run(req).await,
                Err(error) => ApiError(error).into_response(),
            };
        }

        let Some(required) = required_permission(req.method(), route_path) else {
            return next.run(req).await;
        };

        match require_permission(&auth, required) {
            Ok(()) => next.run(req).await,
            Err(e) => ApiError(e).into_response(),
        }
    }

    /// 启动服务器（支持优雅关闭）
    ///
    /// `shutdown_signal` 是一个 Future，当它完成时服务器开始优雅关闭：
    /// 停止接受新连接，等待现有请求完成。
    /// 返回 JoinHandle 以便在关闭时等待服务器完全停止。
    ///
    /// # TLS 说明
    ///
    /// 应用监听器仅支持 HTTP，TLS 终止由基础设施层完成（反向代理 Caddy/nginx，或
    /// 负载均衡器）。`server.tls.enabled=true` 会被**显式拒绝**（避免"配了证书以为生效"）；
    /// 生产门禁同样拒绝该配置（`validate_production_config`）。
    /// 加载 `server.tls` 证书并构建 rustls 配置（未启用返回 `None`）。
    ///
    /// 校验：certFile/keyFile 非空且可读；PEM 解析出 ≥1 张证书与私钥；
    /// Unix 下 key 文件权限过宽（group/other 可读）时告警（不拒绝启动）。
    fn load_tls_config(
        tls: &easybot_core::types::config::TlsConfig,
    ) -> Result<Option<Arc<rustls::ServerConfig>>, std::io::Error> {
        use rustls::pki_types::{CertificateDer, PrivateKeyDer};
        if !tls.enabled {
            return Ok(None);
        }
        let invalid = |msg: String| std::io::Error::new(std::io::ErrorKind::InvalidInput, msg);
        if tls.cert_file.trim().is_empty() || tls.key_file.trim().is_empty() {
            return Err(invalid(
                "server.tls.enabled requires non-empty certFile and keyFile".into(),
            ));
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            if let Ok(meta) = std::fs::metadata(&tls.key_file) {
                let mode = meta.permissions().mode() & 0o777;
                if mode & 0o077 != 0 {
                    tracing::warn!(
                        path = %tls.key_file,
                        mode = format!("{mode:o}"),
                        "TLS private key file is readable by group/other; chmod 600 recommended"
                    );
                }
            }
        }
        let cert_bytes = std::fs::read(&tls.cert_file)
            .map_err(|e| invalid(format!("cannot read TLS certFile {}: {e}", tls.cert_file)))?;
        let key_bytes = std::fs::read(&tls.key_file)
            .map_err(|e| invalid(format!("cannot read TLS keyFile {}: {e}", tls.key_file)))?;
        let certs: Vec<CertificateDer<'static>> = parse_pem_certs(&cert_bytes)
            .map_err(|e| invalid(format!("invalid PEM certificate {}: {e}", tls.cert_file)))?;
        if certs.is_empty() {
            return Err(invalid(format!(
                "no certificate found in {}",
                tls.cert_file
            )));
        }
        let key: PrivateKeyDer<'static> = parse_pem_private_key(&key_bytes)
            .map_err(|e| invalid(format!("invalid PEM private key {}: {e}", tls.key_file)))?;
        let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
        let mut cfg = rustls::ServerConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .map_err(|e| invalid(format!("TLS protocol config error: {e}")))?
            .with_no_client_auth()
            .with_single_cert(certs, key)
            .map_err(|e| invalid(format!("TLS certificate/key mismatch: {e}")))?;
        cfg.alpn_protocols = vec![b"h2".to_vec(), b"http/1.1".to_vec()];
        Ok(Some(Arc::new(cfg)))
    }

    pub async fn start(
        &self,
        shutdown_signal: impl Future<Output = ()> + Send + 'static,
    ) -> Result<tokio::task::JoinHandle<()>, std::io::Error> {
        let tls_config = Self::load_tls_config(&self.config.tls)?;
        let addr = format!("{}:{}", self.config.host, self.config.port);

        let listener = tokio::net::TcpListener::bind(&addr).await.map_err(|e| {
            // 端口占用是最常见的启动失败：裸 `os error 98` 无法指导用户操作。
            let hint = if e.kind() == std::io::ErrorKind::AddrInUse {
                format!(
                    "（端口 {addr} 已被占用：改 gateway.yaml 的 server.port / 设置 EASYBOT_PORT，\
                     或用 `ss -ltnp | grep {port}` 找到占用进程）",
                    port = self.config.port
                )
            } else if e.kind() == std::io::ErrorKind::PermissionDenied {
                format!("（无权限绑定 {addr}：1024 以下端口需要特权，或改用非特权端口）")
            } else {
                String::new()
            };
            std::io::Error::new(e.kind(), format!("无法在 {addr} 监听{hint}: {e}"))
        })?;
        let router = self.build_router();

        let handle = match tls_config {
            Some(cfg) => {
                info!("API server listening on https://{}", addr);
                let acceptor = tokio_rustls::TlsAcceptor::from(cfg);
                let tls_listener = TlsListener {
                    inner: listener,
                    acceptor,
                };
                tokio::spawn(async move {
                    axum::serve(
                        tls_listener,
                        router.into_make_service_with_connect_info::<TlsConnectInfo>(),
                    )
                    .with_graceful_shutdown(shutdown_signal)
                    .await
                    .expect("API server failed");
                })
            }
            None => {
                info!("API server listening on http://{}", addr);
                tokio::spawn(async move {
                    axum::serve(
                        listener,
                        router.into_make_service_with_connect_info::<std::net::SocketAddr>(),
                    )
                    .with_graceful_shutdown(shutdown_signal)
                    .await
                    .expect("API server failed");
                })
            }
        };

        Ok(handle)
    }
}

/// 解析 PEM 文本中的指定标签块为原始 DER 字节（最小实现，避免引入已停止维护的
/// `rustls-pemfile`——cargo-deny 会拦截其 unmaintained advisory）。
fn pem_blocks(input: &[u8], label: &str) -> Result<Vec<Vec<u8>>, String> {
    use base64::Engine as _;
    let text = std::str::from_utf8(input).map_err(|_| "PEM is not valid UTF-8".to_string())?;
    let begin = format!("-----BEGIN {label}-----");
    let end = format!("-----END {label}-----");
    let mut out = Vec::new();
    let mut rest = text;
    while let Some(start) = rest.find(&begin) {
        let after = &rest[start + begin.len()..];
        let Some(stop) = after.find(&end) else {
            break;
        };
        let body: String = after[..stop]
            .chars()
            .filter(|c| !c.is_whitespace())
            .collect();
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(body.as_bytes())
            .map_err(|e| format!("invalid base64 in PEM block: {e}"))?;
        out.push(bytes);
        rest = &after[stop + end.len()..];
    }
    Ok(out)
}

/// 解析 PEM 证书链（一个或多个 CERTIFICATE 块）
fn parse_pem_certs(
    input: &[u8],
) -> Result<Vec<rustls::pki_types::CertificateDer<'static>>, String> {
    Ok(pem_blocks(input, "CERTIFICATE")?
        .into_iter()
        .map(rustls::pki_types::CertificateDer::from)
        .collect())
}

/// 解析 PEM 私钥（支持 PKCS#8 / PKCS#1 RSA / SEC1 EC）
fn parse_pem_private_key(
    input: &[u8],
) -> Result<rustls::pki_types::PrivateKeyDer<'static>, String> {
    use rustls::pki_types::{
        PrivateKeyDer, PrivatePkcs1KeyDer, PrivatePkcs8KeyDer, PrivateSec1KeyDer,
    };
    if let Some(bytes) = pem_blocks(input, "PRIVATE KEY")?.into_iter().next() {
        return Ok(PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(bytes)));
    }
    if let Some(bytes) = pem_blocks(input, "RSA PRIVATE KEY")?.into_iter().next() {
        return Ok(PrivateKeyDer::Pkcs1(PrivatePkcs1KeyDer::from(bytes)));
    }
    if let Some(bytes) = pem_blocks(input, "EC PRIVATE KEY")?.into_iter().next() {
        return Ok(PrivateKeyDer::Sec1(PrivateSec1KeyDer::from(bytes)));
    }
    Err("no supported PEM private key block found".to_string())
}

/// TLS 监听器：在 TCP accept 后完成 rustls 握手，交给 axum 统一处理（REST/WS/管理后台）。
///
/// 握手失败的连接（扫描器/错误协议）仅记 debug 日志并忽略，不影响其它连接。
struct TlsListener {
    inner: tokio::net::TcpListener,
    acceptor: tokio_rustls::TlsAcceptor,
}

/// TLS 分支的连接信息 newtype（孤儿规则要求本地类型实现 `Connected`；
/// rate_limit 会同时识别 `ConnectInfo<SocketAddr>` 与本类型）。
#[derive(Debug, Clone, Copy)]
pub struct TlsConnectInfo(pub std::net::SocketAddr);

impl axum::extract::connect_info::Connected<axum::serve::IncomingStream<'_, TlsListener>>
    for TlsConnectInfo
{
    fn connect_info(stream: axum::serve::IncomingStream<'_, TlsListener>) -> Self {
        Self(*stream.remote_addr())
    }
}

impl axum::serve::Listener for TlsListener {
    type Io = tokio_rustls::server::TlsStream<tokio::net::TcpStream>;
    type Addr = std::net::SocketAddr;

    async fn accept(&mut self) -> (Self::Io, Self::Addr) {
        loop {
            match self.inner.accept().await {
                Ok((stream, addr)) => match self.acceptor.accept(stream).await {
                    Ok(tls_stream) => return (tls_stream, addr),
                    Err(error) => {
                        tracing::debug!(%error, "TLS handshake failed");
                    }
                },
                Err(error) => {
                    tracing::warn!(%error, "TCP accept error");
                    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
                }
            }
        }
    }

    fn local_addr(&self) -> std::io::Result<Self::Addr> {
        self.inner.local_addr()
    }
}

/// 管理后台 / 探针的高频轮询路径：这些请求不携带业务语义，`info` 级别下纯属噪音。
///
/// 覆盖 `/logs`（日志页 1s 轮询）、`/system`（概览页 5s）、`/metrics`（指标页 10s，
/// 也就是 Prometheus 抓取端点）、`/health` 与 `/live`（Docker healthcheck 30s、
/// 负载均衡探针）、`/ready`（编排系统 readiness 探针），以及开发期页面自动刷新
/// 的 `/admin/_dev/revision`（1s，仅 `EASYBOT_DEV_ASSETS=1`）。
///
/// **按配置归一化**：`api.base_path`（默认 `/api/v1`）与 `api.metrics.path`
/// （默认 `/metrics`）都是可改的，写死绝对路径会让改过配置的部署重新被探针
/// 污染（日志降噪一直有这个小漏洞）。传入相对端点后，两者都跟着配置走。
///
/// **单一真值**：日志降噪（`security_headers_middleware`）与 Prometheus 指标
/// （`metrics::http_metrics_middleware`）必须共用这份名单。早先只有日志用它，
/// 指标照旧记账，于是容器空转时 `http_requests_total` 的 95% 是自己的
/// healthcheck，延迟直方图还被 ~0ms 的样本系统性拉低（#247）。
pub(crate) fn is_polling_path(path: &str, base_path: &str, metrics_path: &str) -> bool {
    // 去掉 API 基路径后比较相对端点：`/api/v1/live` → `/live`；
    // 不在基路径下的（`/health`、`/admin/_dev/...`）原样比较。
    // 基路径的尾斜杠先剔除（`api.base_path: "/"` 这类配置也让相对路径正确）。
    let base_path = base_path.trim_end_matches('/');
    let relative = path.strip_prefix(base_path).unwrap_or(path);

    // `api.metrics.path` 归一化为前导斜杠、无尾斜杠的形式。
    let configured_metrics = metrics_path.trim().trim_end_matches('/');
    let configured_metrics = if configured_metrics.starts_with('/') {
        configured_metrics.to_string()
    } else {
        format!("/{configured_metrics}")
    };

    const RELATIVE_EXACT: [&str; 3] = ["/live", "/ready", "/health"];
    RELATIVE_EXACT.contains(&relative)
        || relative == "/system"
        || relative == configured_metrics
        || relative == "/logs"
        || relative.starts_with("/admin/_dev/")
}

/// Helper: match adapter start/stop actions on dynamic platform segments.
/// e.g. "/adapters/{platform}/start" or "/adapters/{platform}/stop"
/// 请求所需的接口权限（`None` = 该路径不需要额外权限校验）。
///
/// **单一真值**：认证中间件和 `POST /api-keys/{id}/debug`（调试面板的
/// 「这个 Key 能不能打这个接口」模拟）都必须走这里，否则调试结论会与真实
/// 鉴权规则不一致 —— 一个说通、一个 403，用户只会更困惑。
pub(crate) fn required_permission(method: &Method, route_path: &str) -> Option<Permission> {
    let required = match (method, route_path) {
        (
            &Method::POST,
            "/adapters/telegram/start"
            | "/adapters/qq/start"
            | "/adapters/discord/start"
            | "/adapters/feishu/start"
            | "/adapters/wechat/start",
        ) => Permission::AdaptersManage,
        (
            &Method::POST,
            "/adapters/telegram/stop"
            | "/adapters/qq/stop"
            | "/adapters/discord/stop"
            | "/adapters/feishu/stop"
            | "/adapters/wechat/stop",
        ) => Permission::AdaptersManage,
        // Fallback: match by path prefix for dynamic segments
        (method, _p) if matches_adapter_action(method, route_path) => Permission::AdaptersManage,
        // 改管理后台密码属于「管理配置」级别操作：要求 ConfigWrite，
        // 且 handler 内部还会校验当前密码。
        (&Method::POST, _) if route_path == "/admin/password" => Permission::ConfigWrite,
        (&Method::PUT, _) if route_path == "/config" => Permission::ConfigWrite,
        (&Method::GET, _) if route_path == "/config" => Permission::ConfigRead,
        (&Method::POST, _) if route_path == "/messages/send" => Permission::MessagesSend,
        (&Method::POST, _) if route_path == "/messages/batch-send" => Permission::MessagesSend,
        (&Method::POST, _) if route_path == "/callbacks/answer" => Permission::MessagesSend,
        (&Method::POST, _) if route_path.starts_with("/messages/deliveries/") => {
            Permission::MessagesSend
        }
        (&Method::PUT, _) if route_path.starts_with("/messages/") => Permission::MessagesSend,
        (&Method::DELETE, _) if route_path.starts_with("/messages/") => Permission::MessagesSend,
        (&Method::GET, _) if route_path == "/messages" => Permission::MessagesRead,
        (&Method::GET, _) if route_path == "/messages/deliveries" => Permission::MessagesRead,
        (&Method::POST, _) if route_path == "/sessions/batch-delete" => Permission::SessionsManage,
        (&Method::DELETE, _) if route_path.starts_with("/sessions/") => Permission::SessionsManage,
        (&Method::PUT, _) if route_path.starts_with("/sessions/") => Permission::SessionsManage,
        (&Method::GET, _) if route_path.starts_with("/sessions") => Permission::SessionsRead,
        (&Method::GET, _) if route_path.starts_with("/adapters") => Permission::AdaptersRead,
        // bot 实例管理：读复用 AdaptersRead，写复用 AdaptersManage
        (&Method::GET, _) if route_path.starts_with("/bots") => Permission::AdaptersRead,
        (_, _) if route_path.starts_with("/bots") => Permission::AdaptersManage,
        // WebSocket upgrade
        (&Method::GET, _) if route_path == "/ws" => Permission::WebSocketConnect,
        // API Key management
        (_, _) if route_path.starts_with("/api-keys") => Permission::ApiKeysManage,
        (_, _) if route_path.starts_with("/subjects/") => Permission::ApiKeysManage,
        (&Method::GET, _) if route_path == "/system" || route_path == "/system/update-check" => {
            Permission::SystemRead
        }
        (&Method::GET, _) if route_path == "/audit-events" => Permission::AuditRead,
        (&Method::GET, _) if route_path == "/usage" => Permission::BillingRead,
        (&Method::GET, _) if route_path == "/billing/events" => Permission::BillingRead,
        (&Method::POST, _) if route_path == "/billing/events" => Permission::BillingWrite,
        (&Method::GET, _) if route_path == "/logs" => Permission::LogsRead,
        // Chats endpoints require adapters read
        (&Method::GET, _) if route_path.starts_with("/chats") => Permission::AdaptersRead,
        // 声明式规则包（Rules，E13）
        (&Method::GET, _) if route_path == "/rules" || route_path == "/rules/hits" => {
            Permission::PluginsRead
        }
        (&Method::POST, _) if route_path == "/rules/reload" => Permission::PluginsManage,
        // 插件管理（plugin-system 特性）
        #[cfg(feature = "plugin-system")]
        (&Method::GET, _) if route_path.starts_with("/plugins") => Permission::PluginsRead,
        #[cfg(feature = "plugin-system")]
        (_, _) if route_path.starts_with("/plugins/install") => Permission::PluginsManage,
        #[cfg(feature = "plugin-system")]
        (&Method::DELETE, _) if route_path.starts_with("/plugins/") => Permission::PluginsManage,
        #[cfg(feature = "plugin-system")]
        (&Method::POST, _) if route_path.starts_with("/plugins/") => Permission::PluginsManage,
        _ => return None,
    };
    Some(required)
}

fn matches_adapter_action(method: &Method, path: &str) -> bool {
    if !path.starts_with("/adapters/") {
        return false;
    }
    let parts: Vec<&str> = path.split('/').collect();
    // Expected: ["", "adapters", "{platform}", "start"|"stop"]
    if parts.len() == 4 && (method == Method::POST) {
        matches!(parts[3], "start" | "stop")
    } else {
        false
    }
}

/// `/openapi.json`（`api.openapi_public: false` 时）：必须带有效 Bearer api-key。
///
/// 不挂在认证中间件链上（该链路会记录计量并要求 key 的权限），这里只做「是不是
/// 持有有效 key」的最小判断：能认证通过就返回规格，否则 401 且不透露任何 schema。
async fn openapi_authenticated(State(state): State<AppState>, headers: HeaderMap) -> Response {
    let provided = headers
        .get(header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.strip_prefix("Bearer "));
    match provided {
        Some(key) if state.auth_manager.authenticate(key).await.is_ok() => {
            let spec = ApiDoc::openapi();
            match spec.to_json() {
                Ok(body) => ([(header::CONTENT_TYPE, "application/json")], body).into_response(),
                Err(error) => {
                    tracing::error!(%error, "failed to serialize OpenAPI spec");
                    ApiError(GatewayError::Internal(
                        "failed to serialize OpenAPI spec".into(),
                    ))
                    .into_response()
                }
            }
        }
        _ => ApiError(GatewayError::Unauthorized(
            "OpenAPI spec requires an API key (set api.openapi_public: true for local development)"
                .into(),
        ))
        .into_response(),
    }
}

/// CSP, anti-caching and correlation headers.
async fn security_headers_middleware(
    State(state): State<AppState>,
    mut req: Request<axum::body::Body>,
    next: Next,
) -> Response {
    // 页面脚本由 build.rs 内联进单个 HTML，不能靠 `script-src 'self'` 放行；
    // 也不能留 `'unsafe-inline'`（XSS 可以直接执行注入脚本）。方案：每次响应
    // 生成一个 nonce（#242），页面 handler 用 `CspNonce::stamp` 打到 `<script>` 上。
    let nonce = crate::csp::CspNonce::generate();
    req.extensions_mut().insert(nonce.clone());
    let csp_value = crate::csp::policy(&nonce.0);
    let sensitive_response = req.uri().path().starts_with("/api/")
        || req.uri().path().starts_with("/admin")
        || req.uri().path().starts_with("/swagger")
        || req.uri().path() == "/openapi.json";
    let request_id = uuid::Uuid::now_v7().to_string();
    let method = req.method().clone();
    let path = req.uri().path().to_string();
    let started = std::time::Instant::now();
    let response = next.run(req).await;
    let (mut parts, body) = response.into_parts();
    let elapsed_ms = started.elapsed().as_millis();
    // 高频轮询端点（管理后台日志页 1s、概览页 5s/10s、容器 healthcheck 30s）
    // 在 info 级别下能轻松刷出每天数 MB 的日志（见 #204），降到 debug：
    // `--debug` 或 `RUST_LOG=easybot_api=debug` 时仍可看到。
    // 名单同时决定 Prometheus 记账（探针流量不进 `http_requests_total`）。
    let quiet = is_polling_path(
        &path,
        &state.config.api.base_path,
        &state.config.api.metrics.path,
    );
    if quiet {
        tracing::debug!(
            "request completed request_id={} method={} path={} status={} elapsed_ms={}",
            request_id,
            method,
            path,
            parts.status.as_u16(),
            elapsed_ms
        );
    } else {
        tracing::info!(
            "request completed request_id={} method={} path={} status={} elapsed_ms={}",
            request_id,
            method,
            path,
            parts.status.as_u16(),
            elapsed_ms
        );
    }

    // Content-Security-Policy（nonce 每次响应不同，因此不能是静态 HeaderValue）
    match axum::http::HeaderValue::from_str(&csp_value) {
        Ok(value) => {
            parts.headers.insert(header::CONTENT_SECURITY_POLICY, value);
        }
        Err(error) => tracing::error!(%error, "failed to build CSP header"),
    }

    // Prevent clickjacking
    parts.headers.insert(
        header::HeaderName::from_static("x-frame-options"),
        axum::http::HeaderValue::from_static("DENY"),
    );

    // Prevent MIME type sniffing
    parts.headers.insert(
        header::HeaderName::from_static("x-content-type-options"),
        axum::http::HeaderValue::from_static("nosniff"),
    );

    // HSTS (only meaningful over HTTPS, but safe to always include)
    parts.headers.insert(
        header::STRICT_TRANSPORT_SECURITY,
        axum::http::HeaderValue::from_static("max-age=31536000; includeSubDomains"),
    );

    parts.headers.insert(
        header::HeaderName::from_static("referrer-policy"),
        axum::http::HeaderValue::from_static("no-referrer"),
    );
    parts.headers.insert(
        header::HeaderName::from_static("permissions-policy"),
        axum::http::HeaderValue::from_static("camera=(), microphone=(), geolocation=()"),
    );
    parts.headers.insert(
        header::HeaderName::from_static("x-request-id"),
        axum::http::HeaderValue::from_str(&request_id)
            .expect("generated request ID is a valid header value"),
    );
    if sensitive_response {
        parts.headers.insert(
            header::CACHE_CONTROL,
            axum::http::HeaderValue::from_static("no-store, max-age=0"),
        );
        parts.headers.insert(
            header::PRAGMA,
            axum::http::HeaderValue::from_static("no-cache"),
        );
    }

    Response::from_parts(parts, body)
}

/// 构建 axum Router 实例
///
/// 作为公共函数暴露，以便测试代码可以直接使用。
/// 构造包含所有路由（公共 + 受保护）、中间件（认证、限流）和 Swagger UI 的路由器。
pub fn create_router(state: AppState) -> Router {
    // ── 共享速率限制器桶池（所有路由共用同一 DashMap 和 cleanup 任务）──
    let shared_buckets: Arc<
        dashmap::DashMap<
            String,
            Arc<tokio::sync::RwLock<crate::middleware::rate_limit::SlidingWindow>>,
        >,
    > = Arc::new(dashmap::DashMap::new());
    crate::middleware::rate_limit::RateLimiter::start_shared_cleanup(&shared_buckets);

    // ── 公共路由（无需认证）──

    // 健康检查
    let mut public_routes = Router::new()
        .route("/health", get(routes::health::health_check))
        .route("/live", get(routes::health::live))
        .route("/ready", get(routes::health::ready));

    // ── 公共路由速率限制器（宽松：120 req/min，突发 20）──
    const PUBLIC_RATE_LIMIT_RPM: u64 = 120;
    const PUBLIC_RATE_LIMIT_BURST: u32 = 20;
    let public_rate_limiter = crate::middleware::rate_limit::RateLimiter::with_shared_buckets(
        shared_buckets.clone(),
        crate::middleware::rate_limit::RateLimitConfig {
            enabled: state.config.api.rate_limit.enabled,
            requests_per_minute: PUBLIC_RATE_LIMIT_RPM,
            burst_size: PUBLIC_RATE_LIMIT_BURST,
        },
    );
    public_routes = public_routes.route_layer(middleware::from_fn_with_state(
        public_rate_limiter,
        crate::middleware::rate_limit::rate_limit_middleware,
    ));

    // ── 速率限制器（受保护路由，共用桶池）──
    let rl_config = easybot_core::types::config::RateLimitConfig {
        enabled: state.config.api.rate_limit.enabled,
        requests_per_minute: state.config.api.rate_limit.requests_per_minute,
        burst_size: state.config.api.rate_limit.burst_size,
    };
    let rate_limiter = crate::middleware::rate_limit::RateLimiter::with_shared_buckets(
        shared_buckets.clone(),
        crate::middleware::rate_limit::RateLimitConfig {
            enabled: rl_config.enabled,
            requests_per_minute: rl_config.requests_per_minute,
            burst_size: rl_config.burst_size,
        },
    );

    // ── 受保护路由（需要 Bearer Token 认证）──

    let config_routes = Router::new()
        .route("/config", get(routes::config::get_config))
        .route("/config", put(routes::config::update_config))
        .layer(RequestBodyLimitLayer::new(256 * 1024));

    let protected_routes = Router::new()
        // bot 实例管理（RFC-0002）：按 bot_id 增删改查 + 启停，热生效
        // 注意：实例列表只有 /bots；`/adapters` 仅保留按平台启停/状态（传输层控制）。
        // 已注册的 transport **类型**（新建 bot 的下拉数据源；实例见 /bots）
        .route("/bots/platforms", get(routes::bots::list_bot_platforms))
        .route(
            "/bots",
            get(routes::bots::list_bots)
                .post(routes::bots::create_bot)
                .layer(RequestBodyLimitLayer::new(16 * 1024)),
        )
        // 清理（默认 dry-run，先给清单再执行）
        .route(
            "/bots/cleanup",
            post(routes::bots::cleanup_bots).layer(RequestBodyLimitLayer::new(4 * 1024)),
        )
        .route(
            "/bots/{id}",
            get(routes::bots::get_bot)
                .patch(routes::bots::update_bot)
                .delete(routes::bots::delete_bot)
                .layer(RequestBodyLimitLayer::new(16 * 1024)),
        )
        .route("/bots/{id}/repair", post(routes::bots::repair_bot))
        .route("/bots/{id}/login", get(routes::bots::get_bot_login))
        .route("/bots/{id}/start", post(routes::bots::start_bot))
        .route("/bots/{id}/stop", post(routes::bots::stop_bot))
        .route(
            "/adapters/{platform}/start",
            post(routes::adapters::start_adapter).layer(RequestBodyLimitLayer::new(4 * 1024)),
        )
        .route(
            "/adapters/{platform}/stop",
            post(routes::adapters::stop_adapter),
        )
        .route(
            "/adapters/{platform}/status",
            get(routes::adapters::adapter_status),
        )
        // 消息
        .route("/messages/send", post(routes::messages::send_message))
        .route(
            "/messages/batch-send",
            post(routes::messages::batch_send).layer(RequestBodyLimitLayer::new(128 * 1024)),
        )
        .route(
            "/callbacks/answer",
            post(routes::messages::answer_callback).layer(RequestBodyLimitLayer::new(8 * 1024)),
        )
        .route(
            "/messages/deliveries",
            get(routes::messages::list_deliveries),
        )
        .route(
            "/messages/deliveries/{delivery_id}/reconcile",
            post(routes::messages::reconcile_delivery).layer(RequestBodyLimitLayer::new(8 * 1024)),
        )
        .route(
            "/messages/{message_id}",
            put(routes::messages::edit_message).layer(RequestBodyLimitLayer::new(256 * 1024)),
        )
        .route(
            "/messages/{message_id}",
            delete(routes::messages::delete_message).layer(RequestBodyLimitLayer::new(8 * 1024)),
        )
        .route("/messages", get(routes::messages::message_history))
        .route("/admin/logout", post(routes::admin::admin_logout))
        .route(
            "/admin/password",
            post(routes::admin::change_admin_password).layer(RequestBodyLimitLayer::new(4 * 1024)),
        )
        // 会话
        .route("/sessions", get(routes::sessions::list_sessions))
        .route("/sessions/{key}", get(routes::sessions::get_session))
        .route("/sessions/{key}", put(routes::sessions::update_session))
        .route(
            "/sessions/batch-delete",
            post(routes::sessions::batch_delete_sessions),
        )
        .route("/sessions/{key}", delete(routes::sessions::delete_session))
        .route(
            "/sessions/{key}/export",
            get(routes::sessions::export_session_data),
        )
        // 聊天
        .route("/chats/{platform}", get(routes::chats::list_chats))
        .route("/chats/{platform}/{chat_id}", get(routes::chats::get_chat))
        .merge(config_routes)
        // 系统信息（管理后台概览页）
        .route("/system", get(routes::system::system_info))
        // 版本更新检查
        .route("/system/update-check", get(routes::update::update_check))
        // 日志查询（管理后台日志页）
        .route("/logs", get(routes::logs::log_entries))
        // API Key 管理
        .route(
            "/api-keys",
            get(routes::admin::list_api_keys)
                .post(routes::admin::create_api_key)
                .layer(RequestBodyLimitLayer::new(32 * 1024)),
        )
        .route("/api-keys/types", get(routes::admin::list_api_key_types))
        .route(
            "/api-keys/rotations",
            get(routes::admin::list_rotation_transitions),
        )
        .route(
            "/api-keys/rotations/{source_id}/{replacement_id}/reconcile",
            post(routes::admin::reconcile_rotation_transition)
                .layer(RequestBodyLimitLayer::new(4 * 1024)),
        )
        .route("/api-keys/{id}", delete(routes::admin::revoke_api_key))
        .route(
            "/api-keys/{id}/rotate",
            post(routes::admin::rotate_api_key).layer(RequestBodyLimitLayer::new(4 * 1024)),
        )
        .route("/api-keys/{id}/purge", delete(routes::admin::purge_api_key))
        // 调试面板：**服务端模拟**一次请求（状态/接口权限/Target 授权/配额），
        // 不需要把明文 Key 交给浏览器 —— 判定结论与真实鉴权共用同一张权限表。
        .route(
            "/api-keys/{id}/debug",
            post(routes::apikey_debug::debug_api_key),
        );
    let protected_routes = protected_routes
        .route(
            "/subjects/{subject_id}/target-grants",
            get(routes::admin::list_target_grants)
                .post(routes::admin::create_target_grant)
                .layer(RequestBodyLimitLayer::new(16 * 1024)),
        )
        .route(
            "/subjects/{subject_id}/target-grants/{grant_id}",
            delete(routes::admin::delete_target_grant),
        );
    let protected_routes =
        protected_routes.route("/audit-events", get(routes::admin::list_audit_events));
    let protected_routes = protected_routes.route("/usage", get(routes::admin::list_usage));
    let protected_routes = protected_routes.route(
        "/billing/events",
        get(routes::billing::list_billing_events)
            .post(routes::billing::create_billing_event)
            .layer(RequestBodyLimitLayer::new(16 * 1024)),
    );

    // ── 插件管理（plugin-system 特性）──
    #[cfg(feature = "plugin-system")]
    let protected_routes = protected_routes
        .route("/plugins", get(routes::plugins::list_plugins))
        .route("/plugins/catalog", get(routes::plugins::catalog_plugins))
        .route(
            "/plugins/install",
            post(routes::plugins::install_plugin).layer(RequestBodyLimitLayer::new(32 * 1024)),
        )
        .route(
            "/plugins/{name}",
            delete(routes::plugins::uninstall_plugin).layer(RequestBodyLimitLayer::new(4 * 1024)),
        )
        .route(
            "/plugins/{name}/enable",
            post(routes::plugins::enable_plugin).layer(RequestBodyLimitLayer::new(4 * 1024)),
        )
        .route(
            "/plugins/{name}/disable",
            post(routes::plugins::disable_plugin).layer(RequestBodyLimitLayer::new(4 * 1024)),
        )
        .route(
            "/plugins/check-update",
            post(routes::plugins::check_update).layer(RequestBodyLimitLayer::new(4 * 1024)),
        )
        .route(
            "/plugins/revocations",
            get(routes::plugins::get_revocations),
        )
        .route(
            "/plugins/revocations/refresh",
            post(routes::plugins::refresh_revocations).layer(RequestBodyLimitLayer::new(4 * 1024)),
        );

    // ── 规则包（Rules）与命中日志（E13，不依赖 plugin-system 特性）──
    let protected_routes = protected_routes
        .route("/rules", get(routes::rules::list_rules))
        .route("/rules/hits", get(routes::rules::list_rule_hits))
        .route("/rules/reload", post(routes::rules::reload_rules));

    // ── 指标端点（需认证：Prometheus 抓取可能不支持 Bearer token，
    // 生产环境建议通过反向代理 IP 白名单控制访问）──
    let protected_routes = if state.metrics.is_some() {
        protected_routes.route(
            &state.config.api.metrics.path,
            get(crate::metrics::metrics_handler),
        )
    } else {
        protected_routes
    };

    let protected_routes = protected_routes
        // 速率限制中间件（最内层，最后执行）
        .route_layer(middleware::from_fn_with_state(
            rate_limiter.clone(),
            crate::middleware::rate_limit::rate_limit_middleware,
        ))
        // 权限中间件（在认证之后执行，根据路径+方法检查权限）
        .route_layer(middleware::from_fn_with_state(
            state.clone(),
            Server::permission_middleware,
        ))
        // Per-subject commercial quota (auth runs first and injects AuthInfo).
        .route_layer(middleware::from_fn_with_state(
            state.clone(),
            crate::middleware::quota::key_quota_middleware,
        ))
        // 认证中间件（最外层，最先执行，注入 AuthInfo 到 extensions）
        .route_layer(middleware::from_fn_with_state(
            state.clone(),
            Server::auth_middleware,
        ));

    // 合并公共 + 受保护路由
    let api_routes = Router::new().merge(public_routes).merge(protected_routes);

    // ── WebSocket 路由（共用桶池）──
    let ws_rate_limiter = crate::middleware::rate_limit::RateLimiter::with_shared_buckets(
        shared_buckets.clone(),
        crate::middleware::rate_limit::RateLimitConfig {
            enabled: state.config.api.rate_limit.enabled,
            requests_per_minute: rl_config.requests_per_minute,
            burst_size: rl_config.burst_size,
        },
    );
    let ws_routes = Router::new()
        .route("/ws", get(routes::ws::ws_handler))
        .route_layer(middleware::from_fn_with_state(
            ws_rate_limiter,
            crate::middleware::rate_limit::rate_limit_middleware,
        ));
    let api_routes = api_routes.merge(ws_routes);

    // ── OpenAPI 规格 / API 文档入口 ──
    //
    // 默认**不公开**（`api.openapi_public: false`）：`/openapi.json` 需要 Bearer api-key
    // ——自动化工具（客户端生成、契约测试）仍能拿到规格，匿名扫描器拿不到。
    //
    // 人读的入口在**管理后台的「API 文档」标签页**（已认证，用带 nonce 的自有 JS 渲染）。
    // 曾经的 `/swagger`（utoipa 的 Swagger UI）在 CSP 收紧后必然白屏：它用无 nonce 的
    // `<script src>` 加载，而 `script-src 'nonce-…' 'strict-dynamic'` 不会执行这种脚本。
    // 现在 `/swagger` 只作为说明页，指引到管理后台。
    //
    // 理由：公开规格等于把完整攻击面（含全部管理路径及其参数结构）免费交给扫描器，
    // 反代一旦漏配某个 location 的鉴权，暴露的就是整套控制面。
    // 本地开发/受信网络用 `api.openapi_public: true`（或 `EASYBOT_OPENAPI_PUBLIC=true`）打开。
    let openapi_public = state.config.api.openapi_public;

    // ── HTTP 指标中间件（记录请求计数和耗时）──
    let metrics_middleware =
        middleware::from_fn_with_state(state.clone(), crate::metrics::http_metrics_middleware);

    // ── CORS 配置 ──
    // Use runtime flag instead of compile-time cfg!() to prevent
    // accidentally deploying debug builds with permissive CORS.
    let is_debug =
        std::env::var("EASYBOT_DEBUG_CORS").is_ok_and(|value| value.eq_ignore_ascii_case("true"));
    let cors = if is_debug {
        tracing::warn!("Permissive CORS enabled via EASYBOT_DEBUG_CORS — not for production!");
        CorsLayer::permissive()
    } else {
        let origins: Vec<_> = state
            .config
            .server
            .cors_allowed_origins
            .iter()
            .filter_map(|o| {
                let parsed = o.parse::<axum::http::HeaderValue>();
                if parsed.is_err() {
                    tracing::warn!("Invalid CORS origin '{}' ignored", o);
                }
                parsed.ok()
            })
            .collect();
        CorsLayer::new()
            .allow_origin(AllowOrigin::list(origins))
            .allow_methods([Method::GET, Method::POST, Method::PUT, Method::DELETE])
            .allow_headers([
                header::AUTHORIZATION,
                header::CONTENT_TYPE,
                header::HeaderName::from_static("idempotency-key"),
            ])
            .expose_headers([
                header::HeaderName::from_static("idempotency-replayed"),
                header::HeaderName::from_static("x-request-id"),
                header::HeaderName::from_static("x-ratelimit-limit"),
                header::HeaderName::from_static("x-ratelimit-remaining"),
                header::HeaderName::from_static("x-ratelimit-reset"),
                header::RETRY_AFTER,
            ])
    };

    // ── Admin login rate limiter (strict: 5 attempts/min per IP, 共用桶池) ──
    const ADMIN_LOGIN_RPM: u64 = 5;
    const ADMIN_LOGIN_BURST: u32 = 2;
    let admin_login_rl = crate::middleware::rate_limit::RateLimiter::with_shared_buckets(
        shared_buckets,
        crate::middleware::rate_limit::RateLimitConfig {
            enabled: state.config.api.rate_limit.enabled,
            requests_per_minute: ADMIN_LOGIN_RPM,
            burst_size: ADMIN_LOGIN_BURST,
        },
    );

    // ── 静态页面路由（无需认证）──

    // 首页 = 管理后台：未登录显示登录框，登录后直接进仪表盘。
    // 这样只有一个入口（`/`），不再有「落地页 → 点卡片 → 再登录」的两跳。
    let homepage = Router::new().route("/", get(routes::admin::admin_page));
    // 文档页
    let docs = Router::new().route("/docs", get(routes::docs::docs_page));
    // 管理后台（SPA + 密码登录 API，带严格的速率限制）
    // 严格限流只作用于**登录提交**：此前它挂在整条 /admin 路由上，
    // 于是「打开后台 → 登录 → 刷新」第 3 次就会被 429（burst 2、5 次/分钟），
    // 正常使用（含本地开发频繁刷新）都会被误伤。
    let admin_login = Router::new()
        .route(
            "/admin/login",
            post(routes::admin::admin_login).layer(RequestBodyLimitLayer::new(4 * 1024)),
        )
        .route_layer(middleware::from_fn_with_state(
            admin_login_rl,
            crate::middleware::rate_limit::rate_limit_middleware,
        ));

    // `/admin/session`：用 HttpOnly Cookie 换回管理会话的 Bearer key。
    // 与 `/admin/login` 同层（页面级，不走 API 鉴权中间件）——它本身就是认证入口。
    let admin_session = Router::new().route("/admin/session", get(routes::admin::admin_session));

    let admin = Router::new()
        .route("/admin", get(routes::admin::admin_page))
        .route("/admin/_dev/revision", get(routes::admin::dev_revision))
        .merge(admin_login)
        .merge(admin_session);

    // ── TraceLayer with sensitive header redaction ──
    // SECURITY: Authorization header values are not logged
    let trace_layer = TraceLayer::new_for_http()
        .make_span_with(tower_http::trace::DefaultMakeSpan::new().level(tracing::Level::DEBUG))
        .on_request(tower_http::trace::DefaultOnRequest::new().level(tracing::Level::DEBUG));

    // 基础路径
    let base_path = &state.config.api.base_path;
    let mut app = Router::new()
        .merge(homepage)
        .merge(docs)
        .merge(admin)
        // `/swagger` 保留为**说明页**（永远有内容）：Swagger UI 的 HTML 用无 nonce 的
        // `<script src=...>` 加载，与当前 CSP（nonce + strict-dynamic）不兼容 ——
        // 挂上去只会是白屏。API 文档已移到管理后台（已认证，见 `/admin` 的「API 文档」页）。
        .route("/swagger", get(routes::home::swagger_moved_page))
        .route("/swagger/", get(routes::home::swagger_moved_page));
    app = if openapi_public {
        // 只影响**匿名可读性**：规格交给任意客户端（本地开发 / 受信网络的工具链）。
        app.route("/openapi.json", get(routes::home::openapi_spec))
    } else {
        // 默认：规格需要 Bearer api-key（自动化工具仍然可用，匿名扫描器拿不到）。
        app.route("/openapi.json", get(openapi_authenticated))
    };
    app.nest(base_path, api_routes)
        .layer(trace_layer)
        .layer(RequestBodyLimitLayer::new(10 * 1024 * 1024)) // 10MB
        .layer(cors)
        .route_layer(metrics_middleware)
        .layer(middleware::from_fn_with_state(
            state.clone(),
            security_headers_middleware,
        ))
        .with_state(state.clone())
}

#[cfg(test)]
mod polling_path_tests {
    use super::is_polling_path;

    const BASE: &str = "/api/v1";
    const METRICS: &str = "/metrics";

    fn quiet(path: &str) -> bool {
        is_polling_path(path, BASE, METRICS)
    }

    #[test]
    fn polling_endpoints_are_quiet() {
        for path in [
            "/api/v1/live",
            "/api/v1/ready",
            "/api/v1/health",
            "/api/v1/system",
            "/api/v1/metrics",
            "/api/v1/logs",
            "/admin/_dev/revision",
            "/metrics",
            "/health",
        ] {
            assert!(quiet(path), "{path} should be quiet");
        }
    }

    #[test]
    fn business_endpoints_stay_at_info() {
        for path in [
            "/api/v1/messages/send",
            "/api/v1/sessions",
            "/api/v1/adapters/qq/start",
            "/api/v1/system/update-check",
            "/api/v1/logs/archive",
            "/api/v1/bots/live",
            "/api/v1/bots/bot-1/metrics",
            "/admin",
            "/ws",
        ] {
            assert!(!quiet(path), "{path} must stay at info");
        }
    }

    #[test]
    fn custom_base_path_and_metrics_path_are_still_quiet() {
        // `api.base_path` / `api.metrics.path` 都可配置：写死 `/api/v1` 会让
        // 改过配置的部署重新被探针污染（指标 + 日志）。
        assert!(is_polling_path("/v1/live", "/v1", "/prom"));
        assert!(is_polling_path("/v1/logs", "/v1", "/prom"));
        assert!(is_polling_path("/v1/system", "/v1", "/prom"));
        assert!(is_polling_path("/v1/prom", "/v1", "/prom"));
        assert!(is_polling_path("/v1/prom", "/v1", "prom"));
        assert!(!is_polling_path("/v1/bots", "/v1", "/prom"));
        // 基路径带尾斜杠 / 根路径时不能把相对端点弄丢
        assert!(is_polling_path("/v1/live", "/v1/", "/prom"));
        assert!(is_polling_path("/live", "/", "/metrics"));
        // 默认配置下旧写法（顶层 /metrics）仍然安静
        assert!(quiet("/metrics"));
    }

    #[test]
    fn tls_config_validation_rejects_missing_or_broken_files() {
        use easybot_core::types::config::TlsConfig;
        // 默认（未启用）→ None
        assert!(
            super::Server::load_tls_config(&TlsConfig::default())
                .unwrap()
                .is_none()
        );

        // enabled 但路径为空 → InvalidInput
        let tls = TlsConfig {
            enabled: true,
            ..Default::default()
        };
        let err = super::Server::load_tls_config(&tls).unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::InvalidInput);
        assert!(err.to_string().contains("certFile"));

        // 文件不存在 → InvalidInput
        let tls = TlsConfig {
            enabled: true,
            cert_file: "/nonexistent/cert.pem".into(),
            key_file: "/nonexistent/key.pem".into(),
        };
        let err = super::Server::load_tls_config(&tls).unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::InvalidInput);
        assert!(err.to_string().contains("certFile"));
    }
}
