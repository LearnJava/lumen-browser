"""Живая проба PRISM-17: заголовки групп и действия строки в рейке (скин «Призма»).

Поднимает локальный сайт из трёх страниц, открывает живое окно с
`--mcp-live-port --maximized` (`LUMEN_NO_ADBLOCK=1`) и проверяет:

1. «Действия с вкладкой» на строке рейки открывает меню вкладки (то же, что
   правый клик);
2. «В новую группу» из этого меню создаёт группу, и над строкой вкладки
   появляется заголовок «Группа «Группа» · 1 вкл»;
3. клик по заголовку сворачивает группу: `collapsed=1` в `tab_groups.db`,
   строки других вкладок остаются на месте, повторный клик разворачивает;
4. «Усыпить вкладку» на чужой строке отправляет её в сон (кнопка читает
   «Разбудить вкладку»), «Разбудить» возвращает вкладку на экран;
5. «Закрепить» поднимает строку в начало рейки.

Запуск: `python scripts/prism17_live_probe.py [--binary PATH]`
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

PAGES = {
    "/a.html": ("PRISM17-страница-A", "Страница A"),
    "/b.html": ("PRISM17-страница-B", "Страница B"),
    "/c.html": ("PRISM17-страница-C", "Страница C"),
}


def start_server() -> socketserver.ThreadingTCPServer:
    class Handler(http.server.BaseHTTPRequestHandler):
        def do_GET(self) -> None:  # noqa: N802
            title, body = PAGES.get(self.path, ("404", "нет"))
            html = (
                f'<!doctype html><html lang="ru"><head><meta charset="utf-8">'
                f"<title>{title}</title></head><body><h1>{body}</h1></body></html>"
            ).encode()
            self.send_response(200 if self.path in PAGES else 404)
            self.send_header("Content-Type", "text/html; charset=utf-8")
            self.send_header("Content-Length", str(len(html)))
            self.end_headers()
            self.wfile.write(html)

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


def with_bounds(nodes: list[dict], name: str, exact: bool = True) -> list[dict]:
    hits = []
    for n in nodes:
        got = n.get("name") or ""
        if (got == name if exact else name in got) and n.get("bounds"):
            hits.append(n)
    return hits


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


def click_node(client: Client, node: dict, offset: tuple[float, float]) -> None:
    bounds = node.get("bounds")
    if not bounds:
        raise RuntimeError(f"node without bounds: {node.get('name')!r}")
    x = bounds["x"] + bounds["width"] / 2 - offset[0]
    y = bounds["y"] + bounds["height"] / 2 - offset[1]
    client.call("click", {"target": {"point": {"x": x, "y": y}}})


def row_node(nodes: list[dict], title: str) -> dict | None:
    """Строка рейки: узел role tab с заголовком вкладки и геометрией."""
    hits = [
        n for n in nodes
        if title in (n.get("name") or "") and n.get("bounds") and n.get("role") == "tab"
    ]
    return min(hits, key=lambda n: len(n.get("name") or "")) if hits else None


def inside(node: dict, label: str) -> dict | None:
    """Кнопка с `aria-label` внутри строки (у кнопок имя — ровно aria-label)."""
    for child in flatten(node.get("children") or []):
        if (child.get("name") or "") == label and child.get("bounds"):
            return child
    return None


def group_head(nodes: list[dict]) -> dict | None:
    hits = [n for n in nodes if (n.get("name") or "").startswith("Группа «") and n.get("bounds")]
    return min(hits, key=lambda n: len(n.get("name") or "")) if hits else None


def db_max_id(db: Path) -> int:
    if not db.exists():
        return 0
    try:
        conn = sqlite3.connect(f"file:{db}?mode=ro", uri=True)
        try:
            row = conn.execute("SELECT COALESCE(MAX(id), 0) FROM tab_groups").fetchone()
        finally:
            conn.close()
    except sqlite3.Error:
        return 0
    return int(row[0]) if row else 0


def db_drop_newer(db: Path, baseline: int) -> None:
    """Убирает группы, созданные пробой, — база принадлежит живому браузеру."""
    if not db.exists():
        return
    try:
        conn = sqlite3.connect(db)
        try:
            conn.execute("DELETE FROM tab_groups WHERE id > ?", (baseline,))
            conn.commit()
        finally:
            conn.close()
    except sqlite3.Error:
        pass


def db_collapsed(db: Path) -> bool | None:
    if not db.exists():
        return None
    try:
        conn = sqlite3.connect(f"file:{db}?mode=ro", uri=True)
        try:
            row = conn.execute(
                "SELECT collapsed FROM tab_groups ORDER BY id DESC LIMIT 1"
            ).fetchone()
        finally:
            conn.close()
    except sqlite3.Error:
        return None
    return None if row is None else bool(row[0])


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--binary", default=str(REPO / "target" / "dev-release" / "lumen.exe"))
    args = ap.parse_args()
    exe = Path(args.binary)
    if not exe.exists():
        sys.exit(f"нет бинаря {exe} — собери `cargo build -p lumen-shell --profile dev-release`")

    server = start_server()
    port = server.server_address[1]
    urls = {k: f"http://127.0.0.1:{port}{k}" for k in PAGES}

    mcp_port = free_port()
    tmp = Path(tempfile.mkdtemp(prefix="prism17-"))
    stderr_log = tmp / "lumen-stderr.log"
    db = exe.parent / "data" / "tab_groups.db"
    baseline_group_id = db_max_id(db)
    env = dict(os.environ, LUMEN_NO_ADBLOCK="1", LUMEN_CHROME_RECT_DEBUG="1")
    proc = subprocess.Popen(
        [str(exe), "--mcp-live-port", str(mcp_port), "--maximized", urls["/a.html"]],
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
        wait_for(lambda: row_node(chrome_nodes(client), PAGES["/a.html"][0]))
        for path in ("/b.html", "/c.html"):
            client.call("new_tab", {"url": urls[path]})
            wait_for(lambda p=path: row_node(chrome_nodes(client), PAGES[p][0]))

        offset = page_offset(stderr_log)
        # 1. «Действия с вкладкой» на строке C открывает меню вкладки.
        nodes = chrome_nodes(client)
        row_c = row_node(nodes, PAGES["/c.html"][0])
        check("строка C в рейке с геометрией", row_c is not None)
        if row_c is None:
            return 1
        menu_btn = inside(row_c, "Действия с вкладкой")
        check("кнопка «Действия с вкладкой» на строке C", menu_btn is not None)
        if menu_btn is None:
            return 1
        click_node(client, menu_btn, offset)
        dup = wait_for(lambda: with_bounds(chrome_nodes(client), "Дублировать"))
        check("меню вкладки открылось с кнопки", bool(dup))

        # 2. «В новую группу» создаёт группу — над строкой появляется заголовок.
        new_group = with_bounds(chrome_nodes(client), "В новую группу")
        check("строка «В новую группу» видна в меню", bool(new_group))
        if not new_group:
            return 1
        click_node(client, new_group[0], offset)
        head = wait_for(lambda: group_head(chrome_nodes(client)))
        check("заголовок группы появился в рейке", head is not None, json.dumps((head or {}).get("name")))
        if head is None:
            return 1
        check("в заголовке имя и счётчик", "Группа «Группа» · 1 вкл" == (head.get("name") or ""), head.get("name") or "")
        nodes = chrome_nodes(client)
        row_c = row_node(nodes, PAGES["/c.html"][0])
        head = group_head(nodes)
        check(
            "заголовок стоит над строкой своей группы",
            bool(row_c and head and head["bounds"]["y"] + head["bounds"]["height"] <= row_c["bounds"]["y"] + 1),
            f"head_y={head['bounds']['y'] if head else None} row_y={row_c['bounds']['y'] if row_c else None}",
        )

        # 3. Клик по заголовку сворачивает группу и пишется в хранилище.
        click_node(client, head, offset)
        collapsed = wait_for(lambda: db_collapsed(db), timeout_s=4.0)
        check("свёрнутость ушла в tab_groups.db", collapsed is True, f"collapsed={collapsed}")
        nodes = chrome_nodes(client)
        others = [row_node(nodes, PAGES[p][0]) for p in ("/a.html", "/b.html")]
        check("чужие строки не спрятались", all(others), json.dumps([bool(o) for o in others]))

        head = group_head(chrome_nodes(client))
        if head is None:
            check("заголовок после сворачивания", False)
            return 1
        click_node(client, head, offset)
        expanded = wait_for(lambda: db_collapsed(db) is False, timeout_s=4.0)
        check("повторный клик разворачивает группу", bool(expanded))

        # 4. «Усыпить вкладку» на чужой строке — и «Разбудить» возвращает её.
        nodes = chrome_nodes(client)
        row_b = row_node(nodes, PAGES["/b.html"][0])
        sleep_btn = inside(row_b, "Усыпить вкладку") if row_b else None
        check("кнопка «Усыпить вкладку» на строке B", sleep_btn is not None)
        if sleep_btn is None:
            return 1
        click_node(client, sleep_btn, offset)
        woken = wait_for(
            lambda: inside(row_node(chrome_nodes(client), PAGES["/b.html"][0]) or {}, "Разбудить вкладку"),
            timeout_s=6.0,
        )
        check("B уснула — кнопка читает «Разбудить вкладку»", woken is not None)
        if woken is not None:
            click_node(client, woken, offset)
            awake = wait_for(
                lambda: inside(row_node(chrome_nodes(client), PAGES["/b.html"][0]) or {}, "Усыпить вкладку"),
                timeout_s=8.0,
            )
            check("«Разбудить» вернула вкладку", awake is not None)

        # 5. «Закрепить» поднимает строку в начало рейки.
        nodes = chrome_nodes(client)
        row_c = row_node(nodes, PAGES["/c.html"][0])
        pin_btn = inside(row_c, "Закрепить или открепить вкладку") if row_c else None
        check("кнопка «Закрепить» на строке C", pin_btn is not None)
        if pin_btn is None or row_c is None:
            return 1
        y_before = row_c["bounds"]["y"]
        click_node(client, pin_btn, offset)
        top = wait_for(
            lambda: (lambda r: r if r and r["bounds"]["y"] < y_before - 10 else None)(
                row_node(chrome_nodes(client), PAGES["/c.html"][0])
            ),
            timeout_s=4.0,
        )
        check("закреплённая строка ушла наверх", top is not None, f"было y={y_before}")

        print(f"\nитог: {'всё зелёное' if failures == 0 else f'{failures} провалов'}")
        return 0 if failures == 0 else 1
    finally:
        proc.terminate()
        try:
            proc.wait(timeout=20)
        except subprocess.TimeoutExpired:
            proc.kill()
        server.shutdown()
        db_drop_newer(db, baseline_group_id)


if __name__ == "__main__":
    raise SystemExit(main())
