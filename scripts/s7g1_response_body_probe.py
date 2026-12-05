#!/usr/bin/env python3
"""Живая проба MCP-TOTAL-S7g-1: request-id сети и `get_response_body`.

Стартует локальный http-сервер (проба должна стартовать на реальной
http-странице, docs/how-to-work/probe-method.md §2), поднимает живое окно
`--mcp-live-port`, и проверяет:
  1. `resource://network` несёт `request_id` (`req-N`) у строки навигации;
  2. `get_response_body {request_id}` возвращает base64, декодируемое
     до точного тела страницы;
  3. повторное чтение — то же тело (чтение повторяемое);
  4. неизвестный id — честная ошибка «нет тела».

Запуск: `python scripts/s7g1_response_body_probe.py [--binary PATH]`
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
<html><head><title>s7g1 probe</title></head>
<body>
<h1 id="h">MCP-TOTAL-S7g-1 response body probe</h1>
<p>UNIQUE-BODY-MARKER-s7g1</p>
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
    raise RuntimeError(f"lumen --mcp-live-port token not found in {stderr_log}")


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
            raise RuntimeError(f"{method}: {resp['error']}")
        result = resp.get("result") or {}
        if result.get("isError"):
            raise RuntimeError(f"{method}: {result.get('content')}")
        return result

    def call(self, name: str, arguments: dict) -> dict:
        return self._raw_call("tools/call", {"name": name, "arguments": arguments})

    def read_resource(self, uri: str) -> str:
        result = self._raw_call("resources/read", {"uri": uri})
        return result["contents"][0]["text"]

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

    tmp = Path(tempfile.mkdtemp(prefix="s7g1-probe-"))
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

        # BUG-1861: панельный лог чистится при установке страницы, parse-time
        # запросы (включая саму навигацию) в нём не оседают. Прецедент S5a:
        # инициируем fetch из страницы после document_ready — он идёт через
        # тот же chokepoint и остаётся в логе. Fire-and-forget: завершение
        # fetch'а доказывают сама строка лога и тело в кольце.
        client.call("eval", {"code": "fetch('/probe.html').then(r => r.text())"})

        # 1. resource://network несёт request_id у строки fetch'а.
        entries: list[dict] = []
        fetched: list[dict] = []
        request_id = None
        deadline = time.monotonic() + 10
        while time.monotonic() < deadline:
            fetched = [
                e for e in entries
                if "/probe.html" in e.get("url", "") and e.get("request_id")
            ]
            if fetched:
                request_id = fetched[-1]["request_id"]
                break
            time.sleep(0.25)
            entries = json.loads(client.read_resource("resource://network"))

        if request_id:
            checks.append((
                "resource://network carries request_id on the fetch line",
                bool(request_id) and request_id.startswith("req-"),
                f"entries={len(entries)} fetched={len(fetched)} request_id={request_id!r}",
            ))

            # 2. Тело декодируется до точного тела страницы.
            r = client.call("get_response_body", {"request_id": request_id})
            body_obj = (r.get("structuredContent") or {}).get("body") or {}
            decoded = base64.b64decode(body_obj.get("value", ""))
            checks.append((
                "get_response_body decodes to the exact page body",
                body_obj.get("type") == "base64" and decoded == PAGE.encode(),
                f"type={body_obj.get('type')!r} len={len(decoded)} match={decoded == PAGE.encode()}",
            ))

            # 3. Повторное чтение — то же тело.
            r2 = client.call("get_response_body", {"request_id": request_id})
            checks.append((
                "repeated read returns the same body",
                r2.get("structuredContent", {}).get("body", {}).get("value") == body_obj.get("value"),
                "",
            ))

        # 4. Неизвестный id — честная ошибка.
        try:
            client.call("get_response_body", {"request_id": "req-nope"})
            checks.append(("unknown id errors", False, "no error raised"))
        except RuntimeError as e:
            checks.append((
                "unknown id errors",
                "нет тела" in str(e) or "no body" in str(e),
                str(e)[:160],
            ))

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
