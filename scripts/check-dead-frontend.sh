#!/usr/bin/env bash
# 前端死代码检查（管理后台的全局作用域脚本包）
#
# 为什么不用 CodeQL 的 js/unused-local-variable：管理后台是**按文件拼接的全局作用域
# 脚本**（build.rs 顺序内联 js/*.js，dev_assets 逐文件 eval），跨文件调用的顶层函数在
# CodeQL 眼里是「各自脚本内未使用」，该规则在这里 100% 误报（首个 CodeQL 运行报了 51 条）。
#
# 这里的判定符合真实加载方式：把所有 js/*.js 视为**同一个全局作用域**，
# 若某个顶层函数/顶层 var 的名字在整个包（含 html 内联数据属性、tests）里只出现一次，
# 它就是没人调用的死代码。
#
# 用法：bash scripts/check-dead-frontend.sh [--verbose]
set -euo pipefail

ROOT=$(git rev-parse --show-toplevel)
cd "$ROOT"

JS_DIR=crates/easybot-api/templates/js
TESTS_DIR=crates/easybot-api/templates/tests
HTML_DIR=crates/easybot-api/templates

verbose=0
[[ "${1:-}" == "--verbose" ]] && verbose=1

# 允许「定义了但只被布局的 data-action / 字符串引用」的名字在这里登记（例如纯文档函数）。
# 新增条目必须写清为什么它不是死代码。
allowlist='hydrateIcons'

dead=()
while IFS= read -r name; do
  [[ -z "$name" ]] && continue
  [[ " $allowlist " == *" $name "* ]] && continue
  # 统计该标识符在所有前端源（js + tests + 布局）里的出现次数
  count=$(grep -rhoE "(^|[^A-Za-z0-9_$])${name}([^A-Za-z0-9_$]|$)" \
    "$JS_DIR"/*.js "$HTML_DIR"/*.html "$TESTS_DIR"/*.js 2>/dev/null | wc -l | tr -d ' ')
  (( count <= 1 )) && dead+=("$name")
  (( verbose == 1 )) && printf '  %-40s %s\n' "$name" "$count"
done < <(
  {
    # 顶层函数：行首 function X(
    grep -hoE '^function [A-Za-z0-9_$]+' "$JS_DIR"/*.js | sed -E 's/^function //'
    # 顶层 var（跨文件共享状态；03-platform-select.js / 25-sessions.js 用 var 就是为了
    # 让逐文件 eval 的测试能看到它）
    grep -hoE '^var [A-Za-z0-9_$]+' "$JS_DIR"/*.js | sed -E 's/^var //'
  } | sort -u
)

if (( ${#dead[@]} > 0 )); then
  echo "前端死代码（顶层符号在整个脚本包里只出现一次）：" >&2
  printf '  - %s\n' "${dead[@]}" >&2
  echo "确认不需要后删除；若被动态引用（如 data-action 字符串），登记到本脚本的 allowlist。" >&2
  exit 1
fi

echo "前端死代码检查通过（顶层符号均有引用）"
