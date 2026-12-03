# Commands reference

> Build-speed tuning (profiles, sccache, linker, planned optimizations and their benchmarks) — see [docs/how-to-work/build-speed.md](build-speed.md).

## Core commands

```bash
# Fast check (no linking) — 1-2 sec.
cargo check -p lumen-layout

# Tests for a specific crate.
cargo test -p lumen-font

# lumen-js compiles its tests only with the V8 backend (`cargo test --workspace` enables the feature itself).
cargo test -p lumen-js --features v8-backend --lib -- <filter>

# Integration tests on bundled Inter.
cargo test -p lumen-font --test inter_real_font

# Strict clippy (warnings = errors). Required once, before the closing commit (not WIP).
cargo clippy -p lumen-layout --all-targets -- -D warnings

# Run browser with test page.
cargo run -p lumen-shell -- samples/page.html

# Empty window.
cargo run -p lumen-shell

# Headless dump modes (no winit / wgpu). Result to stdout, diagnostics to stderr.
cargo run -p lumen-shell -- --dump-source samples/page.html
cargo run -p lumen-shell -- --dump-layout samples/page.html
cargo run -p lumen-shell -- --dump-display-list samples/page.html

# ASCII glyph rasterization preview.
cargo run --example preview -p lumen-font

# Pipeline benchmark (decode → parse → layout → paint). Default 100 iters; override with LUMEN_BENCH_ITERS=...
cargo run -p lumen-bench --release

# Per-frame paint profiling in the live window (diagnostics, zero cost when off).
#   LUMEN_FRAME_LOG=1 — per-frame summary to stderr: `[frame] paint …` (active backend —
#                       wgpu by default: content/overlay/flush/swap timings + command counts) and
#                       `[frame] total …` (shell: whole RedrawRequested pass).
#   LUMEN_FRAME_LOG=2 — additionally `[frame] top: …` — top-8 DisplayCommand
#                       variants by time per frame (finds the expensive command type).
LUMEN_FRAME_LOG=1 cargo run -p lumen-shell -- samples/page.html

# Ad-hoc call-tree profiling of layout/cascade phases (BUG-284): zero-dependency,
# always compiled in, negligible cost when off (one cached env-var check).
# Prints an indented [profile] tree to stderr on each relayout — see
# crates/core/src/profile.rs and docs/plan/security-performance.md §14.3.
LUMEN_PROFILE_TREE=1 cargo run -p lumen-shell -- samples/page.html

# Live real-site profiling (one browser window, MCP eval, logs -> .tmp/prof-run):
# wraps LUMEN_PROFILE_TREE + LUMEN_FRAME_LOG + LUMEN_PROFILE_DETAIL, waits for
# readyState=complete, prints top [profile] scopes; agg_prof.py aggregates a
# stderr log; probe_collect.py + habr_collect.js dump navigation/resource/
# paint/longtask timing. See scripts/perf/README.md.
python scripts/perf/prof_site.py "https://habr.com/ru/" 90
python scripts/perf/agg_prof.py .tmp/prof-run/live.stderr.prof.0.log

# Real visual profiler with a timeline (Tracy GUI) instead of a printed tree —
# download + start the Tracy GUI app FIRST (https://github.com/wolfpld/tracy),
# then run with the `tracy` feature (NOT in default, adds tracy-client):
cargo run -p lumen-shell --features tracy -- samples/page.html

# Scroll smoothness benchmark: spawns a live window via --mcp-live-port, emulates
# mouse-wheel scrolling down/up, collects the [frame] log and prints avg/p50/max
# frame time + effective FPS. Honors an external LUMEN_FRAME_LOG=2.
python scripts/scroll_perf.py graphic_tests/1000000-final.html --ticks 25

# MT stall baseline (ADR-016 M2.2c-0): does a JS busy-loop freeze scroll today?
# Scrolls samples/mt-busy-loop.html (200ms CPU burn per rAF) and timestamps each
# [frame] line as it arrives, reporting the DELIVERED cadence — inter-frame gap
# p50/p95/max, delivered FPS, scroll_y travel — which scroll_perf.py's paint-bound
# FPS ceiling can't see. Baseline today: ~2.4 fps, ~404ms gaps (frozen). Control:
# edit BUSY_MS=0 in the page → ~28 fps. This is the number M2.2c must beat.
python scripts/mt_stall_bench.py --secs 6

# Per-test comparison of two WPT corpus-run snapshots (both need `ids_file`, which
# `run_corpus.py --run-json` writes next to the snapshot): which tests got worse /
# better, with the status transition and score delta. --prefix narrows to a
# subdirectory, --min-delta drops noise, --json is machine-readable. Format and
# the full-run recipe — docs/wpt/pass-rate.md §«Файл результатов по тестам».
python tests/wpt/run_diff.py docs/wpt/runs/A.json docs/wpt/runs/B.json --prefix css/css-break

# Memory budget of a full WPT run (WPT-RUN-18). --processes auto = browsers per lane from
# free RAM: (free - --min-free-gb) / (1.5 GB x lanes), at most the CPU count. --min-free-gb
# (soft floor, 6) is a gate before each shard; --kill-free-gb (hard floor, 2) is the watchdog:
# below it the biggest lumen of the run is killed (its test -> CRASH, rss-cap-kills.jsonl
# reason `low-free`). The tests listed in tests/wpt/heavy_tests.txt run last in one
# `heavy lane` on 2 browsers (--no-heavy-lane folds them back, --heavy-tests FILE swaps the
# list). tests/wpt/serial_tests.txt (indexedDB.databases() readers) runs after it on 1 browser
# on an emptied <binary dir>/data/idb; the store is also emptied before every run
# (--keep-idb: no, --no-serial-lane / --serial-tests FILE as above).
# mem-log.tsv in --out-dir has free RAM, swap and browser RSS every 10 s. Recipe and
# before/after numbers — docs/wpt/pass-rate.md §«Память полного прогона».
python tests/wpt/run_corpus.py --all --parallel-shards 3 --processes auto --shared-queue \
    --batch-small 150 --max-browser-gb 4 --min-free-gb 6 --kill-free-gb 2

# Green regression suite (~26k ids, ~2-3 h): only ids that scored 1.0 in the last
# verification run — tests/wpt/green_ids.txt. Denominator is exactly the file, not
# the corpus; this is a regression gate, not a pass-rate headline. Recipe and
# regeneration rules — docs/wpt/pass-rate.md §«Зелёный регрессионный набор».
python tests/wpt/run_corpus.py --only-ids tests/wpt/green_ids.txt \
    --parallel-shards 2 --processes 3 --batch-small 150 --shared-queue \
    --max-browser-gb 3 --min-free-gb 2 --kill-free-gb 1.5 \
    --run-json docs/wpt/runs/<date>-green.json
```

---

## Token efficiency rules

**One task — one session.** Start a new chat for each task. Long sessions accumulate context — every message costs more as the session grows. Use `/compact` if the session grew large but the task isn't finished yet.

**No verification reads after edits.** Don't ask to re-read a file after Edit/Write — the tool reports failure if something went wrong. Verify correctness with `cargo check`, not by re-reading.

**One cargo run — one log file.** Never re-run a cargo command just to apply a different filter to its output — every re-run pays the full check/test again. Run once, redirect to the project `.tmp/` dir (gitignored), then grep the file as many times as needed:

```bash
mkdir -p .tmp
cargo clippy -p lumen-layout --all-targets -- -D warnings > .tmp/clippy.log 2>&1
tail -5 .tmp/clippy.log
grep -E "^error" .tmp/clippy.log      # re-filter for free
```

**Gate discipline — when to run what.** During iteration: `cargo check -p <crate>` only. A WIP commit (task unfinished, pushed to the task branch for a handoff) needs `cargo check -p <crate>` and, if useful, `cargo test -p <crate> -- <module>`. Right before the closing commit, **once**, take the row that matches the diff — a heavier row includes the lighter ones:

| The diff | Gate before the closing commit |
|---|---|
| No crate under `crates/` — docs, `scripts/`, config | nothing from cargo; when the diff touches a `.md` — `python scripts/docs_site.py check` ([`docs/how-to-work/doc-sync.md`](doc-sync.md) §Per change type) |
| One crate, no public-API change (function bodies, private items, constants, tests) | `cargo clippy -p <crate> --all-targets -- -D warnings` + `cargo test -p <crate>` — the whole crate, not a `-- <module>` filter |
| A public-API change (`pub` items, signatures, types, a crate's features or dependencies) or two or more crates | clippy of every touched crate + `scripts/scoped-test.sh` (touched crates and their reverse dependencies) |
| Workspace level — `[workspace.lints]`, toolchain, `workspace-hack`, a mass version bump | `cargo clippy --workspace --all-targets -- -D warnings` + `scripts/scoped-test.sh` |

A public-API change is read off the diff: added or removed lines that start with `pub ` outside test modules, or a changed `Cargo.toml`. The rows differ because the tools answer different questions. Workspace clippy catches a cross-crate build break, so it has nothing to find when no `pub` surface moved. `scripts/scoped-test.sh` compiles the test binaries of every crate above the touched one — for `lumen-network` that is `lumen-driver`, `lumen-shell` and the rest, tens of minutes — so it is paid for when dependents can be affected; their unit tests also run in CI on `main` after the push ([docs/how-to-work/git-workflow.md](git-workflow.md) §The local gate is NOT replaced by CI).

On top of the row, whenever the diff touches a `.md` — in any row, not only the first one: `python scripts/docs_site.py check`; a broken link is fixed before the closing commit, because after the merge only the server catches it (job `Doc drift`). On top of the row: `python graphic_tests/dump_golden.py` when the diff can alter the display list or the layout dump (render-path crates — `lumen-layout`, `lumen-paint`, `lumen-css-parser`, `lumen-html-parser`, `lumen-dom`, the shell's render code); the full `python graphic_tests/run.py --continue-on-fail` with regenerated goldens **in the same commit** when it can move pixels ([docs/how-to-work/graphic-tests.md](graphic-tests.md)). Network, JS, tooling, Python and docs run neither.

Whatever the row, run gates **synchronously in the foreground** (Bash `timeout: 600000`), never as background tasks: background output files buffer through pipes, look empty for the whole run, and provoke minutes of polling plus a duplicate run of the same command. `/lumen-task-finish` applies this matrix in its steps 1–2 — don't run its rows manually before or after it.

**Long *iteration* runs are the opposite case — background them.** A gate blocks: you cannot proceed without its verdict, so you wait for it in the foreground. A long build/test you don't need the answer to *right now* (a baseline build, a `--no-run` test build, a full graphic pipeline) should go to the background with the Bash tool's `run_in_background: true`, so the harness notifies you on exit and you keep working meanwhile.

What this replaces: `cmd & ... sleep 540; check-log` — the anti-pattern that ate **76 of 188 minutes** in the session of 2026-07-27 (9 poll cycles; one `sleep 900` hit the tool's 600 s ceiling, another slept 500 s past a result that was already there). Rules:

- Never combine the two mechanisms: `cmd &` **plus** `run_in_background` silently kills the process.
- Don't poll a background job with `sleep`. Wait for the completion notification; if you must peek, `Read` the output file once — but note it buffers and usually looks empty until the command exits.
- Two exceptions that must stay in the foreground: the final gates (above) and the **full graphic pipeline** — gdigrab captures the desktop, so a backgrounded run has no focused window and TEST-00 fails with "magenta marker not found", cascading to every test (verified 2026-07-27).
- Don't hand-run the expensive crate tests before a row with `scripts/scoped-test.sh`: it runs them again. A manual `cargo test -p lumen-shell` cost 17 minutes that the gate then repeated. In the single-crate row the crate's own tests are the gate — run them once, at the closing commit. Targeted tests (`-- <module>`) on the crate you touched are fine at any time.

**Docs-only changes don't pay for a worktree.** A full `git worktree add` here copies the whole code tree — 126 983 files, 42 minutes on Windows (measured 2026-11-02); a plan, a `STATUS-*` pointer or a `docs/state/ROADMAP.md` row needs only `docs/`, `scripts/` and the root files. Recipe — [`docs/how-to-work/git-workflow.md`](git-workflow.md) §Worktree isolation, "Docs-only changes".

**Precise task descriptions upfront.** Before describing a bug or task, grep/read to find the exact location first. Include file:line so the next session doesn't re-search:

```
crates/engine/layout/src/style.rs:248 — compute_style,
margin: auto doesn't account for containing block width
```

**Use dump modes before reading source.** 5 lines of dump output often replace reading 3-4 source files:

```bash
# layout bugs (box model, margin, padding, inline flow):
cargo run -p lumen-shell -- --dump-layout samples/page.html 2>&1 | grep -A2 "margin\|padding"

# paint/rendering bugs (colors, order, display list):
cargo run -p lumen-shell -- --dump-display-list samples/page.html 2>&1 | grep -A2 "FillRect\|Text"
```

**"What can the browser do?" → read `docs/state/CAPABILITIES.md` only.** It is the single source of truth for shipped capability, verified against code and grouped by subsystem. Do NOT re-read `docs/plan/phases.md`, `docs/plan/lumen-plan.md`, or `docs/state/STATUS-PN.md` for this — they track *intent* and *task queues* and drift from code. Keep `docs/state/CAPABILITIES.md` true to code: update it in the same commit as any feature merge.

**docs/plan/ reading rule:**
- **DO read if you need:** `docs/plan/architecture.md` (§1 Principles, §5 Dependency policy), `docs/plan/knowledge.md` (§12 Unique features), `docs/decisions/ADR-*.md`
- **DON'T read:** `docs/plan/phases.md` / `docs/plan/lumen-plan.md` markers (use `docs/state/CAPABILITIES.md` for what's done). Task status → `docs/state/ROADMAP.md` + `docs/state/STATUS-PN.md`; implementation chronology → `git log`

**Grep instead of reading whole files.** Use targeted grep before opening large files:

```bash
# Open tasks in any crate:
grep "OPEN" docs/state/BUGS.md

# Find bugs by ID:
grep "BUG-042" docs/state/BUGS.md

# Find symbol by name:
grep "LayoutBox" SYMBOLS.md     # generate first: python scripts/gen_symbols.py
```

**SYMBOLS.md — symbol index.** Auto-generated index of every `pub fn/struct/enum/trait/type` with `file:line`. `grep "SymbolName" SYMBOLS.md` → `Read file offset=<line> limit=30`. **Generated and gitignored** (2026-08-31) — if the file is absent or stale in your worktree, run `python scripts/gen_symbols.py` (~2 s). Nothing to commit.

---

## Cargo output rules

Scope by *when*, not by role. **During work — always `-p <crate>`, never `--workspace`.** Two cases run the full pass, and only these two: the final gate inside `/lumen-task-finish` (step 1, see "Gate discipline" above — it doubles as the cross-crate build check that lets the test step stay scoped) and P5's periodic health sweep, where the full pass is the role's purpose.

- **Success** — one line: `cargo check OK`, `Clippy clean`, `All tests passed (23/23)`.
- **Build/clippy failure** — show each full `error[...]` block (message + file:line + code + help lines), skip all `warning[...]` blocks entirely.
- **Test failure** — show test name + first 10 lines of panic output, skip the rest.

---

## Detecting the OS at session start

Run this once at the beginning of each session to know which OS you're on:

```bash
uname -s 2>/dev/null || echo "Windows"
```

- Output starts with `Linux` → you're on Linux (CI, WSL, remote server).
- Output is `Windows` or the command fails → you're on Windows (Git Bash, MSVC toolchain).

Behaviour that differs by OS:

| | Windows (Git Bash) | Linux |
|---|---|---|
| `cargo` PATH | may need `export PATH="$HOME/.cargo/bin:$PATH"` (see below) | available by default |
| screenshot tool | `ffmpeg` gdigrab (see `utils/`) | not available; skip graphic tests |
| child process tracking | full (orchestrator) | limited — no auto window open, use tmux |

---

## PATH note (Windows + Git Bash)

If `which cargo` finds nothing in Git Bash (some machines do not put `~/.cargo/bin` on its PATH), add it before any `cargo` command:

```bash
export PATH="$HOME/.cargo/bin:$PATH"
```

Not needed in cmd / PowerShell — PATH is correct there.

## Build cost

Measured 2026-10-14..18 from the S1 session logs (721 cargo/test calls, ~17 h of build time; method and the rest — [`docs/how-to-work/build-speed.md`](build-speed.md) §7).

- **Gate once, at the closing commit.** A WIP commit (task unfinished, pushed to the task branch for a handoff) needs `cargo check -p <crate>` and, if useful, `cargo test -p <crate> -- <module>` — no clippy, no `scripts/scoped-test.sh`. Measured: `scoped-test.sh` averaged 226 s over 52 calls, `clippy -p lumen-shell --all-targets` 197 s over 16.
- **One compiling session at a time.** With a second session building, the median clippy went 23 s → 76 s and the mean test run 81 s → 165 s. Don't run two cargo-heavy sessions together. Splitting the 8 cores with `CARGO_BUILD_JOBS` (for example 5 + 3) is an untested alternative and is not set in `.cargo/config.toml`.
- **`dev-release` only for a binary** you need (A/B comparison, `--screenshot`, `--dump-layout`). 32 `dev-release` builds of `lumen-shell` averaged 190 s. A pure layout check is `cargo test -p lumen-layout -- <module>`.
- **A rustc crash mid-gate (`0xc0000409` in `try_mark_green`) poisons the incremental/sccache state of every crate that was compiling at that moment** — later reruns fail with phantom `rust-lld: undefined symbol: anon.<hash>…` link errors in crates nobody touched, and `cargo clean -p <failing-crate>` is whack-a-mole (HTTP-AUTH-LIVE-2, 2026-12-03: three gate reruns lost). Remedy: rerun the gate with sccache bypassed — `RUSTC_WRAPPER= scripts/scoped-test.sh` (plain rustc reuses the good artifacts and rebuilds only the poisoned ones, deterministically).
- **Over ~2 minutes → `run_in_background: true`, never `sleep` polling** (rule above). 45 calls hit the 600 s tool ceiling; sleep-polling took 72–177 min per night.
