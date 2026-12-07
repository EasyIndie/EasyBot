# 迭代节奏与 CI 策略

> 写这份文档的起因：一次「9 项 UI/API 修复」的迭代从头到尾花了很久，其中**大量时间是等待与
> 重复验证**，不是写代码。下面把实测数据摊开，给出可直接执行的分层策略。

## 1. 实测数据（v0.0.49 → v0.0.50 开发期，6 次 push 到 main）

每次 push 触发 5 条工作流：

| 工作流 | 单次耗时 | 触发条件（改前） | 对「改 JS/CSS/文档」的价值 |
|---|---|---|---|
| CI（fmt + clippy + test + msrv + 交叉检查） | 5–7 min | 任意非文档改动 | 高 |
| Coverage | ~9 min | 任意非文档改动 | **零**（前端改动不改变 Rust 覆盖率） |
| Docker（构建 + Trivy 扫描） | 7–10 min | push 有路径过滤，**PR 无过滤** | 低 |
| Frontend（eslint + vitest） | 0.2 min | 仅 `templates/**` | 高 |
| Security Audit（gitleaks / cargo-audit） | 0.3 min | 任意改动 | 高 |

本地门禁的真实成本（同一台机器，增量编译）：

| 命令 | 耗时 | 适用时机 |
|---|---|---|
| `cargo check -p <crate>` | 20–40 s | 每次改动后（快速反馈） |
| `cargo clippy --all-targets` | 2–4 min | 提交前 |
| `cargo test --workspace` | 3–6 min | 合并前 |
| `scripts/release-preflight.sh` | 8–15 min（含 web 验收） | 发版前 |
| `testenv.sh web` / `verify` | 1–3 min | 改动管理后台 / 验收夹具时 |

**结论**：单轮「全量本地门禁 + 等 CI 全绿」≈ 20–30 分钟。9 项修复如果我串行地
「改一项 → 跑全量 → push → 等 CI」，就是 9 × 25 分钟 ≈ 4 小时纯等待。
这次实际做成了「批量改 + 中途 3 次全量 + 6 次 push」，仍有大量等待。

## 2. 五个具体原因

1. **把 CI 当成开发期反馈环**。CI 的价值是「合并/发版前的独立确认」，不是「每次保存后的
   编译错误提示」。开发期该用 `cargo check -p` / `npx vitest run <file>` 这类秒级反馈。
2. **每次 push 都等全绿**。push → 等 5 个工作流 → 再改，是把「并行能力」用成串行。
   正确姿势：本地门禁过 → 一次性 push → 用 `gh run watch --exit-status` 等终态（或直接
   去做下一件事），失败再修。
3. **主分支直接迭代触发全部工作流**。`main` 是「别人也在看」的分支，保护目的就是让你
   在分支上折腾。开分支后 CI 只在 PR 上跑一次，且能整段 squash。
4. **验收范围没有分层**。改一行 CSS 也跑 `--workspace` 全量测试 + `release-preflight`
   （含真实平台验收），其中 90% 与本改动无关。
5. **真实凭据夹具引入外部不确定性**。`~/.easybot-test` 连着真平台，一个被 revoke 的
   token 会让整轮验收红，而它与本次改动无关（本次就撞上一次）。

## 3. 推荐的迭代策略（分层 + 分支 + 批量）

### 3.1 分层门禁

| 层 | 命令（仓库现成 target） | 何时跑 | 目标耗时 |
|---|---|---|---|
| L0 秒级反馈 | `make check-package PACKAGE=easybot-api`、`cd crates/easybot-api/templates && npx vitest run tests/<file>.test.js` | 每次改动 | < 40 s |
| L1 提交前 | `make verify-push`（凭据扫描 + fmt + clippy + 构建 + 测试，等价于 push 门禁） | 每个「要 push 的」commit | 3–5 min |
| L2 合并前 | `make verify`（与 CI 同脚本 `scripts/verify.sh --locked`） | 一个迭代结束 / 提 PR | 6–10 min |
| L3 发版前 | `bash scripts/release-preflight.sh` + `testenv.sh verify` | 发版 | 10–15 min |
| 前端专用 | `make ui`（热模板，改 JS/CSS 不编译）、`make ui-smoke` | 改管理后台时 | 1–2 min |

> 纯前端/文档改动可以跳过 L1/L2 的 Rust 部分：`cd crates/easybot-api/templates && npx eslint js tests && npx vitest run`
> 加上 `bash scripts/check-csp-policy.sh scripts/test-admin-xss.sh` 就够（CI 里也是这些）。

> 迭代中途**不要**跑 L2/L3。改动之间用 L0 反馈，只在一个逻辑单元完成时才跑 L2。

### 3.2 分支与合并

```bash
git switch -c feat/admin-api-docs      # 一个需求一个分支
# …L0/L1 反复迭代，随时 git commit --amend / squash…
make verify                            # 只跑一次 L2
gh pr create --fill && gh pr merge --squash --auto   # PR 上跑一次 CI，绿了自动合并
```

- 分支上的 commit 数量随意（squash 后只剩一条）；
- PR/merge queue 会跑完整 CI，**结论与直接 push main 等价**，但只跑一次；
- `merge_group` 已配置，配合 GitHub merge queue 可避免「合并后才发现冲突」的重跑。

### 3.3 批量而不是逐项

- 一个迭代里收集 N 项改动 → 一次性改完 → 跑一次 L2 → 一次 push；
- 中途发现的问题记 TODO，别停下来跑全量；
- 前端改动优先用 `make ui`（热模板）验证，不重启、不编译。

### 3.4 CI 侧的路径过滤（已完成）

- `coverage.yml`：忽略 `templates/**`、`scripts/**`、`deploy/**`（不改变 Rust 覆盖率）；
- `docker.yml`：`pull_request` 也加 `paths`（此前任何 PR 都重建镜像 ~9 min）；
- `frontend.yml`：本来就只对 `templates/**` 触发；
- 各工作流均有 `concurrency` + `cancel-in-progress`（同一 ref 的新 push 直接取消旧的）。

### 3.5 夹具与外部依赖

- 需要真实平台的验收（`testenv.sh verify`）与纯本地验收分开；
- 已知某个 bot 凭据待换时用 `verify --allow-partial`（会打印被排除的实例与原因）；
- CI 永远不依赖真实凭据（当前已是如此：CI 只跑 mock / 内存夹具）。


### 3.6 安全门禁的三个层次（2026-12 补齐）

| 层次 | 门禁 | 阻塞对象 | 说明 |
|---|---|---|---|
| 依赖（Rust） | `cargo audit` + `cargo deny`（`audit.yml` 的 `audit` 作业，**必需检查**） | 合并 | 已在规则集的 15 项必需检查里 |
| 依赖（前端） | `npm audit --audit-level=high`（`audit.yml` 的 `npm-audit` 作业） | 合并 | templates 依赖全是 devDependencies（vitest/jsdom/eslint），不进产物，所以门槛定在 high：低危噪音不阻塞，命令注入/原型污染必须当场拦下（cross-spawn / minimatch 就是这样漏进来的） |
| 代码 | CodeQL `javascript-typescript`（`codeql.yml`，`build-mode: none`） | 只出告警 | 覆盖 `templates/js/**`（渲染服务端数据的 XSS 面）；Rust 不进 CodeQL —— 需要完整构建工作区，与 CI 的 clippy/test/跨平台矩阵重复且更慢 |

补这两项之前仓库的 Security 页只有 Dependabot 告警、**代码扫描是 "no analysis found"**，
等于「自己的代码没人静态分析，只有第三方依赖被盯着」。

### 3.7 排障：合并队列卡在 `AWAITING_CHECKS`

症状：PR 在队列里（GraphQL `mergeQueue.entries` 可见），状态长期 `AWAITING_CHECKS`，
而 `gh run list --event merge_group` **没有新的运行**；`gh pr checks` 又显示全绿。

2026-12 实测过两次（#232/#239 在队列里挂了 6 小时）。处理办法：

```bash
# 1) 看队列与条目
gh api graphql -f query='{ repository(owner:"EasyIndie",name:"EasyBot"){ mergeQueue(branch:"main"){ entries(first:10){ nodes { position state pullRequest { number } } } } } }'

# 2) 出队 → 重新入队（顺序很关键，先出队再入队）
id=$(gh api graphql -f query='{ repository(owner:"EasyIndie",name:"EasyBot"){ pullRequest(number:232){ id } } }' --jq .data.repository.pullRequest.id)
gh api graphql -f query="mutation { dequeuePullRequest(input: {id: \"$id\"}) { clientMutationId } }"
gh pr merge 232 --squash     # 重新入队
```

重新入队后 `merge_group` 运行会在 1~3 分钟内出现并合并。若某个 PR 因为
「基于旧 main 的必需检查失败」而永远等不到绿（典型：Windows 专属编译错误已在新 main 修掉），
可以本地验证后 `gh pr merge <n> --squash --admin` 越过队列，但要**先本地跑一遍**
（依赖类 PR 的验证方式见 §3.8）。

### 3.8 依赖类 PR 的本地验证（队列卡住时的兜底）

```bash
gh pr diff <n> > target/tmp/pr<n>.diff                       # 取 diff
git apply target/tmp/pr<n>.diff                              # Cargo: 直接应用
cargo check --workspace --all-targets --features "easybot-bin/default,easybot-core/plugin-system"
cargo test --workspace --features "default,plugin-system"
bash scripts/check-dependency-duplicates.sh                  # 多版本依赖预算（当前 20）
git checkout -- Cargo.toml Cargo.lock

# 前端锁文件类
git apply target/tmp/pr<n>.diff && (cd crates/easybot-api/templates && npm ci && npx vitest run && npx eslint js tests)
git checkout -- crates/easybot-api/templates/package-lock.json
```

## 4. 一句话总结

慢的不是 CI，是**把 CI 当编译器和把 push 当保存键**。
把反馈环缩短到秒级（L0）、把关卡留给合并/发版（L2/L3）、把「边改边等 CI」换成
「改完再 push 一次」，同样的工作量能省掉一半以上的等待。
