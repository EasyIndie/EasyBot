# ADR-0001：消息管线（Inbound / Outbound Pipeline Hook）与方案选择

- **状态**：已采纳（Implemented，Phase 0 设计 + 原型验证；Phase 3 接入规则引擎）
- **关联**：Epic #260 / E10（#270）｜ 基线 `docs/other/plugin-ecosystem-plan-v4.2.md` §2
- **日期**：2026-12-14

## 1. 背景（已核对的代码现状）

| 事实 | 位置 |
|---|---|
| 入站 `publish(MESSAGE_INBOUND)` 共 **8+1 处**直接发布 | discord 1 / feishu 1 / telegram 1 / wechat 1 / qq 4 / `plugin/ipc.rs` 1 |
| `EventBus` 为 `broadcast`（cap 1024），消费端 `Lagged` 丢事件 | `bus/event_bus.rs`、`session/bridge.rs:34` |
| `EventBus::publish(&self, event) -> usize` 是**同步**函数，返回订阅者计数 | `bus/event_bus.rs` |
| 出站入口 `AdapterManager::send_message`（`manager.rs:641`）无 hook | `adapter/manager.rs` |
| core 无 hook / middleware / 规则引擎 | 全仓零命中 |

## 2. 方案评估（原型验证结果）

| 方案 | 结论 |
|---|---|
| **B. 包装同步 `EventBus::publish()`** | **不可行**（原型验证结论见下） |
| **A. 入站发布调用统一迁移到 `EventBus::publish_inbound`（async，经管线）** | **采纳** |
| C. 新增独立消息通道 | 拒绝（会造成两套消息路径） |

**方案 B 四问逐条作答：**

1. **`publish()` 能否同步返回「放行 / 阻断 / 改写」？** 不能。`publish()` 是同步函数，
   内部只做 `broadcast::Sender::send`；而 Guard/Transform 是 `async`（规则引擎可能需要
   超时、I/O 或 tokio 定时器）。在同步函数里 await 需要 `block_on`/`block_in_place`，
   会阻塞 adapter 消息循环线程，且在一个可能处于单线程 runtime 的上下文中不安全。
2. **现有调用方是否依赖 `publish()` 的返回语义？** 是。它是 `usize`（订阅者计数），
   被大量非入站事件（adapter.connected / metrics / 测试）使用；把签名改成 async 会波及
   这些与入站无关的路径。
3. **是否存在绕过统一入口的其他发布路径？** 有：8+1 处直接 `publish`，且 `event_bus`
   句柄可被任意持有者调用。若只包装 `publish`，仍无法区分"入站"与"其它事件"，也无法
   保证调用方都 await 结果。
4. **插件 IPC 能否在进 `EventBus` 前完成同步决策？** 能，但必须是 await 路径：
   `ipc.rs` 的 reader 任务本身就是 async，可 `await bus.publish_inbound(event)`。

**结论**：采用**方案 A** —— 新增 `EventBus::publish_inbound(GatewayEvent) -> usize`
（async），入站消息**必须**经它进入总线；`EventBus::publish` 保持同步语义不变（只用于
非入站事件）。管线通过 `EventBus::set_pipeline(Arc<MessagePipeline>)` 接线；未接线时
`publish_inbound` 退化为 `publish`（向后兼容）。

## 3. 入站接入点与调用链

```
Adapter（discord/feishu/telegram/wechat/qq ×4） / 插件 IPC（ipc.rs NOTIFY_EVENT）
      │  事件构造为 GatewayEvent(MESSAGE_INBOUND)
      ▼
EventBus::publish_inbound(event)                        ← 唯一入站入口（async）
      │  pipeline 未接线 → 直接 publish（兼容路径）
      ▼
MessagePipeline::process_inbound(bus, event)            ← `crates/easybot-core/src/pipeline/mod.rs`
      ├─ Guard 阶段：优先级升序（同级按注册序），逐个 await（有界等待）
      │     ├─ Allow  → 继续
      │     └─ Block / 超时且 fail-closed → publish(message.blocked) 并 return 0（短路）
      ├─ Transform 阶段：优先级升序串行；上一输出即下一输入
      │     └─ 失败/超时/非法输出 → 回滚到上一条消息并继续
      ▼
EventBus::publish(final event)
      ├─ session::bridge（会话）
      ├─ session::message_persister（落库）
      ├─ webhook::WebhookDispatcher
      ├─ API ws / metrics
      └─ Observe hooks（规则引擎异步订阅）
```

**8+1 个发布点的迁移方案**（已全部完成）：

| 文件 | 位置 | 迁移 |
|---|---|---|
| `crates/easybot-adapter-discord/src/lib.rs` | 1 处 | `publish_inbound(event).await` |
| `crates/easybot-adapter-feishu/src/event.rs` | 1 处 | 同上 |
| `crates/easybot-adapter-telegram/src/lib.rs` | 1 处 | 同上（`callback.received` 保持同步 `publish`，非入站） |
| `crates/easybot-adapter-wechat/src/lib.rs` | 1 处 | 同上 |
| `crates/easybot-adapter-qq/src/gateway.rs` | 4 处 | 同上 |
| `crates/easybot-core/src/plugin/ipc.rs` | 1 处 | `event_type == MESSAGE_INBOUND` → `publish_inbound`，其它事件仍 `publish` |

> 不修改 Adapter 的**业务逻辑**：只把发布调用换为统一入口（方案 A 的验收措辞）。

## 4. 出站接入点与调用链

```
API route /messages/send（或内部调用方）
      ▼
AdapterManager::send_message(platform, params)           ← manager.rs（出站唯一入口）
      │  bus.pipeline() 存在 → pipeline.process_outbound(platform, &mut params).await
      │      ├─ Guard：Block → Err(GatewayError::Blocked)（HTTP 403 / code=BLOCKED），不发往平台
      │      └─ Transform：改写 params（失败/非法 → 保留原参数）
      ▼
adapter.send(params) → Platform
```

## 5. 同步 Guard 的超时、取消与错误处理契约

- **有界等待**：`timeout = min(hook.timeout(), total_budget - elapsed)`；
- **单 hook 默认** `5ms`、**单消息总预算**默认 `20ms`、**宿主全局上限** `2000ms`
  （`HOST_MAX_BUDGET_MS`，规则包不得突破；`with_total_budget` 会夹到上限内）。
  数值为**初始目标**，待性能基准（E11）后调整，不在 schema 中固化。
- **超时**：`tokio::time::timeout` 包裹；Guard 超时 →
  生效失败策略（仅 `fail_closed() && fail_closed_authorized()` 时阻断，否则放行并记指标）；
  Transform 超时 → 回滚本次改写、继续下一环；
- **取消/隔离**：超时即 `drop` future（取消）；无法立即终止的阻塞操作必须由 hook 自身
  控制（并发上限 + 资源回收）。宿主**不承诺**不可取消任务被强制终止；规则引擎
  （E11）负责把非法/超时结果隔离，不允许其继续影响管线。
- **错误处理**：Guard 返回 `Block{reason}`、超时、总预算耗尽 → 阻断路径都发
  `message.blocked` 事件（含 `hook` / `reason` / 原事件与 payload），并计指标。
- **指标**（`PipelineMetrics`）：`guards_run` / `guards_blocked` / `guard_timeouts` /
  `guard_errors` / `transform_timeouts` / `transform_failures` / `budget_exhausted`。

## 6. 边界说明

| 场景 | 行为 |
|---|---|
| **并发** | 管线本身无可变共享状态（hook 集合使用 `RwLock<Arc<Vec<..>>>` 原子替换），每条消息独立经过；hook 实现须为 `Send + Sync` |
| **批量发送** | `send_message` 逐条处理；`send_media` / `send_media_group` / `send_interactive` 已统一经出站管线（Guard/Transform，`AdapterManager::apply_outbound_pipeline`，见 #278）；批量接口 `send_batch` 仍逐条调用单条发送 |
| **媒体消息（入站）** | 入站只处理事件载荷 JSON（媒体为元数据/路径），不内联字节 |
| **广播语义** | `publish_inbound` 最终只 `publish` 一次；`broadcast` 的 `Lagged` 丢失问题不再影响 Guard 执行（Guard 在 publish 之前完成） |
| **Observe** | 不在管线内：规则引擎订阅 EventBus，默认看到最终消息；异步、失败不影响主流程 |
| **热加载** | hook 集合可 `set_hooks` 原子替换；在途消息持有一份 `Arc<Vec<..>>` 快照，不受切换影响 |

## 7. 决策

**采用方案 A；落点为 `EventBus::publish_inbound` + `MessagePipeline`。**
Phase 3 的规则引擎在 `pipeline.set_hooks(...)` 中注册 Guard/Transform hook，
Observe 以独立订阅者任务实现。
