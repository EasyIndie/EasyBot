#!/usr/bin/env bash
# 仓库内凭据泄漏扫描（提交前 / 发版前）
#
#   bash scripts/check-secrets.sh            # 扫描已跟踪文件（工作区内容）
#   bash scripts/check-secrets.sh --staged   # 只扫描已暂存内容（pre-commit 用）
#   bash scripts/check-secrets.sh --all      # 额外扫描未跟踪但未被 ignore 的文件
#
# 只输出 `文件:行号  规则名`，**绝不打印匹配到的内容片段**（避免扫描器自己造成泄漏）。
# 发现问题退出码 1。
set -euo pipefail

ROOT=$(git rev-parse --show-toplevel 2>/dev/null || pwd)
cd "$ROOT"

MODE=worktree
case "${1:-}" in
  --staged) MODE=staged ;;
  --all) MODE=all ;;
  "") ;;
  *) echo "用法: $0 [--staged|--all]" >&2; exit 2 ;;
esac

if ! git rev-parse --git-dir >/dev/null 2>&1; then
  echo "不在 git 仓库中，跳过凭据扫描"
  exit 0
fi

# 规则：名称|正则
# 只放「高置信度、误报低」的模式；宁可漏掉弱信号，也不要让门禁变成噪音。
RULES=$(cat <<'EOF'
Telegram bot token|[0-9]{8,10}:[A-Za-z0-9_-]{30,}
Discord bot token|[MNO][A-Za-z0-9_-]{23,25}\.[A-Za-z0-9_-]{6}\.[A-Za-z0-9_-]{27,}
Feishu cli_ credential|cli_[A-Za-z0-9]{16,}
Slack token|xox[baprs]-[A-Za-z0-9-]{10,}
GitHub token|gh[pousr]_[A-Za-z0-9]{36,}
AWS access key|AKIA[0-9A-Z]{16}
JWT|eyJ[A-Za-z0-9_-]{10,}\.[A-Za-z0-9_-]{10,}\.[A-Za-z0-9_-]{10,}
Private key block|-----BEGIN [A-Z ]*PRIVATE KEY-----
EOF
)

# 允许清单：文档/示例里出现的**公开占位串**（不构成泄漏）。
# - Telegram 官方文档示例 token（`ABC-DEF1234...`，全世界文档都在用）
# - 各种 you-/<YOUR_>/\${VAR} 占位写法
ALLOW_REGEX='example|Example|EXAMPLE|placeholder|your-|YOUR_|<[A-Z_]+>|\$\{[A-Z_]+\}|xxx|XXXX|redacted|ABC-DEF1234ghIkl-zyx57W2v1u123ew11'

hits=0
report() {
  echo "✗ [$1] $2:$3" >&2
  hits=$((hits + 1))
}

git_grep() {
  # $1 = 额外参数（可为空），其余为 pattern
  local extra=$1; shift
  local pattern=$1
  # shellcheck disable=SC2086
  git grep -n -I -E $extra -e "$pattern" -- . 2>/dev/null || true
}

while IFS='|' read -r name pattern; do
  [ -n "$name" ] || continue
  case "$MODE" in
    staged) out=$(git_grep "--cached" "$pattern") ;;
    *) out=$(git_grep "" "$pattern") ;;
  esac
  [ -n "$out" ] || continue
  while IFS= read -r line; do
    [ -n "$line" ] || continue
    # line = path:lineno:content —— 只在内容不在允许清单里时报告
    content=${line#*:*:}
    if printf '%s' "$content" | grep -qE "$ALLOW_REGEX"; then
      continue
    fi
    path=${line%%:*}
    rest=${line#*:}
    lineno=${rest%%:*}
    report "$name" "$path" "$lineno"
  done <<<"$out"
done <<<"$RULES"

if [ "$MODE" = "all" ]; then
  while IFS= read -r f; do
    [ -n "$f" ] || continue
    case "$f" in
      # 敏感文件名：即使内容是占位也要提醒（它们本该在仓库外）
      *.token|*.secret|bots.yaml|bots.local.yaml|.env|*/secrets/*)
        echo "✗ [敏感文件名] $f（应加入 .gitignore，或移到仓库外）" >&2
        hits=$((hits + 1))
        continue
        ;;
    esac
    # 未跟踪文件的内容也要扫（git grep 只覆盖已跟踪文件）
    while IFS='|' read -r name pattern; do
      [ -n "$name" ] || continue
      out=$(grep -n -I -E -e "$pattern" "$f" 2>/dev/null || true)
      [ -n "$out" ] || continue
      while IFS= read -r line; do
        content=${line#*:}
        printf '%s' "$content" | grep -qE "$ALLOW_REGEX" && continue
        report "$name" "$f" "${line%%:*}"
      done <<<"$out"
    done <<<"$RULES"
  done < <(git ls-files --others --exclude-standard)
fi

if [ "$hits" -gt 0 ]; then
  cat >&2 <<'EOF'

发现疑似凭据。处理方式：
  1. 不要把值贴到聊天/issue/PR；已泄露的立即轮换（revoke + 重新签发）。
  2. 本仓库测试凭据只放仓库外的 0600 文件：
       bash scripts/setup-test-secrets.sh
     bots.yaml 用 tokenFile 引用它，见 docs/other/local-multi-bot-testing.md
  3. 若确认是误报（文档示例），修正示例或加到本脚本的 ALLOW_REGEX。
EOF
  exit 1
fi

echo "✓ 未发现疑似凭据（模式: $MODE）"
