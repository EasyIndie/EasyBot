<h1 align="center">
  <br>
  <img src="assets/EasyBot-Rounded.png" alt="EasyBot Logo" width="200">
  <br>
  EasyBot
  <br>
</h1>

<p align="center">
  <strong>IM Gateway — 统一多平台即时消息网关</strong>
</p>

<p align="center">
  <a href="https://www.rust-lang.org/"><img src="https://img.shields.io/badge/Rust-1.94+-de5c43?logo=rust" alt="Rust"></a>
  <a href="./LICENSE"><img src="https://img.shields.io/badge/license-GPLv3-blue" alt="License"></a>
  <a href="#"><img src="https://img.shields.io/badge/Platform-Telegram%20|%20Discord%20|%20%E9%A3%9E%E4%B9%A6%20|%20QQ%20|%20%E5%BE%AE%E4%BF%A1-green" alt="Platforms"></a>
</p>

## 📖 项目简介

**EasyBot** 是一个轻量、高性能的 **IM Gateway**（即时消息网关）服务，使用 Rust 编写。

它连接多个即时通讯平台（Telegram、Discord、飞书、QQ、微信），将不同平台的 API 差异封装在统一的 **`PlatformAdapter`** trait 背后，对外暴露一致的 **REST API** + **WebSocket** 接口。

**一句话：一个网关，连接所有 IM 平台。** 无论你用的是哪个聊天软件，通过 EasyBot 都能用同一套 API 收发消息。

### 核心特性

- 🔌 **五平台支持** — Telegram、Discord、飞书/Lark、QQ、个人微信
- 🧩 **插件系统** — 第三方平台支持打包为独立可执行文件（进程外 + ed25519 签名），无需重编译主程序
- 🔄 **双向通信** — REST API 发送消息 + WebSocket 实时接收消息推送
- 🔐 **API 密钥认证** — 基于 Argon2 的安全认证机制
- 📦 **多存储后端** — SQLite（默认）/ PostgreSQL
- ⚡ **高性能异步** — tokio + axum 栈，全异步非阻塞
- 🐳 **Docker 就绪** — 多阶段构建，一行命令部署
- 📊 **可观测性** — Prometheus 指标、结构化日志、健康检查
- 📈 **调用方计量** — 按 API Key ID 统计请求与错误，提供最小权限监控凭据和默认告警
- 🎚️ **套餐配额** — 每个 API Key 可配置独立滑动窗口配额，返回标准限流响应头
- 🧾 **审计账本** — 关键管理操作持久化为可查询的哈希链，支持完整性验证
- 🔏 **可验证发布** — 平台签名、SPDX SBOM、SHA-256 清单及 Sigstore/SLSA 来源证明
- 🛡️ **资源管理** — 自动 TTL 清理、WAL checkpoint、有界通道、实例缓存上限，长期运行不泄漏
- 💾 **灾难恢复** — SQLite/PostgreSQL 备份、校验与恢复工具，SQLite 在线一致性快照
- 🏷️ **会话显示名** — 平台无法可靠命名的会话可由操作者通过 `PUT /sessions/{key}` 自定义显示名（`custom_name`）；QQ 自动解析群成员昵称、飞书私聊以对端用户名命名，减少回退显示
- 🔘 **回调应答** — 统一的 `POST /callbacks/answer` 应答内联键盘回调
- 🌐 **界面中英文** — 管理后台与文档页支持中文/英文（顶栏切换，或 `?lang=en-US`）；新增语言只需放一个 JSON 目录（见 `docs/21 i18n.md`）

---

## 📖 术语

- **平台（transport）**：Telegram / Discord / 飞书 / QQ / 微信 —— 指「哪种 IM」。
- **bot 实例**：`bots.yaml` 里的一条记录（`platform` + 唯一小写 `id`），会话/消息/授权/指标都按实例隔离。
- 代码与少数契约里仍会出现 `adapter` 字样（`PlatformAdapter` trait、`easybot-adapter-*` crate、
  `/api/v1/adapters/...`、`adapters.total` 字段、`adapter.*` 事件名）—— 那是**内部实现名与历史契约**，
  产品界面统一叫「平台」和「bot」。

## 🏗 架构设计

```
                                External Clients (REST / WebSocket)
                                      ↕
┌───────────────── API Layer (easybot-api) ─────────────────┐
│  axum HTTP server · REST routes · WebSocket event push    │
│  ApiError · Prometheus metrics · Rate Limiting · OpenAPI  │
└─────────────────────────┬─────────────────────────────────┘
                          ↕
┌────────────── Core Logic (easybot-core) ─────────────────┐
│  EventBus        SessionManager    AdapterManager        │
│  (broadcast)     (DashMap store)   (registry + lifecycle)│
│  ApiKeyManager   ConfigLoader      DeliveryRouter        │
│  Storage         Webhook           PluginLoader          │
└─────────────────────────┬─────────────────────────────────┘
                          ↕
┌─────────── Adapter Layer (easybot-adapter-*) ────────────┐
│  Telegram  │  Discord  │  飞书  │  QQ  │  微信          │
│  (每个平台实现 PlatformAdapter trait)                       │
└─────────────────────────────────────────────────────────┘
```

### 三层架构

| 层 | Crate | 职责 |
|----|-------|------|
| **API 层** | `easybot-api` | axum HTTP 服务器、REST 路由、WebSocket 推送、Prometheus 指标、速率限制、OpenAPI 文档 |
| **核心层** | `easybot-core` | 事件总线、会话管理、bot 实例管理、API 鉴权、配置加载、存储（SQLite/PostgreSQL）、插件加载 |
| **平台层** | `easybot-adapter-*` | 各平台 SDK 封装，每个平台一个 crate（目录名保留 `-adapter-`），通过 `PlatformAdapter` trait 接入 |

---

## 🔌 支持平台

| 平台 | Crate | 连接方式 | 状态 |
|------|-------|---------|------|
| <img src="https://img.shields.io/badge/Telegram-2CA5E0?logo=telegram" height="20"> | `easybot-adapter-telegram` | Bot API (getUpdates 长轮询) | ✅ 已验证 |
| <img src="https://img.shields.io/badge/Discord-5865F2?logo=discord" height="20"> | `easybot-adapter-discord` | Gateway WebSocket | ✅ 已验证 |
| <img src="https://img.shields.io/badge/%E9%A3%9E%E4%B9%A6-3370FF?logo=feishu" height="20"> | `easybot-adapter-feishu` | REST API + WebSocket 事件订阅 | ✅ 已验证 |
| <img src="https://img.shields.io/badge/QQ-1E80FF?logo=tencentqq" height="20"> | `easybot-adapter-qq` | 统一 QQBot 鉴权 + Gateway WebSocket | ✅ 已验证 |
| <img src="https://img.shields.io/badge/%E5%BE%AE%E4%BF%A1-07C160?logo=wechat" height="20"> | `easybot-adapter-wechat` | iLink Bot API 长轮询 | ✅ 已验证 |

> 各平台能力差异（群聊/频道、消息类型、重连机制）见[平台能力矩阵](docs/03%20platform-capabilities.md)。

---

## 🚀 快速开始

### 前置条件

- Rust 1.94+
- Protobuf 编译器（用于飞书 SDK 编译）

```bash
# macOS
brew install protobuf

# Ubuntu / Debian
sudo apt-get install protobuf-compiler

# Arch Linux
sudo pacman -S protobuf
```

### 从源码构建

```bash
# 克隆项目
git clone https://github.com/EasyIndie/EasyBot.git
cd easybot

# 默认构建（包含全部 5 个平台支持）
cargo build

# 仅编译指定平台支持（可节省编译时间）
cargo build --no-default-features --features "adapter-telegram,adapter-discord"

# 全量构建 + 插件系统
cargo build --features "default,plugin-system"

# 启动服务
cargo run -- --debug

# 商用部署必须启用生产配置门禁
cargo run --release -- --production
```

### 初始化配置

```bash
# 初始化配置目录（自动创建 gateway.yaml + .env）
cargo run -- --init --dir ~/.easybot

# 编辑 .env，取消注释并填入你要启用的平台令牌
vim ~/.easybot/.env

# 启动 — 读取 bots.yaml 启动其中定义的 bot 实例（没有则按已设凭据做一次性 bootstrap）
cargo run -- --debug
```

> 💡 **bot 定义在 `bots.yaml`**（v0.0.48 起）：管理后台「Bots」页可直接增删改并立即生效；
> `.env` 只放**密钥**，`bots.yaml` 用 `${VAR}` 引用（不再"设了变量就自动启用"）。
> 升级旧部署：`easybot bots import` → 删除 `gateway.yaml` 的 `adapters:` → 重启。

生产模式会拒绝弱管理密码、未确认的反向代理部署、伪应用 TLS、开发 CORS、关闭限流、原始 payload 透传和非 HTTPS Webhook。EasyBot 当前监听器仅支持 HTTP，必须置于可信 TLS 反向代理后的私网。完整上线要求见[商用上线门禁](docs/05%20commercial-readiness.md)。

> 🏢 **商用运营**（仅当你以付费/多租户方式运营时）还需要：隐私与数据主体请求[操作手册](docs/06%20privacy-and-data-rights.md)、[商用发布与供应链验证](docs/07%20commercial-release.md)、[支付集成](docs/09%20billing-integration.md)、[消息幂等与重试](docs/10%20message-idempotency.md)。普通网关使用无需阅读这些。

### Docker 部署（使用已发布镜像）

预编译镜像发布在 GitHub Container Registry，支持 amd64 / arm64 多架构：

```bash
# 拉取镜像
docker pull ghcr.io/easyindie/easybot:latest

# 运行（首启按检测到的令牌自动生成 bots.yaml；之后用 Bots 页或 easybot bots add 管理）
docker run -d --name easybot \
  -p 127.0.0.1:8080:8080 \
  -v easybot-data:/var/lib/easybot \
  -e EASYBOT_HOME=/var/lib/easybot \
  -e EASYBOT_ALLOW_PLAINTEXT=true \
  -e EASYBOT_ADMIN_PASSWORD='替换为强密码' \
  -e TELEGRAM_BOT_TOKEN='你的Telegram令牌' \
  -e TZ=Asia/Shanghai \
  --log-driver json-file --log-opt max-size=50m --log-opt max-file=3 \
  ghcr.io/easyindie/easybot:latest

# 查看状态
curl http://127.0.0.1:8080/api/v1/live
```

> 💡 管理后台：`http://127.0.0.1:8080/admin`。其他平台令牌（`DISCORD_BOT_TOKEN` / `FEISHU_APP_ID`+`FEISHU_APP_SECRET` / `QQ_APP_ID`+`QQ_CLIENT_SECRET` / 微信扫码）见[用户手册](docs/01%20user-guide.md)。
> ⚠️ `EASYBOT_ALLOW_PLAINTEXT=true` 是发布镜像的硬性启动要求：应用监听器仅支持 HTTP，必须置于可信 TLS 反向代理后或受信主机上。
> 📝 `-e TZ=`：镜像内置 `tzdata`，设置后容器时间与日志时间戳按该时区（RFC3339 带偏移）；不设则为 UTC。
> 🗑 `--log-opt max-size/max-file`：Docker `json-file` 驱动**默认不轮转**，不设会无限增长把盘写满。长期运行请务必设置，或用 `logging.output: "file"` 走应用自带的按大小轮转（见[用户手册 §4.7](docs/01%20user-guide.md)）。

### Docker Compose 部署（使用已发布镜像）

```bash
# 复制环境变量模板并填入令牌（密钥）；bot 定义在 bots.yaml
cp .env.example .env && vim .env

# 一键启动（基于已发布镜像，无需构建）
docker compose -f compose.quickstart.yml up -d

# 查看状态
curl http://127.0.0.1:8080/api/v1/live
```

### 从源码构建（开发者）

```bash
# 构建镜像
docker build -t easybot .

# 运行（首启自动生成 bots.yaml；推荐用 `easybot bots add` 或 Bots 页管理 bot）
docker run -p 127.0.0.1:8080:8080 \
  -e EASYBOT_ALLOW_PLAINTEXT=true \
  -e TELEGRAM_BOT_TOKEN="your_token_here" \
  easybot

# 或使用仓库内的开发编排（从源码构建 + 可选 PostgreSQL / Prometheus 监控）
docker compose up -d
docker compose --profile postgres --profile monitoring up -d
```

---

## ⚙️ 配置

### 配置目录结构

```
~/.easybot/
├── gateway.yaml              # 基础配置（版本控制，一般无需修改）
├── gateway.local.yaml        # 本地覆盖配置（可选，高级用途）
├── .env                      # 令牌文件（chmod 600；也可用 secrets/*.token + tokenFile）
├── data/
│   ├── gateway.db            # SQLite 数据库（自动创建）
│   └── media_cache/          # 媒体文件缓存
├── logs/                     # 日志文件
├── plugins/                  # 第三方平台插件
├── certs/                    # TLS 证书（可选）
└── secrets/                  # 密钥存储（可选，chmod 600）
```

### 配置优先级

1. 命令行参数：`--dir` > `EASYBOT_HOME` 环境变量 > 平台标准目录
2. 环境变量优先级：`export` / Docker `environment:` > `.env` 文件
3. 配置合并：`gateway.local.yaml` 覆盖 `gateway.yaml`
4. 环境变量替换：配置支持 `${VAR_NAME}` 语法

### 核心配置示例

```yaml
# gateway.yaml — 默认配置，一般无需修改
server:
  host: "127.0.0.1"        # 监听地址
  port: 8080               # 监听端口
  tls:
    enabled: false          # TLS 默认关闭（生产环境推荐反向代理）

api:
  basePath: "/api/v1"
  websocket:
    enabled: true            # 启用 WebSocket
    maxClients: 1000         # 最大连接数
    heartbeatIntervalSecs: 30  # 心跳间隔（秒）
  # rateLimit:
  #   enabled: true          # 速率限制（默认开启）
  #   requestsPerMinute: 60 # 每分钟最大请求数
  #   burstSize: 10         # 突发峰值

storage:
  storageType: "sqlite"       # sqlite / postgres

logging:
  level: "info"             # debug / info / warn / error
  format: "text"            # text / json
  output: "stdout"          # stdout / file（file 走应用内按大小轮转）
  timezone: "local"         # local 跟随 TZ（RFC3339 带偏移）/ utc
```

```bash
# .env — 只放密钥；bot 定义在 bots.yaml（${VAR} 引用）
TELEGRAM_BOT_TOKEN=123456:ABC-DEF...
DISCORD_BOT_TOKEN=your_token
FEISHU_APP_ID=cli_xxx
FEISHU_APP_SECRET=your_secret
QQ_APP_ID=your_app_id
QQ_CLIENT_SECRET=your_secret
# WECHAT_BOT_TOKEN 已废弃（个人微信仅支持扫码登录，无需环境变量）
```

> 各平台所需的环境变量参见 `.env.example`。高级用户可通过 `gateway.local.yaml` 覆盖默认值或显式禁用某平台。

---

## 📡 API 参考

所有 API 路径以 `/api/v1` 为前缀。请求需携带 `Authorization: Bearer <api-key>` 头。

| 路径 | 方法 | 说明 |
|------|------|------|
| `/admin/login` | POST | 管理后台登录（返回临时管理会话 key） |
| `/admin/password` | POST | 修改管理员密码（Argon2id 落 `secrets/admin_password.hash`，旧会话全部失效） |
| `/health` | GET | 健康检查（已连接实例数、会话数） |
| `/bots` | GET | bot 实例列表（配置 + 运行状态，分页 / `?platform=`） |
| `/bots/platforms` | GET | 已注册的平台类型（新建 bot 的下拉数据源） |
| `/bots/{id}` | GET/PATCH/DELETE | 单个实例：读取 / 修改 / 删除 |
| `/bots/{id}/start`、`/bots/{id}/stop` | POST | 启停实例 |
| `/bots/{id}/repair` | POST | 重读配置并重新连接 |
| `/bots/{id}/login` | GET | 扫码登录进度（微信；含服务端渲染的二维码 SVG） |
| `/bots/cleanup` | POST | 清理已停用 / 缺凭据的实例（默认 dry-run 预览） |
| `/adapters/{platform}/start`、`/adapters/{platform}/stop` | POST | 按平台类型启停（脚本/诊断用） |
| `/adapters/{platform}/status` | GET | 平台运行时状态（脚本/诊断用） |
| `/messages/send` | POST | 发送消息（`target: "<bot_id>:<chatId>"`；单实例时 bot_id 与平台名相同） |
| `/messages/batch-send` | POST | 批量发送 |
| `/messages/{message_id}` | PUT | 编辑消息 |
| `/messages/{message_id}` | DELETE | 删除消息 |
| `/messages` | GET | 消息历史（支持 `?platform=` 过滤） |
| `/callbacks/answer` | POST | 应答内联键盘回调 |
| `/sessions` | GET | 活跃会话列表 |
| `/sessions/{key}` | GET | 会话详情 |
| `/sessions/{key}` | PUT | 重命名会话（自定义显示名 `custom_name`） |
| `/sessions/{key}/export` | GET | 导出会话数据 |
| `/sessions/{key}` | DELETE | 删除会话 |
| `/chats/{platform}` | GET | 获取平台聊天列表 |
| `/chats/{platform}/{chat_id}` | GET | 获取聊天详情 |
| `/config` | GET | 获取当前配置 |
| `/config` | PUT | 变更配置（返回 409，需审阅后重启生效） |
| `/ws` | GET | WebSocket 实时事件流（连接后发送 `{"token":"..."}` 认证） |
| `/metrics` | GET | Prometheus 指标 |
| `/system` | GET | 系统信息（CPU、内存） |
| `/system/update-check` | GET | 检查可用更新 |
| `/logs` | GET | 实时日志流（环形缓冲 5000 条） |
| `/api-keys/types` | GET | 查看 API Key 类型 |
| `/api-keys/{id}` | DELETE | 吊销 API Key |
| `/api-keys/{id}/purge` | DELETE | 彻底删除 API Key |
| `/plugins` | GET | 已安装插件（含加载失败清单与原因） |
| `/plugins/catalog` | GET | 插件市场目录（`?query=`，5 分钟缓存） |
| `/plugins/install` | POST | 安装插件（落位后**立即**加载并注册平台） |
| `/plugins/{name}` | DELETE | 卸载插件 |
| `/plugins/{name}/enable`、`/plugins/{name}/disable` | POST | 启停插件（立即生效） |
| `/swagger` | GET | 说明页：API 文档在管理后台「API 文档」页（Swagger UI 与 nonce-CSP 不兼容，已下线） |
| `/openapi.json` | GET | OpenAPI 3.1 JSON schema |

### WebSocket 事件

WebSocket 端点为**JSON 帧认证**：连接成功后发送认证帧，无需 HTTP `Authorization` 头（部分 WebSocket 客户端不支持自定义 HTTP 头）。

```json
{"token": "your-api-key"}
```

认证成功后，会收到实时事件推送，格式如下：

```json
{"type": "event", "event": "message.inbound", "data": {"platform": "telegram", "text": "hello", ...}, "seq": 1, "timestamp": ...}
{"type": "event", "event": "adapter.connected", "data": {"platform": "telegram", ...}, "seq": 2, "timestamp": ...}
{"type": "event", "event": "adapter.disconnected", "data": {"platform": "discord", ...}, "seq": 3, "timestamp": ...}
```

---

## 🧩 插件系统

EasyBot 支持第三方 IM 平台插件：插件编译为**独立可执行文件**，宿主以子进程方式启动，双方通过 stdin/stdout 逐行 JSON（`easybot-plugin-protocol`）通信。**不使用 `dlopen`** —— 官方 Linux 发行版是 musl 全静态二进制，没有动态加载器。好处是插件崩溃不会拖垮宿主，且插件无需与宿主同 libc。

```rust
// 插件开发者只需依赖 easybot-plugin-sdk 并实现 PlatformAdapter trait
use easybot_plugin_sdk::*;

struct MyAdapter;

#[async_trait]
impl PlatformAdapter for MyAdapter {
    fn platform_name(&self) -> &str { "my-platform" }
    async fn send(&self, params: SendTextParams) -> Result<SendResult, GatewayError> {
        // 实现消息发送逻辑
    }
    // ...
}
```

插件生态要点（v0.0.53+ 新模板，样例仓库 [`EasyIndie/easybot-hello-adapter`](https://github.com/EasyIndie/easybot-hello-adapter)）：

- **发布门禁**：`tests/conformance.rs`（`easybot-adapter-kit::conformance`）+ `targets.json`（平台矩阵单一真值，默认 6 target 可裁剪）
- **协议与能力**：协议 v2 区间/能力协商、能力三轴证据（Declared / Conformance / Runtime）
- **信任**：发布者多钥/轮换双重证明/撤销防回滚；`plugin revoke|rotate|revocations-import`
- **分发**：6 平台产物 + 全平台离线 `{name}-{version}-bundle.zip`（`plugin pack` / `install --file`）、`plugin check-update`
- **声明式规则包**：`plugins/rules/<pack>/rules/*.yaml`（Guard/Transform/Observe；官方规则示例插件独立仓库 [`EasyIndie/easybot-hello-rules`](https://github.com/EasyIndie/easybot-hello-rules)，单场景示例见 `examples/rules/scenarios/`），API `/api/v1/rules*`

详见 [插件快速上手](docs/15 plugin-quickstart.md)、[插件开发完整指南](docs/16 plugin-guide.md) 与 [插件方法论](docs/17 plugin-methodology.md)。

---

## 📦 项目结构

```
easybot/
├── bin/                          # 二进制入口
│   └── src/main.rs              # CLI 参数、组件组装、信号处理
├── crates/
│   ├── easybot-core/            # 核心库
│   │   ├── src/adapter/         # 实例管理（manager, registry；目录名为历史命名）
│   │   ├── src/auth/            # API 密钥认证（Argon2）
│   │   ├── src/bus/             # 事件总线（tokio broadcast）
│   │   ├── src/config/          # 配置加载（YAML + 环境变量）
│   │   ├── src/plugin/          # 插件系统（进程外子进程 + 签名/信任）
│   │   ├── src/session/         # 会话管理
│   │   ├── src/storage/         # 存储（SQLite / PostgreSQL）
│   │   ├── src/types/           # 核心数据模型
│   │   └── src/webhook/         # Webhook 支持
│   ├── easybot-api/             # API 层
│   │   ├── src/server.rs        # 服务器组装（路由注册、中间件）
│   │   ├── src/lib.rs           # AppState 定义
│   │   ├── src/routes/          # 路由处理（含 WebSocket）
│   │   ├── src/middleware/       # 中间件（rate_limit）
│   │   ├── src/response.rs      # 统一响应格式
│   │   ├── src/metrics.rs       # Prometheus 指标
│   │   └── src/openapi.rs       # OpenAPI 文档定义
│   ├── easybot-adapter-telegram/ # Telegram 平台实现
│   ├── easybot-adapter-discord/  # Discord 平台实现
│   ├── easybot-adapter-feishu/   # 飞书平台实现
│   ├── easybot-adapter-qq/       # QQ 平台实现
│   ├── easybot-adapter-wechat/   # 微信平台实现
│   ├── easybot-adapter-kit/      # 平台实现共享骨架（缓存/HTTP/重试/媒体/conformance）
│   └── easybot-plugin-sdk/      # 插件 SDK
├── tests/
│   ├── integration/              # 集成测试
│   ├── e2e/                      # 端到端测试
│   ├── plugins/                  # 进程外插件测试宿主（ipc-mock-plugin）
│   └── fixtures/                 # 共享测试 fixture
├── docs/                        # 文档
├── scripts/                     # 工具脚本
├── Dockerfile                   # Docker 多阶段构建
├── docker-compose.yml           # Docker Compose 部署
├── prometheus.yml               # Prometheus 配置
└── gateway.yaml                 # 默认配置
```

---

## 🛠 开发指南

### 构建选项

```bash
# 默认构建（包含全部 5 个平台支持）
cargo build

# 指定平台子集（可节省编译时间）
cargo build --no-default-features --features "adapter-telegram,adapter-discord"

# 全量构建 + 插件系统
cargo build --features "default,plugin-system"

# 最小构建（不含任何内置平台支持）
cargo build --no-default-features

# Release 构建
cargo build --release
```

### 运行测试

```bash
# 全部测试
cargo test --workspace --features "default,plugin-system"

# 指定 crate 测试
cargo test -p easybot-core
cargo test -p easybot-api

# 集成测试（需要先编译进程外插件测试宿主）
cargo build -p ipc-mock-plugin && cargo test -p integration-tests

# 配置/环境相关测试
cargo test -p easybot-core config::tests
```

端到端验收（需要已安装的插件 / 已启动的网关）：

```bash
bash scripts/test-hello-plugin.sh   # hello 样例 13 项冒烟（无需凭据）
bash scripts/testenv.sh web         # 管理后台全功能验收（DOM 契约 + OpenAPI 双向比对 + UI 流程）
bash scripts/check-secrets.sh --all # 推送/发版前的凭据泄漏扫描（只输出位置，不输出内容）
```

测试环境的目录布局、全部环境变量、子命令副作用、凭据形态与凭据包格式见
[测试环境（testenv）配置参考](docs/20%20test-environment.md)；逐步操作见
[测试环境 SOP](docs/other/test-env-sop.md)。

开发反馈分层、性能基线与安全磁盘清理见
[开发与 CI 性能指南](docs/other/development-performance.md)。常用入口：

```bash
make diagnostics                         # 只读环境/磁盘报告
make benchmark                           # 热缓存基线
make ci-history                          # 最近 PR CI 的 P50/P95
make check-package PACKAGE=easybot-core  # 单包快速检查
make disk                                # 清理预览，不删除
```

### 代码规范

```bash
# Lint 检查
cargo clippy --all-targets --features "default,plugin-system"

# 格式化
cargo fmt
```

### 实例生命周期（内部实现名为 adapter）

```
init(config) → connect() → send()/send_media()/... → disconnect()
    ↓              ↓
 Created → Starting → Connecting → Connected → Reconnecting → Failed → Stopped
```

### 实现路线图

| 阶段 | 范围 | 状态 |
|------|------|------|
| **P1 MVP** | 核心类型、PlatformAdapter trait、Telegram 平台、REST API、配置加载、跨平台路径 | ✅ 完成 |
| **P2 双向通信** | 事件总线、WebSocket 推送、Webhooks、入站消息处理、会话持久化、消息编辑/删除、实例生命周期事件 | ✅ 完成 |
| **P3 多平台** | Telegram ✅、Discord ✅（含 send_interactive + list_chats）、**飞书/Lark** ✅、**QQ** ✅（含 send_interactive + list_chats）、**个人微信** ✅（iLink Bot API 已验证；edit/delete/send_interactive/list_chats 平台不支持）— 五平台全部完成 | ✅ 完成 |
| **P4 生产就绪** | API 密钥认证（Argon2）、速率限制、优雅关闭、PostgreSQL、Prometheus、Docker、TTL 保留、健康监控 + 自动重连、send_draft 流式传输、健康运行时间 | ✅ 95% |
| **P5 插件系统** | 插件 SDK、进程外加载（stdio JSON 协议）、插件注册、加载器测试、开发者文档 | ✅ 完成 |

> **P4 说明**: API Key 已支持细粒度权限；配置变更需审阅后重启生效（PUT /config 返回 409，见上表）；TLS 推荐由反向代理终止。`--production` 会强制检查生产安全配置。当前尚未提供进程内多租户隔离，多客户部署需使用独立实例和数据库。

---

## 🐳 部署

### 生产部署注意事项

1. **密钥管理** — 使用环境变量或 `.env` 注入 API Token，切勿硬编码
2. **数据库** — 生产环境推荐使用 PostgreSQL（`docker compose --profile postgres up -d`）
3. **TLS** — 配置网关 TLS 或使用反向代理（Nginx / Caddy）
4. **监控** — 启用 Prometheus 指标采集，配合 Grafana 可视化
5. **日志** — 使用 JSON 格式输出，方便日志系统采集
6. **资源限制** — Docker 部署时设置 CPU/内存限制

---

## 📄 许可证

本项目采用 **GNU General Public License v3.0**。详见 [LICENSE](./LICENSE) 文件。

### GPLv3 核心要求

- 你可以自由使用、修改、分发本软件
- 如果分发修改后的版本，**必须开源**并以 GPLv3 许可
- 如果以商业方式分发（包括 SaaS），需提供源码访问
- 保留版权声明和许可声明

---

## 🌟 致谢

- [tokio](https://tokio.rs) — 异步运行时
- [axum](https://github.com/tokio-rs/axum) — Web 框架
- 各 IM 平台官方 Bot API / SDK
- 所有贡献者 ❤️
