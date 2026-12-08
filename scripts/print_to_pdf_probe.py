#!/usr/bin/env python3
"""Живая проба MCP-TOTAL-S7h: `print_to_pdf` печатает живой документ.

Стартует локальный http-сервер (проба должна стартовать на реальной
http-странице, docs/how-to-work/probe-method.md §2), поднимает живое окно
`--mcp-live-port`, и проверяет:
  1. `print_to_pdf {path}` создаёт файл, начинающийся с `%PDF`,
     ненулевого размера, с числом страниц >= 1;
  2. страница продолжает работать после печати (глобал жив, eval отвечает);
  3. существующий файл без `overwrite` — ошибка, файл не тронут;
  4. тот же путь с `overwrite: true` — успех, файл перезаписан.

Запуск: `python scripts/print_to_pdf_probe.py [--binary PATH]`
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
<html><head><title>s7h probe</title></head>
<body>
<h1 id="h">MCP-TOTAL-S7h print probe</h1>
<p>Paragraph one for pagination and text.</p>
<script>window.probeSeq = (window.probeSeq || 0) + 1;</script>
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

    tmp = Path(tempfile.mkdtemp(prefix="s7h-probe-"))
    pdf_path = tmp / "probe.pdf"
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

        # Санити: страница жива и имеет JS-контекст.
        probe_seq_before = client.call("eval", {"code": "window.probeSeq"})["structuredContent"]["result"]

        # 1. Печать создаёт %PDF ненулевого размера.
        r1 = client.call("print_to_pdf", {"path": str(pdf_path)})
        data = pdf_path.read_bytes()
        checks.append((
            "print_to_pdf creates %PDF, nonzero size",
            (r1.get("structuredContent") or {}).get("pages", 0) >= 1 and data[:4] == b"%PDF" and len(data) > 0,
            f"pages={(r1.get('structuredContent') or {}).get('pages')} size={len(data)} head={data[:5]!r}",
        ))

        # 2. Страница продолжает работать: тот же документ, тот же живой глобал
        #    (строковый результат eval приходит JSON-кавыченным).
        after = client.call("eval", {"code": "window.probeSeq + ':' + document.title"})["structuredContent"]["result"]
        checks.append((
            "page keeps working after print",
            json.loads(after) == f"{probe_seq_before}:s7h probe",
            f"before={probe_seq_before!r} after={after!r}",
        ))

        # 3. Существующий файл без overwrite — ошибка, файл не тронут.
        try:
            client.call("print_to_pdf", {"path": str(pdf_path)})
            checks.append(("existing file without overwrite errors", False, "no error raised"))
        except RuntimeError as e:
            checks.append((
                "existing file without overwrite errors",
                "already exists" in str(e),
                str(e)[:160],
            ))
        checks.append((
            "file untouched after refusal",
            pdf_path.read_bytes() == data,
            "",
        ))

        # 4. overwrite: true перезаписывает.
        r4 = client.call("print_to_pdf", {"path": str(pdf_path), "overwrite": True})
        data4 = pdf_path.read_bytes()
        checks.append((
            "overwrite: true replaces the file",
            r4.get("structuredContent", {}).get("pages", 0) >= 1 and data4[:4] == b"%PDF" and len(data4) > 0,
            f"pages={r4.get('structuredContent', {}).get('pages')} size={len(data4)}",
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
