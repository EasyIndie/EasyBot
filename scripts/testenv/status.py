"""读取测试实例的 bot 状态（脱敏）。用法：status.py <base_url> <password> [--json]"""
import json
import re
import sys
import urllib.error
import urllib.request

TOKEN_PATTERNS = [
    re.compile(r"[0-9]{8,10}:[A-Za-z0-9_-]{30,}"),
    re.compile(r"[MNO][A-Za-z0-9_-]{23,25}\.[A-Za-z0-9_-]{6}\.[A-Za-z0-9_-]{27,}"),
    re.compile(r"(?i)(secret|token|access_token)=[^&\s\"]+"),
    re.compile(r"QQBot\s+[A-Za-z0-9._-]+"),
]


def redact(text):
    if not text:
        return text
    for pat in TOKEN_PATTERNS:
        text = pat.sub("<redacted>", text)
    return text[:200]


def call(base, path, key=None, method="GET", body=None):
    data = json.dumps(body).encode() if body is not None else None
    req = urllib.request.Request(base + path, data=data, method=method)
    if key:
        req.add_header("Authorization", f"Bearer {key}")
    if data:
        req.add_header("Content-Type", "application/json")
    try:
        with urllib.request.urlopen(req, timeout=15) as r:
            return r.status, json.load(r)
    except urllib.error.HTTPError as e:
        return e.code, {"raw": e.read().decode(errors="ignore")[:160]}


def main():
    base = sys.argv[1].rstrip("/")
    password = sys.argv[2]
    as_json = "--json" in sys.argv

    status, login = call(base, "/admin/login", method="POST", body={"password": password})
    if status != 200:
        print(f"登录失败 HTTP {status}: {login}", file=sys.stderr)
        return 1
    key = login["key"]

    _, bots = call(base, "/api/v1/bots?limit=500", key)
    items = bots.get("bots", [])
    if as_json:
        print(json.dumps(items, ensure_ascii=False, indent=2))
        return 0

    print(f"{'BOT':18} {'PLATFORM':10} {'STATE':12} {'HEALTH':10} {'CONN':5} LAST ERROR")
    for b in items:
        print(
            f"{b['id']:18} {b['platform']:10} {b['state']:12} "
            f"{(b['health'] or '-'):10} {str(b['connected']):5} {redact(b['last_error']) or '-'}"
        )
    enabled = [b for b in items if b["enabled"]]
    connected = [b for b in enabled if b["connected"]]
    print(f"\nenabled={len(enabled)} connected={len(connected)} total={len(items)}")
    return 0 if len(enabled) == len(connected) else 3


if __name__ == "__main__":
    sys.exit(main())
