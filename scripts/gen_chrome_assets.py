#!/usr/bin/env python3
"""Сборщик assets/chrome/chrome.html из частей — контракт хрома, раздел «Где живут файлы скина»
(docs/how-it-works/chrome-contract.md).

Источник дизайна — части в assets/chrome/base/ и assets/chrome/skins/<name>/;
порядок задаёт assets/chrome/parts.txt (одна часть на строку; пустые строки и
строки с `#` пропускаются). Собранный chrome.html остаётся в дереве: его читают
сборка (crates/chrome/build.rs), зашивка в бинарник (crates/shell/src/chrome_preview.rs),
тесты и скрипты.

    python scripts/gen_chrome_assets.py           перезаписать chrome.html из частей
    python scripts/gen_chrome_assets.py --check   код 1, если chrome.html не равен сборке

Правят части, а не chrome.html: cargo build -p lumen-chrome падает на расхождении
(check_assembled в crates/chrome/build.rs).

Файлы читаются и пишутся побайтово: концы строк не нормализуются.
"""

import argparse
import sys
from pathlib import Path

sys.stdout.reconfigure(encoding="utf-8")

ROOT = Path(__file__).resolve().parent.parent
BASE = ROOT / "assets" / "chrome"
MANIFEST = BASE / "parts.txt"
OUT = BASE / "chrome.html"


def part_paths():
    """Относительные пути частей из parts.txt в порядке сборки."""
    lines = MANIFEST.read_text(encoding="utf-8").replace("\r\n", "\n").split("\n")
    parts = [ln.strip() for ln in lines]
    parts = [p for p in parts if p and not p.startswith("#")]
    if not parts:
        sys.exit(f"{MANIFEST}: нет ни одной части")
    bad = [p for p in parts if p.startswith(("/", "\\")) or ":" in p or ".." in p.replace("\\", "/").split("/")]
    if bad:
        sys.exit(f"{MANIFEST}: части — относительные пути внутри assets/chrome/: {bad}")
    return parts


def assemble():
    data = bytearray()
    for rel in part_paths():
        path = BASE / rel
        if not path.is_file():
            sys.exit(f"нет части {path} ({MANIFEST.name}: {rel})")
        chunk = path.read_bytes()
        if chunk and not chunk.endswith(b"\n"):
            sys.exit(f"{path}: часть должна заканчиваться переводом строки, иначе склеится со следующей")
        data += chunk
    return bytes(data)


def first_diff_line(a, b):
    n = min(len(a), len(b))
    i = next((k for k in range(n) if a[k] != b[k]), n)
    return a[:i].count(b"\n") + 1


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--check", action="store_true",
                    help="код 1, если chrome.html не равен сборке частей; ничего не писать")
    args = ap.parse_args()
    data = assemble()
    count = len(part_paths())
    if args.check:
        if not OUT.is_file():
            sys.exit(f"нет {OUT.name}; запусти python scripts/gen_chrome_assets.py")
        current = OUT.read_bytes()
        if current != data:
            sys.exit(f"{OUT.name} расходится с частями ({MANIFEST.name}): первое расхождение в строке "
                     f"{first_diff_line(current, data)}. Правь часть, а не chrome.html, затем запусти "
                     f"python scripts/gen_chrome_assets.py")
        print(f"OK: {OUT.name} равен сборке {count} частей")
        return
    OUT.write_bytes(data)
    print(f"assets/chrome/chrome.html: собрано {count} частей, {len(data)} байт")


if __name__ == "__main__":
    main()
