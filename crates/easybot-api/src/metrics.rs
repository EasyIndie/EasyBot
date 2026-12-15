//! Prometheus 指标收集
//!
//! 提供 HTTP 请求指标与业务指标，并以 Prometheus 文本格式暴露在
//! `{api.base_path}{api.metrics.path}`（默认 `/api/v1/metrics`，**需要 Bearer api-key**）。
//! 抓取配置见 `docs/01 user-guide.md`「可观测性」。
//! 通过 Tower 中间件自动记录请求数量、持续时间和状态码。

use axum::{
    extract::{Extension, State},
    response::IntoResponse,
};
use prometheus::{CounterVec, Encoder, GaugeVec, HistogramVec, Opts, Registry, TextEncoder};
use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};
use tracing::warn;

use crate::AppState;

/// 指标注册表
///
/// 集中管理所有 Prometheus 指标，使用带标签的向量类型。
#[derive(Clone)]
pub struct MetricsRegistry {
    registry: Registry,
    /// HTTP 请求总数（标签: method, path, status）
    pub http_requests_total: CounterVec,
    /// HTTP 请求耗时（标签: method, path）
    pub http_request_duration_seconds: HistogramVec,
    /// 探针 / 后台轮询请求总数（标签: path, status）
    ///
    /// 与 `http_requests_total` **分开统计**：Docker healthcheck（30s）、负载均衡
    /// 探针与后台轮询（日志页 1s、概览页 5s/10s、指标页 10s）不携带业务语义。
    /// 混在一起会把真实请求量压成零头，并用 ~0ms 的样本把延迟直方图的
    /// p50/p95/p99 系统性拉低（#247）。
    pub probe_requests_total: CounterVec,
    /// 探针 / 后台轮询请求耗时（标签: path）
    pub probe_request_duration_seconds: HistogramVec,
    /// 活跃 WebSocket 连接数
    pub active_websocket_connections: GaugeVec,
    /// 入站消息总数（标签: platform=transport 类型, bot=路由身份）
    pub messages_inbound_total: CounterVec,
    /// 出站消息总数（标签: platform=transport 类型, bot=路由身份）
    pub messages_outbound_total: CounterVec,
    /// 适配器状态（标签: platform, bot；值: 1=connected, 0=disconnected）
    pub adapter_status: GaugeVec,
    /// 消息持久化队列深度（RFC-0002 §6.3 #1）
    pub persister_queue_depth: GaugeVec,
    /// 消息持久化队列溢出丢弃总数（D6：不落盘，但必须可见）
    pub persister_dropped_total: GaugeVec,
    /// 进行中的完整重连数量（健康监控有界并发；RFC-0002 §6.3 #2）
    pub reconnect_inflight: GaugeVec,
    /// 已认证 API 请求总数（标签: key_id, status_class）
    pub api_key_requests_total: CounterVec,
    /// API Key 认证失败总数
    pub api_auth_failures_total: CounterVec,
    /// Audit hash-chain integrity (1 valid, 0 invalid)
    pub audit_chain_integrity: GaugeVec,
    /// Durable ledger integrity by bounded ledger name (1 valid, 0 invalid).
    pub ledger_integrity: GaugeVec,
    /// Crash-left API key rotation transitions requiring operator action.
    pub pending_key_rotation_transitions: GaugeVec,
    /// Persistent outbound delivery backlog by bounded state.
    pub outbound_delivery_backlog: GaugeVec,
    last_integrity_check_ms: Arc<AtomicI64>,
}

impl Default for MetricsRegistry {
    fn default() -> Self {
        Self::new()
    }
}

impl MetricsRegistry {
    /// 创建新的指标注册表
    pub fn new() -> Self {
        let registry = Registry::new();

        let http_requests_total = CounterVec::new(
            Opts::new("http_requests_total", "Total number of HTTP requests"),
            &["method", "path", "status"],
        )
        .unwrap();

        let http_request_duration_seconds = HistogramVec::new(
            prometheus::HistogramOpts::new(
                "http_request_duration_seconds",
                "HTTP request duration in seconds",
            ),
            &["method", "path"],
        )
        .unwrap();

        let probe_requests_total = CounterVec::new(
            Opts::new(
                "probe_requests_total",
                "Total number of probe/polling HTTP requests (excluded from http_requests_total)",
            ),
            &["path", "status"],
        )
        .unwrap();

        let probe_request_duration_seconds = HistogramVec::new(
            prometheus::HistogramOpts::new(
                "probe_request_duration_seconds",
                "Probe/polling HTTP request duration in seconds",
            ),
            &["path"],
        )
        .unwrap();

        let active_websocket_connections = GaugeVec::new(
            Opts::new(
                "active_websocket_connections",
                "Number of active WebSocket connections",
            ),
            &[],
        )
        .unwrap();

        let messages_inbound_total = CounterVec::new(
            Opts::new("messages_inbound_total", "Total number of inbound messages"),
            &["platform", "bot"],
        )
        .unwrap();

        let messages_outbound_total = CounterVec::new(
            Opts::new(
                "messages_outbound_total",
                "Total number of outbound messages",
            ),
            &["platform", "bot"],
        )
        .unwrap();

        let adapter_status = GaugeVec::new(
            Opts::new(
                "adapter_status",
                "Adapter status (1=connected, 0=disconnected)",
            ),
            &["platform", "bot"],
        )
        .unwrap();

        let persister_queue_depth = GaugeVec::new(
            Opts::new(
                "persister_queue_depth",
                "Pending inbound messages waiting to be persisted",
            ),
            &[],
        )
        .unwrap();

        let persister_dropped_total = GaugeVec::new(
            Opts::new(
                "persister_dropped_total",
                "Inbound messages dropped because the persist queue was full",
            ),
            &[],
        )
        .unwrap();

        let reconnect_inflight = GaugeVec::new(
            Opts::new(
                "reconnect_inflight",
                "Adapter full reconnects currently in flight",
            ),
            &[],
        )
        .unwrap();

        let api_key_requests_total = CounterVec::new(
            Opts::new(
                "api_key_requests_total",
                "Authenticated API requests by API key and HTTP status class",
            ),
            &["key_id", "status_class"],
        )
        .unwrap();

        let api_auth_failures_total = CounterVec::new(
            Opts::new(
                "api_auth_failures_total",
                "Failed API authentication attempts by reason",
            ),
            &["reason"],
        )
        .unwrap();
        let audit_chain_integrity = GaugeVec::new(
            Opts::new(
                "audit_chain_integrity",
                "Audit hash-chain integrity (1=valid)",
            ),
            &[],
        )
        .unwrap();
        let ledger_integrity = GaugeVec::new(
            Opts::new(
                "ledger_integrity",
                "Durable commercial ledger integrity (1=valid)",
            ),
            &["ledger"],
        )
        .unwrap();
        let pending_key_rotation_transitions = GaugeVec::new(
            Opts::new(
                "pending_key_rotation_transitions",
                "Durable API key rotation transitions requiring reconciliation",
            ),
            &[],
        )
        .unwrap();
        let outbound_delivery_backlog = GaugeVec::new(
            Opts::new(
                "outbound_delivery_backlog",
                "Persistent outbound deliveries requiring processing or reconciliation",
            ),
            &["state"],
        )
        .unwrap();

        registry
            .register(Box::new(http_requests_total.clone()))
            .unwrap();
        registry
            .register(Box::new(http_request_duration_seconds.clone()))
            .unwrap();
        registry
            .register(Box::new(probe_requests_total.clone()))
            .unwrap();
        registry
            .register(Box::new(probe_request_duration_seconds.clone()))
            .unwrap();
        registry
            .register(Box::new(active_websocket_connections.clone()))
            .unwrap();
        registry
            .register(Box::new(messages_inbound_total.clone()))
            .unwrap();
        registry
            .register(Box::new(messages_outbound_total.clone()))
            .unwrap();
        registry.register(Box::new(adapter_status.clone())).unwrap();
        registry
            .register(Box::new(api_key_requests_total.clone()))
            .unwrap();
        registry
            .register(Box::new(api_auth_failures_total.clone()))
            .unwrap();
        registry
            .register(Box::new(audit_chain_integrity.clone()))
            .unwrap();
        registry
            .register(Box::new(ledger_integrity.clone()))
            .unwrap();
        registry
            .register(Box::new(pending_key_rotation_transitions.clone()))
            .unwrap();
        registry
            .register(Box::new(outbound_delivery_backlog.clone()))
            .unwrap();
        registry
            .register(Box::new(persister_queue_depth.clone()))
            .unwrap();
        registry
            .register(Box::new(persister_dropped_total.clone()))
            .unwrap();
        registry
            .register(Box::new(reconnect_inflight.clone()))
            .unwrap();

        // 这些指标在抓取时按 core 侧状态刷新；先零初始化，保证 family 一定存在
        persister_queue_depth
            .with_label_values::<&str>(&[])
            .set(0.0);
        persister_dropped_total
            .with_label_values::<&str>(&[])
            .set(0.0);
        reconnect_inflight.with_label_values::<&str>(&[]).set(0.0);

        Self {
            registry,
            http_requests_total,
            http_request_duration_seconds,
            probe_requests_total,
            probe_request_duration_seconds,
            active_websocket_connections,
            messages_inbound_total,
            messages_outbound_total,
            adapter_status,
            persister_queue_depth,
            persister_dropped_total,
            reconnect_inflight,
            api_key_requests_total,
            api_auth_failures_total,
            audit_chain_integrity,
            ledger_integrity,
            pending_key_rotation_transitions,
            outbound_delivery_backlog,
            last_integrity_check_ms: Arc::new(AtomicI64::new(0)),
        }
    }

    /// Record one authenticated request using only the server-generated key ID.
    ///
    /// 1xx（WebSocket 升级的 101）不计入：它不是完成的请求，计入只会产生
    /// 无意义的 `status_class="1xx"` 序列（WS 连接数另有 active_websocket_connections）。
    pub fn record_api_key_request(&self, key_id: &str, status: u16) {
        if status < 200 {
            return;
        }
        let status_class = format!("{}xx", status / 100);
        self.api_key_requests_total
            .with_label_values(&[key_id, &status_class])
            .inc();
    }

    /// Record authentication failures with a bounded reason vocabulary.
    pub fn record_auth_failure(&self, reason: &'static str) {
        self.api_auth_failures_total
            .with_label_values(&[reason])
            .inc();
    }

    pub fn set_audit_integrity(&self, valid: bool) {
        self.audit_chain_integrity
            .with_label_values::<&str>(&[])
            .set(if valid { 1.0 } else { 0.0 });
    }

    pub fn set_ledger_integrity(&self, ledger: &'static str, valid: bool) {
        self.ledger_integrity
            .with_label_values(&[ledger])
            .set(if valid { 1.0 } else { 0.0 });
    }

    pub fn set_pending_key_rotations(&self, count: i64) {
        self.pending_key_rotation_transitions
            .with_label_values::<&str>(&[])
            .set(count as f64);
    }

    fn should_refresh_integrity(&self, now_ms: i64) -> bool {
        const REFRESH_MS: i64 = 5 * 60 * 1_000;
        let previous = self.last_integrity_check_ms.load(Ordering::Acquire);
        now_ms.saturating_sub(previous) >= REFRESH_MS
            && self
                .last_integrity_check_ms
                .compare_exchange(previous, now_ms, Ordering::AcqRel, Ordering::Acquire)
                .is_ok()
    }

    pub fn set_outbound_delivery_backlog(
        &self,
        stats: easybot_core::storage::OutboundDeliveryStats,
    ) {
        for (state, value) in [
            ("pending", stats.pending),
            ("stale_pending", stats.stale_pending),
            ("unpublished_event", stats.unpublished_events),
        ] {
            self.outbound_delivery_backlog
                .with_label_values(&[state])
                .set(value as f64);
        }
    }

    /// 记录一次 HTTP 请求
    pub fn record_http_request(&self, method: &str, path: &str, status: u16, duration_secs: f64) {
        let status_str = status.to_string();
        self.http_requests_total
            .with_label_values(&[method, path, &status_str])
            .inc();
        self.http_request_duration_seconds
            .with_label_values(&[method, path])
            .observe(duration_secs);
    }

    /// 记录一次探针 / 后台轮询请求（**不**计入 `http_requests_total`）。
    ///
    /// 单独成指标而不是直接丢弃：探针仍然可观测（`probe_requests_total` /
    /// `probe_request_duration_seconds`），只是不再污染业务请求量与延迟分布。
    pub fn record_probe_request(&self, path: &str, status: u16, duration_secs: f64) {
        let status_str = status.to_string();
        self.probe_requests_total
            .with_label_values(&[path, &status_str])
            .inc();
        self.probe_request_duration_seconds
            .with_label_values(&[path])
            .observe(duration_secs);
    }

    /// 记录一条入站消息
    pub fn record_inbound_message(&self, platform: &str, bot: &str) {
        self.messages_inbound_total
            .with_label_values(&[platform, bot])
            .inc();
    }

    /// 记录一条出站消息
    pub fn record_outbound_message(&self, platform: &str, bot: &str) {
        self.messages_outbound_total
            .with_label_values(&[platform, bot])
            .inc();
    }

    /// 更新适配器连接状态
    pub fn set_adapter_connected(&self, platform: &str, bot: &str, connected: bool) {
        let value: f64 = if connected { 1.0 } else { 0.0 };
        self.adapter_status
            .with_label_values(&[platform, bot])
            .set(value);
    }

    /// 删除某个实例的 status 序列（bot 被删除时调用）。
    ///
    /// `GaugeVec` 的 label 集合一旦创建就永远存在（值 0 也算一条 series），
    /// 不删的话 Metrics 页会一直显示已删除的实例，`sum(adapter_status)` 也会偏差。
    pub fn forget_adapter(&self, platform: &str, bot: &str) {
        let _ = self.adapter_status.remove_label_values(&[platform, bot]);
    }

    /// 更新「进行中的完整重连」数量。
    pub fn set_reconnect_inflight(&self, inflight: u32) {
        self.reconnect_inflight
            .with_label_values::<&str>(&[])
            .set(f64::from(inflight));
    }

    /// 增加活跃 WebSocket 连接计数
    pub fn inc_websocket_connections(&self) {
        self.active_websocket_connections
            .with_label_values::<&str>(&[])
            .inc();
    }

    /// 减少活跃 WebSocket 连接计数
    pub fn dec_websocket_connections(&self) {
        self.active_websocket_connections
            .with_label_values::<&str>(&[])
            .dec();
    }

    /// 渲染 Prometheus 文本格式的指标
    pub fn render(&self) -> String {
        // 持久化队列指标由 core 侧原子变量维护，抓取时同步一次即可
        let persister = easybot_core::session::message_persister::stats();
        self.persister_queue_depth
            .with_label_values::<&str>(&[])
            .set(persister.queue_depth as f64);
        self.persister_dropped_total
            .with_label_values::<&str>(&[])
            .set(persister.dropped_total as f64);

        let mut buffer = Vec::new();
        let encoder = TextEncoder::new();
        let metric_families = self.registry.gather();
        if let Err(e) = encoder.encode(&metric_families, &mut buffer) {
            warn!("Failed to encode metrics: {}", e);
            return String::new();
        }
        String::from_utf8(buffer).unwrap_or_default()
    }
}

/// HTTP 指标收集中间件
///
/// 记录每个 HTTP 请求的 method、path、status 和耗时。
///
/// `path` 取值优先级：
/// 1. **路由模板**（`MatchedPath`，如 `/api/v1/bots/{id}`）—— 精确且天然有界：
///    bot id、插件名、会话 key 等任意用户输入都不会变成 label；
/// 2. 未命中路由时归一化后的原始路径（`/foo/{id}` 之类），避免 404 扫描造成爆炸。
///
/// 历史教训：早先只按「像不像 UUID/数字」做启发式归一化，`/api/v1/bots/flow-probe`
/// 这类带连字符的 id 会被原样记录，`{id}` 变成一个无界 label 集合（每个 bot 一串
/// series，还能被外部构造出任意 label）。
///
/// 探针 / 轮询路径（`crate::server::is_polling_path`，与日志降噪同一份名单）
/// 记到 `probe_requests_total` / `probe_request_duration_seconds`，**不进**主指标。
/// 否则容器空转时 `http_requests_total` 全是自己的 healthcheck（30s → 每天 +2880），
/// 而 1s 的日志页轮询还能再翻 30 倍（#247）。
pub async fn http_metrics_middleware(
    State(state): State<AppState>,
    req: axum::http::Request<axum::body::Body>,
    next: axum::middleware::Next,
) -> impl IntoResponse {
    let method = req.method().to_string();
    let matched = req
        .extensions()
        .get::<axum::extract::MatchedPath>()
        .map(|matched| matched.as_str().to_string());
    let raw_path = req.uri().path().to_string();
    let path = matched.unwrap_or_else(|| normalize_path_for_metrics(&raw_path));

    let start = std::time::Instant::now();
    let response = next.run(req).await;
    let duration = start.elapsed().as_secs_f64();
    let status = response.status().as_u16();

    // 1xx（典型是 WebSocket 的 101 Switching Protocols）不是「完成的请求」：
    // 记录它会污染 status_class 分布，并与 WS 专用指标重复统计。
    if (200..=599).contains(&status)
        && let Some(ref metrics) = state.metrics
    {
        // 探针 / 轮询路径（healthcheck、后台轮询）走独立指标，不污染业务请求量
        // 与延迟直方图；名单与日志降噪共用一份真值（`server::is_polling_path`），
        // 并按 `api.base_path` / `api.metrics.path` 归一化。
        let base_path = &state.config.api.base_path;
        let metrics_path = &state.config.api.metrics.path;
        let is_probe = crate::server::is_polling_path(&raw_path, base_path, metrics_path)
            || crate::server::is_polling_path(&path, base_path, metrics_path);
        if is_probe {
            metrics.record_probe_request(&path, status, duration);
        } else {
            metrics.record_http_request(&method, &path, status, duration);
        }
    }

    response
}

/// 归一化路径中的动态段，避免标签基数爆炸
///
/// 将 UUID、数字 ID、timestamp 等替换为占位符。
fn normalize_path_for_metrics(path: &str) -> String {
    // 先按 `/` 分段处理
    path.split('/')
        .map(|segment| {
            if segment.is_empty() {
                return String::new();
            }
            // UUID 格式: 8-4-4-4-12 或 32 位 hex
            if is_uuid(segment) {
                return "{id}".to_string();
            }
            // session key 格式: "platform:chatId" 或 "platform:chatId:threadId"
            if segment.contains(':') {
                return "{key}".to_string();
            }
            // 纯数字 ID
            if segment.chars().all(|c| c.is_ascii_digit()) {
                return "{id}".to_string();
            }
            // 长 hex 字符串（如 message_id）
            if segment.len() >= 24 && segment.chars().all(|c| c.is_ascii_hexdigit()) {
                return "{id}".to_string();
            }
            segment.to_string()
        })
        .collect::<Vec<_>>()
        .join("/")
}

/// 检查字符串是否为 UUID 格式
fn is_uuid(s: &str) -> bool {
    let len = s.len();
    // 标准 UUID: 8-4-4-4-12 = 36 chars
    if len == 36 {
        let parts: Vec<&str> = s.split('-').collect();
        if parts.len() == 5
            && parts[0].len() == 8
            && parts[1].len() == 4
            && parts[2].len() == 4
            && parts[3].len() == 4
            && parts[4].len() == 12
        {
            return parts
                .iter()
                .all(|p| p.chars().all(|c| c.is_ascii_hexdigit()));
        }
    }
    // 无连字符 UUID: 32 chars
    len == 32 && s.chars().all(|c| c.is_ascii_hexdigit())
}

/// 渲染消息管线指标（Prometheus 文本格式；值为管线内原子计数快照）
fn render_pipeline_metrics(metrics: &easybot_core::pipeline::PipelineMetrics) -> String {
    use prometheus::{Encoder, Gauge, Opts, Registry, TextEncoder};
    let reg = Registry::new();
    let items: [(&str, u64, &str); 7] = [
        (
            "easybot_pipeline_guards_run",
            metrics.guards_run.load(Ordering::Relaxed),
            "Guards executed",
        ),
        (
            "easybot_pipeline_guards_blocked",
            metrics.guards_blocked.load(Ordering::Relaxed),
            "Messages blocked by guards",
        ),
        (
            "easybot_pipeline_guard_timeouts",
            metrics.guard_timeouts.load(Ordering::Relaxed),
            "Guard timeouts",
        ),
        (
            "easybot_pipeline_guard_errors",
            metrics.guard_errors.load(Ordering::Relaxed),
            "Guard errors",
        ),
        (
            "easybot_pipeline_transform_timeouts",
            metrics.transform_timeouts.load(Ordering::Relaxed),
            "Transform timeouts",
        ),
        (
            "easybot_pipeline_transform_failures",
            metrics.transform_failures.load(Ordering::Relaxed),
            "Transform failures/rejections",
        ),
        (
            "easybot_pipeline_budget_exhausted",
            metrics.budget_exhausted.load(Ordering::Relaxed),
            "Pipeline budget exhausted events",
        ),
    ];
    for (name, value, help) in items {
        if let Ok(g) = Gauge::with_opts(Opts::new(name, help)) {
            g.set(value as f64);
            let _ = reg.register(Box::new(g));
        }
    }
    let mut buf = Vec::new();
    let families = reg.gather();
    if TextEncoder::new().encode(&families, &mut buf).is_err() {
        return String::new();
    }
    String::from_utf8(buf).unwrap_or_default()
}

/// 指标端点处理器（挂在 `{base_path}{metrics.path}`，默认 `/api/v1/metrics`）
///
/// 从 AppState 中提取 MetricsRegistry 并渲染 Prometheus 格式。
pub async fn metrics_handler(
    State(state): State<AppState>,
    Extension(auth): Extension<easybot_core::auth::AuthInfo>,
) -> axum::response::Response {
    if let Err(error) = easybot_core::auth::permissions::require_permission(
        &auth,
        easybot_core::auth::permissions::Permission::MetricsRead,
    ) {
        return crate::response::ApiError(error).into_response();
    }
    match state.metrics {
        Some(ref registry) => {
            let now_ms = chrono::Utc::now().timestamp_millis();
            if registry.should_refresh_integrity(now_ms) {
                registry.set_audit_integrity(state.auth_manager.verify_audit_chain().await);
                let usage_valid = state
                    .auth_manager
                    .verify_usage_ledger_integrity()
                    .await
                    .unwrap_or_else(|error| {
                        tracing::error!(%error, "failed to verify usage ledger integrity");
                        false
                    });
                registry.set_ledger_integrity("usage", usage_valid);
                let billing_valid = state
                    .auth_manager
                    .verify_billing_ledger_integrity()
                    .await
                    .unwrap_or_else(|error| {
                        tracing::error!(%error, "failed to verify billing ledger integrity");
                        false
                    });
                registry.set_ledger_integrity("billing_events", billing_valid);
            }
            match state.auth_manager.rotation_transition_count().await {
                Ok(count) => registry.set_pending_key_rotations(count),
                Err(error) => {
                    tracing::error!(%error, "failed to collect pending key rotation transitions");
                    registry.set_pending_key_rotations(-1);
                }
            }
            registry.set_reconnect_inflight(state.adapter_manager.reconnect_inflight());
            let stale_before = chrono::Utc::now().timestamp_millis() - 5 * 60 * 1000;
            match state
                .message_store
                .outbound_delivery_stats(stale_before)
                .await
            {
                Ok(stats) => registry.set_outbound_delivery_backlog(stats),
                Err(error) => {
                    tracing::error!(%error, "failed to collect outbound delivery backlog metrics");
                }
            }
            let mut text = registry.render();
            // 消息管线（Guard/Transform）计数快照（A8）
            if let Some(pipeline) = state.event_bus.pipeline() {
                text.push_str(&render_pipeline_metrics(&pipeline.metrics));
            }
            text.into_response()
        }
        None => "Metrics disabled".into_response(),
    }
}

/// 启动事件总线监听器，自动更新消息和适配器指标
///
/// 在后台 tokio 任务中运行，监听 EventBus 事件：
/// - `message.inbound` → 增加入站消息计数
/// - `adapter.connected` / `adapter.disconnected` → 更新适配器状态 gauge
///
/// 返回 JoinHandle，可在优雅关闭时等待。
pub fn start_metrics_event_listener(
    metrics: Arc<MetricsRegistry>,
    event_bus: Arc<easybot_core::bus::EventBus>,
) -> tokio::task::JoinHandle<()> {
    use easybot_core::types::event::event_types;
    use futures::StreamExt;

    let mut stream = event_bus.subscribe_many(&[
        event_types::MESSAGE_INBOUND,
        event_types::ADAPTER_CONNECTED,
        event_types::ADAPTER_DISCONNECTED,
        event_types::ADAPTER_ERROR,
    ]);

    tokio::spawn(async move {
        while let Some(event) = stream.next().await {
            match event.event_type.as_str() {
                event_types::MESSAGE_INBOUND => {
                    // 从 data 中提取 platform（transport 类型）与 botId（路由身份）
                    if let Some(platform) = event.data.get("platform").and_then(|v| v.as_str()) {
                        let bot = event
                            .data
                            .get("botId")
                            .and_then(|v| v.as_str())
                            .unwrap_or(platform);
                        metrics.record_inbound_message(platform, bot);
                    }
                }
                event_types::ADAPTER_CONNECTED => {
                    if let Some(platform) = event.data.get("platform").and_then(|v| v.as_str()) {
                        let bot = event
                            .data
                            .get("botId")
                            .and_then(|v| v.as_str())
                            .unwrap_or(platform);
                        metrics.set_adapter_connected(platform, bot, true);
                    }
                }
                event_types::ADAPTER_DISCONNECTED | event_types::ADAPTER_ERROR => {
                    // 连接失败/初始化失败只发 adapter.error（不会补发 disconnected）：
                    // 若这里不置 0，失败的 bot 会从 adapter_status 里整条消失（而非 0）。
                    if let Some(platform) = event.data.get("platform").and_then(|v| v.as_str()) {
                        let bot = event
                            .data
                            .get("botId")
                            .and_then(|v| v.as_str())
                            .unwrap_or(platform);
                        metrics.set_adapter_connected(platform, bot, false);
                    }
                }
                _ => {}
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn adapter_error_event_marks_adapter_disconnected_metric() {
        let metrics = Arc::new(MetricsRegistry::new());
        let bus = Arc::new(easybot_core::bus::EventBus::new());
        let handle = start_metrics_event_listener(metrics.clone(), bus.clone());
        // 初始化为 1（已连接），随后一条 adapter.error 应把状态置 0
        metrics.set_adapter_connected("telegram", "telegram-test1", true);
        bus.publish(easybot_core::types::event::GatewayEvent::new(
            easybot_core::types::event::event_types::ADAPTER_ERROR,
            "telegram",
            serde_json::json!({
                "platform": "telegram",
                "botId": "telegram-test1",
                "error": "Unauthorized"
            }),
        ));
        // 给监听器任务一点调度时间
        for _ in 0..50 {
            if metrics
                .render()
                .contains(r#"adapter_status{bot="telegram-test1",platform="telegram"} 0"#)
            {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        let rendered = metrics.render();
        assert!(
            rendered.contains(r#"adapter_status{bot="telegram-test1",platform="telegram"} 0"#),
            "failed adapter must be exported as 0: {rendered}"
        );
        handle.abort();
    }

    #[test]
    fn api_key_usage_metrics_are_bounded_and_do_not_expose_secrets() {
        let metrics = MetricsRegistry::new();
        metrics.record_api_key_request("key-id-123", 200);
        metrics.record_api_key_request("key-id-123", 429);
        metrics.record_auth_failure("invalid_key");
        let rendered = metrics.render();

        assert!(
            rendered
                .contains("api_key_requests_total{key_id=\"key-id-123\",status_class=\"2xx\"} 1")
        );
        assert!(
            rendered
                .contains("api_key_requests_total{key_id=\"key-id-123\",status_class=\"4xx\"} 1")
        );
        assert!(rendered.contains("api_auth_failures_total{reason=\"invalid_key\"} 1"));
        assert!(!rendered.contains("eb_"));
    }

    #[test]
    fn probe_requests_do_not_pollute_business_http_metrics() {
        let metrics = MetricsRegistry::new();
        metrics.record_probe_request("/api/v1/live", 200, 0.0008);
        metrics.record_http_request("GET", "/api/v1/bots", 200, 0.42);
        let rendered = metrics.render();

        // 探针命中独立指标（仍然可观测）
        assert!(rendered.contains("probe_requests_total{path=\"/api/v1/live\",status=\"200\"} 1"));
        assert!(rendered.contains("probe_request_duration_seconds_count{path=\"/api/v1/live\"} 1"));
        // 但绝不能出现在业务请求量与延迟直方图里（否则 p95 被 ~0ms 样本稀释）
        assert!(!rendered.contains("http_requests_total{method=\"GET\",path=\"/api/v1/live\""));
        assert!(
            !rendered.contains(
                "http_request_duration_seconds_count{method=\"GET\",path=\"/api/v1/live\"}"
            )
        );
        // 业务请求照旧记账
        assert!(rendered.contains(
            "http_requests_total{method=\"GET\",path=\"/api/v1/bots\",status=\"200\"} 1"
        ));
    }

    #[test]
    fn persister_gauges_are_registered_and_exposed() {
        let metrics = MetricsRegistry::new();
        let rendered = metrics.render();
        assert!(
            rendered.contains("persister_queue_depth"),
            "persister_queue_depth must be exported even before any traffic"
        );
        assert!(
            rendered.contains("persister_dropped_total"),
            "persister_dropped_total must be exported"
        );
        assert!(
            rendered.contains("reconnect_inflight"),
            "reconnect_inflight must be exported"
        );
    }

    #[test]
    fn outbound_delivery_backlog_has_bounded_labels() {
        let metrics = MetricsRegistry::new();
        metrics.set_outbound_delivery_backlog(easybot_core::storage::OutboundDeliveryStats {
            pending: 3,
            stale_pending: 2,
            unpublished_events: 1,
        });
        let rendered = metrics.render();
        assert!(rendered.contains("outbound_delivery_backlog{state=\"pending\"} 3"));
        assert!(rendered.contains("outbound_delivery_backlog{state=\"stale_pending\"} 2"));
        assert!(rendered.contains("outbound_delivery_backlog{state=\"unpublished_event\"} 1"));
    }

    #[test]
    fn commercial_ledger_integrity_metrics_are_bounded_and_refresh_is_throttled() {
        let metrics = MetricsRegistry::new();
        metrics.set_ledger_integrity("usage", true);
        metrics.set_ledger_integrity("billing_events", false);
        let rendered = metrics.render();
        assert!(rendered.contains("ledger_integrity{ledger=\"usage\"} 1"));
        assert!(rendered.contains("ledger_integrity{ledger=\"billing_events\"} 0"));

        assert!(metrics.should_refresh_integrity(300_000));
        assert!(!metrics.should_refresh_integrity(300_001));
        assert!(metrics.should_refresh_integrity(600_000));
    }

    #[test]
    fn pending_key_rotation_metric_has_no_dynamic_labels() {
        let metrics = MetricsRegistry::new();
        metrics.set_pending_key_rotations(2);
        assert!(
            metrics
                .render()
                .contains("pending_key_rotation_transitions 2")
        );
    }
}
