#!/usr/bin/env bash
# 测试凭据包（testenv.sh export|import）自检。
#
# 只用假凭据：不联网、不起服务、不读写 ~/.easybot-test（全部重定向到临时目录）。
# 覆盖：明文/加密往返、bot- 前缀归一、app_id、冲突与 --force、路径穿越、
#      非法 id、校验和篡改、符号链接拒写、输出不含凭据值。
set -euo pipefail

ROOT=$(cd "$(dirname "$0")/.." && pwd)
cd "$ROOT"

command -v python3 >/dev/null 2>&1 || { echo "SKIP: 需要 python3"; exit 0; }
command -v openssl >/dev/null 2>&1 || { echo "SKIP: 需要 openssl"; exit 0; }

PASS="test-bundle-pass-$(date +%s)"
TMP=$(mktemp -d)
trap 'rm -rf "$TMP"' EXIT
umask 077

pass_count=0
fail_count=0
ok() { pass_count=$((pass_count + 1)); echo "  ✓ $*"; }
bad() { fail_count=$((fail_count + 1)); echo "  ✗ $*" >&2; }
assert_file_eq() { # assert_file_eq <描述> <文件> <期望值>
  local desc=$1 file=$2 want=$3
  if [ -f "$file" ] && [ "$(cat "$file")" = "$want" ]; then
    ok "$desc"
  else
    bad "$desc（$file）"
  fi
}
mode_of() { stat -c '%a' "$1" 2>/dev/null || stat -f '%Lp' "$1"; }

# 假凭据在运行时拼出来：源码里不留任何 token 形态的字面量
fake_token() {
  python3 -c 'import hashlib,sys; print(hashlib.sha256(sys.argv[1].encode()).hexdigest()+"A"*8)' "$1"
}

SRC_HOME=$TMP/src-home
SRC=$SRC_HOME/secrets
EXPORTS=$TMP/exports
mkdir -p "$SRC" "$EXPORTS"
chmod 700 "$SRC"

TG_ONE=$(fake_token telegram-work)
TG_TWO=$(fake_token telegram-test1)
FS_APP="cli_$(fake_token feishu-app | cut -c1-16)"
FS_KEY=$(fake_token feishu-test)
DC_ONE=$(fake_token discord-test)

printf '%s' "$TG_ONE" > "$SRC/telegram-work.token"
printf '%s' "$TG_TWO" > "$SRC/bot-telegram-test1.token" # 管理后台托管命名（bot- 前缀要归一）
printf '%s' "$FS_KEY" > "$SRC/feishu-test.token"
printf '%s' "$FS_APP" > "$SRC/feishu-test.app_id"
printf '%s' "$DC_ONE" > "$SRC/discord-test.token"
printf '%s' 'not-a-secret' > "$SRC/admin_password.hash.bak-1" # 干扰项：不该进包

# 管理后台建的 bot：app_id 只存在 bots.yaml 里（不在 secrets/），导出时要从那里补
QQ_SEED=$(fake_token qq-test1)
printf '%s' "$QQ_SEED" > "$SRC/bot-qq-test1.token"
cat > "$SRC_HOME/bots.yaml" <<'YAML'
version: 1
bots:
  - id: qq-test1
    platform: qq
    enabled: true
    tokenFile: /tmp/x/secrets/bot-qq-test1.token
    dataDir: bots/qq-test1
    extra:
      app_id: "100123456"
YAML
chmod 600 "$SRC"/* "$SRC_HOME/bots.yaml"

run() { # run <home> <cmd...>：把 testenv 的全部路径重定向到临时目录
  local home=$1
  shift
  env \
    "EASYBOT_TEST_HOME=$home" \
    "EASYBOT_TEST_SECRETS=$home/secrets" \
    "EASYBOT_TEST_EXPORT_DIR=$EXPORTS" \
    "EASYBOT_TEST_BUNDLE_PASSWORD=$PASS" \
    "EASYBOT_BIN=$ROOT/target/debug/easybot" \
    bash scripts/testenv.sh "$@"
}

echo "▶ 明文包往返"
PLAIN=$EXPORTS/plain.json
if run "$SRC_HOME" export --plaintext --out "$PLAIN" >"$TMP/exp1.log" 2>&1; then
  ok "export --plaintext"
else
  bad "export --plaintext"; cat "$TMP/exp1.log" >&2
fi
DST_HOME=$TMP/dst-home
DST=$DST_HOME/secrets
if run "$DST_HOME" import --in "$PLAIN" >"$TMP/imp1.log" 2>&1; then
  ok "import 到空目录"
else
  bad "import 到空目录"; cat "$TMP/imp1.log" >&2
fi
assert_file_eq "telegram-work 内容一致" "$DST/telegram-work.token" "$TG_ONE"
assert_file_eq "bot- 前缀归一为 telegram-test1" "$DST/telegram-test1.token" "$TG_TWO"
assert_file_eq "feishu app_id 一并导入" "$DST/feishu-test.app_id" "$FS_APP"
assert_file_eq "feishu secret 内容一致" "$DST/feishu-test.token" "$FS_KEY"
assert_file_eq "bots.yaml 里的 app_id 被补进包" "$DST/qq-test1.app_id" "100123456"
assert_file_eq "bot-qq-test1 归一后内容一致" "$DST/qq-test1.token" "$QQ_SEED"
[ "$(mode_of "$DST/telegram-work.token")" = "600" ] && ok "文件权限 0600" || bad "文件权限不是 0600"
[ "$(mode_of "$DST")" = "700" ] && ok "目录权限 0700" || bad "目录权限不是 0700"
[ ! -e "$DST/admin_password.hash.bak-1" ] && ok "非凭据文件未进包" || bad "非凭据文件混进包里"

echo
echo "▶ 输出不含凭据值"
leaks=0
for log in "$TMP/exp1.log" "$TMP/imp1.log"; do
  for secret in "$TG_ONE" "$TG_TWO" "$FS_KEY" "$DC_ONE"; do
    if grep -qF "$secret" "$log"; then leaks=$((leaks + 1)); fi
  done
done
[ "$leaks" -eq 0 ] && ok "export/import 输出无凭据值" || bad "输出泄漏凭据值（$leaks 处）"

echo
echo "▶ 加密包往返"
ENC=$EXPORTS/bundle.ebx
if run "$SRC_HOME" export --out "$ENC" >"$TMP/exp2.log" 2>&1; then
  ok "export（加密）"
else
  bad "export（加密）"; cat "$TMP/exp2.log" >&2
fi
[ "$(head -c 8 "$ENC")" = "Salted__" ] && ok "包体是 openssl 加密格式" || bad "包体未加密"
grep -qF "$TG_ONE" "$ENC" && bad "加密包里出现明文 token" || ok "加密包不含明文 token"
ENC_HOME=$TMP/enc-home
if run "$ENC_HOME" import --in "$ENC" >"$TMP/imp2.log" 2>&1; then
  ok "import（加密）"
else
  bad "import（加密）"; cat "$TMP/imp2.log" >&2
fi
assert_file_eq "加密往返内容一致" "$ENC_HOME/secrets/telegram-work.token" "$TG_ONE"
if env "EASYBOT_TEST_HOME=$TMP/wrong-home" "EASYBOT_TEST_SECRETS=$TMP/wrong-home/secrets" \
  "EASYBOT_TEST_BUNDLE_PASSWORD=definitely-wrong-pass" \
  bash scripts/testenv.sh import --in "$ENC" >"$TMP/imp3.log" 2>&1; then
  bad "错误口令居然导入成功"
else
  ok "错误口令被拒绝"
fi
[ ! -e "$TMP/wrong-home/secrets/telegram-work.token" ] && ok "解密失败不落任何文件" || bad "解密失败仍写了文件"

echo
echo "▶ 冲突与 --force"
if run "$DST_HOME" import --in "$PLAIN" >"$TMP/imp4.log" 2>&1; then
  bad "重复导入未报冲突"
else
  ok "重复导入报冲突"
fi
grep -q -- "--force" "$TMP/imp4.log" && ok "冲突提示包含 --force" || bad "冲突提示缺少 --force 提示"
if run "$DST_HOME" import --in "$PLAIN" --force >"$TMP/imp5.log" 2>&1; then
  ok "--force 覆盖成功"
else
  bad "--force 覆盖失败"; cat "$TMP/imp5.log" >&2
fi
assert_file_eq "--force 后内容仍正确" "$DST/telegram-work.token" "$TG_ONE"

echo
echo "▶ 非法载荷（必须整体拒绝、不写半个文件）"
craft() { # craft <输出> <python 语句：改 doc>
  python3 - "$PLAIN" "$1" "$2" <<'PY'
import json, sys
sys.path.insert(0, "scripts/testenv")
import bundle

doc = json.load(open(sys.argv[1], encoding="utf-8"))
exec(sys.argv[3])
json.dump(doc, open(sys.argv[2], "w", encoding="utf-8"))
PY
}
reject() { # reject <描述> <载荷文件>
  local desc=$1 payload=$2 home=$TMP/reject-home
  rm -rf "$home"
  if run "$home" import --in "$payload" >/dev/null 2>&1; then
    bad "$desc：居然导入成功"
  elif find "$home" -name '*.token' 2>/dev/null | grep -q .; then
    bad "$desc：失败但留下了文件"
  else
    ok "$desc"
  fi
}
BADCASE=$TMP/bad.json
craft "$BADCASE" 'doc["bots"]=[{"id":"../evil","token":"x"*40}]; doc["checksum"]=bundle.checksum_of(doc["bots"])'
reject "路径穿越 id 被拒绝" "$BADCASE"
craft "$BADCASE" 'doc["bots"]=[{"id":"Telegram-X","token":"x"*40}]; doc["checksum"]=bundle.checksum_of(doc["bots"])'
reject "大写 id 被拒绝" "$BADCASE"
craft "$BADCASE" 'doc["bots"]=[{"id":"unknown-test","token":"x"*40}]; doc["checksum"]=bundle.checksum_of(doc["bots"])'
reject "非平台前缀 id 被拒绝" "$BADCASE"
craft "$BADCASE" 'doc["bots"]=[{"id":"telegram-a","token":"x"*40},{"id":"telegram-a","token":"y"*40}]; doc["checksum"]=bundle.checksum_of(doc["bots"])'
reject "重复 id 被拒绝" "$BADCASE"
craft "$BADCASE" 'doc["bots"][0]["token"]="tampered"+"z"*40'
reject "校验和被篡改时拒绝" "$BADCASE"
craft "$BADCASE" 'doc["bots"][0]["token"]="line1\nline2"*5; doc["checksum"]=bundle.checksum_of(doc["bots"])'
reject "多行 token 被拒绝" "$BADCASE"

echo
echo "▶ 符号链接拒写"
LINK_HOME=$TMP/link-home
mkdir -p "$LINK_HOME/secrets"
chmod 700 "$LINK_HOME/secrets"
: >"$TMP/outside.txt"
ln -s "$TMP/outside.txt" "$LINK_HOME/secrets/telegram-work.token"
if run "$LINK_HOME" import --in "$PLAIN" --force >"$TMP/imp6.log" 2>&1; then
  bad "符号链接目标居然写入成功"
else
  ok "符号链接目标被拒绝"
fi
[ ! -s "$TMP/outside.txt" ] && ok "未透过符号链接写出内容" || bad "内容被写到了链接目标"

echo
echo "▶ --only 与空目录"
ONLY=$EXPORTS/only.json
run "$SRC_HOME" export --plaintext --only telegram-work --out "$ONLY" >"$TMP/exp3.log" 2>&1 || true
count=$(python3 -c 'import json,sys; print(len(json.load(open(sys.argv[1]))["bots"]))' "$ONLY" 2>/dev/null || echo 0)
[ "$count" = "1" ] && ok "--only 只导出 1 个 bot" || bad "--only 导出数量错误（$count）"
EMPTY_HOME=$TMP/empty-home
mkdir -p "$EMPTY_HOME/secrets"
if run "$EMPTY_HOME" export --plaintext --out "$TMP/empty.json" >/dev/null 2>&1; then
  bad "空凭据目录居然导出成功"
else
  ok "空凭据目录导出失败"
fi

echo
echo "▶ setup-test-secrets --from-env 多条目（同一次导入）"
ENV_HOME=$TMP/env-home
ENV_A=$(fake_token env-a)
ENV_B=$(fake_token env-b)
if TOK_A=$ENV_A TOK_B=$ENV_B bash scripts/setup-test-secrets.sh --dir "$ENV_HOME/secrets" \
  --from-env telegram-env=TOK_A feishu-env=TOK_B >"$TMP/env1.log" 2>&1; then
  ok "--from-env 一次两条"
else
  bad "--from-env 一次两条"; cat "$TMP/env1.log" >&2
fi
assert_file_eq "第一条环境变量写入" "$ENV_HOME/secrets/telegram-env.token" "$ENV_A"
assert_file_eq "第二条（裸 id=VAR）写入" "$ENV_HOME/secrets/feishu-env.token" "$ENV_B"
if TOK_A=$ENV_A bash scripts/setup-test-secrets.sh --dir "$TMP/env-home2/secrets" \
  --from-env telegram-env2=TOK_A feishu-env2=DEFINITELY_MISSING >/dev/null 2>&1; then
  bad "缺环境变量时退出码为 0"
else
  ok "缺环境变量时非零退出"
fi

echo
echo "▶ info 不含凭据值"
if python3 scripts/testenv/bundle.py info --in "$PLAIN" >"$TMP/info.log" 2>&1; then
  ok "info 可读"
else
  bad "info 失败"
fi
info_leaks=0
for secret in "$TG_ONE" "$TG_TWO" "$FS_KEY" "$DC_ONE"; do
  if grep -qF "$secret" "$TMP/info.log"; then info_leaks=$((info_leaks + 1)); fi
done
[ "$info_leaks" -eq 0 ] && ok "info 不打印凭据值" || bad "info 泄漏凭据值"

echo
echo "通过 $pass_count 项，失败 $fail_count 项"
[ "$fail_count" -eq 0 ] || exit 1
