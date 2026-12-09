"""Живая проба PRISM-8: три режима cookie-баннеров в живом окне.

Поднимает локальную страницу с видимыми кнопками `.cc-reject`/`.cc-accept`
(каждая пишет своё в `document.title`), запускает окно с `--mcp-live-port
--maximized` (`LUMEN_NO_ADBLOCK=1`) по три раза — с `cookie_banner_mode =
reject/accept/off` в settings.db — и проверяет: какая кнопка нажата шимом,
что в режиме отказа кнопка «Принять» не нажимается, что режим off не трогает
баннер и что счётчик `cookie_banner_closed` растёт ровно на одно закрытие.

Запуск: `python scripts/prism8_live_probe.py [--binary PATH]`
"""

from __future__ import annotations

import argparse
import http.server
import json
import os
import socketserver
import sqlite3
import subprocess
import sys
import tempfile
import threading
import time
from pathlib import Path

from auth_live_probe import Client, free_port

REPO = Path(__file__).resolve().parent.parent
sys.stdout.reconfigure(encoding="utf-8")

PAGE = """<!doctype html><html><head><title>banner</title></head><body>
<h1>PRISM-8</h1>
<button class="cc-reject" style="width:140px;height:44px"
        onclick="document.title='reject-clicked'">Отклонить</button>
<button class="cc-accept" style="width:140px;height:44px"
        onclick="document.title='accept-clicked'">Принять</button>
</body></html>"""


def set_mode(db: Path, mode: str) -> None:
    with sqlite3.connect(db) as conn:
        conn.execute(
            "CREATE TABLE IF NOT EXISTS browser_settings ("
            " key TEXT PRIMARY KEY NOT NULL, value TEXT NOT NULL)"
        )
        conn.execute(
            "INSERT INTO browser_settings (key, value) VALUES ('cookie_banner_mode', ?)"
            " ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            (mode,),
        )


def closed_count(db: Path) -> int:
    if not db.exists():
        return 0
    with sqlite3.connect(db) as conn:
        row = conn.execute(
            "SELECT value FROM browser_settings WHERE key = 'cookie_banner_closed'"
        ).fetchone()
    return int(row[0]) if row else 0


def eval_value(client: Client, code: str):
    """MCP `eval` отдаёт значение в `structuredContent.result` JSON-строкой."""
    result = client.call("eval", {"code": code})
    value = result.get("structuredContent", {}).get("result", result.get("result"))
    for _ in range(3):
        if isinstance(value, str) and value[:1] in ('"', "[", "{"):
            try:
                value = json.loads(value)
            except json.JSONDecodeError:
                break
        else:
            break
    return value


def run_once(exe: Path, db: Path, mode: str, marker: str,
             checks: list) -> None:
    """Один прогон: режим mode должен привести title к marker."""
    set_mode(db, mode)
    before = closed_count(db)
    page_port = free_port()
    mcp_port = free_port()

    class Handler(http.server.BaseHTTPRequestHandler):
        def do_GET(self) -> None:  # noqa: N802
            body = PAGE.encode()
            self.send_response(200)
            self.send_header("Content-Type", "text/html; charset=utf-8")
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)

        def log_message(self, *a) -> None:
            pass

    server = socketserver.ThreadingTCPServer(("127.0.0.1", page_port), Handler)
    server.daemon_threads = True
    threading.Thread(target=server.serve_forever, daemon=True).start()

    tmp = Path(tempfile.mkdtemp(prefix=f"prism8-{mode}-"))
    stderr_log = tmp / "lumen-stderr.log"
    env = dict(os.environ, LUMEN_NO_ADBLOCK="1")
    proc = subprocess.Popen(
        [str(exe), "--mcp-live-port", str(mcp_port), "--maximized",
         f"http://127.0.0.1:{page_port}/banner.html"],
        stdout=subprocess.DEVNULL,
        stderr=open(stderr_log, "w", encoding="utf-8"),
        env=env,
    )
    try:
        client = Client(mcp_port, stderr_log)
        client.call("wait", {"condition": "document_ready", "timeout_ms": 15000})
        deadline = time.monotonic() + 10.0
        title = None
        while time.monotonic() < deadline:
            try:
                title = eval_value(client, "document.title")
            except Exception:  # noqa: BLE001
                title = None
            if title == marker:
                break
            time.sleep(0.3)
        checks.append((f"{mode}: title = {marker} (получено {title!r})",
                       title == marker))
        time.sleep(0.6)  # дать записи счётчика дойти до settings.db
        client.close()
    except Exception as e:  # noqa: BLE001
        checks.append((f"{mode}: проба не упала исключением", False))
        print(f"  exception: {e!r}")
        print("  stderr log:", stderr_log)
    finally:
        proc.terminate()
        try:
            proc.wait(timeout=10)
        except subprocess.TimeoutExpired:
            proc.kill()
        server.shutdown()
        time.sleep(0.5)

    delta = closed_count(db) - before
    expected = 0 if mode == "off" else 1
    checks.append((f"{mode}: счётчик закрытых +{delta} (ожидалось +{expected})",
                   delta == expected))


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--binary", default=str(REPO / "target" / "dev-release" / "lumen.exe"))
    args = parser.parse_args()

    exe = Path(args.binary)
    if not exe.exists():
        print(f"FAIL: binary not found: {exe} (cargo build --profile dev-release -p lumen-shell)")
        return 2
    db = exe.parent / "data" / "settings.db"
    db.parent.mkdir(parents=True, exist_ok=True)

    checks: list[tuple[str, bool]] = []
    set_mode(db, "reject")  # default; the probe flips it per run
    for mode, marker in [
        ("reject", "reject-clicked"),
        ("accept", "accept-clicked"),
        ("off", "banner"),
    ]:
        run_once(exe, db, mode, marker, checks)

    failed = [c for c in checks if not c[1]]
    for name, ok in checks:
        print(f"{'PASS' if ok else 'FAIL'}: {name}")
    print(f"\n{len(checks) - len(failed)}/{len(checks)} PASS")
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())
