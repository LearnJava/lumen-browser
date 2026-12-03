//! Окружение стилевого прохода: thread-local контексты (`cq*`-единицы, метрики
//! `ch`/`ex`, интерактивное состояние `:hover`/`:focus`/`:active`), флаги
//! forced-colors и print, снимок окружения для rayon-воркеров
//! ([`StyleEnvSnapshot`]), `@scope`-предикат `node_in_scope` и сборка
//! `MediaContext` из вьюпорта и флага тёмной темы.
//!
//! Перенесено батчем SPLIT-ST10 из `crates/engine/layout/src/style.rs`
//! (анкер `thread_local! { CONTAINER_CQ }`) без правок тел: изменена только
//! видимость тех items, которые продолжают звать `style.rs` и его тесты.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};

use lumen_core::geom::Size;
use lumen_css_parser::MediaContext;
use lumen_dom::{Document, NodeId};

use crate::style::{matches_complex, Length, SHADOW_SHEETS};

thread_local! {
    /// CSS Container Queries L1 §6.2 — nearest container dimensions for `cq*` unit resolution.
    /// Set by `set_cq_context` before re-laying out container children; cleared afterwards.
    /// Tuple: (inline_size_px, block_size_px). Block size is 0.0 when not queryable
    /// (container-type: inline-size only exposes inline axis).
    ///
    /// **ADR-008 Invariant 3 note (layout-pure-audit 10D.1):**
    /// This thread-local violates the requirement that `layout()` be a pure function
    /// (depends on hidden state not in function signature).
    /// Refactor to explicit `cq_context: Option<(f32, f32)>` parameter:
    /// see docs/state/STATUS-P1.md Wave 1 for scheduled refactor (~3-4h, affects 20+ call sites).
    /// Current phase 0 risk: low (container queries Phase 2+, not in simple test pages).
    // SPLIT-ST9: видимость расширена до `crate::style`, потому что `cq*`-единицы
    // резолвит `Length::resolve`, уехавшая в `style::values::length`.
    pub(in crate::style) static CONTAINER_CQ: Cell<Option<(Option<f32>, Option<f32>)>> = const { Cell::new(None) };
}

/// Sets the nearest-container size for `cq*` unit resolution during the container re-layout pass.
/// `height` is `None` when the container is `inline-size` type (block axis not queryable).
pub fn set_cq_context(width: f32, height: Option<f32>) {
    set_cq_axes(Some(width), height);
}

/// Sets the `cq*` basis per axis: the content width of the nearest query container that contains
/// its inline size, and the content height of the nearest one that contains its block size — two
/// different containers when an `inline-size` one sits inside a `size` one. `None` — no such
/// container, the small viewport is used (CSS Conditional 5 §container-lengths).
pub fn set_cq_axes(width: Option<f32>, height: Option<f32>) {
    CONTAINER_CQ.with(|c| c.set(Some((width, height))));
}

/// Some value with a `cq*` unit was parsed in this process (BUG-1499). The unit resolves against
/// the container size, which only the container re-layout pass knows, so that pass must run for a
/// sheet without any `@container` rule too. Monotone: a page that never parsed one never pays for it.
static CQ_UNITS_SEEN: AtomicBool = AtomicBool::new(false);

thread_local! {
    /// PERF-CQ-SCOPE — the `Document` whose cascade is running on this thread
    /// (0 = none: tests, one-off `compute_style` calls). The cascade walk is
    /// sequential on the engine thread, so a thread-local scope is exact.
    static CQ_CURRENT_DOC: Cell<usize> = const { Cell::new(0) };
    /// `doc ptr → its own cascade produced a `cq*` unit`. Sticky per document:
    /// once set it stays set for the document's lifetime (carried styles keep
    /// their cq lengths even when the node is not recomputed). Keyed by the
    /// `Document`'s address inside its `Arc` — stable while the doc lives; a
    /// freed-and-reused address degrades to the old global-flag behaviour
    /// (conservative: pays the pass, never skips it wrongly).
    static CQ_DOC_FLAGS: RefCell<HashMap<usize, bool>> = RefCell::new(HashMap::new());
}

/// Marks `doc` as the cascade owner on this thread; returns the previous owner
/// for [`cq_unscope_doc`]. Also seeds a `false` entry so "cascaded, no cq yet"
/// is distinguishable from "never cascaded here".
pub fn cq_scope_doc(doc: &Document) -> usize {
    let p = doc as *const Document as usize;
    CQ_DOC_FLAGS.with(|f| {
        f.borrow_mut().entry(p).or_insert(false);
    });
    CQ_CURRENT_DOC.with(|c| c.replace(p))
}

/// Restores the owner saved by [`cq_scope_doc`].
pub fn cq_unscope_doc(prev: usize) {
    CQ_CURRENT_DOC.with(|c| c.set(prev));
}

/// Whether `doc`'s own cascade produced a `cq*` unit. Falls back to the
/// process-global flag for documents this thread never cascaded (restored
/// sessions, tests) — conservative, matches the pre-PERF-CQ-SCOPE behaviour.
pub fn cq_units_used_by(doc: &Document) -> bool {
    let p = doc as *const Document as usize;
    CQ_DOC_FLAGS.with(|f| {
        f.borrow().get(&p).copied().unwrap_or_else(|| CQ_UNITS_SEEN.load(Ordering::Relaxed))
    })
}

/// Records that a `cq*` length was parsed.
pub(crate) fn note_cq_unit() {
    CQ_UNITS_SEEN.store(true, Ordering::Relaxed);
    let p = CQ_CURRENT_DOC.with(Cell::get);
    if p != 0 {
        CQ_DOC_FLAGS.with(|f| {
            f.borrow_mut().insert(p, true);
        });
    }
}

/// Whether a `cq*` length was ever parsed ([`note_cq_unit`]).
pub fn cq_units_seen() -> bool {
    CQ_UNITS_SEEN.load(Ordering::Relaxed)
}

/// Clears the `cq*` context after the container re-layout pass completes.
pub fn clear_cq_context() {
    CONTAINER_CQ.with(|c| c.set(None));
}

/// The currently installed `cq*` basis, for a caller that resolves one box under its own
/// container and must put the ambient one back ([`restore_cq_axes`]).
pub fn cq_axes() -> Option<(Option<f32>, Option<f32>)> {
    CONTAINER_CQ.with(|c| c.get())
}

/// Restores the `cq*` basis returned by [`cq_axes`].
pub fn restore_cq_axes(axes: Option<(Option<f32>, Option<f32>)>) {
    CONTAINER_CQ.with(|c| c.set(axes));
}

/// Whether a `cq*` resolution context is currently installed (BUG-802).
///
/// A `cq*` length resolves against this hidden thread-local rather than against
/// anything in a box's own style, so two otherwise identical layouts of the same
/// node can legitimately produce different sizes across a container re-layout
/// pass. Anything that remembers a measured size across calls must refuse to do
/// so while this is `true` — see `box_tree`'s column-probe height memo.
pub fn cq_context_active() -> bool {
    CONTAINER_CQ.with(|c| c.get()).is_some()
}

thread_local! {
    /// CSS Values L4 §5.1.1 — absolute px value of one `ch`, `ex` and `cap` unit for
    /// the box currently being laid out: `(char_width('0'), x_height, cap_height)` measured at
    /// the box's own used `font-size`. `lay_out_inner` pushes this from the active
    /// [`crate::TextMeasurer`] before resolving the box's lengths and restores the
    /// parent's value on exit (RAII, so it is always balanced across recursion).
    /// `None` outside a layout pass (or when no measurer is available) — then
    /// `Length::{Ch,Ex}` fall back to the spec default of `0.5em` (§5.1.1: assume
    /// the "0" glyph is `0.5em` wide and the x-height is `0.5em` when the real
    /// metric is impractical to obtain).
    // SPLIT-ST9: та же причина, что у `CONTAINER_CQ` — `ch`/`ex` резолвит
    // `Length::resolve` из `style::values::length`.
    pub(in crate::style) static FONT_CH_EX: Cell<Option<(f32, f32, f32)>> = const { Cell::new(None) };
    /// Used `line-height` (px) of the box being laid out, for the `lh` unit
    /// (CSS Values L4 §5.1.1). `None` outside layout → `1.2em` fallback.
    pub(in crate::style) static FONT_LH: Cell<Option<f32>> = const { Cell::new(None) };
    /// `(lh, ch, ex)` in px of the root element's font, for `rlh`/`rch`/`rex`.
    /// Set once by the outermost `lay_out_inner` (the root box); `None` outside layout.
    pub(in crate::style) static ROOT_FONT_METRICS: Cell<Option<(f32, f32, f32)>> = const { Cell::new(None) };
}

/// Installs the `ch`/`ex` metric context (absolute px per unit) for the box being
/// laid out and returns the previous value so the caller can restore it (RAII).
/// `None` clears the context, making `Length::{Ch,Ex}` use the `0.5em` fallback.
pub fn push_ch_ex_context(ch_ex: Option<(f32, f32, f32)>) -> Option<(f32, f32, f32)> {
    FONT_CH_EX.with(|c| c.replace(ch_ex))
}

/// Installs the `lh` context (used line-height in px); returns the previous value.
pub fn push_lh_context(lh: Option<f32>) -> Option<f32> {
    FONT_LH.with(|c| c.replace(lh))
}

/// Returns the current root-font metrics context.
pub fn root_font_metrics() -> Option<(f32, f32, f32)> {
    ROOT_FONT_METRICS.with(|c| c.get())
}

/// Installs the root-font metrics context (`lh`, `ch`, `ex` px); returns the previous value.
pub fn push_root_font_metrics(m: Option<(f32, f32, f32)>) -> Option<(f32, f32, f32)> {
    ROOT_FONT_METRICS.with(|c| c.replace(m))
}

/// Restores the value returned by [`push_root_font_metrics`].
pub fn pop_root_font_metrics(prev: Option<(f32, f32, f32)>) {
    ROOT_FONT_METRICS.with(|c| c.set(prev));
}

/// Restores the `lh` context to a value returned by [`push_lh_context`].
pub fn pop_lh_context(prev: Option<f32>) {
    FONT_LH.with(|c| c.set(prev));
}

/// Restores the `ch`/`ex` metric context to a value previously returned by
/// [`push_ch_ex_context`], undoing the box's contribution once its subtree is done.
pub fn pop_ch_ex_context(prev: Option<(f32, f32, f32)>) {
    FONT_CH_EX.with(|c| c.set(prev));
}

thread_local! {
    /// Raw NodeId.0 of the currently-hovered element, or `u32::MAX` if none.
    /// Set by `set_interactive_state` before layout; cleared with `clear_interactive_state`.
    /// `:hover` matches the hovered element and all its ancestors (CSS Selectors L4 §4.3).
    pub(in crate::style) static HOVER_NID:  Cell<u32> = const { Cell::new(u32::MAX) };
    /// Raw NodeId.0 of the keyboard-focused element, or `u32::MAX` if none.
    /// `:focus` matches exactly; `:focus-within` matches the element and its ancestors.
    pub(in crate::style) static FOCUS_NID:  Cell<u32> = const { Cell::new(u32::MAX) };
    /// Raw NodeId.0 of the mouse-pressed element, or `u32::MAX` if none.
    /// `:active` matches the active element and all its ancestors (CSS Selectors L4 §9.2).
    pub(in crate::style) static ACTIVE_NID: Cell<u32> = const { Cell::new(u32::MAX) };
    /// `true` when `ACTIVE_NID` came from a held Space/Enter key rather than a
    /// pointing device. Selectors L4 §9.2 propagates `:active` to ancestors
    /// only for the pointing-device clause — a keyboard-activated element
    /// matches `:active` itself, and `document.querySelector(':active')` must
    /// not return `<html>` (WPT `active-onblur`).
    pub(in crate::style) static ACTIVE_KEYBOARD: Cell<bool> = const { Cell::new(false) };
    /// `true` when the current focus arrived from the keyboard (Tab, accesskey) —
    /// CSS UI L4 §3.3: `:focus-visible` matches for such focus, and for a
    /// text-like `<input>`/`<textarea>` regardless of how it got focused.
    pub(in crate::style) static KEYBOARD_FOCUS: Cell<bool> = const { Cell::new(false) };
    /// CSS Overflow L5 §3.3 — identity of a focused scroll-control
    /// pseudo-element (`::scroll-marker`, `::scroll-button()`): the
    /// originating element's node index, the `PseudoKind` discriminant as u8
    /// and the associated scroll container's node index. `origin == u32::MAX`
    /// means no pseudo-element focus. Read by the pseudo-element matcher
    /// (`style::pseudo`) and by the element-level `:focus*` guards; set with
    /// [`set_pseudo_focus`] alongside [`set_interactive_state`].
    pub(in crate::style) static PSEUDO_FOCUS: Cell<PseudoFocus> = const { Cell::new(PseudoFocus::NONE) };
}

/// Focused scroll-control pseudo-element identity (CSS Overflow L5 §3.3).
/// All fields are `NodeId::index()` space, `u32::MAX` = absent — same
/// convention as [`FOCUS_NID`](env::FOCUS_NID) et al.
#[derive(Clone, Copy, Default)]
pub struct PseudoFocus {
    /// Originating element of the pseudo-element (`::scroll-marker`'s target,
    /// `::scroll-button()`'s scroll container).
    pub origin: u32,
    /// `PseudoKind` discriminant (`::scroll-marker` = 6, `::scroll-button()`
    /// variants = 8..=11, `::scroll-marker-group` = 7).
    pub kind: u8,
    /// Associated scroll container — `document.activeElement` while the
    /// pseudo-element is focused (§3.3.1) and the `:focus-within` root (§3.3.2).
    pub container: u32,
}

impl PseudoFocus {
    /// No pseudo-element focus.
    pub const NONE: Self = Self { origin: u32::MAX, kind: 0, container: u32::MAX };

    /// `true` when a scroll-control pseudo-element currently holds focus.
    pub fn is_some(&self) -> bool {
        self.origin != u32::MAX
    }
}

/// Sets the interactive hover/focus/active state for the next layout pass.
///
/// Call this before `layout_measured` / `layout_measured_hyp` on the layout thread.
/// The thread-locals are read by `matches_pseudo_class` for `:hover`, `:focus`,
/// `:active`, `:focus-within`, and `:focus-visible`.
///
/// Call `clear_interactive_state()` after layout to reset the thread-locals.
pub fn set_interactive_state(
    hover: Option<NodeId>,
    focus: Option<NodeId>,
    active: Option<NodeId>,
) {
    HOVER_NID .with(|h| h.set(hover .map(|n| n.index() as u32).unwrap_or(u32::MAX)));
    FOCUS_NID .with(|f| f.set(focus .map(|n| n.index() as u32).unwrap_or(u32::MAX)));
    ACTIVE_NID.with(|a| a.set(active.map(|n| n.index() as u32).unwrap_or(u32::MAX)));
}

/// Records whether the current focus came from the keyboard (CSS UI L4 §3.3).
///
/// Call after [`set_interactive_state`] and before layout; the flag is read by
/// `:focus-visible` matching and by the UA focus-ring hint. Cleared together with
/// the rest of the interactive state by [`clear_interactive_state`], so a caller
/// that forgets it falls back to "mouse focus" (ring only on text fields).
pub fn set_keyboard_focus(keyboard: bool) {
    KEYBOARD_FOCUS.with(|k| k.set(keyboard));
}

/// Records whether `ACTIVE_NID` came from a held Space/Enter key. Call after
/// [`set_interactive_state`]; cleared by [`clear_interactive_state`].
pub fn set_active_keyboard(keyboard: bool) {
    ACTIVE_KEYBOARD.with(|k| k.set(keyboard));
}

/// Sets the focused scroll-control pseudo-element (CSS Overflow L5 §3.3).
///
/// Call after [`set_interactive_state`] on the same pass; cleared by
/// [`clear_interactive_state`] together with the rest of the interactive
/// state. `PseudoFocus::NONE` is the default — callers without pseudo-element
/// focus never need to call this.
pub fn set_pseudo_focus(pf: PseudoFocus) {
    PSEUDO_FOCUS.with(|p| p.set(pf));
}

/// The pseudo-element focus recorded for the current pass —
/// [`PseudoFocus::NONE`] outside a layout/style pass that set one.
pub fn pseudo_focus() -> PseudoFocus {
    PSEUDO_FOCUS.with(Cell::get)
}

/// `:focus-visible`'s modality input — [`KEYBOARD_FOCUS`] read accessor for
/// the pseudo-element matcher (`style::pseudo`), which is `pub(in crate::style)`
/// state and cannot name the thread-local directly.
pub fn keyboard_focus() -> bool {
    KEYBOARD_FOCUS.with(Cell::get)
}

/// Clears hover/focus/active state after layout.
pub fn clear_interactive_state() {
    set_interactive_state(None, None, None);
    set_keyboard_focus(false);
    set_active_keyboard(false);
    set_pseudo_focus(PseudoFocus::NONE);
}

thread_local! {
    /// CSS Color Adjustment L1 §3 — Forced Colors Mode active flag.
    /// Set by the shell via [`set_forced_colors`] from the user's accessibility
    /// preference before a layout pass on this thread. Read by `compute_style`
    /// (system-palette forcing post-pass) and by `media_context_from_viewport`
    /// (the `(forced-colors: active)` media feature).
    pub(in crate::style) static FORCED_COLORS: Cell<bool> = const { Cell::new(false) };
}

/// Enables/disables Forced Colors Mode (CSS Color Adjustment L1 §3) for all
/// subsequent layout passes on the current thread.
///
/// Call before `layout_measured` / `layout_measured_hyp` on the layout thread.
/// The flag is sticky (a UA-wide user preference, not per-pass state), so there
/// is no paired `clear_*` — call with `false` to disable.
pub fn set_forced_colors(active: bool) {
    FORCED_COLORS.with(|f| f.set(active));
}

/// True when Forced Colors Mode is active on the current thread.
pub fn forced_colors_active() -> bool {
    FORCED_COLORS.with(|f| f.get())
}

thread_local! {
    /// Media Queries L4 §2.3 — `print` media type active for the current layout
    /// pass. Set by the shell via [`set_print_media`] before laying out for PDF
    /// output; read by `media_context_from_viewport` so the cascade filters
    /// `@media print` / `@media screen` blocks the same way a print-to-PDF
    /// rendering pipeline should (BUG-270). Defaults to `false` (screen).
    static PRINT_MEDIA: Cell<bool> = const { Cell::new(false) };
}

/// Selects the `print` (`true`) or `screen` (`false`) `@media` type for all
/// subsequent layout passes on the current thread (Media Queries L4 §2.3).
///
/// Call before `layout_measured` / `layout_measured_hyp` on the layout thread.
/// Unlike `set_forced_colors`, this is per-pass state (the screen pipeline is
/// the default), so the shell resets it to `false` after a print pass.
pub fn set_print_media(active: bool) {
    PRINT_MEDIA.with(|p| p.set(active));
}

/// True when the current layout pass renders for `print` media.
pub fn print_media_active() -> bool {
    PRINT_MEDIA.with(|p| p.get())
}

thread_local! {
    /// Device pixel ratio for `@media (resolution)` / `(-webkit-*-device-pixel-ratio)`
    /// — the value `window.devicePixelRatio` reports (the page zoom factor).
    /// Set by the shell via [`set_device_pixel_ratio`] before a layout pass;
    /// read by `media_context_from_viewport`. Sticky UA-wide state like
    /// forced colors; default 1.0.
    static DEVICE_PIXEL_RATIO: Cell<f32> = const { Cell::new(1.0) };
}

/// Sets the device pixel ratio seen by resolution media features for all
/// subsequent layout passes on the current thread. Non-finite or non-positive
/// values fall back to 1.0.
pub fn set_device_pixel_ratio(dpr: f32) {
    DEVICE_PIXEL_RATIO.with(|d| d.set(if dpr.is_finite() && dpr > 0.0 { dpr } else { 1.0 }));
}

/// The device pixel ratio set on the current thread (1.0 by default).
pub fn device_pixel_ratio() -> f32 {
    DEVICE_PIXEL_RATIO.with(|d| d.get())
}

thread_local! {
    /// GAP-CSSANIM срез 9: this frame's live `height` overrides from the
    /// active `AnimationScheduler`/`TransitionScheduler` tick, keyed by node.
    /// Set by the shell via [`set_animated_heights`] right before the one
    /// "full" layout entry point that honors it
    /// ([`crate::layout_measured_hyp_with_counters`]); cleared afterwards.
    /// Empty (the default) is the overwhelming common case — every layout
    /// pass on a page with no active height animation/transition pays only
    /// the cost of one `is_empty()` check (see `apply_animated_heights`).
    static ANIMATED_HEIGHTS: RefCell<HashMap<NodeId, Length>> = RefCell::new(HashMap::new());
}

/// Installs this frame's animated `height` overrides for the next "full"
/// layout pass on this thread (`layout_measured_hyp_with_counters`).
///
/// A `height` transition/`@keyframes` animation is the one CSS-animatable
/// property that cannot be compositor-offloaded (unlike `opacity`/
/// `transform`/`color`) — it changes a box's own size, which only a real
/// relayout can propagate to `rect`/`content_rect` and, through them, to
/// `getBoundingClientRect()`/`getClientRects()`. Call this right before
/// triggering that relayout; call [`clear_animated_heights`] after.
pub fn set_animated_heights(heights: HashMap<NodeId, Length>) {
    ANIMATED_HEIGHTS.with(|h| *h.borrow_mut() = heights);
}

/// Clears the animated-height overrides installed by [`set_animated_heights`].
pub fn clear_animated_heights() {
    ANIMATED_HEIGHTS.with(|h| h.borrow_mut().clear());
}

/// Whether any animated-height override is currently installed — a cheap
/// check so a layout pass on an unaffected page skips the per-box lookup
/// entirely (same tradeoff as `apply_font_size_adjust`'s `None` short-circuit).
pub(crate) fn animated_heights_active() -> bool {
    ANIMATED_HEIGHTS.with(|h| !h.borrow().is_empty())
}

/// This frame's animated `height` override for `node`, if any.
pub(crate) fn animated_height_for(node: NodeId) -> Option<Length> {
    ANIMATED_HEIGHTS.with(|h| h.borrow().get(&node).cloned())
}

// ─── Parallel style environment (ADR-016 M4.1) ───────────────────────────────

/// Snapshot of all style-pass thread-locals needed for rayon worker threads.
///
/// `compute_style` reads several thread-locals set by the shell before a layout
/// pass (interactive state, forced colors, shadow sheets, etc.). rayon worker
/// threads start with each thread-local at its default value, which would
/// produce incorrect styles for `:hover`/`:focus`/`:active`, shadow DOM, and
/// forced-colors pages.
///
/// Capture a `StyleEnvSnapshot` on the layout thread immediately before
/// spawning parallel work, then call [`StyleEnvSnapshot::install`] at the top
/// of every rayon closure. This restores the correct state on each worker
/// thread.
///
/// It deliberately does **not** touch the per-thread rule-index cache. It used
/// to drop it, because that cache was keyed by the sheet's address; keyed by
/// [`Stylesheet::revision`] it is safe to keep, and keeping it is the point —
/// a full pass fans out repeatedly, and dropping the index on every install
/// made each worker rebuild it every time (33 rebuilds per full pass, BUG-341
/// S21).
///
/// Shadow sheets are cloned from the current thread into the snapshot; for
/// documents without shadow DOM this is a cheap empty-map clone.
#[derive(Clone)]
pub struct StyleEnvSnapshot {
    hover_nid: u32,
    focus_nid: u32,
    active_nid: u32,
    /// UX-FOCUS-RING: `:focus-visible` reads it — a worker without it would cascade a
    /// focused element as if the focus came from the mouse.
    keyboard_focus: bool,
    pseudo_focus: PseudoFocus,
    forced_colors: bool,
    print_media: bool,
    device_pixel_ratio: f32,
    shadow_sheets: std::collections::HashMap<NodeId, std::sync::Arc<lumen_css_parser::Stylesheet>>,
}

impl StyleEnvSnapshot {
    /// Capture the current thread's style environment.
    pub fn capture() -> Self {
        StyleEnvSnapshot {
            hover_nid:     HOVER_NID.with(Cell::get),
            focus_nid:     FOCUS_NID.with(Cell::get),
            active_nid:    ACTIVE_NID.with(Cell::get),
            keyboard_focus: KEYBOARD_FOCUS.with(Cell::get),
            pseudo_focus: PSEUDO_FOCUS.with(Cell::get),
            forced_colors: FORCED_COLORS.with(Cell::get),
            print_media:   PRINT_MEDIA.with(Cell::get),
            device_pixel_ratio: DEVICE_PIXEL_RATIO.with(Cell::get),
            shadow_sheets: SHADOW_SHEETS.with(|m| m.borrow().clone()),
        }
    }

    /// Install this snapshot on the **current** (worker) thread.
    pub fn install(&self) {
        HOVER_NID.with(|h| h.set(self.hover_nid));
        FOCUS_NID.with(|f| f.set(self.focus_nid));
        ACTIVE_NID.with(|a| a.set(self.active_nid));
        KEYBOARD_FOCUS.with(|k| k.set(self.keyboard_focus));
        PSEUDO_FOCUS.with(|p| p.set(self.pseudo_focus));
        FORCED_COLORS.with(|f| f.set(self.forced_colors));
        PRINT_MEDIA.with(|p| p.set(self.print_media));
        DEVICE_PIXEL_RATIO.with(|d| d.set(self.device_pixel_ratio));
        SHADOW_SHEETS.with(|m| *m.borrow_mut() = self.shadow_sheets.clone());
    }
}

/// CSS Cascade L6 §3 — donut scoping. Returns `true` when `node` is inside the
/// scope rooted at `root_sel_str` and bounded (below, in the tree) by the
/// optional `limit_sel_str` (`@scope (<root>) to (<limit>)`).
///
/// An element is *in scope* iff it is an inclusive descendant of a scoping-root
/// element and it is **not** an inclusive descendant of a scoping limit that
/// lies *within that same root subtree* (the donut hole, §3.2). Root and limit
/// are resolved in a single ancestor walk so the **nearest** boundary wins: a
/// limit-matching element *above* the scope root does not remove `node` from
/// scope (walking up, the root is reached first).
///
/// Empty `root_sel_str` (`@scope { … }` without an explicit `(<root>)`) →
/// implicit scope = document root: every element is in scope unless it sits
/// under a limit.
pub(in crate::style) fn node_in_scope(
    doc: &Document,
    node: NodeId,
    root_sel_str: &str,
    limit_sel_str: Option<&str>,
) -> bool {
    let root_empty = root_sel_str.trim().is_empty();
    let root_selectors = if root_empty {
        Vec::new()
    } else {
        lumen_css_parser::parse_selector_list(root_sel_str)
    };
    if !root_empty && root_selectors.is_empty() {
        return false;
    }
    let limit_selectors = limit_sel_str
        .filter(|s| !s.trim().is_empty())
        .map(lumen_css_parser::parse_selector_list)
        .unwrap_or_default();
    // Walk `node` and its ancestors. The first boundary encountered decides:
    // a limit (inclusive) → out of scope; a root (inclusive) → in scope.
    let mut cur = Some(node);
    while let Some(n) = cur {
        if n == doc.root() { break; }
        for complex in &limit_selectors {
            if matches_complex(complex, doc, n) {
                return false;
            }
        }
        for complex in &root_selectors {
            if matches_complex(complex, doc, n) {
                return true;
            }
        }
        cur = doc.get(n).parent;
    }
    // No explicit root: implicit document-root scope (only limits cut off).
    root_empty
}

/// Контекст для `@media`-запросов из viewport-а и флага тёмной темы.
/// `dark_mode` отражает OS-предпочтение `prefers-color-scheme: dark`,
/// прокинутое shell-ом через `layout_measured_hyp`.
pub(in crate::style) fn media_context_from_viewport(viewport: Size, dark_mode: bool) -> MediaContext {
    // hover/pointer берут desktop-дефолты (мышь) из `MediaContext::default()`.
    // media_type = "print" во время печати в PDF (BUG-270), иначе "screen".
    MediaContext {
        media_type: if print_media_active() { "print".into() } else { "screen".into() },
        width: viewport.width,
        height: viewport.height,
        prefers_dark: dark_mode,
        prefers_reduced_motion: false,
        forced_colors: forced_colors_active(),
        resolution_dppx: device_pixel_ratio(),
        ..Default::default()
    }
}
