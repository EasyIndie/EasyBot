#!/usr/bin/env bash
set -euo pipefail

ROOT=$(git rev-parse --show-toplevel)
TMP_DIR=$(mktemp -d "${TMPDIR:-/tmp}/easybot-release-assets.XXXXXX")
trap 'rm -rf "$TMP_DIR"' EXIT
printf 'verified release artifact' > "$TMP_DIR/easybot-test-target"
(
  cd "$TMP_DIR"
  if command -v sha256sum >/dev/null 2>&1; then
    sha256sum easybot-test-target > checksums.txt
  else
    shasum -a 256 easybot-test-target > checksums.txt
  fi
)
"$ROOT/scripts/verify-release-assets.sh" "$TMP_DIR" >/dev/null
printf 'tampered' >> "$TMP_DIR/easybot-test-target"
if "$ROOT/scripts/verify-release-assets.sh" "$TMP_DIR" >/dev/null 2>&1; then
  echo "Tampered release artifact unexpectedly passed verification" >&2
  exit 1
fi
echo "Release asset verification test passed"


# ── Deploy kit 完整性：生产 compose 挂载的本地文件必须被打包 ──────────────
# 漏复制会让工具包解压即部署失败（挂载到空文件 / Caddy 起不来），而单看 CI 是绿的。
python3 - "$ROOT" <<'PY'
import pathlib
import re
import sys

root = pathlib.Path(sys.argv[1])
compose = (root / 'deploy/docker-compose.production.yml').read_text(encoding='utf-8')
builder = (root / 'scripts/build-deploy-kit.sh').read_text(encoding='utf-8')

# 形如 `- ./Caddyfile:/etc/caddy/Caddyfile:ro` 或 `- ../gateway.yaml:/x`
mounts = set(re.findall(r'-\s+(\.{1,2}/[^:\s]+):', compose))
missing = []
for mount in sorted(mounts):
    # 相对路径按 compose 文件所在目录（deploy/）解析
    source = (root / 'deploy' / mount).resolve()
    if not source.exists():
        missing.append(f'{mount} (source file does not exist)')
        continue
    if source.name not in builder:
        missing.append(f'{mount} (not copied by build-deploy-kit.sh)')

if missing:
    sys.exit('deploy kit incomplete:\n  ' + '\n  '.join(missing))

# 工具包里的 compose 必须是仓库版本（quickstart 只允许改镜像 tag）
if 'compose.quickstart.yml' not in builder or 'deploy/docker-compose.production.yml' not in builder:
    sys.exit('build-deploy-kit.sh 未打包 expected compose files')

print(f'deploy kit integrity OK ({len(mounts)} mounts covered)')
PY
