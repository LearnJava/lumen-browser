# CLAUDE.md

Loaded in full at the start of every session, so it holds **routing and invariants only**. A rule that needs more than three lines, or that bites only in one area, goes to a linked file or a nested `CLAUDE.md` (`crates/js/`, `crates/engine/paint/`, `graphic_tests/`). English only. Size cap: `scripts/check_claude_md.py`.

## What is this

**Lumen** — private, lightweight, transparent browser in Rust with a custom engine, not a Chromium/WebKit wrapper. Phase and version — [`phases.md`](docs/plan/phases.md).

- **Layering:** `lumen-core` → dom/font/parsers → layout → paint → shell. No cycles. All architectural invariants — [`invariants.md`](docs/how-it-works/invariants.md).
- **V8 (`rusty_v8`) is the only JS engine**; `rquickjs` is gone from the workspace — never target it.
- **Never hardcode a version** — derive it from `CARGO_PKG_VERSION`. The browser's name in every layer comes from one `lumen_core::Identity`; the Chrome major is `chrome_major!` (`crates/core/src/identity.rs`).

## Where to look

| Question | Source |
|---|---|
| What can the browser do | `docs/state/CAPABILITIES.md` — **only** this |
| What should I work on | `docs/state/STATUS-PN.md` (bare `<source>:NN` pointers) · roles, rules — [`dev-roles.md`](docs/how-to-work/dev-roles.md) |
| Open/fixed defects | `docs/state/BUGS.md` (GitHub issues) · `docs/state/BUGS-FIXED.md` |
| Before writing any probe | [`engine-gaps.md`](docs/how-to-work/engine-gaps.md) · [`probe-method.md`](docs/how-to-work/probe-method.md) |
| Commands and gate discipline | [`commands.md`](docs/how-to-work/commands.md) |
| Everything else — git, doc-sync, lints, perf, WPT, CI, ADRs, subsystems | [`docs/INDEX.md`](docs/INDEX.md) |

## Working boundary

Write only inside the repository and its worktrees under `.claude/worktrees/`. Nothing outside it — dotfiles, `~/.config`, sibling projects, `../lumen-*` worktrees: describe the change and wait for approval. Exception: Claude memory under `~/.claude/projects/`.

## Session start and git

Protocol — [`git-workflow.md`](docs/how-to-work/git-workflow.md). Closing a task — `/lumen-task-finish`; starting one — `/lumen-task-start` (explicit `/` invocation only).

1. `git pull -q origin main` first, before reading STATUS files or branching. The manager starts the session in its own slot (`.claude/worktrees/p<N>-work`) — the pull happens there, never in the shared root checkout.
2. "You are developer N" → continue your existing `p<N>-…` branch if there is one, else take the **first** line of `docs/state/STATUS-PN.md`. Strictly top-down: the order encodes dependencies. If line 1 cannot start, say why and ask.
3. Take the task: `bash scripts/task-claim.sh <N> <task-id>` — fetches origin, refuses if any unmerged branch carries the task id, switches the pool slot to the task branch and pushes it. Only a branch **on origin** reserves. The session already runs in its slot — no `cd` needed.
4. Closing commit: gate → commit → `merge --no-ff` into `main` → push; a WIP commit (task unfinished) goes to the task branch only, `cargo check` instead of the gate. Never commit on `main`; no force-push, history rewrite, `git config`, `--no-verify`.
5. Commit message in Russian, subject under 80 chars, body says *why*. Stage explicit paths, never `git add -A`.

## Gates

- Gate once, before the closing commit (not WIP), by the diff — matrix in [`commands.md`](docs/how-to-work/commands.md) §Gate discipline. While iterating `cargo check` only, `dev-release` only for a binary you need (§Build cost). Lints live in `[workspace.lints]`, rules in [`conventions.md`](docs/how-to-work/conventions.md); a new crate needs `[lints] workspace = true`.
- Anything that can move pixels → full `python graphic_tests/run.py --continue-on-fail` and regenerated goldens **in the same commit** ([`graphic-tests.md`](docs/how-to-work/graphic-tests.md)). `python graphic_tests/dump_golden.py` — when the diff can alter the display list or the layout dump (render-path crates); network, JS, tooling and docs run neither.
- A new dependency needs `**Why this dependency:** <permanent/provisional, trait-anchor, graduation criterion>` in the commit body ([ADR-027](docs/decisions/ADR-027-own-vs-vendored-boundary.md)).
- Live real-site testing runs `--maximized` with the ad-block off (`LUMEN_NO_ADBLOCK=1`) — [`automation.md`](docs/how-to-work/automation.md) §Flags.
- Docs move with the code, in the same commit — [`doc-sync.md`](docs/how-to-work/doc-sync.md).

## Communication

- **Reply in Russian**, technical tone, no emoji unless the user uses them, no marketing text. Files as clickable markdown links labelled `path:line`.
- Banned word: "Wikipedia" / "Википедия" — say "reference article" / "external page".
- **Every turn ends either with the task declared done or with an ```` ```ask-user ```` block** — never a plain-text question: the session otherwise reads the turn as "stopped without declaring done". After answering "what's the difference?" re-ask the open question as `ask-user`.

## Known gotchas — only traps that bite whatever the task is

- **Never round-trip a repo markdown file through Python text mode.** Line-ending normalization can rewrite table rows and shift every `STATUS-PN.md` pointer below. Use `newline=''` on read *and* write, or `Edit`/`sed`. The same trap bites PowerShell 5.1: `Get-Content` without `-Encoding utf8` reads UTF-8 as ANSI and a following `Set-Content` commits mojibake — use the editor tools, or explicit `-Encoding utf8` on both sides.
- **A fresh or interrupted worktree can have the whole repo staged as deleted** — `git status --short` before the first `git add`, `git diff --cached --stat` before every commit there ([`git-workflow.md`](docs/how-to-work/git-workflow.md) §Worktree isolation).
- **sccache must be ≥ 0.17.0** — `.cargo/config.toml` wraps every compiler call in it, and an older one kills each `rustc`/`clippy-driver` with `0xc0000409`.

Area-specific traps go to `docs/how-it-works/subsystems/<crate>.md`, `docs/how-to-work/engine-gaps.md` or a nested `CLAUDE.md`; a fixed trap is deleted. **If no source answers the question — ask the user, don't assume.**
