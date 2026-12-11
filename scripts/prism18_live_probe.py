"""Живая проба PRISM-18: ночной режим для сайта по адресу (скин «Призма»).

Поднимает три локальных origin (порт = origin) с разными страницами и проверяет
в живом окне (`--mcp-live-port --maximized`, `LUMEN_NO_ADBLOCK=1`):

1. светлая страница A: `🌓` в линзе делает фон тёмным, текст светлым, ссылку —
   светлой, не авторской красной, и без перезагрузки;
2. в `settings.db` появляется запись только по origin A;
3. уже тёмная страница B остаётся тёмной (таблица нормализует фон, а не
   инвертирует его);
4. цветная страница C: заголовок и текст становятся светлыми нейтральными;
5. после трёх включений записаны три origin, по одному;
6. перезапуск: A открывается тёмной без клика;
7. повторный `🌓` на A снимает режим — фон снова светлый, запись A исчезла,
   B и C остались.

Запуск: `python scripts/prism18_live_probe.py [--binary PATH]`
"""

from __future__ import annotations

import argparse
import http.server
import json
import os
import re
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

LIGHT = """<!doctype html><html lang="ru"><head><meta charset="utf-8">
<title>PRISM18-светлая</title>
<style>body{background:#ffffff;color:#111111;margin:0;font-family:sans-serif}
a{color:#cc0000}</style></head>
<body><h1>Светлая страница</h1><p>Абзац обычного текста.</p><a href="#x">Ссылка</a></body></html>"""

DARK = """<!doctype html><html lang="ru"><head><meta charset="utf-8">
<title>PRISM18-тёмная</title>
<style>body{background:#001020;color:#e8e8e8;margin:0;font-family:sans-serif}</style></head>
<body><h1>Сайт уже тёмный</h1><p>Этот текст был светлым до ночного режима.</p></body></html>"""

COLORED = """<!doctype html><html lang="ru"><head><meta charset="utf-8">
<title>PRISM18-цветная</title>
<style>body{background:#fffdf5;color:#333333;margin:0;font-family:sans-serif}
h1{color:#c00000}a{color:#0033aa}</style></head>
<body><h1>Цветная страница</h1><p>Текст страницы.</p><a href="#y">Ссылка</a></body></html>"""


def start_server(page: str) -> socketserver.ThreadingTCPServer:
    body = page.encode()

    class Handler(http.server.BaseHTTPRequestHandler):
        def do_GET(self) -> None:  # noqa: N802
            self.send_response(200)
            self.send_header("Content-Type", "text/html; charset=utf-8")
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)

        def log_message(self, *a) -> None:
            pass

    port = free_port()
    server = socketserver.ThreadingTCPServer(("127.0.0.1", port), Handler)
    server.daemon_threads = True
    threading.Thread(target=server.serve_forever, daemon=True).start()
    return server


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


def night_button(client: Client) -> dict | None:
    hits = [
        n for n in chrome_nodes(client)
        if n.get("role") == "button" and (n.get("name") or "") == "Ночной режим"
    ]
    return min(hits, key=lambda n: len(n.get("name") or "")) if hits else None


def page_offset(stderr_log: Path) -> tuple[float, float]:
    """Origin of the content area in window CSS px (`LUMEN_CHROME_RECT_DEBUG`)."""
    text = stderr_log.read_text(encoding="utf-8", errors="replace")
    lines = [ln for ln in text.splitlines() if "[chrome-rect] host=" in ln]
    if not lines:
        raise RuntimeError("shell printed no [chrome-rect] host= line (LUMEN_CHROME_RECT_DEBUG)")
    m = re.search(r"x: (-?[0-9.]+), y: (-?[0-9.]+)", lines[-1])
    if not m:
        raise RuntimeError(f"cannot parse host rect: {lines[-1]!r}")
    return float(m.group(1)), float(m.group(2))


def click_node(client: Client, node: dict, offset: tuple[float, float]) -> None:
    bounds = node.get("bounds")
    if not bounds:
        raise RuntimeError(f"у узла {node.get('name')!r} нет геометрии")
    x = bounds["x"] + bounds["width"] / 2 - offset[0]
    y = bounds["y"] + bounds["height"] / 2 - offset[1]
    client.call("click", {"target": {"point": {"x": x, "y": y}}})


def toggle_night(client: Client, offset: tuple[float, float]) -> bool:
    button = night_button(client)
    if button is None or not button.get("bounds"):
        return False
    click_node(client, button, offset)
    return True


def parse_color(value) -> tuple[int, int, int] | None:
    if not isinstance(value, str):
        return None
    m = re.match(r"rgba?\(\s*(\d+)\s*,\s*(\d+)\s*,\s*(\d+)", value)
    return (int(m.group(1)), int(m.group(2)), int(m.group(3))) if m else None


def color(client: Client, selector: str, prop: str) -> tuple[int, int, int] | None:
    """Вычисленное значение свойства у первого узла по селектору (`rgba(r,g,b,a)`)."""
    try:
        result = client.call("x-computed-style", {"selector": selector})
    except RuntimeError:
        return None
    props = result.get("structuredContent") or result
    for _ in range(3):
        if isinstance(props, str):
            try:
                props = json.loads(props)
            except json.JSONDecodeError:
                return None
        else:
            break
    return parse_color(((props or {}).get("properties") or {}).get(prop))


def eval_color(client: Client, expr: str) -> tuple[int, int, int] | None:
    """Цвет через страничный `getComputedStyle` — у строчных узлов (`a`) нет бокса."""
    try:
        value = client.call("eval", {"code": f"getComputedStyle({expr}).color"})
    except RuntimeError:
        return None
    value = value.get("structuredContent", {}).get("result", value.get("result"))
    for _ in range(3):
        if isinstance(value, str):
            try:
                value = json.loads(value)
            except json.JSONDecodeError:
                break
        else:
            break
    return parse_color(value)


def link_color(client: Client) -> tuple[int, int, int] | None:
    return eval_color(client, "document.querySelector('a')")


def body_bg(client: Client) -> tuple[int, int, int] | None:
    return color(client, "body", "background-color")


def lum(c: tuple[int, int, int]) -> float:
    return (299 * c[0] + 587 * c[1] + 114 * c[2]) / 1000


def wait_for(fn, timeout_s: float = 10.0):
    deadline = time.monotonic() + timeout_s
    value = None
    while time.monotonic() < deadline:
        value = fn()
        if value:
            return value
        time.sleep(0.25)
    return value


def db_get(db: Path, key: str) -> str | None:
    if not db.exists():
        return None
    try:
        conn = sqlite3.connect(f"file:{db}?mode=ro", uri=True)
        try:
            row = conn.execute("SELECT value FROM browser_settings WHERE key = ?", (key,)).fetchone()
        finally:
            conn.close()
    except sqlite3.Error:
        return None
    return None if row is None else row[0]


def db_set(db: Path, key: str, value: str | None) -> None:
    try:
        conn = sqlite3.connect(db)
    except sqlite3.Error:
        return
    try:
        if value is None:
            conn.execute("DELETE FROM browser_settings WHERE key = ?", (key,))
        else:
            conn.execute(
                "INSERT INTO browser_settings(key, value) VALUES(?, ?) "
                "ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                (key, value),
            )
        conn.commit()
    except sqlite3.Error:
        pass
    finally:
        conn.close()


def night_origins(db: Path) -> list[str]:
    raw = db_get(db, "night_mode_origins") or ""
    return [o for o in raw.split(",") if o]


def open_window(exe: Path, url: str, tmp: Path):
    mcp_port = free_port()
    tmp.mkdir(parents=True, exist_ok=True)
    stderr_log = tmp / "lumen-stderr.log"
    env = dict(os.environ, LUMEN_NO_ADBLOCK="1", LUMEN_CHROME_RECT_DEBUG="1")
    proc = subprocess.Popen(
        [str(exe), "--mcp-live-port", str(mcp_port), "--maximized", url],
        stdout=subprocess.DEVNULL,
        stderr=open(stderr_log, "w", encoding="utf-8"),
        env=env,
    )
    return proc, stderr_log, mcp_port


def stop(proc: subprocess.Popen) -> None:
    proc.terminate()
    try:
        proc.wait(timeout=10)
    except subprocess.TimeoutExpired:
        proc.kill()


def ready(client: Client, log: Path) -> None:
    client.call("focus_window", {})
    client.call("wait", {"condition": "document_ready", "timeout_ms": 20000})
    wait_for(lambda: body_bg(client), 10.0)
    wait_for(lambda: night_button(client), 10.0)
    # Отладочная строка `[chrome-rect]` печатается на первой раскладке.
    wait_for(lambda: "[chrome-rect] host=" in log.read_text(encoding="utf-8", errors="replace"), 10.0)


def dark_neutral(c: tuple[int, int, int] | None) -> tuple[int, int, int] | None:
    if c and lum(c) < 60 and max(c) - min(c) < 6:
        return c
    return None


def bright(c: tuple[int, int, int] | None) -> tuple[int, int, int] | None:
    return c if c and lum(c) > 150 else None


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--binary", default=str(REPO / "target" / "dev-release" / "lumen.exe"))
    args = ap.parse_args()
    exe = Path(args.binary)
    if not exe.exists():
        sys.exit(f"нет бинаря {exe} — собери `cargo build -p lumen-shell --profile dev-release`")

    servers = {name: start_server(page) for name, page in
               (("light", LIGHT), ("dark", DARK), ("colored", COLORED))}
    urls = {name: f"http://127.0.0.1:{srv.server_address[1]}/" for name, srv in servers.items()}
    origins = {name: url.rstrip("/") for name, url in urls.items()}

    tmp = Path(tempfile.mkdtemp(prefix="prism18-"))
    db = exe.parent / "data" / "settings.db"
    baseline_night = db_get(db, "night_mode_origins")
    baseline_skin = db_get(db, "skin")
    # Проба начинается с чистого листа: свои origin'ы в записи не нужны.
    db_set(db, "night_mode_origins", "")
    db_set(db, "skin", "prism")

    failures = 0

    def check(name: str, ok: bool, detail: str = "") -> None:
        nonlocal failures
        print(("OK   " if ok else "FAIL ") + name + (f" — {detail}" if detail else ""))
        if not ok:
            failures += 1

    try:
        # ── Запуск 1: включение на трёх origin ──────────────────────────────
        proc, log, port = open_window(exe, urls["light"], tmp / "1")
        try:
            client = Client(port, log)
            ready(client, log)
            offset = page_offset(log)

            # Первая раскладка может опередить авторский `<style>` — ждём его.
            before = wait_for(lambda: (lambda c: c if c and lum(c) > 250 else None)(body_bg(client)), 5.0)
            check("светлая страница A до включения светлая", before is not None, str(body_bg(client)))
            check("в линзе есть кнопка «Ночной режим» с геометрией", night_button(client) is not None)

            toggle_night(client, offset)
            dark = wait_for(lambda: dark_neutral(body_bg(client)))
            text = wait_for(lambda: bright(color(client, "p", "color")), 6.0)
            check("🌓 темнит A без перезагрузки", dark is not None and text is not None,
                  f"фон={body_bg(client)} текст={color(client, 'p', 'color')}")
            link = wait_for(lambda: (lambda c: c if c and c[2] > c[0] + 40 else None)(link_color(client)), 6.0)
            check("ссылка на A стала светлой, а не авторской красной",
                  link is not None, str(link_color(client)))
            check("в settings.db запись только по origin A",
                  night_origins(db) == [origins["light"]], str(night_origins(db)))

            # B: уже тёмный сайт — тёмным и остаётся.
            client.call("navigate", {"url": urls["dark"]})
            b_before = wait_for(lambda: (lambda c: c if c and c[2] > c[0] + 20 else None)(body_bg(client)))
            check("тёмная страница B до включения тёмно-синяя", b_before is not None, str(b_before))
            toggle_night(client, offset)
            b_after = wait_for(lambda: dark_neutral(body_bg(client)))
            b_text = wait_for(lambda: bright(color(client, "p", "color")), 6.0)
            check("уже тёмная страница B осталась тёмной после 🌓",
                  b_after is not None and b_text is not None,
                  f"фон={body_bg(client)} текст={color(client, 'p', 'color')}")

            # C: авторские цвета — текст и заголовок становятся светлыми.
            client.call("navigate", {"url": urls["colored"]})
            c_before = wait_for(lambda: color(client, "h1", "color"))
            toggle_night(client, offset)
            c_bg = wait_for(lambda: dark_neutral(body_bg(client)))
            c_h1 = wait_for(lambda: (lambda c: c if bright(c) and max(c) - min(c) < 40 else None)(color(client, "h1", "color")), 6.0)
            check("цветная страница C: заголовок стал светлым нейтральным",
                  c_bg is not None and c_h1 is not None,
                  f"было {c_before}, фон={body_bg(client)}, заголовок={color(client, 'h1', 'color')}")
            check("в settings.db три origin, по одной записи",
                  sorted(night_origins(db)) == sorted(origins.values()), str(night_origins(db)))
        finally:
            stop(proc)

        # ── Запуск 2: режим пережил перезапуск, снятие ──────────────────────
        proc, log, port = open_window(exe, urls["light"], tmp / "2")
        try:
            client = Client(port, log)
            ready(client, log)
            # Кнопка линзы должна уже читать «включён» — но проверяем страницу.
            dark = wait_for(lambda: dark_neutral(body_bg(client)))
            check("после перезапуска A открылась тёмной без клика", dark is not None, str(body_bg(client)))

            offset = page_offset(log)
            toggle_night(client, offset)
            light = wait_for(lambda: (lambda c: c if c and lum(c) > 250 else None)(body_bg(client)))
            check("повторный 🌓 снимает режим — фон снова светлый", light is not None, str(body_bg(client)))
            check("после снятия A исчезла из записи, B и C остались",
                  sorted(night_origins(db)) == sorted([origins["dark"], origins["colored"]]),
                  str(night_origins(db)))
        finally:
            stop(proc)
    finally:
        for srv in servers.values():
            srv.shutdown()
        db_set(db, "night_mode_origins", baseline_night)
        db_set(db, "skin", baseline_skin)

    print(f"\nитог: {'всё зелёное' if failures == 0 else f'{failures} провалов'}")
    return 0 if failures == 0 else 1


if __name__ == "__main__":
    raise SystemExit(main())
