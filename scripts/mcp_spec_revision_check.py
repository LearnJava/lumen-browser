#!/usr/bin/env python3
"""MCP-STD-S8: детектор новой ревизии спецификации MCP.

Сравнивает последнюю датированную ревизию в `schema/` репозитория
modelcontextprotocol/modelcontextprotocol (там же живёт schema.json,
которую мы вендорим) с ревизией, зафиксированной в
`scripts/mcp_conformance.py` (`DEFAULT_SPEC`) и «паспорте»
docs/how-to-work/automation.md §MCP.

Выход 0 — расхождений нет; выход 1 — в спецификации есть более новая
датированная ревизия (печатает её). Запускается ночной джобой
.github/workflows/mcp-conformance.yml; при красном — открывается issue.

    python3 scripts/mcp_spec_revision_check.py [--json]
"""
from __future__ import annotations

import argparse
import json
import re
import sys
import urllib.request
from pathlib import Path

sys.stdout.reconfigure(encoding="utf-8", errors="replace")

REPO = Path(__file__).resolve().parent.parent
SCHEMA_DIRS_API = (
    "https://api.github.com/repos/modelcontextprotocol/"
    "modelcontextprotocol/contents/schema"
)
REV_RE = re.compile(r"^\d{4}-\d{2}-\d{2}$")


def supported_revision() -> str:
    """Ревизия из DEFAULT_SPEC в mcp_conformance.py — единственный источник."""
    text = (REPO / "scripts" / "mcp_conformance.py").read_text(encoding="utf-8")
    m = re.search(r'DEFAULT_SPEC\s*=\s*"(\d{4}-\d{2}-\d{2})"', text)
    if not m:
        sys.exit("не нашёл DEFAULT_SPEC в scripts/mcp_conformance.py")
    return m.group(1)


def latest_revision() -> str:
    req = urllib.request.Request(
        SCHEMA_DIRS_API,
        headers={"Accept": "application/vnd.github+json",
                 "User-Agent": "lumen-mcp-spec-check"},
    )
    with urllib.request.urlopen(req, timeout=30) as resp:
        entries = json.loads(resp.read().decode("utf-8"))
    revs = sorted(e["name"] for e in entries
                  if e.get("type") == "dir" and REV_RE.match(e.get("name", "")))
    if not revs:
        sys.exit("список ревизий schema/ пуст — API изменился?")
    return revs[-1]


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--json", action="store_true", help="машинный вывод")
    args = ap.parse_args()

    supported = supported_revision()
    latest = latest_revision()
    if args.json:
        print(json.dumps({"supported": supported, "latest": latest}))
    else:
        print(f"[i] поддерживаемая ревизия: {supported}")
        print(f"[i] последняя в репозитории спецификации: {latest}")

    if latest > supported:
        print(
            f"[!] новая ревизия спецификации: {latest} > {supported}\n"
            "    Обновите: schema/<rev>/schema.json → crates/mcp/schema/schema-<rev>.json,\n"
            "    DEFAULT_SPEC, baseline и «паспорт» automation.md §MCP.",
            file=sys.stderr,
        )
        return 1
    print("[i] расхождений нет")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
