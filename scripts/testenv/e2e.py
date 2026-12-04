"""双向消息回环验收（E2E）：等你给每个 bot 发一条消息 → 自动回复 → 校验双向。

用法：e2e.py <base_url> <password> [--timeout 180] [--text-prefix PREFIX]

判定（每个 enabled bot 一条）：
  inbound  ✓  收到你发的消息（且 session_key 以 `<bot_id>:` 开头 = 实例隔离）
  reply    ✓  自动回复被平台接受（status=ok）
  持久化   ✓  消息库里同时有 inbound + outbound 记录
"""
import json
import sys
import time
import urllib.error
import urllib.request

BASE = sys.argv[1].rstrip("/")
PASSWORD = sys.argv[2]
TIMEOUT = 180
for i, a in enumerate(sys.argv):
    if a == "--timeout":
        TIMEOUT = int(sys.argv[i + 1])

PREFIX = "EasyBot E2E"


def call(path, key=None, method="GET", body=None):
    data = json.dumps(body).encode() if body is not None else None
    req = urllib.request.Request(BASE + path, data=data, method=method)
    if key:
        req.add_header("Authorization", f"Bearer {key}")
    if data:
        req.add_header("Content-Type", "application/json")
    try:
        with urllib.request.urlopen(req, timeout=20) as r:
            return r.status, json.load(r)
    except urllib.error.HTTPError as e:
        raw = e.read().decode(errors="ignore")
        try:
            return e.code, json.loads(raw)
        except Exception:
            return e.code, {"raw": raw[:200]}


def main():
    status, login = call("/admin/login", method="POST", body={"password": PASSWORD})
    if status != 200:
        print(f"登录失败 HTTP {status}", file=sys.stderr)
        return 1
    admin = login["key"]

    _, data = call("/api/v1/bots?limit=500", admin)
    bots = {b["id"]: b for b in data.get("bots", [])}
    enabled = [i for i, b in bots.items() if b["enabled"]]
    if not enabled:
        print("没有 enabled 的 bot", file=sys.stderr)
        return 1

    print("请给下面这些 bot 各发一条消息（内容随意，例如 `ping`）：")
    for i in enabled:
        print(f"  - {i:18} {bots[i]['platform']}")
    print(f"\n我在 {TIMEOUT}s 内监听，收到后会自动回复同一条会话。\n")

    started = time.time()
    handles = {}          # bot_id -> {"chat_id","session_key","inbound_at","reply_ok","latency_ms"}
    sent_targets = set()

    while time.time() - started < TIMEOUT:
        _, hist = call("/api/v1/messages?limit=50", admin)
        for m in hist.get("messages", []):
            bot_id = m.get("bot_id") or ""
            if bot_id not in enabled:
                continue
            session_key = m.get("session_key") or ""
            role = (m.get("role") or "").lower()
            if role not in ("user", "inbound"):
                continue
            chat_id = m.get("chat_id")
            if not chat_id:
                continue
            key = (bot_id, chat_id)
            if key in sent_targets:
                continue
            sent_targets.add(key)

            ok_prefix = session_key.startswith(f"{bot_id}:")
            t0 = time.time()
            status, resp = call(
                "/api/v1/messages/send",
                admin,
                method="POST",
                body={
                    "target": f"{bot_id}:{chat_id}",
                    "text": f"✅ {PREFIX} 回环测试 · bot={bot_id} · {time.strftime('%H:%M:%S')}",
                },
            )
            latency = int((time.time() - t0) * 1000)
            # 平台发送成功的 status 是 "sent"（失败为 "failed"）；兼容历史 "ok"
            reply_ok = status == 200 and (resp.get("status") in ("ok", "sent"))
            handles[bot_id] = {
                "chat_id": chat_id,
                "session_key": session_key,
                "key_ok": ok_prefix,
                "reply_ok": reply_ok,
                "latency_ms": latency,
                "error": (resp.get("error") if isinstance(resp, dict) else None),
            }
            mark = "✓" if reply_ok else "✗"
            print(
                f"  {mark} {bot_id:18} 收到消息 → 自动回复 "
                f"{'成功' if reply_ok else '失败'} ({latency}ms)"
            )
            if len(handles) == len(enabled):
                break
        if len(handles) == len(enabled):
            break
        time.sleep(2)

    # 持久化校验：每个 bot 的消息库里应有 inbound + outbound
    print("\n持久化校验：")
    print(f"  {'BOT':18} {'INBOUND':8} {'OUTBOUND':9} {'SESSION KEY 前缀':10}")
    all_ok = True
    for bot_id in enabled:
        _, hist = call(f"/api/v1/messages?bot={bot_id}&limit=50", admin)
        msgs = hist.get("messages", [])
        inbound = sum(1 for m in msgs if (m.get("role") or "").lower() in ("user", "inbound"))
        outbound = sum(1 for m in msgs if (m.get("role") or "").lower() in ("assistant", "outbound"))
        key_ok = bool(handles.get(bot_id, {}).get("key_ok"))
        row_ok = inbound > 0 and outbound > 0 and key_ok
        all_ok &= row_ok
        print(
            f"  {'OK  ' if row_ok else 'FAIL'} {bot_id:18} {inbound:<8} {outbound:<9} "
            f"{'OK' if key_ok else 'MISMATCH'}"
        )

    missed = [b for b in enabled if b not in handles]
    if missed:
        print(f"\n未收到消息（{TIMEOUT}s 内）：{', '.join(missed)}")
        print("复查：testenv.sh status 看这些 bot 是否 Connected；确认你发给的是对应 bot。")

    print("\n结论：" + ("双向验收通过" if all_ok and not missed else "未全部通过"))
    return 0 if all_ok and not missed else 1


if __name__ == "__main__":
    sys.exit(main())
