"""从 secrets/ 目录生成测试用 gateway.yaml + bots.yaml。

- 只读文件名与 app_id（标识符），**从不读取 .token 的内容**
- gateway 端口自动挑空闲（18080 起）
- bots：每个 `<id>.token` 一个实例；`extra.app_id` 自动带上（加引号，避免 YAML 数字坑）
- `--occupied a,b` 指定的 bot 会被写成 enabled: false（避免和生产抢同一会话）
"""
import argparse
import json
import os
import pathlib
import socket

PLATFORMS = {"telegram", "discord", "feishu", "qq", "wechat"}


def free_port(start=18080, span=80):
    for port in range(start, start + span):
        s = socket.socket()
        try:
            s.bind(("127.0.0.1", port))
            return port
        except OSError:
            continue
        finally:
            s.close()
    raise SystemExit("no free port")


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--home", required=True)
    ap.add_argument("--secrets", required=True)
    ap.add_argument("--password", default="test-pass")
    ap.add_argument("--occupied", default="", help="逗号分隔：这些 bot 写成 enabled:false")
    ap.add_argument("--port", type=int, default=0)
    ap.add_argument(
        "--host",
        default="127.0.0.1",
        help="监听地址：127.0.0.1（默认，仅本机）或 0.0.0.0（局域网可达）",
    )
    args = ap.parse_args()

    home = pathlib.Path(args.home).expanduser()
    secrets = pathlib.Path(args.secrets).expanduser()
    home.mkdir(parents=True, exist_ok=True)
    os.chmod(home, 0o700)

    port = args.port or free_port()
    occupied = {x.strip() for x in args.occupied.split(",") if x.strip()}

    gateway = f"""server:
  host: "{args.host}"
  port: {port}
  adminPassword: "{args.password}"
logging:
  level: "info"
api:
  raw_payload_enabled: true
  # 本地测试环境显式公开 OpenAPI/Swagger（web_audit 用它做路由 ↔ 规格双向比对）；
  # 生产默认关闭，见 docs/01「公网部署收敛暴露面」。
  openapi_public: true
  probe_details: true
"""
    gw = home / "gateway.yaml"
    gw.write_text(gateway, encoding="utf-8")
    os.chmod(gw, 0o600)

    entries = []
    summary = []
    for token_file in sorted(secrets.glob("*.token")):
        stem = token_file.name[: -len(".token")]
        # 管理后台托管的密钥文件是 `bot-<id>.token`（见 BotConfig::managed_secret_path）；
        # 去掉 `bot-` 前缀后 id 本身仍带平台前缀（如 bot-telegram-prod → telegram-prod）。
        bot_id = stem[len("bot-"):] if stem.startswith("bot-") else stem
        platform = bot_id.split("-", 1)[0]
        if platform not in PLATFORMS:
            print(f"skip (unknown platform prefix): {bot_id}", file=os.sys.stderr)
            continue
        enabled = bot_id not in occupied
        lines = [
            f"  - id: {bot_id}",
            f"    platform: {platform}",
            f"    enabled: {'true' if enabled else 'false'}",
            f"    tokenFile: {token_file}",
            f"    dataDir: bots/{bot_id}",
        ]
        app_id_file = secrets / f"{bot_id}.app_id"
        if app_id_file.exists():
            app_id = app_id_file.read_text(encoding="utf-8").strip()
            lines += ["    extra:", f'      app_id: "{app_id}"']
        entries.append("\n".join(lines))
        summary.append({"id": bot_id, "platform": platform, "enabled": enabled})

    if not entries:
        raise SystemExit(f"{secrets} 下没有 *.token，先运行 testenv.sh secrets")

    bots = "version: 1\nbots:\n" + "\n".join(entries) + "\n"
    bp = home / "bots.yaml"
    bp.write_text(bots, encoding="utf-8")
    os.chmod(bp, 0o600)

    print(
        json.dumps(
            {
                "home": str(home),
                "port": port,
                "host": args.host,
                "password": args.password,
                "bots": summary,
            },
            indent=2,
        )
    )


if __name__ == "__main__":
    main()
