# lumen-chrome

Compile-time bridge from the CC design asset to typed Rust (CC track, `docs/tasks/p1-css-chrome.md`).

## Scope

`build.rs` parses `assets/chrome/chrome.html` with the real `lumen_html_parser`/`lumen_css_parser`
(the same parsers the future runtime chrome host uses) and fails the build if the reference uses a
CSS property or selector `lumen-layout` does not implement. On success it code-generates
`OUT_DIR/chrome_gen.rs`, `include!`-d into `lib.rs`: element-id string constants, a typed
`ChromeIds` resolver, the `ChromeAction` enum (from `data-action` attribute values), and the
`<template>` id registry.

The runtime host (parse-once + relayout-on-resize + paint, CC-4), hit-test/hover/dispatch (CC-5),
`ChromeModel` → DOM mutation (CC-6), the toolbar/omnibox hybrid (CC-7), and the sidebar/workspace
tab-bar for both layouts (CC-8) are done — see below and `crates/shell/src/main.rs`.

## Done

- **CSS parse-gate** (`src/gate.rs`, shared verbatim by `build.rs` via `include!("src/gate.rs")`
  and by `lib.rs` via `#[cfg(test)] mod gate;`): walks every `Rule`'s selectors/declarations.
  Declarations must be a custom property (`--*`), in `lumen_css_parser::SUPPORTED_PROPERTIES`, or
  in the explicit `ALLOWED_UNKNOWN_PROPERTIES` allowlist (`-webkit-font-smoothing`, parse-and-ignore
  per CC-CSS-1). Selectors re-walk `ComplexSelector`/`CompoundSelector`/`SimpleSelector` mirroring
  `ComplexSelector::is_supported()`'s private logic, but grant `::-webkit-scrollbar`/`-thumb`/
  `-track` (`PseudoElementKind::Unknown` prefixed `-webkit-scrollbar`) since `layout::style` maps
  those to `scrollbar-width`/`scrollbar-color` (CC-CSS-1). Any other unsupported construct fails
  `cargo build` with the offending property/selector named.
- **`data-action` attributes** (`add_data_actions` of the 2026-09 generator that then produced `chrome.html`; replaced by the parts assembler on 2026-12-02): the reference's
  inline `onclick`/`onfocus`/`oninput` (dead once `<script>` is stripped) are rewritten to
  declarative `data-action="…"` (+ context attribute, e.g. `data-profile`/`data-view`) via an
  exhaustive `ONCLICK_EXACT_ACTIONS`/`CLASS_ONCLICK_ACTIONS` table; an unmapped handler raises
  `GenError` at generation time instead of shipping a dead attribute. 30 distinct actions across 98
  elements in the current asset.
- **ARIA `role`/`aria-*` attributes** (`add_aria_roles`/`add_aria_labels` of the 2026-09 generator, CC-13, docs/tasks/p1-css-chrome.md): runs after `add_data_actions` (keys off
  its `data-action` output) — `role="tablist"` on `#sbTabs`/`#hbarTabs`, `role="tab"`+
  `aria-selected` on every `data-action="select-tab"` element, `role="toolbar"`, `role="combobox"`
  +`aria-autocomplete` on `#omniInput`; `aria-label` on icon-only `<button>`s with no other visible
  text, keyed by `data-action` via `ARIA_LABEL_RULES` (buttons with their own text, e.g. the
  profile-menu toggle, are left alone). Consumed by `lumen_a11y::chrome::chrome_root_from_document`
  — see `docs/how-it-works/subsystems/a11y.md`.
- **Codegen** (`build.rs`): `ids` module (one `&str` const per `id`-carrying element, 94 in the
  current asset); `ChromeIds` struct + `ChromeIds::resolve(&Document) -> Result<Self, ChromeIdError>`
  (no `unwrap`/`panic!` — the build-gate guarantees every id exists, but resolution still returns a
  `Result`); `ChromeAction` enum + `from_attr_value`/`attr_value`; `templates::IDS` (currently
  empty — the asset has no `<template>` markup yet, see Invariants).
- **Tests**: 16 `cargo test -p lumen-chrome` (gate unit tests with synthetic CSS fixtures +
  `to_snake_case`/`to_pascal_case` conversion + real-asset `ChromeIds::resolve` + `ChromeAction`
  round-trip + `parse_document` round-trip + CC-CSS-6 `UA_DEFAULTS` pair below). Verified manually
  (not a `cargo test`, since it would require corrupting the committed asset): injecting an unknown
  property into `assets/chrome/chrome.html` makes `cargo build -p lumen-chrome` fail with a clear
  message; reverting restores a clean build.
- **CC-CSS-6 `user-select` UA default** (`parse_document`): prepends `html{user-select:none}` as the
  textually-first rule before the asset's own collected `<style>` text — `user-select` is inherited,
  so this makes all chrome UI text non-selectable by default without touching the frozen design
  reference (which declares no `user-select` of its own; the property has no visual effect). A later
  author rule of equal specificity still overrides it (`ua_defaults_can_be_overridden_by_a_later_author_rule`).
  `pointer-events:none` needed no chrome-specific work: `chrome_hit_test` already calls the same
  `lumen_paint::hit_test` DOM pages use, which already skips such boxes generically. No live
  mouse-drag text-selection feature exists anywhere in Lumen yet (page or chrome) — `Selection`/
  `SelectionHighlight` are wired only to the JS `window.getSelection()` shim — so this is a
  forward-looking default, not something end-to-end-testable via a real drag today.
- **CC-4 runtime host** (`crates/shell/src/main.rs`, originally behind `LUMEN_CSS_CHROME=1` read once
  at startup — `run_window_mode`'s `css_chrome_enabled`, now the default since CC-14, see below):
  [`parse_document`] parses
  `chrome_preview::HTML` once into `Lumen::chrome_doc: Option<(Document, Stylesheet)>`.
  `relayout_chrome_host()` — called once from `resumed()` (first window size) and again on every
  `WindowEvent::Resized` — runs `layout_measured_hyp` over the full window size (bundled Inter
  measurer, no web fonts) and `paint_ordered`, caching the result in `Lumen::chrome_layout: Option<
  (LayoutBox, DisplayList)>`. The frame loop prepends `chrome_layout`'s display list to the very
  front of `overlay_buf` (painted first, everything else — panels/scrollbar/tab-bar/toolbar — still
  draws over it) and, under the flag, skips building the legacy tab-bar/toolbar entirely (their
  attached layout-toggle/settings/archive buttons are anchored to that same strip, so they go with
  it) so the two chromes never overlap. The design reference's `#contentArea` element — already the
  container the design reserves for live tab content — doubles as the brief's "`#page-host`"; no new
  id was introduced. `#contentArea` carries its own placeholder markup (new-tab tiles, a demo site
  page — content meant for standalone `about:chrome-preview`, not for stacking under a real page):
  `relayout_chrome_host` removes it from the layout tree entirely (`take_layout_box_by_node`, not
  just its children — its own `background:var(--surface-0)` fill would otherwise paint over the real
  page too, since chrome paints above content in `overlay_buf`) right after layout, capturing its
  rect into `Lumen::chrome_page_host_rect: Option<Rect>` first. That rect replaces the legacy
  `left_dock()` width / `toolbar::CHROME_H` pair in the two render-time page-offset call sites only
  (`set_page_offset` / the `PushTransform` fallback) — **not** in
  `content_layout_viewport`/`viewport_height_css`, so the
  page's own CSS layout viewport width is unaffected by the flag, matching the pre-existing
  vertical-tabs-sidebar limitation already documented on `content_layout_viewport` ("Width is
  unaffected"). Off the flag (default), `chrome_doc`/`chrome_layout` stay `None` and every touched
  call site takes its old branch — zero behavior change.
- **CC-5 hit-test/hover/active/dispatch** (`crates/shell/src/main.rs`): `Lumen::page_offset()` is
  the single source of truth for where page content starts on screen (`chrome_page_host_rect`'s
  origin under the flag, the legacy left-dock/`CHROME_H` pair off it) — `page_point`/
  `update_cursor_icon`'s page-hit-test branch now both read it (previously hardcoded, a latent
  input-coordinate bug under the flag: clicks/hover/cursor near the page's top edge would have
  targeted the wrong page node once `chrome_page_host_rect` diverged from `CHROME_H`).
  `Lumen::point_over_chrome(x, y)` — rect-membership test against `chrome_page_host_rect` — decides
  whether a pointer event belongs to the chrome furniture or to the page/floating popovers drawn
  above it. `Lumen::chrome_hit_test` runs `lumen_paint::hit_test` against `chrome_layout` in window
  coordinates; `Lumen::chrome_action_at` walks its `HitTestResult::path` (innermost first) for the
  nearest ancestor-or-self carrying `data-action`, satisfying the deferred note above about
  `.tab-close`/`.close-tab` nesting inside `.tab-row`/`select-tab`. `Lumen::dispatch_chrome_action`
  routes the ~12 actions with a real shell equivalent (`reload`, `open-cert-viewer`,
  `toggle-shield-popover`, `toggle-find`, `open-web-sidebar`, `open-ai-sidebar`,
  `toggle-downloads`, `open-print-dialog`, `toggle-devtools`, `toggle-profile-menu`, `new-tab`,
  `show-view data-view=settings`) to the exact functions the legacy toolbar dispatcher already
  called; the other ~17 actions only make sense once `ChromeModel` → DOM mutation exists (CC-6) or
  their popover has an engine-drawn equivalent (CC-9/CC-10) — recognised but a no-op for now.
  `chrome_hovered_nid`/`chrome_active_nid` (separate fields from the page's `hovered_nid`/
  `active_nid`, mirroring why `relayout_chrome_host` resets the interactive thread-locals rather
  than inheriting them) feed `:hover`/`:active` into the next `relayout_chrome_host` pass from
  `CursorMoved`/`MouseInput`. Double-dispatch avoidance: the legacy tab-strip/toolbar hit-testers in
  `WindowEvent::MouseInput`/`CursorMoved` (unconditional before this slice — they don't paint under
  the flag, CC-4, but were still live code) are now gated `if self.css_chrome_enabled { <chrome
  path> } else { <legacy path> }`; a click/hover outside the chrome's opaque area (real page content,
  including floating popovers CC-5 opens, e.g. `shields`/`downloads`/`print_panel`) falls through
  unchanged to the existing panel/page dispatch below, since those stay positioned within the
  page-content rect. Verified: `cargo test -p lumen-chrome` (14/14) + `cargo test -p lumen-shell`
  (1695/1695) + `cargo clippy -p lumen-shell --all-targets -D warnings` green; manual smoke launch
  with `LUMEN_CSS_CHROME=1` (no crash, first frame renders) — full click/hover interaction was not
  driven automatically (no OS-level input injector in the repo; the existing `--mcp`/IPC `click`
  bypasses chrome/panel dispatch by design, targeting page content only), so this remains verified
  by code review + the pre-existing CC-4 manual-`PrintWindow` protocol, not a screenshot diff.
- **CC-6 `ChromeModel`/`bind_model`** (`src/model.rs`, new; `Lumen::chrome_model_snapshot`/
  `dispatch_chrome_action` in `crates/shell/src/main.rs`): binds real shell state into `chrome_doc`
  before every `relayout_chrome_host()` call — no separate dirty flag, the rebind is cheap. `<body>`
  gets `data-theme`/`data-layout`/`data-profile` (from `Lumen::dark_mode`/`vertical_tabs.visible`/
  `profile_menu.active_entry()` via the new `panels::profile_menu::slug_for_profile`, `None` omits
  the attribute for a non-seeded profile rather than guessing). `#sbTabs`/`.sb-workspaces` are fully
  rebuilt from `tab_strip.tabs`/`workspace_panel.workspaces` on every call: the frozen design
  reference has no `<template>` markup at all, so rows are built with `Document::create_element`/
  `create_text` instead of cloning one (more robust than depending on one particular static demo
  row's exact class/child shape) — icon glyphs (favicon symbol, `×` close icon) are simplified to a
  first-letter fallback, a documented visual-finish gap, not a DoD item. Each rebuilt tab
  row/workspace button carries `data-tab-id`/`data-ws-id` so `dispatch_chrome_action` can resolve a
  click back to a real `TabEntry`/`WsEntry`; `SelectTab`/`CloseTab`/`SelectWorkspace`/`AddWorkspace`
  now call the real `switch_tab`/`close_tab`/`workspace_panel.set_active`/`workspaces.create`
  (`dispatch_chrome_action` gained an `event_loop: &ActiveEventLoop` parameter for `close_tab`).
  `open_new_tab`/`close_tab`/`switch_tab`, the legacy profile-menu popover's switch branch, and
  `close_settings_panel` (theme/tab-layout) each call `relayout_chrome_host()` directly too, so the
  chrome stays in sync regardless of whether the change came through the new chrome dispatch or
  legacy UI. `SetProfile` clicked *in the new chrome* is still a no-op — the profile-menu popover
  itself remains a legacy overlay (CC-9/10) — but a profile switch made through that legacy popover
  is already reflected (`bind_model` reads `profile_menu` fresh every call). Shields count/downloads
  progress from the `ChromeModel` brief description are not bound — outside the explicit DoD
  sentence, a follow-up. 5 new tests in `model.rs` (`cargo test -p lumen-chrome`: 21/21) + 2 in
  `panels::profile_menu` (`slug_for_profile`); real click/hover via OS injection not driven — same
  gap CC-5 documented, no injector in this environment.
- **CC-7 toolbar/omnibox** (`src/model.rs`'s new `OmniboxModel`/`bind_omnibox`;
  `crates/shell/src/address_bar.rs`'s new `chrome_omnibox_value`; `crates/shell/src/main.rs`): the
  padlock/star/shield icons and the field itself render from the static asset (already engine-drawn
  since CC-4) — only the omnibox's *dynamic* pieces needed wiring. `chrome_omnibox_value` mirrors
  `build_inline_field`'s not-focused/focused branching (current URL vs. live `address_bar` input or
  selected suggestion, both IDN-guarded via `guard_display_text`) and feeds
  `ChromeModel::omnibox: OmniboxModel { value, warning }`; `bind_omnibox` writes `value` onto
  `#omniInput`'s `value` attribute and toggles `#omniWarn`'s `.show` class (rebuilding its message
  `<span>` only while a warning is present). `:focus`/`:focus-within` styling comes from
  `set_interactive_state`'s third argument, now `Some(#omniInput)` exactly while
  `address_bar.is_open()`. The caret stays hand-painted (`FillRect` in `overlay_buf`, anchored to
  `Lumen::chrome_omni_input_rect` — `#omniInput`'s post-layout rect, captured non-destructively each
  `relayout_chrome_host` pass) since no native `<input>` caret exists; hidden while a dropdown
  suggestion is selected, matching the old overlay's behavior. A click inside `#omniInput` is
  special-cased in the chrome hit-test (no `data-action` exists to generate an `onfocus` handler
  from) to open `address_bar` exactly like the legacy `toolbar::ToolbarHit::Omnibox` branch it
  mirrors. **Fixed during review:** `relayout_chrome_host()` only re-binds+re-lays-out on explicit
  triggers (resize, a dispatched action, …), not every `RedrawRequested` — the omnibox needed a call
  after *every* `address_bar`-mutating key/mouse path (typed char, Backspace, arrow-key suggestion
  select, Escape, Enter/commit, the click-to-open branch, and both `OpenAddressBar` shortcuts —
  Ctrl+L/F6 and the command palette) or the engine-rendered field would visibly freeze while typing;
  all of those call sites now call it (no-op off the flag). The suggestion **dropdown** itself is out
  of this slice's DoD — arrow-key selection already works (`address_bar`'s own state), it just isn't
  painted until CC-9 migrates it. `cargo test -p lumen-chrome` (24/24, 3 new) + `cargo test -p
  lumen-shell` (1701/1701, 4 new in `address_bar::tests`) + `cargo clippy -p lumen-chrome -p
  lumen-shell --all-targets -D warnings` green.
- **CC-8 sidebar + workspace tab-bar, both layouts** (`src/model.rs`: `ChromeModel::sidebar_collapsed`,
  `ChromeTabModel::is_child`/`container_color`, `ChromeWorkspaceModel::color`, plus the new
  `rebuild_hbar_tab_list`/`rebuild_hbar_ws_list` mirrors of CC-6's `#sbTabs`/`.sb-workspaces`
  rebuilds; `crates/shell/src/main.rs`): `bind_model` now also toggles `#sidebar.collapsed`
  (`ChromeAction::ToggleSidebar` flips the new `Lumen::chrome_sidebar_collapsed` field and calls
  `relayout_chrome_host`), rebuilds `.hbar-tabs`/`.hbar-ws` — previously left showing the asset's
  static demo rows regardless of layout, since only the vertical sidebar's containers were bound —
  so switching to the horizontal layout (`vertical_tabs.visible = false`) now reflects real tab/
  workspace state there too. `ChromeTabModel::is_child` (from `TabEntry::opener_id.is_some()`, tree-
  style tabs 7A.2) drives the `.child` class + a `.tree-line` connector span; the asset's CSS only
  indents one nesting level (`.tab-row.child`), so a grandchild renders at its parent's indent rather
  than one level deeper — a limitation of the frozen reference itself, not this binding (deeper trees
  already work correctly in the legacy `tree_tabs.rs` panel, which isn't CSS-indent-limited).
  `container_color`/workspace `color` are `#RRGGBB` strings (`Lumen::chrome_hex_color`, dropping
  alpha) written as `.container-stripe`'s `style="background:…"` and `--ws-color` respectively — the
  latter feeds both `.ws-item`/`.hbar-ws-pill`'s CSS custom property and the `.ws-icon` swatch
  background directly (no CSS `var()` needed there). Tab drag-and-drop stays on the legacy pixel-math
  mechanic per the brief (CC-8's DoD doesn't require porting it) — it already operates over
  `chrome_layout`-derived rects via `page_offset()`/hit-test since CC-5, so nothing new was needed for
  it to keep working under the flag. The spinner's `@keyframes spin` is inert (no CSS-animation ticker
  runs over the chrome document yet, CC-11) — the asset's `.spinner` element renders static, which is
  in-scope: CC-8's DoD only requires both layouts functional, not chrome animations. 8 new tests in
  `model.rs` (`cargo test -p lumen-chrome`: 28/28) + `cargo test -p lumen-shell` (green, unchanged
  count — no new shell-side branching beyond the `ChromeAction::ToggleSidebar` one-liner and the
  `chrome_model_snapshot` field additions) + `cargo clippy -p lumen-chrome -p lumen-shell
  --all-targets -D warnings` green.

- **«Знания» — пятый вид** (PRISM-15): `#view-knowledge` (`ChromeContentView::Knowledge`,
  `panels::knowledge_panel`) shows notes, read-later, bookmarks and history in one list — the prism
  skin's ✦ button (`data-action="toggle-knowledge"`) opens it, and each row carries
  `data-action="open-knowledge-entry"` + `data-kn-url` stamped by `bind_knowledge` (the same
  remove-and-rebuild shape as `bind_history`, styled with the `.hist-*` classes; an empty URL — a note
  made on a `file:` page — opens nothing). The header's two buttons: `note-from-selection` (reads the
  page's `window.getSelection()` through `eval_js_completion` (a string primitive, no JSON quotes), saves it with `current_display_url()`, and a
  missing selection shows an OS hint instead of an empty note) and `export-notes` (every note as
  Markdown onto the clipboard). The notes store is in-memory for the session, like before. The same
  branch added the press route these views were missing: an open view lies inside
  `chrome_page_host_rect`, where `point_over_chrome` says "page", so a press on a row or a button used
  to fall through to the page (measured live on this branch with the knowledge panel); `chrome_view_press`
  now hit-tests `chrome_layout` inside the active view's rect first and swallows presses on its
  background — history/bookmarks/settings rows and buttons get their clicks too.

- **Content views + right sidebar** (CC-10b): `#view-page/history/bookmarks/settings` — 4
  mutually-exclusive `.view.active` (`ChromeContentView`, `bind_content_view`), derived from whichever
  legacy panel (`history_panel`/`bookmark_panel`/`settings_panel`) is `visible`. History/bookmarks
  render real data (`HistoryPanel::rows`/`BookmarkPanel::folders`/`visible_entries()`) via
  `bind_history`/`bind_bookmarks`; per-row actions (open/star/copy/delete, clear-all, folder click,
  bookmark delete) are bound since BUG-422 — the reference gained the
  `onclick` hooks, the rebuilt rows re-stamp the generated `data-action` plus a `data-hist-url`/
  `data-bm-url`/`data-bm-folder` context attribute. Settings section-nav switches for real
  (`Lumen::chrome_settings_section`, independent of the legacy `SettingsSection` enum — the design's 6
  tabs and the legacy 7 don't line up); only the 2 Adblock & Fingerprinting toggles with clean 1:1
  backing fields are bound read-only (`bind_settings`). `#rightSidebar` merges the legacy
  independently-dockable `ai_panel`/`sidebar` into the design's single tabbed panel, kept mutually
  exclusive under the flag; it's the CC track's first engine-chrome panel that's a real flex sibling
  of `#contentArea` (not an overlay) — `Self::dockable_sidebars()` now excludes `ID_AI`/`ID_SIDEBAR`
  under the flag to avoid double-subtracting their width from the legacy scroll-clamp calculation.
  Also fixed: 5 legacy panels' `MouseInput` hit-tests (plus, found by the same audit,
  `print_panel`/`cert_panel`'s — a CC-10a gap) were gating paint but not the click hit-test, so an
  invisible legacy panel could still swallow clicks meant for the page underneath — same bug class
  CC-5 fixed for the tab-strip/toolbar.

- **Animations + transitions** (CC-11): two new `Lumen` fields —
  `chrome_animation_scheduler`/`chrome_transition_scheduler` — mirror the page's own scheduler pair
  but as fully separate instances, ticked on every `RedrawRequested` and synced at the end of
  `relayout_chrome_host`. Separate instances are a correctness requirement, not a style choice:
  `chrome_doc` and the page `Document` number `NodeId`s independently (both start at 0), so a shared
  scheduler would collide entries between the two trees (regression-tested:
  `chrome_transition_scheduler_stays_independent_of_page_scheduler_for_same_node_id`). Unlike the
  page scheduler, `chrome_animation_scheduler` is never `.clear()`-ed — chrome's DOM nodes persist for
  the process lifetime (no reload equivalent), and `relayout_chrome_host` runs far more often than
  page relayouts (any hover/click), so clearing on every pass would restart the `.spinner`'s
  `infinite` animation on every interaction. Applied via the same compositor-offload path the page
  uses (`AnimationFrame::to_compositor_frame` — opacity/transform/color/background-color patched into
  `chrome_dl` without a second relayout): this animates `.spinner` (`@keyframes spin`), the
  `.hist-actions` hover-opacity fade, and `.toggle .thumb`'s transform/background. `width` transitions
  (`#sidebar`'s collapse, `.dl-progress-fill`) stay unanimated — `width` isn't in
  `TransitionScheduler::sync`'s Phase-0 animatable-property table for either document, a pre-existing
  engine limitation, not a CC-11 gap. 1 new test (`cargo test -p lumen-shell`: 1704/1704) +
  `cargo clippy -p lumen-shell --all-targets -D warnings` green. Live smoke
  (`LUMEN_CSS_CHROME=1 LUMEN_FRAME_LOG=1`, ~45s) painted multiple frames with no panics.

- **BUG-341/CC-14 follow-up: `bind_model` list rebuilds preserve NodeId** (`src/model.rs`'s
  `reconcile_row_list` + `update_tab_row`/`update_hbar_tab`/`update_workspace_item`/
  `update_hbar_ws_pill`/`set_text_in_place`): `rebuild_tab_list`/`rebuild_hbar_tab_list`/
  `rebuild_workspace_list`/`rebuild_hbar_ws_list` used to `remove_children_with_class` + rebuild every
  row from scratch on every single `bind_model` call, regardless of whether `tabs`/`workspaces`
  actually changed — every row (and every descendant: fav/title/close-or-badge) got a fresh `NodeId`
  every relayout. `reconcile_row_list` now matches existing rows by position and updates them in
  place (`set_text_in_place` mutates the existing text node's content instead of detach+recreate) —
  only a genuine shape change (`is_child`/`container_color` presence/`sleeping` flip) falls back to
  rebuilding that one row's children (the row itself keeps its id either way). This was necessary
  (not sufficient) for `layout_mutation_incremental`'s `graft_geometry`, which matches subtrees by
  node id — see BUG-341 for why the incremental switch still doesn't help (a separate
  `lumen-layout`-crate inefficiency in `graft_geometry` itself). 6 new tests in `model.rs`
  (`cargo test -p lumen-chrome`: 55/55) assert identity survives an unchanged rebind, a title-only
  change, a shrinking list, and a shape-changing (`sleeping`) flip.

- **BUG-341 S5 (superseded by S6 below): `ChromeModel` (+ all ~20 nested model types) derives
  `PartialEq`** (`src/model.rs`) — used by S5's `Lumen::relayout_chrome_host` to gate the incremental
  path on whole-model equality (a coarse stand-in for a real diff). The derive is still present (no
  other code currently reads it) but `relayout_chrome_host` no longer compares by it — see the S6 bullet
  below for what replaced it.

- **BUG-341 S6: `bind_model_tracked`** (`src/model.rs`) — like `bind_model`, but also returns the
  `HashSet<NodeId>` of nodes it actually touched (a selector-relevant attribute/class value changed, or
  a `reconcile_row_list`-driven container gained/lost a row), so `Lumen::relayout_chrome_host` can feed
  `lumen_layout::style::restyle_root_set_for_node_change` a real per-cycle diff instead of S5's
  whole-`ChromeModel`-equality gate. Implemented by instrumenting the handful of shared low-level
  mutation primitives every `bind_*` helper already funnels through — `set_attr`/`remove_attr` (record
  only when the value actually differs — `bind_model` writes every field unconditionally every cycle),
  `remove_children_with_class` (record the container only when it actually detaches a child), and
  `reconcile_row_list` (record the container only when `items.len() != existing.len()`, i.e. a genuine
  add/remove — a same-count reorder/update is already caught by the per-row `set_attr` calls) — not by
  threading a parameter through every individual `bind_*` function. A thread-local `RefCell<Option<
  HashSet<NodeId>>>` collects the touched set only while `bind_model_tracked` is on the call stack;
  plain `bind_model` (e.g. the very first bind, before any previous cascade cache exists) pays no
  tracking cost. Newly-created nodes need no explicit reporting: `incremental_precompute_counters`
  already force-recomputes any node absent from `prev_styles` — see
  `crates/engine/layout/subsystems/layout.md` and BUG-341 "S6".
- **BUG-341 S16 — the tracker is now complete for *content*, and that completeness is structural.**
  `bind_model_tracked` returns `ChromeMutations { selector, content }`: `selector` is S6's set above
  (drives the cascade root-set), `content` additionally names every node whose text data or child list
  moved (drives `lumen_layout::counters::ContentDirty::Nodes`, i.e. which `LayoutBox` subtrees may be
  cloned rather than rebuilt). A miss here is not a slow frame — it is a **stale box on screen** — so
  the invariant is not maintained by inspection: every raw `Document` mutator goes through
  `attach_child` / `insert_child_before` / `detach_node` / `set_attr` / `remove_attr` / `set_text`,
  and `every_dom_mutation_in_model_rs_goes_through_a_tracked_primitive` scans this file's own source
  (`include_str!`) rejecting any un-marked `doc.append_child(` / `doc.insert_before(` / `doc.detach(` /
  `doc.get_mut(`. If it fails on your new code, route the call through a wrapper — don't add the marker.
  **Gotcha this surfaced (the same shape as `bind_palette`'s, two slices later, and it would have
  silently undone S15):** twelve cells (`bind_cert`'s title/value/fingerprint, `#findCount`,
  `#statTrackers`, the bookmarks/history titles) called `set_text`, which detached and recreated its
  text node on *every* bind, changed or not. Nothing noticed while only selector-relevance was tracked;
  the moment content was, an unchanged rebind reported twelve content-dirty nodes and would have
  cancelled whole-document box reuse on every hover frame. `set_text` absorbed `set_text_in_place`'s
  compare-then-write-in-place body — there is now one text setter, and it is a genuine no-op when the
  string is unchanged. `bind_omnibox`'s warning banner got the same treatment. **Any new binding must
  compare before it writes**; `bind_model_tracked_reports_no_content_for_an_unchanged_model` is the
  gate.
  **Gotcha this surfaced**: `bind_palette` used to unconditionally remove+recreate its `.cp-empty`
  "nothing found" placeholder on *every* call whenever `results` was empty (the common case — palette
  normally closed), which made `#cpList` permanently "touched" and needlessly widened `dirty_roots`
  every single cycle, including pure hover/focus/active transitions that never touch the palette at
  all. Fixed by skipping the remove+recreate when the placeholder is already showing. The other five
  `remove_children_with_class` call sites (`bind_history` ×2, `bind_bookmarks` ×2, `bind_dropdown`,
  `bind_downloads`) don't have this pattern — an empty model list there is already a genuine no-op (0
  removed, 0 created) — but a *future* dumb-rebuild helper added to this file should check for the same
  trap before assuming "empty results" is a no-op. Measured: `CC12_KEY` (typed omnibox text, changes
  every cycle) ~30% p50 win, the first real improvement on that fixture since BUG-341 opened; `CC12_
  HOVER` (S3's own worst-case fixture) unaffected, as expected — see BUG-341 "S6" for full numbers.
- **BUG-341 S17 — the tracker reports attribute *names*, not just node ids.** `ChromeMutations::selector`
  is now `HashMap<NodeId, SelectorTouch { attrs: BTreeSet<String>, structural: bool }>`:
  `set_attr`/`remove_attr` record the name they wrote (`record_attr`), `reconcile_row_list` and
  `remove_children_with_class` record a child-list change (`record_structural`). The name is what lets
  `lumen_layout::style::restyle_root_set_for_node_change` ask, per node, whether any selector could
  reach a *sibling* from a compound matching it — otherwise it must widen every change to the parent's
  whole subtree, which on a one-character omnibox keystroke re-cascaded all 12 elements of
  `div.omnibox` to byte-identical styles. A sheet-wide "does any selector use `+`/`~`" test would give
  the same answer on today's `chrome.html` and lose it the day someone adds one unrelated `.a + .b`
  rule; with the name in hand, that rule only widens the nodes its left compound can actually match.
  `structural` stays conservative — no attribute name describes "the child list moved", and
  `:nth-child`/`:empty`/sibling combinators all react to it. See BUG-341 "S17".

- **CC-14: default flip** (`crates/shell/src/main.rs`): `css_chrome_enabled` is now `true` unless
  `LUMEN_LEGACY_CHROME=1` — engine chrome ships by default; the opt-in `LUMEN_CSS_CHROME=1` flag CC-4
  introduced is retired (same shape as ADR-018's V8 cutover, see ADR-021). Explicit parity checklist
  (navigation/tabs/panels/themes/DPI-zoom/split-view, mapped to which scenarios are engine-rendered vs.
  permanently-legacy-overlay) and what it found — a latent MCP/BiDi coordinate bug in
  `resolve_automation_target` (hardcoded `toolbar::CHROME_H`/`left_dock()` instead of the existing
  single-source-of-truth `page_offset()`, harmless while the flag defaulted off, would have silently
  misfired every automated click/type once engine chrome became default — fixed in the same slice) —
  documented in `docs/tasks/p1-css-chrome.md` §CC-14, not duplicated here. `cargo test -p lumen-chrome`
  (61/61), `cargo test -p lumen-shell` (1721+1/1722), `cargo test -p lumen-a11y` (23+134/157) green;
  `python graphic_tests/run.py --continue-on-fail` run against the new default (mandatory — the flip can
  move pixels near TEST-00's magenta calibration).

- **CC-15-3: legacy chrome paint/hit-test removed** (`crates/shell/src/{toolbar.rs,tabs/strip.rs,
  tabs/archive.rs,address_bar.rs,main.rs}`): everything the `!self.focus.active &&
  !self.css_chrome_enabled` gate guarded is gone (~2100 lines) — `build_toolbar`/`build_tab_bar`/
  `build_inline_field`/`build_dropdown` and friends. Geometry constants (`CHROME_H`, `avatar_x()`,
  `TAB_BAR_HEIGHT`, `LAYOUT_BTN_W`, `SETTINGS_BTN_W`) and data types (`TabStrip`, `TabEntry`,
  `TabLayout`, `ArchivedTab`) stay — read unconditionally by `content_layout_viewport()`,
  `resumed()` and the keep-forever panels. Two things the cut-out surfaced, both fixed in the same
  slice because deletion would otherwise have dropped behaviour silently: the removed layout-toggle
  button was the only caller of `set_tab_layout` outside the settings-panel snapshot (now
  `Lumen::persist_tab_layout()`, called from the keyboard/palette toggles), and
  `chrome_model_snapshot` fed `ChromeSuggestionModel` raw `label()`/`sub_label()` while the removed
  `build_dropdown` punycode-guarded both — DS-6's IDN spoof guard was bypassed for `#omniDropdown`
  rows since the CC-14 flip (now `address_bar::chrome_suggestion_text()`). Three parity gaps filed
  rather than silently deleted, their data kept under `#[allow(dead_code, reason = "BUG-NNN: …")]`:
  BUG-408 (archive panel unreachable), BUG-409 (tab-group colours unrendered), BUG-410 (dropdown
  row type tag lost). `strip::hit_test`/`TabHit` were kept at the time — the live, ungated
  right-click tab-context-menu path still used them, which was itself a second BUG-404 site.
  **BUG-404 (fixed 2026-07-31):** the right-click path now resolves the tab under the cursor via
  `Lumen::chrome_hit_test` + `data-tab-id` (same mechanism `ChromeAction::SelectTab` uses for a
  left-click); `strip::hit_test`/`TabHit` had no remaining caller and were removed along with the
  private helpers/tests that only they used.

- **CC-15-4: legacy paint of ten gated `panels/*` removed** (`crates/shell/src/panels/{bookmark,
  print,settings,cert,history,ai,sidebar,shields,permission}_panel.rs`, `command_palette.rs`,
  `main.rs`): each module's `build_panel` (plus `settings_panel`'s `tooltip_for`/`build_tooltip`),
  every paint-only helper that fell dead with it (`emit_*`/`push_*`/`render_*`/`tt_*`/`txt`/
  `truncate*`/`uniform_radii`), the paint-only colour/metric constants, the tests of the removed
  builders, and the gated paint call sites in `main.rs` — ~3.5k lines. Panel *state* and `hit_test`
  stay: `chrome_model_snapshot` reads the state, and the still-gated `MouseInput` branches read the
  hit-tests. Two follow-ons this cut-out surfaced: the `settings_hover` field plus its `CursorMoved`
  writer were dead work (they fed only the removed tooltip — every mouse move with the settings panel
  open recomputed hover and forced a redraw for nothing; removed), and the three *ungated* hit-tests
  (`command_palette`, `shields_panel`, `permission_panel`) remain live — while the engine chrome's
  own overlay is open, a click inside the panel's legacy rectangle can be swallowed by an invisible
  hit-test or activate the wrong row. Unlike the CC-15-3 tab-context-menu site (BUG-404, fixed), this
  one isn't a simple offset swap — `.cp-row` carries no `data-action`/`data-idx` at all, so removing
  the legacy hit-test would break palette-row activation outright; needs either a measured chrome-node
  rect or new `ChromeAction`s (tracked as BUG-461). **Fixed 2026-08-31
  (P3):** took the measured-rect path — `Lumen::chrome_cp_box_rect`/`chrome_cp_row_rects`/
  `chrome_perm_popover_rect` read `.cp-box`/`.cp-row`/`#permPopover`'s real boxes out of
  `chrome_layout`, and all three `hit_test()`s now bound-check against those instead of a guessed
  viewport-centred box or a `window_w`/`toolbar::CHROME_H`-anchored corner (the two had drifted —
  e.g. an assumed 560px palette box against the real CSS 600px `.cp-box`). **Superseded (UX-CHROME-PANELS 20):** `chrome_cp_box_rect`/`chrome_cp_row_rects` and `command_palette::hit_test` are gone — `.cp-row` carries `data-cp-index`, a click resolves through `chrome_hit_test`, a hit on the `#cpOverlay` scrim itself closes. One parity gap filed:
  BUG-411 (`#permPopover` carried neither the current domain nor the
  shields on/off indicator, and had rows only for Camera/Microphone — Notifications and Clipboard
  were unreachable from the UI). **Fixed 2026-08-20 (P3):** the design reference gained
  `#permDomain`, a `#shieldSiteRow`/`#shieldSiteToggle` per-site shields switch (new
  `data-action="toggle-site-shields"` → `ChromeAction::ToggleSiteShields`) and the two missing
  `.perm-row`s, all built from CSS classes the asset already had, so the `build.rs` parse-gate was
  untouched. `ChromeModel` gained `popover_domain`/`site_shields_on` and `permissions` went to
  `[ChromePermState; 4]`. The switch is the real control, not the legacy indicator: it flips
  `ShieldsPanel`'s per-host state, which `Lumen::sync_adblock_filter` mirrors into
  `lumen_network::set_global_adblock_enabled` — the same call `switch_tab` used to feed with the
  orphaned `TabEntry::adblock` (permanently `false` since CC-15 removed the in-tab checkbox), which
  had been silently disabling filtering on every tab switch.

- **CC-15-5: three orphan `Palette` fields removed** (`crates/shell/src/panels/themes.rs`):
  `toolbar_bg`, `tab_sleep_bg`, `tab_hibernate_bg` — the only fields of the 17 with no reader outside
  `themes.rs` after CC-15-3 took out `toolbar.rs`/`tabs/strip.rs` paint. The remaining 14 are live
  (the keep-forever `vertical_tabs`/`tree_tabs`/`note_viewer` overlays read them).

- **CC-15-6: rollback flag removed** (`crates/shell/src/main.rs` + seven `panels/*`, `find.rs`):
  the `LUMEN_LEGACY_CHROME` env var and the `css_chrome_enabled` field are gone, along with all 24
  branches they gated — every legacy side deleted, every engine side kept as the only path
  (`page_offset`, `point_over_chrome`, chrome hover/active tracking, click routing, cursor icon,
  the chrome animation/transition tick, the render-time page offsets — the last of which was a
  second copy of `page_offset()`'s formula and now calls it). Two shape changes: `chrome_doc` is
  always `Some` (the `Option` stays — 20+ readers go through it — which leaves `chrome_ax_nodes`'
  DS-17 synthetic fallback as an unreachable `None`-arm), and `dockable_sidebars()` shrank from 4
  entries to 2 (`ID_AI`/`ID_SIDEBAR` were entries with a permanent `visible: false` since CC-10b;
  entries with no purpose, not sidebars with no width). Removing the gate made seven panels' legacy
  `hit_test` unreachable — the CC-15-4 method ("delete the gate, let clippy enumerate the dead")
  produced 84 warnings in one pass, all swept: `find.rs`'s whole bar overlay, the panels'
  `hit_test`/`*Hit`/layout constants/`SettingsSection`, and `main.rs`'s `bookmark_anchor`/
  `history_panel_anchor`/`finish_bookmark_drop` plus the bookmark drag machinery. One behaviour was
  ported rather than dropped: the legacy find bar's `ERR` marker for an invalid regex now goes into
  `ChromeFindModel::count_label` (without it an invalid pattern reads as "0 matches"). Four parity
  gaps filed — BUG-419 (no colour for that `ERR`), BUG-420 (`#printOverlay` prints nothing and binds
  no print setting), BUG-421 (`#view-settings` writes no setting — `ToggleSwitch` has been a no-op
  since CC-9), BUG-422 (no actions on history/bookmark entries) — with the now-readerless state kept
  under `#[allow(dead_code, reason = "BUG-NNN: …")]`.

- **BUG-408 fix (2026-07-31, P1): tab-archive panel added to the engine chrome.** The frozen design
  reference had no archive UI at all (unlike downloads/history/bookmarks, which CC-9/CC-10b already
  ported) — `.nt-restore` on `about:newtab` ("Восстановить закрытые") was the only pre-existing hook,
  and it was purely decorative (no `onclick`). Fixed by extending the reference itself (not
  `assets/chrome/chrome.html` directly — the generator's "changes only through the reference" rule,
  CC-13, applies to genuinely new markup too): a new toolbar button `#archiveToggleBtn`, `.nt-restore`
  wired to the same action, and `#archivePanel`/`.arc-list`/`.arc-card` (1:1 structural mirror of
  `.downloads-panel`/`.dl-list`/`.dl-card`, plus a `.arc-stripe` container-colour strip reusing the
  tab row's `.container-stripe` flex-child trick rather than absolute positioning). Three new
  onclick→data-action mappings of the 2026-09 generator (`toggle-archive`/`archive-restore`/
  `archive-dismiss`) plus two `ARIA_LABEL_RULES` entries. `crates/chrome/src/model.rs` gained
  `ChromeArchiveEntryModel`/`bind_archive`/`build_arc_card` (restore/dismiss buttons carry their own
  `data-archive-id` copy, same reason `.tab-close` carries its own `data-tab-id`). `main.rs`'s
  `dispatch_chrome_action` gained `ToggleArchive`/`ArchiveRestore`/`ArchiveDismiss`, reusing the
  `archive.take`/`navigate_to(PageSource::Url(...))` logic that already existed in the legacy
  pixel-geometry click handler (that handler is not deleted — `hit_test_panel` is reachable
  unconditionally per CC-15-3 — but is now effectively dead in practice, since the only writer of
  `archive.visible` is the new `ToggleArchive` action). `ArchivedTab::{title,container}`'s
  `#[allow(dead_code)]` markers are gone — both fields are read by `chrome_model_snapshot` now.
- **CC-18 srez 1: floating control panel un-stripped and wired** (the 2026-09 generator,
  `crates/chrome/src/model.rs`, `crates/shell/src/chrome_ui.rs`): `strip_demo_css`/
  `strip_demo_bar_html` removed — `#demoBar`/`#infoPanel` (7 layout forms, unmodified from the
  design reference) ship as real chrome. New `ChromeAction`s `SetDemoVariant`/`ToggleDemoMini`/
  `ToggleDemoInfo`/`SetLayout` plus new `ChromeControlPanelModel`/`ControlPanelShape`/
  `bind_control_panel` (syncs `body[data-demo]` + `.active` on the shape/profile/layout buttons via
  a new `collect_by_attr` — like `find_by_attr` but returns every match in a subtree, since a button
  group needs all of them touched, not just the first). `SetProfile`/`ToggleFocus` moved out of the
  BUG-426 dead-branch into real handlers: the panel's profile buttons are a second,
  `chrome_doc`-reachable site for the same `ProfileRegistry::set_active` the legacy popover already
  performs (`reset_anonymous_cookie_jar()` extracted so both sites share the DS-16 reset instead of
  duplicating the `.expect()` clippy already flags as debt); its Focus button reuses
  `KeyCommand::ToggleFocusMode`'s exact `self.focus.toggle(...)` sequence, so the legacy ring widget
  now shows from either trigger. `ToggleTheme`/`ToggleQaPanel` stay documented no-ops (see the
  Deferred bullet below). Not done this slice: dragging the panel by its header / double-click reset
  (needs a new drag primitive at the winit event-loop level — the panel always sits at its shape's
  CSS default position). **A live check the same day found the panel invisible in the real window
  regardless** (BUG-1059, closed the same day): `#demoBar` floats
  *inside* `chrome_page_host_rect` by design, and `build_chrome_overlay_strips`'s 4-strip clip around
  that rect — built to keep `<body>`'s leftover full-window background off the live page — discards
  everything inside it indiscriminately, page-overlapping chrome included. Fixed by detaching
  `#demoBar`/`#infoPanel` from `chrome_layout`'s tree before that clip is built
  (`take_floating_panel`/`restore_floating_panel`, `chrome_ui.rs`, mirroring `take_content_area`'s
  S22 walk without its salvage step) and painting them through their own unclipped display list
  (`Lumen::chrome_floating_dl`), appended to `overlay_buf` right after the strip-clipped segment.
  `docs/state/ROADMAP.md` CC-18 has the full revision note.
- **Popover segment order (2026-12-09, PRISM-9 follow-up).** BUG-1605's salvaged popovers
  (`#tabCtxMenu`, `#pageCtxMenu`, `#findBar`, view overlays) used to be *prepended* to
  `overlay_buf` — i.e. painted under the chrome strip segment. A popover that crosses the
  `chrome_page_host_rect` edge (the tab context menu opens from a rail row and runs onto the page)
  came out with its box-shadow blurred back into the host rect, dimming the menu's own background
  over the page half. The segment is now appended after the strips (`redraw_requested.rs`), which is
  also what "painted unclipped on top" means; hit-testing is unchanged (the popovers are still in
  `chrome_layout`, only lifted for paint). Verified live: the menu reads uniformly on both sides of
  the rail edge.
- **UPD-9 `#updateBar` + settings "Обновления" block (2026-09-23):** the reference gained a
  `position:fixed` `#updateBar` under `<body>` (detached as a floating panel by the shell, like
  every other overlay) and a General-section block with `#updAutoToggle`/`#updCheckStatus`; five new
  `data-action`s. Bound by `src/model/update_bar.rs` — a child module of `model` so it reuses the
  tracked primitives (`set_text`/`set_class_token`) and stays inside `bind_model_tracked`'s
  mutation report; `ChromeModel::update: ChromeUpdateModel`. The static `.on`/`.hidden` classes the
  reference ships with are overwritten on every bind, so the asset's demo state never leaks.
- **DEMO-PANEL: the floating control panel is gone (2026-12-08, owner's decision).** `#demoBar` and
  the `#infoPanel` prototype explainer were the design reference's own harness, not a product
  surface: markup (`assets/chrome/base/20-shell-body.html`), CSS (`.demo-*`, `body[data-demo]`,
  `.info-panel`), the `ChromeControlPanelModel`/`ControlPanelShape`/`bind_control_panel`/
  `collect_by_attr` half of `model.rs`, the shell's `control_panel_shape`/`_mini_open`/`_info_open`
  fields, and the generated `ChromeAction`s (`SetDemoVariant`, `ToggleDemoMini`, `ToggleDemoInfo`,
  `DragPanel`, plus `SetLayout` and `ToggleTheme`, whose only call sites were panel buttons) are
  deleted. With the panel went CC-18 срез 3's drag placement: `FloatingPanelDrag`/
  `FloatingPanelPress`/`is_double_press`/`drag_offset`, `chrome_float_offsets`,
  `floating_panel_drag_to`/`_end_drag`/`_reset` and the offset branch in
  `rebuild_chrome_floating_dl`/`floating_panel_hit` — nothing else ever carried
  `data-action="drag-panel"`. `chrome_float.rs` keeps the detachment half (still used by
  `#updateBar`/`#dialogBox`/…#profileFrame) and press routing for those panels. Consequence worth
  knowing: the panel's ☾/☀ button was the only clickable theme switch — the settings view's theme
  radio is still unwired (BUG-421), so `ShellTheme::to_settings_str`/`AccentPreset::key` now carry
  the same BUG-421 allow. The BUG-625 mono-measurement test moved to the settings view's
  `2/4/6px` fragment (its old fixture was `.demo-hint kbd`).

## Deferred

- **`<template>` markup + `templates::IDS` population**: the frozen design reference has none —
  CC-6's list rebuilds (tab rows, workspace buttons) construct nodes programmatically instead (see
  above). Revisit if/when the reference grows real `<template>` markup (e.g. omnibox suggestions,
  download cards, history entries in CC-9/CC-10) rather than retrofitting it onto CC-6's rebuilds.
- Tab-row icon glyphs (favicon symbol, `×` close icon) in `bind_model`'s rebuilt rows — simplified to
  a first-letter fallback; visual finish, not blocking any DoD.
- Shields-count / downloads-progress `ChromeModel` binding — mentioned in the CC-6 brief's
  description but not required by its DoD sentence; same rebuild pattern as tabs/workspaces once
  picked up.
- `SetProfile` dispatched from the profile-menu **popover** click — still routed through the legacy
  popover (CC-15-1 keeps that overlay deliberately); `SetPermission`/`ClosePalette`/`CloseModal`/
  `OmniGo` were wired by CC-9/CC-10, and `SetSettingsSection`/`SetSidebarTab`/`CloseRightSidebar` by
  CC-10b (see below). The remaining demo-only `ChromeAction`s dispatched as permanent no-ops
  (`ArchiveCard`, `ToggleSwitch`, `ToggleFocusTimer`, `SetDevtoolsTab`) have no clean 1:1 backing
  state, or (`ToggleSwitch`) no way to resolve which of the remaining identical `.toggle` elements
  was clicked from `data-action` alone. (`ToggleTheme`/`ToggleQaPanel` used to be on that list; their
  only buttons lived in the demo panel, removed by DEMO-PANEL.) `ToggleSidebar` is wired (CC-8).
- Omnibox suggestion **dropdown** rendering (CC-9): keyboard `ArrowUp`/`ArrowDown` selection already
  updates `address_bar`'s own state (and `chrome_omnibox_value` already reflects a selected
  suggestion in `#omniInput`'s value), but the dropdown list itself is not painted under the flag —
  the legacy dropdown builder is gated off alongside the rest of the legacy toolbar (CC-4).
- Chrome-document CSS-animation ticking (CC-11): `.spinner`'s `@keyframes spin` is present in the
  asset and parses fine (CC-3's build-gate already validated it), but no `AnimationScheduler`
  instance runs over `chrome_doc` yet — only the page document is ticked
  (`Lumen::animation_scheduler`). A "restoring…" tab row renders the spinner element statically until
  CC-11 wires a chrome-side scheduler instance into the frame loop.
- Tree-tab indentation beyond one level (`.tab-row.child`): the asset's CSS has no `depth`-scaled
  indent rule, so `ChromeTabModel::is_child` collapses `tabs::tree::depth_of`'s full depth to a single
  boolean — a grandchild renders at the same indent as its parent's direct children. Would need a new
  CSS construct in the reference (out of scope for CC-8/CC-CSS-*, this is a markup gap not an engine one).
- **Скины хрома** (`body[data-skin]`): `lumen_chrome::SKINS` (`default`/`midnight`/`contrast`/
  `compact`/`zen`/`deck`/`prism`) — token-override blocks in `assets/chrome/chrome.html`'s own `<style>`;
  `ChromeModel::skin` binds the attribute like `data-theme`, `ChromeAction::SetSkin`/`ToggleZen`
  go through `Lumen::apply_chrome_skin` (normalise → prev-skin memory for zen → persist via
  `BrowserSettings::skin`/`set_skin` → `relayout_chrome_host`). Zen is the odd one out: its CSS
  `display:none`s `#sidebar`/`#hbarTabs`/`.hbar-ws`/`#workspaceBar` rather than
  overriding tokens, and the `.tb-right` moon button toggles it with restore of the previous
  skin (`chrome_skin_before_zen`, session-only). `deck` is the first *layout* skin
  (docs/design/proposals-2026-11/deck.html): its own `#chromeDeck` root (top bar, filmstrip
  `#deckFilm`, coverflow `#deckCards`, dock) replaces `.app-frame` via
  `display:none`, and `#contentAreaDeck` is a **second page-host** — `relayout_chrome_host`
  tries `CONTENT_AREA` then `CONTENT_AREA_DECK` and takes whichever has a layout box.
  `bind_deck` (model.rs, runs only for `skin=="deck"`) rebuilds filmstrip `.deck-fc` and
  coverflow `.deck-cf` cards from `model.tabs` (circular offset ≤ `DECK_CARD_REACH`, transform
  inlined per card); `ToggleDeckCards` flips `body[data-deck-cards]` (`deck_cards_open`,
  session-only), `DeckPrev`/`DeckNext` step `tab_strip.active` circularly. NB: since 2026-09-23 the
  asset was hand-edited and had drifted from `scripts/gen_chrome_assets.py` + `lumen-v3_3.html` (the
  asset carried ~235 ids the frozen reference lacked). On 2026-12-02 that generator was replaced by
  the parts assembler and the asset was cut into `assets/chrome/{base,skins}` — see Invariants.
  `prism` («Призма», PRISM-6) is a *layout* skin without a second root: `skins/prism/skin.css`
  turns the classic frame into the mockup's four zones — `.toolbar` is taken out of flow and
  stretched across the window, `#sidebar` (already a vertical tab list) becomes the rail with
  `.sb-workspaces` on top, `.hbar-row1` is hidden, and `#appFrame` gets a 44 px top inset and a
  24 px status-line cut. The rail is forced visible with `display:flex !important` regardless of
  `body[data-layout]` (the horizontal strip would be a second, empty tab list). `#mainCol` carries
  the page frame: the page texture covers `#contentArea`'s own border box, so a border/outline on
  the host never paints — the frame lives one level up. `--ws-color` set from the model does not
  reach descendants, so the model writes concrete colours (`#mainCol`'s `border-color`, the
  status cells' text) instead of a custom property. The status line and the logo/brand live in
  `skins/prism/root.html` (`.prism-status`/`.prism-logo`/`.prism-brand`), `bind_prism` fills the
  workspace name and tab count. PRISM-7 (2026-12-09) added the two bindings the mockup's top line
  needs: the «ЛУЧ» load indicator (`.prism-beam`: a sweeping bar while a navigation is live, the
  total `LoadTimings::final_frame_ms` label after it, a red dot from the page's `BlockedLog`
  count) and the account chip next to the address (`.prism-acct`: the active tab's account name
  and colour, `data-tab-id` so `open-tab-accounts` opens the picker on that row). Every node the
  skin adds carries a `data-tip` naming its data source, which is what
  `update_chrome_tooltip` renders. PRISM-9 filled the crumbs and the per-workspace tab count.
  PRISM-11 (2026-12-09) turned «ЛУЧ» into the pipeline inspector: `#prismStatPhase` reads
  `load_marks::current_stage()` — the stage the load pipeline is in *right now*, published from
  the pipeline thread at the HTML/CSS/LAYOUT/PAINT/JS boundaries (СЕТЬ ends at the pipeline
  start); a click on the beam toggles `#prismInspector`, six rows of stage / crate / milliseconds
  from `LoadTimings::stages`, and the command-palette entry «Спектр: полный ряд»
  (`prism_spectrum_full` in settings, default off) swaps the beam's label for six stage cells.
  Only a stage *change* triggers a chrome relayout (`Lumen::prism_stage_seen`), so the label
  moves live without rebinding every frame.
  PRISM-12 (2026-12-10) wired the network spectrometer (`.prism-spectro`): `bind_prism` reconciles
  one `<i>` per request from `ChromeNetworkModel::spectro` — the last 12 entries of the same
  `NetworkLog` the DevTools panel reads (green allowed, red `blocked`, height bucketed by
  `duration_ms`) — and `#prismSpectro` carries `data-action="toggle-network"`. The log is cleared
  at navigation start (`page_load.rs`, next to `resource_timing::clear`), not in
  `apply_loaded_page`: the late place wiped the requests the incoming page had already made, which
  also left the DevTools panel empty right after every load. A new `NetworkLog::revision` rebinds
  the chrome only when another request was recorded (`Lumen::prism_net_seen`).
  PRISM-13 (2026-12-10) made the lens «⚖» real: `Event::RequestCompleted` now carries `bytes` (the
  response body on the wire, before Content-Encoding), `NetworkEntry::bytes` stores it and
  `NetworkLog::page_weight_bytes` sums the completed rows of the current load — the log is cleared
  at navigation start, so that is «what this page downloaded». `page_weight.rs` holds the two pure
  rules (the `human_bytes` label, the 500 ms blocking-JS threshold); the JS number is the last
  load's JS stage from `LoadTimings::stages`. The button reads `⚖ 1.2 МБ · тяж.` when the stage is
  over the threshold, and a click toggles `#prismWeightCard` — a floating panel detached like the
  lens, with the weight, the JS time and «Усыпить вкладку» (`Lumen::sleep_active_tab`: park the
  page in `bg_tabs`, evict it to SQLite, step to the next tab of the workspace) and «Перезагрузить
  без кэша» (the same `config::request_hard_reload` path as Ctrl+F5). `prismStatNet` shows the real
  weight too; its banner counter stays «(demo)» — the skin does not know the banner count.
  A prism-only element must ALSO be added to the unconditional hide list at the top of
  `skins/prism/skin.css` (`.prism-left,…{display:none}`): `body[data-skin="prism"]` rules do not
  apply in the other six skins, and a `position:fixed` card there lays out as an ordinary block at
  the end of `<body>` — it pushed the page host down and broke `bug405_slice52/57` (PRISM-13).
  PRISM-14 (2026-12-10) finished the rest of the lens: «☰» is `data-action="toggle-reader-view"`
  (the F9 path, `Lumen::toggle_reader_view`), «♪» is `toggle-read-aloud` — a page-side toggle that
  speaks `document.body.innerText` through `speechSynthesis` (the platform process behind it is
  killed by the second click, see `crates/js/src/speech.rs`), and «📷» is `capture-page-shot`:
  `render_current_page_to_png` → `page_shot::save` under `<data>/screenshots/shot-<ms>.png`, then a
  new tab with `page_shot::viewer_html` (the PNG as a `data:` URL, so the tab survives the file
  being moved). Only the night-mode moon stays demo — PRISM-18.
  PRISM-16 (2026-12-10) added `#prismTabPreview`: hovering a sidebar tab row opens a card to the
  right of the rail (`ChromeTabPreviewModel`: title, address and one meta line). The trigger is
  shell state, not CSS: the preview follows `chrome_hovered_nid` to the nearest row inside
  `#sbTabs` (`data-tab-id`, so the horizontal strip never triggers it), arms a 450 ms deadline
  (`tab_preview_pending`, joining `about_to_wait`'s wakeups like the tooltip), and the card closes
  on leave, Esc and a right-click on the tab. It is suppressed while a tab drag is live or the tab
  context menu is open — both would otherwise sit under it. The address comes from whichever page
  state the tab has (`source`, `bg_tabs`, `lazy_tabs`, `hibernated_tabs`); there is no per-tab
  memory report (only the window-wide `automation_mem_report`), so the memory part of the meta line
  is simply absent, which the brief allows. The card is a floating panel (detached like the lens)
  and must stay in the unconditional hide list at the top of `skins/prism/skin.css`.

## Invariants

- `assets/chrome/chrome.html` is assembled from the parts under `assets/chrome/base/` and
  `assets/chrome/skins/<name>/` in the order of `assets/chrome/parts.txt` by
  `python scripts/gen_chrome_assets.py` (`--check` exits 1 on drift); `crates/chrome/build.rs`
  refuses to build while the assembled file differs from its parts. Edit a part, never the assembled
  file. The former generator from `docs/design/lumen-v3_3.html` is gone — it stopped tracking the
  asset on 2026-09-23. What the design may show or do, which names are reserved and how to extend it
  — [`docs/how-it-works/chrome-contract.md`](../chrome-contract.md); a commit that adds or changes an entry
  point reruns `python scripts/gen_chrome_contract.py` in the same commit.
- `src/gate.rs` must stay self-contained (its own `use`s only, no `super::`/crate-root references):
  `build.rs` splices it in verbatim via `include!`, so anything importing from outside the file
  would need duplicate `use`s at two different inclusion sites.
- `chrome_gen.rs` is regenerated by every `cargo build`/`check`/`test` of this crate (`OUT_DIR` is
  not committed) — never assume its content between builds; read `ids`/`ChromeAction` from the
  compiled crate, not by grepping `target/`.
- `UA_DEFAULTS` deliberately carries only `html{user-select:none}` (CC-CSS-6) and NO
  `font-family`. The chrome document is laid out by the ordinary engine, so it starts from
  `lumen_layout::ComputedStyle::root()`, whose default family became `serif` in BUG-128 ч.2;
  chrome is insulated from that solely because the asset itself declares
  `body{font-family:var(--font-ui)}` (Inter → -apple-system → Segoe UI → Roboto → sans-serif)
  and every chrome element inherits from `<body>`. A UA pin here would be dead weight — an
  `html` rule loses to the asset's `body` rule. Regenerating the asset without that `body`
  declaration would silently switch all chrome text to Times New Roman; the test
  `ua_defaults_need_no_font_family_because_the_asset_sets_its_own` exists to catch exactly that.
  Note this also means chrome does NOT use the bundled Golos Text face for most of its text —
  the reserved-name path in paint (`font_family: vec![]` → Golos Text) covers the *imperative*
  shell overlays (tooltips, panels, omnibox), not this document.
