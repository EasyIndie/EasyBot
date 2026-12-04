"""识别「这些凭据在本机被谁占用」：运行中的容器 + 可读进程 env。

只输出占用关系（容器名/PID + 变量名），**绝不输出凭据值**。
退出码：0 = 全部空闲；2 = 有占用（供 testenv.sh init 自动降级为 disabled）。
"""
import json
import pathlib
import subprocess
import sys

secrets_dir = pathlib.Path(
    sys.argv[1] if len(sys.argv) > 1 else pathlib.Path.home() / ".easybot-test" / "secrets"
)

tokens = {}
for f in sorted(secrets_dir.glob("*.token")):
    val = f.read_text(encoding="utf-8").strip()
    if len(val) >= 8:
        tokens[f.stem] = val

# ── 运行中容器的 env ──
env_by_owner = {}
names = subprocess.run(
    ["docker", "ps", "--format", "{{.Names}}"], capture_output=True, text=True
).stdout.split()
for name in names:
    out = subprocess.run(
        ["docker", "inspect", name, "--format", "{{range .Config.Env}}{{println .}}{{end}}"],
        capture_output=True, text=True,
    ).stdout
    for line in out.splitlines():
        if "=" in line:
            k, v = line.split("=", 1)
            env_by_owner[f"container:{name}:{k}"] = v

# ── 进程 env ──
for p in pathlib.Path("/proc").iterdir():
    if not p.name.isdigit():
        continue
    try:
        raw = (p / "environ").read_bytes()
    except (OSError, PermissionError):
        continue
    for item in raw.split(b"\0"):
        if b"=" not in item:
            continue
        k, v = item.split(b"=", 1)
        env_by_owner[f"pid:{p.name}:{k.decode(errors='ignore')}"] = v.decode(errors="ignore")

occupied = {}
for bot, val in tokens.items():
    owners = sorted({o for o, v in env_by_owner.items() if v.strip() == val})
    if owners:
        occupied[bot] = owners

print(json.dumps({"tokens": sorted(tokens), "occupied": occupied}, indent=2))
sys.exit(2 if occupied else 0)
