#!/usr/bin/env python3
"""MCP-STD-S8: прогон official conformance suite против живого окна Lumen.

Что делает:
  1. Поднимает `lumen.exe --mcp-http-port <port> about:blank`, читает из
     stderr токен Bearer и одноразовый trust-код (`[mcp-http] trust:`).
  2. Поднимает локальный reverse-proxy на 127.0.0.1, который добавляет
     `Authorization: Bearer <token>` и `X-Lumen-Trust: <trust>` к каждому
     запросу — у `npx @modelcontextprotocol/conformance` нет способа
     передать заголовки, а сервер без них отвечает 401/403.
  3. Отвечает «Разрешить» на chrome-диалоги согласия (MCP-STD-S7): окно —
     тестовый экземпляр, запущенный этим скриптом; маркеры `[consent] …`
     в stderr запускают SendInput Enter, но только когда форграунд —
     окно Lumen (чужое окно не трогаем).
  4. Гоняет `npx @modelcontextprotocol/conformance server --spec-version
     <revision>` и печатает итог; код выхода — код suite.

Использование:
  python scripts/mcp_conformance.py [--exe <lumen.exe>] [--spec 2026-07-28]
      [--baseline scripts/mcp_conformance_baseline.yml] [--scenario NAME]

Базовый файл expected-failures — YAML формата conformance suite:
  server:
    - <scenario>            # весь сценарий
    - <scenario>:<check-id> # один чек
Разрешены только сценарии функций, которых у Lumen нет (prompts, MRTR,
tasks, OAuth) — см. «паспорт» в docs/how-to-work/automation.md §MCP.
"""
from __future__ import annotations

import argparse
import ctypes
import http.client
import json
import http.server
import os
import re
import shutil
import socket
import subprocess
import sys
import threading
import time
from pathlib import Path

sys.stdout.reconfigure(encoding="utf-8", errors="replace")
sys.stderr.reconfigure(encoding="utf-8", errors="replace")

REPO = Path(__file__).resolve().parent.parent
# 0.1.x знает ревизии только до 2025-11-25; 2026-07-28 появилась в
# 0.2.0-alpha.12 (2026-10-01) — стабильной версии с ней пока нет.
CONFORMANCE_PKG = "@modelcontextprotocol/conformance@0.2.0-alpha.12"
DEFAULT_SPEC = "2026-07-28"
DEFAULT_BASELINE = REPO / "scripts" / "mcp_conformance_baseline.yml"


def find_exe(cli_exe: str | None) -> Path:
    """--exe > $LUMEN_EXE > target/{dev-release,release,debug} (как perf_audit)."""
    candidates = []
    if cli_exe:
        candidates.append(Path(cli_exe))
    if os.environ.get("LUMEN_EXE"):
        candidates.append(Path(os.environ["LUMEN_EXE"]))
    for root in (REPO, REPO.parent.parent.parent):
        for profile in ("dev-release", "release", "debug"):
            for name in ("lumen.exe", "lumen"):
                candidates.append(root / "target" / profile / name)
    for c in candidates:
        if c.is_file():
            return c
    sys.exit(
        "lumen.exe не найден. Соберите: cargo build -p lumen-shell --profile dev-release\n"
        "или укажите --exe / $LUMEN_EXE.\nПроверены: "
        + ", ".join(str(c) for c in candidates)
    )


def free_port() -> int:
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


# ---------------------------------------------------------------- window --


class LumenWindow:
    """`lumen.exe --mcp-http-port` + читатель stderr (токен, trust, consent).

    `on_line` вызывается для каждой строки stderr — туда подписывается
    ConsentAnswerer.
    """

    def __init__(self, exe: Path, port: int, on_line=None) -> None:
        self.exe = exe
        self.port = port
        self.token: str | None = None
        self.trust: str | None = None
        self._on_line = on_line
        self.proc = subprocess.Popen(
            [str(exe), "--mcp-http-port", str(port), "about:blank"],
            stdout=subprocess.DEVNULL,
            stderr=subprocess.PIPE,
            text=True,
            encoding="utf-8",
            errors="replace",
        )
        self._stderr_thread = threading.Thread(target=self._read_stderr, daemon=True)
        self._stderr_thread.start()

    def _read_stderr(self) -> None:
        assert self.proc.stderr is not None
        for line in self.proc.stderr:
            line = line.rstrip("\n")
            print(f"[lumen] {line}", flush=True)
            # Токен не печатается — он постоянный, лежит в
            # <exe_dir>/data/mcp-http.json (MCP-STD-S6).
            m = re.search(r"\[mcp-http\] trust:\s*(\S+)", line)
            if m:
                self.trust = m.group(1)
            if self._on_line:
                self._on_line(line)

    def _read_token_file(self) -> str | None:
        path = self.exe.parent / "data" / "mcp-http.json"
        try:
            return json.loads(path.read_text(encoding="utf-8")).get("token")
        except (OSError, ValueError):
            return None

    def wait_credentials(self, timeout: float = 30.0) -> None:
        deadline = time.time() + timeout
        while time.time() < deadline:
            self.token = self._read_token_file() or self.token
            if self.token and self.trust:
                return
            if self.proc.poll() is not None:
                sys.exit(f"lumen завершился до печати токена/trust (code={self.proc.returncode})")
            time.sleep(0.05)
        sys.exit("lumen не поднял --mcp-http-port (token/trust) за 30 с")

    def kill(self) -> None:
        if self.proc.poll() is None:
            self.proc.terminate()
            try:
                self.proc.wait(timeout=5)
            except subprocess.TimeoutExpired:
                self.proc.kill()


# ------------------------------------------------------------- proxy ------

HOP_BY_HOP = {
    "connection",
    "keep-alive",
    "proxy-authenticate",
    "proxy-authorization",
    "te",
    "trailers",
    "transfer-encoding",
    "upgrade",
    "content-length",
}


class AuthProxy(http.server.BaseHTTPRequestHandler):
    """HTTP/1.1 reverse-proxy: добавляет Bearer + X-Lumen-Trust, стримит тело.

    Ответ отдаём close-delimited (`Connection: close`, без Content-Length):
    SSE-потоки GET /mcp так прокачиваются без буферизации. Одноразовый
    trust-код сгорает на первом запросе — дальше работают одобренные
    сессии/clientInfo, заголовок продолжаем слать безвредно.
    """

    upstream: tuple[str, int]
    token: str
    trust: str
    protocol_version = "HTTP/1.1"

    def log_message(self, fmt: str, *args) -> None:
        pass

    def _relay(self) -> None:
        length = int(self.headers.get("Content-Length") or 0)
        body = self.rfile.read(length) if length else None

        conn = http.client.HTTPConnection(*self.upstream, timeout=120)
        headers = {
            k: v
            for k, v in self.headers.items()
            if k.lower() not in HOP_BY_HOP and k.lower() != "host"
        }
        headers["Host"] = f"{self.upstream[0]}:{self.upstream[1]}"
        headers["Authorization"] = f"Bearer {self.token}"
        headers["X-Lumen-Trust"] = self.trust
        conn.request(self.command, self.path, body=body, headers=headers)
        resp = conn.getresponse()

        self.send_response(resp.status, resp.reason)
        for k, v in resp.getheaders():
            if k.lower() not in HOP_BY_HOP:
                self.send_header(k, v)
        self.send_header("Connection", "close")
        self.end_headers()
        self.close_connection = True

        while True:
            chunk = resp.read1(65536)
            if not chunk:
                break
            try:
                self.wfile.write(chunk)
                self.wfile.flush()
            except (BrokenPipeError, ConnectionResetError):
                break
        conn.close()

    do_GET = _relay
    do_POST = _relay
    do_DELETE = _relay


class Proxy(http.server.ThreadingHTTPServer):
    daemon_threads = True

    def __init__(self, upstream: tuple[str, int], token: str, trust: str) -> None:
        super().__init__(("127.0.0.1", 0), AuthProxy)
        AuthProxy.upstream = upstream
        AuthProxy.token = token
        AuthProxy.trust = trust

    @property
    def port(self) -> int:
        return self.server_address[1]


# ------------------------------------------------------- consent answer ---


class ConsentAnswerer(threading.Thread):
    """Нажимает Enter в окне Lumen на каждый `[consent] запрос` из stderr.

    Enter — «Разрешить» (`handle_consent_dialog_key`). Windows: SendInput,
    но только когда форграунд — окно lumen.exe (чужое окно не трогаем).
    Linux (CI под xvfb): `xdotool windowactivate` + `key Return`.
    Повтор ~раз в 2 с, пока нет `[consent] ответ`.
    """

    def __init__(self, pid: int) -> None:
        super().__init__(daemon=True)
        self.pid = pid
        self._pending: dict[int, tuple[float, float]] = {}  # id -> (since, last_press)
        self._stop = threading.Event()
        self._xdotool_ok: bool | None = None
        # Окно появляется не мгновенно после Popen — ищем в run().
        self.hwnd: int | None = None

    def feed(self, line: str) -> None:
        m = re.search(r"\[consent\] запрос id=(\d+)", line)
        if m:
            self._pending[int(m.group(1))] = (time.time(), 0.0)
        m = re.search(r"\[consent\] ответ id=(\d+)", line)
        if m:
            self._pending.pop(int(m.group(1)), None)

    def stop(self) -> None:
        self._stop.set()

    def _find(self):
        return self._find_window_x() if os.name != "nt" else self._find_window()

    def run(self) -> None:
        user32 = ctypes.windll.user32 if os.name == "nt" else None
        warned = False
        while not self._stop.is_set():
            if self.hwnd is None:
                self.hwnd = self._find()
                if self.hwnd is None:
                    time.sleep(0.5)
                    continue
                print("[consent] окно Lumen найдено", flush=True)
            now = time.time()
            for rid, (since, last) in list(self._pending.items()):
                # Диалог отрисовывается кадром — первая попытка не раньше
                # ~0.7 с после запроса; дальше повтор раз в ~2 с.
                if last == 0.0 and now - since < 0.7:
                    continue
                if last != 0.0 and now - last < 2.0:
                    continue
                if self._press(user32):
                    self._pending[rid] = (since, now)
                elif not warned:
                    warned = True
                    print("[consent] не удалось нажать Enter в окне Lumen", flush=True)
            time.sleep(0.25)

    # -- платформенные операции --------------------------------------

    WM_KEYDOWN = 0x0100
    WM_KEYUP = 0x0102
    VK_RETURN = 0x0D
    SCAN_RETURN = 0x1C

    def _press(self, user32) -> bool:
        """Один Enter в окно Lumen; False — нет окна/инструмента.

        Windows: `PostMessageW` напрямую в очередь окна — фокус и
        SetForegroundWindow не нужны (диалог — chrome главного окна,
        а поднимать чужое foreground-приложение скрипт не должен).
        Linux (CI под xvfb): `xdotool windowactivate` + `key Return`.
        """
        if os.name == "nt":
            if self.hwnd is None:
                return False
            lparam_down = 1 | (self.SCAN_RETURN << 16)
            lparam_up = lparam_down | (1 << 30) | (1 << 31)
            user32.PostMessageW(self.hwnd, self.WM_KEYDOWN, self.VK_RETURN, lparam_down)
            time.sleep(0.05)
            user32.PostMessageW(self.hwnd, self.WM_KEYUP, self.VK_RETURN, lparam_up)
            return True
        return self._press_x()

    def _xdotool(self) -> bool:
        if self._xdotool_ok is None:
            self._xdotool_ok = shutil.which("xdotool") is not None
            if not self._xdotool_ok:
                print("[consent] xdotool не найден — диалоги не отвечаются", flush=True)
        return self._xdotool_ok

    def _find_window_x(self):
        """X11: id окна процесса через `xdotool search --pid`."""
        if not self._xdotool():
            return None
        out = subprocess.run(
            ["xdotool", "search", "--pid", str(self.pid)],
            capture_output=True, text=True,
        )
        ids = [l for l in out.stdout.split() if l.strip()]
        return ids[-1] if ids else None

    def _press_x(self) -> bool:
        if not self._xdotool():
            return False
        act = subprocess.run(
            ["xdotool", "windowactivate", "--sync", self.hwnd],
            capture_output=True,
        )
        if act.returncode != 0:
            return False
        key = subprocess.run(["xdotool", "key", "Return"], capture_output=True)
        return key.returncode == 0

    def _find_window(self):
        """Главное окно процесса: видимое, с заголовком, максимальной площади.

        Служебные окна (16x16 без заголовка) отсекаем — их hwnd не
        кликабелен; диалог согласия живёт в главном окне chrome.
        """
        user32 = ctypes.windll.user32
        found: list[tuple[int, int, int]] = []  # (hwnd, area, has_title)

        class RECT(ctypes.Structure):
            _fields_ = [("l", ctypes.c_long), ("t", ctypes.c_long),
                        ("r", ctypes.c_long), ("b", ctypes.c_long)]

        @ctypes.WINFUNCTYPE(ctypes.c_bool, ctypes.c_void_p, ctypes.c_void_p)
        def cb(hwnd, _):
            wpid = ctypes.c_ulong()
            user32.GetWindowThreadProcessId(hwnd, ctypes.byref(wpid))
            if wpid.value != self.pid or not user32.IsWindowVisible(hwnd):
                return True
            buf = ctypes.create_unicode_buffer(512)
            user32.GetWindowTextW(hwnd, buf, 512)
            rc = RECT()
            user32.GetWindowRect(hwnd, ctypes.byref(rc))
            area = max(0, rc.r - rc.l) * max(0, rc.b - rc.t)
            found.append((hwnd, area, 1 if buf.value else 0))
            return True

        user32.EnumWindows(cb, 0)
        titled = [w for w in found if w[2]]
        return max(titled, key=lambda w: w[1])[0] if titled else None


# ---------------------------------------------------------------- main ---


def run_conformance(url: str, spec: str, baseline: str | None,
                    scenario: str | None, out_dir: Path) -> int:
    npx = shutil.which("npx.cmd") or shutil.which("npx")
    if not npx:
        sys.exit("npx не найден — нужен Node.js (https://nodejs.org)")
    cmd = [
        npx, "--yes", CONFORMANCE_PKG, "server",
        "--url", url,
        "--spec-version", spec,
        "--output-dir", str(out_dir),
    ]
    if scenario:
        cmd += ["--scenario", scenario]
    if baseline and Path(baseline).is_file():
        cmd += ["--expected-failures", baseline]
        print(f"[i] baseline: {baseline}")
    else:
        print("[i] baseline: нет — ожидаются все падения")
    print(f"[i] $ {' '.join(cmd)}", flush=True)
    out_dir.mkdir(parents=True, exist_ok=True)
    proc = subprocess.run(cmd, cwd=REPO)
    return proc.returncode


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--exe", help="путь к lumen.exe (иначе $LUMEN_EXE / target/*)")
    ap.add_argument("--spec", default=DEFAULT_SPEC, help="ревизия спецификации")
    ap.add_argument("--baseline", default=str(DEFAULT_BASELINE),
                    help="YAML expected-failures (несуществующий — без baseline)")
    ap.add_argument("--output-dir", default=str(REPO / ".tmp" / "mcp-conformance"),
                    help="куда suite пишет results/")
    ap.add_argument("--scenario", help="один сценарий вместо всего набора")
    ap.add_argument("--keep-server", action="store_true",
                    help="не убивать окно/прокси после прогона (отладка)")
    args = ap.parse_args()

    exe = find_exe(args.exe)
    http_port, proxy = free_port(), None
    print(f"[i] lumen: {exe}")

    answerer_box: list[ConsentAnswerer] = []

    def on_stderr_line(line: str) -> None:
        for a in answerer_box:
            a.feed(line)

    window = LumenWindow(exe, http_port, on_line=on_stderr_line)
    answerer = ConsentAnswerer(window.proc.pid)
    answerer.start()
    answerer_box.append(answerer)

    try:
        window.wait_credentials()
        print(f"[i] token={window.token} trust={window.trust}")

        proxy = Proxy(("127.0.0.1", http_port), window.token, window.trust)
        threading.Thread(target=proxy.serve_forever, daemon=True).start()
        url = f"http://127.0.0.1:{proxy.port}/mcp"
        print(f"[i] conformance → {url}")

        rc = run_conformance(url, args.spec, args.baseline, args.scenario,
                             Path(args.output_dir))
        return rc
    finally:
        answerer.stop()
        if proxy is not None:
            proxy.shutdown()
        if not args.keep_server:
            window.kill()
        else:
            print(f"[i] окно оставлено: pid={window.proc.pid}, порт {http_port}")


if __name__ == "__main__":
    raise SystemExit(main())
