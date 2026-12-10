# lumen-driver

Programmatic interface to the Lumen engine. Enables level 2–3 testing (docs/plan/lumen-plan.md §15):
headless pipeline without winit/wgpu/ffmpeg.

## Done

- **Done (preload-скрипты — BUG-1811, [P3], 2026-11-15):** `AutomationCommand::{AddPreloadScript{id, function_declaration}, RemovePreloadScript(id)}` + `LiveWindowSession::{add_preload_script, remove_preload_script}`. Шелл пишет их в процесс-глобальный реестр `lumen_js::v8_runtime`, который `install_dom` исполняет в каждом новом документе (top и кадры, до собственных скриптов страницы) — см. `docs/how-it-works/subsystems/js.md`. BiDi `script.addPreloadScript`/`script.removePreloadScript` доходят до живого окна; `contexts` пока только книжный учёт (одно окно).

- `BrowserSession` trait: 6 resources (screenshot, a11y_tree, layout_snapshot, computed_style,
  network_log, console_log) + 8 tools (navigate, new_tab, click, type_text, scroll, wait, eval, query). `new_tab` (2026-07-17, live perf audit): `AutomationCommand::NewTab` -> shell `open_new_tab()` + `navigate_to`; trait default falls back to plain `navigate` for tab-less sessions (`InProcessSession`).
- **Done (tabs — COMPAT-CORPUS-3-TABS, [P2], 2026-10-20):** `BrowserSession::{list_tabs, switch_tab, close_tab}` (default `Err` for sessions without a tab strip); `LiveWindowSession` round-trips `AutomationCommand::{ListTabs, SwitchTab(id), CloseTab(id)}` / `AutomationReply::Tabs(Vec<TabInfo>)`. `id` is the stable `TabEntry::id`, not the strip position. **Invariant:** the shell's `SwitchTab` sets `Lumen::automation_tab` to the chosen tab (`Navigate` and the background-aware `Eval` follow it, BUG-1199) — switching without it makes the next `navigate` pull the foreground back to the opener; `CloseTab` refuses the last tab and re-points `automation_tab` at the tab that took the focus when the target itself was closed. `TabInfo::url` is the tab's page source (requested URL), not `location.href`.
- `InProcessSession`: full headless pipeline (encoding → HTML parse → CSS cascade → layout)
  using bundled Inter-Regular. Shares engine crates directly, no IPC.
- Simple CSS selector engine: tag, `#id`, `.class`, `tag.class`, multi-class combinations.
- `A11yNode` tree built from ARIA role mapping of HTML tags.
- `BoxModel` list from layout tree walk (border-box + margin-box).
- `ComputedProperties` map extracted from `ComputedStyle` fields.
- 12 unit tests (session + selector parser).
- `WinitSession::click/type_text/eval` (SDC-1a, 8A.7 Ф4 driver-side, `crates/driver/src/winit_session.rs`):
  headless DOM-level semantics, distinct from `InProcessSession`'s stubs below.
  `click` resolves the `Target` to a `NodeId` and follows a real `<a href>` (via
  `navigate()`, `is_navigable_href` excludes `#`/`javascript:`/`mailto:`/`tel:`) or
  toggles `checked` on a checkbox/radio; `type_text` writes the `value` attribute
  (overwrite, not append — errors on non-input/textarea targets); `eval(js)` builds a
  one-shot `V8JsRuntime` (feature `v8`, on by default — S12b-22 ported this off
  `QuickJsRuntime` and dropped the `quickjs` feature) bound via `install_dom` to a
  **clone** of the current DOM (mutations from `eval` do not feed back into the
  session's own layout/paint state — that bidirectional wiring is the larger 8A.8
  migration) and returns the result as a JSON string
  (`lumen_core::ext::JsValue::to_json_string`). `AutomationCommand`/`AutomationReply`
  (`crates/driver/src/types.rs`) are the published contract shell integrates against
  (SDC-1b). Tests: `crates/driver/tests/cases/test_automation_commands.rs`.
- `AutomationHandle`/`AutomationRequest` (`crates/driver/src/automation.rs`, SDC-2): the
  request/reply half SDC-1b was missing — `Lumen`'s automation channel used to fan every
  reply out through one `Sender<AutomationReply>` whose receiver was immediately dropped
  (`let (automation_reply_tx, _) = channel()` in `main.rs`), so callers outside the shell
  process had no way to read a result. `AutomationRequest = (AutomationCommand,
  Sender<AutomationReply>)` carries its own one-shot reply channel per call;
  `AutomationHandle::execute(cmd, timeout)` sends it and blocks on `recv_timeout`;
  `execute_cancellable(cmd, timeout, &CancelFlag)` (MCP-STD-S5) does the same but polls an
  `Arc<AtomicBool>` flag in ~50 ms `recv_timeout` slices — when set (an MCP
  `notifications/cancelled`), it returns the cancel error while the queued window command
  still completes on its own. `main()`
  now builds the channel before dispatching to any CLI mode (not inside `run_window_mode`),
  so `--bidi-port`/`--mcp-live-port` front-ends spawned earlier already hold a valid handle.
  `execute()` also invokes an optional wake callback (`set_wake`, `WakeFn = Arc<dyn Fn() +
  Send + Sync>`, shared via `Arc<Mutex<..>>` so it's visible to clones handed out before the
  callback is attached) after enqueueing — without it, a command from a BiDi/MCP thread has
  no way to interrupt a parked `winit::ControlFlow::Wait` event loop (an `mpsc` send isn't an
  OS event/timer/redraw), so it could sit undrained indefinitely. The shell attaches the real
  callback (`EventLoopProxy::send_event(LoadEvent::AutomationWake)`) once its event loop
  exists — see `docs/how-it-works/subsystems/shell.md` SDC-3 entry.
- `LiveWindowSession` (`crates/driver/src/live_session.rs`, SDC-2): a full `BrowserSession`
  impl over `AutomationHandle` — same trait `InProcessSession`/`WinitSession` implement, so
  `lumen-bidi-server` and `lumen-mcp` drive a real window with no protocol-specific glue.
  Real round-trips: `navigate`/`click`/`type_text`/`scroll`/`wait`/`eval`/`screenshot`/
  `query`/`a11y_tree`/`console_log` (+ `query_a11y`/`query_a11y_all`, composed locally from
  `a11y_tree()`). `AutomationCommand` gained `Query(String)`/`A11yTree`/`ConsoleLog` variants
  for this (shell-side handlers reuse `lumen_layout::selector_query::find_all_by_selector` and
  `lumen_a11y::build_ax_tree`, same helpers `resolve_automation_target`/
  `update_platform_ax_tree` already used; `ConsoleLog`, DEVX-1, reads the shell's DevTools
  console-panel buffer — `devtools::console_panel::ConsolePanel::messages()` — cleared on
  every `Navigate` so `console_log()` reflects only the current page). `current_url()` changed
  from `&str` to owned `String` across the whole `BrowserSession` trait (all implementors
  updated) — the old borrow-tied signature would have forced `LiveWindowSession` to leak
  memory on every read to satisfy the lifetime. **BUG-757 (2026-08-10):**
  `LiveWindowSession::current_url()` no longer returns that local snapshot — it evaluates
  `location.href` in the live document. The snapshot records the address that was
  *requested*, which diverges from the document's own after a server redirect (and after
  any page-initiated navigation, which never touched it at all); it survives only as the
  fallback for "no JS context yet". Layout/computed-style/network-log/
  fingerprint-isolation methods are local stub defaults (documented per-method) — the
  automation channel doesn't carry those commands yet.

- DEVX-5 (complete): `InProcessSession::click/type_text/scroll/eval/screenshot` (cargo features
  `v8`/`cpu-render`, both on by default in `lumen-driver`/`lumen-shell`) — the headless MCP
  (`--mcp`/`--mcp-port`) stubs from the table above. `SessionState.doc` changed from a plain
  `Document` to `Arc<Mutex<Document>>` (`crates/driver/src/session.rs`) so it can be shared
  with a **persistent** `lumen_js::v8_runtime::V8JsRuntime` (`js_runtime: Option<..>`, cfg-gated
  on feature `v8`) re-installed via `install_dom` on every `navigate()`/`navigate_html()`
  (mirrors the shell's per-navigate `V8JsRuntime::new()` + `install_dom()`,
  `crates/shell/src/main.rs`) — every method that previously borrowed `&state.doc` now locks
  the mutex first. `click` resolves the `Target` to a `NodeId` (`Target::Point` via
  `lumen_paint::hit_test` against the current layout tree; `Selector`/`NodeId` resolve
  directly) and dispatches `mousedown`→`mouseup`→`click` through `_lumen_dispatch_mouse_event`
  eval calls. `type_text` fires per-character `keydown`→(native `value` mutation)→`input`→
  `keyup` — the JS shim's `KeyboardEvent` dispatch alone doesn't insert text into an input, so
  the `value` attribute is written directly between `keydown`/`input`, matching
  `WinitSession::type_text`'s native-mutation approach (same per-session-type duplication
  convention as the rest of this file, not shared with `winit_session.rs`). `scroll` now calls
  the existing `scroll_page_by` instead of a no-op. `eval(js)` is the key difference from
  `WinitSession::eval`'s **one-shot** runtime: because `state.js` is created once and reused
  for every `eval()` call in the same navigation, and it shares the same
  `Arc<Mutex<Document>>` that `click`/`type_text` mutate, a DOM mutation from one `eval()` call
  (or a prior `click`/`type_text`) is visible to the next `eval()` call — proven by
  `eval_mutations_persist_across_calls` in
  `crates/driver/tests/cases/test_devx5_headless_automation.rs` — and returns
  `JsValue::to_json_string()`. A V8 init/`install_dom` failure is best-effort (matches the
  shell): navigation still succeeds, only `click`/`type_text`/`eval` return `Err` for that
  page. `screenshot()` is cfg-gated: with `cpu-render` it calls `screenshot_cpu_png()` (no GPU
  adapter needed — this is what makes headless MCP `screenshot` work without a window);
  without it, the old GPU `Renderer::new_headless` path is unchanged. **DEVX-9 (2026-08-02):**
  `click`, `type_text`, and a successful `eval` now call the private `relayout()`, which
  re-runs style+layout+display-list-build+compositor-commit via `layout_and_commit` — the same
  helper `run_pipeline` uses for the first layout after `navigate()`, so the two paths can't
  drift apart on how a `LayoutBox`/display list is produced from a `Document`. `SessionState`
  keeps the parsed `Stylesheet` (`Arc<lumen_css_parser::Stylesheet>`) alongside `doc` so a
  relayout doesn't need to re-parse CSS. `layout_snapshot`/`layout_box_by_selector`/
  `computed_style*`/`screenshot` now reflect DOM mutations made via `click`/`type_text`/`eval`,
  not just the state at `navigate()` — closing the `mutate → style → layout → paint → snapshot`
  cycle the deterministic CPU gate (`cases::snapshot_cpu`/`scripted_render`) needs for pages
  whose scripts change geometry. `BrowserSession::eval`'s receiver changed `&self` → `&mut self`
  for this (all three implementers + `lumen-bidi-server`'s two call sites updated — mechanical,
  every existing caller already held its session as `&mut`). `WinitSession` keeps the old
  no-relayout behavior — DEVX-9 scoped to `InProcessSession` only (`docs/tasks/
  p1-introspection-track.md`). `crates/shell/Cargo.toml`:
  `lumen-driver` is taken with its defaults plus an explicit `cpu-render`, and
  `lumen-driver`'s own defaults are `["cpu-render", "v8"]` — so a plain
  `cargo build -p lumen-shell` (default features) ships a headless MCP that Just Works.


- DEVX-10 (2026-08-02): `explain_element(selector)` — a single-query causal chain (DOM → style →
  layout → size → stacking context → paint commands → clip depth → compositor layer), exposed as
  `BrowserSession::explain_element` and MCP tool `x-explain-element` (ADR-024 L1 —
  `experimental: true`, first tool to carry the marker; `McpTool` gained the field with
  `skip_serializing_if`, so the 8 pre-existing tools' JSON shape is unchanged). Implementation is
  session-agnostic (`crates/driver/src/explain.rs::explain_element(&LayoutBox, &Document, &str)`),
  shared by `InProcessSession` and `WinitSession`; `LiveWindowSession` returns a documented default
  (SDC-2 MVP gap, same as `layout_box_by_selector`). The DOM-existence link needed a new
  `lumen_layout::find_first_dom_node_by_selector` — walks `Document` directly with the same full
  CSS3 selector engine as `find_box_by_selector`, so it can see `display:none` nodes that
  `find_box_by_selector` deliberately excludes (`BoxKind::Skip`). The paint/clip/layer links read
  `ProvenanceIndex::spans_for(lb.origin)` (DEVX-7) — using `lb.origin` (the `(node, role)` pair,
  ADR-025 §1) directly is what keeps an anonymous inline-run's paint from being folded into its
  parent element's chain (DoD, proven by
  `anonymous_inline_run_paint_not_attributed_to_parent_element` in
  `crates/driver/tests/cases/test_devx10_explain_element.rs`). The `heuristic` field is a labelled
  guess (zero geometry, or an overflow-clipping ancestor whose rect doesn't intersect the box's) —
  computed only when `commands_emitted == 0`, and explicitly not treated as fact (ADR-024).

- DEVX-11 (2026-08-02): `explain_page()` — page-level aggregate (invariant-firing counts by
  category plus telemetry), exposed as `BrowserSession::explain_page` and MCP tool `x-explain-page`
  (ADR-024 L1 — `experimental: true`). Implementation is session-agnostic
  (`crates/driver/src/explain.rs::explain_page(&LayoutBox) -> ExplainPage`), one tree walk for
  `box_count`/`anonymous_box_count`/`overflow_element_count` plus one `build_display_list_ordered`
  call for `command_count`/`max_clip_depth`; `relayout_count` is filled in afterward by
  `InProcessSession` (new `SessionState::layout_pass_count`, incremented in `layout_and_commit`'s
  shared tail — `1` after `navigate()`, `+1` per DEVX-9 `relayout()` call) — `WinitSession`/
  `LiveWindowSession` leave it `None` (documented gaps: `WinitSession` doesn't relayout after
  mutation at all yet, `LiveWindowSession` is the SDC-2 MVP stub). Invariant counts reuse new
  non-panicking counting APIs added alongside DEVX-8a/8b's existing `debug_assert!`-only checks —
  `lumen_layout::count_geometry_violations`/`GeometryViolationCounts` and
  `lumen_paint::count_paint_violations`/`PaintViolationCounts` — deliberately separate walks from
  the panicking `check_geometry`/`check` (not a refactor of them), so a violation on one page in a
  batch/corpus query gets *reported*, not turned into a process abort; `paint`'s coverage counter is
  additionally defensive against a malformed span range that the panicking version relies on an
  `assert!` to stop before indexing. `ExplainPage::invariant_violations` covers only the two
  invariant modules with an organized per-category counting API — DEVX-8a's other three sub-checks
  (`var()` in `style.rs`, containing-block in `lay_out_inner`, DOM-cycle guard in `lumen-dom`) and
  paint's `PropertyTrees` reachability check stay pipeline-only `debug_assert!`s, same narrowing
  spirit as DEVX-8a/8b/10 (`docs/tasks/p1-introspection-track.md` §DEVX-11).

- DEVX-12 (2026-08-02): subtree scoping — 6 new `BrowserSession` methods bounding an operation to
  one element's subtree instead of the whole page: `layout_snapshot_scoped`/`query_scoped`/
  `screenshot_scoped`/`display_list_scoped` (read-only) and `relayout_scoped`/`eval_scoped`
  (mutating), exposed as MCP tools `x-scope-layout`/`x-scope-query`/`x-scope-screenshot`/
  `x-scope-display-list`/`x-scope-relayout`/`x-scope-eval` (ADR-024 L1, `experimental: true`). New
  module `crates/driver/src/scope.rs` holds the two session-agnostic pure functions:
  `display_list_scoped(&LayoutBox, &Document, sel)` — the first DEVX-7 provenance consumer across a
  whole subtree rather than one node (`x-explain-element`'s scope) — walks every box in the
  subtree, collects its `ProvenanceIndex::spans_for` spans, sorts by `range.start` before
  concatenating (spans never overlap by construction, so this exactly restores original display-list
  order, not an approximation), then reuses `lumen_paint::serialize_display_list`; and
  `crop_screenshot(png, border_box)` — decode/crop(clamped to image bounds)/re-encode over the
  existing `screenshot()` PNG, no renderer changes. `relayout_scoped` (`InProcessSession` only)
  reuses `lumen_layout::incremental`'s `mark_dirty`/`lay_out_incremental` directly on the existing
  `layout_root` (no rebuild from DOM) — cheaper than DEVX-9's full `relayout()`, but
  `lay_out_incremental` alone re-lays-out from each box's *already-stored* `ComputedStyle`, so a
  first implementation attempt was invisible to a plain `el.style.x = ...` JS mutation (caught by a
  DoD test, not by inspection). Fix, scoped narrowly by explicit user decision to avoid resuming the
  paused BUG-341 (whose `layout_mutation_incremental_restyle` is the general subtree-cascade
  mechanism this would otherwise need, with the same anonymous-box/pseudo-element identity pitfall
  ADR-025 exists for): a new private `recompute_own_style` recomputes `ComputedStyle` for **only**
  the target node (`BoxRole::Element` match, mirrors `explain::find_principal_box`'s reasoning for
  why anonymous boxes can't reuse `compute_style(doc, b.node, ..)` blindly), using the immediate
  parent's already-correct `.style` as the inherited base — one `lumen_layout::compute_style` call,
  not a cascade. Documented precondition (not runtime-checked, same style as
  `lay_out_incremental`'s own doc comment): the DOM structure under the selector must be unchanged
  since the last full layout, and inherited-property changes on the selector must not need to
  cascade to its descendants. `eval_scoped` is `eval` + `relayout_scoped` instead of DEVX-9's full
  relayout. Borrow-checker note for future edits here: the incremental pass runs through
  `self.state.as_mut()` (not moved out of `self`) so `state.doc` (immutable, for the style
  recompute) and `state.layout_root` (mutable) can coexist as disjoint struct fields; `state` is
  only `self.state.take()`n afterward, once `commit_layout` (needs `&mut self`) is the only thing
  left to call — taking it out earlier while a `MutexGuard` borrowed from `state.doc` is alive
  triggers E0505 (the guard's type keeps the borrow alive for the whole `match`/`?` desugaring's
  drop scope, not just the arm that runs). `layout_and_commit`'s tail (JS runtime rect/style push +
  property trees + display list + compositor commit) is now a shared `commit_layout(&mut self,
  &LayoutBox)`, called by both the full path and `relayout_scoped`. `WinitSession` implements the 4
  reads; `relayout_scoped`/`eval_scoped` return a documented `Err` there — its `eval()` already runs
  against a one-shot DOM snapshot (see DEVX-9 entry below), so there is no session-state mutation to
  relay out. `LiveWindowSession`: all 6 are the SDC-2 MVP gap, same pattern as `layout_box_by_selector`.

- DEVX-14 (2026-08-02): whole-page `display_list()` (new `BrowserSession` method, complements
  DEVX-12's `display_list_scoped`) — `scope.rs` gained `display_list(&LayoutBox) -> String`, the
  same `StackingTree`/`PaintOrder`/`build_display_list_ordered`/`serialize_display_list` pipeline as
  `display_list_scoped` but without a selector or subtree filter; exposed as MCP resource
  `resource://x-display-list` (ADR-024 L1). Also added MCP tool `x-computed-style` (`{selector}` →
  computed CSS properties) over the pre-existing `BrowserSession::computed_style`, which had no wire
  exposure before. Both wired for `InProcessSession`/`WinitSession`; `LiveWindowSession` documents the
  gap (`AutomationCommand` has no display-list/computed-style variant). Separately, live-window
  `layout_snapshot`/`network_log` are now real: two new `AutomationCommand::LayoutSnapshot`/
  `NetworkLog` variants, answered by `lumen-shell`'s automation dispatch. `layout_snapshot` calls a
  new `pub fn collect_boxes(&LayoutBox, &Document, &mut Vec<BoxModel>)` in `scope.rs` — pulled out of
  `session.rs`/`winit_session.rs`'s identical private copies (not refactored to share, to avoid
  touching either call site) so the shell gets the same margin-box math as a third caller instead of
  a fourth duplicate. `network_log` reads `lumen-shell`'s `NetworkPanel::entries_clone()` — the same
  `Arc<Mutex<NetworkLog>>` its DevTools network panel renders from, regardless of whether that panel
  is open — mapping its richer `NetworkEntry` (method/url/status/blocked/failed/duration) down to the
  driver's flatter one. `size_bytes` is the response body size on the wire since PRISM-13 (the log
  records the bytes `Event::RequestCompleted` carries); it was always 0 before. Scoped live-window reads (`layout_snapshot_scoped`, `explain_element`/`explain_page`,
  `query_scoped`) are unaffected — still the same SDC-2 MVP gap as before this task.
- MCP-STD-S4 (2026-12-04): cursor variants `AutomationCommand::ConsoleLogSince {since}` /
  `NetworkLogSince {since}` → `AutomationReply::*Since {entries, next_cursor}`, exposed on
  `BrowserSession` as `console_log_since`/`network_log_since` (defaults return an empty page
  with cursor 0 — headless/WinitSession buffers are never filled, so the empty answer is
  honest). The shell's buffers carry a through-numbered `seq` per record
  (`ConsolePanel::next_seq`, `NetworkLog::next_seq`) that survives the navigation `clear()`s
  and cap evictions, so a client replaying `next_cursor` sees exactly the records appended
  in between; the MCP tools `take_screenshot`/`list_console_messages`/`list_network_requests`
  are built on these (`server.rs` keeps a per-connection "since last call" cursor).
- MCP-STD-S6 (2026-12-04): the MCP protocol layer moved to the official `rmcp` SDK
  (ADR-038). `LumenMcp` implements `rmcp::ServerHandler` over `Arc<Shared2<S>>`
  (`Mutex<Core<S>>` + tool/resource tables) — `tools/call` dispatches on
  `spawn_blocking` with `lumen_driver::set_cancel_token` wired to the request's
  `CancellationToken` (cancelled by rmcp on `notifications/cancelled`);
  `notifications/progress` goes through `context.peer.notify_progress`.
  `serve_stdio`/`serve_tcp` adapt the std::io line transports
  (`LineTransport` — a `rmcp::transport::Transport` impl; the TCP token gate
  and the legacy-compat `initialize` param shim live in its reader thread).
  `http::spawn_http` serves Streamable HTTP (`POST/GET/DELETE /mcp`) via
  rmcp's `StreamableHttpService` behind a minimal HTTP/1.1 front — Bearer
  token from `<exe_dir>/data/mcp-http.json`, loopback bind, `Origin`→403.

- DEVX-2: non-pixel golden regression layer (`crates/driver/tests/cases/test_devx2_golden.rs`),
  modeled on `graphic_tests` but asserted through `BrowserSession` (`layout_box_by_selector`,
  `computed_style_snapshot`, `query_a11y`/`query_a11y_all`) instead of pixel diffing — runs via
  `cargo test -p lumen-driver`, no GPU/Edge. Fixtures: `crates/driver/tests/fixtures/golden-*.html`
  (container/flex geometry, cascade specificity + inheritance, form-control accessible roles).
  Surfaced BUG-294 (flex-item `margin-left` double-applied in
  `lay_out_flex`'s row branch) — the fixture uses `gap` instead of per-item `margin` to avoid
  baking that bug into the golden baseline.

- **Done (HSTS in driver-built clients — BUG-402, 2026-08-11):** `session::build_http_client` and the http(s) branch of `winit_session::navigate` build
  their own `HttpClient` (the shell sits above this crate, so `shell::config::apply_http` is out of reach) and therefore carried no HSTS at all.
  Both now call `types::with_shared_hsts(client, profile)`, which attaches the **same** process-global `lumen_storage::shared_hsts_store` the shell
  uses — automation and navigation must not disagree about a host's policy — with `FingerprintProfile::Tor` selecting the in-memory variant.
  Gate: `session::tests::build_http_client_wires_hsts` asserts `HttpClient::has_hsts()` on the real factory output.

- **Done (`document.fonts` population — FONTLOAD-3, 2026-09-05):** `InProcessSession::run_pipeline`
  (`session.rs`) now populates `Document::fonts` from static `@font-face` rules via the new
  `crate::font_faces` module, BEFORE the page's own scripts run (not after — `document.fonts`'s JS
  wrapper caches its `FontFaceSet` snapshot on first touch, so a synchronous top-level script read
  needs population ahead of that touch, per `BUG-467`). Every entry starts `Unloaded`:
  `InProcessSession` has no `FontRegistry`/`SystemFontIndex`, unlike shell's `page_pipeline.rs`
  (which resolves `local()` immediately). Deliberately not shared with shell's
  `subresources.rs::rule_to_font_face` — `lumen-dom`/`lumen-css-parser` are sibling leaf crates,
  no natural shared home for the ~15-line conversion. Does **not** affect WPT `run_report.py` pass
  rate — that path drives a separately-spawned `lumen.exe` (`crates/shell`) over BiDi, not
  `InProcessSession` at all (a correction to FONTLOAD-2's framing).

## Deferred

- `WinitSession::eval` built with `--no-default-features` (feature `v8` off) still errors —
  the runtime it needs is not compiled in. Every workspace crate depending on `lumen-driver`
  takes its defaults, so this only bites a deliberately stripped build.
- `WinitSession::eval` stays one-shot: it spins up a fresh `V8JsRuntime` + `install_dom` per
  call against a DOM **clone**, so DOM mutations are dropped and repeated calls pay full
  runtime-init cost. The persistent alternative is `InProcessSession` (DEVX-5).
- Native OS-level input dispatch (isTrusted mouse/keyboard events) for click/type — that's the live shell window's job (SDC-1b), not this headless session.
- Full auto-wait (`WaitCondition::Visible/Stable/NetworkIdle/JsIdle`) beyond `WinitSession::wait`'s existing poll loop — task 8D refinements.
- `LiveWindowSession`'s `layout_snapshot`/`computed_style(_snapshot)`/`layout_box_by_selector`/
  `all_layout_boxes_by_selector`/`network_log`/fingerprint-isolation methods — local stub
  defaults, not yet threaded through `AutomationCommand` (SDC-2 MVP scope). `console_log` is
  real as of DEVX-1 (see above) — no longer in this list.
- Remote transport (BiDi over WebSocket) — live navigate/eval/captureScreenshot/input done
  (SDC-2); network interception is done for the `beforeRequestSent` phase (BUG-295,
  `add_intercept`/`remove_intercept`/`resolve_intercepted_request`/`poll_intercepted_requests`
  on `BrowserSession`, `crates/network/src/intercept.rs`) — `responseStarted`/`authRequired`
  phases, cookie/storage events, `domContentLoaded` remain 8H.3.
- CSS selector: descendant/child combinators, pseudo-classes — when needed.

## Invariants

- `InProcessSession` is single-threaded (`!Send`-interior `FontMeasurer` lifetime).
- `InProcessSession::screenshot()` (DEVX-5 slice 1) renders through the CPU tiny-skia path by default — `screenshot_cpu_png()`, deterministic, no GPU adapter needed. `cpu-render` is now a **default feature** of `lumen-driver` (was opt-in), so headless MCP (`--mcp`/`--mcp-port`) works without a GPU adapter; `--no-default-features` builds fall back to the old GPU `Renderer::new_headless` path (needs a real adapter — fine for `cargo test -p lumen-driver` with no extra features, since that path is exercised there today). `WinitSession::screenshot()` is a separate implementation and always uses the GPU path (headless-window renderer).
- `InProcessSession::scroll()`/`WinitSession::scroll()` (BUG-338, 2026-08-06): `target` resolves to a `NodeId` (`InProcessSession` via `resolve_click_target`, so `Target::Point` also hit-tests; `WinitSession` via `resolve_target_node`, selector/`NodeId` only) and routes the delta to its nearest scrolling ancestor (`lumen_layout::find_scroll_container_for_node` — a DOM-parent-chain walk, mirrors the by-point `find_scroll_container_at` CC-CSS-2 already uses for real wheel events) via `lumen_layout::set_scroll_position`. Falls back to the pre-fix whole-page `scroll_page_by` — off-main-thread compositor update, no relayout — only when there's no target, no DOM match, or no scrolling ancestor (e.g. `body`). The live-window path (`--mcp-live-port` → `AutomationCommand::Scroll`) is unaffected — that wire protocol still has no `target` field.
- `InProcessSession` never opens a winit window or wgpu surface, and this crate has no winit/wgpu dependency — keeps it usable in CI without GPU (with `cpu-render` on; without it, `screenshot()` still needs a wgpu adapter, see above).
- `navigate()` clears `net_log` and `con_log` — callers must read logs before next navigate.
- **Live-window automation addresses one tab, not whichever is active** (BUG-1199): the shell remembers the tab its last `Navigate`/`NewTab` loaded (`Lumen::automation_tab`). After a page-driven `window.open()`/`target=_blank` parks that tab in `bg_tabs`, `Eval` runs against its parked runtime and `Navigate` first switches back to it. `Click`/`Type`/`Scroll`/`Screenshot`/`Query` still act on the active tab — a `test_driver` action on a page that opened a popup lands in the popup.
- `screenshot_cpu_rgba/png` (feature `cpu-render`): renders through the deterministic tiny-skia CPU path for cross-OS pixel-identical snapshots.
- **`run_pipeline` runs the page's inline classic `<script>` before layout** (BUG-429), mirroring the shell's `parse_and_layout` → `run_scripts_with_dom` → layout order: the document is wrapped in `Arc<Mutex<Document>>`, the V8 runtime is installed against it, `run_page_scripts` evaluates each inline script in document order and advances `readyState` to `interactive` → `complete`, and only then are the box tree and display list built. Moving the V8 install to the end (as it was) makes script-built DOM invisible to layout. Since S12b-23 `run_page_scripts` also evaluates inline `<script type="module">` bodies through `eval_module`, after the classic ones (HTML LS §8.1.3.1 — modules are deferred); their `import`s resolve only against modules registered on the runtime, since this path still must not fetch (BUG-446). External `<script src>` stays deliberately skipped — a deterministic offline path must not fetch; the count of skipped externals goes to stderr rather than being swallowed.
- **`flush_canvas_updates` is a *drain*, not a read** — it returns each dirty `<canvas>` buffer exactly once and clears the dirty set. The live shell gets away with calling it per frame; `InProcessSession` has no frame loop, so it accumulates the drains into `canvas_images: Mutex<HashMap<u32, Arc<Image>>>` and hands the whole set to `render_to_image_cpu` on every screenshot (key `canvas:{nid}` — the same string `display_list.rs` puts in `DrawImage.src`). Draining straight into a local would blank the canvas on the second screenshot (BUG-429).
- **`run_pipeline` publishes the layout snapshot into the V8 runtime right after `layout_measured`** (BUG-382): `getComputedStyle()`/`getBoundingClientRect()` answer from the map the embedder pushes (`update_layout_rects`/`update_computed_styles`), never by querying the layout engine. This session has no relayout path to piggyback on, so before the fix every property read back as `""` and every rect as all-zeros for the whole session. Any future path that re-lays out (a relayout after `click`/`type_text`, a viewport change) must re-publish, or JS silently keeps the stale geometry — satisfied by construction since DEVX-9's `relayout()` shares `layout_and_commit` with `run_pipeline`, so the snapshot-push happens on both paths automatically. Gate: `tests/cases/layout_snapshot_to_js.rs`.
- **Local images are fetched and decoded into the same image set** (BUG-430, 2026-08-22): `<img>` in `run_pipeline` *before* layout (URLs from `lumen_layout::collect_image_requests`, i.e. the shared `<picture>`/`srcset`/`sizes` picker, so the map key is the `src` the display list will carry; `lumen_layout::apply_intrinsic_size` then reports the decoded size back into the DOM, which is a layout input — deferring it would collapse a `height: auto` box), and `background-image`/`list-style-image`/`content: url()` in `layout_and_commit` *after* layout, since those URLs exist only on the finished tree (`collect_background_image_requests` at DPR 1.0, matching `build_display_list_ordered`). Policy: `file://`-resolvable sources only — `http(s)`/`data:`/`blob:`, and any relative source on a page with no local base (`navigate_html`), are skipped with a count on stderr, exactly like external `<script src>`; such a box keeps the grey placeholder. `loading="lazy"` is not deferred here: this pipeline has no scroll and no second pass, so deferring would mean never loading. Gate: `tests/cases/subresource_images.rs`.
- `SessionState.doc: Arc<Mutex<Document>>` (DEVX-5) — every read/write site locks it; the lock is never held across a `navigate()`/`self.` call that could re-enter (`resolve_target_node` and friends take `&Document` directly, not `&SessionState`, so they can run under an already-held lock without deadlocking).
- `driver/tests/snapshot_cpu.rs` (feature `cpu-render`): pixel-compares all 57 graphic_tests pages against committed references in `graphic_tests/snapshots/cpu/`. Regenerate: `SAVE_CPU_SNAPSHOTS=1 cargo test -p lumen-driver --features cpu-render`.
- `driver/tests/test_00..49.rs`: 50 structural-assert integration tests.

## Test counts

12 unit tests in `crates/driver/src/session.rs`; 50 structural integration tests `test_00..49.rs`; 1 snapshot gate `snapshot_cpu` covering 57 pages; 7 (of which 2 under feature `v8`, on by default) `WinitSession` automation-command tests in `test_automation_commands.rs`; 6 (+3 under `--features v8`, +1 under its absence) `InProcessSession` automation-command tests in `test_devx5_headless_automation.rs`; 3 scripted-render regression tests in `scripted_render.rs` (feature `cpu-render` + `v8` — page scripts reaching layout, Canvas 2D pixels reaching the raster; BUG-429); 2 snapshot-delivery regression tests in `layout_snapshot_to_js.rs` (feature `v8` — `getComputedStyle`/`getBoundingClientRect` answering with real data after navigation, 4 fresh sessions each; BUG-382); 3 `explain_element` DoD tests in `test_devx10_explain_element.rs` (DEVX-10); 3 `explain_page` DoD tests in `test_devx11_explain_page.rs` (DEVX-11); 9 subtree-scoping DoD tests in `test_devx12_subtree_scoping.rs` plus 2 `crop_screenshot` unit tests in `scope.rs` (DEVX-12); 4 wire-dump DoD tests in `test_devx14_wire_dumps.rs` (DEVX-14); 6 subresource-image regression tests in `subresource_images.rs` (feature `cpu-render` — local `<img>`/`background-image` pixels reaching the raster, intrinsic size reaching layout, the offline policy for network and baseless-relative sources, and per-navigation reset; BUG-430).
