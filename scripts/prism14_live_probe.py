"""Живая проба PRISM-14: кнопки линзы «Призмы» — читалка, чтение вслух, снимок всей страницы.

Поднимает локальную страницу с настоящим `<article>` и высоким телом (полная страница
выше вьюпорта), открывает живое окно с `--mcp-live-port --maximized` (`LUMEN_NO_ADBLOCK=1`)
и проверяет:

1. в линзе три кнопки с геометрией — «Режим чтения», «Читать вслух», «Снимок страницы»;
2. «☰» отдаёт статью без обвязки сайта (`.reader-container`), повторный клик возвращает страницу;
3. «♪» запускает синтез (`speechSynthesis.speaking`), повторный клик его обрывает;
4. «📷» кладёт PNG в `<exe>/data/screenshots`, высота снимка — вся страница, а не вьюпорт,
   и открывает новую вкладку с картинкой (data-URL) внутри.

Запуск: `python scripts/prism14_live_probe.py [--binary PATH]`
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

PATH = "/article.html"
MARKER = "prism14-article"
FILLER_PX = 2400
PAGE = f"""<!doctype html><html lang="ru"><head><meta charset="utf-8">
<title>{MARKER}</title></head><body>
<header>Навигация сайта</header>
<article>
  <h1>Заголовок статьи</h1>
  <p>Первый абзац статьи для режима чтения. Здесь достаточно текста, чтобы он был виден.</p>
  <p>Второй абзац статьи. Он тоже должен попасть в чистую раскладку читалки.</p>
</article>
<div style="height: {FILLER_PX}px; background: #f4f4f4"></div>
<footer>Подвал сайта</footer>
</body></html>"""


def start_server() -> socketserver.ThreadingTCPServer:
    page = PAGE.encode()

    class Handler(http.server.BaseHTTPRequestHandler):
        def do_GET(self) -> None:  # noqa: N802
            body = page if self.path == PATH else b"not found"
            self.send_response(200 if self.path == PATH else 404)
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


def eval_value(client: Client, code: str):
    """MCP `eval` отдаёт значение в `structuredContent.result` JSON-строкой."""
    result = client.call("eval", {"code": code})
    value = result.get("structuredContent", {}).get("result", result.get("result"))
    for _ in range(3):
        if isinstance(value, str):
            try:
                value = json.loads(value)
            except json.JSONDecodeError:
                break
        else:
            break
    return value


def poll_eval(client: Client, code: str, want, timeout_s: float = 10.0):
    """Повторяет eval, пока значение не станет `want` (или не истечёт срок)."""
    deadline = time.monotonic() + timeout_s
    value = None
    while time.monotonic() < deadline:
        try:
            value = eval_value(client, code)
        except Exception:  # noqa: BLE001
            value = None
        if value == want:
            return value
        time.sleep(0.25)
    return value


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
    return flatten([tree])


def find_node(client: Client, needle: str) -> dict | None:
    hits = [n for n in chrome_nodes(client) if needle in (n.get("name") or "")]
    buttons = [n for n in hits if n.get("role") == "button"]
    if buttons:
        return min(buttons, key=lambda n: len(n.get("name") or ""))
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
        raise RuntimeError(f"у узла {node.get('name')!r} нет геометрии — клик некуда целит")
    x = bounds["x"] + bounds["width"] / 2 - offset[0]
    y = bounds["y"] + bounds["height"] / 2 - offset[1]
    client.call("click", {"target": {"point": {"x": x, "y": y}}})


def open_window(exe: Path, url: str, tmp: Path):
    mcp_port = free_port()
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


def tab_entries(client: Client) -> list[dict]:
    reply = client.call("list_tabs", {})
    return (reply.get("structuredContent") or reply).get("tabs") or []


def png_height(path: Path) -> int:
    """Высота из IHDR (байты 20..24) — без декодирования картинки."""
    data = path.read_bytes()
    if data[:8] != b"\x89PNG\r\n\x1a\n":
        return -1
    return int.from_bytes(data[20:24], "big")


def tts_processes() -> int:
    """Число живых процессов системного синтеза (наш PowerShell-хост SAPI)."""
    out = subprocess.run(
        [
            "powershell",
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            # Строка-образец собрана склейкой, чтобы этот же процесс не посчитал себя.
            "@(Get-CimInstance Win32_Process -Filter \"Name='powershell.exe'\" | "
            "Where-Object { $_.CommandLine -like ('*Speech'+'Synthesizer*') }).Count",
        ],
        capture_output=True,
        text=True,
        timeout=30,
    )
    try:
        return int(out.stdout.strip().splitlines()[-1])
    except (ValueError, IndexError):
        return -1


def run(exe: Path, url: str, checks: list, tmp: Path) -> None:
    shots_dir = exe.parent / "data" / "screenshots"
    before = {p.name for p in shots_dir.glob("*.png")} if shots_dir.exists() else set()
    proc, stderr_log, port = open_window(exe, url, tmp)
    try:
        client = Client(port, stderr_log)
        client.call("wait", {"condition": "document_ready", "timeout_ms": 20000})
        time.sleep(1.0)
        offset = page_offset(stderr_log)

        buttons = {}
        for label in ("Режим чтения", "Читать вслух", "Снимок страницы"):
            node = find_node(client, label)
            buttons[label] = node
            checks.append((
                f"в линзе есть кнопка «{label}» с геометрией",
                bool(node and node.get("role") == "button" and node.get("bounds")),
            ))

        # ── 1. Режим чтения ──────────────────────────────────────────────────
        if buttons["Режим чтения"] and buttons["Режим чтения"].get("bounds"):
            click_node(client, buttons["Режим чтения"], offset)
            # Клик запускает reload() — оценка не должна обгонять коммит нового документа.
            time.sleep(1.5)
            shown = poll_eval(client, "!!document.querySelector('.reader-container')", True, 10.0)
            checks.append(("«☰» показывает статью читалки (.reader-container)", shown is True))
            checks.append((
                "в читалке нет обвязки сайта и есть статья",
                eval_value(client, "document.body.textContent.indexOf('Навигация сайта') < 0"
                                   " && document.body.textContent.indexOf('Первый абзац статьи') >= 0") is True,
            ))
            click_node(client, buttons["Режим чтения"], offset)
            time.sleep(1.5)
            back = poll_eval(
                client,
                "!document.querySelector('.reader-container')"
                " && document.body.textContent.indexOf('Навигация сайта') >= 0",
                True, 10.0,
            )
            checks.append(("повторный клик возвращает страницу сайта", back is True))
        else:
            checks.append(("у «☰» есть геометрия для клика", False))
            return

        # ── 2. Чтение вслух ──────────────────────────────────────────────────
        if buttons["Читать вслух"] and buttons["Читать вслух"].get("bounds"):
            click_node(client, buttons["Читать вслух"], offset)
            time.sleep(0.7)
            speaking = poll_eval(client, "speechSynthesis.speaking", True, 5.0)
            checks.append(("«♪» запускает синтез (speechSynthesis.speaking)", speaking is True))
            alive = 0
            deadline = time.monotonic() + 10.0
            while time.monotonic() < deadline:
                alive = tts_processes()
                if alive >= 1:
                    break
                time.sleep(0.5)
            checks.append((f"звук идёт в отдельном процессе синтеза (процессов {alive})", alive >= 1))
            click_node(client, buttons["Читать вслух"], offset)
            time.sleep(0.7)
            stopped = poll_eval(client, "speechSynthesis.speaking", False, 5.0)
            checks.append(("повторный клик обрывает чтение (speaking=false)", stopped is False))
            left = 1
            deadline = time.monotonic() + 10.0
            while time.monotonic() < deadline:
                left = tts_processes()
                if left == 0:
                    break
                time.sleep(0.5)
            checks.append((f"процесс синтеза убит (осталось {left})", left == 0))
        else:
            checks.append(("у «♪» есть геометрия для клика", False))

        # ── 3. Снимок всей страницы ──────────────────────────────────────────
        if buttons["Снимок страницы"] and buttons["Снимок страницы"].get("bounds"):
            viewport_h = eval_value(client, "innerHeight")
            click_node(client, buttons["Снимок страницы"], offset)
            shot = None
            deadline = time.monotonic() + 15.0
            while time.monotonic() < deadline:
                fresh = [p for p in shots_dir.glob("*.png") if p.name not in before]
                if fresh:
                    shot = max(fresh, key=lambda p: p.stat().st_mtime)
                    break
                time.sleep(0.3)
            checks.append((f"«📷» сохранил PNG в data/screenshots ({shot.name if shot else 'нет'})",
                           shot is not None))
            if shot:
                h = png_height(shot)
                checks.append((
                    f"снимок — вся страница (высота {h} при вьюпорте {viewport_h})",
                    isinstance(viewport_h, (int, float)) and h > int(viewport_h) + 500,
                ))
            viewer = poll_eval(client, "document.title", "Снимок страницы", 10.0)
            checks.append((f"снимок открыт в новой вкладке (title {viewer!r})",
                           viewer == "Снимок страницы"))
            img = eval_value(
                client,
                "(function(){var i=document.querySelector('img');"
                " return i ? (i.getAttribute('src')||'').slice(0, 22) : '';})()",
            )
            checks.append((f"во вкладке-просмотре картинка из data-URL ({img!r})",
                           img == "data:image/png;base64,"))
        else:
            checks.append(("у «📷» есть геометрия для клика", False))

        client.close()
    except Exception as e:  # noqa: BLE001
        checks.append((f"проба не упала исключением ({e!r})", False))
        print("  stderr log:", stderr_log)
    finally:
        stop(proc)
        time.sleep(0.5)


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--binary", default=str(REPO / "target" / "dev-release" / "lumen.exe"))
    args = parser.parse_args()
    exe = Path(args.binary)
    if not exe.exists():
        print(f"FAIL: binary not found: {exe} (cargo build --profile dev-release -p lumen-shell)")
        return 2

    server = start_server()
    url = f"http://127.0.0.1:{server.server_address[1]}{PATH}"
    checks: list[tuple[str, bool]] = []
    tmp = Path(tempfile.mkdtemp(prefix="prism14-"))
    try:
        run(exe, url, checks, tmp)
    finally:
        server.shutdown()

    failed = [c for c in checks if not c[1]]
    for text, ok in checks:
        print(("  ok   " if ok else "  FAIL ") + text)
    print(f"\n{len(checks) - len(failed)}/{len(checks)} проверок прошло")
    if failed:
        print("ПРОВАЛ")
        return 1
    print("УСПЕХ")
    return 0


if __name__ == "__main__":
    sys.exit(main())
