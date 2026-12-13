# 用真实凭据做本机多平台多 bot 测试（凭据不落地仓库、不进聊天）

> 目标：把真实机器人凭据交给**本机网关进程**做联调，同时保证
> ① 密钥不进 git / 不进聊天记录 / 不进 shell 历史；② 能覆盖多平台、同平台多实例；
> ③ 测试结束可一键核对「没有泄漏」。
>
> **配置/参数速查**（目录布局、环境变量、凭据包格式、验收口径）：
> [`docs/20 test-environment.md`](../20%20test-environment.md)；
> 操作步骤：[`docs/other/test-env-sop.md`](test-env-sop.md)。

## 0. 三条铁律

1. **不要**把 token 粘贴到聊天、issue、PR、commit message、截图里。
   已经贴过的 → 立刻在平台上 revoke 并重新签发。
2. 密钥只存在于**仓库之外**的 0600 文件（见下），仓库里只出现**路径引用**。
3. 测试用**专用 bot**（新建的 token），不要用生产 bot；权限与可见范围按测试需要最小化。

## 1. 推荐方式：`tokenFile`（首选）

> **必须在 WSL 里执行**（不是 Git Bash / PowerShell）：凭据要落在网关进程能读到的
> `$HOME` 下，且需要真实的 0600 权限；`/mnt/e`（9p）上 chmod 不持久。
>
> ```bash
> wsl            # 从 Windows 进入 WSL
> cd /mnt/e/dev/EasyBot
> ```

### 逐个 bot 录入（回车不回显、不进 shell 历史）

```bash
bash scripts/setup-test-secrets.sh --id telegram-work  --platform telegram
#   Telegram bot token（BotFather 给的 123456:AA...）：  ← 粘贴后回车，屏幕不显示
#   ✓ telegram-work.token（46 B, 0600）

bash scripts/setup-test-secrets.sh --id telegram-sales --platform telegram   # 同平台第二实例
bash scripts/setup-test-secrets.sh --id discord-test   --platform discord
bash scripts/setup-test-secrets.sh --id feishu-test    --platform feishu
#   飞书 app_id（cli_ 开头）：      ← 标识符，会写进 bots.yaml 的 extra.app_id
#   飞书 app_secret：               ← 密钥，只进 tokenFile
bash scripts/setup-test-secrets.sh --id qq-test        --platform qq
#   QQ 机器人 AppID：
#   QQ AppSecret（client_secret）：
```

不带 `--id/--platform` 也可以，脚本会先问这两项。任何一项直接回车 = 跳过。

> **id 请用 `<platform>-<后缀>` 命名**（`telegram-work` / `feishu-test`）：
> `--print-bots-yaml` 靠前缀推断 `platform`，否则生成的模板里 platform 需要手改。

### 批量/脚本化（凭据已在环境变量或密码管理器里时）

```bash
# 从环境变量导入：值同样不回显、不落 shell 历史
TELEGRAM_WORK_TOKEN=... bash scripts/setup-test-secrets.sh --from-env telegram-work=TELEGRAM_WORK_TOKEN

# 一次导入多个（同一台机器上补齐所有 bot）
TELEGRAM_A=... TELEGRAM_B=... FEISHU_S=... bash scripts/setup-test-secrets.sh \
  --from-env telegram-work=TELEGRAM_A telegram-sales=TELEGRAM_B feishu-test=FEISHU_S

# 1Password：让值只存在于子进程环境
op run --env-file=.env.op -- bash scripts/setup-test-secrets.sh --from-env telegram-work=TELEGRAM_WORK_TOKEN
```

### 整包迁移（换机器 / 新设备 / 给同事复现：**一条命令**）

逐条录入只在第一次建环境时需要。之后用 `testenv.sh` 的凭据包：

```bash
# 旧机器：导出（AES-256-CBC + PBKDF2 600k；口令不回显问两次）
bash scripts/testenv.sh export                        # → ~/.easybot-test-export/*.ebx
bash scripts/testenv.sh export --only telegram-work   # 只带部分 bot

# 新机器：clone + build 之后，一条命令建好整套环境
bash scripts/testenv.sh bootstrap --in easybot-testenv-xxx.ebx
```

- 包内只有凭据（`<id>.token` / `<id>.app_id`），**不含** `bots.yaml`：`tokenFile` 是绝对路径，
  跨机拷贝必然失效；`bootstrap` 会按新机器重新推导路径/端口/口令；
- 管理后台建的 bot 的 `app_id` 存在 `bots.yaml` 而非 `secrets/`，导出时会从那里补上（缺了 feishu/qq 连不上）；
- 导入会先整体校验（schema/校验和/id 规则/符号链接/路径穿越）再原子写入，默认不覆盖同名文件（`--force`）；
- 口令与包分开传递；包本身仍视为“含真实凭据”。

> 自检：`bash scripts/test-testenv-bundle.sh`（只用假凭据，发版预检会跑）。
> 完整 SOP：`docs/other/test-env-sop.md` §2。

### 核对与生成配置

```bash
# 1) 核对权限（输出只有文件名/大小/权限，可安全贴给协作者或 AI）
bash scripts/setup-test-secrets.sh --verify

# 2) 生成 bots.yaml 模板（不含任何密钥，只有 tokenFile 路径 + app_id 标识符）
bash scripts/setup-test-secrets.sh --print-bots-yaml > /tmp/bots.yaml
install -m 600 /tmp/bots.yaml ~/.easybot-test/bots.yaml

# 3) 体检（校验 tokenFile 权限 / schema / 平台是否注册 / 端口）
easybot --dir ~/.easybot-test doctor
```

默认目录 `~/.easybot-test/secrets/`（0700），文件 0600：

```
~/.easybot-test/secrets/
├── telegram-work.token     # BotFather token
├── telegram-sales.token
├── feishu-test.app_id      # 标识符（非密钥）
├── feishu-test.token       # app_secret
├── qq-test.app_id
└── qq-test.token           # AppSecret / client_secret
```

`bots.yaml` 只写引用：

```yaml
version: 1
bots:
  - id: telegram-work
    platform: telegram
    enabled: true
    tokenFile: /home/me/.easybot-test/secrets/telegram-work.token
    dataDir: bots/telegram-work

  - id: telegram-sales            # 同平台第二个实例（必须各自独立 token）
    platform: telegram
    tokenFile: /home/me/.easybot-test/secrets/telegram-sales.token
    dataDir: bots/telegram-sales

  - id: feishu-test
    platform: feishu
    tokenFile: /home/me/.easybot-test/secrets/feishu-test.token
    extra:
      app_id: cli_xxxxxxxxxxxxxxxx      # app_id 是标识符，可以出现在配置里
```

校验规则（不满足直接拒绝启动）：

| 项 | 要求 |
|---|---|
| 文件类型 | 普通文件（**符号链接拒绝**） |
| 权限 | `0600`（group/other 任何权限都拒绝） |
| 大小 | 非空，≤ 64 KiB |
| 路径 | `bots.yaml` 里不能含 `..` |

> 为什么 `tokenFile` 比 `.env` 好：`.env` 会被任何子进程/工具链继承，
> 而 tokenFile 只被网关在读配置时打开一次；两者都不进 git。

## 2. 备选方式

| 方式 | 适用 | 注意 |
|---|---|---|
| **加密凭据包**（`testenv.sh export` / `bootstrap`） | 已有一套可用凭据，换机器/备份/给同事复现 | 单文件 + 口令；只搬密钥，不搬 `bots.yaml` |
| `.env` + `${VAR}` | 变量很多、想让 `bots.yaml` 更短 | `.env` 必须在 `{EASYBOT_HOME}` 下、0600；**不要** `export` 到全局 shell（会被子进程继承） |
| 1Password / `pass` CLI | 已有密钥管理工具 | `op run --env-file=.env.op -- easybot …`：值只存在于子进程环境，连操作者/AI 都看不到明文 |
| Docker secrets | 容器部署 | `tokenFile: /run/secrets/telegram-token`，行为同上 |

## 3. 测试怎么跑（不需要 AI 知道密钥）

```bash
# 准备一个仓库外的测试 home
export EASYBOT_HOME=~/.easybot-test
mkdir -p "$EASYBOT_HOME" && chmod 700 "$EASYBOT_HOME"

# 把第 1 步生成的 bots.yaml 放进去（0600）
install -m 600 /tmp/bots.yaml "$EASYBOT_HOME/bots.yaml"

# 体检（会校验 tokenFile 权限/schema/端口/凭据存在性；输出不含密钥）
easybot doctor

# 启动（管理员密码用环境变量，别写进文件）
EASYBOT_ADMIN_PASSWORD=... EASYBOT_ALLOW_PLAINTEXT=true easybot --dir "$EASYBOT_HOME" --debug
```

AI/协作者只需要你给：**`EASYBOT_HOME` 路径 + `swift` 待测场景**，不需要任何 token 值。
它可以自行执行 `doctor`、`bots list`、API 调用来验证；这些命令的输出都经过脱敏
（见下方"泄漏防线"）。

## 4. 多平台 / 多实例要验什么

| 检查点 | 命令 / 方式 | 期望 |
|---|---|---|
| 每个 bot 独立连接 | `GET /api/v1/bots` | `state` 各自 `Connected`；`connected=true` |
| 同平台不串扰 | 给 A、B 两个 Telegram bot 各发一条消息 | 会话 key 分别为 `A:chat` / `B:chat`；`GET /api/v1/sessions` 两条独立 |
| 出站路由 | `POST /messages/send {"target":"<bot_id>:<chat>"}` | 只有该 bot 发出；另一个 bot 无动作 |
| 指标隔离 | `GET /api/v1/metrics` | `...{platform="telegram",bot="A"}` 与 `bot="B"` 分别计数 |
| 凭据隔离 | `bots list` | 每个 bot 的 CREDENTIAL 是各自的 `file:` 路径 |
| 授权粒度 | 用只授权 `A` 的 API Key 给 `B` 发消息 | `403` |
| 故障隔离 | 停掉 A（`POST /bots/A/stop`） | B 不受影响，A 的会话/消息保留 |

## 5. 泄漏防线（本仓库已有的门禁）

| 防线 | 位置 | 作用 |
|---|---|---|
| `scripts/check-secrets.sh` | `verify-push.sh`、`release-preflight.sh` | 扫描已跟踪/暂存/未跟踪文件里的 token 形态（Telegram/Discord/Slack/GitHub/AWS/JWT/私钥），命中即拒绝推送与发版；**只输出文件:行号，不输出内容** |
| `.gitignore` | 仓库根 | `bots.yaml`、`secrets/`、`*.token`、`*.secret`、`*.pem`、`*.key`、`.easybot-test/` |
| `tokenFile` 校验 | `config/bots.rs` | 拒绝符号链接 / 非 0600 / 空文件 |
| 输出脱敏 | `bots list`、`GET /api/v1/bots`、`BotConfig::redacted()` | 只显示 `file:<path>` 或 `***`；`token_configured: bool` |
| 日志 | 全链路 | 不打印 token；授权头在 TraceLayer 里脱敏 |
| 测试 | `scripts/test-tokenfile-secrets.sh` | 端到端断言：启动成功、`bots list`/API/日志/错误信息都不含密钥、0644 与符号链接被拒 |

发版/推送前会自动跑；也可以手动：

```bash
bash scripts/check-secrets.sh --all        # 全仓
bash scripts/check-secrets.sh --staged     # 只看暂存区
bash scripts/test-tokenfile-secrets.sh     # 凭据链端到端（假凭据，可随时跑）
```

## 6. 收尾

```bash
# 停服务后，删除本地测试凭据（或保留以便下次联调）
rm -rf ~/.easybot-test/secrets

# 不再需要的测试 bot：到平台侧 revoke token（这样即便文件残留也失效）
```

## 7. 常见问题

| 现象 | 原因 / 处理 |
|---|---|
| `bots.yaml must not grant group or other permissions (chmod 600)` | 文件权限不对：`chmod 600`；WSL 下不要放在 `/mnt/*`（9p 不持久），用 `~` 下的目录 |
| `tokenFile` 指向的文件被拒 | 是符号链接，或权限不是 600，或空文件 |
| `doctor` 说 `platform` 未注册 | 该平台适配器没编进二进制（`--features default`）或插件没加载 |
| 两个 bot 用同一 token | 启动直接报错（同平台 token 去重）：Telegram 会 409、Discord 会双 identify |
