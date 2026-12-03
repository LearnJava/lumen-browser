# Doc sync rules

Update docs **in the same commit** as the code change. Never update docs separately.
Do not re-read a whole file to make a small update — use `grep -n` to find the line, then targeted `Read offset=N limit=10` + `Edit`.

---

## Per change type

| Change type | Files to update | What exactly to do |
|---|---|---|
| New feature / capability | `docs/state/CAPABILITIES.md` | `grep -n "<subsystem>\|<keyword>" docs/state/CAPABILITIES.md` → change ⬜/🟡 → ✅ on that line |
| New feature / capability | `docs/how-it-works/subsystems/<crate>.md` | append bullet to **Done** section (file is small — read whole) |
| New feature / capability | `docs/state/STATUS-PN.md` (your role) | delete the completed task's pointer line |
| Bug fixed | `docs/state/BUGS.md` → `docs/state/BUGS-FIXED.md`, the GitHub issue | `grep -n "BUG-NNN" docs/state/BUGS.md` → **move** the row into `docs/state/BUGS-FIXED.md` with `FIXED <date>`, keeping the issue link in the first column (closed rows live in the archive since 2026-08-31 — 548 of 918 rows were closed ones, i.e. 2/3 of a file read in every session), and **close the issue** with a `FIXED <date>` comment (`gh issue close <n> --comment "FIXED <date> (<commit>)"`) — bug cards are not kept since 2026-12-03 (owner's decision, tracks DOCS-3 and DOCS-5 in `docs/state/ROADMAP.md`), then `python scripts/remap_status_pointers.py --apply` — moving a row shifts every `docs/state/STATUS-PN.md` pointer below it. Links to the bug keep pointing at its issue; `python scripts/docs_site.py check` lists broken links in docs (gate, CI), `python scripts/check_doc_links.py` the rest ([`docs/how-to-work/lint-policy.md`](lint-policy.md) §5.2) |
| Bug turns out to be a **feature gap**, not a defect | `docs/state/BUGS.md` + `docs/state/ROADMAP.md` + the GitHub issue + `docs/state/STATUS-P3.md` | status cell → `OPEN (ДОРАБОТКА → <task>)`; add the `docs/state/ROADMAP.md` task row (bug id in its `bugs` column) and re-run `gen_roadmap.py`; add the `доработка` label to the issue (`gh issue edit <n> --add-label доработка`); delete the pointer line from `docs/state/STATUS-P3.md`. **Do not open a second issue** — the record of observations stays where it is |
| CSS property (P4) | `docs/state/CSS-SPECS.md` | `grep -n "<property-name>" docs/state/CSS-SPECS.md` → change ⬜ → ✅ |
| CSS property (P4) | `docs/state/CAPABILITIES.md` | same as "New feature" above |
| New dependency | `docs/plan/tech-stack.md` | append row to the relevant table (permanent or provisional) |
| Architectural decision | `docs/decisions/ADR-NNN.md` | new file from TEMPLATE.md; update `docs/decisions/README.md` index |
| **Live** gotcha found (a trap you can still walk into) | the narrowest file that owns it | subsystem implementation detail → `docs/how-it-works/subsystems/<crate>.md` · trap a probe will hit → `docs/how-to-work/engine-gaps.md` · test/gate trap → `docs/how-to-work/graphic-tests.md` · area-specific rule for agents → the nested `CLAUDE.md` of that directory · **only** if it bites regardless of the task → root `CLAUDE.md` → "Known gotchas", one bullet, 1–2 lines (size-capped by `scripts/check_claude_md.py`) |
| Gotcha's defect **fixed** | wherever the bullet lives | **delete the bullet.** The narrative stays in `git log` (the bug's row in `docs/state/BUGS-FIXED.md` names it); a residual moves into the OPEN bug that tracks it. Do not rewrite it as "~~was~~ — fixed" — that is how `CLAUDE.md`'s gotcha section once reached 163 KB |
| Method lesson learned from a bug (how to probe, what counts as evidence) | `docs/how-to-work/probe-method.md` (perf → `docs/how-to-work/perf-method.md`) | append the rule; keep it about the method, not about the defect |
| Perf slice merged with a transferable lesson | `docs/how-to-work/perf-method.md` | append the rule (one paragraph, slice ref in brackets); per-slice numbers stay in the bug's row of `docs/state/BUGS-FIXED.md` (cards of fixed bugs are not kept) |
| New public API (`pub fn/struct`) | — | `SYMBOLS.md` is generated and **gitignored** (2026-08-31): nothing to commit. Regenerate locally when you use it: `python scripts/gen_symbols.py` |
| Roadmap structure (phase/task) or bug/CSS-module status change | `docs/state/ROADMAP.md` (structure + bug↔task links) → the server robot regenerates the viewers | edit `docs/state/ROADMAP.md` if a phase/task/link changed (one task = one line, `grep "| U-6 " docs/state/ROADMAP.md`; **a newline inside a table cell silently truncates the whole task table** — `gen_roadmap.py` stops at the first line not starting with `|`, so verify with `grep -c '"id":' docs/roadmap-B-twotrees.html`), Do not commit `docs/roadmap-*.html`: since 2026-12-03 the server robot (workflow `Roadmap maps` (`.github/workflows/roadmap-maps.yml`)) reruns `python scripts/gen_roadmap.py` after every merge that touches `docs/state/ROADMAP.md`, `BUGS.md`, `BUGS-FIXED.md` or `CSS-SPECS.md` and commits both viewers itself — it is the only writer of their `<script id="roadmap-data">` block (markup and styles stay hand-written; the script cannot create the file). To check the table locally, run the script and then `git checkout -- docs/roadmap-B-twotrees.html docs/roadmap-svg-cleaves.html`; on a merge conflict in those two files take the `main` side. Bug-only or CSS-module-only status changes need no docs/state/ROADMAP.md edit at all. |
| New, moved or renamed `.md` (everything outside `tests/`, `docs/wpt-vendor-notes/` and the tools' internal folders) | its parent page: [`INDEX.md`](../INDEX.md) for root and `docs/*` files · the folder's `README.md` (`docs/tasks/`, `docs/research/`, `docs/decisions/`) · [`docs/how-to-work/dev-roles.md`](dev-roles.md) for role notes | add a link — a page that nothing links to cannot be reached from `AGENTS.md`. A relative link must point at an existing file (a link to a folder opens every page inside it); a link to a file that was deleted or renamed becomes plain text. The page also needs a shelf (`SHELVES` in `scripts/docs_site.py`): a page left in «Прочее» fails the check. Gate, and the CI job `doc-drift`: `python scripts/docs_site.py check` — it lists the pages without a shelf, the unreachable pages and the broken links |

---

## What NOT to update

- `docs/plan/lumen-plan.md` — short TOC only, no status content
- Implementation chronology — that is `git log`, not a doc (the former `docs/plan/history.md` / `docs/plan/roadmap.md` were deleted 2026-07-02; task tracking lives in `docs/state/ROADMAP.md` + `docs/state/STATUS-PN.md`)

---

## No doc update needed for

Typos, formatting, minor refactors without API changes, tests that don't change crate capability, code comments, merge commits.
