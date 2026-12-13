# SOP：测试环境凭据配置与多平台多 bot 验收

> 目标：**从零开始 3 条命令**跑通「配凭据 → 起测试实例 → 验收隔离 → 泄漏自检」，
> 全程凭据不进仓库、不进聊天、不进 shell 历史。
>
> 执行层：`scripts/testenv.sh`（薄封装）+ `scripts/testenv/*.py`（只读文件名、输出全脱敏）。
>
> **参数/默认值速查**（目录布局、全部环境变量、每子命令副作用、生成的 `gateway.yaml`/`bots.yaml`、
> 各平台凭据形态、凭据包格式与校验、验收口径）：[`docs/20 test-environment.md`](../20%20test-environment.md)。
>
> 已有凭据包（换机器/同事机器）时不必走 §1，直接跳 §2：`bootstrap --in <包>` 一条命令。

## 0. 前置（每台机器一次）

```bash
wsl                      # 必须在 WSL 里：$HOME 是 ext4，0600 才生效
cd /mnt/e/dev/EasyBot
cargo build --features "default,plugin-system"
```

## 1. 标准流程（3 条命令）

```bash
bash scripts/testenv.sh secrets      # ① 录入凭据（逐个 bot，回车不回显）
bash scripts/testenv.sh init         # ② 生成 gateway.yaml + bots.yaml
bash scripts/testenv.sh verify       # ③ 起实例 → 隔离矩阵 → 泄漏审计
```

`verify` 通过会打印 `验收通过`；结束用 `bash scripts/testenv.sh stop`。

> 录入只在**第一次**建立环境时需要。之后换机器用 §2 的凭据包，不用再逐条录。

### ① 录入凭据

```bash
# 交互（推荐）：一条命令一个 bot
bash scripts/testenv.sh secrets --id telegram-test --platform telegram
bash scripts/testenv.sh secrets --id feishu-test   --platform feishu   # 问 app_id + app_secret
bash scripts/testenv.sh secrets --id qq-test       --platform qq
bash scripts/testenv.sh secrets --id discord-test  --platform discord

# 或从环境变量/密码管理器导入（值不回显）
bash scripts/testenv.sh secrets --from-env telegram-test=TELEGRAM_TEST_TOKEN
op run --env-file=.env.op -- bash scripts/testenv.sh secrets --from-env tg=TG_TOKEN

# 核对（输出只有文件名/大小/权限，可安全贴给协作者或 AI）
bash scripts/testenv.sh secrets --verify
```

落点：`~/.easybot-test/secrets/<id>.token`（0600）+ `<id>.app_id`（飞书/QQ，标识符）。

### ② 生成配置

```bash
bash scripts/testenv.sh init            # 保留已存在的 bots.yaml
bash scripts/testenv.sh init --force    # 重新按 secrets/ 生成
```

`init` 会做**占用检测**：若某凭据正被本机其它实例（生产容器/进程）持有，该 bot 自动写成
`enabled: false`，避免与生产抢同一个 bot 会话。要塞满全部 bot，先看 §4。

生成的 `bots.yaml` 只有 `tokenFile:` 路径与 `app_id` 标识符，不含任何密钥。

### ③ 验收

```bash
bash scripts/testenv.sh verify
```

依次执行并把结果打印出来：

| 步骤 | 内容 |
|---|---|
| 启动 | 后台起测试实例（默认 `127.0.0.1` + 自动空闲端口），等待 `/live` |
| 状态表 | 每个 bot 的 `STATE / HEALTH / CONNECTED / LAST ERROR`（错误已脱敏） |
| 隔离矩阵 | enabled 全连接 / dataDir 互不相同 / 同平台多实例 `/adapters` 计数 / metrics `bot` 标签 / 未授权目标 403 / 停一个实例不影响其它 |
| 泄漏审计 | `server.log`、`/api/v1/bots`、`/api/v1/config`、`/api/v1/logs`、`bots list` 五处断言无凭据值、无 token 形态 |
| 页面全功能（`testenv.sh web`） | 5 个页面 200、JS 引用的 DOM id 全部存在、UI 调用的 25 个端点无 5xx、`server.rs` 路由 ↔ OpenAPI 双向 0 差异、每个 operation 有 tag/summary；再跑 bot/session/api-key/config 的写操作流程 |

单条命令：

```bash
bash scripts/testenv.sh web           # 页面/DOM 契约/OpenAPI 审计 + 写操作全流程
bash scripts/testenv.sh status        # 状态表
bash scripts/testenv.sh check         # 权限 + 占用 + doctor（不起服务）
bash scripts/testenv.sh stop
bash scripts/testenv.sh clean --yes   # 删除 ~/.easybot-test（含凭据）
```

## 2. 换机器 / 新设备：加密凭据包（一条命令）

逐条录入只用于第一次建环境。之后换机器（新笔记本、重装 WSL、给同事复现）用凭据包：
旧机器导出一次，新机器导入一次 —— 不用重新问任何 token。

### 旧机器：导出

```bash
bash scripts/testenv.sh export                                   # → ~/.easybot-test-export/*.ebx
bash scripts/testenv.sh export --only telegram-test,feishu-test  # 只导出部分 bot
```

- 默认 **AES-256-CBC + PBKDF2 600k**，口令在终端里不回显问两次（或 `EASYBOT_TEST_BUNDLE_PASSWORD=<口令>`）；
- 包内 = `secrets/` 下全部 `<id>.token` + `<id>.app_id`，**外加** `bots.yaml` 里管理后台建的 bot 的
  `app_id`（它不落 `secrets/`，不带上的话新机器 feishu/qq 会缺 app_id）；
- 导出后打印包内清单（id/平台/字节数，**不含值**）、大小、sha256，以及新机器要执行的那一行；
- `--plaintext` 导出未加密 JSON（自己负责传输方式；仍是 0600）。

### 新机器：导入

```bash
git clone <repo> && cd EasyBot && cargo build --features "default,plugin-system"
bash scripts/testenv.sh bootstrap --in /path/to/easybot-testenv-xxx.ebx
```

`bootstrap` = **导入 → 生成配置 → 体检**：

1. 解密（口令不回显）→ 校验 schema / 校验和 / id 规则（`[a-z0-9_-]{1,32}`、必须以平台名开头）；
2. 原子写入 `<id>.token`（0600）+ `<id>.app_id`，目录 0700；**同名文件默认拒绝覆盖**（`--force` 才覆盖）；
3. `init --force`：端口/口令/绝对路径**按本机重新推导**；
4. `doctor` 体检 + 打印启动方式。

只想要某几步：`bash scripts/testenv.sh import --in <包> [--force] [--init]`。

### 为什么不直接拷 `~/.easybot-test` 目录

| 直接拷贝目录 | 凭据包 |
|---|---|
| `bots.yaml` 里 `tokenFile` 是**旧机器绝对路径** → 新机器拒绝启动 | 只搬密钥，路径/端口/口令重新生成 |
| 明文散落多文件，容易误 commit | 单文件 + 口令加密，sha256 可核对 |
| 带上 `data/`、`logs/`、`pid` 等无关状态 | 只有凭据 |

### 包的安全边界

- 包内含**真实凭据**：不 commit、不贴聊天/issue，口令与包分开传递（包走网盘，口令走口头/密码管理器）；
- 传过包的机器都算「知道过凭据」；长期共享请用 1Password / `op run`，并定期在平台侧 revoke；
- 导入后自动跑 `setup-test-secrets.sh --verify` 复核权限（0600 / 非符号链接）；
- 自检：`bash scripts/test-testenv-bundle.sh`（假凭据，发版预检会跑）。

## 3. 安全红线（这套流程已内置校验）

| 红线 | 保障 |
|---|---|
| 凭据不入库 | `.gitignore` 覆盖 `bots.yaml`、`**/secrets/`、`*.token`、`*.secret` |
| 凭据不进聊天/PR | 只录到仓库外 0600 文件；`scripts/check-secrets.sh` 在 push / preflight 门禁扫描 |
| 换机器不产生“半套”环境 | `testenv.sh export|import` 单文件包：原子写入、整体校验后再落盘、默认不覆盖、拒绝符号链接/路径穿越 |
| 日志不泄漏 | `easybot_core::util::redact_secrets()` 在适配器错误进日志/状态/事件前脱敏；`testenv verify` 会断言 |
| 输出可分享 | `--verify`、`status`、`verify` 的输出只含文件名/权限/状态，不含密钥 |
| 误用生产凭据 | `init` 的占用检测 → 自动 `enabled: false`；`check` 会指出占用者 |

## 4. 什么时候需要停生产容器（以及怎么安全停/恢复）

只有当你想测的 bot 凭据**已被本机某个实例持有**时（`testenv.sh check` 会指出），
例如生产容器 `orzmc-easybot` 用了 `feishu-test` / `qq-test` 的凭据。
同一凭据并发连接会导致：Telegram 409 抢更新、Discord 双 identify 互踢、QQ invalid session。

```bash
# 1) 先确认它是什么（只读）
docker inspect orzmc-easybot --format '{{.Name}} {{.Image}} {{.HostConfig.RestartPolicy.Name}}'
# 2) 停（restart=unless-stopped 不会自动拉起，需手动 start）
docker stop orzmc-easybot
# 3) 重新生成配置（此时凭据空闲，会被 enabled: true）
bash scripts/testenv.sh init --force
# 4) 验收
bash scripts/testenv.sh verify
# 5) 收尾：先停测试实例，再恢复生产（顺序不能反，否则抢会话）
bash scripts/testenv.sh stop
docker start orzmc-easybot && docker ps --filter name=orzmc-easybot
```

> 停机窗口尽量短；窗口内该 bot 的消息会落在测试库（`~/.easybot-test/data/gateway.db`），
> 不会进入生产库。恢复后生产从新的 offset 继续，窗口内的消息不会重投。

## 5. 常见问题

| 现象 | 原因 / 处理 |
|---|---|
| `bots.yaml must not grant group or other permissions` | 别把测试目录放 `/mnt/*`（9p 不持久），用默认 `~/.easybot-test` |
| `init` 后某些 bot 是 disabled | 占用检测命中（正被生产实例使用）→ 见 §4，或换独立测试应用 |
| `verify` 里某 bot 一直不 Connected | 跑 `testenv.sh status` 看 `LAST ERROR`；`InvalidToken/401` → 凭据失效；`Invalid session` → 同凭据被别处占用 |
| `doctor` 报 port 被占用 | 测试实例已在跑（正常）；否则 `init --force` 会重新挑空闲端口 |
| 想换端口 | `bash scripts/testenv.sh init --force --port 19090` |
| 想彻底清空 | `bash scripts/testenv.sh clean --yes`，并到平台侧 revoke 测试 bot |

## 5.1 发版前自动验收

`scripts/release-preflight.sh` 会**自动**跑 `testenv.sh web`（页面 / DOM 契约 / API /
OpenAPI / 写操作流程），条件是本机存在 `~/.easybot-test/{gateway.yaml,bots.yaml}`：

- 有配置 → 启动测试实例 → 跑完整验收 → 只停掉「本次预检启动的」实例
- CI / 未配凭据 → 打印 `⏭ 跳过管理后台验收`，**不阻断**发版
- 想临时关掉：`EASYBOT_PREFLIGHT_SKIP_WEB=1 bash scripts/release-preflight.sh`

## 5.2 已知某个 bot 凭据待换时怎么验收

`verify` 的默认期望是「所有 `enabled` 实例都 Connected」。如果某个 bot 的凭据正在更换
（例如平台上被 revoke 了），可以先把它排除出期望集合：

```bash
bash scripts/testenv.sh verify --allow-partial
```

输出会 **明确列出被排除的实例与原因**（`WARN`，不是静默跳过），其余矩阵
（同平台多实例、`/bots?platform=`、metrics 覆盖、授权 403、生命周期隔离、泄漏审计）
照常全量验证。长期状态请修凭据，而不是长期挂 `--allow-partial`。

> 一轮验收只登录一次：`/admin/login` 有速率限制（5 次/分钟、burst 2），而
> `verify` 会连着跑 status → isolation → leak_audit。脚本现在先签一个管理会话并通过
> `EASYBOT_TEST_KEY` 传给子脚本（`scripts/testenv/_auth.py` 也会在 429 时按
> `Retry-After` 退避重试），不会再把「自己把自己限流」显示成验收失败。

> 泄漏审计只匹配**凭据本身**的形态（Telegram token / Discord token / `QQBot ...`）。
> 飞书 `cli_...` 是 **App ID**（公开标识符，没有 App Secret 无法使用），
> `/api/v1/bots` 故意返回它供管理后台展示/编辑，因此不算泄漏；真正的 secret
> 由「读取 `secrets/*.token` 内容并在各处输出里搜索」这条硬检查覆盖。

## 6. 变更记录

| 日期 | 变更 |
|---|---|
| 未发布 | 新增 §2 换机器：`testenv.sh export`（AES-256-CBC/PBKDF2 加密包，可从 `bots.yaml` 补 `app_id`）/ `import`（整体校验后原子写入、默认不覆盖）/ `bootstrap`（新设备一条命令：导入→生成配置→体检）；`setup-test-secrets.sh --from-env` 支持一次多个；自检 `scripts/test-testenv-bundle.sh` |
| v0.0.50 开发期 | `verify --allow-partial` 真正实现（列出被排除的实例与原因，不静默跳过）；一轮验收只登录一次（`scripts/testenv/_auth.py` + `EASYBOT_TEST_KEY`，429 按 `Retry-After` 退避）；泄漏审计只匹配凭据形态（`cli_...` 是飞书 App ID，不算泄漏） |
| v0.0.50 开发期 | 新增 §7 局域网访问：`EASYBOT_TEST_HOST` / `EASYBOT_DEV_HOST`（默认仍 127.0.0.1）+ `scripts/lan-expose.sh`（WSL2 NAT 转发/防火墙，自动识别 mirrored 模式） |
| v0.0.49 开发期 | 首次落地：`testenv.sh`（secrets/init/check/start/stop/status/verify/clean）+ 占用检测 + 泄漏审计；并修复「Telegram 错误日志带 bot token」的泄漏 |

## 7. 局域网访问本机测试实例

默认监听 `127.0.0.1`（只有本机能打开）。想在手机/另一台电脑上看管理后台，把监听改成
`0.0.0.0`：

```bash
# 测试实例（~/.easybot-test）——只改监听地址，**不动 bots.yaml**
bash scripts/testenv.sh host 0.0.0.0     # 已在运行会自动重启，并打印可用地址
bash scripts/testenv.sh host 127.0.0.1   # 切回仅本机

# 管理后台开发服务器（热模板，make ui）
EASYBOT_DEV_HOST=0.0.0.0 make ui
```

启动后脚本会打印：

```
 本机      : http://127.0.0.1:18080/admin
 局域网    : http://192.168.0.33:18080/admin
```

> **不要**为了改监听地址跑 `init --force`：它会用 `secrets/*.token` **全量重建**
> `bots.yaml` —— 手填的 `extra.app_id`（飞书/QQ 必需）、插件 bot、手工调过的
> `enabled` 都会丢（v0.0.50 开发期踩过）。`host` 子命令只改 `server.host` 一行。
>
> 确实需要重建时：`init --force` 现在会先把现有 `bots.yaml` 备份成
> `bots.yaml.bak-<时间戳>`，但仍需人工比对补回手填字段。

### 7.1 Windows + WSL2（本项目默认开发环境）

WSL2 有两种网络模式，差别决定「绑 0.0.0.0 够不够」：

| 模式 | 现象 | 局域网访问 |
|---|---|---|
| **NAT**（默认） | WSL 有独立虚拟网卡（`172.x`），`hostname -I` 只有内网段 | Windows 主机可用 `127.0.0.1`；**其它设备不行** → 需 Windows 侧端口转发 |
| **mirrored**（`networkingMode=mirrored`） | WSL 直接持有主机的 LAN IP（如 `192.168.0.33`） | 绑 `0.0.0.0` 即可，**不需要**转发 |

先看当前是哪一种、以及该怎么做：

```bash
bash scripts/lan-expose.sh status
```

NAT 模式下加转发（会弹 UAC，自动先删后加，因为 WSL 重启后 IP 会变）：

```bash
bash scripts/lan-expose.sh add 18080
# 等价于在管理员 PowerShell 里执行：
#   netsh interface portproxy add v4tov4 listenport=18080 listenaddress=0.0.0.0 #     connectport=18080 connectaddress=<WSL IP>
#   New-NetFirewallRule -DisplayName "EasyBot dev 18080" -Direction Inbound #     -Action Allow -Protocol TCP -LocalPort 18080
```

撤销：`bash scripts/lan-expose.sh remove 18080`。只想看要执行的命令：
`bash scripts/lan-expose.sh print 18080`。

> **WSL 重启后** NAT 模式的 IP 会变，`lan-expose.sh add` 需要重跑一次（脚本幂等）。
> mirrored 模式没有这个问题。

### 7.2 安全边界（别忽略）

管理后台走的是 **HTTP 明文**：

- 同网段的任何人都能抓到登录口令与 API Key —— 只用在家里的 LAN / 隔离测试网段；
- 对外开放前把默认口令换掉：`EASYBOT_TEST_PASSWORD='<强口令>'`（`init --force` 会写进
  `gateway.yaml` 的 `adminPassword`，测试实例本身允许短口令，生产门禁要求 ≥12 位）；
- 用完 `bash scripts/testenv.sh stop`；`lan-expose.sh remove <port>` 撤销转发；
- 需要长期对外提供访问时，应该走 **TLS 反向代理**（见 `docs/01` §6.7），而不是把
  测试实例直接暴露出去。
