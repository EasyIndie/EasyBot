# 脚本与编排层环境变量索引

> 本页只列**不属于应用配置**的变量（应用的配置项见 `docs/01 user-guide.md` §4.3/§4.4）。
> 目的是让「文档里出现过但没人读」这条失效路径不再出现：新增脚本变量时请一并更新本表。

## 编排层（compose / 部署脚本）

| 变量 | 作用 | 读取方 |
|---|---|---|
| `EASYBOT_IMAGE` | 部署镜像（含版本 tag） | `compose.quickstart.yml`、`deploy/docker-compose.production.yml`、`scripts/production-up.sh`、`scripts/build-deploy-kit.sh` |
| `EASYBOT_BIND_ADDRESS` | 宿主机绑定地址（默认 `127.0.0.1`） | `compose.quickstart.yml`、`docker-compose.yml` |
| `EASYBOT_PORT` | 宿主机发布端口（默认 8080） | `compose.quickstart.yml`（注意：应用侧同名变量用于覆盖 `server.port`） |
| `EASYBOT_DOMAIN` | TLS 站点域名 | `docker-compose.yml`（caddy）、`scripts/production-up.sh` |
| `EASYBOT_DATA_DIR` | 宿主机数据目录（生产必填） | `deploy/docker-compose.production.yml`、`scripts/production-*.sh` |
| `EASYBOT_SECRETS_DIR` | 宿主机 secrets 目录（生产必填） | 同上 |
| `EASYBOT_ADMIN_PASSWORD_FILE` | 管理密码文件（Docker secrets） | compose 透传，应用侧 `*_FILE` 约定读取 |
| `EASYBOT_METRICS_TOKEN_FILE` | 只含 `metricsread` 权限的 key 文件 | `docker-compose.yml`（monitoring profile） |
| `EASYBOT_CONFIRM_STOPPED` | 恢复前确认服务已停（防误操作） | `scripts/production-restore.sh` |
| `EASYBOT_CONFIRM_BACKUP_DELETE` | 删除备份前的确认 | `scripts/production-backup-retention.sh` |

## 测试夹具（`scripts/testenv.sh` 体系）

> 完整说明（目录布局 / 子命令副作用 / 凭据形态 / 凭据包）：[`docs/20 test-environment.md`](../20%20test-environment.md)。

| 变量 | 作用 |
|---|---|
| `EASYBOT_HOME` | 应用配置目录（测试用 `~/.easybot-test`） |
| `EASYBOT_TEST_HOME` | 测试实例目录（默认 `~/.easybot-test`） |
| `EASYBOT_TEST_PASSWORD` | 测试实例的管理密码（默认 `test-pass`） |
| `EASYBOT_TEST_SECRETS` | 测试凭据目录（默认 `~/.easybot-test/secrets`） |
| `EASYBOT_TEST_EXPORT_DIR` | 凭据包输出目录（`export` 默认写这里，默认 `~/.easybot-test-export`） |
| `EASYBOT_TEST_BUNDLE_PASSWORD` | 凭据包口令（`export`/`import`；不设则终端里不回显地问） |
| `EASYBOT_TEST_HOST` | `init` 时写入的监听地址（默认 `127.0.0.1`）。**改监听地址请用 `testenv.sh host <addr>`**（不动 bots.yaml），见 test-env-sop §7 |
| `EASYBOT_BIN` | 被测二进制路径（默认 `target/debug/easybot`） |
| `EASYBOT_ALLOW_PLAINTEXT` | 测试实例允许明文监听（仅回环） |
| `EASYBOT_PREFLIGHT_SKIP_WEB` | 跳过发版预检里的管理后台验收 |
| `EASYBOT_URL` / `EASYBOT_ADMIN_PASSWORD` | `scripts/test-hello-plugin.sh` 的目标网关与密码 |
| `EASYBOT_HELLO_PLUGIN` / `EASYBOT_HELLO_BOT` | 冒烟脚本使用的插件名/bot id |

## 开发工具（`make ui` / 磁盘管理）

| 变量 | 作用 |
|---|---|
| `EASYBOT_DEV_ASSETS` | 每次请求从 `templates/` 重新拼装（热模板） |
| `EASYBOT_DEV_HOME` | 开发实例的数据目录（默认 `~/.cache/easybot-dev-ui`） |
| `EASYBOT_DEV_PORT` / `EASYBOT_DEV_STRICT_PORT` | 开发端口 / 端口被占用时是否直接报错 |
| `EASYBOT_DEV_PASSWORD` | 开发实例的管理密码 |
| `EASYBOT_DEV_HOST` | 开发实例监听地址（默认 `127.0.0.1`；`0.0.0.0` = 局域网可访问） |
| `EASYBOT_TARGET_BUDGET_GIB` | `scripts/dev-disk.sh` 的 target 目录预算（默认 40 GiB） |

## 发布流水线

| 变量 | 作用 |
|---|---|
| `EASYBOT_PLUGIN_ABI_VERSION` | 生成 `easybot-version.json` 时的插件 ABI 版本 |
| `PUBLISHER_PRIVATE_KEY` | 插件发布者私钥（仅插件仓库 CI，主仓不使用） |

## 约定

1. **应用配置不通过脚本变量**：`EASYBOT_PORT` 是唯一的例外（容器换端口很常见），
   其余应用行为开关（`EASYBOT_OPENAPI_PUBLIC` / `EASYBOT_PROBE_DETAILS` /
   `EASYBOT_RAW_PAYLOAD_ENABLED` / `EASYBOT_LOG_TIMEZONE` / `EASYBOT_ENV` …）
   请走配置或 `docs/01` §4.3 的表格。
2. 新增变量必须有**默认值**，缺省时不改变行为。
3. 变量名以 `EASYBOT_` 开头；测试夹具用 `EASYBOT_TEST_*`，开发工具用 `EASYBOT_DEV_*`。
