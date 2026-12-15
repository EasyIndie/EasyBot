# EasyBot 插件快速上手（15 分钟教程）

> 从零写一个 EasyBot 适配器插件：脚手架 → 接一个平台 HTTP API → 本地运行 → 测试 → 发布。
> 全程不需要 clone EasyBot 主仓。
>
> 对照示例：官方入门样例 [`EasyIndie/easybot-hello-adapter`](https://github.com/EasyIndie/easybot-hello-adapter)
> （独立仓库，含完整插件开发指南）是本节教程的产物。
> 完整参考见 [`docs/16 plugin-guide.md`](16%20plugin-guide.md)，方法论见 [`docs/17 plugin-methodology.md`](17%20plugin-methodology.md)。

> **术语**：插件在代码与本文里被称为「**适配器插件**」—— 因为它在宿主里实现的是
> `PlatformAdapter` trait。对使用者而言，一个插件提供的是一个新的「**平台**」，装好后
> 就能在管理后台「Bots」页把它当成平台来创建 bot 实例。

## 装好之后怎么测（以 hello 样例为例）

官方入门样例 `easybot-hello-adapter` 是**echo 适配器**：不需要任何凭据，加载即
`Connected`，`send()` 打印一行插件日志、返回合成 `message_id`
（`<platform>-<chatId>`），并额外发布一个**演示用**的 `message.inbound` 事件。

一键冒烟（13 项断言，覆盖加载 → 建实例 → 连接 → 发送 → 落库 → 地址提示 → 启停 → 删除）：

```bash
bash scripts/testenv.sh start        # 或对生产实例执行
bash scripts/test-hello-plugin.sh    # EASYBOT_URL / EASYBOT_ADMIN_PASSWORD 可覆盖
```

手工三步（对照理解每一步在验什么）：

```bash
KEY=$(curl -sS -X POST http://127.0.0.1:18080/admin/login \
  -H 'Content-Type: application/json' -d '{"password":"test-pass"}' \
  | sed -n 's/.*"key":"\([^"]*\)".*/\1/p')

# 1) 平台已注册（插件加载成功；plugin 字段说明来源插件）
curl -sS http://127.0.0.1:18080/api/v1/bots/platforms -H "Authorization: Bearer $KEY"

# 2) 建实例（无需凭据；bot id 是路由身份）
curl -sS -X POST http://127.0.0.1:18080/api/v1/bots -H "Authorization: Bearer $KEY" \
  -H 'Content-Type: application/json' \
  -d '{"id":"hello","platform":"easybot-hello-adapter","enabled":true}'

# 3) 发消息：target 首段是 **bot id**（不是平台名）
curl -sS -X POST http://127.0.0.1:18080/api/v1/messages/send -H "Authorization: Bearer $KEY" \
  -H 'Content-Type: application/json' \
  -d '{"target":"hello:any-chat","text":"ping"}'
# → {"id":"easybot-hello-adapter-any-chat", ...}；宿主日志出现
#   [easybot-hello-adapter] send chat_id=any-chat text=ping
```

**可验证 / 不可验证的边界**：

| 维度 | hello 样例 | 说明 |
|---|---|---|
| 加载、握手、能力声明 | ✅ | `handshake` 返回 `capabilities: ["Text","Interactive"]` |
| 生命周期（连接/停用/重连） | ✅ | Bots 页状态徽章或 `GET /bots` |
| 出站发送 | ✅ | 合成 `message_id` + 插件 stderr 日志 |
| 落库（出站历史） | ✅ | `GET /messages` 能看到这条 Assistant 消息 |
| 入站（会话 + 消息历史） | ❌ 仅演示 | 事件 payload 是简化版 `{chat_id,text}`，不满足 `InboundMessage` 契约 → 宿主忽略（首条打一次 WARN）。按 [`docs/16`「事件契约」](16%20plugin-guide.md#事件契约messageinbound-的-payload) 发完整结构即可落库 |

> 想快速验证入站链路而不写插件：把样例的 `send()` 改成 `serde_json::to_value(&inbound)`
> 再 `publish`，或用 `easybot-plugin-sdk` 的 `PluginTestHost` 在单测里断言（样例仓库
> `cargo test` 就是这么做的，完全离线）。


## 什么是插件

EasyBot 通过**进程外插件**加载第三方 IM 适配器：插件编译成**独立可执行文件**，宿主把它作为子进程启动，双方用 stdin/stdout JSON 协议通信。插件作者只需依赖 `easybot-plugin-sdk` crate、实现 `PlatformAdapter` trait、在 `src/main.rs` 调用一次 `run_plugin!`，即可为 EasyBot 添加新的 IM 平台支持——不改主仓、不 fork。

```
plugins/<name>/
├── plugin.yaml          # 清单（name / sdk_version / author）
└── <name>               # 编译产物（插件可执行文件；Windows 为 <name>.exe）
```

**前提**：安装了已编译好 `plugin-system` 特性的 `easybot`（`easybot --help` 里能看到 `plugin` 子命令）；本地有 Rust 工具链（`rustc --version` ≥ 1.94）。

---

## 第 1 步：脚手架（1 分钟）

```bash
easybot plugin new my-adapter
cd my-adapter
```

生成一个**独立可构建**的工程：

```
my-adapter/
├── Cargo.toml                  # bin（进程外插件）+ SDK git tag 依赖（tag 按当前 EasyBot 版本生成）
├── .cargo/config.toml          # 说明 [patch] 属于 Cargo.toml（本地联调用）
├── src/lib.rs                  # 完整 PlatformAdapter 骨架（TODO 占位）
├── src/main.rs                 # 进程入口：run_plugin!
├── plugin.yaml                 # 清单（name / display_name / sdk_version / author）
├── tests/unit.rs               # 单元测试：身份 / 能力 / 状态
├── tests/host_test.rs          # PluginTestHost 集成测试（离线）
├── tests/conformance.rs        # 共享契约测试（adapter-kit::conformance；发布门禁）
├── targets.json                # 平台矩阵单一真值（默认 6 个 target，可删条目裁剪）
├── README.md
├── .gitignore
├── LICENSE                     # MIT（占位，按需替换）
└── .github/workflows/
    └── plugin-publish.yml      # 发布者 CI 模板（copy 即用）
```

常用选项：`--target-dir <dir>` 指定父目录（默认当前目录）、`--author <name>` 署名（写入 plugin.yaml / LICENSE）。

> **要点**：`Cargo.toml` 的 SDK 依赖是 `git` + `tag`：
> ```toml
> easybot-plugin-sdk = { git = "https://github.com/EasyIndie/EasyBot.git", tag = "v0.0.57", package = "easybot-plugin-sdk", features = ["testing"] }
> ```
> 构建时自动拉取主仓为依赖，**不需要本地有 EasyBot**。首次拉取后由 cargo 缓存，之后只重编插件 crate，秒级迭代。
>
> 脚手架 `plugin new` 不依赖市场/宿主状态，`--dir` 指定配置目录对它没有影响。

---

## 第 2 步：先跑起来（2 分钟）

```bash
cargo build --release
cargo test
```

- `cargo build --release` 产物：`target/release/my-adapter`（Linux/macOS）/ `my-adapter.exe`（Windows）。
- `cargo test` 跑三类测试：`tests/unit.rs`（纯逻辑）+ `tests/host_test.rs`（内存宿主 `PluginTestHost` 模拟 `attach → init → connect → send → 事件流`）+ `tests/conformance.rs`（`easybot-adapter-kit::conformance` 共享契约断言，**发布门禁**）；全部**无需启动真实网关**。

> `tests/conformance.rs` 会检查 `init` 前 `runtime_config().enabled == false`、`status_summary().health == Some(Down)`、init 幂等、disconnect 幂等、`retry_transport` 安全等；单独跑：`cargo test --test conformance`。

此时生成的骨架 `send()` 会把收到的文本回显为 `message.inbound` 事件——这就是一个能编译、能测、能装入宿主的「最小适配器」。

---

## 第 3 步：接一个平台 HTTP API（5 分钟）

以最常见的「发送文本 + 轮询收消息」为例。打开 `src/lib.rs`，在 `HelloAdapter` 上加入 HTTP client 与 token 字段：

```rust
pub struct MyAdapter {
    state: AdapterState,
    event_bus: Option<Arc<EventBus>>,
    token: Option<String>,
    base_url: String,
    client: reqwest::Client,
}
```

`init()` 读取配置（凭据来自 `gateway.yaml` 的 `adapters.<name>` 段或适配器 env）：

```rust
async fn init(&mut self, config: AdapterConfig) -> Result<InitResult, GatewayError> {
    self.token = config.token.clone();
    if self.token.is_none() {
        return Ok(InitResult {
            ok: false,
            error: Some("my-adapter token required".into()),
        });
    }
    self.base_url = config.base_url.unwrap_or_else(|| "https://api.example.com".into());
    self.state = AdapterState::Starting;
    Ok(InitResult { ok: true, error: None })
}
```

`send()` 调用平台发送 API。**网络层失败必须用 `GatewayError::Transient` 包裹**（否则健康监测可能把瞬态网络错误误判为永久停用）：

```rust
async fn send(&self, params: SendTextParams) -> Result<SendResult, GatewayError> {
    let resp = self.client.post(format!("{}/send", self.base_url))
        .bearer_auth(self.token.as_deref().unwrap_or(""))
        .json(&serde_json::json!({ "chat_id": params.chat_id, "text": params.message.text }))
        .send().await
        .map_err(|e| GatewayError::Transient(e.to_string()))?;   // 网络失败 → Transient
    if !resp.status().is_success() {
        return Err(GatewayError::SendError(format!("platform returned {}", resp.status())));
    }
    Ok(SendResult::ok(format!("{}-{}", self.platform_name(), params.chat_id)))
}
```

收消息有两种模式（详见 guide）：

- **事件推送**：平台推 WebSocket / webhook → 在 `set_event_bus` 保存的 `EventBus` 上 `publish` `message.inbound` 事件。
- **长轮询**：`connect()` 里 `tokio::spawn` 一个轮询任务，每轮把新消息 publish 成事件。

> 后台轮询任务用 `tokio::spawn` 时**必须带并发上限**（`Semaphore` 或 `JoinSet`）——见 methodology「并发上限」。

---

## 第 4 步：本地运行（2 分钟）

把产物装入宿主 plugins 目录（dev 环境自动加载）：

```bash
mkdir -p ~/.easybot/plugins/my-adapter
cp target/release/my-adapter ~/.easybot/plugins/my-adapter/     # Windows: my-adapter.exe
cp plugin.yaml ~/.easybot/plugins/my-adapter/
```

在宿主里为它创建一个 **bot 实例**（唯一真值 `bots.yaml`；管理后台「Bots」页或 CLI 均可）：

```bash
easybot bots add --id my-bot --platform my-adapter \
  --token-file ~/.easybot/secrets/my-adapter.token   # 凭据：tokenFile（0600）或 token 字段
```

> 旧版的 `gateway.yaml` `adapters:` 段已取消（RFC-0002）；出现该段宿主会拒绝启动，升级用 `easybot bots import`。

启动宿主并观察：

```bash
easybot --debug                       # 打开 debug 日志
# 看到类似：Loaded plugin 'my-adapter' (My Adapter) from .../plugins/my-adapter
easybot plugin list                   # 查看加载状态
easybot plugin inspect my-adapter     # 清单 / 签名状态 / 加载错误
```

调试期把 `MY_PLATFORM_TOKEN` 写进 `~/.easybot/.env`（chmod 600）即可。**永远不要**把真实凭据写进 `plugin.yaml` 或提交到 git。

> **生产模式**：`--production`（或 `EASYBOT_ENV=production`）会做签名扫描——手放的未签名插件会被拒绝。要解锁生产动态插件，走 `easybot plugin install`（签名校验）；确要信任未签名插件，设 `plugins.allowUntrusted: true`（见 18 plugin-security.md）。

---

## 第 5 步：发布（3 分钟）

发布走 `plugin-publish.yml`（脚手架已生成）：**conformance 契约门禁** → 交叉编译 6 个 target（矩阵与 `targets.json` 对齐；删 `matrix.include` 条目即可裁剪平台）→ 4 个原生 runner 的 **native smoke** → gitleaks 扫描 → ed25519 签名 → 组装 `easybot-plugin.json` → 产出全平台离线 Bundle（`{name}-{version}-bundle.zip`）→ GitHub Releases：

```bash
# 1. 生成发布者密钥对（私钥只存 GitHub Actions secret）
easybot-plugin-sign gen-keypair
#    输出 PUBLIC_KEY 行 → 通过 PR 提交给 EasyBot 官方登记 trustedPublishers（maintainer 审核）

# 2. 私钥存进插件仓库 Actions secret：PUBLISHER_PRIVATE_KEY
# 3. 按需改 .github/workflows/plugin-publish.yml 顶部的 env（CHANNEL / EASYBOT_REQUIRES / ...）

# 4. 打 tag 推送，CI 自动交叉编译 + 签名 + 发布
git tag v0.1.0
git push origin v0.1.0
```

用户侧安装：

```bash
easybot plugin install my-adapter            # 首次装第三方发布者需确认信任
easybot plugin install EasyIndie/my-adapter    # 支持 publisher/name 限定（发布者为 GitHub 组织/用户）
easybot plugin check-update                  # 刷新更新缓存并列出可更新插件（也可 POST /api/v1/plugins/check-update）
easybot plugin update my-adapter             # 更新默认 pin 当前版本；--latest 才跨版本
easybot plugin list                          # 展示 update/targets/changelog（--lang en-US 切英文输出）
easybot plugin list --json                   # 机读 JSON（含能力三轴证据/协商/更新/targets）
easybot plugin inspect my-adapter            # 清单/签名/加载状态 + 能力三轴证据与协议协商
easybot plugin conformance my-adapter --write  # 对已装插件复跑契约测试（写 conformance.json 证据）
easybot plugin trust <publisher> --public-key <PUBLIC_KEY>   # 显式信任发布者
```

> 信任体系还支持密钥轮换与撤销：`easybot plugin rotate <pub> --statement … --old-key … --new-key …`（双重证明）、`easybot plugin revoke <pub> --public-key <k>`（本地撤销）、`easybot plugin revocations-import <file> --official-key <k>`（官方签名撤销列表，防回滚）、`easybot plugin revocations-refresh`（从 `plugins.revocationListUrl` 拉取验签并应用；配置了 URL 时宿主启动后也会每 6h 后台刷新）。

> **签名 ≠ 安全**：签名只证明「代码来自该发布者、未被篡改」，不证明代码无害。插件是**独立子进程**（stdio JSON 协议，非 dlopen），有调用超时/输出上限/事件限速/内存上限（Unix RLIMIT_AS / Windows Job Object），但 v1 只做崩溃隔离、无完整沙箱。安装第三方发布者插件前请自行评估；生产环境建议把 EasyBot 跑在容器里（见 `docs/18 plugin-security.md`）。

### 离线分发（`install --file`，空气隔离环境）

不走 GitHub Releases 时有两种离线产物：

**① 推荐：全平台 Bundle（发布流水线已自动产出 `{name}-{version}-bundle.zip`）**

```bash
# 本地打包（有已安装插件时；--artifact 追加其它平台；私钥走 --key 或 EASYBOT_BUNDLE_SIGNING_KEY）
easybot plugin pack my-adapter --out my-adapter-0.1.0-bundle.zip

# 用户侧（只解当前平台产物；校验清单签名 + 发布者信任 + 逐平台 sha256/签名；zip-slip 防护）
easybot plugin install my-adapter --file my-adapter-0.1.0-bundle.zip
```

**② 单平台目录（`plugin install --file <dir>`）**：目录含 `plugin.yaml` + 入口可执行文件 + `plugin.sig.json`（`easybot-plugin-sign sign --sig-json` 产出）；与市场安装同一流水线（ABI 预检 + 信任确认 + 验签 + 原子落位），仅跳过下载。

### 规则示例插件（`kind: rules`）

官方规则示例插件已独立为仓库 [`EasyIndie/easybot-hello-rules`](https://github.com/EasyIndie/easybot-hello-rules)
（插件名 `easybot-hello-rules`，7 个规则文件覆盖 Guard / Transform / Observe 与六类场景，已由 EasyIndie 密钥签名）：

```bash
# 市场安装（需 EasyBot >= 0.0.57，支持 kind: rules 的 artifacts.rules ZIP 分发）
easybot plugin install EasyIndie/easybot-hello-rules

# 离线安装（GitHub Release 资产 easybot-hello-rules-1.0.0-rules.zip）
easybot plugin install easybot-hello-rules --file easybot-hello-rules-1.0.0-rules.zip

# 或从本仓库最小样例开始（examples/rules/rule-pack，单文件敏感词 Guard）
easybot plugin install sensitive-words --file examples/rules/rule-pack
```

安装后在管理后台「规则」页查看/启停/命中日志；修改 `rules/*.yaml` 会热加载。
规则包是声明式数据，无需编译、无可执行代码；详细 DSL、签名与市场元数据格式见 `docs/16 plugin-guide.md`。

---

## 后续

- **完整参考**：`docs/16 plugin-guide.md` —— 生命周期状态机、capability 声明、媒体/交互/编辑消息、事件发布 vs 轮询、配置、错误分类、心跳、资源上限、ABI 纪律、调试技巧。
- **方法论**：`docs/17 plugin-methodology.md` —— 适配器设计原则、Transient/Permanent 错误分类、心跳语义、缓存/并发上限、安全边界。
- **本地联调 SDK**：不想每次让 cargo 拉 git，可把 SDK 指向本地主仓 checkout——在 `Cargo.toml` 取消注释 `[patch."https://github.com/EasyIndie/EasyBot.git"]` 并填本地路径。
