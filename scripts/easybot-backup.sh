#!/usr/bin/env bash
# EasyBot database backup, verification and restore utility.

set -euo pipefail
umask 077

die() { echo "ERROR: $*" >&2; exit 1; }
need() { command -v "$1" >/dev/null 2>&1 || die "required command not found: $1"; }

sha256_file() {
  if command -v sha256sum >/dev/null 2>&1; then
    sha256sum "$1" | awk '{print $1}'
  else
    shasum -a 256 "$1" | awk '{print $1}'
  fi
}

usage() {
  cat <<'EOF'
Usage:
  easybot-backup.sh backup sqlite SOURCE_DB OUTPUT_DIR [--include-config CONFIG_DIR]
  easybot-backup.sh backup postgres OUTPUT_DIR [--include-config CONFIG_DIR]
  easybot-backup.sh verify ARCHIVE
  easybot-backup.sh restore sqlite ARCHIVE DESTINATION_DB [--force]
  easybot-backup.sh restore postgres ARCHIVE [--force]
  easybot-backup.sh restore-config ARCHIVE CONFIG_DIR [--force]

PostgreSQL commands read DATABASE_URL from the environment. Restore refuses to
overwrite a non-empty database unless --force is supplied.

--include-config 额外打一个 easybot-config-<ts>.tar.gz，包含**恢复网关所必需的配置**：
    bots.yaml（0600；自 RFC-0002 起是 bot 的唯一真值）
    gateway.yaml / gateway.local.yaml
    plugins/.trust（发布者信任状态）
    certs/（如存在）
  **不含** .env / secrets/：密钥请用独立的密钥管理（Docker secrets / Vault）。
  恢复后需重新注入凭据，否则 bot 会因缺少 token 而连不上。
EOF
}

write_checksum() {
  local archive="$1"
  sha256_file "$archive" > "${archive}.sha256"
}

verify_archive() {
  local archive="$1" checksum expected actual
  [ -f "$archive" ] || die "archive not found: $archive"
  checksum="${archive}.sha256"
  [ -f "$checksum" ] || die "checksum not found: $checksum"
  expected=$(awk 'NR == 1 {print $1}' "$checksum")
  actual=$(sha256_file "$archive")
  [ -n "$expected" ] && [ "$expected" = "$actual" ] || die "checksum mismatch: $archive"
  case "$archive" in
    *.tar.gz) : ;; # 配置包：无数据库级校验，仅 sha256
    *.sqlite3)
      need sqlite3
      [ "$(sqlite3 "$archive" 'PRAGMA integrity_check;')" = "ok" ] || die "SQLite integrity check failed"
      ;;
    *.dump) need pg_restore; pg_restore --list "$archive" >/dev/null ;;
    *) die "unsupported archive extension: $archive" ;;
  esac
  echo "Verified: $archive"
}

backup_sqlite() {
  local source="$1" output_dir="$2" timestamp archive
  need sqlite3
  [ -f "$source" ] || die "SQLite database not found: $source"
  [ ! -L "$source" ] || die "refusing to back up a symlink: $source"
  mkdir -p "$output_dir"
  timestamp=$(date -u '+%Y%m%dT%H%M%SZ')
  archive="${output_dir%/}/easybot-${timestamp}.sqlite3"
  [[ "$archive" != *"'"* && "$archive" != *$'\n'* ]] || die "output path contains unsupported characters"
  [ ! -e "$archive" ] || die "archive already exists: $archive"
  sqlite3 "$source" ".timeout 10000" ".backup '$archive'"
  [ "$(sqlite3 "$archive" 'PRAGMA integrity_check;')" = "ok" ] || die "backup integrity check failed"
  write_checksum "$archive"
  echo "$archive"
}

backup_postgres() {
  local output_dir="$1" timestamp archive
  need pg_dump
  [ -n "${DATABASE_URL:-}" ] || die "DATABASE_URL is required"
  mkdir -p "$output_dir"
  timestamp=$(date -u '+%Y%m%dT%H%M%SZ')
  archive="${output_dir%/}/easybot-${timestamp}.dump"
  [ ! -e "$archive" ] || die "archive already exists: $archive"
  pg_dump --format=custom --no-owner --no-privileges --file="$archive" "$DATABASE_URL"
  write_checksum "$archive"
  echo "$archive"
}

restore_sqlite() {
  local archive="$1" destination="$2" force="${3:-}" parent tmp previous
  verify_archive "$archive" >/dev/null
  [ ! -L "$destination" ] || die "refusing to replace a symlink: $destination"
  if { [ -e "${destination}-wal" ] || [ -e "${destination}-shm" ]; } && [ "$force" != "--force" ]; then
    die "WAL/SHM files exist; stop EasyBot cleanly and pass --force to restore"
  fi
  if [ -e "$destination" ] && [ "$force" != "--force" ]; then
    die "destination exists; stop EasyBot and pass --force to replace it"
  fi
  parent=$(dirname "$destination")
  mkdir -p "$parent"
  tmp="${destination}.restore.$$"
  cp "$archive" "$tmp"
  chmod 600 "$tmp"
  [ "$(sqlite3 "$tmp" 'PRAGMA integrity_check;')" = "ok" ] || die "restored copy integrity check failed"
  if [ -e "$destination" ]; then
    previous="${destination}.pre-restore.$(date -u '+%Y%m%dT%H%M%SZ')"
    mv "$destination" "$previous"
    [ ! -e "${destination}-wal" ] || mv "${destination}-wal" "${previous}-wal"
    [ ! -e "${destination}-shm" ] || mv "${destination}-shm" "${previous}-shm"
    echo "Previous database preserved at: $previous" >&2
  fi
  mv "$tmp" "$destination"
  echo "Restored: $destination"
}

restore_postgres() {
  local archive="$1" force="${2:-}" count
  need pg_restore
  need psql
  [ -n "${DATABASE_URL:-}" ] || die "DATABASE_URL is required"
  verify_archive "$archive" >/dev/null
  count=$(psql "$DATABASE_URL" -Atqc \
    "SELECT count(*) FROM pg_tables WHERE schemaname NOT IN ('pg_catalog','information_schema')")
  if [ "${count:-0}" != "0" ] && [ "$force" != "--force" ]; then
    die "target database is not empty; pass --force to clean and restore it"
  fi
  if [ "$force" = "--force" ]; then
    pg_restore --clean --if-exists --no-owner --no-privileges --dbname="$DATABASE_URL" "$archive"
  else
    pg_restore --no-owner --no-privileges --dbname="$DATABASE_URL" "$archive"
  fi
  echo "PostgreSQL restore completed"
}

# 打包配置目录中"恢复网关必需"的文件（不含密钥）。
backup_config() {
  local config_dir="$1" output_dir="$2" timestamp archive
  [ -d "$config_dir" ] || die "config dir not found: $config_dir"
  mkdir -p "$output_dir"
  timestamp=$(date -u '+%Y%m%dT%H%M%SZ')
  archive="${output_dir%/}/easybot-config-${timestamp}.tar.gz"
  [ ! -e "$archive" ] || die "archive already exists: $archive"

  local items=()
  for f in bots.yaml gateway.yaml gateway.local.yaml; do
    [ -f "${config_dir%/}/$f" ] && items+=("$f")
  done
  [ -f "${config_dir%/}/plugins/.trust" ] && items+=("plugins/.trust")
  [ -d "${config_dir%/}/certs" ] && items+=("certs")

  [ "${#items[@]}" -gt 0 ] || die "nothing to back up in $config_dir (no bots.yaml/gateway.yaml)"
  tar -czf "$archive" -C "$config_dir" "${items[@]}"
  chmod 600 "$archive"
  write_checksum "$archive"
  echo "$archive"
}

restore_config() {
  local archive="$1" config_dir="$2" force="${3:-}" tmp
  [ -f "$archive" ] || die "archive not found: $archive"
  [ -f "${archive}.sha256" ] && verify_archive "$archive" >/dev/null
  if [ -e "${config_dir%/}/bots.yaml" ] && [ "$force" != "--force" ]; then
    die "bots.yaml already exists in $config_dir; pass --force to overwrite"
  fi
  mkdir -p "$config_dir"
  tmp=$(mktemp -d)
  tar -xzf "$archive" -C "$tmp"
  [ -f "$tmp/bots.yaml" ] && install -m 600 "$tmp/bots.yaml" "${config_dir%/}/bots.yaml"
  [ -f "$tmp/gateway.yaml" ] && install -m 644 "$tmp/gateway.yaml" "${config_dir%/}/gateway.yaml"
  [ -f "$tmp/gateway.local.yaml" ] && install -m 600 "$tmp/gateway.local.yaml" "${config_dir%/}/gateway.local.yaml"
  if [ -f "$tmp/plugins/.trust" ]; then
    mkdir -p "${config_dir%/}/plugins"
    install -m 600 "$tmp/plugins/.trust" "${config_dir%/}/plugins/.trust"
  fi
  [ -d "$tmp/certs" ] && cp -R "$tmp/certs" "${config_dir%/}/" 2>/dev/null || true
  rm -rf "$tmp"
  echo "Restored config into: $config_dir"
  echo "IMPORTANT: .env / secrets are NOT in this archive — re-inject credentials before starting."
}

# 解析可选的 --include-config CONFIG_DIR（追加在末尾）
CONFIG_DIR_TO_BACKUP=""
parse_config_flag() {
  CONFIG_DIR_TO_BACKUP=""
  while [ "$#" -gt 0 ]; do
    case "$1" in
      --include-config)
        [ "$#" -ge 2 ] || die "--include-config requires CONFIG_DIR"
        CONFIG_DIR_TO_BACKUP="$2"; shift 2 ;;
      *)
        CONFIG_ARGS+=("$1"); shift ;;
    esac
  done
}

[ "$#" -ge 1 ] || { usage; exit 2; }
command_name="$1"; shift
CONFIG_ARGS=()
parse_config_flag "$@"
set -- "${CONFIG_ARGS[@]}"
case "$command_name" in
  backup)
    [ "$#" -ge 1 ] || die "backup type is required"
    type="$1"; shift
    case "$type" in
      sqlite)
        [ "$#" -eq 2 ] || die "sqlite backup requires SOURCE_DB OUTPUT_DIR"
        backup_sqlite "$1" "$2"
        [ -n "$CONFIG_DIR_TO_BACKUP" ] && backup_config "$CONFIG_DIR_TO_BACKUP" "$2"
        ;;
      postgres)
        [ "$#" -eq 1 ] || die "postgres backup requires OUTPUT_DIR"
        backup_postgres "$1"
        [ -n "$CONFIG_DIR_TO_BACKUP" ] && backup_config "$CONFIG_DIR_TO_BACKUP" "$1"
        ;;
      *) die "unsupported backup type: $type" ;;
    esac
    exit 0 ;;
  verify) [ "$#" -eq 1 ] || die "verify requires ARCHIVE"; verify_archive "$1" ;;
  restore)
    [ "$#" -ge 1 ] || die "restore type is required"
    type="$1"; shift
    case "$type" in
      sqlite) [ "$#" -ge 2 ] && [ "$#" -le 3 ] || die "sqlite restore requires ARCHIVE DESTINATION_DB [--force]"; restore_sqlite "$1" "$2" "${3:-}" ;;
      postgres) [ "$#" -ge 1 ] && [ "$#" -le 2 ] || die "postgres restore requires ARCHIVE [--force]"; restore_postgres "$1" "${2:-}" ;;
      *) die "unsupported restore type: $type" ;;
    esac ;;
  restore-config)
    [ "$#" -ge 2 ] && [ "$#" -le 3 ] || die "restore-config requires ARCHIVE CONFIG_DIR [--force]"
    restore_config "$1" "$2" "${3:-}" ;;
  -h|--help|help) usage ;;
  *) die "unknown command: $command_name" ;;
esac
