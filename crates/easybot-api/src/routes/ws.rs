//! WebSocket 实时推送路由
//!
//! 外部客户端通过 WebSocket 连接接收实时事件推送。
//! 连接数受 config.api.websocket.max_clients 限制，超出返回 503。

use crate::{AppState, WsSerializedEvent};
use axum::{
    extract::{
        State,
        ws::{Message, WebSocket, WebSocketUpgrade},
    },
    response::{IntoResponse, Response},
};
use easybot_core::auth::target_actions;
use futures::{SinkExt, StreamExt};
use std::time::Instant;
use tokio::sync::OwnedSemaphorePermit;
use tracing::{debug, info, warn};

const MAX_FRAMES_PER_SEC: u32 = 10;

/// WebSocket 实时事件流
///
/// 通过 WebSocket 连接订阅网关事件的实时推送。连接后需要先发送认证帧。
/// 认证帧示例: { "token": "your-api-key" }
/// 认证成功后会自动推送 message.inbound, message.sent, adapter.connected 等事件。
#[utoipa::path(
    get,
    path = "/api/v1/ws",
    tag = "WebSocket",
    responses(
        (status = 101, description = "WebSocket upgrade successful"),
        (status = 400, description = "WebSocket upgrade failed"),
    )
)]
pub async fn ws_handler(ws: WebSocketUpgrade, State(state): State<AppState>) -> Response {
    // 检查并发连接数限制
    let permit = match state.ws_semaphore.clone().try_acquire_owned() {
        Ok(permit) => permit,
        Err(_) => {
            return (
                axum::http::StatusCode::SERVICE_UNAVAILABLE,
                "too many WebSocket connections",
            )
                .into_response();
        }
    };
    ws.max_frame_size(64 * 1024) // 64KB 帧限制
        .max_message_size(256 * 1024) // 256KB 消息限制
        .on_upgrade(move |socket| handle_ws(socket, state, permit))
        .into_response()
}

async fn handle_ws(socket: WebSocket, state: AppState, _permit: OwnedSemaphorePermit) {
    let (mut sender, mut receiver) = socket.split();

    // 认证前使用哑接收器，认证后替换为真实订阅
    let (_dummy_tx, mut event_rx) = tokio::sync::broadcast::channel::<WsSerializedEvent>(1);

    let mut authenticated = false;
    let mut subject_id: Option<String> = None;
    let mut global_target_access = false;
    let mut event_seq: u64 = 0;
    let mut dropped_events: u32 = 0;
    const MAX_DROPPED_EVENTS: u32 = 50; // 连续丢弃超过 N 个事件则断开

    // SECURITY: Limit authentication attempts to prevent brute-force
    let mut auth_attempts: u32 = 0;
    const MAX_AUTH_ATTEMPTS: u32 = 5;
    // SECURITY: Require auth within N seconds after connection
    let auth_deadline = Instant::now() + std::time::Duration::from_secs(10);
    let auth_timeout = tokio::time::sleep_until(tokio::time::Instant::from_std(auth_deadline));
    tokio::pin!(auth_timeout);
    // SECURITY: Per-connection frame rate limit (max 10 frames/sec)
    let mut frame_count: u32 = 0;
    let mut frame_window_start = Instant::now();

    // 心跳配置
    let heartbeat_secs = state.config.api.websocket.heartbeat_interval_secs.max(5);
    let hb_duration = std::time::Duration::from_secs(heartbeat_secs);
    let mut heartbeat_timer = tokio::time::interval(hb_duration);
    heartbeat_timer.tick().await; // 跳过第一次立即触发
    let mut last_pong = Instant::now();
    let pong_timeout = hb_duration * 2; // 2 倍心跳间隔内无 pong 则断开

    // 追踪活跃连接数
    if let Some(ref metrics) = state.metrics {
        metrics.inc_websocket_connections();
    }

    info!("WebSocket client connected");

    loop {
        tokio::select! {
            // 接收客户端消息
            msg = receiver.next() => {
                match msg {
                    Some(Ok(Message::Text(text))) => {
                        // SECURITY: Per-connection frame rate limiting
                        frame_count += 1;
                        let elapsed = frame_window_start.elapsed();
                        if elapsed >= std::time::Duration::from_secs(1) {
                            frame_count = 1;
                            frame_window_start = Instant::now();
                        } else if frame_count > MAX_FRAMES_PER_SEC {
                            warn!("WS client exceeded frame rate limit, disconnecting");
                            let _ = sender.send(Message::Text(
                                r#"{"type":"error","message":"Rate limit exceeded"}"#.into()
                            )).await;
                            break;
                        }

                        if !authenticated {
                            // SECURITY: Check auth deadline
                            if Instant::now() > auth_deadline {
                                warn!("WS client auth deadline exceeded");
                                let _ = sender.send(Message::Text(
                                    r#"{"type":"auth_failed","message":"Authentication timeout"}"#.into()
                                )).await;
                                break;
                            }

                            // SECURITY: Limit auth attempts
                            auth_attempts += 1;
                            if auth_attempts > MAX_AUTH_ATTEMPTS {
                                warn!("WS client exceeded max auth attempts");
                                let _ = sender.send(Message::Text(
                                    r#"{"type":"auth_failed","message":"Too many authentication attempts"}"#.into()
                                )).await;
                                break;
                            }

                            // 通过 ApiKeyManager 进行真实认证
                            let frame = serde_json::from_str::<serde_json::Value>(&text).ok();
                            let token = frame
                                .as_ref()
                                .and_then(|v| v.get("token").and_then(|t| t.as_str()))
                                .map(|s| s.to_string());
                            // 调试模式：以某个被调试 Key 的视角观察事件（见文件头注释）
                            let debug_as_key = frame
                                .as_ref()
                                .and_then(|v| v.get("as_key_id").and_then(|t| t.as_str()))
                                .map(|s| s.trim().to_string())
                                .filter(|s| !s.is_empty());

                            match token {
                                Some(ref key) => {
                                    match state.auth_manager.authenticate(key).await {
                                        Ok(auth_info) => {
                                            if easybot_core::auth::permissions::require_permission(
                                                &auth_info,
                                                easybot_core::auth::permissions::Permission::WebSocketConnect,
                                            )
                                            .is_err()
                                            {
                                                let _ = sender.send(Message::Text(
                                                    r#"{"type":"auth_failed","message":"WebSocket permission required"}"#.into()
                                                )).await;
                                                break;
                                            }
                                            // 临时管理会话（管理后台）不参与计费：每次刷新页面重连 WS 都写账本同样污染 usage 导出。
                                            if auth_info.durable
                                                && let Err(error) = state.auth_manager.record_usage(&auth_info.id, &auth_info.subject_id, 101).await
                                            {
                                                tracing::error!(key_id = %auth_info.id, %error, "rejecting WebSocket because durable metering failed");
                                                let _ = sender.send(Message::Text(
                                                    r#"{"type":"service_unavailable","message":"Usage metering unavailable"}"#.into()
                                                )).await;
                                                break;
                                            }
                                            if auth_info.durable
                                                && let Some(ref metrics) = state.metrics
                                            {
                                                metrics.record_api_key_request(&auth_info.id, 101);
                                            }
                                            subject_id = Some(auth_info.subject_id.clone());
                                            global_target_access = easybot_core::auth::permissions::has_global_target_access(&auth_info);
                                            // 调试模式：换成被调试 Key 的身份与授权再过滤事件
                                            let mut debug_notice = String::new();
                                            if let Some(debug_key_id) = debug_as_key.as_deref() {
                                                if easybot_core::auth::permissions::require_permission(
                                                    &auth_info,
                                                    easybot_core::auth::permissions::Permission::ApiKeysManage,
                                                )
                                                .is_err()
                                                {
                                                    let _ = sender.send(Message::Text(
                                                        r#"{"type":"auth_failed","message":"Debug mode requires apikey management permission"}"#.into()
                                                    )).await;
                                                    break;
                                                }
                                                match state.auth_manager.find_key_info(debug_key_id).await {
                                                    Ok(Some(debug_key)) => {
                                                        subject_id = Some(debug_key.subject_id.clone());
                                                        global_target_access = debug_key
                                                            .permissions
                                                            .iter()
                                                            .any(|item| item == "*");
                                                        debug_notice = format!(
                                                            r#","debug_as_key":{{"id":{},"name":{},"revoked":{}}}"#,
                                                            serde_json::to_string(&debug_key.id).unwrap_or_else(|_| "null".into()),
                                                            serde_json::to_string(&debug_key.name).unwrap_or_else(|_| "null".into()),
                                                            debug_key.revoked,
                                                        );
                                                        info!(
                                                            key = %debug_key.id,
                                                            "WebSocket debug session: filtering events as the selected key"
                                                        );
                                                    }
                                                    Ok(None) => {
                                                        let _ = sender.send(Message::Text(
                                                            r#"{"type":"auth_failed","message":"Unknown debug key"}"#.into()
                                                        )).await;
                                                        break;
                                                    }
                                                    Err(error) => {
                                                        tracing::error!(%error, "failed to load debug key");
                                                        let _ = sender.send(Message::Text(
                                                            r#"{"type":"service_unavailable","message":"Debug key lookup failed"}"#.into()
                                                        )).await;
                                                        break;
                                                    }
                                                }
                                            }
                                            event_rx = state.ws_event_tx.subscribe();
                                            authenticated = true;
                                            let _ = sender.send(Message::Text(
                                                format!(r#"{{"type":"auth_ok"{debug_notice}}}"#).into()
                                            )).await;
                                        }
                                        Err(_) => {
                                            if let Some(ref metrics) = state.metrics {
                                                metrics.record_auth_failure("invalid_key");
                                            }
                                            // SECURITY: Add delay on failed auth to slow brute-force
                                            tokio::time::sleep(std::time::Duration::from_millis(500)).await;
                                            let _ = sender.send(Message::Text(
                                                r#"{"type":"auth_failed","message":"Invalid API key"}"#.into()
                                            )).await;
                                            // Don't break — allow retry up to MAX_AUTH_ATTEMPTS
                                        }
                                    }
                                }
                                None => {
                                    let _ = sender.send(Message::Text(
                                        r#"{"type":"auth_required","message":"Send auth frame: {\"token\":\"your-api-key\"}"}"#.into()
                                    )).await;
                                }
                            }
                        } else {
                            // 检查应用层 pong 心跳回复 — 客户端通过 Text 帧回复 {"type":"pong"}
                            if let Ok(val) = serde_json::from_str::<serde_json::Value>(&text) {
                                if val.get("type").and_then(|t| t.as_str()) == Some("pong") {
                                    last_pong = Instant::now();
                                } else {
                                    // 非心跳帧 → 处理业务帧
                                    handle_client_frame(&text, &state).await;
                                }
                            }
                        }
                    }
                    Some(Ok(Message::Ping(data))) => {
                        if frame_rate_exceeded(&mut frame_count, &mut frame_window_start) {
                            warn!("WS client exceeded control frame rate limit");
                            break;
                        }
                        // RFC 6455: 回复 Pong（底层 tungstenite 通常自动处理，显式处理更安全）
                        if sender.send(Message::Pong(data)).await.is_err() {
                            break;
                        }
                        last_pong = Instant::now();
                    }
                    Some(Ok(Message::Pong(_))) => {
                        if frame_rate_exceeded(&mut frame_count, &mut frame_window_start) {
                            warn!("WS client exceeded control frame rate limit");
                            break;
                        }
                        // 浏览器自动回复的 Pong（控制帧级别），也更新心跳防超时
                        last_pong = Instant::now();
                    }
                    Some(Ok(Message::Close(_))) | None => break,
                    Some(Ok(Message::Binary(_))) => {
                        warn!("WS client sent unsupported binary frame");
                        break;
                    }
                    Some(Err(e)) => {
                        warn!("WebSocket protocol error: {}", e);
                        break;
                    }
                }
            }

            _ = &mut auth_timeout, if !authenticated => {
                warn!("WS client auth deadline exceeded while idle");
                let _ = sender.send(Message::Text(
                    r#"{"type":"auth_failed","message":"Authentication timeout"}"#.into()
                )).await;
                break;
            }

            // 心跳定时器：定期发送 Ping，检测客户端存活
            _ = heartbeat_timer.tick() => {
                if last_pong.elapsed() > pong_timeout {
                    // 浏览器标签页休眠/后台节流时会停止回复应用层 pong —— 属正常生命周期，
                    // 不是服务端故障，因此记 debug（此前 WARN 会让日志看起来像出错了）。
                    debug!(
                        "WebSocket client silent for {:?}, closing (tab may be sleeping)",
                        pong_timeout
                    );
                    break;
                }
                // 控制帧 Ping：浏览器网络栈会**自动**回 Pong（不受 JS 定时器节流影响），
                // 因此后台标签页也不会被误判断线。
                if sender
                    .send(Message::Ping(axum::body::Bytes::new()))
                    .await
                    .is_err()
                {
                    break;
                }
                // 应用层 ping：给不处理控制帧的客户端（脚本/旧客户端）一条兼容路径
                if sender.send(Message::Text(r#"{"type":"ping"}"#.into())).await.is_err() {
                    break;
                }
            }

            // 推送网关事件到客户端（背压处理）
            event = event_rx.recv() => {
                match event {
                    Ok(serialized) => {
                        let target_action = match serialized.event_type.as_str() {
                            easybot_core::types::event::event_types::MESSAGE_INBOUND
                            | easybot_core::types::event::event_types::CALLBACK_RECEIVED => {
                                Some(target_actions::INBOUND_READ)
                            }
                            easybot_core::types::event::event_types::MESSAGE_SENT
                            | easybot_core::types::event::event_types::MESSAGE_FAILED => {
                                Some(target_actions::MESSAGES_READ)
                            }
                            _ => None,
                        };
                        if let Some(target_action) = target_action {
                            if global_target_access {
                                // Management principals with the explicit `*`
                                // permission are authorized for every target.
                            } else {
                            let (Some(subject_id), Some(bot_id), Some(chat_id)) = (
                                subject_id.as_deref(),
                                serialized.bot_id.as_deref(),
                                serialized.chat_id.as_deref(),
                            ) else {
                                warn!(event_type = %serialized.event_type, "dropping target event without authorization scope");
                                continue;
                            };
                            match state
                                .auth_manager
                                .target_authorized(
                                    subject_id,
                                    bot_id,
                                    chat_id,
                                    target_action,
                                )
                                .await
                            {
                                Ok(true) => {}
                                Ok(false) => continue,
                                Err(error) => {
                                    tracing::error!(%error, "target authorization unavailable; closing WebSocket");
                                    break;
                                }
                            }
                            }
                        }

                        event_seq += 1;

                        // 使用预序列化的 data 构建帧（避免 Value 序列化）
                        let frame = format!(
                            r#"{{"type":"event","event":"{}","data":{},"seq":{},"timestamp":{}}}"#,
                            serialized.event_type,
                            serialized.data,
                            event_seq,
                            serialized.timestamp,
                        );

                        // 超时发送：100ms 内发不出去则丢弃，防止慢客户端反压
                        let msg = Message::Text(frame.into());
                        let send_fut = sender.send(msg);
                        tokio::select! {
                            result = send_fut => {
                                if result.is_err() {
                                    warn!("WebSocket client disconnected (send failed)");
                                    break;
                                }
                                dropped_events = 0;
                            }
                            _ = tokio::time::sleep(std::time::Duration::from_millis(100)) => {
                                dropped_events += 1;
                                warn!("WS client too slow, dropped event #{}", event_seq);
                                if dropped_events > MAX_DROPPED_EVENTS {
                                    info!("WS client disconnected (too many dropped events)");
                                    break;
                                }
                            }
                        }
                    }
                    Err(_) => break,
                }
            }
        }
    }

    if let Some(ref metrics) = state.metrics {
        metrics.dec_websocket_connections();
    }

    info!("WebSocket client disconnected");
}

fn frame_rate_exceeded(frame_count: &mut u32, window_start: &mut Instant) -> bool {
    if window_start.elapsed() >= std::time::Duration::from_secs(1) {
        *frame_count = 1;
        *window_start = Instant::now();
        false
    } else {
        *frame_count = frame_count.saturating_add(1);
        *frame_count > MAX_FRAMES_PER_SEC
    }
}

/// 处理客户端发来的业务帧
async fn handle_client_frame(text: &str, _state: &AppState) {
    // Phase 2: 支持客户端发送消息、订阅过滤等
    // SECURITY: Only log frame length, not content (may contain sensitive data)
    tracing::trace!("WS client frame received ({} bytes)", text.len());
}

#[cfg(test)]
mod tests {
    use super::frame_rate_exceeded;
    use std::time::Instant;

    #[test]
    fn all_frame_types_share_a_bounded_rate_budget() {
        let mut count = 0;
        let mut started = Instant::now();
        for _ in 0..10 {
            assert!(!frame_rate_exceeded(&mut count, &mut started));
        }
        assert!(frame_rate_exceeded(&mut count, &mut started));
    }
}
