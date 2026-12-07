#!/usr/bin/env python3
"""Куда уходит время одного длинного тика (PERF-JS-ATTRIBUTION, P3).

Живое окно на один сайт: сэмплер JS-стека (`LUMEN_JS_STALL_SAMPLE_MS`) плюс дерево
фаз движка (`LUMEN_PROFILE_TREE`) и строка задачи (`LUMEN_FRAME_LOG`). Код движка
не меняется, `PAGE_JS` не используется, одна проба — `document.readyState` с
бюджетом 5 с (как у краулера). Итог — `.tmp/js-attribution/<ts>/results.json`.

Пример:
  python scripts/perf/js_tick_attribution.py --observe-s 700
  python scripts/perf/js_tick_attribution.py --only happ-su --observe-s 120
"""
from __future__ import annotations

import argparse
import json
import re
import sys
import time
from pathlib import Path

SCRIPTS = Path(__file__).resolve().parent.parent
REPO = SCRIPTS.parent
sys.path.insert(0, str(SCRIPTS))
import perf_audit as pa  # noqa: E402

DEFAULT_SLUGS = ["cloudpayments-ru", "e1-ru", "happ-su", "magnific-com", "nexon-com"]

TASK_RE = re.compile(r"^\[engine\] task ([0-9.]+)ms \(engine-thread Task, from ([^)]+)\)$", re.M)
FLUSH_RE = re.compile(r"^\[engine\] maybe_flush done ([0-9.]+)ms .*?path=(\w+) dirty_roots=(\d+)", re.M)
SAMPLE_RE = re.compile(r"^\[js-stall\] задача идёт (\d+) мс.*?JS-стек:$")
FRAME_RE = re.compile(r"^\[js-stall\]   #(\d+) (.*?) \((.*):(\d+):(\d+)\)$")
NATIVE_RE = re.compile(r"^\[js-stall\]   native(-time)? ([^ ]+) ×(\d+)(?: ([0-9.]+)ms)?$")
PROFILE_RE = re.compile(r"^\[profile\]\s+([0-9.]+)ms(.*)$")


def parse_log(text: str) -> dict:
    """Строки stderr -> задачи, сэмплы стека и деревья `[profile]`."""
    tasks, samples, dumps = [], [], []
    cur = None
    tree = []
    for line in text.splitlines():
        m = TASK_RE.match(line)
        if m:
            tasks.append({"ms": float(m.group(1)), "caller": m.group(2)})
            continue
        m = SAMPLE_RE.match(line)
        if m:
            cur = {"age_ms": int(m.group(1)), "frames": [], "natives": {}}
            samples.append(cur)
            continue
        if cur is not None:
            m = FRAME_RE.match(line)
            if m:
                cur["frames"].append({"fn": m.group(2), "script": m.group(3),
                                      "line": int(m.group(4)), "col": int(m.group(5))})
                continue
            m = NATIVE_RE.match(line)
            if m:
                name = m.group(2)
                calls = int(m.group(3))
                ms = float(m.group(4) or 0.0)
                prev = cur["natives"].get(name, (0, 0.0))
                if m.group(1) == "-time":
                    cur["natives"][name] = (prev[0], max(prev[1], ms))
                else:
                    cur["natives"][name] = (max(prev[0], calls), prev[1])
                continue
            if not line.startswith("[js-stall]"):
                cur = None
        m = PROFILE_RE.match(line)
        if m:
            ms, rest = float(m.group(1)), m.group(2)
            depth = max(0, (len(rest) - len(rest.lstrip(" ")) - 2) // 2)
            if depth == 0 and tree:
                dumps.append(tree)
                tree = []
            tree.append({"depth": depth, "name": re.sub(r" ×\d+$", "", rest.strip()), "ms": ms})
    if tree:
        dumps.append(tree)
    return {"tasks": tasks, "samples": samples, "dumps": dumps,
            "flushes": [{"ms": float(m.group(1)), "path": m.group(2), "roots": int(m.group(3))}
                        for m in FLUSH_RE.finditer(text)]}


def short(script: str) -> str:
    """Имя скрипта без origin: у обфусцированных блобов это `path:1:234`."""
    s = re.sub(r"^https?://[^/]+", "", script or "")
    return s if len(s) <= 70 else "…" + s[-69:]


def aggregate(log: dict, interval_ms: int) -> dict:
    """Стек -> вес статьи (сэмпл ≈ интервал), деревья -> секунды по корням и их детям."""
    groups: dict[tuple, int] = {}
    for s in log["samples"]:
        key = tuple(f"{f['fn']} @ {short(f['script'])}:{f['line']}" for f in s["frames"][:3])
        groups[key] = groups.get(key, 0) + 1
    stacks = [{"frames": list(k), "n": n, "s": round(n * interval_ms / 1000.0, 1)}
              for k, n in sorted(groups.items(), key=lambda kv: -kv[1])]
    roots: dict[str, float] = {}
    kids: dict[tuple[str, str], float] = {}
    for d in log["dumps"]:
        root = d[0]["name"]
        roots[root] = roots.get(root, 0.0) + d[0]["ms"]
        for row in d[1:]:
            if row["depth"] == 1:
                kids[(root, row["name"])] = kids.get((root, row["name"]), 0.0) + row["ms"]
    # native-time в снимках накопительный: статьи — приращения между соседними снимками
    native: dict[str, float] = {}
    prev: dict[str, tuple[int, float]] = {}
    for s in log["samples"]:
        for name, (calls, ms) in s["natives"].items():
            pc, pms = prev.get(name, (0, 0.0))
            native[name] = native.get(name, 0.0) + max(0.0, ms - pms)
            prev[name] = (calls, ms)
    top_tasks = sorted(log["tasks"], key=lambda t: -t["ms"])[:5]
    return {
        "tasks": top_tasks,
        "flush_total_s": round(sum(f["ms"] for f in log["flushes"]) / 1000.0, 1),
        "flushes": len(log["flushes"]),
        "flush_paths": {p: sum(1 for f in log["flushes"] if f["path"] == p)
                        for p in {f["path"] for f in log["flushes"]}},
        "samples": len(log["samples"]),
        "stacks": stacks[:10],
        "profile": [{"root": r, "s": round(ms / 1000.0, 2),
                     "children": sorted(({k[1]: round(v / 1000.0, 2) for k, v in kids.items() if k[0] == r}).items(),
                                        key=lambda kv: -kv[1])[:12]}
                    for r, ms in sorted(roots.items(), key=lambda kv: -kv[1])[:10]],
        "native_s": {k: round(v / 1000.0, 1) for k, v in
                     sorted(native.items(), key=lambda kv: -kv[1])[:10]},
    }


def _value(r):
    """eval отдаёт JSON-сериализацию значения: развернуть строку до 3 раз."""
    val = (r.get("structuredContent") or {}).get("result") if isinstance(r, dict) else r
    for _ in range(3):
        if not isinstance(val, str):
            break
        try:
            val = json.loads(val)
        except json.JSONDecodeError:
            break
    return val


def observe(br, url: str, observe_s: float, dwell_s: float, poll_s: float) -> dict:
    """Навигация и ожидание: одна проба `document.readyState` с бюджетом 5 с."""
    t0 = time.monotonic()
    br.mcp.tool("new_tab", {"url": url})
    ready_at = None
    busy: list[dict] = []
    errors: list[str] = []
    while time.monotonic() - t0 < observe_s:
        try:
            state = _value(br.mcp.tool("eval", {"code": "document.readyState", "timeout_ms": 5000}))
            if state == "complete":
                ready_at = ready_at if ready_at is not None else time.monotonic() - t0
                if time.monotonic() - t0 - ready_at >= dwell_s:
                    break
        except RuntimeError as e:
            msg = str(e)[:300]
            if "engine thread busy" in msg:
                busy.append({"t": round(time.monotonic() - t0, 1), "msg": msg})
            else:
                errors.append(msg)
        time.sleep(2.0 if ready_at is not None else poll_s)
    ages = [float(m.group(1)) for b in busy if (m := re.search(r"for ([0-9.]+) s", b["msg"]))]
    return {"observed_s": round(time.monotonic() - t0, 1),
            "ready_at_s": round(ready_at, 1) if ready_at is not None else None,
            "busy_n": len(busy), "busy_max_age_s": max(ages) if ages else None,
            "busy_last": busy[-3:], "probe_errors": errors[:3]}


def run_site(exe: Path, slug: str, url: str, out: Path, args) -> dict:
    pa.EXTRA_ENV.update({
        "LUMEN_JS_STALL_SAMPLE_MS": str(args.interval_ms),
        "LUMEN_NATIVE_CALL_STATS": "1",
        "LUMEN_PROFILE_TREE": "1",
        "LUMEN_FRAME_LOG": "1",
        "LUMEN_STALL_DUMP_DIR": str(out / "stall-dump"),
        "LUMEN_NO_ADBLOCK": "1",
    })
    site_dir = out / slug
    site_dir.mkdir(parents=True, exist_ok=True)
    br = pa.LiveBrowser(exe, site_dir, timeout=60, tag=slug)
    try:
        obs = observe(br, url, args.observe_s, args.dwell, args.poll)
    finally:
        try:
            br.proc.terminate()
            br.proc.wait(timeout=10)
        except Exception:  # noqa: BLE001 — окно уже могло умереть
            br.proc.kill()
        br.hung.stop()
        br.ram.stop()
        br.os.stop()
    text = "".join(p.read_text(encoding="utf-8", errors="replace")
                   for p in sorted(site_dir.glob(f"live.stderr.{slug}.*.log")))
    log = parse_log(text)
    return {"slug": slug, "url": url, **obs, "agg": aggregate(log, args.interval_ms)}


def selftest() -> None:
    text = "\n".join([
        "[engine] task 465000.00ms (engine-thread Task, from about_to_wait.rs:352)",
        "[engine] maybe_flush done 120.0ms (rect collectors 4.0ms) path=full dirty_roots=900 touched=10 planned=10 pruned_subtrees=0",
        "[js-stall] задача идёт 1000 мс, куча used=1 total=2 external=0 malloced=0, JS-стек:",
        "[js-stall]   native _lumen_flush_styles ×3",
        "[js-stall]   native-time _lumen_flush_styles ×3 800ms",
        "[js-stall]   #0 ad (https://x.test/a.js:1:10)",
        "[js-stall]   #1 timer (https://x.test/a.js:1:5)",
        "[js-stall] задача идёт 2000 мс, куча used=1 total=2 external=0 malloced=0, JS-стек:",
        "[js-stall]   native-time _lumen_flush_styles ×4 1500ms",
        "[js-stall]   #0 ad (https://x.test/a.js:1:10)",
        "[js-stall]   #1 timer (https://x.test/a.js:1:5)",
        "[profile]    120.00ms  maybe_flush",
        "[profile]      90.00ms    flush.collectors",
        "[profile]      20.00ms    flush.pseudo_styles",
        "[profile]     50.00ms  maybe_flush",
        "[profile]      40.00ms    flush.collectors",
    ])
    log = parse_log(text)
    agg = aggregate(log, 1000)
    assert agg["tasks"][0]["ms"] == 465000 and agg["tasks"][0]["caller"] == "about_to_wait.rs:352", agg
    assert (agg["samples"], agg["stacks"][0]["n"], agg["stacks"][0]["s"]) == (2, 2, 2.0), agg
    assert agg["stacks"][0]["frames"][0] == "ad @ /a.js:1", agg["stacks"][0]
    assert agg["flush_total_s"] == 0.1 and agg["flush_paths"] == {"full": 1}, agg
    assert agg["native_s"]["_lumen_flush_styles"] == 1.5, agg
    prof = {p["root"]: p for p in agg["profile"]}
    assert prof["maybe_flush"]["s"] == 0.17, prof
    assert dict(prof["maybe_flush"]["children"]) == {"flush.collectors": 0.13, "flush.pseudo_styles": 0.02}, prof
    print("selftest ok")


def main() -> None:
    ap = argparse.ArgumentParser(description=__doc__.split("\n", 1)[0])
    ap.add_argument("--corpus", type=Path, default=REPO / ".tmp" / "corpus-c-main.txt")
    ap.add_argument("--only", default="", help="slug через запятую; по умолчанию топ-5")
    ap.add_argument("--limit", type=int, default=0)
    ap.add_argument("--exe", type=Path, default=REPO / "target" / "dev-release" / "lumen.exe")
    ap.add_argument("--out", type=Path)
    ap.add_argument("--observe-s", type=float, default=700.0, help="окно наблюдения на сайт")
    ap.add_argument("--dwell", type=float, default=10.0, help="пауза после document_ready")
    ap.add_argument("--poll", type=float, default=15.0, help="шаг пробы, пока страница не готова")
    ap.add_argument("--interval-ms", type=int, default=1000, help="LUMEN_JS_STALL_SAMPLE_MS")
    ap.add_argument("--selftest", action="store_true")
    args = ap.parse_args()
    if args.selftest:
        selftest()
        return
    only = [s for s in args.only.split(",") if s] or DEFAULT_SLUGS
    if args.limit:
        only = only[:args.limit]
    sites = pa.load_corpus(args.corpus, only) if args.corpus.is_file() else []
    if not sites:
        sys.exit(f"корпус {args.corpus} не найден или пуст (--only {only})")
    out = (args.out or REPO / ".tmp" / "js-attribution" / time.strftime("%Y%m%d-%H%M%S")).resolve()
    out.mkdir(parents=True, exist_ok=True)
    results = []
    for slug, url in sites[:args.limit or len(sites)]:
        print(f"[attribution] {slug}: {url}", flush=True)
        rec = run_site(args.exe, slug, url, out, args)
        results.append(rec)
        top = rec["agg"]["tasks"][0] if rec["agg"]["tasks"] else None
        print(f"  tick {top['ms'] / 1000:.0f}с {top['caller'] if top else '—'} · "
              f"busy {rec['busy_n']} · сэмплов {rec['agg']['samples']}", flush=True)
        (out / "results.json").write_text(json.dumps(results, ensure_ascii=False, indent=1), encoding="utf-8")


if __name__ == "__main__":
    main()
