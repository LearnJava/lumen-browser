# Documentation index

The full routing table. `CLAUDE.md` keeps only the handful of routes every session needs; everything
else lives here so that it is read on demand, not paid for at every session start.

**One rule, one home.** Each row names the file that *owns* a topic. Other files may link to it but
must not restate it — a restated rule drifts, and the two copies then contradict each other.

**Shelves (DOCS-4, 2026-12-03).** Loose documents live by kind, not in the repository root: `docs/state/` — what is done and what is next (roadmap, bug registries, session queues `docs/state/STATUS-P*.md`); `docs/how-it-works/` — architecture, subsystems, the chrome contract; `docs/how-to-work/` — procedures; `docs/reports/` — generated and dated reports; `docs/decisions/`, `docs/plan/`, `docs/tasks/`. The root keeps only `AGENTS.md`, `CLAUDE.md` and `README.md`. A pointer line in a queue is a repository-root path: `docs/state/ROADMAP.md:1420`.

## State of the project

| Question | Source |
|---|---|
| What can the browser do right now | `docs/state/CAPABILITIES.md` — **only** this, not `docs/plan/*` or `docs/state/STATUS-PN.md` |
| What Lumen is: purpose, principles, how to build and run | [`README.md`](../README.md) |
| User-facing overview: purpose, capabilities, settings, flags | [`docs/how-it-works/BROWSER-OVERVIEW.md`](how-it-works/BROWSER-OVERVIEW.md) |
| What should I work on | `docs/state/STATUS-PN.md`: [P1](state/STATUS-P1.md) · [P2](state/STATUS-P2.md) · [P3](state/STATUS-P3.md) · [P4](state/STATUS-P4.md) · [P5](state/STATUS-P5.md) · [P6](state/STATUS-P6.md) — bare `<source>:NN` pointer lines, schema in [`docs/how-to-work/dev-roles.md`](how-to-work/dev-roles.md) §Task tracking schema |
| What to do next: horizons, budgets, queue decisions | [`plan/development-plan-2026-11.md`](plan/development-plan-2026-11.md) |
| Open defects · fixed · per defect | `docs/state/BUGS.md` (one line per open bug, each links its GitHub issue) · [`docs/state/BUGS-FIXED.md`](state/BUGS-FIXED.md) (one line per fixed bug; no bug cards are kept — the write-up is in the issue, or in `git log` for bugs fixed before 2026-12-03) |
| Task/phase tree | `docs/state/ROADMAP.md` (one task = exactly one line) · viewers `docs/roadmap-*.html`, refreshed by the `Roadmap maps` workflow ([`docs/how-to-work/roadmap-trees.md`](how-to-work/roadmap-trees.md)) |
| CSS property / spec status | `docs/state/CSS-SPECS.md` |
| Bug priority rules | [`docs/how-to-work/bug-priority.md`](how-to-work/bug-priority.md) |
| Per-crate state, API and traps | [`docs/how-it-works/SUBSYSTEMS.md`](how-it-works/SUBSYSTEMS.md) → `docs/how-it-works/subsystems/<crate>.md` |
| WPT status and vendoring | [`docs/reports/wpt-status.md`](reports/wpt-status.md) · [`wpt/compat.md`](wpt/compat.md) (compat/ + reftest) · drop analysis [`wpt/drop-1027.md`](wpt/drop-1027.md) · `tests/wpt/VENDOR.md` · [`wpt-vendor-notes/`](wpt-vendor-notes/) · WPT server copy `tools/wptserve/` ([`README`](../tools/wptserve/README.md)) |
| Is the browser better than last run (WPT + graphic_tests + bugs, with deltas) | [`docs/reports/quality-report.md`](reports/quality-report.md) (generated) · how to run/read — [`docs/how-to-work/quality-report-howto.md`](how-to-work/quality-report-howto.md) |
| Where Lumen's layout/computed styles differ from Chrome on real sites (node geometry diff, triage) | [`quality/geom-diff-howto.md`](quality/geom-diff-howto.md) · reports `quality/geom-diff-<date>.md` · `scripts/geom_diff.py` |
| What feels wrong in everyday use (UX small-things audit) | [`docs/reports/ux-polish-audit-2026-10.md`](reports/ux-polish-audit-2026-10.md) — an audit, not a tracker |
| Chrome UI design concepts: mockups, user requirements, implementation brief | [`design/proposals-2026-12/README.md`](design/proposals-2026-12/README.md) · brief [`tasks/PRISM.md`](tasks/PRISM.md) · earlier round `design/proposals-2026-11/` |

## Architecture and decisions

| Question | Source |
|---|---|
| What a local change must not break | [`docs/how-it-works/invariants.md`](how-it-works/invariants.md) |
| Architecture, principles, scope | [`plan/architecture.md`](plan/architecture.md) §1, §3 · plan index [`docs/plan/lumen-plan.md`](plan/lumen-plan.md) |
| Dependency policy (own vs vendored) | [`plan/tech-stack.md`](plan/tech-stack.md) §5 · [ADR-027](decisions/ADR-027-own-vs-vendored-boundary.md) |
| Why a decision was made | [`decisions/`](decisions/) (ADRs) · `docs/decisions/DECISIONS.md` (historical, read-only) |
| External research behind decisions (user-facing UX details, site compatibility «level 0») | [`research/`](research/README.md) |
| Site compatibility strategy: identity, trust roots, compat pack, hand-off | [ADR-034](decisions/ADR-034-site-compatibility-strategy.md) · track `COMPAT` in `docs/state/ROADMAP.md` |
| Browser chrome (UI) architecture | [`docs/how-it-works/shell-ui-architecture.md`](how-it-works/shell-ui-architecture.md) |
| Chrome design contract: what `assets/chrome/chrome.html` may show or do, reserved names, how to add a detail / action / setting / skin, skin folders | [`docs/how-it-works/chrome-contract.md`](how-it-works/chrome-contract.md) (appendix generated by `scripts/gen_chrome_contract.py`) |
| Older implementation plans kept outside `docs/plan/`: shell as driver client (8A.7), CPU-vs-Edge gate, fingerprint unification | [`plans/8A.7-shell-as-driver-client-plan.md`](plans/8A.7-shell-as-driver-client-plan.md) · [`plans/8A.7-phase4-shell-integration-plan.md`](plans/8A.7-phase4-shell-integration-plan.md) · [`plans/cpu-vs-edge-gate.md`](plans/cpu-vs-edge-gate.md) · [`plans/fingerprint-unification-plan.md`](plans/fingerprint-unification-plan.md) |
| Per-context isolation in `BrowserSession`: what a session isolates today and what it does not | [`crates/driver/ISOLATION.md`](../crates/driver/ISOLATION.md) |
| Paint pipeline architectural review (2026-06) | [`docs/reports/paint-pipeline-review-2026-06.md`](reports/paint-pipeline-review-2026-06.md) |

## Process

| Question | Source |
|---|---|
| Roles, ownership, task-tracking schema | [`docs/how-to-work/dev-roles.md`](how-to-work/dev-roles.md) |
| Git, worktree pool, merging, task completion | [`docs/how-to-work/git-workflow.md`](how-to-work/git-workflow.md) · skill `/lumen-task-finish` |
| Which docs a change must update | [`docs/how-to-work/doc-sync.md`](how-to-work/doc-sync.md) |
| Style, toolchain, lints, grandfathered debt | [`docs/how-to-work/conventions.md`](how-to-work/conventions.md) · [`docs/how-to-work/lint-policy.md`](how-to-work/lint-policy.md) |
| Reviewing someone's diff | [`docs/how-to-work/REVIEW.md`](how-to-work/REVIEW.md) |
| Working efficiently as an agent (reads, cargo runs, background jobs) | [`docs/how-to-work/commands.md`](how-to-work/commands.md) §Token efficiency rules |
| Parallel AI workers | [`docs/how-to-work/ai-workers.md`](how-to-work/ai-workers.md) |
| Task orchestrator: automatic Claude Code sessions for P1–P5, one task per session | [`scripts/README.md`](../scripts/README.md) |
| A defect that can only be fixed outside the workspace (an upstream dependency such as `rusty_v8`) | [`upstream-patches/README.md`](upstream-patches/README.md) |

## Running, testing, measuring

| Question | Source |
|---|---|
| Commands, gate discipline, cargo output rules | [`docs/how-to-work/commands.md`](how-to-work/commands.md) |
| Browsing all documentation as a local web site with search: how to launch, shelves, what stays out | [`../scripts/docs_site.py`](../scripts/docs_site.py) module docstring; launcher `docs-site.cmd` in the repo root |
| Why a new document needs a link from its parent page, and what `docs_site.py check` (CI) rejects | [`docs/how-to-work/doc-sync.md`](how-to-work/doc-sync.md) §Per change type · [`docs/how-to-work/lint-policy.md`](how-to-work/lint-policy.md) §5.2 |
| Automation surfaces (dumps, MCP, BiDi, IPC, CLI flags, env toggles) | [`docs/how-to-work/automation.md`](how-to-work/automation.md) · site routes by site set (proxy or direct) [`docs/how-to-work/site-routes.md`](how-to-work/site-routes.md) · Python WebDriver client `tools/webdriver/` ([`README`](../tools/webdriver/README.md)) |
| Pixel / graphic tests, the three golden sets | [`docs/how-to-work/graphic-tests.md`](how-to-work/graphic-tests.md) · what they cover [`graphic_tests/COVERAGE.md`](../graphic_tests/COVERAGE.md) |
| How to probe, how to read a WPT failure | [`docs/how-to-work/probe-method.md`](how-to-work/probe-method.md) |
| Live engine gaps a probe will walk into | [`docs/how-to-work/engine-gaps.md`](how-to-work/engine-gaps.md) — read before writing any probe |
| Conformance measurement | [`docs/how-to-work/conformance-method.md`](how-to-work/conformance-method.md) |
| How to measure and accept a perf change | [`docs/how-to-work/perf-method.md`](how-to-work/perf-method.md) · [`docs/how-to-work/benchmarking-strategy.md`](how-to-work/benchmarking-strategy.md) · [`perf/`](perf/) · real-site corpus C (500 sites) [`perf/corpus-c.md`](perf/corpus-c.md) · bench baseline procedure [`crates/bench/UPDATE.md`](../crates/bench/UPDATE.md) · perf audit of lenta.ru (2026-07) [`docs/reports/perf-audit-lenta-2026-07.md`](reports/perf-audit-lenta-2026-07.md) · handoff note on page-load speed [`docs/state/HANDOFF-PERF.md`](state/HANDOFF-PERF.md) · handoff P2 after the 2026-12-06 SPR-w run [`docs/state/HANDOFF-P2.md`](state/HANDOFF-P2.md) |
| End-to-end user scenarios on real sites, SPR-w (corpus S) | [`docs/how-to-work/compat-scenarios.md`](how-to-work/compat-scenarios.md) · `scripts/compat_scenarios.py` |
| Testing an external site with Lumen | [`docs/how-to-work/testing-your-site-with-lumen.md`](how-to-work/testing-your-site-with-lumen.md) |
| Sample stands for specific defects: repro pages and the question each one answers | [`samples/bug1044-click-miss/`](../samples/bug1044-click-miss/README.md) · [`samples/e2e3-password-toggle/`](../samples/e2e3-password-toggle/README.md) |
| Licenses of the test font fixtures | [`crates/engine/font/tests/fonts/ATTRIBUTION.md`](../crates/engine/font/tests/fonts/ATTRIBUTION.md) |
| Fuzzing (Linux/WSL/CI only) | [`fuzz/README.md`](../fuzz/README.md) |
| Build speed · CI | [`docs/how-to-work/build-speed.md`](how-to-work/build-speed.md) · [`docs/how-to-work/ci-offload.md`](how-to-work/ci-offload.md) |
| Release signing, self-update key custody | [`docs/how-to-work/release-signing.md`](how-to-work/release-signing.md) |
| Health-sweep history (P5) | [`docs/reports/HEALTH-LOG.md`](reports/HEALTH-LOG.md) |

## Project skills (`.claude/skills/`)

| Skill | When |
|---|---|
| [`/lumen-task-start <name>`](../.claude/skills/lumen-task-start/SKILL.md) | starting a roadmap task — **explicit `/` invocation only** |
| [`/lumen-task-finish <name>`](../.claude/skills/lumen-task-finish/SKILL.md) | task ready to merge: gates → doc-sync → merge `--no-ff` → push → free the slot |
| [`/lumen-add-css-property`](../.claude/skills/lumen-add-css-property/SKILL.md) | adding a CSS property end to end |
| [`/lumen-new-crate <name>`](../.claude/skills/lumen-new-crate/SKILL.md) | new crate in the workspace |
| [`/lumen-health-check [target]`](../.claude/skills/lumen-health-check/SKILL.md) | P5 maintenance sweep |
| [`/lumen-perf-audit`](../.claude/skills/lumen-perf-audit/SKILL.md) | real-site performance audit (PERF track) |
| [`/lumen-queue-refill [roles]`](../.claude/skills/lumen-queue-refill/SKILL.md) | audit `STATUS-P1…P4` and append Sonnet-sized tasks (append-only; fixes are proposed, not applied) — **explicit `/` invocation only** |

## Subagents (`.claude/agents/`)

| Agent | Use for |
|---|---|
| [`css-rust-architect`](../.claude/agents/css-rust-architect.md) | CSS architecture and end-to-end CSS property work (css-parser → ComputedStyle/cascade in layout → paint display list), spec-compliance questions, wiring decisions |

## Nested `CLAUDE.md` files

Loaded by Claude Code only when a session reads files under that directory:

| File | Covers |
|---|---|
| [`crates/js/CLAUDE.md`](../crates/js/CLAUDE.md) | V8-only, the shared shim, per-feature shims |
| [`crates/engine/paint/CLAUDE.md`](../crates/engine/paint/CLAUDE.md) | CPU vs wgpu renderers, golden sets, backend-dependent numbers |
| [`graphic_tests/CLAUDE.md`](../graphic_tests/CLAUDE.md) | pipeline hard rules: foreground run, thresholds, test pages |
