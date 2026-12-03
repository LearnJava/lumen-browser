#!/usr/bin/env python3
"""Живая проба HTTP-AUTH-LIVE-2: фаза `authRequired` сетевого перехвата.

Стартует локальный http-сервер с Basic-auth стенами, поднимает живое окно
`--bidi-port` и проверяет WebDriver BiDi поток:

  1. `network.addIntercept` с фазой `authRequired` принимается;
  2. `fetch()` на защищённый URL → сервер видит 401 без Authorization,
     BiDi-клиент получает событие `network.authRequired` с challenge
     {origin, realm, scheme};
  3. `network.continueWithAuth {action: "provideCredentials"}` → retry с
     правильным `Authorization: Basic ...` → 200, страница видит тело;
  4. второй защищённый URL → `continueWithAuth {action: "cancel"}` → 401
     доезжает до страницы как обычный ответ (fetch reject), retry нет;
  5. третий защищённый URL → `continueWithAuth {action: "default"}` без
     провайдера credentials → тот же passthrough-401.

Запуск: `python scripts/auth_intercept_probe.py [--binary PATH]`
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
sys.path.insert(0, str(Path(__file__).resolve().parent))
sys.stdout.reconfigure(encoding="utf-8")

from bench_chromium import WS, free_port  # noqa: E402
from geom_diff import kill_tree, wait_port  # noqa: E402


class ClosingWS(WS):
    """`WS`, у которого закрытый собеседником сокет — ошибка."""

    def _recv(self, n):
        while len(self._rest) < n:
            chunk = self.sock.recv(65536)
            if not chunk:
                raise ConnectionAbortedError("WebSocket закрыт собеседником")
            self._rest += chunk
        out, self._rest = self._rest[:n], self._rest[n:]
        return out


class Rpc:
    """JSON-сообщения поверх WS: `call` ждёт ответ со своим id, события копит."""

    def __init__(self, url: str) -> None:
        self.ws = ClosingWS(url)
        self.n = 0
        self.events: list[dict] = []

    def _read_msg(self, timeout: float) -> dict | None:
        self.ws.sock.settimeout(timeout)
        try:
            raw = self.ws.recv()
        except socket.timeout:
            return None
        try:
            return json.loads(raw)
        except ValueError:
            return None

    def call(self, method: str, params: dict | None = None, timeout: float = 30) -> dict:
        self.n += 1
        mid = self.n
        self.ws.send(json.dumps({"id": mid, "method": method, "params": params or {}}))
        deadline = time.monotonic() + timeout
        while True:
            left = deadline - time.monotonic()
            if left <= 0:
                raise TimeoutError(method)
            msg = self._read_msg(left)
            if msg is None:
                continue
            if "id" not in msg:
                self.events.append(msg)
                continue
            if msg.get("id") == mid:
                if "error" in msg:
                    raise RuntimeError(f"{method}: {msg['error']} {msg.get('message', '')}".strip())
                return msg.get("result", {})

    def drain_events(self, method: str) -> list[dict]:
        return [e for e in self.events if e.get("method") == method]

    def close(self) -> None:
        try:
            self.ws.sock.close()
        except OSError:
            pass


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

results: list[tuple[str, bool, str]] = []


def check(name: str, ok: bool, detail: str = "") -> None:
    results.append((name, ok, detail))
    print(f"{'PASS' if ok else 'FAIL'}: {name}" + (f" — {detail}" if detail and not ok else ""))


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--binary", default=str(REPO / "target" / "dev-release" / "lumen.exe"))
    args = parser.parse_args()

    exe = Path(args.binary)
    if not exe.exists():
        print(f"FAIL: binary not found: {exe}")
        return 2

    page_port = free_port()
    bidi_port = free_port()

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
            _realm, user, pw, marker = wall
            expected = "Basic " + base64.b64encode(f"{user}:{pw}".encode()).decode()
            if auth == expected:
                body = f"""<!doctype html><html><head><title>{marker}</title></head>
<body>{marker}</body></html>""".encode()
                self.send_response(200)
            else:
                body = b"auth required"
                self.send_response(401)
                self.send_header("WWW-Authenticate", f'Basic realm="{_realm}", charset="UTF-8"')
            self.send_header("Content-Type", "text/html; charset=utf-8")
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)

        def log_message(self, *a) -> None:
            pass

    server = socketserver.ThreadingTCPServer(("127.0.0.1", page_port), Handler)
    server.daemon_threads = True
    threading.Thread(target=server.serve_forever, daemon=True).start()

    tmp = Path(tempfile.mkdtemp(prefix="auth-intercept-"))
    stderr_log = tmp / "lumen-stderr.log"
    env = dict(os.environ, LUMEN_NO_ADBLOCK="1")
    proc = subprocess.Popen(
        [str(exe), "--bidi-port", str(bidi_port), "--maximized",
         f"http://127.0.0.1:{page_port}/public"],
        stdout=subprocess.DEVNULL,
        stderr=stderr_log.open("w", encoding="utf-8", errors="replace"),
        env=env,
    )

    rpc: Rpc | None = None
    try:
        wait_port(bidi_port, proc, 60)
        token = None
        deadline = time.monotonic() + 30
        while time.monotonic() < deadline and token is None:
            try:
                for line in stderr_log.read_text(encoding="utf-8", errors="replace").splitlines():
                    if line.startswith("[bidi] token: "):
                        token = line.strip()[len("[bidi] token: "):]
                        break
            except OSError:
                pass
            time.sleep(0.2)
        if token is None:
            raise RuntimeError(f"[bidi] token not found in {stderr_log}")

        rpc = Rpc(f"ws://127.0.0.1:{bidi_port}")
        rpc.call("session.new", {"capabilities": {"alwaysMatch": {"token": token}}})
        ctx = rpc.call("browsingContext.getTree")["contexts"][0]["context"]
        # Стартовый URL ещё может грузиться — navigate на /public ждёт
        # DocumentReady, после чего JS-контекст гарантированно жив.
        rpc.call("browsingContext.navigate", {
            "context": ctx, "url": f"http://127.0.0.1:{page_port}/public",
        }, timeout=60)

        # 1. Подписка на authRequired + addIntercept (match-all: /public
        #    отвечает 200 — паузы на нём не будет).
        rpc.call("session.subscribe", {"events": ["network.authRequired"]})
        rpc.events.clear()
        added = rpc.call("network.addIntercept", {
            "phases": ["authRequired"],
            "urlPatterns": [],
        })
        check("addIntercept принимает authRequired", "intercept" in added, str(added))

        def start_fetch(path: str, var: str) -> None:
            """fetch(path) fire-and-forget; результат строкой в window[var]."""
            rpc.call("script.evaluate", {
                "expression": (
                    f"window.{var} = '';"
                    f"fetch('{path}').then(r => r.text().then(t => {{ window.{var} = 'OK:' + r.status + ':' + t.slice(0, 80); }}))"
                    f".catch(e => {{ window.{var} = 'ERR:' + e; }})"
                ),
                "target": {"context": ctx},
                "awaitPromise": False,
            })

        def read_fetch(var: str) -> str:
            """window[var] с дозаказом: awaitPromise на IO падает в {} —
            читаем строку опросом, пока fetch-цепочка не положит результат."""
            deadline = time.monotonic() + 15
            while time.monotonic() < deadline:
                r = rpc.call("script.evaluate", {
                    "expression": f"window.{var}",
                    "target": {"context": ctx},
                    "awaitPromise": False,
                }, timeout=30)
                value = str(r.get("result", {}).get("value", ""))
                if value:
                    return value
                time.sleep(0.3)
            return ""

        def next_auth_event() -> dict:
            """Следующее необработанное network.authRequired (события
            приезжают перед ответом на следующий вызов — здесь это
            сам evaluate следующего fetch; между попытками пингуем
            session.status, чтобы спровоцировать drain)."""
            deadline = time.monotonic() + 30
            while time.monotonic() < deadline:
                for i, e in enumerate(rpc.events):
                    if e.get("method") == "network.authRequired":
                        return rpc.events.pop(i)
                rpc.call("session.status", {}, timeout=10)
                time.sleep(0.2)
            raise TimeoutError("network.authRequired не пришёл")

        # 2. provideCredentials: 401 → пауза → provide → 200.
        start_fetch("/private", "__probe")
        ev = next_auth_event()
        params = ev.get("params", {})
        challenge = params.get("authChallenge", {})
        check(
            "событие network.authRequired с challenge",
            challenge.get("scheme") == "basic"
            and challenge.get("realm")
            and challenge.get("origin", "").startswith("http://127.0.0.1"),
            json.dumps(challenge),
        )
        check("в ответе есть response.status=401", params.get("response", {}).get("status") == 401)
        req_id = params.get("request", {}).get("request")
        check("request id в событии", bool(req_id), str(params.get("request")))

        _u, _p, _m = WALLS["/private"][1], WALLS["/private"][2], WALLS["/private"][3]
        rpc.call("network.continueWithAuth", {
            "request": req_id,
            "action": "provideCredentials",
            "credentials": {"type": "password", "username": _u, "password": _p},
        })
        result = read_fetch("__probe")
        check("provideCredentials → 200 с телом", "OK:200" in str(result) and _m in str(result), str(result))

        with hits_lock:
            auths = [a for p, a in hits if p == "/private"]
        expected = "Basic " + base64.b64encode(f"{_u}:{_p}".encode()).decode()
        check(
            "сервер видит Authorization только на retry",
            len(auths) == 2 and auths[0] is None and auths[1] == expected,
            str(auths),
        )

        # 3. cancel: 401 доезжает до fetch как обычный отказ.
        start_fetch("/private2", "__probe2")
        ev = next_auth_event()
        req_id = ev.get("params", {}).get("request", {}).get("request")
        rpc.call("network.continueWithAuth", {"request": req_id, "action": "cancel"})
        result = read_fetch("__probe2")
        check("cancel → fetch видит 401 (не OK:200)", "OK:200" not in str(result), str(result))
        with hits_lock:
            auths2 = [a for p, a in hits if p == "/private2"]
        check("cancel — retry с Authorization нет", len(auths2) == 1 and auths2[0] is None, str(auths2))

        # 4. default без провайдера: passthrough-401.
        start_fetch("/private3", "__probe3")
        ev = next_auth_event()
        req_id = ev.get("params", {}).get("request", {}).get("request")
        rpc.call("network.continueWithAuth", {"request": req_id, "action": "default"})
        result = read_fetch("__probe3")
        check("default без провайдера → 401 passthrough", "OK:200" not in str(result), str(result))

        failed = [n for n, ok, _ in results if not ok]
        print(f"\n{len(results) - len(failed)}/{len(results)} PASS")
        return 1 if failed else 0
    finally:
        if rpc is not None:
            rpc.close()
        kill_tree(proc)


if __name__ == "__main__":
    sys.exit(main())
