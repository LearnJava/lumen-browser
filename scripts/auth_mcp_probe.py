#!/usr/bin/env python3
"""Живая проба HTTP-AUTH-LIVE-3: MCP-инструмент `continue_with_auth`.

Стартует локальный http-сервер со Basic-auth стенами, поднимает живое окно
`--mcp-live-port` и проверяет MCP-поток:

  1. `add_intercept` с фазой `authRequired` принимается (до среза — `-32602`);
  2. `fetch()` на защищённый URL встаёт на паузу `authRequired`, анонс несёт
     challenge {origin, realm, scheme:"basic"};
  3. `continue_with_auth {action: "provide", username, password}` — retry с
     `Authorization: Basic ...`, в ответе инструмента итоговый статус 200,
     страница видит тело;
  4. второй защищённый URL — `continue_with_auth {action: "cancel"}` — в
     ответе 401, страница видит `r.status === 401`, retry нет;
  5. третий URL — `provide` с неверным паролем — сервер ре-челленджит,
     инструмент отвечает 401, запрос встаёт на новую паузу `authRequired`,
     `cancel` её снимает;
  6. `provide` без creds и `default` с creds — честный `-32602`;
  7. неизвестный id — `resolved: false`, не ошибка.

Один клиент на всё соединение: `--mcp-live-port` обслуживает одно
подключение; fetch'и уходят fire-and-forget (прецедент — зонд S7g-2),
их результаты страница кладёт в `window.__auth*`, которые читает eval.

Запуск: `py -3 scripts/auth_mcp_probe.py [--binary PATH]`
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

PAGE = """<!doctype html>
<html><head><title>auth mcp probe</title></head>
<body>
<h1 id="h">HTTP-AUTH-LIVE-3 probe</h1>
<p>UNIQUE-BODY-MARKER-authmcp</p>
<script>
window.__auth = {};
</script>
</body></html>
"""

USER = "probe"
PASSWORD = "s3cret"
SECRET_BODY = "SECRET-OK-authmcp"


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
    raise RuntimeError(f"lumen --mcp-live-port token not found in {stderr_log}")


class MCPError(RuntimeError):
    pass


class Client:
    """Line-delimited JSON-RPC клиент к `--mcp-live-port` (как в s7g2-зонде)."""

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
        resp = json.loads(line)
        if resp.get("error") is not None:
            raise MCPError(str(resp["error"]))
        result = resp.get("result") or {}
        if result.get("isError"):
            raise MCPError(str(result.get("content")))
        return result

    def call(self, name: str, arguments: dict) -> dict:
        return self._raw_call("tools/call", {"name": name, "arguments": arguments})

    def poll(self) -> list[dict]:
        text = self.call("poll_intercepts", {})["content"][0]["text"]
        return json.loads(text).get("requests", [])

    def eval_fire(self, code: str) -> None:
        # Fire-and-forget: ответ eval не ждёт fetch (тот стоит на паузе).
        self.call("eval", {"code": code})

    def eval_text(self, code: str) -> str:
        r = self.call("eval", {"code": code, "timeout_ms": 30000})
        text = (r.get("content") or [{}])[0].get("text", "")
        try:
            envelope = json.loads(text)
        except (ValueError, TypeError):
            return text
        value = envelope.get("result", text) if isinstance(envelope, dict) else text
        if isinstance(value, str):
            try:
                value = json.loads(value)
            except (ValueError, TypeError):
                pass
        return value if isinstance(value, str) else str(value)

    def close(self) -> None:
        self.sock.close()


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
    # Каждый запрос: (path, authorization-header | None, monotonic-время прихода).
    seen: list[tuple[str, str | None, float]] = []

    class Handler(http.server.BaseHTTPRequestHandler):
        def _serve(self) -> None:
            seen.append((self.path, self.headers.get("Authorization"), time.monotonic()))
            good = self.headers.get("Authorization") == (
                "Basic " + base64.b64encode(f"{USER}:{PASSWORD}".encode()).decode()
            )
            if good:
                body = SECRET_BODY.encode()
                self.send_response(200)
            else:
                body = b"denied"
                self.send_response(401)
                self.send_header("WWW-Authenticate", 'Basic realm="probe"')
            self.send_header("Content-Type", "text/plain; charset=utf-8")
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)

        def do_GET(self) -> None:  # noqa: N802
            if self.path.startswith("/secret"):
                self._serve()
                return
            seen.append((self.path, None, time.monotonic()))
            body = PAGE.encode()
            self.send_response(200)
            self.send_header("Content-Type", "text/html; charset=utf-8")
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)

        def log_message(self, *a) -> None:
            pass

    server = socketserver.ThreadingTCPServer(("127.0.0.1", page_port), Handler)
    threading.Thread(target=server.serve_forever, daemon=True).start()

    tmp = Path(tempfile.mkdtemp(prefix="auth-mcp-probe-"))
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
    try:
        client = Client(mcp_port, stderr_log)
        client.call("wait", {"condition": "document_ready", "timeout_ms": 15000})
        origin = f"http://127.0.0.1:{page_port}"

        def fetch_to(url: str, slot: str) -> None:
            client.eval_fire(
                f"fetch('{url}').then(r => r.text().then(t => {{ window.__auth['{slot}'] ="
                " {status: r.status, body: t}; }))"
                ".catch(e => { window.__auth['" + slot + "'] = {status: 0, body: 'ERR:' + e}; })"
            )

        def wait_paused(url_suffix: str, phase: str = "authRequired") -> dict | None:
            deadline = time.monotonic() + 10
            while time.monotonic() < deadline:
                paused = [q for q in client.poll() if q.get("phase") == phase]
                if paused:
                    return paused[-1]
                time.sleep(0.25)
            return None

        def wait_slot(slot: str, want_status: int) -> dict:
            deadline = time.monotonic() + 10
            while time.monotonic() < deadline:
                raw = client.eval_text(f"JSON.stringify(window.__auth['{slot}'] || null)")
                if raw and raw != "null":
                    v = json.loads(raw)
                    if v.get("status") == want_status or str(v.get("status")).startswith("ERR"):
                        return v
                time.sleep(0.25)
            return {"status": None, "body": "timeout"}

        # 1. Фаза authRequired принимается.
        client.call("add_intercept", {
            "id": "authmcp", "phases": ["authRequired"],
            "url_patterns": [f"{origin}/secret1", f"{origin}/secret2", f"{origin}/secret3"],
        })
        checks.append(("add_intercept accepts the authRequired phase", True, ""))

        # 2. Пауза authRequired с challenge.
        fetch_to(f"{origin}/secret1", "one")
        paused = wait_paused("/secret1")
        challenge_ok = bool(paused) and (
            (paused.get("auth") or {}).get("scheme") == "basic"
        )
        request_id = (paused or {}).get("request_id")
        checks.append((
            "fetch pauses at authRequired with a basic challenge",
            challenge_ok,
            f"paused={paused}",
        ))
        checks.append((
            "server saw the request once (401, no Authorization)",
            sum(1 for p, a, _ in seen if p == "/secret1") == 1
            and not any(p == "/secret1" and a for p, a, _ in seen),
            f"seen={[(p, a) for p, a, _ in seen]}",
        ))

        # 3. provide с верными creds — статус 200 в ответе инструмента.
        if request_id:
            t_resolve = time.monotonic()
            r = client.call("continue_with_auth", {
                "request_id": request_id, "action": "provide",
                "username": USER, "password": PASSWORD,
            })
            t_reply = time.monotonic()
            text = r["content"][0]["text"]
            verdict = json.loads(text)
            checks.append((
                "continue_with_auth provide answers resolved:true status:200",
                verdict.get("resolved") is True and verdict.get("status") == 200,
                f"resolve->reply {(t_reply - t_resolve):.2f}s; {text[:120]}",
            ))
            auth_requests = [(a, t) for p, a, t in seen if p == "/secret1" and a]
            retry_lag = (auth_requests[0][1] - t_resolve) if auth_requests else None
            checks.append((
                "retry carried the Basic Authorization header",
                len(auth_requests) == 1 and auth_requests[0][0].startswith("Basic "),
                f"retry_lag={retry_lag and f'{retry_lag:.2f}s'} auth_requests={auth_requests}",
            ))
            net = client._raw_call("resources/read", {"uri": "resource://network"})
            net_text = (net.get("contents") or [{}])[0].get("text", "")
            try:
                net_entries = json.loads(net_text)
                diag = [e for e in net_entries if "/secret1" in e.get("url", "")]
                checks.append((
                    "diag: network log carries request ids",
                    bool(diag) and all(e.get("request_id") for e in diag),
                    f"entries={json.dumps(diag)[:300]}",
                ))
            except (ValueError, TypeError) as e:
                checks.append(("diag: network log carries request ids", False, f"{e}: {net_text[:200]}"))
            page = wait_slot("one", 200)
            checks.append((
                "page sees the 200 body",
                page.get("body") == SECRET_BODY,
                f"page={page}",
            ))

        # 4. cancel — 401 доезжает как обычный ответ, retry нет.
        fetch_to(f"{origin}/secret2", "two")
        paused = wait_paused("/secret2")
        if paused:
            r = client.call("continue_with_auth", {
                "request_id": paused["request_id"], "action": "cancel",
            })
            text = r["content"][0]["text"]
            verdict = json.loads(text)
            checks.append((
                "continue_with_auth cancel answers status:401",
                verdict.get("resolved") is True and verdict.get("status") == 401,
                text[:140],
            ))
            page = wait_slot("two", 401)
            checks.append((
                "page sees the plain 401",
                page.get("status") == 401 and page.get("body") == "denied",
                f"page={page}",
            ))
            checks.append((
                "cancel issued no retry",
                sum(1 for p, _, _ in seen if p == "/secret2") == 1,
                f"secret2 hits={sum(1 for p, _, _ in seen if p == '/secret2')}",
            ))
        else:
            checks.append(("cancel path ran", False, "no authRequired pause"))

        # 5. Неверные creds — ре-челлендж и новая пауза authRequired.
        fetch_to(f"{origin}/secret3", "three")
        paused = wait_paused("/secret3")
        if paused:
            r = client.call("continue_with_auth", {
                "request_id": paused["request_id"], "action": "provide",
                "username": USER, "password": "wrong",
            })
            verdict = json.loads(r["content"][0]["text"])
            checks.append((
                "wrong creds answer 401",
                verdict.get("resolved") is True and verdict.get("status") == 401,
                r["content"][0]["text"][:140],
            ))
            repaused = wait_paused("/secret3")
            checks.append((
                "request re-pauses at authRequired after wrong creds",
                repaused is not None,
                f"repaused={repaused}",
            ))
            if repaused:
                client.call("continue_with_auth", {
                    "request_id": repaused["request_id"], "action": "cancel",
                })
                page = wait_slot("three", 401)
                checks.append((
                    "cancel after re-pause delivers the 401",
                    page.get("status") == 401,
                    f"page={page}",
                ))
        else:
            checks.append(("wrong-creds path ran", False, "no authRequired pause"))

        # 6. Чужие комбинации аргументов — честный -32602.
        for args in (
            {"request_id": "req-x", "action": "provide"},
            {"request_id": "req-x", "action": "default", "username": "u", "password": "p"},
            {"request_id": "req-x", "action": "restart"},
        ):
            try:
                client.call("continue_with_auth", args)
                checks.append((f"rejects {args}", False, "no error raised"))
            except MCPError as e:
                checks.append((f"rejects {args['action']} misuse", "-32602" in str(e), str(e)[:120]))

        # 7. Неизвестный id — resolved:false, не ошибка.
        r = client.call("continue_with_auth", {"request_id": "req-nope", "action": "cancel"})
        text = r["content"][0]["text"]
        checks.append((
            "unknown id answers resolved:false",
            json.loads(text).get("resolved") is False,
            text[:120],
        ))

        client.call("remove_intercept", {"id": "authmcp"})
        client.close()
    finally:
        proc.terminate()
        server.shutdown()

    passed = sum(1 for _, ok, _ in checks if ok)
    print(f"\n=== PROBE: {passed}/{len(checks)} ===")
    for name, ok, detail in checks:
        print(f"  [{'PASS' if ok else 'FAIL'}] {name}  {detail}")
    print(f"  page: http://127.0.0.1:{page_port}/probe.html  stderr: {stderr_log}")
    return 0 if passed == len(checks) else 1


if __name__ == "__main__":
    sys.exit(main())
