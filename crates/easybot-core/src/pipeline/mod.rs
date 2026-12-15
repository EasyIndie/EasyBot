//! 消息管线（Inbound / Outbound Pipeline）与扩展 hook（Epic #260 / E10）
//!
//! ## 为什么需要它
//!
//! 入站消息此前由各适配器**直接** `EventBus::publish(MESSAGE_INBOUND)`（8 处），
//! 插件 IPC 另有 1 处 —— 在进入事件总线**之前没有任何统一入口**，因此：
//!
//! - 无法在消息放行前做安全拦截（Guard）；
//! - 无法统一改写消息（Transform）；
//! - `EventBus` 是 `broadcast`（cap 1024），消费端 `Lagged` 会丢事件，
//!   **不能作为 Guard 的可靠执行入口**。
//!
//! 结论（见 `docs/other/plugin-pipeline-adr.md`）：**采用方案 A**
//! （入站发布调用统一迁移到 `EventBus::publish_inbound`，异步经过管线）。
//! 方案 B（包装同步 `publish()`）不可行：`publish()` 是同步函数，无法 await
//! 异步 Guard；且 `publish()` 返回值语义（订阅者计数）被现有调用方依赖。
//!
//! ## 执行语义（冻结）
//!
//! ```text
//! 原始消息 → Guard 阶段（按 priority + 稳定顺序；阻断即短路）
//!         → Transform 阶段（按 priority 串行；上输出即下输入）
//!         → 最终消息 ├─ 后续业务（Session/落库/Webhook/WS/API）
//!                   └─ Observe（异步，默认观察最终消息）
//! ```
//!
//! - **Guard**：必须等待（**有界等待**），超时/失败按被授权的 `failPolicy` 决策；
//! - **Transform**：必须等待；超时/失败/输出非法 → **保留当前消息**并继续下一环；
//!   默认不允许因单包异常导致消息丢失；
//! - **Observe**：不等待、独立任务、失败不影响主流程（订阅 EventBus）。

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use tracing::{debug, warn};

use crate::bus::EventBus;
use crate::types::error::GatewayError;
use crate::types::event::{GatewayEvent, event_types};
use crate::types::message::SendTextParams;

/// 默认单 hook 超时（毫秒）。初始目标值，非不可变契约（见方案 §2.4）。
pub const DEFAULT_HOOK_TIMEOUT_MS: u64 = 5;
/// 默认单消息规则总预算（毫秒）。
pub const DEFAULT_TOTAL_BUDGET_MS: u64 = 20;
/// 宿主允许的全局最大预算上限（毫秒）—— 规则包不得突破。
pub const HOST_MAX_BUDGET_MS: u64 = 2_000;

/// 消息方向
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FlowDirection {
    /// 入站（平台 → 宿主）
    Inbound,
    /// 出站（宿主 → 平台）
    Outbound,
}

impl FlowDirection {
    /// 字符串形式
    pub fn as_str(self) -> &'static str {
        match self {
            FlowDirection::Inbound => "inbound",
            FlowDirection::Outbound => "outbound",
        }
    }
}

/// 流经管线的消息视图（payload 为 `InboundMessage` 或 `SendTextParams` 的 JSON）
#[derive(Debug, Clone)]
pub struct FlowMessage {
    /// 方向
    pub direction: FlowDirection,
    /// 事件类型（出站为 `message.outbound`）
    pub event_type: String,
    /// 来源（平台 / bot 标识）
    pub source: String,
    /// 消息载荷（JSON）
    pub payload: serde_json::Value,
}

impl FlowMessage {
    /// 取文本内容（入站 `text`，出站 `message.text`）
    pub fn text(&self) -> Option<String> {
        match self.direction {
            FlowDirection::Inbound => self
                .payload
                .get("text")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string()),
            FlowDirection::Outbound => self
                .payload
                .get("message")
                .and_then(|m| m.get("text"))
                .or_else(|| self.payload.get("text"))
                .and_then(|v| v.as_str())
                .map(|s| s.to_string()),
        }
    }

    /// 取 chat_id
    pub fn chat_id(&self) -> Option<String> {
        self.payload
            .get("chat_id")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string())
    }

    /// 取 chat_type（`private` / `group` / `channel` / `thread`）
    pub fn chat_type(&self) -> Option<String> {
        self.payload
            .get("chat_type")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string())
    }

    /// 取 bot_id（多实例路由身份）
    pub fn bot_id(&self) -> Option<String> {
        self.payload
            .get("bot_id")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string())
    }

    /// 取发送者 id
    pub fn sender_id(&self) -> Option<String> {
        self.payload
            .get("sender")
            .and_then(|s| s.get("id"))
            .and_then(|v| v.as_str())
            .map(|s| s.to_string())
    }

    /// 取消息类型（`text` / `image` / `video` / `audio` / `document` / ...）
    pub fn msg_type(&self) -> Option<String> {
        self.payload
            .get("msg_type")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string())
    }

    /// 取 metadata（入站 message.metadata / 出站 metadata）
    pub fn metadata(&self) -> Option<&serde_json::Value> {
        self.payload.get("metadata")
    }
}

/// Guard 决策
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HookDecision {
    /// 放行
    Allow,
    /// 阻断（附可读原因）
    Block {
        /// 阻断原因（写入阻断事件与日志）
        reason: String,
    },
}

/// Transform 结果
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TransformOutcome {
    /// 未修改
    Unchanged,
    /// 已改写（`FlowMessage.payload` 为改写后的消息）
    Changed,
    /// 输出非法 —— 宿主回滚本次改写并继续下一环
    Rejected(String),
    /// 执行失败 —— 宿主回滚本次改写并继续下一环
    Failed(String),
}

/// 消息管线 hook（Guard / Transform）
///
/// `guard` 与 `transform` 都有默认实现，按需覆盖其一即可。
#[async_trait]
pub trait MessageHook: Send + Sync {
    /// hook 名称（日志/阻断事件用）
    fn name(&self) -> &str;

    /// 优先级（**小者先执行**；同级按注册顺序，稳定可复现）
    fn priority(&self) -> i32 {
        0
    }

    /// 期望的失败策略：`true` = fail-closed
    ///
    /// **注意**：仅当 {@link MessageHook::fail_closed_authorized} 返回 `true` 时生效
    /// （官方发布者或管理员显式授权的包）。否则宿主强制按 fail-open 处理。
    fn fail_closed(&self) -> bool {
        false
    }

    /// 该 hook 的 fail-closed 策略是否已被宿主授权（默认否）
    fn fail_closed_authorized(&self) -> bool {
        false
    }

    /// 实际生效的失败策略：仅在「声明 + 授权」同时成立时才是 fail-closed
    fn effective_fail_closed(&self) -> bool {
        self.fail_closed() && self.fail_closed_authorized()
    }

    /// 单 hook 最大等待时间
    fn timeout(&self) -> Duration {
        Duration::from_millis(DEFAULT_HOOK_TIMEOUT_MS)
    }

    /// Guard：放行或阻断
    async fn guard(&self, _msg: &mut FlowMessage) -> HookDecision {
        HookDecision::Allow
    }

    /// Transform：改写消息（可直接修改 `msg.payload`）
    async fn transform(&self, _msg: &mut FlowMessage) -> TransformOutcome {
        TransformOutcome::Unchanged
    }
}

/// 管线运行指标（只增计数器；供健康/可观测使用）
#[derive(Debug, Default)]
pub struct PipelineMetrics {
    /// Guard 执行次数
    pub guards_run: AtomicU64,
    /// Guard 阻断次数
    pub guards_blocked: AtomicU64,
    /// Guard 超时次数
    pub guard_timeouts: AtomicU64,
    /// Guard 错误次数（非超时）
    pub guard_errors: AtomicU64,
    /// Transform 超时次数
    pub transform_timeouts: AtomicU64,
    /// Transform 失败/拒绝次数
    pub transform_failures: AtomicU64,
    /// 总预算耗尽跳过次数
    pub budget_exhausted: AtomicU64,
}

impl PipelineMetrics {
    /// 以 JSON 形式导出（供 API/指标）
    pub fn snapshot(&self) -> serde_json::Value {
        serde_json::json!({
            "guards_run": self.guards_run.load(Ordering::Relaxed),
            "guards_blocked": self.guards_blocked.load(Ordering::Relaxed),
            "guard_timeouts": self.guard_timeouts.load(Ordering::Relaxed),
            "guard_errors": self.guard_errors.load(Ordering::Relaxed),
            "transform_timeouts": self.transform_timeouts.load(Ordering::Relaxed),
            "transform_failures": self.transform_failures.load(Ordering::Relaxed),
            "budget_exhausted": self.budget_exhausted.load(Ordering::Relaxed),
        })
    }
}

/// 消息管线（可被多组件共享；hook 集合支持热替换）
pub struct MessagePipeline {
    guards: RwLock<Arc<Vec<Arc<dyn MessageHook>>>>,
    transforms: RwLock<Arc<Vec<Arc<dyn MessageHook>>>>,
    /// 单消息规则总预算（受 [`HOST_MAX_BUDGET_MS`] 上限约束）
    total_budget: Duration,
    /// 运行指标
    pub metrics: Arc<PipelineMetrics>,
}

impl Default for MessagePipeline {
    fn default() -> Self {
        Self::new()
    }
}

fn sort_hooks(mut hooks: Vec<Arc<dyn MessageHook>>) -> Vec<Arc<dyn MessageHook>> {
    // 稳定排序：同 priority 保持注册顺序
    hooks.sort_by_key(|h| h.priority());
    hooks
}

impl MessagePipeline {
    /// 空管线（纯透传）
    pub fn new() -> Self {
        Self {
            guards: RwLock::new(Arc::new(Vec::new())),
            transforms: RwLock::new(Arc::new(Vec::new())),
            total_budget: Duration::from_millis(DEFAULT_TOTAL_BUDGET_MS),
            metrics: Arc::new(PipelineMetrics::default()),
        }
    }

    /// 设置单消息总预算（会被夹到 [`HOST_MAX_BUDGET_MS`] 以内）
    pub fn with_total_budget(mut self, budget: Duration) -> Self {
        let max = Duration::from_millis(HOST_MAX_BUDGET_MS);
        self.total_budget = budget.min(max);
        self
    }

    /// 原子替换 hook 集合（热加载用）。内部按 priority 稳定排序。
    pub fn set_hooks(
        &self,
        guards: Vec<Arc<dyn MessageHook>>,
        transforms: Vec<Arc<dyn MessageHook>>,
    ) {
        let guards = sort_hooks(guards);
        let transforms = sort_hooks(transforms);
        *self.guards.write().unwrap() = Arc::new(guards);
        *self.transforms.write().unwrap() = Arc::new(transforms);
    }

    /// 是否没有任何 hook（快路径）
    pub fn is_empty(&self) -> bool {
        self.guards.read().unwrap().is_empty() && self.transforms.read().unwrap().is_empty()
    }

    /// 当前 Guard 名称列表（诊断/UI）
    pub fn guard_names(&self) -> Vec<String> {
        self.guards
            .read()
            .unwrap()
            .iter()
            .map(|h| h.name().to_string())
            .collect()
    }

    /// 当前 Transform 名称列表（诊断/UI）
    pub fn transform_names(&self) -> Vec<String> {
        self.transforms
            .read()
            .unwrap()
            .iter()
            .map(|h| h.name().to_string())
            .collect()
    }

    /// 单消息总预算
    pub fn total_budget(&self) -> Duration {
        self.total_budget
    }

    /// 入站处理：Guard → Transform → `EventBus.publish`
    ///
    /// 返回最终发布的订阅者数量（阻断时为 0，并发布独立 `message.blocked` 事件）。
    pub async fn process_inbound(&self, bus: &EventBus, mut event: GatewayEvent) -> usize {
        let mut msg = FlowMessage {
            direction: FlowDirection::Inbound,
            event_type: event.event_type.clone(),
            source: event.source.clone(),
            payload: event.data.clone(),
        };
        let started = Instant::now();
        let guards = self.guards.read().unwrap().clone();
        let transforms = self.transforms.read().unwrap().clone();

        // ---- Guard 阶段 ----
        for hook in guards.iter() {
            if started.elapsed() >= self.total_budget {
                self.metrics
                    .budget_exhausted
                    .fetch_add(1, Ordering::Relaxed);
                if hook.effective_fail_closed() {
                    return self
                        .block_inbound(bus, &event, hook.as_ref(), "pipeline budget exhausted")
                        .await;
                }
                debug!(
                    hook = hook.name(),
                    "pipeline budget exhausted; skipping remaining guards"
                );
                continue;
            }
            self.metrics.guards_run.fetch_add(1, Ordering::Relaxed);
            let deadline = hook
                .timeout()
                .min(self.total_budget.saturating_sub(started.elapsed()));
            match tokio::time::timeout(deadline, hook.guard(&mut msg)).await {
                Ok(HookDecision::Allow) => {}
                Ok(HookDecision::Block { reason }) => {
                    self.metrics.guards_blocked.fetch_add(1, Ordering::Relaxed);
                    return self
                        .block_inbound(bus, &event, hook.as_ref(), &reason)
                        .await;
                }
                Err(_) => {
                    self.metrics.guard_timeouts.fetch_add(1, Ordering::Relaxed);
                    warn!(hook = hook.name(), "guard timed out");
                    if hook.effective_fail_closed() {
                        return self
                            .block_inbound(
                                bus,
                                &event,
                                hook.as_ref(),
                                "guard timed out (fail-closed)",
                            )
                            .await;
                    }
                }
            }
        }

        // ---- Transform 阶段（失败/超时/非法输出 → 保留当前消息并继续）----
        for hook in transforms.iter() {
            if started.elapsed() >= self.total_budget {
                self.metrics
                    .budget_exhausted
                    .fetch_add(1, Ordering::Relaxed);
                debug!(
                    hook = hook.name(),
                    "pipeline budget exhausted; skipping remaining transforms"
                );
                break;
            }
            let snapshot = msg.payload.clone();
            let deadline = hook
                .timeout()
                .min(self.total_budget.saturating_sub(started.elapsed()));
            let outcome = tokio::time::timeout(deadline, hook.transform(&mut msg)).await;
            match outcome {
                Ok(TransformOutcome::Unchanged) => {
                    msg.payload = snapshot;
                }
                Ok(TransformOutcome::Changed) => {}
                Ok(TransformOutcome::Rejected(reason)) => {
                    self.metrics
                        .transform_failures
                        .fetch_add(1, Ordering::Relaxed);
                    warn!(hook = hook.name(), %reason, "transform rejected; keeping previous message");
                    msg.payload = snapshot;
                }
                Ok(TransformOutcome::Failed(reason)) => {
                    self.metrics
                        .transform_failures
                        .fetch_add(1, Ordering::Relaxed);
                    warn!(hook = hook.name(), %reason, "transform failed; keeping previous message");
                    msg.payload = snapshot;
                }
                Err(_) => {
                    self.metrics
                        .transform_timeouts
                        .fetch_add(1, Ordering::Relaxed);
                    warn!(
                        hook = hook.name(),
                        "transform timed out; keeping previous message"
                    );
                    msg.payload = snapshot;
                }
            }
        }

        event.data = msg.payload;
        bus.publish(event)
    }

    /// 出站处理（文本参数便捷入口）：见 [`process_outbound_value`]
    pub async fn process_outbound(
        &self,
        platform: &str,
        params: &mut SendTextParams,
    ) -> Result<(), GatewayError> {
        if self.is_empty() {
            return Ok(());
        }
        let mut payload = serde_json::to_value(&*params).unwrap_or(serde_json::Value::Null);
        self.process_outbound_value(platform, &mut payload).await?;
        match serde_json::from_value::<SendTextParams>(payload) {
            Ok(rewritten) => *params = rewritten,
            Err(e) => {
                self.metrics
                    .transform_failures
                    .fetch_add(1, Ordering::Relaxed);
                warn!(error = %e, "outbound transform produced invalid params; keeping original");
            }
        }
        Ok(())
    }

    /// 出站处理（泛型 JSON 入口，E10 / #278）：文本 / 媒体 / 媒体组 / 交互式消息共用。
    ///
    /// Guard 阻断 → [`GatewayError::Blocked`]；Transform 改写原地生效（反序列化校验由调用方做）。
    pub async fn process_outbound_value(
        &self,
        platform: &str,
        payload: &mut serde_json::Value,
    ) -> Result<(), GatewayError> {
        if self.is_empty() {
            return Ok(());
        }
        let mut msg = FlowMessage {
            direction: FlowDirection::Outbound,
            event_type: event_types::MESSAGE_OUTBOUND.to_string(),
            source: platform.to_string(),
            payload: payload.clone(),
        };
        let started = Instant::now();
        let guards = self.guards.read().unwrap().clone();
        let transforms = self.transforms.read().unwrap().clone();

        for hook in guards.iter() {
            if started.elapsed() >= self.total_budget {
                self.metrics
                    .budget_exhausted
                    .fetch_add(1, Ordering::Relaxed);
                if hook.effective_fail_closed() {
                    return Err(GatewayError::Blocked(format!(
                        "blocked by {}: pipeline budget exhausted",
                        hook.name()
                    )));
                }
                continue;
            }
            self.metrics.guards_run.fetch_add(1, Ordering::Relaxed);
            let deadline = hook
                .timeout()
                .min(self.total_budget.saturating_sub(started.elapsed()));
            match tokio::time::timeout(deadline, hook.guard(&mut msg)).await {
                Ok(HookDecision::Allow) => {}
                Ok(HookDecision::Block { reason }) => {
                    self.metrics.guards_blocked.fetch_add(1, Ordering::Relaxed);
                    return Err(GatewayError::Blocked(format!(
                        "blocked by {}: {reason}",
                        hook.name()
                    )));
                }
                Err(_) => {
                    self.metrics.guard_timeouts.fetch_add(1, Ordering::Relaxed);
                    warn!(hook = hook.name(), "guard timed out (outbound)");
                    if hook.effective_fail_closed() {
                        return Err(GatewayError::Blocked(format!(
                            "blocked by {}: guard timed out (fail-closed)",
                            hook.name()
                        )));
                    }
                }
            }
        }

        for hook in transforms.iter() {
            if started.elapsed() >= self.total_budget {
                self.metrics
                    .budget_exhausted
                    .fetch_add(1, Ordering::Relaxed);
                break;
            }
            let snapshot = msg.payload.clone();
            let deadline = hook
                .timeout()
                .min(self.total_budget.saturating_sub(started.elapsed()));
            match tokio::time::timeout(deadline, hook.transform(&mut msg)).await {
                Ok(TransformOutcome::Unchanged) => msg.payload = snapshot,
                Ok(TransformOutcome::Changed) => {}
                Ok(TransformOutcome::Rejected(reason)) | Ok(TransformOutcome::Failed(reason)) => {
                    self.metrics
                        .transform_failures
                        .fetch_add(1, Ordering::Relaxed);
                    warn!(hook = hook.name(), %reason, "outbound transform rejected/failed; keeping previous message");
                    msg.payload = snapshot;
                }
                Err(_) => {
                    self.metrics
                        .transform_timeouts
                        .fetch_add(1, Ordering::Relaxed);
                    warn!(
                        hook = hook.name(),
                        "outbound transform timed out; keeping previous message"
                    );
                    msg.payload = snapshot;
                }
            }
        }

        *payload = msg.payload;
        Ok(())
    }

    async fn block_inbound(
        &self,
        bus: &EventBus,
        event: &GatewayEvent,
        hook: &dyn MessageHook,
        reason: &str,
    ) -> usize {
        warn!(
            hook = hook.name(),
            event = %event.event_type,
            source = %event.source,
            %reason,
            "message blocked by guard"
        );
        let data = serde_json::json!({
            "event": event.event_type,
            "source": event.source,
            "reason": reason,
            "hook": hook.name(),
            "payload": event.data,
        });
        // 独立阻断事件（不当正常放行消息处理）
        bus.publish(GatewayEvent::new(
            event_types::MESSAGE_BLOCKED,
            event.source.clone(),
            data,
        ));
        0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::message::{OutboundMessage, ParseMode};
    use std::sync::atomic::AtomicUsize;

    struct BlockingGuard {
        name: &'static str,
        priority: i32,
        closed: bool,
        authorized: bool,
    }

    #[async_trait]
    impl MessageHook for BlockingGuard {
        fn name(&self) -> &str {
            self.name
        }
        fn priority(&self) -> i32 {
            self.priority
        }
        fn fail_closed(&self) -> bool {
            self.closed
        }
        fn fail_closed_authorized(&self) -> bool {
            self.authorized
        }
        fn timeout(&self) -> Duration {
            Duration::from_millis(50)
        }
        async fn guard(&self, msg: &mut FlowMessage) -> HookDecision {
            if msg.text().as_deref() == Some("block me") {
                HookDecision::Block {
                    reason: "sensitive".into(),
                }
            } else {
                HookDecision::Allow
            }
        }
    }

    struct SlowGuard {
        closed: bool,
        authorized: bool,
    }

    #[async_trait]
    impl MessageHook for SlowGuard {
        fn name(&self) -> &str {
            "slow"
        }
        fn fail_closed(&self) -> bool {
            self.closed
        }
        fn fail_closed_authorized(&self) -> bool {
            self.authorized
        }
        fn timeout(&self) -> Duration {
            Duration::from_millis(10)
        }
        async fn guard(&self, _msg: &mut FlowMessage) -> HookDecision {
            tokio::time::sleep(Duration::from_millis(200)).await;
            HookDecision::Allow
        }
    }

    struct UpperTransform {
        fail: bool,
        #[allow(dead_code)]
        runs: Arc<AtomicUsize>,
    }

    #[async_trait]
    impl MessageHook for UpperTransform {
        fn name(&self) -> &str {
            "upper"
        }
        async fn transform(&self, msg: &mut FlowMessage) -> TransformOutcome {
            self.runs.fetch_add(1, Ordering::Relaxed);
            if self.fail {
                return TransformOutcome::Failed("boom".into());
            }
            if let Some(t) = msg.text() {
                msg.payload["text"] = serde_json::json!(t.to_uppercase());
                TransformOutcome::Changed
            } else {
                TransformOutcome::Unchanged
            }
        }
    }

    fn inbound_event(text: &str) -> GatewayEvent {
        GatewayEvent::new(
            event_types::MESSAGE_INBOUND,
            "test",
            serde_json::json!({
                "id": "m1",
                "platform": "test",
                "msg_type": "text",
                "text": text,
                "sender": {"id": "u1"},
                "chat_id": "c1",
                "chat_type": "private",
                "timestamp": 0,
            }),
        )
    }

    #[tokio::test]
    async fn guard_blocks_before_publish_and_emits_blocked_event() {
        let bus = EventBus::new();
        let mut rx = bus.subscribe(event_types::MESSAGE_INBOUND);
        let mut blocked_rx = bus.subscribe(event_types::MESSAGE_BLOCKED);
        let pipeline = Arc::new(MessagePipeline::new());
        pipeline.set_hooks(
            vec![Arc::new(BlockingGuard {
                name: "g1",
                priority: 0,
                closed: false,
                authorized: false,
            })],
            vec![],
        );
        bus.set_pipeline(pipeline);

        let n = bus.publish_inbound(inbound_event("block me")).await;
        assert_eq!(n, 0, "blocked message must not be published");
        assert!(rx.try_recv().is_err(), "no normal inbound event");
        let ev = blocked_rx.try_recv().expect("blocked event");
        assert_eq!(ev.event_type, event_types::MESSAGE_BLOCKED);
        assert_eq!(ev.data["hook"], "g1");
    }

    #[tokio::test]
    async fn transform_rewrites_and_chains() {
        let bus = EventBus::new();
        let mut rx = bus.subscribe(event_types::MESSAGE_INBOUND);
        let pipeline = Arc::new(MessagePipeline::new());
        let runs = Arc::new(AtomicUsize::new(0));
        struct Suffix(&'static str);
        #[async_trait]
        impl MessageHook for Suffix {
            fn name(&self) -> &str {
                self.0
            }
            fn priority(&self) -> i32 {
                if self.0 == "a" { 10 } else { 20 }
            }
            async fn transform(&self, msg: &mut FlowMessage) -> TransformOutcome {
                if let Some(t) = msg.text() {
                    msg.payload["text"] = serde_json::json!(format!("{t}-{}", self.0));
                    TransformOutcome::Changed
                } else {
                    TransformOutcome::Unchanged
                }
            }
        }
        pipeline.set_hooks(vec![], vec![Arc::new(Suffix("b")), Arc::new(Suffix("a"))]);
        bus.set_pipeline(pipeline);

        bus.publish_inbound(inbound_event("hi")).await;
        let ev = rx.try_recv().expect("event");
        assert_eq!(ev.data["text"], "hi-a-b", "priority order, chained output");
        let _ = runs;
    }

    #[tokio::test]
    async fn transform_failure_keeps_previous_message() {
        let bus = EventBus::new();
        let mut rx = bus.subscribe(event_types::MESSAGE_INBOUND);
        let pipeline = Arc::new(MessagePipeline::new());
        let runs = Arc::new(AtomicUsize::new(0));
        pipeline.set_hooks(
            vec![],
            vec![Arc::new(UpperTransform {
                fail: true,
                runs: runs.clone(),
            })],
        );
        bus.set_pipeline(pipeline.clone());
        bus.publish_inbound(inbound_event("hello")).await;
        let ev = rx.try_recv().expect("event");
        assert_eq!(
            ev.data["text"], "hello",
            "failed transform must not lose message"
        );
        assert_eq!(
            pipeline.metrics.transform_failures.load(Ordering::Relaxed),
            1
        );
    }

    #[tokio::test]
    async fn guard_timeout_respects_fail_policy_authorization() {
        // 未授权 fail-closed → fail-open
        let bus = EventBus::new();
        let mut rx = bus.subscribe(event_types::MESSAGE_INBOUND);
        let pipeline = Arc::new(MessagePipeline::new());
        pipeline.set_hooks(
            vec![Arc::new(SlowGuard {
                closed: true,
                authorized: false,
            })],
            vec![],
        );
        bus.set_pipeline(pipeline.clone());
        let n = bus.publish_inbound(inbound_event("hi")).await;
        assert_eq!(n, 1, "unauthorized fail-closed degrades to fail-open");
        assert!(rx.try_recv().is_ok());
        assert_eq!(pipeline.metrics.guard_timeouts.load(Ordering::Relaxed), 1);

        // 已授权 fail-closed → 阻断
        let bus2 = EventBus::new();
        let pipeline2 = Arc::new(MessagePipeline::new());
        pipeline2.set_hooks(
            vec![Arc::new(SlowGuard {
                closed: true,
                authorized: true,
            })],
            vec![],
        );
        bus2.set_pipeline(pipeline2.clone());
        let n = bus2.publish_inbound(inbound_event("hi")).await;
        assert_eq!(n, 0, "authorized fail-closed blocks on timeout");
    }

    #[tokio::test]
    async fn outbound_guard_blocks_and_reports_error() {
        let pipeline = MessagePipeline::new();
        pipeline.set_hooks(
            vec![Arc::new(BlockingGuard {
                name: "g1",
                priority: 0,
                closed: false,
                authorized: false,
            })],
            vec![],
        );
        let mut params = SendTextParams {
            chat_id: "c1".into(),
            message: OutboundMessage {
                text: "block me".into(),
                parse_mode: ParseMode::None,
            },
            reply_to: None,
            metadata: None,
        };
        // 出站 payload 文本在 message.text 下：Guard 同样可阻断
        let err = pipeline.process_outbound("test", &mut params).await;
        assert!(
            matches!(err, Err(GatewayError::Blocked(ref m)) if m.contains("g1")),
            "outbound guard must block: {err:?}"
        );
    }

    #[tokio::test]
    async fn outbound_transform_rewrites_text() {
        struct Up;
        #[async_trait]
        impl MessageHook for Up {
            fn name(&self) -> &str {
                "up"
            }
            async fn transform(&self, msg: &mut FlowMessage) -> TransformOutcome {
                if let Some(t) = msg.text() {
                    msg.payload["message"]["text"] = serde_json::json!(t.to_uppercase());
                    TransformOutcome::Changed
                } else {
                    TransformOutcome::Unchanged
                }
            }
        }
        let pipeline = MessagePipeline::new();
        pipeline.set_hooks(vec![], vec![Arc::new(Up)]);
        let mut params = SendTextParams {
            chat_id: "c1".into(),
            message: OutboundMessage {
                text: "hi".into(),
                parse_mode: ParseMode::None,
            },
            reply_to: None,
            metadata: None,
        };
        pipeline
            .process_outbound("test", &mut params)
            .await
            .unwrap();
        assert_eq!(params.message.text, "HI");
    }

    #[tokio::test]
    async fn outbound_value_media_guard_block_and_transform_rewrite() {
        struct GuardByChat;
        #[async_trait]
        impl MessageHook for GuardByChat {
            fn name(&self) -> &str {
                "guard-chat"
            }
            async fn guard(&self, msg: &mut FlowMessage) -> HookDecision {
                if msg.chat_id().as_deref() == Some("blocked-chat") {
                    HookDecision::Block {
                        reason: "chat blocked".into(),
                    }
                } else {
                    HookDecision::Allow
                }
            }
        }
        struct UpperCaption;
        #[async_trait]
        impl MessageHook for UpperCaption {
            fn name(&self) -> &str {
                "upper-caption"
            }
            async fn transform(&self, msg: &mut FlowMessage) -> TransformOutcome {
                if let Some(t) = msg.text() {
                    // 媒体/交互式参数：文本在顶层 `text`
                    if msg.payload.get("message").is_none() {
                        msg.payload["text"] = serde_json::json!(t.to_uppercase());
                        return TransformOutcome::Changed;
                    }
                }
                TransformOutcome::Unchanged
            }
        }
        let pipeline = MessagePipeline::new();
        pipeline.set_hooks(vec![Arc::new(GuardByChat)], vec![Arc::new(UpperCaption)]);

        // 媒体参数（SendMediaParams 形状）：Guard 阻断
        let mut media = serde_json::json!({
            "chat_id": "blocked-chat",
            "media": { "media_type": "image", "mime_type": "image/png" },
            "text": "caption",
        });
        let err = pipeline.process_outbound_value("test", &mut media).await;
        assert!(matches!(err, Err(GatewayError::Blocked(_))), "{err:?}");

        // 媒体组 / 交互式：放行 + Transform 改写顶层 text
        let mut group = serde_json::json!({
            "chat_id": "c1",
            "media": [],
            "text": "hello",
        });
        pipeline
            .process_outbound_value("test", &mut group)
            .await
            .unwrap();
        assert_eq!(group["text"], "HELLO");

        let mut inter = serde_json::json!({
            "chat_id": "c1",
            "text": "ping",
            "keyboard": { "rows": [] },
        });
        pipeline
            .process_outbound_value("test", &mut inter)
            .await
            .unwrap();
        assert_eq!(inter["text"], "PING");
    }

    #[test]
    fn host_max_budget_clamps_rule_pack_budget() {
        let p = MessagePipeline::new().with_total_budget(Duration::from_millis(999_999));
        assert_eq!(p.total_budget(), Duration::from_millis(HOST_MAX_BUDGET_MS));
    }
}
