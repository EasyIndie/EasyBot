#!/usr/bin/env bash
# 让**局域网里的其它设备**访问 WSL 里运行的 EasyBot（Windows 主机 + WSL2）。
#
# 为什么需要它：WSL2 有两种网络模式，差别决定了「绑定 0.0.0.0 够不够」——
#   * NAT（默认）：WSL 有自己的虚拟网卡（172.x）。在 WSL 里监听 0.0.0.0 只对那张网卡
#     生效；Windows 主机能通过 localhost 访问（WSL 自带转发），但**同网段的手机/另一台
#     电脑不行** → 需要 Windows 侧 netsh portproxy + 防火墙放行。
#   * mirrored（networkingMode=mirrored）：WSL 与 Windows 共享网络栈，绑 0.0.0.0 就
#     直接是 Windows 的 0.0.0.0 → 不需要 portproxy（可能仍要放行防火墙）。
#
# 用法：
#   bash scripts/lan-expose.sh               # 显示当前模式、地址与建议
#   bash scripts/lan-expose.sh add 18080     # NAT 模式：添加转发 + 防火墙规则（弹 UAC）
#   bash scripts/lan-expose.sh remove 18080  # 撤销（不动其它 portproxy 规则）
#   bash scripts/lan-expose.sh print 18080   # 只打印需要管理员执行的命令
#
# 注意：
# - 本脚本只改 Windows 的转发/防火墙，**不改** EasyBot 配置；监听地址仍由
#   EASYBOT_TEST_HOST / EASYBOT_DEV_HOST 控制。
# - NAT 模式下 WSL 的 IP 每次重启会变 → 重启后重新 add（脚本先删后加）。
# - 非 WSL 环境不需要本脚本：直接监听 0.0.0.0 即可。
set -euo pipefail

ACTION=${1:-status}
PORT=${2:-18080}

die() { echo "ERROR: $*" >&2; exit 1; }
info() { echo "» $*"; }

in_wsl() { grep -qi microsoft /proc/version 2>/dev/null; }

powershell() {
  if command -v powershell.exe >/dev/null 2>&1; then
    powershell.exe -NoProfile -NonInteractive -Command "$1"
  else
    die "找不到 powershell.exe（不在 WSL 内？）"
  fi
}

# 所有候选 IPv4（排除回环、链路本地、WSL 的 10.255.255.254 标记、
# docker/br 网桥 172.17-31、以及 VPN/虚拟网卡常用的 198.18/15 基准段）。
candidate_ips() {
  ip -4 addr 2>/dev/null \
    | sed -nE 's/^[[:space:]]*inet ([0-9.]+)\/.*/\1/p' \
    | grep -vE '^127\.|^169\.254\.|^10\.255\.255\.254$|^172\.(1[7-9]|2[0-9]|3[01])\.|^198\.1[89]\.' \
    | sort -u
}

# 最可能的「局域网可达」地址：192.168.* > 10.* > 172.16-31.* > 其它。
# NAT 模式下只剩 WSL 自己的 172.x（Windows 能路由到它，是正确目标）；
# mirrored 模式下就是 Windows 的 LAN IP。
primary_ip() {
  local cands first
  cands=$(candidate_ips)
  for pattern in '^192\.168\.' '^10\.' '^172\.' '.'; do
    first=$(printf '%s\n' "$cands" | grep -E "$pattern" | head -1 || true)
    if [ -n "$first" ]; then
      printf '%s' "$first"
      return 0
    fi
  done
  ip -4 route get 1.1.1.1 2>/dev/null | sed -nE 's/.* src ([0-9.]+).*/\1/p' | head -1
}

# mirrored 模式的两个判据：`.wslconfig` 显式配置，或 lo 上出现 10.255.255.254
# （WSL 在 mirrored 模式下的固定标记）。
mirrored_mode() {
  for cfg in /mnt/c/Users/*/.wslconfig "$HOME/.wslconfig"; do
    [ -f "$cfg" ] || continue
    grep -qiE '^\s*networkingMode\s*=\s*mirrored' "$cfg" 2>/dev/null && return 0
  done
  ip -4 addr show lo 2>/dev/null | grep -q '10\.255\.255\.254' && return 0
  return 1
}

# 提示用的地址列表（同 candidate_ips，便于用户挑一个能通到自己的）
lan_ips() { candidate_ips; }

print_commands() {
  local ip=$1
  cat <<EOF
# 以**管理员**身份打开 PowerShell（或 CMD），执行：
netsh interface portproxy delete v4tov4 listenport=$PORT listenaddress=0.0.0.0 >\$null 2>&1
netsh interface portproxy add    v4tov4 listenport=$PORT listenaddress=0.0.0.0 connectport=$PORT connectaddress=$ip
New-NetFirewallRule -DisplayName "EasyBot dev $PORT" -Direction Inbound -Action Allow -Protocol TCP -LocalPort $PORT

# 查看 / 清理：
netsh interface portproxy show v4tov4
netsh interface portproxy delete v4tov4 listenport=$PORT listenaddress=0.0.0.0
Remove-NetFirewallRule -DisplayName "EasyBot dev $PORT"
EOF
}

if ! in_wsl; then
  info "当前不是 WSL 环境 —— 直接让应用监听 0.0.0.0 即可，不需要端口转发。"
  info "  测试实例: EASYBOT_TEST_HOST=0.0.0.0 bash scripts/testenv.sh init --force"
  info "            EASYBOT_TEST_HOST=0.0.0.0 bash scripts/testenv.sh start"
  info "  开发页面: EASYBOT_DEV_HOST=0.0.0.0 make ui"
  exit 0
fi

IP=$(primary_ip)
[ -n "$IP" ] || IP=$(lan_ips | head -1)
[ -n "$IP" ] || die "无法确定本机 IPv4（ip -4 route get 1.1.1.1 为空）"

case "$ACTION" in
  status)
    info "WSL 地址（默认路由出口）: $IP"
    OTHER=$(lan_ips | grep -vx "$IP" || true)
    if [ -n "$OTHER" ]; then
      echo "  其它地址: $(printf '%s' "$OTHER" | tr '\n' ' ')"
    fi
    echo
    if mirrored_mode; then
      info "网络模式: **mirrored**（与 Windows 共享网络栈）"
      info "  → 不需要 portproxy；应用监听 0.0.0.0 后，局域网直接用 http://$IP:$PORT/admin"
      info "  → 若访问不通，只差防火墙放行（可能需要管理员）："
      echo "     New-NetFirewallRule -DisplayName \"EasyBot dev $PORT\" -Direction Inbound -Action Allow -Protocol TCP -LocalPort $PORT"
    else
      info "网络模式: NAT（WSL 有独立虚拟网卡）"
      info "  → Windows 主机可直接 http://127.0.0.1:$PORT/admin"
      info "  → 局域网其它设备需要 Windows 侧转发到 $IP："
      echo
      print_commands "$IP"
    fi
    ;;
  print)
    print_commands "$IP"
    ;;
  add)
    if mirrored_mode; then
      info "mirrored 模式：只需放行防火墙端口 $PORT（可能弹 UAC）"
      powershell "Start-Process powershell -Verb RunAs -ArgumentList '-NoProfile','-Command','New-NetFirewallRule -DisplayName \"EasyBot dev $PORT\" -Direction Inbound -Action Allow -Protocol TCP -LocalPort $PORT'" \
        && info "已提交（UAC 确认后生效）"
      info "访问 http://$IP:$PORT/admin"
      exit 0
    fi
    info "为端口 $PORT 添加转发 → $IP（会弹 UAC 确认）"
    powershell "Start-Process powershell -Verb RunAs -ArgumentList '-NoProfile','-Command','netsh interface portproxy delete v4tov4 listenport=$PORT listenaddress=0.0.0.0 | Out-Null; netsh interface portproxy add v4tov4 listenport=$PORT listenaddress=0.0.0.0 connectport=$PORT connectaddress=$IP; New-NetFirewallRule -DisplayName \"EasyBot dev $PORT\" -Direction Inbound -Action Allow -Protocol TCP -LocalPort $PORT | Out-Null'" \
      || { print_commands "$IP"; die "提权失败；请按上面命令在管理员 PowerShell 里手动执行"; }
    info "已提交（UAC 确认后生效）"
    info "验证：powershell.exe -Command \"netsh interface portproxy show v4tov4\""
    ;;
  remove)
    info "撤销端口 $PORT 的转发与防火墙规则（会弹 UAC 确认）"
    powershell "Start-Process powershell -Verb RunAs -ArgumentList '-NoProfile','-Command','netsh interface portproxy delete v4tov4 listenport=$PORT listenaddress=0.0.0.0 | Out-Null; Remove-NetFirewallRule -DisplayName \"EasyBot dev $PORT\" -ErrorAction SilentlyContinue'" \
      || { print_commands "$IP"; die "提权失败；请按上面命令在管理员 PowerShell 里手动执行"; }
    info "已提交撤销"
    ;;
  *)
    die "未知动作: $ACTION（可用：status / add / remove / print）"
    ;;
esac
