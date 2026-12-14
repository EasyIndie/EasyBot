//! 飞书事件处理模块
//!
//! 接收来自飞书 WebSocket 事件订阅的事件，解析为 `InboundMessage`，
//! 并通过 EventBus 发布到系统内部。

use easybot_core::bus::EventBus;
use easybot_core::types::event::GatewayEvent;
use easybot_core::types::message::{
    ChatType, InboundMessage, MediaAttachment, MediaType, MessageSender, MessageType, SenderRole,
};

use std::borrow::Cow;

use crate::types::*;

/// 检测飞书消息类型并提取媒体信息
fn detect_feishu_msg_type(
    msg_type_str: &str,
    content: &str,
) -> (MessageType, Option<Vec<MediaAttachment>>) {
    match msg_type_str {
        "image" => {
            let key = serde_json::from_str::<serde_json::Value>(content)
                .ok()
                .and_then(|v| {
                    v.get("image_key")
                        .and_then(|k| k.as_str())
                        .map(String::from)
                });
            (
                MessageType::Image,
                Some(vec![MediaAttachment {
                    media_type: MediaType::Image,
                    url: key,
                    data: None,
                    mime_type: "image/jpeg".to_string(),
                    filename: None,
                    caption: None,
                    thumbnail_url: None,
                    file_size: None,
                    duration: None,
                }]),
            )
        }
        "audio" => {
            let parsed = serde_json::from_str::<serde_json::Value>(content).ok();
            let file_key = parsed
                .as_ref()
                .and_then(|v| v.get("file_key").and_then(|k| k.as_str()).map(String::from));
            let duration = parsed
                .as_ref()
                .and_then(|v| v.get("duration").and_then(|d| d.as_f64()));
            (
                MessageType::Audio,
                Some(vec![MediaAttachment {
                    media_type: MediaType::Audio,
                    url: file_key,
                    data: None,
                    mime_type: "audio/mpeg".to_string(),
                    filename: None,
                    caption: None,
                    thumbnail_url: None,
                    file_size: None,
                    duration,
                }]),
            )
        }
        "file" => {
            let parsed = serde_json::from_str::<serde_json::Value>(content).ok();
            let file_key = parsed
                .as_ref()
                .and_then(|v| v.get("file_key").and_then(|k| k.as_str()).map(String::from));
            let file_name = parsed.as_ref().and_then(|v| {
                v.get("file_name")
                    .and_then(|n| n.as_str())
                    .map(String::from)
            });
            (
                MessageType::File,
                Some(vec![MediaAttachment {
                    media_type: MediaType::Document,
                    url: file_key,
                    data: None,
                    mime_type: "application/octet-stream".to_string(),
                    filename: file_name,
                    caption: None,
                    thumbnail_url: None,
                    file_size: None,
                    duration: None,
                }]),
            )
        }
        "sticker" => (MessageType::Sticker, None),
        // 视频：media content 为 {"file_key": ..., "image_key": <封面可选>}
        "media" => {
            let parsed = serde_json::from_str::<serde_json::Value>(content).ok();
            let file_key = parsed
                .as_ref()
                .and_then(|v| v.get("file_key").and_then(|k| k.as_str()).map(String::from));
            let thumbnail_url = parsed.as_ref().and_then(|v| {
                v.get("image_key")
                    .and_then(|k| k.as_str())
                    .map(String::from)
            });
            (
                MessageType::Video,
                Some(vec![MediaAttachment {
                    media_type: MediaType::Video,
                    url: file_key,
                    data: None,
                    mime_type: "video/mp4".to_string(),
                    filename: None,
                    caption: None,
                    thumbnail_url,
                    file_size: None,
                    duration: None,
                }]),
            )
        }
        // 富文本：post content 为多语言结构 {"zh-CN": {"title": ..., "content": [...]}}。
        // 原始 JSON 会作为 text 保留在 handle_message_receive 中（非 text 分支）。
        "post" => (MessageType::RichText, None),
        // 消息卡片
        "interactive" => (MessageType::Interactive, None),
        // 分享群/用户名片
        "share_chat" => (MessageType::Share, None),
        // 纯文本（显式匹配，避免落入默认分支）
        "text" => (MessageType::Text, None),
        _ => (MessageType::Text, None),
    }
}

/// 处理 `im.message.receive_v1` 事件
///
/// 解析消息内容、发送者、聊天信息，构建 `InboundMessage` 并发布到 EventBus。
/// `sender_role` 是可选的群成员角色，由调用方（lib.rs）预先解析。
pub async fn handle_message_receive(
    event_data: serde_json::Value,
    event_bus: &EventBus,
    _bot_id: &str,
    sender_role: Option<SenderRole>,
    instance_id: Option<&str>,
) {
    let receive_event: FeishuMessageReceiveEvent = match serde_json::from_value(event_data) {
        Ok(e) => e,
        Err(e) => {
            tracing::warn!("飞书消息事件解析失败: {}", e);
            return;
        }
    };

    // 在移出字段前序列化原始数据（用于 metadata，使用 to_string 避免 Value 树）
    let raw_payload = serde_json::to_string(&receive_event).ok();

    // 部分移动端投递可能缺 open_id，回退 user_id；两者皆无则丢弃（无法标识发送者）。
    let sender_id = receive_event
        .sender
        .sender_id
        .open_id
        .clone()
        .or_else(|| receive_event.sender.sender_id.user_id.clone())
        .filter(|s| !s.is_empty());
    let Some(sender_id) = sender_id else {
        tracing::warn!("飞书消息缺少 sender open_id/user_id，丢弃事件");
        return;
    };
    let message = receive_event.message;

    // 解析消息内容
    // 飞书 text 消息的 content 是 JSON 字符串: `{"text":"hello"}`
    let text = if message.msg_type == "text" {
        serde_json::from_str::<serde_json::Value>(&message.content)
            .ok()
            .and_then(|v| v.get("text").and_then(|t| t.as_str()).map(String::from))
            .unwrap_or(message.content.clone())
    } else {
        // 非 text 消息，记录消息类型但不提取内容
        tracing::debug!("飞书非文本消息: msg_type={}", message.msg_type);
        message.content.clone()
    };

    // 判断聊天类型
    let chat_type = match message.chat_type.as_str() {
        "group" => ChatType::Group,
        "p2p" => ChatType::Dm,
        _ => {
            tracing::warn!("飞书未知聊天类型: {}", message.chat_type);
            return;
        }
    };

    // 解析时间戳（飞书 create_time 是毫秒时间戳字符串）
    let timestamp: i64 = message
        .create_time
        .parse()
        .unwrap_or_else(|_| chrono::Utc::now().timestamp_millis());

    // 检测消息类型和媒体
    let (msg_type, media) = detect_feishu_msg_type(&message.msg_type, &message.content);

    let inbound = InboundMessage {
        id: message.message_id,
        platform: Cow::Borrowed("feishu"),
        bot_id: instance_id.map(str::to_string),
        msg_type,
        chat_id: message.chat_id,
        chat_type,
        guild_id: None,
        root_id: None,
        mentions: None,
        chat_name: None,
        text: Some(text),
        sender: MessageSender {
            id: sender_id.clone(),
            name: Some(sender_id),
            username: None,
            avatar_url: None,
            is_bot: receive_event.sender.sender_type == "app",
            role: sender_role,
            language_code: None,
        },
        recipient: None,
        timestamp,
        media,
        command: None,
        callback: None,
        reply_to: None,
        thread_id: None,
        mentioned: None,
        metadata: raw_payload,
    };

    let event = GatewayEvent::new(
        easybot_core::types::event::event_types::MESSAGE_INBOUND,
        "feishu",
        serde_json::to_value(&inbound).unwrap_or_default(),
    );

    event_bus.publish_inbound(event).await;
    tracing::info!(
        "飞书消息已处理: chat={}, type={}",
        inbound.chat_id,
        message.msg_type
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use easybot_core::bus::EventBus;

    fn make_event_data(chat_type: &str, msg_type: &str, content: &str) -> serde_json::Value {
        serde_json::json!({
            "sender": {
                "sender_id": { "open_id": "ou_test_user" },
                "sender_type": "user"
            },
            "message": {
                "message_id": "om_test_msg",
                "chat_id": "oc_test_chat",
                "chat_type": chat_type,
                "message_type": msg_type,
                "content": content,
                "create_time": "1603977298000"
            }
        })
    }

    #[tokio::test]
    async fn test_handle_text_message_group() {
        let bus = EventBus::new();
        let mut rx = bus.subscribe("message.inbound");

        let data = make_event_data("group", "text", r#"{"text":"hello"}"#);
        handle_message_receive(data, &bus, "bot_id", None, None).await;

        // 验证事件被发布
        let event = tokio::time::timeout(std::time::Duration::from_secs(1), rx.recv())
            .await
            .expect("event should be published")
            .expect("no error");

        assert_eq!(event.event_type, "message.inbound");
        let msg: InboundMessage = serde_json::from_value(event.data).unwrap();
        assert_eq!(msg.platform, "feishu");
        assert_eq!(msg.chat_id, "oc_test_chat");
        assert_eq!(msg.text.as_deref(), Some("hello"));
        assert_eq!(msg.chat_type, ChatType::Group);
        assert_eq!(msg.chat_type, ChatType::Group);
        assert_eq!(msg.sender.id, "ou_test_user");
        assert_eq!(msg.id, "om_test_msg");
    }

    #[tokio::test]
    async fn test_handle_text_message_p2p() {
        let bus = EventBus::new();
        let mut rx = bus.subscribe("message.inbound");

        let data = make_event_data("p2p", "text", r#"{"text":"hi"}"#);
        handle_message_receive(data, &bus, "bot_id", None, None).await;

        let event = tokio::time::timeout(std::time::Duration::from_secs(1), rx.recv())
            .await
            .expect("event should be published")
            .expect("no error");

        let msg: InboundMessage = serde_json::from_value(event.data).unwrap();
        assert_eq!(msg.text.as_deref(), Some("hi"));
        assert_eq!(msg.chat_type, ChatType::Dm);
        assert_eq!(msg.chat_type, ChatType::Dm);
    }

    #[tokio::test]
    async fn test_handle_image_message() {
        let bus = EventBus::new();
        let mut rx = bus.subscribe("message.inbound");

        let data = make_event_data("group", "image", r#"{"image_key":"img_abc"}"#);
        handle_message_receive(data, &bus, "bot_id", None, None).await;

        let event = tokio::time::timeout(std::time::Duration::from_secs(1), rx.recv())
            .await
            .expect("event should be published")
            .expect("no error");

        let msg: InboundMessage = serde_json::from_value(event.data).unwrap();
        // 非 text 消息，content 原样保留
        assert_eq!(msg.text.as_deref(), Some(r#"{"image_key":"img_abc"}"#));
    }

    #[tokio::test]
    async fn test_handle_video_message() {
        let bus = EventBus::new();
        let mut rx = bus.subscribe("message.inbound");

        let data = make_event_data(
            "group",
            "media",
            r#"{"file_key":"file_v3_abc","image_key":"img_v3_cover"}"#,
        );
        handle_message_receive(data, &bus, "bot_id", None, None).await;

        let event = tokio::time::timeout(std::time::Duration::from_secs(1), rx.recv())
            .await
            .expect("event should be published")
            .expect("no error");

        let msg: InboundMessage = serde_json::from_value(event.data).unwrap();
        assert_eq!(msg.msg_type, MessageType::Video);
        let media = msg.media.expect("video should carry a media attachment");
        assert_eq!(media[0].media_type, MediaType::Video);
        assert_eq!(media[0].url.as_deref(), Some("file_v3_abc"));
        assert_eq!(media[0].thumbnail_url.as_deref(), Some("img_v3_cover"));
    }

    #[tokio::test]
    async fn test_handle_post_message_is_richtext() {
        let bus = EventBus::new();
        let mut rx = bus.subscribe("message.inbound");

        let data = make_event_data(
            "group",
            "post",
            r#"{"zh-CN":{"title":"标题","content":[[{"tag":"text","text":"正文"}]]}}"#,
        );
        handle_message_receive(data, &bus, "bot_id", None, None).await;

        let event = tokio::time::timeout(std::time::Duration::from_secs(1), rx.recv())
            .await
            .expect("event should be published")
            .expect("no error");

        let msg: InboundMessage = serde_json::from_value(event.data).unwrap();
        assert_eq!(msg.msg_type, MessageType::RichText);
    }

    #[tokio::test]
    async fn test_handle_interactive_message() {
        let bus = EventBus::new();
        let mut rx = bus.subscribe("message.inbound");

        let data = make_event_data("group", "interactive", r#"{"type":"card"}"#);
        handle_message_receive(data, &bus, "bot_id", None, None).await;

        let event = tokio::time::timeout(std::time::Duration::from_secs(1), rx.recv())
            .await
            .expect("event should be published")
            .expect("no error");

        let msg: InboundMessage = serde_json::from_value(event.data).unwrap();
        assert_eq!(msg.msg_type, MessageType::Interactive);
    }

    #[tokio::test]
    async fn test_handle_share_chat_message() {
        let bus = EventBus::new();
        let mut rx = bus.subscribe("message.inbound");

        let data = make_event_data("group", "share_chat", r#"{"chat_id":"oc_xxx"}"#);
        handle_message_receive(data, &bus, "bot_id", None, None).await;

        let event = tokio::time::timeout(std::time::Duration::from_secs(1), rx.recv())
            .await
            .expect("event should be published")
            .expect("no error");

        let msg: InboundMessage = serde_json::from_value(event.data).unwrap();
        assert_eq!(msg.msg_type, MessageType::Share);
    }

    #[tokio::test]
    async fn test_handle_unknown_chat_type_should_not_publish() {
        let bus = EventBus::new();
        let mut rx = bus.subscribe("message.inbound");

        let data = make_event_data("unknown", "text", r#"{"text":"x"}"#);
        handle_message_receive(data, &bus, "bot_id", None, None).await;

        // 不应该有事件被发布
        let result = tokio::time::timeout(std::time::Duration::from_millis(200), rx.recv()).await;
        assert!(
            result.is_err(),
            "should not publish event for unknown chat type"
        );
    }

    #[tokio::test]
    async fn test_handle_malformed_content_uses_raw() {
        let bus = EventBus::new();
        let mut rx = bus.subscribe("message.inbound");

        // content 不是有效 JSON
        let data = make_event_data("group", "text", "not_json");
        handle_message_receive(data, &bus, "bot_id", None, None).await;

        let event = tokio::time::timeout(std::time::Duration::from_secs(1), rx.recv())
            .await
            .expect("event should be published")
            .expect("no error");

        let msg: InboundMessage = serde_json::from_value(event.data).unwrap();
        // 解析失败时使用原始 content
        assert_eq!(msg.text.as_deref(), Some("not_json"));
    }

    #[tokio::test]
    async fn test_handle_invalid_event_data() {
        let bus = EventBus::new();
        let mut rx = bus.subscribe("message.inbound");

        // 无效的事件数据（没有 message 字段）
        let invalid_data = serde_json::json!({"invalid": true});
        handle_message_receive(invalid_data, &bus, "bot_id", None, None).await;

        // 不应该发布事件
        let result = tokio::time::timeout(std::time::Duration::from_millis(200), rx.recv()).await;
        assert!(result.is_err(), "should not publish event for invalid data");
    }

    #[tokio::test]
    async fn test_handle_missing_msg_type_error() {
        let bus = EventBus::new();
        let mut rx = bus.subscribe("message.inbound");

        // 缺少 message_type 字段（使用旧字段名 msg_type 而不是 message_type）
        let data = serde_json::json!({
            "sender": {
                "sender_id": { "open_id": "ou_test" },
                "sender_type": "user"
            },
            "message": {
                "message_id": "om_test",
                "chat_id": "oc_test",
                "chat_type": "group",
                "msg_type": "text",
                "content": "{}",
                "create_time": "0"
            }
        });
        handle_message_receive(data, &bus, "bot_id", None, None).await;

        // 使用旧字段名 msg_type 会导致解析失败，不应发布事件
        let result = tokio::time::timeout(std::time::Duration::from_millis(200), rx.recv()).await;
        assert!(
            result.is_err(),
            "should not publish event when message_type field is missing"
        );
    }

    #[tokio::test]
    async fn test_timestamp_parse_fallback() {
        let bus = EventBus::new();
        let mut rx = bus.subscribe("message.inbound");

        let mut data = make_event_data("group", "text", r#"{"text":"fallback"}"#);
        // 非法时间戳
        if let Some(msg) = data.get_mut("message")
            && let Some(obj) = msg.as_object_mut()
        {
            obj.insert("create_time".to_string(), serde_json::json!("not_a_number"));
        }
        handle_message_receive(data, &bus, "bot_id", None, None).await;

        let event = tokio::time::timeout(std::time::Duration::from_secs(1), rx.recv())
            .await
            .expect("event should be published")
            .expect("no error");

        let msg: InboundMessage = serde_json::from_value(event.data).unwrap();
        // 时间戳应回退为当前时间
        let now = chrono::Utc::now().timestamp_millis();
        assert!(msg.timestamp > 0 && msg.timestamp <= now);
    }

    #[tokio::test]
    async fn test_sender_open_id_missing_falls_back_to_user_id() {
        let bus = EventBus::new();
        let mut rx = bus.subscribe("message.inbound");

        // 部分移动端投递缺少 open_id，仅有 user_id：不应丢弃事件
        let mut data = make_event_data("p2p", "text", r#"{"text":"fallback-id"}"#);
        if let Some(sender) = data.get_mut("sender")
            && let Some(sender_id) = sender.get_mut("sender_id")
            && let Some(obj) = sender_id.as_object_mut()
        {
            obj.remove("open_id");
            obj.insert("user_id".to_string(), serde_json::json!("u_emp_001"));
        }
        handle_message_receive(data, &bus, "bot_id", None, None).await;

        let event = tokio::time::timeout(std::time::Duration::from_secs(1), rx.recv())
            .await
            .expect("event should still be published")
            .expect("no error");

        let msg: InboundMessage = serde_json::from_value(event.data).unwrap();
        // 发送者 id 回退到 user_id
        assert_eq!(msg.sender.id, "u_emp_001");
        assert_eq!(msg.chat_type, ChatType::Dm);
    }
}
