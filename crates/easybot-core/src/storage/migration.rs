//! 版本化数据库迁移引擎
//!
//! 将数据库 schema 管理从"幂等全量建表"升级为"版本化增量迁移"。
//! 每个二进制发行版在编译时嵌入其所需要的 schema 版本（`SCHEMA_VERSION`），
//! 启动时与数据库实际版本比对，不匹配则拒绝启动。
//!
//! ## 概念
//!
//! - `SCHEMA_VERSION`: 当前二进制期望的 schema 版本（编译时常量）
//! - `MIGRATIONS`: 所有已注册的迁移，按版本号递增排列
//! - `_schema_version` 表: 记录已执行的迁移历史
//!
//! ## 迁移流程
//!
//! 1. 建 `_schema_version` 表（不存在时）
//! 2. 查询当前数据库版本（`MAX(version)`，无记录 = 0）
//! 3. 从 `current + 1` 开始遍历 `MIGRATIONS`，逐版执行
//! 4. 每个迁移在事务中执行，成功则写入 `_schema_version`
//!
//! ## 回滚流程
//!
//! 从 `current_version` 向下遍历到 `target_version`：
//! 1. 每版执行 `rollback_sql`（需提供回滚 SQL，否则无法跳过该版本）
//! 2. 从 `_schema_version` 删除该版本记录

use crate::storage::StoreError;
use chrono::Utc;
use sqlx::{PgPool, Sqlite, SqlitePool, Transaction};

/// 当前二进制所期望的数据库 schema 版本。
///
/// 每次新增/修改表结构时 +1，并追加 `MIGRATIONS` 条目。
pub const SCHEMA_VERSION: i64 = 6;

/// 版本追踪表（两种后端通用）
const VERSION_TABLE_SQL: &str = "
CREATE TABLE IF NOT EXISTS _schema_version (
    version     INTEGER NOT NULL,
    applied_at  BIGINT NOT NULL,
    description TEXT NOT NULL
);
";

/// 单个迁移定义
///
/// 每个版本对应一个前向迁移 SQL 和一个可选的回滚 SQL。
/// SQLite 和 PostgreSQL 的 SQL 语法有差异，因此分别存储。
pub struct Migration {
    /// 版本号（从 1 开始递增）
    pub version: i64,
    /// 人类可读描述
    pub description: &'static str,
    /// SQLite 前向 SQL
    pub sql_sqlite: &'static str,
    /// PostgreSQL 前向 SQL
    pub sql_postgres: &'static str,
    /// SQLite 回滚 SQL（用于 `easybot rollback`）
    pub rollback_sqlite: Option<&'static str>,
    /// PostgreSQL 回滚 SQL
    pub rollback_postgres: Option<&'static str>,
}

/// 一条已应用的迁移记录
///
/// 由 `run_migrations` / `run_migrations_pg` 返回，供启动流程显式确认
/// 「哪些迁移在本次启动实际执行了」（U4：迁移结果显式确认）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppliedMigration {
    /// 迁移版本号
    pub version: i64,
    /// 人类可读描述
    pub description: &'static str,
}

/// 所有已注册的迁移（按版本号递增排列）
///
/// 新版本在此追加，**禁止修改或删除已发行的条目**。
pub static MIGRATIONS: &[Migration] = &[
    Migration {
        version: 1,
        description: "Initial schema: sessions, messages, api_keys",
        sql_sqlite: V1_SQLITE,
        sql_postgres: V1_POSTGRES,
        rollback_sqlite: Some(V1_ROLLBACK_SQLITE),
        rollback_postgres: Some(V1_ROLLBACK_POSTGRES),
    },
    Migration {
        version: 2,
        description: "Commercial readiness and subject target authorization",
        sql_sqlite: V2_SQLITE,
        sql_postgres: V2_POSTGRES,
        rollback_sqlite: Some(V2_ROLLBACK_SQLITE),
        rollback_postgres: Some(V2_ROLLBACK_POSTGRES),
    },
    Migration {
        version: 3,
        description: "User-customizable session display names",
        sql_sqlite: V3_SQLITE,
        sql_postgres: V3_POSTGRES,
        rollback_sqlite: Some(V3_ROLLBACK_SQLITE),
        rollback_postgres: Some(V3_ROLLBACK_POSTGRES),
    },
    Migration {
        version: 4,
        description: "Cover outbound_deliveries ORDER BY queries to avoid per-tick temp B-trees",
        sql_sqlite: V4_SQLITE,
        sql_postgres: V4_POSTGRES,
        rollback_sqlite: Some(V4_ROLLBACK_SQLITE),
        rollback_postgres: Some(V4_ROLLBACK_POSTGRES),
    },
    Migration {
        version: 5,
        description: "Bot instance identity (bot_id) for sessions, messages, deliveries, grants",
        sql_sqlite: V5_SQLITE,
        sql_postgres: V5_POSTGRES,
        rollback_sqlite: Some(V5_ROLLBACK_SQLITE),
        rollback_postgres: Some(V5_ROLLBACK_POSTGRES),
    },
    Migration {
        version: 6,
        description: "API key role template (RBAC-lite): api_keys.role",
        sql_sqlite: V6_SQLITE,
        sql_postgres: V6_POSTGRES,
        rollback_sqlite: Some(V6_ROLLBACK_SQLITE),
        rollback_postgres: Some(V6_ROLLBACK_POSTGRES),
    },
    // ── 后续版本在此追加 ──
    // Migration { version: 2, description: "Add webhook_url to sessions", ... }
];

// ══════════════════════════════════════════════════════════════════
// v1 schema: sessions + messages + api_keys
// ══════════════════════════════════════════════════════════════════

const V1_SQLITE: &str = "
CREATE TABLE IF NOT EXISTS sessions (
    key          TEXT PRIMARY KEY,
    platform     TEXT NOT NULL,
    chat_id      TEXT NOT NULL,
    thread_id    TEXT,
    created_at   INTEGER NOT NULL,
    updated_at   INTEGER NOT NULL,
    source_json  TEXT NOT NULL,
    reset_policy TEXT NOT NULL,
    metadata     TEXT NOT NULL DEFAULT '{}',
    last_message TEXT,
    last_message_at INTEGER
);

CREATE INDEX IF NOT EXISTS idx_sessions_platform ON sessions(platform);
CREATE INDEX IF NOT EXISTS idx_sessions_updated ON sessions(updated_at DESC);

CREATE TABLE IF NOT EXISTS messages (
    id           TEXT PRIMARY KEY,
    session_key  TEXT NOT NULL,
    platform     TEXT NOT NULL,
    chat_id      TEXT NOT NULL,
    role         TEXT NOT NULL,
    text         TEXT,
    raw_data     TEXT NOT NULL,
    timestamp    INTEGER NOT NULL,
    created_at   INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_messages_sk ON messages(session_key, timestamp DESC);
CREATE INDEX IF NOT EXISTS idx_messages_pc ON messages(platform, chat_id, timestamp DESC);
CREATE INDEX IF NOT EXISTS idx_messages_ct ON messages(created_at);

CREATE TABLE IF NOT EXISTS api_keys (
    id            TEXT PRIMARY KEY,
    name          TEXT NOT NULL,
    prefix        TEXT NOT NULL,
    created_at    INTEGER NOT NULL,
    expires_at    INTEGER,
    last_used_at  INTEGER,
    revoked       INTEGER NOT NULL DEFAULT 0,
    permissions   TEXT NOT NULL DEFAULT '[]',
    hash          TEXT NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_api_keys_created ON api_keys(created_at DESC);
";

const V1_POSTGRES: &str = "
CREATE TABLE IF NOT EXISTS sessions (
    key          VARCHAR(255) PRIMARY KEY,
    platform     VARCHAR(64) NOT NULL,
    chat_id      VARCHAR(255) NOT NULL,
    thread_id    VARCHAR(255),
    created_at   BIGINT NOT NULL,
    updated_at   BIGINT NOT NULL,
    source_json  TEXT NOT NULL,
    reset_policy VARCHAR(32) NOT NULL,
    metadata     JSONB NOT NULL DEFAULT '{}',
    last_message TEXT,
    last_message_at BIGINT
);

CREATE INDEX IF NOT EXISTS idx_sessions_platform ON sessions(platform);
CREATE INDEX IF NOT EXISTS idx_sessions_updated ON sessions(updated_at DESC);

CREATE TABLE IF NOT EXISTS messages (
    id           VARCHAR(255) PRIMARY KEY,
    session_key  VARCHAR(255) NOT NULL,
    platform     VARCHAR(64) NOT NULL,
    chat_id      VARCHAR(255) NOT NULL,
    role         VARCHAR(16) NOT NULL,
    text         TEXT,
    raw_data     JSONB NOT NULL,
    timestamp    BIGINT NOT NULL,
    created_at   BIGINT NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_messages_sk ON messages(session_key, timestamp DESC);
CREATE INDEX IF NOT EXISTS idx_messages_pc ON messages(platform, chat_id, timestamp DESC);
CREATE INDEX IF NOT EXISTS idx_messages_ct ON messages(created_at);

CREATE TABLE IF NOT EXISTS api_keys (
    id            VARCHAR(255) PRIMARY KEY,
    name          TEXT NOT NULL,
    prefix        VARCHAR(64) NOT NULL,
    created_at    BIGINT NOT NULL,
    expires_at    BIGINT,
    last_used_at  BIGINT,
    revoked       BOOLEAN NOT NULL DEFAULT FALSE,
    permissions   JSONB NOT NULL DEFAULT '[]',
    hash          TEXT NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_api_keys_created ON api_keys(created_at DESC);
";

const V1_ROLLBACK_POSTGRES: &str = "
DROP TABLE IF EXISTS api_keys;
DROP TABLE IF EXISTS messages;
DROP TABLE IF EXISTS sessions;
";

const V1_ROLLBACK_SQLITE: &str = "
DROP TABLE IF EXISTS api_keys;
DROP TABLE IF EXISTS messages;
DROP TABLE IF EXISTS sessions;
";

const V2_SQLITE: &str = "
UPDATE api_keys SET subject_id = id WHERE subject_id IS NULL OR subject_id = '';

CREATE TABLE IF NOT EXISTS api_key_rotation_transitions (
    source_id      TEXT PRIMARY KEY REFERENCES api_keys(id),
    replacement_id TEXT NOT NULL UNIQUE REFERENCES api_keys(id),
    state          TEXT NOT NULL CHECK (state IN ('created','prepared')),
    created_at     INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS outbound_deliveries (
    id              TEXT PRIMARY KEY,
    actor_id        TEXT NOT NULL,
    idempotency_key TEXT,
    platform        TEXT NOT NULL,
    chat_id         TEXT NOT NULL,
    request_json    TEXT NOT NULL,
    state           TEXT NOT NULL CHECK (state IN ('pending','succeeded','failed')),
    result_json     TEXT,
    created_at      INTEGER NOT NULL,
    completed_at    INTEGER,
    event_published INTEGER NOT NULL DEFAULT 0,
    reconciliation_evidence TEXT,
    reconciled_by   TEXT
);

CREATE INDEX IF NOT EXISTS idx_outbound_deliveries_state
    ON outbound_deliveries(state, created_at);

CREATE TABLE IF NOT EXISTS api_quota_events (
    id          TEXT PRIMARY KEY,
    subject_id  TEXT NOT NULL,
    occurred_at INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_api_quota_events_subject_time
    ON api_quota_events(subject_id, occurred_at);
CREATE INDEX IF NOT EXISTS idx_api_quota_events_time
    ON api_quota_events(occurred_at);

CREATE TABLE IF NOT EXISTS audit_events (
    id            TEXT PRIMARY KEY,
    timestamp     INTEGER NOT NULL,
    actor_id      TEXT NOT NULL,
    action        TEXT NOT NULL,
    resource      TEXT NOT NULL,
    metadata_json TEXT NOT NULL DEFAULT '{}',
    previous_hash TEXT NOT NULL,
    event_hash    TEXT NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_audit_events_timestamp ON audit_events(timestamp DESC);

CREATE TABLE IF NOT EXISTS audit_chain_state (
    singleton   INTEGER PRIMARY KEY CHECK (singleton = 1),
    head_hash   TEXT NOT NULL,
    event_count INTEGER NOT NULL CHECK (event_count >= 0)
);

INSERT OR IGNORE INTO audit_chain_state(singleton, head_hash, event_count)
SELECT 1,
       COALESCE((SELECT event_hash FROM audit_events ORDER BY timestamp DESC, rowid DESC LIMIT 1), 'GENESIS'),
       COUNT(*)
FROM audit_events;

CREATE TABLE IF NOT EXISTS api_usage_hourly (
    key_id        TEXT NOT NULL,
    subject_id    TEXT NOT NULL,
    bucket_start  INTEGER NOT NULL,
    status_class  INTEGER NOT NULL,
    request_count INTEGER NOT NULL CHECK (request_count >= 0),
    PRIMARY KEY (key_id, bucket_start, status_class)
);

CREATE INDEX IF NOT EXISTS idx_api_usage_hourly_bucket
    ON api_usage_hourly(bucket_start, key_id);

CREATE TABLE IF NOT EXISTS api_usage_integrity (
    key_id        TEXT NOT NULL,
    subject_id    TEXT NOT NULL,
    bucket_start  INTEGER NOT NULL,
    status_class  INTEGER NOT NULL,
    request_count INTEGER NOT NULL CHECK (request_count >= 0),
    PRIMARY KEY (key_id, bucket_start, status_class)
);

INSERT OR IGNORE INTO api_usage_integrity
    (key_id, subject_id, bucket_start, status_class, request_count)
SELECT key_id, subject_id, bucket_start, status_class, request_count
FROM api_usage_hourly;

CREATE TABLE IF NOT EXISTS api_usage_ledger_state (
    singleton       INTEGER PRIMARY KEY CHECK (singleton = 1),
    total_requests  INTEGER NOT NULL CHECK (total_requests >= 0)
);

INSERT OR IGNORE INTO api_usage_ledger_state(singleton, total_requests)
SELECT 1, COALESCE(SUM(request_count), 0) FROM api_usage_hourly;

CREATE TABLE IF NOT EXISTS billing_events (
    provider       TEXT NOT NULL,
    event_id       TEXT NOT NULL,
    event_type     TEXT NOT NULL,
    object_id      TEXT NOT NULL,
    customer_ref   TEXT NOT NULL,
    amount_minor   INTEGER NOT NULL CHECK (amount_minor >= 0),
    currency       TEXT NOT NULL,
    occurred_at    INTEGER NOT NULL,
    received_at    INTEGER NOT NULL,
    event_hash     TEXT NOT NULL,
    PRIMARY KEY (provider, event_id)
);

CREATE INDEX IF NOT EXISTS idx_billing_events_occurred
    ON billing_events(occurred_at DESC, provider, event_id);
CREATE INDEX IF NOT EXISTS idx_billing_events_customer
    ON billing_events(customer_ref, occurred_at DESC);

CREATE TABLE IF NOT EXISTS billing_ledger_state (
    singleton   INTEGER PRIMARY KEY CHECK (singleton = 1),
    event_count INTEGER NOT NULL CHECK (event_count >= 0)
);

INSERT OR IGNORE INTO billing_ledger_state(singleton, event_count)
SELECT 1, COUNT(*) FROM billing_events;

CREATE TABLE IF NOT EXISTS api_idempotency (
    key_id          TEXT NOT NULL,
    idempotency_key TEXT NOT NULL,
    request_hash    TEXT NOT NULL,
    state           TEXT NOT NULL CHECK (state IN ('pending','completed')),
    http_status     INTEGER,
    response_json   TEXT,
    created_at      INTEGER NOT NULL,
    expires_at      INTEGER NOT NULL,
    PRIMARY KEY (key_id, idempotency_key)
);

CREATE INDEX IF NOT EXISTS idx_api_idempotency_expiry ON api_idempotency(expires_at);

CREATE TABLE target_grants (
    id         TEXT PRIMARY KEY,
    subject_id TEXT NOT NULL,
    platform   TEXT NOT NULL,
    chat_id    TEXT NOT NULL,
    actions    TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    created_by TEXT NOT NULL,
    UNIQUE(subject_id, platform, chat_id)
);
CREATE INDEX idx_target_grants_subject ON target_grants(subject_id);
";

const V2_POSTGRES: &str = "
ALTER TABLE api_keys ADD COLUMN IF NOT EXISTS subject_id VARCHAR(255);
ALTER TABLE api_keys ADD COLUMN IF NOT EXISTS requests_per_minute INTEGER;
UPDATE api_keys SET subject_id = id WHERE subject_id IS NULL OR subject_id = '';

CREATE TABLE IF NOT EXISTS api_key_rotation_transitions (
    source_id      VARCHAR(255) PRIMARY KEY REFERENCES api_keys(id),
    replacement_id VARCHAR(255) NOT NULL UNIQUE REFERENCES api_keys(id),
    state          VARCHAR(16) NOT NULL CHECK (state IN ('created','prepared')),
    created_at     BIGINT NOT NULL
);

CREATE TABLE IF NOT EXISTS outbound_deliveries (
    id              VARCHAR(255) PRIMARY KEY,
    actor_id        VARCHAR(255) NOT NULL,
    idempotency_key VARCHAR(128),
    platform        VARCHAR(64) NOT NULL,
    chat_id         VARCHAR(255) NOT NULL,
    request_json    JSONB NOT NULL,
    state           VARCHAR(16) NOT NULL CHECK (state IN ('pending','succeeded','failed')),
    result_json     JSONB,
    created_at      BIGINT NOT NULL,
    completed_at    BIGINT,
    event_published BOOLEAN NOT NULL DEFAULT FALSE,
    reconciliation_evidence TEXT,
    reconciled_by   VARCHAR(255)
);

CREATE INDEX IF NOT EXISTS idx_outbound_deliveries_state
    ON outbound_deliveries(state, created_at);

CREATE TABLE IF NOT EXISTS api_quota_events (
    id          VARCHAR(255) PRIMARY KEY,
    subject_id  VARCHAR(255) NOT NULL,
    occurred_at BIGINT NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_api_quota_events_subject_time
    ON api_quota_events(subject_id, occurred_at);
CREATE INDEX IF NOT EXISTS idx_api_quota_events_time
    ON api_quota_events(occurred_at);

CREATE TABLE IF NOT EXISTS audit_events (
    id            VARCHAR(255) PRIMARY KEY,
    timestamp     BIGINT NOT NULL,
    actor_id      VARCHAR(255) NOT NULL,
    action        TEXT NOT NULL,
    resource      TEXT NOT NULL,
    metadata_json JSONB NOT NULL DEFAULT '{}',
    previous_hash TEXT NOT NULL,
    event_hash    TEXT NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_audit_events_timestamp ON audit_events(timestamp DESC);

CREATE TABLE IF NOT EXISTS audit_chain_state (
    singleton   INTEGER PRIMARY KEY CHECK (singleton = 1),
    head_hash   TEXT NOT NULL,
    event_count BIGINT NOT NULL CHECK (event_count >= 0)
);

INSERT INTO audit_chain_state(singleton, head_hash, event_count)
SELECT 1,
       COALESCE((SELECT event_hash FROM audit_events ORDER BY timestamp DESC LIMIT 1), 'GENESIS'),
       COUNT(*)
FROM audit_events
ON CONFLICT (singleton) DO NOTHING;

CREATE TABLE IF NOT EXISTS api_usage_hourly (
    key_id        VARCHAR(255) NOT NULL,
    subject_id    VARCHAR(255) NOT NULL,
    bucket_start  BIGINT NOT NULL,
    status_class  INTEGER NOT NULL,
    request_count BIGINT NOT NULL CHECK (request_count >= 0),
    PRIMARY KEY (key_id, bucket_start, status_class)
);

CREATE INDEX IF NOT EXISTS idx_api_usage_hourly_bucket
    ON api_usage_hourly(bucket_start, key_id);

CREATE TABLE IF NOT EXISTS api_usage_integrity (
    key_id        VARCHAR(255) NOT NULL,
    subject_id    VARCHAR(255) NOT NULL,
    bucket_start  BIGINT NOT NULL,
    status_class  INTEGER NOT NULL,
    request_count BIGINT NOT NULL CHECK (request_count >= 0),
    PRIMARY KEY (key_id, bucket_start, status_class)
);

INSERT INTO api_usage_integrity
    (key_id, subject_id, bucket_start, status_class, request_count)
SELECT key_id, subject_id, bucket_start, status_class, request_count
FROM api_usage_hourly
ON CONFLICT DO NOTHING;

CREATE TABLE IF NOT EXISTS api_usage_ledger_state (
    singleton       INTEGER PRIMARY KEY CHECK (singleton = 1),
    total_requests  BIGINT NOT NULL CHECK (total_requests >= 0)
);

INSERT INTO api_usage_ledger_state(singleton, total_requests)
SELECT 1, COALESCE(SUM(request_count), 0) FROM api_usage_hourly
ON CONFLICT (singleton) DO NOTHING;

CREATE TABLE IF NOT EXISTS billing_events (
    provider       VARCHAR(64) NOT NULL,
    event_id       VARCHAR(255) NOT NULL,
    event_type     TEXT NOT NULL,
    object_id      TEXT NOT NULL,
    customer_ref   TEXT NOT NULL,
    amount_minor   BIGINT NOT NULL CHECK (amount_minor >= 0),
    currency       VARCHAR(16) NOT NULL,
    occurred_at    BIGINT NOT NULL,
    received_at    BIGINT NOT NULL,
    event_hash     TEXT NOT NULL,
    PRIMARY KEY (provider, event_id)
);

CREATE INDEX IF NOT EXISTS idx_billing_events_occurred
    ON billing_events(occurred_at DESC, provider, event_id);
CREATE INDEX IF NOT EXISTS idx_billing_events_customer
    ON billing_events(customer_ref, occurred_at DESC);

CREATE TABLE IF NOT EXISTS billing_ledger_state (
    singleton   INTEGER PRIMARY KEY CHECK (singleton = 1),
    event_count BIGINT NOT NULL CHECK (event_count >= 0)
);

INSERT INTO billing_ledger_state(singleton, event_count)
SELECT 1, COUNT(*) FROM billing_events
ON CONFLICT (singleton) DO NOTHING;

CREATE TABLE IF NOT EXISTS api_idempotency (
    key_id          VARCHAR(255) NOT NULL,
    idempotency_key VARCHAR(255) NOT NULL,
    request_hash    TEXT NOT NULL,
    state           VARCHAR(16) NOT NULL CHECK (state IN ('pending','completed')),
    http_status     INTEGER,
    response_json   JSONB,
    created_at      BIGINT NOT NULL,
    expires_at      BIGINT NOT NULL,
    PRIMARY KEY (key_id, idempotency_key)
);

CREATE INDEX IF NOT EXISTS idx_api_idempotency_expiry ON api_idempotency(expires_at);

CREATE TABLE target_grants (
    id         VARCHAR(255) PRIMARY KEY,
    subject_id VARCHAR(255) NOT NULL,
    platform   VARCHAR(64) NOT NULL,
    chat_id    VARCHAR(255) NOT NULL,
    actions    JSONB NOT NULL,
    created_at BIGINT NOT NULL,
    created_by VARCHAR(255) NOT NULL,
    UNIQUE(subject_id, platform, chat_id)
);
CREATE INDEX idx_target_grants_subject ON target_grants(subject_id);
";

const V2_ROLLBACK_SQLITE: &str = "
DROP TABLE IF EXISTS target_grants;
DROP TABLE IF EXISTS api_idempotency;
DROP TABLE IF EXISTS billing_ledger_state;
DROP TABLE IF EXISTS billing_events;
DROP TABLE IF EXISTS api_usage_ledger_state;
DROP TABLE IF EXISTS api_usage_integrity;
DROP TABLE IF EXISTS api_usage_hourly;
DROP TABLE IF EXISTS audit_chain_state;
DROP TABLE IF EXISTS audit_events;
DROP TABLE IF EXISTS api_quota_events;
DROP TABLE IF EXISTS outbound_deliveries;
DROP TABLE IF EXISTS api_key_rotation_transitions;
";

const V2_ROLLBACK_POSTGRES: &str = "
DROP TABLE IF EXISTS target_grants;
DROP TABLE IF EXISTS api_idempotency;
DROP TABLE IF EXISTS billing_ledger_state;
DROP TABLE IF EXISTS billing_events;
DROP TABLE IF EXISTS api_usage_ledger_state;
DROP TABLE IF EXISTS api_usage_integrity;
DROP TABLE IF EXISTS api_usage_hourly;
DROP TABLE IF EXISTS audit_chain_state;
DROP TABLE IF EXISTS audit_events;
DROP TABLE IF EXISTS api_quota_events;
DROP TABLE IF EXISTS outbound_deliveries;
DROP TABLE IF EXISTS api_key_rotation_transitions;
ALTER TABLE api_keys DROP COLUMN IF EXISTS requests_per_minute;
ALTER TABLE api_keys DROP COLUMN IF EXISTS subject_id;
";

/// v3: 用户自定义会话显示名（非空时优先于 source.chat_name 展示）
const V3_SQLITE: &str = "ALTER TABLE sessions ADD COLUMN custom_name TEXT;";

const V3_POSTGRES: &str = "ALTER TABLE sessions ADD COLUMN IF NOT EXISTS custom_name TEXT;";

const V3_ROLLBACK_SQLITE: &str = "ALTER TABLE sessions DROP COLUMN custom_name;";

const V3_ROLLBACK_POSTGRES: &str = "ALTER TABLE sessions DROP COLUMN IF EXISTS custom_name;";

// ══════════════════════════════════════════════════════════════════
// v4: cover outbound_deliveries ORDER BY queries
//
// The transactional outbox publisher runs `unpublished_outbound_events()`
// every 250 ms with `ORDER BY completed_at, id`; the delivery list/export
// endpoints sort by `created_at DESC, id DESC`. Without a covering index
// SQLite builds a TEMP B-tree for each call, and the temporary in-memory
// database backing it is retained instead of released — a slow, unbounded
// anonymous-memory leak that eventually pushes the container into its
// cgroup limit (#139). These indexes make the same queries index-ordered.
// ══════════════════════════════════════════════════════════════════

const V4_SQLITE: &str = "
CREATE INDEX IF NOT EXISTS idx_outbound_deliveries_outbox
    ON outbound_deliveries(event_published, completed_at, id);
CREATE INDEX IF NOT EXISTS idx_outbound_deliveries_actor
    ON outbound_deliveries(actor_id, created_at DESC, id DESC);
CREATE INDEX IF NOT EXISTS idx_outbound_deliveries_session
    ON outbound_deliveries(platform, chat_id, created_at DESC, id DESC);
";

const V4_POSTGRES: &str = "
CREATE INDEX IF NOT EXISTS idx_outbound_deliveries_outbox
    ON outbound_deliveries(event_published, completed_at, id);
CREATE INDEX IF NOT EXISTS idx_outbound_deliveries_actor
    ON outbound_deliveries(actor_id, created_at DESC, id DESC);
CREATE INDEX IF NOT EXISTS idx_outbound_deliveries_session
    ON outbound_deliveries(platform, chat_id, created_at DESC, id DESC);
";

const V4_ROLLBACK_SQLITE: &str = "
DROP INDEX IF EXISTS idx_outbound_deliveries_outbox;
DROP INDEX IF EXISTS idx_outbound_deliveries_actor;
DROP INDEX IF EXISTS idx_outbound_deliveries_session;
";

const V4_ROLLBACK_POSTGRES: &str = "
DROP INDEX IF EXISTS idx_outbound_deliveries_outbox;
DROP INDEX IF EXISTS idx_outbound_deliveries_actor;
DROP INDEX IF EXISTS idx_outbound_deliveries_session;
";

// ══════════════════════════════════════════════════════════════════
// v5: bot 实例身份（RFC-0002）
//
// 把「归属」从只有 platform（transport 类型）扩展为 bot_id（路由身份）：
// - sessions/messages: `?bot=` 过滤与按实例统计；
// - outbound_deliveries: 幂等键与清理按实例隔离，避免同平台两 bot 互相命中；
// - target_grants: 授权粒度改为 bot_id（D3：禁止 `bot_id = '*'`）。
//
// 回填策略：历史上每平台只有一个实例（`id == platform`），所以 bot_id = platform。
// ══════════════════════════════════════════════════════════════════

/// v5 由 Rust 逐表执行（见 [`apply_sqlite_v5`]）：早期手工/半初始化的 v1 库可能
/// 缺 `messages` 等表，直接 `ALTER TABLE` 会让整次迁移失败。
const V5_SQLITE: &str = "";

const V5_POSTGRES: &str = "";

const V5_ROLLBACK_SQLITE: &str = "
DROP INDEX IF EXISTS idx_target_grants_bot;
DROP INDEX IF EXISTS idx_messages_bot;
DROP INDEX IF EXISTS idx_sessions_bot;
DROP INDEX IF EXISTS idx_outbound_deliveries_bot;
DROP INDEX IF EXISTS idx_target_grants_subject;

CREATE TABLE target_grants_v4 (
    id         TEXT PRIMARY KEY,
    subject_id TEXT NOT NULL,
    platform   TEXT NOT NULL,
    chat_id    TEXT NOT NULL,
    actions    TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    created_by TEXT NOT NULL,
    UNIQUE(subject_id, platform, chat_id)
);
INSERT INTO target_grants_v4(id, subject_id, platform, chat_id, actions, created_at, created_by)
SELECT id, subject_id, platform, chat_id, actions, created_at, created_by FROM target_grants;
DROP TABLE target_grants;
ALTER TABLE target_grants_v4 RENAME TO target_grants;
CREATE INDEX idx_target_grants_subject ON target_grants(subject_id);

ALTER TABLE sessions  DROP COLUMN bot_id;
ALTER TABLE messages  DROP COLUMN bot_id;
ALTER TABLE outbound_deliveries DROP COLUMN bot_id;
";

const V5_ROLLBACK_POSTGRES: &str = "
DROP INDEX IF EXISTS idx_target_grants_bot;
DROP INDEX IF EXISTS idx_messages_bot;
DROP INDEX IF EXISTS idx_sessions_bot;
DROP INDEX IF EXISTS idx_outbound_deliveries_bot;
ALTER TABLE target_grants DROP CONSTRAINT IF EXISTS target_grants_subject_bot_chat_key;
ALTER TABLE target_grants ADD CONSTRAINT target_grants_subject_id_platform_chat_id_key
    UNIQUE(subject_id, platform, chat_id);
ALTER TABLE sessions  DROP COLUMN IF EXISTS bot_id;
ALTER TABLE messages  DROP COLUMN IF EXISTS bot_id;
ALTER TABLE outbound_deliveries DROP COLUMN IF EXISTS bot_id;
ALTER TABLE target_grants DROP COLUMN IF EXISTS bot_id;
";

// ══════════════════════════════════════════════════════════════════
// SQLite 迁移函数
// ══════════════════════════════════════════════════════════════════

/// 获取 SQLite 当前 schema 版本（0 = 无版本记录）
pub async fn get_current_version(pool: &SqlitePool) -> Result<i64, StoreError> {
    // 首次运行且 _schema_version 表不存在时，返回 0
    let result: Result<Option<i64>, _> =
        sqlx::query_scalar("SELECT COALESCE(MAX(version), 0) FROM _schema_version")
            .fetch_one(pool)
            .await;

    match result {
        Ok(Some(v)) => Ok(v),
        Ok(None) => Ok(0),
        Err(_) => Ok(0), // 表不存在时返回 0
    }
}

/// 记录已应用的 SQLite 迁移
async fn record_migration_sqlite_tx(
    tx: &mut Transaction<'_, Sqlite>,
    version: i64,
    description: &str,
) -> Result<(), StoreError> {
    sqlx::query("INSERT INTO _schema_version (version, applied_at, description) VALUES (?, ?, ?)")
        .bind(version)
        .bind(Utc::now().timestamp_millis())
        .bind(description)
        .execute(&mut **tx)
        .await?;
    Ok(())
}

/// 运行所有未执行的 SQLite 前向迁移
///
/// 幂等：已执行的迁移不会重复执行。每步在独立事务中执行。
/// 返回本次实际执行的迁移列表（空 = 无待迁移）。
pub async fn run_migrations(pool: &SqlitePool) -> Result<Vec<AppliedMigration>, StoreError> {
    // 1. 确保版本追踪表存在
    sqlx::query(VERSION_TABLE_SQL).execute(pool).await?;

    // 2. 未版本化的旧数据库不在上线前兼容范围内。
    let current = get_current_version(pool).await?;
    if current > SCHEMA_VERSION {
        return Err(StoreError::Database(format!(
            "SQLite schema version {current} is newer than supported version {SCHEMA_VERSION}"
        )));
    }
    if current == 0 && has_existing_tables(pool).await? {
        return Err(StoreError::Database(
            "Unversioned existing SQLite schema is not supported; reset the database before starting"
                .into(),
        ));
    }

    // 3. 逐版执行未应用的迁移
    let mut applied: Vec<AppliedMigration> = Vec::new();
    for m in MIGRATIONS {
        if m.version > current {
            tracing::info!("Running SQLite migration v{}: {}", m.version, m.description);
            let mut tx = pool.begin().await?;
            let outcome = async {
                if m.version == 2 {
                    apply_sqlite_v2(&mut tx).await?;
                } else if m.version == 5 {
                    apply_sqlite_v5(&mut tx).await?;
                } else {
                    execute_sqlite_batch(&mut tx, m.sql_sqlite).await?;
                }
                record_migration_sqlite_tx(&mut tx, m.version, m.description).await
            }
            .await;
            match outcome {
                Ok(()) => tx.commit().await?,
                Err(error) => {
                    let _ = tx.rollback().await;
                    return Err(error);
                }
            }
            applied.push(AppliedMigration {
                version: m.version,
                description: m.description,
            });
            tracing::info!("SQLite migration v{} applied", m.version);
        }
    }

    if !applied.is_empty() {
        let versions: Vec<String> = applied.iter().map(|m| format!("v{}", m.version)).collect();
        tracing::info!(
            "Applied {} SQLite migration(s): {}",
            applied.len(),
            versions.join(", ")
        );
    }

    Ok(applied)
}

async fn apply_sqlite_v2(tx: &mut Transaction<'_, Sqlite>) -> Result<(), StoreError> {
    add_sqlite_column_if_missing(
        tx,
        "SELECT name FROM pragma_table_info('api_keys')",
        "subject_id",
        "ALTER TABLE api_keys ADD COLUMN subject_id TEXT",
    )
    .await?;
    add_sqlite_column_if_missing(
        tx,
        "SELECT name FROM pragma_table_info('api_keys')",
        "requests_per_minute",
        "ALTER TABLE api_keys ADD COLUMN requests_per_minute INTEGER",
    )
    .await?;
    sqlx::query("UPDATE api_keys SET subject_id = id WHERE subject_id IS NULL OR subject_id = ''")
        .execute(&mut **tx)
        .await?;
    if sqlite_table_exists(tx, "api_usage_hourly").await? {
        add_sqlite_column_if_missing(
            tx,
            "SELECT name FROM pragma_table_info('api_usage_hourly')",
            "subject_id",
            "ALTER TABLE api_usage_hourly ADD COLUMN subject_id TEXT",
        )
        .await?;
        sqlx::query(
            "UPDATE api_usage_hourly SET subject_id = key_id WHERE subject_id IS NULL OR subject_id = ''",
        )
        .execute(&mut **tx)
        .await?;
    }
    execute_sqlite_batch(tx, V2_SQLITE).await?;
    Ok(())
}

async fn execute_sqlite_batch(
    tx: &mut Transaction<'_, Sqlite>,
    sql: &'static str,
) -> Result<(), StoreError> {
    for statement in sql.split(';').map(str::trim).filter(|sql| !sql.is_empty()) {
        // Migration SQL is compiled into this binary and never includes user input.
        sqlx::query(sqlx::AssertSqlSafe(statement))
            .execute(&mut **tx)
            .await?;
    }
    Ok(())
}

async fn add_sqlite_column_if_missing(
    tx: &mut Transaction<'_, Sqlite>,
    table_info_sql: &'static str,
    column: &str,
    alter_sql: &'static str,
) -> Result<(), StoreError> {
    let columns = sqlx::query_scalar::<_, String>(table_info_sql)
        .fetch_all(&mut **tx)
        .await?;
    if !columns.iter().any(|existing| existing == column) {
        sqlx::query(alter_sql).execute(&mut **tx).await?;
    }
    Ok(())
}

/// v5 SQLite：给四张表补 `bot_id` 并回填（历史语义 `id == platform`）。
///
/// 逐表判断存在性：老库可能缺少某些表，缺失即跳过，不阻断迁移。
async fn apply_sqlite_v5(tx: &mut Transaction<'_, Sqlite>) -> Result<(), StoreError> {
    const TABLES: &[(&str, &str, &str, &str)] = &[
        (
            "sessions",
            "SELECT name FROM pragma_table_info('sessions')",
            "ALTER TABLE sessions ADD COLUMN bot_id TEXT NOT NULL DEFAULT ''",
            "UPDATE sessions SET bot_id = platform WHERE bot_id = ''",
        ),
        (
            "messages",
            "SELECT name FROM pragma_table_info('messages')",
            "ALTER TABLE messages ADD COLUMN bot_id TEXT NOT NULL DEFAULT ''",
            "UPDATE messages SET bot_id = platform WHERE bot_id = ''",
        ),
        (
            "outbound_deliveries",
            "SELECT name FROM pragma_table_info('outbound_deliveries')",
            "ALTER TABLE outbound_deliveries ADD COLUMN bot_id TEXT NOT NULL DEFAULT ''",
            "UPDATE outbound_deliveries SET bot_id = platform WHERE bot_id = ''",
        ),
        (
            "target_grants",
            "SELECT name FROM pragma_table_info('target_grants')",
            "ALTER TABLE target_grants ADD COLUMN bot_id TEXT NOT NULL DEFAULT ''",
            "UPDATE target_grants SET bot_id = platform WHERE bot_id = ''",
        ),
    ];

    for (table, table_info, alter, backfill) in TABLES {
        if !sqlite_table_exists(tx, table).await? {
            tracing::warn!("migration v5: table '{}' missing, skipping bot_id", table);
            continue;
        }
        add_sqlite_column_if_missing(tx, table_info, "bot_id", alter).await?;
        // 迁移 SQL 为编译期常量（非用户输入）
        sqlx::query(sqlx::AssertSqlSafe(*backfill))
            .execute(&mut **tx)
            .await?;
    }

    if sqlite_table_exists(tx, "sessions").await? {
        sqlx::query(
            "CREATE INDEX IF NOT EXISTS idx_sessions_bot ON sessions(bot_id, updated_at DESC)",
        )
        .execute(&mut **tx)
        .await?;
    }
    if sqlite_table_exists(tx, "messages").await? {
        sqlx::query(
            "CREATE INDEX IF NOT EXISTS idx_messages_bot \
             ON messages(bot_id, chat_id, timestamp DESC)",
        )
        .execute(&mut **tx)
        .await?;
    }
    if sqlite_table_exists(tx, "outbound_deliveries").await? {
        sqlx::query(
            "CREATE INDEX IF NOT EXISTS idx_outbound_deliveries_bot \
             ON outbound_deliveries(bot_id, chat_id, created_at DESC, id DESC)",
        )
        .execute(&mut **tx)
        .await?;
    }

    if sqlite_table_exists(tx, "target_grants").await? {
        // SQLite 的 UNIQUE 由隐式 autoindex 承载，无法 DROP INDEX → 重建表。
        execute_sqlite_batch(
            tx,
            "CREATE TABLE target_grants_v5 (
                 id TEXT PRIMARY KEY,
                 subject_id TEXT NOT NULL,
                 bot_id TEXT NOT NULL,
                 platform TEXT NOT NULL,
                 chat_id TEXT NOT NULL,
                 actions TEXT NOT NULL,
                 created_at INTEGER NOT NULL,
                 created_by TEXT NOT NULL,
                 UNIQUE(subject_id, bot_id, chat_id)
             );
             INSERT INTO target_grants_v5
                 (id, subject_id, bot_id, platform, chat_id, actions, created_at, created_by)
             SELECT id, subject_id, bot_id, platform, chat_id, actions, created_at, created_by
             FROM target_grants;
             DROP TABLE target_grants;
             ALTER TABLE target_grants_v5 RENAME TO target_grants;
             CREATE INDEX IF NOT EXISTS idx_target_grants_subject ON target_grants(subject_id);
             CREATE INDEX IF NOT EXISTS idx_target_grants_bot ON target_grants(subject_id, bot_id);",
        )
        .await?;
    }
    Ok(())
}

/// v5 PostgreSQL：同 [`apply_sqlite_v5`]，逐表判断存在性。
async fn apply_pg_v5(pool: &PgPool) -> Result<(), StoreError> {
    for table in [
        "sessions",
        "messages",
        "outbound_deliveries",
        "target_grants",
    ] {
        let exists: bool = sqlx::query_scalar("SELECT to_regclass($1) IS NOT NULL")
            .bind(format!("public.{table}"))
            .fetch_one(pool)
            .await
            .unwrap_or(false);
        if !exists {
            tracing::warn!("migration v5: table '{}' missing, skipping bot_id", table);
            continue;
        }
        let alter = format!(
            "ALTER TABLE {table} ADD COLUMN IF NOT EXISTS bot_id VARCHAR(32) NOT NULL DEFAULT ''"
        );
        sqlx::query(sqlx::AssertSqlSafe(alter))
            .execute(pool)
            .await?;
        let backfill = format!("UPDATE {table} SET bot_id = platform WHERE bot_id = ''");
        sqlx::query(sqlx::AssertSqlSafe(backfill))
            .execute(pool)
            .await?;
    }

    for statement in [
        "CREATE INDEX IF NOT EXISTS idx_sessions_bot ON sessions(bot_id, updated_at DESC)",
        "CREATE INDEX IF NOT EXISTS idx_messages_bot ON messages(bot_id, chat_id, timestamp DESC)",
        "CREATE INDEX IF NOT EXISTS idx_outbound_deliveries_bot ON outbound_deliveries(bot_id, chat_id, created_at DESC, id DESC)",
        "ALTER TABLE target_grants DROP CONSTRAINT IF EXISTS target_grants_subject_id_platform_chat_id_key",
        "ALTER TABLE target_grants ADD CONSTRAINT target_grants_subject_bot_chat_key UNIQUE(subject_id, bot_id, chat_id)",
        "CREATE INDEX IF NOT EXISTS idx_target_grants_bot ON target_grants(subject_id, bot_id)",
    ] {
        match sqlx::query(sqlx::AssertSqlSafe(statement))
            .execute(pool)
            .await
        {
            Ok(_) => {}
            // 表缺失时索引/约束语句会失败：与逐表跳过保持一致
            Err(error) if error.to_string().contains("does not exist") => {
                tracing::warn!("migration v5: skipped `{}`: {}", statement, error);
            }
            Err(error) => return Err(error.into()),
        }
    }
    Ok(())
}

async fn sqlite_table_exists(
    tx: &mut Transaction<'_, Sqlite>,
    table: &str,
) -> Result<bool, StoreError> {
    let count: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name=?1")
            .bind(table)
            .fetch_one(&mut **tx)
            .await?;
    Ok(count == 1)
}

/// 回滚 SQLite schema 到指定版本
///
/// 从 `current_version` 向下遍历，每版执行回滚 SQL。
/// 如果某版本没有 `rollback_sql`，回滚到此版本上一层为止。
pub async fn rollback_to(pool: &SqlitePool, target_version: i64) -> Result<(), StoreError> {
    let current = get_current_version(pool).await?;
    if target_version >= current {
        return Err(StoreError::Database(
            "Target version is not older than current".into(),
        ));
    }

    for m in MIGRATIONS.iter().rev() {
        if m.version > target_version && m.version <= current {
            if let Some(rollback) = m.rollback_sqlite {
                tracing::warn!(
                    "Rolling back SQLite migration v{}: {}",
                    m.version,
                    m.description
                );
                let mut tx = pool.begin().await?;
                let outcome = async {
                    execute_sqlite_batch(&mut tx, rollback).await?;
                    sqlx::query("DELETE FROM _schema_version WHERE version = ?")
                        .bind(m.version)
                        .execute(&mut *tx)
                        .await?;
                    Ok::<(), StoreError>(())
                }
                .await;
                match outcome {
                    Ok(()) => tx.commit().await?,
                    Err(error) => {
                        let _ = tx.rollback().await;
                        return Err(error);
                    }
                }
                tracing::info!("SQLite migration v{} rolled back", m.version);
            } else {
                tracing::warn!(
                    "Migration v{} has no rollback SQL, cannot rollback past this version",
                    m.version
                );
                return Err(StoreError::Database(format!(
                    "Migration v{} has no rollback SQL",
                    m.version
                )));
            }
        }
    }
    Ok(())
}

/// 检查是否存在未版本化的数据表。
async fn has_existing_tables(pool: &SqlitePool) -> Result<bool, StoreError> {
    let count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name IN ('sessions', 'messages', 'api_keys')",
    )
    .fetch_one(pool)
    .await
    .unwrap_or(0);
    Ok(count > 0)
}

// ══════════════════════════════════════════════════════════════════
// PostgreSQL 迁移函数
// ══════════════════════════════════════════════════════════════════

/// 获取 PostgreSQL 当前 schema 版本
pub async fn get_current_version_pg(pool: &PgPool) -> Result<i64, StoreError> {
    let result: Result<Option<i64>, _> =
        sqlx::query_scalar("SELECT COALESCE(MAX(version), 0)::BIGINT FROM _schema_version")
            .fetch_one(pool)
            .await;

    match result {
        Ok(Some(v)) => Ok(v),
        Ok(None) => Ok(0),
        Err(_) => Ok(0),
    }
}

/// 记录已应用的 PostgreSQL 迁移
async fn record_migration_pg(
    pool: &PgPool,
    version: i64,
    description: &str,
) -> Result<(), StoreError> {
    sqlx::query(
        "INSERT INTO _schema_version (version, applied_at, description) VALUES ($1, $2, $3)",
    )
    .bind(version)
    .bind(Utc::now().timestamp_millis())
    .bind(description)
    .execute(pool)
    .await?;
    Ok(())
}

/// 运行所有未执行的 PostgreSQL 前向迁移（带 `pg_advisory_lock` 互斥）
pub async fn run_migrations_pg(pool: &PgPool) -> Result<Vec<AppliedMigration>, StoreError> {
    // 获取应用级互斥锁，防止多实例竞争迁移
    // 锁 ID: 0xEASYBOT_SCHEMA_MIGRATION = 1145258561
    sqlx::query("SELECT pg_advisory_lock(1145258561)")
        .execute(pool)
        .await
        .ok();

    let result = run_migrations_pg_inner(pool).await;

    sqlx::query("SELECT pg_advisory_unlock(1145258561)")
        .execute(pool)
        .await
        .ok();

    result
}

async fn run_migrations_pg_inner(pool: &PgPool) -> Result<Vec<AppliedMigration>, StoreError> {
    // 1. 确保版本追踪表存在
    sqlx::query(VERSION_TABLE_SQL).execute(pool).await?;
    // 2. 未版本化的旧数据库不在上线前兼容范围内。
    let current = get_current_version_pg(pool).await?;
    if current > SCHEMA_VERSION {
        return Err(StoreError::Database(format!(
            "PostgreSQL schema version {current} is newer than supported version {SCHEMA_VERSION}"
        )));
    }
    if current == 0 && has_existing_tables_pg(pool).await? {
        return Err(StoreError::Database(
            "Unversioned existing PostgreSQL schema is not supported; reset the database before starting"
                .into(),
        ));
    }

    // 3. 逐版执行
    let mut applied: Vec<AppliedMigration> = Vec::new();
    for m in MIGRATIONS {
        if m.version > current {
            tracing::info!(
                "Running PostgreSQL migration v{}: {}",
                m.version,
                m.description
            );
            if m.version == 5 {
                apply_pg_v5(pool).await?;
            } else {
                sqlx::raw_sql(m.sql_postgres).execute(pool).await?;
            }
            record_migration_pg(pool, m.version, m.description).await?;
            applied.push(AppliedMigration {
                version: m.version,
                description: m.description,
            });
            tracing::info!("PostgreSQL migration v{} applied", m.version);
        }
    }

    if !applied.is_empty() {
        let versions: Vec<String> = applied.iter().map(|m| format!("v{}", m.version)).collect();
        tracing::info!(
            "Applied {} PostgreSQL migration(s): {}",
            applied.len(),
            versions.join(", ")
        );
    }

    Ok(applied)
}

/// 检查 PostgreSQL 是否存在未版本化的数据表。
async fn has_existing_tables_pg(pool: &PgPool) -> Result<bool, StoreError> {
    let count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM information_schema.tables \
         WHERE table_schema = 'public' AND table_name IN ('sessions', 'messages', 'api_keys')",
    )
    .fetch_one(pool)
    .await
    .unwrap_or(0);
    Ok(count > 0)
}

/// v6: API Key 角色模板（RBAC-lite）：记录创建时使用的内置角色（可空 = 自定义权限）
const V6_SQLITE: &str = "ALTER TABLE api_keys ADD COLUMN role TEXT;";

const V6_POSTGRES: &str = "ALTER TABLE api_keys ADD COLUMN IF NOT EXISTS role TEXT;";

const V6_ROLLBACK_SQLITE: &str = "ALTER TABLE api_keys DROP COLUMN role;";

const V6_ROLLBACK_POSTGRES: &str = "ALTER TABLE api_keys DROP COLUMN IF EXISTS role;";

// ══════════════════════════════════════════════════════════════════
// 测试
// ══════════════════════════════════════════════════════════════════

#[cfg(test)]
mod tests {
    use super::*;

    /// 创建测试用 SQLite 内存数据库
    async fn create_test_pool() -> SqlitePool {
        SqlitePool::connect(":memory:")
            .await
            .expect("Failed to create in-memory SQLite pool")
    }

    #[tokio::test]
    async fn test_v6_adds_and_rolls_back_api_key_role_column() {
        let pool = create_test_pool().await;
        run_migrations(&pool).await.unwrap();
        let has_role: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM pragma_table_info('api_keys') WHERE name = 'role'",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(has_role, 1, "v6 must add api_keys.role");

        rollback_to(&pool, 5).await.unwrap();
        let after: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM pragma_table_info('api_keys') WHERE name = 'role'",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(after, 0, "rollback v6 must drop api_keys.role");
    }

    #[tokio::test]
    async fn test_migration_forward() {
        let pool = create_test_pool().await;

        // 空库 → 运行迁移 → 版本应为当前 schema 版本
        run_migrations(&pool).await.unwrap();
        let version = get_current_version(&pool).await.unwrap();
        assert_eq!(
            version, SCHEMA_VERSION,
            "After migration, schema version should be current"
        );

        // 验证表存在
        let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name IN ('sessions', 'messages', 'api_keys', 'outbound_deliveries', 'audit_events', 'api_usage_hourly', 'billing_events', 'api_idempotency', 'target_grants', '_schema_version')")
            .fetch_one(&pool)
            .await
            .unwrap_or(0);
        assert_eq!(count, 10, "All current schema tables should exist");
    }

    #[tokio::test]
    async fn test_v4_covers_outbound_delivery_order_by_queries() {
        use sqlx::Row as _;
        let pool = create_test_pool().await;
        run_migrations(&pool).await.unwrap();

        // v4 引入三个覆盖索引；缺失任何一个都会让对应查询退化为
        // TEMP B-tree，从而在每 250ms 的 outbox 轮询中泄漏匿名内存（#139）。
        let indexes: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM sqlite_master WHERE type='index' AND name IN (\
             'idx_outbound_deliveries_outbox',\
             'idx_outbound_deliveries_actor',\
             'idx_outbound_deliveries_session')",
        )
        .fetch_one(&pool)
        .await
        .unwrap_or(0);
        assert_eq!(indexes, 3, "v4 covering indexes should exist");

        let plan: String = sqlx::query(
            "EXPLAIN QUERY PLAN SELECT id FROM outbound_deliveries \
             WHERE state != 'pending' AND event_published = 0 \
             ORDER BY completed_at, id LIMIT 100",
        )
        .fetch_all(&pool)
        .await
        .unwrap()
        .iter()
        .map(|row| row.get::<String, _>(3))
        .collect::<Vec<_>>()
        .join(" | ");
        assert!(
            plan.contains("idx_outbound_deliveries_outbox"),
            "outbox query should use the covering index, got: {plan}"
        );
        assert!(
            !plan.to_lowercase().contains("temp b-tree"),
            "outbox query must not build a temp B-tree, got: {plan}"
        );
    }

    #[test]
    fn version_table_timestamp_is_64_bit() {
        assert!(VERSION_TABLE_SQL.contains("applied_at  BIGINT NOT NULL"));
    }

    #[tokio::test]
    async fn test_migration_idempotent() {
        let pool = create_test_pool().await;

        // 两次运行迁移
        run_migrations(&pool).await.unwrap();
        run_migrations(&pool).await.unwrap();

        let version = get_current_version(&pool).await.unwrap();
        assert_eq!(
            version, SCHEMA_VERSION,
            "Idempotent: version should stay current"
        );
    }

    #[tokio::test]
    async fn test_rollback_and_reapply() {
        let pool = create_test_pool().await;

        // 前向迁移
        run_migrations(&pool).await.unwrap();
        assert_eq!(get_current_version(&pool).await.unwrap(), SCHEMA_VERSION);

        // 验证 sessions 表存在
        let has_sessions: bool = sqlx::query_scalar(
            "SELECT COUNT(*) > 0 FROM sqlite_master WHERE type='table' AND name='sessions'",
        )
        .fetch_one(&pool)
        .await
        .unwrap_or(false);
        assert!(has_sessions, "sessions table should exist after migration");

        rollback_to(&pool, 0).await.unwrap();
        assert_eq!(get_current_version(&pool).await.unwrap(), 0);

        let has_sessions_after: bool = sqlx::query_scalar(
            "SELECT COUNT(*) > 0 FROM sqlite_master WHERE type='table' AND name='sessions'",
        )
        .fetch_one(&pool)
        .await
        .unwrap_or(false);
        assert!(
            !has_sessions_after,
            "sessions table should be gone after rollback"
        );

        run_migrations(&pool).await.unwrap();
        assert_eq!(get_current_version(&pool).await.unwrap(), SCHEMA_VERSION);
    }

    #[tokio::test]
    async fn test_reject_unversioned_existing_schema() {
        let pool = create_test_pool().await;

        // 未版本化的旧 schema 不再作为上线前兼容目标。
        sqlx::query(V1_SQLITE).execute(&pool).await.unwrap();

        let error = run_migrations(&pool).await.unwrap_err().to_string();
        assert!(error.contains("Unversioned existing SQLite schema"));
        assert_eq!(get_current_version(&pool).await.unwrap(), 0);
    }

    #[tokio::test]
    async fn test_rollback_to_non_existent_version() {
        let pool = create_test_pool().await;
        run_migrations(&pool).await.unwrap();

        // 回滚到相同版本应报错
        let result = rollback_to(&pool, SCHEMA_VERSION).await;
        assert!(result.is_err(), "Rollback to same version should fail");
    }

    async fn has_sessions_custom_name_column(pool: &SqlitePool) -> bool {
        sqlx::query_scalar(
            "SELECT COUNT(*) > 0 FROM pragma_table_info('sessions') WHERE name = 'custom_name'",
        )
        .fetch_one(pool)
        .await
        .unwrap_or(false)
    }

    #[tokio::test]
    async fn test_migration_v3_custom_name_column() {
        let pool = create_test_pool().await;

        // 前向迁移到 SCHEMA_VERSION=3，custom_name 列应存在
        run_migrations(&pool).await.unwrap();
        assert_eq!(get_current_version(&pool).await.unwrap(), SCHEMA_VERSION);
        assert!(
            has_sessions_custom_name_column(&pool).await,
            "custom_name column should exist after v3"
        );

        // 回滚到 v2 → 列消失
        rollback_to(&pool, 2).await.unwrap();
        assert!(
            !has_sessions_custom_name_column(&pool).await,
            "custom_name should be dropped on rollback to v2"
        );

        // 再次前向迁移 → 列回来
        run_migrations(&pool).await.unwrap();
        assert_eq!(get_current_version(&pool).await.unwrap(), SCHEMA_VERSION);
        assert!(
            has_sessions_custom_name_column(&pool).await,
            "custom_name should be re-added on re-migration"
        );
    }

    #[tokio::test]
    async fn test_migration_v3_upgrade_from_v2() {
        let pool = create_test_pool().await;

        // 构造真实 v2 库：先迁移到 v3 再回滚 v3，schema 与 v1+v2 完全一致
        run_migrations(&pool).await.unwrap();
        rollback_to(&pool, 2).await.unwrap();
        assert_eq!(get_current_version(&pool).await.unwrap(), 2);
        assert!(
            !has_sessions_custom_name_column(&pool).await,
            "v2 schema should not have custom_name"
        );

        // 升级：运行迁移 → 仅补 v3，custom_name 列出现
        run_migrations(&pool).await.unwrap();
        assert_eq!(get_current_version(&pool).await.unwrap(), SCHEMA_VERSION);
        assert!(
            has_sessions_custom_name_column(&pool).await,
            "v2 → v3 upgrade should add custom_name column"
        );
    }
}
