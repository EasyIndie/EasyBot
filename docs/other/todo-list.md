# EasyBot TODO — 待办事项清单

> 最后更新: 2026-08-14

---

## 进度总览

| 阶段 | 状态 | 说明 |
|------|------|------|
| **P1 MVP** | 100% ✅ | 核心类型、Telegram 适配器、REST API、配置加载 |
| **P2 Bidirectional** | 100% ✅ | 事件总线、WebSocket 推送、入站消息、消息编辑/删除 |
| **P3 Multi-platform** | 100% ✅ | 五平台适配器全部完成（微信受限于 iLink Bot API） |
| **P4 Production engineering** | 100% ✅ | TLS 由固定镜像的 Caddy 终止；API Key 已实施细粒度权限、审计、配额与商用发布门禁。真实上线仍需外部证据验收 |
| **P5 Plugin System** | 100% ✅ | Plugin SDK、动态加载、开发者文档 |
| **P6 Plugin Market** | 100% ✅ | GitHub Releases 分发、ed25519 签名、多注册表 Taps、信任语义、脚手架/DX、plugin-publish.yml |

### 待评审 RFC

| RFC | 状态 | 说明 |
|-----|------|------|
| [`rfc-0002-multi-bot-instances.md`](rfc-0002-multi-bot-instances.md) | 已冻结 · 阶段 1 进行中 | 同平台多机器人（`platform` = transport 类型，`bot_id` = 路由身份）。D1–D6 已定；M1 内置适配器多 bot + 页面 CRUD（含 EventBus 解耦、并发重连、内存上限），M2 插件多实例 + 文档 |

#### 阶段 1 进度（RFC-0002）

- [x] `bots.yaml` 配置层：类型/校验/原子写(0600)/脱敏/`${VAR}` 引用/旧配置导入（`core/src/config/bots.rs`，14 项单测）
- [x] `EasyBotPaths::{bots_file,bots_dir}` + 目录树提示
- [x] `resolve_env_vars_with` 可注入解析器（测试无 `set_var`）
- [x] 删除环境变量自动检测（`credential_env_vars` / `auto_enable_without_credentials` / `inject_credentials` 全部移除；`start_all` 改为遍历 `bots.yaml`）
- [x] `PlatformAdapter::set_instance` + `AdapterInstance`；manager 全部 map rekey 到 `bot_id`（含 `cursor_states`，修掉两 Telegram bot 共享 offset）
- [x] `easybot bots import | list | path` CLI + 启动拒绝门槛（`adapters:` 残留 / 缺 `bots.yaml` 且有旧凭据环境变量）
- [x] 事件带 `bot_id`（`InboundMessage` / `SessionSource` / session bridge / 5 个适配器 / 状态摘要）；事件载荷同时给 `platform`（类型）与 `botId`
- [x] 微信凭据/游标/context_tokens 参数化为实例级数据目录，**删除 `CONFIG_ROOT_OVERRIDE`**（D4）
- [x] 全仓 `cargo test --workspace --features "default,plugin-system"` 通过 + clippy `-D warnings` 干净
- [x] 阶段 2：存储 v5 —— `sessions`/`messages`/`outbound_deliveries`/`target_grants` 增 `bot_id`（逐表容错 + 回填 + 索引）、SQLite/PG 查询改造、`target_grants` 唯一键改 `(subject, bot_id, chat_id)`、迁移演练脚本 `scripts/migrate-bots-drill.sh`（v4→v5→回滚 全绿）
- [x] D3 落地：`create_target_grant` 拒绝 `bot_id='*'`；`target_authorized` 仅精确匹配 bot；启动时 `expand_wildcard_target_grants` 把存量通配行展开为每 bot 一行（含审计）
- [x] 阶段 3：`conformance` 新增 `instance_identity` 契约断言（set_instance 后 status_summary.bot_id 必须一致且不含 `:`）
- [x] 阶段 4a：EventBus 容量 256→1024；`MessagePersister` 拆为「订阅（广播→有界队列 4096，永不阻塞）」+「写入（攒批重试）」，队列满按 D6 丢弃并计数；新增指标 `persister_queue_depth` / `persister_dropped_total`；1000 条突发基准测试（不丢、全落库）
- [x] 阶段 4b：健康监控**有界并发**重连（`buffer_unordered(8)`；`AppState`/健康监控不再串行 O(N)），新增 `reconnect_inflight` 指标 + 「多 bot 同轮全部推进」回归测试
- [x] 阶段 4c：`storage.maxSessions` 内存会话上限（最旧优先淘汰，DB 行保留）+ 3 项单测（含「淘汰不删库」）
- [x] 阶段 5：`/bots` CRUD 热生效（`BotAdmin`：原子写 + 启动失败回滚 + Mutex 串行化）、`/adapters` 与 `/bots` 分页（limit/offset/total，D5）、`?bot=` 过滤（messages）、WS/事件带 `botId`、metrics 增 `bot` label、webhook `bots:` 过滤、OpenAPI 注册 + 快照、权限复用 AdaptersRead/AdaptersManage
- [x] 阶段 6：Admin「Bots」页（列表/分页/新建/编辑/删除/启停、凭据密码框只写不回显、平台下拉自动取已注册类型、错误内联提示）+ adapters 页展示 bot_id + sessions 页 Bot 列 + messages `?bot=` 过滤；前端 ESLint + vitest 覆盖（`renderBotsTable` XSS 转义等）
- [x] 阶段 7：插件多实例（每 bot 一进程；`InitParams.instance` + `EASYBOT_PLUGIN_INSTANCE_ID`/`EASYBOT_PLUGIN_DATA_DIR`；SDK `instance_id()`/`data_dir()`；`plugin enable` 启动该类型全部 enabled bot + 失败回滚；工厂不再 init）
- [x] 代码与配置瘦身：删除配置热重载死代码（`ConfigManager` 5 个方法 + watcher）、`RateLimiter::start_cleanup`、`rollback_to_pg`、`sqlite::persist_*_message`、`Heartbeat::is_fresh`、`SessionMutation` 两个 builder、`UpdateChecker::precheck_result`、前端 `cachedApi`；修复 `PluginLoader.home` 从未注入（插件子进程缺 `EASYBOT_HOME`）与 catalog schemaVersion 常量未参与校验；清理 `[workspace.package]` 无效字段 + 未用依赖（`cargo check` 告警 0）
- [x] 运维体验收口（P0/P1/P2）：首启 `bots.yaml` 自动生成、`easybot bots add/set/rm`、`easybot doctor`、`easybot status`、`easybot api-key create`、`bots.yaml` 的 `tokenFile`、备份含配置（`--include-config` / `restore-config`）、`--init` 交互引导、Bots 页复制/批量导入/凭据提示、`check-update` 迁移提示、systemd 注入 `EASYBOT_HOME`、6 处文档对齐
- [x] 阶段 8：文档收口（`docs/01` 用户指南 §4.2/§4.5/§5.5、`docs/16` 插件指南「多实例」、`CLAUDE.md`、`gateway.yaml`、CHANGELOG、RFC 状态→Implemented + 实施差异表）

---

## 已完成项 (当前开发)

### 资源耗尽审计与修复（2026-07-07）
- [x] **SQLite WAL 文件增长** — 新增后台 WAL checkpoint 任务，`PRAGMA wal_checkpoint(TRUNCATE)` 按 TTL 周期运行
- [x] **Webhook 并发保护** — Semaphore 上限 16 并发分发，防止事件洪水压垮运行时
- [x] **SessionBridge 任务泄漏** — 移除每条入站消息 spawn 2 个 tokio 任务，改为内联执行
- [x] **SessionManager 内存清理** — 新增 `prune_expired()` 方法，按 TTL 周期同步清理 DashMap 过期会话
- [x] **QQ chat_types 缓存** — 4 处插入点加 10,000 条上限
- [x] **Telegram admin_cache 缓存** — 插入点加 5,000 条上限
- [x] **Discord guild_owner_cache 缓存** — 2 处插入点加 5,000 条上限
- [x] **飞书 role_cache TTL** — 缓存读取时检查 30s 过期，到期自动移除重新查询

### 前端优化（2026-06-28）
- [x] **Sessions Tab 闪烁** — 增量 DOM 更新（`data-session-key` 属性 diff）
- [x] **Messages Tab 切换时空列表** — AbortController + 重置 cursor
- [x] **Metrics 刷新闪烁** — 刷新时跳过 loading spinner
- [x] **按钮文字折行** — `white-space: nowrap`
- [x] **首页简化** — 移除快速开始和平台区块
- [x] **登录页导航** — EasyBot 标题点击返回首页

### WeChat 适配器
- [x] **edit_message** — ❌ 平台不支持（iLink Bot API 仅 7 个端点）
- [x] **delete_message** — ❌ 平台不支持
- [x] **send_interactive** — ❌ 平台不支持（仅 5 种消息类型，无 keyboard/button）
- [x] **list_chats** — ❌ 平台不支持（无聊天列表端点）

### QQ 适配器
- [x] **send_interactive** — InlineKeyboard → QQ MessageKeyboard 映射
- [x] **list_chats** — GET /users/@me/guilds，支持 chat_type 过滤
- [x] **C2C/频道消息实机验证** — Gateway WebSocket 连接正常，GROUP_MESSAGE_CREATE + C2C_MESSAGE_CREATE 入站消息均成功接收，@mention 检测正确

### Discord 适配器
- [x] **send_media** — Image/Audio/Video/Document，base64 + URL 下载双模式
- [x] **send_interactive** — Message Components (ActionRow + Button)
- [x] **list_chats** — GET /users/@me/guilds + /users/@me/channels

### 跨平台 / 基础设施
- [x] **send_draft** 流式草稿 — Telegram (sendMessage/editMessageText) + Discord (POST/PATCH)
- [x] **通用健康轮询 + 自动重连** — AdapterManager.start_health_monitor()，5 适配器 Heartbeat 集成，分级响应（传输重试→完整重连→慢重试）+ 错误分类
- [x] **Health 端点启动时间** — AppState.started_at → uptime 秒级
- [x] **WeChat panic!() 修复** — 2 处 assert!(matches!(...)) 替换
- [x] **AdapterManager 状态缓存修复** — list_statuses()/get_status() 实时查询 adapter.status_summary()

---

## 架构边界与外部上线项

### 国际化（#243）剩余范围

界面（管理后台 + 文档页骨架）已完成 zh-CN / en-US 双语，扩展方式见
[`docs/21 i18n.md`](../21%20i18n.md)。下列范围**有意未做**，需要时按表中方向推进：

| 范围 | 状态 | 方向 |
|---|---|---|
| 后端 API 文案 | 单语言（`GatewayError` 框是英文，路由 detail 是中文） | `ApiErrorDetail` 已有 `code`，再加 `params` 后改为「服务端只回 code + 参数、客户端按目录翻译」，一份目录同时服务 UI 与服务端 |
| CLI 输出（`doctor` / `bots` / `plugin`） | 中文 | 复用同一套 msgid 目录 + `EASYBOT_LANG` / `--lang` |
| 文档正文（`docs/*.md`） | 中文（页面骨架已本地化） | 按语言分目录 `docs/<locale>/`，侧边栏按当前语言取标题 |
| 适配器发给终端用户的消息 | 跟会话语言 | 需 bot 级 `locale` 配置（受众语言 ≠ 管理员语言） |

| 项目 | 文件 | 原因 |
|------|------|------|
| **应用进程内 TLS** | `crates/easybot-api/src/server.rs` | 明确不作为生产 TLS 终止点；`deploy/Caddyfile`/云负载均衡负责证书、HSTS 与 WebSocket 代理 |
| **进程内多租户隔离** | `crates/easybot-core/src/auth/` | 当前采用“每客户独立实例与数据库”；不能把互不信任客户放进同一实例 |
| **真实商业运营证据** | `commercial/evidence.env.example` | 法务、支付/开票、告警送达、容量、迁移、备份恢复及回滚必须在真实环境验收，代码库不能自行证明 |
| **Windows U2 升级真机验证** | `docs/other/windows-deployment.md` §9 | 分离辅助脚本两步替换的运行时锁语义（marker OK/TIMEOUT、`!`/空格路径、回滚拒绝）已通过 Windows 真机 + NSSM 验收（2026-08-14：U1、U2 分离交换机制、场景 A/B/C/D/E/F/G 全部端到端——A/B/D 在 v0.0.37 发版后补全；G 因 v0.0.37 无 DB 迁移不适用，由 v0.0.36 的 v2→v3 迁移覆盖）；验收结论见 windows-deployment.md「真机验证结论」 |

---

## 平台限制 (无法实现)

| 平台 | 限制项 | 原因 |
|------|--------|------|
| **个人微信** | edit_message | iLink Bot API 无编辑端点 |
| **个人微信** | delete_message | iLink Bot API 无撤回端点 |
| **个人微信** | send_interactive | 仅 5 种消息类型，无 keyboard/button |
| **个人微信** | list_chats | 无聊天列表端点 |
| **个人微信** | 群聊支持 | 入站消息可识别群聊（通过 `group_id`），发送群聊消息取决于 iLink Bot API 权限 |
| **个人微信** | context_token 协议级刷新 | iLink Bot API 无官方刷新端点，采用保守降级路径（过期仍试一次 + 失败兜底重登） |
| **飞书** | ChatList | 平台 API 限制 |
| **飞书** | Streaming | 平台 API 限制 |
| **飞书** | TypingIndicator | 平台 API 限制 |
| **飞书** | sticker 出站 | 无官方贴纸发送通道，`send_media(Sticker)` → `CapabilityNotSupported` |
| **QQ** | Audio/Video/Document | 平台 API 限制 |
| **QQ** | Streaming | 平台 API 限制 |
| **Telegram** | ChatList | 平台 API 限制 |
| **Telegram** | Thread | 平台 API 限制 |

---

## 适配器协议审查遗留缺口（2026-08-12）

五平台适配器协议审查（Telegram/Discord/飞书/QQ/微信）后整理的功能缺口。下表中"平台限制"项已在"平台限制"节列出，此处仅登记可实现或需决策的项目。

### 已完成

> ✅ 2026-10-02 **Telegram album 出站（media group 多图）** — 新增
> `PlatformAdapter::send_media_group`（默认 `CapabilityNotSupported`）与
> `SendMediaGroupParams`；`POST /api/v1/messages/send` 支持可选 `media_group`。
> Telegram 走 `sendMediaGroup`（URL → JSON body，base64 → multipart `attach://`；
> 单条退化为普通发送，贴纸 / 超 10 条拒绝）；其余平台返回 `CapabilityNotSupported`。

> ✅ 2026-10-02 **QQ 公/私域机器人自动检测** — 默认保守 intent，Identify
> 被拒（close 4013/4014）时自动翻转公/私域频道 intent 位重试一次；显式
> `extra.intents` 覆盖优先。

### 待办

| 平台 | 缺口 | 状态 | 说明 |
|------|------|------|------|
| **飞书** | 视频封面上传 | 待决策 | 飞书视频消息支持 `cover` 参数，但 `SendMediaParams` 无封面字段承载；是否扩展媒体模型需决策 |
| **Discord** | >2500 guild 分片 | ⚠️ 已实现（边缘待加固） | 已通过 `/gateway/bot` 动态获取分片数并按分片 spawn（含测试）；仅 `/gateway/bot` 本身失败回退单分片时，超大集群仍可能被 4010 拒连 |

---

## 全量审计跟进（2026-10-02）

针对全量代码审计（架构/模块化/迭代效率/质量/测试/冗余/资源）建议完成：

- [x] **核心大模块拆分** — `api_key.rs` 拆为 `auth/api_key/{mod,keys,audit,billing,grants,tests}.rs`；
  `manager.rs`/`sqlite.rs`/`plugin/manager.rs` 测试抽取为子模块；`manager.rs` 重连逻辑拆出 `reconnect.rs`
- [x] **覆盖率门禁** — 新增 `codecov.yml`（project `target: auto`，patch `75%`）；`coverage.yml` 设 `fail_ci_if_error: true` 并移除 `continue-on-error`
- [x] **依赖升级** — `cargo update`；`utoipa` 5→6 / `utoipa-swagger-ui` 9→10；`serde_yaml`（已弃用）→ `serde_norway` 0.9（package 别名）
- [x] **去重** — 移除未使用的直接 `rand_core 0.9` 依赖（剩余 0.9 来自 tungstenite，上游阻塞）
- [x] **微信适配器测试补齐** — `send_mock.rs` 12→33 项
- [x] **文档修正** — 飞书 SDK 版本注释、`security_audit.md` 重复版本来源更正、Discord 分片状态

---

## 审计完成

两轮安全审计已完成（Round 1: 30 项 / Round 2: 20 项）。所有发现项均已修复并合入代码库。审计记录已归档（可从 Git 历史查看）。

| 维度 | Round 1 | Round 2 | 变化 |
|------|:------:|:------:|:----:|
| 代码质量与架构 | 8.0 | 8.0 | — |
| 安全 | 5.5 | 6.5 | +1.0 ⬆️ |
| 测试覆盖与质量 | 6.5 | 7.0 | +0.5 ⬆️ |
| 性能与可靠性 | 7.0 | 7.5 | +0.5 ⬆️ |
| 文档与可维护性 | 7.5 | 8.0 | +0.5 ⬆️ |
| 依赖与供应链 | 8.0 | 8.0 | — |
| **综合** | **7.1** | **7.5** | **+0.4 ⬆️** |

> 下一阶段关注真实预生产/生产证据、支付与财税系统接入，以及需要横向扩容时的外部共享配额和租户隔离。

<!-- labeler verify 2026-12-14T08:14:45Z -->
