#!/usr/bin/env bash
# 生成 easybot-version.json（自动更新系统的版本清单）。
#
# 为什么抽成脚本：这段逻辑原先内联在 release.yml 里，且把
# `requires_db_migration` / `migrations` / `requires_config_migration` 硬编码为
# 空值 —— v0.0.48（schema 4→5 + bots.yaml BREAKING）发布的清单因此漏报迁移，
# `easybot check-update` 无法提示操作者。现在全部由仓库真值推导：
#   - schema 版本：crates/easybot-core/src/storage/migration.rs 的 SCHEMA_VERSION
#   - 上一版本：默认上一个 git tag（可用 PREV_TAG 覆盖）
#   - 迁移清单：MIGRATIONS 中 version > PREV_SCHEMA 的条目
#   - 破坏性变更：CHANGELOG 本版本的 `### Breaking Changes` 段，
#     以及 `### Changed` / `### Added` 段中以 `**BREAKING` 开头的条目
#
# 用法:
#   bash scripts/generate-version-manifest.sh 0.0.48            > easybot-version.json
#   bash scripts/generate-version-manifest.sh 0.0.48 v0.0.47    > easybot-version.json
set -euo pipefail

VERSION=${1:?用法: generate-version-manifest.sh <VERSION> [PREV_TAG]}
ROOT=$(git rev-parse --show-toplevel 2>/dev/null || pwd)
cd "$ROOT"

MIGRATION_RS="crates/easybot-core/src/storage/migration.rs"
PLUGIN_SDK_RS="crates/easybot-plugin-sdk/src/lib.rs"

SCHEMA_VERSION=$(sed -nE 's/^pub const SCHEMA_VERSION: i64 = ([0-9]+);$/\1/p' "$MIGRATION_RS")
# SDK 兼容性版本：v0.0.53 起规范名为 SDK_COMPATIBILITY_VERSION（EASYBOT_PLUGIN_ABI_VERSION 为兼容别名）
PLUGIN_ABI_VERSION=$(sed -nE 's/^pub const (EASYBOT_PLUGIN_ABI_VERSION|SDK_COMPATIBILITY_VERSION): u32 = ([0-9]+);$/\2/p' "$PLUGIN_SDK_RS" | head -1)
[ -n "$SCHEMA_VERSION" ] || { echo "无法从 $MIGRATION_RS 解析 SCHEMA_VERSION" >&2; exit 1; }
[ -n "$PLUGIN_ABI_VERSION" ] || { echo "无法从 $PLUGIN_SDK_RS 解析 EASYBOT_PLUGIN_ABI_VERSION / SDK_COMPATIBILITY_VERSION" >&2; exit 1; }

# 上一版本 tag：显式传入 > 当前提交之前最近的 tag
if [ "${2:-}" != "" ]; then
  PREV_TAG=$2
else
  PREV_TAG=$(git describe --tags --abbrev=0 --match 'v*' "HEAD^" 2>/dev/null || true)
fi

PREV_SCHEMA=0
if [ -n "$PREV_TAG" ] && git rev-parse -q --verify "refs/tags/$PREV_TAG" >/dev/null; then
  PREV_SCHEMA=$(git show "$PREV_TAG:$MIGRATION_RS" 2>/dev/null \
    | sed -nE 's/^pub const SCHEMA_VERSION: i64 = ([0-9]+);$/\1/p' || true)
  PREV_SCHEMA=${PREV_SCHEMA:-0}
fi

REQUIRES_DB_MIGRATION=false
[ "$SCHEMA_VERSION" -gt "$PREV_SCHEMA" ] && REQUIRES_DB_MIGRATION=true

# ── 迁移清单（version > PREV_SCHEMA 的条目：version + description）──
MIGRATIONS_JSON=$(awk -v min="$PREV_SCHEMA" '
  /^[[:space:]]*Migration[[:space:]]*\{/ { inv = 1; ver = ""; desc = ""; next }
  inv && /version:[[:space:]]*[0-9]+/ {
    match($0, /version:[[:space:]]*[0-9]+/); v = substr($0, RSTART, RLENGTH); gsub(/[^0-9]/, "", v); ver = v; next
  }
  inv && /description:[[:space:]]*"/ {
    line = $0
    sub(/^[^"]*"/, "", line); sub(/".*$/, "", line)
    gsub(/\\/, "\\\\", line); gsub(/"/, "\\\"", line)
    desc = line; next
  }
  inv && /^[[:space:]]*\},/ {
    if (ver != "" && ver + 0 > min + 0) {
      printf "%s{\"version\": %s, \"description\": \"%s\"}", (n++ ? ", " : ""), ver, desc
    }
    inv = 0; ver = ""; desc = ""; next
  }
' "$MIGRATION_RS")

# ── 破坏性变更（CHANGELOG 本版本）──
CHANGELOG=${CHANGELOG:-CHANGELOG.md}
BREAKING_JSON=$(awk -v ver="$VERSION" '
  function flush() {
    if (cur != "") {
      gsub(/\\/, "\\\\", cur); gsub(/"/, "\\\"", cur)
      printf "%s\"%s\"", (n++ ? "," : ""), cur
      cur = ""
    }
  }
  /^## \[/ { if (found) exit; if (index($0, "[" ver "]")) found = 1; next }
  !found { next }
  # 段落切换：`### Breaking Changes` 段内全部收集，其它段只看 `**BREAKING` 开头条目
  /^### / { flush(); inb = ($0 ~ /^### Breaking Changes/) ? 1 : 0; next }
  inb && /^- / { flush(); cur = $0; sub(/^- /, "", cur); next }
  !inb && /^- / {
    flush()
    if ($0 ~ /^- \*\*BREAKING/) { cur = $0; sub(/^- /, "", cur) }
    next
  }
  # 只有「正在收集」时，缩进行才算续写
  cur != "" && /^[ \t]+[^ \t]/ {
    l = $0; sub(/^[ \t]+/, "", l); cur = cur " " l; next
  }
  cur != "" && /^[ \t]*$/ { flush(); next }
  END { flush() }
' "$CHANGELOG")

# 配置迁移：破坏性变更里点名了配置文件 / 实例定义的，才提示需要改配置。
# 先剔除否定句（「不依赖 `bots.yaml`」「无需改配置」），否则「不依赖」也会被
# 当成「要改配置」，让 check-update 给出多余的操作提示。
CONFIG_HINT=$(printf '%s' "$BREAKING_JSON" \
  | sed -E 's/(不依赖|无需|不需要|不必|不用)[^，。；,;]*//g')
REQUIRES_CONFIG_MIGRATION=false
if printf '%s' "$CONFIG_HINT" | grep -qiE 'bots\.yaml|adapters:|配置|gateway\.yaml'; then
  REQUIRES_CONFIG_MIGRATION=true
fi

cat <<JSON
{
  "version": "$VERSION",
  "tag": "v$VERSION",
  "release_date": "$(date +%Y-%m-%d)",
  "schema_version": $SCHEMA_VERSION,
  "requires_db_migration": $REQUIRES_DB_MIGRATION,
  "migrations": [$MIGRATIONS_JSON],
  "requires_config_migration": $REQUIRES_CONFIG_MIGRATION,
  "config_changes": [],
  "breaking_changes": [$BREAKING_JSON],
  "plugin_abi_version": $PLUGIN_ABI_VERSION,
  "min_upgradable_from": "0.0.26"
}
JSON
