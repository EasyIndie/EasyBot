#!/usr/bin/env bash
set -euo pipefail
# 前端源码采用「垂直切片」多文件（templates/js/*.js），由 build.rs 按文件名排序
# 拼接进 templates/gen/admin.html。因此本测试在源文件集合上校验 XSS 不变量，
# 而不是单个 admin.js（该文件已在切片重构中移除）。
JS_DIR=crates/easybot-api/templates/js
mapfile -t FILES < <(find "$JS_DIR" -maxdepth 1 -name '*.js' -type f | sort)
[ "${#FILES[@]}" -gt 0 ] || { echo "no frontend js sources found under $JS_DIR" >&2; exit 1; }

for unsafe in '${m.platform}' '${m.chat_id}' '${m.text' '${s.platform}' '${s.last_message' '${getDisplayName(s)}' '${k.name}'; do
  if grep -Fq "$unsafe" "${FILES[@]}"; then
    echo "unescaped platform/customer data interpolation remains: $unsafe" >&2
    exit 1
  fi
done
if grep -Eq 'sessionStorage\.setItem\([^,]*(api|key|token)' "${FILES[@]}"; then
  echo "credential is persisted to sessionStorage" >&2
  exit 1
fi
for required in "escapeHtml(String(m.chat_id" "escapeHtml(String(m.text" \
  "escapeHtml(String(s.last_message" "escapeHtml(String(getDisplayName(s)"; do
  grep -Fq "$required" "${FILES[@]}" || { echo "missing XSS escaping invariant: $required" >&2; exit 1; }
done
# ── CSP / 内联执行面（issue #242）────────────────────────────────────
# 1) 布局里每个 <script> 必须带 nonce 占位符（否则收紧后的 CSP 会直接拦掉它）
for layout in crates/easybot-api/templates/*_layout.html; do
  while IFS= read -r tag; do
    case "$tag" in
      *'nonce="__CSP_NONCE__"'*) : ;;
      *) echo "$layout: <script> without CSP nonce placeholder: $tag" >&2; exit 1 ;;
    esac
  done < <(grep -o '<script[^>]*>' "$layout" || true)
done

# 2) 源码里不允许再出现内联事件属性（会被 CSP 拒绝执行，且不报错到页面）
if grep -rnE ' (onclick|onchange|oninput|onsubmit|onload|onerror|onkeydown|onkeyup|onfocus|onblur)='   crates/easybot-api/templates/*.html crates/easybot-api/templates/js/*.js \
  | grep -vE '^\S+:[0-9]+:\s*(//|\*)' | grep -v '过去直接写'; then
  echo "inline event handler attribute found (blocked by CSP)" >&2
  exit 1
fi

# 3) CSP 策略本身：script-src 不得含 unsafe-inline，也不得放行任何外部域
if ! bash scripts/check-csp-policy.sh; then
  exit 1
fi

echo "Admin stored-XSS invariant test passed (incl. CSP nonce / no-inline-script)"
