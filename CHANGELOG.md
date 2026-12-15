## [Unreleased]

### Fixed

- CLI：`plugin inspect` 对规则包显示 `loaded: yes (rules pack; managed by RulesEngine)`（不再误报 `loaded: no`）

## [0.0.57] - 2026-12-16

### Added

- **规则包市场分发 + 示例外迁（P2）**：
  - 市场元数据支持 `kind: rules` / `artifacts.rules`（store-only ZIP：`plugin.yaml` + `rules/**/*.yaml` + `plugin.sig.json`）；
    `PluginManager::install_meta` 识别规则包后下载校验 sha256、解包并复用离线流水线（DSL 校验 + RulePackSignature + 信任）
  - `easybot plugin install --file <rules.zip>` 离线规则包 ZIP 安装；`easybot-plugin-sign rules-pack --zip <out>` 生成制品
  - 官方规则示例插件独立为仓库 [`EasyIndie/easybot-hello-rules`](https://github.com/EasyIndie/easybot-hello-rules)（v1.0.0 已签名 Release）；
    主仓示例删除 `examples/rules/rule-plugin`，签名回归 fixture 移至 `tests/fixtures/rule-plugin`；EasyBot-Registry 登记该插件
- **指标后台完整性刷新**：`metrics_handler` 不再同步执行 audit/usage/billing 完整性校验（每 5 分钟一次、
  大数据量下 1–2s 长尾）；改为后台任务启动即刷新并每 5 分钟更新 gauge，抓取端点只读指标

## [0.0.56] - 2026-12-16

### Added

- **示例目录统一整理**：示例集中到 `examples/`（`examples/adapters/example-slack-plugin/`、`examples/rules/{rule-plugin,rule-pack,scenarios}/`），
  删除顶层 `plugins/` 示例目录；更新 Cargo exclude / Docker build context / labeler / 文档与测试路径；新增 `examples/README.md` 索引
- **验收反馈修复与打磨**：
  - 修复概览 CPU 恒 100%：`system.rs` 改用进程级持久 sysinfo 采样器（首次基线 + 最小采样间隔）、
    进程 CPU 归一化、OS 名称去重（Windows/Linux）；前端 `osDisplayLabel`
  - `adapter_status` 指标补齐失败实例：监听 `adapter.error` 置 0、启动时按 bots.yaml 全部实例零初始化
  - dev 热模板轮询在非 dev 服务返回 404 时自动停止（避免旧页面刷 404 探针指标）
  - 概览页数据获取优化：`/system` 轮询 30s（与注释一致）、去掉重复 `/system` 请求与概览页多余的
    metrics 拉取，复用系统信息补齐 version/uptime
  - 新增规则示例插件 `examples/rules/rule-plugin/`（`easybot-hello-rules`：7 个规则文件覆盖
    Guard/Transform/Observe 与六类场景），附 README、示例校验与安装测试
  - 「规则」页 UI 打磨：统计卡（规则包/已启用/规则总数/快照代次）、模式/失败策略/签名/状态徽标、
    「所属插件」列、命中日志徽标与筛选、安装示例提示；RulesEngine `source` 改为相对
    `plugins_dir` 路径（不再暴露宿主绝对路径）
  - API 文档页：移除底部 OpenAPI 原始规格面板；顶部按钮改为「复制 OpenAPI 规格」/
    「下载 OpenAPI 规格」（en-US 同步）
  - CLI：安装规则包（kind: rules）不再误报 "This install is signature-verified."
  - 插件页：规则包（kind: rules）启用状态下显示「已加载」（不再误显示「未加载」）
  - 规则示例插件 `examples/rules/rule-plugin` 已由 EasyIndie 发布者密钥签名（`plugin.sig.json`），
    安装后显示「已验证」
- **第五类长期缺口推进**：
  - 内置 TLS termination：`server.tls.enabled + certFile/keyFile`（PEM 链+私钥、ALPN h2/http1.1、
    rustls 0.23；`TlsListener` + rate_limit 识别 TLS 连接 IP）；生产门禁/启动校验更新
    （启用内置 TLS 不再要求 `EASYBOT_ALLOW_PLAINTEXT`）；`doctor` TLS 检查；HTTPS e2e 测试
  - API 错误结构化：`GatewayError::localized`（status/code/messageKey/params）→
    `error.details = { messageKey, params }`；转换 admin/api-keys、messages、plugins 超时、
    permission_required 等用户可见错误；前端 `js/00b-server-errors.js` 按 ASCII key 映射译文
    （并修复 `api()` 中 `tServer` 未定义）
  - CLI 国际化：`plugin`/`doctor`/`bots` 输出与错误支持 `--lang` / `EASYBOT_LANG`
    （en-US 目录 `bin/i18n/en-US.json`，`tr!` 宏；单测守门覆盖率/僵尸键/未包裹中文）
  - RBAC-lite 角色模板：内置 `admin/operator/developer/viewer`（`core/auth/roles.rs`）；
    `api_keys.role` **schema v6**（前向+回滚迁移）；`POST /api-keys` 支持 `role`（与 permissions
    互斥，`API_KEY_ROLE_CONFLICT/UNKNOWN` 结构化错误）；列表/创建/轮换回显 role；
    `GET /api-keys/types` 返回 roles；CLI `api-key create --role`；管理后台创建弹窗改用服务端角色卡片
    （失败回退本地模板）、列表显示角色徽标；`valid_permissions` 从 Permission 枚举派生
  - 容器沙箱加固：生产 compose 显式 non-root(10001:10001)、`ipc: private`、`ulimits.nofile 65536`；
    `test-container-contract.sh` 增加加固断言；docs/18 加固项对照表
  - 适配器终端消息 locale：`bots.yaml` 每 bot `locale`（zh-CN/en-US，校验未知值）→
    `AdapterConfig.extra.locale`（插件适配器经 InitParams.config 自动获得）；core i18n 与
    适配器 en-US 目录；QQ edit_message 按 locale 输出
  - 文档正文多语言：`docs/<locale>/`（`docs/en-US/` 示例：06 隐私手册、21 i18n）；
    `build.rs` 合并变体、docs 页 `applyDocsLocale` 按语言切换、缺译回退中文并提示；
    docs/21 更新覆盖范围

## [0.0.55] - 2026-12-15

### Added

- **插件生态收尾批次**：
  - 规则包签名：`easybot-plugin-sign rules-pack` 对 `plugin.yaml + rules/**/*.yaml` 规范化摘要签名
    （`RulePackSignature` / `plugin.sig.json`）；安装验签 + 撤销 + 信任确认与适配器插件同语义；
    生产模式要求已签名（`allowUntrusted` 可显式豁免）
  - 规则包启停生效：`plugin.yaml` 的 `enabled: false` 规则包不再被 RulesEngine 加载；
    管理后台「规则」页支持规则包启停、命中日志按规则包/条数筛选、安装入口
  - 规则热加载改为 `notify` 文件事件（~150ms 去抖；watcher 不可用回退 2s 轮询；两者带 10min 兜底对账）
  - CLI：`plugin list --json`（机读输出，含能力三轴证据/协商/更新/targets）；
    `plugin inspect` / `plugin info` 展示能力三轴证据与协议协商结果
  - 官方撤销列表后台刷新：配置 `plugins.revocationListUrl` 时宿主启动即拉取并每 6h 刷新
  - `easybot-plugin-sign revocations-sign`：签发官方撤销列表（自动填充时间/序号 + ed25519 签名）
  - CI：新增 `perf-baseline.yml` 定时回归（每周一 03:00 UTC + 手动触发）
- 文档修正：ADR「批量发送」边界（#278 已让媒体/交互式走出站管线）、v4.2 基线表 Windows 内存上限状态、
  docs/15/16/18 补充规则包签名与 CLI/UI 新能力
- **插件生态后续（#276–#279）**：
  - 规则管理页（`#276`）：管理后台「规则」页签——规则包列表/解析错误/快照代次、命中日志、重新加载按钮（`POST /api/v1/rules/reload`）
  - Windows Job Object 超限实测（`#277`）：`ipc-mock-plugin` 支持 `IPC_MOCK_HOG_MB`；`tests/windows_job_object.rs` + CI `windows-job-object` job
  - 出站媒体/媒体组/交互式消息过 Guard/Transform（`#278`）：`MessagePipeline::process_outbound_value`、
    `AdapterManager::apply_outbound_pipeline` 统一四个发送入口；`FlowMessage::text` 支持顶层 `text`；
    规则 `rewrite` 同步支持
  - 官方撤销列表分发/刷新与过期策略（`#279`）：`plugins.revocationListUrl / revocationPublisher / allowStaleRevocations`；
    `plugin revocations-refresh`；`GET /api/v1/plugins/revocations` + `POST /api/v1/plugins/revocations/refresh`；
    生产模式过期列表拒绝安装（本地已确认撤销记录不受影响）
- `plugin update` 支持 `publisher/name` 限定；`plugin info` 展示 targets/changelog；`plugin check-update`
- 文档：`docs/15`、`docs/16`、`README`、`CONTRIBUTING` 同步新模板与 Windows 本地 preflight 限制

## [0.0.54] - 2026-12-15

### Fixed

- **v0.0.53 市场链路验证发现（插件/宿主）**：
  - `IpcPluginAdapter` 满足 conformance 契约：未连接 `health` / `status_summary.health` 为 `Down`、
    `runtime_config().enabled` init 前 `false`；`new()` 预读 `.handshake.json`（未 spawn 也可查能力/协商）
  - 离线 Bundle：`easybot-plugin-sign bundle` 入口名取自 `plugin.yaml.command`（Windows 补 `.exe`）；
    `install --file bundle.zip` 回写 `command` 为本平台产物名；`install_from_file` 落位文件名优先
    `manifest.command`（此前漏掉 → 自定义 command 的插件验签显示 invalid）
  - loader：Windows 下 `command` 无扩展名时回退尝试 `.exe`
  - CLI：新增 `plugin check-update`；`plugin info` 显示 targets/changelog；
    `plugin conformance` 先预热握手缓存（capabilities 在 init 后才可知）

## [0.0.53] - 2026-12-15

### Added

- **插件生态与扩展契约（Epic #260，v4.2 冻结基线）**：
  - 消息管线（E10）：`EventBus::publish_inbound` 统一入站入口（8+1 处迁移）、
    `AdapterManager::send_message` 出站 Guard/Transform、`message.blocked` 事件、
    有界等待与失败策略授权、管线计数；ADR 见 `docs/other/plugin-pipeline-adr.md`。
  - 契约（E1/E2）：能力三轴证据（Declared / Conformance Evidence / Runtime Verification）、
    协议 v2 区间协商 + 必需/可选能力协商 + 7 项迁移矩阵、`.handshake.json` 握手缓存。
  - 信任（E3）：TrustStore 多钥/状态/完整公钥比对、轮换双重证明、
    撤销列表防回滚、安装信任优先级；CLI `plugin revoke|rotate|revocations-import`。
  - 分发（E4/E5/E6）：离线 Bundle（`plugin pack` / `install --file .zip`，清单签名 + zip-slip 防护）、
    `targets.json` 单一真值 + CI matrix/native smoke、市场更新信息与 `check-update`。
  - 规则包（E8/E9/E11/E12/E13）：Rules DSL + 校验器 + 6 类示例、Guard/Transform/Observe 引擎、
    不可变快照热加载、命中日志与 `/api/v1/rules*`。
  - 发布门禁（E7）：`plugin conformance` CLI + 脚手架契约测试 + CI conformance job。
  - Windows Job Object 插件内存上限（#274）；管理后台插件页展示能力证据/协商/可更新/更新说明；
    `/api/v1/metrics` 暴露 `easybot_pipeline_*`。


### Fixed

- **脚手架模板满足 conformance 契约（#280）**：`runtime_config().enabled` init 前为
  `false`（init 后 `true`）、`status_summary().health` 未连接为 `Some(Down)`；
  `tpl::FILES` 补 `tests/conformance.rs` 与 `targets.json`（否则新建插件会被
  自己的 conformance 发布门禁拦下）。

## [0.0.52] - 2026-12-14

### Fixed

- **CI 门禁三处修复**（今天排掉的三个「绿灯工程」问题）：
  - **只改 workflow 的 PR 永远合不了** —— `build-pr` 是 ruleset 的必需检查，而
    `docker.yml` 的 `pull_request` 触发带了 `paths` 过滤：只改 `.github/workflows/**`
    的 PR 根本不会创建这个 check，于是既入不了 merge queue 也合不了
    （`Required status check "build-pr" is expected.`，#250 实证），连「修 workflow 的
    PR」自己也被卡住。去掉触发层过滤，省时仍由 `build-pr` 的 `gate` step 决定
    （非构建管线改动约 30s 上报成功）。
  - **`Pull Request Labeler` 静默失效 11 天** —— 2026-12-03 起 100% `startup_failure`
    （`0s` / 无 job / 无日志），11-10~11-30 本来有 66 次 success。用最小探针工作流
    （只 `echo`、`permissions` 仅 `contents: read`）二分确认 **`pull_request_target`
    在本仓库整体起不来**，与 labeler 的配置/权限无关；退回 `pull_request` +
    `continue-on-error`（fork PR 的只读 token 只留 warning，不再把整条 workflow 刷红），
    #249 之后每条 PR 重新有标签。
  - **Dependabot 反复开注定红的 PR** —— `larksuite-oapi-sdk-rs` 的 `ignore` 区间原为
    `>= 0.3.13, < 0.3.14`（假设 0.3.14 会换掉 `p256`），实测 0.3.14 仍锁 `p256 ^0.13`
    → `elliptic-curve 0.13` → `crypto-bigint 0.5.5`，而 RUSTSEC-2026-0387 只在 0.7.6+
    修补（0.5 线无补丁）→ `audit` 必红。区间改为开放并写明解除条件。

- **Docker healthcheck 不再污染 Prometheus 指标（#247）**：镜像自带的 HEALTHCHECK
  每 30s 打 `/api/v1/live`，此前全部计入 `http_requests_total` /
  `http_request_duration_seconds` —— 容器空转 4 天的实测里，"HTTP 请求总量" 95.1%
  是这个探针（11,786 / 12,390，与 354,240s ÷ 30s 对得上），且每 30s 注入一个
  ~0ms 样本把延迟直方图的 p50/p95/p99 **系统性拉低**。后台页面轮询
  （日志页 1s = 86,400 次/天）同理，比 healthcheck 还大 30 倍。
  - 探针 / 轮询路径改用**独立指标**：`probe_requests_total{path,status}` 与
    `probe_request_duration_seconds{path}`，仍可监控探针存活，但不再计入业务
    请求量与延迟分布（容器空转 1 小时的 `http_requests_total` 增量 = 0）。
  - 名单**单一真值**：`server.rs::is_polling_path()` 同时决定日志降噪与指标记账
    （此前它只用于日志），并补上 `/api/v1/ready` 与开发期页面自动刷新的
    `/admin/_dev/revision`（1s）；同时按 `api.base_path` / `api.metrics.path`
    归一化比较，改过基础路径或指标路径的部署也安静。
  - `easybot-alerts.yml` 新增 `EasyBotProbeFailing`：探针不再计入
    `http_requests_total`，否则 `EasyBotHighServerErrorRate` 会漏掉探针 5xx。
  - 管理后台 Metrics 页新增「探针 / 轮询请求」卡片（带非 2xx 计数），避免
    `/api/v1/live` 从明细里消失后被误读成"指标丢了"。
  - **同类问题一并修掉：页面轮询不再写成客户用量。** 管理后台用的是登录后
    签发的临时管理会话（`AuthInfo.durable = false`），此前每个轮询都计入
    `api_key_requests_total` 并写一份 `api_usage_hourly` / `api_usage_integrity`
    账本事务 —— 日志页开一天就是 86,400 行，且 key_id 在 Key 清单里根本不存在，
    污染 `GET /api/v1/usage` 对账。现在非持久凭据不参与计量（HTTP 与 WS 同口径），
    也不再被「计量库不可用」门禁拦（计量库出故障时更需要能打开后台排查）；
    顺带省掉临时会话每分钟一次的 `UPDATE api_keys` 空写。
    `AuthInfo` 新增 `durable` 字段（插件/外部代码若**手工构造**该结构体需补字段，
    只读取的不受影响）。
  - 文档：`docs/01` §4.8 与 §10.4 同步（并修正指标表中过时的 `easybot_` 前缀，
    实际导出名无前缀）；`docs/05` 明确用量账本只统计持久客户 Key。

### Added

- **管理后台 / 文档页国际化（zh-CN / en-US，可扩展）**（#243：此前界面是中英混排）。
  - **msgid 模式**：源码里的中文原文即键，`templates/i18n/en-US.json` 只存「中文 → 译文」，
    漏翻时回退中文原文（不会显示 key 或空白）。四个入口：`t()`（纯文本）、`tf`（句子夹变量）、
    `th`（含 HTML 的模板，只翻文本节点与可见属性）、`thc`（拼接出来的 HTML 片段）；
    布局用 `data-i18n` / `data-i18n-html` / `data-i18n-title|placeholder|aria-label|alt` 声明。
  - **新增语言 = 放一个 JSON**：`build.rs` 在编译期内联 `templates/i18n/*.json`
    （无额外请求），header 的语言下拉由目录自动生成；`__meta.name` 决定显示名。
  - **探测与切换**：`?lang=`（可分享英文界面链接）→ `localStorage` → `navigator.languages`
    （按主语言前缀匹配）→ 默认 `zh-CN`；切换后整页重载，避免局部重渲染造成的中英混排。
  - **守门测试**（`templates/tests/i18n.test.js`）：源码 msgid ⊆ 英文目录、目录里无僵尸键、
    `js/*.js` 不允许存在未包裹的中文字面量 / 动态 msgid / 名为 `t` 的局部变量、
    布局不允许裸中文文本与未声明的可见属性，以及运行时语义（占位符、HTML 文本节点、
    属性、探测与回退）。
  - **工具**：`templates/i18n/extract.mjs`（键提取器，测试与工具共用）、
    `templates/i18n/codemod.mjs`（批量包裹，`--write`）。
  - **未覆盖范围与后续方向**（后端 API / CLI / 文档正文 / 适配器受众语言）
    写在 `docs/21 i18n.md`「尚未覆盖」一节：后端建议改为「服务端只回 code + 参数、
    客户端按目录翻译」，一份目录同时服务 UI 与服务端。

- **测试环境凭据包：换机器/新设备一条命令重建整套测试环境**
  （`scripts/testenv.sh export|import|bootstrap`，设计见 `docs/other/test-env-sop.md` §2）。
  此前只能逐条交互录入（或每次一条 `--from-env`），换机器要重新问一遍所有 token。
  - `export` → 单文件加密包（AES-256-CBC + PBKDF2 600k，口令不进 argv/shell 历史），
    只搬凭据（`<id>.token` / `<id>.app_id`）；管理后台建的 bot 的 `app_id` 存在于
    `bots.yaml`，导出时会从那里补上（否则新机器 feishu/qq 连不上）。
  - `import` 先整体校验（schema / 校验和 / id 规则 / 符号链接 / 路径穿越 / 多行 token）
    再原子写入 0600，默认拒绝覆盖同名文件（`--force` 才覆盖），**不写半个文件**。
  - `bootstrap` = 导入 → `init --force`（路径/端口/口令按本机重新推导）→ `doctor`。
    **不搬 `bots.yaml`**：里面的 `tokenFile` 是绝对路径，跨机必然失效。
  - `setup-test-secrets.sh --from-env` 支持一次多个（`a=A b=B`）。
  - 自检 `scripts/test-testenv-bundle.sh`（假凭据，已接入 `release-preflight.sh`）。
  - **文档**：新增 `docs/20 test-environment.md`「测试环境（testenv）配置参考」——
    目录布局、全部环境变量与默认值、每个子命令的副作用、生成的 `gateway.yaml`/`bots.yaml`
    模板、各平台凭据形态与 `tokenFile` 校验规则、凭据包载荷/校验、验收口径、排障；
    内置文档页（`/docs`）侧边栏可直接查阅，并从 README / SOP / 凭据安全页 / `script-env-vars` 互相链接。

## [0.0.51] - 2026-12-07

> 主题：**一致的 Target / 干净的日志 / 可信的复制按钮**。
> 这一版大多是「同一份逻辑在多处各写一遍」导致的 bug：Target 拼接、
> 剪贴板、日志脱敏各自收敛成唯一实现，并加门禁防回归。

### Changed

- **修「局域网 HTTP 下所有复制按钮都提示不支持剪贴板」**：
  Clipboard API（`navigator.clipboard`）只在**安全上下文**（HTTPS / localhost）存在。
  用 `http://192.168.x.x:18080` 从另一台机器访问管理后台时它是 `undefined`，
  于是「复制 Target」等按钮全部走到「当前浏览器不支持剪贴板」分支。
  - 新增 `copyTextToClipboard()`：安全上下文走异步 API；否则（或异步 API 被拒绝）
    回退 `document.execCommand('copy')` + 临时 textarea —— 非安全上下文同样可用；
    两条都失败才提示手动选择。
  - 页面里其它复制入口（轮换后复制新 Key、创建后复制 Key、复制 curl、复制配置）
    统一改走它，**唯一实现**在 `10-core.js`；守卫测试 `templates/tests/clipboard.test.js`
    （6 项，含「非安全上下文仍能复制」「安全上下文优先异步 API」「其它文件不得直调
    `navigator.clipboard`」）。
  - 文档补充：局域网明文 HTTP 只适合验收，正式使用请放到 HTTPS 反代后面。

- **Target 拼接统一到 `templates/js/04-targets.js`（唯一实现）**：
  `bot:chat` 这一串此前在**六处**各自拼出来，每处写一遍 `bot_id || platform`：
  `10-core.js`、`25-sessions.js`、`26-messages.js`、`28-apikeys.js`、`29-apikey-dialogs.js`。
  结果 API Key 调试面板用错了字段（`/api/v1/sessions` 的路由身份在 `source.bot_id` 与
  `key` 首段里），把 **platform 当成 bot id**，生成 `discord:<chatId>` —— 模拟请求必然被判
  「target 首段必须是 bot id」。
  - 现在只有一个 `routingBotId()`（回退链 `bot_id → botId → source.bot_id → key 首段 → platform`，
    与后端 `Session::routing_id()` 一致）、`targetIdOf()`、`targetCatalog()`、`targetOptionsHtml()`；
    其余文件只保留转调别名，不再重写回退链。
  - 调试面板的 Target 目录改为 **活跃会话 ∪ 该 Key 的授权** —— 「已授权但机器人还没收到过消息」
    的 Target 也能选中（这恰恰是最需要验证的场景）。
  - 守卫测试 `templates/tests/targets.test.js`：禁止再出现 `platform:chat` 拼接，
    并断言目录合并/去重/标签一致。

- **配置页去掉「编辑 / 保存」（保存必然 409）**：`PUT /api/v1/config` 一律拒绝
  （配置不支持运行时热更新），但仍摆着一个编辑按钮 —— 点下去只会得到「保存会被拒绝」。
  现在页面**只读**，动作改为「复制 / 下载当前生效配置」，文案写清「改 `gateway.yaml` /
  `gateway.local.yaml` 后重启」，密钥与 bot 凭据指向「Bots」页。

- **日志：凭据不再泄漏，永久失败只留一条可执行的 ERROR**：
  - 适配器的 `tracing::warn!` 会把 reqwest 的错误原样打印，而 reqwest 的 Display 带完整 URL
    —— Telegram 的 token 就在路径里（`/bot<id>:<token>/getUpdates`）。实测轮询失败一次，
    **完整 token 就写进了 stdout / 文件日志**。
  - 修法（三层，互相兜底）：
    1. `easybot_core::util::redact_secrets()` 补齐 `eb_` key、URL userinfo，并放宽短 token；
       成为**唯一实现** —— `easybot-api` 的 `log_collector` 改为转调它（此前两份正则不一致，
       于是 core 侧抹掉、环形缓冲里却原样可见）；
    2. `bin` 的日志 writer 加 `RedactingMakeWriter`：**最后一道出口**按行脱敏，
       stdout / 文件 / JSON 三种形态全覆盖（逐个调用点加脱敏必然漏）；
    3. `easybot-adapter-kit::http::transport_error()` 先 `without_url()` 再脱敏。
  - 降噪：一次「凭据失效」原来打三条几乎相同的 ERROR（事件层 / 连接层 / 健康监测层）。
    现在事件层与连接层是 WARN，**唯一一条 ERROR** 给出结论 + 修复动作
    （「Bots」页「重新初始化」，或 `easybot bots set <id> --token …` + `--hot`）。

- **API 文档页内提供 OpenAPI 规格（便于生成 SDK）**：页面底部新增规格面板
  （版本 + 操作数），支持「复制」「下载 `openapi.json`」，正文懒加载（展开时才进 DOM，
  避免每次过滤都重渲染几百 KB）；文案给出生成示例
  （`openapi-generator-cli generate -i openapi.json -g python -o ./sdk`）。
  header 也有「复制 Spec / 下载 openapi.json」按钮。

- **Target 授权列表新增「复制 Target」按钮**：每行一个按钮，复制
  `bot_id:chat_id`（与 `/messages/send` 的 `target` 字段完全一致），
  用户不用再自己拼 bot 与 chat、也不会拼错分隔符；点击后按钮显示「已复制」1.2s。
  通用的复制反馈抽成 `copyWithFeedback()`（会话页的复制 key 也改用它）。

- **轮换 API Key 不再可能「连带」清掉授权**（**加固 + 回归测试**）：
  授权按 **subject** 保存，`rotate` 生成的新 Key 与旧 Key 共享 `subject_id`，
  所以轮换本身**不会**丢授权 —— 这一点现在有 core 与 HTTP 两层回归测试锁住
  （`rotation_preserves_target_grants_of_the_subject`、
  `rotation_preserves_target_grants_and_keeps_the_replacement_authorized`）。
  顺手修掉一个真实缺陷：`purge`（永久删除已吊销 Key）此前不清理授权，
  于是「subject 已无任何凭据」时会留下不可达的孤儿行（测试库里实测 27 条授权里有 22 条是孤儿）。
  现在 `delete_key` 先取该 Key 的 `subject_id`，**仅当该 subject 已无任何凭据**时才删授权
  —— 轮换后删旧 Key 不会影响新 Key 的授权，孤儿行也不会堆积。
  另外补了注释说明：`api_key_rotation_transitions` 对 `api_keys.id` 有外键，
  轮换过渡记录未清时 purging 旧 Key 会失败（真实流程会 `clear_rotation_transition`）。

- **CodeQL 首次运行的 30 条告警已逐条处理**（不是一键忽略）：
  - `js/user-controlled-bypass`（high ×2，`30-tail.js`）：WS 的 `auth_ok`/`auth_failed`
    帧此前直接驱动 `showLogin()` —— 等于让一条消息内容充当安全判断。现在 WS 帧**只更新
    连接状态指示**；是否已登录一律由服务端对 Bearer 的 HTTP 校验决定
    （`auth_failed` 时用**静态路径**请求 `/api/v1/bots?limit=1`，401 由 `api()` 统一回登录框）。
  - `js/missing-variable-declaration`（`debugWs`）：跨文件全局（定义在 `28-apikeys.js`），
    补 `/* global debugWs, debugLog */` 注释后不再误报；
    `js/trivial-conditional` ×2（`loadSessions(isRefresh)`）：参数补默认值 `= false`，
    调用方本来就有「传 true / 不传」两种。
  - `js/bad-tag-filter`（high ×2）与 `js/unused-local-variable`（51 条）：都是结构性误报
    —— 前者在测试里解析我们自己生成的 layout，后者源于「按文件拼接的全局作用域脚本」。
    新增 `.github/codeql/codeql-config.yml`：`paths-ignore` 测试目录 + 排除
    `js/unused-local-variable`，并用**替代门禁**补上这块能力。
  - `js/log-injection`（medium ×5）：WS 日志此前把 URL / `msg.type` / `msg.event` /
    `msg.data` / `ev.reason` 直接拼进 `console`。新增 `logSafe()`（压成单行、控制字符换空格、
    截断 200 字符），WS 的 4 处日志统一改走它 —— 既满足规则，也让 devtools 里不会
    被值里夹带的换行伪造出「另一行日志」。
  - 新增 `scripts/check-dead-frontend.sh`：把 `js/*.js` 当作**同一个全局作用域**统计
    顶层函数/顶层 `var` 的引用次数（符合 build.rs 内联与 dev_assets 逐文件 eval 的真实
    加载方式）。首跑抓出 3 个真死代码并删除：`debugPanelRow`（日志面板改用
    `tr.debug-row` 查询）、`uiField`（被行内模板取代）、`updateSessionsTable`
    （会话表改为整体重渲染）。已接入 `frontend.yml` 与 `release-preflight.sh`。

- **补齐代码侧安全门禁**：此前 Security 页只有 Dependabot 告警，**代码扫描是
  "no analysis found"**（自己的代码没有静态分析），前端依赖也只有依赖机器人盯着。
  - 新增 `.github/workflows/codeql.yml`：CodeQL 分析 `javascript-typescript`
    （`build-mode: none`，覆盖 `templates/js/**` 这个渲染服务端数据的 XSS 面），
    用 `security-and-quality` 查询集；Rust 不进 CodeQL —— 需要完整构建工作区，
    与既有的 clippy/test/跨平台矩阵重复且更慢。
  - `audit.yml` 新增 `npm-audit` 作业：`npm audit --audit-level=high`。
    templates 的依赖全是 devDependencies（vitest/jsdom/eslint），不进运行时产物，
    所以门槛定在 high：低危噪音不阻塞合并，命令注入/原型污染必须当场拦下。
  - `docs/other/iteration-and-ci.md` 新增 §3.6（三层安全门禁）、
    §3.7（合并队列卡在 `AWAITING_CHECKS` 的排障：出队→重新入队）、
    §3.8（依赖类 PR 的本地验证脚本，`--admin` 合并前的兜底）。

## [0.0.50] - 2026-12-07

> 主题：**安全收敛与管理后台体验**。放开/收紧的都对公众可见地写清楚：
> `/openapi.json` 默认 401、`/swagger` 改为说明页、探针默认不含版本号（#240）；
> CSP 去掉 `'unsafe-inline'` 改为 nonce（#242）；后台首页即登录门面，文档与后台
> 同在标签页内跳转（只有一条 WebSocket）。

### Security

- **收紧公网暴露面（#240）**：`/openapi.json` 与 `/swagger` 默认关闭，
  `/api/v1/live`、`/health` 默认不再返回版本号/uptime。
  - `/openapi.json` 匿名访问现在是 **401**（仍可用 Bearer api-key 获取，自动化工具/契约测试
    不受影响）。本地开发/内网用 `api.openapi_public: true`（`EASYBOT_OPENAPI_PUBLIC=true`）打开。
  - `/swagger` 不再是 Swagger UI（它的 HTML 用无 nonce 的 inline script，在收紧后的 CSP 下必然
    白屏），改为**说明页**指向管理后台的「API 文档」标签页；`utoipa-swagger-ui` 依赖随之移除。
  - `version` / `schema_version` / `uptime` 由 `api.probe_details`（默认 `false`）控制，
    内网监控需要时打开（`EASYBOT_PROBE_DETAILS=true`）。
  - 理由：公开规格等于把完整攻击面（52 条管理路径及参数结构）免费交给扫描器；
    精确版本号配合公开 CHANGELOG 可直接定位已知问题。
- **CSP 去掉 `'unsafe-inline'` 与遗留第三方域（#242）**：
  - `script-src` 改为 **nonce** 模式（`'nonce-<每次响应随机>' 'strict-dynamic'`），
    不再包含 `'unsafe-inline'`，也不再白名单 `static.cloudflareinsights.com`
    （页面从未使用该域）—— 注入的 `<script>` 与 `on*=` 属性不会再被执行；
  - 其余指令同步收紧：`object-src 'none'`、`base-uri 'self'`、`form-action 'self'`、
    `font-src 'self' data:`；
  - 前端随之改造：`admin_layout` 的 `onclick="closeModal()"` 改为 id + 绑定；
    API Key 弹窗里 14 处 `onclick`/`oninput`/`onchange` 改为 `data-action` +
    文档级事件委托（动态插入的节点无需重新绑定）；
  - 三方门禁：`scripts/check-csp-policy.sh`（策略本身）、`scripts/test-admin-xss.sh`
    （布局脚本必须带 nonce、源码不得残留 inline 事件属性）、`templates/tests/csp.test.js`
    （每个 `data-action` 都有处理器）；运行期断言在 `tests/api_integration.rs`
    （响应头 nonce 与页面 nonce 一致，且页面不残留占位符）。

### Changed

- **导航统一同标签页（保证管理后台只保持一条 WebSocket）**：管理后台 header 的「文档」与
  文档页的「管理后台」都不再 `target="_blank"` —— 之前会新开标签页，导致两个标签页
  同时挂着管理后台、各建一条 WS 连接（事件重复、连接数虚高）。

- **API 文档页默认全部折叠 + 按钮中文化**：接口多时一屏能先看到 tag 与路径，
  需要时点「展开全部」或逐个展开；`Expand all` / `Collapse all` 改为
  **展开全部 / 收起全部**，调试按钮为「调试（Try it out）」/「执行」，
  视图切换为「示例 / 字段结构」，分区标题为「参数 / 请求体 / 响应 / cURL 示例」
  （保留英文原词作弱化注释，便于对照 Swagger 文档）。

- **修 macOS Chrome「打开管理后台后中文输入法失效」**：
  - 根因：macOS 的 **Secure Event Input（SEI）** 被持有会**系统级禁用所有第三方输入法**；
    Chrome 在密码框获焦时启用 SEI，元素被 `display:none` 隐藏而未触发 `blur` 时可能长期不释放
    —— 现象正是「打开本页面后输入法不能用，关掉标签页立刻恢复」。
    （与 EasyIndie/EasyInputMethod 的 HANDOFF 记录同一现象：
    `ioreg` 里 `kCGSSessionSecureInputPID` 指向 Google Chrome。）
  - 处理：新增 `releaseSecureEventInput()`（只对 `type=password` 生效，不打断普通输入），
    在**登录成功 / 登出 / 关闭改密码弹窗 / 关闭 bot 弹窗 / 页面切后台 / 窗口失焦**时显式 `blur()`；
    登录框**不 autofocus**；登录成功后清空密码值。守卫测试 `templates/tests/ime.test.js`（5 项）。

- **管理会话跨标签页（不必重复输密码）**：`POST /admin/login` 成功后额外种一个
  `HttpOnly; SameSite=Strict; Path=/` 的 Cookie（值即该 1 小时短期会话 key）；新增
  `GET /admin/session` 用它换回 Bearer key（无效则 401 并清 Cookie）；登出时一并清除。
  于是从文档页点「管理后台」、或在另一个标签页打开后台，会直接进入仪表盘。
  Cookie 只被这一个端点消费，所有 API 仍然只认 `Authorization: Bearer`（无 CSRF 面）。

- **文档页导航去重**：`/` 现在就是管理后台，原来的「返回主页」与「管理后台」指向同一处，
  已合并为单个「管理后台」入口；文档页搜索框也补上内嵌放大镜（与后台一致）。

- **API 文档页铺满内容区**：去掉写死的 `max-width: 1080px`（宽屏下右侧曾留大片空白）。

- **图标清晰度：logo / 导航图标 / favicon 都按 2× 以上分辨率重新导出**：
  - 根因：`templates/logo.png` 只有 64×64，却被登录页显示成 96px（放大必糊）；
    导航区图标 20×20 也偏小；favicon 32×32 在高分屏上同样发虚。
  - 现在从 `assets/EasyBot-Rounded.png`（1274×1274 原图）用 lanczos 重新导出：
    `logo.png` **192×192**（登录 hero 显示 96 → 2×）、
    `logo-small.png` **96×96**（导航区改用 `__LOGO_SMALL__` 显示 28px → 3.4×）、
    `favicon.png` **64×64**（`sizes` 同步声明 64x64，并补 `apple-touch-icon`）；
    全部保留 alpha 通道。
  - 导航区标题改用 `.header-title` / `.header-logo` 语义类（图标 28px，原 20px），
    登录 hero 的 logo 也走 `.login-logo`，不再在标签上写死内联尺寸。

- **API 文档页支持 Try it out → Execute（真实请求）**：
  - 每个接口新增 「Try it out」：展开参数表单（路径参数 / 查询参数 / JSON 请求体，
    初值由 schema 生成的 Example Value 填充，输入值跨重渲染保留），点 **Execute**
    用当前管理会话的 API Key 同源发起真实请求；
  - 响应面板显示状态码、耗时、格式化后的响应体与本次请求的 cURL 回显；
    写操作（POST/PUT/PATCH/DELETE）在面板上显式提示「该请求会真实修改服务端数据」；
  - 去掉工具条里的「文档中心」按钮 —— 顶部导航已有「文档」，属于冗余入口。

- **列表工具条去掉冗余文字，搜索图标与输入框一体化**：
  - 搜索框不再有前置「搜索」文字与图标，放大镜内嵌在输入框左侧
    （`.search-input`，聚焦时图标变主题色）；会话 / 日志 / 插件市场 / API 文档四处统一；
  - 「分组」「排序」不再有文字标签，下拉选项本身自带语义
    （「按平台分组」/「按 bot 实例分组」/「最近活跃」…），并补 `title` / `aria-label` 保持可访问性。

- **首页 = 原落地页观感 + 登录表单（无文档入口）**：
  - 未登录时的 `/`（亦即 `/admin`）是全屏 hero：96px logo + 48px「EasyBot」+
    18px 副标题，中部就是密码框 + 登录按钮，底部一行「EasyBot 版本 · GitHub · GPL-3.0」——
    与原落地页同一套留白与字号，不再有卡片与说明文字；
  - 首页**不再**放项目文档入口（文档入口只在管理后台 header 的「文档」）；
  - 为此给 `admin.html` 注入 `__VERSION__`（`build.rs` 与热模板 `dev_assets` 同步，
    逐字节一致测试继续守着两条路径）。

- **API 文档页改为标准 Swagger UI 观感**：
  - 单列（最大 1080px 居中）、按 tag 分节（大标题 + 分隔线）；
  - 每个接口一张卡片：左侧**实心方法色块**（Swagger 配色 GET/POST/PUT/PATCH/DELETE）+
    等宽路径 + 摘要 + 折叠箭头；默认展开、支持 Expand/Collapse all；
  - 展开后依次是 `Parameters` 表、`Request body`（**Example Value ⇄ Schema** 双标签，
    示例 JSON 由 schema 生成）、`Responses`（状态码 + 说明 + 示例）与 `cURL`（可复制）；
  - 顶部过滤输入框固定 34px 高（上一版被 flex 拉成了大方块）。

- **工具条控件统一高度与字号**：
  - 一行工具条里的输入框 / 下拉 / 按钮统一 34px 高、13px 字号，
    「分组 / 排序」等说明文字也用 13px 并与控件同一基线（此前按钮 12px、标签 12px，
    与 13–14px 的控件摆在一起显得参差）；
  - 页头动作区与 API 文档工具条同理。

- **首页 = 管理后台登录页（极简）**：
  - `GET /` 直接渲染管理后台：未登录是登录门面（logo + EasyBot + 副标题 + 密码 + 登录），
    登录后就是仪表盘；`/admin` 是同一页的别名，不再有「落地页 → 点卡片 → 再登录」两跳；
  - 原来的两张卡片与说明文字、落地页模板 `home_layout.html` 与 `home.html` 生成一并删除；
  - 项目文档入口移到管理后台：header 的「文档」链接 + 登录框下方的「项目文档」
    （替换原来指向自身的「← 首页」）；
  - 登录框视觉重做（.login-brand / .login-tagline / .login-foot），去掉旧的内联样式。

- **API 文档页改为真正的文档布局（左侧目录 + 右侧详情）**：
  - 左侧固定目录：搜索框 + 按 tag 分组的方法列表（可滚动、当前项高亮）；
  - 右侧详情：方法与路径标题、摘要/说明、参数表、**请求体 schema 展开成字段表**
    （解析 `$ref` / `allOf`）、响应表（状态码 + 说明 + 类型）、`curl` 示例与复制；
  - 默认选中第一个接口，右侧不再空白；窄屏（<900px）自动堆叠为上下布局。

- **下拉框视觉统一**：`appearance: none` + 自带 SVG 箭头（右侧留 36px，不再贴边），
  宽度按内容自适应（`select.toolbar-select { width: auto; min-width: 132px }`），
  清掉各页写死的 110/130/150/170/180/190/200px 宽度 —— 短选项不再留大片空白。

- **CI 路径过滤**：`coverage.yml` 忽略 `templates/**`、`scripts/**`、`deploy*/**`
  （前端改动不改变 Rust 覆盖率，此前每次改 CSS 也跑 9 分钟覆盖率）；
  `docker.yml` 的 `pull_request` 补上 `paths`（此前任何 PR 都重建镜像 ~9 分钟）。

- **API 文档入口从「首页 → /swagger」迁到「管理后台 → API 文档」**：
  - 根因：CSP 收紧到 `script-src 'nonce-…' 'strict-dynamic'` 后，Swagger UI 页面里
    三个**没有 nonce** 的 `<script src=...>` 一律被拦；于是无论 `api.openapiPublic`
    开不开，点进去都是白屏。给 `/swagger` 单独放宽 CSP 等于在该路径重开注入面，不做。
  - 新增管理后台「API 文档」标签页：读取网关自身的 OpenAPI 规格（`/openapi.json`），
    按 tag 分组渲染方法/路径/摘要，支持搜索、按分组过滤、展开参数与 `curl`、一键复制；
    只有持有效管理会话的浏览器能看到接口清单，减少对外暴露面。
  - `/swagger` 不再挂载 Swagger UI，改为固定的说明页（200 + 指向管理后台），
    **不再引用任何 swagger-ui 资源**；`utoipa-swagger-ui` 依赖移除（含 workspace 依赖）。
  - 首页去掉「API 文档」卡片（两张卡片居中 + 一行说明：API 文档在管理后台、
    自动化工具用 `/openapi.json`）；`api.openapiPublic` 现在只控制「匿名可读规格」。

- **管理后台全站 UI 收口（统一设计风格）**：
  - 每个页签统一 `.page-header`（标题 + 一句话说明 + 右侧整页级动作），
    10 个页签一次性对齐；此前是「有的直接甩一排按钮、有的把标题塞进卡片、有的什么都没有」；
  - 抽出并落地语义类：`.page-title` / `.page-desc` / `.page-actions` / `.section-title` /
    `.card-flat` / `.card-title` / `.cell-primary` / `.cell-sub` / `.cell-muted` /
    `.table-empty` / `.log-card` / `.metrics-rows`，替换各页大段 inline style；
  - 空态统一走 `uiEmptyState`（API Key、会话、插件市场、API 文档搜索无结果）；
  - 插件页：市场与已安装表格改用统一表头/单元格语义类，安装与搜索各占一行工具条；
  - 指标页：标题从卡片里提到页头，明细卡统一 `.card-flat` + `.card-title`；
  - 会话页：页头新增刷新（保留当前排序/分组/过滤）。
  - 新增守卫测试 `templates/tests/pages.test.js`：每个页签必须有页头、导航与页签一一对应、
    不得出现内联样式的 `h3`、图标必须是 SVG（拦 emoji 回潮）。

- **测试/开发实例支持局域网访问（默认仍只监听本机）**：
  - `bash scripts/testenv.sh host 0.0.0.0` —— **只改 `server.host`**，不动 `bots.yaml`
    （已在运行会自动重启并打印所有可用地址）；`testenv.sh host 127.0.0.1` 切回；
  - `EASYBOT_DEV_HOST=0.0.0.0 make ui` 让热模板开发页也能被局域网设备打开；
  - 启动时会列出「本机 / 局域网」地址（自动排除 docker 网桥、VPN 基准段等不可达地址），
    非回环监听时打印安全提示（HTTP 明文 + 默认口令），并提示怎么切回；
  - 新增 `scripts/lan-expose.sh`：WSL2 **NAT** 模式需要 Windows 侧
    `netsh portproxy` + 防火墙放行，脚本自动识别 **mirrored** 模式（此时不需要转发），
    支持 `add` / `remove` / `print` / `status`（提权走 UAC 弹窗）；
  - 修：`testenv.sh init --force` 会用 `secrets/` 全量重建 `bots.yaml`，手填的
    `extra.app_id`、插件 bot、手工 `enabled` 会丢。现在**先备份**成
    `bots.yaml.bak-<时间戳>`，文档也改为推荐 `host` 子命令（v0.0.50 开发期踩过）。

- **首页「API 文档」入口不再白屏**：卡片以前硬链接 `/swagger`，而自 #240 起该 UI 默认
  不挂载（`api.openapiPublic: false`）→ 点进去是 404 空响应，浏览器里就是白页。
  现在：未开启时卡片指向 `/docs`（永远可用）并写明开启方法；`/swagger` 未挂载时
  返回**一页可读的说明**（HTTP 404 + 如何开启），不再让用户猜「功能没做还是没开配置」。

- **API Key 调试面板重做（不再要求输入明文 Key）**：
  - 面板**插在被点击那条 Key 的行下方**（`<tr class="debug-row">`），与条目的归属关系
    一眼可见；同一时刻只开一个，再次点击收起；
  - 删掉「粘贴完整 API Key」输入框：历史 Key 的明文服务端也不持有（只在创建时返回一次），
    让用户把生产密钥粘进浏览器既是泄漏面也不可用；
  - 判定改为**服务端模拟** `POST /api/v1/api-keys/{id}/debug`（无副作用）：逐项给出
    状态 / 过期 / 接口权限 / Target 授权 / 配额 的结论与原因，接口权限走的是
    `server::required_permission()`（与真实鉴权同一张表，不会出现「调试说通、真调用 403」）；
  - 「该 Key 会收到什么事件」用管理会话 + `as_key_id` 观察：服务端改用被调试 Key 的
    subject/权限/Target 授权过滤事件（管理权限本身已覆盖全部 Target，不提权）。

- **删除 bot 会连带清理凭据、数据目录与数据行**：
  - 运行期痕迹（`adapters`/`pending`/`statuses`/`configs`/登录单元格/重连状态/游标）全部清空
    —— 此前 `stop()` 只把状态改成 `Stopped`、`configs` 里还留着凭据，健康监控可能把
    已删除的实例**复活**；
  - 删除实例数据目录（`bots/<id>` 或 `dataDir`；**拒绝**删除顶层目录/含 `..`/绝对路径，
    避免一个写错的 `dataDir: .` 把配置目录抹掉）；托管密钥 `secrets/bot-<id>.token` 依旧删除；
  - 数据库侧清理该实例的**会话、消息、出站投递记录、Target 授权**（授权留着会让同名 bot
    重建后继承旧权限），删除响应里返回各类计数（`purged`）便于核对。

- **失败原因不再泄漏内部哨兵**：`POST /sessions/batch-delete` 的 `skipped[].reason`
  统一为 `not_found` / `forbidden` / `failed`（此前会把 `__session_not_found__` 原样返回）。

- **彻底删除 `GatewayConfig.adapters`（旧 `adapters:` 模型的最后残留）**：
  - 配置结构体不再有该字段；启动/`doctor`/`easybot bots import` 改为读取**原始 YAML**
    的 `adapters:` 段（`legacy_adapter_platforms*()`）—— 否则 serde 会静默忽略，
    用户只会看到「起了但一个 bot 都没有」。
  - `POST /adapters/{platform}/start|stop` 与 `GET .../status` 改为从 `bots.yaml`
    解析该 transport 类型下的实例（此前从 `config.adapters` 取凭据，而该字段早已为空 →
    用空 token 起一个必然鉴权的适配器，且不落任何实例记录）：
    无实例 → **404 `PLATFORM_NOT_FOUND`**（旧行为是 200 + `ok:false`，掩盖平台名写错）；
    多实例 → start/stop 作用于全部（幂等），status 返回聚合 + `instances[]`。
    审计仍成对记录 `adapter.start.requested` → `adapter.start.completed`（含 404 分支）。
  - e2e 测试同步改为用 `BotsFile` 配置实例（`configure_platform_bot`），不再伪造 `config.adapters`。

- **部署工具包完整性守卫**：`scripts/test-release-assets.sh` 新增静态比对——生产
  `docker-compose.production.yml` 里每个 `./x:/container/path` 挂载都必须被
  `scripts/build-deploy-kit.sh` 打包（漏复制会让「解压即部署」失败而 CI 全绿）。

- **脚本/编排层环境变量有了唯一索引**：新增 `docs/other/script-env-vars.md`，
  按「编排层 / 测试夹具 / 开发工具 / 发布流水线」分类列出所有 `EASYBOT_*` 脚本变量
  及其读取方，并明确「应用配置不走脚本变量」的边界（`EASYBOT_PORT` 是唯一例外）。
  顺带修掉 `prometheus.yml` 里过时的「metrics at /metrics」注释。

- **配置模板与文档收敛到当前模型（RFC-0002 之后）**：
  - `easybot --init` 生成的 `gateway.yaml` 重写：文件分工（gateway / local / bots.yaml /
    .env）、metrics 真实路径、retention/webhooks/plugins 说明都按现状写；仓库根
    `gateway.yaml` 与它**逐字节一致**（新增测试守住，防止再次漂移）。
  - `.env.example` 也改为由 `generate_env_example()` 生成并逐字节同步，补上
    `EASYBOT_OPENAPI_PUBLIC` / `EASYBOT_PROBE_DETAILS` / `EASYBOT_BOOTSTRAP_BOTS` 等开关，
    去掉「首次启动会按检测到的令牌生成 bots.yaml」这类会误导的操作暗示。
  - `docs/01` §4.3 环境变量改为**分类表**（应用行为开关 / `*_FILE` 约定 / 编排层变量），
    §4.4 配置参考与 schema 对齐并列出「已移除项」；`docs/04`、`deploy-kit/README`
    去掉遗留的 `adapters:` 配置示例与「用 `EASYBOT_WECHAT_ENABLED` 切换」的旧做法
    （那样写现在会**拒绝启动**）。
  - `--init` 的交互向导不再把密钥写进 `.env` + 生成 `${VAR}` 引用，改为与 Web 页 /
    `bots set` 一致：写 `secrets/bot-<id>.token`（0600）+ `tokenFile:`（`${VAR}` 仍支持，
    但不再是向导教的默认路径）。
- **移除两个从未被读取的配置项**（设了不生效比没有更糟）：
  - `storage.sslMode` —— PostgreSQL TLS 由连接串参数控制，该字段 0 读取点；
  - `api.websocket.enabled` —— 0 读取点（要限制实时事件请用 API Key 的
    `websocket:connect` 权限）。
  旧配置里保留这两个键不会报错（serde 忽略未知键），可安全删除。

### Added

- **会话页「批量操作」按需进入选择模式**：平时列表不显示前导复选框（行内直接「改名 / 删除」），
  点工具栏的「批量操作」才出现全选框与「删除所选 (N)」，「退出批量」清空选择并复原表格列。
  分组表头与空态的 `colspan` 随列数自适应。

- **`docs/other/iteration-and-ci.md`**：把迭代节奏的实测数据与分层门禁策略写清楚
  （CI 单次耗时、本地门禁耗时、五条根因、L0–L3 分层建议、分支/批量/路径过滤做法）。

- **`POST /api/v1/sessions/batch-delete`**：会话批量删除（最多 200 个/次），逐条复用
  单条删除的完整语义（Target 授权校验 → 删消息 → 删投递 → 删会话 → 审计），
  单条失败不影响其它条目，`skipped` 说明哪些没删及原因。会话页新增「全选 / 每行勾选 /
  删除所选（N）」。
- **会话列表支持排序 / 分组 / 过滤**：排序（最近活跃 / 最早活跃 / 名称 / 平台 / Bot 实例）、
  分组（按平台 / 按 bot 实例，带分组表头与计数）、过滤（关键词搜名称/key/chat id +
  平台下拉 + bot 实例下拉），状态在切标签页后保留。
- **共用平台选择组件（`templates/js/03-platform-select.js`）**：`fetchPlatformTypes()`
  缓存一次 `/bots/platforms`，`fillPlatformSelect()` 统一填充。排序规则为
  **内置平台在前、插件扩展平台在后**，组内按平台 id 排序（不用中文展示名，避免
  collation 差异）；插件平台带「· 插件」后缀，已卸载但仍有实例的带「（未注册）」。
  Bots / Messages / Sessions 三处「按平台筛选」与 bot 表单共用同一组件。
- **`POST /api/v1/api-keys/{id}/debug`**：API Key 调试（服务端模拟，不需要密钥材料）。
- **`/api/v1/system` 增加 `binary.version`**：`/health` 默认不返回版本号（#240），
  管理后台 Overview 是已认证页面，用它补齐版本/运行时间，避免生产默认配置下显示空白。

- **凭据来源可见（`token_source`）**：`GET /bots` 新增字段，界面「配置」列从
  笼统的「凭据已配置」改成 **凭据·托管 / 凭据·文件 / 凭据·环境变量 / 凭据·配置内**
  （悬停有完整说明）。此前用户无法判断密钥到底存在 `secrets/bot-<id>.token`、
  自己的 `tokenFile`、还是环境变量里 —— 换凭据时容易改错地方或误以为没生效。
  编辑弹窗也会就当前来源提示「填新值会改到哪个文件」。
- **`easybot bots set --app-id`**：飞书 / QQ 换账号时 App ID 也能用 CLI 改（此前只能
  在 Web 页或手工编辑 `bots.yaml`）。
- **`docs/01`「换一批凭据（轮换 / 换账号）」**：三条路径（Web / CLI / 测试环境）
  与各自的行为差异，含「想原地替换自己的 `tokenFile` 该怎么改」。

### Fixed

- **Overview / Metrics 的 bot 计数收敛到同一真值**：两处此前各算一套（Overview 读
  `statuses` 缓存长度、Metrics 读 `adapter_status` 指标序列），删除 bot 后都会把已删除
  实例算进去（用户看到 `9/20` 却只有 7 个 bot）。现在：
  - 服务端新增 `AdapterManager::instance_summary()`（`configured` / `enabled` /
    `connected`，**以 `bots.yaml` 为唯一真值**），`/health`、`/ready` 都用它；
  - `list_statuses()` 丢弃模型里已不存在的孤儿条目（模型为空时不过滤，兼容嵌入式用法）；
  - 删除 bot 时 `MetricsRegistry::forget_adapter()` 移除该实例的 `adapter_status` 序列
    （`GaugeVec` 的 label 不会自删，否则页面上永远有一个「幽灵实例」）；
  - 前端 Overview 的「bot 在线」与 Metrics 卡片都取 `/health.adapters`，Metrics 的
    「实例状态」chip 改取 `/api/v1/bots`（配置里的实例），指标序列只用于「原始数据」视图。
- **会话与消息的存在性一致**：删除会话本就删其消息，但历史版本留下的孤儿消息会一直存在
  （会话被 TTL 淘汰/早期实现只删会话）。`RetentionWorker` 新增孤儿消息回收
  （`delete_orphan_messages`，保留 1 小时宽限以避开「消息已落库、会话行还没写」的竞态）。
- **改完密码回到登录页，按钮停在「登录中…」点不动**：登录提交时按钮被置为
  `disabled` + 「登录中…」，只有**失败**分支才复位；成功登录时浮层隐藏，按钮就
  一直停在加载态。之后任何回到登录页的路径（改密码后被注销、退出登录、会话过期）
  都会看到一个点不动的按钮，必须刷新页面才能用新密码登录。现在抽出
  `resetLoginForm()`（复位按钮 + 清空输入 + 清错误提示），`showLogin()` 与登录成功
  路径都会调用；新增 `tests/login.test.js` 守这条。
- **审计链内存头过期后，管理员登录直接 500**：`record_audit` 用进程内缓存的
  `audit_head` 做乐观更新（`WHERE head_hash = <cached>`），一旦数据库被进程之外
  改写（备份还原、回滚演练、运维替换文件，或 PostgreSQL 多实例并发追加），
  缓存头就与库里的头脱节 → 更新命中 0 行 → 报
  `audit chain anchor does not match current head` → **所有审计写入失败**，
  而登录必须先写审计，于是登录 500（只能重启恢复）。
  现在追加时在事务内读 `audit_chain_state` 的头为唯一真值，并用「乐观更新 + 最多 4 次
  重试」处理并发追加；内存缓存仅用于加速读取。新增回归测试
  `audit_append_survives_stale_in_memory_head`（旧实现下该测试会以同样的错误信息失败）。

- **Web 换凭据后 `token_source` 误报 `inline`**：`BotAdmin::update` 返回的视图用的是
  **物化前**的配置（`token=明文`、`token_file=None`），而文件早已写成
  `secrets/bot-<id>.token` —— 界面因此把「托管」显示成「凭据在配置内」。
  现在与 `create` 一致，物化后以文件版本为准。
- **`testenv.sh init` 会丢掉在 Web 上改过凭据的实例**：托管密钥文件叫
  `secrets/bot-<id>.token`，旧逻辑只认 `<id>.token`，`bot-` 前缀被判为
  「未知平台前缀」直接跳过 → 重新 init 后 bots.yaml 少了几个 bot。
  现在会剥掉 `bot-` 前缀再推导平台。
- **管理后台「回复」按钮用平台名当 target，导致回复必然失败**（用户反馈：
  「接收消息正常，回复时发生错误」）：`renderMessageRow` 拼的是
  `platform + ':' + chat_id`，而 `target` 首段必须是 **bot id**。默认 bot
  （`bot_id == platform`）下看不出问题，一旦实例 id 与平台名不同（如生产
  `feishu_orzmc`）回复就报 `'feishu' 是平台名，不是 bot id`。
  现在回复用 `bot_id`（无则回退 platform），Target 输入框附带会话候选
  （datalist 直接给 `botId:chatId`）与说明，消息表格新增 **Bot** 列。
- **会话/事件/列表的授权判定用 `platform` 而不是 `bot_id`（跨实例越权）**：
  `target_grants` 已按 `bot_id` 存储，但四处读取路径仍在用 transport 类型比较，
  于是「授权了 `feishu_work`」会连带放行同平台 `feishu_home` 的**同一 chat**：
  - `GET /sessions` 列表过滤（`grant.platform == session.platform`）；
  - `GET/PUT/DELETE /sessions/{key}` 的会话级鉴权；
  - `GET /chats/{platform}` 列表过滤；
  - WebSocket 事件推送（用 `event.data.platform` 判定是否推给该 subject）。
  现在统一走 `Session::routing_id()` / `bot_id`；新增回归测试
  `sessions_list_scopes_grants_by_bot_id_not_platform`（同平台两 bot 共享 chat，
  只授权其中一个 → 另一个不可见）。
- **`target` 首段写成平台名时在单实例部署下直接被拒**：RFC-0002 之后首段语义是
  bot id，但单 bot 部署（`bot_id == platform`）与存量脚本一直写平台名，多实例
  部署升级时则会让老配置全部报错。新增 `AdapterManager::resolve_target_bot_id()`：
  实例 id 原样；平台名 + **恰好一个**实例 → 自动解析到它；平台名 + 多个实例 →
  400 并列出实例 id（**不猜测**，投错 bot 比报错更危险）。`/messages/send|batch|
  edit|delete`、`/chats/{bot}`、创建 Target 授权都走这套规则。
- **Target 授权接口只接受 `platform` 字段**：语义上它是路由身份但字段名是 transport，
  前端也只能按平台名渲染。现在请求体接受 `bot_id`（推荐；`platform` 保留为兼容别名），
  授权列表与选择器按 **Bot ID / Chat ID / 平台** 三列展示，同一平台的多实例共享
  chat 时不再被合并成一条。
- **启动日志把指标端点写成 `/metrics`，实际是 `/api/v1/metrics`（#241）**：
  照日志配 Prometheus 会一直 404。现在日志打印**完整真实路径**并注明需要 Bearer api-key：

  ```
  INFO easybot: Prometheus metrics enabled at /api/v1/metrics (requires Bearer api-key; ...)
  ```

  同步修正 `metrics.rs` 两处注释、`gateway.yaml` 与脚手架模板里的 `metrics.path` 说明
  （它是相对 `basePath` 的路径）。`docs/01` 新增「可观测性」小节，给出可直接抄的
  Prometheus `scrape_config`（`metrics_path: /api/v1/metrics` + `authorization.credentials_file`），
  以及「最小权限 key（只授 `MetricsRead`）」的做法。

## [0.0.49] - 2026-12-05

### Breaking Changes

- **API 收敛（BREAKING）**：
  - `GET /api/v1/adapters`（实例列表）**移除** —— 它与 `GET /api/v1/bots` 完全重复；
    请改用 `GET /api/v1/bots`（分页字段 `bots/total/limit/offset` 语义不变）。
  - `GET /api/v1/adapters/types` **迁移**为 `GET /api/v1/bots/platforms`
    （响应结构不变，仅路径/类型名变化）。
  - 保留 `POST /api/v1/adapters/{platform}/start|stop` 与
    `GET /api/v1/adapters/{platform}/status`：它们按 **transport 类型**控制，
    不依赖 `bots.yaml`（e2e 测试与运维脚本在用），与 `/bots/{id}/...` 不是重复能力。
  - 升级提示：外部脚本把 `/adapters` 列表换成 `/bots` 即可；`/adapters/types` 换成
    `/bots/platforms`。
- **请求体字段以 snake_case 为准**：`PATCH/POST /bots` 现在同时接受
  `token_file`/`app_id`/`dry_run` 与 `tokenFile`/`appId`/`dryRun`（此前 camelCase
  被**静默忽略**，复选框点了没反应）。新代码请用 snake_case；camelCase 作为别名保留。

### Changed

- **`POST /bots/{id}/start` 幂等**：已在运行/正在连接时返回 200/202 而不是
  `500 Internal error: Adapter 'x' is already running` —— 前端按钮、运维脚本、
  健康监测都会重复调用，此前看起来像服务端故障。
- **`target` 首段写成平台名时给出可操作提示**：`send` 不再返回
  `503 ADAPTER_NOT_CONNECTED`，而是 400 + 「'easybot-hello-adapter' 是平台名，
  不是 bot id。该平台下的实例：hello。target 首段应为 bot id，例如
  target="hello:<chatId>"」。单 bot 场景（bot_id == platform）掩盖了这个问题。

- **Bots 页：微信实例不再误显示「待扫码登录」**：微信没有可填凭据（扫码登录，
  凭据在 `dataDir`），此前只要 `token_configured == false` 就标黄「待扫码登录」，
  与状态列的「运行中」自相矛盾。现在按连接状态区分：已连接 → **已扫码登录**，
  未连接 → **待扫码登录**。
- **「已注册但还没有实例」提示卡说清来源并可关闭**：`GET /api/v1/bots/platforms`
  新增 `plugin` 字段（平台由哪个插件提供），提示卡据此写明
  「`easybot-adapter-x`（插件 **easybot-adapter-x**）」，并提供
  **不再提示**（按平台记在浏览器 `localStorage`，装了新插件仍会提示新平台）。
- **表格操作列按内容收窄**：`.col-actions` 增加 `width: 1%`，多余宽度分给其它列 ——
  此前 100% 宽的表格把操作列拉得很宽，按钮挤在最右边、左侧一大片空白。

- **管理后台合并 Adapters → Bots**（减少重复页面）：两个标签页职责高度重叠
  （启停按钮、状态徽章、重试信息两处都有），现在只保留 **Bots 一页**：
  - Bots 页包含配置管理（新建/编辑/删除/复制/批量导入/凭据/dataDir）+ 运行态
    （状态徽章、重试次数、**下次重试倒计时**、最近错误、最近消息时间）；
  - 删除 `Adapters` 标签页与 `templates/js/23-adapters.js`，倒计时逻辑迁到 Bots 行内。

- **管理后台 UI 重做（Bots 页）**：
  - 翻页区独立成 `table-footer`：左侧统计（`共 N 个实例 · 第 a–b 条 · 已连接 c`），
    右侧页码（`当页 / 总页数`）+「上一页 / 下一页」，**去掉箭头字符**；
    页码用等宽数字（`tabular-nums`）与固定最小宽度，翻页时不左右跳动、与表格右缘对齐；
  - 删除 Bots 页顶部「bot 定义的唯一真值是 bots.yaml…」说明段落（信息已在弹窗与文档里）；
  - 工具栏按钮与表格操作列统一为 **图标 + 文字**（新建/导入/刷新、启动/停止/编辑/复制/删除）。

- **新建 bot / 批量导入弹窗重做**：
  - 新建：图标化标题 + 副标题、平台与 Bot ID 两列并排、字段说明就近显示、
    `baseUrl` / `dataDir` 收进「高级选项」折叠区、启用开关做成整行卡片、底部固定操作栏；
  - 导入：左侧 YAML 编辑器 + 右侧字段速查（`id`/`platform`/`token`/`enabled`）、
    「填充示例」一键插入、错误逐条列出（等宽字体）、进度与错误分区显示。

- **图标体系：emoji → 内联 SVG**（跨平台外观一致）：
  - 新增 `templates/js/01-icons.js`：Feather 风格线性图标（24×24 / 2px stroke /
    `currentColor`）与 `icon()` / `platformHtml()` / `iconNames()`；
  - 管理后台、首页、文档页所有 emoji 图标（按钮、标题、状态点、平台标识、
    弹窗、提示条、复选框勾选）全部替换为 SVG 或纯 CSS 形状 —— 同一个页面在
    Windows / macOS / Linux / 移动端渲染完全一致，不再受 emoji 字体影响；
  - 平台列改为「品牌色线性图标 + 名称」（`platform-cell` 固定图标宽度，文字成列对齐）；
  - 新增 `templates/tests/icons.test.js` 守卫：布局里禁止 emoji、每个
    `data-icon="x"` 必须在 `ICON_PATHS` 中存在（防拼错静默丢图标）、CSS 里不得有 emoji 伪元素。

- **Bot 管理全部可在 Web 完成（新建 / 编辑 / 删除 / 修复 / 批量导入 / 清理）**：
  - 新建弹窗按平台切换凭据字段：Telegram、Discord 只填 **Bot Token**；
    飞书、QQ 填 **App ID + App Secret**；微信个人号不用填（扫码登录）。
    每个字段都带「从哪里拿」的说明，不再让人猜。
  - 平台下拉去掉重复文案（此前显示成 `Telegram · Telegram`、`QQ · QQ`）。
  - 新建时 **Bot ID 随平台自动跟随**（`telegram` → `telegram-2` …）；手动改过即停止跟随，
    「建议」按钮可重新生成。
  - 删除「高级选项」折叠区（`baseUrl` / `dataDir`）：新建只收必要信息，目录自动派生。
  - 新增 **修复** 操作（`POST /api/v1/bots/{id}/repair`）：重读 `bots.yaml` → 停止 →
    重新初始化并连接，用于「改完凭据没生效 / 运行态卡住 / 永久失败后想再试一次」。
  - 新增 **清理**（`POST /api/v1/bots/cleanup`）：默认 `dry_run` 预览，列出
    「已停用」「缺凭据」两类实例，确认后才删除（微信扫码登录不计入缺凭据）。
  - 批量导入：示例覆盖**全部 5 个平台**（含飞书/QQ 的 `app_id` + App Secret、微信无凭据），
    新增「覆盖已存在的同 ID bot」开关（**默认跳过，绝不静默改写现有配置**），
    完成时分别报告 新建 / 覆盖 / 跳过 数量。

- **凭据不再要求 `${VAR}`**：页面直接填 Token / AppSecret，服务端落成
  `secrets/bot-<id>.token`（目录 0700、文件 0600），`bots.yaml` 只写
  `tokenFile: secrets/bot-<id>.token`。用户不必理解环境变量语法，配置文件也能安全备份/截图。
  删除实例或清空凭据时会一并清理托管密钥文件（用户自带的 `tokenFile` 不动）。

- **前端组件化**：新增 `js/02-ui.js`（`uiButton` / `uiField` / `uiNote` / `uiEmptyState`）；
  `.btn` 统一 `inline-flex + gap` 控制图标与文字间距，删掉各处手写 margin —— 间距只在一处定义。

- **微信扫码登录搬到管理后台**（不用再看日志/终端）：
  - 新增 `GET /api/v1/bots/{id}/login`：返回登录状态
    （`waiting` / `scanned` / `confirmed` / `expired` / `failed`）+ **服务端渲染的二维码 SVG**
    （纯 `<rect>`，不引前端库、无外部资源）；
  - Bots 表格对未连接的微信实例显示 **扫码登录** 按钮；新建微信 bot 且启用后自动弹出二维码；
  - 弹窗 2 秒轮询：等待扫码 → 已扫码待确认 → 登录成功自动刷新列表；过期自动刷新，超时提示重试；
  - 终端仍会打印二维码（无头部署可用），但提示语改为指向管理后台。
  - 实现要点：`AdapterInstance` 增加 `login` 共享单元格，由 `AdapterManager` 在 **connect 之前**
    创建 —— 扫码发生在 `connect()` 内部，此时适配器还没进 `adapters` map，否则页面永远查不到二维码。

- **`bot_id` 规范化**（安全/一致性）：
  - 必须**小写** `[a-z0-9_-]{1,32}`（大写会被拒绝并提示）——`bot_id` 是会话 key 前缀、
    `target` 前缀、指标 label 与授权粒度，大小写混用会导致「看起来同一个 bot、实际两个实例」；
  - 唯一性判定改为**大小写不敏感**：`Telegram` 与 `telegram` 视为冲突（创建 409、加载报错）；
  - **创建后不可修改**：`PATCH /api/v1/bots/{id}` 现在显式拒绝 `id` 字段（400，含修复提示），
    不再静默忽略；传相同值视为幂等；
  - 后台「Bots」表单与 `easybot bots add --help` 同步说明这三条规则。
  - 迁移：若已有大写 `id`，启动会报错并指出具体条目；改成小写后旧会话按 TTL 自然过期
    （改名等价于新建实例）。

- **管理后台支持改密码**（顶栏「改密码」）：校验当前密码 → Argon2id 哈希 →
  写入 `{config_dir}/secrets/admin_password.hash`（0600，优先于配置/env）→
  立即生效并**注销所有管理会话**（回到登录页，用新密码登录）。
  新增 `POST /api/v1/admin/password`（需 `ConfigWrite` 权限）。

- **Metrics 页可区分同平台多实例**：「实例状态」原先只取 `platform` 标签，
  `discord-prod` 与 `discord-test` 都显示成「discord 在线」；现在用 `bot` 标签
  （实例 id）+ 平台图标，并按平台/实例排序。

- **Metrics 页区分客户端与服务端错误**：HTTP 明细不再笼统显示「N err」，
  改为 `N×4xx`（黄：方法不对/未授权/不存在）与 `N×5xx`（红：服务端故障）。

### Added

- **`scripts/test-hello-plugin.sh`**：hello 样例 13 项端到端冒烟（平台注册 →
  建实例 → 连接 → 发送/落库 → 寻址提示 → 停用/启用 → 删除），不需要凭据。
- **`docs/15`「装好之后怎么测」+ `docs/16`「事件契约」**：`message.inbound`
  的必填字段、最小可用 payload、以及「样例为什么只发简化 payload」。
- **`GET /api/v1/bots/platforms` 新增 `plugin` 字段**：标明平台由哪个插件提供。

- **Bots 表格新增「最近消息」列**：显示 `3 分钟前 / 2 小时前 / 3 天前`（悬停看绝对时间，
  从未收发显示 `-`）。数据来自 `GET /api/v1/bots` 新增的 `last_message_at` 字段
  （`MessageStore::last_message_at_by_bot()` 一次 `GROUP BY` 聚合，SQLite/PostgreSQL 均有实现），
  避免按 bot 逐个查询。**空闲不是故障**：它独立于状态列，不参与健康判定。

- **术语统一：界面叫「平台 / bot」，不再出现「适配器」**：
  - 管理后台（Overview 统计卡、指标卡、Bots 页错误提示、API Key 权限分组）、
    CLI（`easybot doctor` 的平台检查）、用户手册（`docs/01`、`docs/03`）、README
    与外部集成文档（`docs/19`）里的「适配器」全部改为「平台」或「bot 实例」；
  - 首页卡片文案「适配器管理」→「机器人管理」；
  - 新增 `前端守卫测试`：渲染后的可见文本里不得出现「适配器」（注释/代码不算）。
  - **明确保留**（属于对外契约或内部实现名，改名会破坏兼容）：`PlatformAdapter` /
    `AdapterManager` 等类型名、`easybot-adapter-*` crate 与 `adapter-*` feature、
    `/api/v1/adapters/{platform}/...` 路径、`/health` 的 `adapters.*` 字段、
    `adapter_status` / `easybot_adapters_connected` 指标、`adapter.*` 事件名。
    详见 `CLAUDE.md`「术语与命名」。

- **Bots 表单「建议 id」**：新建时按平台自动生成未占用 id（`telegram` → `telegram-2` → …，
  大小写不敏感跳过已占用），用户不用自己猜名字；切换平台且 id 为空时自动刷新。

- **`GET /api/v1/bots/{id}`**：补齐单实例读取（此前只有 PATCH/DELETE），返回脱敏视图，
  与其它资源对称；OpenAPI 同步。

- **管理后台全功能验收**（`make testenv-web` / `bash scripts/testenv.sh web`）：
  - `web_audit.py`：5 个页面 200、JS 里 129 个 `getElementById` 与 admin.html 的 DOM 契约、
    UI 调用的 25 个端点无 5xx、**`server.rs` 路由 ↔ OpenAPI 双向比对**（0 缺 / 0 悬空）、
    每个 operation 必须有 tag/summary/成功码
  - `ui_flows.py`：bot 增/改/停/删、会话改名与回退、API Key 创建/轮换/吊销/清除、
    plugins/logs/metrics/system/config 读取、`PUT /config` 必须 409（25 项断言）
  - 期间补齐 9 个 operation 的 `summary`，`/ws` 的 101 与 `PUT /config` 的 409 纳入判定
  - **接入发版预检**：`release-preflight.sh` 在有 `~/.easybot-test` 时自动跑 `testenv.sh web`，
    只停掉本次预检启动的实例；CI 无凭据时打印跳过，不阻断发版（`EASYBOT_PREFLIGHT_SKIP_WEB=1` 可关）

- **测试环境凭据配置与验收 SOP（`bash scripts/testenv.sh`）**：把「配凭据 → 起测试实例 →
  多平台多 bot 隔离验收 → 泄漏自检」收敛成 3 条命令，便于每次迭代快速复跑：
  - `secrets`（录入，不回显）/ `init`（生成 gateway.yaml+bots.yaml）/
    `check` / `start` / `stop` / `status` / `verify` / `clean`
  - `init` 做**凭据占用检测**：被本机其它实例（如生产容器）持有的凭据自动写成
    `enabled: false`，避免与生产抢同一 bot 会话；`check` 会指出占用者
  - `verify` 串起状态表 + 隔离矩阵（多实例/授权/metrics/生命周期）+ 泄漏审计，失败退出码非 0
  - 文档：`docs/other/test-env-sop.md`；`make testenv` / `testenv-verify` / `testenv-stop`
  - 脚本内置脱敏，所有输出（含 `--verify`）只含文件名/权限/状态，可直接分享

- **安全地用真实凭据做本机多平台多 bot 测试**（`docs/other/local-multi-bot-testing.md`）：
  - `scripts/setup-test-secrets.sh`：不回显、不进 shell 历史地录入凭据，写到仓库外
    `~/.easybot-test/secrets/`（目录 0700、文件 0600）；`--verify` 只打印文件名/大小/权限，
    `--print-bots-yaml` 生成只含 `tokenFile:` 引用的配置模板
  - `scripts/check-secrets.sh`：扫描已跟踪 / 暂存 / 未跟踪文件中的 token 形态
    （Telegram / Discord / Slack / GitHub / AWS / JWT / 私钥），命中即失败；
    只输出 `文件:行号`，**从不输出匹配内容**。已接入 `verify-push.sh` 与
    `release-preflight.sh`（推送与发版前自动运行）
  - `scripts/test-tokenfile-secrets.sh`：端到端断言 `tokenFile` 链路可用且不泄漏
    （`bots list` / `GET /bots` / 日志 / 报错都不含密钥；0644 与符号链接被拒）
  - `.gitignore`：`bots.yaml`、`**/secrets/`、`.easybot-test/`、`*.token`、`*.secret`、
    `*.pem`、`*.key`

- **管理后台本地开发循环**（`make ui` / `make ui-smoke`）：debug 构建下设置
  `EASYBOT_DEV_ASSETS=1` 后，`GET /admin` 每次请求从 `templates/` 重新拼装，
  改 `js/*.js`、`css/*.css`、`admin_layout.html` **保存即生效**（页面轮询
  `/admin/_dev/revision` 自动刷新），不必重新编译；`scripts/test-admin-ui.sh`
  用真二进制 + 真 HTTP 覆盖「0 bot 也能建 bot」、下拉数据源语义与热模板生效，
  已接入 `release-preflight`。

- **`make ui` 端口占用不再直接失败**：优先端口被占用（Docker / 已运行网关很常见）时
  自动顺延到下一个空闲端口并提示；`EASYBOT_DEV_STRICT_PORT=1` 改为直接报错。
  数据目录默认放到 Linux 侧（`~/.cache/easybot-dev-ui`），避免 `/mnt/e`（9p/drvfs）
  上 `chmod` 不持久导致 `bots.yaml` 的 0600 校验拒绝启动。

- **`EASYBOT_PORT` 环境变量**：覆盖 `server.port`，并在**绑定监听之前**生效
  （此前只影响 `/config` 的报告值，实际监听仍是配置文件端口）。绑定失败时的错误
  改为可操作提示（端口 + 占用排查命令 / 权限不足），不再只有 `os error 98`。

- **插件安装后立即加载**（不必再重启网关）：
  - 安装/更新落位后自动执行「加载 → 验签 → 注册工厂 → 启动该平台已配置的实例」；
  - `POST /plugins/install` 响应新增 `platform`（已加载的平台）与 `load_error`（失败原因），
    页面据此提示「已加载平台 X」或「安装成功但加载失败：…」；
  - 离线 `install --file` 同样立即生效。

### Fixed

- **插件发布的 `message.inbound` 不合法时静默丢弃**：宿主两个订阅方都按
  `InboundMessage` 反序列化，payload 少字段就什么都不发生（会话与历史都不出现），
  插件作者只能看到「消息没进来」。现在 IPC 层校验契约并在**每个插件首次**打一条
  WARN，指明缺哪个字段、并指向 `docs/16`「事件契约」。

- **管理后台 WebSocket 每 60 秒被误判断线**：服务端只发**文本**帧 `{"type":"ping"}`
  并等待客户端回文本 pong，而标签页进入后台时浏览器会节流 JS 定时器 → 回复超时 →
  服务端断开并打 WARN（日志看起来像故障）。现在心跳**同时发送控制帧 Ping**
  （浏览器网络栈自动回 Pong，不受节流影响），静默 75 秒实测仍在线；
  真正的死连接仍会在超时后断开，但日志降为 `debug`（属正常生命周期）。
- **在管理后台新建/编辑 bot 直接报 400**（用户可见：「invalid type: string
  \"{\\\"id\\\":...\"", expected struct CreateBotRequest」）：`api()` 无条件
  `JSON.stringify(body)`，而部分调用点传的是**已序列化**的字符串 → 双重编码，服务端收到
  的是一个 JSON 字符串而不是对象。同一 bug 也让「发送测试消息」「安装插件」失败。
  现在 `api()` 同时接受对象与字符串（字符串不再二次编码），调用点统一传对象；
  新增 `tests/api.test.js` 守这条（含真实服务端的 UI 路径联调）。

- **API Key 页按钮显示成代码文本**：图标拼接写进了模板字符串
  （页面上出现 `' + icon('shield', { size: 12 }) + 'Target 授权`）。
  已修，并加了一条守卫测试：按字符追踪模板字符串状态，禁止在模板字符串里用 `' + icon(...)`
  （单引号字符串里的同样写法是正确的，所以不能只做文本匹配）。

- **日志里的告警收敛**：
  - 「`bots.yaml` 含明文凭据」只在**每进程每文件**提示一次（此前每次加载都打一次）；
  - QQ 的 `invalid session before READY` 属于**自愈**（intent 不匹配时自动切换），
    降级为 INFO 并写明原因，不再看起来像故障；
  - 静置观察 60s：`WARN`/`ERROR` 数量为 **0**（限流与管理员登录失败仍保留 WARN —— 它们是安全审计记录）。

- **`bots.yaml` 会把密钥明文写回**（安全）：`BotsFile::load()` 把 `tokenFile` 的内容解析进
  内存的 `token` 字段，而任何一次 CRUD（创建/更新/清理）都会把内存模型序列化回文件 ——
  于是 `secrets/*.token` 的明文被复制进 `bots.yaml`。现在序列化时**有 `tokenFile` 就不写 `token``**，
  并加了回归测试（`save_does_not_leak_resolved_token_file_secret`）。
  「`bots.yaml` 里有明文凭据」的警告也从「每次加载都打」改成每进程每文件一次。

- **指标 `path` 标签基数会随 bot id / 任意路径无界增长**：改用 axum `MatchedPath`
  路由模板（`/api/v1/bots/{id}`），未命中路由才走启发式归一化；WebSocket 的 101
  不再计入 `http_requests_total` / `api_key_requests_total`（此前出现 `status_class="1xx"`）。

- **QQ 连续被 `invalid session` 踢下线时无限重试且不可见**：连续 5 次后把原因写进
  `last_error`（多半是同一 AppID 被另一实例同时使用，或 intent/权限被平台收回），
  退避拉长到 60s 起，日志收敛为前 3 次 + 每 10 次一条。

- **请求体 camelCase 字段被静默忽略**：`tokenFile` / `baseUrl` / `dataDir` / `clearToken`
  之类写法此前不会生效（复选框点了没反应）。现在服务端同时接受 snake_case（含别名），
  前端统一发 snake_case，并有往返测试覆盖 `app_id` / `dry_run`。

- **空闲 bot 被显示成「Degraded / 传输异常」**（状态语义误导）：默认 `health_status()`
  把「120 秒没收到消息」判为 `Degraded`，于是 Discord / 飞书 / QQ 这类安静平台在管理后台
  长时间显示「传输异常」，看起来像坏了。现在：
  - `Degraded` 只在**确实有失败记录（`heartbeat.record_failure()`）且仍在重试**时出现；
    空闲 = `Healthy`；后台任务心跳过期仍是 `Down`（健康监测器介入）；
  - 运行时错误（如 `Discord 网关接收失败：…`）写入 `heartbeat.record_error()`，
    `/adapters`、`/bots` 的 `last_error` 与健康报告都能看到**原因**，不再是空字符串；
  - 管理后台统一状态语义（`adapterStatusView`）：**运行中 / 重试中 / 重连中 / 已停止 / 异常**，
    悬停有解释，不再直接透出 `Connected` / `Degraded` 等英文枚举；
  - Adapters 卡片把「传输异常 / 传输断开」换成可执行的说明（"传输层近期有失败，正在重试" /
    "后台任务无心跳，健康监测将自动重连"），且只在真异常时显示。

- **表格操作列按钮大小不齐**：API Key 页禁用态按钮丢了图标导致同列宽度跳变；
  新增 `.row-actions`（等宽 `min-width`、统一间距、图标占位），Bots 页操作列一并套用。

- **凭据经错误日志泄漏（SECURITY）**：`reqwest` 的错误文本带完整 URL，Telegram 的 bot token
  就在路径里（`https://api.telegram.org/bot<token>/getMe`），因此网络抖动时 token 会进入
  `server.log`、`/api/v1/logs` 环形缓冲、`AdapterStatus.last_error` 与 `/adapters` 响应。
  新增 `easybot_core::util::redact_secrets()`（Telegram/Discord token、`QQBot`/`Bearer` 头、
  `token=`/`access_token=`/`secret=` 字段），并在适配器错误进入日志/事件/状态前统一脱敏；
  `testenv verify` 的泄漏审计会把这条当失败处理（本次即由它发现）。

- **公域 QQ 机器人无法连接（invalid session 死循环 + 被自身限流）**：QQ 对
  `GET /gateway/bot` 有频率限制（超限返回 `100017 接口调用超过频率限制`），
  而旧实现每次重连都重新获取 URL；一旦进入 `op 9 invalid session` 循环，
  就会在几秒内把自己限流锁死，公域机器人永远到不了 READY。
  现在：
  - 缓存 Gateway URL（仅首次/鉴权失败/刷新 token 后重新获取）；
  - `invalid session` 按指数退避重连（此前是立即重连），并在 READY 时才重置退避
    （此前在 WS 连上 HELLO 时就重置，退避永远回到 2s）;
  - **从未 READY 就 invalid session 时自动翻转频道 intent 位重试一次**
    （公域机器人需 `PUBLIC_GUILD_MESSAGES | GROUP_AND_C2C_EVENT`，私域 intent
    会被直接判 invalid session，而不是 close 4013/4014）；
  - Gateway 日志加 `bot_id` 前缀（多实例下才能区分是哪个 bot 在重连）。
  实测：2 个 QQ 实例（公域 + 私域）均稳定 READY，180 秒内 0 ERROR / 0 断连。

- **新建 bot 的平台下拉为空（无法创建第一个 bot）**：下拉数据源误用
  `GET /api/v1/adapters`（运行**实例**列表），0 个 bot 时必然为空。新增
  `GET /api/v1/adapters/types`（返回**已注册类型** + 每类型实例数），后台下拉、
  过滤栏与「已注册但无实例」提示卡统一改用它；编辑中的 bot 若类型已被卸载，
  下拉会保留并标注「未注册」，不会被静默改成第一个平台。

- **管理后台 checkbox 错位**：全局 `input { width: 100% }` 把复选框也拉满整行，
  导致「清空已有凭据 / 启用」的方框居中、文字换行。新增 `.checkbox-row` 与
  `input[type=checkbox] { width: auto }` 修复；「清空已有凭据」仅编辑时显示。

- **`/admin` 被登录限流误伤**：严格限流（5 次/分钟、burst 2）原先挂在整条
  `/admin` 路由上，刷新几次页面就 429。现只作用于 `POST /admin/login`。

- **`easybot-version.json` 漏报升级迁移**：release 工作流把 `requires_db_migration` /
  `migrations` / `requires_config_migration` 硬编码为空，v0.0.48（schema 4→5 +
  `bots.yaml` BREAKING）发布出去的清单因此显示「无需迁移」，`easybot check-update`
  无法提示操作者。现改为由仓库真值推导的 `scripts/generate-version-manifest.sh`
  （对比上一 tag 的 `SCHEMA_VERSION` 得出迁移清单；从 CHANGELOG 的
  `### Breaking Changes` 段与 `**BREAKING` 条目得出破坏性变更），并附回归测试
  `scripts/test-version-manifest.sh`（已接入 release-preflight）。
  v0.0.48 的 release 资产已按新逻辑重新生成并覆盖。

- **每个 API 请求都要跑一次 Argon2（所有接口慢 8 倍）**：认证对**每个**请求做
  Argon2id 校验（~450ms），导致 `/bots` 1.1s、其余接口 ≥450ms。
  现在临时管理会话（随机 256bit / 仅内存 / 短 TTL）在 SHA-256 索引命中后直接通过；
  持久 Key 首次校验成功后写入有界 TTL 缓存（300s / 4096 条），吊销/删除时清空。
  实测：`/bots` 1157ms → 66ms，其余接口 440ms → 约 60ms（剩余为每请求的持久化计量写入）。

- **卸载运行中的插件会永久卡死**：`uninstall` 把 `platforms` 读锁持有到整个
  `if let` body，而 `stop_adapter` 内部要取同一把写锁 → 死锁（`DELETE /plugins/{name}`
  挂住并占死 `op_lock`，之后所有插件操作都无响应）。已改为先把值取到局部变量；
  插件安装/卸载/启停 API 同时加超时（180s / 30s / 60s），内部再卡住只返回错误而不挂死请求。

- **`/plugins` 列表每次请求都重新验签**：改为按入口文件 `(mtime, size)` 缓存验签结果
  （安装/卸载/更新时失效），单插件场景 107ms → 66ms。

- **e2e 测试竞态**：`feishu` / `qq` 的 auth-failure 用例在 `start` 后立即校验 mock
  调用次数；认证加速后请求变快，暴露了「后台 connect 还没跑到」的竞态。改为轮询等待
  连接尝试结束后再断言，并显式 `verify()`。

## [0.0.48] - 2026-12-03

### Added

- **同平台多机器人（bot 实例）—— RFC-0002**：`platform` 表示 transport 类型，
  新的 `bot_id` 表示路由身份（会话 key 首段 / target 前缀 / 授权粒度 / 指标 label /
  实例数据目录）。默认 bot 的 `bot_id == platform`，单 bot 部署零 key 迁移。
  - **`bots.yaml` 是 bot 的唯一真值**（`{配置目录}/bots.yaml`，权限 0600）：
    ```yaml
    version: 1
    bots:
      - { id: telegram,      platform: telegram, token: "${TELEGRAM_BOT_TOKEN}" }
      - { id: telegram-work, platform: telegram, token: "${TELEGRAM_WORK_TOKEN}" }
    ```
  - **管理后台新增「Bots」页**：列表/分页、新建/编辑/删除/启停，
    **即建即用**（写入 `bots.yaml` 并立即连接，启动失败自动回滚），凭据只写不回显。
  - **REST**：`GET/POST /api/v1/bots`、`PATCH/DELETE /api/v1/bots/{id}`、
    `POST /api/v1/bots/{id}/{start|stop}`；`GET /adapters` 与 `GET /bots` 支持
    `limit`/`offset`/`total` 分页；`GET /messages` 新增 `?bot=` 过滤。
  - **CLI**：`easybot bots import | list | path`（从旧 `adapters:` 段与凭据环境变量
    迁移，只写 `${VAR}` 引用，不落盘密钥）。
  - **指标**：`messages_inbound_total` / `messages_outbound_total` / `adapter_status`
    新增 `bot` label；新增 `persister_queue_depth`、`persister_dropped_total`、
    `reconnect_inflight`。
  - **webhook**：新增 `bots:` 过滤（与 `platforms:` 并存）。
  - **插件多实例**：同一插件可执行文件按 bot 实例 spawn 多进程；
    `InitParams.instance` + 环境变量 `EASYBOT_PLUGIN_INSTANCE_ID` /
    `EASYBOT_PLUGIN_DATA_DIR`（协议 v1 可选字段，旧插件忽略即可）；
    SDK 新增 `instance_id()` / `data_dir()` 便捷函数。`plugin enable` 现在会启动
    该插件类型下**所有 enabled 的 bot**。
- **部署与运维体验（RFC-0002 收尾）**：
  - **首启自动生成 bot 定义**：容器/裸机首启若检测到凭据环境变量但没有 `bots.yaml`，
    会**一次性**生成（`${VAR}` 引用），不再"拒绝启动"；`EASYBOT_BOOTSTRAP_BOTS=0` 可关闭。
  - **`easybot bots add | set | rm`**：离线增删改 bot（容器内 `docker exec` 可用）；
    加 `--hot` 走管理 API 立即生效（`--api-key` / `EASYBOT_API_KEY`）。
    `bots list` 现在展示凭据**来源**（`${VAR}` / `file:路径` / `*** (literal)`），不回显密钥。
  - **`easybot doctor`**：一次性体检（配置/权限/`bots.yaml` 校验/平台是否注册/凭据缺失/
    `dataDir` 可写/存储与 schema 版本/端口占用/`ulimit -n`/管理密码/旧 `adapters:` 残留），
    给出修复建议；`--json` 供 CI，有错误时退出码非 0。
  - **`easybot status`**：读取运行中实例（`/health` + `/bots`），表格或 `--json`。
  - **`easybot api-key create`**：离线创建 API Key（明文只打印一次），支持
    `--permissions messages:send,adaptersread`、`--expires 30d`、`--requests-per-minute`。
  - **`bots.yaml` 支持 `tokenFile:`**：从文件读取凭据（Docker secrets / K8s secret），
    校验普通文件 + 0600 + ≤64 KiB；`bots.yaml` 里出现字面量 token 时启动会给出提示。
  - **备份包含配置**：`scripts/easybot-backup.sh backup … --include-config <CONFIG_DIR>`
    额外打包 `bots.yaml`(0600)/`gateway*.yaml`/`plugins/.trust`/`certs/`（**不含**密钥），
    并新增 `restore-config` 子命令；恢复后提示需重新注入凭据。
  - **`easybot --init` 交互引导**（TTY）：直接选平台 + 粘凭据 → 写 `.env`(0600) +
    `bots.yaml`（`${VAR}` 引用）；非交互环境保持静默。
  - **管理后台 Bots 页**：新增「复制 bot」「批量导入（粘贴 YAML）」和
    「已注册平台但没有实例」的引导卡片。
  - **`easybot check-update`** 现在会提示 `bots.yaml` 迁移需求，并建议升级后跑 `easybot doctor`。
  - systemd 单元注入 `EASYBOT_HOME`（与 macOS plist 对齐），避免自定义 `--dir` 安装读写错目录。
- **代码与配置瘦身（死代码/无用配置清理）**：
  - 删除从未被调用的实现：`ConfigManager` 的整套配置热重载（`with_path` / `swap` /
    `check_for_changes` / `start_config_watcher` / 文件 mtime 字段，配置变更早已是
    「审阅后重启」，`PUT /config` 返回 409）、`RateLimiter::start_cleanup`（实际生效的是
    `start_shared_cleanup`）、`SlidingWindow::new`（改 `#[cfg(test)]`）、
    `rollback_to_pg`（PG 侧只做前向迁移）、`sqlite::persist_*_message`、
    `Heartbeat::is_fresh`、`SessionMutation::with_reset_policy` / `with_metadata`、
    `UpdateChecker::precheck_result`、前端 `cachedApi` / `requestCache`、
    `GitHubClient` 中只写不读的 `token` 字段。
  - **接线修复**（字段存在但从未生效）：`PluginLoader.home` 恒为 `None`，导致插件子进程
    从未收到 `EASYBOT_HOME` —— 现由 `plugins_dir.parent()` 推导后注入；
    `CATALOG_SCHEMA_VERSION` / `PLUGIN_META_SCHEMA_VERSION` 现在真正参与校验
    （目录/元数据 schemaVersion 过新 → 明确报错或跳过该 Release，不静默按旧语义解析）。
  - 配置清理：`[workspace.package]` 移除从未被继承的 `description` / `documentation` /
    `readme` / `authors`（Cargo 会逐条告警），并让所有成员继承 `rust-version`（MSRV 真正生效）；
    移除未使用依赖（QQ 的 `fixtures` dev-dep、`tests/integration` 的 `easybot-plugin-sdk`、
    `example-slack-plugin` 的 `serde` / `tokio`），`tests/e2e` 的适配器/wiremock/fixtures
    移到 `dev-dependencies`（消除按 target 判定的 unused 告警）；`bin` 的
    `easybot-plugin-sdk` 改为 optional（仅 `plugin-system` 特性需要）。
  - **文档归档**：8 份已完成使命的过程文档（`HANDOFF` / `frontend-tasks` / `plugin-oop-tasks` /
    `plugin-cdylib-to-process-migration` / `plugin-out-of-process-poc` /
    `rfc-out-of-process-plugins` / `security_audit` / `ghcr-retention-policy`）移入
    `docs/other/archive/`，新增 `archive/README.md` 索引与每个文件的「已归档、不再维护」提示头，
    并同步更新代码注释 / CHANGELOG / RFC 中的引用路径。
  - **依赖重复审计 + 预算门禁**：`cargo tree --duplicates` 的 20 个多版本依赖逐条查明引入方，
    结论是**全部来自上游锁定**（本仓采用的都是较新版本），不降级合并；
    新增 `scripts/check-dependency-duplicates.sh`（预算 20，超出失败）并接入
    `scripts/release-preflight.sh` 与 `make deps-duplicates`，分析记录在
    `docs/other/dependency-duplicates.md`。
  - 文档对齐：`docs/04` 移除过时的「环境变量自动检测 / `declared_configs`」描述、
    `EASYBOT_RAW_PAYLOAD` → `EASYBOT_RAW_PAYLOAD_ENABLED`；`CLAUDE.md` 更正
    `rollback_to()` 的后端范围；`make drill-bots` 为迁移演练脚本提供入口。

### Changed

- **BREAKING：取消「凭据环境变量自动检测」** —— 只设置 `TELEGRAM_BOT_TOKEN` 等变量
  **不再**自动启用适配器；必须在 `bots.yaml` 声明（或通过管理后台创建）。
  `gateway.yaml` 中出现 `adapters:` 段会**拒绝启动**并提示迁移。
  升级步骤：`easybot bots import` → 删除 `gateway.yaml` 的 `adapters:` → 重启。
- **BREAKING：目标授权按 bot 粒度** —— `target_grants` 增加 `bot_id`（唯一键改为
  `(subject, bot_id, chat_id)`），`bot_id = '*'` **禁止**（通配授权会在启动时展开为
  每个现有 bot 一行）。`chat_id = '*'` 保留。
- 存储 schema v5：`sessions` / `messages` / `outbound_deliveries` / `target_grants`
  增加 `bot_id` 列（回填为 `platform`）+ 索引，支持按实例过滤与统计。
- **健康监控改为有界并发重连**（`buffer_unordered(8)`）：N 个 bot 同时故障时，
  恢复时间从 O(N)×单次重连降为 `ceil(N/8)`×单次重连。
- **消息持久化器与事件总线解耦**：广播订阅不再 `await` 数据库写入，改为
  有界队列（4096）+ 独立写任务；队列溢出按「不落盘」处理但会计数与告警
  （`persister_dropped_total`）。事件总线容量 256 → 1024。
- 新增 `storage.maxSessions`：内存会话上限，超限按 `updated_at` 最旧优先**仅从内存**
  淘汰（数据库行与历史消息保留）。
- 个人微信的凭据/游标/context_tokens 改为**实例级数据目录**（`dataDir`），
  删除全局 `CONFIG_ROOT_OVERRIDE`；同平台两个微信实例不再互相覆盖。
- 插件工厂不再在 `AdapterFactory` 内调用 `init()`：身份注入（`set_instance`）与
  `init()` 统一由 `AdapterManager` 完成（此前是双 init，多实例下进程会先于身份注入启动）。
- **CI 迭代耗时缩减（仅流水线，不改验证覆盖）** —— PR 关键路径原本是 Docker 校验构建
  （fat LTO + `codegen-units=1`，约 8 分钟），macOS/Windows 的交叉检查再花一次 clippy：
  - `build-pr` 只在**构建管线相关文件**变更时执行（`Dockerfile` / `.dockerignore` /
    `Cargo.toml` / `Cargo.lock` / 各 workspace 成员清单 / `deploy/gateway.container.yaml` /
    `docker.yml`）；纯源码改动不再支付约 7 分钟的 release 编译，由 main 的
    `build-amd64/arm64` 与 release 的 `container-preflight` 做完整构建兜底；
  - 真的需要构建时用 `CARGO_PROFILE_RELEASE_LTO=false` / `CODEGEN_UNITS=16` 关掉发行配置
    （fat LTO 只对发行产物有意义），并给 GHA layer cache 加固定 `scope`（默认按 ref 隔离，
    PR 之间互不复用）；
  - 非 Linux 目标的 `cross-check` 由 `clippy` 改为 `cargo check`（完整 clippy 仍在 Linux
    `test` 作业执行；`cargo check` 不支持 `-- <rustc args>`，`-D warnings` 走 `RUSTFLAGS`）；
  - `test` 作业允许 PR 分支保存 Rust 缓存（缓存按分支隔离，同一 PR 的第二次及以后 push
    变为增量编译）；
  - push 到 `main` 时跳过 `cross-check` / `feature-check`（merge queue 已在合并前的确切
    代码树上跑过）；
  - `clippy` 从 `test` 拆成独立作业 `test-clippy`（两者并行、各自缓存键）：此前 PR 关键路径
    是 `clippy + 构建 + nextest` 串行（冷跑 7–10 分钟），现在由较慢的一个决定；
  - 各作业补 `timeout-minutes`（避免卡死拖满 6 小时），`Security Audit` 补 `concurrency`。
- **Swagger UI 改为 vendored（构建期不再联网下载）** —— `utoipa-swagger-ui` 的 build
  script 原先每次 `cargo build` 都要 `curl` 下载 swagger-ui zip；一次 TLS reset 就让构建
  失败（PR #228 因此在 merge queue 里被弹回，`exit status: 56`）。开启 `vendored` 特性后
  由 `utoipa-swagger-ui-vendored` 以字节内嵌，构建完全离线、可复现。

### Security

- **`curve25519-dalek` 升级到 5.1.0**（`RUSTSEC-2026-0620`）：该 crate 的 AVX-512 后端在
  标量乘法上存在算术 bug（advisory 声明 `patched = [">= 5.1.0"]`）。它经 `ed25519-dalek 3.0`
  进入本仓（插件签名校验链路）。默认构建不启用 AVX-512 后端，但按供应链门禁要求一律升级到位；
  发布流水线的 `cargo-deny` 检查随之通过。

## [0.0.47] - 2026-11-25

### Fixed

- **显式 `enabled: false` 的适配器被健康监控重新拉起（禁用失效）**（#226）—— v0.0.46 为
  `plugin enable` 热启用把**全部**平台配置（含 `enabled: false`）写进 `AdapterManager::configs`，
  而健康监控以该 map 的 key 作为「已知平台」遍历，于是被禁用的平台在启动时被跳过后变成
  「有配置、无实例」→ `needs_reconnect = true` → 30 秒后被 `reconnect_adapter()` 偷偷拉起
  （无凭据要求的微信甚至开始空转扫码登录，并按 20 次上限反复重试）。现拆成两个 map：
  `declared_configs`（配置里声明的平台，含已禁用的，仅供 `plugin enable` 读取）与
  `configs`（**真正启动过**的平台，健康监控/重连的唯一来源，仅由 `start()` 写入、`stop()`
  移除）。同时修复「配置里列了但凭据未设置而被跳过」的平台被健康监控拉起的问题。
  回归测试：`test_health_monitor_never_resurrects_explicitly_disabled_adapter` /
  `test_health_monitor_skips_adapter_with_missing_credentials`。

### Changed

- **文档对齐个人微信的 opt-in 启用语义**（#226 关联）—— v0.0.44 起个人微信改为 opt-in
  （需显式 `adapters.wechat.enabled: true`），但 `gateway.yaml`、`docs/01`、`deploy-kit/README`
  仍写着「无需凭据、默认自动启用并等待扫码登录」。现统一为三态说明（缺省 = 自动 /
  `true` = 强制启用 / `false` = 强制关闭，健康监控不会重新拉起），并补上开启/关闭微信的
  YAML 示例与对应启动日志。

## [0.0.46] - 2026-11-24

### Added

- **`easybot-adapter-kit`：适配器共享骨架** — 收拢 5 个适配器里重复实现的平台无关逻辑：
  - `BoundedCache<K,V>`（容量上限 + 可选 TTL，按插入顺序淘汰，替代 5 份
    `if cache.len() > LIMIT { clear() }` —— 手写版本超限即整体清空，命中率周期性归零）；
  - `http::client()`（统一连接/请求超时 + `easybot/<version>` UA）、
    `http::transport_error()`（网络层失败统一包 `GatewayError::Transient`）、
    `http::status_error()`（401/403→永久、429→`RateLimited` 带 `retry_after_ms`、5xx→瞬态）；
  - `RetryTracker`（连续失败计数 + 退避接线，成功即归零）；
  - `conformance` 契约测试：把 `CLAUDE.md` 里的适配器约定变成可执行断言
    （身份/能力/初始状态/健康语义/`init` 幂等/`disconnect` 幂等/`retry_transport` 安全）。
- **5 个适配器全部通过 conformance** — 删除 30 个在各适配器里各抄一份的生命周期单测，
  改为每个适配器一行 `conformance::run_all(...)`；Telegram / Discord 的 HTTP 客户端
  改由 adapter-kit 统一构造。

### Changed

- **鉴权与 HTTP 客户端构造进一步统一（#211 第四批）** —— QQ / 飞书的 token 获取与角色解析
  此前各自 `reqwest::Client::builder()`，现统一走 `easybot_adapter_kit::http::client()`
  （连接超时 + `easybot/<version>` UA + 请求超时一致）。token 缓存/单飞刷新本就在
  `easybot_core::http::{CachedTokenStore, send_with_token_retry}` 中复用，各适配器只保留
  平台特有的「取 token 端点 + 鉴权头 + 错误分类」。
- **媒体下载统一到 `easybot_adapter_kit::media`（#211 第三批）** —— 此前 4 个适配器各写一份，
  防护能力互不一致：

  | 适配器 | 原实现 | 问题 |
  |---|---|---|
  | 飞书 | 流式 25 MB 上限 | 无 SSRF 校验 |
  | QQ / Discord | 只看 `Content-Length` | chunked 响应可绕过，随后 `resp.bytes()` **无界** |
  | 微信 | SSRF + 60s 超时 | `resp.bytes()` **无界** |

  现统一为一份实现，四件事绑在一起、无法「只拿一半」：**SSRF 校验 + 流式计数上限
  （默认 25 MB）+ 总超时（60s）+ 错误分类**（网络 → `Transient`，超限/非法 URL → `InvalidRequest`）。
  `download_full()` 同时返回 `Content-Type`（QQ/Discord 上传需要）。

  自建媒体服务器若确实使用内网地址，显式设置 `EASYBOT_ALLOW_PRIVATE_MEDIA_URLS=1` 放行
  （默认严格，防止 API 调用方拿网关去抓自己的管理接口再转发到 IM 平台）。
- **`plugin enable` 立即生效（与 `disable` 对称）**（#215）—— 此前 `enable` 只写清单、
  **下次启动才生效**，装好插件后还必须重启整个网关。现在 `enable` 会重新加载插件目录
  （**含启动验签**，`--production` 下未签名/未受信任发布者仍拒绝）→ 注册工厂 → 启动适配器；
  配置取自启动时保存的 `AdapterManager::saved_config`（`start_all` 现在会记住全部配置，
  含 `enabled: false` 的平台），缺失时由 `inject_credentials` 从环境变量补齐。
  任一步失败**回滚清单为 `disabled`** 并注销工厂。
- **5 个适配器的手写缓存迁移到 `BoundedCache`** —— 此前各适配器的缓存各自实现，
  且行为不一致：Telegram / Discord 是「超限即 `clear()`」（命中率周期性归零后全量回填），
  飞书是「先清过期再逐出最早过期项」的手写近似 FIFO。现统一为
  `BoundedCache`（容量上限 + 可选 TTL + 按插入顺序淘汰）：
  - Telegram：`ADMIN_CACHE_LIMIT`（5K 群聊管理员列表）；
  - Discord：`GUILD_CACHE_LIMIT`（5K guild owner / guild name，原 4 处手写清空）；
  - 飞书：`ROLE_CACHE_LIMIT` / `USER_NAME_CACHE_LIMIT`（10K，30s TTL）+ `EventDedup`（10K，300s TTL）。
  QQ 的 `MemberDetailCache` 已是 LRU 实现，保持不动。另给 `BoundedCache` 补
  `get_mut`（原地更新管理员列表）与 `retain`（按前缀批量失效，`im.chat.updated_v1` 事件用）。

### Fixed

- **进程外插件内存上限（Unix）**（#216）—— 用 `RLIMIT_AS` 在 `pre_exec` 里把插件子进程
  限制到 **512 MB**（`EASYBOT_PLUGIN_MEMORY_LIMIT_MB` 可调，`0` = 不限）。超限时只有插件
  自己分配失败并退出，宿主判 `Down` 后走既有重连逻辑 —— 此前一个内存泄漏的插件会先触发
  系统 OOM killer，而被杀的往往是宿主或同机其它进程。Windows 需 Job Object，尚未实现。
- **`plugin disable` 在插件运行中会永久死锁** —— 原写法
  `if !enabled && let Some(p) = self.platforms.read().await.get(name).cloned() { stop_adapter(..) }`：
  `if let` 的临时值（读锁守卫）活到整个 body，而 `stop_adapter` 内要取同一把锁的**写锁**
  → 死锁。只有插件**已加载运行**时才会进入 body（测试里 `platforms` 为空，因此一直没暴露）。
  现改为先取出 `platform` 再调用。
- **`IpcPluginAdapter::disconnect` 等待子进程退出没有上限** —— 插件忽略 `shutdown`
  或卡在自身清理逻辑时，`plugin disable` / 卸载会永久挂起。现加 5s 上限，超时强杀。
- **进程外插件补资源上限**（#216）—— 此前只有崩溃隔离与 30s 调用超时，缺少输出/事件层面的兜底：
  - stdout **单行 8 MB** 上限：`lines()` 不限制单行长度，插件写一行几百 MB 即可撑爆宿主内存；
    超限断开 stdout 读取并判故障；
  - **事件回传 6000 条/分钟**限流：超限丢弃并每 1000 条 WARN 一次，响应/心跳通道不受影响。
  内存上限见下方 `RLIMIT_AS` 条目（Windows Job Object 仍未实现）。
- **Discord guild owner 查询没有超时** — `gateway_shard_loop` 里用的是
  `reqwest::Client::new()`（无超时、无 UA），同文件其它 9 处 REST 调用都走带 15s
  超时的 `http_client()`。该路径在 guild 数量多、网络抖动时会无限挂起，且占住
  `guild_fetch_permits` 信号量（上限 5）导致后续查询全部排队。现统一走
  `easybot_adapter_kit::http::client()`。
- **进程外插件的心跳/健康语义与内置适配器对齐**（#214）—— 此前插件路径完全没有心跳通道：
  `plugin/ipc.rs` 的健康判定只有「子进程活着 = `Healthy`」，`InitParams` 里也没有心跳端点，
  于是插件内部轮询失败、正在退避重试时宿主仍报告健康，健康监测器不会介入。
  - SDK 运行时每 **20s** 自动上报 `{"method":"heartbeat","params":{"status":…}}`
    （取自 `adapter.health()` + `heartbeat_failure_count()`），插件作者无需手写协议；
  - 宿主判定：自述 `down` → `Down`、自述 `degraded` → `Degraded`、从未上报（旧插件）→
    `Healthy`、曾上报但 >120s 未更新 → `Degraded`、其它 → `Healthy`；旧插件行为不变；
  - `health()` 与 `health_status()` 现在返回同一判定，不再出现「摘要健康、实际在重试」。

## [0.0.45] - 2026-11-24

### Added

- **日志时间戳可跟随本地时区**（`logging.timezone` / `EASYBOT_LOG_TIMEZONE`）——
  默认 `local`：输出 RFC3339 带偏移（`2026-11-23T06:58:22.559237+08:00`），与宿主机、
  nginx/caddy、游戏服日志可直接对齐；`utc` 保持升级前的 `…Z` 形态（6 位小数 + `Z`），
  已有解析规则不受影响。容器里也可直接用环境变量覆盖（`EASYBOT_LOG_TIMEZONE=utc`）。
- **文件日志的按大小轮转**（`logging.file.*`）——`output: "file"` 从此有真正的磁盘上限：
  `path`（默认 `{配置目录}/logs/easybot.log`）、`maxSizeMB`（默认 50，`0` = 不按大小轮转）、
  `maxFiles`（默认 5）、`compress`（轮转产物 gzip）。写满即改名为 `.1`，旧的依次后移为
  `.2`…`.N`，超出份数的最旧文件删除，单条日志不会被拆到两个文件里。默认配置稳态占用约
  `50 MB × 6`。

### Changed

- **`logging.output: "file"` 由「按天轮转、无上限」改为「按大小轮转」** —— 旧实现用
  `tracing-appender` 的 DAILY 轮转，单日暴增可以写满磁盘；升级后日志文件名变为
  `easybot.log` + `.1/.1.gz`…，30 天清扫保留为兜底（并显式跳过正在写入的文件）。
- **高频轮询端点的访问日志降到 debug** —— `/api/v1/live`、`/api/v1/health`、`/api/v1/system`、
  `/api/v1/metrics`、`/api/v1/logs`、`/metrics`、`/health` 的 `request completed` 不再以
  info 输出（管理后台日志页 1s、概览页 5s/10s、容器 healthcheck 30s 轮询是主要日志来源）；
  业务请求仍为 info，排障时用 `--debug` 或 `RUST_LOG=easybot_api=debug` 打开。
- **`compose.quickstart.yml` 内置日志轮转与时区** —— 补 `logging.driver/options`
  （`max-size: 20m`、`max-file: 5`，与生产编排一致）与 `TZ`（默认 UTC，可 `TZ=Asia/Shanghai` 覆盖）；
  README 的 `docker run` 示例补 `-e TZ=` 与 `--log-opt max-size/max-file`。
- **文档补齐日志运维章节** —— `docs/01 user-guide.md` 新增 §4.7「日志与磁盘占用」：
  输出位置与轮转责任对照表、文件轮转配置与磁盘占用估算、Docker `json-file` **默认不轮转**
  的 `docker run` / compose 两种写法、时区语义与 `tzdata` 依赖、降噪说明。
- **依赖升级** —— `qrcode` 0.14.1 → 0.15.0（管理后台二维码渲染）；前端开发依赖
  `eslint` 10.14.0 → 10.15.0、`jsdom` → 31.0.1、`vitest` → 5.1.1（仅开发期使用，
  不进二进制也不进镜像）。

### Fixed

- **Alpine 镜像缺 `tzdata`，`TZ` 环境变量不生效**（#203）—— 发布镜像
  （`Dockerfile.release`，Alpine 3.22）此前没有 `/usr/share/zoneinfo`，容器内 `date` 与日志
  只能回落 UTC；现 `apk add --no-cache tzdata`，`docker run -e TZ=Asia/Shanghai` 即可让
  容器时间与日志时间戳使用本地时区。开发镜像（`Dockerfile`，debian-slim）同样补装 `tzdata`。
- **`logging.output: "file"` 没有大小上限，长期运行会写满磁盘**（#204）—— 见上文
  「按大小轮转」与「Docker `json-file` 默认不轮转」的文档提示；默认值即可给出
  约 300 MB 的可预期上限，不再依赖宿主机全局 `log-opts` 兜底。
- **dependabot PR 恢复全自动合并**（#207 #208 #209）—— v0.0.44 引入的「`--auto` 之后显式入队」
  仍会失败，PR 长期停在 `CLEAN` 无人合并。三步修正：
  - **入队太早**：工作流创建后 2 秒就调 `enqueuePullRequest`，必需检查未完成时 GitHub
    返回 `13 of 14 required status checks have not succeeded`；曾尝试先轮询
    `mergeStateStatus == CLEAN`，结果**自锁死**——该工作流自身也是一个必需检查，等
    `CLEAN` 永远等不到。最终改为**以固定间隔反复重试入队**；
  - **重试条件靠文案**：白名单漏了 GitHub 的另一措辞 `are in progress`；改为按**错误类别**
    （`UNPROCESSABLE`）匹配，不再匹配文案。
  修复后端到端验证通过：#205 第 14 次尝试入队、#206 第 18 次尝试，全程无人工介入。

## [0.0.44] - 2026-11-23

### Security

- **前端开发依赖 `minimatch` 强制升级到 11（清掉最后一条 Dependabot 告警）** —
  `eslint` → `@eslint/config-array` 只声明 `minimatch ^10.2.x`，而 advisory 要求 `>= 11.0.1`，
  上游 eslint 10.14.0 仍未跟进。在 `crates/easybot-api/templates/package.json` 加
  `overrides.minimatch = "^11.0.1"`（实际解析到 11.0.6），`npm install` 后 `npm audit`
  报 `found 0 vulnerabilities`；`eslint` 与 `vitest` 均已实测通过（29/29）。
  该依赖仅为前端开发期使用（`npm ci` + `npm test` + `npm run lint`），不进二进制也不进镜像。
- **依赖树中的 14 个 RUSTSEC 漏洞（含 1 个 critical）全部清除** — 自 2026-10 起
  `Security Audit` 工作流在 `main` 上持续红灯，并把 `audit` 作为必需检查的 PR 全部
  卡死（10 个 dependabot PR 全部 `BLOCKED`）。根因是 RustSec 在 10/09–10/28 期间连续
  公布了多个漏洞，而单个 dependabot PR 只能修其中一项，永远无法让 `audit` 转绿。
  本次合并修复：
  - `utoipa-swagger-ui` 10.0.1 → 10.0.2，把构建期依赖 `zip` 8.6.0 → 9.5.0
    （RUSTSEC-2026-0367/0368/0369/0429，含 symlink 逃逸与 SUID 提权，1 个 critical）；
  - `pulldown-cmark` 0.13.4 → 0.13.6（RUSTSEC-2026-0414/0433，wikilink 解析 DoS）；
  - `rustls` 0.23.45 → 0.23.46（RUSTSEC-2026-0346~0349，TLS 密钥泄漏 / ECH 降级）；
  - `rustls-webpki` 0.103.15 → 0.103.16（RUSTSEC-2026-0382，证书链校验绕过）；
  - `webpki-roots` / `webpki-root-certs` 1.0.9 → 1.0.11（RUSTSEC-2026-0381/0383，
    内置根证书信任了被吊销的 emSign 中间证书）；
  - `ctutils` 0.4.2 → 0.4.8（RUSTSEC-2026-0385，非常量时间掩码比较）；
  - `tokio` 1.53.1 → 1.54.1（RUSTSEC-2026-0386，`AsyncFd` 违反 I/O safety）。
  `cargo audit --deny warnings --no-yanked` 与 `cargo deny check` 现已全绿。
- **`libsqlite3-sys`（CVE-2026-119375 / RUSTSEC-2026-0459）暂以文档化忽略处理** —
  sqlx 0.9.0 把 `libsqlite3-sys` 限定在 `>=0.30.1, <0.38.0`，而修复版为 0.39
  （需 rusqlite 0.41 / 更晚的 sqlx）。已在 `deny.toml` 与 `.cargo/audit.toml`
  中带理由忽略：触发条件要求本地攻击者已能写入配置目录内的数据库文件**及其**
  `-wal` 兄弟文件，属于本地已失陷场景；sqlx 升级后立即移除该忽略。
- **`url` / `rustix` 两条 RUSTSEC 修复，`chrono` 转为未维护并文档化豁免** —
  `audit` 在 `main` 上剩余的三处红灯：RUSTSEC-2026-0592（`url` 2.5.8 处理嵌套
  `blob:` URL 时在 `Url::origin()` 栈溢出）升到 2.5.9；RUSTSEC-2026-0486
  （`rustix` 1.1.5 的 xattr 在零长度缓冲区下把未写入字节标记为已初始化）升到 1.1.6；
  RUSTSEC-2026-0543 把 `chrono` 0.4.45 标记为**未维护**（无修复版本）。`chrono` 是
  直接 workspace 依赖（6 个适配器 + sqlx `chrono` feature），实际用法仅
  `Utc::now()` 时间戳与 RFC3339 解析，属维护风险而非已知漏洞 —— 先在 `deny.toml` 与
  `.cargo/audit.toml` 双处带理由豁免，迁移 `jiff`/`time` 另行安排。

### Changed

- **`Pull Request Labeler` 改用 `pull_request_target`，修 fork PR 打标签失败** —
  来自 fork 的 PR 上，`on: pull_request` 的 `GITHUB_TOKEN` 恒为只读（workflow 里写
  `pull-requests: write` 也不生效），labeler 每次以
  `HttpError: Resource not accessible by integration` 失败；同仓的 dependabot 分支则正常，
  所以问题长期只在 fork PR 上出现。该 workflow **不 checkout、不执行** PR 代码，只按
  基分支的 `.github/labeler.yml` 读变更文件列表来打标签，改用 `pull_request_target`
  不存在写 token 被 fork 代码滥用的路径，workflow 注释里已写明该前提。
- **dependabot PR 不再「检查全绿也不合入」** — `main` 的 ruleset 启用了 merge queue
  （SQUASH），而 `Dependabot auto-merge` 只调 `gh pr merge --auto --squash`：在这种分支上
  `--auto` 只写下 `autoMergeRequest`，**不会把 PR 放进队列**。#195 自 11-16 起就带着
  auto-merge、检查全绿却始终停在 OPEN，#199 同样卡在 CLEAN，两个都是人工调
  `enqueuePullRequest` 才合入的。现在工作流在 `--auto` 之后显式入队（GraphQL
  `enqueuePullRequest`，失败只出 `::warning::` 并把原因写进 job summary）；patch/minor
  仍自动、major 仍人工评审。顺带补建了 `.github/dependabot.yml` 引用却一直不存在的
  `rust` 标签（此前每个 cargo PR 都在报 `The following labels could not be found: rust`）。
- **依赖升级改为分组（`groups`），避免 `audit` 门禁再次死锁** —
  dependabot 原为「一依赖一 PR」，当 RustSec 一次公布多条 advisory 时，
  没有任何单个 PR 能让必需检查 `audit` 转绿，全部 PR 互相阻塞。现将
  **cargo / github-actions / npm** 三个生态的 minor+patch 升级各自合并为一个 PR
  （major 仍单独成 PR 供人工评审），并把前端 `crates/easybot-api/templates`
  从未配置的 npm 生态正式纳入每周 version-updates（此前只靠 security updates 兜底）。
- **被 `audit` / MSRV / 交叉编译卡住的依赖改为「精确忽略版本」** — `dependabot.yml` 新增
  `ignore`，只忽略确知不可用的区间，更高版本（上游修好后）仍会正常提 PR：
  - `larksuite-oapi-sdk-rs`：`>= 0.3.13, < 0.3.14`（引入 p256 0.13 → crypto-bigint 0.5.5）；
  - `parking_lot`：`>= 0.13.0, < 0.14.0`（MSRV 1.95 > `rust-version` 1.94）；
  - `sysinfo`：`>= 0.40.0, < 0.41.0`——0.40.1 无条件调用 `libc::statx`，而 libc 仅在
    `target_env = "gnu"` / android / musl v1.2.3（需显式开启 unstable cfg）下导出该符号，
    导致本仓库主发布产物（musl 静态二进制）编译失败；上游 master 仍是同一段代码。
- **被 `audit` 卡住的依赖不再毒化整组升级** — 分组后的第一轮实测立刻暴露了这个问题：
  `cargo-minor-patch` 组里 `aes` 0.9.3→0.9.4 本身无害，但同组的
  `larksuite-oapi-sdk-rs` 0.3.12→0.3.13 **新增 `p256 ^0.13`**，连带拉入
  `elliptic-curve 0.13` → `crypto-bigint 0.5.5`（advisory 要求 `>= 0.7.6`，而 p256 0.13
  的范围是 `^0.5`，根本升不上去），整组 PR 因此 `audit` 红灯。现把该 crate 放进
  `exclude-patterns`，单独成 PR 跟踪，`aes` 等合法升级得以单独落地。
- **`twilight-*` 单独成组，major 同步升级** — 它们之间是硬依赖（`twilight-gateway`
  内部依赖同版本的 `twilight-http` / `twilight-model`），dependabot 只升其中一两个会让
  同一 crate 出现两个版本，直接被 `cargo deny` 的 `multiple-versions = "deny"` 拦下。
- **merge queue 改为批量构建，减少条目被反复取消** — ruleset 的 merge queue 从
  `max_entries_to_build: 2 / min_entries_to_merge_wait_minutes: 0` 调整为
  `5 / 5`：原先队列每合入一条就改变基底，正在跑的下一个条目的 `merge_group` 构建随即被取消
  重建（macOS runner 排队最久，`cross-check` 的 macOS 任务因此多次被取消，现象是 job
  没有任何 step、恰好 15 分钟整 `cancelled`，**并非 job 超时**）。改为批量后一轮最多
  合并 5 条、只跑一次全量 CI。
- **macOS 公证与 Windows Authenticode 签名抽成可复用 composite action** —
  `release.yml` 与 `platform-matrix.yml` 里两段（已开始分叉的）内联逻辑收敛为
  `.github/actions/macos-sign-notarize` 与 `.github/actions/windows-sign`：凭据全部走
  `inputs`，无凭据时只打 warning 并发布未签名二进制（`on-missing: fail` 可改为硬失败）。
  外部仓库可直接 `uses: EasyIndie/EasyBot/.github/actions/…@v0.0.44` 复用，
  用法见 `docs/other/macos-notarization.md`。
- **Discord 适配器升级到 twilight 0.18** — 0.18 去掉了 `MessageCreate` 的
  newtype + `Box<Message>` 包装（内部字段变私有，`msg.0` 不再可见），改为
  `struct MessageCreate { channel_type, #[serde(flatten)] message: Message }` 并实现
  `Deref<Target = Message>`。适配器相应改为 `msg.guild_id` / `&msg.message`
  （`crates/easybot-adapter-discord/src/lib.rs`）。`twilight-*` 现已成组升级，
  `cargo deny` 的 `multiple-versions` 也保持干净。

### Fixed

- **QQ 适配器：级联发送漏判 `11255`/`40011028`，重启后 DM 主动消息发不出去** —
  `chat_types` 缓存为空时（网关刚重启），`try_send_cascade` 按
  `channel → group → C2C` 回退；而 QQ 以用户 openid 打
  `/v2/groups/{openid}/messages` 返回的是 HTTP 400 +
  `{"code":11255,"err_code":40011028,"message":"请求的资源不存在(用户/群已注销)"}`。
  旧判定只认 `404` / `11263`，级联于是在 group 这一级中止，
  `/v2/users/{openid}/messages` 永远不会被尝试 —— 外部表现是「时而能发、时而不能发」
  （用户私聊一次 bot 后缓存命中、直连 C2C 即恢复）。现把 `11255` / `40011028`
  纳入「资源不存在」，两处字符串解析统一抽到 `auth::split_qq_api_error`，并在
  `crates/easybot-adapter-qq/tests/send_mock.rs` 增加「频道 404 → 群返回 11255 → C2C 成功」
  的回归用例。
- **`Coverage` 工作流在未配置 `CODECOV_TOKEN` 时必然红灯** — 仓库启用分支保护后，Codecov
  要求受保护分支的上传必须携带 token；而本仓库只配置了 `GHCR_PRUNE_TOKEN`，
  `CODECOV_TOKEN` 展开为空串，`Upload coverage to Codecov` 自 2026-10-04 起每次都以
  `Token required because branch is protected` 失败（push 与每周一 schedule 均失败）。
  现按 `GHCR_PRUNE_TOKEN` 的同一模式改为**经 job env 中转 + step 判空**：未配置 token 时
  跳过上传并在 Step Summary 中提示（工作流保持绿，覆盖率仍照常生成）；配置 token 后上传
  失败依旧红灯（`fail_ci_if_error: true` 不变），门禁语义不受影响。
- 合并 `CHANGELOG.md` 顶部重复的 `## [Unreleased]` 标题。

## [0.0.43] - 2026-10-05

### Fixed

- **进程外插件在真实宿主中无法启动（`plugin handshake failed: plugin process
  exited`）** — `AdapterManager::start()` 在调用 `AdapterFactory` 之后会**再调用一次
  `init()`**，而工厂内部也已经调用过 `init()`。对内置适配器这只是重复解析配置（无害），
  但对进程外插件意味着**第二次 `init` 会 spawn 第二个子进程**，第一个被
  `kill_on_drop` 杀掉；已退出进程的 reader 任务在 EOF 时会把「进程已退出」错误投递给
  新握手的请求，导致插件永远无法启动。修复：
  - `IpcPluginAdapter::init` 改为**幂等**：子进程存活时只复用，不再重复 spawn；
  - 未决请求表改为**按 spawn 换代**（每次 spawn 换新的 `pending` 表），已退出进程的
    reader 只清理自己那一代，不会误伤新进程的请求；
  - 新增回归测试 `ipc_adapter_init_is_idempotent`。

  该缺陷仅影响**真实宿主启动路径**（`AdapterFactory` + `AdapterManager` 双重 init），
  单测与 `ProcessPluginTestHost` 直接调用 `init` 因而未暴露。

## [0.0.42] - 2026-10-04

### Added

- **QQ 公/私域机器人 intent 自动降级探测** — QQ 公/私域机器人的频道消息
  intent（`GUILD_MESSAGES` / `PUBLIC_GUILD_MESSAGES`）互斥且官方无运行时探测端点。
  适配器默认订阅群/C2C + 私域频道消息的保守集；当 Identify 以 close 4013/4014
  （invalid / disallowed intents）被拒时，自动翻转频道 intent 位并重连重试一次
  （Identify 成功收到 `READY` 后不再切换）。显式配置 `config.extra.intents` 时
  保持既有语义，不自动切换。

- **Telegram 相册 / 多图出站（`send_media_group`）** — 新增
  `SendMediaGroupParams` 与 `PlatformAdapter::send_media_group`（默认实现返回
  `CapabilityNotSupported`），`POST /api/v1/messages/send` 增加可选 `media_group`
  字段（优先级高于 `media`）。Telegram 适配器将 2–10 条媒体经 `sendMediaGroup`
  一次发出：纯 URL 走 JSON body，含 base64 走 multipart + `attach://`；单条自动
  退化为普通 `send_media`，贴纸与超过 10 条明确拒绝。Discord / 飞书 / QQ / 微信
  未实现该能力，经 trait 默认实现返回 `CapabilityNotSupported`。
- **管理后台前端测试与类型工具链** — 在 `crates/easybot-api/templates/` 新增 **dev-only**
  工具链（`package.json` + vitest + jsdom + eslint，**不进运行时产物**）：`tests/utils.test.js`
  29 项断言覆盖 `parsePrometheus` / `fmtDuration` / `statusBadgeClass` / `msgTypeLabel` /
  `escapeHtml` 等纯函数；新增 `.github/workflows/frontend.yml`（npm ci/test/lint，Action 固定 SHA，
  通过仓库 pinning 门禁）；新增 `js/types.d.ts` 手写类型契约（对照 OpenAPI）。
- **进程外插件 PoC（Linux 静态宿主插件路线验证）** — 在 `tests/integration` 内新增自包含的
  进程外插件示例（`ipc-mock-plugin` 插件进程 + `IpcPluginAdapter` 宿主代理 + 端到端测试），
  并验证 **musl 静态（`static-pie`）宿主**可拉起进程外插件完成完整生命周期（握手/连接/双向
  事件/发送），**全程不依赖 dlopen**。结论与迁移建议见 `docs/other/archive/plugin-out-of-process-poc.md`。

### Changed

- **核心大模块拆分（可维护性，对外 API 不变）** — `auth/api_key.rs`（3169 行）拆为
  `auth/api_key/{mod,keys,audit,billing,grants,tests}.rs`；`adapter/manager.rs`、
  `storage/sqlite.rs`、`plugin/manager.rs` 的 `#[cfg(test)]` 测试模块抽出为
  `*/tests.rs` 子模块，`adapter/manager.rs` 的重连分类与退避逻辑抽出为
  `adapter/manager/reconnect.rs`。
- **依赖升级（兼容范围内）** — `cargo update` 批量升级间接依赖；`utoipa` 5→6、
  `utoipa-swagger-ui` 9→10（OpenAPI 快照随之更新，属 schema 表达变化，无语义变更）；
  `serde_yaml`（上游已归档弃用）改用维护 fork `serde_norway` 0.9，以 `package` 别名
  保持全部 `serde_yaml::` 调用不变。
- **微信适配器测试补齐** — `tests/send_mock.rs` 由 12 项扩充至 33 项，覆盖媒体类型映射
  （image/video/audio/document/sticker/animation）、CDN 上传错误路径、`getuploadurl` 业务
  错误、缺失 `x-encrypted-param`、非法 base64、能力声明与全部“不支持”操作。
- **覆盖率门禁** — 新增仓库根 `codecov.yml`：project（`target: auto` + `threshold: 1%`）
  与 patch（`target: 75%`）阈值；`coverage.yml` 移除 `continue-on-error` 并设
  `fail_ci_if_error: true`。在分支保护中把 `codecov/project`、`codecov/patch` 设为
  required 后即可阻止不达标的合并。
- **管理后台前端模块化（对外行为不变）** — `templates/js/admin.js`（2752 行单文件）
  拆为 11 个文件（`00-utils` / `10-core` / `21-overview` … `29-apikey-dialogs` / `30-tail`，
  全部 ≤683 行），由 `build.rs` 按文件名排序内联，拼接顺序保持原相对顺序；设计 token
  收敛到单一 `templates/css/tokens.css`（admin/home/docs 三页共用）；Tab 支持 hash 深链
  （`#/logs` 等，支持刷新/收藏/前进后退）。
- **管理后台前端无障碍与文档搜索** — Tab 栏 emoji 改为内联 SVG 图标（`currentColor`，
  随主题/激活态变色）+ 完整 ARIA tabs 语义（`aria-controls` / `aria-labelledby` +
  roving tabindex）；文档页搜索由“仅过滤侧边栏标题”升级为**标题+正文全文匹配**
  （隐藏不匹配章节，并显示“匹配 N / 总数”）。
- **个人微信适配器改为默认关闭（行为变更）** — 微信无凭据要求（扫码登录），此前会被
  **无条件自动启用**，导致每次启动都尝试连接微信 API 并后台重试；现改为 **opt-in**：
  仅当配置显式 `adapters.wechat.enabled: true` 时才启动。其余四个适配器（凭据检测）与
  插件适配器的自动启用逻辑不变。实现为注册表新增「无凭据时是否自动启用」策略位
  （`AdapterRegistry::register_with_policy`），默认 `true` 保持向后兼容。

### Breaking Changes

- **插件架构改为「进程外」——cdylib / `dlopen` 路径已移除** — 官方 Linux 发行版是
  musl **全静态**二进制（无 `INTERP`/动态加载器），`dlopen` 在任何情况下都不可能成功，
  因此进程内插件在发行版上**完全无法加载**（与插件自身如何编译无关）。现改为：插件编译为
  **独立可执行文件**，宿主将其作为**子进程**启动，双方通过 stdin/stdout 逐行 JSON
  （新 crate `easybot-plugin-protocol`）通信。
  - **迁移**：`declare_plugin!` → `run_plugin!`（放 `src/main.rs`）；产物 cdylib → bin；
    `plugin.yaml` 的 `library` → `command`（`library` 仍作为别名兼容）。
    详见 `docs/other/archive/plugin-cdylib-to-process-migration.md`。
  - **收益**：崩溃隔离（插件退出 → `HealthStatus::Down` → 宿主重连/spawn）、静态宿主可用、
    无 FFI 跨堆分配器问题（旧「FFI 分配器契约」随架构废止）。
  - **注意**：v1 仅提供**崩溃隔离**，**不是安全沙箱**（无 seccomp/降权）；
    生产隔离仍依赖容器化，见 `docs/18 plugin-security.md`。
  - 移除 `libloading` 依赖、SDK `ffi.rs`/`declare_plugin!`、`PluginAdapterProxy` 与
    测试用 `tests/plugins/mock-adapter`（cdylib）。
  - 加载器**只保留一套**：`PluginLoader`（`loader.rs`）直接实现进程外扫描/验签/工厂，
    删除了重复且不做签名校验的 `ProcessPluginLoader`；旧式清单（仅 `library`）现返回
    `PluginError::LegacyCdylibPlugin`（错误信息含迁移指引），安装落位名与
    `PluginManifest::command_path()` 缺省推导统一为 `{name}`（Windows `{name}.exe`）。
  - 顺带修复 `plugins/example-slack-plugin` 参考样例：它自 cdylib 时代起就无法编译
    （API 漂移 + 未在 workspace 内），现已迁移为进程外插件、加入 `workspace.exclude`
    并验证可构建、可完成协议握手。

### Removed

- **移除未使用的 `rand_core` 直接依赖** — easybot-core 的 CSPRNG 统一经
  `getrandom::rand_core`（0.10 系）重导出使用，原先直接声明的 `rand_core 0.9` 未被引用；
  移除后消除一处版本重复（剩余 0.9 来自 tungstenite 传递依赖，属上游）。

### Fixed

- **修复 `gateway.local.yaml` 为空（仅注释）时静默重置全部配置** — `config::merge_configs`
  在 `local` 非 Mapping 时执行 `*base = local`；只含注释的 `gateway.local.yaml` 解析为
  `Value::Null`，于是**整个基础配置被替换为 Null**，再反序列化时所有字段回落 serde 默认值
  （例如在 `gateway.yaml` 里把 `server.port` 改成 8081 会被静默重置回 8080，
  `server.adminPassword` / `storage.path` 等一并失效）。现 Null local 视为“无覆盖”直接返回，
  并补充回归测试 `test_merge_configs_null_local_is_noop`。
- **发布流程两处陷阱修复（不影响发布产物）** —
  - `scripts/release-preflight.sh` 的 `cargo run -p easybot-bin`（不带特性）会把
    `target/debug/easybot` 重建成无插件版，导致随后 `cargo test --workspace` 的
    `cli::test_production_*` / `cli::test_plugin_cli_*` 误报失败；现让预检以
    `--features "default,plugin-system"` 构建并运行，使测试直接复用正确的插件版二进制。
  - `.github/workflows/release.yml` 的容器标签改由已校验的发布版本推导（`type=raw`），
    不再依赖 `github.ref_type`：此前用 `workflow_dispatch` 在分支 ref 上重跑发布时
    `docker/metadata-action` 的 `type=semver` 产生 0 个标签，`docker` 作业以
    `tag is needed when pushing to registry` 失败。
- **管理后台前端修复** — 补定义 `--bg-subtle`、修正未定义的 `var(--primary)`（调试面板
  日志颜色）；`api()` 增加非 JSON/空响应防御并附带 `err.status`；指标可视化中
  method/path/platform 插值统一 `escapeHtml`；`PUT /config` 的 409 语义化（提示
  “需审阅后重启”而非“保存失败”）；会话删除/改名、Key 吊销/删除、插件卸载与目标授权
  删除等 6 处原生 `confirm()/prompt()` 替换为可样式化的自研 modal（含焦点管理与 Enter/ESC）。

## [0.0.41] - 2026-10-01

### Fixed

- **管理后台日志环形缓冲不再无过滤采集依赖库内幕（并修复 `RUST_LOG` 被忽略）** —
  `LogCollector` 图层此前未挂过滤器，会接收并保存 `hyper` / `sqlx` / `tower_http` /
  `axum` 等所有 target 的 `TRACE`/`DEBUG` 事件：环形缓冲（上限 5000 条）被依赖库噪音占满，
  业务与插件日志被挤掉；同时未过滤的图层不对全局最大级别提供任何约束，`tracing` 全局最大
  级别被抬到 `TRACE`，所有 `trace!`/`debug!` 宏（包括依赖内的）都被真实构造/记录，带来
  不必要的 CPU 与内存开销。现让内存收集器与控制台 `fmt` 层**共用同一过滤器**（默认
  `easybot=<level>`），并读取 `RUST_LOG`（存在时接管过滤），兼现 `docs/16`/`docs/17` 中
  `RUST_LOG=<target>=<level>` 可按 target 细分日志的承诺——此前该环境变量被完全忽略。

- **修复空载下匿名内存持续增长直至 cgroup OOM（issue #139）** — 事务性 outbox 发布器每 250ms 调用
  `unpublished_outbound_events()`，其 `ORDER BY completed_at, id` 缺少覆盖索引，SQLite 每次排序都会
  构建一个 TEMP B-tree；承载该临时结构的匿名内存不会被释放，导致空载下匿名内存单调增长
  （实测空载 ~0.3MB/min，容器最终逼近内存上限并被 OOM kill）。`GET /api/v1/messages/deliveries`
  与 `GET /api/v1/sessions/{key}/export` 的 `ORDER BY created_at DESC, id DESC` 同样退化为临时 B-tree。
  新增 schema 迁移 v4：为 `outbound_deliveries` 建立
  `(event_published, completed_at, id)`、`(actor_id, created_at DESC, id DESC)`、
  `(platform, chat_id, created_at DESC, id DESC)` 三个索引，使上述查询走索引排序、不再创建临时 B-tree。
  升级前（schema < 4）的库会在启动时自动迁移；`CREATE INDEX IF NOT EXISTS` 可重复执行。

- **修复 Windows Docker Desktop bind mount 上无法打开既有 `gateway.db`（`Operation not permitted`）** —
  `storage::sqlite::create_pool` 在 Unix 下对已存在的数据库文件强制执行 `chmod 0600`，
  成功与否被当作打开数据库的硬性前提。Windows Docker Desktop 的 bind mount（9p/virtiofs）
  会拒绝对迁移进来的既有文件执行 `chmod` 并返回 `EPERM`（os error 1），导致 `create_pool`
  返回错误、`bin/src/main.rs` 回退到内存库：消息/outbox 表不存在（`no such table: messages`）、
  持久化的 API key 无法加载致 REST/WebSocket 认证全部 401。现将权限收紧改为**纵深防御**：
  失败仅记录 warn 并继续，依赖底层文件系统 ACL 打开数据库；新建文件仍以 `0600` 创建。
  容器自身创建的库（如 `auth.db`）权限收紧正常，不受影响。

- **内存回退库不再静默降级：执行 schema 迁移 + 显式报告降级状态** —
  当 SQLite 仍无法打开而回退到内存库时，`bin/src/main.rs` 现在对内存库执行同一套
  版本化迁移，避免消息/outbox 持久化持续报 `no such table: messages` /
  `outbound_deliveries`（此前单容器 2 天可刷出 162MB 日志）。回退日志从 `warn`
  升为单条 `error`，附可操作指引（提示属主不匹配与 `chown 10001:10001`）。
  新增 `AppState.storage_ephemeral`，`/api/v1/ready` 在内存回退时把
  `message_storage` 标为 `ephemeral`、整体 `status` 为 `degraded` 并返回 503，
  `/api/v1/health` 同步报告 `degraded`，消除"数据未落盘但健康检查仍绿"的运维盲区。

- **根治下载/插件安装偶发"下载产物为空"缺陷（`updater::github::download_binary`）** —
  根因是 `tokio::fs::File` 的 `write_all` 只保证字节拷入内部缓冲并派发后台阻塞写任务，
  `poll_write` 随即返回 `Ready`——字节未必已写入 OS。`download_binary` 未 `flush` 就
  返回 `Ok`，调用方（自动更新替换、插件安装）用独立 fd/path 读该文件做 sha256 校验时，
  高负载下会读到尚未落盘的空文件（历史表现为下载测试偶发 `sha256 of empty`，
  e3b0c442…）。已在返回前补 `file.flush().await` 等待后台写任务完成，并把 0 字节
  响应判为失败（此前无 Content-Length 的 0 字节完整响应会被静默当成成功）。
  `test_download_verifies_sha256` 中为此设的 8 次重试循环一并移除——回归即真缺陷，
  应修根因而非加重试预算。

## [0.0.40] - 2026-09-04

### Security

- **发布容器镜像构建期升级系统包（修复 CVE-2026-14456）** — `Dockerfile.release` 在 `FROM`
  之后新增 `RUN apk upgrade --no-cache`。基础镜像 digest 固定于 Alpine 构建快照，而 Alpine
  重建 3.22 base 的节奏晚于 openssl 补丁发布（修复版 3.5.8-r0 已在 v3.22/main），因此纯 digest
  升级无法消除预装 openssl/libcrypto3 3.5.7-r0 的高危漏洞（CVE-2026-14456，无界内存 DoS）。
  构建期升级保证每次产出的运行时镜像都携带仓库最新系统包。受影响的 v0.0.39 镜像由本版本
  发布的镜像取代（`latest` / `0.0` / `0.0.40`；历史 `0.0.39` 精确 tag 属已淘汰快照）。

### Changed

- **发布流水线把容器镜像校验纳入版本发布前置要求并提前暴露问题（CI）** —
  - 新增 `container-preflight` 作业：在 `verify` / `build-binaries` 之前用同一 Trivy 门禁
    （CRITICAL/HIGH、`exit-code 1`）本地构建并扫描发布镜像。坏基础镜像约 2 分钟即失败，
    后续昂贵作业不再启动，节约 CI 运行成本。
  - `create-release` 现在依赖 `docker` 作业：GitHub Release 仅在镜像构建、推送与扫描全部通过后
    才发布（v0.0.39 教训：`create-release` 原不等待 docker，镜像带 CVE 时 Release 仍会先行发布，
    留下一个带漏洞镜像的已发布版本）。

## [0.0.39] - 2026-09-04

### Security

- **h2 0.4.15 → 0.4.16（RUSTSEC-2026-0258）** — 修复 hyper 传递依赖 h2 的空 DATA 帧内存
  放大（连续空 DATA 帧可无界占用内存触发 OOM）。`Cargo.lock` 已锁定 0.4.16。

### Changed

- **依赖跨版本迁移（批量依赖升级中随主程序代码适配的两个破坏性升级）**：
  - **ed25519-dalek 2 → 3（#97）** — 密钥生成 CSPRNG 迁移到 getrandom 0.4 `SysRng`
    （`rand_core::UnwrapErr`），签名侧不再直接依赖 rand_core 0.6。
  - **argon2 0.5 → 0.6（#110）** — `hash_password` 改为单参（内部用 getrandom 生成随机盐），
    删除显式 `SaltString::generate(&mut OsRng)`；校验路径不变（从 PHC 串读取参数，
    0.5 存量哈希仍可正常验证）。随本次迁移，rand_core 0.6 彻底移出依赖树。
- **例行依赖与 CI 工具更新** — 运行时：thiserror / uuid / futures / async-trait / ureq /
  http-body-util / larksuite-oapi-sdk-rs；CI Actions：install-action / sbom-action /
  setup-buildx-action / fetch-metadata / rust-toolchain。
- **文档结构与内容梳理（#115）** — 对齐实现事实：合并一次性商用薄文档到常驻文档、
  删除过期过程文档（auto-update-tasks / test-plan / upgrade-strategy /
  windows-upgrade-verify），README/CLAUDE/docs 与代码一致化；同步 release-preflight
  必需文档清单与残留引用。
- **新增 OrzMC 完整客户端接入实战文档（#114）** — 首个真实外部客户接入案例，覆盖
  架构对接、心跳语义、会话清理、`config.changed` 预置语义等完整实战路径。

## [0.0.38] - 2026-08-14

### Fixed

- **Windows 回滚 data-safety：服务名可配置（issue #95 反馈 #5）** — rollback 的
  data-safety 保护此前**硬编码检测服务名 `EasyBot`**（`precheck::is_windows_service_running`），
  自定义 NSSM 服务名部署（如 `EasyBotTest`）时检测不到运行中的服务 → 放行回滚，造成
  "DB/config 已回滚但 exe 未变 + manifest 已删"的半状态。新增 `server.serviceName`
  （`gateway.yaml`，默认 `EasyBot`），updater 预检与回滚均按该配置检测服务；自定义服务名
  部署须将 `serviceName` 设为与 NSSM 注册名一致。`--init` 模板已含注释示例。

## [0.0.37] - 2026-08-14

### Fixed

- **Windows-only clippy 门禁修复（2 项）** — cross-check 升级为 clippy 后暴露的两个
  `#[cfg(windows)]` 专属 lint：
  - `updater` 回滚清理循环改 `flatten()`（`clippy::manual_flatten`）。
  - `plugin-sign` `Command` 枚举 `SignArgs` Box 化，规避 Windows 布局下
    `clippy::large_enum_variant`（CLI 一次性解析，零成本）。

### Changed

- **CI 门禁：cross-check 升级为 clippy** — `platform-matrix.yml` 的 `Check target`
  由 `cargo check` 改为 `cargo clippy -- -D warnings`（setup-rust 加 clippy component）。
  此前 Windows target 的 `#[cfg(windows)]` 代码从没被 clippy 检查（Linux clippy 剔除
  cfg 块、Windows 仅 rustc check），Windows-only lint 只在推送后暴露；现在
  Windows/macOS 目标均纳入 clippy 门禁。
- 文档：`windows-upgrade-verify.md` 补充 v0.0.32→v0.0.36 验收结论并更新验收清单。

## [0.0.36] - 2026-08-14

### Fixed

- **Windows 升级：分离辅助脚本两步替换（issue #95 U2）** — 运行中的 exe 被 Windows
  进程映射锁定，原地 `rename` 会得到 os error 5。`update`/`rollback` 改为「暂存 → 分离
  辅助脚本两步替换」：新 exe 下载校验后暂存为独立文件，**先运行校验再提交**；交换在
  本进程退出后由分离 `.cmd` 批处理完成（`CREATE_NO_WINDOW` 隐藏窗口、15 次有界重试、
  marker 写 `OK`/`TIMEOUT`）。Unix 保持原地 `rename` 语义不变。`updater/replace.rs`、
  `mod.rs`、`bin/main.rs` 相应调整；Windows 需先停服务再启动（文档已说明）。
- **`update` 支持全局 `--dir`（issue #95 U1）** — `--dir` 改为 clap 全局参数，
  `easybot update --dir <home>` / `check-update --dir <home>` / `rollback --dir <home>`
  均可解析并显示在各子命令 `--help`。`verify_binary` 校验新二进制时透传 `--dir`，
  修复自定义目录部署下校验落到默认目录的缺口。
- **更新失败/回滚后清理残留（issue #95 U3）** — 新增 `cleanup_artifacts`：
  失败（下载/替换/校验）与显式 `rollback` 完成后删除陈旧 `.bak`、`.update_manifest.json`
  与 `{home}/.update/` 临时目录；下载失败不再残留临时文件。成功路径仍保留备份供
  `rollback`。
- **迁移结果显式确认（issue #95 U4）** — `run_migrations`/`run_migrations_pg` 返回
  本次实际执行的 `Vec<AppliedMigration>`；启动日志打印「✓ 数据库迁移完成：N 条」清单，
  `update` 提示明确「N 条迁移将在重启后由新版本执行」。

### Changed

- Windows 服务检测（`precheck.rs`）由 stub 实现为 `sc.exe query EasyBot` 探测。
- 文档：`windows-deployment.md` 第 9 节升级流程、第 10 节 Defender 误报处理、
  FAQ 新增升级类条目；`upgrade-strategy.md` / `01 user-guide.md` Windows 升级表述
  与实现对齐；`windows-deployment.md` 补充 NSSM 前置项（§1 三种安装方式 + §7
  NSSM 命令对照表 + FAQ）；新增 `windows-upgrade-verify.md` 真机验证清单。
- U2 分离辅助脚本两步替换已通过 **Windows 真机 + NSSM 验收**（2026-08-14：U1
  `--dir`、分离交换、场景 C/E/F、A·B 前置路径）；场景 A/B/D/G 完整端到端作为
  发版后回归项。

## [0.0.35] - 2026-08-14

### Fixed

- **`gateway.local.yaml` 覆盖合并不再注入结构体默认值** — 修复本地覆盖配置合并的
  serde 默认值注入 bug：此前 `gateway.local.yaml` 经 `load_config` 反序列化为完整
  `GatewayConfig`（缺失键被默认值补齐，如 `server.host` 默认 `127.0.0.1`）再序列化
  合并，默认值被当成"显式字段"覆盖基础配置（容器基础配置 `server.host=0.0.0.0`
  被覆盖为 `127.0.0.1`，监听退回容器回环，经反向代理/隧道的公网入口 502）。现本地
  覆盖改走 `load_config_value` 按原始 YAML Value 合并，只合并文件显式写出的键；
  合并后仍校验 webhook 防 SSRF。覆盖文件不再需要显式重复 `server.host: "0.0.0.0"`。

- **FFI 分配器契约（行为变更）** — 移除宿主 `#[global_allocator]` mimalloc（`bin/`
  的 `main.rs` / `Cargo.toml`），宿主与进程内 dlopen 的插件共用默认系统分配器。
  此前宿主 mimalloc + 插件系统 malloc 时，跨 FFI 的 String/Vec/Value 所有权转移会
  交叉 free → SIGABRT；插件各自静态链接 mimalloc 则进程内两套堆 → 析构死锁。
  现在插件保持默认分配器即可安全收发消息。详见 `docs/17 plugin-methodology.md`
  「FFI 分配器契约」。
- **插件 FFI 分配器契约（宿主侧，`PluginAdapterProxy`）** — `PluginLoader::create_adapter()`
  改为返回 `PluginAdapterProxy`：宿主只**借读**插件返回的 `Box<Box<dyn PlatformAdapter>>`
  胖指针（`ptr::read` + `ManuallyDrop`，不取得所有权），代理 Drop 时调用插件的
  `easybot_plugin_destroy`——**谁分配谁释放**。此前宿主 `Box::from_raw` 后用自己的
  分配器释放插件分配的内存：macOS 两侧共享系统 libc 无感；**Linux 宿主是 musl-static**，
  与插件 malloc 各一份堆，跨堆释放即 UB（SIGABRT / 堆损坏）。符号不变、无需 ABI bump，
  向后兼容；加载路径经 `mock-adapter` 真实 cdylib 端到端验证。

### Added

- **插件命名规则** — 官方插件统一 `easybot-xxx` 前缀，且同一个名字贯穿仓库名 /
  `[package].name` / cdylib 产物 / `plugin.yaml` name / `platform_name()` / 市场安装名。
  详见 `docs/16 plugin-guide.md`「命名规则」。
- **主仓与入门样例解耦** — 官方入门样例独立为
  [`EasyIndie/easybot-hello-adapter`](https://github.com/EasyIndie/easybot-hello-adapter)
  （教学样例仓库，含插件开发指南，与主仓仅文档/链接互引）；本仓库移除
  `plugins/example-hello-adapter/`（workspace 成员已裁剪，Cargo.lock 同步清理）。

### Changed

- **市场目录仓库重命名** — `EasyIndie/EasyBot-Plugins` → `EasyIndie/EasyBot-Registry`。
  默认注册源与 `DEFAULT_CATALOG_REPO` 同步更新；旧仓库名经 GitHub 301 重定向，
  历史链接仍可用。安装/搜索/更新行为不变（`easybot plugin install <pub>/<name>`）。

## [0.0.34] - 2026-08-13

### Added

- **插件市场（P6）** — 通过 GitHub Releases 分发第三方适配器插件，`easybot plugin`
  子命令 + REST API + 管理后台完整管理：
  - **安装流水线** — `easybot plugin install [publisher/]name`：按宿主 6-target
    triple 匹配产物 → ABI 预检（`sdk_version`）→ `requires.easybot` semver range
    校验 → 信任确认 → 下载 → SHA256 比对 + ed25519 验签 → 原子落位（含合成
    `plugin.yaml` + `plugin.sig.json`）。`--file <dir>` 离线安装走同流水线跳过下载。
  - **多注册表（Taps）** — `plugins.registries` 列表合并多源 catalog，插件名支持
    `publisher/name` 限定，5min 缓存。官方目录默认源为
    `EasyIndie/EasyBot-Plugins`（`catalog.json`）。
  - **信任管理（VS Code 1.97 语义）** — 信任按**发布者**粒度存 `plugins/.trust`；
    `--yes` 不自动信任，显式 `plugin trust <publisher> --public-key <k>` 才加入。
  - **更新语义** — `plugin update` 显式触发、默认 pin 当前版本，`--latest`/`--channel`
    才跨版本（防更新攻击）。
  - **启停语义** — `disable` 立即 stop+unregister；`enable` 下次启动生效（v1 不做热
    dlopen）；孤儿会话/消息由现有 TTL 保留策略兜底。
  - **CLI** — `easybot plugin new/list/search/info/install/uninstall/enable/disable/
    update/trust/inspect`。
  - **REST API** — `GET /plugins`（含加载失败清单）、`GET /plugins/catalog`、
    `POST /plugins/install`、`DELETE /plugins/{name}`、
    `POST /plugins/{name}/enable|disable`（`PluginsRead`/`PluginsManage` 权限）。
  - **管理后台** — 🧩 Plugins tab：已装表（含失败行与原因）、市场目录（发布者徽标 +
    搜索）、安装/卸载/启停、首次第三方信任确认。

- **生产模式插件签名门禁（行为变更）** — `--production` / `EASYBOT_ENV=production`
  启动时扫描 `plugins/` 目录，未签名插件且未设 `plugins.allowUntrusted: true` 则拒绝
  启动。此前手放的未签名插件在生产模式可加载；现在需走市场安装（带签名）或显式
  `allowUntrusted`。dev 环境不受影响（lenient：有签名验、无签名 warn）。

- **开发者工作流（DX）** —
  - **脚手架** — `easybot plugin new <name>` 生成独立可构建的插件工程（SDK git tag
    依赖，无需 clone 主仓），含 `src/lib.rs` 骨架、`plugin.yaml`、单元测试、
    PluginTestHost 集成测试、`plugin-publish.yml` 发布模板。
  - **测试宿主** — SDK `testing` feature 提供 `PluginTestHost` 内存宿主，离线跑通
    `attach → init → connect → send → 事件流`，配 `recv_event`/`inbound_text` 等构造器。
  - **发布者 CI 模板** — `.github/workflows/plugin-publish.yml`（自包含，仅公开 action
    + 40 位 SHA 固定）：6-target 交叉编译 + gitleaks 扫描 + `easybot-plugin-sign`
    ed25519 签名 + 组装 `easybot-plugin.json` + Release。
  - **示例** — `plugins/example-hello-adapter/` 入门 echo 适配器（workspace 成员，
    CI 持续编译验证脚手架产出形状）。
  - **文档** — `docs/02 plugin-dev.md` 重拆为 `docs/plugin-quickstart.md`（15 分钟教程）、
    `docs/plugin-guide.md`（完整参考）、`docs/plugin-methodology.md`（方法论）；新建
    `docs/SECURITY.md`（信任模型）与 `docs/docker-compose.plugin-dev.yml`（Docker 联调）。

- **`easybot-plugin-sign` 独立工具** — `gen-keypair` / `sign`（ed25519），仅发布者
  CI 使用，主程序不持私钥。`sign --sig-json <path>` 额外写出离线分发用的
  `plugin.sig.json`（`install --file` 读取此格式验签），`--name` 显式指定插件名
  （kebab-case 插件必须——库名推导是下划线 crate 名）。

### Changed

- **`plugin.yaml` 支持 `enabled` 字段** — `Option<bool>`，缺省启用，向后兼容。
- **`PluginLoader` 支持 `PluginLoadPolicy`** — lenient（dev 默认）/ strict（prod），
  新增 `DisabledPlugin` / `SignatureVerificationFailed` 错误变体，加载时对 `plugin.sig.json`
  重新验签。
- **`AdapterRegistry::unregister`** — 卸载/禁用插件时移除平台工厂。
- **配置** — `GatewayConfig` 新增 `plugins:` 段（`directory` / `autoLoad` /
  `verifySignatures` / `allowUntrusted` / `trustedPublishers` / `registries`），
  `easybot --init` 展开默认值。
- **配置字段接线** — `plugins.directory`（插件目录，相对/绝对路径）、
  `plugins.autoLoad`（启动自动加载）、`plugins.verifySignatures`（关闭签名校验）
  现全部生效；目录由 `resolve_plugins_dir` 统一解析，生产门禁 / 加载 / CLI 一致。
- **生产模式加载策略** — 生产启动时 `PluginManager` 使用 strict 加载策略（强制签名
  + 发布者信任，信任 = 配置 `trustedPublishers` ∪ 用户 `.trust`）；`plugins.allowUntrusted:
  true` 时退化为"有签名验、无签名放行"。dev 恒 lenient 不受影响。

### Fixed

- **信任语义落地（对齐文档）** — `plugin install --yes` / API `trust: true` 现与文档
  一致，**不再自动**把发布者写入 `.trust`（此前实现会写入）——一次性确认仅放行本次
  安装；`plugin update` 在发布者更换签名密钥（密钥轮换/泄露）时返回 `needs_trust`，
  需显式 `plugin trust` 重新信任。
- **安装下载加固（安全）** — `artifact.url` 仅允许 https + GitHub 主机（防 SSRF /
  host 混淆）；`artifact.library` 与 `plugin.yaml` 的 `library` 仅允许裸文件名
  （防路径穿越，下载前拒绝）；`--file` 离线安装同步校验 `requires.easybot` 兼容范围。
- **生产启动扫描跳过禁用插件** — `enabled:false` 的插件不加载、无需验签，不再被
  生产门禁误拒。
- **`install --file` 缺省库名按宿主 triple 推导** — 此前传字面量 `"host"`（既不含
  `windows` 也不含 `apple`），macOS/Windows 上离线安装落位为 `.so` 扩展名错误、
  加载期重验签失效；现按 `current_target_triple()` 推导。
- **缺省库名按下划线 crate 名推导** — cargo cdylib 产物是下划线 crate 名
  （kebab-case 包名 → 下划线，如 `libhello_adapter.dylib`），推导（`manifest.library_path`
  / `default_library_name`）与发布 CI 的 `library` 字段原先用连字符名，导致 kebab-case
  插件手动安装 / `--file` 安装后加载找不到库；三者统一为下划线约定。

## [0.0.33] - 2026-08-12

### Added

- **用户自定义会话显示名（`custom_name`）** — 新增 `PUT /api/v1/sessions/{key}`
  重命名接口，操作者可为平台无法可靠命名的会话设置自己的显示名。核心层
  `Session.custom_name` 新增列（SQLite/PostgreSQL **v3 迁移**，含回滚 SQL）、
  `SessionMutation.custom_name` 三态语义（不变更/清除/设置）、经 `SessionStore`
  upsert 持久化；API 层需 `SESSIONS_MANAGE` 权限，并记录审计事件
  `privacy.session.renamed`；空/trim 后为空的名字清除自定义名并回退自动推导链
  `custom_name → chat_name → user_name → label(id)`，仅非空自定义名覆盖显示。
  管理后台会话表新增重命名按钮；发送页目标选择器与 `/chats` 端点优先展示自定义名。
- **QQ / 飞书会话名自动增强** — QQ 解析群成员昵称并修正 `enrich_source` 字段接线
  （成员详情有界缓存避免重复查询）；飞书私聊会话以对端用户名命名（`user_name`
  缓存 + TTL 淘汰）。两者减少会话显示对 `chat_type_label(id)` 回退的依赖。
- **回调应答 API** — 新增 `POST /api/v1/callbacks/answer`（内联键盘回调应答），
  基于新的 `PlatformAdapter::answer_callback_query` trait 与 `AnswerCallbackParams`，
  按 `MESSAGES_SEND` 目标权限校验，OpenAPI 契约同步更新。

### Changed

- **平台令牌刷新收敛到核心 `CachedTokenStore`** — 将各适配器重复的"缓存 + 单飞刷新
  + 拒收重试"机制抽取为 `easybot-core` 的 `CachedTokenStore` 与
  `send_with_token_retry`（token 拒收时恰好一次刷新、至多两次请求调用），QQ 与飞书
  统一接入，未来适配器无需重复实现。QQ：三个重复的 token 失效判定合并为
  `is_qq_token_invalid_response`（401 / 11244 / 11242），网关拉取先读 body，使
  HTTP 200 + code 11244 能正常终止而非无限重试；`qq_fetch_access_token` 将 100001
  归类为瞬态（原为永久停用）、100016/100007/10004 归类为凭据错误；默认 API 域由
  `api.sgroup.qq.com` 改为官方 `api.bot.qq.com`。飞书：替换原 `FeishuTokenStore` 为
  `CachedTokenStore` 包装，修复了缺失的 token 拒收→刷新→重试潜在缺陷，失效判定码
  99991663/99991665/20013/20005（排除 99991661 缺头与 99991664 app-access-token），
  HTTP 401 以 `Unauthorized` 呈现，`upload_media` 补重试。
- **五平台协议审查修复（54 项）** — Telegram/Discord/飞书/QQ/微信协议审查统一修复。
  核心：`cursor_state` 游标持久化（`AdapterManager` 保存/恢复）、心跳连续失败计数与
  失败循环阈值判定。适配器：Telegram 401 永久鉴权失败、429 `RateLimited`、
  callback_query 入站发布、`last_offset` 持久化；Discord 心跳 connected 门控、
  分片流自愈重连；微信空响应按成功处理、stop 时 flush 未持久化的 `context_token`。
  API：`POST /callbacks/answer` 路由 + 权限映射。

### Fixed

- **Telegram getUpdates 409 升级为可见 Degraded** — 持续 409 Conflict（另一实例轮询
  同一 token，或已设置 webhook）此前被归类为通用瞬态错误无限重试，心跳仍保持
  Healthy 而实际收不到消息。现在 `poll_once` 将 409 映射为 `GatewayError::Conflict`，
  连续冲突计数：第 1 次维持 WARN（正常重启重叠，可自愈），第 2 次起升级为 ERROR 并
  给出可操作提示；冲突路径保留存活 beat 但跳过 `beat_success()`，使消息流心跳老化、
  `health_status()` 上报 Degraded（`/adapters`、`/health`、管理后台可见）。Telegram
  通过 `heartbeat_success_age_ms()` 追踪实际成功轮询，>120s 轮询停滞同样上报
  Degraded（非 Down——外部实例冲突无法靠重连解决，健康监测器仅对 Down 介入）。
- **Telegram 429 无 retry_after 映射修正** — 429 无 `retry_after` 时映射
  `RateLimited(0)` 而非 `Internal(500)`。

## [0.0.32] - 2026-08-08

### Fixed

- **Windows 服务部署全面修复** — `manage-service.ps1` 从 `sc.exe` 体系重写为
  **NSSM** 体系：修复 `Start-Service` 1053 启动超时（EasyBot 非原生服务程序，需
  NSSM 包装）、NSSM `Application/AppParameters` 被引号包裹导致 1066 退出码、`$Home`
  与 PowerShell 只读自动变量冲突导致脚本报错、以及服务用 `--config` 注册导致
  `.env` / `gateway.local.yaml` / 数据 / 日志从错误目录（`%APPDATA%\easybot\`）解析
  的根因问题。新脚本以 `--dir <home>` 启动，自动检测 NSSM 并给出安装指引，崩溃自动
  重启、stdout/stderr 重定向到 `logs/easybot.out.log` / `.err.log`。
- **Windows 优雅关闭增强** — `shutdown_signal()` 的非 unix 分支新增
  `ctrl_break` / `ctrl_close` / `ctrl_shutdown` 监听，NSSM 以非 Ctrl+C 方式停止服务
  时也能触发同一套优雅关闭流程。
- **`--init` 模板默认管理密码改为空** — `gateway.yaml` 模板 `adminPassword` 默认值由
  `"easybot"` 改为 `""`（管理后台默认禁用登录），与 `default_admin_password()` 返回空、
  未配置即拒绝登录的既有安全设计一致；`EASYBOT_ADMIN_PASSWORD` 占位值改为
  `replace-with-a-long-random-password` 并补充生产环境强度提示。
- **误导性告警文案修正** — 配置文件密钥缺失的告警提示 `server.admin_password` 改为
  实际 YAML 键名 `server.adminPassword`（camelCase），避免用户按 snake_case 配置无效。
- **Windows 部署文档** — 新增 `docs/other/windows-deployment.md` 完整部署指南（下载校验
  → `--init --dir` → `.env` / `gateway.local.yaml` → NSSM 安装 → 验证 → 排查对照表），
  `docs/01 user-guide.md` Windows（Service）段落同步更新。

## [0.0.31] - 2026-08-04

### Fixed

- **微信适配器凭据/数据路径（容器部署）** — `crypto.rs` 原用 `dirs::home_dir()` 解析凭据与数据
  路径；容器内 easybot 用户无 home 目录（`HOME=/home/easybot` 不存在），扫码登录成功后
  `保存凭据失败: No such file or directory (os error 2)`，容器重启需重新扫码。修复：凭据/数据
  路径改用全局一致的配置根目录解析（`EASYBOT_HOME` > `~/.easybot`，复用 `resolve_home`），
  容器内落到 `/var/lib/easybot` 挂载卷。
- **deploy.sh 忽略 .env 中的管理密码** — `EASYBOT_ADMIN_PASSWORD` 只在解析变量时读 shell 环境，
  `.env` 在其后加载且仅透传平台令牌，导致 .env 配置的密码被忽略、容器使用默认
  `strong-admin-password`，用户无法用自设密码登录管理后台。修复：`.env` 提前加载
  （`$KIT_ROOT/.env`），管理密码与平台令牌均生效。
- **quickstart compose 目录导致 .env 不加载** — compose 默认 project-directory 取 compose 文件
  所在目录，工具包把 `compose.quickstart.yml` 放 `deploy/` 子目录导致根目录 `.env`（端口/令牌/
  密码）不生效。修复：quickstart compose 移至工具包根目录（与仓库布局一致）。
- **工具包版本锁定 + 端口自定义 + bash 3.2 兼容** — `deploy.sh` 与 kit 内 compose 默认拉取与
  工具包同版本的镜像 tag（读 `VERSION`），不再跟随 `latest` 漂移；`EASYBOT_IMAGE` /
  `EASYBOT_PORT` / `EASYBOT_BIND_ADDRESS` 可覆盖；`$NAME` 紧跟中文全角括号时 macOS bash 3.2
  `unbound variable` 缺陷以 `${NAME}` 花括号规避。

## [0.0.30] - 2026-08-04

### Added

- **部署工具包 Release 资产** — 新增 `easybot-deploy-kit-<version>.tar.gz` 随 Release 发布，
  下载解压即可部署，无需克隆源码。内含部署总说明（`deploy-kit/README.md`）、一键部署脚本
  （`deploy.sh`）、Docker 快速开始 / 生产加固 Compose、配置模板（`gateway.yaml` / `.env.example`）
  与生产运维脚本（`production-up/backup/restore/retention`、`verify-container-image`、
  `easybot-backup`）。组装脚本 `scripts/build-deploy-kit.sh` 在 release 工作流 `create-release`
  job 中生成并上传。
- **生产脚本独立部署** — `production-up.sh` / `production-backup.sh` / `production-restore.sh`
  的根路径解析从 `git rev-parse` 改为脚本目录相对解析（`BASH_SOURCE`），使部署工具包在无 git
  检出时也能独立运行，同时保持仓库内行为不变。

## [0.0.29] - 2026-08-04

### Fixed

- **适配器重连失败结构化分类（瞬态 vs 永久）** — QQ/Discord 的 `connect()` 把网络层鉴权失败统一
  套上 `"X auth failed:"` 前缀，`classify_error()` 的永久关键词先于瞬态关键词检查，导致瞬态网络
  故障（超时/拒连/DNS/限流）被误判为永久凭据错误 → 适配器被永久禁用。修复：新增
  `GatewayError::Transient` 结构化变体，网络层 reqwest `send()` 失败在各适配器源头打上该标记；
  `classify_error()` 改为结构化优先（`AuthFailed/Unauthorized/Forbidden` → 永久，
  `Transient/RequestTimeout/RateLimited` → 瞬态），启发式兜底且网络信号优先于永久关键词；
  connect 失败分类通过 `ConnectResult.error_kind` 穿透重连路径，`reconnect_adapter()` 按 kind
  返回 typed error。

### Added

- **适配器重连状态透出 API 与管理后台** — 重连分类修复后，适配器 `Failed` 状态语义改变：瞬态
  失败会自动退避重试而非永久禁用。新增 `ReconnectInfo { permanent_failure, retry_attempt,
  next_retry_in_ms }`，由健康监测器同步到 manager 侧 map，`get_reconnect_info()` 暴露；
  `/api/v1/adapters` 列表返回 `last_error` + `permanent_failure` + `retry_attempt` +
  `next_retry_in_ms`。管理后台 Failed 徽章区分永久（红色，停用）与瞬态自动重试（黄色），卡片
  显示重试次数 + 下次重试实时倒计时 + 最近错误，适配器 WS 事件刷新列表以获取富化字段。
- **batch-send 按目标授权** — `POST /api/v1/messages/batch-send` 逐目标鉴权：无权限的目标记录为
  失败但不阻塞有权限目标；仅当所有目标均无权限时返回 403。同步更新 OpenAPI 403 描述与测试。
- **GHCR 镜像描述 + 发布镜像快速部署** — 设置 index 级 OCI `org.opencontainers.image.description`
  注解，GHCR 包页展示使用简介；`gateway.container.yaml`（`server.host: 0.0.0.0`）内置进
  Dockerfile，`docker run -p` 开箱即可从宿主访问；新增 `compose.quickstart.yml` 一行命令从发布
  镜像部署；README/docs Docker 快速上手改为引导拉取 GHCR 镜像，记录
  `EASYBOT_ALLOW_PLAINTEXT` 并使用真实 liveness 端点（`/api/v1/live`）。

### Docs

- **G1 本地验证证据入档** — `verify.sh --locked` 全量验收 12/12 通过日志
  （`commercial/evidence/verify-sh-pass.log`）；G1 本地演练报告（配对备份/恢复、回滚边界、
  容量测试 500@c10 p95 397ms / 1000@c20 p95 977ms 零错误、告警检测）与剩余推进项记录
  （`commercial/evidence/g1-remaining-work.md`）。

## [0.0.28] - 2026-08-02

### Changed

- **First online baseline** — Freeze `v0.0.28` as the first version eligible to
  become the online production baseline after G1 acceptance. There is no
  compatibility commitment to pre-production data from earlier candidates;
  versioned schema bootstrap, migrations, backups, and safety rollback remain
  required.
- **Verified local capacity boundary** — On the G0 Docker baseline (2 CPUs,
  512 MiB application limit), 500 requests at concurrency 10 completed with
  zero errors and p95 480.52 ms. Concurrency 20 completed without errors but
  p95 was 1446 ms, so a one-second p95 is not promised at that concurrency.

### Fixed

- **Read-only Compose runtime** — Provide bounded writable tmpfs mounts for
  EasyBot and Caddy, omit unset plaintext secrets instead of injecting empty
  values alongside `*_FILE`, and make production Compose overrides merge
  cleanly with the base resource and security policies.
- **Portable PostgreSQL image pin** — Pin PostgreSQL 16.14 Alpine to its
  multi-architecture OCI index for both amd64 and arm64 hosts.

## [0.0.27] - 2026-08-01

### Changed

- **Pre-launch compatibility boundary** — Remove unversioned legacy database detection,
  old message/config aliases, legacy Release metadata fallback, and implicit plugin ABI defaults.
  Versioned databases continue to use automatic migrations and rollback safeguards.
- **Automatic upgrade baseline** — Future automatic upgrades require EasyBot `0.0.26` or newer
  and a release `easybot-version.json` manifest.

### Fixed

- **Release metadata generation** — Derive schema and plugin ABI versions from source and emit
  valid expanded JSON for the updater manifest.

## [0.0.26] - 2026-08-01

### Fixed

- **Environment test isolation** — 串行化读取部署密钥文件的配置测试，避免并发测试互相污染进程环境变量。

## [0.0.25] - 2026-08-01

### Fixed

- **Production proxy reachability** — 生产 Compose 挂载容器内网监听 override，让 Caddy
  可以访问 EasyBot 的 `/api/v1/live`，修复应用仅监听 `127.0.0.1` 导致反向代理 503 的问题。

## [0.0.24] - 2026-08-01

### Fixed

- **Release asset upload** — 排除 release body 与版本元数据 artifact 的目录副本，避免
  `easybot-version.json` 被重复上传导致 GitHub Release 创建阶段失败。

## [0.0.23] - 2026-07-31

### Fixed

- **Production container smoke** — 生产 Compose 改用 release Alpine 运行时内置的 `wget`
  执行 `/api/v1/live` 健康检查，并统一使用 `127.0.0.1` 避免 `localhost` 解析差异导致误判。
- **Read-only production runtime** — 为生产 Compose 的只读根文件系统补齐
  `/var/lib/easybot/logs`、`plugins`、`certs` 和 `secrets` tmpfs，修复真实部署启动时
  初始化运行时目录触发 `Read-only file system` 的问题。

## [0.0.22] - 2026-07-31

### Fixed

- **Release container runtime** — `Dockerfile.release` 切换到 pinned Alpine 运行时镜像，
  保留固定 UID 与 `/api/v1/live` 容器健康检查，同时移除 Debian slim 运行时包面，修复
  `v0.0.21` tag release workflow 在 Docker Trivy 高危/严重漏洞扫描阶段失败的问题。

## [0.0.21] - 2026-07-30

### Fixed

- **Release signing fallback** — macOS/Windows 二进制构建在缺少签名/公证 secrets 时不再中断
  release workflow，而是发布 unsigned 产物并输出 warning，修复 `v0.0.20` tag release
  workflow 在桌面平台签名凭据检查阶段失败的问题。

## [0.0.20] - 2026-07-30

### Fixed

- **Release preflight portability** — 统一生产脚本中的 `stat` 调用顺序为 GNU/Linux 优先、
  BSD/macOS 兜底，修复 `v0.0.19` tag release workflow 在 backup retention
  preflight 阶段因 Linux `stat -f` 输出进入算术表达式而中断的问题。

## [0.0.19] - 2026-07-30

### Fixed

- **Release preflight portability** — 修复 `commercial-launch-gate.sh` 在 Linux CI runner
  上读取 evidence 文件权限时误用 BSD `stat -f` 语义的问题，修复 `v0.0.18` tag release
  workflow 在 Commercial release preflight 阶段中断的问题。

## [0.0.18] - 2026-07-30

### Fixed

- **Release supply-chain policy** — 更新 `deny.toml` 的 `unmaintained` 配置以兼容
  `cargo-deny 0.20.x`，修复 `v0.0.17` tag release workflow 在 Supply-chain policy 阶段
  因配置反序列化失败而中断的问题。

## [0.0.17] - 2026-07-30

### Added

- **G0 商用候选范围** — 新增 `docs/14 commercial-g0-scope.md`，冻结首个封闭付费试点的
  Managed Pilot SKU、单客户独立实例边界、平台承诺前置条件和暂不支持清单，避免商用化目标继续发散。

### Fixed

- **SQLite 商用迁移可靠性** — SQLite v2 migration 改为事务化执行，避免部分语句成功后留下半迁移
  schema；自动识别旧 v1 schema 后继续应用待执行迁移；程序遇到高于当前代码支持的 schema version
  时拒绝启动。
- **SQLite v2 rollback/reapply** — 补齐 v2 rollback，覆盖商用账本、审计、幂等、delivery journal
  等新增表，并验证 rollback 后可重新应用迁移。
- **auth schema version 口径不一致** — 生产 backup/restore、健康检查和 API Key 管理统一读取
  `_schema_version`，不再混用旧的 `PRAGMA user_version`。
- **usage export 分页断言** — 修正 `limit=1` 时 `page_requests` 的测试期望，使其等于当前页实际返回
  记录的 request_count，同时保留 total_requests 和 key rotation 后 subject 归并验证。

### Security

- **GitHub Actions supply-chain hardening** — 发布、CI、labeler、platform matrix 和复合 Rust setup
  action 中的第三方 action 统一 pin 到 commit SHA，并补齐最小 `permissions`。

### Docs

- **商用化路线收窄** — 更新 commercial readiness、roadmap、用户指南和架构文档，将当前工程推进目标
  从“大商用平台”收窄为 `v0.0.17` G0 候选版本。

## [0.0.16] - 2026-07-20

### Fixed

- **管理后台适配器状态变化未能实时更新** — 健康监测器 Tier 1（transport-only retry）路径存在四个
  断点导致状态变更无法通过 WebSocket 事件送达前端：(1) 进入 retry 前不发布 `adapter.reconnecting`；
  (2) 重试成功后状态缓存设为 `Reconnecting` 而非 `Connected`，且不发布 `adapter.reconnected`；
  (3) 永久失败后不发布 `adapter.reconnect_failed`；(4) 前端 `handleGatewayEvent` 忽略事件数据中的
  `health` 字段，`updateAdapterCard` 也不更新健康副标题 DOM。修复：`run_health_check()` 三处补发
  事件、状态缓存正确回连、前端传递 health 并更新副标题。
  `cache-save-if` 输入描述的例子里包含 `${{ github.ref }}` 表达式，GitHub Actions 在解析
  复合 action 元数据时对所有 `${{ }}` 语法求值，但 `github` 上下文在此层面不可用。
  修复：description 中使用纯文本示例，去除表达式符号。
- **CI: feature-check 矩阵缺少 protoc** — `.github/workflows/ci.yml` feature-check 矩阵前
  两组使用 `install-protoc: none`，但 `cargo check --workspace` 编译所有 workspace 成员
  （含 `easybot-adapter-feishu`，依赖需 protoc 的 `larksuite-oapi-sdk-rs`）。修复：所有
  矩阵条目统一使用 `install-protoc: auto`。
- **Security Audit: `spin v0.9.8` yanked 告警阻塞** — `cargo audit --deny warnings` 检测到
  传递依赖 `spin v0.9.8`（通过 `flume` → `sqlx`）已从 crates.io 撤回，且无 RUSTSEC 咨询
  ID 可忽略。修复：在 audit 工作流中添加 `--no-yanked` 跳过 yanked 检查（yanked 是发布管理
  问题而非安全漏洞）。
- **飞书适配器独立心跳定时器** — `FeishuAdapter` 使用独立 `tokio::spawn` 每 30s 无条件调用
  `heartbeat.beat()`，与 WebSocket 连接状态完全无关。导致 WiFi 断连期间健康监测器**从不触发
  重连**，管理后台始终显示 "Connected"。修复：删除独立定时器，改为**事件驱动心跳**（收到
  `message_receive_v1` / `chat.updated_v1` 事件时 beat，WS 任务启动时初始 beat）。
- **WiFi 断连后 Telegram/Discord/QQ 恢复过慢** — `reconnect_adapter()` 对瞬态网络故障做完整
  stop + start（含鉴权 API 调用），WiFi 断连期间鉴权必然失败，导致 20 次后进入 30 分钟慢重试。
  修复：新增 `retry_transport()` trait 方法（仅重启后台传输，不鉴权）；健康监测器采用分级响应。
- **微信 `message_id` 解析失败** — iLink API v2 返回整数格式 `message_id`，但代码定义为
  `Option<String>`，serde 解析失败。修复：新增 `deserialize_flexible_id` 自定义反序列化器，
  兼容整数和字符串两种格式。

### Added

- **`PlatformAdapter::retry_transport()` trait 方法** — 纯传输重启（取消旧后台任务后直接启动新
  任务，跳过鉴权）。Telegram/Discord/飞书已实现。有内置重试循环的适配器（QQ/微信）使用默认
  `Ok(false)` 回退到完整重连。
- **健康监测器分级响应** — `run_health_check()` 采用两级重试：传输重试（5 次/30s，不鉴权）→
  完整重连（指数退避 5s→300s，含鉴权）→ 慢重试（20 次后 30min 间隔）。新增 `classify_error()`
  区分永久错误（401/403 鉴权失败，立即 Failed）和瞬态错误（网络超时、DNS 失败）。
- **管理 API `health` 字段** — `/api/v1/adapters` 和 `/api/v1/adapters/{platform}/status` 响应
  新增 `health` 字段（`"Healthy"` / `"Degraded"` / `"Down"`），区分"适配器在运行"和"消息流
  是否正常"。
- **管理后台健康状态展示** — 适配器卡片根据 `health` 字段显示不同徽章颜色：绿色 Healthy、
  黄色 Degraded、红色 Failed。传输异常时显示 "传输异常" 副标题。
- **心跳语义统一** — 所有适配器在错误重试路径中调用 `heartbeat.beat()`（Telegram polling loop、
  QQ gateway loop、微信 longpoll loop），告诉健康监测器"后台任务存活且正在重试"。心跳过期
  阈值统一为 120s（`DEFAULT_LIVENESS_THRESHOLD_MS`）。

### Changed

- **微信 iLink API 升级到 v2** — 统一 `channel_version: "2.2.0"`（与官方 openclaw-weixin SDK
  一致）。`getupdates` 请求新增 `base_info.channel_version` 字段。引入 `CHANNEL_VERSION` 常量。
- **微信长轮询容错增强** — 连续失败退出上限从 10 次提升到 30 次（约 15-20 分钟）。错误路径新增
  `heartbeat.beat()`。
- **飞书 WebSocket 任务简化** — 移除独立心跳定时器，心跳改为事件驱动。

### Cleanup

- **移除 `PendingConnection` 死代码** — struct 的两个字段（`platform`、`display_name`）从未被读取，
  HashMap key 已存储平台名。替换为 `HashSet<String>`，语义更清晰。
- **CLAUDE.md 新增约束** — `assets/` 目录中的图片即使未被代码引用也不算死文件（品牌素材）。

### Docs

- **CLAUDE.md 更新** — 新增 Health monitor、`retry_transport()`、Heartbeat 语义、WeChat iLink API
  四个 Key Pattern 条目。适配器表格标注 WeChat v2。新增 `assets/` 品牌素材保护规则。
- **平台能力文档更新** — `03 platform-capabilities.md` 断线自动重连章节重写，反映分级响应机制
  和事件驱动心跳。
- **用户指南更新** — WeChat 章节 iLink Bot 链接更新为官方 openclaw-weixin SDK。
- **架构文档更新** — 健康监控描述从简单"指数退避"更新为分级响应机制。

## [0.0.15] - 2026-07-10

### Added

- **API 路由层集成测试** — 新增 `tests/api_integration.rs`（24 个真实 HTTP 测试覆盖
  health、auth、适配器管理、消息收发/编辑/删除、batch-send、配置、系统信息、日志、
  API Key 管理端点）
- **微信凭据过期自动重启** — `poll_messages()` 检测 HTTP 401 凭据过期信号 →
  `PollOutcome::TokenExpired` → 清除磁盘凭据文件 → 健康监测自动重启 → `init()` 无法
  恢复凭据 → `connect()` 触发新 QR 扫码登录
- **飞书事件签名验证** — 支持从 `config.extra.verification_token`/`encrypt_key` 或
  `FEISHU_VERIFICATION_TOKEN`/`FEISHU_ENCRYPT_KEY` 环境变量读取验证配置；配置时启用
  真实 HMAC 验证，未配置时保持 WebSocket OAuth 鉴权兼容
- **Discord guild name cache** — 从 `GuildCreate`/`GuildUpdate` 事件缓存 guild 名称，
  填充入站消息 `chat_name` 字段（DM 使用 `author.name`）
- **Discord API 429 Retry-After 自动重试** — `api_call` 方法最多重试一次 429，读取
  真实 `Retry-After` 头等待
- **Telegram media convert 测试** — 新增 8 个测试覆盖 photo/document/video/audio/
  voice/sticker/animation 及 caption fallback
- **AdapterManager health check 状态缓存** — 不可达适配器立即更新为 `Failed` 状态，
  不再显示陈旧的 `Connected`
- **WeChat HTTP 响应超时保护** — 为 `getuploadurl` 响应读取、CDN 错误响应读取和
  `download_media` 添加显式 `tokio::time::timeout` 保护

### Fixed

- **WeChat send API `ret=-2` 处理** — 补充为与 `ret=-14` 相同的 context_token 过期
  重试逻辑（剥离 token 重试一次），避免误判为真限流
- **Telegram 长轮询串行处理消息** — 改为 `Semaphore(5)` + `tokio::spawn` 并行处理
  入站消息，chat member update 保持串行（共享缓存）
- **QQ `send_media` 媒体解析逻辑去重** — 提取 `resolve_upload_media` 共享异步关联函数，
  消除 `send_c2c_media_upload_only`/`send_group_media_upload` 中约 40 行重复代码
- **飞书能力声明切换为 `capabilities!` 宏** — 消除 11 个冗余 `Capability` 结构体字面量
- **`SessionManager::update_source_fields` 写库优化** — 仅在至少一个富化字段变更时才
  持久化到 DB，避免高频场景下每次富化都写数据库
- **`messages_in` 计数器修复** — Telegram/Discord/Feishu 三个适配器的后台任务中正确
  递增 `messages_in`（`Arc<AtomicU64>` 传递）
- **WeChat 同步 I/O 修复** — `save_context_tokens` 和 `save_sync_buf` 改为
  `spawn_blocking` 异步写入
- **全量 Clippy warnings 清除** — 修复 collapsible_if、identical if blocks、unused
  imports、unused Result、too_many_arguments 等 lint 警告，`verify.sh` 8 步全通过

### Performance

- **EventBus 订阅零轮询化** — `subscribe_many` 从 100ms 固定间隔轮询改为
  `BroadcastStream` + `SelectAll`，零空闲 CPU 占用
- **飞书 `api_*` 方法合并** — 5 个独立 HTTP 请求方法合并为统一 `send_api_request`
- **Feishu token 管理合并** — 适配器实例和 WebSocket 后台任务的两套 token 缓存合并为
  共享 `FeishuTokenStore`

### Docs

- **各适配器验证文档全量标记更新** — Telegram/Discord/Feishu/QQ/WeChat 五份文档的测试
  状态和已验证功能清单更新至最新
- **性能评审报告已修复列表更新** — 记录 25+ 项已修复问题的验证日期
- **e2e-real.sh stdout 过滤** — `tail -f` 改为 `grep` 过滤，只显示 QR 码/API Key/
  连接状态/错误等关键行，减少终端刷屏

## [0.0.14] - 2026-07-09

### Fixed

- **Release workflow 改用 composite action 替代 git patch 做版本升级** — 原流程中 prepare-release
  用 `git diff HEAD` 生成 patch、下游 job 再 `git apply`，当 tag 指向的 commit 与 patch 上下文
  不一致时全部文件报 "patch does not apply"。改为每个下游 job 通过 `needs.prepare-release.outputs.version`
  获取版本号，使用统一 composite action（`.github/actions/apply-version-bump/`）运行 `sed` 更新
  Cargo.toml 和 insta snapshot。prepare-release 步骤已幂等化，重跑失败的 release 安全。
- **v0.0.13 发布失败 (#32)** — 同上原因，patch 无法应用到已包含版本升级的 tag。

## [0.0.13] - 2026-07-08

### Fixed

- **QQ 适配器 `fetch_gateway_url` 添加超时和错误日志** — QQ Gateway WebSocket 连接入口
  `fetch_gateway_url()` 未设 HTTP 超时，网络故障时会导致请求永久挂起。添加 15s 超时和连接
  失败时的详尽错误日志，便于排查 QSign 鉴权问题。

## [0.0.12] - 2026-07-08

### Performance

- **全链路性能优化 (P0–P3)** — 分阶段覆盖构建、数据流、存储、锁竞争和网络层：
  - **P0 构建优化** — `[profile.release]` 启用 `LTO=fat`、`codegen-units=1`、`strip`、`panic=abort`；
    引入 mimalloc 全局分配器降低内存分配开销；tokio features 从 `"full"` 缩小到最小必需集。
  - **P1 数据流重写** — EventBus 订阅从 `subscribe_many` + 100ms 轮询改为 `BroadcastStream` + `SelectAll`
    （零空闲 CPU、零延迟）；WebSocket 帧序列化从 `serde_json::json!()` 宏（中间
    `Value` 树）改为直接 `Serializer`；`InboundMessage.metadata` 从
    `Option<serde_json::Value>` 改为预序列化的 `Option<String>`。
  - **P1 存储修复** — PostgreSQL `store_messages` 从 N 次单条 INSERT 改为事务批量写入；
    SQLite/PostgreSQL 单行查询改用 `fetch_optional()` 避免 `Vec` 分配。
  - **P2 速率限制器重构** — 4 个独立限流器合并为 1 个共享桶池（1 个清理任务）；滑动窗口容量随配置动态调整；
    LRU 淘汰改为采样 20 条（原遍历 100K）。
  - **P2 指数退避+抖动** — 新增 `util::backoff_with_jitter()`（1s→2s→…→30s 上限，±25% 抖动）；
    Telegram/QQ/WeChat 三个适配器的固定 sleep 全部替换。
  - **P2 HTTP 客户端复用** — Telegram 轮询复用适配器 `reqwest::Client` 连接池；
    WeChat CDN 上传缓存为 `OnceLock`；Discord 429 读取真实 `Retry-After` 头。
  - **P3 锁竞争降低** — `AdapterManager` 读锁用于 `status_summary()`、缩短写锁区间、延迟加载配置；
    QQ `chat_types` 从 `std::sync::Mutex` 改为 `parking_lot::Mutex`（无中毒、更快的 async 锁）。
- **`InboundMessage.platform` 使用 `Cow<'static, str>`** — 适配器直接返回 `Cow::Borrowed("telegram"/...)`，
  零分配，`Clone` 仅指针+长度复制，`serde`/`sqlx` 兼容（涉及 10 个文件）。
- **SQLite 连接池分离** — 会话和消息使用独立连接池，降低读写竞争。
- **QQ Gateway RESUME 支持** — Gateway WebSocket 断线后通过 RESUME opcode 快速恢复会话，
  避免完整重连握手（`gateway.rs` +70/-20 行）。
- **WebSocket 事件广播去重** — 序列化一次，共享给所有 WS 客户端，消除 N 次重复序列化开销。
- **媒体大小限制** — Telegram/Discord/飞书/QQ 四适配器添加媒体文件大小上限校验。
- **健康检查退避** — AdapterManager 健康检查在非健康适配器上采用退避策略，减少空闲检查频率。
- **Retention 优化** — RetentionWorker 调整清理周期和批处理逻辑。

### Build

- **Release profile 去除调试符号** — `debug = false`，缩减二进制体积。

### Docs

- **README logo 更新** — 替换为新项目图标。

## [0.0.11] - 2026-07-08

### Fixed

- **QQ 适配器 rustls CryptoProvider 未初始化 panic** — QQ Gateway WebSocket 连接因 `rustls`
  `CryptoProvider` 未调用 `install_default()` 导致 TLS 握手时 panic。现已在 QQ 适配器
  `connect()` 中初始化 `aws-lc-rs` provider。
- **`QrCodeResponse` dead_code 警告** — 移除 WeChat 模块中未使用的 `errmsg` 字段。
- **文档与 CI 中已废弃 full feature 引用清除** — 将 `Makefile`、`verify.sh`、`.github/workflows/ci.yml`、
  `README.md`、`CONTRIBUTING.md` 中所有 `--features "full,..."` 替换为 `--features "default,..."`，
  因 `full` feature 已于 v0.0.7 移除（default 已包含全部 5 个适配器）。

### Changed

- **WeChat 适配器从 default features 中移除** — 不再默认启用（`d6d16e9`）。需要构建时
  通过 `--features adapter-wechat` 或 `--no-default-features --features adapter-wechat`
  显式启用，以保持默认构建一致性（WeChat 适配器依赖 iLink Bot API 运行环境）。
- **移除已废弃的 `WECHAT_BOT_TOKEN` 环境变量** — WeChat 适配器仅通过扫码登录，
  `WECHAT_BOT_TOKEN` 不再支持（`ebd4a26`）。添加 `qrcode` 依赖用于 QR 码生成。
- **文档全量更新** — 逐段检验并更新所有文档与代码实现保持一致（`6b90a62`）。
- **CI 改进** — `setup-rust` action 默认安装 protoc；清理 CI 工作流配置（`117c78b`）；
  Dockerfile 安装 protobuf-compiler 以支持 `larksuite-oapi-sdk-rs` 构建。

### Cleanup

- **`gateway.local.yaml` 模板修正** — 更新适配器配置示例以匹配当前代码。
- **无用代码、依赖和文件清理** — 移除 dead code、未使用依赖和遗留文件。

## [0.0.10] - 2026-07-07

### Fixed

- **WebSocket 频繁断开重连问题** — 修复 WebSocket 连接因多种原因异常断开导致的反复重连循环。
- **WebSocket 升级成功(101) 被管理后台误计为 err** — HTTP 101 Switching Protocols 是正常
  WebSocket 升级响应，不再计入错误计数。
- **dev API key 跨重启复用** — `dev_api_key` 改为懒创建并持久化存储，避免每次启动生成新 key。
- **`send_message` handler 添加 15s 超时** — 防止慢平台阻塞 API 请求处理。
- **Telegram 和 Discord 适配器 HTTP 客户端添加 15s 请求超时** — 防止外部 API 超时导致
  内部请求堆积。
- **CSP script-src 添加 `static.cloudflareinsights.com`** — 允许 Cloudflare Insights 脚本加载。

## [0.0.9] - 2026-07-07

### Fixed

- **管理后台 log tab 页面** — 修正日志标签页渲染错误。
- **管理后台按钮文字折行** — `white-space: nowrap` 防止窄窗口下文字换行。

## [0.0.8] - 2026-07-07

### Fixed

- **长期运行资源耗尽修复** — 全面审计并修复 8 项资源耗尽可能：
  - SQLite WAL 文件无限增长：新增后台 WAL checkpoint 任务，按 TTL 清理间隔运行 `PRAGMA wal_checkpoint(TRUNCATE)`
  - Webhook 分发无并发控制：新增 `Semaphore` 上限 16 并发，防止事件洪水压垮运行时
  - SessionBridge 每消息 spawn 两个任务：改为内联执行，消除无限制任务增长
  - SessionManager DashMap 内存堆积：新增 `prune_expired()` 方法，按 TTL 周期清理过期会话的内存残留
  - QQ `chat_types` 缓存：4 处插入点加 10,000 条上限，超限时自动清空
  - Telegram `admin_cache` 缓存：插入点加 5,000 条上限
  - Discord `guild_owner_cache` 缓存：2 处插入点加 5,000 条上限
  - 飞书 `role_cache` 30 秒 TTL 实际生效：缓存读取时检查 `Instant::elapsed()`，过期自动移除

## [0.0.7] - 2026-07-07

### Fixed

- **QQ 适配器 Group 媒体消息回归修复** — QQ v2 群聊端点 (`/v2/groups/{id}/messages`)
  不支持 `msg_type: 1` (image embed) 和 `msg_type: 2` (markdown，需要模板权限)。
  `dd5c1cf` (直接路由优化) 让已知 Group chat 跳过三级回退，直接命中群聊端点并发送
  `msg_type: 2`，导致 `40034011 "无效 markdown content"` 或
  `40034127 "无markdown模板权限"`。修复：新增 `send_group_media_upload()` 方法，
  通过文件上传 + `msg_type: 7` (media) 发送群聊媒体消息。新增 2 个回归测试。

### Changed

- **Default features now include all 5 adapters** (`bin/Cargo.toml`): `default = ["adapter-telegram", "adapter-discord", "adapter-feishu", "adapter-qq", "adapter-wechat"]`. Previously only Telegram was enabled by default. `cargo run` / `cargo build` now compiles all platform adapters. To build a subset, use `cargo build --no-default-features --features "adapter-telegram,adapter-discord"`.
- Documentation updated (`README.md`, `CONTRIBUTING.md`) and feature matrix corrected (`scripts/verify.sh`, `.github/workflows/ci.yml`) to reflect the new default feature set.

## [0.0.6] - 2026-06-28

### Changed

- Documentation overhaul: deleted 3 outdated historical docs (rust-implementation-plan.md,
  AUDIT_FIX_PLAN.md, api-capabilities-research.md). Merged api-capabilities-research.md
  into platform-capabilities.md. Simplified TEST_PLAN.md (removed verbose expected-result
  columns). Updated im-gateway-architecture.md with 14 categories of corrections to match
  actual implementation (API routes, CLI commands, plugin system, lifecycle states, etc.).
  Updated TODO.md and frontend-plan.md with current completion status.
  Build.rs automatically regenerates docs.html.

## [0.0.5] - 2026-06-27

### Fixed

- Admin dashboard adapter start/stop buttons now poll the adapter status
  endpoint until the state stabilises (Connected/Failed/Disconnected),
  showing immediate optimistic feedback ("启动中..." / "停止中...") instead
  of relying on a fixed 100 ms delay before re-rendering the full list.
- `GET /api/v1/config` now returns the actual runtime values for config fields
  that are overridden after YAML loading (admin password from env var, resolved
  storage path, defaulted connection string, unknown storage-type fallback).
  Oversight corrected by sinking runtime overrides into `ConfigManager`.
- `POST /api/v1/adapters/{platform}/start` now injects credentials from
  environment variables (same as `start_all()`), so adapters stopped via the
  admin dashboard can be restarted manually. Init failures also update the
  status cache to `Failed`, preventing the frontend from showing stale state.
  The admin panel's start/stop buttons now check the API response and show
  error alerts on failure.
- `easybot.sh install` no longer fails to find the binary on Raspberry Pi
  (musl-based systems where `file` reports Linux binary as "data").
- `gateway.local.yaml` adapter overrides are no longer silently ignored when
  placed under `adapters:` key (serde unknown-field deserialization fix).
- Default config directory now uses `~/.easybot` on macOS/Linux consistently,
  instead of falling back to the legacy `~/.config/easybot` path.

### Changed

- Pre-commit hook (`scripts/pre-commit`) now also runs `cargo clippy --all-targets -- -D warnings`, catching clippy issues before they reach the pre-push verification suite.

### Removed

- Release Drafter workflow (`release-drafter.yml`) and its config — unused, no downstream workflow consumes its draft releases. The v0.0.5 draft release on GitHub has been cleaned up.

## [0.0.4] - 2026-06-27

### Fixed

- `EASYBOT_ADMIN_PASSWORD` environment variable now correctly overrides the
  `admin_password` value from `gateway.yaml` at all config loading stages.
- Generated systemd service unit now sets the correct `User=` and `Group=`
  by detecting the current user and their primary group via `whoami` + `id -gn`.
- Stale GitHub release artifacts no longer accumulate; a cleanup step removes
  drafts from the same tag before publishing a new release.

### Changed

- Release workflow migrated to tag-driven trigger (`git tag v0.0.x && git push
  --tags`), replacing the previous workflow-dispatch + manual-version-input
  approach.
- `gateway.local.yaml` template expanded with all five adapter platform override
  examples and a clear comment that overrides must be under the `adapters:` key,
  not at the YAML root.

## [0.0.3] - 2026-06-27

### Changed

- **Linux builds switched to musl** for fully static binaries. Release artifacts for
  `x86_64` and `aarch64` Linux now use `*-unknown-linux-musl` targets via
  `cargo-zigbuild`. Solves `GLIBC_X.XX not found` errors on older Linux systems
  (e.g. Raspberry Pi) — binary runs on any Linux without glibc dependency.
- SQLite is now compiled from source (`sqlite-bundled`) for all targets, removing
  the runtime dependency on system `libsqlite3`.
- macOS builds now set `MACOSX_DEPLOYMENT_TARGET=10.15` (x86_64) and
  `MACOSX_DEPLOYMENT_TARGET=11.0` (aarch64) for better cross-version compatibility.
- CI now includes a `musl-check` job that verifies musl compilation and static
  linking on every push/PR.
- Docker release image now packages musl-static binaries (no functional change to
  the container runtime).

### Added

- Optional macOS code signing + notarization support in release workflow. When
  Apple Developer ID credentials are configured as GitHub Secrets, macOS binaries
  are automatically signed and notarized for Gatekeeper compatibility.
- `.cargo/config.toml` with musl build documentation for local development.

### Fixed

- Release workflow no longer creates Git tags on version bump; tags are now
  created only after successful binary builds, preventing orphaned version tags
  when a release fails mid-way.
- macOS CI failure caused by `pip3` PEP 668 externally-managed-environment error
  when installing `cargo-zigbuild` on macOS runners (only install for musl targets).
- Musl builds now use `--bin easybot` to avoid workspace cdylib (`mock-adapter`)
  incompatibility with `*-linux-musl` targets.

## [0.0.2] - 2026-06-26

### Added

- Web UI management pages: home page, API documentation browser, and admin dashboard
  with real-time system monitoring (CPU, memory, process count).
- Admin password-based authentication for the admin dashboard.
- Cross-platform service management: `easybot service install/uninstall/status/start/stop`
  commands with systemd (Linux), launchd (macOS), and auto-run script (Windows).
- `CARGO_NET_RETRY`, `CARGO_HTTP_TIMEOUT`, `CARGO_HTTP_MULTIPLEXING` env vars in Dockerfile
  for robust crate downloads during Docker builds (fixes HTTP/2 connection reset errors).

### Changed

- Enhanced health endpoint to include admin auth status and uptime info.
- Improved `build.rs` to automatically regenerate Swagger/OpenAPI docs.

### Fixed

- Docker build failure due to transient crates.io HTTP/2 connection resets
  ([run #122](https://github.com/EasyIndie/EasyBot/actions/runs/28235374371)).
- Health test snapshot updated for new version format.

## [0.0.1] - 2026-06-26

### Added

- Five platform IM adapters: Telegram, Discord, Feishu (飞书), QQ, WeChat (微信).
- REST API at `/api/v1/` with endpoints for health, adapters, messages, sessions,
  chats, config, WebSocket, Prometheus metrics, and Swagger UI.
- Event bus with WebSocket push and webhook delivery for real-time event streaming.
- API key authentication (Argon2 hashing), rate limiting, and config hot-reload.
- Plugin system with SDK, dynamic library loading, and plugin registry.
- Configuration: YAML + local overrides + env var substitution (`${VAR_NAME}`)
  + `.env` file loading.
- SQLite and PostgreSQL storage with session persistence and TTL retention.
- Prometheus metrics endpoint.
- Docker support with multi-arch images.

### Platform Capabilities

| Feature | Telegram | Discord | Feishu | QQ | WeChat |
|---------|----------|---------|--------|-----|--------|
| Send text | ✅ | ✅ | ✅ | ✅ | ✅ |
| Send media | ✅ | ✅ | ✅ | ✅ | ✅ |
| Send interactive | ✅ | ✅ | ✅ | ✅ | ❌ |
| Edit message | ✅ | ✅ | ✅ | ✅ | ❌ |
| Delete message | ✅ | ✅ | ✅ | ✅ | ❌ |
| List chats | ❌ | ✅ | ❌ | ✅ | ❌ |
| Inbound events | ✅ | ✅ | ✅ | ✅ | ✅ |
| Group/channel | ✅ | ✅ | ✅ | ✅ | ❌ |
