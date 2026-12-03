# Developer roles and workflows

Six parallel developers (6 Claude Code sessions, each in its own `git worktree`). P1–P5 each own a
distinct domain and pick their own next task; P6 is the user-driven urgent lane and owns no domain.

Crates — the full list with per-crate state is [`SUBSYSTEMS.md`](../SUBSYSTEMS.md).

| Developer | Domain | Crates |
|---|---|---|
| **P1** | Feature development: any subsystem from roadmap (source → layout → paint → shell), taken top-down off `STATUS-P1.md`. Finished tracks: DS (design system v3.3, DS-1…DS-19, `docs/design/lumen-v3_3.html`). Engine-root bugs that only the chrome exposes (BUG-333/433/431/343/288) were moved here from P3 on 2026-07-29 so one role owns the whole «engine roots → chrome visuals → chrome interaction» chain. BUG-935 and BUG-286 (ADR-016 relayout/rAF path, live hangs on heavy real pages) were moved here from P3 on 2026-10-01 by user decision — architectural, not point fixes (BUG-286 itself records «P3 scope exhausted, architectural trade-off for P1»). BUG-341 (incremental restyle) is paused by user decision 2026-07-28 — resume only on explicit request. | All crates (coordinated with P2/P4) |
| **P2** | **Reactivated 2026-07-13**: leads P2-wpt (WPT integration via `wptrunner` + WebDriver BiDi, [`wpt-status.md`](wpt-status.md)) and the DEVX dev-tooling track (`docs/automation.md`, ROADMAP.md DEVX-1…6, assigned 2026-07-16). Was reserve 2026-06-18…2026-07-13 (tasks of that period inherited by P1, `STATUS-P1.md`). **Owns the CI track since 2026-08-19** (`docs/ci-offload.md`, ROADMAP.md `CI-5`/`CI-6`/`PERF-7`), handed over by P5 whose role forbids the behaviour changes the tail needs. | `lumen-bidi-server`, `lumen-driver`/`lumen-mcp` (DEVX-5), Python tooling `tests/wpt/` + `graphic_tests/run.py` (DEVX-1/4), `.github/workflows/*` |
| **P3** | **Bug fixes ONLY**: BUGS.md OPEN items, graphic test regressions. **Skip a row marked `OPEN (ДОРАБОТКА → <task>)`** — that record describes functionality that was never implemented, not a defect in implemented code, and is owned by the named `ROADMAP.md` task instead (2026-08-28; see BUGS.md's own legend for why the file is not renamed). | All crates (read-only except bug fixes) |
| **P4** | **CSS properties ONLY**: parsing, ComputedStyle, cascade, end-to-end wiring | `css-parser`, `layout` (style.rs), `paint` (display_list.rs) |
| **P5** | **Code health ONLY**: audit, workspace-clippy, stub/branch/docs/dep sweeps, safe mechanical cleanup | All crates (read-only except trivial clippy fixes in own crate + branch/worktree cleanup) |
| **P6** | **Urgent lane, user-driven** (added 2026-09-09): whatever the user assigns directly, plus field blockers that cannot wait for the owning role's queue. The only role whose queue is filled by decision rather than by domain, so `STATUS-P6.md` mixes sources (`ROADMAP.md:NN`, `BUGS.md:NN`, code `file:line`). Does **not** self-select work: an empty queue means idle — ask the user, never pull a task from another role's list. | All crates, but one item at a time and only the assigned one |

Role notes for a session that starts without the main context: [`roles/P1.md`](roles/P1.md) ·
[`roles/P6.md`](roles/P6.md).

---

## Where work comes from: real sites first (user decision 2026-10-28)

[ADR-034](decisions/ADR-034-site-compatibility-strategy.md) "level 0 — the site works" is the
priority for every queue. A task enters `STATUS-P1…P4.md` only if it is traceable to a real site or
to page-load speed: a cluster from the compat crawl (`docs/tasks/SITES-TRIAGE.md`), a `LOAD-*`
task (`docs/tasks/LOAD.md`), a bug whose GitHub issue names the sites it breaks, or a
user-visible UX defect. WPT and spec corners are a **regression guard**, not a source of work: a
WPT failure is queued only when a site depends on it. The spec-driven pointers that were queued on
2026-10-28 are parked, not deleted — [`plan/queue-frozen-2026-10-28.md`](plan/queue-frozen-2026-10-28.md).

---

## Feature development: P1 and P2 collaboration

**P1 and P2 work on features from the roadmap in parallel.** Coordination:
- **Before starting:** Check `STATUS-P1.md` and `STATUS-P2.md` to avoid duplicate task pickup
- **When reserving a task:** create your `p<N>-…` branch first — the branch's existence is the reservation signal (the STATUS pointer line stays in place)
- **Cross-domain work** (layout + paint): Use separate branches, coordinate via commit messages
- **Crate conflicts:** Check git branches before touching a crate. If conflict, one session delays start

---

## Bug ownership and result rules (owner's decision 2026-12-03, [ADR-037](decisions/ADR-037-measured-site-outcomes.md))

1. **A user-visible result is `done` only with a measurement.** A task that promises "site X opens", "the page shows sooner" or the like closes with a number from the real-site corpus (`scripts/compat_crawl.py`; failure classes in `docs/perf/runs/*compat-triage*`) or, for load speed, an entry in `docs/perf/journal.md`. The corpus is re-crawled weekly by P2 (track `COMPAT-CORPUS`). The headline is the share of corpus sites that open without hangs, blank pages or broken layout — [development-plan](plan/development-plan-2026-11.md) §4 (`CPR-status`, `CPR-render`, `HANG + TIMEOUT`).
2. **Order of work until sites work:** hangs and blank pages → load speed → visible differences from Chrome → gatekeepers (identity, anti-bot, certificates, DRM). A queue line that contradicts the order needs the owner's decision.
3. **The finder fixes a small defect.** A defect met on the way is fixed in the same branch when the fix is local (one crate, no public-API change, about an hour); otherwise it becomes a GitHub issue (`gh issue create --label bug --title "BUG-NNN — <symptom>"`) plus an `OPEN` row in `BUGS.md` linking it, with an optional `// BUG-NNN` comment at the call site, and P3 picks it up.
4. **Finished work is merged within two days** of passing its gate; a branch idle longer is merged by its author or reported to the owner as stuck.
5. **At most two tracks in progress at once**, one of them site compatibility (`LOAD-*`, `SITES-*`, `COMPAT-*`); the owner picks the second.

**P3 workflow:**
1. Run `python graphic_tests/run.py --continue-on-fail` → identify failing tests
2. Pick highest-deviation OPEN item from `BUGS.md`
3. Locate code by targeted grep (or a locally generated `SYMBOLS.md` — `python scripts/gen_symbols.py`); do not read whole files
4. Fix + add regression test + **move** the row from `BUGS.md` to `BUGS-FIXED.md` with status
   `FIXED <date>` and close the GitHub issue with a `FIXED <date>` comment (bug cards are not kept
   since 2026-12-03 — see [`doc-sync.md`](doc-sync.md)), then
   `python scripts/remap_status_pointers.py --apply`
5. `cargo clippy -p <crate> --all-targets -- -D warnings` → targeted `cargo test -p <crate>` → commit → merge `--no-ff` + push ([`git-workflow.md`](git-workflow.md) §Merge and push after every commit)

P3 branch prefix: `p3-bug-<id>`, e.g. `p3-bug023-opacity`.

---

## CSS ownership: P4 only

**P1, P2, P3 do not implement CSS properties.** All CSS work belongs to P4:

- CSS parsing (`css-parser`) — P4
- `ComputedStyle` fields and `apply_declaration()` — P4
- `var()` substitution, `@layer` ordering, cascade — P4
- Wiring stored values to layout algorithms — P4
- Wiring stored values to paint/display-list — P4
- CSS at-rules: `@media`, `@keyframes`, `@container`, `@layer`, `@supports` — P4

**Feature roles write algorithm stubs for P4 to wire.** When a new layout or render primitive is needed:

1. P1/P2 implements the algorithm / GPU primitive
2. Expose a clean Rust interface (function or trait)
3. Add `// CSS: <property-name>` comment marking where P4 should connect
4. **Do not** add the property to `ComputedStyle` or `apply_declaration()` — P4's job

Example split for `float`:
```
P1 writes:  fn lay_out_with_floats(node, floats: &FloatContext)  // CSS: float, clear
P4 writes:  ComputedStyle.float field + apply_declaration("float") + calls lay_out_with_floats
```

Example split for `filter`:
```
P1 writes:  fn apply_filter_pass(cmd: FilterCommand)  // CSS: filter, backdrop-filter
P4 writes:  ComputedStyle.filter field + apply_declaration("filter") + emits FilterCommand
```

**P4 workflow:** When P1/P2 add a `// CSS: <property>` comment, P4 picks it up as a `crates/...:line` pointer line in `STATUS-P4.md`. P4 implements end-to-end, then deletes that pointer line. Async workflow — no pre-coordination required.

---

## Code health: P5 only

**P5 is the periodic-maintenance role.** It does NOT write features (P1/P2), does NOT fix visual/geometry bugs (P3), does NOT implement CSS (P4). P5 keeps the codebase healthy across the noise generated by the other parallel sessions.

P5's mandate is **audit + cheap safe cleanup + filing tasks** — never solo refactoring that changes API or behaviour.

- **Use the `/lumen-health-check <target>` skill** instead of running sweeps by hand. Targets: `full` (default), `clippy`, `stubs`, `branches`, `docs`, `deps`, `dupes`. Trigger phrases and the full alias→action table live in `STATUS-P5.md`.
- **What P5 fixes directly (no separate task):** delete `--merged` branches, prune orphaned worktrees, trivial clippy fixes (unused import, stray `&`) **in its own crate only**. (`SYMBOLS.md` is generated and gitignored since 2026-08-31 — there is no drift left to fix.)
- **What P5 does NOT fix — it files instead:**
  - visual/logic bug → `OPEN` line in `BUGS.md` (next BUG-NNN)
  - duplication / needed refactor → `ROADMAP.md` row + a pointer line (`ROADMAP.md:NN` or code `file:line`) in `STATUS-P1.md`/`STATUS-P2.md`
  - dangling `// CSS:` handoff → `crates/...:line` pointer line in `STATUS-P4.md`
- **Workspace-clippy.** P5 is the only role that runs `cargo clippy --workspace` *as its own task* — the full sweep is its whole point; it catches cross-crate breakage that per-crate checks hide after multi-session merges. Every role also meets it once per task inside `/lumen-task-finish`'s gate ([`commands.md`](commands.md) §Cargo output rules); what is P5-specific is running it standalone and on demand.
- **Branch prefix:** `p5-health-<date>` or `p5-<topic>`. The work folder is the pool slot `p5-work` — the manager starts the session there.

The mandate is **this** section. `STATUS-P5.md` holds the operational half — alias→action table,
the recurring-sweep queue and the per-sweep workflow — in the sectioned format the orchestrator
needs (see the exception under §Task tracking schema).

---

## Urgent lane: P6 only

**P6 exists so that an urgent item does not have to wait behind a domain queue.** It is the only
role the user drives directly; every other role picks its own next task off its own list.

- **How work enters `STATUS-P6.md`:** the user assigns it, or a field probe finds a blocker that
  closes off a whole scenario. Nothing else. P6 never promotes a task from `ROADMAP.md`/`BUGS.md`
  on its own initiative — that would silently take it away from the role that owns it.
- **Mixed sources are deliberate.** P1/P2 read `ROADMAP.md`, P3 reads `BUGS.md`, P4 reads
  `CSS-SPECS.md`; P6's lane is defined by urgency, not by domain, so its pointer lines legitimately
  mix all three plus code `file:line`. This is the second exception to the one-source rule under
  §Task tracking schema (the first is `STATUS-P5.md`'s format).
- **Ownership hand-off is explicit, not implied.** When an item moves into P6's queue, its pointer
  line is **deleted** from the previous role's `STATUS-PN.md` in the same commit. Two queues naming
  one row is the parallel-session collision this repo has already paid for repeatedly.
- **P6 overrides the role fences (`bugs → P3`, `CSS → P4`) only for the item it was handed** — and
  not for anything adjacent to it. Found a second defect while working? File it the normal way
  (`OPEN` row in `BUGS.md`) and keep going, exactly like P1/P2/P4.
- **Branch prefix:** `p6-<topic>`, or `p6-bug-<id>` when the item is a `BUGS.md` row.
  Pool slot: `p6-work` — the manager starts the session there.
- **Not in `scripts/orchestrator.py`'s rotation, by design** — that script schedules the five
  self-directed roles (its `["P1"…"P5"]` lists are hardcoded in ~14 places). P6 is launched from
  `.claude-manager` (session `S6`) or by hand, because a lane fed by user decisions has nothing to
  schedule when the user is not there.

---

## Collaboration rules

- **Domain fences are by kind of work, not by crate.** Bugs → P3, CSS properties → P4, health sweeps →
  P5, tooling/WPT/CI → P2; features (P1) may touch any crate, including `lumen-shell` and `lumen-paint`.
  Two sessions editing one crate coordinate through small, frequently merged commits, not through
  crate ownership.
- **Interface-first.** Cross-role work starts with the owner publishing **types/traits** in a
  dedicated commit. Consumers build against it; the real implementation is a drop-in replacement.
- **Add extension points yourself** (`lumen-core` traits such as `FontProvider`) rather than waiting
  for another role; explain them in the commit body.
- **Handoff to P4.** When a new algorithm needs a CSS property, add a `// CSS: <property>` comment at
  the call site and a `crates/...:line` pointer line in `STATUS-P4.md`. Ship the algorithm; P4 wires
  the CSS independently.

---

## Task tracking schema (invariant)

Three artifacts, strict roles — do not duplicate descriptions across them:

```
ROADMAP.md (one line per task, status ≠ done)   ← master task list for P1/P2 (grep "| <id> " ROADMAP.md)
   │   P3's source list is BUGS.md (OPEN rows); P4's is CSS-SPECS.md (⬜/🟡 rows) + `// CSS:` handoffs.
   │   ROADMAP.md also carries a live-computed summary of CSS-SPECS.md (rows `css-specs-t0`…`t4`,
   │   note = `AUTO:CSS-SPECS:T<N>`, regenerated by gen_roadmap.py) — visibility only, not a work
   │   list. P4 still works directly off CSS-SPECS.md per-property rows, never off these summary rows.
   │
   ├─ STATUS-PN.md: bare pointer lines `<source>:NN`, one per open task, priority top→bottom.
   │     <source> = the role's master list — ROADMAP.md (P1/P2) · BUGS.md (P3) · CSS-SPECS.md (P4);
   │     a code `file:line` (e.g. crates/.../ruby.rs:76) is allowed when the task is anchored in a
   │     `// CSS:` / `// BUG-NNN` handoff rather than a list row. STATUS-P6.md mixes all of them on
   │     purpose — that lane is defined by urgency, not by domain (see §Urgent lane).
   │     NOTHING else — no headers, tables, descriptions, completed tasks, In progress/Recent.
   │     (history lives in git log; readiness in ROADMAP status / CAPABILITIES.md / BUGS.md)
   │     ONE format exception, and it is load-bearing: STATUS-P5.md (see below).
   │
   └─ docs/tasks/<id>.md   ← detailed brief, ONLY for an unimplemented task
```

- **`STATUS-P5.md` is a deliberate exception — do not "fix" it into pointer lines.** P5's work is
  recurrent, not a queue that empties, so the file keeps the old sectioned format (`## In progress`,
  `## Next` with a table, the alias→action table). This is not drift: `scripts/orchestrator.py`
  (`has_tasks`, §"Поддерживает два формата") parses **both** formats, and P5's scheduling depends on
  the `## Next` table being there — emptying the file would make `has_tasks("P5")` return False and
  silently stop the role from ever being scheduled. Change the parser first if this must change.
- **The order inside `STATUS-PN.md` is binding — work it strictly top-down.** It is a dependency
  order, not a wish list: a lower line is frequently the symptom of a higher one, so picking a task
  out of order produces a fix layered on a live defect. Take line 1; if it cannot be started, tell
  the user why and ask — never silently skip to line 2.
- **A task file exists only while the task is unimplemented.** A done task is just a `done` line
  in `ROADMAP.md` — no STATUS line, no task file.
- **`STATUS-PN.md` holds only `<source>:NN` pointer lines** — `<source>` ∈ {ROADMAP.md, BUGS.md,
  CSS-SPECS.md} or a code `file:line`. The `<id>`/task-file link is recovered from that row. Stable
  anchor is the row key (`<id>` in ROADMAP, `BUG-NNN` in BUGS.md, property name in CSS-SPECS.md);
  the `:NN` line number is fragile. Since 2026-08-31 a fixed bug's row **moves** to `BUGS-FIXED.md`
  instead of flipping in place, so closing a bug shifts every pointer below it — the reindex below is
  no longer an occasional chore.
- **Reindex on any row shift (mandatory), and do it with the script:**
  `python scripts/remap_status_pointers.py --apply`. It reads the source file as of `HEAD`, recovers
  the anchor each pointer stood on, finds that anchor in your working copy, and rewrites the numbers
  (all `STATUS-P*.md` files at once; sources you did not touch are skipped). Run it **once, before the
  commit** — it assumes the pointers were correct at `--base`, so a second run over already-fixed
  numbers would resolve them against the wrong anchors. It refuses to guess for a pointer whose bug
  moved to the archive: that one is stale and its line must simply be deleted (protocol step 4) —
  delete it **after** the run, never before: the tool recovers each pointer's anchor from its line
  content, so a pre-deleted line and a re-run over rewritten numbers both desynchronize the pool
  (measured 2026-11-09, BUG-1775 close: pool lost two pointers and had to be rebuilt from HEAD).
  Manual arithmetic (`NN ≥ L → +K`) is still correct but was measured at 194 pointers for P3 alone.
- **On completion:** delete the STATUS-PN.md line → delete (or `## Status: MERGED`) the task file →
  set `ROADMAP.md` status to `done` (run `python scripts/gen_roadmap.py`) → mark
  `CAPABILITIES.md`/`CSS-SPECS.md`/`BUGS.md`. (Full matrix — [`doc-sync.md`](doc-sync.md); the
  closing procedure itself is `/lumen-task-finish`, see [`git-workflow.md`](git-workflow.md)
  §Task completion.)
- Brief format + template: [`tasks/README.md`](tasks/README.md). The schema above is **not** repeated
  there — this section is its only statement.

---

## Reserving a task

Create the feature branch (`p<N>-<id>`) and **push it before the first code edit** —
`bash scripts/task-claim.sh <N> <id>` does the check, the branch and the push in one step (the
session already runs in its slot, so the script only switches the slot to the branch). **The
branch's existence on `origin` is the reservation signal**: a parallel session (possibly on another
machine) sees it only after `git fetch`, and matches it by task id, not by exact branch name
([`git-workflow.md`](git-workflow.md) §Parallel session coordination). A local-only branch reserves
nothing. The `STATUS-PN.md` pointer
line stays put (it is deleted only on completion); there is no "In progress"/"Next" section to move it
between. Keep the working details at hand in `docs/tasks/<id>.md`.
