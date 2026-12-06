#!/usr/bin/env bash
# 测试环境一站式命令（SOP 的执行层）
#
#   bash scripts/testenv.sh secrets             # 录入/补充凭据（不回显、不进历史）
#   bash scripts/testenv.sh init                # 生成 gateway.yaml + bots.yaml（占用中的会自动 disabled）
#   bash scripts/testenv.sh check               # 权限 + 本机占用 + doctor
#   bash scripts/testenv.sh start|stop|status
#   bash scripts/testenv.sh host 0.0.0.0        # 只改监听地址（含局域网访问），不动 bots.yaml
#   bash scripts/testenv.sh verify              # 启动 → 隔离矩阵 → 泄漏审计
#   bash scripts/testenv.sh e2e [--timeout 180] # 双向回环：你发一条 → 自动回复 → 校验
#   bash scripts/testenv.sh web                 # 页面/DOM 契约/OpenAPI 审计 + 写操作全流程
#   bash scripts/testenv.sh clean --yes         # 删除测试 home（含凭据）
#
# 约定：
#   EASYBOT_TEST_HOME   默认 ~/.easybot-test（Linux 侧 ext4，保证 0600 生效）
#   EASYBOT_TEST_SECRETS 默认 $HOME/secrets
#   EASYBOT_TEST_PASSWORD 默认 test-pass（仅本机 127.0.0.1 监听）
#   EASYBOT_TEST_HOST   默认 127.0.0.1；设 0.0.0.0 可让局域网设备访问（见下方安全提示）
#
# 安全红线：凭据只存在 secrets/*.token（0600）；本脚本与 testenv/*.py 只读文件名，
# 从不打印凭据值；所有输出都经过脱敏。
#
# 局域网访问（可选）：
#   EASYBOT_TEST_HOST=0.0.0.0 bash scripts/testenv.sh init --force
#   EASYBOT_TEST_HOST=0.0.0.0 bash scripts/testenv.sh start
# 监听会变成 0.0.0.0，脚本会列出可用地址。**注意**：管理后台是 HTTP，
# 同网段任何人都能抓到登录口令；仅限受信网络，且请把 EASYBOT_TEST_PASSWORD
# 改成非默认值。用完记得 stop。
set -euo pipefail

ROOT=$(git rev-parse --show-toplevel 2>/dev/null || pwd)
cd "$ROOT"

HOME_DIR=${EASYBOT_TEST_HOME:-$HOME/.easybot-test}
SECRETS_DIR=${EASYBOT_TEST_SECRETS:-$HOME_DIR/secrets}
PASSWORD=${EASYBOT_TEST_PASSWORD:-test-pass}
# 监听地址：默认仅本机；0.0.0.0 用于局域网访问（见文件头安全提示）
LISTEN_HOST=${EASYBOT_TEST_HOST:-127.0.0.1}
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

# 配置文件里实际的监听地址（init 时写入；start 时以文件为准，避免两者不一致）
configured_host() {
  local host
  host=$(sed -nE 's/^[[:space:]]*host:[[:space:]]*"?([^"#]+)"?.*/\1/p' "$HOME_DIR/gateway.yaml" 2>/dev/null | head -1)
  host=$(printf '%s' "${host:-127.0.0.1}" | tr -d '[:space:]')
  printf '%s' "${host:-127.0.0.1}"
}

# 一轮验收里只登录一次：/admin/login 有速率限制（5/min、burst 2），
# 连续跑 status → isolation → leak_audit 各登录一次就会自己把自己限流成 429，
# 看起来像「验收失败」。这里签一次会话并导出给子脚本（_auth.py 会复用它）。
ensure_admin_key() {
  if [ -n "${EASYBOT_TEST_KEY:-}" ]; then
    return 0
  fi
  local key
  if key=$(python3 - "$(base_url)" "$PASSWORD" <<'PY'
import sys
sys.path.insert(0, "scripts/testenv")
from _auth import LoginError, login
try:
    print(login(sys.argv[1].rstrip("/"), sys.argv[2]))
except LoginError as error:
    print(f"ERROR: {error}", file=sys.stderr)
    raise SystemExit(1)
PY
  ); then
    export EASYBOT_TEST_KEY="$key"
  else
    die "获取管理会话失败（见上），确认实例在运行：bash scripts/testenv.sh start"
  fi
}

# 非回环监听时列出可访问地址（用于提示，不参与任何校验）
print_access_urls() {
  local port=$1 host=$2
  echo "  本机      : http://127.0.0.1:$port/admin"
  if [ "$host" = "0.0.0.0" ] || [ "$host" = "::" ]; then
    local addrs
    # 排除回环、链路本地、docker/br 网桥（172.17-31）、VPN/虚拟网卡常用基准段
    # （198.18/15）与 WSL mirrored 标记地址（10.255.255.254）——
    # 把它们列成「局域网」只会让用户点到打不开的地址。
    addrs=$(hostname -I 2>/dev/null | tr ' ' '\n' \
      | grep -E '^[0-9]+\.[0-9]+\.[0-9]+\.[0-9]+$' \
      | grep -vE '^127\.|^169\.254\.|^10\.255\.255\.254$|^172\.(1[7-9]|2[0-9]|3[01])\.|^198\.1[89]\.' || true)
    if [ -n "$addrs" ]; then
      for addr in $addrs; do
        echo "  局域网    : http://$addr:$port/admin"
      done
    else
      echo "  局域网    : （未探测到非回环 IPv4，用 \`ip -4 addr\` 自行确认）"
    fi
    if grep -qi microsoft /proc/version 2>/dev/null; then
      echo "  WSL2 提示 : bash scripts/lan-expose.sh status  # 自动判断是否需要 Windows 侧端口转发"
    fi
  fi
}

# 非回环监听的安全提示（HTTP 明文 + 测试口令）
warn_if_exposed() {
  local host=$1
  if [ "$host" = "0.0.0.0" ] || [ "$host" = "::" ]; then
    echo
    echo "  ⚠ 管理后台监听在所有网卡（$host）："
    echo "    - 传输是 HTTP 明文，同网段任何人都能截获登录口令与 API Key；"
    echo "    - 仅用于受信网络（家里的 LAN / 隔离测试网段），不要暴露到公网；"
    if [ "$PASSWORD" = "test-pass" ]; then
      echo "    - 当前仍是默认口令 test-pass；对外开放请先设置 EASYBOT_TEST_PASSWORD=<强口令>"
    fi
    echo "    - 用完执行：bash scripts/testenv.sh stop"
    echo "    - 只想切回本机监听：bash scripts/testenv.sh host 127.0.0.1"
    echo
  fi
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
  if [ -f "$HOME_DIR/bots.yaml" ] && [ "$force" = "1" ]; then
    # 重建会用 secrets/ 全量推导，手填的 extra.app_id / 插件 bot / enabled 会丢 ——
    # 先留一份备份，至少能人工比对恢复。
    local backup
    backup="$HOME_DIR/bots.yaml.bak-$(date +%Y%m%d-%H%M%S)"
    cp "$HOME_DIR/bots.yaml" "$backup"
    chmod 600 "$backup" 2>/dev/null || true
    info "已备份现有 bots.yaml → $(basename "$backup")"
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
    --host "$LISTEN_HOST" \
    ${PORT_ARG:+--port "$PORT_ARG"} --occupied "$occupied" > "$HOME_DIR/testenv.json"
  python3 - "$HOME_DIR/testenv.json" <<'PY'
import json, sys
d = json.load(open(sys.argv[1]))
host = d.get('host', '127.0.0.1')
print(f"» home={d['home']} port={d['port']} host={host} password={d['password']}")
if host not in ('127.0.0.1', 'localhost'):
    print("  ⚠ 监听在所有网卡：管理后台是 HTTP，仅限受信网络（见 docs/other/test-env-sop.md §7）")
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
  local listen; listen=$(configured_host)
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
  if [ "$listen" != "127.0.0.1" ] && [ "$listen" != "localhost" ]; then
    print_access_urls "$port" "$listen"
    warn_if_exposed "$listen"
  fi
}

# 只改监听地址：不动 bots.yaml（避免 init --force 重建导致手填字段丢失）
cmd_host() {
  local addr=${1:-}
  [ -n "$addr" ] || die "用法: bash scripts/testenv.sh host 127.0.0.1|0.0.0.0"
  [ -f "$HOME_DIR/gateway.yaml" ] || die "gateway.yaml 不存在，先执行: bash scripts/testenv.sh init"
  local was_running=0
  is_running && was_running=1
  python3 - "$HOME_DIR/gateway.yaml" "$addr" <<'PY'
import pathlib, re, sys
path = pathlib.Path(sys.argv[1])
addr = sys.argv[2]
text = path.read_text(encoding='utf-8')
if re.search(r'^\s*host:\s*', text, re.M):
    text = re.sub(r'^(\s*host:\s*).*$', lambda m: f'{m.group(1)}"{addr}"', text, count=1, flags=re.M)
else:
    text = text.replace('server:', f'server:\n  host: "{addr}"', 1)
path.write_text(text, encoding='utf-8')
PY
  info "监听地址已改为 $addr"
  if [ "$was_running" = "1" ]; then
    info "重启使配置生效…"
    cmd_stop
    cmd_start
  else
    info "下次 start 生效：bash scripts/testenv.sh start"
  fi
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
  ensure_admin_key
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
  ensure_admin_key
  echo
  python3 scripts/testenv/status.py "$url" "$PASSWORD" || true
  echo
  info "隔离矩阵"
  local rc=0
  # 传参给 isolation（支持 --allow-partial：已知某 bot 凭据待换时仍能看其余矩阵结果）
  python3 scripts/testenv/isolation.py "$url" "$PASSWORD" "$@" || rc=1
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
  ensure_admin_key
  local url; url=$(base_url)
  python3 scripts/testenv/e2e.py "$url" "$PASSWORD" "$@"
}

cmd_web() {
  need_bin
  cmd_start
  ensure_admin_key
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
  host) shift; cmd_host "$@" ;;
  verify) shift; cmd_verify "$@" ;;
  e2e) shift; cmd_e2e "$@" ;;
  web) shift; cmd_web "$@" ;;
  clean) shift; cmd_clean "$@" ;;
  help|--help|-h)
    sed -n '2,28p' "$0"
    ;;
  *) die "未知子命令: $1（可用：secrets init check start stop status host verify e2e web clean）" ;;
esac
