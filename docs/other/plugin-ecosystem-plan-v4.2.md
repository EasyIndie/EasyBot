# EasyBot 插件生态与多平台分发方案 v4.2 Final（冻结基线）

> **状态**：已冻结（frozen）。
> **基线**：`v0.0.52` / `46fe9ec`（A 档 8 个提交为 HEAD 祖先；#211/#214/#215/#216 已 closed，不重建）。
> **关联**：Epic [#260](https://github.com/EasyIndie/EasyBot/issues/260)「插件生态与扩展契约 v4.2」+ E1–E13（#261–#273）+ Windows Job Object（#274，独立）。
> **已完成结案**：#140 已关闭（A 档 #211/#214/#215/#216 已落地；B 档 #212/#213 继续 deferred）。
> **治理**：冻结后新增扩展能力一律走独立 RFC，不得随意改动本基线。

---

## 0. 背景：现状基线（可验证事实）

| 事实 | 证据 |
|---|---|
| 插件协议 v1：21 方法 + 3 通知 + 18 `CapabilityName`；`EASYBOT_PLUGIN_ABI_VERSION=1` | `easybot-plugin-protocol`、`sdk/src/lib.rs:45` |
| 插件只能做适配器（`run_plugin<T: PlatformAdapter>`）；宿主**不推事件**给插件 | `ipc.rs:410` 仅 plugin→host |
| `capabilities` 自述被丢弃（TODO）；`handshake.platform` 未校验 | `ipc.rs:544`、`:539-546` |
| 协议版本**硬相等** | `ipc.rs:533` |
| 无 hook / middleware / 规则引擎（greenfield） | core 全仓零命中 |
| 入站 `publish(MESSAGE_INBOUND)` 共 **8+1 处**直接发布（discord/feishu/telegram/wechat 各 1、qq 4、`plugin/ipc.rs` 1）；`EventBus` 为 broadcast cap 256，`session/bridge.rs:34` 消费端 `Lagged` 丢事件 | 代码核对 |
| 出站唯一入口 `AdapterManager::send_message`（`manager.rs:641`）无 hook | 代码核对 |
| 6 个 target 硬编码在 **3 处**（`updater/types.rs:10`、`release.yml`、`plugin-publish.yml`） | 代码核对 |
| `TrustStore::add()` 覆盖旧条目（无多钥/无轮换）；`is_trusted` 比 16 字符指纹 | `signing/trust.rs:73` |
| 无沙箱；Windows 内存上限未实现 → **已实现**（Job Object #274 + 超限终止实测 #277） | `docs/18:72/119/135` |
| 市场 catalog 仅 1 个教学样例插件，第三方 0 | `EasyBot-Indie/EasyBot-Registry/catalog.json` |

---

## 1. 架构（冻结）

```
EasyBot Host
├── Core Message Pipeline（入站/出站）── Guard → Transform
├── Core EventBus（Session / Webhook / WS / Metrics / Observe Rules）
├── Plugin Manager ── Registry/Marketplace ── Trust Store ── Install/Update/Bundle
├── Rules 包（声明式 DSL，复用插件管理）
├── 进程外插件（原生 Adapter，现有）
├── 内置适配器（原生，不迁 WASM）
└── WASM Runtime（未来按需，不入当前承诺）
```

**五种扩展形态职责独立、执行模型独立，只共享管理面（市场/版本/签名/安装/更新/权限）：**

| 形态 | 职责 | 运行方式 |
|---|---|---|
| Rules | 自动回复、敏感词、关键词路由、欢迎语、命令别名、消息过滤 | Core 规则引擎（声明式 DSL） |
| Logic Plugin | 第三方复杂业务逻辑 | WASM 沙箱（**未来按需**） |
| Adapter | 接入外部平台 | 独立原生进程 |

五条长期原则：**Core 稳定 / 规则优先 / 代码扩展隔离 / 平台适配独立 / 生态统一管理**。

最高原则：**先让第三方可靠地开发、发布、安装、运行规则插件**；Phase 1 不依赖 WASM，Phase 2/3 不为 WASM 过度抽象。

---

## 2. 消息管线与执行模型

### 2.1 接入方案与原型验证门槛

| 方案 | 结论 |
|---|---|
| **B. 包装/统一 `EventBus` 发布入口** | **优先，但必须原型验证** |
| A. 将各 Adapter 发布调用统一迁移到 Core Pipeline API | **B 满足不了即用 A** |
| C. 新增独立消息入口 | **不做** |

> 方案 B 必须通过原型验证，证明**所有入站消息均可在进入 EventBus 前完成 Guard 与 Transform**。原型须回答：`publish()` 能否同步返回「放行/阻断/改写」？现有调用方是否依赖其返回语义？是否存在绕过统一入口的发布路径？插件 IPC 能否在进 EventBus 前完成同步决策？
> **若 EventBus 现有语义无法满足 → 采用方案 A；不得为减少改动牺牲管线一致性。**

**验收措辞**：**不修改 Adapter 业务逻辑**；允许迁移发布调用到统一管线；**所有入站消息（含插件 IPC）必须经同一管线，不允许绕过 Guard**。

### 2.2 执行阶段顺序（写死）

```
原始消息 → Guard 阶段（按优先级+稳定顺序；阻断即短路）
        → Transform 阶段（按优先级串行；输出传下一环）
        → 最终消息 ├─ 后续业务（Session/落库/Webhook/WS/API）
                  └─ Observe（默认观察最终消息）
```

| 语义 | 规定 |
|---|---|
| Guard 顺序 | `priority` + 稳定顺序（同级按包名/声明序，可复现） |
| Guard 短路 | 任一阻断 → 停止后续 Guard 与 Transform；发**独立阻断事件** |
| Transform 顺序 | 串行应用，上一输出即下一输入 |
| Observe 数据 | 默认**最终消息**；读原始消息须显式授权 |
| 失败策略授权 | 仅官方发布者或管理员显式授权的包可声明 `failPolicy: closed`；其余默认 `open` |

### 2.3 Guard 有界等待与超时语义

- **Guard 允许有界等待，不允许无限等待**：每 Guard/Transform 有明确最大等待时间；
- 超时 → 按被授权的 `failPolicy` 决策，**必须有指标 + 日志**；
- 超时后**取消执行、隔离后续结果**，确保任务不继续影响消息管线；对无法立即终止的执行（阻塞操作/不可取消异步/外部调用）必须有**并发限制、资源回收与隔离机制**（不承诺异步运行时做不到的绝对终止）。

### 2.4 预算（目标 → 基准 → 默认）

Phase 2 定义预算字段/单位/范围/默认值 → Phase 0 或 Phase 3 建基准 → Phase 3 依基准定默认 → **宿主保留全局最大上限，规则包不得突破**。5ms/20ms 仅作**初始目标**。

### 2.5 Transform 失败语义

| 场景 | 默认行为 |
|---|---|
| 成功 | 输出传给下一个 Transform |
| 超时 | 保留当前消息，跳过该 Transform |
| 执行失败 | 保留当前消息，跳过该 Transform |
| 输出非法 | 拒绝该次改写，保留当前消息并记录错误 |
| 后续 Transform | 继续处理当前有效消息 |

Transform 默认不允许因单个规则包异常导致消息丢失；安全场景由 **Guard** 承担。

---

## 3. 契约、协议与能力验证

### 3.1 版本责任
- 运行时协商两层：**Protocol Version（区间）+ Capability Negotiation（required/optional + 降级结果，可查询记录）**；
- **`SDK Compatibility Version`**：仅安装期兼容范围校验 + 元数据，不参与 IPC 运行时协商；
- 未知字段：仅**明确标注可选**的可忽略；涉及必需能力/消息语义/安全权限 → 拒绝并给出兼容说明。

### 3.2 7 项迁移测试矩阵
旧旧 / 新旧 / 新新 / 不兼容拒绝 / 必需能力缺失拒绝 / 可选能力降级 / 未知字段（可选→忽略；语义或安全→拒绝）。

### 3.3 Verified：三轴证据独立存储 + 有效性条件

| 存储 | 归属 | 内容 |
|---|---|---|
| Plugin Manifest | 插件发布元数据 | `declared` 能力 |
| Conformance Evidence | 测试证据（独立产物） | 按能力结果 + 来源 `official` / `author` / `none` |
| Runtime Verification | 宿主本地运行记录 | 按能力 `verified` / `failed` / `unknown` |

- 聚合展示**按能力三轴**，不合并单一布尔；仅可信 CI/可验证记录的才算 `official`；
- **Runtime Verified 绑定实际运行环境**：`plugin_version` + **插件文件摘要**、`host_version` 及兼容范围、**OS 与 CPU 架构**、**实际授予的权限集合**、**能力探测器版本**；
- 不因宿主补丁版本无条件失效，按兼容范围/验证策略决定复用。

---

## 4. 信任体系

三条底线：**完整性（SHA256）≠ 身份**；**公钥随包分发不建立初始信任**；**TLS 不是身份信任根**。

### 4.1 初始信任矩阵
官方=宿主内置公钥；第三方首次=用户显式信任 Publisher Identity；已信任升级=原可信公钥验证；换钥=必须可信轮换证明，否则拒绝并要求重新信任。

### 4.2 轮换声明：双重证明
字段：`publisher_id`、`old_fingerprint`、`new_fingerprint`、`effective_at`、`statement_version`、**旧钥签名**、**新钥签名**；宿主验证完整轮换链；旧钥丢失 → 链断 → 显式重新信任。

### 4.3 撤销与安全判断优先级（固定）
1. 命中撤销列表 → **拒绝**
2. 发布者身份不可信 → 拒绝
3. 签名或摘要不匹配 → 拒绝
4. 轮换链不可信 → 拒绝
5. 撤销列表过期 → 按离线分级策略
6. 其余满足 → 允许

**生产模式策略优先于普通离线安装策略**；管理员可显式调整策略，但不能覆盖本地已确认的撤销记录。
撤销列表签名元数据：`generated_at` / `expires_at` / `sequence_number` / `records[]` / `signature`。

### 4.4 撤销列表防回滚
- 宿主持久化已接受最高序号；新列表序号 **≥ 已接受**才处理，低于则拒绝；
- **同序号但内容摘要不同 → 拒绝**；
- **本地已确认的撤销记录不能因远端列表更新而恢复信任**（撤销单调，只增不减）。

### 4.5 实现差距
`TrustStore::add()` 覆盖旧条目 → 多钥 + 状态 + 轮换链；`is_trusted` 比 16 字符指纹 → 完整公钥比对；无撤销列表/序数/过期/离线策略 → 新增（含 4.4 防回滚）。

---

## 5. 平台矩阵与发布门禁

- `targets` 单一真值（3 处硬编码 → 1 处 + CI 断言）；四层含义：模板默认 6 / 官方插件全 6 / 第三方可裁剪 / 市场只展示实际发布 target；
- **Cross Build**（6 个全绿，发布门禁）与 **Native Smoke Test**（优先同架构 Runner；缺 Runner 记"未完成验证"，不得冒充运行通过）分开。

---

## 6. Rules：契约（Phase 2）与运行时（Phase 3）

### 6.1 规则包形态
`plugins/rules/<pack>/{plugin.yaml, rules/*.yaml}`；**复用现有 PluginManager**（发布者、版本、市场目录、安装卸载、签名校验、更新），不建第二套市场。

### 6.2 交付物
**Phase 2（只做契约）**：Rules Manifest Schema（`kind: rules`、`rulesSchemaVersion`）、DSL Schema（触发/范围/优先级/动作白名单/冲突/循环递归上限/预算字段/命中日志/`mode`/`failPolicy`）、6 类场景格式（自动回复、敏感词拦截、关键词路由、群欢迎语、命令别名、消息过滤）、Schema 校验器 + 定位报错、6 示例、版本兼容规范。

**Phase 3（运行时）**：解析器 → 匹配引擎 → 管线接入 → 顺序/短路/冲突 → 不可变快照 + 原子切换（坏配置回退旧版）→ 命中日志 → 热加载/回滚 → 后台 UI → 测试 + **性能基准**。

### 6.3 E10 设计交付物（验收项，8 项）
1. 入站管线接入点及调用链图
2. 出站管线接入点及调用链图
3. EventBus 包装方案的原型验证结果（§2.1 四问）
4. 8+1 个入站发布点的迁移方案
5. `AdapterManager::send_message` 的出站接入方案
6. 同步 Guard 的超时、取消与错误处理契约
7. 并发、批量、媒体消息、广播场景的边界说明
8. 可执行的架构决策记录（ADR）

**架构验收门槛：E10 的接口契约 + ADR 通过后，才能启动 E11。**

---

## 7. 阶段、工作量与 Phase 0 风险收敛

| 阶段 | 人日 | 说明 |
|---|---|---|
| Phase 0 | 2–3 | **正式的风险收敛阶段**：E10 设计+原型 + 边界 6 项；完成后复核 Phase 1–3 估算 |
| Phase 1 | 12–18 | 最大风险来源（十项工作，依赖密集） |
| Phase 2 | 3–5 | 纯契约 |
| Phase 3 | 6–10 | 含性能测试 |
| **合计** | **23–36 人日** + 20–30% 缓冲 | 初步规划，不作交付承诺 |
| Windows Job Object | 2–4 | 独立 issue |

三大不确定性：① Phase 1 信任体系（安全测试多）；② Phase 1 六平台发布（原生验证/CI Runner/依赖兼容）；③ Phase 3 消息管线（Adapter/IPC/EventBus/出站的实际耦合度）。

---

## 8. Issue 拆分

| Issue | 内容 | 优先级 | 阶段 | 依赖 |
|---|---|---|---|---|
| [#261](https://github.com/EasyIndie/EasyBot/issues/261) E1 | 能力三轴证据模型 | P0 | P1 | — |
| [#262](https://github.com/EasyIndie/EasyBot/issues/262) E2 | 协议兼容与迁移矩阵、协商记录 | P0 | P1 | — |
| [#263](https://github.com/EasyIndie/EasyBot/issues/263) E3 | Publisher Identity 与 Trust Store 改造（+回滚攻击测试） | P0 | P1 | — |
| [#264](https://github.com/EasyIndie/EasyBot/issues/264) E4 | Bundle 格式、签名与安全安装 | P0 | P1 | E3 |
| [#265](https://github.com/EasyIndie/EasyBot/issues/265) E5 | 六平台 Target 真值 + 构建门禁 | P1 | P1 | — |
| [#266](https://github.com/EasyIndie/EasyBot/issues/266) E6 | Marketplace 元数据与更新信息 | P1 | P1 | E1、E2 |
| [#267](https://github.com/EasyIndie/EasyBot/issues/267) E7 | 插件发布 Conformance 门禁 | P1 | P1 | E1、E2、E5 |
| [#268](https://github.com/EasyIndie/EasyBot/issues/268) E8 | Rules Manifest 与 DSL Schema | P0 | P2 | — |
| [#269](https://github.com/EasyIndie/EasyBot/issues/269) E9 | Schema 校验器与六类示例 | P0 | P2 | E8 |
| [#270](https://github.com/EasyIndie/EasyBot/issues/270) E10 | Inbound/Outbound Pipeline Hook（设计 P0 → 实现 P3） | P0 | P0/P3 | — |
| [#271](https://github.com/EasyIndie/EasyBot/issues/271) E11 | Rules Guard/Transform/Observe 引擎（+性能基准） | P0 | P3 | E8、E9、E10 契约+ADR |
| [#272](https://github.com/EasyIndie/EasyBot/issues/272) E12 | 不可变快照、热加载、回滚 | P0 | P3 | E11 |
| [#273](https://github.com/EasyIndie/EasyBot/issues/273) E13 | Rules 命中日志与后台管理 | P1 | P3 | E11/E12（不依赖 E2） |
| [#274](https://github.com/EasyIndie/EasyBot/issues/274) | Windows Job Object（独立 issue） | P1 | 并行 | — |

---

## 9. 验收口径

| 维度 | 达标线 |
|---|---|
| 管线 | 业务逻辑零改动接入；入站（含插件 IPC）经同一管线无旁路；方案 B 原型通过或改用 A；Guard 阻断发生在放行前；Guard 有界等待 + 超时按策略 + 指标日志 + 取消隔离与并发/回收机制；Transform 失败不丢消息 |
| 契约 | 三轴证据独立存储 + 来源分级 + 绑定实际环境（含文件摘要/OS/架构/权限/探测器版本）；两层协商记录可查；7 项迁移全绿 |
| 信任 | 初始信任/升级/换钥/双重证明轮换/撤销 6 级/离线分级/防回滚全可测；完整公钥比对；多钥并存 |
| 分发 | targets 真值 1 处；6 Cross Build 全绿；Native Smoke 如实；Bundle 不绕信任 |
| 规则 | 6 类场景各 1 条；坏配置不中断管线；阻断发独立事件；命中可查 |
| 性能 | 基准覆盖：无规则额外开销 / 单包 / 多包 / Guard 超时 / Observe 积压 / 热加载期间消息处理 / 多 Adapter 并发；结果写入 E11/E12 |
| 工程 | `cargo test --workspace` + clippy `-D warnings` 干净；conformance 门禁生效 |

---

## 10. 明确不做 / 不承诺

❌ 现在启动 WASM 运行时工程；❌ 为 WASM 改 Core 或转 `PlatformAdapter` 接口；❌ 新增独立消息通道（方案 C）；❌ 规则包任意表达式求值；❌ 官方适配器迁 WASM / dlopen / npm-git 源 / build-on-install / 自建 CDN；❌ 减少平台支持降本；❌ 交叉构建冒充原生运行；❌ Windows Job Object 并入插件 Epic；❌ 承诺 Phase 4–5 日期；❌ 预算数值在无基准前固化；❌ 冻结后随意改动基线（新能力走独立 RFC）。

---

## 11. 下一步

1. 本文件即冻结基线（`docs/other/plugin-ecosystem-plan-v4.2.md`）；同步 `docs/16`、`docs/17`。
2. ~~#140 留结案评论并关闭；新 Epic + E1–E13 + Windows Job Object~~ ✅ 已完成（#140 已关闭；Epic #260；E1–E13 = #261–#273；#274）。
3. 进入 Phase 0，**优先完成 E10（#270）架构设计与原型验证**；随后复核 Phase 1–3 估算。
