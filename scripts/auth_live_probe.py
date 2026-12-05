#!/usr/bin/env python3
"""Живая проба HTTP-AUTH-LIVE-1: auth-диалог credentials в живом окне.

Стартует локальный http-сервер с Basic-auth стенами (`/private*` — по
realm'у на стену, `/public` — без auth), поднимает живое окно
`--mcp-live-port --maximized` (`LUMEN_NO_ADBLOCK=1`) и проверяет:

  1. навигация на Basic-auth URL → сервер видит 401 без Authorization,
     страница не грузится, пока не отвечен диалог;
  2. ввод creds через OS-ввод (`set_input_mode os` + `type_focused` /
     `key_down Tab|Enter`) → retry с Authorization → 200, страница
     загружена;
  3. повторная навигация на тот же `(origin, realm, scheme)` — запрос
     уходит СРАЗУ с Authorization (кэш), без диалога;
  4. неверные creds → второй 401 → `rejected` сбрасывает кэш → следующая
     навигация снова показывает диалог, верные creds грузят страницу;
  5. «Отмена» (Escape) → 401 как сегодня, повторного запроса с auth нет.

Запуск: `python scripts/auth_live_probe.py [--binary PATH]`
"""

from __future__ import annotations

import argparse
import base64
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
sys.stdout.reconfigure(encoding="utf-8")

# realm → (username, password, page-marker)
WALLS = {
    "/private": ("probe1", "alice", "secret", "SECRET-AREA-1"),
    "/private2": ("probe2", "bob", "other", "SECOND-AREA-2"),
    "/private3": ("probe3", "carol", "pw", "THIRD-AREA-3"),
}

PUBLIC = """<!doctype html><html><head><title>public</title></head>
<body>PUBLIC-PAGE</body></html>"""

hits: list[tuple[str, str | None]] = []
hits_lock = threading.Lock()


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
    """Line-delimited JSON-RPC клиент к `--mcp-live-port`."""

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

    def eval(self, code: str):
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


def wall_response(handler: http.server.BaseHTTPRequestHandler, realm: str,
                  user: str, pw: str, marker: str, authorized: bool) -> None:
    if authorized:
        body = f"""<!doctype html><html><head><title>{marker}</title></head>
<body>{marker}</body></html>""".encode()
        handler.send_response(200)
    else:
        body = b"auth required"
        handler.send_response(401)
        handler.send_header(
            "WWW-Authenticate",
            f'Basic realm="{realm}", charset="UTF-8"')
    handler.send_header("Content-Type", "text/html; charset=utf-8")
    handler.send_header("Content-Length", str(len(body)))
    handler.end_headers()
    handler.wfile.write(body)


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
            path = self.path.split("?", 1)[0]
            auth = self.headers.get("Authorization")
            with hits_lock:
                hits.append((path, auth))
            if path == "/public":
                body = PUBLIC.encode()
                self.send_response(200)
                self.send_header("Content-Type", "text/html; charset=utf-8")
                self.send_header("Content-Length", str(len(body)))
                self.end_headers()
                self.wfile.write(body)
                return
            wall = WALLS.get(path)
            if wall is None:
                self.send_response(404)
                self.send_header("Content-Length", "0")
                self.end_headers()
                return
            realm, user, pw, marker = wall
            expected = "Basic " + base64.b64encode(f"{user}:{pw}".encode()).decode()
            wall_response(self, realm, user, pw, marker, auth == expected)

        def log_message(self, *a) -> None:
            pass

    server = socketserver.ThreadingTCPServer(("127.0.0.1", page_port), Handler)
    server.daemon_threads = True
    threading.Thread(target=server.serve_forever, daemon=True).start()

    tmp = Path(tempfile.mkdtemp(prefix="auth-live-"))
    stderr_log = tmp / "lumen-stderr.log"
    env = dict(os.environ, LUMEN_NO_ADBLOCK="1")
    proc = subprocess.Popen(
        [str(exe), "--mcp-live-port", str(mcp_port), "--maximized",
         f"http://127.0.0.1:{page_port}/public"],
        stdout=subprocess.DEVNULL,
        stderr=open(stderr_log, "w", encoding="utf-8"),
        env=env,
    )
    checks: list[tuple[str, bool, str]] = []

    def check(name: str, ok: bool, detail: str = "") -> None:
        checks.append((name, ok, detail))
        print(f"{'PASS' if ok else 'FAIL'}: {name}" + (f" — {detail}" if detail else ""))

    def hits_for(path: str) -> list[str | None]:
        with hits_lock:
            return [a for p, a in hits if p == path]

    def wait_page(marker: str, timeout: float = 15.0) -> bool:
        deadline = time.monotonic() + timeout
        while time.monotonic() < deadline:
            try:
                title = client.eval("document.title")
            except Exception:
                title = None
            if title == marker:
                return True
            time.sleep(0.3)
        return False

    def answer_dialog(user: str, pw: str) -> None:
        """OS-ввод в auth-диалог: user → Tab → pw → Enter."""
        client.call("type_focused", {"text": user})
        time.sleep(0.3)
        client.call("key_down", {"key": "Tab", "code": "Tab"})
        client.call("key_up", {"key": "Tab", "code": "Tab"})
        time.sleep(0.3)
        client.call("type_focused", {"text": pw})
        time.sleep(0.3)
        client.call("key_down", {"key": "Enter", "code": "Enter"})
        client.call("key_up", {"key": "Enter", "code": "Enter"})

    try:
        client = Client(mcp_port, stderr_log)
        client.call("wait", {"condition": "document_ready", "timeout_ms": 15000})
        client.call("focus_window", {})
        time.sleep(0.5)
        # Диалог — chrome-UI, синтетический ввод до него не доходит: OS-режим.
        client.call("set_input_mode", {"mode": "os"})
        base = f"http://127.0.0.1:{page_port}"

        # ── 1. Диалог + верные creds → страница грузится ─────────────────
        before = len(hits_for("/private"))
        client.call("navigate", {"url": f"{base}/private"})
        time.sleep(2.0)
        auths = hits_for("/private")
        check("401 без Authorization до ответа диалога",
              len(auths) == before + 1 and auths[-1] is None,
              f"hits={auths}")
        answer_dialog("alice", "secret")
        ok = wait_page("SECRET-AREA-1")
        check("верные creds → страница загружена", ok)
        auths = hits_for("/private")
        check("retry с Authorization → 200",
              len(auths) >= before + 2 and auths[-1] is not None,
              f"hits={auths}")

        # ── 2. Повторная навигация — кэш, без диалога ────────────────────
        # `?v=2` обходит HTTP-кэш (полный URL — его ключ), но не кэш creds:
        # тот ключуется по (origin, realm, scheme). Ждём пару запросов
        # [без auth → 401, с auth → 200]: если бы диалог открылся, второй
        # запрос не ушёл бы без ответа.
        n0 = len(hits_for("/private"))
        client.call("navigate", {"url": f"{base}/private?v=2"})
        deadline = time.monotonic() + 15.0
        while time.monotonic() < deadline and len(hits_for("/private")) < n0 + 2:
            time.sleep(0.3)
        auths = hits_for("/private")[n0:]
        check("повторная навигация — запросы без диалога (кэш creds)",
              len(auths) >= 2, f"hits={auths}")
        check("кэшированный запрос сразу с Authorization",
              len(auths) >= 2 and auths[0] is None and auths[1] is not None,
              f"hits={auths}")
        ok = wait_page("SECRET-AREA-1", timeout=10.0)
        check("страница из кэша creds загружена", ok)

        # ── 3. Неверные creds → rejected → снова диалог → верные ────────
        client.call("navigate", {"url": f"{base}/private2"})
        time.sleep(2.0)
        answer_dialog("bob", "wrongpass")
        time.sleep(2.0)
        auths2 = hits_for("/private2")
        check("неверные creds → второй 401",
              len(auths2) == 2 and auths2[0] is None and auths2[1] is not None,
              f"hits={auths2}")
        client.call("navigate", {"url": f"{base}/private2"})
        time.sleep(2.0)
        # Кэш был сброшен rejected — снова 401 без auth и диалог.
        auths2b = hits_for("/private2")
        check("после rejected — снова запрос без auth (диалог)",
              len(auths2b) == 3 and auths2b[2] is None, f"hits={auths2b}")
        answer_dialog("bob", "other")
        ok = wait_page("SECOND-AREA-2")
        check("второй заход с верными creds → страница", ok)

        # ── 4. «Отмена» → 401 как сегодня ────────────────────────────────
        n3 = len(hits_for("/private3"))
        client.call("navigate", {"url": f"{base}/private3"})
        time.sleep(2.0)
        client.call("key_down", {"key": "Escape", "code": "Escape"})
        client.call("key_up", {"key": "Escape", "code": "Escape"})
        time.sleep(2.0)
        auths3 = hits_for("/private3")[n3:]
        check("«Отмена» — только исходный 401, retry нет",
              len(auths3) == 1 and auths3[0] is None, f"hits={auths3}")

        client.call("set_input_mode", {"mode": "synthetic"})
        client.close()
    except Exception as e:  # noqa: BLE001
        check("проба не упала исключением", False, repr(e))
    finally:
        proc.terminate()
        try:
            proc.wait(timeout=10)
        except subprocess.TimeoutExpired:
            proc.kill()
        server.shutdown()

    failed = [c for c in checks if not c[1]]
    print(f"\n{len(checks) - len(failed)}/{len(checks)} PASS")
    if failed:
        print("stderr log:", stderr_log)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
