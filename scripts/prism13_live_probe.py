"""Живая проба PRISM-13: вес страницы в линзе «Призмы» и карточка действий.

Поднимает локальную «тяжёлую» страницу (1.5 МБ тела и блокирующий скрипт на
650 мс), открывает живое окно с `--mcp-live-port --maximized`
(`LUMEN_NO_ADBLOCK=1`) и проверяет:

1. в кнопке «⚖» стоит вес текущей загрузки и пометка «тяж.»;
2. журнал сети отдаёт размеры ответов (`size_bytes`), а не нули;
3. клик по «⚖» открывает карточку, кнопки карточки получают геометрию;
4. «Усыпить вкладку» уводит страницу в снимок на диск, а выбор вкладки
   восстанавливает её;
5. «Перезагрузить без кэша» идёт мимо HTTP-кэша: сервер получает второй
   запрос (обычная загрузка уже лежит в кэше с `max-age`).

Запуск: `python scripts/prism13_live_probe.py [--binary PATH]`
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

MARKER = "prism13-heavy"
HEAVY_PATH = "/heavy.html"
# 1.5 МБ балласта в комментарии: вес меряется по телу ответа, а DOM остаётся
# маленьким — страница должна быть «тяжёлой» скачиванием, не раскладкой.
BALLAST = "x" * 1_500_000
PAGE = f"""<!doctype html><html><head><title>{MARKER}</title></head><body>
<h1>PRISM-13</h1><!--{BALLAST}-->
<script>
  var t0 = Date.now(), spin = 0;
  while (Date.now() - t0 < 650) {{ spin += 1; }}
</script>
</body></html>"""


class Counter:
    """Число запросов к самой странице (favicon и прочее не считаем)."""

    def __init__(self) -> None:
        self.value = 0
        self.lock = threading.Lock()

    def bump(self) -> None:
        with self.lock:
            self.value += 1

    def get(self) -> int:
        with self.lock:
            return self.value


def start_server(counter: Counter) -> socketserver.ThreadingTCPServer:
    page = PAGE.encode()

    class Handler(http.server.BaseHTTPRequestHandler):
        def do_GET(self) -> None:  # noqa: N802
            if self.path == HEAVY_PATH:
                counter.bump()
            self.send_response(200)
            self.send_header("Content-Type", "text/html; charset=utf-8")
            # Кэшируемая загрузка: обычная перезагрузка обязана не дойти до
            # сервера, «без кэша» — обязана дойти.
            self.send_header("Cache-Control", "max-age=3600")
            self.send_header("Content-Length", str(len(page)))
            self.end_headers()
            if self.path == HEAVY_PATH:
                self.wfile.write(page)

        def log_message(self, *a) -> None:
            pass

    port = free_port()
    server = socketserver.ThreadingTCPServer(("127.0.0.1", port), Handler)
    server.daemon_threads = True
    threading.Thread(target=server.serve_forever, daemon=True).start()
    return server


def read_json(client: Client, uri: str):
    resp = client._raw_call("resources/read", {"uri": uri})
    contents = (resp.get("result") or {}).get("contents") or []
    return json.loads(contents[0]["text"]) if contents else None


def flatten(nodes: list) -> list[dict]:
    out = []
    for node in nodes:
        out.append(node)
        out.extend(flatten(node.get("children") or []))
    return out


def chrome_nodes(client: Client) -> list[dict]:
    return flatten([read_json(client, "resource://a11y_tree")])


def find_node(client: Client, needle: str) -> dict | None:
    """Node whose accessible name mentions `needle`; a `button` wins, because
    a container's computed name is the whole subtree text (it contains every
    label on the chrome document)."""
    hits = [n for n in chrome_nodes(client) if needle in (n.get("name") or "")]
    buttons = [n for n in hits if n.get("role") == "button"]
    if buttons:
        return min(buttons, key=lambda n: len(n.get("name") or ""))
    return min(hits, key=lambda n: len(n.get("name") or "")) if hits else None


def page_offset(stderr_log: Path) -> tuple[float, float]:
    """Origin of the content area in window CSS px, as the shell's own debug
    line reports it. Automation points are content-viewport relative, chrome
    a11y bounds are window relative — the difference is this origin."""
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


def wait_ready(client: Client, timeout_ms: int = 20000) -> None:
    client.call("wait", {"condition": "document_ready", "timeout_ms": timeout_ms})


def wait_title(client: Client, expected: str, timeout_s: float = 15.0) -> str:
    """Poll `document.title` until it equals `expected` (a navigation or a
    restore may still be running when `document_ready` answers)."""
    deadline = time.monotonic() + timeout_s
    title = None
    while time.monotonic() < deadline:
        try:
            title = eval_value(client, "document.title")
        except Exception:  # noqa: BLE001
            title = None
        if title == expected:
            return title
        time.sleep(0.3)
    return title if isinstance(title, str) else repr(title)


def open_window(exe: Path, url: str, tmp: Path):
    mcp_port = free_port()
    stderr_log = tmp / "lumen-stderr.log"
    # Скрипт печатает origin области страницы — без него клик по хрому не
    # перевести из координат окна в координаты, которых ждёт автоматизация.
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


def settle(client: Client, seconds: float = 1.2) -> None:
    """Дать финальному кадру дойти до модели хрома (вес и JS-этап)."""
    wait_ready(client)
    time.sleep(seconds)


def tab_entries(client: Client) -> list[dict]:
    reply = client.call("list_tabs", {})
    return (reply.get("structuredContent") or reply).get("tabs") or []


def run_sleep(exe: Path, url: str, checks: list) -> None:
    tmp = Path(tempfile.mkdtemp(prefix="prism13-sleep-"))
    proc, stderr_log, port = open_window(exe, url, tmp)
    try:
        client = Client(port, stderr_log)
        settle(client)
        offset = page_offset(stderr_log)

        btn = find_node(client, "⚖")
        name = (btn or {}).get("name") or ""
        checks.append((f"⚖ показывает вес и «тяж.» (получено {name!r})",
                       (btn or {}).get("role") == "button" and "⚖" in name
                       and "тяж." in name and "— КБ" not in name))

        log = read_json(client, "resource://network") or []
        sized = [e for e in log if e.get("size_bytes", 0) > 0]
        total = sum(e.get("size_bytes", 0) for e in sized)
        checks.append((f"журнал сети отдаёт размеры ответов (записей {len(sized)}, {total} Б)",
                       bool(sized) and total >= 1_400_000))

        if btn and btn.get("role") == "button" and btn.get("bounds"):
            click_node(client, btn, offset)
        else:
            checks.append(("у ⚖ есть геометрия для клика", False))
            return
        time.sleep(0.5)
        sleep_btn = find_node(client, "Усыпить вкладку")
        checks.append(("карточка веса открылась (у кнопки есть геометрия)",
                       bool(sleep_btn and sleep_btn.get("role") == "button" and sleep_btn.get("bounds"))))
        if not sleep_btn:
            return
        click_node(client, sleep_btn, offset)
        # Пустая вкладка вместо уснувшей: ждём, пока счёт вкладок вырастет и
        # активной станет about:blank (eval на пустой странице не нужен).
        deadline = time.monotonic() + 10.0
        entries: list[dict] = []
        while time.monotonic() < deadline:
            entries = tab_entries(client)
            if len(entries) >= 2 and any(
                t.get("active") and t.get("url") == "about:blank" for t in entries
            ):
                break
            time.sleep(0.3)
        blank_active = any(t.get("active") and t.get("url") == "about:blank" for t in entries)
        checks.append((f"усыплённая вкладка уступила пустой (вкладок {len(entries)})", blank_active))

        slept = [t for t in entries if HEAVY_PATH in (t.get("url") or "")]
        checks.append((f"уснувшая вкладка осталась в рейке ({len(entries)} вкладок)", bool(slept)))
        if not slept:
            return
        client.call("switch_tab", {"id": slept[0]["id"]})
        restored = wait_title(client, MARKER)
        checks.append((f"выбор вкладки восстановил страницу (title {restored!r})",
                       restored == MARKER))
        client.close()
    except Exception as e:  # noqa: BLE001
        checks.append((f"проба усыпления не упала исключением ({e!r})", False))
        print("  stderr log:", stderr_log)
    finally:
        stop(proc)
        time.sleep(0.5)


def run_reload(exe: Path, url: str, counter: Counter, checks: list) -> None:
    tmp = Path(tempfile.mkdtemp(prefix="prism13-reload-"))
    before = counter.get()
    proc, stderr_log, port = open_window(exe, url, tmp)
    try:
        client = Client(port, stderr_log)
        settle(client)
        offset = page_offset(stderr_log)
        checks.append((f"первая загрузка дошла до сервера (+{counter.get() - before})",
                       counter.get() - before == 1))

        btn = find_node(client, "⚖")
        if not btn or btn.get("role") != "button" or not btn.get("bounds"):
            checks.append(("у ⚖ есть геометрия для клика", False))
            return
        click_node(client, btn, offset)
        time.sleep(0.5)
        reload_btn = find_node(client, "Перезагрузить без кэша")
        checks.append(("кнопка «Перезагрузить без кэша» есть в открытой карточке",
                       bool(reload_btn and reload_btn.get("role") == "button" and reload_btn.get("bounds"))))
        if not reload_btn:
            return
        hits_before = counter.get()
        click_node(client, reload_btn, offset)
        # Навигация стартует не мгновенно: ждём и новый заголовок, и запрос к
        # серверу — только их пара доказывает перезагрузку мимо кэша.
        deadline = time.monotonic() + 20.0
        title = None
        while time.monotonic() < deadline:
            try:
                title = eval_value(client, "document.title")
            except Exception:  # noqa: BLE001
                title = None
            if title == MARKER and counter.get() > hits_before:
                break
            time.sleep(0.3)
        checks.append((f"страница перезагрузилась (title {title!r})", title == MARKER))
        checks.append((f"перезагрузка пошла мимо кэша (+{counter.get() - hits_before} запрос к серверу)",
                       counter.get() - hits_before == 1))
        log = read_json(client, "resource://network") or []
        # Запись о теле приходит после заголовков: даём журналу дойти до
        # завершённой записи, а не читаем гонку со стартом запроса.
        deadline = time.monotonic() + 10.0
        sized: list[dict] = []
        while time.monotonic() < deadline:
            log = read_json(client, "resource://network") or []
            sized = [e for e in log if e.get("size_bytes", 0) > 0]
            if sized:
                break
            time.sleep(0.3)
        checks.append((f"журнал новой загрузки снова с размерами (записей с размером {len(sized)})",
                       bool(sized)))
        client.close()
    except Exception as e:  # noqa: BLE001
        checks.append((f"проба перезагрузки не упала исключением ({e!r})", False))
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

    counter = Counter()
    server = start_server(counter)
    url = f"http://127.0.0.1:{server.server_address[1]}{HEAVY_PATH}"
    checks: list[tuple[str, bool]] = []
    try:
        run_sleep(exe, url, checks)
        run_reload(exe, url, counter, checks)
    finally:
        server.shutdown()

    failed = [c for c in checks if not c[1]]
    for name, ok in checks:
        print(f"{'PASS' if ok else 'FAIL'}: {name}")
    print(f"\n{len(checks) - len(failed)}/{len(checks)} PASS")
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())
