# ADR-037: Work is judged by measured site outcomes — one headline metric, a fixed order, the finder fixes small defects, two parallel tracks at most

## Status

Accepted (user, 2026-12-03). Amends the "Bug ownership: P3 only" rule of [`docs/how-to-work/dev-roles.md`](../how-to-work/dev-roles.md) and the horizon order of [`docs/plan/development-plan-2026-11.md`](../plan/development-plan-2026-11.md); [ADR-034](ADR-034-site-compatibility-strategy.md) stays in force.

## Date

2026-12-03

## Context

The owner asked why three phases are closed while the browser still renders sites incorrectly. The documents answer it:

- Phases 0–2 were closed by their feature lists ([`docs/plan/phases.md`](../plan/phases.md)); phase 2 is marked complete with the stated goal of a "public alpha", and no release has ever been tagged.
- The last full corpus crawl (2026-10-28, [`docs/perf/runs/2026-10-20-compat-triage.md`](../perf/runs/2026-10-20-compat-triage.md)): 37 of 503 sites pass every check; 107 never finish loading, 77 open blank, 22 render broken, 28 refuse an unknown browser.
- The fixes of November 2026 were merged without a re-crawl: `SITES-RECRAWL-1` is still queued, so nobody can say whether the share of working sites moved.
- 323 defects are open, and by rule only P3 fixed bugs: the other roles filed an issue and went on with features. Six finished fixes for one real site sat on a branch for five days.
- Several tracks ran in parallel (three P1 branches at once, seven unmerged local branches — development-plan §2.7, November).

ADR-034 already made end-to-end scenario metrics the release gate. This decision turns that into working rules for every task.

## Decision

1. **Nothing is `done` without a measurement.** A task that promises a user-visible result (a site opens, a page shows sooner) closes with a number from the real-site corpus (`scripts/compat_crawl.py`) or, for load speed, an entry in `docs/perf/journal.md`. The corpus is re-crawled weekly (track `COMPAT-CORPUS`, P2). The headline is the share of corpus sites that open without hangs, blank pages or broken layout — `CPR-status`, `CPR-render` and `HANG + TIMEOUT` of the development plan §4. WPT pass rate stays a regression guard.
2. **Order of work until sites work:** hangs and blank pages → load speed → visible differences from Chrome → gatekeepers (identity, anti-bot, certificates, DRM). A queue line that contradicts the order needs the owner's decision.
3. **The finder fixes a small defect.** A defect met on the way is fixed in the same branch when the fix is local (one crate, no public-API change, about an hour of work — the assistant's operational reading of "small"); a larger one becomes a GitHub issue and a `docs/state/BUGS.md` row, and P3 picks it up.
4. **Finished work is merged within two days** of passing its gate; a branch idle longer is either merged by its author or reported to the owner as stuck.
5. **At most two tracks in progress at once**, one of them site compatibility (`LOAD-*`, `SITES-*`, `COMPAT-*`); the owner picks the second.

## Alternatives considered

| Alternative | Why rejected |
|---|---|
| Keep closing tasks by their feature list and measure "later" | This is what produced closed phases and a browser that does not open most sites |
| Fix bugs only in P3, as before | 323 open defects accumulated; a defect met on the way is cheapest to fix where it was met |
| Many parallel tracks | Conflicts, stale branches and work that never merges; the crawl cannot attribute a change to its cause |
| Make the WPT pass rate the headline | It saturates without showing whether sites work: Ladybird passes 93.8 % of subtests and is still pre-alpha (research report §5) |

## Consequences

- **Positive:** every "done" can be checked against a number; effort goes to the failure classes with the most weight; fewer stale branches.
- **Negative / trade-offs:** the weekly crawl costs a session's time and network; the roles get less simultaneous work; the finder spends time on defects that are not theirs.
- **Future:** revisit when the headline metrics pass the public-beta gates of the development plan §4.
