# 依赖多版本清单（duplicates）

> 状态：**已审计 · 全部为上游锁定 · 不主动合并**（2026-12，v0.0.48 开发期）
>
> 门禁：`bash scripts/check-dependency-duplicates.sh`（预算 20，超出即失败）

`cargo tree --duplicates` 会把「同名不同版本」的 crate 各编译一份，代价是二进制体积、
编译时间与审计面。本仓当前共 **20 个**多版本 crate，**没有一个是本仓清单自己造成的重复**：
每一对都是「上游 A 已升到新大版本、上游 B 仍锁旧版本」，而本仓选择的总是**较新**的那个。

因此本仓策略是：**不为减少重复而降低自己的依赖版本**，等上游升级自然收敛；
用预算门禁防止无意识增长。

## 清单与引入方

| crate | 版本 | 低版本引入方 | 高版本引入方（本仓采用） |
|---|---|---|---|
| `base64` | 0.22.1 / 0.23.1 | `sqlx-postgres` 0.9 | 本仓（discord / feishu / adapter-kit）+ `reqwest` / `hyper-util` / `utoipa-swagger-ui` |
| `thiserror` / `thiserror-impl` | 1.0.69 / 2.0.21 | `protobuf` 3.x（← `prometheus` 0.14） | 本仓 + `sqlx` / `larksuite-oapi-sdk-rs` / `tungstenite` |
| `sha1` | 0.10.7 / 0.11.0 | `axum` 0.8（WS 握手）、`tungstenite` 0.26 | `larksuite-oapi-sdk-rs` 0.3、`tungstenite` 0.30 |
| `digest` | 0.10.7 / 0.11.3 | `sha1` 0.10 | 本仓 `sha2` 0.11 + `hmac` / `blake2` / `sha1` 0.11 |
| `block-buffer` | 0.10.4 / 0.12.1 | `digest` 0.10 | `digest` 0.11 |
| `crypto-common` | 0.1.6 / 0.2.2 | `digest` 0.10 | `digest` 0.11 |
| `cpufeatures` | 0.2.17 / 0.3.1 | `sha1` 0.10 | `sha2` / `argon2` / `aes` / `sha1` 0.11 |
| `rand` | 0.9.5 / 0.10.3 | `tungstenite` 0.26 / 0.29 | `sqlx-postgres` 0.9、`tungstenite` 0.30 |
| `rand_core` | 0.9.5 / 0.10.1 | `rand` 0.9 | `rand` 0.10 / `ed25519-dalek` / `chacha20` |
| `getrandom` | 0.2.17 / 0.3.4 / 0.4.3 | `ring` 0.17（rustls）、`rand_core` 0.9 | 本仓 `easybot-core`、`rand` 0.10、`password-hash` / `phc` |
| `hashbrown` | 0.14.5 / 0.16.1 / 0.17.1 | `dashmap` 6 | `sqlx-core` 0.9 / `hashlink` / `twilight-http-ratelimiting`、`indexmap` 2.14 |
| `rustix` | 0.38.44 / 1.1.6 | `procfs` 0.17（← `prometheus` 0.14） | `tempfile` 3.27（dev-dep）、`prost-build` |
| `linux-raw-sys` | 0.4.15 / 0.12.1 | `rustix` 0.38 | `rustix` 1.x |
| `syn` | 2.0.119 / 3.0.10 | `axum-macros` / `sqlx-macros` / `prost-derive` / `asn1-rs-derive` 等（proc-macro） | `serde_derive` / `clap_derive` / `utoipa-gen` / `tokio-macros` 等 |
| `synstructure` | 0.13.2 / 0.14.0 | `asn1-rs-derive` | `yoke-derive` / `zerofrom-derive` |
| `tokio-tungstenite` / `tungstenite` | 0.26.2 / 0.29.0 / 0.30.0 | `larksuite-oapi-sdk-rs` 0.3（锁 `^0.26`）、`axum` 0.8（0.29） | 本仓 `tokio-tungstenite = "0.30"`（QQ 网关 + API WS） |
| `tower-http` | 0.6.11 / 0.7.1 | `reqwest` 0.13 | 本仓 `easybot-api`（middleware） |
| `webpki-roots` | 0.26.11 / 1.0.11 | `tokio-tungstenite` 0.30（0.26 链） | `reqwest` / `aioduct`（rustls 1.x 生态） |

## 逐条结论

| 结论 | 涉及 crate | 说明 |
|---|---|---|
| **等上游**（无需动作） | `base64`、`thiserror`、`syn`、`synstructure`、`hashbrown`、`getrandom`、`rustix`、`linux-raw-sys`、`webpki-roots` | 我们的版本更新；上游（sqlx / prometheus / proc-macro 生态）升级后自然收敛 |
| **等上游（已知阻塞）** | `tokio-tungstenite` / `tungstenite` | `larksuite-oapi-sdk-rs 0.3` 仍锁 `^0.26`（飞书官方 SDK 未升级）；`axum 0.8` 用 0.29。等飞书 SDK 或 axum 升级 |
| **等上游（已知阻塞）** | `sha1` / `digest` / `block-buffer` / `crypto-common` / `cpufeatures` | 根因是 `axum 0.8` 与飞书 SDK 用到 `sha1 0.10`（digest 0.10 链）；我们自己的 `sha2` 已是 0.11 |
| **评估后不合并** | `tower-http` | 合并需要把本仓 `tower-http` 降到 0.6 以对齐 `reqwest 0.13`；收益仅少编译一份，代价是落后一个大版本 → 不采纳 |
| **评估后不合并** | `rand` / `rand_core` | 两个消费方（sqlx 用 0.10、飞书 SDK 链用 0.9）由上游决定 |

## 复查方式

```bash
bash scripts/check-dependency-duplicates.sh --list   # 清单
cargo tree --duplicates                               # 原始输出
cargo tree -i tokio-tungstenite@0.26.2 --workspace    # 查某个版本的引入方
```

## 变更历史

| 日期 | 多版本数 | 说明 |
|---|---|---|
| 2026-12 | 20 | 首次审计；清理未用依赖后建立预算门禁 |
