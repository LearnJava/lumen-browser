"""Живая проба PRISM-19: двухцветное подчёркивание ссылок и Peek-карточка.

Проверяет в живом окне (`--mcp-live-port --maximized`, `LUMEN_NO_ADBLOCK=1`)
на локальных страницах со ссылкой:

Подчёркивание (срез 1):
1. без пространства левая половина подчёркивания — серый рейки (`#656D76`),
   правая — серый «без аккаунта» (`#9AA0A6`); половины равны и стыкуются;
2. с пространством («＋ пр-во» в рейке даёт `Workspace 1` цвета `#0066FF` —
   `--mcp-live-port` включает `no_persistent_state`, поэтому пространства
   создаются в живом окне, а не пишутся на диск) левая половина — этого цвета,
   правая серая;
3. цвета читаются из нарисованных пикселей (`x-scope-screenshot`), потому что
   `getComputedStyle().getPropertyValue()` пользовательских свойств движка не
   отдаёт — проверено этой же пробой.

Peek (срез 2):
4. до 450 мс карточки нет, после — есть: название ссылки, адрес и строка
   «откроется: … · аккаунт …»;
5. карточка стоит правее курсора;
6. увод курсора, `Esc` и «Закрыть» снимают карточку, а «Открыть» ведёт ссылку
   той же вкладкой — в том числе при открытом сплите.

Запуск: `python scripts/prism19_live_probe.py [--binary PATH]`
"""

from __future__ import annotations

import argparse
import base64
import http.server
import io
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

from PIL import Image

from auth_live_probe import Client, free_port

REPO = Path(__file__).resolve().parent.parent
sys.stdout.reconfigure(encoding="utf-8")

RAIL_GREY = (0x65, 0x6D, 0x76)
NO_ACCOUNT_GREY = (0x9A, 0xA0, 0xA6)
# Первое пространство из палитры `default_color_for_index(0)` — тот же источник,
# из которого рейка красит свой чип.
WORKSPACE = (0x00, 0x66, 0xFF)
WS_NAME = "Workspace 1"
LINK_TEXT = "ссылка-на-мишень"
TARGET_TITLE = "PRISM19-мишень"

PAGE = """<!doctype html><html lang="ru"><head><meta charset="utf-8">
<title>PRISM19-источник</title>
<style>
body{{background:#ffffff;margin:0;font-family:sans-serif}}
p{{font-size:32px;line-height:44px;margin:16px;width:520px;color:#111111}}
a{{color:#0066cc}}
</style></head>
<body><p id="para">Текст <a id="l" href="{target}">{link}</a> и ещё текст,
чтобы строка не была слишком короткой.</p>
<a id="far" href="{target}" style="position:absolute;left:1200px;top:80px">дальняя ссылка</a>
</body></html>"""

TARGET = """<!doctype html><html lang="ru"><head><meta charset="utf-8">
<title>{title}</title></head><body style="background:#eef4ff;margin:0">
<h1>{title}</h1></body></html>"""


SECOND = """<!doctype html><html lang="ru"><head><meta charset="utf-8">
<title>PRISM19-вторая</title></head><body style="background:#ffe9c9;margin:0">
<h1>Вторая вкладка</h1></body></html>"""


def start_server() -> socketserver.ThreadingTCPServer:
    host_holder = {}

    class Handler(http.server.BaseHTTPRequestHandler):
        def do_GET(self) -> None:  # noqa: N802
            if self.path.startswith("/target"):
                body = TARGET.format(title=TARGET_TITLE).encode()
            elif self.path.startswith("/second"):
                body = SECOND.encode()
            else:
                base = f"http://127.0.0.1:{host_holder.get('port', 0)}"
                body = PAGE.format(target=f"{base}/target", link=LINK_TEXT).encode()
            self.send_response(200)
            self.send_header("Content-Type", "text/html; charset=utf-8")
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)

        def log_message(self, *a) -> None:
            pass

    port = free_port()
    host_holder["port"] = port
    server = socketserver.ThreadingTCPServer(("127.0.0.1", port), Handler)
    server.daemon_threads = True
    threading.Thread(target=server.serve_forever, daemon=True).start()
    server.prism_port = port  # type: ignore[attr-defined]
    return server


# ── пиксели подчёркивания ──────────────────────────────────────────────────


def js(client: Client, code: str):
    """Значение `eval` в питоновском виде: MCP отдаёт результат строкой, а та
    сама может быть JSON — поэтому распаковываем, пока это строка."""
    raw = client.call("eval", {"code": code})
    value = raw.get("structuredContent", {}).get("result", raw.get("result"))
    for _ in range(3):
        if isinstance(value, str):
            try:
                value = json.loads(value)
            except json.JSONDecodeError:
                break
        else:
            break
    return value


def eval_str(client: Client, code: str) -> str:
    value = js(client, code)
    return value if isinstance(value, str) else ""


def screenshot(client: Client, selector: str) -> Image.Image:
    """PNG `selector`-поддерева. `x-scope-screenshot` кладёт картинку в
    `content` (base64), а размеры — в `structuredContent` (MCP-STD-S3)."""
    result = client.call("x-scope-screenshot", {"selector": selector})
    blob = next(
        (c["data"] for c in (result.get("content") or []) if c.get("type") == "image" and c.get("data")),
        None,
    )
    if blob is None:
        raise RuntimeError(f"x-scope-screenshot вернул не картинку: {json.dumps(result)[:200]}")
    return Image.open(io.BytesIO(base64.b64decode(blob))).convert("RGB")


def close_to(c: tuple[int, int, int], target: tuple[int, int, int], tol: int = 14) -> bool:
    return all(abs(a - b) <= tol for a, b in zip(c, target))


def underline_row(img: Image.Image, left: tuple[int, int, int], right: tuple[int, int, int]):
    """Строка подчёркивания, нарисованная двумя цветами подряд.

    Возвращает `(y, left_px, right_px, стык)` или `None`: `стык` — столбец, где
    цвет левой половины сменяется правой, `left_px`/`right_px` — сколько
    пикселей каждого цвета в этой строке.
    """
    w, h = img.size
    best = None
    for y in range(h):
        row = [img.getpixel((x, y)) for x in range(w)]
        joins = [x for x in range(1, w) if close_to(row[x - 1], left) and close_to(row[x], right)]
        if not joins:
            continue
        x0 = joins[len(joins) // 2]
        left_px = sum(1 for x in range(x0) if close_to(row[x], left))
        right_px = sum(1 for x in range(x0, w) if close_to(row[x], right))
        if left_px < 4 or right_px < 4:
            continue
        if best is None or left_px + right_px > best[1] + best[2]:
            best = (y, left_px, right_px, x0)
    return best


# ── карточка Peek ──────────────────────────────────────────────────────────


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


def card_nodes(client: Client) -> list[dict]:
    """Открытая карточка: узел строки назначения с геометрией карточки.
    Закрытая карточка тоже остаётся в дереве, но её текст становится частью
    имени документа — у самого документа строка «откроется в …» не начинается
    с этих слов, а без `display:block` у узла нет bounds."""
    return [
        n
        for n in chrome_nodes(client)
        if (n.get("name") or "").startswith("откроется") and n.get("bounds")
    ]


def button_node(client: Client, label: str) -> dict | None:
    """Видимый узел хрома с точным именем (кнопка «＋ пр-во» в рейке)."""
    hits = [
        n for n in chrome_nodes(client)
        if (n.get("name") or "").strip() == label and n.get("bounds")
    ]
    return hits[0] if hits else None


def card_button(client: Client, card: dict, label: str) -> dict | None:
    """Кнопка внутри открытой карточки: точное имя и геометрия под строкой
    назначения — в хrome есть и другие кнопки «Закрыть», у скрытых панелей нет
    bounds, у видимых (обновление, «ЛУЧ») они в другой части окна."""
    hits = [
        n for n in chrome_nodes(client)
        if (n.get("name") or "").strip() == label
        and n.get("bounds")
        and abs(n["bounds"]["x"] - card["bounds"]["x"]) < 220
        and card["bounds"]["y"] - 10 < n["bounds"]["y"] < card["bounds"]["y"] + 90
    ]
    return hits[0] if hits else None


def tabs_of(client: Client) -> list[dict]:
    return ((client.call("list_tabs", {}).get("structuredContent") or {}).get("tabs") or [])


def node_with(client: Client, needle: str) -> dict | None:
    """Ближайший к точному совпадению узел с именем, содержащим `needle`."""
    hits = [n for n in chrome_nodes(client) if needle in (n.get("name") or "") and n.get("bounds")]
    return min(hits, key=lambda n: len(n.get("name") or "")) if hits else None


def press_at(client: Client, node: dict, off: tuple[float, float]) -> None:
    """Нажатие по узлу хрома: `click` с точкой — тот же путь, что у живой пробы
    PRISM-17, он маршрутизирует и плавающие панели (`dispatch_chrome_click`)."""
    b = node["bounds"]
    client.call(
        "click",
        {"target": {"point": {"x": b["x"] + b["width"] / 2 - off[0],
                              "y": b["y"] + b["height"] / 2 - off[1]}}},
    )
    time.sleep(0.25)


def page_offset(stderr_log: Path) -> tuple[float, float]:
    """Ноль области страницы в оконных CSS px (`LUMEN_CHROME_RECT_DEBUG`)."""
    text = stderr_log.read_text(encoding="utf-8", errors="replace")
    lines = [ln for ln in text.splitlines() if "[chrome-rect] host=" in ln]
    if not lines:
        raise RuntimeError("shell printed no [chrome-rect] host= line (LUMEN_CHROME_RECT_DEBUG)")
    m = re.search(r"x: (-?[0-9.]+), y: (-?[0-9.]+)", lines[-1])
    if not m:
        raise RuntimeError(f"cannot parse host rect: {lines[-1]!r}")
    return float(m.group(1)), float(m.group(2))


def link_point(client: Client, selector: str = "#l") -> tuple[float, float]:
    """Центр ссылки в координатах области страницы (то же пространство, что у
    `pointer_move`): `<a>` строчный, его rect — объединение всех его строк."""
    data = js(client, f"JSON.stringify(document.querySelector('{selector}').getBoundingClientRect())")
    if isinstance(data, str):
        data = json.loads(data)
    return data["x"] + data["width"] / 2.0, data["y"] + data["height"] / 2.0


def send_os_keys(vk_codes: list[int]) -> None:
    """Настоящие клавиши в переднее окно: `key_down` MCP идёт странице, а
    клавиатуру хрома (Ctrl+\\ для сплита, Esc) видит только winit-ветка."""
    import ctypes

    user32 = ctypes.windll.user32
    for vk in vk_codes:
        user32.keybd_event(vk, 0, 0, 0)
    for vk in reversed(vk_codes):
        user32.keybd_event(vk, 0, 2, 0)


VK_ESCAPE = 0x1B
VK_CONTROL = 0x11
VK_BACKSLASH = 0xDC  # OEM_5, «\\» на русской и английской раскладке


# ── БД и запуск ────────────────────────────────────────────────────────────


def db_get(conn: sqlite3.Connection, key: str) -> str | None:
    row = conn.execute("SELECT value FROM browser_settings WHERE key = ?", (key,)).fetchone()
    return None if row is None else row[0]


def db_set(conn: sqlite3.Connection, key: str, value: str | None) -> None:
    if value is None:
        conn.execute("DELETE FROM browser_settings WHERE key = ?", (key,))
    else:
        conn.execute(
            "INSERT INTO browser_settings(key, value) VALUES(?, ?) "
            "ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            (key, value),
        )
    conn.commit()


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


def wait_for(fn, timeout_s: float = 10.0):
    deadline = time.monotonic() + timeout_s
    value = None
    while time.monotonic() < deadline:
        value = fn()
        if value:
            return value
        time.sleep(0.2)
    return value


def ready(client: Client) -> None:
    client.call("focus_window", {})
    client.call("wait", {"condition": "document_ready", "timeout_ms": 20000})
    wait_for(lambda: bool(eval_str(client, "document.title")))


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--binary", default=str(REPO / "target" / "dev-release" / "lumen.exe"))
    args = ap.parse_args()
    exe = Path(args.binary)
    if not exe.exists():
        sys.exit(f"нет бинаря {exe} — собери `cargo build -p lumen-shell --profile dev-release`")

    server = start_server()
    url = f"http://127.0.0.1:{server.prism_port}/"
    tmp = Path(tempfile.mkdtemp(prefix="prism19-"))
    data = exe.parent / "data"
    data.mkdir(exist_ok=True)
    settings = sqlite3.connect(data / "settings.db")
    baseline_active = db_get(settings, "active_workspace")
    baseline_skin = db_get(settings, "skin")
    failures = 0

    def check(name: str, ok: bool, detail: str = "") -> None:
        nonlocal failures
        print(("OK   " if ok else "FAIL ") + name + (f" — {detail}" if detail else ""))
        if not ok:
            failures += 1

    try:
        # ── Запуск 1: без пространства — серый рейки + Peek ─────────────────
        db_set(settings, "skin", "prism")
        db_set(settings, "active_workspace", "")
        proc, log, port = open_window(exe, url, tmp / "1")
        try:
            client = Client(port, log)
            ready(client)
            img = screenshot(client, "#para")
            found = wait_for(lambda: underline_row(screenshot(client, "#para"), RAIL_GREY, NO_ACCOUNT_GREY), 8.0)
            check("без пространства: две половины — серый рейки и серая", found is not None,
                  f"size={img.size} row={found}")
            if found:
                check("половины подчёркивания равны", abs(found[1] - found[2]) <= 4,
                      f"left={found[1]} right={found[2]}")

            x, y = link_point(client)
            off = page_offset(log)
            target_url = f"http://127.0.0.1:{server.prism_port}/target"
            # Дальняя ссылка — в правой половине вьюпорта: без сплита она наводится.
            far = link_point(client, "#far")
            client.call("pointer_move", {"x": far[0], "y": far[1]})
            opened_far = bool(wait_for(lambda: card_nodes(client), 3.0))
            client.call("pointer_move", {"x": 40.0, "y": 700.0})
            wait_for(lambda: not card_nodes(client), 3.0)
            check("без сплита дальняя ссылка наводится", opened_far)
            client.call("pointer_move", {"x": x, "y": y})
            time.sleep(0.2)
            check("до задержки карточки нет", not card_nodes(client))
            card = wait_for(lambda: card_nodes(client))
            check("после задержки Peek открылся", bool(card), json.dumps(card[:1], ensure_ascii=False)[:200])
            if card:
                name = card[0].get("name") or ""
                b = card[0]["bounds"]
                check("карточка называет пространство", "пространств" in name, name)
                check("карточка называет аккаунт", "аккаунт" in name, name)
                check("без пространства карточка говорит «без пространства»",
                      "без пространства" in name and "Обычная" in name, name)
                nodes = chrome_nodes(client)
                check("в карточке адрес ссылки",
                      any((n.get("name") or "").strip() == target_url and n.get("bounds") for n in nodes),
                      target_url)
                check("в карточке название ссылки",
                      sum(1 for n in nodes if (n.get("name") or "").strip() == LINK_TEXT) >= 2)
                check("карточка у курсора (правее его)", b["x"] >= x + off[0] - 4, json.dumps(b))
                # увод курсора
                client.call("pointer_move", {"x": 40.0, "y": 600.0})
                check("увод курсора закрывает карточку",
                      bool(wait_for(lambda: not card_nodes(client), 3.0)))
                # Esc
                client.call("pointer_move", {"x": x, "y": y})
                wait_for(lambda: card_nodes(client))
                send_os_keys([VK_ESCAPE])
                check("Esc закрывает карточку", bool(wait_for(lambda: not card_nodes(client), 3.0)))
                # «Закрыть»
                client.call("pointer_move", {"x": x, "y": y})
                wait_for(lambda: card_nodes(client))
                btn = card_button(client, card[0], "Закрыть")
                if btn:
                    press_at(client, btn, off)
                check("«Закрыть» снимает карточку", bool(wait_for(lambda: not card_nodes(client), 3.0)))
                # «Открыть» ведёт ссылку
                client.call("pointer_move", {"x": x, "y": y})
                card = wait_for(lambda: card_nodes(client))
                btn = card_button(client, card[0], "Открыть") if card else None
                check("у карточки есть кнопка «Открыть»", btn is not None)
                if btn:
                    press_at(client, btn, off)
                check("«Открыть» ведёт ссылку той же вкладкой",
                      bool(wait_for(lambda: eval_str(client, "document.title") == TARGET_TITLE, 8.0)),
                      eval_str(client, "document.title"))
        finally:
            stop(proc)

        # ── Запуск 2: пространство создаётся в живом окне + «Открыть» в сплите ─
        # `--mcp-live-port` включает `no_persistent_state` (`cli_args.rs`), и
        # хранилище пространств в такой сессии в памяти: записи на диск браузер
        # не читает. Пространство поэтому создаётся кнопкой рейки, а его цвет —
        # `default_color_for_index(0)` = `#0066FF` из того же палитры-источника,
        # из которого рейка красит чип.
        proc, log, port = open_window(exe, url, tmp / "2")
        try:
            client = Client(port, log)
            ready(client)
            off = page_offset(log)
            rail_add = [
                n for n in chrome_nodes(client)
                if (n.get("name") or "").strip() in {"Пространства", "＋ пр-во"}
                and n.get("bounds") and n["bounds"]["x"] < 240 and n["bounds"]["height"] <= 40
            ]
            add = rail_add[0] if rail_add else None
            check("кнопка создания пространства видна в рейке", add is not None,
                  json.dumps([n.get("name") for n in chrome_nodes(client)
                              if "пространств" in (n.get("name") or "").lower()
                              and n.get("bounds") and n["bounds"]["x"] < 240][:6], ensure_ascii=False))
            if add:
                press_at(client, add, off)
                created = wait_for(lambda: node_with(client, "Workspace 1"), 6.0)
                check("пространство создано и видно в рейке", created is not None)
                client.call("reload", {})
                ready(client)
                found = wait_for(
                    lambda: underline_row(screenshot(client, "#para"), WORKSPACE, NO_ACCOUNT_GREY), 8.0
                )
                check("с пространством: левая половина — его цвет, правая серая",
                      found is not None, f"row={found}")
                x, y = link_point(client)
                client.call("pointer_move", {"x": x, "y": y})
                card = wait_for(lambda: card_nodes(client))
                check("карточка называет активное пространство",
                      bool(card) and "Workspace 1" in (card[0].get("name") or ""),
                      card[0].get("name") if card else "")
                # Сплит: правое окно — замороженный снимок другой вкладки;
                # ссылка, уехавшая за разделитель, там не наводится (тот же
                # признак, что у клика в `mouse_input.rs`), живое левое — да.
                client.call("new_tab", {"url": f"http://127.0.0.1:{server.prism_port}/second"})
                second = wait_for(lambda: next(
                    (t for t in tabs_of(client) if "PRISM19-вторая" in (t.get("title") or "")), None
                ), 8.0)
                check("вторая вкладка открыта (сплиту нужна вторая)", second is not None)
                source = next((t for t in tabs_of(client) if t["id"] != (second or {}).get("id")), None)
                if source:
                    client.call("switch_tab", {"id": source["id"]})
                    ready(client)
                send_os_keys([VK_CONTROL, VK_BACKSLASH])
                time.sleep(0.8)
                far = link_point(client, "#far")
                client.call("pointer_move", {"x": far[0], "y": far[1]})
                time.sleep(0.9)
                check("со сплитом карточка не открывается над правым (замороженным) окном",
                      not card_nodes(client))
                client.call("pointer_move", {"x": x, "y": y})
                card = wait_for(lambda: card_nodes(client))
                check("со сплитом Peek открывается в живом левом окне", bool(card))
                if card:
                    btn = card_button(client, card[0], "Открыть")
                    if btn:
                        press_at(client, btn, off)
                    check("со сплитом «Открыть» ведёт живое (левое) окно",
                          bool(wait_for(lambda: eval_str(client, "document.title") == TARGET_TITLE, 8.0)),
                          eval_str(client, "document.title"))
        finally:
            stop(proc)
    finally:
        server.shutdown()
        db_set(settings, "skin", baseline_skin or None)
        db_set(settings, "active_workspace", baseline_active or None)
        settings.close()

    print(f"\nитог: {'всё зелёное' if failures == 0 else f'{failures} провалов'}")
    return 0 if failures == 0 else 1


if __name__ == "__main__":
    raise SystemExit(main())
