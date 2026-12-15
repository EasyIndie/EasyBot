# CLAUDE.md

Guidance for Claude Code when working on EasyBot.

## Build & Test

```bash
# All common tasks via Makefile
make           # show help
make run       # run with --debug
make run-fresh # fresh init + run in /tmp/easybot-dev
make watch     # auto-rebuild on save (needs cargo-watch)
make test      # cargo test --workspace
make verify    # full CI check
make lint      # fmt check + clippy

# Notable raw cargo commands
cargo build -p ipc-mock-plugin                   # before integration tests
cargo test -p easybot-core config::tests         # config/env tests only
cargo test -p easybot-core test_get_or_create -- --exact  # single test
```

## Architecture

EasyBot is an **IM Gateway** connecting Telegram / Discord / 飞书 / QQ / WeChat, exposing a unified REST + WebSocket API. Rust + tokio + axum.

```
External Clients
     ↕
API (easybot-api)         axum · REST · WebSocket · ApiError
     ↕
Core (easybot-core)       EventBus · SessionManager · AdapterManager · ApiKeyManager · ConfigLoader · PluginManager
     ↕
Adapters (easybot-adapter-*)  Telegram · Discord · 飞书 · QQ · WeChat
     ↕
Plugins (easybot-plugin-sdk)  进程外适配器插件（独立可执行文件 · stdio JSON 协议 · 市场分发 · ed25519 签名）
```

### 术语与命名（界面叫「平台 / bot」，代码里仍有 adapter）

产品界面（管理后台、文档、CLI 输出）统一用 **平台**（transport 类型）和 **bot 实例**
（`bots.yaml` 一条记录）。`adapter` 只是**内部实现名**，下列位置**必须保留**，不要在
「统一改名」时顺手改掉：

| 位置 | 为什么不能改 |
|---|---|
| `PlatformAdapter` trait、`AdapterManager` / `AdapterRegistry` / `AdapterConfig` 等类型名 | 公共 Rust API；插件 SDK 直接依赖 |
| `easybot-adapter-*` crate 名 / 目录名、feature `adapter-telegram` 等 | crate 与构建特性名，改名会破坏下游构建脚本 |
| `/api/v1/adapters/{platform}/start\|stop\|status` 路径 | 外部脚本/e2e 在用；语义是「按 transport 类型控制该类型下的全部实例」（凭据来自 `bots.yaml`），与 `/bots/{id}` 不重复 |
| `/health` 的 `adapters.total` / `adapters.connected` 字段、指标 `adapter_status` / `easybot_adapters_connected` | 监控与客户端契约 |
| 事件名 `adapter.connected` / `adapter.error` … | WebSocket 订阅方按名字匹配 |
| `AdapterStatusSummary` 等内部结构、`src/adapter/` 目录 | 纯内部，改名收益低于风险 |

**要改的**：任何**用户可见文案**（管理后台按钮/标签/提示、CLI `println!`、错误信息、
面向用户的文档叙述）—— 那里出现「适配器」都改成「平台」或「bot 实例」。

### 模板构建系统（别改错文件）

`build.rs` 从源文件生成 HTML 到 `templates/gen/`（gitignore）。改源文件，不要改产物。

| 产物 (templates/gen/) | 源文件 |
|---|---|
| `admin.html` | `templates/admin_layout.html` + `js/*.js` + `css/*.css`（**同时是首页 `/`**：未登录显示登录门面） |
| `docs.html` | `templates/docs_layout.html` + `docs/*.md` + `vendor/` |

> 落地页模板 `home_layout.html` 已删除：`GET /` 直接渲染管理后台（登录框 → 仪表盘），
> 项目文档入口在管理后台（header 与登录框下方），API 文档在「API 文档」页签。

### 国际化（zh-CN / en-US）

界面文案统一走 **msgid 模式**：源码里的**中文原文即键**，`templates/i18n/en-US.json`
只存「中文 → 译文」，漏翻时回退中文原文。完整约定见 `docs/21 i18n.md`。

| 入口 | 用途 |
|---|---|
| `t('文案')` | 纯文本（单个词组/整句） |
| `` tf`共 ${n} 个实例` `` | 纯文本 + 变量的句子（键 = `共 {0} 个实例`） |
| `` th`<b>文案</b>` `` | 含 HTML 的模板：**只翻文本节点与可见属性**，标签不进目录 |
| `thc('<div>文案</div>')` | 拼接出来的 HTML 片段 |
| `data-i18n` / `data-i18n-html` / `data-i18n-title\|placeholder\|aria-label\|alt` | 布局静态文案（带图标的按钮把文字包一层 `<span data-i18n>`） |

硬约束（都有测试守着，见 `templates/tests/i18n.test.js`）：

1. `js/*.js` 里**不允许**有未包裹的中文字面量，也不允许 `t(变量)` 这种动态 msgid
   （静态提取不出来就无法翻译）；`00-i18n.js` 自身豁免。
2. **不允许**声明名为 `t` 的局部变量 / 箭头参数（会遮蔽翻译函数）。
3. 新增文案后必须同时在 `templates/i18n/en-US.json` 补译文：源码 msgid ⊆ 英文目录，
   且目录里不允许有源码中已不存在的键（防拼写漂移 / 僵尸译文）。
4. 翻译发生在**调用时**：模块级 `const` 里不要预先翻译（会把首次渲染的语言固化），
   这类常量要改成函数（`msgTypeLabels()` / `keyTemplates()` / `botCredentialSpecs()`）；
   需要跨文件查表的「颜色/样式」类映射用**稳定 ASCII id** 当键，不要用中文当 id。
5. **新增语言 = 往 `templates/i18n/` 放一个 `<BCP-47>.json`**（含 `__meta.name`），
   重新编译即可，语言下拉自动出现；不用改代码。
6. 后端 API 文案、CLI、文档正文、适配器发给终端用户的消息**尚未**国际化，
   原因与后续方案见 `docs/21 i18n.md`「尚未覆盖」（不要把界面语言复用给 bot 受众）。

### 管理后台前端迭代（改完立刻看，不要等部署）

```bash
make ui          # 或 bash scripts/dev-ui.sh —— 默认 8080，被占用会自动顺延并打印实际端口
                 # EASYBOT_DEV_PORT=9090 make ui（指定端口）
                 # EASYBOT_DEV_STRICT_PORT=1 占用即报错
                 # 开发数据目录在 ~/.cache/easybot-dev-ui（Linux 侧，保证 bots.yaml 能 chmod 600）
make ui-smoke    # 端到端冒烟：0 bot 建 bot / 下拉数据源 / 热模板生效
```

`make ui` 会以 `EASYBOT_DEV_ASSETS=1` 启动 debug 构建：`GET /admin` **每次请求**都从
`templates/` 重新拼装（layout + `js/*.js` + `css/*.css`），页面还轮询
`/admin/_dev/revision` **自动刷新**。所以：

| 改什么 | 需要做什么 |
|---|---|
| `templates/js/*.js`、`css/*.css`、`admin_layout.html` | 保存 → 浏览器 1 秒内自动刷新（**不用编译**） |
| Rust 代码 | 重启 `make ui`（cargo 会重新编译） |

三条硬约束（都有测试守着）：
1. `dev_assets::render_admin(false)` 必须与 `build.rs` 产物**逐字节一致**
   （`dev_assets::tests::dev_assembly_matches_build_output`），否则本地看着对、
   编译进二进制的不一样。
2. 管理后台的**图标**必须用内联 SVG（`templates/js/01-icons.js` 的 `icon()` /
   `platformHtml()`，布局里写 `<span data-icon="name">` 由 `hydrateIcons()` 水合），
   **不要用 emoji**：同一 emoji 在不同平台由不同字体渲染，形状/配色/基线都不一致，
   会导致按钮与表格在 Windows/macOS/Linux 上错位。`templates/tests/icons.test.js`
   会拦截 emoji 回潮与拼错的图标名。
3. 管理后台的**数据源语义**：`/api/v1/bots` 是**实例**，
   `/api/v1/bots/platforms` 是**已注册类型**。下拉框必须用后者 —— 用前者会出现
   「0 个 bot → 下拉为空 → 建不了第一个 bot」的死锁（v0.0.48 踩过）。

### 版本化迁移系统

`crates/easybot-core/src/storage/migration.rs` — 数据库 schema 从"幂等全量建表"升级为"版本化增量迁移"。

| 概念 | 说明 |
|---|---|
| `SCHEMA_VERSION` | 当前二进制期望的 schema 版本（编译时常量） |
| `MIGRATIONS` | 所有已注册的迁移数组，按版本递增 |
| `_schema_version` 表 | 记录已执行的迁移历史 |
| `run_migrations()` | 前向迁移引擎（SQLite），迭代未执行的迁移 |
| `run_migrations_pg()` | 同上 + `pg_advisory_lock` 互斥（PostgreSQL 多实例） |
| `rollback_to()` | 反向迁移引擎（SQLite），执行 `rollback_sqlite`；PostgreSQL 侧只做前向迁移 |

**新增 schema 迁移时**：向 `MIGRATIONS` 追加 `Migration` 条目，提供 `sql_sqlite` + `sql_postgres` 双后端 SQL，及对应的 `rollback_sqlite/rollback_postgres`。**禁止修改或删除已发行的迁移条目**。

### 自动更新系统

`crates/easybot-core/src/updater/` — 完整更新生命周期管理：

| 模块 | 职责 |
|---|---|
| `types.rs` | `UpdateInfo`, `UpdatePlan`, `UpdateError`, 平台检测, 版本比较 |
| `precheck.rs` | 磁盘空间/权限/Docker/dev 模式/插件兼容性检测 |
| `github.rs` | GitHub Releases API 客户端（缓存 + 速率限制） |
| `download.rs` | 流式下载 + SHA256 校验 |
| `compact.rs` | 备份管理（二进制+DB+config） + 服务单元路径更新 |
| `replace.rs` | 原子二进制替换 + 回滚 |
| `mod.rs` | `Updater` struct 编排完整流程 |

**升级流程**：`check-update`（GitHub API → 版本对比 → 迁移清单）→ 预检 → 备份 → 下载+SHA256 → 原子替换 → DB 迁移 → 验证 → 清理。失败时自动回滚。

**启动时版本锁定**：`main.rs` 中 storage 初始化后校验 `DB.schema_version == SCHEMA_VERSION`，不匹配则拒绝启动并提示运行 `easybot update`。

### Crate Layout

| Crate | Role |
|---|---|
| `bin/` | CLI args, wiring, signal handling |
| `crates/easybot-core` | Core: types, event bus, sessions, adapters, auth, config, storage (SQLite/PG) |
| `crates/easybot-api` | Axum server, REST, WebSocket, metrics, rate limiting, error responses |
| `crates/easybot-adapter-telegram` | Telegram Bot API |
| `crates/easybot-adapter-discord` | Discord Gateway |
| `crates/easybot-adapter-feishu` | 飞书 REST + WebSocket |
| `crates/easybot-adapter-qq` | QQBot Gateway |
| `crates/easybot-adapter-wechat` | 个人微信 iLink Bot API 长轮询（v2，channel_version=2.2.0） |
| `crates/easybot-adapter-kit` | 适配器共享骨架：`BoundedCache` / `http::{client,transport_error,status_error}` / `RetryTracker` / `media::{download,resolve}`（SSRF+25MB+60s）/ `conformance::run_all`（9 项契约断言） |
| `crates/easybot-plugin-sdk` | Re-exports core types for plugins + `run_plugin!` 服务端运行时；`testing` feature（PluginTestHost / ProcessPluginTestHost） |
| `crates/easybot-plugin-protocol` | 进程外插件协议类型（Request/Response/Notification + 方法常量 + 生命周期类型） |
| `crates/easybot-plugin-sign` | 发布者 ed25519 密钥对/签名工具（gen-keypair / sign，仅发布者 CI 用，主程序不持私钥） |
| `examples/` | 示例统一目录（**均非 workspace 成员**）：`examples/adapters/example-slack-plugin/` 高级参考适配器；`examples/rules/{rule-pack,scenarios}/` 最小规则示例（完整规则示例插件独立为 [`EasyIndie/easybot-hello-rules`](https://github.com/EasyIndie/easybot-hello-rules)，签名 fixture 在 `tests/fixtures/rule-plugin/`）；入门适配器样例独立为 [`EasyIndie/easybot-hello-adapter`](https://github.com/EasyIndie/easybot-hello-adapter) |
| `tests/` | Integration, e2e, `ipc-mock-plugin`（进程外插件测试宿主）, fixtures |

### Core Types (`easybot-core/src/types/`)

- **`adapter.rs`** — `PlatformAdapter` trait: `init()`, `connect()`, `disconnect()`, `send()`, `send_media()`, `get_chat_info()`, capability declarations
- **`message.rs`** — `InboundMessage`, `OutboundMessage`, `SendTextParams`, `SendResult`, `MediaAttachment`, `InlineKeyboard`, `CallbackEvent`
- **`session.rs`** — `Session`, `SessionSource`, `ResetPolicy`; key = `platform:chatId[:threadId]`
- **`event.rs`** — `GatewayEvent` + constants (`message.inbound`, `adapter.connected`, ...)
- **`error.rs`** — `GatewayError` with error codes, HTTP mapping, `BoxFuture`
- **`config.rs`** — `GatewayConfig` mapping YAML: `ServerConfig`, `ApiConfig`, `StorageConfig`, `AdapterConfig`

### Config Directory

Priority: `--dir` > `EASYBOT_HOME` > `~/.easybot/` (macOS/Linux) / `%APPDATA%\easybot\` (Windows).

```
~/.easybot/
├── gateway.yaml            # Base config (VCS)
├── gateway.local.yaml      # Overrides (.gitignore) — 非 bot 配置（bot 见 bots.yaml）
├── bots.yaml               # bot 实例定义（唯一真值，0600；多 bot 路由身份 bot_id）
├── .env                    # Secrets (chmod 600, loaded via dotenvy)
├── data/gateway.db         # SQLite (auto-created)
├── logs/ certs/ secrets/
├── plugins/                # 插件（含 .trust 发布者信任状态、.marketplace 临时下载）
```

Plugins 目录：`{config_dir}/plugins/`，`plugins/<name>/` 每插件一目录（plugin.yaml + 库文件 + plugin.sig.json）；`plugins/.trust` 是用户级发布者信任状态；`plugins/.marketplace/` 是安装临时下载目录（校验通过才原子落位）。

Config supports `${VAR_NAME}` substitution; `.local.yaml` merges on top. Env priority: export / Docker > `.env`. Run `easybot --init` to scaffold.

**运维 CLI**：`easybot doctor [--json]`（离线体检）、`easybot status --api-key …`（运行态）、`easybot bots add|set|rm|list|import|path`（离线管 `bots.yaml`，`--hot` 走 API 热生效）、`easybot api-key create`（离线建 key，明文只打印一次）。容器内可 `docker exec <ctr> easybot bots add …`（对文件生效，重启或 `--hot` 生效）。

**Bot 定义（RFC-0002）**：bot 的唯一真值是 `bots.yaml`（`platform` = transport 类型，`bot_id` = 路由身份，默认 bot 的 `bot_id == platform`）。**没有**运行期凭据环境变量自动检测；首启缺少 `bots.yaml` 时会根据已设凭据做**一次性** bootstrap（`EASYBOT_BOOTSTRAP_BOTS=0` 关）；`gateway.yaml` 出现 `adapters:` 会**拒绝启动**。升级迁移：`easybot bots import`。日常增删改走 Admin「Bots」页 / `POST /api/v1/bots`（热生效）。**`bot_id` 必须小写 `[a-z0-9_-]{1,32}`、大小写不敏感查重、创建后不可修改**（会话 key / target 前缀 / 授权粒度都派生自它；`PATCH` 带 `id` 会 400）。凭据可用 `${VAR}` 或 `tokenFile:`（Docker secrets，0600）。

### Adapter Lifecycle

```
init(config) → connect() → send()/... → disconnect()
  Created → Starting → Connecting → Connected → Reconnecting → Failed → Stopped
```

`AdapterRegistry` holds factories keyed by platform. `AdapterManager::start_all()` auto-detects credentials and starts adapters. `AdapterConfig.enabled`: `None`=auto, `Some(true/false)`=force.

### 插件系统（市场 + DX）

`crates/easybot-core/src/plugin/` — 插件生命周期全链路：

| 模块 | 职责 |
|---|---|
| `manifest.rs` | `PluginManifest`（name/sdk_version/library/enabled）+ `library_path()` 安全校验 |
| `loader.rs` | `PluginLoader`（**进程外**：定位入口可执行文件）+ `PluginLoadPolicy`（lenient=dev / strict=prod）+ 启动验签 |
| `registry/` | `PluginRegistry` trait（抽象）+ `GitHubRegistry`（catalog.json + Releases 的 `easybot-plugin.json`） |
| `signing/` | ed25519 验签（`verify_artifact`）+ `TrustStore`（`{plugins_dir}/.trust` 用户信任状态） |
| `manager.rs` | `PluginManager` 编排：install/update/uninstall/enable/disable/list/search/info/trust |
| `install.rs` | 安装流水线：triple 匹配 → ABI 预检 → `requires.easybot` semver → 信任确认 → 下载 → sha256+验签 → 原子落位 |
| `error.rs` | `PluginManagerError` |

**核心语义**：
- **签名 ≠ 安全**：ed25519 只证「作者 + 完整性」，不证代码无害。插件无沙箱，以宿主权限运行。
- **信任按发布者**：`--yes` 不自动加入 `.trust`；显式 `plugin trust <publisher> --public-key <k>` 才加入。
- **更新默认 pin**：`plugin update` 默认当前版本，`--latest`/`--channel` 才跨版本。
- **启停语义**：`disable` 写 `enabled:false` + 立即 stop+unregister；`enable` 写 `enabled:true` → 重新加载目录（含启动验签）→ 注册工厂 → 启动适配器，**立即生效**；任一步失败回滚清单为 disabled。
- **孤儿数据**：卸载/禁用后的会话/消息由现有 TTL 保留策略兜底，不级联删除。
- **生产门禁**：`--production`/`EASYBOT_ENV=production` 启动扫描签名，未签名且未 `allowUntrusted` 则拒绝。

### API Routes (prefix: `/api/v1`)

| Path | Method | Description |
|---|---|---|
| `/health` | GET | Health (connected adapters, session count) |
| `/bots` | GET | 实例列表（配置 + 运行状态，分页/`?platform=`） |
| `/bots/platforms` | GET | 已注册 transport 类型（下拉数据源） |
| `/bots/{id}` | GET/PATCH/DELETE | 单实例读/改/删 |
| `/bots/{id}/repair` | POST | 重读配置 → 停止 → 重新初始化（改完凭据没生效/永久失败后重试） |
| `/bots/cleanup` | POST | 清理已停用/缺凭据的实例（`dry_run` 默认 true，先预览） |
| `/adapters/{p}/start\|stop\|status` | POST/GET | 按 transport 类型启停/状态（脚本/诊断） |
| `/bots` | GET/POST | bot 实例列表（分页 `limit`/`offset`/`total`）/ 新建（写 `bots.yaml` 并热启动） |
| `/bots/{id}` | PATCH/DELETE | 修改（运行中先停后起）/ 删除（停实例，会话按 TTL 保留） |
| `/bots/{id}/start\|stop` | POST | 实例启停（热生效） |
| `/messages/send` | POST | Send (`target: "platform:chatId"`) |
| `/messages/batch-send` | POST | Multi-target send |
| `/messages/{id}` | PUT/DELETE | Edit/delete message |
| `/messages` | GET | History (`?platform=` filter) |
| `/callbacks/answer` | POST | Answer inline-keyboard callback |
| `/sessions` | GET | List active |
| `/sessions/{key}` | GET/PUT/DELETE | Details / rename (custom_name) / delete |
| `/sessions/batch-delete` | POST | 批量删除（≤200 条；逐条复用单条删除语义，返回 `skipped`） |
| `/sessions/{key}/export` | GET | Export session data |
| `/chats/{p}[/{chat_id}]` | GET | List / info |
| `/config` | GET/PUT | Get / PUT returns 409 (change requires reviewed restart) |
| `/ws` | GET | WebSocket stream (Auth: JSON frame `{"token":"..."}`) |
| `/metrics` | GET | Prometheus |
| `/swagger` | GET | 说明页（API 文档在管理后台「API 文档」页；Swagger UI 已下线） |
| `/openapi.json` | GET | OpenAPI 3.1 schema（默认需 Bearer，见 `api.openapiPublic`） |
| `/system` | GET | System info (CPU, memory) |
| `/logs` | GET | Log stream (ring buffer) |
| `/api-keys/types` | GET | List API key types |
| `/api-keys/{id}` | DELETE | Revoke API key |
| `/api-keys/{id}/purge` | DELETE | Purge API key entirely |
| `/api-keys/{id}/debug` | POST | 调试模拟：状态/接口权限/Target 授权/配额（无副作用、不要明文 Key） |
| `/admin/password` | POST | 修改管理后台密码（Argon2id 落盘 + 注销所有管理会话） |
| `/plugins` | GET | Installed plugins（含加载失败清单与原因） |
| `/plugins/catalog` | GET | Market catalog（`?query=`，5min 缓存） |
| `/plugins/install` | POST | Install（body: `publisher/name` + `channel`；首次未信任发布者返回 `needsTrustConfirmation`） |
| `/plugins/{name}` | DELETE | Uninstall |
| `/plugins/{name}/enable\|disable` | POST | Toggle |

### Roadmap

| Phase | Scope | Status |
|---|---|---|
| **P1 MVP** | Core types, PlatformAdapter trait, Telegram adapter, REST API, config, paths | ✅ |
| **P2 Bidirectional** | Event bus, WebSocket push, inbound handling, session persistence, edit/delete | ✅ |
| **P3 Multi-platform** | Telegram, Discord, 飞书, QQ, 微信 — 五平台全部完成 | ✅ |
| **P4 Production** | Argon2 auth, rate limit, PostgreSQL, Docker, Prometheus, TTL, auto-reconnect, streaming, uptime | 98%（内置 TLS 已支持；RBAC 提供内置角色模板（RBAC-lite），完整多用户 RBAC 暂缓；配置变更需审阅后重启，PUT /config 返回 409） |
| **P5 Plugin System** | SDK, dynamic loading, registry, docs | ✅ |
| **P6 Plugin Market** | GitHub Releases 分发、ed25519 签名、多注册表 Taps、信任语义、脚手架/DX、plugin-publish.yml | ✅ |

### 依赖与文档卫生（新代码合入前自查）

| 规则 | 检查方式 |
|---|---|
| 不引入未使用的依赖（Cargo 会按 target 报 `unused dependency`） | `cargo check --workspace --all-targets` 零告警；只在 `tests/` 用到的依赖放 `[dev-dependencies]` |
| 多版本依赖有**预算**（当前 20，全部来自上游锁定） | `bash scripts/check-dependency-duplicates.sh`（已接入 `scripts/release-preflight.sh`）；新增时先尝试对齐，无法对齐再上调预算并登记到 `docs/other/dependency-duplicates.md` |
| **不为减少重复而降级自己的依赖** | 只判断「我们 vs 上游」谁新；上游升级后自然收敛 |
| 已完成的过程文档进归档，不进 `docs/other/` 根 | `docs/other/archive/`（含 `README.md` 索引）；移动时 `rg 'docs/other/<name>'` 更新引用路径，并给文件加 `> 归档：` 提示头 |
| 死代码靠 `-D warnings` 拦截，不要用 `#[allow(dead_code)]` 掩盖 | `#[allow]` 只用于：平台条件编译（`cfg_attr`）、宏展开误报（附注释说明原因）、测试专用项（`#[cfg(test)]`） |
| **真实凭据只走仓库外 0600 文件**（`tokenFile`） | `bash scripts/setup-test-secrets.sh`；推送/发版前的 `scripts/check-secrets.sh` 会拒绝任何 token 形态的提交；详见 `docs/other/local-multi-bot-testing.md` |
| 测试凭据 + 多 bot 验收有 SOP | `bash scripts/testenv.sh secrets/init/verify`（详见 `docs/other/test-env-sop.md`）；会做占用检测、隔离矩阵与泄漏审计。**换机器/新设备**用 `testenv.sh export`（AES-256 加密凭据包）→ `bootstrap --in <包>`（导入→生成配置→体检）；不拷 `bots.yaml`（`tokenFile` 是绝对路径）。自检 `scripts/test-testenv-bundle.sh`。配置/参数速查（目录布局、环境变量、子命令副作用、凭据形态、凭据包格式、验收口径）见 `docs/20 test-environment.md` |
| 发版前管理后台验收 | `release-preflight.sh` 在本机有 `~/.easybot-test` 时自动跑 `testenv.sh web`（页面/DOM/OpenAPI/写操作），无凭据则跳过；`EASYBOT_PREFLIGHT_SKIP_WEB=1` 可关 |
| 管理后台「最近消息」列 | `GET /api/v1/bots` 的 `last_message_at`（毫秒）由 `MessageStore::last_message_at_by_bot()` 一次 GROUP BY 聚合；前端格式化为「3 分钟前」。**空闲不是故障**：它只做展示，不参与健康判定 |

### 不可退让的设计约束

**必须同时支持 Docker 部署和独立运行。** 功能迭代不得引入仅 Docker/仅裸机可用的能力。测试默认在独立运行模式下执行。

**`assets/` 目录中的图片即使未被代码引用也不算死文件。** 它们是品牌素材（Banner、Logo、测试用图等），可能用于文档、README、Release 发布等场景，不被代码直接引用是正常的。

### Key Patterns

| Pattern | Detail |
|---|---|
| Error handling | `GatewayError` → `ApiError` newtype `IntoResponse` |
| Adapter creation | Register factory in `AdapterRegistry`, manager handles lifecycle |
| Event bus | `EventBus::publish()` / `subscribe()` — tokio broadcast |
| Session key | `{platform}:{chatId}[:{threadId}]` |
| Target format | `{platform}:{chatId}` — parse via `parse_target()` |
| Env loading | `load_env()` before `load_config()` in `bin/main.rs`; `.env` at `{config_dir}/.env` |
| Config precedence | YAML → `.local.yaml` → `${VAR_NAME}` substitution; export/Docker > `.env` |
| Raw payload passthrough | 各适配器在解析字段前将平台原始 payload 序列化存入 `InboundMessage.metadata`，**仅调试用，不做任何二次处理/消费**。由 `api.raw_payload_enabled`（默认 `false`）控制 WebSocket 事件中是否透传该字段——关闭时 `ws.rs:172-178` 在广播前剥离 `metadata`；可通过配置或 `EASYBOT_RAW_PAYLOAD_ENABLED` 环境变量开启。 |
| 凭据落盘（Web 入口） | 管理界面收**明文** Token/AppSecret，`BotAdmin` 立即物化为 `{config_dir}/secrets/bot-<id>.token`（目录 0700 / 文件 0600），`bots.yaml` 只写 `tokenFile: secrets/bot-<id>.token`。**用户不需要理解 `${VAR}`**（引用形式仍支持，供迁移/高级用法）。`BotsFile::to_yaml()` 在 `token_file` 存在时**丢弃内存里的 token** —— `load()` 会把文件解析进 `token`，否则任何一次 CRUD 都会把全部密钥明文写回 `bots.yaml`（v0.0.49 前真出现过）。删除 bot / `clear_token` 只删**自己托管**的密钥文件。 |
| 平台凭据形态 | Telegram/Discord：单个 `token`；飞书/QQ：`extra.app_id` + `token`（= App Secret）；微信个人号：无凭据（扫码登录，凭据存 `dataDir`）。前端 `BOT_CREDENTIAL_SPECS` 是唯一真值，弹窗字段与导入说明都由它生成。API 请求体字段为 **snake_case 为准 + camelCase 别名**（`app_id`/`appId`、`dry_run`/`dryRun`、`clear_token`/`clearToken`…），避免前端静默丢字段。 |
| 指标路径归一化 | 用 axum 的 **`MatchedPath`**（路由模板，如 `/api/v1/bots/{id}`）作为 `path` label；启发式归一化只作未命中路由的兜底。早先只按 UUID/数字猜测，`/api/v1/bots/flow-probe` 这类 id 会各自生成一串 series（无界基数）。1xx（WebSocket 101）不计入 `http_*` / `api_key_requests_total`。 |
| 删除 bot 的清理边界 | `BotAdmin::delete` 依次：`stop()` → `purge_bot_state()`（清 `adapters`/`pending`/`statuses`/`configs`/登录单元格/重连/游标）→ 删除托管密钥 → 删除实例数据目录（`bots/<id>`，拒绝顶层/`..`/绝对路径）→ 写文件；API 层再清 DB（会话/消息/投递/Target 授权）并 `metrics.forget_adapter()`。**只 `stop()` 不 purge 会让健康监控把已删实例复活**，`configs` 里还留着凭据。 |
| 实例计数唯一真值 | `AdapterManager::instance_summary()`（`bots.yaml` 为真值）是 `/health`、`/ready`、Overview、Metrics 的共同数据源。**不要用 `list_statuses().len()` 当总数**：那是运行期缓存，`stop()` 之后条目仍在（语义是「配了但没起」）。删 bot 时必须同时 `metrics.forget_adapter()`，`GaugeVec` 的 label 不会自删。 |
| 调试面板不给 Key 明文 | API Key 调试 = 服务端模拟（`POST /api-keys/{id}/debug`），权限判定复用 `server::required_permission()`；事件观察用管理会话 + WS `as_key_id`（服务端换成被调试 Key 的 subject/授权过滤）。**禁止**再引入「让用户粘贴 Key」的路径：历史 Key 明文服务端不持有，粘进浏览器就是泄漏面。 |
| macOS 输入法失效（SEI） | macOS 的 **Secure Event Input** 被持有会**系统级禁用所有第三方输入法**；Chrome 在密码框获焦时启用它，元素被 `display:none` 隐藏而未触发 blur 时可能长期不释放 —— 现象是「打开本页面后中文输入法不能用，关掉标签页才恢复」（`ioreg` 可见 `kCGSSessionSecureInputPID` 指向 Google Chrome，EasyInputMethod 的 HANDOFF 记录过同一现象）。约定：`templates/js/10-core.js` 的 `releaseSecureEventInput()` 在**登录成功 / 登出 / 任一弹窗关闭 / 页面切后台 / 窗口失焦**时显式 `blur()` 密码框；登录框**不得 autofocus**。`templates/tests/ime.test.js` 守这条约定。 |
| 扫码登录（微信） | 二维码**画在管理后台**，不要求用户读日志。链路：`AdapterInstance.login`（宿主在 `AdapterManager::start()` 里按 bot 创建的共享单元格）← 微信适配器的 QR 轮询写入 → `GET /api/v1/bots/{id}/login`（服务端把内容渲染成纯 `<rect>` 的 SVG，不引前端库）→ 页面 2s 轮询。**必须是连接前就存在的单元格**：扫码发生在 `connect()` 内部，此时适配器尚未进入 `adapters` map，直接查适配器拿不到。`PlatformAdapter::login_challenge()` 仍保留（插件可用），manager 优先读单元格。 |
| 认证性能（Argon2 缓存） | 每次请求都跑 Argon2id 校验（~450ms/次）曾让**所有** API 的耗时下限变成半秒。现在：临时管理会话（随机 256bit、仅内存、短 TTL）在 SHA-256 索引命中后直接通过；持久 Key 首次 Argon2 成功后写入 `verify_cache`（TTL 300s / 4096 条），吊销/删除时 `clear_verify_cache()` 保证即时失效。**新增认证路径时不要在请求热路径上做 Argon2。** |
| 计量边界（谁算客户用量） | 只有**持久（可管理）** API Key 参与计费：`AuthInfo.durable`（= `StoredKey.manageable`）为 `false` 的**临时管理会话**（管理后台登录时由 `create_ephemeral_key` 签发、仅内存、短 TTL，不在 Key 清单里）**不写** `api_usage_*` 账本、不计 `api_key_requests_total`，也不受「计量库不可用」门禁拦截（计量库出故障时更需要打开后台排查）。HTTP 与 WS 同一口径。原因：页面轮询（日志页 1s、指标页 10s、概览页 5s）会以不存在的 key_id 每天写 86,400 行账本，污染 `GET /api/v1/usage` 对账（#247 同类）。**新增认证/记账/配额出口必须先判 `durable`。** |
| 插件热加载 | 安装/更新只落盘**不够**：用户会看到「已启用但未加载」，必须重启。`PluginManager::install*` 落位后调用 `activate_after_install()`（= `plugin enable` 的加载→验签→注册工厂→启动实例），结果写进 `InstallOutcome{platform, load_error}` 并出现在 `POST /plugins/install` 响应里。安装/卸载/启停 API 都有超时（180s/30s/60s），避免内部阻塞把请求永久挂住。 |
| 插件操作死锁陷阱 | `if let Some(x) = self.map.read().await.get(k).cloned() { ... await ... }` 会让**读锁活到整个 if-let body**；body 里再取同一把写锁即死锁（`DELETE /plugins/{name}` 曾因此永久挂住并占死 `op_lock`）。正确写法：先把值取到局部变量（`let v = { ... };`）再 `if let`。`set_enabled` / `uninstall` 都是这个模式。 |
| Target 拼接唯一真值 | `bot:chat` 只能由 `templates/js/04-targets.js` 拼：`routingBotId()`（回退链 `bot_id → botId → source.bot_id → key 首段 → platform`，与后端 `Session::routing_id()` 对齐）、`targetIdOf()`、`targetCatalog()`、`targetOptionsHtml()`。**禁止**在其它文件重写回退链或用 platform 当 bot id —— 调试面板曾因此生成 `discord:<chatId>` 并被服务端拒绝；`targets.test.js` 守这条。 |
| 前端死代码 / CodeQL | 管理后台前端是**按文件拼接的全局作用域脚本**（`build.rs` 顺序内联 `js/*.js`，`dev_assets` 逐文件 eval），跨文件调用的顶层符号在单文件视角下是「未使用」→ CodeQL 的 `js/unused-local-variable` 全误报（已排除，见 `.github/codeql/codeql-config.yml`）。死代码用 `bash scripts/check-dead-frontend.sh` 判定（整包统计引用次数，已接入 `frontend.yml` 与 `release-preflight.sh`）。**WS 帧不得驱动权限判断**：`auth_ok`/`auth_failed` 只更新连接状态，是否登录只由服务端对 Bearer 的 HTTP 校验决定（否则就是 CodeQL `js/user-controlled-bypass`）。 |
| **Target 授权属于 subject** | `target_grants.subject_id` 是**调用方身份**，不是单把凭据：`rotate` 出的新 Key 共享同一个 `subject_id`，所以**轮换不丢授权**（有 core + HTTP 回归测试守着）。`purge` 只在「该 subject 已无任何凭据」时才删授权，否则会误删轮换后新 Key 的授权；反之如果不清，会留下不可达的孤儿行。**改这两处必须同时看 `delete_key` 与 `create_rotated_key`**。界面上每行授权有「复制 Target」按钮，复制值 = `bot_id:chat_id`（= `/messages/send` 的 `target`）。 |
| 日志脱敏 | 凭据脱敏**唯一实现**是 `easybot_core::util::redact_secrets()`；`easybot-api` 的日志环形缓冲转调它，`bin` 再在日志 writer 上加一层 `RedactingMakeWriter`（stdout/文件/JSON 全覆盖），`adapter-kit::http::transport_error` 先 `without_url()` 再脱敏。原因：reqwest 的 Display 带完整 URL，Telegram 的 token 就在路径里。**新增日志出口必须走这三层之一，不要在调用点自己拼脱敏。** |
| 管理后台密码 | `AdminAuth`（`crates/easybot-api/src/admin_auth.rs`）：默认用配置/env 明文（常数时间比较），在页面改过后读 `{config_dir}/secrets/admin_password.hash`（Argon2id PHC、0600，**优先于配置**）。`POST /api/v1/admin/password` 需要 `ConfigWrite` 权限且校验当前密码，成功后 `revoke_all_ephemeral_keys()` 注销所有管理会话。启动流程通过 `AppState::set_admin_auth_path()` 注入真实配置目录。 |
| QQ chat type routing | QQ 适配器通过 `chat_types: Arc<Mutex<HashMap<String, ChatType>>>` 记录已知会话类型（由入站 Gateway 事件自动填充）。`try_send()` 优先查表直接路由到正确端点（`/channels/`, `/v2/groups/`, `/v2/users/`），仅在 chat type 未知时回退到三级级联。**改 media 发送时必须按 chat type 区分 msg_type，不可统一使用同一值。** |
| QQ media msg_type | **Channel**: `msg_type:2` (rich media, image+text)。**Dm (C2C)**: `msg_type:1` (image embed, v2 API 不支持 msg_type:2)。**Group**: 必须走文件上传 + `msg_type:7` (media)，v2 群聊端点的 `msg_type:1/2` 均不可用——`content` 字段被 QQ API 统一按 markdown 解析，msg_type:2 触发 `40034011`/`40034127`。上传使用 JSON body + base64 `file_data`（非 multipart）。详见 `send_media()` / `send_group_media_upload()`。 |
| QQ file upload | `/v2/{users\|groups}/{id}/files` — JSON body: `{"file_type": 1|2|3, "srv_send_msg": bool, "file_data": "<base64>"}`。`srv_send_msg=true` 上传后自动发送（不含文本）；`srv_send_msg=false` 仅获取 `file_info`，再通过 `msg_type:7` + `media.file_info` 手动发送。 |
| `start` 幂等 | `AdapterManager::start()` 对「已在运行/正在连接」返回 `Ok(pending)` 而非错误（`POST /bots/{id}/start` 契约是幂等；此前 500 Internal 看起来像故障）。重复调用**不会**重建连接。 |
| 审计链追加 | `ApiKeyManager::record_audit` 的 `previous_hash` **以数据库为准**（事务内读 `audit_chain_state`），进程内 `audit_head` 只是缓存。原因：库可能被进程之外改写（备份还原/回滚演练/多实例 PostgreSQL 追加），缓存头过期会让乐观`UPDATE` 命中 0 行 → 审计写入全失败 → **管理员登录 500**。并发追加用`AUDIT_APPEND_ATTEMPTS`（4 次）重试。回归测试 `audit_append_survives_stale_in_memory_head`。 |
| Health monitor | **`Degraded` 只在「有失败记录 / 正在重试」时出现，空闲（长时间无消息）保持 `Healthy`**——避免安静平台被误报「传输异常」；运行时错误经 `heartbeat.record_error()` 写入 `last_error`，管理后台可直接看到原因。分级响应：`retry_transport()`（纯传输重启，不鉴权）→ `reconnect_adapter()`（完整 stop+start，含鉴权）→ 30min 慢重试。错误分类 `classify_error()` **结构化优先**：`AuthFailed/Unauthorized/Forbidden` → 永久（立即 Failed），`Transient/RequestTimeout/RateLimited` → 瞬态（退避重试）；启发式兜底且**网络信号优先于永久关键词**（避免 `"X auth failed: <网络错误>"` 把瞬态网络失败误判为永久）。网络层错误用 `GatewayError::Transient` 标记，connect 失败用 `ConnectResult::failed(_, kind)` 透传分类（`reconnect_adapter` 按 kind 返回 typed error）。详见 `core/src/adapter/manager.rs`。 |
| `retry_transport()` trait | `PlatformAdapter` 新增方法，默认 `Ok(false)` 回退到完整重连。`connect()` 含网络鉴权的适配器（Telegram/Discord/飞书）需覆盖为 `Ok(true)`，取消旧后台任务后直接重启，**跳过鉴权**。内置重试循环的适配器（QQ/微信）无需覆盖。**新适配器约定**：reqwest `send()` 网络层失败必须用 `GatewayError::Transient` 包裹；`connect()` 失败用 `ConnectResult::failed(error, kind)` 标记（网络→`Transient`，凭据拒绝→`Permanent`，未知→`None`）。详见 `core/src/types/adapter.rs`。 |
| 适配器共享骨架 | 新适配器基于 `easybot-adapter-kit`：`BoundedCache`(容量+TTL)、`http::client`(统一超时+UA)、`http::transport_error`(网络错误必须包 `Transient`)、`RetryTracker`、`media::resolve`，并用 `conformance::run_all()` 代替手写生命周期测试。媒体下载**必须**走 `media`（SSRF 校验 + 流式 25MB 上限 + 60s 超时）；内网媒体地址需 `EASYBOT_ALLOW_PRIVATE_MEDIA_URLS=1` 显式放行。 |
| 插件资源上限 | 调用超时 30s、优雅退出 5s（超时强杀）、stdout 单行 8MB、事件 6000 条/分钟、内存 `RLIMIT_AS` 512MB（`EASYBOT_PLUGIN_MEMORY_LIMIT_MB`，仅 Unix；Windows 未实现）。插件无沙箱，这些是「失控插件不拖垮宿主」的底线。 |
| Heartbeat 语义 | 心跳表示"后台任务存活且正在重试"，不要求消息一定成功。各适配器在错误重试路径中调用 `heartbeat.beat()`（如 `polling_loop` 错误分支、`gateway_loop` 重连循环）。**禁止**使用独立定时器无条件 beat（飞书已修复）。心跳过期 120s → `HealthStatus::Degraded` → 健康监测器介入。 |
| WeChat iLink API | v2 协议（与官方 openclaw-weixin SDK 一致），`channel_version: "2.2.0"` 常量 `CHANNEL_VERSION`。`message_id` 字段兼容整数和字符串（`deserialize_flexible_id`）。`sendmessage` 请求需 `message_type: 2, message_state: 2`。`getupdates` 需 `base_info.channel_version`。 |
| `bot_id` 才是路由身份 | `target` 首段、会话 key 首段、授权（`target_grants.bot_id`）、WS 事件级鉴权、指标 `bot` label、实例数据目录都用 **bot_id**；`platform` 只是 transport 类型。**禁止**用 `session.platform` / `grant.platform` / `event.data.platform` 做身份判定 —— 同平台多实例共享 chat_id 时会跨实例越权或串事件（v0.0.49 后修过 4 处：`sessions.rs` 列表与单会话鉴权、`chats.rs` 列表、`ws.rs` 事件推送、管理后台「回复」按钮）。`Session::routing_id()` / `messageBotId()` / `grantBotId()` 是统一入口。 |
| `target` 首段解析 | `AdapterManager::resolve_target_bot_id()`：实例 id 原样；平台名 + **恰好 1 个**实例 → 解析到该实例（兼容 RFC-0002 之前的写法）；平台名 + 多个实例 → **报错并列出实例 id**（不猜测，投错 bot 比报错危险）。`/messages/send|batch|edit|delete`、`/chats/*`、grant 创建都走它。 |
| Plugin 事件契约 | 插件 `publish(message.inbound)` 的 payload **必须**是完整 `InboundMessage`（`id`/`platform`/`msg_type`/`sender`/`chat_id`/`chat_type`/`timestamp`；多实例填 `bot_id`）。宿主订阅方（`session/bridge.rs`、`session/message_persister.rs`）反序列化失败即静默忽略，故 `plugin/ipc.rs` 校验并**每插件首次**打 WARN。示例见 `docs/16`「事件契约」。教程样例 hello-adapter 发的是简化 payload（故意），故其回显不落库。 |
| Plugin 签名 ≠ 安全 | ed25519 签名只证作者+完整性，**不证代码安全**（VS Code 徽章被滥用教训）。插件无沙箱以宿主权限运行，生产隔离用容器化兜底（`docs/18 plugin-security.md`）。`docs/18 plugin-security.md` 信任模型含威胁模型表。 |
| Plugin 信任语义 | 信任按**发布者**粒度（VS Code 1.97）：`plugin install --yes` **不自动**写入 `.trust`；显式 `plugin trust <publisher> --public-key <k>` 才加入。状态存 `{plugins_dir}/.trust`。密钥泄露=官方从 `trustedPublishers` 移除公钥→新版拒绝该发布者，不自动卸载已装插件。 |
| **Bot 实例（RFC-0002）** | `bots.yaml` 是 bot 的唯一真值（`platform` = transport 类型，`bot_id` = 路由身份；默认 bot 的 `bot_id == platform`）。`AdapterManager` 全部表以 `bot_id` 为键；适配器经 `set_instance()` 收到 `{id, platform, data_dir}` 并据此填 `InboundMessage.bot_id`。**没有**凭据环境变量自动检测；`gateway.yaml` 出现 `adapters:` 即拒绝启动。升级用 `easybot bots import`。存储 schema v5 为 `sessions`/`messages`/`outbound_deliveries`/`target_grants` 增加 `bot_id`。 |
| **插件多实例** | 同一插件可执行文件按 bot 实例 spawn 多进程（工厂只构造，`set_instance` + `init` 由 manager 完成）。子进程收到 `EASYBOT_PLUGIN_INSTANCE_ID` / `EASYBOT_PLUGIN_DATA_DIR` 与 `init.instance`；SDK 暴露 `instance_id()` / `data_dir()`。插件自有状态必须落在 `data_dir`。`plugin enable` 启动该类型下所有 enabled 的 bot，任一失败回滚。 |
| **持久化与健康监控吞吐** | `MessagePersister` 与事件总线解耦（广播 → 有界队列 4096 → 独立写任务）；队列溢出按 D6 不落盘但计入 `persister_dropped_total`。健康监控按 `buffer_unordered(MAX_CONCURRENT_RECONNECTS=8)` 并发重连（`reconnect_inflight` 指标）。`storage.maxSessions` 限制内存会话（最旧优先仅从内存淘汰，DB 行保留）。 |
| Plugin 签名对象 | 签名的对象 = **产物字节本身**（插件可执行文件），元数据被 sha256 间接锚定。验签两时点：install 下载后 + load 启动时（防安装后被替换）。`easybot-plugin-sign` 是独立工具（主程序不持私钥），私钥只存发布者 GitHub Actions secret `PUBLISHER_PRIVATE_KEY`。 |
| Plugin 安装流水线 | `current_target_triple()` 匹配 artifacts → ABI 预检（sdk_version）→ `requires.easybot` semver range → 信任确认 → 下载临时目录 → sha256 + `verify_artifact` 双通过 → **原子 rename** 落位 + 合成 plugin.yaml。name 白名单 `[A-Za-z0-9_-]` 拒绝 `..`/路径穿越。`install --file` 走同流水线跳过下载（离线部署）。`PluginManager` 内部 Mutex 串行化 install/uninstall/enable/disable。 |
| Plugin 多注册表 | `plugins.registries` 列表（Taps 模型：官方 + 社区源），catalog 合并去重，插件名支持 `publisher/name` 限定。市场不可达明确报错不崩；`plugin update --refresh` 强制清缓存。 |
| Plugin 更新语义 | `plugin update` 显式触发（非自动），默认 **pin 当前版本**，`--latest`/`--channel beta` 才跨版本（防更新攻击）。`requires.easybot` 安装前校验兼容范围；主程序更新时 `check_plugin_compatibility`（`updater/precheck.rs`）阻止不兼容插件。 |
| Plugin 跨平台分发 | 插件是**独立可执行文件**，按 6 target triple 分别编译（产物名 `{name}-{triple}[.exe]`）。进程外模式下宿主与插件**无需同一 libc**——宿主即使全静态也能运行插件；Linux 两项仍建议 musl（自包含）；macOS `MACOSX_DEPLOYMENT_TARGET` ≤ 宿主；Windows 可选 `crt-static`。`plugin-publish.yml` 是**自包含**模板（只引用公开 action + 40 位 SHA 固定），copy 到插件仓库即用：6-target matrix + gitleaks 扫描 + sign + `easybot-plugin.json` + Release。 |
| Plugin 脚手架 | `easybot plugin new <name>` 生成独立可构建工程（`bin/src/plugin_scaffold.rs` + `plugin_scaffold_template.rs`），SDK git tag 依赖由编译时版本常量生成（`v{CARGO_PKG_VERSION}`），离线可用。模板含 `[patch]` 本地联调注释。脚手架产出形状由独立样例仓库 [`EasyIndie/easybot-hello-adapter`](https://github.com/EasyIndie/easybot-hello-adapter) 持续编译验证（教学样例，含插件开发指南）。 |
| Plugin 测试宿主 | SDK `testing` feature 提供 `PluginTestHost`（内存宿主）与 `ProcessPluginTestHost`（**进程外**宿主，真实 stdio 协议）；见 `crates/easybot-plugin-sdk/src/testing.rs`。传输可注入方法论：HTTP client 经构造器或 `init(config)` 注入，协议交互用 wiremock 替换。测试金字塔：单元 → PluginTestHost → ProcessPluginTestHost → wiremock → e2e。 |
| Plugin 命名规则 | 官方插件统一 **`easybot-xxx`** 前缀，且同一个名字贯穿仓库名 / `Cargo.toml [package].name` / bin 产物（可执行文件名，连字符保留；Windows 带 `.exe`）/ `plugin.yaml` name 与 `command` / `platform_name()` / 市场安装名。命名一经发布即对外稳定（`platform_name()` 参与会话 key 与路由）。社区插件不强前缀，用 `publisher/name` 限定。详见 `docs/16 plugin-guide.md`「命名规则」。官方入门样例 = 独立仓库 [`EasyIndie/easybot-hello-adapter`](https://github.com/EasyIndie/easybot-hello-adapter)（教学用，含插件开发指南，与主仓仅文档/链接互引）。 |
| Plugin 进程外架构 | 插件是**独立可执行文件**，宿主 spawn 子进程，经 stdin/stdout 逐行 JSON（`easybot-plugin-protocol`）通信：`handshake`（校验 `PROTOCOL_VERSION`）→ `init` → `connect` → 收发/事件回传 → `shutdown`。**不得再用 `dlopen`/cdylib**（官方 Linux 发行版是 musl 全静态二进制，无动态加载器，dlopen 必然失败）。收益：崩溃隔离（子进程退出 → `HealthStatus::Down` → 宿主重连/spawn）、静态宿主可用、无 FFI/跨堆分配器问题（旧「FFI 分配器契约」随架构废止）。**v1 只做崩溃隔离，不是安全沙箱**（无 seccomp/降权）。宿主侧 `plugin/ipc.rs`（`IpcPluginAdapter`）+ `plugin/loader.rs`（进程外扫描/验签/工厂）；插件侧 `easybot-plugin-sdk` 的 `run_plugin!`。 |

## 发布流程

收到"发布新版本"请求时直接按此固定流程执行（v0.0.41 验证；治理原则见 `docs/07 commercial-release.md`）：

1. **文档对齐**：CHANGELOG.md 在 `[Unreleased]` 下新增 `[0.0.X]` 条目（Keep a Changelog，中文）；README/CLAUDE/docs 与代码实现对齐。
2. **版本同步**：`Cargo.toml`（version）+ `Cargo.lock`（`cargo update --workspace`）+ `compose.quickstart.yml`（EASYBOT_IMAGE 注释）+ `crates/easybot-api/src/routes/update.rs`（`#[schema(example)]`）+ `crates/easybot-api/tests/routes.rs`（current_version）+ 两个快照（health + openapi 的 version/example）+ `deploy-kit/deploy.sh`（注释→**下一**版本）+ `docs/01 user-guide.md`（版本引用）+ `docs/other/windows-deployment.md`（版本要求）。
3. **前置构建**：`cargo build -p ipc-mock-plugin` + `cargo build --features "default,plugin-system"`（CLI 测试硬编码找 `target/debug/easybot`，且插件集成测试要求该二进制带 `plugin-system` —— 裸 `cargo build` 会把二进制重建成无插件版，导致 `cli::test_production_*` / `cli::test_plugin_cli_*` 失败）。`cargo clean` 后必做。
4. **预检**：`bash scripts/release-preflight.sh`。**禁止 `| tail`**（管道吞掉退出码）——用 `> /tmp/log 2>&1; echo EXIT_CODE=$?`。含 Actions 40 位 SHA 固定门禁。
5. **测试**：`cargo test --workspace --features "default,plugin-system" --locked` + `cargo fmt --all --check`。注意 APFS 磁盘空间：全量编译可打满共享容器，满盘表现为空输出 + exit 1，不是测试失败。
6. **提交**（3 个）：`docs: align documentation with current implementation` / `ci: pin <action> action to commit SHA` / `release: bump v0.0.X → v0.0.Y`。
7. **推送**：`git push origin main` + `git push origin v0.0.Y` 触发 `release.yml`（要求 Cargo.toml 版本==标签、CHANGELOG 有条目、标签时工作树干净）；推送后必须 `gh api` 确认 CI 通过，失败立即修复。注意 release.yml 已含容器门禁：新增 `container-preflight` 作业在 verify/交叉编译前用同一 Trivy 门禁本地构建并扫描发布镜像（坏基础镜像约 2 分钟整条流水线即红、昂贵作业不再启动），且 `create-release` 依赖 `docker` 作业——镜像构建/推送/扫描未全绿前不会发布 Release。

## Known Gaps

Full checklist: `docs/other/todo-list.md`. P4 deferred items:

| Gap | File | Description |
|---|---|---|
| RBAC（完整多用户/资源级） | `crates/easybot-core/src/auth/roles.rs` | 已落地内置角色模板（admin/operator/developer/viewer，`api_keys.role` schema v6）+ API/CLI/UI；完整 users/角色绑定/OIDC 暂缓 |
| TLS termination | `crates/easybot-api/src/server.rs` | 已支持内置 TLS（`server.tls.enabled` + certFile/keyFile，rustls/ALPN；e2e 测试）；ACME 不内建（由反代承担续期） |
| i18n（第五类收尾） | `bin/src/i18n.rs`、`crates/easybot-core/src/i18n.rs`、`docs/<locale>/` | 后端错误结构化 code+details、CLI `--lang`、适配器 bot 级 locale、文档分语言目录已落地；`--help` 静态帮助/日志仍未翻（有意） |

## 资源管理指南 (Resource Management)

长期运行稳定性依赖以下机制协同工作，修改相关代码时请保持这些模式的完整性：

### 已实现的资源保护

| 保护层 | 机制 | 文件 |
|---|---|---|
| SQLite WAL checkpoint | 后台任务按 TTL 间隔循环 `PRAGMA wal_checkpoint(TRUNCATE)` | `bin/src/main.rs` |
| SQLite TTL 数据保留 | `RetentionWorker` 每小时删除过期消息/会话 (默认: 消息90天, 会话365天) | `core/src/storage/retention.rs` |
| Session 内存清理 | `SessionManager::prune_expired()` 按 TTL 周期同步清理 DashMap | `core/src/session/manager.rs` |
| 事件总线 | tokio `broadcast` 有界通道 (cap 256)，慢消费者 Lagged 丢事件 | `core/src/bus/event_bus.rs` |
| WebSocket 上限 | Semaphore 最大 `max_clients` (默认1000)，发送超时 100ms，连续丢 50 事件断开 | `api/src/routes/ws.rs` |
| Webhook 并发 | Semaphore 上限 16 并发分发 | `core/src/webhook/mod.rs` |
| 速率限制 | IP 滑动窗口，Max 100,000 桶，5 分钟 LRU 清理 | `api/src/middleware/rate_limit.rs` |
| 环形日志 | `LogCollector` 固定 5000 条环形缓冲 | `api/src/log_collector.rs` |
| 插件子进程上限 | 内存 `RLIMIT_AS` 512MB（Unix）/ stdout 单行 8MB / 事件 6000 条·min⁻¹ / 退出等待 5s | `core/src/plugin/ipc.rs` |
| 适配器缓存 | 统一 `BoundedCache`（容量 + 可选 TTL，按插入顺序淘汰） | `crates/easybot-adapter-kit/src/cache.rs` |
| Prometheus 指标 | 固定标签集，路径归一化防标签爆炸 | `api/src/metrics.rs` |
| 适配器重连 | 指数退避 5s→300s，最多 20 次封顶 | `core/src/adapter/manager.rs` |
| 适配器缓存上限 | QQ 10K / Telegram 5K / Discord 5K / 飞书 30s TTL | 各 adapter crate |

### 新增功能时需注意

- **新适配器请基于 `easybot-adapter-kit`** — `BoundedCache`（有界缓存）/ `http::client`（统一超时+UA）/ `http::transport_error`（网络错误包 `Transient`）/ `RetryTracker`（重连计数），并用 `conformance::run_all()` 替代手写生命周期测试（init 幂等、disconnect 幂等、健康语义、状态摘要一致性）。详见 `crates/easybot-adapter-kit/src/lib.rs`。
- **所有适配器缓存必须有大小上限或 TTL 淘汰** — 首选 `easybot_adapter_kit::BoundedCache`；历史代码参考 `CHAT_TYPE_CACHE_LIMIT` / `ADMIN_CACHE_LIMIT` / `GUILD_CACHE_LIMIT` 模式
- **所有 tokio::spawn 循环必须考虑并发上限** — 使用 `Semaphore` 或 `JoinSet`
- **SQLite 清理后需配合 WAL checkpoint** — 避免 WAL 文件无限增长
- **内存 Session 清理必须匹配数据库 TTL** — `SessionManager::prune_expired()` 调用周期需与 `RetentionWorker` 一致
