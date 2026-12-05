# SOP：测试环境凭据配置与多平台多 bot 验收

> 目标：**从零开始 3 条命令**跑通「配凭据 → 起测试实例 → 验收隔离 → 泄漏自检」，
> 全程凭据不进仓库、不进聊天、不进 shell 历史。
>
> 执行层：`scripts/testenv.sh`（薄封装）+ `scripts/testenv/*.py`（只读文件名、输出全脱敏）。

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

## 3. 安全红线（这套流程已内置校验）

| 红线 | 保障 |
|---|---|
| 凭据不入库 | `.gitignore` 覆盖 `bots.yaml`、`**/secrets/`、`*.token`、`*.secret` |
| 凭据不进聊天/PR | 只录到仓库外 0600 文件；`scripts/check-secrets.sh` 在 push / preflight 门禁扫描 |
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

## 6. 变更记录

| 日期 | 变更 |
|---|---|
| v0.0.49 开发期 | 首次落地：`testenv.sh`（secrets/init/check/start/stop/status/verify/clean）+ 占用检测 + 泄漏审计；并修复「Telegram 错误日志带 bot token」的泄漏 |
