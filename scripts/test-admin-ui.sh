#!/usr/bin/env bash
# 管理后台端到端冒烟：真二进制 + 真 HTTP，验证「0 bot 也能建 bot」与热模板。
#
# 覆盖两个真实踩过的坑：
#   1) 平台下拉曾用 /api/v1/adapters（实例）做数据源 → 0 bot 时为空 → 无法创建第一个 bot
#   2) admin.html 由 build.rs 编译期拼接 → 改 JS 必须重新编译，反馈极慢
set -euo pipefail

ROOT=$(git rev-parse --show-toplevel 2>/dev/null || pwd)
cd "$ROOT"

BIN=${EASYBOT_BIN:-$ROOT/target/debug/easybot}
[ -x "$BIN" ] || { echo "缺少 $BIN（先 cargo build --features \"default,plugin-system\"）" >&2; exit 1; }

TMP=$(mktemp -d)
PORT=$(python3 - <<'PY'
import socket
s = socket.socket()
s.bind(("127.0.0.1", 0))
print(s.getsockname()[1])
s.close()
PY
)
PASSWORD=smoke-pass
cat > "$TMP/gateway.yaml" <<YAML
server:
  host: "127.0.0.1"
  port: $PORT
  adminPassword: "$PASSWORD"
logging:
  level: "warn"
YAML

cleanup() {
  [ -n "${PID:-}" ] && kill "$PID" 2>/dev/null || true
  rm -rf "$TMP"
}
trap cleanup EXIT

EASYBOT_HOME="$TMP" EASYBOT_DEV_ASSETS=1 EASYBOT_ALLOW_PLAINTEXT=true \
  "$BIN" --dir "$TMP" > "$TMP/server.log" 2>&1 &
PID=$!

for _ in $(seq 1 100); do
  curl -sf "http://127.0.0.1:$PORT/api/v1/live" >/dev/null 2>&1 && break
  sleep 0.1
done
curl -sf "http://127.0.0.1:$PORT/api/v1/live" >/dev/null || {
  echo "服务未就绪："; tail -20 "$TMP/server.log"; exit 1;
}

fail() { echo "FAIL: $*" >&2; exit 1; }

# ── 1) 已注册类型接口在「0 个 bot」时也必须有内容 ──
key=$(curl -sf -X POST "http://127.0.0.1:$PORT/admin/login" \
  -H 'content-type: application/json' \
  -d "{\"password\":\"$PASSWORD\"}" | python3 -c 'import json,sys; print(json.load(sys.stdin)["key"])')

types=$(curl -sf -H "Authorization: Bearer $key" "http://127.0.0.1:$PORT/api/v1/adapters/types")
count=$(printf '%s' "$types" | python3 -c 'import json,sys; d=json.load(sys.stdin); print(d["total"])')
[ "$count" -ge 5 ] || fail "已注册类型只有 $count 个（应为内置 5 平台）: $types"
grep -q '"telegram"' <<<"$types" || fail "types 里没有 telegram: $types"
echo "✓ /api/v1/adapters/types 在 0 bot 时返回 $count 个类型"

# 实例列表此时为空（正是当初下拉为空的根因）
instances=$(curl -sf -H "Authorization: Bearer $key" "http://127.0.0.1:$PORT/api/v1/adapters")
printf '%s' "$instances" | python3 -c 'import json,sys; d=json.load(sys.stdin); assert d["total"]==0, d; print("✓ /api/v1/adapters 仍为 0 个实例（两者语义不同）")'

# ── 2) 用 types 里的 telegram 创建 bot（模拟下拉选择） ──
curl -sf -X POST "http://127.0.0.1:$PORT/api/v1/bots" \
  -H "Authorization: Bearer $key" -H 'content-type: application/json' \
  -d '{"id":"smoke-telegram","platform":"telegram","token":"123:fake","enabled":false}' \
  >/dev/null || fail "创建 bot 失败"
echo "✓ 通过 types 创建 bot 成功"

types_after=$(curl -sf -H "Authorization: Bearer $key" "http://127.0.0.1:$PORT/api/v1/adapters/types")
printf '%s' "$types_after" | python3 -c '
import json,sys
d = json.load(sys.stdin)
tg = next(t for t in d["types"] if t["platform"] == "telegram")
assert tg["instances"] == 1, tg
print("✓ types.instances 反映已配置实例数")
'

# ── 3) /admin 页面结构（下拉、checkbox 行、无 100% 宽 checkbox 的样式修复）──
code=$(curl -s -o "$TMP/admin.html" -w "%{http_code}" "http://127.0.0.1:$PORT/admin")
[ "$code" = "200" ] || { echo "--- server.log ---"; tail -20 "$TMP/server.log"; fail "/admin 返回 $code"; }
admin=$(cat "$TMP/admin.html")
grep -qF 'id="bot-form-platform"' <<<"$admin" || fail "/admin 缺少平台下拉"
grep -qF 'class="checkbox-row"' <<<"$admin" || fail "/admin 缺少 .checkbox-row 修复"
grep -qF 'input[type="checkbox"], input[type="radio"] { width: auto' <<<"$admin" \
  || fail "缺少 checkbox 宽度修复（否则会被 width:100% 拉满）"
grep -qF '/admin/_dev/revision' <<<"$admin" || fail "开发模式未注入自动刷新脚本"
echo "✓ /admin 结构正确（下拉 + checkbox 修复 + 自动刷新）"

# ── 4) 热模板：改一行 JS，无需重新编译即生效 ──
rev1=$(curl -sf "http://127.0.0.1:$PORT/admin/_dev/revision")
MARK="window.__SMOKE_HOT_$RANDOM = 1;"
printf '\n%s\n' "$MARK" >> crates/easybot-api/templates/js/99-smoke-probe.js
sleep 1
rev2=$(curl -sf "http://127.0.0.1:$PORT/admin/_dev/revision")
admin2=$(curl -sf "http://127.0.0.1:$PORT/admin")
rm -f crates/easybot-api/templates/js/99-smoke-probe.js

[ "$rev1" != "$rev2" ] || fail "revision 未变化（热模板未生效）"
grep -qF '__SMOKE_HOT_' <<<"$admin2" || fail "新增 JS 未出现在 /admin（热模板未生效）"
echo "✓ 热模板生效：改 JS 后 /admin 立即反映（revision 变化）"

echo "全部通过（admin UI smoke）"
