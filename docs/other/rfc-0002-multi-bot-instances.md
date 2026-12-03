# RFC-0002：同平台多机器人（Bot Instance）一等公民

> 状态：**已实现（Implemented）** ｜ 阶段 0 契约 + 阶段 1–8 全部落地
> 决策记录：D1 配置严格二选一（报错）、D2 取消环境变量自动检测 + 前端可视化 CRUD、D3 禁止 `bot_id = '*'`、D4 删除 `CONFIG_ROOT_OVERRIDE`、D5 `/adapters` 与 `/bots` 分页、D6 不做溢出落盘
> 关联：`docs/other/archive/rfc-out-of-process-plugins.md`（"一插件一进程，多账号留待后续"的正式演进）
> 影响面：core（config/adapter/session/storage/plugin）、api、5 个内置适配器、admin 前端、DB schema

---

## 1. 摘要

把「bot 实例」提升为一等公民：**`platform` 表示 transport 类型，`bot_id` 表示路由身份**。
会话、消息、事件、API target、授权、指标、插件数据目录全部以 `bot_id` 为准；`platform` 只用于选择适配器实现。

- 默认 bot 的 `bot_id == platform` → **单 bot 部署零 key 迁移**（key、target、DB 行、API 路径语义全部不变）。
- 同平台多 bot 只需增加配置条目，无需改代码。
- **bot 的唯一真值是配置文件** `{config_dir}/bots.yaml`：不做任何运行期环境变量自动检测；管理界面（Admin UI）通过 REST 直接创建/修改/启停 bot，写回该文件并**热生效**，用户无需手编配置。
- 一个插件可执行文件可被 spawn 为多个实例（进程隔离天然满足崩溃隔离）。

**非目标**：
- 不做进程内共享同一账号的多连接（平台侧本就禁止，如 Telegram 同 token 双 `getUpdates` → 409）。
- 不改插件签名/信任语义。
- 不做 WASM/沙箱隔离（仍按 `docs/18` 容器化兜底）。
- 不引入跨 bot 的消息聚合语义（例如"两个 bot 共享上下文"），显式不做。
- 不把 bot 存入数据库作为真值（M1 用 `bots.yaml`；DB 化留待多节点 HA 场景，见 §9）。
- 不恢复「设环境变量即自动启用」（D2）：环境变量只允许在 `bots.yaml` 内以 `${VAR}` 显式引用。

---

## 2. 问题与证据

### 2.1 现状：每个平台只能一个实例

| 层 | 位置 | 表现 |
|---|---|---|
| 配置 | `core/src/types/config.rs:30` | `adapters: HashMap<String, AdapterConfig>`，key = 平台名，重复 key 直接覆盖；`AdapterConfig`（`types/adapter.rs:156`）无 id 字段 |
| 工厂 | `adapter/registry.rs:21` | `factories: HashMap<String, RegistryEntry>`，`create(platform, config)` 无实例维度 |
| 实例表 | `adapter/manager.rs:29,48-67` | `adapters`/`pending_connections`/`statuses`/`configs`/`declared_configs`/`cursor_states`/`reconnect_info` 七张 map 全以平台名为 key |
| 去重 | `adapter/manager.rs:193` | `Adapter '<x>' is already running` |
| 凭据 | `adapter/manager.rs:725-760` | 按平台名映射固定环境变量（`TELEGRAM_BOT_TOKEN` 等），拿不到第二套 |
| 会话 | `types/session.rs:90`、`session/bridge.rs:78` | `key = platform:chatId[:threadId]`，同群两 bot 合并成一条会话 |
| 投递 | `api/src/routes/messages.rs:1252` | `parse_target("platform:chatId")`，无法指定实例 |
| 授权 | `auth/api_key/grants.rs:135-144` | `(subject, platform, chat_id, action)`，支持 `'*'` 通配 → 授权 `telegram` 自动覆盖第二个 bot（**越权**） |
| 指标 | `api/src/metrics.rs:87-105` | label 仅 `platform` → 两 bot 指标混算 |
| 微信状态 | `adapter-wechat/src/crypto.rs:153` + `:25` | `config_root()/wechat/{sync_buf.txt,context_tokens.json}` + `CONFIG_ROOT_OVERRIDE: OnceLock`：**全局固定路径**，两实例互相覆盖游标与凭据 |

### 2.2 结论

多 bot 不是「配置里多写一段」的问题：**归属判定（谁收到的、回给谁、谁被授权）当前全部退化为 platform 一个维度**，必须引入第二个维度，且需要一次性把所有 key 换掉，避免"部分改、部分漏"造成的隐性串扰。

---

## 3. 术语与不变量

| 术语 | 定义 |
|---|---|
| `platform` | transport 类型：`telegram` / `discord` / `feishu` / `qq` / `wechat` / 插件名。决定用哪个 factory。**静态，由 `PlatformAdapter::platform_name()` 返回** |
| `bot_id` | 路由身份：会话命名空间、target 前缀、授权粒度、指标 label、数据目录名。**动态，由配置给出** |
| 默认 bot | `id == platform` 的 bot（如 `telegram`）。仅影响命名与兼容语义，**不再是"自动推导"的结果**：bot 全部显式声明在 `bots.yaml` |

**不变量（实现与测试都必须逐条覆盖）**

| # | 不变量 |
|---|---|
| **I1** | 路由身份唯一：`bot_id` 全局唯一，所有寻址以它为准 |
| **I2** | 状态全隔离：游标、退避计数、健康状态、凭据、插件数据目录、适配器磁盘状态按 bot 隔离 |
| **I3** | 无进程级共享可写状态（禁止全局固定路径 / 单值 `OnceLock` / 同 key 覆盖） |
| **I4** | 出站必回到收件 bot：回复严格回到收到消息的实例，不按 platform 猜测 |
| **I5** | 单 bot 部署零 key 迁移：key / target / DB 行 / API 路径语义不变 |
| **I6** | **配置唯一真值**：bot 定义只存在于 `bots.yaml`；运行期不读凭据环境变量，不会因环境变量变化而隐式启停 |

---

## 4. 设计

### 4.1 配置规范（统一、精简、唯一真值）

**D1 + D2 决策**：bot 定义的唯一真值是单一文件 `{config_dir}/bots.yaml`（权限 0600，与 `.env` 同级），由 Admin UI 写入、也可手编。`gateway.yaml` 中的 `adapters:` 段**取消**。

```yaml
# {config_dir}/bots.yaml
version: 1
bots:
  - id: telegram                        # 路由身份；id == platform 即默认 bot
    platform: telegram                  # transport 类型，决定用哪个 factory
    enabled: true                       # 简化：bool（默认 true）
    token: ${TELEGRAM_BOT_TOKEN}        # 仅支持 ${VAR} 显式引用，不做自动检测
    dataDir: bots/telegram              # 实例级可写目录（相对配置根目录）

  - id: telegram-work
    platform: telegram
    token: ${TELEGRAM_WORK_TOKEN}
    dataDir: bots/telegram-work

  - id: wechat
    platform: wechat
    dataDir: bots/wechat
```

**规则**

| 项 | 规则 |
|---|---|
| 唯一真值 | 只有 `bots.yaml` 定义 bot。`gateway.yaml` 中出现 `adapters:` → **启动失败**（D1：拒绝二选一歧义），错误信息直接给出迁移命令 `easybot bots import` |
| 环境变量 | **不做任何运行期自动检测/自动注入**（D2）。仅支持 YAML 内 `${VAR}` 替换（已有能力）。`AdapterRegistry.credential_env_vars`、`auto_enable_without_credentials`、`AdapterManager::inject_credentials` 全部删除 |
| id 字符集 | `[A-Za-z0-9_-]{1,32}`（上限 = `messages.rs:32` 的 `MAX_PLATFORM_LENGTH`，因为 target 首段改由 bot_id 承担）；禁 `:`/空白/路径分隔符 |
| id 唯一性 | 全局唯一（含跨平台）；校验失败即拒绝加载并列出冲突项 |
| 同凭据 | 两个 bot 解析后 token 相同 → 加载失败（避免 TG 409 / Discord 双 identify） |
| `enabled` | 简化为 bool，默认 `true`；`false` 表示持久化但不启动（保留状态缓存，可一键启动）。旧的 `None`/三态写法仍可解析，等价于 `true` |
| dataDir | 相对配置根目录解析；缺省 `bots/{bot_id}`；用于微信凭据/游标、插件状态、未来缓存落盘 |
| 写入方式 | 先写 `bots.yaml.tmp`（0600）再 `rename`；保留 `version` 字段供未来 schema 升级；**不使用** YAML 注释保留那类脆弱写法（文件由程序全量生成，头注释固定） |
| 热更新 | bot 的增/删/改/启停支持**热生效**（§4.10）；`gateway.yaml` 其他配置仍需重启（`PUT /config` 仍返回 409） |
| 首次升级门槛 | 启动时若 `bots.yaml` 不存在且检测到旧 `adapters:` 或旧凭据环境变量 → **拒绝启动**，输出一条可复制的 `easybot bots import` 命令（与现有“schema 版不匹配就拒绝启动”的哲学一致） |
| Docker | 容器仍只挂卷 + 环境变量；首次启动需执行一次 `easybot bots import`（或 compose 的 init 步骤），此后以 `bots.yaml` 为准 |

### 4.2 两级身份字段语义

| 字段 | 语义 | 变更 |
|---|---|---|
| `PlatformAdapter::platform_name()` | transport 类型 | **不变**（conformance 契约不变） |
| `PlatformAdapter::set_instance(AdapterInstance)` | 宿主向适配器注入路由身份 + 数据目录（`{id, platform, data_dir}`） | 新增 trait 方法，**默认实现忽略**（不破坏现有适配器/测试）；manager 在 `registry.create()` 后、`init()` 前调用 |
| `AdapterConfig.id` | bot 实例 id（适配器据此填事件） | 新增 `String`（由 `BotConfig` 注入，不再有 `None` 回退到环境变量） |
| `AdapterConfig` | **不加字段**：身份通过 `set_instance()` 注入而非配置字段 | 避免 91 处结构体字面量改造（`rg 'AdapterConfig \{'`），实现成本从「全仓机械改」降为「5 个适配器各覆盖一次」 |
| `InboundMessage.platform` | transport 类型 | **不变** |
| `InboundMessage.bot_id` | 路由身份 | 新增 `Option<String>`，`#[serde(default)]`，`None` → 视为 `platform` |
| `InboundMessage.recipient` | 平台侧机器人 id（调试/审计） | **保持原样，不复用**（各适配器填法不一：telegram/feishu 填 `None`，discord/qq/wechat 填 id） |
| `SessionSource.bot_id` | 会话归属实例 | 新增，`#[serde(default)]` 兼容旧 `source_json` |
| `Session.platform` | 继续表示 transport 类型 | 不变 |
| `Session.key` | `{bot_id}:{chatId}[:{threadId}]` | 格式不变，**首段语义由 platform 变为 bot_id**（默认 bot 下二者相同） |

### 4.3 会话 key 与 target 格式（含被否决的设计）

**采用**：`key = {bot_id}:{chatId}[:{threadId}]`，`target = {bot_id}:{chatId}`。

**明确否决**：`{platform}:{bot_id}:{chatId}` —— 现有 key 第三段**已被 `thread_id` 占用**（`types/session.rs:94-99`）。追加一段会与线程会话产生不可判定的歧义（`telegram:123:456` 到底是线程还是 bot？），且 `API /sessions/{key}` 的 `split_once(':')` 解析（`routes/sessions.rs:253`）会静默错配。故 bot 身份只能"替换第一段命名空间"，不能"追加一段"。

**解析兼容**：`parse_target`（`messages.rs:1252`）结构不变，首段字符集/长度校验天然适配 bot_id；默认 bot 下 `telegram:123` 语义与今天完全一致。

**校验**：`Session::build_key` 的 `:` → `_` 兜底保留，但 bot_id 在配置层已禁止 `:`（不依赖兜底）。

### 4.4 存储 schema（v5）

`SCHEMA_VERSION: 4 → 5`（`storage/migration.rs:33`），追加 `Migration { version: 5, ... }`，**不修改已发行条目**。

```sql
-- V5_SQLITE
ALTER TABLE sessions  ADD COLUMN bot_id TEXT NOT NULL DEFAULT '';
ALTER TABLE messages  ADD COLUMN bot_id TEXT NOT NULL DEFAULT '';
ALTER TABLE outbound_deliveries ADD COLUMN bot_id TEXT NOT NULL DEFAULT '';
ALTER TABLE target_grants       ADD COLUMN bot_id TEXT NOT NULL DEFAULT '';

-- 回填：历史行都属于"默认 bot"
UPDATE sessions  SET bot_id = platform WHERE bot_id = '';
UPDATE messages  SET bot_id = platform WHERE bot_id = '';
UPDATE outbound_deliveries SET bot_id = platform WHERE bot_id = '';
UPDATE target_grants       SET bot_id = platform WHERE bot_id = '';

CREATE INDEX idx_sessions_bot   ON sessions(bot_id, updated_at DESC);
CREATE INDEX idx_messages_bot   ON messages(bot_id, chat_id, timestamp DESC);
CREATE INDEX idx_deliveries_bot ON outbound_deliveries(bot_id, chat_id, created_at);

-- target_grants：UNIQUE 约束从 (subject, platform, chat_id) 改为 (subject, bot_id, chat_id)。
-- SQLite 的 UNIQUE 由隐式 autoindex 承载，无法 DROP INDEX → 标准做法是重建表。
-- 该表无外键引用（无 FK 指向它），重建安全。
CREATE TABLE target_grants_v5 (
    id         TEXT PRIMARY KEY,
    subject_id TEXT NOT NULL,
    bot_id     TEXT NOT NULL,
    platform   TEXT NOT NULL,
    chat_id    TEXT NOT NULL,
    actions    TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    created_by TEXT NOT NULL,
    UNIQUE(subject_id, bot_id, chat_id)
);
INSERT INTO target_grants_v5(id,subject_id,bot_id,platform,chat_id,actions,created_at,created_by)
SELECT id,subject_id,bot_id,platform,chat_id,actions,created_at,created_by FROM target_grants;
DROP TABLE target_grants;
ALTER TABLE target_grants_v5 RENAME TO target_grants;
CREATE INDEX idx_target_grants_subject ON target_grants(subject_id);
CREATE INDEX idx_target_grants_bot     ON target_grants(subject_id, bot_id);
```

```sql
-- V5_POSTGRES
ALTER TABLE sessions  ADD COLUMN IF NOT EXISTS bot_id VARCHAR(32) NOT NULL DEFAULT '';
ALTER TABLE messages  ADD COLUMN IF NOT EXISTS bot_id VARCHAR(32) NOT NULL DEFAULT '';
ALTER TABLE outbound_deliveries ADD COLUMN IF NOT EXISTS bot_id VARCHAR(32) NOT NULL DEFAULT '';
ALTER TABLE target_grants       ADD COLUMN IF NOT EXISTS bot_id VARCHAR(32) NOT NULL DEFAULT '';
UPDATE sessions  SET bot_id = platform WHERE bot_id = '';
UPDATE messages  SET bot_id = platform WHERE bot_id = '';
UPDATE outbound_deliveries SET bot_id = platform WHERE bot_id = '';
UPDATE target_grants       SET bot_id = platform WHERE bot_id = '';
CREATE INDEX IF NOT EXISTS idx_sessions_bot ON sessions(bot_id, updated_at DESC);
CREATE INDEX IF NOT EXISTS idx_messages_bot ON messages(bot_id, chat_id, timestamp DESC);
ALTER TABLE target_grants DROP CONSTRAINT IF EXISTS target_grants_subject_id_platform_chat_id_key;
ALTER TABLE target_grants ADD CONSTRAINT target_grants_subject_bot_chat_key UNIQUE(subject_id, bot_id, chat_id);
```

**回滚**（`rollback_sqlite` / `rollback_postgres`）：删除新增索引与列为最小可行回滚（`ALTER TABLE ... DROP COLUMN bot_id`，SQLite ≥ 3.35 支持；sqlx 内置 SQLite 满足）。丢失的是"多 bot 归属"信息，回滚后系统退化为单 bot —— 与旧二进制行为一致。

**代码侧配套**

| 位置 | 变更 |
|---|---|
| `storage/sqlite.rs:290-360,426-470,496-580,807-850`、`storage/postgres.rs`（对应 ~30 处） | INSERT/SELECT/WHERE 增 `bot_id`；`ListFilter.platform` 保留（按类型过滤）并新增 `bot_id` 过滤 |
| `session/message_persister.rs:180,432`、`session/bridge.rs:149` | `StoredMessage` / `StoredSession` 构造带 `bot_id`（`None` → `platform`） |
| `storage/retention.rs` | TTL 删除不变（按时间），新增按 bot 的统计查询（可选） |

### 4.5 授权语义（安全）

- `target_grants` 增加 `bot_id`，授权判定改为 `bot_id`（`auth/api_key/grants.rs:135-144`）：`subject × bot_id × chat_id × action`。
- **默认 deny**：升级后老授权行的 `bot_id` 回填为 `platform`，因此「授权 `telegram`」不再自动覆盖 `telegram-work`。对单 bot 部署**无行为变化**。
- **`bot_id = '*'` 禁止（D3 已定）**：`create_target_grant` 拒绝 `bot_id = '*'`（也拒绝空串）；存量 `platform='*'` 行在迁移时**展开**为当前每个 bot 一行（事务内 + 审计留痕 + 迁移报告），不保留通配语义。`chat_id='*'` 保留（语义不同：chat 是同一凭据内的会话范围）。详见 §4.11。
- `routes/{messages,sessions,chats,ws}.rs` 的 `require_target_action` 调用改为传 `bot_id`。
- 审计资源名从 `adapter:{platform}` 改为 `adapter:{bot_id}`，事件里同时带 `platform`（可追溯类型）。

### 4.6 AdapterManager / AdapterRegistry

| 项 | 变更 |
|---|---|
| Registry | 仍按 **类型** 注册 factory；新增 `resolve_type(bot_id) -> Option<&'static str>`（由 `BotConfig` 提供 map）。**删除** `credential_env_vars` / `auto_enable_without_credentials` / `all_credential_env_vars` 及其 3 个访问器（D2） |
| Manager 七张 map | key 从 platform 改为 **bot_id**（`manager.rs:29,48-67`），`start(bot_id, config)` |
| 去重 | `Adapter '<bot_id>' is already running` |
| `pool`/`send_*`/`edit_*`/`delete_*`/`answer_callback_query`/`get_status`/`enrich_session`/`saved_config` | 形参 `platform: &str` → `bot_id: &str`（语义重命名，签名不变） |
| `cursor_states` | key = bot_id（**修掉两个 Telegram bot 共享 offset 的致命串扰**） |
| 健康监控 | 遍历 `configs`（现为 bot_id），`reconnect_state` 亦按 bot_id；重连改有界并发（见 §6.3） |
| `declared_configs` | **删除**：真值改为 `bots.yaml`（含 `enabled:false` 的条目），`plugin enable` 直接查配置而非反推（issue #226 的特殊处理随之消失） |
| 启动流程 | `start_all(bots: Vec<BotConfig>)` 遍历 **`bots.yaml`**（不再遍历 `registry.list_platforms()`）；`init()` 同步快、`connect()` 仍后台非阻塞。没有"注册了但未配置"的平台概念，issue #226 的 `declared_configs` 特例可随之删除 |

### 4.7 适配器契约变更（5 个内置 + SDK + 脚手架）

| 变更 | 位置 | 工作量 |
|---|---|---|
| `PlatformAdapter` 新增 `set_instance(&mut self, AdapterInstance)`（默认空实现）+ `AdapterInstance { id, platform, data_dir: PathBuf }` | `core/src/types/adapter.rs` | 小 |
| 入站事件填 `bot_id`：`InboundMessage { bot_id: Some(self.instance.id.clone()), .. }`（实例 id 由 `set_instance` 存入） | telegram/discord/feishu/qq/wechat 各自构造入站消息处 | 每处 1–3 行 |
| 微信磁盘状态参数化：`wechat_data_dir()` 由 `config_root()/wechat` 改为 `config.data_dir`；**彻底删除 `CONFIG_ROOT_OVERRIDE: OnceLock` 与 `set_config_root_override`**（D4），测试改用 `AdapterConfig.data_dir` / `--dir` 注入（`crypto.rs:25-66,153`） | `adapter-wechat/src/crypto.rs` + `lib.rs:835` | 中（唯一需要改内部状态布局的适配器） |
| conformance 新增断言 | `adapter-kit/src/conformance.rs` | 新增 2 条：`bot_id` 非空且无 `:`；`status_summary().bot_id == config.id` |

其余适配器**不需要**改投递/缓存逻辑：它们本来就是每实例一个对象，缓存天然隔离。

### 4.8 插件多实例（M2）

- **模型**：插件 = 一种 transport 类型；多实例 = **同一可执行文件 spawn N 个进程**（每 bot 一进程，崩溃隔离与今天一致）。
- `PluginManager.platforms: HashMap<String,String>`（插件名→平台名，`plugin/manager.rs:132`）→ `HashMap<String, Vec<BotInstance>>`。
- `PluginLoader` 的 `loaded` 表按 `(plugin, bot_id)` 索引；工厂返回的 `IpcPluginAdapter` 持有 `bot_id`。
- 协议新增**可选**字段（不 bump `PROTOCOL_VERSION`，旧插件忽略即可）：
  ```rust
  // InitParams
  pub instance: Option<InstanceInfo>,   // { id, platform, data_dir }
  ```
- 每 bot 进程的数据目录：`{config_dir}/bots/{bot_id}/plugin-data/{plugin}/`（替换现在共用的 `home`）。
- `plugin enable` 语义：启用该插件类型下**所有 enabled 的 bot**；`plugin disable` 停全部；任一失败回滚清单为 disabled（沿用现有语义）。
- M2 之前（M1 阶段）：插件**每种类型只允许一个实例**，检测到第二个直接报错 `plugin multi-instance not supported in this version`，**不允许静默串扰**。

### 4.9 对外契约（API / 事件 / 指标 / webhook）

| 面 | 变更 | 兼容性 |
|---|---|---|
| `GET /api/v1/adapters` | 每条增 `botId` + `platform`；新增 `?platform=` 过滤；**分页**（D5）：`?limit=`（默认 100，上限 500）+ `?offset=`，响应体新增 `total`/`limit`/`offset`（现为 `{adapters: [...]}` 对象，加字段兼容） | 加字段，兼容 |
| `GET/POST/PATCH/DELETE /api/v1/bots[/{id}]`（新） | bot 的配置与生命周期 CRUD，热生效；详见 §4.10 | 新增 |
| `GET /api/v1/bots` | 同样分页（`limit`/`offset`/`total`）（D5） | 新增 |
| `POST /adapters/{id}/start|stop`、`GET /adapters/{id}/status` | 路径参数语义改为 bot_id | **默认 bot 下 URL 不变**（`{id}` == platform） |
| `GET /api/v1/bots`（新） | 列出配置的 bot 及其实例状态 | 新增 |
| `POST /messages/send` | `target = "{botId}:{chatId}"`；请求体增可选 `botId` 字段（与 target 互斥，二者都有则校验一致） | 默认 bot 下不变 |
| `GET /messages`、`/sessions`、`/chats` | 增 `?bot=` 过滤；响应增 `botId` | 加字段，兼容 |
| WS 事件 | `message.inbound` 等载荷增 `botId`（与现有 `platform` 并存；注意 `ws.rs:172-178` 的 metadata 剥离逻辑旁边加白名单字段） | 加字段，兼容 |
| Prometheus | 新增 `bot` label；`platform` label 保留 | 新 label，老看板不破 |
| Webhook | 新增 `bots: [...]` 过滤（与 `platforms` 并存，AND 语义） | 新配置项，默认不启用 |
| OpenAPI | 上述字段 + 2 个快照（health、openapi）更新 | 需重生成 `snapshots/*.snap` |
| Admin 前端 | 新增「Bots」页（创建/编辑/删除/启停，详见 §4.10）；adapters 页按 bot 分组（平台 → 实例）；sessions/messages 页显示并可筛选 bot | `templates/js/{21,23,25,26}.js` + 新 `bots` 页脚本与 `admin_layout.html` |

### 4.10 Bot 管理 API 与热生效（D2 落地）

用户要求「从页面直接创建与配置、无需手编配置文件」，因此 bot 段必须**热生效**（区别于 `gateway.yaml` 其余部分的 409 语义）。

| 方法 | 路径 | 语义 |
|---|---|---|
| `GET` | `/api/v1/bots` | 分页列表：配置字段（凭据脱敏）+ 运行状态 + 健康 + 重连信息 |
| `POST` | `/api/v1/bots` | 创建：同步校验 → 写 `bots.yaml` → 注册 factory → `start()`；返回 202 + `status=Connecting` |
| `PATCH` | `/api/v1/bots/{id}` | 修改（token/extra/dataDir/enabled）；运行中则 stop→start；任一步失败**回滚文件与内存状态** |
| `DELETE` | `/api/v1/bots/{id}` | 停实例 → 从 yaml 移除；会话/消息按 TTL 保留（孤儿数据不级联删除，与插件卸载语义一致） |
| `POST` | `/api/v1/bots/{id}/start\|stop` | 实例启停；旧路径 `/adapters/{id}/start\|stop` 保留为别名（默认 bot 下二者等价） |
| `POST` | `/api/v1/bots/{id}/test` | 可选：仅验证凭据可连（不注册、不持久化） |

**不变量**

1. **凭据不回显**：读/写响应中 token 一律 `***`（复用 `routes/config.rs:146` 的递归脱敏）；`PATCH` 不传 token = 保持原值。
2. **原子写 + 回滚**：`bots.yaml.tmp`→`rename`（0600）；文件失败或 `start()` 失败 → 回滚文件与内存（复用插件 `enable/disable` 的回滚模式，`plugin/manager.rs:518-570`）。
3. **同步校验 / 异步连接**：格式、id 唯一、凭据重复、平台已注册 → 请求内 400；真实连通性由 `connect()` 后台完成，前端轮询 `/bots` 看状态（复用现有 `statuses`/`health`）。
4. **权限与审计**：新增 `bots:read` / `bots:write`；审计 `bot.created/updated/deleted/started/stopped`（含 id/platform，**不含** token）。
5. **并发**：`BotManager` 内部 Mutex 串行化 CRUD（与 `PluginManager` 一致）。
6. **多节点限制**：`bots.yaml` 是节点本地文件；共享 PG 的多节点必须保持各节点 bot 集一致（否则同一会话可能落在不同节点上）。M1 文档明确此限制，DB 化真值留 M3。

**前端「Bots」页**

- 列表：`id` / `platform` / 状态 / 健康 / 最近错误 / 启停开关；100+ 条时分页（D5）。
- 新建/编辑弹窗：`platform` 下拉（取 `registry.list_platforms()`）、`id`、`token`（密码框）、`dataDir`、`enabled`；保存后立即出现在列表并自动连接。
- 删除二次确认，提示「会话/消息按 TTL 保留」。
- 现有 adapters 页退化为只读状态视图，启停与 CRUD 统一到 Bots 页。

### 4.11 `target_grants.bot_id = '*'`：决策为禁止（D3）

**现状事实**

- 评估层两侧都支持通配：`platform = ?2 OR platform = '*'`、`chat_id = ?3 OR chat_id = '*'`（`auth/api_key/grants.rs:135-144`）。
- 管理 API 允许创建 `platform: "*"`（`routes/admin.rs` 的 `CreateTargetGrantRequest` 只校验长度与非空）。
- Admin UI 只按显式 `platform:chatId` 逐条创建，**无通配创建入口**；但读取时会因 `'*'` 显示为已授权（`templates/js/28-apikeys.js:71-72`）。
- **无任何测试覆盖通配 grant** → 属于"支持但未验证"的隐式能力。

**三方案对比**

| 维度 | A 允许 `*` | B 禁止 `*`（枚举） | C 禁止 `*` + 标签分组 |
|---|---|---|---|
| 新 bot 上线时的权限蔓延 | ❌ 静默扩大（租户 A 的 key 突然可操作租户 C 的新 bot） | ✅ 不会 | ✅ 不会（除非显式给新 bot 打 tag） |
| 单租户 30 bot 的配置成本 | 1 行 | 30 行（UI 批量勾选可一次完成） | 1 行（tag 授权） |
| 实现成本 | 0 | 0.2 人日（校验 + 存量展开） | 1.5–2 人日（yaml `tags` + 评估逻辑 + UI） |
| 误配置风险 | 高（一个 `*` 静默全通） | 低（必须点名） | 中（tag 分错会扩权） |
| 与现有 `chat_id='*'` 一致性 | 一致 | 不对称（需文档解释） | 一致 |
| 审计可读性 | 差 | 好 | 中 |

**存量数据影响（关键）**

- 若线上存在 `platform='*'` 行（API 可建、UI 不建、无测试），禁止方案需一次性**展开为当前所有 bot 各一行**（事务内 + 审计留痕 + 迁移报告列出被改写的行）。
- 不展开的后果：这些 key **静默失去权限** —— 比扩权安全，但可能造成业务中断（应避免）。
- `chat_id='*'` 不受影响，保留。

**决策：B（禁止 `*` + UI 批量授权），并预留 C**

1. 多租户下「新增资源自动获得旧 key 权限」是典型 wildcard 权限蔓延事故（不报错、只在泄露时暴露）；
2. 枚举的 UX 成本由 UI 批量勾选消除（一次性操作，`POST /target-grants` 支持 `bots: [..]` 数组一次提交）；
3. `bots.yaml` 预留 `tags: []` 字段 → 将来升级为 C 时**无存储迁移**；
4. 不对称是**有意**的：bot = 租户/凭据边界，chat = 同一凭据下的会话范围。须写进 `docs/06 privacy-and-data-rights.md` 与 OpenAPI 描述。

**M1 实现要点**

- `create_target_grant`：`bot_id` 必须非空且 ≠ `'*'`，否则 400；同时校验该 `bot_id` 确实存在于 `bots.yaml`（防拼写错误）。
- 变更：`CreateTargetGrantRequest` 由 `{platform, chat_id, actions}` 改为 `{botId, chatId, actions}`，并新增批量形式 `{botIds: [...], chatId, actions}`（UI 一次给多个 bot 授权）。
- 评估：`target_authorized(subject, bot_id, chat_id, action)` 仅精确匹配 `bot_id`（`chat_id` 仍支持 `'*'`）。
- 测试：`bot_id='*'` 被拒、非法 `bot_id` 被拒、跨 bot 不越权。

---

## 5. 兼容与迁移路径

| 场景 | 行为 |
|---|---|
| 老配置（`gateway.yaml` 的 `adapters:` 段 + 凭据环境变量） | 启动**拒绝**并提示执行 `easybot bots import`：从旧 `adapters:`/环境变量生成 `bots.yaml`（每平台一个 `id == platform` 的 bot，打印生成内容但不回显 token）；导入后可删除旧 `adapters:` 段 |
| 老 DB（schema 4） | 启动时自动迁移到 v5，`bot_id` 回填 = `platform`；`sessions.key` **不改写**（回填后与 key 首段天然一致） |
| 老 target（`telegram:123`） | 解析为 `bot_id=telegram` → 命中默认 bot |
| 老 API key 授权 | 回填为 `bot_id=platform`；单 bot 部署无变化；多 bot 部署默认不覆盖新实例（安全默认）；**存量 `platform='*'` 行按 §4.11 展开为每个 bot 一行**并输出迁移报告（D3） |
| 老 `source_json` 无 `bot_id` | `#[serde(default)]` → 视为 `platform` |
| 回滚到旧二进制 | `easybot rollback` 走 `rollback_*`；同时需把 `bots.yaml` 转回旧 `gateway.yaml` 的 `adapters:`（提供 `easybot bots export --legacy`），否则旧二进制看不到 bot |
| `bots.yaml` 权限过高（>0600）/ 为符号链接 | 启动拒绝（与 `*_FILE` 密钥文件的检查一致，`core/src/config/mod.rs:352+`） |
| `easybot update` | 启动版本锁定照旧（`main.rs` 校验 `DB.schema_version == SCHEMA_VERSION`）；插件兼容性预检增加"多实例声明"校验（M2） |

**迁移演练要求**：`v0.0.x（schema 4, 单 bot 真实数据 dump）→ v5 → 校验 sessions/messages 条数与 key 全等 → rollback → 条数全等`，脚本入 `scripts/`。

---

## 6. 性能评估

### 6.1 每 bot 固定开销（可线性叠加，量级很小）

| 资源 | 每 bot | 100 bot | 备注 |
|---|---|---|---|
| tokio 任务 | 2–4 | 200–400 | 长轮询/WS 循环 + 心跳 + 周期落盘 |
| 持久连接 | 1–2 | 100–200 | TG `POLL_TIMEOUT=30`、微信 `LONGPOLL_TIMEOUT=35`、Discord/飞书/QQ 各 1 WS |
| FD | 5–10 | 500–1000 | ⚠️ 默认 `ulimit -n 1024` 先撞墙 → 部署文档要求 `nofile ≥ 8192` |
| 常驻内存（空载） | 200–500KB | 20–50MB | 无压力 |
| 内存（缓存打满） | TG 5K / QQ 2×10K / 飞书 2×10K / Discord 5K 条目 | **300MB–1GB** | ⚠️ 缓存上限是最大变量，见 §6.3-#3 |
| 空闲 CPU | ≈0 | ≈0 | 健康检查 O(N)/30s（`bin/src/main.rs:830`） |
| 插件（M2） | 5–15MB/进程 | 0.5–1.5GB | ⚠️ 按进程计，需写入容量预算 |

**平台侧配额**：限流按 bot/token 计，多 bot 是**分摊**而非争抢，比"单 bot 扛所有租户"更安全。

### 6.2 容量预算

| bot 规模 | 要求 |
|---|---|
| ≤ 50 | 直接可用（仅调 `nofile`） |
| 100–200 | **必须**完成 §6.3 的 #1/#2/#3；入站 > ~1k msg/s 切 PostgreSQL |
| > 200 或高入站 | 多进程分组 + PG + EventBus 分片，或按租户容器化（每租户一容器，RFC-0001 的进程模型天然支持） |

### 6.3 共享资源点（按「先咬人」排序）

**#1 EventBus 单通道 256 + 丢弃语义（最先出问题）**

- 每种事件一个 `broadcast`，**所有 bot 共用**，容量 256（`core/src/bus/event_bus.rs:15`）；`Lagged` 时 `subscribe_many` 直接丢弃（`event_bus.rs:129-137`）→ 丢的是**消息历史**。
- persister 在消费循环里 **inline await DB 写**（`session/message_persister.rs:100-140`，`BATCH_SIZE=50`、`FLUSH_INTERVAL=1s`），写库期间不消费。
- 单 bot 偶发；多 bot 后入站速率是各 bot 之和，突发超 256 的概率与 bot 数成正比。

**#2 健康监控串行重连 = 恢复时间 O(N)**

- `run_health_check` 单任务顺序遍历（`adapter/manager.rs:870+`），每个 Down 依次 `reconnect_adapter`。
- 网络抖动致全部 Down：100 bot × 1–2s ≈ 100–200s 才恢复。

**#3 内存会话表无上限 + 启动全量加载**

- `SessionManager.sessions: DashMap` 无容量上限；`load_from_store()` 启动灌入**全部**会话（`session/manager.rs:44-58`）；session TTL 默认 365 天。
- 会话数 = bot 数 × 活跃聊天数（相乘），10 万会话 ≈ 100–200MB 常驻。

**#4 SQLite 单写者 × N 入站之和**：超阈值 → 堆积 → 反噬 #1。

**#5 插件 = 多进程**：内存与"每进程 6000 事件/min 上限"都按 N 计。

**#6 旁路放大**：metrics 基数 = bot 数；webhook 扇出 ×N（并发上限 16）；WS 事件量 ×N（每客户端 100ms 超时、丢 50 断连）；日志环 5000 条全局被 N 倍打散。

### 6.4 EventBus 解耦方案对比（#1 的修法）

| 选项 | 做法 | 优点 | 缺点 | 成本 |
|---|---|---|---|---|
| **A** 提容量 | `with_capacity(4096)` | 一行改动 | 只把问题推迟；内存 ×16；仍会丢 | 0.2d |
| **B** persister 自持队列 | persister 订阅后立即 `try_send` 进**有界队列**（mpsc 4096），独立任务做 `flush_batch`；队列满 → `dropped` 计数 + ERROR 日志（**不落盘**，D6） | 写库不再阻塞消费；背压可见 | 持续过载时仍会丢（但可观测），需处理顺序与重试 | 1–1.5d |
| **C** 按 bot 分片通道 | `EventBus` 支持 `message.inbound:{bot_id}` 分片 + 通配订阅 | 隔离最好，单 bot 突发不影响其它 | 订阅/派发复杂度与内存上升；WS/metrics 需通配 | 3–4d |

**建议**：M1 采用 **B（不落盘，D6）**：根因是"消费者阻塞生产者"，容量只是症状；同时把 `capacity` 提到 1024 作为第二道缓冲。持续过载时允许丢但**必须可观测**（`dropped` 指标 + ERROR 日志 + 告警），并在文档中写明 `> ~1k msg/s 请切 PostgreSQL`。C 留作 > 200 bot 的选项；溢出落盘已否决（磁盘写失败/权限/清理三份风险大于丢几条历史的代价）。

### 6.5 性能验收基准（进 CI 的轻量版）

| 基准 | 断言 |
|---|---|
| 冷启动 | 100 bot `start_all` < 2s；RSS 增量 < 100MB（不含插件进程） |
| 突发不丢 | 单 bot 注入 500 msg/s × 10s，`persister_dropped_total == 0`，DB 条数 == 注入条数 |
| 全 Down 恢复 | 100 bot 同时失效 → 全部恢复 < 15s（有界并发重连） |
| 内存上限 | 10 万会话加载后 RSS < 300MB，且 `prune_expired` 生效 |

新增指标：`persister_queue_depth`、`persister_dropped_total`、`reconnect_inflight`、`bot_sessions_total`。

---

## 7. 实施计划

| 阶段 | 内容 | 主要文件 | 人日 |
|---|---|---|---|
| **0（本文）** | 契约冻结：id 规则、key/target 语义、授权策略、迁移与回滚、性能基准、bot 管理 API 契约 | `docs/other/rfc-0002-multi-bot-instances.md` | 0.5 |
| **1** | Core 身份层 + 配置层重写：`bots.yaml` 加载/校验/原子写/脱敏/导入（**已完成**）、**删除环境变量自动检测**（`registry.credential_env_vars`/`auto_enable_without_credentials`/`inject_credentials`）、`easybot bots import/export`、`resolve_type`、manager 七张 map rekey、`PlatformAdapter::set_instance`、事件带 `bot_id` | `core/src/config/{bots,mod,home}.rs`、`adapter/{manager,reconnect,registry}.rs`、`types/{adapter,message,session}.rs`、`session/bridge.rs`、`bin/src/main.rs` | 4 |
| **2** | 存储 v5 迁移（SQLite+PG+回滚+回填）、查询改造、retention、迁移演练脚本 | `storage/{migration,sqlite,postgres,retention}.rs`、`session/message_persister.rs`、`scripts/` | 2 |
| **3** | 适配器落地：5 个适配器填 `bot_id`；微信 `data_dir` 参数化 + **删除 `CONFIG_ROOT_OVERRIDE`**（D4）；conformance 新增 2 条断言 | `adapter-*/src/lib.rs`、`adapter-wechat/src/{crypto,lib}.rs`、`adapter-kit/src/conformance.rs` | 2 |
| **4** | 性能配套：EventBus/persister 解耦（选 B，**不落盘**，D6）、有界并发重连、会话/缓存内存上限、指标补齐、4 个基准 | `bus/event_bus.rs`、`session/{message_persister,manager}.rs`、`adapter/manager.rs`、`api/src/metrics.rs`、`tests/` | 3 |
| **5** | API 层：`/bots` CRUD + 热生效/回滚 + 分页（D5）、`/adapters` 分页与字段、过滤、WS、metrics label、webhook `bots:`、OpenAPI + 2 快照、授权走 `bot_id` | `api/src/routes/{bots,adapters,messages,sessions,chats,ws,admin}.rs`、`api/src/{metrics,server,openapi}.rs`、`core/src/webhook/mod.rs`、`auth/api_key/grants.rs` | 3 |
| **6** | Admin 前端：「Bots」页（列表/新建/编辑/删除/启停/分页/密码框）、adapters 页分组且只读、sessions/messages 筛选、overview 统计 | `templates/js/{21,23,25,26}.js` + 新 bots 脚本 + `admin_layout.html` | 3.5 |
| **7** | 插件多实例（M2）：按实例 spawn、`InitParams.instance`、per-bot 数据目录、`plugin enable` 语义、失败回滚 | `core/src/plugin/{loader,manager,ipc}.rs`、`plugin-protocol/lifecycle.rs`、`plugin-sdk` | 2 |
| **8** | 文档与发布：`gateway.yaml` 删 `adapters:`、`docs/01/03/16`、README/CLAUDE、Docker compose（首次 `bots import`）、升级指南、CHANGELOG | 全局 | 2 |
| **合计** | | ~70–85 文件、~4k 行 | **21–24.5 人日**（中位 22） |

### 里程碑

- **M1（阶段 0–6，约 16.5–18 人日）**：内置适配器多 bot 完整可用 + **页面上 CRUD 并即建即用** + 隔离与性能可验证 + 单 bot 零 key 迁移。**本需求的真交付点。**
- **M2（阶段 7–8，约 3.5–4.5 人日）**：插件多实例 + 文档发布。M1 期间插件类型限一个实例，显式报错。

---

## 8. 验收矩阵

**隔离性**

| 场景 | 断言 |
|---|---|
| 同平台两 bot 同群 | 会话 2 条；`session_key`/`bot_id` 不互串；回复分别回到原 bot |
| 两 Telegram bot 重启 | 各自 offset 独立恢复，不重复/不漏（`cursor_states[bot_id]`） |
| 两微信实例 | `sync_buf`/`context_tokens`/凭据文件路径不同，互不覆盖 |
| 两 bot 相同凭据 | 启动失败并给出明确错误 |
| API key 只授权 `botA` | 发 `botB` 403；`GET /sessions` 不泄露 botB |
| 停 `botA` | `botB` 健康监控、退避、指标不受影响 |
| id 冲突 / 含 `:` / 超 32 字符 | 配置校验失败，错误信息指明字段与冲突项 |
| 指标 | `bot` label 可区分，`platform` label 仍在 |
| 配置严格性 | `gateway.yaml` 同时出现 `adapters:` → **启动失败**；`bots.yaml` 缺失且存在旧配置 → 启动失败并提示导入命令 |
| 环境变量不自动启用 | 只设 `TELEGRAM_BOT_TOKEN` 而不写入 `bots.yaml` → **不启动任何 bot**（与 D2 一致，有明确提示） |
| 页面即建即用 | `POST /bots` → 202 → 轮询到 `Connected`；`PATCH` 换 token → 先停后起；`DELETE` → 实例消失且会话保留 |
| CRUD 回滚 | 写入 yaml 失败 / start 失败 → 文件与内存状态均回滚到操作前 |
| 凭据不回显 | `GET /bots`、`GET /adapters`、日志、审计事件均无 token 明文 |
| 分页 | `GET /bots?limit=10&offset=20` 返回 `total/limit/offset` 且条目正确；`limit > 500` → 400 |

**性能**：见 §6.5 四项基准。

**迁移**：老库 v4（单 bot 真实数据）→ v5 → 条数/key 全等 → rollback → 条数全等。

---

## 9. 风险与开放问题

| 风险 | 缓解 |
|---|---|
| manager rekey 面广（7 张 map + reconnect/health 路径），易漏改 | 以 `platform` 命名做全仓 `rg` 检查清单；`bot_id` 与 `platform` 同时出现在日志 span 中便于验证；集成测试按 bot 断言 |
| `platform` 字段语义在 API/DB/代码三处不一致的残留 | 字段命名硬性约定：路由用 `botId`/`bot_id`，类型用 `platform`；OpenAPI 描述显式写明 |
| 迁移 SQLite 重建 `target_grants` 失败 | 迁移在事务内；CI 用真实 dump 演练；rollback 单测 |
| 前端显示密度（100+ bot）| adapters/Bots 页分页（D5）+ 平台折叠分组 |
| `bots.yaml` 为节点本地真值，共享 PG 的多节点可能 bot 集不一致 | M1 文档明确限制；启动时可选（后续）校号比对；真值 DB 化列入 M3 |
| 拒绝启动门槛造成升级“卡住” | 错误信息必须直接可复制执行（`easybot bots import`）；提供 `--dry-run` 预览；CHANGELOG 升级说明置顶 |

**决策记录**

| # | 决策 | 落地影响 |
|---|---|---|
| D1 | `bots.yaml` 与 `gateway.yaml` 的 `adapters:` **共存即报错**（统一、精简配置） | 删除兼容推导路径；新增迁移门槛与 `bots import/export` |
| D2 | **取消所有环境变量自动检测**；bot 由配置文件维护，并由 Admin UI 进行 CRUD（页面即建即用） | 删 `credential_env_vars`/`inject_credentials`/`auto_enable_without_credentials`；新增 `BotManager` + `/bots` CRUD + 前端 Bots 页（§4.10） |
| D3 | **禁止 `bot_id = '*'`**（+ UI 批量授权）；`chat_id='*'` 保留 | `create_target_grant` 校验 + 评估仅精确匹配；存量通配行迁移时展开 |
| D4 | M1 中**彻底删除** 微信 `CONFIG_ROOT_OVERRIDE` | 测试改用 `AdapterConfig.data_dir`/`--dir` 注入 |
| D5 | `GET /adapters`（与 `/bots`）**必须分页** | `limit`（默认 100，上限 500）/`offset`/`total`；响应仍为对象，加字段兼容 |
| D6 | M1 **不引入** `data/persist-overflow.jsonl` | 过载时允许丢，但必须可观测（`dropped` 指标 + ERROR 日志 + 告警） |

**遗留待定（以下三项拍板）**

1. `easybot bots import` 是否允许在首个启动无参数引导模式下自动执行一次（当前设计：**不自动**，仅提示命令）。
2. 新权限名：`bots:read` / `bots:write`（备选：复用 `adapters:read` + 新增 `adapters:write`）。
3. `bots.yaml` 中 token 是否需要静态加密（当前设计：明文 + 文件 0600 + 脱敏回显，与现有 `.env` 一致；加密需引入主密钥管理，列入 M3）。

---

## 11. 实施结果（与计划的差异）

| 计划 | 实际 |
|---|---|
| 阶段 4 EventBus 解耦 | 按 D6 **不落盘**：有界队列 4096 + `persister_dropped_total`/`persister_queue_depth`；容量 256→1024 |
| 阶段 4 有界并发重连 | `buffer_unordered(8)` + `reconnect_inflight` 指标；状态迁移仍串行应用 |
| 阶段 4 内存上限 | `storage.maxSessions`（最旧优先，仅内存淘汰） |
| 阶段 7 插件多实例 | 工厂不再 `init()`（改由 manager 在 `set_instance` 后调用），因此每个 bot 拿到自己的 `instance`；协议 v1 加**可选** `InitParams.instance`，不 bump 版本 |
| 阶段 5 权限命名 | 复用 `AdaptersRead` / `AdaptersManage`（未新增 `bots:*`） |
| `bots.yaml` 首启自动导入 | 仍为**显式** `easybot bots import`（拒绝启动时给出可复制命令） |
| `bots.yaml` token 静态加密 | 未做（明文 + 0600 + 回显脱敏，与 `.env` 一致；留待 M3） |
| 多节点共享 PG 的 bot 集一致性 | 未解决（`bots.yaml` 为节点本地真值；启动时无跨节点校验） |

## 10. 已否决方案

| 方案 | 否决理由 |
|---|---|
| **platform 当命名空间**（配置写 `telegram-work`） | 类型与身份混为一个字段；`?platform=` 语义分裂；插件 handshake、授权、指标全部要打补丁；换平台类型要复制适配器。短期省 2 天，长期每次改动都要重新二分"这是类型还是身份" |
| **key 追加第三段 `platform:botId:chatId`** | 与 `thread_id` 占位冲突（`types/session.rs:94-99`），`split_once(':')` 解析错配，产生难查的跨线程串会话 |
| **复用 `InboundMessage.recipient`** | 它已被适配器填成平台侧机器人 id，语义冲突且各平台填法不一致 |
| **只做多进程（每 bot 一实例）** | 无法提供跨 bot 的会话/统计/授权统一视图；运维成本随 bot 数线性增长。保留为**强租户隔离的可选部署形态**，不作主方案 |
| **环境变量自动检测 + 配置双重真值**（旧行为） | 两套真值必然漂移：Docker 里设了变量但配置文件改了 `enabled`，实际行为靠隐式优先级决定，排障靠猜（D2 已否决） |
| **UI 直接改写 `gateway.yaml`** | 会破坏用户手写的注释/顺序；且无法区分“哪个段可热改”。故 bot 独立成 `bots.yaml`，由程序全量生成 |
| **M1 将 bot 真值放入数据库** | 多一个 schema 维度 + 凭据加密问题；且不解决 HA（会话仍按节点落库）。留到 M3 与多节点部署一并解决 |
