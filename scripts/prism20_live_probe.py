"""Живая проба PRISM-20: вторая полоска аккаунта и угловые засечки рамки.

Поднимает локальный сайт из двух страниц, открывает живое окно с
`--mcp-live-port --maximized` (`LUMEN_NO_ADBLOCK=1`) и проверяет:

1. чип `.tab-acct` на строке вкладки открывает поповер аккаунтов;
2. выбор «Work» даёт на строке вторую полоску цвета контейнера, чип остаётся;
3. смена аккаунта на «Finance» перекрашивает полоску;
4. угловые засечки цвета пространства видны в четырёх углах рамки страницы.

Цвета читаются с пикселей живого окна (BitBlt экрана): хром в
`x-scope-screenshot` не попадает. Масштаб DPI определяется подбором по
белому полю страницы.

Запуск: `python scripts/prism20_live_probe.py [--binary PATH]`
"""

from __future__ import annotations

import argparse
import ctypes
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

PAGE_A = "/a.html"
PAGE_B = "/b.html"
TITLE_A = "PRISM20-страница-A"
TITLE_B = "PRISM20-страница-B"
PAGES = {PAGE_A: TITLE_A, PAGE_B: TITLE_B}

# `ContainerKind::border_color` из crates/shell/src/tabs/containers.rs.
WORK = (0x3B, 0x82, 0xF6)
FINANCE = (0x22, 0xC5, 0x5E)
TOL = 40


def start_server() -> socketserver.ThreadingTCPServer:
    class Handler(http.server.BaseHTTPRequestHandler):
        def do_GET(self) -> None:  # noqa: N802
            body = (
                f'<!doctype html><html lang="ru"><head><meta charset="utf-8">'
                f"<title>{PAGES.get(self.path, '404')}</title></head>"
                f"<body><h1>{PAGES.get(self.path, 'нет')}</h1></body></html>"
            ).encode()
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


def row_node(nodes: list[dict], title: str) -> dict | None:
    hits = [
        n for n in nodes
        if title in (n.get("name") or "") and n.get("bounds") and n.get("role") == "tab"
    ]
    return min(hits, key=lambda n: len(n.get("name") or "")) if hits else None


def inside(node: dict, label: str) -> dict | None:
    for child in flatten(node.get("children") or []):
        if (child.get("name") or "") == label and child.get("bounds"):
            return child
    return None


def with_bounds(nodes: list[dict], name: str) -> list[dict]:
    return [n for n in nodes if (n.get("name") or "") == name and n.get("bounds")]


def wait_for(fn, timeout_s: float = 8.0):
    deadline = time.monotonic() + timeout_s
    value = None
    while time.monotonic() < deadline:
        value = fn()
        if value:
            return value
        time.sleep(0.2)
    return value


def host_rect(stderr_log: Path) -> tuple[float, float, float, float]:
    """`#contentArea` в CSS px из `[chrome-rect] host=Rect { x, y, width, height }`."""
    text = stderr_log.read_text(encoding="utf-8", errors="replace")
    lines = [ln for ln in text.splitlines() if "[chrome-rect] host=" in ln]
    if not lines:
        raise RuntimeError("нет строки [chrome-rect] host= (LUMEN_CHROME_RECT_DEBUG)")
    m = re.search(
        r"x: (-?[0-9.]+), y: (-?[0-9.]+), width: ([0-9.]+), height: ([0-9.]+)",
        lines[-1],
    )
    if not m:
        raise RuntimeError(f"не разобрал host rect: {lines[-1]!r}")
    return tuple(float(g) for g in m.groups())


def ws_color(data_dir: Path) -> tuple[int, int, int]:
    """Цвет активного (первого) пространства из workspaces.db; пустое
    хранилище — фолбэк `bind_prism` (#656D76)."""
    db = data_dir / "workspaces.db"
    fallback = (0x65, 0x6D, 0x76)
    if not db.exists():
        return fallback
    try:
        conn = sqlite3.connect(f"file:{db}?mode=ro", uri=True)
        try:
            row = conn.execute(
                "SELECT color FROM workspaces ORDER BY position, id LIMIT 1"
            ).fetchone()
        finally:
            conn.close()
    except sqlite3.Error:
        return fallback
    if not row or not re.fullmatch(r"#?[0-9a-fA-F]{6}", row[0] or ""):
        return fallback
    h = row[0].lstrip("#")
    return tuple(int(h[i : i + 2], 16) for i in (0, 2, 4))


def capture_screen() -> "tuple[list[bytes], int, int]":
    """RGB-байтары всего экрана сверху вниз (физические пиксели)."""
    user32 = ctypes.windll.user32
    gdi32 = ctypes.windll.gdi32
    ctypes.windll.shcore.SetProcessDpiAwareness(2)  # best effort: физические пиксели
    w = user32.GetSystemMetrics(0)
    h = user32.GetSystemMetrics(1)
    hwnd = user32.GetDesktopWindow()
    hdc = user32.GetDC(hwnd)
    mem = gdi32.CreateCompatibleDC(hdc)
    bmp = gdi32.CreateCompatibleBitmap(hdc, w, h)
    gdi32.SelectObject(mem, bmp)
    gdi32.BitBlt(mem, 0, 0, w, h, hdc, 0, 0, 0x00CC0020)

    class BITMAPINFOHEADER(ctypes.Structure):
        _fields_ = [
            ("biSize", ctypes.c_uint32), ("biWidth", ctypes.c_int32),
            ("biHeight", ctypes.c_int32), ("biPlanes", ctypes.c_uint16),
            ("biBitCount", ctypes.c_uint16), ("biCompression", ctypes.c_uint32),
            ("biSizeImage", ctypes.c_uint32), ("biXPelsPerMeter", ctypes.c_int32),
            ("biYPelsPerMeter", ctypes.c_int32), ("biClrUsed", ctypes.c_uint32),
            ("biClrImportant", ctypes.c_uint32),
        ]

    bmi = BITMAPINFOHEADER()
    bmi.biSize = ctypes.sizeof(bmi)
    bmi.biWidth = w
    bmi.biHeight = -h  # сверху вниз
    bmi.biPlanes = 1
    bmi.biBitCount = 24
    stride = (w * 3 + 3) & ~3
    buf = ctypes.create_string_buffer(stride * h)
    if not gdi32.GetDIBits(mem, bmp, 0, h, buf, ctypes.byref(bmi), 0):
        raise RuntimeError("GetDIBits не удался")
    gdi32.DeleteObject(bmp)
    gdi32.DeleteDC(mem)
    user32.ReleaseDC(hwnd, hdc)
    rows = [buf.raw[y * stride : y * stride + w * 3] for y in range(h)]
    return rows, w, h


def px(rows: list[bytes], x: int, y: int) -> tuple[int, int, int]:
    b = rows[y][x * 3 : x * 3 + 3]
    return (b[2], b[1], b[0])  # BGR → RGB


def near(c: tuple[int, int, int], ref: tuple[int, int, int], tol: int = TOL) -> bool:
    return all(abs(a - r) <= tol for a, r in zip(c, ref))


def client_origin() -> tuple[int, int]:
    """Начало клиентской области переднего окна в экранных пикселях."""
    u = ctypes.windll.user32

    class PT(ctypes.Structure):
        _fields_ = [("x", ctypes.c_long), ("y", ctypes.c_long)]

    pt = PT(0, 0)
    u.ClientToScreen(u.GetForegroundWindow(), ctypes.byref(pt))
    return pt.x, pt.y


def pick_scale(rows, W: int, H: int, rect, org) -> float:
    """Масштаб DPI: кандидат, у которого точки внутри хоста белые."""
    x, y, w, h = rect
    ox, oy = org
    for s in (1.0, 1.25, 1.5, 1.75, 2.0):
        pts = [
            (ox + (x + w * 0.5) * s, oy + (y + h * 0.4) * s),
            (ox + (x + w * 0.5) * s, oy + (y + h * 0.6) * s),
            (ox + (x + w * 0.8) * s, oy + (y + h * 0.6) * s),
        ]
        if all(px(rows, int(a), int(b))[0] > 230 for a, b in pts if int(a) < W and int(b) < H):
            return s
    raise RuntimeError("не нашёл масштаб DPI по белому полю страницы")


def stripe_run(rows, s: float, org, rect, x_from: float, x_to: float,
               color) -> tuple[float, float, float] | None:
    """В полосе CSS-иксов строки — первый отрезок цвета `color` по центру
    строки; возвращает (css_x0, css_x1, высота_в_css_px)."""
    x, y, w, h = rect
    ox, oy = org
    yc = int(oy + (y + h / 2) * s)
    seg = None
    for cx in range(int(x_from), int(x_to)):
        hit = near(px(rows, int(ox + cx * s), yc), color)
        if hit and seg is None:
            seg = [cx, cx + 1, 0.0]
        elif hit:
            seg[1] = cx + 1
        elif seg:
            break
    if not seg:
        return None
    xm = int(ox + ((seg[0] + seg[1]) / 2) * s)
    top = bot = None
    for cy in range(int(oy + y * s), int(oy + (y + h) * s) + 1):
        if near(px(rows, xm, cy), color):
            top = cy if top is None else top
            bot = cy
        elif top is not None and bot is not None and cy - bot > 3 * s:
            break
    height = (bot - top + 1) / s if top is not None and bot is not None else 0.0
    return (seg[0], seg[1], height)


def corner_ticks(rows, s: float, org, host, tick):
    """Засечки: у каждого угла вьюпорта, с отступом 6 CSS px, — по два
    штриха (горизонтальный и вертикальный) длиной ≥10 CSS px."""
    x, y, w, h = host
    ox, oy = org
    W = len(rows[0]) // 3
    H = len(rows)
    inset = 6 * s
    out = {}
    for name, (cx, cy) in {
        "tl": (x, y), "tr": (x + w, y), "bl": (x, y + h), "br": (x + w, y + h),
    }.items():
        dx = 1 if cx <= x else -1
        dy = 1 if cy <= y else -1
        bx = ox + cx * s + dx * inset
        by = oy + cy * s + dy * inset
        ok = True
        for run in ("h", "v"):
            hit = 0
            for k in range(1, 15):
                pxx = int(bx + (dx * k * s if run == "h" else 0))
                pyy = int(by + (dy * k * s if run == "v" else 0))
                # у правого/нижнего углов линия 1 px сидит на пиксель раньше
                # края бокса (border занимает [край−1, край)) — пробуем обе точки.
                alt = (pxx + (dx if run == "v" else 0), pyy + (dy if run == "h" else 0))
                good = (
                    0 <= pxx < W and 0 <= pyy < H and near(px(rows, pxx, pyy), tick, 70)
                ) or (
                    0 <= alt[0] < W and 0 <= alt[1] < H and near(px(rows, *alt), tick, 70)
                )
                hit += good
            ok = ok and hit >= 10
        out[name] = ok
    return out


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
    tmp = Path(tempfile.mkdtemp(prefix="prism20-"))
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

    def open_account(client, target_row, account: str) -> bool:
        """Чип строки (или крошка аккаунта) → поповер → строка `account`."""
        nodes = chrome_nodes(client)
        row = row_node(nodes, target_row)
        chip = inside(row, "Аккаунт вкладки") if row else None
        if chip is None:
            chips = [n for n in nodes if (n.get("name") or "") == "Обычная"
                     and (n.get("bounds") or {}).get("y", 9999) < 60]
            chip = chips[0] if chips else None
        if chip is None:
            return False
        click_node(client, chip, offset)
        pick = wait_for(lambda: next(
            (n for n in chrome_nodes(client)
             if (n.get("name") or "").startswith(account)
             and (n.get("bounds") or {}).get("x", 9999) < 240
             and (n.get("bounds") or {}).get("y", 0) > 60),
            None,
        ), timeout_s=4.0)
        if pick is None:
            dump = [n.get("name") for n in chrome_nodes(client)
                    if n.get("bounds") and n["bounds"].get("x", 9999) < 240 and n["bounds"].get("y", 0) > 60]
            print(f"     в поповере не нашёл «{account}», имена: {dump[:12]}")
            return False
        click_node(client, pick, offset)
        return True

    def click_node(client: Client, node: dict, off: tuple[float, float]) -> None:
        b = node["bounds"]
        client.call("click", {"target": {"point": {
            "x": b["x"] + b["width"] / 2 - off[0], "y": b["y"] + b["height"] / 2 - off[1]}}})

    try:
        client = Client(mcp_port, stderr_log)
        client.call("focus_window", {})
        wait_for(lambda: row_node(chrome_nodes(client), TITLE_A))
        client.call("new_tab", {"url": url_b})
        row_b = wait_for(lambda: row_node(chrome_nodes(client), TITLE_B))
        if row_b is None:
            print("нет строки B в рейке")
            return 1

        host = host_rect(stderr_log)
        offset = host[:2]
        rows, W, H = capture_screen()
        org = client_origin()
        s = pick_scale(rows, W, H, host, org)
        print(f"host={host} origin={org} масштаб={s}")

        rb = row_node(chrome_nodes(client), TITLE_B)["bounds"]
        row_rect = (rb["x"], rb["y"], rb["width"], rb["height"])
        pre = stripe_run(rows, s, org, row_rect, rb["x"], rb["x"] + 60, WORK)
        check("до назначения аккаунта полоски цвета Work нет", pre is None, str(pre))

        # Засечки — до кликов: поповер и карточки могут накрыть угол.
        data = ws_color(exe.parent / "data")
        # Засечка поверх белой страницы: ws·0.8 + белый·0.2 (opacity .8 в макете).
        tick = tuple(round(c * 0.8 + 255 * 0.2) for c in data)
        def corners_ok():
            r = corner_ticks(capture_screen()[0], s, org, host, tick)
            return r if all(r.values()) else None

        corners = wait_for(corners_ok, timeout_s=3.0)
        check("угловые засечки рамки во всех четырёх углах", corners is not None,
              json.dumps(corners or corner_ticks(capture_screen()[0], s, org, host, tick)))

        ok = wait_for(lambda: open_account(client, TITLE_B, "Work"), timeout_s=6.0)
        check("поповер открылся и «Work» выбран", bool(ok))
        if not ok:
            return 1
        wait_for(lambda: any(
            (n.get("name") or "") == "Work" for n in chrome_nodes(client)), timeout_s=8.0)

        rb = row_node(chrome_nodes(client), TITLE_B)["bounds"]
        row_rect = (rb["x"], rb["y"], rb["width"], rb["height"])
        found = wait_for(
            lambda: stripe_run(capture_screen()[0], s, org, row_rect, rb["x"], rb["x"] + 80, WORK),
            timeout_s=4.0,
        )
        check("вкладка с аккаунтом показывает вторую полоску цвета контейнера",
              found is not None, str(found))
        if found:
            x0, x1, height = found
            check("полоска — пилюля макета (3×~12), короче строки",
                  2 <= x1 - x0 <= 6 and 8 <= height <= 16,
                  f"x={x0}..{x1} высота={height:.1f} из строки {row_rect[3]:.1f}")
        chip = inside(row_node(chrome_nodes(client), TITLE_B), "Аккаунт вкладки")
        check("точка-кнопка выбора осталась на строке", chip is not None)

        ok = wait_for(lambda: open_account(client, TITLE_B, "Finance"), timeout_s=6.0)
        check("аккаунт переключен на «Finance»", bool(ok))
        if ok:
            rb = row_node(chrome_nodes(client), TITLE_B)["bounds"]
            row_rect = (rb["x"], rb["y"], rb["width"], rb["height"])
            green = wait_for(
                lambda: stripe_run(capture_screen()[0], s, org, row_rect, rb["x"], rb["x"] + 80, FINANCE),
                timeout_s=4.0,
            )
            check("полоска меняется вместе с аккаунтом (Finance — зелёная)", green is not None, str(green))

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
