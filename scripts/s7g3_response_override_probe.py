#!/usr/bin/env python3
"""Живая проба MCP-TOTAL-S7g-3: override ответа в `resolve_intercept`.

Стартует локальный http-сервер (проба должна стартовать на реальной
http-странице, docs/how-to-work/probe-method.md §2), поднимает живое окно
`--mcp-live-port`, и проверяет:
  1. `add_intercept` (responseStarted) ставит fetch на паузу после ответа
     сервера — сервер запрос видел;
  2. `resolve_intercept {continue:true, status:404}` — страница видит 404
     там, где сервер ответил 200 (тело серверное);
  3. тот же URL без override (resolve с дефолтом) — прежнее поведение, 200;
  4. `status` + `headers` — переопределённый 201 и кастомный заголовок
     доезжают до страницы (fetch читает их same-origin);
  5. переопределённые 302 + `Location` реально редиректят — финальный URL
     и тело от таргета;
  6. чужая фаза: `status` на `beforeRequestSent`-паузе — честная ошибка
     живого окна, не молчаливая потеря.

Один клиент на всё соединение: `--mcp-live-port` обслуживает одно
подключение; fetch'и уходят fire-and-forget, их результаты страница
кладёт в `window.__s7g3*`, который читается следующим eval.

Запуск: `py -3 scripts/s7g3_response_override_probe.py [--binary PATH]`
"""

from __future__ import annotations

import argparse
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
<html><head><title>s7g3 probe</title></head>
<body>
<h1 id="h">MCP-TOTAL-S7g-3 response override probe</h1>
<p>UNIQUE-BODY-MARKER-s7g3</p>
</body></html>
"""

TARGET = "TARGET-MARKER-s7g3"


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


TCP_NODELAY = 1


class Client:
    """Line-delimited JSON-RPC клиент к `--mcp-live-port` (как в S7g-2)."""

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
        self.sock.setsockopt(socket.IPPROTO_TCP, TCP_NODELAY, 1)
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

    def resolve(self, request_id: str, extra: dict) -> dict:
        args = {"request_id": request_id, "continue": True}
        args.update(extra)
        text = self.call("resolve_intercept", args)["content"][0]["text"]
        return json.loads(text)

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


def wait_for_global(client: Client, name: str, deadline_s: float = 10) -> str:
    value = ""
    deadline = time.monotonic() + deadline_s
    while time.monotonic() < deadline:
        value = client.eval_text(f"String(window.{name})")
        if value not in ("", "undefined", "null"):
            return value
        time.sleep(0.25)
    return value


def wait_for_pause(client: Client, phase: str, deadline_s: float = 10) -> str | None:
    deadline = time.monotonic() + deadline_s
    while time.monotonic() < deadline:
        paused = [q for q in client.poll() if q.get("phase") == phase]
        if paused:
            return paused[-1]["request_id"]
        time.sleep(0.25)
    return None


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
        def _send(self, status: int, body: bytes, extra: list[tuple[str, str]]) -> None:
            self.send_response(status)
            self.send_header("Content-Type", "text/plain; charset=utf-8")
            self.send_header("Content-Length", str(len(body)))
            for name, value in extra:
                self.send_header(name, value)
            self.end_headers()
            self.wfile.write(body)

        def do_GET(self) -> None:  # noqa: N802
            body = TARGET.encode() if self.path == "/target" else PAGE.strip().encode()
            self._send(200, body, [])

        def log_message(self, *a) -> None:
            pass

    server = socketserver.ThreadingTCPServer(("127.0.0.1", page_port), Handler)
    threading.Thread(target=server.serve_forever, daemon=True).start()

    tmp = Path(tempfile.mkdtemp(prefix="s7g3-probe-"))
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
        probe_js = (
            "(u) => fetch(u).then(r => r.text().then(t => {"
            "window.__s7g3 = [r.status, t, r.url, String(r.headers.get('x-probe'))].join('|'); }))"
            ".catch(e => { window.__s7g3 = 'ERR:' + e; })"
        )

        # 1. Перехват /rs на responseStarted; fetch встаёт на паузу ПОСЛЕ
        #    ответа сервера. Override статуса: 200 → 404.
        client.call("add_intercept", {
            "id": "s7g3-rs", "phases": ["responseStarted"],
            "url_patterns": [f"{origin}/rs"],
        })
        client.eval_fire(f"({probe_js})('{origin}/rs'); window.__s7g3=''")
        rs_id = wait_for_pause(client, "responseStarted")
        checks.append((
            "responseStarted pause registered on /rs",
            rs_id is not None,
            f"id={rs_id!r}",
        ))
        if rs_id:
            r = client.resolve(rs_id, {"status": 404})
            checks.append((
                "resolve_intercept {status:404} answers resolved:true",
                r.get("resolved") is True,
                str(r)[:120],
            ))
            page = wait_for_global(client, "__s7g3")
            checks.append((
                "page sees 404 where the server answered 200 (server body intact)",
                page == f"404|{PAGE.strip()}|{origin}/rs|null",
                f"page={page[:160]!r}",
            ))

        # 2. Тот же URL без override — прежнее поведение (resolve с дефолтом).
        client.eval_fire(f"({probe_js})('{origin}/rs'); window.__s7g3=''")
        rs2 = wait_for_pause(client, "responseStarted")
        checks.append(("second /rs fetch pauses again", rs2 is not None, f"id={rs2!r}"))
        if rs2:
            r = client.resolve(rs2, {})
            page = wait_for_global(client, "__s7g3")
            checks.append((
                "no override keeps the original behavior (200, server body)",
                r.get("resolved") is True and page.startswith("200|"),
                f"resolved={r.get('resolved')} page={page[:120]!r}",
            ))

        # 3. `status` + `headers`: переопределённый 201 и кастомный заголовок
        #    доезжают до страницы (same-origin fetch читает заголовки).
        client.call("add_intercept", {
            "id": "s7g3-hdr", "phases": ["responseStarted"],
            "url_patterns": [f"{origin}/hdr"],
        })
        client.eval_fire(f"({probe_js})('{origin}/hdr'); window.__s7g3=''")
        hdr_id = wait_for_pause(client, "responseStarted")
        if hdr_id:
            client.resolve(hdr_id, {
                "status": 201,
                "headers": [{"name": "X-Probe", "value": "s7g3"}],
            })
            page = wait_for_global(client, "__s7g3")
            checks.append((
                "overridden 201 and X-Probe header reach the page",
                page == f"201|{PAGE.strip()}|{origin}/hdr|s7g3",
                f"page={page[:160]!r}",
            ))
        else:
            checks.append(("hdr pause registered", False, "no pause"))

        # 4. Переопределённые 302 + Location реально редиректят.
        client.call("add_intercept", {
            "id": "s7g3-rd", "phases": ["responseStarted"],
            "url_patterns": [f"{origin}/redir"],
        })
        client.eval_fire(f"({probe_js})('{origin}/redir'); window.__s7g3=''")
        rd_id = wait_for_pause(client, "responseStarted")
        if rd_id:
            client.resolve(rd_id, {
                "status": 302,
                "headers": [{"name": "Location", "value": "/target"}],
            })
            page = wait_for_global(client, "__s7g3")
            checks.append((
                "overridden 302 + Location redirects to /target",
                page == f"200|{TARGET}|{origin}/target|null",
                f"page={page[:160]!r}",
            ))
        else:
            checks.append(("redir pause registered", False, "no pause"))

        # 5. Чужая фаза: `status` на beforeRequestSent-паузе — честная ошибка.
        client.call("add_intercept", {
            "id": "s7g3-ph", "phases": ["beforeRequestSent"],
            "url_patterns": [f"{origin}/ph"],
        })
        client.eval_fire(f"({probe_js})('{origin}/ph'); window.__s7g3=''")
        ph_id = wait_for_pause(client, "beforeRequestSent")
        checks.append(("beforeRequestSent pause registered on /ph", ph_id is not None, f"id={ph_id!r}"))
        if ph_id:
            try:
                client.resolve(ph_id, {"status": 404})
                checks.append((
                    "status on a beforeRequestSent pause rejects honestly",
                    False, "no error raised",
                ))
            except MCPError as e:
                checks.append((
                    "status on a beforeRequestSent pause rejects honestly",
                    "responseStarted" in str(e) and "beforeRequestSent" in str(e),
                    str(e)[:160],
                ))
            finally:
                client.resolve(ph_id, {})
                wait_for_global(client, "__s7g3")

    finally:
        try:
            client.close()
        except Exception:
            pass
        proc.terminate()
        try:
            proc.wait(timeout=10)
        except subprocess.TimeoutExpired:
            proc.kill()
        server.shutdown()

    print("MCP-TOTAL-S7g-3 живая проба")
    failed = 0
    for name, ok, detail in checks:
        mark = "OK  " if ok else "FAIL"
        if not ok:
            failed += 1
        print(f"  [{mark}] {name}: {detail}")
    print(f"Итог: {len(checks) - failed}/{len(checks)}")
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())
