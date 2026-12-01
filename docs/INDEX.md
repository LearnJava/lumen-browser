# Documentation index

The full routing table. `CLAUDE.md` keeps only the handful of routes every session needs; everything
else lives here so that it is read on demand, not paid for at every session start.

**One rule, one home.** Each row names the file that *owns* a topic. Other files may link to it but
must not restate it — a restated rule drifts, and the two copies then contradict each other.

## State of the project

| Question | Source |
|---|---|
| What can the browser do right now | `CAPABILITIES.md` — **only** this, not `docs/plan/*` or `STATUS-PN.md` |
| User-facing overview: purpose, capabilities, settings, flags | [`BROWSER-OVERVIEW.md`](BROWSER-OVERVIEW.md) |
| What should I work on | `STATUS-PN.md` — bare `<source>:NN` pointer lines, schema in [`dev-roles.md`](dev-roles.md) §Task tracking schema |
| What to do next: horizons, budgets, queue decisions | [`plan/development-plan-2026-11.md`](plan/development-plan-2026-11.md) |
| Open defects · fixed · per defect | `BUGS.md` · `BUGS-FIXED.md` · `bugs/BUG-NNN-*.md` |
| Task/phase tree | `ROADMAP.md` (one task = exactly one line) · viewers `docs/roadmap-*.html` ([`roadmap-trees.md`](roadmap-trees.md)) |
| CSS property / spec status | `CSS-SPECS.md` |
| Bug priority rules | [`bug-priority.md`](bug-priority.md) |
| Per-crate state, API and traps | [`SUBSYSTEMS.md`](../SUBSYSTEMS.md) → `subsystems/<crate>.md` |
| WPT status and vendoring | [`wpt-status.md`](wpt-status.md) · [`wpt/compat.md`](wpt/compat.md) (compat/ + reftest) · `tests/wpt/VENDOR.md` · [`wpt-vendor-notes/`](wpt-vendor-notes/) |
| Is the browser better than last run (WPT + graphic_tests + bugs, with deltas) | [`quality-report.md`](quality-report.md) (generated) · how to run/read — [`quality-report-howto.md`](quality-report-howto.md) |
| Where Lumen's layout/computed styles differ from Chrome on real sites (node geometry diff, triage) | [`quality/geom-diff-howto.md`](quality/geom-diff-howto.md) · reports `quality/geom-diff-<date>.md` · `scripts/geom_diff.py` |
| What feels wrong in everyday use (UX small-things audit) | [`ux-polish-audit-2026-10.md`](ux-polish-audit-2026-10.md) — an audit, not a tracker |
| Chrome UI design concepts: mockups, user requirements, implementation brief | [`design/proposals-2026-12/README.md`](design/proposals-2026-12/README.md) · brief [`tasks/PRISM.md`](tasks/PRISM.md) · earlier round `design/proposals-2026-11/` |

## Architecture and decisions

| Question | Source |
|---|---|
| What a local change must not break | [`invariants.md`](invariants.md) |
| Architecture, principles, scope | [`plan/architecture.md`](plan/architecture.md) §1, §3 · plan index [`lumen-plan.md`](../lumen-plan.md) |
| Dependency policy (own vs vendored) | [`plan/tech-stack.md`](plan/tech-stack.md) §5 · [ADR-027](decisions/ADR-027-own-vs-vendored-boundary.md) |
| Why a decision was made | [`decisions/`](decisions/) (ADRs) · `DECISIONS.md` (historical, read-only) |
| External research behind decisions (user-facing UX details, site compatibility «level 0») | [`research/`](research/README.md) |
| Site compatibility strategy: identity, trust roots, compat pack, hand-off | [ADR-034](decisions/ADR-034-site-compatibility-strategy.md) · track `COMPAT` in `ROADMAP.md` |
| Browser chrome (UI) architecture | [`shell-ui-architecture.md`](shell-ui-architecture.md) |

## Process

| Question | Source |
|---|---|
| Roles, ownership, task-tracking schema | [`dev-roles.md`](dev-roles.md) |
| Git, worktree pool, merging, task completion | [`git-workflow.md`](git-workflow.md) · skill `/lumen-task-finish` |
| Which docs a change must update | [`doc-sync.md`](doc-sync.md) |
| Style, toolchain, lints, grandfathered debt | [`conventions.md`](conventions.md) · [`lint-policy.md`](lint-policy.md) |
| Reviewing someone's diff | [`REVIEW.md`](../REVIEW.md) |
| Working efficiently as an agent (reads, cargo runs, background jobs) | [`commands.md`](commands.md) §Token efficiency rules |
| Parallel AI workers | [`ai-workers.md`](ai-workers.md) |

## Running, testing, measuring

| Question | Source |
|---|---|
| Commands, gate discipline, cargo output rules | [`commands.md`](commands.md) |
| Automation surfaces (dumps, MCP, BiDi, IPC, CLI flags, env toggles) | [`automation.md`](automation.md) |
| Pixel / graphic tests, the three golden sets | [`graphic-tests.md`](graphic-tests.md) |
| How to probe, how to read a WPT failure | [`probe-method.md`](probe-method.md) |
| Live engine gaps a probe will walk into | [`engine-gaps.md`](engine-gaps.md) — read before writing any probe |
| Conformance measurement | [`conformance-method.md`](conformance-method.md) |
| How to measure and accept a perf change | [`perf-method.md`](perf-method.md) · [`benchmarking-strategy.md`](benchmarking-strategy.md) · [`perf/`](perf/) · real-site corpus C (500 sites) [`perf/corpus-c.md`](perf/corpus-c.md) |
| End-to-end user scenarios on real sites, SPR-w (corpus S) | [`compat-scenarios.md`](compat-scenarios.md) · `scripts/compat_scenarios.py` |
| Testing an external site with Lumen | [`testing-your-site-with-lumen.md`](testing-your-site-with-lumen.md) |
| Fuzzing (Linux/WSL/CI only) | [`fuzz/README.md`](../fuzz/README.md) |
| Build speed · CI | [`build-speed.md`](build-speed.md) · [`ci-offload.md`](ci-offload.md) |
| Release signing, self-update key custody | [`release-signing.md`](release-signing.md) |
| Health-sweep history (P5) | [`HEALTH-LOG.md`](HEALTH-LOG.md) |

## Project skills (`.claude/skills/`)

| Skill | When |
|---|---|
| `/lumen-task-start <name>` | starting a roadmap task — **explicit `/` invocation only** |
| `/lumen-task-finish <name>` | task ready to merge: gates → doc-sync → merge `--no-ff` → push → free the slot |
| `/lumen-add-css-property` | adding a CSS property end to end |
| `/lumen-new-crate <name>` | new crate in the workspace |
| `/lumen-health-check [target]` | P5 maintenance sweep |
| `/lumen-perf-audit` | real-site performance audit (PERF track) |
| `/lumen-queue-refill [roles]` | audit `STATUS-P1…P4` and append Sonnet-sized tasks (append-only; fixes are proposed, not applied) — **explicit `/` invocation only** |

## Nested `CLAUDE.md` files

Loaded by Claude Code only when a session reads files under that directory:

| File | Covers |
|---|---|
| [`crates/js/CLAUDE.md`](../crates/js/CLAUDE.md) | V8-only, the shared shim, per-feature shims |
| [`crates/engine/paint/CLAUDE.md`](../crates/engine/paint/CLAUDE.md) | CPU vs wgpu renderers, golden sets, backend-dependent numbers |
| [`graphic_tests/CLAUDE.md`](../graphic_tests/CLAUDE.md) | pipeline hard rules: foreground run, thresholds, test pages |
