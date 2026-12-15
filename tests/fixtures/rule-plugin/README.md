# Hello Rules 示例规则插件 fixture（`kind: rules`）

> 本目录是 EasyBot 测试用 fixture（与独立仓库 [`EasyIndie/easybot-hello-rules`](https://github.com/EasyIndie/easybot-hello-rules) 同源，签名保持一致）。

声明式规则包示例，演示 Guard / Transform / Observe 三种模式与六类常见场景。
规则包**无可执行代码**，安装时通过 DSL 校验器，热加载即时生效。

| 文件 | 模式 | 场景 |
|---|---|---|
| `01-guard-sensitive-words.yaml` | guard | 敏感词拦截（`failPolicy: closed`，需官方/受信发布者授权） |
| `02-guard-message-filter.yaml` | guard | 消息过滤（群内禁止视频） |
| `03-transform-command-alias.yaml` | transform | 命令别名（`/h` → `/help`） |
| `04-transform-auto-reply.yaml` | transform | 自动回复（帮助提示） |
| `05-transform-keyword-routing.yaml` | transform | 关键词路由（tag + metadata） |
| `06-transform-group-welcome.yaml` | transform | 群欢迎语 |
| `07-observe-audit.yaml` | observe | 审计日志（命中日志记录，不影响主流程） |

## 安装

```bash
# 本地目录离线安装（本示例已由 EasyIndie 发布者密钥签名：plugin.sig.json）
easybot plugin install easybot-hello-rules --file tests/fixtures/rule-plugin

# 管理后台：插件页 / 规则页会自动发现并热加载（plugins/<name>/rules/*.yaml）
# CLI 单独验证规则文件：
easybot plugin inspect easybot-hello-rules
```

也可把 `rules/*.yaml` 单独复制到 `{plugins_dir}/rules/<pack>/rules/` 使用（无需 `plugin.yaml`）。
