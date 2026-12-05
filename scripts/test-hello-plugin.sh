#!/usr/bin/env bash
# easybot-hello-adapter 冒烟测试（端到端，跑在真实网关上）
#
# 用法：
#   bash scripts/test-hello-plugin.sh                       # 默认 http://127.0.0.1:18080
#   EASYBOT_URL=http://127.0.0.1:18080 EASYBOT_ADMIN_PASSWORD=test-pass \
#     bash scripts/test-hello-plugin.sh
#
# 前置：
#   1. 网关已启动（`bash scripts/testenv.sh start` 或生产实例）
#   2. 插件已安装：`easybot plugin install EasyIndie/easybot-hello-adapter`
#
# 覆盖：插件加载 → 建实例 → 连接 → 发消息（含合成 message_id + 插件日志）
#       → 寻址提示 → 停用/启用 → 删除。全程不碰真实平台、不需要凭据。
set -uo pipefail

BASE="${EASYBOT_URL:-http://127.0.0.1:18080}"
PASSWORD="${EASYBOT_ADMIN_PASSWORD:-test-pass}"
PLUGIN="${EASYBOT_HELLO_PLUGIN:-easybot-hello-adapter}"
BOT_ID="${EASYBOT_HELLO_BOT:-hello-smoke}"

pass=0
fail=0
ok() { printf '  \033[32mOK\033[0m   %s\n' "$1"; pass=$((pass + 1)); }
no() { printf '  \033[31mFAIL\033[0m %s\n' "$1"; fail=$((fail + 1)); }
check() { if [ "$1" = "1" ]; then ok "$2"; else no "$2 ${3:-}"; fi; }

# ── 登录（限流 5/min，遇到 429 退避重试）────────────────────
login() {
  local attempt body
  for attempt in 1 2 3 4 5; do
    body=$(curl -sS -X POST "$BASE/admin/login" \
      -H 'Content-Type: application/json' \
      -d "{\"password\":\"$PASSWORD\"}")
    KEY=$(printf '%s' "$body" | sed -n 's/.*"key":"\([^"]*\)".*/\1/p')
    [ -n "$KEY" ] && return 0
    case "$body" in
      *429*|*rate*) sleep 13 ;;
      *) break ;;
    esac
  done
  printf '登录失败：%s\n' "$body" >&2
  return 1
}

api() { # api METHOD PATH [BODY]
  local method="$1" path="$2" data="${3:-}"
  if [ -n "$data" ]; then
    curl -sS -o /tmp/hello-plugin-body -w '%{http_code}' -X "$method" "$BASE$path" \
      -H "Authorization: Bearer $KEY" -H 'Content-Type: application/json' -d "$data"
  else
    curl -sS -o /tmp/hello-plugin-body -w '%{http_code}' -X "$method" "$BASE$path" \
      -H "Authorization: Bearer $KEY"
  fi
}
body() { cat /tmp/hello-plugin-body; }

printf '\n\033[1measybot-hello-adapter 冒烟测试\033[0m  (%s)\n\n' "$BASE"

login || exit 1
ok "管理员登录"

# ── 1) 平台已注册（插件已加载）──────────────────────────────
code=$(api GET /api/v1/bots/platforms)
has_platform=$(body | grep -c "\"platform\":\"$PLUGIN\"" || true)
check "$([ "$code" = "200" ] && [ "$has_platform" -ge 1 ] && echo 1 || echo 0)" \
  "平台 $PLUGIN 已注册（插件已加载）" "(HTTP $code)"

plugin_name=$(body | python3 -c "
import json,sys
data = json.load(sys.stdin)
for t in data.get('types', []):
    if t.get('platform') == '$PLUGIN':
        print(t.get('plugin') or '')
" 2>/dev/null)
check "$([ "$plugin_name" = "$PLUGIN" ] && echo 1 || echo 0)" \
  "平台来源标注为插件 '$PLUGIN'" "(got '$plugin_name')"

# ── 2) 建实例（幂等：已存在则复用）──────────────────────────
api DELETE "/api/v1/bots/$BOT_ID" >/dev/null 2>&1
code=$(api POST /api/v1/bots "{\"id\":\"$BOT_ID\",\"platform\":\"$PLUGIN\",\"enabled\":true}")
check "$([ "$code" = "202" ] || [ "$code" = "200" ] && echo 1 || echo 0)" \
  "创建实例 $BOT_ID" "(HTTP $code)"

# ── 3) 等待连接（无需任何凭据）──────────────────────────────
connected=0
for _ in $(seq 1 20); do
  api GET "/api/v1/bots?limit=100" >/dev/null
  if body | python3 -c "
import json,sys
bots = json.load(sys.stdin).get('bots', [])
sys.exit(0 if any(b['id']=='$BOT_ID' and b['connected'] for b in bots) else 1)
" 2>/dev/null; then
    connected=1
    break
  fi
  sleep 1
done
check "$connected" "实例已连接（无凭据，加载即 Connected）"

# ── 4) 发送：合成 message_id + 插件日志 ─────────────────────
code=$(api POST /api/v1/messages/send "{\"target\":\"$BOT_ID:smoke-room\",\"text\":\"smoke ping\"}")
message_id=$(body | python3 -c "
import json,sys
try: print(json.load(sys.stdin).get('messageId') or '')
except Exception: print('')
" 2>/dev/null)
check "$([ "$code" = "200" ] && [ "$message_id" = "$PLUGIN-smoke-room" ] && echo 1 || echo 0)" \
  "发送成功且 message_id = $PLUGIN-smoke-room" "(HTTP $code, id=$message_id)"

# ── 5) 出站消息已落库（会话/历史）───────────────────────────
api GET '/api/v1/messages?limit=20' >/dev/null
has_history=$(body | python3 -c "
import json,sys
msgs = json.load(sys.stdin).get('messages', [])
print(1 if any(m.get('bot_id')=='$BOT_ID' and m.get('text')=='smoke ping' for m in msgs) else 0)
" 2>/dev/null)
check "$has_history" "出站消息已写入历史（bot_id=$BOT_ID）"

# ── 6) 寻址提示：首段写平台名 → 明确 400（不是 503）─────────
code=$(api POST /api/v1/messages/send "{\"target\":\"$PLUGIN:smoke-room\",\"text\":\"wrong target\"}")
hint=$(body | grep -c 'bot id' || true)
check "$([ "$code" = "400" ] && [ "$hint" -ge 1 ] && echo 1 || echo 0)" \
  "target 首段写成平台名时返回 400 + 提示改用 bot id" "(HTTP $code)"

# ── 7) 停用 / 启用（立即生效，无需重启）─────────────────────
# 语义：PATCH 改 bots.yaml 的 enabled，start/stop 立即生效
code=$(api PATCH "/api/v1/bots/$BOT_ID" '{"enabled":false}')
put_ok=$([ "$code" = "200" ] && echo 1 || echo 0)
code=$(api POST "/api/v1/bots/$BOT_ID/stop")
case "$code" in 200|202) stop_ok=1 ;; *) stop_ok=0 ;; esac
check "$([ "$put_ok" = "1" ] && [ "$stop_ok" = "1" ] && echo 1 || echo 0)" \
  "停用实例（enabled=false + stop）" "(PATCH=$put_ok, stop HTTP $code)"
sleep 1
api GET "/api/v1/bots?limit=100" >/dev/null
stopped=$(body | python3 -c "
import json,sys
print(1 if any(b['id']=='$BOT_ID' and not b['connected'] and not b['enabled'] for b in json.load(sys.stdin).get('bots', [])) else 0)
" 2>/dev/null)
check "$stopped" "停用后不再连接"

code=$(api PATCH "/api/v1/bots/$BOT_ID" '{"enabled":true}')
put_ok=$([ "$code" = "200" ] && echo 1 || echo 0)
code=$(api POST "/api/v1/bots/$BOT_ID/start")
case "$code" in 200|202) start_ok=1 ;; *) start_ok=0 ;; esac
check "$([ "$put_ok" = "1" ] && [ "$start_ok" = "1" ] && echo 1 || echo 0)" \
  "启用实例（enabled=true + start，幂等）" "(PATCH=$put_ok, start HTTP $code)"
reconnected=0
for _ in $(seq 1 15); do
  api GET "/api/v1/bots?limit=100" >/dev/null
  if body | python3 -c "
import json,sys
sys.exit(0 if any(b['id']=='$BOT_ID' and b['connected'] for b in json.load(sys.stdin).get('bots', [])) else 1)
" 2>/dev/null; then reconnected=1; break; fi
  sleep 1
done
check "$reconnected" "启用后自动重连"

# ── 8) 清理 ────────────────────────────────────────────────
code=$(api DELETE "/api/v1/bots/$BOT_ID")
check "$([ "$code" = "200" ] || [ "$code" = "204" ] && echo 1 || echo 0)" "删除实例" "(HTTP $code)"

printf '\n结果：%d 通过, %d 失败\n\n' "$pass" "$fail"
[ "$fail" -eq 0 ] || exit 1
printf '提示：插件回显事件（message.inbound）的 payload 是简化版，宿主会忽略并\n'
printf '      只在首次打一条 WARN —— 契约见 docs/16 plugin-guide.md「事件契约」。\n\n'
