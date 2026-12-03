#!/usr/bin/env bash
# 管理后台本地开发服务器（改 JS/CSS 不用重新编译）
#
#   make ui            # 或 bash scripts/dev-ui.sh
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
# wsl.exe 会自动把当前工作目录翻译成 /mnt/...；端口/密码显式透传（WSL 不会继承任意 Windows 环境变量）。
if ! command -v cargo >/dev/null 2>&1; then
  if command -v wsl >/dev/null 2>&1; then
    exec wsl -e bash -lc "EASYBOT_DEV_PORT='${EASYBOT_DEV_PORT:-8080}' EASYBOT_DEV_PASSWORD='${EASYBOT_DEV_PASSWORD:-devpass}' bash scripts/dev-ui.sh"
  fi
  echo "ERROR: 找不到 cargo（也不在 WSL 环境中）" >&2
  exit 1
fi

HOME_DIR=${EASYBOT_DEV_HOME:-$ROOT/target/dev-ui}
PORT=${EASYBOT_DEV_PORT:-8080}
PASSWORD=${EASYBOT_DEV_PASSWORD:-devpass}
mkdir -p "$HOME_DIR"

# 最小配置（不写 adapters:/bots，便于验证「0 bot」场景）
if [ ! -f "$HOME_DIR/gateway.yaml" ]; then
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
  echo "✓ 写入 $HOME_DIR/gateway.yaml"
fi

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
  cargo run -p easybot-bin --features "default,plugin-system" -- --dir "$HOME_DIR" --debug
