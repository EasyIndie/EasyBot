"""测试脚本共用的管理后台登录（带 429 退避，且支持复用已签发的会话）。

为什么需要：
- `/admin/login` 有速率限制（5 次/分钟、burst 2）。`testenv.sh verify` 会连着跑
  status → isolation → leak_audit，每个脚本各登录一次 → 第 3 个直接 429，
  看起来像「验收失败」，其实是脚本自己把自己的限流打满了。
- 修法有两层：本模块在 429 时按 `Retry-After` 退避重试；`testenv.sh` 若已登录，
  通过 `EASYBOT_TEST_KEY` 把会话传给子脚本，一整轮验收只登录一次。
"""

import json
import os
import sys
import time
import urllib.error
import urllib.request

ENV_KEY = "EASYBOT_TEST_KEY"


class LoginError(RuntimeError):
    pass


def login(base: str, password: str, attempts: int = 8) -> str:
    """返回管理会话 key。优先复用 `EASYBOT_TEST_KEY`。"""
    cached = os.environ.get(ENV_KEY)
    if cached:
        return cached

    body = json.dumps({"password": password}).encode()
    for attempt in range(1, attempts + 1):
        req = urllib.request.Request(base + "/admin/login", data=body, method="POST")
        req.add_header("Content-Type", "application/json")
        try:
            with urllib.request.urlopen(req, timeout=10) as resp:
                key = json.load(resp)["key"]
                os.environ[ENV_KEY] = key
                return key
        except urllib.error.HTTPError as error:
            if error.code == 429 and attempt < attempts:
                wait = error.headers.get("Retry-After") if error.headers else None
                try:
                    delay = float(wait) if wait else 0.0
                except (TypeError, ValueError):
                    delay = 0.0
                # 服务器给的是「每分钟 5 次」，等满一个窗口最稳
                delay = max(delay, 13.0) if delay < 30 else delay
                print(
                    f"  (登录限流 429，{delay:.0f}s 后重试 {attempt}/{attempts - 1})",
                    file=sys.stderr,
                )
                time.sleep(delay)
                continue
            raise LoginError(f"登录失败 HTTP {error.code}") from None
        except urllib.error.URLError as error:
            raise LoginError(f"无法连接 {base}: {error.reason}") from None
    raise LoginError("登录重试次数用尽（一直 429）")


def call(base: str, path: str, key: str, method: str = "GET", body=None):
    """带 Bearer 的请求，返回 (status, parsed_json_or_text)。"""
    data = json.dumps(body).encode() if body is not None else None
    req = urllib.request.Request(base + path, data=data, method=method)
    req.add_header("Authorization", f"Bearer {key}")
    if data:
        req.add_header("Content-Type", "application/json")
    try:
        with urllib.request.urlopen(req, timeout=20) as resp:
            raw = resp.read().decode()
            try:
                return resp.status, json.loads(raw or "{}")
            except json.JSONDecodeError:
                return resp.status, raw
    except urllib.error.HTTPError as error:
        raw = error.read().decode()
        try:
            return error.code, json.loads(raw or "{}")
        except json.JSONDecodeError:
            return error.code, raw
