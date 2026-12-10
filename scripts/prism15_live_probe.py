"""Живая проба PRISM-15: панель «Знания» в скине «Призма».

Поднимает локальный сайт из двух страниц, открывает живое окно с
`--mcp-live-port --maximized` (`LUMEN_NO_ADBLOCK=1`) и проверяет:

1. «✦» в верхней линии — кнопка с геометрией; клик открывает панель: четыре
   раздела (заметки / читать позже / закладки / история) со счётчиками;
2. выделение на странице + «Заметка к фрагменту» → заметка сохранена с адресом
   страницы, счётчик «Заметки» стал 1, текст попал строкой списка;
3. после перехода на другую страницу клик по строке заметки открывает её адрес;
4. «Экспорт заметок» кладёт Markdown в буфер обмена (читаем его системно);
5. снимок открытой панели сохраняется рядом для глаза человека.

Запуск: `python scripts/prism15_live_probe.py [--binary PATH]`
"""

from __future__ import annotations

import argparse
import base64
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
MARKER_A = "prism15-page-a"
MARKER_B = "prism15-page-b"
QUOTE = "Первый абзац для заметки"

PAGES = {
    PAGE_A: f"""<!doctype html><html lang="ru"><head><meta charset="utf-8">
<title>{MARKER_A}</title></head><body>
<h1>Страница A</h1>
<article><p>{QUOTE} — здесь достаточно текста, чтобы выделение было видно.</p>
<p>Второй абзац.</p></article>
</body></html>""",
    PAGE_B: f"""<!doctype html><html lang="ru"><head><meta charset="utf-8">
<title>{MARKER_B}</title></head><body><h1>Страница B</h1></body></html>""",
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


def eval_value(client: Client, code: str):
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


def node_named(client: Client, needle: str, role: str | None = None, prefix: bool = False) -> dict | None:
    def matches(name: str) -> bool:
        return name.startswith(needle) if prefix else needle in name

    hits = [n for n in chrome_nodes(client) if matches(n.get("name") or "")]
    if role:
        hits = [n for n in hits if n.get("role") == role]
    # Строка списка — это div с геометрией и вложенный текстовый лист без неё:
    # для клика годится только первый. Контейнеры (`#contentArea`, документ)
    # склеивают имена всех детей и потому тоже содержат искомое — по имени
    # с начала (`prefix`) они отсекаются.
    positioned = [n for n in hits if n.get("bounds")]
    hits = positioned or hits
    return min(hits, key=lambda n: len(n.get("name") or "")) if hits else None


def wait_named(
    client: Client,
    needle: str,
    role: str | None = None,
    timeout_s: float = 8.0,
    prefix: bool = False,
) -> dict | None:
    deadline = time.monotonic() + timeout_s
    node = None
    while time.monotonic() < deadline:
        node = node_named(client, needle, role, prefix)
        if node:
            return node
        time.sleep(0.25)
    return node


def knowledge_open(client: Client) -> bool:
    """Панель открыта, только если её шапка реально лежит в раскладке: скрытые
    виды тоже попадают в a11y-дерево, но без геометрии."""
    node = node_named(client, "Заметки (", prefix=True)
    return bool(node and node.get("bounds"))


def ensure_knowledge_open(client: Client, offset: tuple[float, float]) -> None:
    if knowledge_open(client):
        return
    btn = wait_named(client, "Знания", "button")
    if not (btn and btn.get("bounds")):
        raise RuntimeError("кнопки «Знания» нет — панель не открыть")
    click_node(client, btn, offset)
    for _ in range(20):
        if knowledge_open(client):
            return
        time.sleep(0.25)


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
        raise RuntimeError(f"у узла {node.get('name')!r} нет геометрии — клик некуда целить")
    x = bounds["x"] + bounds["width"] / 2 - offset[0]
    y = bounds["y"] + bounds["height"] / 2 - offset[1]
    client.call("click", {"target": {"point": {"x": x, "y": y}}})


def save_screenshot(client: Client, path: Path) -> None:
    result = client.call("take_screenshot", {})
    for item in result.get("content") or []:
        if item.get("type") == "image" and item.get("data"):
            path.write_bytes(base64.b64decode(item["data"]))
            return
    raise RuntimeError("take_screenshot вернул без картинки")


def clipboard_text() -> str:
    out = subprocess.run(
        [
            "powershell", "-NoProfile", "-NonInteractive", "-Command",
            "[Console]::OutputEncoding=[Text.Encoding]::UTF8; Get-Clipboard -Raw",
        ],
        capture_output=True,
        timeout=30,
    )
    return out.stdout.decode("utf-8", errors="replace")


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


def run(exe: Path, base: str, checks: list, tmp: Path, shot_dir: Path) -> None:
    # Буфер может держать старое — экспорт обязан его заменить.
    subprocess.run(
        ["powershell", "-NoProfile", "-NonInteractive", "-Command", "Set-Clipboard -Value ''"],
        capture_output=True,
        timeout=30,
    )
    proc, stderr_log, port = open_window(exe, base + PAGE_A, tmp)
    try:
        client = Client(port, stderr_log)
        client.call("wait", {"condition": "document_ready", "timeout_ms": 20000})
        time.sleep(1.0)
        offset = page_offset(stderr_log)

        # ── 1. Кнопка «✦» и четыре раздела ──────────────────────────────────
        know_btn = wait_named(client, "Знания", "button")
        checks.append(("в верхней линии есть кнопка «Знания» с геометрией",
                       bool(know_btn and know_btn.get("bounds"))))
        if not (know_btn and know_btn.get("bounds")):
            return

        click_node(client, know_btn, offset)
        headers = {}
        for label in ("Заметки (", "Читать позже (", "Закладки (", "История ("):
            headers[label] = wait_named(client, label, timeout_s=5.0, prefix=True)
            checks.append((f"раздел «{label.rstrip(' (')}» читается из своего хранилища",
                           bool(headers[label] and headers[label].get("bounds"))))
        save_screenshot(client, shot_dir / "knowledge-open.png")

        # ── 2. Заметка к фрагменту ──────────────────────────────────────────
        selected = eval_value(
            client,
            "(function(){var p=document.querySelector('article p');"
            "var r=document.createRange();r.selectNodeContents(p);"
            "var s=window.getSelection();s.removeAllRanges();s.addRange(r);"
            "return String(s).slice(0,30);})()",
        )
        checks.append((f"на странице выделен фрагмент ({selected!r})",
                       isinstance(selected, str) and selected.startswith(QUOTE)))
        note_btn = wait_named(client, "Заметка к фрагменту", "button")
        checks.append(("в шапке панели есть кнопка «Заметка к фрагменту»",
                       bool(note_btn and note_btn.get("bounds"))))
        if note_btn and note_btn.get("bounds"):
            click_node(client, note_btn, offset)
            one = wait_named(client, "Заметки (1)", timeout_s=8.0)
            checks.append(("заметка сохранилась — счётчик «Заметки (1)»", bool(one)))
            row = wait_named(client, QUOTE, timeout_s=5.0, prefix=True)
            checks.append(("строка заметки — с выделенным текстом", bool(row)))
            save_screenshot(client, shot_dir / "knowledge-note.png")

            # ── 3. Строка открывает адрес (уже с другой страницы) ───────────
            client.call("navigate", {"url": base + PAGE_B})
            client.call("wait", {"condition": "document_ready", "timeout_ms": 20000})
            time.sleep(0.7)
            checks.append(("переход на страницу B", eval_value(client, "document.title") == MARKER_B))
            ensure_knowledge_open(client, offset)
            note_row = wait_named(client, QUOTE, timeout_s=8.0, prefix=True)
            checks.append(("панель пережила навигацию и показывает строку заметки",
                           bool(note_row and note_row.get("bounds"))))
            if note_row and note_row.get("bounds"):
                click_node(client, note_row, offset)
                back = poll_eval(client, "document.title", MARKER_A, 15.0)
                checks.append((f"клик по строке открыл адрес заметки (title {back!r})",
                               back == MARKER_A))

            # ── 4. Экспорт в Markdown ───────────────────────────────────────
            ensure_knowledge_open(client, offset)
            export_btn = wait_named(client, "Экспорт заметок", "button")
            checks.append(("в шапке панели есть кнопка «Экспорт заметок»",
                           bool(export_btn and export_btn.get("bounds"))))
            if export_btn and export_btn.get("bounds"):
                click_node(client, export_btn, offset)
                time.sleep(0.7)
                clip = clipboard_text()
                has_head = "# Заметки Lumen" in clip
                has_url = (base + PAGE_A) in clip
                has_quote = QUOTE in clip
                checks.append(("в буфере Markdown с заголовком", has_head))
                checks.append(("в Markdown есть адрес страницы", has_url))
                checks.append(("в Markdown есть выделенный текст", has_quote))
                (shot_dir / "clipboard.md").write_text(clip, encoding="utf-8")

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
    parser.add_argument("--shot-dir", default=str(REPO / ".tmp" / "prism15"))
    args = parser.parse_args()
    exe = Path(args.binary)
    if not exe.exists():
        print(f"FAIL: binary not found: {exe} (cargo build --profile dev-release -p lumen-shell)")
        return 2

    shot_dir = Path(args.shot_dir)
    shot_dir.mkdir(parents=True, exist_ok=True)
    server = start_server()
    base = f"http://127.0.0.1:{server.server_address[1]}"
    checks: list[tuple[str, bool]] = []
    tmp = Path(tempfile.mkdtemp(prefix="prism15-"))
    try:
        run(exe, base, checks, tmp, shot_dir)
    finally:
        server.shutdown()

    failed = [c for c in checks if not c[1]]
    for text, ok in checks:
        print(("  ok   " if ok else "  FAIL ") + text)
    print(f"\n{len(checks) - len(failed)}/{len(checks)} проверок прошло")
    print(f"снимки: {shot_dir}")
    if failed:
        print("ПРОВАЛ")
        return 1
    print("УСПЕХ")
    return 0


if __name__ == "__main__":
    sys.exit(main())
