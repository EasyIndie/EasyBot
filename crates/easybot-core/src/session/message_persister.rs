//! 消息持久化器
//!
//! 订阅事件总线上的入站消息事件，将消息持久化到存储层。
//! 与会话桥接器（SessionBridge）协同工作，各自专注：
//! - SessionBridge：创建/更新会话
//! - MessagePersister：持久化消息内容
//!
//! 消息先进入内存缓冲区，每隔 1 秒或缓冲区满（50 条）时批量写入存储层。
//! 写入失败时自动重试（每轮最多 3 次，指数退避）；重试耗尽后把批次放回
//! 队列头部，等待下一轮刷新，避免数据库短暂故障导致消息静默丢失。
//!
//! ## 与事件总线的解耦（RFC-0002 阶段 4）
//!
//! 旧实现在广播订阅循环里直接 `await` 数据库写入：写库期间不消费广播，
//! 突发流量下广播通道（容量小）溢出 → **丢的是消息历史**。
//!
//! 现在拆成两个任务：
//! 1. 订阅任务：广播 → `try_send` 进有界队列（容量 4096），永不阻塞；
//! 2. 写入任务：从队列取消息 → 攒批 → 批量写库。
//!
//! 队列满时按 D6 **不落盘**：计数 + ERROR 日志（指标
//! `persister_dropped_total` / `persister_queue_depth`），并写入
//! `messages` 的丢失风险由运维可见（持续过载应切 PostgreSQL）。

use futures::StreamExt;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;
use tokio::sync::Mutex;
use tokio::sync::mpsc;
use tracing::{error, info, warn};

use crate::bus::EventBus;
use crate::storage::{MessageStore, StoredMessage};
use crate::types::message::InboundMessage;

/// 刷新间隔：缓冲区非空时，每隔此间隔写入存储
const FLUSH_INTERVAL: Duration = Duration::from_secs(1);

/// 缓冲区容量：达到此数量立即刷新（不等定时器）
const BATCH_SIZE: usize = 50;

/// 最大重试次数
const MAX_RETRIES: u32 = 3;

/// 入站消息 → 持久化 有界队列容量。
///
/// 4096 ≈ 50 批（batch=50），在 1k msg/s 的入站速率下可吸收约 4 秒的写库抖动。
const QUEUE_CAPACITY: usize = 4096;

/// 因队列满被丢弃的消息总数（D6：不落盘，但必须可观测）。
static DROPPED_TOTAL: AtomicU64 = AtomicU64::new(0);

/// 当前队列中待写入的消息数。
static QUEUE_DEPTH: AtomicU64 = AtomicU64::new(0);

/// 持久化器运行统计（供 Prometheus 指标读取）。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PersisterStats {
    /// 累计因队列满丢弃的消息数。
    pub dropped_total: u64,
    /// 当前待写入队列深度。
    pub queue_depth: u64,
}

/// 读取持久化器统计（无锁，Prometheus 抓取时调用）。
pub fn stats() -> PersisterStats {
    PersisterStats {
        dropped_total: DROPPED_TOTAL.load(Ordering::Relaxed),
        queue_depth: QUEUE_DEPTH.load(Ordering::Relaxed),
    }
}

/// 消息持久化器
///
/// 订阅 `message.inbound` 事件，将入站消息批量写入 MessageStore。
pub struct MessagePersister;

impl MessagePersister {
    /// 启动消息持久化后台任务
    ///
    /// 两个任务：订阅（广播 → 有界队列，永不阻塞）与写入（队列 → 批量落库）。
    /// 队列满时按 RFC-0002 D6 丢弃并计数（不落盘），见 [`stats`]。
    pub fn start(event_bus: Arc<EventBus>, message_store: Arc<dyn MessageStore>) {
        let mut event_stream =
            event_bus.subscribe_many(&[crate::types::event::event_types::MESSAGE_INBOUND]);
        let (tx, mut rx) = mpsc::channel::<StoredMessage>(QUEUE_CAPACITY);

        // ── 任务 1：订阅（绝不 await 存储层）──
        tokio::spawn(async move {
            while let Some(event) = event_stream.next().await {
                let Ok(inbound) = serde_json::from_value::<InboundMessage>(event.data) else {
                    continue;
                };
                let stored = StoredMessage::from_inbound(&inbound);
                match tx.try_send(stored) {
                    Ok(()) => {
                        QUEUE_DEPTH.fetch_add(1, Ordering::Relaxed);
                    }
                    Err(mpsc::error::TrySendError::Full(_)) => {
                        let dropped = DROPPED_TOTAL.fetch_add(1, Ordering::Relaxed) + 1;
                        // 只在首次与每 1000 条时打日志，避免过载时刷爆日志
                        if dropped == 1 || dropped.is_multiple_of(1000) {
                            error!(
                                "Message persist queue full (capacity {QUEUE_CAPACITY}); \
                                 dropped {dropped} message(s) so far — history loss is possible, \
                                 consider PostgreSQL or a higher ingest ceiling (RFC-0002 §6.3)"
                            );
                        }
                    }
                    Err(mpsc::error::TrySendError::Closed(_)) => break,
                }
            }
            info!("Message persister subscriber stopped (event bus closed)");
        });

        // ── 任务 2：写入（攒批 + 重试，消费队列）──
        let buffer: Arc<Mutex<Vec<StoredMessage>>> =
            Arc::new(Mutex::new(Vec::with_capacity(BATCH_SIZE)));
        tokio::spawn(async move {
            info!(
                "Message persister started (queue={}, {}ms flush, batch={})",
                QUEUE_CAPACITY,
                FLUSH_INTERVAL.as_millis(),
                BATCH_SIZE
            );

            let mut flush_timer = tokio::time::interval(FLUSH_INTERVAL);
            flush_timer.tick().await; // skip first immediate tick

            loop {
                tokio::select! {
                    item = rx.recv() => {
                        match item {
                            Some(stored) => {
                                QUEUE_DEPTH.fetch_sub(1, Ordering::Relaxed);
                                let should_flush = {
                                    let mut buf = buffer.lock().await;
                                    buf.push(stored);
                                    buf.len() >= BATCH_SIZE
                                };
                                if should_flush {
                                    flush_batch(&buffer, &message_store).await;
                                    flush_timer.reset();
                                }
                            }
                            None => {
                                // 队列关闭（进程收敛）：最后刷新一次再退出
                                flush_batch(&buffer, &message_store).await;
                                info!("Message persister stopped (queue closed)");
                                return;
                            }
                        }
                    }
                    _ = flush_timer.tick() => {
                        flush_batch(&buffer, &message_store).await;
                    }
                }
            }
        });
    }
}

/// 将缓冲区中的所有消息批量写入存储
///
/// 采用原子取出策略：先 `take` 缓冲区，再尝试写入。
/// 写入失败时最多重试 MAX_RETRIES 次（指数退避）。
/// 重试耗尽后，批次会重新放回缓冲区头部。刷新调用串行执行，因此重新入队
/// 时只需把失败批次放在刷新期间到达的新消息之前，即可保持接收顺序。
async fn flush_batch(buffer: &Arc<Mutex<Vec<StoredMessage>>>, store: &Arc<dyn MessageStore>) {
    let batch: Vec<StoredMessage> = {
        let mut buf = buffer.lock().await;
        if buf.is_empty() {
            return;
        }
        std::mem::take(&mut *buf)
    };

    let count = batch.len();

    for attempt in 1..=MAX_RETRIES {
        match store.store_messages(&batch).await {
            Ok(()) => {
                if attempt > 1 {
                    info!(
                        "Message batch ({} msgs) persisted after {} retries",
                        count,
                        attempt - 1
                    );
                }
                return;
            }
            Err(e) if attempt < MAX_RETRIES => {
                let delay = Duration::from_millis(100 * attempt as u64);
                warn!(
                    "Failed to persist {} messages (attempt {}/{}): {} — retrying in {:?}",
                    count, attempt, MAX_RETRIES, e, delay,
                );
                tokio::time::sleep(delay).await;
            }
            Err(e) => {
                error!(
                    "Failed to persist {} messages after {} attempts: {} — retaining batch for retry",
                    count, MAX_RETRIES, e,
                );
                let mut buf = buffer.lock().await;
                let mut queued_during_flush = std::mem::take(&mut *buf);
                let mut retained = batch;
                retained.append(&mut queued_during_flush);
                *buf = retained;
                return;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use async_trait::async_trait;
    use serde_json::json;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex as StdMutex};
    use std::time::Duration;

    use crate::bus::EventBus;
    use crate::session::SessionManager;
    use crate::session::bridge::SessionBridge;
    use crate::session::message_persister::MessagePersister;
    use crate::storage::sqlite::{SqliteMessageStore, run_migrations};
    use crate::storage::{MessageFilter, MessageStore, StoreError, StoredMessage};
    use crate::types::event::event_types::MESSAGE_INBOUND;
    use crate::types::message::{ChatType, InboundMessage, MessageSender, MessageType};

    /// 创建测试用的入站消息
    fn test_inbound_message() -> InboundMessage {
        InboundMessage {
            id: uuid::Uuid::new_v4().to_string(),
            platform: "telegram".to_string().into(),
            bot_id: None,
            msg_type: MessageType::Text,
            text: Some("Hello from test".to_string()),
            sender: MessageSender {
                id: "user1".to_string(),
                name: Some("Alice".to_string()),
                username: None,
                avatar_url: None,
                is_bot: false,
                role: None,
                language_code: None,
            },
            recipient: None,
            chat_id: "12345".to_string(),
            chat_name: Some("Test Chat".to_string()),
            chat_type: ChatType::Dm,
            guild_id: None,
            thread_id: None,
            root_id: None,
            timestamp: chrono::Utc::now().timestamp_millis(),
            media: None,
            command: None,
            callback: None,
            reply_to: None,
            mentions: None,
            mentioned: None,
            metadata: None,
        }
    }

    /// 将 InboundMessage 发布为 EventBus 事件
    fn publish_inbound(event_bus: &EventBus, msg: &InboundMessage) {
        let event = crate::types::event::GatewayEvent {
            event_type: MESSAGE_INBOUND.to_string(),
            source: "test".to_string(),
            timestamp: chrono::Utc::now().timestamp_millis(),
            data: serde_json::to_value(msg).unwrap(),
            metadata: None,
        };
        event_bus.publish(event);
    }

    struct RecoveringMessageStore {
        failures_left: AtomicUsize,
        stored: StdMutex<Vec<StoredMessage>>,
    }

    #[async_trait]
    impl MessageStore for RecoveringMessageStore {
        async fn store_message(&self, msg: &StoredMessage) -> Result<(), StoreError> {
            self.store_messages(std::slice::from_ref(msg)).await
        }

        async fn store_messages(&self, msgs: &[StoredMessage]) -> Result<(), StoreError> {
            // Equivalent to `AtomicUsize::fetch_update` with `checked_sub(1)`:
            // atomically decrement when positive and inject a transient outage.
            // `fetch_update` is deprecated in favour of `try_update`, but
            // `try_update` is only stable past our MSRV (1.94), so use a CAS loop.
            let mut left = self.failures_left.load(Ordering::SeqCst);
            while left > 0 {
                match self.failures_left.compare_exchange_weak(
                    left,
                    left - 1,
                    Ordering::SeqCst,
                    Ordering::SeqCst,
                ) {
                    Ok(_) => return Err(StoreError::Database("injected outage".into())),
                    Err(actual) => left = actual,
                }
            }
            self.stored.lock().unwrap().extend_from_slice(msgs);
            Ok(())
        }

        async fn list_messages(
            &self,
            _filter: &MessageFilter,
        ) -> Result<Vec<StoredMessage>, StoreError> {
            Ok(self.stored.lock().unwrap().clone())
        }

        async fn delete_message(&self, _id: &str) -> Result<bool, StoreError> {
            Ok(false)
        }

        async fn delete_messages_by_bot(&self, _bot_id: &str) -> Result<u64, StoreError> {
            Ok(0)
        }

        async fn delete_orphan_messages(&self, _grace_before: i64) -> Result<u64, StoreError> {
            Ok(0)
        }

        async fn delete_messages_by_session(&self, _session_key: &str) -> Result<u64, StoreError> {
            Ok(0)
        }
    }

    #[tokio::test]
    async fn failed_batch_is_retained_and_persisted_after_recovery() {
        let store: Arc<dyn MessageStore> = Arc::new(RecoveringMessageStore {
            failures_left: AtomicUsize::new(super::MAX_RETRIES as usize),
            stored: StdMutex::new(Vec::new()),
        });
        let first = StoredMessage::from_inbound(&test_inbound_message());
        let first_id = first.id.clone();
        let buffer = Arc::new(tokio::sync::Mutex::new(vec![first]));

        super::flush_batch(&buffer, &store).await;
        assert_eq!(
            buffer.lock().await.len(),
            1,
            "failed batch must be retained"
        );

        let mut second_message = test_inbound_message();
        second_message.text = Some("arrived during outage".into());
        let second = StoredMessage::from_inbound(&second_message);
        let second_id = second.id.clone();
        buffer.lock().await.push(second);

        super::flush_batch(&buffer, &store).await;
        assert!(buffer.lock().await.is_empty());
        let stored = store
            .list_messages(&MessageFilter::default())
            .await
            .unwrap();
        assert_eq!(
            stored.iter().map(|message| &message.id).collect::<Vec<_>>(),
            vec![&first_id, &second_id],
            "retained messages must remain ahead of newer arrivals"
        );
    }

    #[tokio::test]
    async fn test_persister_stores_inbound_message() {
        let event_bus = Arc::new(EventBus::new());
        let pool = sqlx::SqlitePool::connect(":memory:").await.unwrap();
        run_migrations(&pool).await.unwrap();
        let message_store: Arc<dyn MessageStore> = Arc::new(SqliteMessageStore::new(pool.clone()));

        MessagePersister::start(event_bus.clone(), message_store);

        tokio::time::sleep(Duration::from_millis(200)).await;

        let msg = test_inbound_message();
        publish_inbound(&event_bus, &msg);

        // 等待批量刷新（FLUSH_INTERVAL = 1s，加 200ms 余量）
        tokio::time::sleep(Duration::from_millis(1500)).await;

        let stored_messages = SqliteMessageStore::new(pool)
            .list_messages(&MessageFilter {
                session_key: None,
                platform: Some("telegram".to_string()),
                bot_id: None,
                chat_id: None,
                limit: Some(10),
                offset: None,
                before: None,
            })
            .await
            .unwrap();
        assert_eq!(stored_messages.len(), 1, "Should have stored 1 message");
        assert_eq!(stored_messages[0].platform, "telegram");
        assert_eq!(stored_messages[0].text.as_deref(), Some("Hello from test"));
    }

    #[tokio::test]
    async fn test_persister_ignores_non_inbound_events() {
        let event_bus = Arc::new(EventBus::new());
        let pool = sqlx::SqlitePool::connect(":memory:").await.unwrap();
        run_migrations(&pool).await.unwrap();
        let message_store: Arc<dyn MessageStore> = Arc::new(SqliteMessageStore::new(pool.clone()));

        MessagePersister::start(event_bus.clone(), message_store);

        tokio::time::sleep(Duration::from_millis(200)).await;

        // 发布非入站消息事件
        let event = crate::types::event::GatewayEvent {
            event_type: "adapter.connected".to_string(),
            source: "test".to_string(),
            timestamp: chrono::Utc::now().timestamp_millis(),
            data: json!({"platform": "telegram"}),
            metadata: None,
        };
        event_bus.publish(event);

        tokio::time::sleep(Duration::from_millis(300)).await;

        let stored_messages = SqliteMessageStore::new(pool)
            .list_messages(&MessageFilter {
                session_key: None,
                platform: None,
                bot_id: None,
                chat_id: None,
                limit: Some(10),
                offset: None,
                before: None,
            })
            .await
            .unwrap();
        assert!(
            stored_messages.is_empty(),
            "Should not store non-message events"
        );
    }

    #[tokio::test]
    async fn test_persister_multiple_messages() {
        let event_bus = Arc::new(EventBus::new());
        let pool = sqlx::SqlitePool::connect(":memory:").await.unwrap();
        run_migrations(&pool).await.unwrap();
        let message_store: Arc<dyn MessageStore> = Arc::new(SqliteMessageStore::new(pool.clone()));

        MessagePersister::start(event_bus.clone(), message_store);

        tokio::time::sleep(Duration::from_millis(200)).await;

        for i in 0..3 {
            let mut msg = test_inbound_message();
            msg.text = Some(format!("Message {}", i));
            publish_inbound(&event_bus, &msg);
        }

        // 等待批量刷新
        tokio::time::sleep(Duration::from_millis(1500)).await;

        let stored_messages = SqliteMessageStore::new(pool)
            .list_messages(&MessageFilter {
                session_key: None,
                platform: Some("telegram".to_string()),
                bot_id: None,
                chat_id: None,
                limit: Some(10),
                offset: None,
                before: None,
            })
            .await
            .unwrap();
        assert_eq!(stored_messages.len(), 3, "Should have stored 3 messages");
    }

    // ── 全管线集成测试 ──

    #[tokio::test]
    async fn test_full_pipeline_inbound() {
        let event_bus = Arc::new(EventBus::new());
        let pool = sqlx::SqlitePool::connect(":memory:").await.unwrap();
        run_migrations(&pool).await.unwrap();
        let message_store: Arc<dyn MessageStore> = Arc::new(SqliteMessageStore::new(pool.clone()));
        let session_manager = Arc::new(SessionManager::new());

        // 启动管线组件
        SessionBridge::start(event_bus.clone(), session_manager.clone(), None);
        MessagePersister::start(event_bus.clone(), message_store.clone());

        tokio::time::sleep(Duration::from_millis(200)).await;

        // 发布入站消息
        let msg = InboundMessage {
            id: "pipe-001".to_string(),
            platform: "test".to_string().into(),
            bot_id: None,
            msg_type: MessageType::Text,
            text: Some("pipeline test".to_string()),
            sender: MessageSender {
                id: "user-pipe".to_string(),
                name: Some("PipelineUser".to_string()),
                username: None,
                avatar_url: None,
                is_bot: false,
                role: None,
                language_code: None,
            },
            recipient: None,
            chat_id: "pipeline-chat".to_string(),
            chat_name: Some("Pipe Test".to_string()),
            chat_type: ChatType::Dm,
            guild_id: None,
            thread_id: None,
            root_id: None,
            timestamp: chrono::Utc::now().timestamp_millis(),
            media: None,
            command: None,
            callback: None,
            reply_to: None,
            mentions: None,
            mentioned: None,
            metadata: None,
        };
        let event = crate::types::event::GatewayEvent {
            event_type: MESSAGE_INBOUND.to_string(),
            source: "test".to_string(),
            timestamp: chrono::Utc::now().timestamp_millis(),
            data: serde_json::to_value(&msg).unwrap(),
            metadata: None,
        };
        event_bus.publish(event);

        // 等待批量刷新
        tokio::time::sleep(Duration::from_millis(1500)).await;

        // 验证会话已创建
        let session = session_manager.get("test:pipeline-chat");
        assert!(session.is_some(), "SessionBridge should create session");
        assert_eq!(
            session.unwrap().source.chat_name,
            Some("Pipe Test".to_string())
        );

        // 验证消息已持久化
        let stored = SqliteMessageStore::new(pool)
            .list_messages(&MessageFilter {
                session_key: None,
                platform: Some("test".to_string()),
                bot_id: None,
                chat_id: None,
                limit: Some(10),
                offset: None,
                before: None,
            })
            .await
            .unwrap();
        assert_eq!(stored.len(), 1, "MessagePersister should store 1 message");
        assert_eq!(stored[0].text.as_deref(), Some("pipeline test"));
    }

    #[tokio::test]
    async fn test_full_pipeline_non_inbound_ignored() {
        let event_bus = Arc::new(EventBus::new());
        let pool = sqlx::SqlitePool::connect(":memory:").await.unwrap();
        run_migrations(&pool).await.unwrap();
        let message_store: Arc<dyn MessageStore> = Arc::new(SqliteMessageStore::new(pool.clone()));
        let session_manager = Arc::new(SessionManager::new());

        SessionBridge::start(event_bus.clone(), session_manager.clone(), None);
        MessagePersister::start(event_bus.clone(), message_store.clone());

        tokio::time::sleep(Duration::from_millis(200)).await;

        // 发布非消息事件
        let event = crate::types::event::GatewayEvent {
            event_type: "adapter.connected".to_string(),
            source: "test".to_string(),
            timestamp: chrono::Utc::now().timestamp_millis(),
            data: json!({"platform": "test"}),
            metadata: None,
        };
        event_bus.publish(event);

        tokio::time::sleep(Duration::from_millis(300)).await;

        // 会话和消息均不应被创建
        assert_eq!(session_manager.count(), 0, "No session should be created");
        let stored = SqliteMessageStore::new(pool)
            .list_messages(&MessageFilter::default())
            .await
            .unwrap();
        assert!(stored.is_empty(), "No message should be stored");
    }
}

#[cfg(test)]
mod burst_tests {
    use super::*;
    use crate::bus::EventBus;
    use crate::storage::MessageFilter;
    use crate::storage::sqlite::{SqliteMessageStore, run_migrations};
    use crate::types::event::{GatewayEvent, event_types};
    use crate::types::message::{ChatType, InboundMessage, MessageSender, MessageType};
    use sqlx::sqlite::SqlitePool;

    fn burst_message(index: usize) -> InboundMessage {
        InboundMessage {
            id: format!("burst-{index}"),
            platform: "telegram".to_string().into(),
            bot_id: Some("telegram".to_string()),
            msg_type: MessageType::Text,
            text: Some(format!("burst {index}")),
            media: None,
            sender: MessageSender {
                id: "u1".to_string(),
                name: Some("alice".to_string()),
                username: None,
                avatar_url: None,
                language_code: None,
                is_bot: false,
                role: None,
            },
            recipient: None,
            chat_id: "chat-1".to_string(),
            chat_name: Some("ops".to_string()),
            chat_type: ChatType::Dm,
            guild_id: None,
            thread_id: None,
            root_id: None,
            timestamp: 1000,
            command: None,
            callback: None,
            reply_to: None,
            mentions: None,
            mentioned: None,
            metadata: None,
        }
    }

    /// RFC-0002 §6.5「突发不丢」基准的轻量版：1000 条入站消息（单 bot 500 msg/s × 2s）
    /// 在写入侧不阻塞订阅的情况下应全部落入持久化器队列，不产生丢弃。
    ///
    /// 事件总线容量（1024）是第二道缓冲，由 `EventBus` 单测覆盖。
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn burst_of_one_thousand_messages_is_not_dropped() {
        let pool = SqlitePool::connect(":memory:").await.unwrap();
        run_migrations(&pool).await.unwrap();
        let store: Arc<dyn MessageStore> = Arc::new(SqliteMessageStore::new(pool));
        let bus = Arc::new(EventBus::new());
        MessagePersister::start(bus.clone(), store.clone());

        let before = stats();
        for i in 0..1000 {
            let msg = burst_message(i);
            bus.publish(GatewayEvent::new(
                event_types::MESSAGE_INBOUND,
                "telegram",
                serde_json::to_value(&msg).unwrap(),
            ));
        }

        // 等队列清空（最多 10s）
        for _ in 0..200 {
            if stats().queue_depth == 0 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }

        let after = stats();
        assert!(
            after.dropped_total == before.dropped_total,
            "persister must not drop under a 1000-message burst: before={before:?} after={after:?}"
        );

        // 最终全部落库（容忍批量刷新间隔）
        let mut stored = 0;
        for _ in 0..200 {
            stored = store
                .list_messages(&MessageFilter {
                    limit: Some(2000),
                    ..Default::default()
                })
                .await
                .unwrap()
                .len();
            if stored == 1000 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert_eq!(stored, 1000, "all burst messages must be persisted");
    }
}
