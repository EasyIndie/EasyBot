# 归档文档（Archive）

这里是**已完成使命**的历史文档：任务清单、PoC、迁移记录、阶段性审计与交接笔记。
保留它们是为了可追溯（为什么当初这么定），**内容不再维护**，也不代表当前实现——
当前行为的唯一依据是代码与 `docs/` 顶层的正式文档（`docs/01`…`docs/19`）。

| 文件 | 是什么 | 现状 / 现状对应 |
|---|---|---|
| `rfc-out-of-process-plugins.md` | 插件「一插件一进程」的 RFC（否决 dlopen） | ✅ 已实现，见 `docs/04` §5 与 `docs/16` |
| `plugin-out-of-process-poc.md` | 上述 RFC 的 PoC 证据（stdio JSON 转发） | ✅ 已并入正式实现 |
| `plugin-cdylib-to-process-migration.md` | cdylib → 进程外的迁移方案 | ✅ 已完成 |
| `plugin-oop-tasks.md` | 迁移任务清单（逐任务验收记录） | ✅ 已全部完成 |
| `security_audit.md` | 阶段性安全审计快照 | 历史快照；现行约束见 `CLAUDE.md`「不可退让的设计约束」 |
| `ghcr-retention-policy.md` | GHCR 镜像保留策略（批准稿） | ✅ 已实现（`scripts/ghcr-reconcile.py`） |
| `frontend-tasks.md` | 管理后台改造任务拆解 | ✅ 已完成；现行前端说明见 `docs/04` |
| `HANDOFF.md` | 压缩版交接上下文（替代长对话历史） | 已过期；现行约定见 `CLAUDE.md` |

## 约定

- 归档文件顶部有 `> 归档：…` 说明，任何人（含 AI）不应把归档内容当作当前实现依据。
- 新增归档：`git mv docs/other/<name>.md docs/other/archive/`，更新引用路径（`rg 'docs/other/<name>'`），
  并在此表登记。归档文件之间可以互相引用，可用 `archive/xxx.md` 相对路径。
- 仍在使用的过程文档（`todo-list.md` / `windows-deployment.md` / `macos-notarization.md` /
  `development-performance.md` / `rfc-0002-*.md`）留在 `docs/other/` 下。
