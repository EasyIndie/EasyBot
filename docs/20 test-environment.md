# 测试环境（testenv）配置参考

> **查配置看这一页**：目录布局、全部环境变量、`testenv.sh` 每个子命令的副作用、生成的
> `gateway.yaml` / `bots.yaml` 内容、各平台凭据形态、凭据包格式与校验规则、验收口径、排障。
>
> 三份文档的分工：
>
> | 文档 | 用途 |
> |---|---|
> | **本页** `docs/20 test-environment.md` | **配置/参数速查**（要改什么、默认值是什么） |
> | [`docs/other/test-env-sop.md`](other/test-env-sop.md) | 操作 SOP（按步骤做：从零 → 验收 → 收尾） |
> | [`docs/other/local-multi-bot-testing.md`](other/local-multi-bot-testing.md) | 凭据安全策略（真实 token 怎么放、为什么不用 `.env`） |

---

## 1. 前置条件

| 项 | 要求 | 说明 |
|---|---|---|
| 执行环境 | **WSL2 / Linux / macOS 的 ext4 / APFS** | 需要真实的 `chmod 0600`。**不要**放在 `/mnt/c`、`/mnt/e`（9p/DrvFs 不持久，`0600` 会失效） |
| 二进制 | `cargo build --features "default,plugin-system"` | `EASYBOT_BIN` 默认 `target/debug/easybot`；`--features` 缺了插件与管理后台的部分验收会跳过 |
| python3 | ≥ 3.8 | `scripts/testenv/*.py` 只依赖标准库 |
| openssl | ≥ 1.1.1（支持 `-pbkdf2`） | 仅凭据包加密/解密需要；没有就 `export --plaintext` |
| 依赖安装 | `bash scripts/testenv.sh check` 会报缺什么 | 该命令只读，不起服务 |

---

## 2. 目录布局

默认 home：`$EASYBOT_TEST_HOME` = **`~/.easybot-test`**（可覆盖）。

```
~/.easybot-test/                      # 0700
├── gateway.yaml                      # 0600  基础配置（host/port/adminPassword/api.*）
├── gateway.local.yaml                # 0600  可选：手工覆盖（本仓库不生成）
├── bots.yaml                         # 0600  bot 实例定义（唯一真值，tokenFile 只写路径）
├── bots.yaml.bak-<YYYYmmdd-HHMMSS>   # 0600  init --force 前的自动备份
├── secrets/                          # 0700  凭据目录（唯一含明文密钥的地方）
│   ├── telegram-test.token           # 0600  主凭据
│   ├── feishu-test.app_id            # 0600  标识符（非密钥），生成 bots.yaml 时带上
│   ├── feishu-test.token             # 0600  app_secret
│   ├── qq-test.app_id / .token       # 0600
│   ├── bot-<id>.token                # 0600  管理后台建的 bot 的托管命名（导包时归一为 <id>）
│   └── admin_password.hash*          # 0600  页面改密后产生的 Argon2 PHC（不进凭据包）
├── data/gateway.db                   # SQLite（首启自动迁移到当前 schema）
├── bots/<bot_id>/                    # 每个实例的数据目录（dataDir: bots/<bot_id>）
├── logs/  certs/  plugins/           # 运行期产物
├── server.log                        # 测试实例 stdout/stderr（泄漏审计会扫它）
├── testenv.pid                       # 运行中实例的 pid
└── testenv.url                       # 运行中实例的 base URL（永远写 127.0.0.1:<port>）
```

凭据包输出目录：`$EASYBOT_TEST_EXPORT_DIR` = **`~/.easybot-test-export`**（0700），
文件名 `easybot-testenv-<host>-<YYYYmmdd-HHMMSS>.ebx`（0600）。

> 同一凭据**不要**被两处同时持有：生产容器与测试实例抢同一 Telegram bot 会 409/互踢。
> `init` 会做占用检测，命中的 bot 自动写成 `enabled: false`；`check` 会指出占用者。

---

## 3. 环境变量（全部）

| 变量 | 默认 | 作用 | 读取方 |
|---|---|---|---|
| `EASYBOT_TEST_HOME` | `~/.easybot-test` | 测试实例的配置目录（= 应用的 `--dir` / `EASYBOT_HOME`） | `testenv.sh`、`release-preflight.sh` |
| `EASYBOT_TEST_SECRETS` | `$EASYBOT_TEST_HOME/secrets` | 凭据目录 | `testenv.sh`、`setup-test-secrets.sh --dir` |
| `EASYBOT_TEST_PASSWORD` | `test-pass` | `init` 写入 `server.adminPassword` 的值；`status/verify/e2e/web` 用它登录 | `testenv.sh` |
| `EASYBOT_TEST_HOST` | `127.0.0.1` | `init` 写入的监听地址；`0.0.0.0` 供局域网访问（明文 HTTP，仅限受信网络） | `testenv.sh`、`gen_config.py` |
| `EASYBOT_TEST_EXPORT_DIR` | `~/.easybot-test-export` | `export` 的默认输出目录 | `testenv.sh` |
| `EASYBOT_TEST_BUNDLE_PASSWORD` | 未设 | 凭据包口令（非交互/CI）；未设时终端里不回显地问 | `testenv.sh export/import` |
| `EASYBOT_TEST_KEY` | 未设 | 一轮验收复用的管理会话 Key（避免 `/admin/login` 5 次/分钟限流） | `testenv.sh`、`scripts/testenv/_auth.py` |
| `EASYBOT_BIN` | `target/debug/easybot` | 被测二进制路径 | `testenv.sh` |
| `EASYBOT_HOME` | — | `start` 会显式导出为 `$EASYBOT_TEST_HOME` | 子进程（`easybot`） |
| `EASYBOT_ALLOW_PLAINTEXT` | — | `start` 固定注入 `true`：允许 `adminPassword` 明文写在 `gateway.yaml` | 子进程（`easybot`） |
| `TMPDIR` | `/tmp` | 口令文件 / 解密后明文载荷的临时目录（退出即删） | `testenv.sh` |

> 应用侧的配置项（`server.*`、`api.*`、`storage.*`…）不在这里，见
> [`docs/01 user-guide.md`](01%20user-guide.md) §4.3/§4.4。脚本层变量索引见
> [`docs/other/script-env-vars.md`](other/script-env-vars.md)。

---

## 4. 命令参考

```bash
bash scripts/testenv.sh <子命令> [参数]
```

| 子命令 | 参数 | 副作用 | 需要二进制 |
|---|---|---|---|
| `secrets` | `--id <id> --platform <p>` / `--from-env a=A b=B` / `--verify` / `--print-bots-yaml` | 写 `secrets/`（0600，值不回显） | 否 |
| `export` | `[--out FILE] [--only id1,id2] [--plaintext]` | 写一个凭据包（0600）；打印清单 + sha256 | 否 |
| `import` | `--in FILE [--force] [--init]` | 写 `secrets/`；`--init` 追加生成配置 | 否 |
| `bootstrap` | `--in FILE [--force]` | = `import` → `init --force` → `check` | 是（体检） |
| `init` | `[--force] [--port N]` | **重建** `gateway.yaml` + `bots.yaml`（旧文件先备份）；占用中的 bot 写 `disabled` | 否（`--port` 可指定） |
| `check` | — | 只读：凭据权限 → 占用检测 → `doctor` | 是 |
| `start` | — | 后台起实例（`setsid nohup`，等 `/api/v1/live` 最多 20s），写 `testenv.pid`/`testenv.url` | 是 |
| `stop` | — | 停实例（pid 文件；兜底 `pkill -f "easybot --dir <home>"`） | 否 |
| `status` | `[--json]` | 每个 bot 的 `STATE / HEALTH / CONNECTED / LAST ERROR`（错误已脱敏） | 否（需实例在跑） |
| `host` | `<addr>` | **只改** `gateway.yaml` 的 `server.host`；运行中会自动重启生效 | 是（重启时） |
| `verify` | `[--allow-partial]` | 启动 → 状态表 → 隔离矩阵 → 泄漏审计；`--allow-partial` 允许个别 bot 未连接 | 是 |
| `e2e` | `[--timeout 180] [--text-prefix P]` | 等你给每个 bot 发一条消息 → 校验自动回复 + 落库 | 是（需真人发消息） |
| `web` | — | 5 个页面 200 / DOM 契约 / UI 调用的端点无 5xx / OpenAPI 双向比对 + 写操作流程 | 是 |
| `clean` | `--yes` | 删整个 `$EASYBOT_TEST_HOME`（含凭据） | 否 |

Makefile 快捷方式：`make testenv`（= `check`）、`make testenv-verify`、`make testenv-stop`、`make testenv-web`。

### 常见流程

```bash
# 第一次建环境
bash scripts/testenv.sh secrets --id telegram-test --platform telegram
bash scripts/testenv.sh init
bash scripts/testenv.sh verify

# 日常迭代
bash scripts/testenv.sh start      # http://127.0.0.1:18080/admin（密码 test-pass）
bash scripts/testenv.sh status
bash scripts/testenv.sh web        # 管理后台全功能验收
bash scripts/testenv.sh stop

# 换机器
bash scripts/testenv.sh export     # 旧机器
bash scripts/testenv.sh bootstrap --in <包>   # 新机器
```

---

## 5. 生成的配置文件

### 5.1 `gateway.yaml`（`init` 写入，0600）

```yaml
server:
  host: "127.0.0.1"        # EASYBOT_TEST_HOST
  port: 18080              # 18080 起自动挑空闲端口（扫 18080..18159）
  adminPassword: "test-pass"   # EASYBOT_TEST_PASSWORD；对外开放（0.0.0.0）时务必换掉
logging:
  level: "info"
api:
  raw_payload_enabled: true    # 仅调试用：WS 事件里带平台原始 payload
  openapi_public: true         # web_audit 用它做路由 ↔ OpenAPI 双向比对
  probe_details: true          # 管理后台「探测」显示详情
```

与生产的差异（**只在测试环境**）：

| 项 | 测试 | 生产默认 | 原因 |
|---|---|---|---|
| `adminPassword` | 明文 `test-pass` | 环境变量 / `*_FILE` / Argon2 落盘 | 本机回环，配合 `EASYBOT_ALLOW_PLAINTEXT=true` |
| `api.openapi_public` | `true` | `false` | `web` 验收要读 `/openapi.json` |
| `api.raw_payload_enabled` | `true` | `false` | 调试要看原始 payload |
| `server.host` | `127.0.0.1` | 视部署 | 默认不对外 |

### 5.2 `bots.yaml`（`init` 写入，0600）

```yaml
version: 1
bots:
  - id: telegram-test        # bot_id：路由身份，[a-z0-9_-]{1,32}，创建后不可改
    platform: telegram       # transport 类型
    enabled: true            # 占用检测命中时写 false
    tokenFile: /root/.easybot-test/secrets/telegram-test.token
    dataDir: bots/telegram-test
  - id: feishu-test
    platform: feishu
    enabled: true
    tokenFile: /root/.easybot-test/secrets/feishu-test.token
    dataDir: bots/feishu-test
    extra:
      app_id: "cli_xxxxxxxx"   # 标识符（非密钥）；QQ 的 AppID 是纯数字，必须加引号
```

规则：

- `id` 必须以平台名开头（`<platform>-<后缀>`）——`gen_config.py` 靠前缀推断 `platform`；
  不符合前缀的凭据会被 `export` 跳过并给出原因；
- `tokenFile` **是绝对路径**，因此 `bots.yaml` **不能跨机器复制**（换机器用 `bootstrap` 重新生成）；
- 管理后台建的 bot 的 `app_id` 在 `bots.yaml` 的 `extra.app_id` 里，不在 `secrets/`
  —— `export` 会从 `bots.yaml` 补齐它。

---

## 6. 凭据：形态与校验

### 6.1 每个平台要什么

| platform | `secrets/` 文件 | 对应 `bots.yaml` | 说明 |
|---|---|---|---|
| `telegram` | `<id>.token` | `tokenFile` | BotFather token |
| `discord` | `<id>.token` | `tokenFile` | bot token |
| `feishu` | `<id>.token` + `<id>.app_id` | `tokenFile` + `extra.app_id` | `.token` = App Secret |
| `qq` | `<id>.token` + `<id>.app_id` | 同上 | `.token` = AppSecret（client_secret） |
| `wechat` | **无凭据** | — | 个人号扫码登录，凭据存 `dataDir`；不参与凭据包 |

单条录入：

```bash
bash scripts/testenv.sh secrets --id telegram-test --platform telegram
bash scripts/testenv.sh secrets --id feishu-test   --platform feishu   # 问 app_id + app_secret

# 从环境变量一次导入多个（值不回显、不进 shell 历史）
TOK_A=... TOK_B=... SEC_B=... bash scripts/testenv.sh secrets \
  --from-env telegram-test=TOK_A feishu-test=TOK_B
```

### 6.2 `tokenFile` 校验规则（读配置时强制，不满足拒绝启动）

| 项 | 要求 |
|---|---|
| 文件类型 | 普通文件；**符号链接直接拒绝** |
| 权限 | `0600`（group/other 任何位都拒绝） |
| 大小 | 非空且 ≤ 64 KiB |
| 路径 | 不含 `..` |

### 6.3 凭据包（`export` / `import` / `bootstrap`）

| 项 | 值 |
|---|---|
| 加密 | `openssl enc -aes-256-cbc -pbkdf2 -iter 600000 -md sha256 -salt` |
| 口令 | 导出要求 ≥ 8 字符；未设 `EASYBOT_TEST_BUNDLE_PASSWORD` 时终端不回显问两次（导入问一次） |
| 口令传递 | 写入 0600 临时文件后以 `-pass file:` 传入（**不进 argv / shell 历史**），退出即删 |
| 载荷 | 明文 JSON：`schema=easybot-testenv-bundle/1`、`created_at`、`source{host,home}`、`bots[]`、`checksum` |
| 识别 | 读取包体头 8 字节 = `Salted__` → 加密；否则按明文 JSON |
| 输出 | 只有 `id / 平台 / 字节数 / sha256`，**从不打印凭据值** |

`bots[]` 每条的校验（**整体校验通过才写文件**，任一条不合法 = 一个文件都不写）：

| 字段 | 规则 |
|---|---|
| `id` | `[a-z0-9_-]{1,32}`，必须以 `telegram/discord/feishu/qq` 开头，同包内不重复 |
| `token` | 非空、单行、8..4096 字节 |
| `app_id` | 可选；单行、≤ 256 字节 |
| `checksum` | `sha256(canonical(bots))`，不匹配即拒绝（挡截断/篡改） |

写入行为：`secrets/` 0700、每个文件 0600、`mktemp`+`rename` 原子落位；
目标已存在 → **默认拒绝并列出冲突**（`--force` 覆盖）；目标（或目录）是符号链接 → 始终拒绝。

**不搬 `bots.yaml`**：里面 `tokenFile` 是绝对路径。`bootstrap` 只搬密钥，然后按本机重新推导路径/端口/口令。

---

## 7. 验收口径

| 命令 | 断言内容 |
|---|---|
| `status` | 每个 bot 的 `STATE / HEALTH / CONNECTED / LAST ERROR`；错误文本先脱敏再打印 |
| `verify` → 隔离矩阵 | ① enabled 的 bot 全部 `Connected`；② 同平台多实例的 `dataDir` 互不相同、`/adapters?platform=` 数量一致；③ metrics 有每个 `bot` 标签；④ 只授权某 bot 的 Key 访问其它 bot 必须 `403`；⑤ 停一个实例不影响其它实例 |
| `verify` → 泄漏审计 | 5 处断言无凭据值/无 token 形态：`server.log`、`/api/v1/bots`、`/api/v1/config`、`/api/v1/logs`、`easybot bots list` |
| `e2e` | 你给每个 bot 发一条 → `inbound`（session key 以 `<bot_id>:` 开头）、`reply`（发送被平台接受）、持久化（inbound + outbound 都在库里） |
| `web` | 5 个页面 200、JS 引用的 DOM id 全部存在、UI 调用的端点无 5xx、`server.rs` 路由 ↔ OpenAPI 双向 0 差异、每个 operation 有 tag/summary；再跑 bot/session/api-key/config 写操作流程 |
| `check` | 凭据权限（`--verify`）+ 占用检测 + `doctor` 体检（首启新库会有一条 `schema v0 < 二进制期望版本` 的警告，启动即自动迁移） |

一轮验收只登录一次：`/admin/login` 有速率限制（5 次/分钟、burst 2），因此 `verify` 先签一个
管理会话并通过 `EASYBOT_TEST_KEY` 传给子脚本（`scripts/testenv/_auth.py` 遇 429 按
`Retry-After` 退避）。**不要**在循环里各自登录。

---

## 8. 清理与恢复生产

```bash
bash scripts/testenv.sh stop                 # 先停测试实例
docker start <生产容器>                      # 再恢复生产（顺序不能反，否则抢会话）
bash scripts/testenv.sh clean --yes          # 彻底删除 ~/.easybot-test（含凭据）
rm -rf ~/.easybot-test-export                # 删除历史凭据包
```

不再需要的测试 bot：到平台侧 **revoke token**（这样即便文件残留也失效）。

---

## 9. 常见问题

| 现象 | 原因 / 处理 |
|---|---|
| `bots.yaml must not grant group or other permissions (chmod 600)` | 目录在 `/mnt/*`（9p 不持久）→ 用 `~` 下的目录 |
| `tokenFile ... must be a regular file, not a symlink` | `secrets/` 里用了符号链接（核心拒绝）→ 放真实文件 |
| `init` 后某些 bot 是 `disabled` | 占用检测命中（正被容器/进程持有）→ 见 `check` 输出；停掉占用者后 `init --force` |
| `doctor` 报 `port` 被占用 | 测试实例已在跑（正常）；否则 `init --force` 会重新挑空闲端口 |
| 想换端口 / 局域网访问 | `init --force --port 19090`；监听地址用 `host 0.0.0.0`（**不动 bots.yaml**） |
| 某平台 `doctor` 说未注册 | 二进制没带该平台 feature（`--features default`）或插件未加载 |
| 两个 bot 用同一 token | 启动即报错（同平台 token 去重）：Telegram 409、Discord 双 identify |
| `verify` 某 bot 一直不 Connected | `status` 看 `LAST ERROR`：`InvalidToken/401` → 凭据失效；`Invalid session` → 被别处占用 |
| `import` 报冲突 | 目标已有同名凭据；确认可覆盖后 `--force`，或先 `clean --yes` |
| `解密失败` | 口令不对或包损坏；用 `sha256` 核对包完整性 |
| 非交互环境下 `export/import` 卡住/报错 | 设 `EASYBOT_TEST_BUNDLE_PASSWORD=<口令>`（脚本不会从 stdin 猜口令） |
| `verify` 的 `--allow-partial` | 仅用于「某个 bot 凭据正在更换」；输出会列出被排除的实例与原因，其余矩阵照常全量验证 |

---

## 10. 相关文档

| 文档 | 内容 |
|---|---|
| [`docs/other/test-env-sop.md`](other/test-env-sop.md) | 操作 SOP：从零建立 → 验收 → 停/恢复生产 → 局域网访问（§7） |
| [`docs/other/local-multi-bot-testing.md`](other/local-multi-bot-testing.md) | 凭据安全策略：为什么用 `tokenFile`、泄漏防线清单、收尾 |
| [`docs/other/script-env-vars.md`](other/script-env-vars.md) | 全部脚本层环境变量索引 |
| [`docs/other/rfc-0002-multi-bot-instances.md`](other/rfc-0002-multi-bot-instances.md) | `bot_id` / `platform` 语义（为什么 `tokenFile` 不能跨机复制） |
| [`docs/01 user-guide.md`](01%20user-guide.md) | 生产配置项（`server.*` / `api.*` / `storage.*`） |
