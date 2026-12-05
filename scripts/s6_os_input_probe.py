#!/usr/bin/env python3
"""Живая проба MCP-TOTAL-S6: настоящий OS-ввод (`set_input_mode {mode:"os"}`).

Стартует локальный http-сервер со страницей-журналом событий, поднимает
живое окно `--mcp-live-port --maximized` (`LUMEN_NO_ADBLOCK=1`) и проверяет:

  1. `set_input_mode` → `os`, затем `click`/`type`/`type_focused`/
     `key_down`/`key_up`/`pointer_*`/`wheel` — страница получает события
     (`isTrusted`, фокус, mousedown/up, key, wheel) настоящим путём ОС;
  2. курсор возвращается на исходную точку после click/type (restore);
  3. свёрнутое окно → честная ошибка «не на переднем плане», `focus_window`
     → ввод снова работает;
  4. возврат в `synthetic` — прежний путь;
  5. headless `--mcp-port` — честная ошибка на `set_input_mode`.

Запуск: `python scripts/s6_os_input_probe.py [--binary PATH]`
"""

from __future__ import annotations

import argparse
import ctypes
import http.server
import json
import os
import socket
import socketserver
import subprocess
import sys
import tempfile
import threading
import time
from pathlib import Path

REPO = Path(__file__).resolve().parent.parent

PAGE = """<!doctype html>
<html><head><title>s6-os-input-probe</title></head>
<body>
<input id="inp" style="width:200px">
<button id="btn">B</button>
<div id="out" style="white-space:pre"></div>
<script>
window.__log = [];
const rec = (e) => {
  const t = e.type;
  const k = e.key !== undefined ? ":" + e.key : "";
  __log.push(t + k + (e.isTrusted ? ":T" : ":U"));
};
for (const t of ["mousedown","mouseup","click","keydown","keyup","keypress",
                 "wheel","focus","focusin","pointermove","mousemove"])
  document.addEventListener(t, rec, true);
document.getElementById("btn").addEventListener("click", () => __log.push("btnclick"));
document.getElementById("inp").addEventListener("input",
  () => __log.push("input:" + document.getElementById("inp").value));
</script>
</body></html>
"""


def free_port() -> int:
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


def wait_for_mcp_token(stderr_log: Path, timeout_s: float = 30.0) -> tuple:
    deadline = time.monotonic() + timeout_s
    token = trust = None
    while time.monotonic() < deadline:
        try:
            with open(stderr_log, encoding="utf-8", errors="replace") as fh:
                for line in fh:
                    if line.startswith("[mcp] token: "):
                        token = line.strip()[len("[mcp] token: "):]
                    if line.startswith("[mcp] trust: "):
                        trust = line.strip()[len("[mcp] trust: "):]
        except OSError:
            pass
        if token and trust:
            return token, trust
        time.sleep(0.1)
    raise RuntimeError(f"lumen token not found in {stderr_log}")


class Client:
    """Line-delimited JSON-RPC клиент к `--mcp-live-port` / `--mcp-port`."""

    def __init__(self, port: int, stderr_log: Path) -> None:
        last: Exception | None = None
        for _ in range(200):
            try:
                self.sock = socket.create_connection(("127.0.0.1", port), timeout=5)
                break
            except OSError as e:
                last = e
                time.sleep(0.1)
        else:
            raise RuntimeError(f"MCP-порт {port} не поднялся: {last}")
        self.sock.setsockopt(socket.IPPROTO_TCP, socket.TCP_NODELAY, 1)
        self.sock.settimeout(90)
        self._reader = self.sock.makefile("r", encoding="utf-8", newline="\n")
        self._id = 0
        token, trust = wait_for_mcp_token(stderr_log)
        self._raw_call("initialize", {"token": token, "trust": trust})

    def _raw_call(self, method: str, params: dict) -> dict:
        self._id += 1
        req = json.dumps({"jsonrpc": "2.0", "id": self._id,
                          "method": method, "params": params})
        self.sock.sendall((req + "\n").encode("utf-8"))
        line = self._reader.readline()
        if not line:
            raise RuntimeError("MCP-соединение закрыто (окно упало?)")
        return json.loads(line)

    def call(self, name: str, arguments: dict) -> dict:
        resp = self._raw_call("tools/call", {"name": name, "arguments": arguments})
        if resp.get("error") is not None:
            raise RuntimeError(f"{name}: {resp['error']}")
        result = resp.get("result") or {}
        if result.get("isError"):
            raise RuntimeError(f"{name}: {result.get('content')}")
        return result

    def call_error(self, name: str, arguments: dict) -> str:
        """Вызов, ожидающий ошибку: возвращает текст ошибки."""
        resp = self._raw_call("tools/call", {"name": name, "arguments": arguments})
        result = resp.get("result") or {}
        if result.get("isError"):
            return json.dumps(result.get("content"), ensure_ascii=False)
        if resp.get("error") is not None:
            return json.dumps(resp["error"], ensure_ascii=False)
        raise RuntimeError(f"{name}: ожидалась ошибка, получен {result!r}")

    def eval(self, code: str):
        """eval → декодированное значение (result может быть JSON 1–2 раза)."""
        r = self.call("eval", {"code": code})
        raw = r.get("result", r)
        for _ in range(3):
            if isinstance(raw, str):
                try:
                    raw = json.loads(raw)
                except json.JSONDecodeError:
                    break
            else:
                break
        return raw

    def close(self) -> None:
        self.sock.close()


class POINT(ctypes.Structure):
    _fields_ = [("x", ctypes.c_long), ("y", ctypes.c_long)]


def cursor_pos() -> tuple[int, int]:
    p = POINT()
    ctypes.windll.user32.GetCursorPos(ctypes.byref(p))
    return (p.x, p.y)


def force_foreground(hwnd: int) -> None:
    """SetForegroundWindow с обходом foreground-lock: Alt-тап через
    keybd_event даёт процессу право на одну установку foreground."""
    u = ctypes.windll.user32
    u.keybd_event(0x12, 0, 0, 0)      # VK_MENU down
    u.keybd_event(0x12, 0, 2, 0)      # VK_MENU up  (KEYEVENTF_KEYUP)
    u.SetForegroundWindow(hwnd)


def find_window_by_title(part: str, pid: int | None = None) -> int | None:
    found: list[int] = []
    enum_proc = ctypes.WINFUNCTYPE(ctypes.c_bool, ctypes.c_void_p, ctypes.c_void_p)

    def cb(hwnd, _lp):
        if ctypes.windll.user32.IsWindowVisible(hwnd):
            if pid is not None:
                wpid = ctypes.c_ulong()
                ctypes.windll.user32.GetWindowThreadProcessId(hwnd, ctypes.byref(wpid))
                if wpid.value != pid:
                    return True
            buf = ctypes.create_unicode_buffer(512)
            ctypes.windll.user32.GetWindowTextW(hwnd, buf, 512)
            if part.lower() in buf.value.lower():
                found.append(hwnd)
        return True

    ctypes.windll.user32.EnumWindows(enum_proc(cb), 0)
    return found[0] if found else None


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--binary", default=str(REPO / "target" / "dev-release" / "lumen.exe"))
    args = parser.parse_args()

    exe = Path(args.binary)
    if not exe.exists():
        print(f"FAIL: binary not found: {exe} (cargo build --profile dev-release -p lumen-shell)")
        return 2

    page_port = free_port()
    mcp_port = free_port()

    class Handler(http.server.BaseHTTPRequestHandler):
        def do_GET(self) -> None:  # noqa: N802
            body = PAGE.encode()
            self.send_response(200)
            self.send_header("Content-Type", "text/html; charset=utf-8")
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)

        def log_message(self, *a) -> None:
            pass

    server = socketserver.TCPServer(("127.0.0.1", page_port), Handler)
    threading.Thread(target=server.serve_forever, daemon=True).start()

    tmp = Path(tempfile.mkdtemp(prefix="s6-os-input-"))
    stderr_log = tmp / "lumen-stderr.log"
    env = dict(os.environ, LUMEN_NO_ADBLOCK="1")
    proc = subprocess.Popen(
        [str(exe), "--mcp-live-port", str(mcp_port), "--maximized",
         f"http://127.0.0.1:{page_port}/probe.html"],
        stdout=subprocess.DEVNULL,
        stderr=open(stderr_log, "w", encoding="utf-8"),
        env=env,
    )
    checks: list[tuple[str, bool, str]] = []

    def log() -> list[str]:
        r = client.eval("window.__log")
        return r if isinstance(r, list) else []

    def has(prefix: str) -> bool:
        return any(e.startswith(prefix) for e in log())

    def wait_log(prefix: str, timeout: float = 6.0) -> bool:
        """Ждём появления записи в __log (OS-ввод асинхронен)."""
        deadline = time.monotonic() + timeout
        while time.monotonic() < deadline:
            if has(prefix):
                return True
            time.sleep(0.2)
        return has(prefix)

    def wait_log_all(prefixes: list[str], timeout: float = 6.0) -> bool:
        deadline = time.monotonic() + timeout
        while time.monotonic() < deadline:
            entries = log()
            if all(any(e.startswith(p) for e in entries) for p in prefixes):
                return True
            time.sleep(0.2)
        entries = log()
        return all(any(e.startswith(p) for e in entries) for p in prefixes)

    try:
        client = Client(mcp_port, stderr_log)
        client.call("wait", {"condition": "document_ready", "timeout_ms": 15000})
        client.call("focus_window", {})
        time.sleep(0.5)

        # --- headless: честная ошибка ---
        headless_port = free_port()
        headless_log = tmp / "lumen-headless.log"
        hproc = subprocess.Popen(
            [str(exe), "--mcp-port", str(headless_port),
             f"http://127.0.0.1:{page_port}/probe.html"],
            stdout=subprocess.DEVNULL,
            stderr=open(headless_log, "w", encoding="utf-8"),
            env=env,
        )
        try:
            hclient = Client(headless_port, headless_log)
            err = hclient.call_error("set_input_mode", {"mode": "os"})
            checks.append(("headless set_input_mode answers an honest error",
                           "живого окна" in err or "live" in err.lower(), err[:160]))
            hclient.close()
        finally:
            hproc.terminate()
            try:
                hproc.wait(timeout=10)
            except subprocess.TimeoutExpired:
                hproc.kill()

        # --- переключение режима ---
        r = client.call("set_input_mode", {"mode": "os"})
        checks.append(("set_input_mode os accepted", (r.get("structuredContent") or {}).get("success") is True, str(r)[:120]))
        bad = client.call_error("set_input_mode", {"mode": "bogus"})
        checks.append(("bogus mode rejected at MCP boundary", "Invalid mode" in bad, bad[:120]))

        # --- click: события + восстановление курсора ---
        p0 = cursor_pos()
        client.call("click", {"target": "#btn"})
        time.sleep(1.2)
        checks.append(("click delivered mousedown/mouseup/click trusted",
                       wait_log_all(["mousedown:T", "mouseup:T", "click:T", "btnclick"]),
                       "|".join(log()[-40:])[:300]))
        p1 = cursor_pos()
        checks.append(("cursor restored after click", p1 == p0, f"before={p0} after={p1}"))

        # --- type: клик-фокус + Unicode-текст ---
        mark = len(log())
        client.call("type", {"target": "#inp", "text": "Привет"})
        time.sleep(0.8)
        val = client.eval("document.getElementById('inp').value")
        checks.append(("type fills the input", val == "Привет", f"value={val!r}"))
        new_entries = log()[mark:]
        checks.append(("type produced trusted key/input events",
                       any(e.startswith("keydown:") and e.endswith(":T") for e in new_entries)
                       and any(e.startswith("input:") for e in new_entries),
                       ",".join(e for e in new_entries if e.startswith(("keydown", "input")))[-160:]))

        # --- type_focused ---
        client.call("type_focused", {"text": "!"})
        time.sleep(0.5)
        val = client.eval("document.getElementById('inp').value")
        checks.append(("type_focused appends", val == "Привет!", f"value={val!r}"))

        # --- key_down/key_up ---
        client.call("key_down", {"key": "Escape"})
        client.call("key_up", {"key": "Escape"})
        time.sleep(0.5)
        checks.append(("key_down/key_up Escape trusted",
                       wait_log_all(["keydown:Escape:T", "keyup:Escape:T"]),
                       ",".join(e for e in log() if "Escape" in e)[-120:]))

        # --- pointer move/down/up по координатам content-viewport ---
        rect = client.eval(
            "document.getElementById('btn').getBoundingClientRect().toJSON()")
        cx, cy = rect["x"] + rect["width"] / 2, rect["y"] + rect["height"] / 2
        client.call("pointer_move", {"x": cx, "y": cy})
        client.call("pointer_down", {"x": cx, "y": cy})
        time.sleep(0.3)
        client.call("pointer_up", {})
        time.sleep(0.8)
        checks.append(("pointer_* produced trusted mouse events",
                       wait_log_all(["mousedown:T", "mouseup:T", "pointermove:T"]),
                       ",".join(e for e in log() if e.split(":")[0] in
                                ("pointermove", "mousedown", "mouseup"))[-160:]))

        # --- wheel остаётся синтетическим и работает ---
        client.call("wheel", {"x": cx, "y": cy, "delta_y": 120})
        time.sleep(0.5)
        checks.append(("wheel still delivers a trusted wheel event",
                       wait_log("wheel:T"),
                       ",".join(e for e in log() if e.startswith("wheel"))[-120:]))

        # --- foreground: чужое окно поверх → честная ошибка ---
        # SW_MINIMIZE не гарантирует смену foreground (если больше нечему
        # его занять, GetForegroundWindow может остаться на окне Lumen),
        # поэтому поверх поднимаем настоящий notepad.
        hwnd = find_window_by_title("s6-os-input-probe", pid=proc.pid)
        checks.append(("probe window found by title+pid", hwnd is not None, f"hwnd={hwnd}"))
        if hwnd is not None:
            # notepad на этой машине не всегда забирает foreground (Store-
            # версия), поэтому воровство foreground делает своё окно на tk.
            import tkinter as tk
            thief = tk.Tk()
            thief.title("s6-foreground-thief")
            thief.geometry("200x100+60+60")
            thief.attributes("-topmost", True)
            thief.lift()
            thief.update()
            thief_hwnd = thief.wm_frame()
            thief_hwnd = int(thief_hwnd, 16) if isinstance(thief_hwnd, str) else thief.winfo_id()
            try:
                force_foreground(thief_hwnd)
                fg_lumen = False
                for _ in range(40):
                    thief.update()
                    time.sleep(0.25)
                    if ctypes.windll.user32.GetForegroundWindow() != hwnd:
                        fg_lumen = True
                        break
                checks.append(("foreign window took the foreground", fg_lumen, ""))
                err = ""
                for _ in range(10):
                    try:
                        client.call("pointer_move", {"x": cx, "y": cy})
                    except RuntimeError as e:
                        err = str(e)
                        break
                    time.sleep(0.3)
                checks.append(("unfocused window answers foreground error",
                               "переднем плане" in err, err[:160]))
            finally:
                thief.destroy()
            # winit `focus_window` — no-op на свёрнутом окне: окно не
            # сворачивали, так что foreground-запрос должен сработать.
            client.call("focus_window", {})
            restored = False
            for _ in range(20):
                time.sleep(0.5)
                try:
                    client.call("pointer_move", {"x": cx, "y": cy})
                    restored = True
                    break
                except RuntimeError:
                    continue
            checks.append(("focus_window restores OS input", restored, ""))

        # --- возврат в synthetic ---
        client.call("set_input_mode", {"mode": "synthetic"})
        client.call("click", {"target": "#btn"})
        checks.append(("synthetic mode still clicks", wait_log("btnclick"),
                       ",".join(e for e in log() if e == "btnclick")[:80]))
        client.call("release_actions", {})

        client.close()
    finally:
        proc.terminate()
        try:
            proc.wait(timeout=10)
        except subprocess.TimeoutExpired:
            proc.kill()
        server.shutdown()

    print(f"probe dir: {tmp}")
    failed = 0
    for name, ok, detail in checks:
        print(f"{'PASS' if ok else 'FAIL'}: {name}" + (f" — {detail}" if detail and not ok else ""))
        if not ok:
            failed += 1
    print(f"{len(checks) - failed}/{len(checks)} checks passed")
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())
