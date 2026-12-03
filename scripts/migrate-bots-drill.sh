#!/usr/bin/env bash
# RFC-0002 阶段 2 迁移演练：schema v4 → v5 → 回滚 → v4
#
# 验证内容：
#   1. 老库（v4，含单 bot 数据）升级到 v5 后 sessions/messages/outbound/target_grants
#      的 `bot_id` 全部回填为 platform（历史语义 id == platform）；
#   2. 行数不丢失、`sessions.key` 不变（单 bot 部署零 key 迁移）；
#   3. `easybot rollback` 对应的 v5 回滚 SQL 可执行，且回到 v4 后行数不变。
#
# 用法：
#   ./scripts/migrate-bots-drill.sh              # 在临时目录跑完整演练
#   KEEP=1 ./scripts/migrate-bots-drill.sh       # 保留临时目录便于排查
#
# 依赖：sqlite3、cargo（或已有 target/debug/easybot 二进制）。

set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
WORKDIR="${WORKDIR:-$(mktemp -d -t easybot-drill-XXXXXX)}"
DB="$WORKDIR/data/gateway.db"
KEEP="${KEEP:-0}"

cleanup() {
  if [[ "$KEEP" == "1" ]]; then
    echo "kept: $WORKDIR"
  else
    rm -rf "$WORKDIR"
  fi
}
trap cleanup EXIT

log() { printf '\033[36m[drill]\033[0m %s\n' "$*"; }
fail() { printf '\033[31m[drill] FAIL:\033[0m %s\n' "$*" >&2; exit 1; }

command -v sqlite3 >/dev/null || fail "sqlite3 not found"

mkdir -p "$WORKDIR/data" "$WORKDIR/logs" "$WORKDIR/plugins" "$WORKDIR/certs" "$WORKDIR/secrets"

# ── 1. 构造 v4 库（等同升级前的线上单 bot 库） ──
log "creating v4 database at $DB"
sqlite3 "$DB" <<'SQL'
CREATE TABLE _schema_version (
    version INTEGER NOT NULL, applied_at BIGINT NOT NULL, description TEXT NOT NULL
);
INSERT INTO _schema_version VALUES
  (1,0,'Initial schema'),(2,0,'Commercial readiness'),(3,0,'custom names'),(4,0,'outbox indexes');

CREATE TABLE sessions (
    key TEXT PRIMARY KEY, platform TEXT NOT NULL, chat_id TEXT NOT NULL, thread_id TEXT,
    created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL, source_json TEXT NOT NULL,
    reset_policy TEXT NOT NULL, metadata TEXT NOT NULL DEFAULT '{}', last_message TEXT,
    last_message_at INTEGER, custom_name TEXT
);
CREATE TABLE messages (
    id TEXT PRIMARY KEY, session_key TEXT NOT NULL, platform TEXT NOT NULL, chat_id TEXT NOT NULL,
    role TEXT NOT NULL, text TEXT, raw_data TEXT NOT NULL, timestamp INTEGER NOT NULL,
    created_at INTEGER NOT NULL
);
CREATE TABLE outbound_deliveries (
    id TEXT PRIMARY KEY, actor_id TEXT NOT NULL, idempotency_key TEXT, platform TEXT NOT NULL,
    chat_id TEXT NOT NULL, request_json TEXT NOT NULL,
    state TEXT NOT NULL CHECK (state IN ('pending','succeeded','failed')),
    result_json TEXT, created_at INTEGER NOT NULL, completed_at INTEGER,
    event_published INTEGER NOT NULL DEFAULT 0, reconciliation_evidence TEXT, reconciled_by TEXT
);
CREATE TABLE target_grants (
    id TEXT PRIMARY KEY, subject_id TEXT NOT NULL, platform TEXT NOT NULL, chat_id TEXT NOT NULL,
    actions TEXT NOT NULL, created_at INTEGER NOT NULL, created_by TEXT NOT NULL,
    UNIQUE(subject_id, platform, chat_id)
);

INSERT INTO sessions (key, platform, chat_id, thread_id, created_at, updated_at, source_json,
                      reset_policy, metadata, last_message, last_message_at, custom_name)
VALUES ('telegram:1001', 'telegram', '1001', NULL, 1000, 2000,
        '{"platform":"telegram","chat_id":"1001","chat_name":"ops","chat_type":"Dm","user_id":"u1","user_name":"alice","is_bot":false,"user_username":null,"user_role":null}',
        'Never', '{}', 'hello', 2000, NULL);

INSERT INTO messages VALUES
  ('inbound:telegram:m1','telegram:1001','telegram','1001','user','hello','{}',1500,1500),
  ('outbound:o1','telegram:1001','telegram','1001','assistant','hi','{}',1600,1600);

INSERT INTO outbound_deliveries
  (id, actor_id, idempotency_key, platform, chat_id, request_json, state, created_at)
VALUES ('d1','subject-1','idem-1','telegram','1001','{}','succeeded',1600);

INSERT INTO target_grants VALUES
  ('g1','subject-1','telegram','1001','["messages:read","messages:send"]',1700,'admin'),
  ('g2','subject-2','*','*','["messages:read"]',1700,'admin');
SQL

v4_sessions=$(sqlite3 "$DB" "SELECT COUNT(*) FROM sessions;")
v4_messages=$(sqlite3 "$DB" "SELECT COUNT(*) FROM messages;")
v4_deliveries=$(sqlite3 "$DB" "SELECT COUNT(*) FROM outbound_deliveries;")
v4_grants=$(sqlite3 "$DB" "SELECT COUNT(*) FROM target_grants;")
log "v4 rows: sessions=$v4_sessions messages=$v4_messages deliveries=$v4_deliveries grants=$v4_grants"

# ── 2. 准备最小配置并让二进制执行迁移 ──
cat > "$WORKDIR/gateway.yaml" <<'YAML'
server:
  host: "127.0.0.1"
  # 迁移在绑定端口之前完成；用一个几乎不可能冲突的端口，绑定失败无妨
  port: 45123
logging:
  level: "error"
YAML

cat > "$WORKDIR/bots.yaml" <<'YAML'
version: 1
bots:
  - id: telegram
    platform: telegram
    enabled: false
YAML
chmod 600 "$WORKDIR/bots.yaml"

BIN="$REPO_ROOT/target/debug/easybot"
log "building binary (incremental)"
(cd "$REPO_ROOT" && cargo build --quiet -p easybot-bin)

log "running migrations (expect a non-zero exit: server would start afterwards)"
# 启动会因端口 0/无 bot 而立即返回，迁移在启动早期已完成；用 timeout 兜底
timeout 20 "$BIN" --dir "$WORKDIR" >/dev/null 2>&1 || true

version=$(sqlite3 "$DB" "SELECT MAX(version) FROM _schema_version;")
[[ "$version" == "5" ]] || fail "expected schema version 5, got $version"

# ── 3. 断言 v5 结果 ──
log "asserting v5 invariants"
[[ "$(sqlite3 "$DB" "SELECT COUNT(*) FROM sessions;")" == "$v4_sessions" ]] || fail "sessions row count changed"
[[ "$(sqlite3 "$DB" "SELECT COUNT(*) FROM messages;")" == "$v4_messages" ]] || fail "messages row count changed"
[[ "$(sqlite3 "$DB" "SELECT COUNT(*) FROM outbound_deliveries;")" == "$v4_deliveries" ]] || fail "deliveries row count changed"

[[ "$(sqlite3 "$DB" "SELECT bot_id FROM sessions WHERE key='telegram:1001';")" == "telegram" ]] \
  || fail "sessions.bot_id not backfilled"
[[ "$(sqlite3 "$DB" "SELECT DISTINCT bot_id FROM messages;")" == "telegram" ]] \
  || fail "messages.bot_id not backfilled"
[[ "$(sqlite3 "$DB" "SELECT bot_id FROM outbound_deliveries WHERE id='d1';")" == "telegram" ]] \
  || fail "outbound_deliveries.bot_id not backfilled"
[[ "$(sqlite3 "$DB" "SELECT bot_id FROM target_grants WHERE id='g1';")" == "telegram" ]] \
  || fail "target_grants.bot_id not backfilled"
# 历史 wildcard 授权在迁移中被展开（启动时由 expand_wildcard_target_grants 处理）
[[ "$(sqlite3 "$DB" "SELECT COUNT(*) FROM target_grants WHERE bot_id='*' OR platform='*';")" == "0" ]] \
  || fail "wildcard target grants were not expanded (D3)"

log "v5 OK (schema=$version, grants=$(sqlite3 "$DB" "SELECT COUNT(*) FROM target_grants;"))"

# ── 4. 回滚 SQL 可执行（模拟 easybot rollback 对 v5 的回滚） ──
log "applying v5 rollback SQL"
sqlite3 "$DB" <<'SQL'
DROP INDEX IF EXISTS idx_target_grants_bot;
DROP INDEX IF EXISTS idx_messages_bot;
DROP INDEX IF EXISTS idx_sessions_bot;
DROP INDEX IF EXISTS idx_outbound_deliveries_bot;
DROP INDEX IF EXISTS idx_target_grants_subject;

CREATE TABLE target_grants_v4 (
    id TEXT PRIMARY KEY, subject_id TEXT NOT NULL, platform TEXT NOT NULL, chat_id TEXT NOT NULL,
    actions TEXT NOT NULL, created_at INTEGER NOT NULL, created_by TEXT NOT NULL,
    UNIQUE(subject_id, platform, chat_id)
);
INSERT INTO target_grants_v4(id, subject_id, platform, chat_id, actions, created_at, created_by)
SELECT id, subject_id, platform, chat_id, actions, created_at, created_by FROM target_grants;
DROP TABLE target_grants;
ALTER TABLE target_grants_v4 RENAME TO target_grants;
CREATE INDEX idx_target_grants_subject ON target_grants(subject_id);

ALTER TABLE sessions DROP COLUMN bot_id;
ALTER TABLE messages DROP COLUMN bot_id;
ALTER TABLE outbound_deliveries DROP COLUMN bot_id;
DELETE FROM _schema_version WHERE version = 5;
SQL

[[ "$(sqlite3 "$DB" "SELECT MAX(version) FROM _schema_version;")" == "4" ]] || fail "rollback did not return to v4"
[[ "$(sqlite3 "$DB" "SELECT COUNT(*) FROM sessions;")" == "$v4_sessions" ]] || fail "sessions count changed after rollback"
[[ "$(sqlite3 "$DB" "SELECT COUNT(*) FROM messages;")" == "$v4_messages" ]] || fail "messages count changed after rollback"
[[ "$(sqlite3 "$DB" "SELECT COUNT(*) FROM outbound_deliveries;")" == "$v4_deliveries" ]] || fail "deliveries count changed after rollback"

log "rollback OK — drill finished"
