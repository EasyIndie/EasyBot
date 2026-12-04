"""测试期泄漏审计：断言凭据不出现在日志/API/CLI 输出里。

用法：leak_audit.py <home_dir> <base_url> <password> <binary>
只输出「通过/命中哪个文件」，**从不输出凭据内容或片段**。
"""
import json
import pathlib
import subprocess
import sys
import urllib.request

TOKEN_SHAPES = [
    r"[0-9]{8,10}:[A-Za-z0-9_-]{30,}",
    r"[MNO][A-Za-z0-9_-]{23,25}\.[A-Za-z0-9_-]{6}\.[A-Za-z0-9_-]{27,}",
    r"cli_[A-Za-z0-9]{16,}",
]


def main():
    home = pathlib.Path(sys.argv[1]).expanduser()
    base = sys.argv[2].rstrip("/")
    password = sys.argv[3]
    binary = sys.argv[4]

    secrets = {}
    for f in sorted((home / "secrets").glob("*.token")):
        val = f.read_text(encoding="utf-8").strip()
        if len(val) >= 8:
            secrets[f.name] = val
    if not secrets:
        print("secrets/ 下没有凭据，跳过", file=sys.stderr)
        return 1

    import re

    def scan(label, text):
        hits = [n for n, v in secrets.items() if v in (text or "")]
        shaped = [p for p in TOKEN_SHAPES if re.search(p, text or "")]
        if hits or shaped:
            print(f"FAIL {label}: 命中凭据文件 {hits} / 形态 {shaped}")
            return False
        print(f"OK   {label}: 无凭据内容、无 token 形态")
        return True

    ok = True
    log = home / "server.log"
    ok &= scan("server.log", log.read_text(errors="ignore") if log.exists() else "")

    req = urllib.request.Request(
        base + "/admin/login", data=json.dumps({"password": password}).encode(), method="POST"
    )
    req.add_header("Content-Type", "application/json")
    with urllib.request.urlopen(req, timeout=10) as resp:
        key = json.load(resp)["key"]

    def get(path):
        r = urllib.request.Request(base + path, headers={"Authorization": f"Bearer {key}"})
        with urllib.request.urlopen(r, timeout=10) as resp:
            return resp.read().decode()

    ok &= scan("GET /api/v1/bots", get("/api/v1/bots?limit=500"))
    ok &= scan("GET /api/v1/config", get("/api/v1/config"))
    ok &= scan("GET /api/v1/logs", get("/api/v1/logs?limit=500"))

    if pathlib.Path(binary).exists():
        out = subprocess.run(
            [binary, "--dir", str(home), "bots", "list"], capture_output=True, text=True
        ).stdout
        ok &= scan("easybot bots list", out)

    print("\n结论：" + ("全部通过（无泄漏）" if ok else "发现泄漏，需立即处理"))
    return 0 if ok else 1


if __name__ == "__main__":
    sys.exit(main())
