# Lumen Code Review Policy

Lumen is a from-scratch browser engine in Rust (not a Chromium/WebKit wrapper). Review PRs against
the rules below; when a rule and observed code conflict, trust the code and flag the PR, not the
other way around. Only flag actual violations — recognize when existing code already satisfies a
rule through a different mechanism.

## Hard gates (block merge if violated)

- `cargo clippy -p <crate> --all-targets -- -D warnings` must be clean for every touched crate.
- No `panic!` / `.unwrap()` / `.expect()` in production code paths. Tests are exempt. All three are
  machine-checked (`clippy::panic`, `unwrap_used`, `expect_used` = `deny` in `[workspace.lints]`); review
  the grandfathered `#[allow]`s instead — each needs a row in `docs/how-to-work/lint-policy.md` §10.
- A new `#[allow(clippy::…)]` must come with a reason comment **and** a row in `docs/how-to-work/lint-policy.md` §10.
  An allow with neither is a silent rollback of a rule the project decided to enforce — flag it.
- Every `unsafe` block must carry a `// SAFETY:` comment explaining the invariant that makes it sound.
  `unsafe` is only acceptable at FFI boundaries — flag any other use. *Presence* of the comment is now
  machine-checked (`clippy::undocumented_unsafe_blocks = "deny"`, `[workspace.lints]`), so the gate above
  already covers it — review the **content** instead: a comment restating the signature, or claiming an
  invariant the surrounding code does not actually establish, is worse than none.
- A new crate's `Cargo.toml` must contain `[lints] workspace = true`. Without it the crate opts out of every
  project lint and the build stays green — flag its absence on any newly added member crate.
- Every public struct, field, and function needs a `///` doc comment. Flag missing docs on new public API,
  not on unrelated pre-existing code.
- New `[dependencies]` entries must justify themselves in the commit body (category: permanent/provisional,
  which trait/module anchors it, graduation criterion if provisional). Flag additions without this.
- Changes that can move pixels (paint/display-list, layout geometry, CSS properties, font/text/image code)
  must come with regenerated snapshot references in the same commit, not a follow-up. Flag a paint-affecting
  diff with no snapshot delta.
- A new `.rs` file over 2000 lines, or growth of one already in `scripts/file-size-baseline.tsv`, is machine-checked
  (`scripts/check_file_sizes.py`, CI job `file-size`) — so the gate above covers the fact of it. Review the **choice**
  instead: a diff that raises a baseline number is the author saying "this belongs in the monolith after all", and
  that claim is worth one question. The alternative is a sibling module, not a smaller patch (`docs/how-to-work/lint-policy.md` §5.1).
- No hardcoded version strings — the version derives from `[workspace.package] version` in `Cargo.toml`
  (`CARGO_PKG_VERSION`). Flag any literal version number outside that field (one intentional exception:
  the `navigator.userAgent` string in `crates/js/src/shim/web_api_shim_mid_b.js`).

## Architecture boundaries

- Dependency direction is one-way: `lumen-core` → dom/font/parsers → layout → paint → shell. Flag any
  import that creates a cycle or skips a layer backward.
- CSS-related changes belong in `css-parser` (parsing) → `layout` (`style.rs`, ComputedStyle/cascade) →
  `paint` (`display_list.rs`, wiring). Flag CSS logic leaking into `shell` or paint-only crates.
- JS engine: V8 (`rusty_v8`) is the only engine. `rquickjs`/QuickJS was removed from the workspace
  outright on 2026-08-04 (S12b-F1…F4) — flag any change that targets it as targeting code that does not
  exist, not as extending a legacy path.
  Engine-independent JS fixes belong in the shared shim — `crates/js/src/shim/*.js`, one file per
  `WEB_API_SHIM*` const since SPLIT-JS3 (2026-08-28), not the `dom.rs` string literals it replaced.
  Note that per-feature modules (`xhr.rs`, `worker.rs`, `web_audio.rs`, …) install their own JS, which a
  page-shim fix does not reach: flag a fix that assumes one edit covers all of them.

## Style / design

- No speculative abstractions: flag helpers, traits, or config knobs introduced for a hypothetical future
  need rather than the change at hand. Three similar lines beat a premature abstraction.
- No error handling/validation for scenarios that can't occur given internal invariants. Validation belongs
  at system boundaries (user input, external APIs, network responses) — flag defensive code deeper than that.
- No backwards-compatibility shims (renamed-but-unused `_vars`, re-exported dead types, `// removed` comments)
  for code that can simply be deleted outright.
- Prefer real execution over mocks in tests; new behavior should come with a test that exercises the actual
  implementation, not a duplicate of its logic.
- Comments should explain non-obvious *why* (a hidden constraint, a workaround, a subtle invariant) — flag
  comments that just restate what well-named code already shows.

## Docs that must move with the code (same commit)

- New capability → `docs/state/CAPABILITIES.md` (✅/🟡/⬜) + relevant `docs/how-it-works/subsystems/<crate>.md`.
- Bug fix → the row **moves** from `docs/state/BUGS.md` to `docs/state/BUGS-FIXED.md` with `FIXED <date>` (the issue link
  stays in the first column), and the GitHub issue is **closed** with a `FIXED <date>` comment — bug
  cards are not kept (2026-12-03, tracks DOCS-3 and DOCS-5). Since 2026-08-31 a closed row is not
  flipped in place. Moving a row shifts every `docs/state/STATUS-PN.md` pointer below it, so the same commit must carry
  `python scripts/remap_status_pointers.py --apply` — flag a bug-fix PR that skips either half.
- New/changed CSS property → `docs/state/CSS-SPECS.md` status + `docs/state/CAPABILITIES.md`.
- Architectural decision → new `docs/decisions/ADR-NNN.md` from the template, index updated.
- Flag a PR that changes behavior covered by one of these files but doesn't touch it.

## Explicitly out of scope for this reviewer

- Git workflow/branching conventions (worktree pool, `p<N>-` branch prefixes, commit message language) —
  process, not code correctness; don't block a PR on these.
- Formatting nitpicks already enforced by `rustfmt`/clippy defaults.