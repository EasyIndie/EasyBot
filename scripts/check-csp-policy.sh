#!/usr/bin/env bash
# CSP 策略门禁（issue #242）：script-src 必须只靠 nonce（无 unsafe-inline、无外部域）。
#
# 断言的是**源码里的策略构造**（crates/easybot-api/src/csp.rs），因此离线可跑，
# 不需要启动服务；运行期断言（响应头 + 页面 nonce 一致）在 tests/api_integration.rs。
set -euo pipefail
ROOT=$(git rev-parse --show-toplevel 2>/dev/null || pwd)
CSP_SRC="$ROOT/crates/easybot-api/src/csp.rs"
[ -f "$CSP_SRC" ] || { echo "missing $CSP_SRC" >&2; exit 1; }

# 只取 policy() 里的 directive 行（形如 `         script-src ...; \`），
# 避免把解释性注释里的「unsafe-inline」误判成策略内容。
script_src=$(awk '/^pub fn policy/,/^}/' "$CSP_SRC" | grep -E '^[[:space:]]*script-src' | head -1)
case "$script_src" in
  *unsafe-inline*)
    echo "CSP script-src must not contain 'unsafe-inline'" >&2; exit 1 ;;
esac
case "$script_src" in
  *http://*|*https://*)
    echo "CSP script-src must not allowlist external hosts" >&2; exit 1 ;;
esac
case "$script_src" in
  *"'nonce-{nonce}'"*) : ;;
  *) echo "CSP script-src must be nonce-based (get '$script_src')" >&2; exit 1 ;;
esac

# 历史遗留的第三方统计域不得再出现（页面从未使用）
if grep -rq "cloudflareinsights" "$ROOT/crates/easybot-api/src"; then
  echo "stale third-party allowlist (cloudflareinsights) still present" >&2; exit 1
fi

echo "CSP policy gate passed (nonce-only script-src, no inline, no external hosts)"
