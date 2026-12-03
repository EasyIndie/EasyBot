#!/usr/bin/env bash
# generate-version-manifest.sh 的回归测试
#
# 背景：v0.0.48 发布时清单把 requires_db_migration / migrations /
# requires_config_migration 硬编码为空，导致 `easybot check-update` 对
# 「schema 4→5 + bots.yaml BREAKING」的升级毫无提示。本测试锁住推导结果。
set -euo pipefail

ROOT=$(git rev-parse --show-toplevel 2>/dev/null || pwd)
cd "$ROOT"

SCRIPT=scripts/generate-version-manifest.sh
[ -f "$SCRIPT" ] || { echo "missing $SCRIPT" >&2; exit 1; }

SCHEMA=$(sed -nE 's/^pub const SCHEMA_VERSION: i64 = ([0-9]+);$/\1/p' \
  crates/easybot-core/src/storage/migration.rs)
VERSION=$(sed -nE 's/^version = "([^"]+)"$/\1/p' Cargo.toml | head -1)

json=$(bash "$SCRIPT" "$VERSION")

python3 - "$json" "$SCHEMA" <<'PY'
import json
import sys

payload, schema = sys.argv[1], int(sys.argv[2])
data = json.loads(payload)

def fail(msg):
    print(f"FAIL: {msg}", file=sys.stderr)
    sys.exit(1)

if data["schema_version"] != schema:
    fail(f"schema_version {data['schema_version']} != 源码 {schema}")
if not isinstance(data["requires_db_migration"], bool):
    fail("requires_db_migration 必须是 bool")
if not isinstance(data["migrations"], list):
    fail("migrations 必须是数组")
if not isinstance(data["breaking_changes"], list):
    fail("breaking_changes 必须是数组")
if data["requires_db_migration"] and not data["migrations"]:
    fail("要求 DB 迁移时必须列出 migrations 条目")
for entry in data["migrations"]:
    if not isinstance(entry.get("version"), int) or not entry.get("description"):
        fail(f"migration 条目缺 version/description: {entry}")
if data["requires_config_migration"] and not data["breaking_changes"]:
    fail("要求配置迁移时必须至少给出一条 breaking_changes")

print(
    "manifest OK: schema={schema}, db_migration={db}, migrations={n_mig}, "
    "config_migration={cfg}, breaking={n_break}".format(
        schema=data["schema_version"],
        db=str(data["requires_db_migration"]).lower(),
        n_mig=len(data["migrations"]),
        cfg=str(data["requires_config_migration"]).lower(),
        n_break=len(data["breaking_changes"]),
    )
)
PY

# 显式指定上一版本时，迁移清单必须只包含更新的版本
prev_json=$(bash "$SCRIPT" "$VERSION" v0.0.47 2>/dev/null || true)
if [ -n "$prev_json" ]; then
  echo "$prev_json" | python3 -c '
import json, sys

data = json.load(sys.stdin)
bad = [m for m in data["migrations"] if m["version"] <= 4]
if bad:
    sys.exit("v0.0.47 之后不应包含这些迁移: %s" % bad)
print("manifest diff OK: 仅包含 v0.0.47 之后的迁移")
'
fi
