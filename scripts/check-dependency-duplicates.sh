#!/usr/bin/env bash
# 依赖重复预算门禁（dependency duplicates budget）
#
# `cargo tree --duplicates` 里每一个「同名不同版本」的 crate 都要多编译一份，
# 增加二进制体积与审计面。本仓的多版本依赖**全部**来自上游锁定（见
# docs/other/dependency-duplicates.md），因此这里用「预算」而不是「必须归零」：
#   - 数量超过 BUDGET → 失败并打印明细，提示「要么对齐依赖、要么上调预算并说明原因」。
#
# 用法:
#   bash scripts/check-dependency-duplicates.sh            # 检查（preflight / CI）
#   BUDGET=22 bash scripts/check-dependency-duplicates.sh  # 临时放宽
#   bash scripts/check-dependency-duplicates.sh --list     # 只打印明细，不判定
set -euo pipefail

ROOT=$(git rev-parse --show-toplevel 2>/dev/null || pwd)
cd "$ROOT"

# 当前基线 20（最后更新：v0.0.48 开发期）。新增多版本依赖时先尝试对齐；
# 无法对齐（上游锁定）再上调此值，并在 docs/other/dependency-duplicates.md 记录原因。
BUDGET=${BUDGET:-20}
LIST_ONLY=0
[ "${1:-}" = "--list" ] && LIST_ONLY=1

if ! command -v python3 >/dev/null 2>&1; then
  echo "⚠ 未安装 python3，跳过依赖重复检查（CI 与开发环境应具备 python3）"
  exit 0
fi

cargo tree --duplicates --workspace 2>/dev/null | python3 -c '
import collections, re, sys

versions = collections.defaultdict(set)
# cargo tree --duplicates 的输出里，同一 crate 的后续版本行以 ", " 开头
# （并可能带缩进/竖线），因此先去前缀再匹配。
for line in sys.stdin:
    s = line.strip()
    while s[:1] in (",", "│", "├", "└", "─", " "):
        s = s[1:].lstrip()
    m = re.match(r"^([a-zA-Z0-9_-]+) v([0-9][^ ]*)", s)
    if m:
        versions[m.group(1)].add(m.group(2))

multi = {k: sorted(v, key=lambda x: [int(p) if p.isdigit() else p for p in re.split(r"[.+-]", x) if p])
         for k, v in versions.items() if len(v) > 1}
for name, vers in sorted(multi.items()):
    print(f"{name:24s} {", ".join(vers)}")
print(f"#COUNT={len(multi)}")
' > /tmp/eb-deps-report.txt

COUNT=$(sed -n 's/^#COUNT=//p' /tmp/eb-deps-report.txt)
DETAIL=$(grep -v '^#COUNT=' /tmp/eb-deps-report.txt)

echo "多版本依赖：$COUNT 个（预算 $BUDGET）"
if [ "$LIST_ONLY" = "1" ] || [ "$COUNT" -gt "$BUDGET" ]; then
  printf '%s\n' "$DETAIL"
fi

if [ "$LIST_ONLY" = "1" ]; then
  exit 0
fi

if [ "$COUNT" -gt "$BUDGET" ]; then
  cat >&2 <<EOF

✗ 多版本依赖数量 $COUNT 超过预算 $BUDGET。

处理方式：
  1. 若是我们直接声明的依赖比上游新（上游仍锁旧版本），**不要为了减少重复而降级**
     自己的依赖，等上游升级即可；
  2. 若确实无法合并，上调 BUDGET（脚本内或环境变量）并在
     docs/other/dependency-duplicates.md 记录：crate、两个版本的引入方、何时能自然消失；
  3. 复查：bash scripts/check-dependency-duplicates.sh --list
EOF
  exit 1
fi

echo "✓ 依赖重复在预算内（明细：bash scripts/check-dependency-duplicates.sh --list）"
