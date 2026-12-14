//! QQ Gateway WebSocket 事件循环
//!
//! 管理与 QQ Bot Gateway 的 WebSocket 连接、心跳、事件分发。
//! 处理频道消息（AT_MESSAGE_CREATE）、群消息（GROUP_AT_MESSAGE_CREATE、
//! GROUP_MESSAGE_CREATE）和私聊消息（C2C_MESSAGE_CREATE）。

use parking_lot::Mutex;
use std::borrow::Cow;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use easybot_core::bus::EventBus;
use easybot_core::types::event::GatewayEvent;
use easybot_core::types::message::*;
use futures::{SinkExt, StreamExt};
use tokio::sync::broadcast;
use tokio_tungstenite::MaybeTlsStream;
use tokio_tungstenite::tungstenite::Message;

use crate::ChatTypeCache;
use crate::auth::QqTokenStore;

impl crate::QqAdapter {
    /// 建立到 QQ Gateway 的 WebSocket 连接（使用 rustls）
    pub(crate) async fn connect_gateway(
        ws_url: &str,
    ) -> Result<
        tokio_tungstenite::WebSocketStream<MaybeTlsStream<tokio::net::TcpStream>>,
        Box<dyn std::error::Error + Send + Sync>,
    > {
        let (ws_stream, _) = tokio_tungstenite::connect_async(ws_url).await?;
        Ok(ws_stream)
    }

    #[allow(clippy::too_many_lines, clippy::too_many_arguments)]
    pub(crate) async fn gateway_loop(
        token_store: QqTokenStore,
        base_url: String,
        event_bus: Arc<EventBus>,
        bot_id: String,
        mut cancel_rx: broadcast::Receiver<()>,
        messages_in: Arc<AtomicU64>,
        heartbeat: easybot_core::types::adapter::Heartbeat,
        chat_types: Arc<Mutex<ChatTypeCache>>,
        intents_override: Option<u32>,
        instance_id: Option<String>,
    ) {
        let mut reconnect_attempts: u32 = 0;
        let mut seq: u64 = 0;
        let mut session_id: Option<String> = None;
        // QQ 对 `GET /gateway/bot` 有严格频率限制（超限返回 100017
        // 「接口调用超过频率限制」）。旧实现每次重连都重新获取 URL，
        // 一旦进入 `invalid session` 循环就会把自己限流锁死。这里缓存 URL，
        // 仅在首次连接 / 鉴权失败 / 连续连接失败时才重新获取。
        let mut cached_gw_url: Option<String> = None;
        let mut failed_connects: u32 = 0;
        // 已建立会话后被 op 9 踢掉的次数：连续多次说明凭据被另一实例占用
        // （QQ 不允许同一 AppID 双连），或权限/intent 被平台收回。不再无限重复
        // 同样的 WARN，而是把原因写进 last_error 让管理后台能看见。
        let mut session_conflicts: u32 = 0;
        // 默认订阅保守集（群/C2C + 私域频道消息）；公域机器人可通过
        // config.extra["intents"] 覆盖为 PUBLIC_GUILD_MESSAGES | GROUP_AND_C2C_EVENT。
        //
        // 公/私域频道 intent 互斥且无官方运行时探测端点：默认用保守集（私域），
        // 若 Identify 因 invalid/disallowed intents 被拒（close 4013/4014）则自动
        // 翻转频道 intent 位重试一次（见下方 close 分支）。显式配置时不自动切换。
        let mut active_intents = intents_override.unwrap_or(crate::types::intents::DEFAULT);
        let mut intent_auto_switch = intents_override.is_none();
        loop {
            // 每次重连前刷新 access token
            if token_store.needs_refresh()
                && let Err(e) = token_store.refresh().await
            {
                tracing::warn!("QQ[{}] token refresh failed: {}, retry 30s", bot_id, e);
                heartbeat.beat(); // 告知健康监测器"后台任务仍在运行并重试中"
                tokio::time::sleep(Duration::from_secs(30)).await;
                continue;
            }

            // 获取 Gateway URL（有缓存则复用，避免触发 QQ 的频率限制）
            // 获取 Gateway URL（有缓存则复用：QQ 对 /gateway/bot 有严格频率限制，
            // 每次重连都取会把自己在 invalid-session 循环里限流锁死）
            let gw_url = match cached_gw_url.clone() {
                Some(url) => url,
                None => match Self::fetch_gateway_url(&token_store, &base_url).await {
                    FetchGatewayResult::Success(url) => {
                        cached_gw_url = Some(url.clone());
                        url
                    }
                    FetchGatewayResult::Transient => {
                        reconnect_attempts = reconnect_attempts.saturating_add(1);
                        let delay = easybot_core::util::backoff_with_jitter(reconnect_attempts);
                        tracing::warn!(
                            "QQ Gateway: failed to get gateway URL (attempt {}), retry in {:?}",
                            reconnect_attempts,
                            delay
                        );
                        heartbeat.beat(); // 告知健康监测器"后台任务仍在运行并重试中"
                        tokio::time::sleep(delay).await;
                        continue;
                    }
                    FetchGatewayResult::AuthError(body) => {
                        // Token 被 QQ 拒绝（可能提前过期或凭据无效）：先主动刷新再重试一次。
                        tracing::warn!(
                            "QQ Gateway: auth error, attempting token refresh and retry... Body: {}",
                            body,
                        );
                        if let Err(e) = token_store.refresh().await {
                            tracing::error!(
                                "QQ Gateway: token refresh also failed after auth error: {}. \
                                 Credentials may be invalid. Stopping gateway loop.",
                                e,
                            );
                            return;
                        }
                        // 旧 URL 与旧 token 绑定，刷新后必须重新获取
                        cached_gw_url = None;
                        match Self::fetch_gateway_url(&token_store, &base_url).await {
                            FetchGatewayResult::Success(url) => {
                                cached_gw_url = Some(url.clone());
                                url
                            }
                            FetchGatewayResult::Transient => {
                                reconnect_attempts = reconnect_attempts.saturating_add(1);
                                let delay =
                                    easybot_core::util::backoff_with_jitter(reconnect_attempts);
                                tracing::warn!(
                                    "QQ Gateway: failed to get gateway URL after token refresh \
                                     (attempt {}), retry in {:?}",
                                    reconnect_attempts,
                                    delay
                                );
                                tokio::time::sleep(delay).await;
                                continue;
                            }
                            FetchGatewayResult::AuthError(body2) => {
                                tracing::error!(
                                    "QQ Gateway: auth error persists after token refresh — \
                                     credentials (app_id / client_secret) may be invalid. \
                                     Body: {}. Stopping gateway loop.",
                                    body2,
                                );
                                return;
                            }
                        }
                    }
                },
            };

            tracing::info!("QQ[{}] Gateway: connecting to {}", bot_id, gw_url);

            let ws_stream = match tokio::select! {
                _ = cancel_rx.recv() => { tracing::info!("QQ[{}] cancelled", bot_id); return; }
                r = Self::connect_gateway(&gw_url) => r,
            } {
                Ok(ws) => ws,
                Err(e) => {
                    reconnect_attempts += 1;
                    let delay = easybot_core::util::backoff_with_jitter(reconnect_attempts);
                    tracing::error!(
                        "QQ connect failed (attempt {}): {} — retry in {:?}",
                        reconnect_attempts,
                        e,
                        delay
                    );
                    heartbeat.beat(); // 告知健康监测器"后台任务仍在运行并重试中"
                    tokio::time::sleep(delay).await;
                    continue;
                }
            };

            let (mut write, mut read) = ws_stream.split();

            // 等待 Hello
            let hello = loop {
                match read.next().await {
                    Some(Ok(Message::Text(t))) => {
                        let p: crate::types::GatewayPayload<serde_json::Value> =
                            match serde_json::from_str(&t) {
                                Ok(p) => p,
                                Err(_) => continue,
                            };
                        if p.op == 10
                            && let Some(d) = p.d
                            && let Ok(h) = serde_json::from_value::<crate::types::HelloData>(d)
                        {
                            break h;
                        }
                    }
                    _ => {
                        tokio::time::sleep(Duration::from_secs(1)).await;
                        continue;
                    }
                }
            };

            let hb_interval =
                Duration::from_millis((hello.heartbeat_interval as f64 * 0.75) as u64);
            tracing::info!("QQ[{}] Gateway connected", bot_id);

            // 尝试 RESUME（如果有之前的 session_id）或完整 Identify
            let token_str = match token_store.get().await {
                Ok(t) => t,
                Err(e) => {
                    tracing::error!("QQ[{}] failed to get token: {}", bot_id, e);
                    continue;
                }
            };
            let tried_resume = if let Some(sid) = &session_id
                && seq > 0
            {
                let resume = serde_json::json!({
                    "op": 6,
                    "d": {
                        "token": token_str,
                        "session_id": sid.as_str(),
                        "seq": seq,
                    }
                });
                tracing::info!(
                    "QQ Gateway attempting RESUME (session={}, seq={})",
                    sid,
                    seq
                );
                if write
                    .send(Message::Text(resume.to_string().into()))
                    .await
                    .is_err()
                {
                    tracing::warn!("QQ resume send failed");
                    false
                } else {
                    true
                }
            } else {
                false
            };

            if !tried_resume {
                let identify = serde_json::json!({
                    "op": 2,
                    "d": {
                        "token": token_str,
                        "intents": active_intents,
                        "shard": [0, 1],
                    }
                });
                if write
                    .send(Message::Text(identify.to_string().into()))
                    .await
                    .is_err()
                {
                    tracing::error!("QQ identify send failed");
                    continue;
                }
            }

            // 事件循环
            let mut identified = false;
            let mut resumed = false;
            let mut hb_timer = tokio::time::interval(hb_interval);
            hb_timer.tick().await; // 跳过第一次立即触发

            // 定期刷新 token（~3500s ≈ 7200s 的一半）
            let mut token_refresh_timer = tokio::time::interval(Duration::from_secs(3500));
            token_refresh_timer.tick().await; // 跳过第一次

            loop {
                tokio::select! {
                    _ = cancel_rx.recv() => {
                        tracing::info!("QQ Gateway cancelled");
                        return;
                    }
                    // 定时心跳
                    _ = hb_timer.tick() => {
                        let hb = serde_json::json!({"op": 1, "d": seq});
                        if write.send(Message::Text(hb.to_string().into())).await.is_err() {
                            tracing::warn!("QQ[{}] heartbeat failed", bot_id);
                            break;
                        }
                    }
                    // 定时刷新 token
                    _ = token_refresh_timer.tick() => {
                        if let Err(e) = token_store.refresh().await {
                            tracing::warn!("QQ[{}] token refresh failed: {}", bot_id, e);
                        }
                    }
                    // 接收消息
                    msg = read.next() => {
                        match msg {
                            Some(Ok(Message::Text(text))) => {
                                let payload: crate::types::GatewayPayload<serde_json::Value> =
                                    match serde_json::from_str(&text) {
                                        Ok(p) => p,
                                        Err(_) => continue,
                                    };

                                if let Some(s) = payload.s { seq = s; }

                                match payload.op {
                                    0 => {
                                        heartbeat.beat_success(); // stream-health: Gateway event received
                                        if !identified && !resumed
                                            && payload.t.as_deref() == Some("READY") {
                                                identified = true;
                                                // Identify 已被接受：当前 intent 集有效，不再自动切换。
                                                intent_auto_switch = false;
                                                // 保存 session_id 用于后续 RESUME
                                                if let Some(d) = &payload.d
                                                    && let Ok(ready) = serde_json::from_value::<crate::types::ReadyData>(d.clone())
                                                {
                                                    session_id = Some(ready.session_id.clone());
                                                }
                                                // 会话真正建立 → 重置退避与失败计数
                                                reconnect_attempts = 0;
                                                failed_connects = 0;
                                                tracing::info!("QQ[{}] Gateway ready", bot_id);
                                                continue;
                                            }
                                        if payload.t.as_deref() == Some("RESUMED") {
                                            resumed = true;
                                            identified = true;
                                            tracing::info!("QQ[{}] Gateway resumed", bot_id);
                                            continue;
                                        }
                                        // 收到 READY/dispatch 即视为会话正常，清空冲突计数
                                        if payload.t.as_deref() == Some("READY") {
                                            session_conflicts = 0;
                                            heartbeat.beat_success();
                                        }
                                        if let Some(ref et) = payload.t {
                                            tracing::trace!("QQ dispatch event: {}", et);
                                            Self::handle_dispatch(
                                                et, &payload, &event_bus, &bot_id, &messages_in,
                                                &chat_types, instance_id.as_deref(),
                                            ).await;
                                        } else {
                                            tracing::debug!("QQ dispatch with no t field");
                                        }
                                    }
                                    7 => { tracing::info!("QQ[{}] reconnect requested", bot_id); break; }
                                    9 => {
                                        // invalid session：QQ 要求重新 identify。
                                        //
                                        // 两个不同成因，处理方式不同：
                                        // a) **从未 READY 就 invalid** → 多半是 intent 集与机器人
                                        //    类型不符（公域机器人用私域 GUILD_MESSAGES 会被直接判
                                        //    invalid session，而不是 close 4013/4014）。此时自动
                                        //    翻转频道 intent 位重试一次（与 close 分支同一策略）。
                                        // b) 已建立过会话后被踢 → 立即重连只会触发
                                        //    /gateway/bot 频率限制（100017），按退避等待并复用缓存 URL。
                                        session_id = None;
                                        if !identified && intent_auto_switch {
                                            active_intents = flip_guild_intent(active_intents);
                                            intent_auto_switch = false;
                                            // 这是一次**自愈**（公域/私域 intent 不匹配时的自动切换），
                                            // 不是故障：切换后通常直接 READY，因此记 INFO 而非 WARN。
                                            tracing::info!(
                                                "QQ[{}] intents 与机器人类型不匹配，已自动切换频道 intent \
                                                 ({:#010x}) 并重试",
                                                bot_id,
                                                active_intents,
                                            );
                                            break;
                                        }
                                        reconnect_attempts = reconnect_attempts.saturating_add(1);
                                        failed_connects = failed_connects.saturating_add(1);
                                        session_conflicts = session_conflicts.saturating_add(1);
                                        // 连续被踢：退避拉长到 60s 起（避免反复 identify 触发限流）
                                        let mut delay = easybot_core::util::backoff_with_jitter(
                                            reconnect_attempts,
                                        );
                                        if session_conflicts >= SESSION_CONFLICT_THRESHOLD {
                                            delay = delay.max(Duration::from_secs(60));
                                            // 把根因暴露给管理后台（/bots 的 last_error + 健康状态）
                                            heartbeat.record_error(format!(
                                                "QQ 会话被连续踢下线 {session_conflicts} 次：\
                                                 同一 AppID 可能被另一个实例同时使用\
                                                 （QQ 不允许双连），或机器人权限/intent 被平台收回"
                                            ));
                                        }
                                        // 日志收敛：前 3 次 + 之后每 10 次一条，其余降级为 debug
                                        if session_conflicts <= 3
                                            || session_conflicts.is_multiple_of(10)
                                        {
                                            tracing::warn!(
                                                "QQ[{}] invalid session — re-identify in {:?} \
                                                 (attempt {}, conflict #{}, url cached: {})",
                                                bot_id,
                                                delay,
                                                reconnect_attempts,
                                                session_conflicts,
                                                cached_gw_url.is_some(),
                                            );
                                        } else {
                                            tracing::debug!(
                                                "QQ[{}] invalid session (conflict #{}) — retry in {:?}",
                                                bot_id,
                                                session_conflicts,
                                                delay,
                                            );
                                        }
                                        heartbeat.beat(); // 后台任务仍在运行（liveness）
                                        tokio::time::sleep(delay).await;
                                        break;
                                    }
                                    11 => {
                                        heartbeat.beat(); // liveness: heartbeat ack received
                                        tracing::trace!("QQ heartbeat ack");
                                    }
                                    _ => { tracing::debug!("QQ unknown op: {}", payload.op); }
                                }
                            }
                            Some(Ok(Message::Close(frame))) => {
                                if let Some(frame) = frame {
                                    let code = u16::from(frame.code);
                                    // 4013 = invalid intents，4014 = disallowed intents。
                                    // 公/私域机器人会自动翻转频道 intent 位后重连重试一次。
                                    if intent_auto_switch && matches!(code, 4013 | 4014) {
                                        active_intents = flip_guild_intent(active_intents);
                                        intent_auto_switch = false;
                                        session_id = None;
                                        tracing::warn!(
                                            "QQ Gateway identify rejected (close {}) — \
                                             retrying with guild intent {:#010x}",
                                            code,
                                            active_intents,
                                        );
                                    }
                                }
                                break;
                            }
                            None => { break; }
                            _ => {}
                        }
                    }
                }
            }
        }
    }
}

/// 连续被 `invalid session` 踢下线的次数阈值：超过后拉长退避并把原因写入 last_error。
const SESSION_CONFLICT_THRESHOLD: u32 = 5;

/// Gateway URL 获取结果
pub(crate) enum FetchGatewayResult {
    /// 成功获得 Gateway URL
    Success(String),
    /// 临时性失败（网络/服务器错误），适合带退避重试
    Transient,
    /// 致命鉴权错误（token 无效/已过期），重试无意义
    AuthError(String),
}

impl crate::QqAdapter {
    pub(crate) async fn fetch_gateway_url(
        token_store: &QqTokenStore,
        base_url: &str,
    ) -> FetchGatewayResult {
        let token = match token_store.get().await {
            Ok(t) => t,
            Err(e) => {
                tracing::warn!("QQ fetch_gateway_url: token error: {}", e);
                return FetchGatewayResult::Transient;
            }
        };
        let client = match reqwest::Client::builder()
            .timeout(Duration::from_secs(15))
            .build()
        {
            Ok(c) => c,
            Err(e) => {
                tracing::warn!("QQ fetch_gateway_url: failed to build HTTP client: {}", e);
                return FetchGatewayResult::Transient;
            }
        };
        let url = format!("{}/gateway/bot", base_url);
        let resp = match client
            .get(&url)
            .header("Authorization", &token)
            .send()
            .await
        {
            Ok(r) => r,
            Err(e) => {
                tracing::warn!("QQ fetch_gateway_url: request to {} failed: {}", url, e);
                return FetchGatewayResult::Transient;
            }
        };
        let status = resp.status();
        let body = resp.text().await.unwrap_or_default();
        // 任意状态码都先判 token 失效谓词（覆盖 HTTP 200 + code 11244 / 11242 的场景）。
        // ★ 命中即致命鉴权错误——终止重试（原实现把 401 当瞬态无限重试、200+11244 解析失败也无限重试）。
        if crate::auth::is_qq_token_invalid_response(status.as_u16(), &body) {
            tracing::error!(
                "QQ fetch_gateway_url: {} returned {} — body: {} \
                 (token invalid/expired — stopping retries)",
                url,
                status,
                body,
            );
            return FetchGatewayResult::AuthError(body);
        }
        if !status.is_success() {
            tracing::warn!(
                "QQ fetch_gateway_url: {} returned {} — body: {}",
                url,
                status,
                body
            );
            return FetchGatewayResult::Transient;
        }
        match serde_json::from_str::<crate::types::GatewayResponse>(&body) {
            Ok(data) => FetchGatewayResult::Success(data.url),
            Err(e) => {
                tracing::warn!("QQ fetch_gateway_url: JSON parse failed: {}", e);
                FetchGatewayResult::Transient
            }
        }
    }

    /// 解析 QQ 时间戳字符串（ISO 8601）为毫秒时间戳
    pub(crate) fn parse_timestamp(ts: &str) -> i64 {
        chrono::DateTime::parse_from_rfc3339(ts)
            .map(|dt| dt.timestamp_millis())
            .unwrap_or_else(|_| chrono::Utc::now().timestamp_millis())
    }

    /// 将 QQ 群消息 author.member_role 字符串映射为 SenderRole。
    pub(crate) fn parse_member_role(member_role: Option<&str>) -> Option<SenderRole> {
        match member_role {
            Some("owner") => Some(SenderRole::Owner),
            Some("admin") => Some(SenderRole::Admin),
            Some("member") => Some(SenderRole::Member),
            _ => None,
        }
    }

    /// 检测 QQ 消息类型及媒体附件。
    /// `message_type` 仅在 GROUP_MESSAGE_CREATE 事件中可用（0=文本，其他=未知/媒体）。
    /// `content` 中可能包含图片 URL（格式: <img src="url"/> 或 markdown 图片链接）。
    fn detect_qq_msg_type(
        message_type: Option<u32>,
        content: &Option<String>,
        attachments: &[crate::types::QQAttachment],
    ) -> (MessageType, Option<Vec<MediaAttachment>>) {
        // 优先检查 attachments 中的媒体文件
        if !attachments.is_empty() {
            let mut media_list: Vec<MediaAttachment> = Vec::new();
            for att in attachments {
                let media_type = match att.content_type.as_deref() {
                    Some(ct) if ct.starts_with("image/") => MediaType::Image,
                    Some(ct) if ct.starts_with("video/") => MediaType::Video,
                    Some(ct) if ct.starts_with("audio/") => MediaType::Audio,
                    _ => MediaType::Document,
                };
                media_list.push(MediaAttachment {
                    media_type,
                    url: att.url.clone(),
                    data: None,
                    mime_type: att
                        .content_type
                        .clone()
                        .unwrap_or_else(|| "application/octet-stream".to_string()),
                    filename: att.filename.clone(),
                    caption: None,
                    thumbnail_url: None,
                    file_size: att.size,
                    duration: None,
                });
            }
            let primary_type = match media_list.first() {
                Some(m) if m.media_type == MediaType::Image => MessageType::Image,
                Some(m) if m.media_type == MediaType::Video => MessageType::Video,
                Some(m) if m.media_type == MediaType::Audio => MessageType::Audio,
                _ => MessageType::File,
            };
            return (primary_type, Some(media_list));
        }

        // 其次通过 message_type 判断
        if let Some(mt) = message_type
            && mt != 0
        {
            // 非文本类型，尝试从 content 中提取图片 URL
            if let Some(text) = content {
                // QQ 图片格式: <img src="http://..." />
                if let Some(start) = text.find("<img src=\"") {
                    let after = &text[start + 10..];
                    if let Some(end) = after.find('"') {
                        let url = &after[..end];
                        return (
                            MessageType::Image,
                            Some(vec![MediaAttachment {
                                media_type: MediaType::Image,
                                url: Some(url.to_string()),
                                data: None,
                                mime_type: "image/jpeg".to_string(),
                                filename: None,
                                caption: None,
                                thumbnail_url: None,
                                file_size: None,
                                duration: None,
                            }]),
                        );
                    }
                }
            }
            // 无法提取详情，标记为 File
            return (MessageType::File, None);
        }
        (MessageType::Text, None)
    }

    pub(crate) async fn handle_dispatch(
        event_type: &str,
        payload: &crate::types::GatewayPayload<serde_json::Value>,
        event_bus: &EventBus,
        bot_id: &str,
        messages_in: &AtomicU64,
        chat_types: &Arc<Mutex<ChatTypeCache>>,
        instance_id: Option<&str>,
    ) {
        let data = match payload.d.as_ref() {
            Some(d) => d,
            None => return,
        };

        match event_type {
            "AT_MESSAGE_CREATE" => {
                let msg_event: crate::types::QqChannelMessageEvent =
                    match serde_json::from_value(data.clone()) {
                        Ok(m) => m,
                        Err(e) => {
                            tracing::warn!("QQ failed to parse {}: {}", event_type, e);
                            return;
                        }
                    };
                tracing::info!(
                    "QQ {} from user={} id={} channel={}",
                    event_type,
                    msg_event.author.id,
                    msg_event.id,
                    msg_event.channel_id
                );

                if msg_event.author.id == *bot_id {
                    return;
                }

                messages_in.fetch_add(1, Ordering::Relaxed);
                let ts = Self::parse_timestamp(&msg_event.timestamp);

                let (msg_type, media) =
                    Self::detect_qq_msg_type(None, &msg_event.content, &msg_event.attachments);

                let inbound = InboundMessage {
                    id: msg_event.id,
                    platform: Cow::Borrowed("qq"),
                    bot_id: instance_id.map(str::to_string),
                    msg_type,
                    text: msg_event.content,
                    sender: MessageSender {
                        id: msg_event.author.id,
                        name: msg_event.author.username.clone(),
                        username: msg_event.author.username.clone(),
                        avatar_url: None,
                        is_bot: msg_event.author.bot,
                        role: None,
                        language_code: None,
                    },
                    recipient: Some(bot_id.to_string()),
                    chat_id: msg_event.channel_id,
                    chat_name: None,
                    chat_type: ChatType::Channel,
                    guild_id: msg_event.guild_id.clone(),
                    thread_id: None,
                    root_id: None,
                    timestamp: ts,
                    media,
                    command: None,
                    callback: None,
                    reply_to: None,
                    mentions: None,
                    mentioned: Some(true),
                    metadata: serde_json::to_string(&data).ok(),
                };

                // Track chat type for direct outbound routing (LRU 逐出)
                chat_types
                    .lock()
                    .insert(inbound.chat_id.clone(), inbound.chat_type);

                let event = GatewayEvent::new(
                    easybot_core::types::event::event_types::MESSAGE_INBOUND,
                    "qq",
                    serde_json::to_value(&inbound).unwrap_or_default(),
                );
                event_bus.publish_inbound(event).await;
            }
            "GROUP_AT_MESSAGE_CREATE" => {
                let msg_event: crate::types::QqGroupMessageEvent =
                    match serde_json::from_value(data.clone()) {
                        Ok(m) => m,
                        Err(e) => {
                            tracing::warn!("QQ failed to parse {}: {}", event_type, e);
                            return;
                        }
                    };
                tracing::info!(
                    "QQ {} from member={} id={} group={}",
                    event_type,
                    msg_event.author.member_openid,
                    msg_event.id,
                    msg_event.group_openid
                );

                messages_in.fetch_add(1, Ordering::Relaxed);
                let ts = Self::parse_timestamp(&msg_event.timestamp);
                let openid = msg_event.group_openid.clone();
                let member_id = msg_event.author.member_openid.clone();
                let member_name = msg_event
                    .author
                    .username
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(|s| s.to_string())
                    .unwrap_or_else(|| member_id.clone());
                let role = Self::parse_member_role(msg_event.author.member_role.as_deref());
                let is_bot = msg_event.author.bot.unwrap_or(false);
                // 旧协议 GROUP_AT_MESSAGE_CREATE 无 message_type 字段
                let (msg_type, media) =
                    Self::detect_qq_msg_type(None, &msg_event.content, &msg_event.attachments);

                let inbound = InboundMessage {
                    id: msg_event.id,
                    platform: Cow::Borrowed("qq"),
                    bot_id: instance_id.map(str::to_string),
                    msg_type,
                    text: msg_event.content,
                    sender: MessageSender {
                        id: member_id.clone(),
                        name: Some(member_name.clone()),
                        username: None,
                        avatar_url: None,
                        is_bot,
                        role,
                        language_code: None,
                    },
                    recipient: Some(bot_id.to_string()),
                    chat_id: openid,
                    chat_name: None,
                    chat_type: ChatType::Group,
                    guild_id: None,
                    thread_id: None,
                    root_id: None,
                    timestamp: ts,
                    media,
                    command: None,
                    callback: None,
                    reply_to: None,
                    mentions: None,
                    mentioned: Some(true),
                    metadata: serde_json::to_string(&data).ok(),
                };

                // Track chat type for direct outbound routing (LRU 逐出)
                chat_types
                    .lock()
                    .insert(inbound.chat_id.clone(), inbound.chat_type);

                let event = GatewayEvent::new(
                    easybot_core::types::event::event_types::MESSAGE_INBOUND,
                    "qq",
                    serde_json::to_value(&inbound).unwrap_or_default(),
                );
                event_bus.publish_inbound(event).await;
            }
            "GROUP_MESSAGE_CREATE" => {
                let msg_event: crate::types::QqGroupMessageCreateEvent =
                    match serde_json::from_value(data.clone()) {
                        Ok(m) => m,
                        Err(e) => {
                            tracing::warn!("QQ failed to parse {}: {}", event_type, e);
                            return;
                        }
                    };
                let is_mentioned = msg_event.mentions.iter().any(|m| m.is_you);
                tracing::info!(
                    "QQ {} from member={} id={} group={} mentioned={}",
                    event_type,
                    msg_event.author.member_openid,
                    msg_event.id,
                    msg_event.group_openid,
                    is_mentioned
                );

                messages_in.fetch_add(1, Ordering::Relaxed);
                let ts = Self::parse_timestamp(&msg_event.timestamp);
                let openid = msg_event.group_openid.clone();
                let member_id = msg_event.author.member_openid.clone();
                let member_name = msg_event
                    .author
                    .username
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(|s| s.to_string())
                    .unwrap_or_else(|| member_id.clone());
                let role = Self::parse_member_role(msg_event.author.member_role.as_deref());
                let is_bot = msg_event.author.bot.unwrap_or(false);
                let mentions: Option<Vec<MentionInfo>> = if msg_event.mentions.is_empty() {
                    None
                } else {
                    Some(
                        msg_event
                            .mentions
                            .iter()
                            .map(|m| MentionInfo {
                                user_id: None,
                                username: m.username.clone(),
                                scope: m.scope.clone(),
                            })
                            .collect(),
                    )
                };
                // QqGroupMessageCreateEvent 有 message_type 字段
                let (msg_type, media) = Self::detect_qq_msg_type(
                    msg_event.message_type,
                    &msg_event.content,
                    &msg_event.attachments,
                );

                let inbound = InboundMessage {
                    id: msg_event.id,
                    platform: Cow::Borrowed("qq"),
                    bot_id: instance_id.map(str::to_string),
                    msg_type,
                    text: msg_event.content,
                    sender: MessageSender {
                        id: member_id.clone(),
                        name: Some(member_name.clone()),
                        username: None,
                        avatar_url: None,
                        is_bot,
                        role,
                        language_code: None,
                    },
                    recipient: Some(bot_id.to_string()),
                    chat_id: openid,
                    chat_name: None,
                    chat_type: ChatType::Group,
                    guild_id: None,
                    thread_id: None,
                    root_id: None,
                    timestamp: ts,
                    media,
                    command: None,
                    callback: None,
                    reply_to: None,
                    mentions,
                    mentioned: Some(is_mentioned),
                    metadata: msg_event.message_scene.as_ref().map(|s| {
                        serde_json::to_string(&serde_json::json!({
                            "message_scene": s,
                        }))
                        .unwrap_or_default()
                    }),
                };

                // Track chat type for direct outbound routing (LRU 逐出)
                chat_types
                    .lock()
                    .insert(inbound.chat_id.clone(), inbound.chat_type);

                let event = GatewayEvent::new(
                    easybot_core::types::event::event_types::MESSAGE_INBOUND,
                    "qq",
                    serde_json::to_value(&inbound).unwrap_or_default(),
                );
                event_bus.publish_inbound(event).await;
            }
            "C2C_MESSAGE_CREATE" => {
                let msg_event: crate::types::QqC2cMessageEvent =
                    match serde_json::from_value(data.clone()) {
                        Ok(m) => m,
                        Err(e) => {
                            tracing::warn!("QQ failed to parse {}: {}", event_type, e);
                            return;
                        }
                    };
                tracing::info!(
                    "QQ {} from user={} id={}",
                    event_type,
                    msg_event.author.user_openid,
                    msg_event.id
                );

                messages_in.fetch_add(1, Ordering::Relaxed);
                let ts = Self::parse_timestamp(&msg_event.timestamp);
                let user_openid = msg_event.author.user_openid.clone();
                let (msg_type, media) =
                    Self::detect_qq_msg_type(None, &msg_event.content, &msg_event.attachments);

                let inbound = InboundMessage {
                    id: msg_event.id,
                    platform: Cow::Borrowed("qq"),
                    bot_id: instance_id.map(str::to_string),
                    msg_type,
                    text: msg_event.content,
                    sender: MessageSender {
                        id: user_openid.clone(),
                        name: None,
                        username: None,
                        avatar_url: None,
                        is_bot: false,
                        role: None,
                        language_code: None,
                    },
                    recipient: Some(bot_id.to_string()),
                    chat_id: user_openid.clone(),
                    chat_name: None,
                    chat_type: ChatType::Dm,
                    guild_id: None,
                    thread_id: None,
                    root_id: None,
                    timestamp: ts,
                    media,
                    command: None,
                    callback: None,
                    reply_to: None,
                    mentions: None,
                    mentioned: None,
                    metadata: serde_json::to_string(&data).ok(),
                };

                // Track chat type for direct outbound routing (LRU 逐出)
                chat_types
                    .lock()
                    .insert(inbound.chat_id.clone(), inbound.chat_type);

                let event = GatewayEvent::new(
                    easybot_core::types::event::event_types::MESSAGE_INBOUND,
                    "qq",
                    serde_json::to_value(&inbound).unwrap_or_default(),
                );
                event_bus.publish_inbound(event).await;
            }
            _ => {}
        }
    }
}

/// 翻转频道消息 intent 位：私域 `GUILD_MESSAGES` ↔ 公域 `PUBLIC_GUILD_MESSAGES`。
///
/// QQ 公/私域机器人的频道消息 intent 互斥，且无官方运行时探测端点。默认订阅
/// 私域 intent；当 Identify 以 close 4013/4014（invalid / disallowed intents）被拒时，
/// 翻转该位后重试一次。群/C2C intent（`GROUP_AND_C2C_EVENT`）保持不变。
fn flip_guild_intent(intents: u32) -> u32 {
    use crate::types::intents as i;
    if intents & i::GUILD_MESSAGES != 0 {
        (intents & !i::GUILD_MESSAGES) | i::PUBLIC_GUILD_MESSAGES
    } else {
        (intents & !i::PUBLIC_GUILD_MESSAGES) | i::GUILD_MESSAGES
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::intents;

    #[test]
    fn flip_guild_intent_switches_private_to_public() {
        let private = intents::GROUP_AND_C2C_EVENT | intents::GUILD_MESSAGES;
        let flipped = flip_guild_intent(private);
        assert_eq!(
            flipped & intents::PUBLIC_GUILD_MESSAGES,
            intents::PUBLIC_GUILD_MESSAGES
        );
        assert_eq!(flipped & intents::GUILD_MESSAGES, 0);
        assert_eq!(
            flipped & intents::GROUP_AND_C2C_EVENT,
            intents::GROUP_AND_C2C_EVENT
        );
    }

    #[test]
    fn flip_guild_intent_switches_public_to_private() {
        let public = intents::GROUP_AND_C2C_EVENT | intents::PUBLIC_GUILD_MESSAGES;
        let flipped = flip_guild_intent(public);
        assert_eq!(flipped & intents::GUILD_MESSAGES, intents::GUILD_MESSAGES);
        assert_eq!(flipped & intents::PUBLIC_GUILD_MESSAGES, 0);
        assert_eq!(
            flipped & intents::GROUP_AND_C2C_EVENT,
            intents::GROUP_AND_C2C_EVENT
        );
    }

    #[test]
    fn flip_guild_intent_is_idempotent_pair() {
        let base = intents::GROUP_AND_C2C_EVENT | intents::GUILD_MESSAGES;
        assert_eq!(flip_guild_intent(flip_guild_intent(base)), base);
    }
}
