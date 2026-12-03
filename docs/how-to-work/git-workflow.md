# Git workflow

## Branches

**All work happens in feature branches. Direct commits to `main` are forbidden.** The single exception is the server robot that refreshes the task-tree maps `docs/roadmap-*.html` (workflow `Roadmap maps`, [`roadmap-trees.md`](roadmap-trees.md) §Как это устроено); no session commits those files.

```bash
git checkout -b text-rendering
# ... commits ...
git checkout main
git merge --no-ff text-rendering -m "Merge text-rendering: ..."
git branch -d text-rendering
```

**`--no-ff` is required** — preserves "this commit series = one task" structure in `git log --graph`.

Branch names: short kebab-case. **Developer sessions (P1–P6) must prefix the branch name with their number:** `p1-text-rendering`, `p2-font-atlas`, `p3-http-client`, `p4-css-filter`. This makes it possible to identify which session owns a branch if it crashes mid-task.

---

## Commits

- **One logical step = one commit.** Don't batch unrelated changes.
- **Before commit:** the gate row that matches the diff ([`docs/how-to-work/commands.md`](commands.md) §Gate discipline) — for one crate without a public-API change that is `cargo clippy -p <crate> --all-targets -- -D warnings` + `cargo test -p <crate>`; a public-API change or several crates add `scripts/scoped-test.sh`.
- **Commit message in Russian.** Short subject (under 80 chars), blank line, body explains *why* (not *what* — that's in the diff).
- **Trailer always at the end**, naming the model that actually authored the commit — not a pinned
  string. Four different values were in circulation by 2026-09-03 (this file said `Opus 4.7 (1M
  context)`, three skills said `Sonnet 4.6`, one said `Opus 5`, while `git log` showed `Sonnet 5`);
  a hardcoded name here just adds a fifth.
  ```
  Co-Authored-By: Claude <model> <noreply@anthropic.com>
  ```
- **Stage specific files** (`git add path1 path2`), not `git add -A` / `.` — prevents accidental inclusion of secrets, archives, or another session's uncommitted files.

---

## Forbidden

- **Any commit directly to `main`** — including docs, "minor fixes", coordination notes. The only exception is the `Roadmap maps` robot, which commits the two `docs/roadmap-*.html` viewers.
- Force-push to `main`.
- Rewriting published history.
- `git config` changes (never).
- Skipping hooks (`--no-verify`).

---

## Parallel session coordination

Multiple Claude Code sessions may work simultaneously. Full workflow for task lifecycle:

**Step 0: Sync with the remote (BEFORE step 1)**
1. `git pull -q origin main` in the session's slot, before reading `docs/state/STATUS-PN.md`/`docs/state/ROADMAP.md` or creating any branch. The slot may sit on a detached HEAD — `git pull origin main` fast-forwards it the same way. Parallel sessions push to `origin/main` independently, so a session that skips this reads stale task-pointer/roadmap state and, if left long enough, turns what would have been a small conflict into a large multi-file one.
2. If `pull` fast-forwards or auto-merges cleanly — done, proceed to Step 1.
3. If `pull` reports real conflicts (diverged history, `<<<<<<<` markers): resolve **file-by-file**, reading enough context on both sides to understand intent — do not run `git checkout --ours/--theirs` blindly across many files, and do not let an agent resolve a whole batch without spot-checking cross-file consistency (shared globals, renamed identifiers, feature-flag names). After resolving, re-verify: `cargo check`/`cargo clippy -- -D warnings` for every touched crate, plus scoped `cargo test` for crates with real logic conflicts (not just doc/config files) — a clean compile does not prove a merge is behaviorally correct. Only then commit the merge.
4. Push the resolved `main` immediately (`git push origin main`) so other sessions see it before it can drift again.

**Step 1: Task startup (BEFORE coding)** — one command does all four steps:
`bash scripts/task-claim.sh <N> <task-id>` (exit 1 — taken, 2 — race; read the message). The session already runs in its slot `.claude/worktrees/p<N>-work` (the manager starts it there), so the script switches the slot to the task branch — no `cd` needed.
1. `git fetch origin --prune`, then look for **any** unmerged branch, local or on `origin`, whose name contains the task id (`1240`, `perf-10`) — not just the exact `p<N>-<task>` name: another machine may have named it `p1-bug1240-relative`. `git pull origin main` does **not** refresh `origin/*` refs, so `git branch -a` after it shows `origin` as of the last full fetch — that is how BUG-1240 was taken twice on 2026-10-07
2. If such a branch exists — the task is taken, pick the next pointer line instead (or ask, per the top-down rule)
3. Switch the pool slot to the task branch: `bash scripts/worktree-pool.sh p<N>-work p<N>-task-name` — see "Worktree isolation" below
4. Push the branch **before the first code edit**: `git push origin p<N>-task-name` — its existence on `origin` reserves the task (the STATUS pointer line stays in place); a local-only branch reserves nothing for other machines. Then fetch again and re-check step 1: if another branch with the same id appeared in between, stop and ask the user

**Step 2: During work** — see "Worktree isolation" section below

**Step 3: Task completion** — run `/lumen-task-finish`; the invariant it must leave behind is in "Task completion" below. The push is not optional or batchable — it happens right after the merge commit, in the same sitting, not at some later "wrap-up" point.

**If work is cancelled:**
- Free the slot: `bash scripts/worktree-pool.sh release p<N>-work` (it refuses while unmerged commits exist — that is the point; delete the branch below only if you really mean to drop that work)
- Delete the branch: `git branch -D p<N>-task-name`
- In a cleanup commit, remove the line from `docs/state/STATUS-PN.md`
- Push: `git push origin main`

---

## Worktree isolation — the manager owns the work folder

**Every session runs in its own `git worktree` — the persistent pool slot `.claude/worktrees/p<N>-work`** (plus `perf-base` for A/B baselines). claude-manager (`use_worktree = true`) creates the slot once and starts the session inside it; the slot is reused forever, so `target/` stays warm. Two sessions doing `git checkout` in the same directory makes git stash one session's work — recovery via `git stash pop` is fragile; that is exactly why the folder is per-session.

The slot is **not** a shared `CARGO_TARGET_DIR` (rejected — `docs/how-to-work/build-speed.md` §6): each slot keeps its own `target/`, so the target lock never serializes parallel sessions.

Slot discipline:

- **Build only `dev-release` inside a slot.** Warm `dev-release` ≈ 4.7 GB, `debug` ≈ 9.4 GB, `release` ≈ 2.4 GB — five slots on `debug` would eat ~70 GB. `--release` is forbidden for tests anyway (2–3× slower).
- `bash scripts/worktree-pool.sh list` — see which slot holds which branch, whether it is dirty and whether its `target/` is warm.
- The script **refuses** to switch a slot that has uncommitted work or commits not yet merged into `main` — a crashed session's work is never wiped silently. Commit (`git -C <slot> commit -am "wip: ..."`) or merge first.
- An interrupted `git worktree add` (timed-out tool call) leaves `index.lock` without an `index` and a half-populated tree. The script detects exactly that case (lock present, index absent, no own commits) and repairs it with `reset --hard` instead of refusing.
- A slot cannot sit on `main` — the main working tree holds it. `release` therefore parks the slot on a detached HEAD at `main`.

Ad-hoc worktrees are still allowed for one-off needs (merge helpers, experiments); path must be inside the browser folder — `../lumen-<task>/` and `/tmp/...` are forbidden — and they must be removed with `git worktree remove` right after use. **Then check that the directory is really gone** (`ls .claude/worktrees`): on Windows `worktree remove` can drop the files and leave an empty directory that git no longer knows, so neither `worktree list`, `prune` nor `remove` will ever find it. Work that is not merged into `main` is never left behind in an ad-hoc worktree — merge it, or tell the user.

### Docs-only changes — sparse clone, not a full worktree

A documentation-only change — a plan, a `STATUS-*` pointer, a `docs/state/ROADMAP.md` row — does not need the code tree, and a full `git worktree add` on this repository is expensive: **126 983 tracked files, and one `add` took 42 minutes** on Windows on 2026-11-02 (16:57→17:39, Defender scanning every file). A sparse local clone of the same commit is ready in seconds, about 750 files:

```bash
git clone --local --no-checkout -b main . .tmp/docs-clone
cd .tmp/docs-clone
git sparse-checkout init --cone
git sparse-checkout set docs scripts        # cone mode always keeps the root files
git checkout main && git checkout -b p<N>-docs
# edit; run `python scripts/docs_site.py check` when the diff touches a .md; never commit docs/roadmap-*.html — the server robot refreshes them
git add <explicit paths> && git commit -F <message-file>
git checkout main && git merge --no-ff p<N>-docs -m "Влить ветку p<N>-docs: ..."
git push origin main                        # the clone's origin is this repository: fast-forward its main
```

Then push `main` to the real remote from the full checkout. The usual rules still hold: a branch and `--no-ff`, explicit `git add` paths, no `docs/roadmap-*.html` in the commit (the `Roadmap maps` robot refreshes them), `git status --short` before the first `git add`. `scripts/check_doc_links.py` cannot run inside the sparse clone (it resolves links against the working tree, and `crates/` is absent) — run it in a full checkout, or verify that every new link target is committed. `.tmp/` is gitignored, so the clone never appears in `git status`; delete it once the merge is in.

**End of every session that created a worktree:** `bash scripts/worktree-pool.sh gc` — reports empty directories git does not know, ad-hoc worktrees (merged/dirty/unmerged) and pool slots still holding a merged branch. `gc --fix` removes only the safe part (`git worktree prune` + empty unregistered directories); anything with content or unmerged commits is listed, never deleted. Exit code 1 means findings remain.

### Traps

- **Two sessions in one working tree** — checking out different branches makes git stash one session's work, and `stash pop` recovery is fragile. That is why the work folder is per-session.
- **An interrupted `git worktree add` leaves an index in which the whole repository is staged as deleted**, and the leftover `index.lock` makes a later `reset --hard` exit 0 without repairing anything — a commit made in that state deletes the tree. Run `git status --short` in a fresh worktree before the first `git add`, and `git diff --cached --stat` before every commit made in one.
- **`.ignore` (repo root) keeps ripgrep out of `.claude/worktrees/`** — full checkouts of other roles' branches, most of the `.rs` files reachable from the root. Git does not read it; do not delete it.

### Safety rules in worktrees

Never `git checkout <foreign-branch>` with uncommitted changes — commit (`git commit -am "wip: ..."`) first. If accidentally on a wrong branch: check `git stash list` before `git restore .`, then `git stash pop` and switch back. Before any long pause — commit a wip: protects against crashes. Do not squash them: `git rebase` is denied in `.claude/settings.json`, and the `--no-ff` merge already groups the branch's commits.

### Never leave a worktree on `main` with uncommitted/staged changes

A `main` worktree is a **temporary construct for atomic merge**. Remove it immediately after merge:

```bash
git worktree remove <path>
```

A dirty `main` worktree blocks all other sessions — git refuses `checkout main` with `fatal: 'main' is already used by worktree at <path>`.

**Zombie worktree** (path doesn't match branch, e.g. `.claude/worktrees/css-foo/` on `[main]`): `git -C <path> checkout -B zombie-stale-wip && git -C <path> commit -m "wip"` — frees main. Archive the work first if it matters (`git -C <path> diff > .tmp/zombie-<name>.patch`), since the branch name says nobody owns it.

---

## Merge and push after every commit (user, 2026-08-19)

**Every commit is merged into `main` and pushed to `origin/main` right after it is made.** Work is
not accumulated on a branch until the task is finished.

```bash
# per commit, not per task:
cargo clippy -p <crate> -- -D warnings && cargo test -p <crate>   # local gate
git commit -m "..."
# merge into main (see "When the root checkout blocks the merge" below) and:
git push origin main
```

Feature branches and `--no-ff` remain mandatory — direct commits to `main` are still forbidden.
What changed is only the cadence.

**Why:** unpushed work does not exist for anyone else. On 2026-08-19 several roles were holding
unmerged branches simultaneously, the root checkout trailed `origin/main` by 21 commits, and
parallel sessions duplicated effort and collided on bug numbers (the seventh such renumbering).
Frequent small merges also replace one large end-of-task conflict with several trivial ones.

**CI is no longer waited on before merging** (same decision, replaces the 2026-08-18 step 1b).
The local gate is the only pre-merge check; CI is read *after* the push, on `main`, and fixed if
it goes red. Waiting per commit would cost ~30 minutes each, which the per-commit cadence makes
untenable. The local gate is therefore more important than before, not less — see "The local gate
is NOT replaced by CI" below.

### When the root checkout blocks the merge

`main` is checked out in the repo root, and the root routinely carries another session's
uncommitted files. `git merge` there fails as soon as the merge touches one of those paths, and
the files are not yours to stash or commit. **Merge from your own pool slot instead** — it is already
checked out, so nothing has to be populated:

```bash
# inside .claude/worktrees/p<N>-work, with the task branch committed
git fetch origin
git checkout --detach origin/main
git merge --no-ff p<N>-task-name -m "Влить ветку p<N>-task-name: описание"
git push origin HEAD:main
git checkout p<N>-task-name          # or leave the slot detached if the task is finished
```

Always merge onto **`origin/main`**, never onto the local `main`: the root's `main` routinely lags
the remote, and a merge on a stale base either fails the push or silently drops the sessions that
pushed in between.

If you have no slot (one-off helper), a throwaway worktree works too, under `.claude/worktrees/` and
populated sparsely — a full checkout of ~62 000 files routinely outlives a tool timeout and leaves the
index described in `CLAUDE.md` §Known gotchas:

```bash
git worktree add --no-checkout --detach .claude/worktrees/merge-tmp origin/main
git -C .claude/worktrees/merge-tmp sparse-checkout set --no-cone '/*' '!/tests/wpt'
git -C .claude/worktrees/merge-tmp checkout
git -C .claude/worktrees/merge-tmp status --short          # must be empty
git -C .claude/worktrees/merge-tmp merge --no-ff p<N>-task-name -m "Влить ветку p<N>-task-name: описание"
git -C .claude/worktrees/merge-tmp push origin HEAD:main
git worktree remove .claude/worktrees/merge-tmp
```

Consequence to expect: the **local** `main` now trails `origin/main`. That also makes
`scripts/worktree-pool.sh release` refuse to free the slot — it compares the slot's branch against
local `main` and sees the work as unmerged. Free it directly instead:

```bash
git -C .claude/worktrees/p<N>-work checkout --detach origin/main
git branch -D p<N>-task-name      # -d refuses for the same stale-main reason
```

---

## Task completion

**Run `/lumen-task-finish`. It is the executable protocol — do not hand-run the steps beside it.**

The skill owns the order and the details this page used to duplicate: which gate runs at what scope,
the doc-sync matrix, merging when the root checkout is dirty, freeing
the slot. Hand-running `cargo clippy -p` / `cargo test -p` right before invoking it pays twice for
the same crates — the skill says so in its own header, and the checklist that used to stand here
told you to do exactly that.

Manual fallback is fine when the skill is unavailable, but then read it as the source
(`.claude/skills/lumen-task-finish/SKILL.md`) rather than reproducing a second list here.

### What must be true when the task is closed

The list is the *invariant*, not the procedure — the skill is what achieves it. Each line is here
because skipping it has cost the project something measurable:

- **The gate ran** — the row of the gate matrix that matches the diff ([docs/how-to-work/commands.md](commands.md) §Gate discipline), once, synchronously.
- **Docs moved with the code** — [`docs/how-to-work/doc-sync.md`](doc-sync.md) matrix; at minimum the `docs/state/STATUS-PN.md`
  pointer line of the finished task is deleted (history lives in `git log`).
- **The branch is merged `--no-ff` and pushed.** Never by committing on `main` directly — that is
  forbidden above, including for a docs-only "just the STATUS line" commit. Put the STATUS edit in
  the task branch and let the merge carry it.
- **The pool slot is freed, then the branch deleted.** A slot still holding the branch makes
  `git branch -d` fail with `cannot delete branch ... used by worktree at ...`. The slot itself and
  its warm `target/` stay; only an *ad-hoc* worktree is removed.
- **The remote branch is deleted** if one was ever pushed. 29 stale remote branches had piled up by
  2026-08-18, the oldest from June; 37 stale local ones by 2026-05-28. They cause duplicate work and
  merge conflicts in parallel sessions.

### The local gate is NOT replaced by CI (yet)

`docs/how-to-work/ci-offload.md` §8 sketches moving the gate to CI. **That has not happened.** Today `ci.yml`
runs `cargo check -p lumen-shell` plus unit tests of 16 crates — it does **not** run
`clippy --workspace` and does not run the CPU snapshot tests, so it is strictly *weaker* than the
local gate. CI catches what the local gate cannot (Linux and macOS), the local gate catches what CI
does not (lints, snapshots, scoped tests). Only once the `lint` and `snapshot-cpu` jobs of
`docs/how-to-work/ci-offload.md` §4 exist and are green does trimming the local gate become a real question.

Since 2026-08-19 CI is no longer a merge gate at all (it is read after the push), so the local gate
is the *only* thing standing between a broken commit and `main`. Skipping it is not a shortcut —
it is the whole check.

A live example of what CI sees and the local gate cannot: `Clippy workspace — PROBE` is red on
Linux and macOS because of `unwrap()` in `crates/network/src/ctap2.rs`, inside Unix-only code
(`as_raw_fd`) that does not compile on Windows and that a Windows clippy therefore never lints.
