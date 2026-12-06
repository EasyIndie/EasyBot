"""管理后台全功能验收 + OpenAPI 完备性审计。

用法：web_audit.py <base_url> <password> <repo_root>

检查：
  1. 页面：/admin /docs /home /swagger /openapi.json 均 200
  2. 前端静态契约：JS 里 getElementById 的 id 是否都存在于 admin.html（缺 = 必然报错）
  3. 前端调用的 API：从 templates/js 抽取 /api/v1/* 并逐个探测（GET 允许 404/405，不允许 5xx）
  4. OpenAPI 完备性：server.rs 注册的路由 vs /openapi.json 的 paths
  5. OpenAPI 质量：每个 operation 有 tag/summary，且 2xx 响应存在
"""
import json
import pathlib
import re
import sys
import urllib.error
import urllib.request

BASE = sys.argv[1].rstrip("/")
PASSWORD = sys.argv[2]
ROOT = pathlib.Path(sys.argv[3])

failures = []
warnings = []


def call(path, key=None, method="GET"):
    req = urllib.request.Request(BASE + path, method=method)
    if key:
        req.add_header("Authorization", f"Bearer {key}")
    try:
        with urllib.request.urlopen(req, timeout=15) as r:
            body = r.read()
            return r.status, body, dict(r.headers)
    except urllib.error.HTTPError as e:
        return e.code, e.read(), dict(e.headers)


def main():
    # ── 1) 页面可用性 ──
    print("== 页面 ==")
    # 测试环境设置了 api.openapi_public: true，因此 /swagger 与 /openapi.json 公开；
    # 默认部署下两者分别为 404 / 401（见 crates/easybot-api/tests/routes.rs 的断言）。
    # 注意：/swagger 现在是说明页（Swagger UI 与 nonce-CSP 不兼容已下线），
    # 断言它 200 且**不引用 swagger-ui 资源**，避免「挂回 Swagger UI → 白屏」回归。
    status, swagger_body, _ = call("/swagger")
    if b"swagger-ui" in swagger_body:
        print("  FAIL /swagger 不得引用 swagger-ui 资源（CSP 会拦截）")
        failures.append("swagger-ui assets referenced")
    for path in ("/admin", "/docs", "/swagger", "/openapi.json", "/", "/api/v1/live"):
        status, body, _ = call(path)
        # 页面要求有内容；API 探针只要求 200
        ok = status == 200 and (len(body) > 200 or path.startswith("/api/"))
        print(f"  {'OK  ' if ok else 'FAIL'} GET {path:16} HTTP {status} ({len(body)} B)")
        if not ok:
            failures.append(f"page {path} HTTP {status}")

    status, admin_html, _ = call("/admin")
    html = admin_html.decode(errors="ignore")

    # ── 2) 前端静态契约：JS 引用的 DOM id 是否存在 ──
    print("\n== 前端 DOM 契约（JS getElementById vs admin.html）==")
    js_files = sorted((ROOT / "crates/easybot-api/templates/js").glob("*.js"))
    referenced = set()
    for f in js_files:
        text = f.read_text(encoding="utf-8")
        referenced |= set(re.findall(r"getElementById\(\s*['\"]([A-Za-z0-9_-]+)['\"]", text))
        referenced |= set(re.findall(r"querySelector\(\s*['\"]#([A-Za-z0-9_-]+)['\"]", text))

    present = set(re.findall(r'id="([A-Za-z0-9_-]+)"', html))
    # 运行时动态创建的 id（JS 里 `el.id = 'x'` / `createElement` 后赋值）不算缺失
    dynamic = set()
    for f in js_files:
        text = f.read_text(encoding="utf-8")
        dynamic |= set(re.findall(r"\.id\s*=\s*['\"]([A-Za-z0-9_-]+)['\"]", text))
    dynamic |= {i for i in referenced if i.startswith(("detail-", "toast"))}
    missing = sorted(referenced - present - dynamic)
    print(f"  JS 引用 {len(referenced)} 个 id，admin.html 中缺失 {len(missing)} 个")
    for m in missing:
        print(f"  FAIL 缺少元素 #{m}")
        failures.append(f"missing dom id {m}")
    if not missing:
        print("  OK   全部存在")

    # ── 3) 前端调用的 API 探测 ──
    print("\n== 前端 API 调用 ==")
    patterns = [
        r"api\(\s*[`'\"]([/]api/v1/[^`'\"]*)",
        r"'/api/v1/[^']*'",
        r"\"/api/v1/[^\"]*\"",
    ]
    paths = set()
    for f in js_files:
        text = f.read_text(encoding="utf-8")
        for pat in patterns:
            for m in re.findall(pat, text):
                raw = m.strip("'\"`")
                if raw.startswith("/api/v1/"):
                    paths.add(raw)
    normalized = set()
    for p in paths:
        p = re.sub(r"\$\{[^}]+\}", "x", p)      # 模板字符串变量
        p = re.sub(r"\\$\\{[^}]+}", "x", p)
        p = p.split("?")[0]
        p = re.sub(r"/{2,}", "/", p)
        p = p.rstrip("/")
        normalized.add(p)
    # 只探测无路径参数的（有 {id} 的会 404，跳过）
    probe = sorted(p for p in normalized if "{x}" not in p and not p.endswith("/x"))

    status, _, _ = call("/admin/login", method="POST")
    status, body, _ = call(
        "/admin/login", method="POST"
    ) if False else (None, None, None)

    # 登录拿 key（用原始 POST，走 JSON）
    req = urllib.request.Request(
        BASE + "/admin/login",
        data=json.dumps({"password": PASSWORD}).encode(),
        method="POST",
    )
    req.add_header("Content-Type", "application/json")
    with urllib.request.urlopen(req, timeout=15) as r:
        key = json.load(r)["key"]

    def probe_get(path):
        status, body, _ = call(path, key)
        return status

    limit = {"x": "1"}
    bad = []
    for p in probe:
        q = p
        if p in ("/api/v1/messages", "/api/v1/sessions", "/api/v1/logs", "/api/v1/bots", "/api/v1/adapters"):
            q = p + "?limit=1"
        st = probe_get(q)
        if st >= 500:
            bad.append((p, st))
    print(f"  探测 {len(probe)} 个 GET 端点，5xx {len(bad)} 个")
    for p, st in bad:
        print(f"  FAIL {p} → HTTP {st}")
        failures.append(f"api 5xx {p}")

    # ── 4) OpenAPI 完备性：server.rs 路由 vs /openapi.json ──
    print("\n== OpenAPI 完备性 ==")
    status, body, _ = call("/openapi.json")
    if status != 200:
        failures.append("openapi.json unavailable")
        return finish()
    doc = json.loads(body)
    openapi_paths = set(doc.get("paths", {}).keys())

    server_rs = (ROOT / "crates/easybot-api/src/server.rs").read_text(encoding="utf-8")
    base = "/api/v1"
    raw_paths = set(re.findall(r'\.route\(\s*"([^"]+)"', server_rs))
    # 纯页面/开发端点不进 OpenAPI 是正常的
    page_only = {
        "/", "/docs", "/swagger", "/swagger/", "/metrics", "/openapi.json",
        "/admin", "/admin/_dev/revision",
    }

    def variants(route):
        """server.rs 里的路由可能挂在根上或 /api/v1 下，两种拼法都算候选。"""
        out = {route}
        if not route.startswith(base):
            out.add(base + route)
        return out

    documented = set(openapi_paths)
    missing_in_doc = sorted(
        r for r in raw_paths - page_only if not (variants(r) & documented)
    )
    stale_in_doc = sorted(
        p for p in documented if not any(p in variants(r) for r in raw_paths - page_only)
    )

    print(f"  server.rs 注册 {len(raw_paths - page_only)} 条，OpenAPI 文档 {len(documented)} 条")
    print(f"  路由有、文档缺：{len(missing_in_doc)}")
    for pth in missing_in_doc:
        print(f"  WARN {pth} 未出现在 OpenAPI")
        warnings.append(f"openapi missing path {pth}")
    print(f"  文档有、路由无：{len(stale_in_doc)}")
    for pth in stale_in_doc:
        print(f"  WARN {pth} 在文档中但未在 server.rs 找到")
        warnings.append(f"openapi stale path {pth}")

    # ── 5) OpenAPI 质量：tag/summary/2xx ──
    print("\n== OpenAPI 质量 ==")
    problems = 0
    for path, ops in doc.get("paths", {}).items():
        for method, op in ops.items():
            if method not in ("get", "post", "put", "patch", "delete"):
                continue
            issues = []
            if not op.get("tags"):
                issues.append("no tag")
            if not op.get("summary"):
                issues.append("no summary")
            responses = op.get("responses", {})
            codes = [str(c) for c in responses]
            # 101 = WebSocket 升级；仅 409 = 故意的「审阅后重启」端点（PUT /config）
            if not any(c.startswith("2") or c == "101" for c in codes) and "409" not in codes:
                issues.append("no success/101/409 documented")
            if issues:
                problems += 1
                print(f"  WARN {method.upper():6} {path:45} {'/'.join(issues)}")
    print(f"  共 {problems} 个 operation 有质量缺口")
    return finish()


def finish():
    print()
    if failures:
        print(f"✗ {len(failures)} 个失败项：")
        for f in failures:
            print("  -", f)
    else:
        print("✓ 无失败项（页面/DOM 契约/API/OpenAPI 覆盖）")
    if warnings:
        print(f"⚠ {len(warnings)} 个警告项（不阻断）")
    return 0 if not failures else 1


if __name__ == "__main__":
    sys.exit(main())
