use super::*;
use crate::adapter::AdapterFactory;
use crate::config::{BotConfig, BotsFile};
use crate::types::message::{ChatInfo, SendResult, SendTextParams};
use async_trait::async_trait;

/// 创建一个测试用的 Arc<AdapterManager>（自动调用 init_self_ref）
async fn new_manager() -> Arc<AdapterManager> {
    let mgr = Arc::new(AdapterManager::new());
    mgr.init_self_ref().await;
    mgr
}

/// 构造一个 bot 模型（id == platform，等价于「默认 bot」）
fn bot_config(id: &str, platform: &str, enabled: bool) -> BotConfig {
    BotConfig {
        id: id.to_string(),
        platform: platform.to_string(),
        enabled,
        token: None,
        token_file: None,
        api_key: None,
        base_url: None,
        extra: serde_json::Value::Null,
        data_dir: None,
        locale: None,
        tags: Vec::new(),
    }
}

/// 注册 MockTestAdapter 到 manager
async fn register_mock_adapter(manager: &AdapterManager) {
    let registry = manager.registry();
    let factory: AdapterFactory = Arc::new(|config| {
        Box::pin(async move {
            let mut adapter = MockTestAdapter::new();
            let result = adapter.init(config).await.map_err(|e| e.to_string())?;
            if !result.ok {
                return Err(result.error.unwrap_or_default());
            }
            let boxed: Box<dyn PlatformAdapter> = Box::new(adapter);
            Ok(boxed)
        })
    });
    registry.register("test-mock", "Test Mock", factory).await;
}

/// 注册一个 connect 会失败的 mock 适配器（用于测试健康监控的重连分类）。
async fn register_failing_mock_adapter(manager: &AdapterManager, failure: MockConnectFailure) {
    let registry = manager.registry();
    let factory: AdapterFactory = Arc::new(move |config| {
        let failure = failure.clone();
        Box::pin(async move {
            let mut adapter = MockTestAdapter::new().failing(failure);
            let result = adapter.init(config).await.map_err(|e| e.to_string())?;
            if !result.ok {
                return Err(result.error.unwrap_or_default());
            }
            let boxed: Box<dyn PlatformAdapter> = Box::new(adapter);
            Ok(boxed)
        })
    });
    registry.register("test-mock", "Test Mock", factory).await;
}

/// 等待适配器从 Connecting 变为 Connected（最长 2 秒）
async fn wait_connected(manager: &AdapterManager, platform: &str) {
    for _ in 0..100 {
        if let Some(status) = manager.get_status(platform).await
            && status.state == AdapterState::Connected
        {
            return;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("Adapter '{}' did not connect within timeout", platform);
}

/// 等待适配器进入 Failed 状态（最长 2 秒）
async fn wait_failed(manager: &AdapterManager, platform: &str) {
    for _ in 0..100 {
        if let Some(status) = manager.get_status(platform).await
            && status.state == AdapterState::Failed
        {
            return;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("Adapter '{}' did not fail within timeout", platform);
}

// ── Mock 适配器 ──────────────────────────────────────────

/// 可配置的 connect 失败模式（用于测试健康监控的重连分类）。
#[derive(Clone)]
enum MockConnectFailure {
    /// connect() 返回 `Ok(ConnectResult{ok:false, ...})`，带显式分类（或 None 回退启发式）。
    Result {
        error: &'static str,
        kind: Option<ConnectErrorKind>,
    },
    /// connect() 返回 `Err(GatewayError::Transient(...))`。
    Transient,
    /// connect() 返回 `Err(GatewayError::Unauthorized(...))`。
    Unauthorized,
}

struct MockTestAdapter {
    platform: String,
    display: String,
    state: AdapterState,
    connect_failure: Option<MockConnectFailure>,
}

impl MockTestAdapter {
    fn new() -> Self {
        Self {
            platform: "test-mock".into(),
            display: "Test Mock".into(),
            state: AdapterState::Created,
            connect_failure: None,
        }
    }

    fn failing(mut self, failure: MockConnectFailure) -> Self {
        self.connect_failure = Some(failure);
        self
    }
}

#[async_trait]
impl PlatformAdapter for MockTestAdapter {
    fn platform_name(&self) -> &str {
        &self.platform
    }
    fn display_name(&self) -> &str {
        &self.display
    }
    fn capabilities(&self) -> &[Capability] {
        &[]
    }

    async fn init(&mut self, config: AdapterConfig) -> Result<InitResult, GatewayError> {
        let _ = config;
        self.state = AdapterState::Starting;
        Ok(InitResult {
            ok: true,
            error: None,
        })
    }

    async fn connect(&mut self) -> Result<ConnectResult, GatewayError> {
        if let Some(failure) = &self.connect_failure {
            self.state = AdapterState::Failed;
            return match failure {
                MockConnectFailure::Result { error, kind } => {
                    Ok(ConnectResult::failed((*error).to_string(), *kind))
                }
                MockConnectFailure::Transient => Err(GatewayError::Transient(
                    "mock transient network failure".into(),
                )),
                MockConnectFailure::Unauthorized => Err(GatewayError::Unauthorized(
                    "mock invalid credentials".into(),
                )),
            };
        }
        self.state = AdapterState::Connected;
        Ok(ConnectResult::ok(None))
    }

    async fn disconnect(&mut self) -> Result<(), GatewayError> {
        self.state = AdapterState::Stopped;
        Ok(())
    }

    fn state(&self) -> AdapterState {
        self.state.clone()
    }

    async fn health(&self) -> HealthReport {
        HealthReport {
            status: if self.state == AdapterState::Connected {
                HealthStatus::Healthy
            } else {
                HealthStatus::Down
            },
            connected: self.state == AdapterState::Connected,
            last_connected_at: None,
            last_error_at: None,
            last_error: None,
            messages_in: 0,
            messages_out: 0,
            errors: 0,
            uptime: None,
        }
    }

    async fn send(&self, _p: SendTextParams) -> Result<SendResult, GatewayError> {
        Ok(SendResult {
            success: true,
            message_id: None,
            timestamp: None,
            error: None,
            error_code: None,
            retryable: false,
        })
    }

    async fn get_chat_info(&self, _id: &str) -> Result<ChatInfo, GatewayError> {
        Err(GatewayError::capability_not_supported("get_chat_info"))
    }

    fn runtime_config(&self) -> AdapterRuntimeConfig {
        AdapterRuntimeConfig {
            enabled: true,
            token_configured: false,
            extra: serde_json::json!({}),
        }
    }

    fn status_summary(&self) -> AdapterStatusSummary {
        AdapterStatusSummary {
            platform: self.platform.clone(),
            bot_id: None,
            display_name: self.display.clone(),
            state: self.state.clone(),
            connected: self.state == AdapterState::Connected,
            health: Some(self.health_status()),
            last_error: None,
            uptime: None,
            messages_in: 0,
            messages_out: 0,
        }
    }
}

// ── 测试: config（含 token）被正确传递到适配器 ───────────

#[tokio::test]
async fn test_start_passes_config_to_adapter() {
    let manager = new_manager().await;
    register_mock_adapter(&manager).await;

    let config = AdapterConfig {
        enabled: Some(true),
        token: Some("my-secret-token".into()),
        api_key: Some("my-api-key".into()),
        base_url: None,
        extra: serde_json::json!({"custom": "value"}),
    };

    // 启动后，config 应该被传递到 init()，工厂创建 adapter 时使用
    let start_result = manager.start("test-mock", config.clone()).await.unwrap();
    assert!(start_result.ok);
    assert!(start_result.pending);

    // 等待后台连接完成
    wait_connected(&manager, "test-mock").await;

    // get_status 验证状态
    let status = manager.get_status("test-mock").await.unwrap();
    assert_eq!(status.state, AdapterState::Connected);
}

#[tokio::test]
async fn test_has_connected_after_start() {
    let manager = new_manager().await;
    register_mock_adapter(&manager).await;

    assert!(!manager.has_connected().await);

    let config = AdapterConfig {
        enabled: Some(true),
        token: Some("t".into()),
        api_key: None,
        base_url: None,
        extra: serde_json::json!({}),
    };
    manager.start("test-mock", config).await.unwrap();
    wait_connected(&manager, "test-mock").await;

    assert!(manager.has_connected().await);
}

#[tokio::test]
async fn test_send_media_and_interactive_go_through_pipeline() {
    use crate::pipeline::{FlowMessage, HookDecision, MessageHook, MessagePipeline};
    struct BlockingChat;
    #[async_trait]
    impl MessageHook for BlockingChat {
        fn name(&self) -> &str {
            "block-chat"
        }
        async fn guard(&self, msg: &mut FlowMessage) -> HookDecision {
            if msg.chat_id().as_deref() == Some("blocked") {
                HookDecision::Block {
                    reason: "blocked chat".into(),
                }
            } else {
                HookDecision::Allow
            }
        }
    }
    let bus = Arc::new(EventBus::new());
    let pipeline = Arc::new(MessagePipeline::new());
    pipeline.set_hooks(vec![Arc::new(BlockingChat)], vec![]);
    bus.set_pipeline(pipeline);
    let manager = Arc::new(AdapterManager::new().with_event_bus(bus));
    manager.init_self_ref().await;
    register_mock_adapter(&manager).await;

    let config = AdapterConfig {
        enabled: Some(true),
        token: Some("t".into()),
        api_key: None,
        base_url: None,
        extra: serde_json::json!({}),
    };
    manager.start("test-mock", config).await.unwrap();
    wait_connected(&manager, "test-mock").await;

    // 媒体消息：Guard 阻断发生在调用适配器之前
    let media = crate::types::message::SendMediaParams {
        chat_id: "blocked".into(),
        media: crate::types::message::MediaAttachment {
            media_type: crate::types::message::MediaType::Image,
            url: Some("https://example.com/a.png".into()),
            data: None,
            mime_type: "image/png".into(),
            filename: None,
            caption: None,
            thumbnail_url: None,
            file_size: None,
            duration: None,
        },
        text: Some("caption".into()),
        reply_to: None,
    };
    let err = manager.send_media("test-mock", media).await.unwrap_err();
    assert!(matches!(err, GatewayError::Blocked(_)), "{err:?}");

    // 交互式消息：Guard 阻断同样生效
    let interactive = crate::types::message::SendInteractiveParams {
        chat_id: "blocked".into(),
        text: "hi".into(),
        keyboard: crate::types::message::InlineKeyboard { rows: vec![] },
        reply_to: None,
    };
    let err = manager
        .send_interactive("test-mock", interactive)
        .await
        .unwrap_err();
    assert!(matches!(err, GatewayError::Blocked(_)), "{err:?}");
}

#[tokio::test]
async fn test_send_message_delegation() {
    let manager = new_manager().await;
    register_mock_adapter(&manager).await;

    let config = AdapterConfig {
        enabled: Some(true),
        token: Some("t".into()),
        api_key: None,
        base_url: None,
        extra: serde_json::json!({}),
    };
    manager.start("test-mock", config).await.unwrap();
    wait_connected(&manager, "test-mock").await;

    let params = SendTextParams {
        chat_id: "1".to_string(),
        message: crate::types::message::OutboundMessage {
            text: "hello".to_string(),
            parse_mode: crate::types::message::ParseMode::None,
        },
        reply_to: None,
        metadata: None,
    };
    let result = manager.send_message("test-mock", params).await.unwrap();
    assert!(result.success);
}

#[tokio::test]
async fn test_stop_all_cleans_up() {
    let manager = new_manager().await;
    register_mock_adapter(&manager).await;

    let config = AdapterConfig {
        enabled: Some(true),
        token: Some("t".into()),
        api_key: None,
        base_url: None,
        extra: serde_json::json!({}),
    };
    manager.start("test-mock", config).await.unwrap();
    wait_connected(&manager, "test-mock").await;
    assert!(manager.has_connected().await);

    manager.stop_all().await;
    // stop_all 清空 adapters map, 取消 pending_connections
    assert!(!manager.has_connected().await);
}

#[tokio::test]
async fn test_start_all_skips_disabled() {
    let manager = new_manager().await;
    register_mock_adapter(&manager).await;

    let bots = BotsFile::new(vec![bot_config("test-mock", "test-mock", false)]);

    let result = manager.start_all(&bots).await;
    assert!(result.succeeded.is_empty(), "disabled bot should not start");
    assert!(
        result.failed.is_empty(),
        "disabled bot should not fail either"
    );
    // 模型保留（Admin UI 可一键启用），但不得进入健康监控的运行清单（#226）
    assert!(
        manager.bots().await.get("test-mock").is_some(),
        "bot definition must be kept in the model"
    );
    assert!(
        !manager.configs.read().await.contains_key("test-mock"),
        "disabled bot must not enter the health-monitor list"
    );
}

#[tokio::test]
async fn test_start_publishes_adapter_connected() {
    let event_bus = Arc::new(EventBus::new());
    let mut rx = event_bus.subscribe(event_types::ADAPTER_CONNECTED);
    let manager = Arc::new(AdapterManager::new().with_event_bus(event_bus));
    AdapterManager::init_self_ref(&manager).await;
    register_mock_adapter(&manager).await;

    let config = AdapterConfig {
        enabled: Some(true),
        token: Some("t".into()),
        api_key: None,
        base_url: None,
        extra: serde_json::json!({}),
    };
    manager.start("test-mock", config).await.unwrap();

    // ADAPTER_CONNECTED 现在由后台任务发布
    let event = tokio::time::timeout(Duration::from_secs(1), rx.recv())
        .await
        .expect("should receive ADAPTER_CONNECTED")
        .expect("event should be valid");

    assert_eq!(event.event_type, event_types::ADAPTER_CONNECTED);
    assert_eq!(event.source, "adapter_manager");
}

#[tokio::test]
async fn test_stop_publishes_adapter_disconnected() {
    let event_bus = Arc::new(EventBus::new());
    let mut rx = event_bus.subscribe(event_types::ADAPTER_DISCONNECTED);
    let manager = Arc::new(AdapterManager::new().with_event_bus(event_bus));
    AdapterManager::init_self_ref(&manager).await;
    register_mock_adapter(&manager).await;

    let config = AdapterConfig {
        enabled: Some(true),
        token: Some("t".into()),
        api_key: None,
        base_url: None,
        extra: serde_json::json!({}),
    };
    manager.start("test-mock", config).await.unwrap();
    wait_connected(&manager, "test-mock").await;

    manager.stop("test-mock").await.unwrap();

    let event = tokio::time::timeout(Duration::from_secs(1), rx.recv())
        .await
        .expect("should receive ADAPTER_DISCONNECTED")
        .expect("event should be valid");

    assert_eq!(event.event_type, event_types::ADAPTER_DISCONNECTED);
    assert_eq!(event.source, "adapter_manager");
}

// ── inject_credentials 测试 ───────────────────────────────

#[tokio::test]
async fn test_start_all_starts_opt_in_adapter_with_explicit_enable() {
    let manager = new_manager().await;
    let factory: AdapterFactory = Arc::new(|config| {
        Box::pin(async move {
            let mut adapter = MockTestAdapter::new();
            let result = adapter.init(config).await.map_err(|e| e.to_string())?;
            if !result.ok {
                return Err(result.error.unwrap_or_default());
            }
            let boxed: Box<dyn PlatformAdapter> = Box::new(adapter);
            Ok(boxed)
        })
    });
    manager.registry().register("optin", "OptIn", factory).await;

    let bots = BotsFile::new(vec![bot_config("optin", "optin", true)]);
    let result = manager.start_all(&bots).await;
    assert!(
        result.succeeded.contains(&"optin".to_string()),
        "enabled bot should start: {:?}",
        result
    );
}

// ── compute_backoff 测试 ───────────────────────────────────

#[test]
fn test_compute_backoff_sequence() {
    assert_eq!(compute_backoff(0), Duration::from_secs(5));
    assert_eq!(compute_backoff(1), Duration::from_secs(10));
    assert_eq!(compute_backoff(2), Duration::from_secs(30));
    assert_eq!(compute_backoff(3), Duration::from_secs(60));
    assert_eq!(compute_backoff(4), Duration::from_secs(120));
}

#[test]
fn test_compute_backoff_capped_at_300s() {
    assert_eq!(compute_backoff(5), Duration::from_secs(300));
    assert_eq!(compute_backoff(10), Duration::from_secs(300));
    assert_eq!(compute_backoff(100), Duration::from_secs(300));
}

// ── config storage 测试 ────────────────────────────────────

#[tokio::test]
async fn test_config_stored_on_start_cleared_on_stop() {
    let manager = new_manager().await;
    register_mock_adapter(&manager).await;

    let config = AdapterConfig {
        enabled: Some(true),
        token: Some("test-token".into()),
        api_key: None,
        base_url: None,
        extra: serde_json::json!({"key": "val"}),
    };

    // Start — config should be stored immediately by start()
    manager.start("test-mock", config.clone()).await.unwrap();
    wait_connected(&manager, "test-mock").await;
    {
        let configs = manager.configs.read().await;
        assert!(configs.contains_key("test-mock"));
        assert_eq!(
            configs.get("test-mock").unwrap().token.as_deref(),
            Some("test-token")
        );
        assert_eq!(configs.get("test-mock").unwrap().extra["key"], "val");
    }

    // Stop — config should be cleared
    manager.stop("test-mock").await.unwrap();
    {
        let configs = manager.configs.read().await;
        assert!(!configs.contains_key("test-mock"));
    }
}

#[tokio::test]
async fn test_stop_all_clears_configs() {
    let manager = new_manager().await;
    register_mock_adapter(&manager).await;

    let config = AdapterConfig {
        enabled: Some(true),
        token: Some("t".into()),
        api_key: None,
        base_url: None,
        extra: serde_json::json!({}),
    };
    manager.start("test-mock", config).await.unwrap();
    wait_connected(&manager, "test-mock").await;

    // Verify config was stored
    assert!(!manager.configs.read().await.is_empty());

    manager.stop_all().await;

    // stop_all clears the running configs (bot 模型保留)
    assert!(manager.configs.read().await.is_empty());
}

#[tokio::test]
async fn test_list_statuses_after_start() {
    let manager = new_manager().await;
    register_mock_adapter(&manager).await;

    // Before start: statuses should be empty
    let statuses = manager.list_statuses().await;
    assert!(statuses.is_empty());

    let config = AdapterConfig {
        enabled: Some(true),
        token: Some("t".into()),
        api_key: None,
        base_url: None,
        extra: serde_json::json!({}),
    };
    manager.start("test-mock", config).await.unwrap();
    wait_connected(&manager, "test-mock").await;

    // After start: statuses should include the adapter
    let statuses = manager.list_statuses().await;
    assert!(!statuses.is_empty());
    let status = statuses.iter().find(|s| s.platform == "test-mock");
    assert!(status.is_some());
    assert!(status.unwrap().connected);
}

#[tokio::test]
async fn test_list_statuses_after_stop() {
    let manager = new_manager().await;
    register_mock_adapter(&manager).await;

    let config = AdapterConfig {
        enabled: Some(true),
        token: Some("t".into()),
        api_key: None,
        base_url: None,
        extra: serde_json::json!({}),
    };
    manager.start("test-mock", config).await.unwrap();
    wait_connected(&manager, "test-mock").await;

    let _ = manager.stop("test-mock").await;

    // After stop: statuses should reflect disconnected state
    let statuses = manager.list_statuses().await;
    let status = statuses.iter().find(|s| s.platform == "test-mock");
    assert!(status.is_some());
    assert!(!status.unwrap().connected);
}

// ── health / status_summary 相关测试 ─────────────────────

#[tokio::test]
async fn test_list_statuses_preserves_terminal_failed_state() {
    let manager = new_manager().await;
    register_mock_adapter(&manager).await;

    // Start adapter and wait for connection
    let config = AdapterConfig {
        enabled: Some(true),
        token: Some("t".into()),
        api_key: None,
        base_url: None,
        extra: serde_json::json!({}),
    };
    manager.start("test-mock", config).await.unwrap();
    wait_connected(&manager, "test-mock").await;

    // Simulate the race condition: health monitor calls set_status_failed
    // during a transport retry while the adapter is still in the adapters
    // map (Tier 1 permanent failure path). The adapter instance hasn't
    // been removed yet, but the cache has the Failed state.
    manager
        .set_status_failed("test-mock", "permanent auth failure")
        .await;

    // list_statuses should preserve the Failed state from cache,
    // NOT overwrite it with the live adapter's self-reported Connected.
    let statuses = manager.list_statuses().await;
    let test_status = statuses.iter().find(|s| s.platform == "test-mock").unwrap();
    assert_eq!(
        test_status.state,
        AdapterState::Failed,
        "terminal Failed state should be preserved"
    );
    assert_eq!(
        test_status.last_error.as_deref(),
        Some("permanent auth failure")
    );
}

#[tokio::test]
async fn test_set_status_failed_preserves_display_name() {
    let manager = new_manager().await;
    register_mock_adapter(&manager).await;

    // First, populate the cache with a real display name via start
    let config = AdapterConfig {
        enabled: Some(true),
        token: Some("t".into()),
        api_key: None,
        base_url: None,
        extra: serde_json::json!({}),
    };
    manager.start("test-mock", config).await.unwrap();
    wait_connected(&manager, "test-mock").await;

    // Verify the display name is correct
    {
        let statuses = manager.statuses.read().await;
        let s = statuses.get("test-mock").unwrap();
        assert_eq!(s.display_name, "Test Mock");
    }

    // Simulate set_status_failed
    manager
        .set_status_failed("test-mock", "permanent auth error")
        .await;

    // Verify display_name is preserved, not overwritten with "test-mock"
    let statuses = manager.statuses.read().await;
    let s = statuses.get("test-mock").unwrap();
    assert_eq!(s.state, AdapterState::Failed);
    assert_eq!(s.display_name, "Test Mock");
    assert_eq!(s.last_error.as_deref(), Some("permanent auth error"));
}

#[tokio::test]
async fn test_health_status_computation() {
    // Test the default health_status() implementation on the trait.
    // MockTestAdapter uses the default health_status() which checks:
    //   - Connected + no heartbeat mechanism → Healthy
    //   - Connected + fresh heartbeat → Healthy
    //   - Connected + stale heartbeat → Degraded
    //   - Anything else → Down
    //
    // MockTestAdapter does NOT override heartbeat_age_ms() (returns None),
    // so when Connected, health_status() returns Healthy.
    // When Created, it returns Down.

    let manager = new_manager().await;
    register_mock_adapter(&manager).await;

    // Before start: state is Created → health_status() → Down
    let s = manager.get_status("test-mock").await;
    // No status yet (adapter never started)
    assert!(s.is_none());

    // Start and connect
    let config = AdapterConfig {
        enabled: Some(true),
        token: Some("t".into()),
        api_key: None,
        base_url: None,
        extra: serde_json::json!({}),
    };
    manager.start("test-mock", config).await.unwrap();
    wait_connected(&manager, "test-mock").await;

    // After connect: state is Connected, no heartbeat → Healthy
    let adapters = manager.adapters.read().await;
    let adapter = adapters.get("test-mock").unwrap();
    let health = adapter.health().await;
    assert_eq!(health.status, HealthStatus::Healthy);
    assert!(health.connected);
}

#[tokio::test]
async fn test_list_statuses_reflects_live_adapter_health() {
    // When an adapter is connected and healthy, list_statuses should
    // return the live status with correct health (not None).
    let manager = new_manager().await;
    register_mock_adapter(&manager).await;

    let config = AdapterConfig {
        enabled: Some(true),
        token: Some("t".into()),
        api_key: None,
        base_url: None,
        extra: serde_json::json!({}),
    };
    manager.start("test-mock", config).await.unwrap();
    wait_connected(&manager, "test-mock").await;

    let statuses = manager.list_statuses().await;
    let s = statuses.iter().find(|s| s.platform == "test-mock").unwrap();
    assert_eq!(s.state, AdapterState::Connected);
    assert!(s.connected);
    // For the mock adapter (no heartbeat mechanism), Connected → Healthy
    assert_eq!(s.health, Some(HealthStatus::Healthy));
}

// ── classify_error 分类测试 ──────────────────────────────

#[test]
fn classify_error_transient_for_qq_network_auth_failure() {
    // 回归：QQ connect 网络失败被 "auth failed" 前缀误判为永久。
    let e = GatewayError::Internal(
        "QQ auth failed (getAppAccessToken): QQ getAppAccessToken request failed: \
             error sending request for url (https://...): connection timed out"
            .into(),
    );
    assert!(
        matches!(classify_error(&e), ReconnectFailure::Transient(_)),
        "network failure during auth must be Transient, got {:?}",
        classify_error(&e)
    );
}

#[test]
fn classify_error_transient_for_connection_reset() {
    let e = GatewayError::Internal(
        "QQ auth failed: QQ GET /users/@me failed: \
             error sending request: connection reset by peer"
            .into(),
    );
    assert!(matches!(classify_error(&e), ReconnectFailure::Transient(_)));
}

#[test]
fn classify_error_transient_for_rate_limit() {
    // 回归：Discord 限流被 "auth failed" 前缀误判为永久。
    let e = GatewayError::Internal(
        "Discord auth failed: Discord API rate limited on /users/@me after retry".into(),
    );
    assert!(matches!(classify_error(&e), ReconnectFailure::Transient(_)));
}

#[test]
fn classify_error_permanent_for_genuine_auth_rejection() {
    let e = GatewayError::Internal("Telegram auth failed: Unauthorized".into());
    assert!(matches!(classify_error(&e), ReconnectFailure::Permanent(_)));
}

#[test]
fn classify_error_permanent_for_discord_401() {
    let e = GatewayError::Internal(
        "Discord auth failed: Discord API 401 /users/@me: Unauthorized".into(),
    );
    assert!(matches!(classify_error(&e), ReconnectFailure::Permanent(_)));
}

#[test]
fn classify_error_structured_variants() {
    assert!(matches!(
        classify_error(&GatewayError::Unauthorized("x".into())),
        ReconnectFailure::Permanent(_)
    ));
    assert!(matches!(
        classify_error(&GatewayError::AuthFailed("x".into())),
        ReconnectFailure::Permanent(_)
    ));
    assert!(matches!(
        classify_error(&GatewayError::Forbidden("x".into())),
        ReconnectFailure::Permanent(_)
    ));
    assert!(matches!(
        classify_error(&GatewayError::Transient("x".into())),
        ReconnectFailure::Transient(_)
    ));
    assert!(matches!(
        classify_error(&GatewayError::RequestTimeout("x".into())),
        ReconnectFailure::Transient(_)
    ));
    assert!(matches!(
        classify_error(&GatewayError::RateLimited { retry_after_ms: 1 }),
        ReconnectFailure::Transient(_)
    ));
}

#[test]
fn classify_error_unknown_defaults_to_transient() {
    let e = GatewayError::Internal("some unexpected internal condition".into());
    assert!(matches!(classify_error(&e), ReconnectFailure::Transient(_)));
}

// ── 健康监控重连分类测试 ─────────────────────────────────

#[tokio::test]
async fn health_monitor_retries_transient_connect_failure() {
    // 瞬态 connect 失败不得触发永久禁用 → 健康监控继续退避重试。
    let manager = new_manager().await;
    register_failing_mock_adapter(&manager, MockConnectFailure::Transient).await;

    manager
        .start("test-mock", AdapterConfig::with_enabled(true))
        .await
        .unwrap();
    wait_failed(&manager, "test-mock").await;

    let mut reconnect_state = HashMap::new();
    manager.run_health_check(&mut reconnect_state).await;

    let state = reconnect_state.get("test-mock").expect("reconnect state");
    assert!(
        !state.permanent_failure,
        "transient connect failure must not disable the adapter"
    );
    assert_eq!(
        state.total_failures, 1,
        "should count one retryable failure"
    );
    assert!(
        state.backoff_until.is_some(),
        "should schedule a retry backoff"
    );

    // 同步到 API 可见层：非永久 + 重试次数 + 下次重试已排定
    let info = manager.get_reconnect_info("test-mock").await;
    assert!(!info.permanent_failure, "frontend must see non-permanent");
    assert_eq!(info.retry_attempt, 1, "frontend must see retry count");
    assert!(
        info.next_retry_in_ms.is_some(),
        "frontend must see scheduled retry"
    );
}

#[tokio::test]
async fn health_monitor_disables_on_permanent_connect_failure() {
    // 显式标记 Permanent 的 connect 失败 → 适配器被永久停用（不重试）。
    let manager = new_manager().await;
    register_failing_mock_adapter(
        &manager,
        MockConnectFailure::Result {
            error: "mock invalid credentials",
            kind: Some(ConnectErrorKind::Permanent),
        },
    )
    .await;

    manager
        .start("test-mock", AdapterConfig::with_enabled(true))
        .await
        .unwrap();
    wait_failed(&manager, "test-mock").await;

    let mut reconnect_state = HashMap::new();
    manager.run_health_check(&mut reconnect_state).await;

    let state = reconnect_state.get("test-mock").expect("reconnect state");
    assert!(
        state.permanent_failure,
        "permanent connect failure must disable the adapter"
    );

    // 同步到 API 可见层：永久停用标记透出，且无排定的重试
    let info = manager.get_reconnect_info("test-mock").await;
    assert!(
        info.permanent_failure,
        "frontend must see the permanent failure"
    );
    assert_eq!(
        info.retry_attempt, 0,
        "permanent failure does not count as a retryable attempt"
    );
}

#[tokio::test]
async fn health_monitor_disables_on_unauthorized_connect_error() {
    // Err(GatewayError::Unauthorized) 路径（无 error_kind，走启发式）→ 永久。
    let manager = new_manager().await;
    register_failing_mock_adapter(&manager, MockConnectFailure::Unauthorized).await;

    manager
        .start("test-mock", AdapterConfig::with_enabled(true))
        .await
        .unwrap();
    wait_failed(&manager, "test-mock").await;

    let mut reconnect_state = HashMap::new();
    manager.run_health_check(&mut reconnect_state).await;

    let state = reconnect_state.get("test-mock").expect("reconnect state");
    assert!(
        state.permanent_failure,
        "Unauthorized connect error must disable the adapter"
    );
}

// ── issue #226 回归：被跳过的平台不得被健康监控拉起 ──────────

#[tokio::test]
async fn test_health_monitor_never_resurrects_explicitly_disabled_adapter() {
    // v0.0.46 回归：`start_all` 为插件热启用把**全部**配置塞进 `self.configs`，
    // 健康监控把它当作「已知平台」遍历 → `enabled: false` 的平台“有配置、无实例”
    // → `needs_reconnect = true` → 被偷偷拉起。
    let event_bus = Arc::new(EventBus::new());
    let mut rx = event_bus.subscribe(event_types::ADAPTER_RECONNECTING);
    let manager = Arc::new(AdapterManager::new().with_event_bus(event_bus));
    AdapterManager::init_self_ref(&manager).await;
    register_mock_adapter(&manager).await;

    let mut disabled_bot = bot_config("test-mock", "test-mock", false);
    disabled_bot.token = Some("declared-token".into());
    let bots = BotsFile::new(vec![disabled_bot]);

    let result = manager.start_all(&bots).await;
    assert!(
        result.succeeded.is_empty(),
        "disabled bot must not start: {:?}",
        result.succeeded
    );

    // 模型中的配置仍可读（`plugin enable` / Admin UI 热启用依赖它）
    let declared = manager
        .saved_config("test-mock")
        .await
        .expect("bot definition must stay readable for hot enable");
    assert_eq!(declared.enabled, Some(false));
    assert_eq!(declared.token.as_deref(), Some("declared-token"));

    // 一次健康检查 tick：不得重连、不得启动
    let mut reconnect_state = HashMap::new();
    manager.run_health_check(&mut reconnect_state).await;

    assert!(
        !manager.adapters.read().await.contains_key("test-mock"),
        "health monitor must not instantiate a disabled adapter"
    );
    assert!(
        manager.get_status("test-mock").await.is_none(),
        "health monitor must not create a status entry for a disabled adapter"
    );
    assert!(
        !reconnect_state.contains_key("test-mock"),
        "health monitor must not track reconnect state for a disabled adapter"
    );
    assert!(
        tokio::time::timeout(Duration::from_millis(300), rx.recv())
            .await
            .is_err(),
        "disabled adapter must not publish ADAPTER_RECONNECTING"
    );
}

#[tokio::test]
async fn test_start_all_reports_unregistered_platform_and_health_monitor_skips_it() {
    // RFC-0002 D2 后的语义：bots.yaml 里声明的 platform 必须先由内置/插件工厂注册，
    // 否则该 bot 启动失败（带 bot id 与类型的原因），健康监控不得反复拉起重连。
    let manager = new_manager().await;
    register_mock_adapter(&manager).await;

    let bots = BotsFile::new(vec![bot_config("ghost-bot", "not-registered", true)]);
    let result = manager.start_all(&bots).await;

    assert!(
        result.succeeded.is_empty(),
        "unregistered platform must not start: {:?}",
        result.succeeded
    );
    let reason = result
        .failed
        .iter()
        .find(|(id, _)| id == "ghost-bot")
        .map(|(_, reason)| reason.clone())
        .expect("failed list must contain the bot id");
    assert!(
        reason.contains("not registered"),
        "failure reason must explain the missing factory: {reason}"
    );

    let mut reconnect_state = HashMap::new();
    manager.run_health_check(&mut reconnect_state).await;
    assert!(
        !manager.adapters.read().await.contains_key("ghost-bot"),
        "health monitor must not start a bot without a registered platform"
    );
}

// ── 多 bot（RFC-0002）：同平台两实例不得互相串扰 ─────────────

#[tokio::test]
async fn test_two_bots_same_platform_are_isolated() {
    let manager = new_manager().await;
    register_mock_adapter(&manager).await;

    // 两个 bot 都是 transport 类型 `test-mock`，但路由身份不同
    let bots = BotsFile::new(vec![
        bot_config("mock-a", "test-mock", true),
        bot_config("mock-b", "test-mock", true),
    ]);
    manager.set_bots(bots.clone()).await;

    for bot in &bots.bots {
        let started = manager
            .start(&bot.id, bot.to_adapter_config())
            .await
            .unwrap();
        assert!(started.ok, "bot {} must start", bot.id);
    }
    wait_connected(&manager, "mock-a").await;
    wait_connected(&manager, "mock-b").await;

    // 两个实例同时在线（旧实现会因」同平台已存在「而拒绝第二个）
    {
        let adapters = manager.adapters.read().await;
        assert_eq!(adapters.len(), 2, "both bot instances must be running");
        assert!(adapters.contains_key("mock-a"));
        assert!(adapters.contains_key("mock-b"));
    }

    // 状态按 bot_id 分列，且每条都带路由身份 + transport 类型
    let statuses = manager.list_statuses().await;
    let a = statuses
        .iter()
        .find(|s| s.bot_id.as_deref() == Some("mock-a"))
        .expect("status for mock-a");
    let b = statuses
        .iter()
        .find(|s| s.bot_id.as_deref() == Some("mock-b"))
        .expect("status for mock-b");
    assert_eq!(a.platform, "test-mock");
    assert_eq!(b.platform, "test-mock");

    // 停掉 A 不影响 B
    manager.stop("mock-a").await.unwrap();
    assert!(
        manager
            .get_status("mock-a")
            .await
            .is_some_and(|s| s.state == AdapterState::Stopped)
    );
    assert!(
        manager
            .get_status("mock-b")
            .await
            .is_some_and(|s| s.state == AdapterState::Connected),
        "stopping mock-a must not affect mock-b"
    );
    assert!(!manager.adapters.read().await.contains_key("mock-a"));
    assert!(manager.adapters.read().await.contains_key("mock-b"));
}

/// target 首段的三种情况：实例 id 原样、平台名 + 唯一实例 → 该实例、
/// 平台名 + 多个实例 → 明确报错（**不猜测**，投错 bot 比报错危险得多）。
#[tokio::test]
async fn resolve_target_bot_id_handles_platform_names() {
    let manager = new_manager().await;
    register_mock_adapter(&manager).await;

    // 同平台两个实例 + 另一平台的单实例
    let bots = BotsFile::new(vec![
        bot_config("feishu_work", "test-mock", true),
        bot_config("feishu_home", "test-mock", true),
        bot_config("tg", "test-mock", true),
    ]);
    manager.set_bots(bots.clone()).await;

    // 1) 实例 id → 原样
    assert_eq!(
        manager.resolve_target_bot_id("feishu_work").await.unwrap(),
        Some("feishu_work".to_string())
    );

    // 2) 平台名 + 多个实例 → Err（列出全部实例，且不解析成任何一个）
    let error = manager
        .resolve_target_bot_id("test-mock")
        .await
        .expect_err("ambiguous platform must not be resolved silently");
    assert!(
        error.contains("feishu_home"),
        "hint should list instances: {error}"
    );
    assert!(
        error.contains("feishu_work"),
        "hint should list instances: {error}"
    );
    assert!(error.contains("bot id"), "hint should say bot id: {error}");

    // 3) 未知段 → None（由调用方按未知目标处理）
    assert_eq!(
        manager.resolve_target_bot_id("nope:nope").await.unwrap(),
        None
    );
}

#[tokio::test]
async fn resolve_target_bot_id_accepts_platform_when_single_instance() {
    let manager = new_manager().await;
    register_mock_adapter(&manager).await;

    // 平台下只有一个实例 → 平台名可解析到它（兼容 RFC-0002 之前的 target 写法）
    let bots = BotsFile::new(vec![bot_config("feishu_orzmc", "test-mock", true)]);
    manager.set_bots(bots).await;

    assert_eq!(
        manager.resolve_target_bot_id("test-mock").await.unwrap(),
        Some("feishu_orzmc".to_string()),
        "single-instance platform must resolve to that instance"
    );
}

/// 重复 `start` 必须幂等：`POST /bots/{id}/start` 的契约是幂等，
/// 前端按钮/运维脚本/健康监测都会重连调用；此前返回
/// `Internal("already running")` → HTTP 500，看起来像服务端故障。
#[tokio::test]
async fn test_start_same_bot_id_is_idempotent() {
    let manager = new_manager().await;
    register_mock_adapter(&manager).await;
    let bots = BotsFile::new(vec![bot_config("mock-a", "test-mock", true)]);
    manager.set_bots(bots.clone()).await;

    let first = manager
        .start("mock-a", bots.bots[0].to_adapter_config())
        .await
        .unwrap();
    assert!(first.ok);
    wait_connected(&manager, "mock-a").await;

    let second = manager
        .start("mock-a", bots.bots[0].to_adapter_config())
        .await
        .expect("start must be idempotent (no error when already running)");
    assert!(second.ok, "idempotent start still reports ok");
    assert!(!second.pending, "already-running is not pending");
    assert!(
        manager
            .get_status("mock-a")
            .await
            .is_some_and(|s| s.state == AdapterState::Connected),
        "idempotent start must not tear down the existing connection"
    );
}

// ── BotAdmin：热生效 CRUD + 回滚（RFC-0002 §4.10） ──────────────

/// 建一个独立的 bots.yaml 路径（测试间互不干扰）
fn bots_path(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("easybot-admin-{}-{name}", uuid::Uuid::now_v7()));
    std::fs::create_dir_all(&dir).unwrap();
    dir.join("bots.yaml")
}

#[tokio::test]
async fn bot_admin_create_list_update_delete() {
    use crate::adapter::BotAdmin;

    let manager = new_manager().await;
    register_mock_adapter(&manager).await;
    let path = bots_path("crud");
    let admin = BotAdmin::new(path.clone(), manager.clone());

    // 创建 → 立即启动（202 语义：状态可能还在 Connecting）
    let created = admin
        .create(bot_config("mock-a", "test-mock", true))
        .await
        .unwrap();
    assert_eq!(created.config.id, "mock-a");
    assert!(path.is_file(), "bots.yaml must be written");
    wait_connected(&manager, "mock-a").await;

    // 列表（脱敏 + 分页字段）
    let (items, total) = admin.list(None, 100, 0).await.unwrap();
    assert_eq!(total, 1);
    assert_eq!(items[0].config.id, "mock-a");
    assert!(items[0].connected, "created bot should connect");

    // 重复 id → 冲突
    let conflict = admin
        .create(bot_config("mock-a", "test-mock", true))
        .await
        .unwrap_err();
    assert!(matches!(
        conflict,
        crate::adapter::BotAdminError::Conflict(_)
    ));

    // 大写 id 与已存在的小写 id 视为冲突（大小写不敏感）
    let conflict = admin
        .create(bot_config("MOCK-A", "test-mock", false))
        .await
        .unwrap_err();
    assert!(
        matches!(conflict, crate::adapter::BotAdminError::Conflict(_)),
        "uppercase duplicate must be rejected"
    );

    // 更新：改名不可，但改 enabled/token 可
    let updated = admin
        .update(
            "mock-a",
            crate::adapter::BotPatch {
                token: Some("new-token".into()),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(updated.config.id, "mock-a");
    // 更新后仍在运行（先停后起）
    wait_connected(&manager, "mock-a").await;

    // 停止 → 状态 Stopped，配置保留
    admin.stop("mock-a").await.unwrap();
    assert!(
        manager
            .get_status("mock-a")
            .await
            .is_some_and(|s| s.state == AdapterState::Stopped)
    );
    let (items, _) = admin.list(None, 10, 0).await.unwrap();
    assert_eq!(items.len(), 1, "stop keeps the definition");

    // 删除 → 文件与模型都不再有
    admin.delete("mock-a").await.unwrap();
    let (items, total) = admin.list(None, 10, 0).await.unwrap();
    assert!(items.is_empty());
    assert_eq!(total, 0);
    assert!(admin.get("mock-a").await.is_err());

    std::fs::remove_dir_all(path.parent().unwrap()).ok();
}

#[tokio::test]
async fn bot_admin_rejects_unregistered_platform() {
    use crate::adapter::BotAdmin;

    let manager = new_manager().await;
    register_mock_adapter(&manager).await;
    let path = bots_path("unregistered");
    let admin = BotAdmin::new(path.clone(), manager.clone());

    let error = admin
        .create(bot_config("ghost", "not-a-platform", true))
        .await
        .unwrap_err();
    assert!(matches!(error, crate::adapter::BotAdminError::Conflict(_)));
    // 文件不应被写入
    assert!(!path.exists());

    std::fs::remove_dir_all(path.parent().unwrap()).ok();
}

#[tokio::test]
async fn bot_admin_rolls_back_when_duplicate_credential() {
    use crate::adapter::BotAdmin;

    let manager = new_manager().await;
    register_mock_adapter(&manager).await;
    let path = bots_path("rollback");
    let admin = BotAdmin::new(path.clone(), manager.clone());

    admin
        .create(bot_config("mock-a", "test-mock", true))
        .await
        .unwrap();
    wait_connected(&manager, "mock-a").await;

    // 第二个 bot 用相同凭据 → 校验失败（同一凭据不能给两个实例）
    let mut duplicate = bot_config("mock-b", "test-mock", true);
    duplicate.token = Some("same-token".into());
    let mut first = bot_config("mock-a", "test-mock", true);
    first.token = Some("same-token".into());
    // 让 mock-a 也带上同一 token（更新不会重启失败，仅写入配置）
    admin
        .update(
            "mock-a",
            crate::adapter::BotPatch {
                token: first.token.clone(),
                ..Default::default()
            },
        )
        .await
        .unwrap();

    let error = admin.create(duplicate).await.unwrap_err();
    assert!(
        matches!(error, crate::adapter::BotAdminError::Invalid(_)),
        "duplicate credential must be rejected: {error:?}"
    );
    assert!(
        admin.get("mock-b").await.is_err(),
        "failed create must not leave a definition behind"
    );
    // mock-a 仍在运行且文件仍可用
    assert!(admin.get("mock-a").await.is_ok());
    assert!(path.is_file());

    std::fs::remove_dir_all(path.parent().unwrap()).ok();
}

/// 通过 API 传明文 token 时，bots.yaml 里只落 tokenFile（secrets/ 0600）。
#[cfg(unix)]
#[tokio::test]
async fn bot_admin_materializes_literal_token_into_secret_file() {
    use crate::adapter::BotAdmin;
    use std::os::unix::fs::PermissionsExt;

    let manager = new_manager().await;
    register_mock_adapter(&manager).await;
    let path = bots_path("materialize");
    let admin = BotAdmin::new(path.clone(), manager.clone());

    let mut config = bot_config("mock-a", "test-mock", false);
    config.token = Some("literal-secret-token".into());
    admin.create(config).await.unwrap();

    let raw = std::fs::read_to_string(&path).unwrap();
    assert!(
        !raw.contains("literal-secret-token"),
        "明文凭据不能进 bots.yaml:\n{raw}"
    );
    assert!(raw.contains("tokenFile: secrets/bot-mock-a.token"), "{raw}");

    let secret = path.parent().unwrap().join("secrets/bot-mock-a.token");
    assert_eq!(
        std::fs::metadata(&secret).unwrap().permissions().mode() & 0o777,
        0o600
    );
    assert_eq!(
        std::fs::read_to_string(&secret).unwrap().trim(),
        "literal-secret-token"
    );

    // 删除实例 → 托管密钥一起清掉（不留孤儿）
    admin.delete("mock-a").await.unwrap();
    assert!(!secret.exists(), "managed secret must be removed");

    std::fs::remove_dir_all(path.parent().unwrap()).ok();
}

/// repair = 重读磁盘配置 + 重新初始化；返回最新状态。
#[tokio::test]
async fn bot_admin_repair_restarts_stopped_bot() {
    use crate::adapter::BotAdmin;

    let manager = new_manager().await;
    register_mock_adapter(&manager).await;
    let path = bots_path("repair");
    let admin = BotAdmin::new(path.clone(), manager.clone());

    admin
        .create(bot_config("mock-a", "test-mock", true))
        .await
        .unwrap();
    wait_connected(&manager, "mock-a").await;

    admin.stop("mock-a").await.unwrap();
    let view = admin.repair("mock-a").await.unwrap();
    assert_eq!(view.config.id, "mock-a");
    wait_connected(&manager, "mock-a").await;

    // 不存在的实例 → NotFound
    assert!(matches!(
        admin.repair("ghost").await.unwrap_err(),
        crate::adapter::BotAdminError::NotFound(_)
    ));

    std::fs::remove_dir_all(path.parent().unwrap()).ok();
}

/// cleanup 默认 dry-run（只给清单），确认后才真的删除。
#[tokio::test]
async fn bot_admin_cleanup_previews_then_removes() {
    use crate::adapter::{BotAdmin, CleanupOptions};

    let manager = new_manager().await;
    register_mock_adapter(&manager).await;
    let path = bots_path("cleanup");
    let admin = BotAdmin::new(path.clone(), manager.clone());

    // 一个启用 + 一个停用 + 一个缺凭据
    let mut good = bot_config("mock-good", "test-mock", true);
    good.token = Some("good-token".into());
    admin.create(good).await.unwrap();
    admin
        .create(bot_config("mock-disabled", "test-mock", false))
        .await
        .unwrap();
    admin
        .create(bot_config("mock-no-creds", "test-mock", false))
        .await
        .unwrap();

    // dry-run：只返回候选，不动文件
    let preview = admin
        .cleanup(CleanupOptions {
            dry_run: true,
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(preview.removed, 0);
    let ids: Vec<&str> = preview
        .candidates
        .iter()
        .map(|candidate| candidate.id.as_str())
        .collect();
    assert!(ids.contains(&"mock-disabled"), "{ids:?}");
    assert!(ids.contains(&"mock-no-creds"), "{ids:?}");
    assert!(!ids.contains(&"mock-good"), "启用的实例不能被清理");
    assert_eq!(admin.list(None, 10, 0).await.unwrap().1, 3);

    // 执行：删除候选，保留启用实例
    let report = admin
        .cleanup(CleanupOptions {
            dry_run: false,
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(report.removed, 2);
    let (items, total) = admin.list(None, 10, 0).await.unwrap();
    assert_eq!(total, 1);
    assert_eq!(items[0].config.id, "mock-good");

    std::fs::remove_dir_all(path.parent().unwrap()).ok();
}

// ── 4b：完整重连有界并发（RFC-0002 §6.3 #2） ──────────────

/// 多个 bot 同时需要完整重连时，一轮健康检查应把全部实例都推进到终态
/// （而不是只处理第一个就卡住），且 inflight 计数回到 0。
#[tokio::test]
async fn health_check_reconnects_all_failing_bots_in_one_tick() {
    let manager = new_manager().await;
    register_failing_mock_adapter(&manager, MockConnectFailure::Transient).await;

    // 3 个实例都配置为「运行中」（configs 是健康监控的已知集合）
    let bots = BotsFile::new(vec![
        bot_config("failing-a", "test-mock", true),
        bot_config("failing-b", "test-mock", true),
        bot_config("failing-c", "test-mock", true),
    ]);
    manager.set_bots(bots.clone()).await;
    for bot in &bots.bots {
        {
            let mut configs = manager.configs.write().await;
            configs.insert(bot.id.clone(), bot.to_adapter_config());
        }
    }

    // 一轮健康检查：三个实例都应被（并发）尝试重连并进入退避，而不是只处理第一个
    let mut reconnect_state = HashMap::new();
    manager.run_health_check(&mut reconnect_state).await;

    assert_eq!(
        manager.reconnect_inflight(),
        0,
        "inflight gauge must return to 0 after the batch completes"
    );
    for id in ["failing-a", "failing-b", "failing-c"] {
        let state = reconnect_state
            .get(id)
            .unwrap_or_else(|| panic!("reconnect state missing for {id}"));
        assert!(
            state.total_failures >= 1,
            "{id} must record a failed full reconnect attempt (state: {state:?})"
        );
        assert!(
            state.backoff_until.is_some(),
            "{id} must schedule a backoff retry"
        );
    }
}

/// 有界并发常量必须是「并发」而不是 1，否则恢复仍是 O(N) 串行。
///
/// 用运行时断言（而非 `assert!` 常量）避免 clippy 的 constant-assertion 警告。
#[test]
fn reconnect_concurrency_is_bounded_but_parallel() {
    let concurrency = MAX_CONCURRENT_RECONNECTS;
    assert_ne!(concurrency, 1, "bounded concurrency must be > 1");
    assert!(concurrency >= 2, "recovery must run in parallel");
    assert!(
        concurrency <= 16,
        "keep the burst under platform rate limits"
    );
}

#[tokio::test]
async fn deleting_bot_purges_runtime_state_and_counts() {
    use crate::adapter::BotAdmin;

    let manager = new_manager().await;
    register_mock_adapter(&manager).await;
    let path = bots_path("purge");
    let admin = BotAdmin::new(path.clone(), manager.clone());

    admin
        .create(bot_config("keep-me", "test-mock", true))
        .await
        .unwrap();
    admin
        .create(bot_config("delete-me", "test-mock", true))
        .await
        .unwrap();
    wait_connected(&manager, "keep-me").await;
    wait_connected(&manager, "delete-me").await;

    // 两个实例都在统计里
    let summary = manager.instance_summary().await;
    assert_eq!(summary.configured, 2);
    assert_eq!(summary.enabled, 2);
    assert_eq!(summary.connected, 2);

    admin.delete("delete-me").await.unwrap();

    // 计数必须只反映 bots.yaml（用户看到的「9/20」正是缓存条目没清导致的）
    let summary = manager.instance_summary().await;
    assert_eq!(summary.configured, 1, "deleted bot must not be counted");
    assert_eq!(summary.enabled, 1);
    assert_eq!(summary.connected, 1);

    let statuses = manager.list_statuses().await;
    assert_eq!(
        statuses.len(),
        1,
        "deleted bot must vanish from list_statuses"
    );
    assert_eq!(statuses[0].bot_id.as_deref(), Some("keep-me"));

    // 运行期痕迹（含 configs 里的凭据）必须清空，否则健康监控会把已删除实例复活
    assert!(!manager.is_active("delete-me").await);
    assert!(
        manager.saved_config("delete-me").await.is_none(),
        "credentials must not remain in the manager after deletion"
    );
}

#[tokio::test]
async fn deleting_bot_removes_its_data_directory() {
    use crate::adapter::BotAdmin;

    let path = bots_path("purge-dir");
    let root = path.parent().unwrap().to_path_buf();
    // dataDir 缺省为 `bots/<id>`，管理器据此解析（注入 data_root 让测试走真实路径）
    let manager = Arc::new(AdapterManager::new().with_data_root(root.clone()));
    manager.init_self_ref().await;
    register_mock_adapter(&manager).await;

    let admin = BotAdmin::new(path.clone(), manager.clone());
    admin
        .create(bot_config("with-dir", "test-mock", false))
        .await
        .unwrap();

    // 适配器/插件会把游标、媒体缓存、扫码会话放在实例目录里
    let data_dir = root.join("bots/with-dir");
    std::fs::create_dir_all(&data_dir).unwrap();
    std::fs::write(data_dir.join("cursor.json"), "{}").unwrap();
    assert!(data_dir.exists());

    admin.delete("with-dir").await.unwrap();

    assert!(
        !data_dir.exists(),
        "bot data directory must be removed together with the bot"
    );
}

#[tokio::test]
async fn deleting_bot_refuses_to_remove_unsafe_data_directory() {
    use crate::adapter::BotAdmin;

    let path = bots_path("purge-unsafe");
    let root = path.parent().unwrap().to_path_buf();
    let manager = Arc::new(AdapterManager::new().with_data_root(root.clone()));
    manager.init_self_ref().await;
    register_mock_adapter(&manager).await;
    let admin = BotAdmin::new(path.clone(), manager.clone());

    // 手写错的 dataDir（顶层目录）：拒绝删除，避免把整个配置目录抹掉
    let mut config = bot_config("unsafe-dir", "test-mock", false);
    config.data_dir = Some("bots".to_string());
    admin.create(config).await.unwrap();
    std::fs::create_dir_all(root.join("bots")).unwrap();
    std::fs::write(root.join("bots/keep.txt"), "keep").unwrap();

    admin.delete("unsafe-dir").await.unwrap();

    assert!(
        root.join("bots/keep.txt").exists(),
        "top-level dataDir must not be deleted"
    );
}

#[tokio::test]
async fn instance_summary_ignores_stale_status_entries() {
    let manager = new_manager().await;
    // 模拟「bot 已被删除但状态缓存还在」的历史残留
    manager
        .set_bots(BotsFile::new(vec![bot_config("alive", "test-mock", true)]))
        .await;
    {
        let mut statuses = manager.statuses.write().await;
        statuses.insert("alive".to_string(), adapter_status("alive", true));
        statuses.insert("ghost".to_string(), adapter_status("ghost", true));
    }

    let summary = manager.instance_summary().await;
    assert_eq!(summary.configured, 1);
    assert_eq!(
        summary.connected, 1,
        "ghost instance must not be counted as connected"
    );
    let statuses = manager.list_statuses().await;
    assert!(
        statuses
            .iter()
            .all(|status| status.bot_id.as_deref() != Some("ghost")),
        "list_statuses must not leak instances missing from bots.yaml"
    );
}

/// 构造一个最小 status 摘要（测试用）
fn adapter_status(bot_id: &str, connected: bool) -> AdapterStatusSummary {
    AdapterStatusSummary {
        platform: "test-mock".to_string(),
        bot_id: Some(bot_id.to_string()),
        display_name: "Test Mock".to_string(),
        state: if connected {
            AdapterState::Connected
        } else {
            AdapterState::Stopped
        },
        connected,
        health: None,
        last_error: None,
        uptime: None,
        messages_in: 0,
        messages_out: 0,
    }
}
