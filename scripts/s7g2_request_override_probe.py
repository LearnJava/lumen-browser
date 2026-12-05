#!/usr/bin/env python3
"""Живая проба MCP-TOTAL-S7g-2: override запроса в `resolve_intercept`.

Стартует локальный http-сервер (проба должна стартовать на реальной
http-странице, docs/how-to-work/probe-method.md §2), поднимает живое окно
`--mcp-live-port`, и проверяет:
  1. `add_intercept` (beforeRequestSent) ставит fetch на паузу — сервер
     запрос не видел до решения;
  2. `resolve_intercept {continue:true, url, method, headers, body}` —
     сервер получает POST по новому адресу с телом и заголовком, страница
     видит ответ override-адреса, до /orig байт не улетел;
  3. чужая фаза: override-поля на `responseStarted`-паузе — честная ошибка
     (не молчаливая потеря), обычный continue доезжает;
  4. неизвестный id с override-полями — `resolved: false`, не ошибка.

Один клиент на всё соединение: `--mcp-live-port` обслуживает одну
подключение, второй клиент рвёт провод; fetch'и уходят fire-and-forget
(прецедент — зонд S7g-1), их результаты страница кладёт в
`window.__s7g2*`, который читается следующим eval.

Запуск: `py -3 scripts/s7g2_request_override_probe.py [--binary PATH]`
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
<html><head><title>s7g2 probe</title></head>
<body>
<h1 id="h">MCP-TOTAL-S7g-2 request override probe</h1>
<p>UNIQUE-BODY-MARKER-s7g2</p>
</body></html>
"""

RS_PAGE = """<!doctype html>
<html><head><title>s7g2 rs</title></head>
<body><p>RS-MARKER</p></body></html>
"""

PAYLOAD = "probe-payload"
PAYLOAD_B64 = base64.b64encode(PAYLOAD.encode()).decode()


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
    """Line-delimited JSON-RPC клиент к `--mcp-live-port` (как в input_perf.py)."""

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
        # Ответ eval — конверт {"result": <JSON-значение>, "success": true};
        # строка страницы приезжает дважды закодированной (конверт + JSON).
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
    # Каждый запрос: (method, path, body, [(lower-name, value), ...]).
    seen: list[tuple[str, str, str, list[tuple[str, str]]]] = []

    class Handler(http.server.BaseHTTPRequestHandler):
        def _log(self, body: bytes) -> None:
            hdrs = [(k.lower(), v) for k, v in self.headers.items()]
            seen.append((self.command, self.path, body.decode("utf-8", "replace"), hdrs))

        def do_GET(self) -> None:  # noqa: N802
            self._log(b"")
            page = RS_PAGE if self.path == "/rs" else PAGE
            body = page.encode()
            self.send_response(200)
            self.send_header("Content-Type", "text/html; charset=utf-8")
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)

        def do_POST(self) -> None:  # noqa: N802
            length = int(self.headers.get("Content-Length", 0))
            payload = self.rfile.read(length)
            self._log(payload)
            body = f"OVERRIDE-ARRIVED:{self.command}:{self.path}:{payload.decode('utf-8', 'replace')}".encode()
            self.send_response(200)
            self.send_header("Content-Type", "text/plain; charset=utf-8")
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)

        def log_message(self, *a) -> None:
            pass

    server = socketserver.ThreadingTCPServer(("127.0.0.1", page_port), Handler)
    threading.Thread(target=server.serve_forever, daemon=True).start()

    tmp = Path(tempfile.mkdtemp(prefix="s7g2-probe-"))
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

        # 1. Перехват только /orig; fetch со страницы встаёт на паузу.
        client.call("add_intercept", {
            "id": "s7g2", "phases": ["beforeRequestSent"],
            "url_patterns": [f"{origin}/orig"],
        })
        client.eval_fire(
            "fetch('/orig').then(r => r.text()).then(t => { window.__s7g2 = t; })"
            ".catch(e => { window.__s7g2 = 'ERR:' + e; })"
        )
        request_id = None
        deadline = time.monotonic() + 10
        while time.monotonic() < deadline:
            paused = client.poll()
            if paused:
                request_id = paused[-1]["request_id"]
                break
            time.sleep(0.25)

        checks.append((
            "pause registered on the fetch",
            request_id is not None,
            f"request_id={request_id!r}",
        ))
        checks.append((
            "server has NOT seen /orig while paused",
            not any(path == "/orig" for _, path, _, _ in seen),
            f"seen={[(m, p) for m, p, _, _ in seen]}",
        ))

        # 2. Override: url + method + headers + body.
        if request_id:
            r = client.call("resolve_intercept", {
                "request_id": request_id, "continue": True,
                "url": f"{origin}/moved", "method": "POST",
                "headers": [{"name": "X-Probe", "value": "s7g2"}],
                "body": PAYLOAD_B64,
            })
            text = r["content"][0]["text"]
            checks.append((
                "resolve_intercept with overrides answers resolved:true",
                json.loads(text).get("resolved") is True,
                text[:120],
            ))

            page_result = ""
            deadline = time.monotonic() + 10
            while time.monotonic() < deadline:
                page_result = client.eval_text("String(window.__s7g2)")
                if "OVERRIDE-ARRIVED" in page_result or page_result.startswith("ERR:"):
                    break
                time.sleep(0.25)
            wire = [s for s in seen if s[1] == "/moved"]
            ok_wire = (
                len(wire) == 1
                and wire[0][0] == "POST"
                and wire[0][2] == PAYLOAD
                and ("x-probe", "s7g2") in wire[0][3]
            )
            checks.append((
                "server received POST /moved with body, X-Probe header",
                ok_wire,
                f"wire={wire}",
            ))
            checks.append((
                "page sees the override response",
                page_result == f"OVERRIDE-ARRIVED:POST:/moved:{PAYLOAD}",
                f"page={page_result[:120]!r}",
            ))
            checks.append((
                "server never fetched /orig (override before the wire)",
                not any(path == "/orig" for _, path, _, _ in seen),
                f"seen={[(m, p) for m, p, _, _ in seen]}",
            ))

        # 3. Чужая фаза: responseStarted-пауза + override-поля — честная ошибка.
        client.call("add_intercept", {
            "id": "s7g2-rs", "phases": ["responseStarted"],
            "url_patterns": [f"{origin}/rs"],
        })
        client.eval_fire(
            "fetch('/rs').then(r => r.text()).then(t => { window.__s7g2rs = t; })"
            ".catch(e => { window.__s7g2rs = 'ERR:' + e; })"
        )
        rs_id = None
        deadline = time.monotonic() + 10
        while time.monotonic() < deadline:
            rs = [q for q in client.poll() if q.get("phase") == "responseStarted"]
            if rs:
                rs_id = rs[-1]["request_id"]
                break
            time.sleep(0.25)
        checks.append(("responseStarted pause registered", rs_id is not None, f"id={rs_id!r}"))
        if rs_id:
            try:
                client.call("resolve_intercept", {
                    "request_id": rs_id, "continue": True, "url": f"{origin}/moved",
                })
                checks.append((
                    "override fields on responseStarted reject honestly",
                    False, "no error raised",
                ))
            except MCPError as e:
                checks.append((
                    "override fields on responseStarted reject honestly",
                    "beforeRequestSent" in str(e),
                    str(e)[:160],
                ))
            client.call("resolve_intercept", {"request_id": rs_id, "continue": True})
            rs_result = ""
            deadline = time.monotonic() + 10
            while time.monotonic() < deadline:
                rs_result = client.eval_text("String(window.__s7g2rs)")
                if "RS-MARKER" in rs_result or rs_result.startswith("ERR:"):
                    break
                time.sleep(0.25)
            checks.append((
                "plain continue releases the responseStarted pause",
                "RS-MARKER" in rs_result,
                f"page={rs_result[:80]!r}",
            ))

        # 4. Неизвестный id с override-полями — resolved:false, не ошибка.
        r = client.call("resolve_intercept", {
            "request_id": "req-nope", "continue": True, "url": f"{origin}/moved",
        })
        text = r["content"][0]["text"]
        checks.append((
            "unknown id with overrides answers resolved:false",
            json.loads(text).get("resolved") is False,
            text[:120],
        ))

        client.call("remove_intercept", {"id": "s7g2"})
        client.call("remove_intercept", {"id": "s7g2-rs"})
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
