# EasyBot 适配器插件方法论（编码规范）

> 插件作者必须遵守的标准，与内置适配器同一水平。这些约束不是「建议」——宿主长期运行的稳定性依赖它们（对齐 CLAUDE.md「资源管理指南」与「Key Patterns」）。快速上手见 [`plugin-quickstart.md`](15%20plugin-quickstart.md)，API 参考见 [`plugin-guide.md`](16%20plugin-guide.md)，安全边界见 [`docs/18 plugin-security.md`](18%20plugin-security.md)。

---

## 1. 适配器设计原则

1. **平台名唯一** — `platform_name()` 用 kebab-case 小写（`"my-adapter"`），不得占用内置平台名（`telegram`/`discord`/`feishu`/`qq`/`wechat` 等）——`PluginLoader` 会拒绝平台冲突。
2. **能力声明准确** — `capabilities()` 如实声明；未实现的能力 `supported: false` 或 `capability_not_supported`。
3. **无阻塞初始化** — `init()` 只做校验和配置存储，**网络连接在 `connect()` 中建立**。`init()` 里做网络请求会拖慢启动。
4. **状态更新及时** — `init()` / `connect()` / `disconnect()` 必须正确推进 `AdapterState`，宿主健康监测依赖它。
5. **Send + Sync** — `PlatformAdapter` 要求 `Send + Sync`；内部可变状态用线程安全容器（`Mutex`/`RwLock`/`dashmap`）。
6. **日志用 tracing** — 插件日志自动进宿主 `/logs` 环形缓冲（官方插件 target 为 `easybot_*`，跟随 `logging.level` / `--debug`；其他自定义 target 用 `RUST_LOG=my_adapter=trace` 开启，`RUST_LOG` 存在时完全接管过滤规则）。不要 `println!`。
7. **凭据永不明文** — 不硬编码 token；日志/错误消息里输出密钥必须掩码。`AdapterConfig` 的 `Debug` 已对 `token`/`api_key` 脱敏，但你自己打印 `token` 字段时要同样处理。

---

## 2. 错误分类（结构化优先，影响健康监测）

宿主健康监测器按 `GatewayError` 变体**结构化分类**决定重试还是永久停用：

- **永久（立即 Failed）**：`AuthFailed` / `Unauthorized` / `Forbidden`（凭据被拒）
- **瞬态（退避重试）**：`Transient` / `RequestTimeout` / `RateLimited`

启发式只兜底，且**网络信号优先于永久关键词**——不要把 `"X auth failed: <网络错误>"` 误判成永久。

**规则**：

| 场景 | 必须 |
|------|------|
| reqwest `send()` 网络层失败 | 用 `GatewayError::Transient(...)` 包裹，**不要**压成 `Internal(String)` |
| `connect()` 失败 | `ConnectResult::failed(msg, kind)`：网络 → `ConnectErrorKind::Transient`，凭据被拒 → `Permanent`，未知 → `None` |
| 业务失败 | `GatewayError::SendError(...)`（不触发重连） |
| 超时/限流 | `RequestTimeout` / `RateLimited`（瞬态） |

> 新适配器约定：`send()` 网络层失败必须 `Transient`；`connect()` 失败用 `ConnectResult::failed(error, kind)` 透传分类——它穿透 `retry_transport()` / `reconnect_adapter()` 的决策。

### 传输可注入

真实平台的 HTTP client 通过**构造器或 `init(config)` 注入**（`base_url` 指向平台 API，测试时指向 wiremock）。这让你能离线测协议交互，不依赖网络。

---

## 3. 心跳语义

心跳表示「**后台任务存活且正在重试**」，不要求消息一定成功。

| 方法 | 含义 |
|------|------|
| `Heartbeat::beat()` | 每轮后台循环（**含错误/重试路径**）都调，表示任务还活着 |
| `Heartbeat::beat_success()` | 真正收到消息 / 一轮轮询成功时调 |
| `Heartbeat::record_failure()` | 错误路径调（累计连续失败数） |

- `heartbeat_age_ms()` 过期（> 120s）→ `HealthStatus::Degraded` → 健康监测器介入。
- `heartbeat_success_age_ms()` 过期但 `beat()` 新鲜 → `Degraded`（任务活着但消息流被阻塞）。
- 连续失败过多（`heartbeat_failure_count()` 超阈值）但一直 `beat()` → 检测为「卡死重试循环」→ `Down`。

**禁止**使用独立定时器无条件 `beat()`——那会让「后台任务已死」也显得活着，健康监测完全失效（内置飞书适配器曾有此 bug，已修复）。

---

## 4. 缓存：必须带上限或 TTL（用 `BoundedCache`）

**所有适配器缓存必须有大小上限或 TTL 淘汰**，否则长期运行内存无界增长。

新代码不要手写 `if cache.len() > LIMIT { cache.clear() }`（内置适配器曾这么做：超限即整体清空，
命中率周期性归零后又要全量回填）——直接用共享骨架：

```rust
use easybot_adapter_kit::cache::BoundedCache;

// 容量上限（按插入顺序淘汰最旧项）
let mut admins: BoundedCache<i64, Vec<(i64, SenderRole)>> = BoundedCache::new(5_000);

// 容量 + TTL
let mut names: BoundedCache<String, Option<String>> =
    BoundedCache::with_ttl(10_000, std::time::Duration::from_secs(30));
```

需要的接口：`get` / `get_mut`（命中后原地更新）/ `insert` / `remove` / `retain`（按前缀批量失效）/ `sweep`。

```rust
const CHAT_TYPE_CACHE_LIMIT: usize = 10_000;
```

选择：`dashmap` + 上限 + 淘汰；或 TTL 过期清理；或 LRU。**三者至少满足其一。**

---

## 5. 并发上限

**所有 `tokio::spawn` 循环必须考虑并发上限**，用 `Semaphore` 或 `JoinSet`。

```rust
// 轮询任务：每轮最多同时处理 N 个请求
let sem = Arc::new(Semaphore::new(16));
```

内置参考：Webhook 并发 Semaphore 上限 16；WebSocket 最大客户端 1000。无上限的 spawn 循环在慢下游下会线程爆炸。

---

## 6. 消息与媒体

- `OutboundMessage` / `SendTextParams` 构造约定见 guide；文本发送走 `send()`。
- **媒体字节一律走 `easybot_adapter_kit::media::resolve()`**：它把 SSRF 校验、流式 25 MB 上限、
  60 s 超时绑在一起。不要自己 `resp.bytes()`（`Content-Length` 可被 chunked 响应绕过，
  一条恶意链接即可打爆进程）。需要 `Content-Type` 时用 `media::download_full()`。
- **media 按 chat type 区分**（QQ 教训）：同一份媒体代码不能对群聊/私聊/频道统一用一个 `msg_type`。以 QQ 为例：
  - **Channel**：`msg_type: 2`（rich media）
  - **Dm（C2C）**：`msg_type: 1`（image embed，v2 API 不支持 `2`）
  - **Group**：必须走文件上传 + `msg_type: 7`（media），v2 群聊端点的 `1/2` 均不可用
- 其它平台同样需要 `list_chats()` / `get_chat_info()` 返回的 `chat_type` 决定请求形态。

---

## 7. 原始 payload 仅进 metadata，不消费

各适配器在解析字段前，把平台原始 payload 序列化存入 `InboundMessage.metadata`——**仅调试用，不做任何二次处理/消费**。由宿主 `api.raw_payload_enabled`（默认 `false`）控制 WebSocket 事件中是否透传该字段。

插件侧同样：收到平台原始报文时，先存 `metadata`（供排障），再解析业务字段。**不要**把原始报文当业务数据用。

---

## 8. 启停与热重载语义

| 操作 | 语义 |
|------|------|
| `disable` | 写 `enabled: false` 并**立即** stop + unregister（`adapter_manager.stop(platform)`） |
| `enable` | 写回 `true` → 重新加载目录（含启动验签）→ 注册工厂 → 启动适配器，**立即生效**；失败回滚清单 |
| 卸载 | stop + unregister 后删目录；`stop` 失败则拒绝卸载 |
| 孤儿数据 | 卸载/禁用后的会话/消息由现有 **TTL 保留策略**兜底，不级联删除 |
| 市场配置（registries/trustedPublishers）变更 | 需重启生效；dev 热加载仅指插件本体，不含市场源配置 |
| 插件升级后 ABI 不兼容 | `requires.easybot` / `sdk_version` 安装前拒；主程序更新时 `check_plugin_compatibility` 阻止 |

---

## 9. 安全边界（无沙箱，容器化兜底）

**插件没有沙箱**。自 v0.0.42 起插件以**独立子进程**运行（进程外）：这提供
**崩溃隔离**（插件 panic/退出不会拖垮宿主），但 **v1 不是安全沙箱**——子进程
默认继承宿主用户权限，仍可读写文件与网络。

> 不要把「进程外」误读为「已隔离」。签名 / verified 徽标也只证明「代码来自该发布者、
> 未被篡改」，**不证明代码安全**（VS Code 验证徽章被滥用为信任信号的教训）。

- 不得硬编码/日志输出凭据（对齐 no-hardcoded-credentials 约束）。
- 安装第三方发布者插件前自行评估。
- 生产隔离用**容器化兜底**：把 EasyBot（含插件）跑在容器里，限制可写文件系统与网络（见 `docs/docker-compose.plugin-dev.yml` 与 `docs/18 plugin-security.md`）。

---

## 10. 协议纪律（替代旧 ABI/FFI 纪律）

插件与宿主通过 stdin/stdout 逐行 JSON（`easybot-plugin-protocol`）通信，
握手时校验 `PROTOCOL_VERSION`：不匹配宿主即拒绝加载并给出明确错误。

- `plugin.yaml` 的 `sdk_version` 必须等于编译所用 SDK 的 `EASYBOT_PLUGIN_ABI_VERSION`。
- 升级 SDK 到不兼容版本 = 重新发布插件（按 `sdkVersion` 重建）。
- **无 FFI、无共享堆**：宿主与插件是两个进程，值经 JSON 序列化传递，
  不存在跨堆所有权与全局分配器问题（旧 cdylib 时代的
  「FFI 分配器契约」已随进程外架构一并废止）。
- 插件崩溃由宿主健康监测器感知（进程退出 → `HealthStatus::Down`）并触发重连（重新 spawn）。

---

## 11. 跨平台发布约束

- 插件是**独立可执行文件**，按 6 个 target triple 分别发布；
  **不再要求**宿主与插件使用同一 libc——宿主即使全静态（无动态加载器）也能运行插件。
- 仍建议 Linux 两项使用 musl（产物自包含、无 glibc 版本依赖），但不强制。
- macOS `MACOSX_DEPLOYMENT_TARGET` 须 ≤ 宿主（10.15/11.0）；Windows 可选 `crt-static`。
- 同一份源码，`plugin-publish.yml` 交叉编译 6 个 target 产物（`{name}-{triple}[.exe]`），安装端按宿主 triple 只下载匹配项。

---

## 12. 测试金字塔

| 层 | 工具 | 测什么 |
|---|---|---|
| 1. 单元 | `tests/unit.rs` | capability 声明、消息构造、错误分类逻辑 |
| 2. 宿主 | `PluginTestHost`（SDK `testing` feature） | connect/send/事件流，离线 |
| 3. 协议 | wiremock（`config_with_base_url` 指向 mock） | 平台 HTTP 协议交互 |
| 4. 端到端 | 真实平台凭据 + 真实 EasyBot | 全链路 |

方法论核心：**传输可注入**——HTTP client 经构造器/`init(config)` 注入，2/3 层不需要真实网络。

---

## 13. 消息管线与扩展契约（Epic #260 / v4.2 冻结基线）

完整方案见 `docs/other/plugin-ecosystem-plan-v4.2.md` 与 `docs/other/plugin-pipeline-adr.md`。

### 13.1 管线执行语义
`原始消息 → Guard（有界等待，可阻断并短路）→ Transform（串行改写，失败/超时/非法输出保留当前消息）→ 业务 / Observe（异步）`。
入站消息**必须**经 `EventBus::publish_inbound`（含插件 IPC），不允许绕过 Guard；出站在 `AdapterManager::send_message`。
`failPolicy: closed` 仅在 Guard 且被授权（官方/受信发布者）时生效；预算默认单 hook 5ms / 单消息 20ms（宿主上限 2000ms，规则包不得突破）。

### 13.2 信任体系（E3）
- 完整性（SHA256）≠ 身份（签名 + 信任）；公钥随包分发**不**建立初始信任；TLS 不是信任根；
- 一发布者多钥并存 + 状态（active/revoked）；完整公钥比对（旧数据回退指纹）；
- 轮换**双重证明**（旧钥签 + 新钥签 + 指纹/版本/生效时间）；
- 撤销列表为签名元数据（`generatedAt`/`expiresAt`/`sequenceNumber`/`records`/`signature`），**防回滚**（序号单调、同号异摘要拒绝、本地撤销不可恢复）；
- 安装信任判定优先级固定：撤销 > 身份 > 签名/摘要 > 轮换链 > 列表过期（离线分级）> 允许。

### 13.3 平台矩阵单一真值（E5）
仓库根 `targets.json` 是唯一真值；`SUPPORTED_TARGETS` 与 CI matrix 由它校验/生成（`cargo test` 守一致）。
**Cross Build**（6 个全绿，发布门禁）与 **Native Smoke**（同架构 runner）分开；无 `nativeRunner` 的目标标"未完成原生验证"，不得以交叉构建冒充通过。
