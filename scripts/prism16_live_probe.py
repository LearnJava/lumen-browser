"""Живая проба PRISM-16: карточка превью вкладки при наведении (скин «Призма»).

Поднимает локальный сайт из двух страниц, открывает живое окно с
`--mcp-live-port --maximized` (`LUMEN_NO_ADBLOCK=1`) и проверяет:

1. наведение на строку вкладки в рейке через задержку открывает карточку
   справа: заголовок, адрес и строка «аккаунт: … · N в истории»;
2. увод курсора на страницу закрывает карточку;
3. Esc закрывает карточку, пока курсор ещё стоит на строке.

Запуск: `python scripts/prism16_live_probe.py [--binary PATH]`
"""

from __future__ import annotations

import argparse
import http.server
import json
import os
import re
import socketserver
import subprocess
import sys
import tempfile
import threading
import time
from pathlib import Path

from auth_live_probe import Client, free_port

REPO = Path(__file__).resolve().parent.parent
sys.stdout.reconfigure(encoding="utf-8")

PAGE_A = "/a.html"
PAGE_B = "/b.html"
TITLE_A = "PRISM16-страница-A"
TITLE_B = "PRISM16-страница-B"

PAGES = {
    PAGE_A: f"""<!doctype html><html lang="ru"><head><meta charset="utf-8">
<title>{TITLE_A}</title></head><body><h1>Страница A</h1></body></html>""",
    PAGE_B: f"""<!doctype html><html lang="ru"><head><meta charset="utf-8">
<title>{TITLE_B}</title></head><body><h1>Страница B</h1></body></html>""",
}


def start_server() -> socketserver.ThreadingTCPServer:
    class Handler(http.server.BaseHTTPRequestHandler):
        def do_GET(self) -> None:  # noqa: N802
            body = PAGES.get(self.path, "").encode()
            self.send_response(200 if self.path in PAGES else 404)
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


def nodes_named(client: Client, needle: str) -> list[dict]:
    return [n for n in chrome_nodes(client) if needle in (n.get("name") or "")]


def positioned_card(client: Client) -> dict | None:
    """Открытая карточка: узел с текстом меты и геометрией. Строки рейки
    меты не содержат, а скрытая карточка попадает в дерево без bounds."""
    hits = [n for n in nodes_named(client, "аккаунт:") if n.get("bounds")]
    return min(hits, key=lambda n: len(n.get("name") or "")) if hits else None


def visible_text(client: Client, text: str, min_x: float = 232.0) -> bool:
    """Узел с ровно этим именем и геометрией правее рейки: строки рейки
    склеивают имя из всех детей, поэтому карточные .tp-title/.tp-url ищутся
    точным совпадением, а `min_x` отсекает заголовок самой строки."""
    return any(
        (n.get("name") or "") == text
        and (n.get("bounds") or {}).get("x", 0) >= min_x
        for n in chrome_nodes(client)
    )


def tab_row(client: Client, title: str) -> dict | None:
    hits = [
        n for n in nodes_named(client, title)
        if n.get("bounds") and n.get("role") in {"tab", "button"}
    ]
    return min(hits, key=lambda n: len(n.get("name") or "")) if hits else None


def wait_for(fn, timeout_s: float = 8.0):
    deadline = time.monotonic() + timeout_s
    value = None
    while time.monotonic() < deadline:
        value = fn()
        if value:
            return value
        time.sleep(0.2)
    return value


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


def point_content(node: dict, offset: tuple[float, float]) -> tuple[float, float]:
    bounds = node["bounds"]
    return (
        bounds["x"] + bounds["width"] / 2 - offset[0],
        bounds["y"] + bounds["height"] / 2 - offset[1],
    )


def press_escape() -> None:
    """Настоящий OS-Esc в переднее окно: MCP-клавиши доставляются только
    странице (`AutomationCommand::Key`), а клавиатуру хрома видит лишь
    winit-ветка."""
    import ctypes

    vk_escape = 0x1B
    user32 = ctypes.windll.user32
    user32.keybd_event(vk_escape, 0, 0, 0)
    user32.keybd_event(vk_escape, 0, 2, 0)


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--binary", default=str(REPO / "target" / "dev-release" / "lumen.exe"))
    args = ap.parse_args()
    exe = Path(args.binary)
    if not exe.exists():
        sys.exit(f"нет бинаря {exe} — собери `cargo build -p lumen-shell --profile dev-release`")

    server = start_server()
    port = server.server_address[1]
    url_a = f"http://127.0.0.1:{port}{PAGE_A}"
    url_b = f"http://127.0.0.1:{port}{PAGE_B}"

    mcp_port = free_port()
    tmp = Path(tempfile.mkdtemp(prefix="prism16-"))
    stderr_log = tmp / "lumen-stderr.log"
    env = dict(os.environ, LUMEN_NO_ADBLOCK="1", LUMEN_CHROME_RECT_DEBUG="1")
    proc = subprocess.Popen(
        [str(exe), "--mcp-live-port", str(mcp_port), "--maximized", url_a],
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
        wait_for(lambda: nodes_named(client, TITLE_A))
        client.call("new_tab", {"url": url_b})
        wait_for(lambda: nodes_named(client, TITLE_B))

        offset = page_offset(stderr_log)
        row_b = wait_for(lambda: tab_row(client, TITLE_B))
        check("строка PRISM16-B в рейке имеет геометрию", row_b is not None,
              json.dumps((row_b or {}).get("bounds")))
        if row_b is None:
            return 1

        x, y = point_content(row_b, offset)
        client.call("pointer_move", {"x": x, "y": y})

        # 200 мс — карточки ещё нет (задержка 450 мс).
        time.sleep(0.2)
        check("до задержки карточки нет", positioned_card(client) is None)

        card = wait_for(lambda: positioned_card(client))
        check("после задержки карточка открылась", card is not None)
        if card:
            name = card.get("name") or ""
            check("в карточке мета с аккаунтом", "аккаунт:" in name, name)
            check("в карточке заголовок вкладки", visible_text(client, TITLE_B))
            check("в карточке адрес вкладки", visible_text(client, url_b), url_b)
            bounds = card.get("bounds") or {}
            check("карточка справа от рейки", bounds.get("x", 0) >= 232, json.dumps(bounds))

        # Увод на страницу закрывает карточку.
        client.call("pointer_move", {"x": 300, "y": 300})
        closed = wait_for(lambda: positioned_card(client) is None, timeout_s=3.0)
        check("увод курсора закрывает карточку", bool(closed))

        # Esc при курсоре на строке закрывает карточку.
        client.call("pointer_move", {"x": x, "y": y})
        card = wait_for(lambda: positioned_card(client))
        check("карточка открылась повторно", card is not None)
        press_escape()
        closed = wait_for(lambda: positioned_card(client) is None, timeout_s=3.0)
        check("Esc закрывает карточку", bool(closed))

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
