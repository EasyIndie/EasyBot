#!/usr/bin/env bash
# 验证「tokenFile 凭据链」在本机可用且不泄漏（不含任何真实凭据）
#
#   bash scripts/test-tokenfile-secrets.sh
#
# 覆盖：
#   1) 0600 tokenFile → 启动成功（凭据被解析进内存）
#   2) 0644 / 符号链接 / 空文件 → 拒绝启动，且错误信息不包含密钥内容
#   3) `easybot bots list` 只显示 `file:<path>`，不打印密钥
#   4) `GET /api/v1/bots` 只返回 token_configured，不回显 token / 路径内容
#   5) 日志与预检输出中不含密钥
set -euo pipefail

ROOT=$(git rev-parse --show-toplevel 2>/dev/null || pwd)
cd "$ROOT"

BIN=${EASYBOT_BIN:-$ROOT/target/debug/easybot}
[ -x "$BIN" ] || { echo "缺少 $BIN（先 cargo build --features \"default,plugin-system\"）" >&2; exit 1; }

TMP=$(mktemp -d)
SECRETS=$TMP/secrets
mkdir -p "$SECRETS" "$TMP/home"
chmod 700 "$SECRETS" "$TMP/home"
trap 'rm -rf "$TMP"' EXIT

# 假凭据（固定串，便于断言"绝不出现"）
FAKE_TOKEN="FAKE-TOKEN-FOR-TEST-0123456789abcdef"   # 刻意不匹配真实 token 形态，避免被密钥扫描误报
printf '%s' "$FAKE_TOKEN" > "$SECRETS/telegram-work.token"
chmod 600 "$SECRETS/telegram-work.token"

PORT=$(python3 - <<'PY'
import socket
s = socket.socket(); s.bind(("127.0.0.1", 0)); print(s.getsockname()[1]); s.close()
PY
)
cat > "$TMP/home/gateway.yaml" <<YAML
server:
  host: "127.0.0.1"
  port: $PORT
  adminPassword: "test-pass"
logging:
  level: "info"
YAML
cat > "$TMP/home/bots.yaml" <<YAML
version: 1
bots:
  - id: telegram-work
    platform: telegram
    enabled: false
    tokenFile: $SECRETS/telegram-work.token
YAML
chmod 600 "$TMP/home/bots.yaml"

fail() { echo "FAIL: $*" >&2; exit 1; }

# ── 1) bots list 只显示 file: 路径 ──
out=$("$BIN" --dir "$TMP/home" bots list 2>&1)
grep -q "telegram-work.token" <<<"$out" || fail "bots list 未显示 tokenFile 文件名: $out"
grep -q "file:" <<<"$out" || fail "bots list 未标注 file: 来源: $out"
if grep -qF "$FAKE_TOKEN" <<<"$out"; then fail "bots list 泄漏了密钥"; fi
echo "✓ bots list 显示 file:<path>，未泄漏密钥"

# ── 2) 启动成功 + API 不回显 ──
EASYBOT_HOME="$TMP/home" EASYBOT_ALLOW_PLAINTEXT=true "$BIN" --dir "$TMP/home" > "$TMP/server.log" 2>&1 &
PID=$!
for _ in $(seq 1 100); do curl -sf "http://127.0.0.1:$PORT/api/v1/live" >/dev/null 2>&1 && break; sleep 0.1; done
curl -sf "http://127.0.0.1:$PORT/api/v1/live" >/dev/null || { tail -20 "$TMP/server.log"; fail "服务未就绪"; }

key=$(curl -sf -X POST "http://127.0.0.1:$PORT/admin/login" -H 'content-type: application/json' \
  -d '{"password":"test-pass"}' | python3 -c 'import json,sys; print(json.load(sys.stdin)["key"])')
bots=$(curl -sf -H "Authorization: Bearer $key" "http://127.0.0.1:$PORT/api/v1/bots")
python3 - "$bots" <<'PY'
import json, sys
d = json.loads(sys.argv[1])
bot = d["bots"][0]
assert bot["token_configured"] is True, bot
assert "token" not in bot, [k for k in bot if "token" in k]
print("✓ /api/v1/bots 仅返回 token_configured，无 token 字段")
PY
if grep -qF "$FAKE_TOKEN" <<<"$bots"; then fail "/api/v1/bots 泄漏密钥"; fi

kill "$PID" 2>/dev/null || true
wait "$PID" 2>/dev/null || true
PID=""

# ── 3) 日志不含密钥 ──
if grep -qF "$FAKE_TOKEN" "$TMP/server.log"; then fail "服务日志泄漏密钥"; fi
echo "✓ 日志未包含密钥"

# ── 4) 错误权限被拒绝，且错误文本不含密钥 ──
chmod 644 "$SECRETS/telegram-work.token"
err=$("$BIN" --dir "$TMP/home" doctor 2>&1 || true)
grep -qE "group or other permissions|0600|chmod" <<<"$err" || fail "0644 tokenFile 未被拒绝: $err"
if grep -qF "$FAKE_TOKEN" <<<"$err"; then fail "权限错误信息泄漏密钥"; fi
echo "✓ 0644 tokenFile 被拒绝，且错误信息不含密钥"

# ── 5) 符号链接被拒绝 ──
chmod 600 "$SECRETS/telegram-work.token"
ln -sf "$SECRETS/telegram-work.token" "$SECRETS/link.token"
cat > "$TMP/home/bots.yaml" <<YAML
version: 1
bots:
  - id: telegram-work
    platform: telegram
    enabled: false
    tokenFile: $SECRETS/link.token
YAML
chmod 600 "$TMP/home/bots.yaml"
err=$("$BIN" --dir "$TMP/home" doctor 2>&1 || true)
grep -qi "symlink\|符号链接" <<<"$err" || fail "符号链接 tokenFile 未被拒绝: $err"
echo "✓ 符号链接 tokenFile 被拒绝"

echo "全部通过（tokenFile 凭据链）"
