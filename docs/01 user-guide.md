# EasyBot 用户手册

**统一多平台即时消息网关** — 一套 API 连接所有 IM 平台。

---

## 1. 产品概述

### 1.1 这是什么？

**EasyBot** 是一个轻量、高性能的即时消息网关服务。它将多个 IM 平台的 API 差异封装在统一的接口背后，只需学习**一套 API**，即可向 Telegram、Discord、飞书、QQ 和微信收发消息。

```
                    ┌──────────────────────────────────┐
                    │        Your App / Service        │
                    │        (REST / WS Client)        │
                    └───────────────┬──────────────────┘
                                    │                   
                                    ↕                   
                                    │                   
                    ┌──────────────────────────────────┐
                    │         EasyBot Gateway          │
                    │  Unified API → Core → Adapters   │
                    └─────┬─────┬─────┬─────┬─────┬────┘
                          │     │     │     │     │     
                          ↕     ↕     ↕     ↕     ↕     
                     Telegram Discord  Lark  QQ  WeChat 
```

> **术语**：本文与界面里的「**平台**」指 transport 类型（Telegram / Discord / 飞书 / QQ / 微信），
> 「**bot 实例**」指 `bots.yaml` 里的一条记录（`platform` + 唯一的 `id`）。
> 少数地方仍会出现 `adapters` 字样（`/api/v1/adapters/...` 接口路径、`adapters.total` 字段、
> `adapter.*` 事件名、`easybot-adapter-*` crate 名）—— 这些是**对外契约/代码标识**，为兼容而保留。

### 1.2 核心能力

| 能力 | 说明 |
|------|------|
| **消息收发** | REST API 发送 + WebSocket 实时接收，支持文本/图片/文件/交互消息 |
| **消息管理** | 编辑、删除已发送消息（平台支持范围内） |
| **批量发送** | 一次请求向多个平台/会话发送相同消息 |
| **会话管理** | 自动追踪跨平台会话，统一管理 |
| **平台热插拔** | 运行时启停任意平台的 bot 实例，不影响其他平台 |
| **插件扩展** | 第三方平台支持打包为**独立可执行文件**（进程外，stdio JSON 协议），无需重编译主程序 |
| **插件市场** | GitHub Releases 分发 + ed25519 签名校验 + 多注册表 + 信任管理（`easybot plugin ...`） |

### 1.3 适用场景

- **统一机器人后台** — 一个机器人同时服务 Telegram、Discord、QQ 用户
- **消息广播** — 运营公告一次发送到所有平台
- **消息桥接** — 跨平台消息转发（例如 QQ 群 ↔ Discord 频道）
- **数据分析** — 集中采集多平台消息数据
- **SaaS 集成** — 为 SaaS 产品添加多平台 IM 通知能力

---

## 2. 快速入门：5 分钟上手

### 2.1 前置条件

- [Docker](https://docs.docker.com/get-docker/) + [Docker Compose](https://docs.docker.com/compose/install/)（推荐）
- 或从 [GitHub Releases](https://github.com/EasyIndie/EasyBot/releases) 下载预编译二进制
- 或 [Rust 工具链](https://rustup.rs/) 1.94+（源码构建）
- 一个 Telegram 账号

### 2.2 创建 Telegram Bot

1. 在 Telegram 搜索 [@BotFather](https://t.me/BotFather)，发送 `/newbot`
2. 按提示设置 bot 名称和用户名
3. BotFather 返回 HTTP API Token，格式如 `123456:ABC-DEF1234ghIkl-zyx57W2v1u123ew11`
4. **保存此 Token**

### 2.3 启动 EasyBot

```bash
# 克隆项目
git clone https://github.com/EasyIndie/EasyBot.git
cd EasyBot

# 复制环境变量模板
cp .env.example .env

# 编辑 .env，填入 Telegram Token
vim .env

# 启动
docker compose up -d

# 验证运行状态
curl http://localhost:8080/api/v1/health
```

成功响应示例：

```json
{
  "status": "healthy",
  "version": "0.0.57",
  "uptime": 12,
  "adapters": { "total": 1, "connected": 1 },
  "sessions": { "active": 0 }
}
```

### 2.4 发送第一条消息

```bash
# 先登录管理后台创建业务 API Key，并将只显示一次的明文放入环境变量
API_KEY='eb_...'

# 发送消息
curl -X POST http://localhost:8080/api/v1/messages/send \
  -H "Authorization: Bearer $API_KEY" \
  -H "Content-Type: application/json" \
  -d '{
    "target": "telegram:123456789",
    "text": "🎉 Hello from EasyBot!"
  }'
```

> 💡 **获取 Telegram 用户 ID：** 给 Bot 发一条消息，访问 `https://api.telegram.org/bot<你的Token>/getUpdates`，在返回 JSON 中找 `from.id`。

---

## 3. 安装指南

### 3.1 从 GitHub Container Registry 部署（推荐，无需构建）

预编译的多架构镜像（amd64 / arm64）发布在 `ghcr.io/easyindie/easybot`，Tag 约定：`latest`、`vX.Y.Z`、`X.Y`。

#### 方式一：docker run

```bash
docker pull ghcr.io/easyindie/easybot:latest

docker run -d --name easybot \
  -p 127.0.0.1:8080:8080 \
  -v easybot-data:/var/lib/easybot \
  -e EASYBOT_HOME=/var/lib/easybot \
  -e EASYBOT_ALLOW_PLAINTEXT=true \
  -e EASYBOT_ADMIN_PASSWORD='替换为强密码' \
  -e TELEGRAM_BOT_TOKEN='你的Telegram令牌' \
  -e TZ=Asia/Shanghai \
  ghcr.io/easyindie/easybot:latest

curl http://127.0.0.1:8080/api/v1/live
```

> **`-e TZ=Asia/Shanghai`：** 镜像已内置 `tzdata`，设置后容器内 `date`、日志时间戳都按该时区（RFC3339 带 `+08:00` 偏移）；不设置则为 UTC。日志时间戳的基准由 `logging.timezone` 控制（默认 `local`，即跟随 `TZ`；设 `utc` 可回到 `Z` 结尾）。

#### 方式二：docker compose（quickstart）

```bash
# 克隆仓库（或仅获取 compose.quickstart.yml）后：
cp .env.example .env
vim .env                                    # 填入令牌
docker compose -f compose.quickstart.yml up -d
curl http://127.0.0.1:8080/api/v1/live
```

> **关于 TLS：** 默认由可信 TLS 反向代理终止（Caddy/nginx），此时 release 构建要求显式 `EASYBOT_ALLOW_PLAINTEXT=true` 确认仅私网 HTTP 跳转。也可配置**内置 TLS**（`server.tls.enabled: true` + `certFile`/`keyFile`，PEM 证书链 + 私钥），此时应用直接监听 HTTPS（ALPN h2/http1.1），无需 `EASYBOT_ALLOW_PLAINTEXT`。镜像内置配置绑定容器内 `0.0.0.0`（`deploy/gateway.container.yaml`），宿主机侧 `-p` 请映射到 `127.0.0.1` 或置于防火墙后。
> **数据持久化：** `-v easybot_data:/var/lib/easybot` 保存 SQLite 数据库与日志。令牌只需设置要启用的平台，未设令牌的平台自动跳过。
> **生产加固**（TLS 反向代理、固定镜像 digest、Docker secrets、资源限制）请使用 `deploy/docker-compose.production.yml`，见[商用上线门禁](05%20commercial-readiness.md)。

### 3.2 Docker Compose（源码构建）

```bash
cp .env.example .env
vim .env                           # 填入令牌
docker compose up -d

# 带 PostgreSQL
docker compose --profile postgres up -d

# 带 PostgreSQL + Prometheus
docker compose --profile postgres --profile monitoring up -d
```

### 3.3 Docker 单容器（源码构建）

```bash
docker build -t easybot .
docker run -d \
  --name easybot \
  -p 127.0.0.1:8080:8080 \
  -e TELEGRAM_BOT_TOKEN="your_token" \
  -e EASYBOT_HOME=/var/lib/easybot \
  -e EASYBOT_ALLOW_PLAINTEXT=true \
  -v easybot_data:/var/lib/easybot/data \
  easybot
```

**环境变量一览：**

| 变量 | 说明 |
|------|------|
| `TELEGRAM_BOT_TOKEN` | Telegram Bot Token |
| `DISCORD_BOT_TOKEN` | Discord Bot Token |
| `FEISHU_APP_ID` | 飞书 App ID |
| `FEISHU_APP_SECRET` | 飞书 App Secret |
| `QQ_APP_ID` | QQ 机器人 App ID |
| `QQ_CLIENT_SECRET` | QQ 机器人 Client Secret |
| `EASYBOT_HOME` | 数据目录（默认 `/var/lib/easybot`） |
| `EASYBOT_ADMIN_PASSWORD` | 管理后台密码（**必设**） |
| `EASYBOT_ALLOW_PLAINTEXT` | 未启用内置 TLS 时 release 构建启动硬性要求：确认应用置于可信 TLS 反代后/私网内（设为 `true`） |
| `EASYBOT_LOG_TIMEZONE` | 日志时间戳时区：`local`（默认）/ `utc`，覆盖 `logging.timezone` |
| `EASYBOT_RAW_PAYLOAD_ENABLED` | WebSocket 事件透传平台原始 payload（调试用，默认 `false`） |
| `EASYBOT_ALLOW_PRIVATE_MEDIA_URLS` | 允许**内网/回环**媒体 URL（默认拒绝，见 §4.8） |
| `EASYBOT_PLUGIN_MEMORY_LIMIT_MB` | 插件子进程内存上限（默认 512，`0` = 不限；Unix RLIMIT_AS / Windows Job Object） |

### 3.4 从源码构建

```bash
# 安装 Rust
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh

# 安装 Protobuf 编译器（飞书平台支持依赖）
# macOS: brew install protobuf
# Ubuntu: sudo apt-get install protobuf-compiler

# 克隆并构建
git clone https://github.com/EasyIndie/EasyBot.git
cd EasyBot
cargo build --release

# 初始化和启动
./target/release/easybot --init --dir ~/.easybot
vim ~/.easybot/.env
./target/release/easybot --debug
```

**构建选项：**

| 命令 | 说明 |
|------|------|
| `cargo build --release` | 全量构建（所有 5 平台） |
| `cargo build --release --no-default-features --features "adapter-telegram,adapter-discord"` | 仅构建指定平台支持（feature 名保留 `adapter-` 前缀） |
| `cargo build --release --no-default-features` | 最小构建（不含任何内置平台支持） |

### 3.5 预编译二进制

从 [GitHub Releases](https://github.com/EasyIndie/EasyBot/releases) 下载对应平台的二进制：

```bash
# Linux (x86_64)
curl -LO https://github.com/EasyIndie/EasyBot/releases/download/v0.0.57/easybot-x86_64-unknown-linux-musl

# macOS (Apple Silicon)
curl -LO https://github.com/EasyIndie/EasyBot/releases/download/v0.0.57/easybot-aarch64-apple-darwin

chmod +x easybot-*
./easybot-x86_64-unknown-linux-musl --init --dir ~/.easybot
vim ~/.easybot/.env
./easybot-x86_64-unknown-linux-musl --debug
```

> Linux 二进制为 musl 静态编译，不依赖系统动态库。
> 升级只需替换二进制，配置和数据目录不受影响。

---

## 4. 配置指南

### 4.1 目录结构

`easybot --init` 自动创建：

```
~/.easybot/
├── gateway.yaml                # 基础配置（不包含密钥）
├── gateway.local.yaml          # 本地覆盖（.gitignore）
├── .env                        # 令牌文件（chmod 600）
├── data/
│   ├── gateway.db              # SQLite 数据库（自动创建）
│   └── media_cache/            # 媒体文件缓存
├── logs/                       # 日志文件
├── plugins/                    # 第三方平台插件（独立可执行文件 + plugin.yaml + 签名）
├── certs/                      # TLS 证书（可选）
├── easybot.sh                  # 服务管理脚本（Linux/macOS）
└── manage-service.ps1          # 服务管理脚本（Windows）
```

### 4.2 配置流程（bot 定义在 `bots.yaml`）

```
easybot --init  ──→  管理后台「Bots」页新建 bot  ──→  自动连接
                 └─ 或编辑 bots.yaml（等价，唯一真值）
                 └─ 页面里直接填 Token / AppSecret，密钥落到 secrets/（0600）
```

**机器人（bot）的唯一真值是 `{配置目录}/bots.yaml`**：

```yaml
version: 1
bots:
  - id: telegram                 # 路由身份：会话 key / target 前缀 / 授权粒度
    platform: telegram           # transport 类型
    enabled: true
    token: ${TELEGRAM_BOT_TOKEN}
    dataDir: bots/telegram       # 可省略，缺省 bots/<id>
  - id: telegram-work            # 同平台第二个机器人
    platform: telegram
    token: ${TELEGRAM_WORK_TOKEN}
```

| 规则 | 说明 |
|---|---|
| 同名平台可以多实例 | 每个 `id` 一个实例；会话、消息、授权、指标都按 `id` 隔离 |
| `id` 必须**小写** | 仅 `[a-z0-9_-]`，最长 32；查重**大小写不敏感**（`Telegram` 与 `telegram` 视为同一个） |
| `id` **创建后不可修改** | 会话 key、`target` 前缀、授权粒度都由它派生；改名请删除重建（旧会话按 TTL 保留） |
| **没有**凭据环境变量自动检测 | 只设 `TELEGRAM_BOT_TOKEN` 不会启动任何 bot，必须在 `bots.yaml` 声明（自 v0.0.48 起） |
| `gateway.yaml` 里出现 `adapters:` | **启动失败**并提示迁移（避免两套真值漂移） |
| `enabled: false` | 保留定义但不启动；健康监控不会把它拉起 |
| 状态与「最近消息」 | 状态列只反映「能否工作」（运行中/重试中/异常）；「最近消息 3 分钟前」独立展示，**长时间无消息属正常**，不是故障 |
| 凭据 | 页面直接填 Token / AppSecret 即可：服务端落成 `secrets/bot-<id>.token`（0600），`bots.yaml` 只写 `tokenFile`。仍需环境变量时可用 `${VAR}`（可选，非必须） |
| 热生效 | 管理后台「Bots」页 / `POST /api/v1/bots` 的增删改**立即生效**，无需重启 |

**从旧版本升级（v0.0.47 及更早）**：

```bash
easybot bots import        # 把旧 adapters: 段 + 已设置的凭据环境变量迁移为 bots.yaml
easybot bots list          # 确认结果（凭据只显示「已配置」）
```

然后删除 `gateway.yaml` 中的 `adapters:` 段并重启。迁移只写入 `${VAR}` 引用，不会把密钥写进文件。

> 个人微信无凭据（扫码登录），需在 `bots.yaml` 显式声明 `platform: wechat` 的 bot。

#### 各平台要填哪些凭据

管理后台「新建 bot」会**按平台切换字段**，只需要填该平台真正要求的那几项：

| 平台 | 需要填写 | 从哪里拿 |
|---|---|---|
| Telegram | **Bot Token**（一整串，形如 `123456789:AA...`） | Telegram 里找 `@BotFather` → `/newbot` |
| Discord | **Bot Token** | Discord Developer Portal → 应用 → Bot → Reset Token；并开启 Message Content Intent |
| 飞书 | **App ID** + **App Secret** | 飞书开放平台 → 开发者后台 → 应用 → 凭证与基础信息 |
| QQ | **App ID** + **App Secret** | QQ 开放平台 → 机器人 → 开发设置（旧的静态 Bot Token 已不可用） |
| 微信（个人号） | 无需填写 | 启用后在管理后台「Bots」页点该实例的 **扫码登录**，二维码直接显示在页面上（也可用终端日志里的二维码） |

> 微信扫码登录：保存并启用后会自动弹出二维码；也可以随时在 Bots 表格点「扫码登录」重新获取。
> 扫码 → 手机上确认 → 页面状态变成「登录成功」，凭据自动保存到实例的 `dataDir`，之后重启无需再扫。

> 凭据只写不回显：保存后页面只显示「凭据已配置」。想确认是否生效，用「修复」按钮重新连接，
> 或在日志里看该 bot 的连接结果。

#### 密钥存放位置

凭据**永不写进 `bots.yaml`**，配置里只有引用路径。界面「配置」列会显示来源：

| 徽章 | `token_source` | 含义 | 备份/截图安全 |
|---|---|---|---|
| 凭据·托管 | `managed` | `{config_dir}/secrets/bot-<id>.token`（页面填写时由服务端生成，目录 0700、文件 0600） | ❌ |
| 凭据·文件 | `file` | 你自己的 `tokenFile`（如 Docker secrets `/run/secrets/x`、测试环境 `~/.easybot-test/secrets/x.token`） | ❌ |
| 凭据·环境变量 | `env` | 配置里写 `${VAR}`，值来自环境变量或 `{config_dir}/secrets/<VAR>.secret` | ❌ |
| 凭据·配置内 | `inline` | 明文写在 `bots.yaml`（托管文件写不进去时的兜底，**不建议**） | ❌ |
| 缺凭据 | `none` | 还没配（微信不需要凭据，扫码即可） | — |

`bots.yaml` 本身只含 `tokenFile:`/`extra.app_id` 这类**非密钥**内容，可以放心备份/贴图。
飞书 / QQ 的 **App ID** 是标识符（不是密钥），存在 `bots.yaml` 的 `extra.app_id`；
**App Secret / Token** 才走上面的密钥文件。

删除 bot 时**只删托管的那份**（`secrets/bot-<id>.token`）；`tokenFile` 指向你自己的文件时不会被动。

#### 换一批凭据（轮换 / 换账号）

三条路，按场景选：

**A. 管理后台（推荐，改完立即生效）**

1. Bots 页 → 该实例「编辑」；
2. 在 Token / App Secret 里填**新值**（App ID 若也换了，一并填）；
3. 保存 → 服务端写 `secrets/bot-<id>.token`（0600）→ 自动停掉旧连接、用新凭据重连。

行为细节（避免误解）：

| 当前来源 | 填写新值后 |
|---|---|
| 凭据·托管 | 覆盖同一个托管文件 |
| 凭据·文件（你的 `tokenFile`） | **改用托管文件**（`bots.yaml` 的 `tokenFile` 指向 `secrets/bot-<id>.token`）；你原来的文件保持不动，可随时改回 |
| 凭据·环境变量 | 改用托管文件（环境变量不再被使用） |

想**原地替换**自己的文件（例如 `~/.easybot-test/secrets/feishu-prod.token`）而不切换来源：
改文件内容 → 点该行的「修复」（重新读配置并重连）。这是唯一能改「你自己的文件」的做法 ——
服务端从不写外部 `tokenFile`。

**B. CLI（适合脚本/无人值守）**

```bash
# 换 App ID（标识符，非密钥；飞书/QQ 换账号时）
easybot bots set feishu-prod --app-id cli_xxx

# 指向你的凭据文件（Docker secrets / 测试环境 secrets/）
easybot bots set feishu-prod --token-file ~/.easybot-test/secrets/feishu-prod.token

# 用环境变量引用（${FEISHU_PROD_TOKEN}，值放 .env 或 secrets/FEISHU_PROD_TOKEN.secret）
easybot bots set feishu-prod --token-env FEISHU_PROD_TOKEN

# 清空凭据
easybot bots set feishu-prod --clear-token

easybot bots list        # 确认「凭据已配置」与来源
```

> CLI 只写**路径/引用**，不会写密钥值；要把新密钥落到文件，用管理后台（自动写
> `secrets/bot-<id>.token`）或自行写文件后 `--token-file` 指过去。
> 加 `--hot` 可省掉重启（走管理 API 立即生效）。

**C. 测试环境（`~/.easybot-test`）**

```bash
bash scripts/setup-test-secrets.sh                 # 交互录入（不回显、不进 shell 历史）
bash scripts/setup-test-secrets.sh --verify        # 只打印文件名/权限，可安全分享
bash scripts/testenv.sh init                       # 按 secrets/*.token 重新生成 bots.yaml
bash scripts/testenv.sh start                      # （无 restart 子命令：先 stop 再 start 亦可）
```

测试环境的约定：`secrets/<bot-id>.token`（+ `<bot-id>.app_id`），`bots.yaml` 用**绝对路径**
`tokenFile` 引用。在管理后台改过凭据的实例会改用 `secrets/bot-<bot-id>.token`；
`testenv.sh init` 也认这种命名（`bot-` 前缀会被剥掉再推导平台），不会把实例丢掉。

> 换凭据后建议确认三件事：配置列徽章来源正确、状态列回到「运行中」、
> 日志里该 bot 的连接结果没有 401/Unauthorized。微信无需换 Token：重新扫码即可。

#### 「已注册但还没有实例」的提示卡是什么

装了插件（或内置平台尚未建实例）时，Bots 页顶部会列出**已就绪但没有 bot 实例**的平台：

> 这些平台已就绪但还没有 bot 实例：`easybot-hello-adapter`（插件 **easybot-hello-adapter**）。

处理方式二选一：

- **要用** → 点平台名按钮，直接带着该平台新建 bot；
- **暂时不用** → 点「不再提示」（按平台记在浏览器里；装了新插件仍会提示新平台）。

#### 界面语言（中文 / English）

顶栏右侧的语言下拉即时切换**管理后台与文档页**的界面语言，选择记在浏览器
（`localStorage`）；也可用链接强制指定并可分享，例如 `http://<host>:8080/admin?lang=en-US`。

- 首次访问按浏览器语言自动选择，未支持的语言回退中文；
- 切换后整页重载（避免局部重渲染造成的中英混排）；
- 目前覆盖界面文案：页面标题/按钮/表头/提示/弹窗、文档页骨架与错误提示；
  **API 返回的文案、CLI 输出、文档正文**仍为原文（见 `docs/21 i18n.md`「尚未覆盖」）；
- 新增语言（如日文）只需在 `templates/i18n/` 放一个 `ja-JP.json` 并重新编译，
  下拉里会自动出现。

#### 在管理后台修改密码

顶栏「改密码」→ 输入当前密码 + 新密码（≥8 位）→ 保存。

- 密码以 **Argon2id** 哈希存到 `{config_dir}/secrets/admin_password.hash`（0600），明文不落盘；
- 保存后**所有管理会话立即失效**（包括当前标签页），需用新密码重新登录；
- 想改回用配置文件/环境变量里的密码：删除该哈希文件并重启（文件优先于配置）。

### 4.3 环境变量（.env）

`.env`（`{配置目录}/.env`，0600）**只放密钥**。bot 定义在 `bots.yaml`，这里不声明 bot，
也没有「设了环境变量就自动启用」的隐式行为（v0.0.48 起）。

```bash
# 平台凭据（仅当你选择 ${VAR} 引用时才需要；也可以直接在 Web 页填，落 secrets/）
TELEGRAM_BOT_TOKEN=123456:ABC-DEF1234ghIkl-zyx57W2v1u123ew11
DISCORD_BOT_TOKEN=your_discord_bot_token
FEISHU_APP_ID=cli_xxxxxxxxxxxx
FEISHU_APP_SECRET=xxxxxxxxxxxxxxxxxxxxxxxx
QQ_APP_ID=your_app_id
QQ_CLIENT_SECRET=your_client_secret

# 管理后台密码 / 数据库
EASYBOT_ADMIN_PASSWORD=replace-with-a-long-random-password
# DATABASE_URL=postgresql://user:password@localhost:5432/easybot
```

**应用行为开关**（等价于 `gateway.yaml` 的对应字段，二选一即可）：

| 变量 | 作用 | 对应配置 |
|---|---|---|
| `EASYBOT_HOME` | 配置目录 | — |
| `EASYBOT_PORT` | 监听端口（绑定前生效） | `server.port` |
| `EASYBOT_ADMIN_PASSWORD` | 管理后台密码（`_FILE` 亦可） | `server.adminPassword` |
| `EASYBOT_ENV=production` | 生产门禁 | — |
| `EASYBOT_ALLOW_PLAINTEXT=true` | 允许明文监听（仅反代之后） | — |
| `EASYBOT_RAW_PAYLOAD_ENABLED` | WS 事件透传原始 payload | `api.rawPayloadEnabled` |
| `EASYBOT_OPENAPI_PUBLIC` | 允许匿名读取 `/openapi.json` | `api.openapiPublic` |
| `EASYBOT_PROBE_DETAILS` | 探针返回 version/uptime | `api.probeDetails` |
| `EASYBOT_LOG_TIMEZONE` | `local` / `utc` | `logging.timezone` |
| `EASYBOT_BOOTSTRAP_BOTS=0` | 关闭首启按凭据自动生成 `bots.yaml` | — |
| `EASYBOT_ALLOW_PRIVATE_MEDIA_URLS=1` | 允许内网媒体 URL（默认禁止，SSRF 防护） | — |
| `EASYBOT_PLUGIN_MEMORY_LIMIT_MB` | 插件子进程内存上限（默认 512） | — |
| `EASYBOT_DEBUG_CORS=true` | 放开 CORS（**禁止生产**） | — |
| `EASYBOT_DEV_ASSETS=1` | 前端热模板（仅 debug 构建） | — |

**`*_FILE` 约定**：任何密钥变量都可以用 `{VAR}_FILE=/path/to/file` 代替（Docker secrets），
两者同时设置会拒绝启动。支持 `EASYBOT_ADMIN_PASSWORD`、`DATABASE_URL` 与四个平台的凭据变量。

**编排层变量**（不是应用配置，由 compose/脚本消费）：`EASYBOT_IMAGE`、`EASYBOT_BIND_ADDRESS`、
`EASYBOT_PORT`（映射端口）、`TZ`、`EASYBOT_*_DIR`、`EASYBOT_CONTAINER_NAME` 等。

**优先级**：Shell export / Docker `environment:` > `.env` > `gateway.yaml` 默认值。

### 4.4 完整配置参考（gateway.yaml）

`easybot --init` 生成的 `gateway.yaml` 就是权威模板（仓库根 `gateway.yaml` 与它**逐字节一致**，
有测试守）。下面只列可调项与默认值：

```yaml
server:
  host: "127.0.0.1"              # 生产改 0.0.0.0（或用反代）
  port: 8080
  adminPassword: ""              # 建议用 EASYBOT_ADMIN_PASSWORD（或 *_FILE）
  serviceName: "EasyBot"         # Windows NSSM 服务名（update/rollback 回滚保护用）

api:
  basePath: "/api/v1"
  websocket:
    maxClients: 1000             # 并发 WS 上限
    heartbeatIntervalSecs: 30    # 5–300
  # metrics:                      # 端点 = {basePath}{path} → /api/v1/metrics（需 Bearer key）
  #   enabled: true
  #   path: "/metrics"
  # rateLimit:
  #   enabled: true
  #   requestsPerMinute: 60
  #   burstSize: 10
  # rawPayloadEnabled: false
  # openapiPublic: false
  # probeDetails: false

storage:
  storageType: "sqlite"          # sqlite / postgres（postgres 用 connectionString 或 DATABASE_URL）
  path: ""                       # 空 = {配置目录}/data/gateway.db
  connectionString: ""
  poolSize: 10
  # maxSessions: 20000
  retention:
    messageTtlDays: 90
    sessionTtlDays: 365
    cleanupIntervalSecs: 3600    # 清理 + WAL checkpoint 间隔

logging:
  level: "info"
  format: "text"                 # text / json
  output: "stdout"               # stdout / file
  timezone: "local"              # local（+08:00）/ utc（Z）
  # file:                        # 仅 output: "file"
  #   path: ""
  #   maxSizeMB: 50
  #   maxFiles: 5
  #   compress: true

# webhooks:
#   - name: "my-service"
#     url: "https://example.com/webhook"
#     secret: "${WEBHOOK_SECRET}"
#     events: ["message.inbound"]
#     bots: ["telegram-work"]

plugins:
  directory: "plugins"
  autoLoad: true
  verifySignatures: true
  allowUntrusted: false
  trustedPublishers:
    EasyIndie: "rNLowg/ZHXoUKgbHiOfD55PIDT2f0F0EdyUaZnSldtg="
  registries:
    - name: "official"
      kind: "github"
      owner: "EasyIndie"
      repo: "EasyBot-Registry"
```

**已移除 / 不再支持的配置项**（旧配置文件里留着也不会生效，可直接删）：

| 项 | 原因 |
|---|---|
| `adapters:` | v0.0.48 起 bot 定义只在 `bots.yaml`；出现即**拒绝启动** |
| `storage.sslMode` | 从未被读取（PostgreSQL TLS 由连接串参数控制） |
| `api.websocket.enabled` | 从未被读取；要限制实时事件请用 API Key 的 `websocket:connect` 权限 |
| `server.tls.*` | 可选内置 TLS：`enabled` / `certFile`（PEM 证书链）/ `keyFile`（PEM 私钥，建议 0600）；启用后监听 HTTPS；未启用则由受信反向代理终止 |

### 4.5 本地覆盖（gateway.local.yaml）

```yaml
# 覆盖基础配置，无需修改 gateway.yaml
server:
  host: "0.0.0.0"
logging:
  level: "debug"
```

> bot（含自定义 API 地址、沙箱、多实例）**不在这里配置** —— 见 §4.2 与 `bots.yaml`。


### 4.6 运维命令速查

```bash
# 体检（离线）：配置/权限/bots.yaml/平台注册/凭据/存储版本/端口/ulimit/管理密码
easybot doctor                # 有 error 时退出码非 0
easybot doctor --json         # CI 可解析

# bot 管理（离线写 bots.yaml；--hot 走管理 API 立即生效）
easybot bots list
easybot bots add --id telegram-work --platform telegram --token-env TELEGRAM_WORK_TOKEN
easybot bots set telegram-work --disable
easybot bots rm telegram-work --yes
easybot bots add --id ops --platform telegram --token-env T --hot --api-key eb_xxx

# 凭据与状态
easybot api-key create --name ci --permissions messages:send,adaptersread --expires 30d
easybot status --api-key eb_xxx          # 运行中实例一览（/health + /bots）
easybot status --api-key eb_xxx --json

# 备份（数据库 + 配置；配置包不含密钥）
scripts/easybot-backup.sh backup sqlite ~/.easybot/data/gateway.db ./backup \
    --include-config ~/.easybot
scripts/easybot-backup.sh restore-config ./backup/easybot-config-<ts>.tar.gz ~/.easybot
```

> `bots.yaml` 的 `tokenFile:` 支持从文件读凭据（Docker secrets / K8s secret）：
> ```yaml
> bots:
>   - id: telegram
>     platform: telegram
>     tokenFile: /run/secrets/telegram-token   # 必须 0600 普通文件
> ```

### 4.7 配置优先级

```
CLI 参数 (--dir) → 环境变量 (EASYBOT_HOME) → gateway.local.yaml → gateway.yaml
→ ${VAR_NAME} 替换 → .env 文件 → 代码内建默认值
```

### 4.8 日志与磁盘占用

日志的两条独立“阀门”：**应用写多大**（`logging.*`）与**容器 JSON 日志留多久**（Docker `log-opts`）。长期 24×7 运行时两者都要设，否则可能把盘写满（写满后表现为重启或写 SQLite 时才失败，很难第一时间关联到日志）。

#### 输出位置

| `logging.output` | 去向 | 轮转责任 |
|---|---|---|
| `stdout`（默认，容器推荐） | 容器 stdout → Docker `json-file` | **Docker `log-opts`**（默认无限增长，必须显式设置） |
| `file` | `{配置目录}/logs/easybot.log`（或 `logging.file.path`） | **应用自己**（按大小轮转，见下） |

#### 文件日志与轮转（`output: "file"`）

```yaml
logging:
  output: "file"
  file:
    path: ""            # 空 = {配置目录}/logs/easybot.log；相对路径按配置目录解析
    maxSizeMB: 50       # 单文件上限；0 = 不按大小轮转
    maxFiles: 5         # 保留份数（不含当前文件）；0 = 轮转即丢弃
    compress: true      # 旧文件 gzip
```

- 轮转是 **logrotate 风格、按大小触发**：当前文件写满即改名为 `easybot.log.1`，旧文件依次后移为 `.2` … `.N`，超过 `maxFiles` 的最旧文件删除；`compress: true` 时轮转产物为 `.gz`。
- 上例的稳态磁盘占用约 `50 MB × (1 + 5) ≈ 300 MB`（压缩后更少）。
- 单条日志不会被拆到两个文件里（写满时先轮转再写）。
- 相对路径按配置目录解析，也可以给绝对路径（如 `/var/log/easybot/easybot.log`，注意该目录需对运行用户可写）。
- 旧版本用的是“每天一个 `easybot.YYYY-MM-DD.log`、保留 30 天”的按时间轮转，**没有大小上限**，长期运行仍会被单日暴增写满；升级后会自动改用 `easybot.log` + 大小轮转。

#### Docker：JSON 日志必须显式轮转

Docker `json-file` 驱动**默认不轮转**（`max-size` 不设即无限增长）。裸 `docker run` 加参数：

```bash
docker run -d --name easybot \
  --log-driver json-file \
  --log-opt max-size=50m --log-opt max-file=3 \
  ... ghcr.io/easyindie/easybot:latest
```

Compose（`compose.quickstart.yml` 已内置）：

```yaml
services:
  easybot:
    logging:
      driver: json-file
      options:
        max-size: "50m"
        max-file: "3"
```

生产编排 `deploy/docker-compose.production.yml` 同样已设（EasyBot 20 MB × 5，Caddy 50 MB × 5），见[商用上线门禁](05%20commercial-readiness.md)。

#### 时间戳时区

```yaml
logging:
  timezone: "local"   # 默认：跟随 TZ，输出 RFC3339 带偏移，如 2026-11-23T06:58:22.559+08:00
                      # utc：输出 ...Z（旧行为）
```

- 也可用环境变量 `EASYBOT_LOG_TIMEZONE=utc|local` 覆盖配置（容器里改起来更方便）。
- `local` 依赖系统时区数据：发布镜像**已内置 `tzdata`**，`-e TZ=Asia/Shanghai` 即可生效；裸机/systemd/Windows 用操作系统的时区库。若解析不出时区，会安全退回 UTC，不会启动失败。

#### 降噪

管理后台日志页（1s）、概览页（5s/10s）与容器 healthcheck（30s）轮询的端点
（`/api/v1/live`、`/api/v1/ready`、`/api/v1/health`、`/api/v1/system`、`/api/v1/metrics`、`/api/v1/logs`）
的 `request completed` 只在 **debug** 级别输出；业务请求仍是 info。需要排障时用
`easybot --debug` 或 `RUST_LOG=easybot_api=debug` 打开。

同一份名单也决定 **Prometheus 记账**：这些路径只记入 `probe_requests_total` /
`probe_request_duration_seconds`，不进 `http_requests_total`（否则容器空转时
95% 的“HTTP 请求”其实是自己的 healthcheck，#247）。名单单一真值：
`crates/easybot-api/src/server.rs` 的 `is_polling_path()`，按 `api.base_path`
与 `api.metrics.path` 归一化比较 —— 改过基础路径或指标路径的部署同样安静。

### 4.9 媒体 URL 与出站访问

发送媒体（`POST /api/v1/messages/send` 的 `media.url`）时，网关会**代你下载**该 URL 再上传到平台。
这条出站请求受三重约束（实现：`easybot_adapter_kit::media`）：

| 约束 | 默认 | 说明 |
|---|---|---|
| SSRF 校验 | 拒绝 `localhost` / `127.0.0.1` / `0.0.0.0` / 云元数据端点、非 http(s) 协议 | 否则 API 调用方可以让网关去抓**自己的管理接口**再把响应转发到 IM 平台 |
| 大小上限 | 25 MB（流式计数，不信任 `Content-Length`） | 超限立即断开，避免一条链接把进程内存打满 |
| 总超时 | 60 s（含响应体读取） | 网络错误按 `Transient` 处理，可重试 |

自建媒体服务器确实使用内网地址时，显式放行：

```bash
EASYBOT_ALLOW_PRIVATE_MEDIA_URLS=1
```

> 这是需要**主动做出的决定**，不会被任何默认配置悄悄打开。放行后请自行保证该内网地址不暴露管理面。

### 4.10 配置变更

运行组件使用启动时的一致配置快照。修改配置文件后，通过受审阅的滚动重启应用；`PUT /api/v1/config` 会返回 409 并留下审计记录，防止部分组件更新、部分组件仍使用旧值。生产环境先在预生产运行 readiness、消息和回滚检查，再逐实例替换。

---

## 5. 平台接入指南

### 5.1 Telegram

**接入步骤：** 通过 [@BotFather](https://t.me/BotFather) 创建 Bot → 获取 Token → 写入 `.env`

```bash
TELEGRAM_BOT_TOKEN=123456:ABC-DEF1234ghIkl-zyx57W2v1u123ew11
```

**发送消息：** `target: "telegram:{ChatID}"`

> 可选配置：`adapters.telegram.apiUrl`（自定义 API 地址，用于代理场景）

### 5.2 Discord

**接入步骤：**
1. [Discord Developer Portal](https://discord.com/developers/applications) → New Application → Bot
2. 启用 **MESSAGE CONTENT INTENT**
3. OAuth2 URL Generator → Scopes: `bot` → Permissions: `Send Messages`, `Read Message History`
4. 邀请 Bot 到服务器

```bash
DISCORD_BOT_TOKEN=your_discord_bot_token
```

**发送消息：** `target: "discord:{ChannelID}"`

> 获取 Channel ID：Discord 设置中启用"开发者模式"后，右键频道 → 复制频道 ID

### 5.3 飞书

**接入步骤：**
1. [飞书开放平台](https://open.feishu.cn/app) → 创建企业自建应用
2. 获取 App ID + App Secret
3. 添加权限：`im:message`、`im:resource`、`contact:user.base`
4. 配置事件订阅：`im.message.receive_v1`（WebSocket）
5. 发布应用并等待审批

```bash
FEISHU_APP_ID=cli_xxxxxxxxxxxx
FEISHU_APP_SECRET=your_app_secret
```

**发送消息：** `target: "feishu:{ChatID}"`

> 获取 Chat ID：飞书群聊设置 → 群设置 → 更多 → 复制群 ID

### 5.4 QQ

**接入步骤：**
1. [QQ 开放平台](https://bot.q.qq.com/) → 创建机器人
2. 获取 BotAppID 和 Client Secret
3. （开发阶段）在沙箱配置中添加测试 QQ 号

```bash
QQ_APP_ID=your_app_id
QQ_CLIENT_SECRET=your_secret
```

**发送消息：**

| 会话类型 | target 格式 | 示例 |
|---------|------------|------|
| 群聊 | `qq:group:{GroupID}` | `qq:group:123456` |
| 频道 | `qq:channel:{ChannelID}` | `qq:channel:123456` |
| 私聊 | `qq:user:{UserID}` | `qq:user:123456` |

> 平台会自动识别会话类型，无需手动指定。

### 5.5 个人微信

基于 [iLink Bot API v2](https://github.com/Tencent/openclaw-weixin)（官方 OpenClaw 平台）实现，**无需环境变量**，启动后扫码登录。协议版本 `channel_version: "2.2.0"`。

个人微信无凭据要求，因此必须**显式声明**才会启动（在 `bots.yaml` 里加一条即可）：

```yaml
# bots.yaml
bots:
  - id: wechat
    platform: wechat
    enabled: true        # 扫码登录
```

也可以在管理后台「Bots」页点「➕ 新建 bot」→ 平台选「微信」→ 保存，效果相同。

```bash
# 查看日志中的扫码信息
easybot --debug
# [INFO] easybot_adapter_wechat 请使用手机微信扫描二维码登录（也可在管理后台 Bots 页扫码）
```

想要临时停用：管理后台「停止」按钮，或 `enabled: false`（启动时跳过，健康监控也不会拉起）。
凭据与长轮询游标保存在该 bot 的 `dataDir`（缺省 `bots/wechat/`）下，
**同一平台两个微信实例互不覆盖**。

**发送消息：** `target: "wechat:{wxid}"`

> 个人微信（iLink Bot API v2 长轮询）仅支持一对一私聊（群聊不支持）。bot token 持久化到磁盘，断连后自动恢复无需重新扫码。

| 功能 | 支持 |
|------|------|
| 收发文本 | ✅ |
| 图片/文件 | ✅ |
| 编辑/删除 | ❌ 平台不支持 |
| 交互按钮 | ❌ 平台不支持 |

---

## 6. 服务管理与运维

### 6.1 命令行参数

```bash
easybot [OPTIONS] [COMMAND]

选项:
  -c, --config <FILE>   配置文件路径（.env / gateway.local.yaml 仍从 --dir 目录解析）
      --dir <DIR>       配置目录路径（默认 ~/.easybot/）
      --init            初始化配置目录并退出
  -d, --debug           调试模式（DEBUG 级别日志）
  -V, --version         显示版本号
  -h, --help            显示帮助信息

插件子命令（plugin-system）:
  easybot plugin new <name>                # 脚手架：生成独立可构建的插件工程
  easybot plugin list                      # 列出已安装插件
  easybot plugin search <query>            # 搜索市场目录（catalog.json，多注册源合并）
  easybot plugin info <name>               # 插件详情（已装 + 市场版本）
  easybot plugin install <name>            # 安装（支持 publisher/name；--yes 接受信任确认；--file 离线）
  easybot plugin uninstall <name>          # 卸载
  easybot plugin enable|disable <name>     # 启停（两者均立即生效，无需重启）
  easybot plugin update <name>             # 更新（默认 pin 当前版本；--latest 跨版本）
  easybot plugin trust <pub> --public-key <k>   # 信任发布者
  easybot plugin inspect <name>            # 检查插件（清单/签名/加载错误）
  easybot plugin conformance <name> [--write]   # 跑共享契约测试并（可选）写 conformance.json
  easybot plugin pack <name> --out p.zip      # 打离线 Bundle（EASYBOT_BUNDLE_SIGNING_KEY 签名；--artifact triple=path 追加平台）
  easybot plugin revoke <pub> --public-key <k>            # 撤销公钥（本地撤销记录 + .trust revoked）
  easybot plugin rotate <pub> --statement s.json --old-key <k1> --new-key <k2>  # 应用密钥轮换（双重证明）
  easybot plugin revocations-import revocations.json --official-key <k>     # 导入官方签名撤销列表（防回滚）
```

规则包（声明式 DSL，Guard / Transform / Observe）：目录 `{plugins_dir}/rules/<pack>/rules/*.yaml`，
或通过 `plugin install --file <dir>` 安装 `kind: rules` 规则包（校验器为发布门禁）；
管理 API：`GET /api/v1/rules`、`GET /api/v1/rules/hits`、`POST /api/v1/rules/reload`；
管线指标：`/api/v1/metrics` 中的 `easybot_pipeline_*`。

> 插件安装/信任/更新等完整语义见 `docs/15 plugin-quickstart.md` 与 `docs/18 plugin-security.md`。

### 6.2 Makefile 命令

```bash
make           # 显示帮助
make run       # 编译 + 调试启动
make run-fresh # 隔离目录全新启动
make watch     # 自动重编重启（需 cargo-watch）
make test      # cargo test --workspace
make verify    # 完整 CI 检查
```

### 6.3 安装为系统服务

**Linux（systemd）：**
```bash
cd ~/.easybot && sudo ./easybot.sh install
sudo ./easybot.sh status
sudo ./easybot.sh logs
```

**macOS（launchd）：**
```bash
cd ~/.easybot && ./easybot.sh install
./easybot.sh status
```

**Windows（Service）：**
```powershell
# 前置依赖：NSSM（https://nssm.cc），缺失时 install 命令会给出安装提示
#   choco install nssm      # 或从 nssm.cc/download 下载后放入 PATH

cd ~/.easybot
PowerShell -ExecutionPolicy Bypass -File manage-service.ps1 install
PowerShell -ExecutionPolicy Bypass -File manage-service.ps1 status
PowerShell -ExecutionPolicy Bypass -File manage-service.ps1 logs
```

> 完整部署步骤与常见问题排查见 `docs/other/windows-deployment.md`。

### 6.4 健康检查

```bash
curl http://localhost:8080/api/v1/health
```

```json
{
  "status": "healthy",
  "adapters": { "total": 5, "connected": 3 },
  "sessions": { "active": 42 }
}
```

> `version` / `schema_version` / `uptime` 默认**不返回**：公网探针泄漏精确版本号，
> 配合公开的 CHANGELOG 可以直接定位已知问题。内网监控需要这些字段时设置
> `api.probe_details: true`（或 `EASYBOT_PROBE_DETAILS=true`）。

- `status`: `healthy`（≥1 个 bot 已连接）/ `degraded`（没有 bot 连接）
- `adapters.total`: 已注册的 bot 实例总数（字段名为历史命名，未改以便兼容）
- `adapters.connected`: 已成功连接的实例数

### 6.6 可观测性（Prometheus 抓取）

指标以 Prometheus 文本格式暴露在 **`{api.base_path}{api.metrics.path}`**
（默认 `/api/v1/metrics`），并且**需要 Bearer api-key**（权限 `MetricsRead`）。
启动日志会直接打印这条完整路径：

```
INFO easybot: Prometheus metrics enabled at /api/v1/metrics (requires Bearer api-key; ...)
```

> 抓取请求与 healthcheck、后台页面轮询一样记入 `probe_requests_total`，
> 不计入业务指标 `http_requests_total`（详见 §10.4）。

Prometheus 侧用 `authorization.credentials` 带 key：

```yaml
# prometheus.yml
scrape_configs:
  - job_name: easybot
    metrics_path: /api/v1/metrics        # 注意：不是 /metrics；改过 base_path/metrics.path 时用实际值
    scheme: http
    authorization:
      type: Bearer
      credentials_file: /etc/prometheus/easybot-api-key   # 只含 key 内容，权限 0600
    static_configs:
      - targets: ['easybot:8080']
```

验证：

```bash
curl -sS -H "Authorization: Bearer $API_KEY" http://localhost:8080/api/v1/metrics | head -5
# → # HELP adapter_status ...
```

如果想彻底避免在 Prometheus 侧存 key，可以：把 scrape 指向同机回环 + 用反代加白名单，
或者创建一个**只授予 `MetricsRead`** 的独立 API Key（最小权限，可随时吊销）。

其他端点分工：

| 端点 | 用途 | 鉴权 |
|---|---|---|
| `/api/v1/live` | 进程存活（容器 healthcheck） | 公开，只回 `{"status":"alive"}` |
| `/api/v1/ready` | 就绪（存储 + bot 连接） | 公开 |
| `/api/v1/health` | 健康摘要（实例/会话计数） | 公开 |
| `/api/v1/metrics` | Prometheus 指标 | Bearer key（`MetricsRead`） |
| `/api/v1/system` | CPU/内存/版本/uptime | Bearer key |

### 6.7 公网部署：收敛暴露面

以下端点默认**不公开**，公网部署无需额外配置：

| 端点 | 默认行为 | 打开方式 |
|---|---|---|
| `/openapi.json` | 需要 Bearer api-key（匿名 401） | `api.openapi_public: true`（仅本地/内网） |
| `/swagger` | 固定的说明页（Swagger UI 已下线，见下） | — |
| `/api/v1/live`、`/health` 的 `version`/`uptime` | 不返回 | `api.probe_details: true`（仅内网监控） |

**API 文档在哪看**：登录管理后台 → 顶部导航「**API 文档**」。该页用网关自身的 OpenAPI
规格渲染接口清单（支持搜索、按分组过滤、展开参数与 `curl`），只有持有效管理会话
的浏览器能看到，匿名访问者拿不到接口清单。

> Swagger UI（`utoipa-swagger-ui`）已**下线**：它的页面用无 nonce 的外链 `<script>` 加载，
> 与本网关的 CSP（`script-src 'nonce-…' 'strict-dynamic'`，见 §6.8）不兼容，加载出来只有白屏。
> 现在 `/swagger` 返回一页说明并指向管理后台。

原因：公开的 OpenAPI 规格等于把完整攻击面（含全部管理路径与参数结构）免费交给扫描器；
精确版本号配合公开 CHANGELOG 可直接定位已知问题。自托管开发者本地调试时再打开这两项。

若把实例放在公网反向代理后，建议再加一层兜底（即使将来默认值变化也不会漏）：

```nginx
location = /openapi.json { return 404; }
location = /swagger      { return 404; }   # 说明页也一并挡掉（对外没必要暴露）
```

页面：`/` 就是管理后台（未登录显示登录门面，登录后进仪表盘，`/admin` 是同一页的别名）；
`/docs` 是公开的项目文档中心，入口在管理后台 header 与登录框下方。
登录本身需要密码（严格限流 5 次/分钟），管理会话只存内存、1 小时过期。

### 6.7.1 排障：macOS 上打开管理后台后中文输入法失效

**现象**：macOS + Chrome 打开 EasyBot 页面后，系统里的第三方输入法（搜狗 / 微信输入法 / RIME 等）
在**所有应用**里都用不了；关掉该标签页立即恢复。

**原因**：macOS 的 **Secure Event Input（SEI）** 一旦被某个进程持有，会**系统级禁用第三方输入法**。
Chrome 在**密码输入框获得焦点**时启用 SEI；如果随后该输入框被隐藏（`display:none` 的登录浮层 /
弹窗）却没有触发 `blur`，Chrome 可能长期不释放。验证方式：

```bash
ioreg -l -w 0 | grep kCGSSessionSecureInputPID   # 看 PID 属于谁
ps -p <PID> -o comm=                            # 通常是 Google Chrome
```

**EasyBot 的处理**（`templates/js/10-core.js`）：

- 登录框**不 autofocus**（进场不持有 SEI）；
- `releaseSecureEventInput()` 在**登录成功 / 登出 / 关闭改密码弹窗 / 关闭 bot 弹窗 /
  页面切到后台 / 窗口失焦**时显式 `blur()` 密码框，并清空登录密码值；
- 只对 `type=password` 生效，不会打断用户正在编辑的普通输入框。

**如果仍然复现**：先确认 Chrome 已是最新（历史上多处 SEI 释放缺陷），再按上面的 `ioreg`
定位持有者；有些场景是**别的标签页**（其它站点的密码框）持有 SEI，与 EasyBot 无关。

#### Target 授权与 API Key 轮换的关系

- 授权挂在 **Subject** 上，不挂在某一把 Key 上：`POST /api/v1/api-keys/{id}/rotate`
  生成的新 Key **共享同一个 subject**，所以轮换前后授权完全一致；
- 面板「授权」弹窗里每行都有 **复制 Target**（复制 `bot_id:chat_id`，
  就是 `/messages/send` 的 `target`），直接粘到调用方配置里即可；
- 如果你不是「轮换」而是**撤销后重新创建**一把 Key，那它是**新的 subject**，
  需要重新授权 —— 想保留授权请用轮换；
- 永久删除（purge）已吊销的 Key 时，只有当这个 subject **再没有任何凭据**时
  才会一并清掉授权，避免留下指向不存在身份的孤儿行。

#### 用 OpenAPI 规格生成客户端 SDK

管理后台「API 文档」页底部有 **OpenAPI 规格** 面板（也可点 header 的「下载 openapi.json」）。
拿到 `openapi.json` 后不需要手写接口层：

```bash
# Python
openapi-generator-cli generate -i openapi.json -g python -o ./easybot-sdk
# TypeScript (fetch)
openapi-generator-cli generate -i openapi.json -g typescript-fetch -o ./easybot-sdk
# Go
openapi-generator-cli generate -i openapi.json -g go -o ./easybot-sdk
```

也可直接导入 Postman / Insomnia。注意：
- 生产环境默认 `api.openapi_public: false`，`/openapi.json` 需要 Bearer；
  文档页的下载按钮用的是当前管理会话的凭据；
- 规格里的 `servers` 是网关的 `basePath`，部署在反代后面时按实际前缀调整。

#### 通过局域网地址访问管理后台（`http://192.168.x.x`）

可以正常用，但要知道浏览器对**非安全上下文**的限制：

| 能力 | localhost / HTTPS | 局域网明文 HTTP |
|---|---|---|
| 复制按钮（Target ID / curl / 配置） | `navigator.clipboard` | 走 `execCommand('copy')` 兼容路径（已内置，功能一致） |
| Service Worker / `crypto.subtle` | 可用 | 不可用（本后台不依赖） |
| 登录密码传输 | TLS 加密 | **明文**（同一局域网内可被抓包） |

所以：局域网 HTTP 适合**验收/临时调试**；正式使用请放在 HTTPS 反向代理后面
（Caddy / Nginx / Traefik 都可），或只在本机 `127.0.0.1` 上访问。

#### 配置页为什么只读

`PUT /api/v1/config` 会返回 **409**：配置不支持运行时热更新（避免线上被一次误点改坏）。
所以页面不提供「编辑 / 保存」，只提供「复制 / 下载当前生效配置」。要修改请编辑
`gateway.yaml` / `gateway.local.yaml` 后重启 EasyBot；bot 凭据与平台配置在「Bots」页。

### 6.8 内容安全策略（CSP）

所有响应都带 nonce 模式的 CSP：

```
script-src 'nonce-<每次响应随机>' 'strict-dynamic'   ← 没有 'unsafe-inline'，也没有任何外部域
style-src 'self' 'unsafe-inline'
object-src 'none'; base-uri 'self'; form-action 'self'; frame-ancestors 'none'
```

含义：注入的 `<script>` 或 `on*=` 属性**不会被执行**（哪怕模板某处漏了转义）。
因此页面脚本必须带 nonce（由服务端每次响应注入），前端也不允许写 inline 事件属性
—— 这条由 `scripts/test-admin-xss.sh` + `scripts/check-csp-policy.sh` 与
`templates/tests/csp.test.js` 三方守住。

### 6.5 查看 bot 实例状态

> 自 v0.0.49 起，实例列表只有 `/bots`（原来的 `/adapters` 列表已移除）；
> `/adapters` 仅保留按 transport 类型的启停/状态，供脚本与诊断使用。

```bash
curl http://localhost:8080/api/v1/bots \
  -H "Authorization: Bearer $API_KEY"
```

```json
{
  "bots": [
    {
      "id": "telegram-work",
      "platform": "telegram",
      "state": "Connected",
      "connected": true,
      "health": "Healthy",
      "last_message_at": 1796393669446
    }
  ],
  "total": 1, "limit": 100, "offset": 0
}
```

单个实例的详细状态（含重试次数与最近错误）：
```bash
curl http://localhost:8080/api/v1/bots/telegram-work \
  -H "Authorization: Bearer $API_KEY"
```

按 transport 类型查看（不依赖 `bots.yaml`，供脚本/诊断）：
```bash
curl http://localhost:8080/api/v1/adapters/telegram/status \
  -H "Authorization: Bearer $API_KEY"
```

```json
{
  "platform": "telegram",
  "display_name": "Telegram",
  "state": "Connected",
  "connected": true,
  "health": "Healthy",
  "uptime": 3600,
  "messages_in": 256,
  "messages_out": 128,
  "errors": 0,
  "last_error": null
}
```

---

## 7. API 使用指南

### 7.1 获取 API Key

管理后台密码登录会签发独立的一小时内存 Session，不创建长期 dev API Key。临时 Session可用于后台认证，但不会进入持久化 API Key列表或数量配额；同名 Session最多同时保留 8 个，重复登录时自动淘汰最旧项。外部客户端使用的 API Key必须由管理员在后台明确创建并配置 Target Grant，其明文只在创建或轮换时显示一次。

API Key 只负责认证凭据和接口权限，不直接绑定群或会话。消息与会话的数据范围由服务端按稳定 `subject_id` 配置 Target Grant；同一 Subject 轮换 API Key 后继续沿用原授权。生产调用方没有匹配 Grant 时默认拒绝访问。

实际访问权限取两层授权的交集：API Key 必须拥有对应接口权限（例如 `messagesread`），Subject 对目标也必须拥有对应 Target action（例如 `messages:read`）。管理后台调试工具会分别标出缺少的是哪一层，避免把接口权限不足误判为 Target 授权失败。

在管理后台创建 API Key 后，创建成功页会引导配置 Target Grant。授权弹窗从现有活跃会话中提供可搜索的多选 Target 列表；至少选择一个已展示的 `platform + chat_id` 和所需 action 后，该调用方才可以访问对应业务数据。也可以稍后在 API Key 列表中打开“Target 授权”进行调整。

API Key 列表中的“调试”按钮可选择活跃 Target，并使用待测 Key 验证 `sessions:read`、`messages:read` 和 `messages:send` 的实际授权结果。当前页面新创建的 Key 会自动填入调试面板；历史 Key 的明文只在创建时返回，刷新页面后需要重新粘贴。发送权限使用超长文本探针验证，只会返回参数校验错误，不会向平台发送真实消息；WebSocket 的 `inbound:read` 则可通过同一调试面板的事件日志观察实际事件。

### 7.2 REST API 完整参考

所有 API 路径以 `/api/v1` 为前缀。

| 路径 | 方法 | 说明 |
|------|------|------|
| `/admin/login` | POST | 管理后台登录（返回临时管理会话 key，仅内存、短 TTL） |
| `/admin/password` | POST | 修改管理员密码（Argon2id → `secrets/admin_password.hash`，旧会话全部失效） |
| `/health` | GET | 健康检查（无需认证） |
| `/live` | GET | 进程存活探针（无需认证，不检查外部平台） |
| `/ready` | GET | 就绪探针（无需认证；检查存储与 bot 连接，未就绪返回 503） |
| `/system` | GET | 系统信息（CPU、内存） |
| `/bots` | GET | bot 实例列表（配置 + 运行状态，支持分页/`?platform=`） |
| `/bots/platforms` | GET | 已注册的 transport 类型（新建 bot 的下拉数据源） |
| `/bots/{id}` | GET/PATCH/DELETE | 单个实例：读取/修改/删除 |
| `/bots/{id}/repair` | POST | 重读 `bots.yaml` → 停止 → 重新初始化并连接（改完凭据没生效时用） |
| `/bots/{id}/login` | GET | 扫码登录进度（微信）：状态 + **服务端渲染的二维码 SVG** |
| `/bots/cleanup` | POST | 清理已停用 / 缺凭据的实例；`{"dry_run": true}` 只预览 |
| `/bots/{id}/start`、`/bots/{id}/stop` | POST | 按实例启停（需 `bots.yaml` 有定义） |
| `/adapters/{platform}/start`、`/adapters/{platform}/stop` | POST | 按 **transport 类型**启停该类型下**全部**实例（幂等；无实例 → 404） |
| `/adapters/{platform}/status` | GET | 该类型的运行时状态：单实例返回实例摘要，多实例返回聚合 + `instances[]` |
| `/messages/send` | POST | 发送消息（`target: "<bot_id>:<chatId>"`；该平台只有一个实例时可只写平台名） |
| `/messages/batch-send` | POST | 批量发送 |
| `/messages/{id}` | PUT | 编辑消息 |
| `/messages/{id}` | DELETE | 删除消息 |
| `/messages` | GET | 消息历史 |
| `/callbacks/answer` | POST | 应答内联键盘回调 |
| `/sessions` | GET | 会话列表 |
| `/sessions/{key}` | GET | 会话详情 |
| `/sessions/{key}` | PUT | 重命名会话（自定义显示名 `custom_name`） |
| `/sessions/{key}/export` | GET | 导出会话数据 |
| `/sessions/{key}` | DELETE | 删除会话（同时删除该会话的消息与投递记录） |
| `/sessions/batch-delete` | POST | 批量删除会话（`{"keys":[…]}`，≤200 条；`skipped` 说明未删原因） |
| `/chats/{platform}` | GET | 聊天列表 |
| `/chats/{platform}/{chat_id}` | GET | 聊天详情 |
| `/config` | GET/PUT | 获取/更新配置 |
| `/api-keys` | GET/POST | 列出/创建 API Key |
| `/api-keys/types` | GET | 查看 API Key 类型 |
| `/api-keys/{id}` | DELETE | 吊销 API Key |
| `/api-keys/{id}/purge` | DELETE | 彻底删除 API Key |
| `/api-keys/{id}/debug` | POST | 调试模拟：状态 / 接口权限 / Target 授权 / 配额（无副作用，不需要明文 Key） |
| `/subjects/{subject_id}/target-grants` | GET/POST | 查询/创建 Subject 的目标授权（`bot_id` + `chat_id` + `actions`） |
| `/subjects/{subject_id}/target-grants/{grant_id}` | DELETE | 删除目标授权 |
| `/plugins` | GET | 已安装插件（含加载失败清单与原因） |
| `/plugins/catalog` | GET | 市场目录（`?query=` 搜索，5min 缓存） |
| `/plugins/install` | POST | 安装插件（body: `publisher/name` + `channel`；首次未信任发布者返回 `needsTrustConfirmation`） |
| `/plugins/{name}` | DELETE | 卸载插件 |
| `/plugins/{name}/enable` | POST | 启用插件（立即注册并启动，失败自动回滚） |
| `/plugins/{name}/disable` | POST | 禁用插件（立即停止它提供的 bot 实例） |
| `/metrics` | GET | Prometheus 指标 |
| `/logs` | GET | 实时日志流（环形缓冲 5000 条） |
| `/swagger` | GET | 说明页：API 文档已移至管理后台「API 文档」标签页 |
| `/openapi.json` | GET | OpenAPI 3.1 Schema |
| `/ws` | GET | WebSocket 实时事件流 |

**会话显示名（display name）：**

会话的显示名按以下链条自动推导，平台无法可靠命名的会话可被操作者覆盖：

```
custom_name（用户自定义） → chat_name（平台聊天名） → user_name（对端用户名） → label(id)（最终回退）
```

- 各平台自动富化：QQ 解析群成员昵称、飞书私聊以对端用户名命名、Telegram/Discord 使用平台提供的会话标题/成员名。
- 调用 `PUT /api/v1/sessions/{key}` 传入 `custom_name` 即可覆盖显示名（需 `SESSIONS_MANAGE` 权限，记录审计事件 `privacy.session.renamed`）；传空字符串或纯空白则清除自定义名并回退自动推导链。`custom_name` 最长 128 字符。
- 管理后台会话表、发送页目标选择器与 `/chats` 端点优先展示自定义名。

### 7.3 发送消息

```json
POST /api/v1/messages/send
Authorization: Bearer <api-key>
Content-Type: application/json

{
  "target": "telegram:123456789",
  "text": "Hello!",
  "parse_mode": "markdown",
  "media": {
    "media_type": "Image",
    "url": "https://example.com/image.jpg",
    "caption": "图片说明"
  },
  "keyboard": {
    "rows": [
      {"buttons": [{"text": "按钮1", "callback_data": "btn1"}]}
    ]
  },
  "reply_to": "original_msg_id"
}
```

| 字段 | 类型 | 说明 |
|------|------|------|
| `target` | string | `{platform}:{chatId}` 格式（必填） |
| `text` | string | 消息文本（必填，除非有 media） |
| `parse_mode` | string | `markdown` / `html` / `none` |
| `media` | object | 媒体附件（media_type: Image/Audio/Video/Document） |
| `keyboard` | object | 行内键盘按钮 |
| `reply_to` | string | 被回复消息 ID |
| `metadata` | object | 平台特有参数 |

**target 格式：**

| 平台 | 格式 | 示例 |
|------|------|------|
| Telegram | `telegram:{ChatID}` | `telegram:123456789` |
| Discord | `discord:{ChannelID}` | `discord:123456789012345678` |
| 飞书 | `feishu:{ChatID}` | `feishu:oc_xxxxxxxxxxxxx` |
| QQ 群聊 | `qq:group:{GroupID}` | `qq:group:123456` |
| QQ 频道 | `qq:channel:{ChannelID}` | `qq:channel:123456` |
| QQ 私聊 | `qq:user:{UserID}` | `qq:user:123456` |
| 微信 | `wechat:{wxid}` | `wechat:wxid_xxxxxxxx` |

**响应：**
```json
{
  "id": "msg_abc123",
  "status": "sent",
  "messageId": "msg_telegram_98765",
  "timestamp": 1718000000000
}
```

### 7.4 批量发送

```json
POST /api/v1/messages/batch-send

{
  "targets": ["telegram:123456", "discord:789012"],
  "text": "群发公告",
  "parse_mode": "markdown"
}
```

**响应：**
```json
{
  "total": 2,
  "results": {
    "telegram:123456": { "status": "sent", "messageId": "msg_1" },
    "discord:789012": { "status": "failed", "error": "chat not found" }
  }
}
```

### 7.5 编辑与删除消息

```bash
# 编辑消息
curl -X PUT http://localhost:8080/api/v1/messages/{message_id} \
  -H "Authorization: Bearer $API_KEY" \
  -H "Content-Type: application/json" \
  -d '{"target": "telegram:123456", "text": "修改后的消息"}'

# 删除消息
curl -X DELETE http://localhost:8080/api/v1/messages/{message_id} \
  -H "Authorization: Bearer $API_KEY" \
  -H "Content-Type: application/json" \
  -d '{"target": "telegram:123456"}'
```

> 编辑/删除能力因平台而异（微信不支持，QQ 仅频道消息支持）。

---

## 8. WebSocket 实时事件

### 8.1 连接

```javascript
const ws = new WebSocket('ws://localhost:8080/api/v1/ws');

ws.onopen = () => {
  // 连接成功后发送 JSON 帧认证
  ws.send(JSON.stringify({ token: 'your-api-key' }));
};

ws.onmessage = (event) => {
  const msg = JSON.parse(event.data);
  console.log('收到事件:', msg);
};
```

连接凭据需要 `websocketconnect` 接口权限。普通调用方只会收到该 Subject 获得 Target Grant 的目标事件：`message.inbound` 与 `callback.received` 需要 `inbound:read`，`message.sent` 与 `message.failed` 需要 `messages:read`。管理后台动态会话使用显式 `*` 管理权限，可查看所有目标，不需要为每次登录创建 Grant。普通目标事件缺少结构化 `platform` 或 `chat_id` 时会直接丢弃，不会退化为全局广播。

认证成功后客户端需回复心跳 Ping：
```javascript
// 收到服务器 Ping 后回复 Pong
ws.addEventListener('message', (e) => {
  const msg = JSON.parse(e.data);
  if (msg.type === 'ping') {
    ws.send(JSON.stringify({ type: 'pong' }));
  }
});
```

### 8.2 事件格式

```json
{
  "type": "event",
  "event": "message.inbound",
  "data": {
    "platform": "telegram",
    "chat_id": "123456789",
    "text": "Hello!",
    "sender": { "id": "987654", "name": "Alice", "is_bot": false },
    "timestamp": "2026-07-09T11:00:00Z"
  },
  "seq": 1,
  "timestamp": 1720512000000
}
```

### 8.3 事件类型

| 事件 | 说明 |
|------|------|
| `message.inbound` | 收到新消息 |
| `message.sent` | 消息已发送 |
| `message.failed` | 消息发送失败 |
| `adapter.connected` | 实例已连接 |
| `adapter.disconnected` | 实例已断开 |
| `adapter.reconnecting` | 实例正在重连 |
| `adapter.reconnected` | 实例重连成功 |
| `adapter.reconnect_failed` | 实例重连失败 |
| `adapter.error` | 实例异常 |
| `callback.received` | 收到按钮回调 |
| `gateway.started` | 网关启动完成 |
| `gateway.stopping` | 网关正在关闭 |
| `config.changed` | 预留事件常量，当前未启用文件监听，不实际推送（配置变更需审阅后重启生效） |

### 8.4 入站消息数据

```json
{
  "platform": "telegram",
  "chat_id": "123456",
  "chat_type": "Group",
  "message_id": "msg_xxx",
  "thread_id": null,
  "sender": {
    "id": "987654",
    "name": "Alice",
    "username": "alice123",
    "is_bot": false
  },
  "text": "Hello!",
  "mentions": null,
  "mentioned": null,
  "reply_to": null,
  "timestamp": 1720512000000,
  "metadata": null
}
```

### 8.5 原始 Payload 透传

设置 `api.rawPayloadEnabled: true`（或 `EASYBOT_RAW_PAYLOAD_ENABLED=true`），WebSocket 事件会附带 `metadata.raw_payload` 字段（平台原始 JSON）。**仅调试用，默认关闭。**

---

## 9. 管理后台

### 9.1 访问

```
http://localhost:8080/admin
```

### 9.2 设置密码

```bash
export EASYBOT_ADMIN_PASSWORD=your_secure_password
easybot --debug
```

> 未设置密码时管理后台持续拒绝登录，日志输出警告。

### 9.3 功能

- **实例概览** — 所有 bot 实例的实时状态
- **会话管理** — 查看/删除会话，并可为平台无法可靠命名的会话**重命名显示名**（`custom_name`，需 `SESSIONS_MANAGE` 权限）
- **API Key 与 Target Grant 管理** — 创建、轮换、吊销凭据，并按 Subject 管理平台/会话授权
- **实时日志** — 最近 5000 条运行日志（环形缓冲）
- **系统信息** — CPU、内存、运行时间
- **配置查看** — 当前生效的配置
- **🧩 插件管理** — 已装插件列表（含加载失败行与原因）、市场目录（发布者徽标 + 搜索）、安装/卸载/启停、首次安装第三方发布者的信任确认

---

## 10. 生产部署

### 10.1 检查清单

| 检查项 | 说明 |
|--------|------|
| 密钥管理 | 使用环境变量或 Docker secrets，不硬编码 |
| 管理后台密码 | 设置 `EASYBOT_ADMIN_PASSWORD` |
| 数据库 | 生产推荐 PostgreSQL |
| TLS | 配置反向代理（Nginx / Caddy）终止 TLS |
| 监听地址 | 生产 Compose 自动挂载 `deploy/gateway.production.local.yaml`，让容器监听 `0.0.0.0`；Caddy 是唯一公网入口 |
| 资源限制 | Docker 设置 CPU/内存上限 |
| 日志格式 | 使用 JSON 格式输出 |
| 监控 | 启用 Prometheus 指标采集 |

### 10.2 PostgreSQL

```bash
docker compose --profile postgres up -d
```

```yaml
# gateway.local.yaml
storage:
  storageType: "postgres"
  connectionString: "postgresql://user:password@host:5432/easybot"
  poolSize: 10
```

> 首次启动自动执行数据库迁移，无需手动建表。

### 10.3 反向代理 + TLS

```nginx
server {
    listen 443 ssl;
    server_name easybot.example.com;

    ssl_certificate     /etc/ssl/certs/easybot.crt;
    ssl_certificate_key /etc/ssl/private/easybot.key;

    location / {
        proxy_pass http://127.0.0.1:8080;
        proxy_http_version 1.1;
        proxy_set_header Upgrade $http_upgrade;
        proxy_set_header Connection "upgrade";
        proxy_set_header Host $host;
        proxy_set_header X-Real-IP $remote_addr;
        proxy_read_timeout 86400s;
    }
}
```

### 10.4 Prometheus 指标

端点：`/api/v1/metrics`（需认证）

| 指标 | 类型 | 说明 |
|------|------|------|
| `messages_inbound_total` | Counter | 入站消息总数（标签: `platform`、`bot`） |
| `messages_outbound_total` | Counter | 出站消息总数（标签: `platform`、`bot`） |
| `adapter_status` | Gauge | bot 实例状态（1=在线 / 0=离线；标签: `platform`、`bot`） |
| `active_websocket_connections` | Gauge | 活跃 WebSocket 连接数 |
| `http_requests_total` | Counter | **业务** HTTP 请求总数（标签: `method`、`path`、`status`） |
| `http_request_duration_seconds` | Histogram | **业务** 请求耗时分布（标签: `method`、`path`） |
| `probe_requests_total` | Counter | 探针 / 后台轮询请求总数（标签: `path`、`status`） |
| `probe_request_duration_seconds` | Histogram | 探针 / 后台轮询请求耗时（标签: `path`） |

**探针与业务指标是分开的**（#247）：镜像 HEALTHCHECK（30s）、负载均衡探针以及
管理后台的页面轮询（日志页 1s、概览页 5s/10s、指标页 10s）打的是
`/api/v1/live`、`/api/v1/ready`、`/api/v1/health`、`/api/v1/system`、
`/api/v1/metrics`、`/api/v1/logs`。这些请求只记入 `probe_*`，**不再计入**
`http_requests_total` / `http_request_duration_seconds` —— 否则容器空转时
真实请求量被压成零头，延迟直方图的 p50/p95/p99 还会被 ~0ms 样本系统性拉低。
升级后若告警/看板此前混算探针：5xx 比例与 QPS 改用业务指标（数字会变小、更准确），
探针存活与 5xx 改用 `probe_requests_total`（`easybot-alerts.yml` 已内置
`EasyBotProbeFailing`，因为探针不再触发 `EasyBotHighServerErrorRate`）。

### 10.5 Docker 资源限制

```yaml
deploy:
  resources:
    limits:
      cpus: "2"
      memory: 512M
```

### 10.6 安全加固

- 容器：`cap_drop: ALL`、只读根文件系统、`no-new-privileges`
- 密钥：文件权限 chmod 600、日志输出自动掩码
- 认证：Argon2 哈希存储 API Key
- **插件**：生产模式强制 ed25519 签名校验——只装官方市场或已 `plugin trust` 的发布者；**签名证作者 ≠ 代码安全**，插件无沙箱以宿主权限运行，建议容器化兜底（详见 `docs/18 plugin-security.md`）。未签名/未信任插件需设 `plugins.allowUntrusted: true` 才可加载。

---

## 11. 常见问题

| 问题 | 解决方法 |
|------|----------|
| Docker 构建慢 | 利用缓存挂载，或使用预编译二进制 |
| bot 未连接 | 在管理后台看该实例的「最近错误」；检查凭据是否有效，或用 `--debug` 查看日志 |
| 收不到消息 | 确认实例状态为「运行中」；确认 WebSocket 已认证；检查平台权限配置 |
| WebSocket 不稳定 | 缩短心跳间隔（`api.websocket.heartbeatIntervalSecs: 15`） |
| 切换 SQLite→PostgreSQL | 配置 `storage.storageType: "postgres"`，数据需手动迁移 |
| 更新配置 | 修改受版本控制的配置并执行滚动重启；运行时 PUT 会返回 409 |

---

## 12. 故障排查

### 12.1 日志级别

| 级别 | 颜色 | 用途 |
|------|------|------|
| TRACE | 灰色 | 最详细调试（心跳包等） |
| DEBUG | 蓝色 | 消息收发信息 |
| INFO | 绿色 | 正常运行信息 |
| WARN | 黄色 | 需注意但不影响运行 |
| ERROR | 红色 | 需要处理的错误 |

### 12.2 常见错误

| 错误 | 原因 | 解决 |
|------|------|------|
| `token invalid or expired (11244)` | QQ Token 过期/不存在 | 自动刷新并重试一次；若持续，检查 `QQ_APP_ID` / `QQ_CLIENT_SECRET` 是否正确 |
| `401 Unauthorized` | API Key 无效或已过期 | 在管理后台检查对应业务 Key状态并按需轮换 |
| `PrivilegedGatewayIntent` | Discord 未启用 Gateway Intents | 开发者后台开启 MESSAGE CONTENT INTENT |
| bot 启动失败 | 平台凭据无效 | 在管理后台「编辑」重新填凭据，或检查 `secrets/` 下的密钥文件 |
| 生产环境 TLS 检查失败 | Release build 未配置 TLS | 配置反向代理并设置 `EASYBOT_ALLOW_PLAINTEXT=true`，或启用 `server.tls` 内置 TLS（certFile/keyFile） |
| 生产拒绝未签名插件 | 手放的插件未验签 | `easybot plugin install` 重装（带签名），或设 `plugins.allowUntrusted: true` |
| `Signature verification failed` | 插件签名不匹配/发布者不受信任 | `plugin trust <publisher>` 或走市场重装 |
| `ABI version mismatch` | 插件用旧版 SDK 编译 | 用当前 SDK 重编插件 |

### 12.3 调试命令

```bash
easybot --debug                              # 启用 DEBUG 日志
easybot plugin inspect <name>                # 检查插件（清单/签名状态/加载错误）
easybot plugin list                          # 查看已装插件加载状态
curl http://localhost:8080/api/v1/logs       # 查看实时日志
curl http://localhost:8080/api/v1/bots       # 查看 bot 实例状态
curl http://localhost:8080/api/v1/plugins    # 查看插件加载状态（含失败原因）
```

### 12.4 获取帮助

- **GitHub Issues**: [github.com/EasyIndie/EasyBot/issues](https://github.com/EasyIndie/EasyBot/issues)
- **项目文档**: `docs/` 目录和 [README.md](../README.md)
- **提交 Bug 报告**: 请附带日志、配置（掩码后）和复现步骤

---

## 13. 升级更新

### 13.1 自动更新（二进制部署）

```bash
# 检查可用更新（显示版本号、数据库迁移、破坏性变更）
easybot check-update

# 执行更新（自动备份 + 二进制替换 + 数据库迁移）
easybot update

# 跳过确认提示（用于自动化脚本）
easybot update --yes

# 回滚到上一个版本
easybot rollback
```

更新流程说明：
1. `check-update`：对比当前版本与 GitHub 最新发布版本，显示迁移计划和破坏性变更
2. `update`：预检（磁盘/权限/Docker 检测）→ 备份二进制+数据库+配置 → 下载新二进制 + SHA256 校验 → 替换二进制 → 服务路径更新 → 验证新二进制
3. 校验在**提交前**执行（Windows 上对新 exe 暂存文件），任何步骤失败自动回滚并清理残留
4. 更新完成后需重启服务生效；重启后新版本执行数据库迁移，可在日志看到实际应用的迁移清单

> **自定义目录**：`--dir` 是全局参数，对 `update` / `check-update` / `rollback` 同样生效
> （`easybot update --dir <home>`）。部署目录非默认时务必显式指定。

> **Windows 差异**：运行中的 exe 被进程锁定无法原地覆盖，`update`/`rollback` 走「暂存 → 分离辅助脚本两步替换」：
> 先停服务（`manage-service.ps1 stop`）→ 执行 `update` → 等待 `{home}/.update/swap-result-*.txt` 出现 `OK` → 再启动服务。
> 详见 `docs/other/windows-deployment.md` 第 9 节。

### 13.2 Docker 部署更新

```bash
docker compose pull && docker compose up -d
```

### 13.3 升级后重启

| 部署方式 | 重启命令 |
|---------|---------|
| systemd | `sudo systemctl restart easybot` |
| launchd | `./easybot.sh restart` |
| Windows NSSM | `manage-service.ps1 restart` |
| 管理脚本 | `./easybot.sh restart` |
| Docker | `docker compose restart` |
| 直接运行 | 重新启动 `easybot` 进程 |

---

## 附录

### A. 快速参考卡

```bash
# 启动
easybot --init                      # 首次初始化
vim ~/.easybot/.env                 # 填入令牌
easybot --debug                     # 开发模式
docker compose up -d                # Docker 部署

# 消息发送
API_KEY='eb_...' # 管理后台创建并安全保存的业务 Key
curl -X POST http://localhost:8080/api/v1/messages/send \
  -H "Authorization: Bearer $API_KEY" \
  -H "Content-Type: application/json" \
  -d '{"target": "telegram:123456", "text": "Hello"}'

# bot 实例管理（配置 + 运行状态）
curl http://localhost:8080/api/v1/bots \
  -H "Authorization: Bearer $API_KEY"

# 健康检查
curl http://localhost:8080/api/v1/health

# WebSocket 监听
wscat -c ws://localhost:8080/api/v1/ws
> {"token": "YOUR_API_KEY"}
```

### B. 平台凭据速查

| 平台 | 需要什么 | 获取地址 |
|------|---------|----------|
| Telegram | Bot Token | [@BotFather](https://t.me/BotFather) |
| Discord | Bot Token | [Discord Developer Portal](https://discord.com/developers/applications) |
| 飞书 | App ID + App Secret | [飞书开放平台](https://open.feishu.cn/app) |
| QQ | App ID + Client Secret | [QQ 开放平台](https://bot.q.qq.com/) |
| 微信 | 扫码登录（新建 `platform: wechat` 的 bot 后在 Bots 页点「扫码登录」） | 手机上确认即可 |

---

*最后更新：2026-12-16 · EasyBot v0.0.57*
