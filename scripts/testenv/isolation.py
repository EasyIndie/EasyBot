"""隔离验收矩阵（自动发现 bot，不硬编码）。

用法：isolation.py <base_url> <password> [--allow-partial]

检查：
  1. enabled 的 bot 全部 Connected
  2. 每个平台下的多实例：/adapters?platform= 数量与 id 集合一致，dataDir 互不相同
  3. metrics 覆盖每个 bot（bot 标签）
  4. 授权隔离：只授权某 bot 的 key，访问其它 bot 必须 403
  5. 生命周期隔离：停一个实例，同平台另一个实例与其它平台不受影响
"""
import json
import sys
import urllib.error
import urllib.request

results = []


def call(base, path, key=None, method="GET", body=None):
    data = json.dumps(body).encode() if body is not None else None
    req = urllib.request.Request(base + path, data=data, method=method)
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
            return e.code, {"raw": raw[:120]}


def check(name, ok, detail=""):
    results.append((name, bool(ok)))
    print(f"{'OK  ' if ok else 'FAIL'} {name}{(' — ' + detail) if detail else ''}")


def main():
    base = sys.argv[1].rstrip("/")
    password = sys.argv[2]
    from _auth import LoginError, login as admin_login

    try:
        admin = admin_login(base, password)
    except LoginError as error:
        print(str(error), file=sys.stderr)
        return 1

    _, data = call(base, "/api/v1/bots?limit=500", admin)
    bots = {b["id"]: b for b in data.get("bots", [])}
    enabled = [i for i, b in bots.items() if b["enabled"]]
    if not enabled:
        print("没有 enabled 的 bot（先 testenv.sh init / 改 bots.yaml）", file=sys.stderr)
        return 1

    connected = [i for i in enabled if bots[i]["connected"]]
    # `--allow-partial`：把当前未连接的实例从「期望集合」里排除（例如它的凭据正在更换），
    # 但必须打印出来 —— 静默跳过等于把「有 bot 坏了」藏起来。
    allow_partial = "--allow-partial" in sys.argv
    excluded = [i for i in enabled if i not in connected] if allow_partial else []
    expected = [i for i in enabled if i not in excluded]
    if excluded:
        reasons = ", ".join(
            f"{i}（{(bots[i].get('last_error') or '未连接')[:40]}）" for i in excluded
        )
        print(f"WARN --allow-partial：暂时不要求这些实例连接：{reasons}")
    check(
        f"enabled bot 全部 Connected ({len([i for i in expected if bots[i]['connected']])}/{len(expected)})",
        all(bots[i]["connected"] for i in expected),
    )

    check(
        "实例 dataDir 互不相同",
        len({bots[i]["data_dir"] for i in enabled}) == len(enabled),
    )

    # 按平台分组；>=2 个实例的平台验证「同平台多实例」
    by_platform = {}
    for i in enabled:
        by_platform.setdefault(bots[i]["platform"], []).append(i)
    for platform, ids in sorted(by_platform.items()):
        if len(ids) < 2:
            continue
        _, resp = call(base, f"/api/v1/bots?platform={platform}", admin)
        listed = sorted(b["id"] for b in resp.get("bots", []))
        check(
            f"{platform}: /bots?platform= 返回 {len(ids)} 个实例",
            resp.get("total") == len(ids) and listed == sorted(ids),
            str(listed),
        )

    # metrics 覆盖
    try:
        req = urllib.request.Request(base + "/api/v1/metrics", headers={"Authorization": f"Bearer {admin}"})
        with urllib.request.urlopen(req, timeout=15) as r:
            metrics = r.read().decode()
        # 未连接的实例本来就不会有 status 序列（见 AdapterManager::purge/forget 语义）
        missing = [i for i in expected if f'bot="{i}"' not in metrics]
        check("metrics 覆盖所有 enabled bot", not missing, str(missing))
    except Exception as e:  # noqa: BLE001
        check("metrics 可读", False, str(e))

    # 授权隔离
    status, created = call(
        base, "/api/v1/api-keys", admin, method="POST",
        body={"name": "testenv-isolation", "permissions": ["messagessend"]},
    )
    if status != 200:
        check("创建受限 API Key", False, f"HTTP {status}")
        return finish()

    scoped = created["key"]
    scoped_bot = enabled[0]
    call(
        base, f"/api/v1/subjects/{created['subject_id']}/target-grants", admin, method="POST",
        body={"platform": scoped_bot, "chat_id": "0", "actions": ["messages:send"]},
    )
    others = [i for i in enabled if i != scoped_bot]
    for target in others[:4]:
        status, _ = call(
            base, "/api/v1/messages/send", scoped, method="POST",
            body={"target": f"{target}:0", "text": "isolation probe"},
        )
        check(f"未授权目标 {target} → 403", status == 403, f"HTTP {status}")

    # 生命周期隔离

    if len(expected) >= 2:
        # 受害者从 expected 里挑（拿一个已坏的实例做对照，测不出任何东西）
        candidates = [i for i in others if i in expected]
        victim = candidates[0] if candidates else expected[-1]
        call(base, f"/api/v1/bots/{victim}/stop", admin, method="POST")
        import time

        time.sleep(2)
        _, after_data = call(base, "/api/v1/bots?limit=500", admin)
        after = {b["id"]: b for b in after_data.get("bots", [])}
        check(f"停止 {victim} → Stopped", after[victim]["state"] == "Stopped")
        survivors = [i for i in expected if i != victim]
        check(
            f"其余 {len(survivors)} 个实例不受影响",
            all(after[i]["connected"] for i in survivors),
        )
        call(base, f"/api/v1/bots/{victim}/start", admin, method="POST")

    # 清理探针 key
    call(base, f"/api/v1/api-keys/{created['id']}", admin, method="DELETE")
    call(base, f"/api/v1/api-keys/{created['id']}/purge", admin, method="DELETE")
    return finish()


def finish():
    failed = [r for r in results if not r[1]]
    print(f"\n{len(results) - len(failed)}/{len(results)} 通过")
    return 0 if not failed else 1


if __name__ == "__main__":
    sys.exit(main())
