#!/usr/bin/env bash
# 本地测试凭据录入（不回显、不进 shell 历史、不进仓库）
#
# 设计目标：让"把真实凭据交给本机网关做多平台多 bot 测试"这件事**不需要**
# 把任何密钥贴到聊天/issue/PR 里。凭据只落在仓库外的 0600 文件，bots.yaml 用
# `tokenFile:` 引用路径 —— 密钥值只被网关进程读取。
#
# 用法：
#   bash scripts/setup-test-secrets.sh                 # 交互：逐个录入
#   bash scripts/setup-test-secrets.sh --id tg-work --platform telegram
#   bash scripts/setup-test-secrets.sh --from-env tg-work=TELEGRAM_WORK_TOKEN
#   bash scripts/setup-test-secrets.sh --from-env a=A_TOKEN b=B_TOKEN   # 一次多个（可重复 --from-env）
#   bash scripts/setup-test-secrets.sh --dir <path>    # 指定凭据目录（默认 ~/.easybot-test/secrets）
#   bash scripts/setup-test-secrets.sh --verify        # 只检查权限/完整性（可安全贴输出）
#   bash scripts/setup-test-secrets.sh --print-bots-yaml   # 打印 bots.yaml 模板（不含密钥）
#
# 换机器/整包迁移用 `scripts/testenv.sh export|bootstrap`（单文件加密包，含 app_id）。
#
# 目录（可用 EASYBOT_TEST_SECRETS 覆盖）：~/.easybot-test/secrets
#   <id>.token    主凭据（telegram/discord 的 bot token；feishu 的 app_secret；qq 的 client_secret）
#   <id>.app_id   feishu / qq 的 app_id（标识符，非密钥；单独存便于一次性生成模板）
set -euo pipefail

SECRETS_DIR=${EASYBOT_TEST_SECRETS:-$HOME/.easybot-test/secrets}
MODE=interactive
ARG_ID=""
ARG_PLATFORM=""
FROM_ENVS=()

while [ $# -gt 0 ]; do
  case "$1" in
    --verify) MODE=verify ;;
    --print-bots-yaml) MODE=print ;;
    --dir) SECRETS_DIR=${2:?}; shift ;;
    --id) ARG_ID=${2:?}; shift ;;
    --platform) ARG_PLATFORM=${2:?}; shift ;;
    --from-env) FROM_ENVS+=("${2:?--from-env 需要 id=ENV_VAR}"); shift ;;
    -h|--help) sed -n '2,21p' "$0"; exit 0 ;;
    -*) echo "未知参数: $1" >&2; exit 2 ;;
    *=*) FROM_ENVS+=("$1") ;;   # 裸 id=ENV_VAR 视为 --from-env 的续写
    *) echo "未知参数: $1" >&2; exit 2 ;;
  esac
  shift
done

PLATFORMS="telegram discord feishu qq wechat"

platform_secrets() {
  case "$1" in
    telegram) echo "token:Telegram bot token（BotFather 给的 123456:AA...）" ;;
    discord)  echo "token:Discord bot token" ;;
    feishu)   echo "app_id:飞书 app_id（cli_ 开头）"; echo "token:飞书 app_secret" ;;
    qq)       echo "app_id:QQ 机器人 AppID"; echo "token:QQ AppSecret（client_secret）" ;;
    wechat)   echo "" ;;
    *)        echo "token:主凭据" ;;
  esac
}

write_secret() {
  local dest=$1 value=$2
  local tmp
  tmp=$(mktemp "${dest}.XXXXXX")
  printf '%s' "$value" > "$tmp"
  chmod 600 "$tmp"
  mv -f "$tmp" "$dest"
}

read_secret() {
  local prompt=$1 out
  # -r: 不解释反斜杠；-s: 不回显（仅终端）；read 不写入 shell 历史
  printf '%s' "$prompt" >&2
  if [ -t 0 ]; then
    read -rs out
    printf '\n' >&2
  else
    read -r out || true
  fi
  printf '%s' "$out"
}

ensure_dir() {
  mkdir -p "$SECRETS_DIR"
  chmod 700 "$SECRETS_DIR" 2>/dev/null || true
}

verify() {
  local problems=0
  [ -d "$SECRETS_DIR" ] || { echo "✗ 目录不存在：$SECRETS_DIR（先运行本脚本录入）"; exit 1; }
  local dmode
  dmode=$(stat -c '%a' "$SECRETS_DIR" 2>/dev/null || stat -f '%Lp' "$SECRETS_DIR")
  if [ "$dmode" != "700" ]; then
    echo "⚠ 目录权限 $dmode（建议 700）：$SECRETS_DIR" >&2
    problems=$((problems + 1))
  fi
  shopt -s nullglob
  local files=("$SECRETS_DIR"/*.token "$SECRETS_DIR"/*.app_id)
  shopt -u nullglob
  if [ ${#files[@]} -eq 0 ]; then
    echo "✗ $SECRETS_DIR 下没有任何 *.token" >&2
    exit 1
  fi
  printf '%-28s %-8s %-8s %s\n' "FILE" "MODE" "BYTES" "STATUS"
  for f in "${files[@]}"; do
    local mode size status
    mode=$(stat -c '%a' "$f" 2>/dev/null || stat -f '%Lp' "$f")
    size=$(wc -c <"$f" | tr -d ' ')
    status=OK
    if [ -L "$f" ]; then status="符号链接（拒绝）"; problems=$((problems + 1)); fi
    if [ "$mode" != "600" ]; then status="权限 $mode（需 600）"; problems=$((problems + 1)); fi
    if [ "$size" -lt 8 ]; then status="内容过短（$size B）"; problems=$((problems + 1)); fi
    printf '%-28s %-8s %-8s %s\n' "$(basename "$f")" "$mode" "$size" "$status"
  done
  # 只打印文件名与状态，永远不打印内容
  if [ "$problems" -gt 0 ]; then
    echo "✗ $problems 个问题需要修复" >&2
    exit 1
  fi
  echo "✓ 权限与内容长度检查通过（未读取/未输出任何密钥值）"
}

print_bots_yaml() {
  shopt -s nullglob
  local tokens=("$SECRETS_DIR"/*.token)
  shopt -u nullglob
  [ ${#tokens[@]} -gt 0 ] || { echo "# $SECRETS_DIR 下没有 *.token" >&2; exit 1; }
  echo "version: 1"
  echo "bots:"
  for f in "${tokens[@]}"; do
    local base id appid platform
    base=$(basename "$f" .token)
    id=$base
    platform=${base%%-*}
    case "$platform" in telegram|discord|feishu|qq|wechat) ;; *) platform=telegram ;; esac
    echo "  - id: $id"
    echo "    platform: $platform"
    echo "    enabled: false          # 先 false，确认凭据无误后再改 true"
    echo "    tokenFile: $f"
    appid="$SECRETS_DIR/$base.app_id"
    if [ -f "$appid" ]; then
      echo "    extra:"
      # 必须加引号：QQ 的 AppID 是纯数字，裸写会被 YAML 解析成 number
      echo "      app_id: \"$(cat "$appid")\" "
    fi
  done
}

interactive() {
  local id=${ARG_ID} platform=${ARG_PLATFORM}
  if [ -z "$id" ]; then
    id=$(read_secret "bot id（[A-Za-z0-9_-]，例如 telegram-work）：")
  fi
  [ -n "$id" ] || { echo "✗ bot id 不能为空" >&2; exit 1; }
  if [ -z "$platform" ]; then
    echo "可选平台：$PLATFORMS" >&2
    platform=$(read_secret "platform：")
  fi
  case " $PLATFORMS " in *" $platform "*) ;; *) echo "✗ 未知平台: $platform" >&2; exit 1 ;; esac

  ensure_dir
  echo "录入 $id（$platform）。直接回车可跳过某一项；输入不会回显、不入 shell 历史。" >&2

  # 先把「要录哪些项」取成数组：若用 `while ... done < <(...)`，循环体内
  # 的 read 会从那个管道读而不是终端，导致永远读不到输入（v0.0.48 初版 bug）。
  local spec kind label value
  local specs=()
  mapfile -t specs < <(platform_secrets "$platform")
  for spec in "${specs[@]}"; do
    [ -n "$spec" ] || continue
    kind=${spec%%:*}
    label=${spec#*:}
    value=$(read_secret "  $label：")
    if [ -z "$value" ]; then
      echo "  ↷ 跳过 $kind" >&2
      continue
    fi
    write_secret "$SECRETS_DIR/$id.$kind" "$value"
    echo "  ✓ $id.$kind（$(printf '%s' "$value" | wc -c | tr -d ' ') B, 0600）" >&2
  done

  echo "" >&2
  echo "下一步：把下面这段加到 {EASYBOT_HOME}/bots.yaml（或运行 --print-bots-yaml 生成全部）" >&2
  echo "  - id: $id" >&2
  echo "    platform: $platform" >&2
  echo "    enabled: false" >&2
  if [ -f "$SECRETS_DIR/$id.token" ]; then
    echo "    tokenFile: $SECRETS_DIR/$id.token" >&2
  fi
  if [ -f "$SECRETS_DIR/$id.app_id" ]; then
    echo "    extra:" >&2
    echo "      app_id: $(cat "$SECRETS_DIR/$id.app_id")   # 标识符，非密钥" >&2
  fi
  echo "" >&2
  echo "校验：bash scripts/setup-test-secrets.sh --verify" >&2
}

import_from_env() {
  local pair id var value failed=0
  ensure_dir
  for pair in "${FROM_ENVS[@]}"; do
    id=${pair%%=*}
    var=${pair#*=}
    if [ "$id" = "$pair" ] || [ -z "$var" ]; then
      echo "✗ --from-env 需要 <id>=<ENV_VAR>，收到: $pair" >&2
      failed=1
      continue
    fi
    value=$(printenv "$var" || true)
    if [ -z "$value" ]; then
      echo "✗ 环境变量 $var 为空或不存在（$id）" >&2
      failed=1
      continue
    fi
    write_secret "$SECRETS_DIR/$id.token" "$value"
    echo "✓ $id.token（$(printf '%s' "$value" | wc -c | tr -d ' ') B, 0600）—— 值未回显"
  done
  return "$failed"
}

case "$MODE" in
  verify) verify ;;
  print) print_bots_yaml ;;
  *)
    if [ ${#FROM_ENVS[@]} -gt 0 ]; then import_from_env; else interactive; fi
    ;;
esac
