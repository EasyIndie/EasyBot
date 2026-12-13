#!/usr/bin/env python3
"""测试凭据包（testenv bundle）的载荷层：export / info / import。

加密外壳在 `scripts/testenv.sh export|import`（openssl AES-256-CBC + PBKDF2 600k），
本模块只处理明文 JSON，**从不打印任何凭据值**（输出只有 id / 平台 / 字节数）。

载荷格式（schema 固定，便于跨机器、跨版本）：
{
  "schema": "easybot-testenv-bundle/1",
  "created_at": "2026-12-07T10:00:00Z",
  "source": {"host": "...", "home": "..."},      # 仅供提示，导入时忽略
  "bots": [{"id": "telegram-work", "token": "...", "app_id": "cli_..."}],
  "checksum": "<sha256(canonical bots)>"          # 挡住截断/篡改，不是机密
}

id 规则与 RFC-0002 的 bot_id 一致：`[a-z0-9_-]{1,32}`，且必须以平台名开头 ——
`gen_config.py` 依赖这个前缀推断 platform。
"""
from __future__ import annotations

import argparse
import datetime
import hashlib
import json
import os
import pathlib
import re
import secrets
import socket
import sys

SCHEMA = "easybot-testenv-bundle/1"
PLATFORMS = ("telegram", "discord", "feishu", "qq")
ID_RE = re.compile(r"^[a-z0-9_-]{1,32}$")
MAX_TOKEN_BYTES = 4096
MAX_APP_ID_BYTES = 256
MIN_TOKEN_BYTES = 8


class BundleError(Exception):
    """载荷结构/内容不合法（导入前整体校验，任一条不合法则一个文件都不写）。"""


class BundleConflict(BundleError):
    """目标目录已有同名凭据（需要 --force 才覆盖）。"""


def platform_of(bot_id: str) -> str | None:
    prefix = bot_id.split("-", 1)[0]
    return prefix if prefix in PLATFORMS else None


def checksum_of(bots) -> str:
    body = json.dumps(bots, sort_keys=True, separators=(",", ":"), ensure_ascii=False)
    return hashlib.sha256(body.encode("utf-8")).hexdigest()


def utc_now() -> str:
    return datetime.datetime.now(datetime.timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")


def mask_app_id(app_id: str) -> str:
    return f"{app_id[:4]}…({len(app_id)} B)" if len(app_id) > 4 else "…"


def app_ids_from_bots_yaml(path: str) -> dict:
    """从 bots.yaml 抽 id → extra.app_id。

    管理后台建的 bot 把 app_id 写在 bots.yaml（标识符，非密钥），并不落 secrets/；
    导出时补上它，新设备重新生成的 bots.yaml 才不会缺 app_id。
    只认本项目两个写入方（`BotsFile::to_yaml()` / `gen_config.py`）产出的块缩进形式。
    """
    mapping = {}
    if not path:
        return mapping
    try:
        text = pathlib.Path(path).read_text(encoding="utf-8")
    except OSError:
        return mapping
    current = None
    for line in text.splitlines():
        stripped = line.split("#", 1)[0].rstrip()
        if not stripped.strip():
            continue
        match = re.match(r"^\s*-\s*id:\s*[\"']?([A-Za-z0-9_-]+)", stripped)
        if match:
            current = match.group(1)
            continue
        match = re.match(r"^\s*app_id:\s*(.+)$", stripped)
        if match and current:
            mapping[current] = match.group(1).strip().strip("\"'")
    return mapping


# ── export ────────────────────────────────────────────────────────────────
def collect(secrets_dir: pathlib.Path, only: set[str], yaml_app_ids: dict) -> tuple[list, list]:
    """读 `<id>.token`（以及可选的 `<id>.app_id`）→ 载荷条目。

    管理后台托管的文件形如 `bot-<id>.token`，这里按 `gen_config.py` 的同一规则
    去掉 `bot-` 前缀，导出后 id 与后缀自洽。
    """
    if not secrets_dir.is_dir():
        raise BundleError(f"凭据目录不存在：{secrets_dir}")

    bots, skipped = [], []
    for token_file in sorted(secrets_dir.glob("*.token")):
        stem = token_file.name[: -len(".token")]
        bot_id = stem[len("bot-") :] if stem.startswith("bot-") else stem
        if only and bot_id not in only:
            continue
        if not ID_RE.match(bot_id) or platform_of(bot_id) is None:
            why = (
                "微信个人号无凭据（扫码登录），不参与凭据包"
                if bot_id.split("-", 1)[0] == "wechat"
                else "id 必须是 <platform>-<后缀>（[a-z0-9_-]{1,32}）"
            )
            skipped.append((stem, why))
            continue
        if token_file.is_symlink():
            skipped.append((bot_id, "token 文件是符号链接（拒绝导出）"))
            continue
        try:
            value = token_file.read_text(encoding="utf-8").strip()
        except (OSError, UnicodeDecodeError) as error:
            skipped.append((bot_id, f"读取失败：{error.__class__.__name__}"))
            continue
        size = len(value.encode("utf-8"))
        if size < MIN_TOKEN_BYTES:
            skipped.append((bot_id, f"内容过短（{size} B）"))
            continue
        if size > MAX_TOKEN_BYTES:
            skipped.append((bot_id, f"内容过长（{size} B）"))
            continue

        entry = {"id": bot_id, "token": value}
        app_id = ""
        for candidate in (secrets_dir / f"{bot_id}.app_id", secrets_dir / f"{stem}.app_id"):
            if candidate.is_file() and not candidate.is_symlink():
                app_id = candidate.read_text(encoding="utf-8").strip()
                if app_id:
                    break
        if not app_id:
            app_id = yaml_app_ids.get(bot_id, "")
        if app_id:
            entry["app_id"] = app_id
        elif platform_of(bot_id) in ("feishu", "qq"):
            print(f"warn {bot_id}: 缺 app_id（{platform_of(bot_id)} 需要；导入后请补上）", file=sys.stderr)
        bots.append(entry)
    return bots, skipped


def cmd_export(args) -> int:
    only = {x.strip() for x in (args.only or "").split(",") if x.strip()}
    bots, skipped = collect(
        pathlib.Path(args.secrets).expanduser(),
        only,
        app_ids_from_bots_yaml(args.bots_yaml),
    )
    for bot_id, why in skipped:
        print(f"skip {bot_id}: {why}", file=sys.stderr)
    if not bots:
        raise BundleError(f"{args.secrets} 下没有可导出的凭据（先运行 testenv.sh secrets 录入）")
    doc = {
        "schema": SCHEMA,
        "created_at": utc_now(),
        "source": {
            "host": socket.gethostname(),
            "home": args.home or "",
        },
        "bots": bots,
        "checksum": checksum_of(bots),
    }
    json.dump(doc, sys.stdout, ensure_ascii=False, indent=2, sort_keys=True)
    sys.stdout.write("\n")
    return 0


# ── 载荷校验 ──────────────────────────────────────────────────────────────
def read_payload(infile: str) -> dict:
    try:
        raw = sys.stdin.read() if infile == "-" else pathlib.Path(infile).read_text(encoding="utf-8")
    except FileNotFoundError:
        raise BundleError(f"找不到载荷文件：{infile}")
    except UnicodeDecodeError:
        raise BundleError("载荷不是 UTF-8 文本（不是明文 JSON；加密包请交给 testenv.sh import 解密）")
    try:
        doc = json.loads(raw)
    except json.JSONDecodeError as error:
        raise BundleError(f"载荷不是合法 JSON（{error.msg} @ {error.pos}）")
    if not isinstance(doc, dict):
        raise BundleError("载荷顶层必须是 JSON 对象")
    if doc.get("schema") != SCHEMA:
        raise BundleError(f"schema 不匹配：期望 {SCHEMA}，实际 {doc.get('schema')!r}")
    bots = doc.get("bots")
    if not isinstance(bots, list) or not bots:
        raise BundleError("载荷里没有 bots")
    expected = checksum_of(bots)
    if doc.get("checksum") != expected:
        raise BundleError("载荷校验和不匹配（内容被截断或篡改）")
    return doc


def validate_entries(bots) -> list[tuple[str, str, str]]:
    """整体校验 → [(id, token, app_id)]；任一条不合法就抛错（不写半个文件）。"""
    entries, seen = [], set()
    for index, raw in enumerate(bots):
        if not isinstance(raw, dict):
            raise BundleError(f"bots[{index}] 必须是对象")
        bot_id = raw.get("id")
        token = raw.get("token")
        app_id = raw.get("app_id", "")
        if not isinstance(bot_id, str) or not ID_RE.match(bot_id):
            raise BundleError(f"bots[{index}].id 不合法：{bot_id!r}（[a-z0-9_-]{{1,32}}）")
        if bot_id in seen:
            raise BundleError(f"bots[{index}].id 重复：{bot_id}")
        seen.add(bot_id)
        if platform_of(bot_id) is None:
            raise BundleError(
                f"id {bot_id!r} 必须以平台名开头（{'/'.join(PLATFORMS)}）—— gen_config.py 靠它推断 platform"
            )
        if not isinstance(token, str) or not token.strip():
            raise BundleError(f"{bot_id}.token 为空")
        # 文件里只允许单行内容：tokenFile 读取端会 strip 整个文件，
        # 多行内容会在源头就产生难以察觉的错位。
        if "\n" in token or "\r" in token:
            raise BundleError(f"{bot_id}.token 含换行（拒绝写入）")
        size = len(token.encode("utf-8"))
        if size < MIN_TOKEN_BYTES or size > MAX_TOKEN_BYTES:
            raise BundleError(f"{bot_id}.token 长度异常：{size} B（期望 {MIN_TOKEN_BYTES}..{MAX_TOKEN_BYTES}）")
        if app_id in (None, ""):
            app_id = ""
        if not isinstance(app_id, str):
            raise BundleError(f"{bot_id}.app_id 必须是字符串")
        if app_id and ("\n" in app_id or "\r" in app_id):
            raise BundleError(f"{bot_id}.app_id 含换行（拒绝写入）")
        if len(app_id.encode("utf-8")) > MAX_APP_ID_BYTES:
            raise BundleError(f"{bot_id}.app_id 过长")
        entries.append((bot_id, token, app_id))
    return entries


# ── info / import ─────────────────────────────────────────────────────────
def cmd_info(args) -> int:
    doc = read_payload(args.infile)
    entries = validate_entries(doc["bots"])
    source = doc.get("source") or {}
    print(f"schema    : {doc['schema']}")
    print(f"created_at: {doc.get('created_at', '?')}")
    if source:
        print(f"source    : {source.get('host', '?')}:{source.get('home', '?')}")
    print(f"{'ID':<22}{'PLATFORM':<10}{'TOKEN':<10}APP_ID")
    for bot_id, token, app_id in entries:
        print(
            f"{bot_id:<22}{platform_of(bot_id):<10}{str(len(token.encode())) + ' B':<10}"
            f"{mask_app_id(app_id) if app_id else '-'}"
        )
    return 0


def atomic_write(dest: pathlib.Path, value: str) -> None:
    tmp = dest.parent / f".{dest.name}.{secrets.token_hex(6)}.tmp"
    fd = os.open(tmp, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600)
    try:
        with os.fdopen(fd, "w", encoding="utf-8") as handle:
            handle.write(value)
        os.replace(tmp, dest)
    except BaseException:
        tmp.unlink(missing_ok=True)
        raise
    os.chmod(dest, 0o600)


def cmd_import(args) -> int:
    doc = read_payload(args.infile)
    entries = validate_entries(doc["bots"])
    secrets_dir = pathlib.Path(args.secrets).expanduser()

    if secrets_dir.is_symlink():
        raise BundleError(f"凭据目录是符号链接，拒绝写入：{secrets_dir}")
    secrets_dir.mkdir(parents=True, exist_ok=True, mode=0o700)
    os.chmod(secrets_dir, 0o700)

    # 先整体检查冲突，再统一写入：不要出现「导了一半」的中间状态
    plan, conflicts = [], []
    for bot_id, token, app_id in entries:
        plan.append((secrets_dir / f"{bot_id}.token", token))
        if app_id:
            plan.append((secrets_dir / f"{bot_id}.app_id", app_id))
    for dest, _ in plan:
        if dest.is_symlink():
            conflicts.append(f"{dest.name} 是符号链接（拒绝写入）")
        elif dest.exists() and not args.force:
            conflicts.append(f"{dest.name} 已存在")
    if conflicts:
        raise BundleConflict(
            "目标目录已有同名凭据，未写入任何文件：\n  "
            + "\n  ".join(conflicts)
            + "\n  覆盖请加 --force（或先 testenv.sh clean --yes）"
        )

    for dest, value in plan:
        atomic_write(dest, value)

    for bot_id, token, app_id in entries:
        extra = f"，app_id {mask_app_id(app_id)}" if app_id else ""
        print(f"✓ {bot_id:<22}{platform_of(bot_id):<10}token {len(token.encode())} B{extra}")
    print(f"→ {len(entries)} 个 bot 已写入 {secrets_dir}（0600）")
    return 0


def main() -> int:
    ap = argparse.ArgumentParser(description="EasyBot 测试凭据包（载荷层）")
    sub = ap.add_subparsers(dest="cmd", required=True)

    ex = sub.add_parser("export", help="从 secrets/ 生成明文 JSON 载荷（stdout）")
    ex.add_argument("--secrets", required=True)
    ex.add_argument("--home", default="")
    ex.add_argument("--only", default="", help="逗号分隔的 id 白名单")
    ex.add_argument("--bots-yaml", default="", help="补全 extra.app_id（管理后台建的 bot 只在这里）")
    ex.set_defaults(func=cmd_export)

    inf = sub.add_parser("info", help="检视载荷（不输出凭据值）")
    inf.add_argument("--in", dest="infile", default="-")
    inf.set_defaults(func=cmd_info)

    im = sub.add_parser("import", help="把载荷写入 secrets/（0600）")
    im.add_argument("--secrets", required=True)
    im.add_argument("--in", dest="infile", default="-")
    im.add_argument("--force", action="store_true", help="覆盖已存在的同名文件")
    im.set_defaults(func=cmd_import)

    args = ap.parse_args()
    try:
        return args.func(args)
    except BundleConflict as error:
        print(f"ERROR: {error}", file=sys.stderr)
        return 2
    except BundleError as error:
        print(f"ERROR: {error}", file=sys.stderr)
        return 1


if __name__ == "__main__":
    sys.exit(main())
