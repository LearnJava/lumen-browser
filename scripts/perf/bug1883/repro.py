# -*- coding: utf-8 -*-
"""BUG-1883: нативы внутри длинной JS-задачи против тех же вызовов в покое.

Локальная страница (большой DOM + CSS-анимация), одна длинная задача с
мутациями, затем микробенч в покое. Печатает ns/вызов обеих фаз, медиану
кадра из [frame] total за окно задачи и время удержания замка документа
джобом ([engine] job-doc-lock). A/B одним бинарём: старый путь —
LUMEN_NO_JOB_DOC_SNAPSHOT=1. Самопроверка: мутации задачи не потеряны.

Запуск: python scripts/perf/bug1883/repro.py [exe] [N=5000]
"""
import json, re, statistics, sys, time
from pathlib import Path

HERE = Path(__file__).resolve().parent
REPO = HERE.parent.parent.parent
sys.path.insert(0, str(HERE.parent.parent))
sys.stdout.reconfigure(encoding="utf-8")
import perf_audit as pa

OUT = REPO / ".tmp" / "bug1883"
OUT.mkdir(parents=True, exist_ok=True)
EXE = Path(sys.argv[1]) if len(sys.argv) > 1 else REPO / "target/dev-release/lumen.exe"
N_TASK = int(sys.argv[2]) if len(sys.argv) > 2 else 5000

pa.EXTRA_ENV.update({
    "LUMEN_NO_ADBLOCK": "1",
    "LUMEN_FRAME_LOG": "1",
    "LUMEN_NATIVE_CALL_STATS": "1",
    "LUMEN_JS_STALL_SAMPLE_MS": "1000",
})
br = pa.LiveBrowser(EXE, OUT, timeout=300, tag="b1883")
mcp = br.mcp
url = (HERE / "probe.html").as_uri()
mcp.tool("new_tab", {"url": url})
t0 = time.monotonic()
while time.monotonic() - t0 < 60:
    try:
        r = mcp.tool("eval", {"code": "document.readyState", "timeout_ms": 8000})
        if "complete" in str(r):
            break
    except Exception:
        pass
    time.sleep(0.5)
time.sleep(2)

SEL = "[data-mrf-recirculation],[data-dtm-region],[dtm-region]"
# closest (с флашем) и parentNode (без флаша — чистое ожидание замка)
# замеряются раздельно; мутация каждый ход держит страницу грязной.
TASK = """
(() => {
  const el = document.getElementById('leaf');
  const sel = %s;
  for (let i = 0; i < 100; i++) { el.closest(sel); el.parentNode; }
  let c_ns = 0, p_ns = 0, hits = 0;
  const t0 = performance.now();
  for (let i = 0; i < %d; i++) {
    let a = performance.now();
    if (el.closest(sel)) hits++;
    let b = performance.now();
    el.parentNode;
    let c = performance.now();
    c_ns += (b - a) * 1e6; p_ns += (c - b) * 1e6;
    el.setAttribute('data-tick', String(i));
  }
  const dt = performance.now() - t0;
  return JSON.stringify({phase:'task', n:%d, ms:+dt.toFixed(1),
    closest_ns:Math.round(c_ns/%d), parent_ns:Math.round(p_ns/%d), hits});
})()
""" % (json.dumps(SEL), N_TASK, N_TASK, N_TASK, N_TASK)
IDLE = """
(() => {
  const el = document.getElementById('leaf');
  const sel = %s;
  for (let i = 0; i < 200; i++) { el.closest(sel); el.parentNode; }
  let c_ns = 0, p_ns = 0, hits = 0;
  const t0 = performance.now();
  for (let i = 0; i < 20000; i++) {
    let a = performance.now();
    if (el.closest(sel)) hits++;
    let b = performance.now();
    el.parentNode;
    let c = performance.now();
    c_ns += (b - a) * 1e6; p_ns += (c - b) * 1e6;
  }
  const dt = performance.now() - t0;
  return JSON.stringify({phase:'idle', n:20000, ms:+dt.toFixed(1),
    closest_ns:Math.round(c_ns/20000), parent_ns:Math.round(p_ns/20000), hits});
})()
""" % json.dumps(SEL)
# Целостность снимка: все мутации задачи применены, геометрия живая.
CHECK = """
(() => {
  const el = document.getElementById('leaf');
  const r = el.getBoundingClientRect();
  return JSON.stringify({tick: el.getAttribute('data-tick'),
    marked: document.querySelectorAll('[data-tick]').length,
    rect_ok: r.width > 0 && r.height > 0,
    parent_ok: el.parentNode === el.closest('[data-dtm-region]')});
})()
"""

def unwrap(r):
    try:
        return r["structuredContent"]["result"]
    except Exception:
        return str(r)

off0 = br.log_path.stat().st_size
r_task = mcp.tool("eval", {"code": TASK, "timeout_ms": 180000})
off1 = br.log_path.stat().st_size
print("TASK:", unwrap(r_task))
time.sleep(2)
r_idle = mcp.tool("eval", {"code": IDLE, "timeout_ms": 60000})
print("IDLE:", unwrap(r_idle))
chk = unwrap(mcp.tool("eval", {"code": CHECK, "timeout_ms": 30000}))
print("CHECK:", chk)
flat = chk.replace("\\", "")
assert '"tick":"%d"' % (N_TASK - 1) in flat and '"marked":1' in flat \
    and '"rect_ok":true' in flat and '"parent_ok":true' in flat, chk

# Кадры и удержание замка за окно задачи.
chunk = br.stderr_since(off0)
frames = [float(m) for m in re.findall(r"\[frame\] total\s+([\d.]+)ms", chunk)]
if frames:
    print("FRAMES during task: n=%d median=%.2fms p90=%.2fms sum=%.0fms" % (
        len(frames), statistics.median(frames),
        sorted(frames)[int(len(frames)*0.9)], sum(frames)))
else:
    print("FRAMES during task: none")
for ln in chunk.splitlines():
    if "native-time" in ln or "relayout_raf_dirty" in ln or "job-doc-lock" in ln:
        print(ln.strip()[:160])
try:
    br.proc.kill()
except Exception:
    pass
