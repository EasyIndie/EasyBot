#!/usr/bin/env bash
# 测试环境一站式命令（SOP 的执行层）
#
#   bash scripts/testenv.sh secrets             # 录入/补充凭据（不回显、不进历史）
#   bash scripts/testenv.sh init                # 生成 gateway.yaml + bots.yaml（占用中的会自动 disabled）
#   bash scripts/testenv.sh check               # 权限 + 本机占用 + doctor
#   bash scripts/testenv.sh start|stop|status
#   bash scripts/testenv.sh verify              # 启动 → 隔离矩阵 → 泄漏审计
#   bash scripts/testenv.sh e2e [--timeout 180] # 双向回环：你发一条 → 自动回复 → 校验
#   bash scripts/testenv.sh web                 # 页面/DOM 契约/OpenAPI 审计 + 写操作全流程
#   bash scripts/testenv.sh clean --yes         # 删除测试 home（含凭据）
#
# 约定：
#   EASYBOT_TEST_HOME   默认 ~/.easybot-test（Linux 侧 ext4，保证 0600 生效）
#   EASYBOT_TEST_SECRETS 默认 $HOME/secrets
#   EASYBOT_TEST_PASSWORD 默认 test-pass（仅本机 127.0.0.1 监听）
#
# 安全红线：凭据只存在 secrets/*.token（0600）；本脚本与 testenv/*.py 只读文件名，
# 从不打印凭据值；所有输出都经过脱敏。
set -euo pipefail

ROOT=$(git rev-parse --show-toplevel 2>/dev/null || pwd)
cd "$ROOT"

HOME_DIR=${EASYBOT_TEST_HOME:-$HOME/.easybot-test}
SECRETS_DIR=${EASYBOT_TEST_SECRETS:-$HOME_DIR/secrets}
PASSWORD=${EASYBOT_TEST_PASSWORD:-test-pass}
BIN=${EASYBOT_BIN:-$ROOT/target/debug/easybot}
PID_FILE="$HOME_DIR/testenv.pid"
URL_FILE="$HOME_DIR/testenv.url"

die() { echo "ERROR: $*" >&2; exit 1; }
info() { echo "» $*"; }

need_bin() {
  [ -x "$BIN" ] || die "缺少 $BIN（先 cargo build --features \"default,plugin-system\"）"
}

base_url() {
  [ -f "$URL_FILE" ] && cat "$URL_FILE" || echo "http://127.0.0.1:18080"
}

is_running() {
  [ -f "$PID_FILE" ] && kill -0 "$(cat "$PID_FILE")" 2>/dev/null
}

cmd_secrets() {
  bash scripts/setup-test-secrets.sh --dir "$SECRETS_DIR" "$@"
}

cmd_init() {
  local force=0
  while [ $# -gt 0 ]; do
    case "$1" in
      --force) force=1 ;;
      --port) PORT_ARG=$2; shift ;;
      *) die "未知参数: $1" ;;
    esac
    shift
  done
  [ -d "$SECRETS_DIR" ] || die "$SECRETS_DIR 不存在，先执行: bash scripts/testenv.sh secrets"
  if [ -f "$HOME_DIR/bots.yaml" ] && [ "$force" != "1" ]; then
    info "bots.yaml 已存在，保留原文件（重新生成请加 --force）"
  fi

  # 占用检测：被其它实例持有的凭据默认 disabled，避免与生产抢同一 bot 会话
  local occupied=""
  if out=$(python3 scripts/testenv/occupancy.py "$SECRETS_DIR"); then
    info "凭据占用检查：全部空闲"
  else
    occupied=$(printf '%s' "$out" | python3 -c 'import json,sys; d=json.load(sys.stdin); print(",".join(sorted(d["occupied"])))')
    printf '%s' "$out" | python3 -c '
import json,sys
d=json.load(sys.stdin)
for bot, owners in sorted(d["occupied"].items()):
    print(f"  ! {bot} 正被 {owners[0]} 占用 → 写成 enabled: false")
'
  fi

  python3 scripts/testenv/gen_config.py \
    --home "$HOME_DIR" --secrets "$SECRETS_DIR" --password "$PASSWORD" \
    ${PORT_ARG:+--port "$PORT_ARG"} --occupied "$occupied" > "$HOME_DIR/testenv.json"
  python3 - "$HOME_DIR/testenv.json" <<'PY'
import json, sys
d = json.load(open(sys.argv[1]))
print(f"» home={d['home']} port={d['port']} password={d['password']}")
for b in d["bots"]:
    print(f"  {'enabled ' if b['enabled'] else 'disabled'} {b['id']:18} {b['platform']}")
PY
  rm -f "$HOME_DIR/testenv.json"
}

cmd_check() {
  need_bin
  info "1/3 凭据权限"
  bash scripts/setup-test-secrets.sh --dir "$SECRETS_DIR" --verify || die "凭据权限有问题"
  info "2/3 本机占用（生产容器/进程是否在用同一凭据）"
  if out=$(python3 scripts/testenv/occupancy.py "$SECRETS_DIR"); then
    info "全部空闲"
  else
    printf '%s' "$out" | python3 -c '
import json,sys
d=json.load(sys.stdin)
for bot, owners in sorted(d["occupied"].items()):
    print(f"  ! {bot}: {owners[0]}")
print("  → 若要用这些 bot，需先停对应容器/进程（见 docs/other/test-env-sop.md §4）")
'
  fi
  info "3/3 doctor"
  "$BIN" --dir "$HOME_DIR" doctor 2>&1 | tail -6
}

cmd_start() {
  need_bin
  [ -f "$HOME_DIR/bots.yaml" ] || die "bots.yaml 不存在，先执行: bash scripts/testenv.sh init"
  if is_running; then
    info "已在运行（pid $(cat "$PID_FILE")）: $(base_url)"
    return 0
  fi
  local port
  port=$(sed -nE 's/^[[:space:]]*port:[[:space:]]*([0-9]+).*/\1/p' "$HOME_DIR/gateway.yaml" | head -1)
  port=${port:-18080}
  echo "http://127.0.0.1:$port" > "$URL_FILE"
  setsid env EASYBOT_HOME="$HOME_DIR" EASYBOT_ALLOW_PLAINTEXT=true \
    nohup "$BIN" --dir "$HOME_DIR" > "$HOME_DIR/server.log" 2>&1 < /dev/null &
  echo $! > "$PID_FILE"

  local url; url=$(base_url)
  for _ in $(seq 1 100); do
    curl -sf "$url/api/v1/live" >/dev/null 2>&1 && break
    sleep 0.2
  done
  curl -sf "$url/api/v1/live" >/dev/null || { tail -20 "$HOME_DIR/server.log"; die "启动失败"; }
  info "已启动: $url/admin（密码 $PASSWORD）"
}

cmd_stop() {
  if is_running; then
    kill "$(cat "$PID_FILE")" 2>/dev/null || true
    for _ in $(seq 1 50); do is_running || break; sleep 0.2; done
    is_running && kill -9 "$(cat "$PID_FILE")" 2>/dev/null || true
    info "已停止"
  else
    # 兜底：按命令行匹配（pid 文件丢失时）
    pkill -f "easybot --dir $HOME_DIR" 2>/dev/null && info "已停止（按命令行匹配）" || info "未在运行"
  fi
  rm -f "$PID_FILE"
}

cmd_status() {
  python3 scripts/testenv/status.py "$(base_url)" "$PASSWORD" "$@"
}

cmd_verify() {
  need_bin
  cmd_start
  info "等待所有 enabled bot 连接（最多 60s）..."
  local url; url=$(base_url)
  for _ in $(seq 1 60); do
    if python3 scripts/testenv/status.py "$url" "$PASSWORD" >/dev/null 2>&1; then break; fi
    sleep 1
  done
  echo
  python3 scripts/testenv/status.py "$url" "$PASSWORD" || true
  echo
  info "隔离矩阵"
  local rc=0
  python3 scripts/testenv/isolation.py "$url" "$PASSWORD" || rc=1
  echo
  info "泄漏审计"
  python3 scripts/testenv/leak_audit.py "$HOME_DIR" "$url" "$PASSWORD" "$BIN" || rc=1
  echo
  if [ "$rc" = "0" ]; then
    info "验收通过。结束测试：bash scripts/testenv.sh stop"
  else
    echo "验收未通过（见上）" >&2
  fi
  return "$rc"
}

cmd_e2e() {
  need_bin
  cmd_start
  local url; url=$(base_url)
  python3 scripts/testenv/e2e.py "$url" "$PASSWORD" "$@"
}

cmd_web() {
  need_bin
  cmd_start
  local url; url=$(base_url)
  local rc=0
  echo "» 页面 / DOM 契约 / API / OpenAPI 审计"
  python3 scripts/testenv/web_audit.py "$url" "$PASSWORD" "$ROOT" || rc=1
  echo
  echo "» 写操作全流程（bot/session/api-key/config）"
  python3 scripts/testenv/ui_flows.py "$url" "$PASSWORD" || rc=1
  return "$rc"
}

cmd_clean() {
  [ "${1:-}" = "--yes" ] || die "会删除 $HOME_DIR（含凭据），确认请加 --yes"
  cmd_stop
  rm -rf "$HOME_DIR"
  info "已删除 $HOME_DIR"
}

case "${1:-help}" in
  secrets) shift; cmd_secrets "$@" ;;
  init) shift; cmd_init "$@" ;;
  check) shift; cmd_check "$@" ;;
  start) shift; cmd_start "$@" ;;
  stop) shift; cmd_stop "$@" ;;
  status) shift; cmd_status "$@" ;;
  verify) shift; cmd_verify "$@" ;;
  e2e) shift; cmd_e2e "$@" ;;
  web) shift; cmd_web "$@" ;;
  clean) shift; cmd_clean "$@" ;;
  help|--help|-h)
    sed -n '2,20p' "$0"
    ;;
  *) die "未知子命令: $1（可用：secrets init check start stop status verify clean）" ;;
esac
