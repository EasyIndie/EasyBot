"""管理后台「写操作」全流程验收（在测试实例上跑，全部可回滚/自清理）。

用法：ui_flows.py <base_url> <password>
覆盖：bot 增改停删、session 改名/还原、API Key 创建/轮换/吊销/清除、
      plugins 列表、config PUT（应 409）、logs/metrics/system 读取。
"""
import json
import sys
import time
import urllib.error
import urllib.parse
import urllib.request

BASE = sys.argv[1].rstrip("/")
PASSWORD = sys.argv[2]
results = []


def call(path, key=None, method="GET", body=None):
    data = json.dumps(body).encode() if body is not None else None
    req = urllib.request.Request(BASE + path, data=data, method=method)
    if key:
        req.add_header("Authorization", f"Bearer {key}")
    if data:
        req.add_header("Content-Type", "application/json")
    def parse(raw):
        if not raw:
            return {}
        try:
            return json.loads(raw)
        except Exception:
            # /api/v1/metrics 是 text/plain；/swagger 是 HTML
            return {"raw_len": len(raw)}

    try:
        with urllib.request.urlopen(req, timeout=20) as r:
            return r.status, parse(r.read())
    except urllib.error.HTTPError as e:
        return e.code, parse(e.read())


def check(name, ok, detail=""):
    results.append((name, bool(ok)))
    print(f"{'OK  ' if ok else 'FAIL'} {name}{(' — ' + detail) if detail else ''}")


def main():
    # 管理登录限流 5 次/分钟（burst 2）：连续跑 web_audit + ui_flows 会撞上，退避重试
    admin = None
    for attempt in range(4):
        status, body = call("/admin/login", method="POST", body={"password": PASSWORD})
        if status == 200 and body.get("key"):
            admin = body["key"]
            break
        if status == 429 and attempt < 3:
            print(f"  (登录被限流，{12 * (attempt + 1)}s 后重试)")
            time.sleep(12 * (attempt + 1))
            continue
        raise SystemExit(f"登录失败 HTTP {status}: {body}")
    if not admin:
        raise SystemExit("登录失败：未取得 key")
    probe = "flow-probe"

    # 清理上一次残留
    call(f"/api/v1/bots/{probe}", admin, "DELETE")

    # ── bot 生命周期 ──
    st, body = call(
        "/api/v1/bots", admin, "POST",
        {"id": probe, "platform": "telegram", "token": "x", "enabled": False},
    )
    # 202 Accepted：创建成功、启动异步
    check("创建 bot（enabled=false）", st in (200, 201, 202), f"HTTP {st}")

    st, body = call(f"/api/v1/bots/{probe}", admin, "PATCH", {"dataDir": "bots/flow-probe"})
    check("PATCH 修改 dataDir", st == 200 and body.get("data_dir", "").endswith("flow-probe"), f"HTTP {st}")

    st, _ = call(f"/api/v1/bots/{probe}/stop", admin, "POST")
    check("POST /bots/{id}/stop（已停止 → 幂等）", st == 200, f"HTTP {st}")

    st, body = call("/api/v1/bots?limit=500", admin)
    ids = {b["id"] for b in body.get("bots", [])}
    check("列表包含新建 bot", probe in ids, f"total={body.get('total')}")

    st, _ = call(f"/api/v1/bots/{probe}", admin, "DELETE")
    check("删除 bot", st == 200, f"HTTP {st}")
    st, _ = call(f"/api/v1/bots/{probe}", admin, "GET")
    check("删除后查询 → 404", st == 404, f"HTTP {st}")

    # ── session 改名 / 还原 ──
    st, body = call("/api/v1/sessions?limit=1", admin)
    sessions = body.get("sessions", [])
    if sessions:
        key = sessions[0]["key"]
        enc = urllib.parse.quote(key, safe="")
        st, _ = call(f"/api/v1/sessions/{enc}", admin, "PUT", {"custom_name": "flow-renamed"})
        check("PUT 会话自定义名", st == 200, f"HTTP {st}")
        st, body = call(f"/api/v1/sessions/{enc}", admin)
        got = body.get("custom_name") or body.get("session", {}).get("custom_name")
        check("读取到自定义名", got == "flow-renamed", str(got))
        # API 约定：custom_name 必填；空字符串 = 清空并回退自动推导（UI 同样发 ""）
        st, _ = call(f"/api/v1/sessions/{enc}", admin, "PUT", {"custom_name": ""})
        check("还原自定义名（空串 = 回退自动名）", st == 200, f"HTTP {st}")
        st, _ = call(f"/api/v1/sessions/{enc}", admin, "PUT", {})
        check("缺少 custom_name → 400（契约校验）", st == 400, f"HTTP {st}")
    else:
        check("会话改名（无会话可测，跳过）", True, "skipped")

    # ── 消息历史形状 ──
    st, body = call("/api/v1/messages?limit=2", admin)
    ok = st == 200 and isinstance(body.get("messages"), list)
    check("GET /messages 返回 messages 数组", ok, f"HTTP {st}")
    if ok and body["messages"]:
        m = body["messages"][0]
        check(
            "消息项含 bot_id/session_key/role",
            {"bot_id", "session_key", "role"} <= set(m.keys()),
            str(sorted(k for k in ("bot_id", "session_key", "role") if k in m)),
        )

    # ── API Key 生命周期 ──
    st, created = call(
        "/api/v1/api-keys", admin, "POST",
        {"name": "flow-probe", "permissions": ["messagessend"]},
    )
    check("创建 API Key", st == 200 and created.get("key"), f"HTTP {st}")
    kid = created.get("id")
    if kid:
        st, rotated = call(
            f"/api/v1/api-keys/{kid}/rotate", admin, "POST",
            {"expires_at": int(time.time() * 1000) + 30 * 24 * 3600 * 1000},  # +30d
        )
        check("轮换 API Key", st == 200 and rotated.get("key"), f"HTTP {st}")
        # 轮换会吊销旧 key → 后续操作针对新 key
        active = rotated.get("id") or kid
        st, _ = call(f"/api/v1/api-keys/{active}", admin, "DELETE")
        check("吊销 API Key", st == 200, f"HTTP {st}")
        st, _ = call(f"/api/v1/api-keys/{active}/purge", admin, "DELETE")
        check("清除 API Key", st == 200, f"HTTP {st}")
        # 对已吊销的旧 key 再吊销 → 4xx（不崩溃即可）
        st, _ = call(f"/api/v1/api-keys/{kid}", admin, "DELETE")
        check("重复吊销旧 key → 4xx（幂等性提示）", 400 <= st < 500, f"HTTP {st}")

    # ── 只读页面级端点 ──
    for path, name in [
        ("/api/v1/plugins", "plugins 列表"),
        ("/api/v1/adapters/types", "适配器类型"),
        ("/api/v1/logs?limit=5", "日志"),
        ("/api/v1/metrics", "指标"),
        ("/api/v1/system", "系统信息"),
        ("/api/v1/config", "配置读取"),
        ("/api/v1/health", "健康"),
    ]:
        st, _ = call(path, admin)
        check(f"GET {path.split('?')[0]}（{name}）", st == 200, f"HTTP {st}")

    # ── PUT /config 必须 409（审阅后重启）──
    st, _ = call("/api/v1/config", admin, "PUT", {})
    check("PUT /config → 409（设计如此）", st == 409, f"HTTP {st}")

    failed = [r for r in results if not r[1]]
    print(f"\n{len(results) - len(failed)}/{len(results)} 通过")
    return 0 if not failed else 1


if __name__ == "__main__":
    sys.exit(main())
