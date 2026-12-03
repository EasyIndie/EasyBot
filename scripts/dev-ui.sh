#!/usr/bin/env bash
# 管理后台本地开发服务器（改 JS/CSS 不用重新编译）
#
#   make ui                                  # 自动选空闲端口（默认从 8080 起找）
#   EASYBOT_DEV_PORT=9090 make ui            # 指定端口（占用时自动顺延）
#   EASYBOT_DEV_PORT=9090 EASYBOT_DEV_STRICT_PORT=1 make ui   # 占用即报错
#
# 原理：debug 构建下设置 EASYBOT_DEV_ASSETS=1，`GET /admin` 会**每次请求**
# 从 templates/ 重新拼装（layout + js/*.js + css/*.css），页面还会轮询
# /admin/_dev/revision 自动刷新。所以：
#
#   1) 改 crates/easybot-api/templates/js/23-bots.js
#   2) 保存 → 浏览器 1 秒内自动刷新 → 立刻看到效果
#
# 只有改 **Rust** 代码才需要重启（cargo 会重新编译）。
set -euo pipefail

ROOT=$(git rev-parse --show-toplevel 2>/dev/null || pwd)
cd "$ROOT"

# 在 Windows 主机上执行时自动走 WSL（项目约定：cargo 只在 WSL 里）。
# wsl.exe 会自动把当前工作目录翻译成 /mnt/...；端口/密码显式透传
# （WSL 不会继承任意 Windows 环境变量）。
if ! command -v cargo >/dev/null 2>&1; then
  if command -v wsl >/dev/null 2>&1; then
    exec wsl -e bash -lc "EASYBOT_DEV_PORT='${EASYBOT_DEV_PORT:-8080}' EASYBOT_DEV_PASSWORD='${EASYBOT_DEV_PASSWORD:-devpass}' EASYBOT_DEV_STRICT_PORT='${EASYBOT_DEV_STRICT_PORT:-0}' bash scripts/dev-ui.sh"
  fi
  echo "ERROR: 找不到 cargo（也不在 WSL 环境中）" >&2
  exit 1
fi

# 默认放 Linux 侧（ext4）：/mnt/e 是 9p/drvfs，chmod 不持久，
# bots.yaml 的 0600 校验会直接拒绝启动（"must not grant group or other permissions"）。
HOME_DIR=${EASYBOT_DEV_HOME:-${XDG_CACHE_HOME:-$HOME/.cache}/easybot-dev-ui}
PREFERRED_PORT=${EASYBOT_DEV_PORT:-8080}
PASSWORD=${EASYBOT_DEV_PASSWORD:-devpass}
STRICT=${EASYBOT_DEV_STRICT_PORT:-0}
mkdir -p "$HOME_DIR"
# 旧目录（例如曾经把 EASYBOT_DEV_HOME 指向 /mnt/e）可能留下 0644 的 bots.yaml
if [ -f "$HOME_DIR/bots.yaml" ]; then
  chmod 600 "$HOME_DIR/bots.yaml" 2>/dev/null || true
fi

# 端口占用检查（优先用 python3 精确探测「能否绑定」，退回 /dev/tcp）
port_in_use() {
  local port=$1
  if command -v python3 >/dev/null 2>&1; then
    python3 - "$port" <<'PY'
import socket, sys
port = int(sys.argv[1])
s = socket.socket()
s.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
try:
    s.bind(("127.0.0.1", port))
except OSError:
    sys.exit(0)   # 占用
finally:
    s.close()
sys.exit(1)       # 空闲
PY
  else
    (exec 3<>"/dev/tcp/127.0.0.1/$port") 2>/dev/null && exec 3>&- && return 0
    return 1
  fi
}

PORT=$PREFERRED_PORT
if port_in_use "$PORT"; then
  if [ "$STRICT" = "1" ]; then
    echo "✗ 端口 $PORT 已被占用（EASYBOT_DEV_STRICT_PORT=1）。" >&2
    echo "  换个端口：EASYBOT_DEV_PORT=9090 make ui" >&2
    echo "  看占用者：ss -ltnp | grep :$PORT" >&2
    exit 1
  fi
  # 从优先端口往上找 40 个空闲端口
  found=""
  for candidate in $(seq "$PREFERRED_PORT" $((PREFERRED_PORT + 40))); do
    if ! port_in_use "$candidate"; then found=$candidate; break; fi
  done
  [ -n "$found" ] || {
    echo "✗ 从 $PREFERRED_PORT 起 40 个端口都被占用，请用 EASYBOT_DEV_PORT 指定其他端口。" >&2
    exit 1
  }
  echo "⚠ 端口 $PORT 已被占用（可能是 Docker / 已运行的网关），改用 $found"
  PORT=$found
fi

# 写/更新最小配置（每次运行都对齐端口与密码，避免沿用旧端口再次冲突）
cat > "$HOME_DIR/gateway.yaml" <<YAML
server:
  host: "127.0.0.1"
  port: $PORT
  adminPassword: "$PASSWORD"
logging:
  level: "info"
api:
  raw_payload_enabled: true
YAML

echo
echo "───────────────────────────────────────────────"
echo " 管理后台（热模板）: http://127.0.0.1:$PORT/admin"
echo " 密码             : $PASSWORD"
echo " 数据目录         : $HOME_DIR"
echo
echo " 改 templates/js/*.js 或 css/*.css → 保存 → 浏览器自动刷新"
echo " 改 Rust 代码 → 需重启本脚本（cargo 会重新编译）"
echo "───────────────────────────────────────────────"
echo

EASYBOT_HOME="$HOME_DIR" \
EASYBOT_DEV_ASSETS=1 \
EASYBOT_ALLOW_PLAINTEXT=true \
EASYBOT_PORT="$PORT" \
  cargo run -p easybot-bin --features "default,plugin-system" -- --dir "$HOME_DIR" --debug
