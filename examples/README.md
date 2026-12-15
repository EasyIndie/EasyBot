# EasyBot 示例索引

本目录集中放置仓库内示例。**它们都不是 Rust workspace 成员**，不参与主程序编译与发布：

| 路径 | 类型 | 说明 |
|---|---|---|
| `adapters/example-slack-plugin/` | 适配器插件（高级参考） | 独立 Cargo 工程（workspace exclude），演示真实 HTTP / 鉴权 / 媒体 / 交互 / wiremock；非生产就绪。入门教学适配器已独立为 [`EasyIndie/easybot-hello-adapter`](https://github.com/EasyIndie/easybot-hello-adapter) |
| `rules/rule-plugin/` | 规则示例插件（可安装） | 插件名 `easybot-hello-rules`（`kind: rules`），7 个规则文件覆盖 Guard / Transform / Observe 与六类场景；已由 EasyIndie 发布者密钥签名（`plugin.sig.json`） |
| `rules/rule-pack/` | 规则包最小样例 | 单文件敏感词 Guard（`examples/rules/rule-pack`），便于快速验证安装/校验链路 |
| `rules/scenarios/` | 单场景规则 YAML | 六类场景各自独立的 YAML（自动回复 / 敏感词拦截 / 关键词路由 / 群欢迎语 / 命令别名 / 消息过滤） |

## 快速使用

```bash
# 安装签名规则示例插件（安装后可在管理后台「规则」页查看/启停/命中日志）
easybot plugin install easybot-hello-rules --file examples/rules/rule-plugin

# 校验/安装最小规则包
easybot plugin install sensitive-words --file examples/rules/rule-pack

# 适配器高级参考（独立构建，按 plugin.yaml 说明放置到 plugins/slack/）
cd examples/adapters/example-slack-plugin && cargo build --release
```

> 适配器入门样例请使用独立仓库 `EasyIndie/easybot-hello-adapter`；规则包 YAML 可直接复制到
> `{plugins_dir}/rules/<pack>/rules/`（裸布局）或通过 `plugin install --file <目录>` 安装。
