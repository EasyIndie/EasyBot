#!/usr/bin/env bash
set -euo pipefail

ROOT=$(git rev-parse --show-toplevel)
cd "$ROOT"

VERSION=${1:-$(sed -n 's/^version = "\([^"]*\)"/\1/p' Cargo.toml | head -1)}
[[ "$VERSION" =~ ^[0-9]+\.[0-9]+\.[0-9]+([+-][0-9A-Za-z.-]+)?$ ]] || {
  echo "Invalid semantic version: $VERSION" >&2; exit 1;
}

CURRENT=$(sed -n 's/^version = "\([^"]*\)"/\1/p' Cargo.toml | head -1)
[ "$CURRENT" = "$VERSION" ] || { echo "Cargo.toml version mismatch" >&2; exit 1; }
grep -q "^## \[$VERSION\]" CHANGELOG.md || { echo "CHANGELOG entry [$VERSION] missing" >&2; exit 1; }

for file in LICENSE SECURITY.md README.md deny.toml Dockerfile.release deploy/Caddyfile \
  deploy/docker-compose.production.yml scripts/production-up.sh \
  scripts/production-backup.sh \
  scripts/production-restore.sh \
  scripts/production-backup-retention.sh \
  crates/easybot-api/src/snapshots/easybot_api__openapi__tests__openapi_v1_contract.snap \
  "docs/05 commercial-readiness.md" "docs/06 privacy-and-data-rights.md" \
  commercial/evidence.env.example \
  "docs/07 commercial-release.md" "docs/13 commercialization-roadmap.md" \
  deploy/gateway.production.local.yaml \
  "docs/09 billing-integration.md" \
  "docs/10 message-idempotency.md" \
  scripts/easybot-backup.sh scripts/test-backup.sh easybot-alerts.yml; do
  [ -s "$file" ] || { echo "Required commercial release file missing: $file" >&2; exit 1; }
done
if find crates/easybot-api/src/snapshots -name '*.snap.new' -type f | grep -q .; then
  echo "Unreviewed OpenAPI snapshot update is pending" >&2
  exit 1
fi

PREFLIGHT_DIR="${TMPDIR:-/tmp}/easybot-preflight-$$"
trap 'rm -rf "$PREFLIGHT_DIR"' EXIT
# 以发布特性构建/运行预检，使随后 workspace 测试直接复用正确的插件版 target/debug/easybot
# （不带 plugin-system 的 cargo run 会把该二进制重建成无插件版，导致 cli::test_* 误报失败）。
cargo run -q -p easybot-bin --features "default,plugin-system" -- --init --dir "$PREFLIGHT_DIR" >/dev/null 2>&1
grep -q '^# EASYBOT_ALLOW_PLAINTEXT=true$' "$PREFLIGHT_DIR/.env" || {
  echo "Generated environment must keep plaintext opt-in commented" >&2; exit 1;
}

bash -n scripts/easybot-backup.sh
bash -n scripts/test-backup.sh
bash -n scripts/commercial-launch-gate.sh scripts/test-commercial-launch-gate.sh
bash -n scripts/test-admin-xss.sh scripts/check-csp-policy.sh
bash -n scripts/test-container-contract.sh
bash -n scripts/verify-container-image.sh scripts/test-container-image-verification.sh
bash -n scripts/test-actions-pinning.sh
bash -n scripts/check-dead-frontend.sh
bash -n scripts/production-up.sh scripts/test-production-up.sh
bash -n scripts/production-backup.sh
bash -n scripts/test-production-backup.sh
bash -n scripts/production-restore.sh scripts/test-production-restore.sh
bash -n scripts/production-backup-retention.sh scripts/test-production-backup-retention.sh
bash -n scripts/test-release-workflow-security.sh
bash -n scripts/check-dependency-duplicates.sh
bash -n scripts/generate-version-manifest.sh scripts/test-version-manifest.sh
bash -n scripts/dev-ui.sh scripts/test-admin-ui.sh
bash -n scripts/check-secrets.sh scripts/setup-test-secrets.sh scripts/test-tokenfile-secrets.sh
bash -n scripts/testenv.sh
bash -n scripts/test-testenv-bundle.sh
python3 -m py_compile scripts/testenv/*.py
bash scripts/test-backup.sh >/dev/null
bash scripts/test-release-assets.sh >/dev/null
bash scripts/test-commercial-launch-gate.sh >/dev/null
bash scripts/test-admin-xss.sh >/dev/null
bash scripts/check-csp-policy.sh >/dev/null
bash scripts/test-container-contract.sh >/dev/null
bash scripts/test-container-image-verification.sh >/dev/null
bash scripts/test-actions-pinning.sh >/dev/null
bash scripts/check-dead-frontend.sh >/dev/null
bash scripts/test-production-up.sh >/dev/null
bash scripts/test-production-backup.sh >/dev/null
bash scripts/test-production-restore.sh >/dev/null
bash scripts/test-production-backup-retention.sh >/dev/null
bash scripts/test-release-workflow-security.sh >/dev/null
bash scripts/check-dependency-duplicates.sh >/dev/null
bash scripts/test-version-manifest.sh >/dev/null
bash scripts/test-admin-ui.sh >/dev/null
bash scripts/test-testenv-bundle.sh >/dev/null
bash scripts/check-secrets.sh --all >/dev/null
bash scripts/test-tokenfile-secrets.sh >/dev/null
cargo test -q -p easybot-api openapi_v1_contract_snapshot -- --test-threads=1
# ── 管理后台全功能验收（页面 / DOM 契约 / API / OpenAPI / 写操作流程）──
# 需要本机已配置测试凭据（~/.easybot-test）。CI 上没有 → 自动跳过，不阻断发版。
# 关闭：EASYBOT_PREFLIGHT_SKIP_WEB=1
TEST_HOME=${EASYBOT_TEST_HOME:-$HOME/.easybot-test}
if [ "${EASYBOT_PREFLIGHT_SKIP_WEB:-0}" = "1" ]; then
  echo "⏭  跳过管理后台验收（EASYBOT_PREFLIGHT_SKIP_WEB=1）"
elif [ -f "$TEST_HOME/gateway.yaml" ] && [ -f "$TEST_HOME/bots.yaml" ] && command -v python3 >/dev/null 2>&1; then
  echo "▶ 管理后台全功能验收（$TEST_HOME）"
  WEB_WAS_RUNNING=0
  if [ -f "$TEST_HOME/testenv.pid" ] && kill -0 "$(cat "$TEST_HOME/testenv.pid")" 2>/dev/null; then
    WEB_WAS_RUNNING=1
  fi
  bash scripts/testenv.sh start
  if ! bash scripts/testenv.sh web; then
    [ "$WEB_WAS_RUNNING" = "0" ] && bash scripts/testenv.sh stop || true
    echo "✗ 管理后台验收失败" >&2
    exit 1
  fi
  # 只停掉「本次预检启动的」实例；开发中的实例保持运行
  [ "$WEB_WAS_RUNNING" = "0" ] && bash scripts/testenv.sh stop || true
else
  echo "⏭  跳过管理后台验收（未配置 $TEST_HOME，或缺少 python3）"
fi

echo "Commercial release preflight passed for v$VERSION"
