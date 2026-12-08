#!/usr/bin/env python3
"""Живая проба MCP-TOTAL-S3c-1: стор DataTransfer переживает жест.

Стартует локальный http-сервер (проба на реальной http-странице,
docs/how-to-work/probe-method.md §2), поднимает живое окно `--mcp-live-port` и гонит
настоящий drag pointer-примитивами из S3a (pointer_down → pointer_move за
порог → pointer_up) по колее пробы S3a. Проверяет:
  1. `dragstart`: свежий стор пуст, обработчик пишет `text/plain`;
  2. `dragover`: `types` видны, данные спрятаны (protected);
  3. `drop`: обработчик читает то же значение, что написал `dragstart`;
  4. `dragend` закрывает жест: второй dragstart начинается с пустым стором.

Запуск: `python scripts/s3c1_drag_store_probe.py [--binary PATH]`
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

# Элементы в известных точках: src (центр 110,100), dst (центр 440,310).
PAGE = """<!doctype html>
<html><head><title>s3c1 probe</title></head>
<body style="margin:0">
<div id="src" draggable="true"
     style="position:absolute;left:80px;top:80px;width:60px;height:40px;background:#ccc">SRC</div>
<div id="dst"
     style="position:absolute;left:380px;top:280px;width:120px;height:60px;background:#dfd">DST</div>
<script>
var log = [];
var gesture = 0;
var src = document.getElementById('src');
var dst = document.getElementById('dst');
src.addEventListener('dragstart', function(e) {
  gesture++;
  var types0 = Array.prototype.slice.call(e.dataTransfer.types);
  var data0 = e.dataTransfer.getData('text/plain');
  if (gesture === 1) e.dataTransfer.setData('text/plain', 'probe-payload');
  log.push('start' + gesture + ':' + JSON.stringify(types0) + ',' +
           JSON.stringify(data0) + ',dt-new=' + (e.dataTransfer instanceof DataTransfer));
});
dst.addEventListener('dragenter', function(e) { log.push('enter:' + e.dataTransfer.types.length); });
dst.addEventListener('dragover', function(e) {
  var t = Array.prototype.slice.call(e.dataTransfer.types);
  var hidden = e.dataTransfer.getData('text/plain') === '';
  var viaItem = 'unset';
  if (e.dataTransfer.items[0]) {
    e.dataTransfer.items[0].getAsString(function() { viaItem = 'exposed'; });
  }
  if (viaItem === 'unset') viaItem = 'hidden';
  log.push('over:' + JSON.stringify(t) + ',hidden=' + hidden + ',item=' + viaItem);
  e.preventDefault();
});
dst.addEventListener('drop', function(e) {
  e.preventDefault();
  window.probeDrop = e.dataTransfer.getData('text/plain');
  log.push('drop:' + JSON.stringify(window.probeDrop));
});
src.addEventListener('dragend', function() { log.push('end'); });
window.probeLog = function() { return log.join('|'); };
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
    raise RuntimeError(f"lumen --mcp-live-port token not found in {stderr_log}")


class Client:
    """Line-delimited JSON-RPC клиент к `--mcp-live-port` (как в print_to_pdf_probe.py)."""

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


def drag(client: Client) -> None:
    """Настоящий drag: press на src, ход за порог к dst, release над dst."""
    client.call("pointer_down", {"x": 110, "y": 100})
    client.call("pointer_move", {"x": 150, "y": 140})
    client.call("pointer_move", {"x": 300, "y": 220})
    client.call("pointer_move", {"x": 440, "y": 310})
    client.call("pointer_up", {})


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

    tmp = Path(tempfile.mkdtemp(prefix="s3c1-probe-"))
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

        # Жест 1: dragstart сеет payload, drop читает.
        drag(client)
        time.sleep(0.5)
        log1 = json.loads(client.call("eval", {"code": "window.probeLog()"})["structuredContent"]["result"])
        drop1 = json.loads(client.call("eval", {"code": "window.probeDrop"})["structuredContent"]["result"])

        checks.append((
            "dragstart fires on a fresh empty store, handler seeds text/plain",
            "start1:[],\"\",dt-new=true" in log1,
            log1,
        ))
        checks.append((
            "dragenter/dragover: types visible, getData/getAsString hide the data",
            "enter:1" in log1 and "over:[\"text/plain\"],hidden=true,item=hidden" in log1,
            log1,
        ))
        checks.append((
            "drop reads the value dragstart wrote",
            drop1 == "probe-payload" and "drop:\"probe-payload\"" in log1,
            f"drop={drop1!r}",
        ))
        checks.append((
            "dragend closes the gesture",
            log1.rstrip().endswith("end"),
            log1,
        ))

        # Жест 2: стор после dragend уничтожен — новый dragstart начинается пустым.
        drag(client)
        time.sleep(0.5)
        log2 = json.loads(client.call("eval", {"code": "window.probeLog()"})["structuredContent"]["result"])
        drop2 = json.loads(client.call("eval", {"code": "window.probeDrop"})["structuredContent"]["result"])
        checks.append((
            "second dragstart starts with an empty store (old data is gone)",
            "start2:[],\"\",dt-new=true" in log2,
            log2,
        ))
        checks.append((
            "second drop reads nothing (no carry-over)",
            drop2 == "",
            f"drop={drop2!r}",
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
