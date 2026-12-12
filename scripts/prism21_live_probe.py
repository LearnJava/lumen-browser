"""Живая проба PRISM-21: автозапуск видео — разрешение, плашка, запуск вручную.

Поднимает локальный сайт со страницей `<video autoplay>` (образец AV1+Vorbis
проигрывается штатным декодером), открывает живое окно с
`--mcp-live-port --maximized` (`LUMEN_NO_ADBLOCK=1`, гейт user-activation
включён) и проверяет:

1. до разрешения ролик НЕ стартует: после `canplaythrough` элемент стоит
   на паузе, его старт лежит в очереди `__lumen_C.__lumenAutoplayHooks`;
2. хром показывает плашку «Автозапуск заблокирован»;
3. «Запустить вручную» снимает элемент с паузы (клики синхронны, ролик
   короткий — сыгранность доказывается `currentTime > 0`);
4. «✓» строки «Автозапуск видео» поповера разрешений пишет разрешение в
   `permissions.db` (origin сайта без порта, state granted);
5. после перезагрузки тот же ролик стартует сам, плашки нет.

Запуск: `python scripts/prism21_live_probe.py [--binary PATH]`
"""

from __future__ import annotations

import argparse
import json
import os
import re
import sqlite3
import subprocess
import sys
import tempfile
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

from auth_live_probe import Client, free_port

REPO = Path(__file__).resolve().parent.parent
sys.stdout.reconfigure(encoding="utf-8")

VIDEO = REPO / "crates" / "engine" / "media-native" / "tests" / "data" / "av1-vorbis.webm"
PAGE = "/p.html"
TITLE = "PRISM21-autoplay"

PAGE_HTML = f"""<!doctype html><html lang="ru"><head><meta charset="utf-8">
<title>{TITLE}</title></head><body>
<video id="v" autoplay muted width="320" height="180" src="/v.webm"></video>
</body></html>
"""


def start_server() -> tuple[ThreadingHTTPServer, int]:
    class Handler(BaseHTTPRequestHandler):
        def do_GET(self) -> None:  # noqa: N802
            if self.path == PAGE:
                body, ctype, code = PAGE_HTML.encode(), "text/html; charset=utf-8", 200
            elif self.path == "/v.webm":
                body, ctype, code = VIDEO.read_bytes(), "video/webm", 200
            else:
                body, ctype, code = b"nope", "text/plain", 404
            self.send_response(code)
            self.send_header("Content-Type", ctype)
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)

        def log_message(self, *a) -> None:
            pass

    port = free_port()
    server = ThreadingHTTPServer(("127.0.0.1", port), Handler)
    server.daemon_threads = True
    threading.Thread(target=server.serve_forever, daemon=True).start()
    return server, port


def flatten(nodes: list) -> list[dict]:
    out = []
    for node in nodes:
        out.append(node)
        out.extend(flatten(node.get("children") or []))
    return out


def chrome_nodes(client: Client) -> list[dict]:
    resp = client._raw_call("resources/read", {"uri": "resource://a11y_tree"})
    contents = (resp.get("result") or {}).get("contents") or []
    tree = json.loads(contents[0]["text"]) if contents else []
    return flatten(tree if isinstance(tree, list) else [tree])


def ev(client: Client, code: str):
    """`eval` с распаковкой конверта MCP; None, пока страница не готова."""
    try:
        r = client.call("eval", {"code": code})
    except RuntimeError:
        return None
    raw = ((r.get("structuredContent") or {}).get("result"))
    if raw is None:
        raw = r
    for _ in range(4):
        if isinstance(raw, dict) and "result" in raw:
            raw = raw["result"]
        elif isinstance(raw, str):
            try:
                raw = json.loads(raw)
            except json.JSONDecodeError:
                return raw
        else:
            return raw
    return raw


def vstat(client: Client) -> dict:
    s = ev(client, "JSON.stringify({rs:(document.getElementById('v')||{}).readyState,"
                   "paused:(document.getElementById('v')||{}).paused,"
                   "ct:(document.getElementById('v')||{}).currentTime,"
                   "hooks:(__lumen_C.__lumenAutoplayHooks||[]).length})")
    return s if isinstance(s, dict) else {}


def wait_for(fn, timeout_s: float = 12.0):
    deadline = time.monotonic() + timeout_s
    value = None
    while time.monotonic() < deadline:
        value = fn()
        if value:
            return value
        time.sleep(0.2)
    return value


def host_rect_from(log: Path) -> tuple[float, float, float, float]:
    text = log.read_text(encoding="utf-8", errors="replace")
    lines = [ln for ln in text.splitlines() if "[chrome-rect] host=" in ln]
    if not lines:
        raise RuntimeError("нет строки [chrome-rect] host= (LUMEN_CHROME_RECT_DEBUG)")
    m = re.search(r"x: (-?[0-9.]+), y: (-?[0-9.]+), width: ([0-9.]+), height: ([0-9.]+)", lines[-1])
    return tuple(float(g) for g in m.groups())


def _granted(db: Path, origin: str, kind: str) -> bool:
    try:
        conn = sqlite3.connect(f"file:{db}?mode=ro", uri=True)
        try:
            row = conn.execute(
                "SELECT state FROM permissions WHERE origin=? AND kind=?", (origin, kind)
            ).fetchone()
        finally:
            conn.close()
    except sqlite3.Error:
        return False
    return bool(row) and row[0] == "granted"


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--binary", default=str(REPO / "target" / "dev-release" / "lumen.exe"))
    args = ap.parse_args()
    exe = Path(args.binary)
    if not exe.exists():
        sys.exit(f"нет бинаря {exe} — собери `cargo build -p lumen-shell --profile dev-release`")
    if not VIDEO.exists():
        sys.exit(f"нет видео-образца {VIDEO}")

    server, port = start_server()
    url = f"http://127.0.0.1:{port}{PAGE}"
    mcp_port = free_port()
    tmp = Path(tempfile.mkdtemp(prefix="prism21-"))
    stderr_log = tmp / "lumen-stderr.log"
    # прошлые прогоны могли оставить granted — стартуем с чистого вида autoplay
    db = exe.parent / "data" / "permissions.db"
    if db.exists():
        conn = sqlite3.connect(db)
        try:
            conn.execute("DELETE FROM permissions WHERE kind='autoplay'")
            conn.commit()
        finally:
            conn.close()
    env = dict(os.environ, LUMEN_NO_ADBLOCK="1", LUMEN_CHROME_RECT_DEBUG="1")
    proc = subprocess.Popen(
        [str(exe), "--mcp-live-port", str(mcp_port), "--maximized", url],
        stdout=subprocess.DEVNULL,
        stderr=open(stderr_log, "w", encoding="utf-8"),
        env=env,
    )

    failures = 0

    def check(name: str, ok: bool, detail: str = "") -> None:
        nonlocal failures
        print(("OK   " if ok else "FAIL ") + name + (f" — {detail}" if detail else ""))
        if not ok:
            failures += 1

    try:
        client = Client(mcp_port, stderr_log)
        client.call("focus_window", {})
        offset = host_rect_from(stderr_log)[:2]

        def click_node(node: dict) -> None:
            b = node["bounds"]
            client.call("click", {"target": {"point": {
                "x": b["x"] + b["width"] / 2 - offset[0],
                "y": b["y"] + b["height"] / 2 - offset[1]}}})

        def button(label: str) -> dict | None:
            return next((n for n in chrome_nodes(client)
                         if (n.get("name") or "") == label and n.get("bounds")), None)

        def ready4() -> bool:
            return vstat(client).get("rs", 0) >= 4

        check("ролик докачался до canplaythrough", bool(wait_for(ready4)))
        st = vstat(client)
        check("без разрешения ролик не стартовал (paused, в очереди один хук)",
              st.get("paused") is True and st.get("hooks") == 1, str(st))
        plate = wait_for(lambda: button("Автозапуск заблокирован"), timeout_s=4.0)
        check("хром показал плашку «Автозапуск заблокирован»", plate is not None)

        btn = button("Запустить вручную")
        check("кнопка «Запустить вручную» найдена", btn is not None)
        if btn is None:
            return 1
        click_node(btn)
        played = wait_for(lambda: vstat(client).get("ct", 0) > 0, timeout_s=6.0)
        check("«Запустить вручную» запускает ролик (currentTime растёт)", bool(played),
              str(vstat(client)))
        check("после ручного запуска плашка гаснет",
              wait_for(lambda: not button("Автозапуск заблокирован"), timeout_s=4.0) is not None)

        shield = button("Щиты")
        check("кнопка щитов найдена", shield is not None)
        if shield is None:
            return 1
        click_node(shield)

        def allow_buttons() -> list[dict]:
            return [n for n in chrome_nodes(client)
                    if (n.get("name") or "") == "✓" and n.get("bounds")]

        allows = wait_for(lambda: (lambda a: a if len(a) >= 6 else None)(allow_buttons()),
                          timeout_s=4.0)
        check("поповер открыт, в нём шесть строк разрешений", allows is not None,
              f"{len(allows or [])} кнопок ✓")
        if allows is None:
            return 1
        click_node(allows[-1])  # «Автозапуск видео» — последняя строка PermissionKind::ALL

        db = exe.parent / "data" / "permissions.db"
        saved = wait_for(lambda: db.exists() and _granted(db, "http://127.0.0.1", "autoplay"),
                         timeout_s=4.0)
        check("разрешение записано в permissions.db (granted, ключ без порта)", bool(saved))

        # маркер живого контекста: после reload он исчезает вместе со старым
        ev(client, "window.__prism21 = 1")
        client.call("reload", {})
        check("страница перезагрузилась (новый JS-контекст)",
              wait_for(lambda: ev(client, "typeof window.__prism21") == "undefined",
                       timeout_s=20.0) is not None)
        check("после перезагрузки ролик снова готов", bool(wait_for(ready4, timeout_s=20.0)))
        auto = wait_for(lambda: vstat(client).get("ct", 0) > 0, timeout_s=6.0)
        check("разрешённый сайт играет сам — автозапуск без плашки", bool(auto),
              str(vstat(client)))
        check("плашка не появилась", button("Автозапуск заблокирован") is None)

        print(f"\nитог: {'всё зелёное' if failures == 0 else f'{failures} провалов'}")
        return 0 if failures == 0 else 1
    finally:
        proc.terminate()
        try:
            proc.wait(timeout=20)
        except subprocess.TimeoutExpired:
            proc.kill()
        server.shutdown()


if __name__ == "__main__":
    raise SystemExit(main())
