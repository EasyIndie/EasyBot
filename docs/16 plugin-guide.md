# EasyBot 插件开发完整指南

> 完整参考：生命周期、capability 声明、消息收发/媒体/交互/编辑、事件发布 vs 轮询、配置、错误分类、心跳、资源上限、ABI 纪律、调试。
> 快速上手（15 分钟教程）见 [`docs/15 plugin-quickstart.md`](15%20plugin-quickstart.md)；方法论见 [`docs/17 plugin-methodology.md`](17%20plugin-methodology.md)。

> **术语**：插件在代码与本文里被称为「**适配器插件**」—— 因为它在宿主里实现的是
> `PlatformAdapter` trait。对使用者而言，一个插件提供的是一个新的「**平台**」，装好后
> 就能在管理后台「Bots」页把它当成平台来创建 bot 实例。

## 架构与加载流程

插件是**独立可执行文件**（进程外），通过 stdin/stdout 逐行 JSON 协议与宿主通信
（`easybot-plugin-protocol`）。宿主 spawn 插件进程，**不做 `dlopen`**。

```
plugins/<plugin-name>/
├── plugin.yaml          # 插件清单（必需）
└── <plugin-name>        # 插件可执行文件（Windows 为 <plugin-name>.exe）
```

1. `PluginLoader` 扫描插件目录，读取 `plugin.yaml`
2. 定位入口可执行文件（`command` 字段；旧 `library` 作为别名兼容）并校验路径安全 / 可执行位
3. 有 `plugin.sig.json` 则对**入口文件字节**验签（生产模式强制；失败 → `SignatureVerificationFailed`）
4. 生成 `AdapterFactory` 并注册到 `AdapterRegistry`（此阶段**不 spawn** 进程）
5. 首次创建适配器时 spawn 插件进程：`handshake`（校验 `PROTOCOL_VERSION`）→ `init` → `connect`
6. 有 `enabled: false` 则标记 `DisabledPlugin` 不加载

> 进程外带来**崩溃隔离**（插件 panic/退出不会拖垮宿主）；但 **v1 不是安全沙箱**。
> 宿主生产模式对**未签名**插件直接拒绝（见 `docs/18 plugin-security.md`）。

---

## 项目结构（脚手架产物）

```text
Cargo.toml                  # bin（进程外插件）+ SDK git tag 依赖 + release profile
.cargo/config.toml          # 构建配置（[patch] 属 Cargo.toml，不写这里）
src/lib.rs                  # PlatformAdapter 骨架
src/main.rs                 # 进程入口：run_plugin!
plugin.yaml                 # 清单
tests/unit.rs              # 单元测试（离线）
tests/host_test.rs          # PluginTestHost 集成测试（离线）
.github/workflows/plugin-publish.yml  # 发布者 CI 模板
```

---

## plugin.yaml 清单参考

| 字段 | 类型 | 必需 | 说明 |
|------|------|------|------|
| `name` | string | ✅ | 平台唯一标识（kebab-case，须与 `platform_name()` 一致）。官方插件用 `easybot-xxx` 前缀，见[「命名规则」](#命名规则naming-convention），如 `"easybot-hello-adapter"` |
| `display_name` | string | ❌ | 人类可读名字，默认用 `display_name()` |
| `description` | string | ❌ | 功能描述 |
| `version` | string | ❌ | 插件版本号 |
| `sdk_version` | u32 | ✅ | SDK ABI 版本，必须与编译所用 SDK 的 `EASYBOT_PLUGIN_ABI_VERSION` 一致 |
| `author` | string | ❌ | 作者信息 |
| `library` | string | ❌ | **旧式**动态库文件名（仅 cdylib 时代）；进程外插件用 `command` |
| `command` | string | ❌ | 入口可执行文件名（相对插件目录）；Windows 需写 `.exe`。与 `library` 二选一 |
| `runtime` | string | ❌ | 运行时类型；进程外插件为 `process` |
| `protocol` | u32 | ❌ | 协议版本（进程外插件；当前为 `1`） |
| `enabled` | bool | ❌ | 缺省启用；`false` 时不加载（卸载/禁用语义见方法论「启停语义」） |

> 市场安装时由宿主根据 `easybot-plugin.json` 元数据合成 `plugin.yaml`；手动安装则自己写。

---

## 命名规则（Naming Convention）

**官方插件统一使用 `easybot-xxx` 前缀**（`xxx` 为平台/功能名，kebab-case）。同一名字贯穿下列所有层面，避免心智负担：

| 层面 | 约定 | 示例 |
|------|------|------|
| 仓库名 | `easybot-xxx` | `EasyIndie/easybot-hello-adapter` |
| `Cargo.toml [package].name` | `easybot-xxx` | `easybot-hello-adapter` |
| 可执行产物名 | 与包名一致（连字符保留） | `easybot-hello-adapter`（Windows：`.exe`） |
| `plugin.yaml` `name` | `easybot-xxx`（须与 `platform_name()` 一致） | `"easybot-hello-adapter"` |
| `platform_name()` | `easybot-xxx`（宿主据此做会话 key、路由与展示） | `"easybot-hello-adapter"` |
| 市场中的 name | `easybot-xxx`（安装/卸载/启用命令用此名，发布者为 GitHub 组织/用户） | `easybot plugin install EasyIndie/easybot-hello-adapter` |

**社区/第三方插件**不强制该前缀，但建议遵循同一 kebab-case 规范，并通过 `publisher/name` 限定区分来源（如 `acme/weather-bot`）。

> ⚠ **命名一经发布即对外稳定**：`platform_name()` 参与会话 key（`{platform}:{chatId}`）与路由；改名会导致旧会话无法归并、市场安装路径变化。官方插件在创建仓库/生成工程时就应确定名字，发布后不轻易变更。

---

## 协议版本管理与 `run_plugin!`

进程外插件只有一个入口宏——`run_plugin!`，放在 `src/main.rs`：

```rust
use easybot_plugin_sdk::prelude::*;

#[derive(Default)]
struct MyAdapter;
impl PlatformAdapter for MyAdapter { /* ... */ }

easybot_plugin_sdk::run_plugin!(MyAdapter, MyAdapter::default);
```

`run_plugin!` 展开为一个 `main()`：建 tokio 运行时、读协议请求、驱动
`init/connect/send/...`、把适配器发布到事件总线的事件回传给宿主，
收到 `shutdown` 时退出。

宿主在握手阶段校验协议版本：`PROTOCOL_VERSION` 不匹配即拒绝加载。

当前协议版本：**1**（`protocol: 1`）

| 版本 | 变更说明 |
|------|---------|
| 1 | 初始版本，覆盖 `PlatformAdapter` 核心接口 + 事件回传 |

**兼容性纪律**：`sdk_version` 必须等于编译所用 SDK 的常量；升级 SDK 大版本 = 重新发布插件。
宿主更新主程序时 `check_plugin_compatibility` 会阻止不兼容插件（`updater/precheck.rs`）。

---

## PlatformAdapter 方法参考

### 必需实现

| 方法 | 签名 | 说明 |
|------|------|------|
| `platform_name()` | `fn platform_name(&self) -> &str` | 唯一平台标识（kebab-case），官方插件用 `easybot-xxx`（见「命名规则」） |
| `display_name()` | `fn display_name(&self) -> &str` | 人类可读名称 |
| `capabilities()` | `fn capabilities(&self) -> &[Capability]` | 能力列表 |
| `init()` | `async fn init(&mut self, config: AdapterConfig) -> Result<InitResult, GatewayError>` | 校验配置、存凭据，**不建网络连接** |
| `connect()` | `async fn connect(&mut self) -> Result<ConnectResult, GatewayError>` | 建立连接、启动后台任务 |
| `disconnect()` | `async fn disconnect(&mut self) -> Result<(), GatewayError>` | 停止后台任务、释放连接 |
| `state()` | `fn state(&self) -> AdapterState` | 当前状态 |
| `health()` | `async fn health(&self) -> HealthReport` | 健康检查 |
| `send()` | `async fn send(&self, params: SendTextParams) -> Result<SendResult, GatewayError>` | 发送文本消息 |
| `get_chat_info()` | `async fn get_chat_info(&self, chat_id: &str) -> Result<ChatInfo, GatewayError>` | 获取聊天信息 |
| `runtime_config()` | `fn runtime_config(&self) -> AdapterRuntimeConfig` | 运行时配置状态 |
| `status_summary()` | `fn status_summary(&self) -> AdapterStatusSummary` | 状态摘要 |

### 辅助方法（有默认实现，通常无需覆盖）

| 方法 | 说明 |
|------|------|
| `is_connected()` | 是否处于 `Connected` |
| `heartbeat_age_ms()` | 上次存活心跳距今毫秒数（默认 `None`=不跟踪）；覆盖后应转调存储的 `Heartbeat::age_ms()` |
| `heartbeat_success_age_ms()` | 上次**成功收到消息**距今毫秒数（诊断展示用；空闲不再导致 `Degraded`） |
| `heartbeat_failure_count()` | 连续失败次数（`Heartbeat::record_failure` 累计，`beat_success` 清零）；覆盖后可检测「卡死的重试循环」→ `Down` |
| `health_status()` | 综合连接状态 + 心跳算健康等级（`Healthy` / `Degraded` / `Down`） |

### 可选覆盖（有默认实现）

| 方法 | 说明 |
|------|------|
| `retry_transport()` | **纯传输重启**（不重新鉴权）。取消旧后台任务后直接重启。默认 `Ok(false)` 回退完整 stop+start。`connect()` 含网络鉴权调用的适配器（Telegram/Discord/飞书）应覆盖为 `Ok(true)` |
| `set_event_bus()` | 注入事件总线（收到平台消息时 publish 用） |
| `send_media()` | 发送媒体消息（图片/音频/视频/文件） |
| `send_interactive()` | 发送交互消息（含 `InlineKeyboard`） |
| `send_typing()` | 输入指示器 |
| `edit_message()` | 编辑消息 |
| `delete_message()` | 删除消息 |
| `send_draft()` | 流式草稿 |
| `list_chats()` | 列出聊天 |
| `enrich_source()` | 富化会话来源信息 |
| `answer_callback_query()` | 应答内联键盘回调（`AnswerCallbackParams`） |
| `cursor_state()` / `restore_cursor_state()` | 滚动游标（如 Telegram `last_offset`）——重启后交还，由 `AdapterManager` 保存/恢复 |

---

## 生命周期与状态机

```
     ┌──────────────┐
     │   Created    │  initial state
     └──────┬───────┘
            │ init(config)
            v
     ┌──────────────┐
     │   Starting   │  config validated（无阻塞：只校验、存配置）
     └──────┬───────┘
            │ connect()
            v
     ┌──────────────┐
     │  Connecting  │  正在连平台
     └──────┬───────┘
            │ connected
            v
     ┌──────────────┐
     │  Connected   │  运行中，可收发
     └──────┬───────┘
            │ disconnect()
            v
     ┌──────────────┐
     │   Stopped    │  已清理
     └──────────────┘

Recovery flows（AdapterManager 健康监测自动管理）:
  Connected --(心跳过期 > 120s)--> [Tier 1: retry_transport()] --Ok(true)--> Connected
  Connected --(Tier 1 耗尽 / 适配器被移除)--> [Tier 2: reconnect_adapter()] --> Connecting --> Connected
  Connected --(永久鉴权错误)--> Failed
  Failed --(退避重试：完整 stop+start)--> Connecting --> Connected
  any --stop()--> Stopped
```

- **无阻塞初始化**：`init()` 只做校验和配置存储，网络连接在 `connect()` 中建立。
- **游标持久化**：用 `cursor_state()` / `restore_cursor_state()` 提供滚动游标，`AdapterManager` 在 stop/restart 时保存并恢复，重启不丢消息、不重复消费。
- **心跳语义**：`Heartbeat::beat()` 表示「后台任务存活且正在重试」，不要求消息成功。见 methodology「心跳」。

---

## Capability 声明

`capabilities()` 返回 `&[Capability]`：

```rust
fn capabilities(&self) -> &[Capability] {
    &[
        Capability { name: CapabilityName::Text, supported: true, limits: None },
        Capability { name: CapabilityName::Interactive, supported: false, limits: None },
    ]
}
```

`CapabilityName` 枚举：`Text / Image / Audio / Video / Document / Interactive / Streaming / Voice / Markdown / Html / CodeBlock / Thread / Topic / Group / ChatList / MessageEdit / MessageDelete / TypingIndicator`。

宿主据此路由消息与展示。**如实声明**——声明了 `MessageEdit` 却在 `edit_message()` 报能力不支持，会导致上游调用失败。

---

## 事件发布 vs 轮询

插件通过 `set_event_bus` 保存的 `Arc<EventBus>` 把平台入站事件发布给宿主。**发布的对象是 `GatewayEvent`**（事件类型常量见 SDK prelude 的 `event_types`）：

| 常量 | 值 |
|---|---|
| `event_types::MESSAGE_INBOUND` | `"message.inbound"` |
| `event_types::MESSAGE_SENT` | `"message.sent"` |
| `event_types::MESSAGE_FAILED` | `"message.failed"` |
| `event_types::ADAPTER_CONNECTED` | `"adapter.connected"` |
| `event_types::ADAPTER_DISCONNECTED` | `"adapter.disconnected"` |
| `event_types::ADAPTER_ERROR` | `"adapter.error"` |
| `event_types::ADAPTER_RECONNECTING` | `"adapter.reconnecting"` |
| `event_types::ADAPTER_RECONNECTED` | `"adapter.reconnected"` |
| `event_types::CALLBACK_RECEIVED` | `"callback.received"` |

```rust
fn set_event_bus(&mut self, bus: Arc<EventBus>) {
    self.event_bus = Some(bus);
}

// 收到平台消息时：**payload 必须是完整的 InboundMessage**
if let Some(bus) = &self.event_bus {
    let inbound = InboundMessage {
        id: platform_msg.id,
        platform: self.platform_name().into(),
        bot_id: Some(self.bot_id.clone()),   // 多实例时必填，见下节「事件契约」
        msg_type: MessageType::Text,
        text: Some(platform_msg.text),
        media: None,
        sender: MessageSender { id: user.id, name: Some(user.name), ..Default::default() },
        recipient: None,
        chat_id: platform_msg.chat_id,
        chat_name: None,
        chat_type: ChatType::Private,
        guild_id: None,
        thread_id: None,
        root_id: None,
        timestamp: chrono::Utc::now().timestamp_millis(),
        command: None,
        callback: None,
        reply_to: None,
        mentions: None,
        mentioned: None,
        metadata: None,
    };
    bus.publish(GatewayEvent::new(
        event_types::MESSAGE_INBOUND,
        self.platform_name(),
        serde_json::to_value(&inbound).expect("InboundMessage is serializable"),
    ));
}
```

### 事件契约（`message.inbound` 的 payload）

宿主有两个订阅方（会话桥 + 消息落库）都按 **`InboundMessage` 结构**反序列化；
payload **少了任何必填字段，事件会被静默忽略**（会话与消息历史都不会出现），
宿主只在**首次**发现时打一条 WARN：

```text
WARN easybot_core::plugin::ipc: plugin published `message.inbound` with a payload
that is not a valid InboundMessage; the host will ignore it ... error=missing field `id`
```

必填字段：`id`、`platform`、`msg_type`、`sender`（至少 `id`）、`chat_id`、`chat_type`、`timestamp`。
可选但**多实例务必填** `bot_id`（路由身份，缺省回退 `platform`）。

最小可用 payload：

```json
{
  "id": "msg-1",
  "platform": "easybot-hello-adapter",
  "bot_id": "hello",
  "msg_type": "Text",
  "text": "ping",
  "media": null,
  "sender": { "id": "u-1", "name": "tester", "is_bot": false },
  "recipient": null,
  "chat_id": "chat-1",
  "chat_name": null,
  "chat_type": "Private",
  "guild_id": null,
  "thread_id": null,
  "root_id": null,
  "timestamp": 1730000000000,
  "command": null,
  "callback": null,
  "reply_to": null,
  "mentions": null,
  "mentioned": null,
  "metadata": null
}
```

> 教程样例 `easybot-hello-adapter` v0.2.0 只发 `{chat_id, text}`（为了让 `cargo test`
> 断言简短），因此它的回显**不会**出现在会话/消息历史里 —— 本机验证时看到上面那条
> WARN 属预期；按上面结构发就能落库。

**两种收消息模式**：

1. **事件推送**（平台主动推 WebSocket / webhook）→ 在回调里 `publish`。适合 Telegram、飞书、Discord。
2. **长轮询**（平台无推送）→ `connect()` 里 `tokio::spawn` 一个轮询任务，每轮把新消息 `publish`。适合 QQ、微信。轮询任务必须有并发上限（见 methodology）。

> 事件总线是 tokio `broadcast` **有界通道（cap 256）**：慢消费者 `Lagged` 丢事件是预期行为，插件发布方无需处理。

---

## 配置

### 插件侧（plugin.yaml）

`name` / `sdk_version` 必须正确（见上文清单表）。

### 宿主侧（bots.yaml）

插件注册后就是一个普通 transport 类型，bot 实例在 **`bots.yaml`** 里声明
（自 v0.0.48 起 `gateway.yaml` 的 `adapters:` 段已取消，出现即拒绝启动）：

```yaml
# bots.yaml
bots:
  - id: my-adapter                 # 路由身份（会话 key / target 前缀）
    platform: my-adapter           # transport 类型（= 插件 platform_name）
    enabled: true
    token: "${MY_PLATFORM_TOKEN}"  # 从 .env 或环境变量读取
    base_url: "https://api.example.com"
    dataDir: bots/my-adapter       # 可省略，缺省 bots/<id>
    extra: {}
```

也可以完全通过管理后台「Bots」页 / `POST /api/v1/bots` 创建，**立即生效**。

`AdapterConfig` 字段：`enabled: Option<bool>`、`token`、`api_key`、`base_url`、`extra: serde_json::Value`（`dataDir` / 实例身份不进 `AdapterConfig`，见下节）。**凭据字段 Debug 已脱敏**。

凭据优先级：`export` / Docker `environment:` > `.env` 文件（`~/.easybot/.env`，chmod 600）。

### 多实例（同一个插件跑多个 bot）

同一个平台类型可以声明**多个 bot 实例**（例如两个不同租户的 token）。
宿主的行为：

- 每个实例 **spawn 一个独立插件进程**（崩溃隔离、独立资源上限）；
- `AdapterManager` 在 `init` 前调用 `set_instance()`，把实例身份注入子进程：
  环境变量 `EASYBOT_PLUGIN_INSTANCE_ID` / `EASYBOT_PLUGIN_DATA_DIR`，
  并通过 `init` 参数的 `instance: { id, platform, data_dir }` 一并下发；
- `data_dir` 缺省为 `{配置目录}/bots/{id}`，由宿主创建。

**插件作者必须做的事**：把**任何自有持久化状态**（凭据、游标、缓存文件）放到
`data_dir`（或至少用 `instance_id` 作为命名空间前缀），否则同一插件类型的两个
实例会互相覆盖。SDK 提供两个便捷函数：

```rust
// 本进程所属 bot 实例的 id（单实例部署下等于平台名）
let id = easybot_plugin_sdk::instance_id().unwrap_or_else(|| "default".into());
// 实例专属可写目录（宿主已解析为绝对路径）
let dir = easybot_plugin_sdk::data_dir().unwrap_or_else(std::env::temp_dir);

let state_file = dir.join("cursor.txt");
```

**向后兼容**：`instance` 是协议 v1 的**可选新增字段**，旧插件会忽略它（退化为
单实例行为），因此 `PROTOCOL_VERSION` 不变。

> 内置适配器同样遵循该约定（例如微信把凭据/游标写在实例目录下），
> 这是"同平台多机器人不串扰"的基础。

### 插件市场段（gateway.yaml `plugins:`）

安装/信任/注册源相关配置（安装市场插件后由 `easybot plugin install` 管理；改动需重启生效，见 methodology「热重载语义」）：

```yaml
plugins:
  directory: ~/.easybot/plugins
  autoLoad: true
  verifySignatures: true
  allowUntrusted: false
  trustedPublishers: []
  registries:
    - kind: github
      owner: EasyIndie
      repo: EasyBot-Registry
```

---

## 错误分类

`GatewayError` 是唯一的错误类型，**分类影响健康监测的重试/停用决策**（详见 methodology）：

| 场景 | 用哪个变体 |
|------|-----------|
| reqwest `send()` 网络层失败 | `GatewayError::Transient(...)` —— **必须**，否则可能被误判为永久停用 |
| 业务失败（平台返回错误、消息被拒） | `GatewayError::SendError(...)` |
| 鉴权/凭据被拒 | `GatewayError::AuthFailed / Unauthorized / Forbidden`（→ 永久，立即 Failed） |
| 暂未支持的能力 | `GatewayError::capability_not_supported("method")` |
| 请求超时 | `GatewayError::RequestTimeout(...)`（→ 瞬态） |
| 被限流 | `GatewayError::RateLimited(...)`（→ 瞬态） |

`connect()` 失败用 `ConnectResult::failed(msg, kind)` 标记：网络 → `ConnectErrorKind::Transient`，凭据被拒 → `Permanent`，未知 → `None` 回退启发式。

---

## 心跳

```rust
struct MyAdapter {
    heartbeat: Heartbeat,   // 需要返回 heartbeat_age_ms 时持有
    // ...
}
```

- 后台轮询/重连任务的**每一轮**（包括错误路径）调用 `heartbeat.beat()`——表示「任务还活着，在重试」。
- 真正收到消息/一轮成功时调用 `heartbeat.beat_success()`；错误路径调用 `heartbeat.record_failure()`。
- `heartbeat_age_ms()` 过期（> 120s）→ `Down`，健康监测器介入重连；`heartbeat.record_failure()` 计数 > 0 → `Degraded`（连接在、但在重试）。空闲（无消息）保持 `Healthy`。
- **禁止**用独立定时器无条件 beat——那会让「任务已死」也显得活着，健康监测失效。

### 心跳如何传给宿主（进程外）

插件实现 `HealthReport` 后，SDK 运行时（`run_plugin!`）会**每 20s 自动**向宿主发一条
`heartbeat` 通知，内容是 `adapter.health()` 的判定 + `heartbeat_failure_count()`：

```text
插件 → 宿主: {"method":"heartbeat","params":{"status":"degraded","consecutive_failures":3,"uptime_secs":120}}
```

宿主侧（`core/src/plugin/ipc.rs`）据此计算健康状态：

| 情况 | 宿主报告 |
|---|---|
| 子进程退出 | `Down` |
| 插件自述 `down` | `Down` |
| 插件自述 `degraded` | `Degraded` |
| 从未上报心跳（旧插件） | `Healthy`（宽容，升级宿主不会误伤存量插件） |
| 曾上报但 > 120s 未更新 | `Degraded` |
| 其它 | `Healthy` |

因此**插件作者无需手写协议通知**：只要 `health()` / `heartbeat_failure_count()` 如实反映
内部状态，心跳语义就与内置适配器一致。

---

## 资源上限（与内置适配器同标准）

| 资源 | 约束 |
|------|------|
| 缓存 | 必须带大小上限或 TTL 淘汰（参考内置 `CHAT_TYPE_CACHE_LIMIT` / `ADMIN_CACHE_LIMIT` 模式） |
| 后台任务 | 所有 `tokio::spawn` 循环须有 `Semaphore` 或 `JoinSet` 并发上限 |
| 网络 | 发送带超时，避免悬挂 |
| 日志 | 用 `tracing`（进宿主 `/logs` 环形缓冲），不要 print |
| 内存（Unix） | 宿主给子进程设 `RLIMIT_AS = 512 MB`（`EASYBOT_PLUGIN_MEMORY_LIMIT_MB` 可调，`0` = 不限）；超限即进程退出并被判 `Down` |
| stdout | **单行 ≤ 8 MB**；超限宿主断开读取并判故障，事件回传限 6000 条/分钟 |

---

## 调试技巧

### 日志

```bash
easybot --debug                          # 宿主 debug 日志
RUST_LOG=my_adapter=debug easybot        # 只开插件 crate 的日志（覆盖 logging.level）
```

`RUST_LOG` 存在时会**完全接管**过滤规则（控制台与管理后台 `/logs` 环形缓冲共用同一条规则）；未设置时按配置的 `logging.level` / `--debug`，仅采集 `easybot*` target。

插件加载日志示例：

```
INFO PluginLoader: Loaded plugin 'my-adapter' (My Adapter) from /Users/alice/.easybot/plugins/my-adapter
INFO AdapterManager: Registered plugin adapter: my-adapter (My Adapter)
```

### 常见错误

| 错误 | 原因 | 解决 |
|------|------|------|
| `Library not found` | `plugin.yaml` 的 `command` 路径不对 | 检查文件存在、文件名匹配（含 Windows 的 `.exe`） |
| 入口不可执行 | 入口文件缺可执行位 | `chmod +x <entry>`，或重新安装（市场安装会自动补） |
| 握手超时 / 进程立即退出 |插件 `main` 未调用 `run_plugin!`，或启动即 panic | 检查 `src/main.rs` 与插件自身日志 |
| `Platform conflict` | 平台名已被占用 | 改 `platform_name()` |
| `Manifest not found` | 插件目录缺 `plugin.yaml` | 创建清单 |
| `Signature verification failed` | 生产模式签名不匹配 | 用 `plugin install` 重装（带签名）或 `allowUntrusted` |
| 装不上/dll 加载失败（Windows） | 缺 `vcruntime140.dll` | 发布时用 `crt-static`；宿主补装 VC runtime |

### LLDB/gdb

```bash
lldb target/debug/easybot
breakpoint set --name easybot_plugin_create
run --dir ~/.easybot
```

### 平台 API 排错三步法

1. 看错误分类：`Transient`（网络，会重试）/ `AuthFailed`（凭据）/ `SendError`（业务）
2. 看健康状态：`easybot plugin inspect <name>` / `/api/v1/plugins`
3. 看日志流：`easybot --debug` / `/api/v1/logs`

---

## 完整示例

- 入门（教程对照）：独立样例仓库 [`EasyIndie/easybot-hello-adapter`](https://github.com/EasyIndie/easybot-hello-adapter) —— echo 适配器 + PluginTestHost 测试 + 插件开发指南
- 高级参考（真实 HTTP + 鉴权 + 媒体/交互 + wiremock）：`examples/adapters/example-slack-plugin/`
- 内置适配器：`crates/easybot-adapter-{telegram,discord,feishu,qq,wechat}/` 是最好的一手参考
- 进程外测试插件源码：`tests/plugins/ipc-mock-plugin/src/main.rs`

---

## 协议 v2：区间协商与能力协商（Epic #260 / E2）

- `PROTOCOL_VERSION = 2`，宿主支持区间 `[PROTOCOL_MIN, PROTOCOL_MAX] = [1, 2]`；
- 插件在 `handshake` 中返回 `protocol`（单值，v1 风格）或 `protocolMin`/`protocolMax`（区间）；
  宿主取**共同最高版本**（无交集 → 拒绝加载）；
- `capabilities`（字符串）→ `CapabilityName` 映射（支持 `message_edit` / `MessageEdit` /
  `messages.send`→`Text` 等写法，未知名称告警忽略）；**必需能力**（宿主默认 `messages.send`，
  或插件显式 `requiredCapabilities`）缺失 → 拒绝加载；`optionalCapabilities` 缺失 → 降级运行；
- 协商结果写入插件目录 `.handshake.json`（`GET /api/v1/plugins` 的 `negotiation` 字段可查）；
- `sdkVersion` 是 **SDK Compatibility Version**（安装期校验 + 定位），**不参与运行时协商**。

## 能力证据：Declared / Conformance / Runtime 三轴（E1）

| 轴 | 归属 | 位置 |
|---|---|---|
| Declared | 插件发布元数据 | `handshake.capabilities`（缓存 `.handshake.json`） |
| Conformance Evidence | **独立产物** | 插件目录 `conformance.json`（`source: official \| author`） |
| Runtime Verification | 宿主本地记录 | `{plugins_dir}/.evidence.json`（绑定插件版本+文件摘要、宿主版本兼容范围、OS/架构、权限、探测器版本） |

`easybot plugin conformance <name> [--write]` 运行共享契约测试并写 `conformance.json`（默认 `author`）。

## 离线 Bundle 与打包（E4）

```bash
# 打当前平台（可用 --artifact <triple>=<path> 追加其它平台）
EASYBOT_BUNDLE_SIGNING_KEY=<base64私钥> easybot plugin pack <name> --out plugin.zip
# 离线安装（只解当前平台产物；校验清单签名 + 发布者信任 + 产物 1:1 摘要/签名）
easybot plugin install <name> --file plugin.zip
```

Bundle = store-only ZIP：`bundle.json`（版本化清单）+ `plugin.yaml` + `artifacts/<triple>/<entry>`
+ 可选 `conformance.json` / `docs/`。**离线安装不绕过发布者信任**；zip-slip 路径被拒绝。

## 规则包（Rules，声明式 DSL）

规则包布局：通过插件管理安装的规则包为 `{plugins_dir}/<pack>/{plugin.yaml, rules/*.yaml}`（`plugin.yaml` 声明 `kind: rules`）；
也兼容裸布局 `{plugins_dir}/rules/<pack>/rules/*.yaml`。示例：

- 独立示例仓库 [`EasyIndie/easybot-hello-rules`](https://github.com/EasyIndie/easybot-hello-rules)（`easybot-hello-rules`：7 个规则文件覆盖 Guard/Transform/Observe + 六类场景，已签名，可市场安装/离线 ZIP）；
- `examples/rules/rule-pack/` — 最小单规则样例（敏感词 Guard）；
- `examples/rules/scenarios/` — 六个独立的单场景 YAML 示例；
- 签名回归 fixture：`tests/fixtures/rule-plugin/`；总览：`examples/README.md`。

**规则包市场分发**：`easybot-plugin.json` 写 `"kind": "rules"`，`artifacts` 用保留键 `"rules"`
指向 store-only ZIP（`plugin.yaml` + `rules/**/*.yaml` + `plugin.sig.json`，可用
`easybot-plugin-sign rules-pack --zip <out.zip>` 生成），`requires.easybot` 需 `>=0.0.57`；
安装时下载校验 sha256、解包并走离线规则包流水线（DSL 校验 + RulePackSignature + 信任），
`easybot plugin install --file <rules.zip>` 离线 ZIP 同样支持。
六类场景：自动回复、敏感词拦截、关键词路由、群欢迎语、命令别名、消息过滤。

- `mode`：`guard`（可 `block`，可声明 `failPolicy: closed`，需官方/受信发布者授权）/
  `transform`（`rewrite` / `set_metadata` / `tag` / `reply`）/ `observe`（`log`，异步不影响主流程）；
- 校验：`easybot-core` 的 `rules::validate`（未知字段拒绝 + 语义白名单 + 范围）；
- 热加载：文件系统事件（`notify`）~150ms 去抖自动重载；watcher 不可用时回退 2s 轮询（两者都带 10min 兜底对账）；**坏配置保留上一成功版本**；
- 启停：`plugin.yaml` 的 `enabled: false` 的规则包不加载（`easybot plugin disable <pack>` 或管理后台「规则」页即时生效）；
- 管理 API：`GET /api/v1/rules`、`GET /api/v1/rules/hits?pack=&limit=`、`POST /api/v1/rules/reload`；
  管理后台「规则」页支持规则包列表/启停/解析错误/命中日志筛选与重新加载。

### 规则包签名

规则包是声明式数据（无可执行代码），安装时仍必过 DSL 校验器；在此基础上支持**内容签名**：

```bash
# 用发布者私钥签名规则包目录（写 plugin.sig.json；覆盖 plugin.yaml + rules/**/*.yaml 的规范化摘要）
easybot-plugin-sign rules-pack --key "$PRIVATE_KEY" --publisher my-org --dir ./my-rule-pack
```

- 签名对象是**规范化内容摘要**（按相对路径字典序哈希 `plugin.yaml` 与 `rules/**/*.yaml`），
  签名 = ed25519(摘要 ASCII 字节)；签名文件与适配器插件同放 `plugin.sig.json`（`RulePackSignature`）。
- 安装校验语义与适配器插件一致：摘要 + 验签 → 撤销列表 → 发布者信任确认（`--yes` 仅本次生效）。
- **生产模式**（`--production` / `EASYBOT_ENV=production`）要求规则包已签名（除非 `plugins.allowUntrusted=true`）；
  非生产模式允许未签名规则包（开发/作者自测）。

## 平台矩阵与发布门禁（E5 / E7）

- **`targets.json` 单一真值**：官方插件模板默认 6 个 target（linux musl x64/arm64、macOS x64/arm64、
  Windows msvc x64/arm64）；作者想裁剪平台——删 `.github/workflows/plugin-publish.yml` 里
  `matrix.include` 的对应条目即可（市场只展示实际发布的 target，宿主安装前检查 triple 兼容）。
- **发布门禁**：CI `conformance` job 跑 `cargo test --test conformance`（不通过不得发布）；
  `native smoke` 在 4 个有原生 runner 的目标上真实启动一次（无原生 runner 的目标仅交叉构建，
  视为「未完成原生验证」）。
- **离线 Bundle**：发布产出 `{name}-{version}-bundle.zip`（清单签名 + 逐平台产物）；
  本地可用 `easybot plugin pack <name> --out <zip>` 打当前平台（`--artifact <triple>=<path>` 追加平台）。
- **已装插件复跑契约**：`easybot plugin conformance <name> [--write]`（`--write` 写 `conformance.json` 证据，
  默认 `source: author`；`official` 仅官方 CI 用）。
- **终端用户语言（locale）**：`bots.yaml` 每个 bot 可配 `locale: zh-CN | en-US`（缺省 zh-CN），
  宿主经 `AdapterConfig.extra.locale` 传入（插件适配器在 `InitParams.config.extra.locale` 收到）。
  用于**发给终端用户的消息**，与管理界面语言独立；缺译回退中文（见 `docs/21 i18n.md`）。
