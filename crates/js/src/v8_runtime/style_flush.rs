//! CSSOM-4/BUG-493 — synchronous style+layout flush on a same-tick accessor
//! read (`getComputedStyle`, `offsetWidth`/`clientWidth`, `getBoundingClientRect`).
//!
//! Lumen otherwise answers these reads from `computed_styles`/`layout_rects`,
//! snapshots the embedder pushes only after a whole script/turn finishes
//! (`InProcessSession::relayout`, the shell's `apply_relayout_result`) — a
//! script that mutates the DOM/style and reads a computed value back in the
//! SAME synchronous turn saw whatever the snapshot held before the mutation,
//! or nothing at all for a freshly created node. See `bugs/BUG-493-OPEN.md`
//! for the full symptom catalogue this closes.
//!
//! This slice originally covered [`super::V8JsRuntime::update_stylesheet`]
//! callers in `InProcessSession` (headless/WPT/driver path) only — the
//! interactive shell never called `update_stylesheet`, so
//! [`FlushHandles::stylesheet`] stayed `None` there and
//! [`FlushHandles::maybe_flush`] was a permanent no-op (see
//! `bugs/BUG-977-OPEN.md`, closed by CSSOM-7). The shell now pushes its live
//! cascade `Arc<lumen_css_parser::Stylesheet>` alongside the rest of this
//! same snapshot, from every site that already pushes `computed_styles`/
//! `layout_rects`: the two parse-time pushes in `crates/shell/src/page_pipeline.rs`
//! (before the page's own scripts run, and again right after if they touched
//! `<style>`/`<link>`/the DOM — the two windows a fully synchronous
//! parse-time `<script>` can read style/scroll in, before any relayout ever
//! happens) plus the steady-state pushes in `crates/shell/src/relayout.rs`'s
//! `apply_relayout_result` and `crates/shell/src/page_load.rs`'s two
//! post-load producers. Each is a plain `Arc::clone`/`Stylesheet::clone` +
//! `Mutex` write, same shape as [`super::V8JsRuntime::update_viewport_size`],
//! so none of them ever touch the engine thread: routing a flush through the
//! engine thread from inside a native would risk a deadlock when the engine
//! thread is itself mid-rAF-turn waiting on the JS thread (ADR-016), and
//! `maybe_flush` below still deliberately never does that.
//!
//! Known remaining approximation, shared with the headless path: this flush
//! recomputes layout without touching the `:hover`/`:focus`/`:active`,
//! forced-colors or dark-mode thread-locals (`crates/engine/layout/src/style/env.rs`)
//! that a real relayout sets on the engine thread right before laying out —
//! on the JS thread those stay at their default (no interactive state, no
//! forced colors, light mode), so a same-tick flush can disagree with the
//! next full relayout for a script that reads computed style/geometry while
//! also depending on one of those states. Not attempted here — see
//! `bugs/BUG-977-OPEN.md`'s residual for the follow-up.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use super::named_access::lock_document_bounded;
use super::runtime::{CustomPropertySnapshot, PseudoComputedStyles};

/// [`FlushHandles::try_incremental_flush`]'s success payload: the fresh
/// layout tree + counters from the incremental cascade+layout path, the
/// `dirty_roots` set it restyled (BUG-1211 post-collectors then scope their
/// walk to just those subtrees instead of the whole document), and two
/// eviction sets computed against the tree *before* this restyle — by
/// `NodeId::index()` for the `.index()`-keyed caches (`layout_rects`,
/// `client_rects`, `computed_styles`) and by `NodeId::raw()` for the
/// `.raw()`-keyed `scroll_states` — so a node the mutation removed from the
/// DOM doesn't linger in any of the four caches with stale data forever.
type IncrFlushResult = (
    lumen_layout::LayoutBox,
    lumen_layout::CounterMap,
    lumen_core::id_hash::IdSet<lumen_dom::NodeId>,
    lumen_core::id_hash::IdSet<u32>,
    lumen_core::id_hash::IdSet<u32>,
    // BUG-935 срез 59: the content record this flush's cascade was licensed by
    // (`None` — it had none), for the computed-style collector's change test.
    Option<std::collections::HashSet<lumen_dom::NodeId>>,
    // BUG-935 срез 77: the scroll-extent rollups kept with the basis tree this flush was built on.
    lumen_layout::RollupCache,
);

/// Bundled embedder-pushed state a same-tick accessor native needs to force
/// a synchronous flush — one `Clone` (every field is an `Arc`) instead of
/// threading eight separate parameters through each `install_*` call site.
#[derive(Clone)]
pub(crate) struct FlushHandles {
    pub(crate) doc: Arc<Mutex<lumen_dom::Document>>,
    pub(crate) layout_rects: Arc<Mutex<HashMap<u32, [f32; 4]>>>,
    /// BUG-1007: per-fragment client rects, refreshed alongside `layout_rects`
    /// so a same-tick `getClientRects()` after a DOM/style mutation never
    /// disagrees with `getBoundingClientRect()` over the same flush.
    pub(crate) client_rects: Arc<Mutex<HashMap<u32, Vec<[f32; 4]>>>>,
    /// BUG-1468: static sticky geometry, refreshed alongside `layout_rects` so a
    /// same-tick `getBoundingClientRect()` of a sticky box sees its stuck shift.
    pub(crate) sticky_geoms: Arc<Mutex<HashMap<u32, lumen_layout::StickyGeom>>>,
    pub(crate) computed_styles: Arc<Mutex<HashMap<u32, lumen_layout::StyleMap>>>,
    /// CSSOM-6 (BUG-490): sibling of `computed_styles` for pseudo-elements,
    /// keyed by `(node, pseudo name)` — see `V8JsRuntime::pseudo_computed_styles`.
    pub(crate) pseudo_computed_styles: Arc<Mutex<PseudoComputedStyles>>,
    pub(crate) custom_properties: Arc<Mutex<CustomPropertySnapshot>>,
    pub(crate) viewport_size: Arc<Mutex<[f32; 2]>>,
    pub(crate) stylesheet: Arc<Mutex<Option<Arc<lumen_css_parser::Stylesheet>>>>,
    /// BUG-1306: page's loaded `@font-face` web fonts, pushed by the shell so a
    /// same-tick flush measures text with the real faces instead of the bundled
    /// Inter fallback. Empty until the shell pushes the first font (or never, on
    /// the headless path without web-font loading).
    pub(crate) web_fonts: Arc<Mutex<Vec<lumen_paint::WebFontFace>>>,
    /// BUG-935 S34: sibling of `V8JsRuntime::dom_dirty` (see its doc comment),
    /// set at every same DOM-mutating call site but gated/cleared only here
    /// by [`Self::maybe_flush`] — the scheduler's own `dom_dirty` is a
    /// separate `Arc<AtomicBool>` this struct no longer holds, so a same-tick
    /// flush can no longer consume the scheduler's "DOM mutated" signal.
    pub(crate) flush_stale: Arc<AtomicBool>,
    pub(crate) never_flushed: Arc<AtomicBool>,
    /// BUG-504 part 10: `scrollLeft`/`scrollTop`/`scrollWidth`/`scrollHeight`
    /// JS-visible cache, keyed like `layout_rects`. Reapplied onto the fresh
    /// flush tree from its own pre-flush contents (see `maybe_flush`) rather
    /// than left at the freshly-built tree's `scroll_x`/`scroll_y == 0.0`
    /// default, so a same-tick read after a scroll-affecting style mutation
    /// (e.g. `overflow` flipping to `clip`) sees the correctly reclamped
    /// value instead of silently losing a prior scroll position.
    pub(crate) scroll_states: Arc<Mutex<HashMap<u32, [f32; 4]>>>,
    /// CSS Overflow L5 §3.2: scrollability edges of the previous flush's tree —
    /// `ScrollHints::edges` for `::scroll-button():enabled`/`:disabled`.
    pub(crate) scroll_button_edges: Arc<Mutex<HashMap<u32, lumen_layout::EdgeFlags>>>,
    /// CSS Overflow L5 §3.1.7: `::scroll-marker` → active-marker relation of
    /// the previous flush's tree — last-known `:target-*` map, used as the
    /// pre-layout `ScrollHints::markers` approximation until the fresh
    /// relations are resolved below.
    pub(crate) scroll_marker_states: Arc<Mutex<HashMap<u32, u8>>>,
    /// CSS Overflow L5 §3.1.2: anchor scroll-marker relations of the
    /// previous flush's tree (`NodeId::raw()` anchor → `:target-*`) — the
    /// pre-layout `ScrollHints::anchor_markers` approximation; twin of
    /// [`Self::scroll_marker_states`] for `<a>` markers.
    pub(crate) scroll_anchor_marker_states: Arc<Mutex<HashMap<u32, u8>>>,
    /// CSS Overflow L5 §2.1: the shell's explicit `::scroll-marker`
    /// current-target map (`container.raw()` → `target.raw()`), pushed via
    /// `notify_scroll_marker_targets`. Each flush resolves `:target-*`
    /// relations over its own fresh tree with it, so same-tick
    /// `getComputedStyle` sees activations and scroll clears without a
    /// one-flush lag.
    pub(crate) shell_marker_targets: Arc<Mutex<HashMap<u32, u32>>>,
    /// CSS Overflow L5 §3.1.8 «eventual scroll position»: конечные позиции
    /// smooth-анимаций шима (`_lumen_smooth_targets` → зеркало в
    /// [`super::runtime::V8JsRuntime::smooth_scroll_targets`]). Шелл читает
    /// через `PersistentJs::smooth_scroll_targets` и подмешивает в
    /// `scroll_offsets` при подсчёте `scroll_marker_relations`.
    pub(crate) smooth_scroll_targets: Arc<Mutex<HashMap<u32, (f32, f32)>>>,
    /// The relations map actually installed into `ScrollHints::markers` by
    /// the current snapshot — the twin of [`Self::last_flushed_pseudo_focus`],
    /// so an activation that only flipped `:target-current` still triggers a
    /// flush and a full pseudo collect.
    pub(crate) last_flushed_marker_relations: Arc<Mutex<Option<HashMap<u32, u8>>>>,
    /// Anchor-marker twin of [`Self::last_flushed_marker_relations`].
    pub(crate) last_flushed_anchor_relations: Arc<Mutex<Option<HashMap<u32, u8>>>>,
    /// See [`super::runtime::V8JsRuntime::anchor_scrollers`].
    pub(crate) anchor_scrollers: Arc<Mutex<lumen_layout::AnchorScrollers>>,
    /// CQ-SCROLL-STATE-2: the page's scroll position as `window.scrollY`/`scrollX` read it —
    /// the committed one and the instant `scrollTo` still waiting for the shell.
    pub(crate) page_scroll_y: Arc<Mutex<f32>>,
    pub(crate) page_scroll_x: Arc<Mutex<super::install::PageScrollX>>,
    pub(crate) pending_page_scrolls: Arc<Mutex<Vec<(f32, bool)>>>,
    /// BUG-560: the engine thread's same-tick focus mirror (see
    /// [`super::runtime::V8JsRuntime::focused_nid`]) — read-only here, used to
    /// install the correct `:focus`/`:focus-within` state before laying out.
    pub(crate) focused_nid: Arc<Mutex<Option<u32>>>,
    /// BUG-560: the focus target baked into the current `computed_styles`/
    /// `layout_rects` snapshot, so [`Self::maybe_flush`] can tell a same-tick
    /// `.focus()` apart from "nothing changed" even when it left `dom_dirty`
    /// untouched. Updated at the end of every successful flush.
    pub(crate) last_flushed_focus: Arc<Mutex<Option<u32>>>,
    /// BUG-1458: the engine thread's `:hover` mirror (see
    /// [`super::runtime::V8JsRuntime::hovered_nid`]) — read-only here, installed
    /// as the hover target before laying out, exactly as the focus mirror is.
    pub(crate) hovered_nid: Arc<Mutex<Option<u32>>>,
    /// BUG-1458: the hover target baked into the current snapshot — the twin of
    /// [`Self::last_flushed_focus`], so a pointer move that changed `:hover`
    /// without touching the DOM still triggers a flush.
    pub(crate) last_flushed_hover: Arc<Mutex<Option<u32>>>,
    /// CSS UI L4 §3.3: the engine thread's keyboard-modality mirror (see
    /// [`super::runtime::V8JsRuntime::keyboard_focus`]) — `:focus-visible`'s
    /// second input beyond "which node is focused". Installed before laying
    /// out via [`lumen_layout::set_keyboard_focus`], exactly as the focus
    /// mirror is.
    pub(crate) keyboard_focus: Arc<AtomicBool>,
    /// CSS Overflow L5 §3.3: the engine thread's scroll-control pseudo-element
    /// focus mirror (see [`super::runtime::V8JsRuntime::pseudo_focus`]) —
    /// `(origin index, PseudoKind as u8, container index)`, installed via
    /// [`lumen_layout::set_pseudo_focus`] before laying out.
    pub(crate) pseudo_focus: Arc<Mutex<Option<(u32, u8, u32)>>>,
    /// The pseudo-focus baked into the current snapshot — the twin of
    /// [`Self::last_flushed_focus`], so a marker→marker focus move that keeps
    /// the same container nid still triggers a flush.
    pub(crate) last_flushed_pseudo_focus: Arc<Mutex<Option<(u32, u8, u32)>>>,
    /// The modality baked into the current snapshot — the twin of
    /// [`Self::last_flushed_focus`], so a keyboard↔pointer flip that moved no
    /// focus still triggers a flush.
    pub(crate) last_flushed_keyboard_focus: Arc<AtomicBool>,
    /// CSSANIM-MODEL-2: how many real recomputes this flush has published, for
    /// `_lumen_style_epoch()`. The transitions overlay re-reads every property of every
    /// element the page has observed to find a style change (`_wa_motion_tr_sync`); without
    /// a recompute since its last pass there is nothing to find, and the walk is a computed
    /// style read per property — the difference between an O(1) `getAnimations()` on a page
    /// with transitions and a full sweep per call.
    pub(crate) style_epoch: Arc<AtomicU64>,
    /// CSSANIM-MODEL-3 срез 2: the entries of the nodes whose style names a transition, copied
    /// out of the outgoing `computed_styles` before a recompute replaces it — the before-change
    /// style a change nobody read would otherwise lose. Read through
    /// `_lumen_style_change_events` by `document.getAnimations()`; the [`StyleMap`] clone is one
    /// shared `Arc`.
    ///
    /// [`StyleMap`]: lumen_layout::StyleMap
    pub(crate) transition_stale: Arc<Mutex<HashMap<u32, lumen_layout::StyleMap>>>,
    /// Set once the page has read `document.getAnimations()`: only then is the candidate walk
    /// over the layout tree (`collect_transition_candidates`) and the copy above worth their
    /// cost on every flush.
    pub(crate) transition_stale_needed: Arc<AtomicBool>,
    /// PERF-ANIM-CANDIDATES: `(NodeId::raw(), "::pseudo" | null)` pairs whose
    /// computed style names a CSS animation, republished by every flush —
    /// `_lumen_animation_candidates` feeds `document.getAnimations()`' JS
    /// side, which otherwise scans `querySelectorAll('*')` and reads a
    /// computed style per element per pseudo-element.
    pub(crate) animation_candidates: Arc<Mutex<lumen_layout::AnimationCandidates>>,
    /// CSSOM-8 вариант C / BUG-493: the per-`<style>`/`<link>` registry, the
    /// CSSOM edit log and its "grew since the last flush" flag, bundled with
    /// what reconciles the registry with the DOM — see
    /// [`super::sheet_sync::SheetSync`]. A CSSOM write touches neither the DOM
    /// nor the focus, so without `sheet_sync.dirty` the gate below would serve
    /// the pre-mutation snapshot to a same-tick `getComputedStyle()`.
    pub(crate) sheet_sync: super::sheet_sync::SheetSync,
    /// BUG-935 S43: mirrors [`super::runtime::V8JsRuntime::pseudo_styles_needed`] —
    /// `true` once the page has read `getComputedStyle(el, pseudoElt)`/
    /// `computedStyleMap()`'s pseudo-element path. Gates the matching
    /// collector in [`Self::maybe_flush`] the same way the async
    /// `collect_js_data` (`crates/shell/src/js_precollect.rs`) gates its own copy
    /// of the same collector — S42's consumer audit found no reader of
    /// `pseudo_computed_styles` outside the `maybe_flush`-gated natives, so
    /// this cannot serve a stale answer.
    pub(crate) pseudo_styles_needed: Arc<AtomicBool>,
    /// BUG-935 S45: backs [`Self::maybe_flush`]'s `pseudo_styles_pending`
    /// bypass, mirroring [`Self::computed_styles_collected`] (S44) for this
    /// cache — closes the same latent same-tick-ordering race S44 found and
    /// fixed for `computed_styles`, flagged there as dormant for this field.
    pub(crate) pseudo_styles_collected: Arc<AtomicBool>,
    /// BUG-935 S43: sibling of [`Self::pseudo_styles_needed`] for
    /// [`Self::custom_properties`].
    pub(crate) custom_props_needed: Arc<AtomicBool>,
    /// BUG-935 S45: sibling of [`Self::pseudo_styles_collected`] for
    /// [`Self::custom_props_needed`].
    pub(crate) custom_props_collected: Arc<AtomicBool>,
    /// BUG-935 S44: sibling of [`Self::pseudo_styles_needed`] for
    /// [`Self::computed_styles`] itself — S37's measured dominant cost.
    /// Unlike the other two, this cache also has a non-`getComputedStyle`-family
    /// reader (`_lumen_request_scroll`'s overflow-clip check, BUG-975), which
    /// sets this same flag, so gating the collector on it here cannot serve a
    /// stale answer to that reader either.
    pub(crate) computed_styles_needed: Arc<AtomicBool>,
    /// BUG-935 S44: backs [`Self::maybe_flush`]'s `computed_styles_pending`
    /// bypass — `true` once a collect has actually run while
    /// [`Self::computed_styles_needed`] was set, mirroring
    /// [`Self::never_flushed`] but scoped to this one cache.
    pub(crate) computed_styles_collected: Arc<AtomicBool>,
    /// GAP-HLHITTEST: `text node index → laid-out fragments` with their UTF-16
    /// offset spans ([`lumen_layout::collect_text_frag_rects`]), the geometry
    /// `CSS.highlights.highlightsFromPoint()` hit-tests against. Collected
    /// only while [`Self::text_frags_needed`] is set — most pages never call
    /// that API, and the walk touches every inline fragment.
    pub(crate) text_frag_rects: Arc<Mutex<HashMap<u32, Vec<lumen_layout::TextFragRect>>>>,
    /// GAP-HLHITTEST: set by `_lumen_text_at_point` before it flushes.
    pub(crate) text_frags_needed: Arc<AtomicBool>,
    /// GAP-HLHITTEST: same bypass as [`Self::computed_styles_collected`];
    /// additionally cleared by `update_client_rects`, because the table is
    /// never pushed by the embedder alongside its fresh geometry.
    pub(crate) text_frags_collected: Arc<AtomicBool>,
    /// CSSOM-11: `(owner node, pseudo name) → border box and edge widths` of the pseudo-element
    /// boxes ([`lumen_layout::collect_pseudo_rects`]) behind `CSSPseudoElement`'s geometry.
    /// Collected only while [`Self::pseudo_rects_needed`] is set — the walk is O(document).
    pub(crate) pseudo_rects: Arc<Mutex<HashMap<(u32, String), lumen_layout::PseudoGeometry>>>,
    /// CSSOM-11: set by `_lumen_get_pseudo_geometry` before it flushes.
    pub(crate) pseudo_rects_needed: Arc<AtomicBool>,
    /// CSSOM-11: same bypass as [`Self::text_frags_collected`]; cleared by `update_client_rects`.
    pub(crate) pseudo_rects_collected: Arc<AtomicBool>,
    /// BUG-1202: set when a flush publishes a layout tree newer than the one the embedder pushed
    /// into `hit_test_tree`; `elementFromPoint`/`elementsFromPoint` then hit-test `incr_basis`
    /// instead. Cleared by `V8JsRuntime::update_hit_test_tree`.
    pub(crate) hit_tree_stale: Arc<AtomicBool>,
    /// BUG-1211: page-side DOM-mutation tracker (BUG-341 S7), read-only here
    /// — [`Self::maybe_flush`] only *peeks* at [`super::dom_touched::DomTouched`],
    /// it never drains it. Draining is [`super::runtime::V8JsRuntime::
    /// take_dom_touched`]'s job (the shell's rAF/relayout pipeline), and a
    /// same-tick flush that also drained it would make the page pipeline's
    /// own next `try_relayout_raf_incremental` blind to mutations this flush
    /// already saw, forcing an unnecessary full cascade there instead.
    pub(crate) dom_touched: Arc<Mutex<super::dom_touched::DomTouched>>,
    /// BUG-1211: incremental same-tick flush basis — the previous flush's
    /// laid-out tree, cascade cache and the inputs it was built against
    /// (viewport, sheet revision, focus). `None` until the first successful
    /// flush (mirrors [`Self::never_flushed`]) or whenever [`Self::
    /// maybe_flush`] falls back to a full recompute for a reason the
    /// incremental path cannot handle (sheet/viewport change, `unattributed`
    /// mutation, `:hover`/`:active` change — this flush never tracks those,
    /// see the module doc comment's \"Known remaining approximation\").
    pub(crate) incr_basis: Arc<Mutex<Option<IncrFlushBasis>>>,
    /// BUG-935 срез 58: the last [`Self::cssom_patched_sheet`] answer with the
    /// inputs it was computed from, so a loop of same-tick reads over an
    /// unchanged CSSOM reuses one sheet — and with it one
    /// [`lumen_css_parser::StylesheetRevision`].
    pub(crate) patched_sheet_cache: Arc<Mutex<Option<PatchedSheetCache>>>,
    /// BUG-935 срез 58: same-tick flushes that took the incremental path; read through
    /// `V8JsRuntime::incremental_flush_count`.
    pub(crate) incremental_flushes: Arc<std::sync::atomic::AtomicU64>,
    /// BUG-935 срез 59: computed-style entries left published by the scoped collector;
    /// read through `V8JsRuntime::style_entries_kept_count`.
    pub(crate) style_entries_kept: Arc<std::sync::atomic::AtomicU64>,
    /// BUG-935 срез 59: this runtime's own `LUMEN_NO_STYLE_SKIP`, for a differential test
    /// that runs one page with and without the skip in one process.
    pub(crate) style_skip_off: Arc<std::sync::atomic::AtomicBool>,
    /// BUG-935 срез 60: shallow restyle roots the incremental flushes used; read through
    /// `V8JsRuntime::shallow_roots_count`.
    pub(crate) shallow_roots_used: Arc<std::sync::atomic::AtomicU64>,
    /// BUG-935 срез 60: this runtime's own `LUMEN_NO_SHALLOW_ROOTS`, for a differential test.
    pub(crate) shallow_roots_off: Arc<std::sync::atomic::AtomicBool>,
    /// BUG-935 срез 64: restyle roots the incremental flushes took from a changed stylesheet
    /// rather than from the DOM; read through `V8JsRuntime::sheet_delta_roots_count`.
    pub(crate) sheet_delta_used: Arc<std::sync::atomic::AtomicU64>,
    /// BUG-935 срез 64: this runtime's own `LUMEN_NO_SHEET_DELTA`, for a differential test.
    pub(crate) sheet_delta_off: Arc<std::sync::atomic::AtomicBool>,
    /// BUG-935 срез 70: this runtime's own `LUMEN_NO_SCOPE_PRUNE`, for a differential test.
    pub(crate) scope_prune_off: Arc<std::sync::atomic::AtomicBool>,
    /// BUG-935 срез 70: boxes the incremental flushes left alone inside a dirty root; read
    /// through `V8JsRuntime::scope_pruned_count`.
    pub(crate) scope_pruned: Arc<std::sync::atomic::AtomicU64>,
    /// BUG-935 срез 78: this runtime's own `LUMEN_NO_RELEASED_EVICT`, for a differential test.
    pub(crate) released_evict_off: Arc<std::sync::atomic::AtomicBool>,
    /// BUG-935 срез 77: this runtime's own `LUMEN_NO_SCROLL_ROLLUP_CACHE`, for a differential test.
    pub(crate) scroll_rollup_off: Arc<std::sync::atomic::AtomicBool>,
    /// BUG-935 срез 77: subtrees whose scroll-extent rollup the flush took from the cache / had to
    /// walk; read through `V8JsRuntime::scroll_rollup_counts`.
    pub(crate) scroll_rollup_served: Arc<std::sync::atomic::AtomicU64>,
    pub(crate) scroll_rollup_walked: Arc<std::sync::atomic::AtomicU64>,
    /// BUG-935 срез 70: the previous flush's full collect, for `LUMEN_VERIFY_SCOPE_PRUNE`.
    pub(crate) verify_shadow: Arc<Mutex<VerifyShadow>>,
    /// BUG-935 срез 74: the restyle index of the last flush, kept for as long as the stylesheet
    /// revision (and whether the document has a shadow root) stays the same. Building it is a scan
    /// of every selector in the sheet — 0,7 мс per flush on `lenta.ru`, a loop of one-span flushes
    /// paid it each time. Taken out for the duration of a flush and put back on the way out.
    pub(crate) node_index_cache: Arc<Mutex<Option<CachedNodeIndex>>>,
    /// BUG-935 срез 74: scans of the stylesheet made to build that index; read through
    /// `V8JsRuntime::node_index_build_count`.
    pub(crate) node_index_builds: Arc<std::sync::atomic::AtomicU64>,
}

/// See [`FlushHandles::node_index_cache`].
pub(crate) struct CachedNodeIndex {
    revision: lumen_css_parser::StylesheetRevision,
    shadow: bool,
    index: lumen_layout::style::NodeRestyleIndex<'static>,
}

/// See [`FlushHandles::verify_shadow`].
#[derive(Default)]
pub(crate) struct VerifyShadow {
    valid: bool,
    rects: std::collections::HashMap<u32, [f32; 4]>,
    client: std::collections::HashMap<u32, Vec<[f32; 4]>>,
    styles: std::collections::HashMap<u32, lumen_layout::StyleMap>,
    scroll: std::collections::HashMap<u32, [f32; 4]>,
}

/// See [`FlushHandles::patched_sheet_cache`].
///
/// Every patched sheet is a fresh clone with a freshly minted revision, and
/// the incremental flush refuses a basis whose revision differs from the sheet
/// it is handed — so recomputing the patch on each flush made every flush on a
/// page with any CSSOM edit (or script-inserted `<style>`) a full relayout.
pub(crate) struct PatchedSheetCache {
    base_revision: lumen_css_parser::StylesheetRevision,
    /// [`super::sheet_sync::SheetSync::epoch`]: grows with every recorded or
    /// dropped CSSOM edit.
    epoch: u64,
    /// The registry the patch was computed against; the `Arc`s are kept so a
    /// reused address cannot pass for the same sheet.
    nodes: Vec<(u32, Arc<lumen_css_parser::Stylesheet>)>,
    shadow: std::collections::HashSet<u32>,
    result: Option<Arc<lumen_css_parser::Stylesheet>>,
}

/// See [`FlushHandles::incr_basis`].
pub(crate) struct IncrFlushBasis {
    pub(crate) layout: lumen_layout::LayoutBox,
    pub(crate) cascade: lumen_layout::CascadeStyles,
    pub(crate) viewport: [f32; 2],
    pub(crate) sheet_revision: lumen_css_parser::StylesheetRevision,
    /// BUG-935 срез 64: the sheet itself, not only its revision — a flush that is handed a
    /// different sheet diffs it against this one instead of recascading the whole document.
    pub(crate) sheet: Arc<lumen_css_parser::Stylesheet>,
    /// Focus baked into `layout`/`cascade` — mirrors [`FlushHandles::
    /// last_flushed_focus`] at the moment this basis was produced, kept
    /// alongside it so a focus-only transition since then can still be
    /// expressed as a `RestyleDelta` instead of forcing a full recompute.
    pub(crate) focus: Option<u32>,
    /// BUG-1458: hover baked into `layout`/`cascade` — the twin of [`Self::focus`].
    pub(crate) hover: Option<u32>,
    /// CSS UI L4 §3.3: keyboard modality baked into `layout`/`cascade` — the
    /// `:focus-visible` input [`Self::focus`] alone cannot express.
    pub(crate) keyboard_focus: bool,
    /// CSS Overflow L5 §3.3: scroll-control pseudo-element focus baked into
    /// `layout`/`cascade` — `(origin, kind, container)` or `None`.
    pub(crate) pseudo_focus: Option<(u32, u8, u32)>,
    /// BUG-1211: [`super::dom_touched::DomTouched::epoch`] at the moment this
    /// basis was produced — the watermark [`FlushHandles::
    /// try_incremental_flush`] diffs `touch_gen` against, since `touched.
    /// nodes` itself is never drained (see [`FlushHandles::dom_touched`]'s
    /// doc comment) and would otherwise re-widen `dirty_roots` to every
    /// node touched since the page loaded on every single flush.
    pub(crate) touch_epoch: u64,
    /// BUG-935 срез 77: what the subtrees the flush that made `layout` left alone add to their
    /// parents' scrollable-overflow extent — read against `layout` only (see
    /// [`lumen_layout::ScopedCollection::scroll_containers_cached`]).
    pub(crate) scroll_rollups: lumen_layout::RollupCache,
    /// `Document::shadow_adopted_gen` на момент базиса — `shadowRoot.
    /// adoptedStyleSheets` меняет теневые листы внутри `build_shadow_sheets`,
    /// не трогая документный `sheet`, поэтому incremental-ветка обязана
    /// увидеть его сама.
    pub(crate) shadow_adopted_gen: u64,
}

/// Recorded CSSOM writes awaiting replay onto the cascade sheet, each paired
/// with the `<style>`/`<link>` node whose own sheet it was applied to
/// (CSSOM-8 вариант C).
///
/// A flat log rather than a map keyed by node because replay order matters
/// within a node and the list is short (one entry per CSSOM write the page has
/// ever made); grouping happens at replay time.
pub(crate) type CssomDeltaLog = Arc<Mutex<Vec<(u32, lumen_css_parser::CssomOp)>>>;

/// Bundled font for the flush's own measurer — the same file every other
/// bundled-Inter call site in this crate uses (`crates/js/src/canvas2d.rs`),
/// duplicated rather than shared because there is no common asset crate to
/// put it in yet. Ignoring the page's `@font-face`/web fonts here is a known
/// Phase-0 approximation mirroring `InProcessSession::layout_and_commit`,
/// which makes the exact same trade-off for the headless path this flush
/// serves — a page whose layout genuinely depends on a custom font metric
/// may see a slightly different value from a same-tick flush than from the
/// next full relayout.
const FLUSH_FONT: &[u8] = include_bytes!("../../../../assets/fonts/Inter-Regular.ttf");

/// The same lazily-built system face set the shell's layout measurer uses
/// (`crates/shell/src/relayout.rs::system_font_faces`), shared through the
/// process-wide font index so flush metrics match committed-layout metrics.
fn flush_system_faces() -> Arc<lumen_paint::SystemFaceSet> {
    static SHARED: std::sync::OnceLock<Arc<lumen_paint::SystemFaceSet>> =
        std::sync::OnceLock::new();
    SHARED
        .get_or_init(|| {
            Arc::new(lumen_paint::SystemFaceSet::from_provider(
                lumen_font::shared_system_index().clone(),
            ))
        })
        .clone()
}

/// Test-only switch (BUG-935 S55): while set, [`FlushHandles::try_incremental_flush`]
/// ignores the document's content journal and reports `ContentDirty::Untracked`,
/// i.e. the behaviour before the journal. Lets a test run one script both ways and
/// demand the same geometry. Process-global, so only a test that runs its two
/// halves back to back (and tolerates a concurrent flush taking the old path,
/// which is correct too) may flip it.
#[cfg(test)]
pub(crate) static CONTENT_JOURNAL_DISABLED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

#[inline]
fn content_journal_disabled() -> bool {
    #[cfg(test)]
    {
        CONTENT_JOURNAL_DISABLED.load(Ordering::Relaxed)
    }
    #[cfg(not(test))]
    {
        false
    }
}

/// BUG-935 срез 59: `LUMEN_NO_STYLE_SKIP=1` turns off the computed-style collector's
/// reuse of unchanged entries (A/B switch for a live measurement).
fn style_skip_disabled() -> bool {
    static OFF: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *OFF.get_or_init(|| std::env::var_os("LUMEN_NO_STYLE_SKIP").is_some_and(|v| v != "0"))
}

/// BUG-935 срез 64: `LUMEN_NO_SHEET_DELTA=1` sends every stylesheet revision change back to
/// the full path (the cascade of the whole document) — A/B switch for a live measurement and
/// the way back if a page shows a stale style after a `<style>` was inserted.
fn sheet_delta_disabled() -> bool {
    static OFF: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *OFF.get_or_init(|| std::env::var_os("LUMEN_NO_SHEET_DELTA").is_some_and(|v| v != "0"))
}

/// BUG-935 срез 74: `LUMEN_NO_NODE_INDEX_CACHE=1` scans the stylesheet to build the restyle
/// index on every flush, as before — A/B switch for a live measurement.
fn node_index_cache_disabled() -> bool {
    static OFF: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *OFF.get_or_init(|| std::env::var_os("LUMEN_NO_NODE_INDEX_CACHE").is_some_and(|v| v != "0"))
}

/// BUG-935 срез 70: `LUMEN_NO_SCOPE_PRUNE=1` collects a dirty root's whole subtree again, even
/// the parts nothing in the change record touched — A/B switch for a live measurement and the
/// way back if a page shows a stale rect or computed style after a script mutation.
fn scope_prune_disabled() -> bool {
    static OFF: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *OFF.get_or_init(|| std::env::var_os("LUMEN_NO_SCOPE_PRUNE").is_some_and(|v| v != "0"))
}

/// BUG-935 срез 77: `LUMEN_NO_SCROLL_ROLLUP_CACHE=1` walks every box for the scroll-container list
/// again instead of folding in the extents the previous flush kept for the subtrees it left alone.
fn scroll_rollup_cache_disabled() -> bool {
    static OFF: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *OFF.get_or_init(|| std::env::var_os("LUMEN_NO_SCROLL_ROLLUP_CACHE").is_some_and(|v| v != "0"))
}

/// BUG-935 срез 78: `LUMEN_NO_RELEASED_EVICT=1` evicts the cache entries of a dirty root by listing
/// its whole subtree in the previous tree and subtracting the subtrees the plan left alone, as
/// before, instead of taking the ids the box build released plus the boxes the plan collects.
fn released_evict_disabled() -> bool {
    static OFF: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *OFF.get_or_init(|| std::env::var_os("LUMEN_NO_RELEASED_EVICT").is_some_and(|v| v != "0"))
}

/// BUG-935 срез 70: `LUMEN_VERIFY_SCOPE_PRUNE=1` re-collects every cache in full after each
/// incremental flush and reports (stderr, `[verify]`) any entry of a subtree the flush left alone
/// that differs — the self-check for a live run over real pages. Costs a full collect per flush.
fn verify_scope_prune() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("LUMEN_VERIFY_SCOPE_PRUNE").is_some_and(|v| v != "0"))
}

/// BUG-935 срез 60: `LUMEN_NO_SHALLOW_ROOTS=1` reports a child-list change as an
/// unattributed one again (the parent's whole subtree is restyled) — A/B switch for a live
/// measurement and the way back if a page shows a stale style.
pub(crate) fn shallow_roots_disabled() -> bool {
    static OFF: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *OFF.get_or_init(|| std::env::var_os("LUMEN_NO_SHALLOW_ROOTS").is_some_and(|v| v != "0"))
}

/// BUG-935 срез 68: `LUMEN_NO_ATTR_LOCAL_ROOTS=1` sends a `class`/`id`/`style`/`data-*` write
/// back to a root over the element's whole subtree even when no selector reads it from an
/// ancestor — A/B switch for a live measurement and the way back if a page shows a stale style.
fn attr_local_roots_disabled() -> bool {
    static OFF: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *OFF.get_or_init(|| std::env::var_os("LUMEN_NO_ATTR_LOCAL_ROOTS").is_some_and(|v| v != "0"))
}

/// BUG-935 срез 82: `LUMEN_NO_FRESH_NODE_ROOTS=1` gives a write on an element the cascade has no
/// style for a restyle root again, as before — A/B switch for a live measurement and the way
/// back if a page shows a stale style.
fn fresh_node_roots_disabled() -> bool {
    static OFF: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *OFF.get_or_init(|| std::env::var_os("LUMEN_NO_FRESH_NODE_ROOTS").is_some_and(|v| v != "0"))
}

/// BUG-935 срез 82: whether a root-set may take a write on a style-less element as covered by
/// its parent's child-list change — shared by the flush and the UI thread's on-thread restyle.
pub fn fresh_node_roots_enabled() -> bool {
    !fresh_node_roots_disabled()
}

/// BUG-935 срез 81: whether a restyle root-set may narrow attribute writes
/// ([`lumen_layout::style::NodeRestyleIndex::set_attr_narrowing`]) — the flush's own switch,
/// shared with the UI thread's on-thread restyle so both obey the same A/B levers.
pub fn attr_narrowing_enabled() -> bool {
    !shallow_roots_disabled() && !attr_local_roots_disabled()
}

/// BUG-935 срез 81: whether a child-list touch may be reported as `NodeChange::ChildList`
/// rather than `Unattributed` — the `LUMEN_NO_SHALLOW_ROOTS` lever, shared with the UI thread.
pub fn child_list_narrowing_enabled() -> bool {
    !shallow_roots_disabled()
}

/// CQ-SCROLL-STATE-2: a scroller moved. A sheet that asks `scroll-state()` has to be
/// restyled from scratch (the queries are answered once, in the layout pass), so the next
/// flush runs the full path.
pub(super) fn note_scroll_moved(
    stylesheet: &Mutex<Option<Arc<lumen_css_parser::Stylesheet>>>,
    dom_touched: &Mutex<super::dom_touched::DomTouched>,
    flush_stale: &AtomicBool,
) {
    let Some(sheet) = stylesheet.lock().unwrap_or_else(|e| e.into_inner()).clone() else { return };
    // `scroll-state()` — не единственный scroll-зависимый запрос: `:target-*`
    // маркеров и `::scroll-button():enabled`/`:disabled` тоже читают смещения,
    // поэтому скролл обязан пометить флаш грязным для них так же.
    if lumen_layout::sheet_has_scroll_state_queries(&sheet)
        || lumen_layout::sheet_has_scroll_marker_target_state(&sheet)
        || lumen_layout::sheet_has_scroll_button_state(&sheet)
    {
        super::dom_helpers::record_dom_touch_unattributed(dom_touched);
        flush_stale.store(true, Ordering::Relaxed);
    }
}

impl FlushHandles {
    /// CQ-SCROLL-STATE-2: a scroller moved, see [`note_scroll_moved`].
    pub(crate) fn note_scroll_moved(&self) {
        note_scroll_moved(&self.stylesheet, &self.dom_touched, &self.flush_stale);
    }

    /// CSSANIM-MODEL-3 срез 2: keep the before-change values of the nodes whose style names a
    /// transition — this flush is about to replace them, and `document.getAnimations()` turns a
    /// change nobody read into a transition (`_wa_motion_stale_seed` in
    /// `web_api_shim_tail_b.js`). Must run before the flush takes its own `computed_styles`
    /// lock: the map is replaced in place on the scoped path.
    fn snapshot_transition_stale(&self, root: &lumen_layout::LayoutBox) {
        if !self.transition_stale_needed.load(Ordering::Relaxed) {
            return;
        }
        let _scope = lumen_core::profile::scope("flush.transition_stale");
        let ids = lumen_layout::collect_transition_candidates(root);
        let mut stale = self.transition_stale.lock().unwrap_or_else(|e| e.into_inner());
        stale.clear();
        if ids.is_empty() {
            return;
        }
        let cs = self.computed_styles.lock().unwrap_or_else(|e| e.into_inner());
        for nid in ids {
            if let Some(m) = cs.get(&nid) {
                stale.insert(nid, m.clone());
            }
        }
    }

    /// The page scroll position JS sees: a not-yet-applied instant request wins over the
    /// committed one (the same rule as `window.scrollY`).
    fn page_scroll(&self) -> (f32, f32) {
        let y = match self.pending_page_scrolls.lock().unwrap_or_else(|e| e.into_inner()).last() {
            Some(&(y, false)) => y.max(0.0),
            _ => *self.page_scroll_y.lock().unwrap_or_else(|e| e.into_inner()),
        };
        let px = *self.page_scroll_x.lock().unwrap_or_else(|e| e.into_inner());
        (px.pending.map_or(px.committed, |x| x.max(0.0)), y)
    }

    /// Recompute style+layout and refresh `layout_rects`/`computed_styles`/
    /// `custom_properties` in place if anything might be stale.
    ///
    /// No-op (serves whatever is already in the maps) when: nothing changed
    /// since the last successful flush, no stylesheet has been pushed yet
    /// (worker/test contexts, or the shell's not-yet-covered path), the
    /// viewport is still unknown, or the document is locked elsewhere past
    /// [`lock_document_bounded`]'s wait budget — every one of these degrades
    /// to the pre-CSSOM-4 stale-snapshot behaviour rather than blocking or
    /// panicking.
    pub(crate) fn maybe_flush(&self) {
        lumen_core::profile::claim_tree();
        // BUG-560: `element.focus()` changes `:focus`/`:focus-within` matching
        // without touching the DOM, so it never sets `flush_stale` — without
        // this check a same-tick `getComputedStyle()` right after `.focus()`
        // would keep serving the pre-focus snapshot even though the flush
        // below would otherwise happily recompute it. Compare against the
        // focus baked into the last flush rather than trusting
        // `flush_stale`/`never_flushed` alone.
        let current_focus = *self.focused_nid.lock().unwrap_or_else(|e| e.into_inner());
        let current_hover = *self.hovered_nid.lock().unwrap_or_else(|e| e.into_inner());
        // CSS UI L4 §3.3: `:focus-visible`'s second input — a keyboard↔pointer
        // flip moves no focus nid, so it needs its own change signal here.
        let current_keyboard = self.keyboard_focus.load(Ordering::Relaxed);
        // CSS Overflow L5 §3.3: marker→marker focus keeps the same container
        // nid — the pseudo triple is its own change signal.
        let current_pseudo = *self.pseudo_focus.lock().unwrap_or_else(|e| e.into_inner());
        // Отдельно от `focus_changed`: смена pseudo-focus не попадает в
        // dirty-план scoped-сборщиков, поэтому pseudo-стили scroll-контролов
        // собираются целиком (см. блок `pseudo_styles_needed` ниже).
        let pseudo_changed = *self
            .last_flushed_pseudo_focus
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            != current_pseudo;
        // BUG-1458: the same for the pointer — `:hover` flips on a hit-test
        // change, which touches no DOM node either.
        let focus_changed = *self.last_flushed_focus.lock().unwrap_or_else(|e| e.into_inner())
            != current_focus
            || *self.last_flushed_hover.lock().unwrap_or_else(|e| e.into_inner()) != current_hover
            || self.last_flushed_keyboard_focus.load(Ordering::Relaxed) != current_keyboard
            || *self.last_flushed_pseudo_focus.lock().unwrap_or_else(|e| e.into_inner())
                != current_pseudo;
        // BUG-935 S34: gate on `flush_stale`, a dedicated flag set at every
        // same DOM-mutating call site as the scheduler's own `dom_dirty`
        // (`V8JsRuntime::dom_dirty`, a separate `Arc<AtomicBool>` this struct
        // no longer holds) but consumed only here — so a same-tick flush no
        // longer eats the scheduler's "DOM mutated" signal before its own
        // `take_dom_dirty`/`take_dom_dirty_lockfree` gets to see it.
        // BUG-935 S44: a same-tick sequence can call a DIFFERENT
        // `maybe_flush`-triggering native (e.g. `.focus()`'s scroll-into-view
        // via `_lumen_get_bounding_rect`) BEFORE the native that first sets
        // `computed_styles_needed`, consuming this early-return gate's single
        // "real flush" pass while the flag was still `false` — the later
        // `getComputedStyle` call would then find every other condition
        // already settled and skip its own recompute despite needing one
        // (caught by `v8_bug560_sync_focus`'s focus+getComputedStyle tests).
        // Mirrors `never_flushed`, but scoped to this one cache: `true` until
        // the first collect that actually ran while the flag was set.
        let computed_styles_pending = self.computed_styles_needed.load(Ordering::Relaxed)
            && !self.computed_styles_collected.load(Ordering::Relaxed);
        // BUG-935 S45: same bypass as `computed_styles_pending` above, applied
        // to the two S43 caches — S44 flagged this class as dormant for them
        // (no existing regression test hits the exact interference), but it
        // is the same defect shape: a different same-tick native can consume
        // this early-return gate's single "real flush" pass before the
        // native that first sets `pseudo_styles_needed`/`custom_props_needed`.
        let pseudo_styles_pending = self.pseudo_styles_needed.load(Ordering::Relaxed)
            && !self.pseudo_styles_collected.load(Ordering::Relaxed);
        let custom_props_pending = self.custom_props_needed.load(Ordering::Relaxed)
            && !self.custom_props_collected.load(Ordering::Relaxed);
        let text_frags_pending = self.text_frags_needed.load(Ordering::Relaxed)
            && !self.text_frags_collected.load(Ordering::Relaxed);
        let pseudo_rects_pending = self.pseudo_rects_needed.load(Ordering::Relaxed)
            && !self.pseudo_rects_collected.load(Ordering::Relaxed);
        if !self.never_flushed.load(Ordering::Relaxed)
            && !self.flush_stale.load(Ordering::Relaxed)
            && !focus_changed
            && !self.sheet_sync.dirty.load(Ordering::Relaxed)
            && !computed_styles_pending
            && !pseudo_styles_pending
            && !custom_props_pending
            && !text_frags_pending
            && !pseudo_rects_pending
        {
            return;
        }
        let flush_t0 = std::time::Instant::now();
        // BUG-935 S33: diagnostic-only counter — confirms/refutes whether a
        // per-`_lumen_get_bounding_rect`-call same-tick flush (CSSOM-4) fires a
        // *real* (non-no-op) full `layout_measured_with_counters` more than
        // once per `deliver_layout_observers` sweep (S32 found the whole sweep
        // taking seconds while the JS callback inside it measured 5-9ms).
        if lumen_paint::frame_log_enabled() {
            eprintln!(
                "[engine] maybe_flush real (never_flushed={} flush_stale={} focus_changed={} cssom_dirty={})",
                self.never_flushed.load(Ordering::Relaxed),
                self.flush_stale.load(Ordering::Relaxed),
                focus_changed,
                self.sheet_sync.dirty.load(Ordering::Relaxed),
            );
        }
        let Some(sheet) = self
            .stylesheet
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
        else {
            return;
        };
        // CSSOM-8 вариант C: lay out against the cascade sheet *plus* every
        // CSSOM edit the page has made, replayed onto a throwaway clone. The
        // pushed sheet itself stays pristine — it is re-derived from the DOM
        // text by the shell whenever `<style>` content changes, and the same
        // log is replayed onto each new one, so an edit survives any number of
        // cascade rebuilds without ever being written back into the page CSS.
        let patch_scope = lumen_core::profile::scope("flush.cssom_patch");
        let sheet = self.cssom_patched_sheet(&sheet).unwrap_or(sheet);
        drop(patch_scope);
        let [vw, vh] = *self
            .viewport_size
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if vw <= 0.0 || vh <= 0.0 {
            return;
        }
        let Some(mut doc_guard) = lock_document_bounded(&self.doc) else {
            return;
        };
        let Ok(font) = lumen_font::Font::parse(FLUSH_FONT) else {
            return;
        };
        // BUG-1306: a MultiFontMeasurer lets the flush measure with the page's
        // loaded @font-face faces; without them it degrades to the bundled Inter
        // fallback, byte-identical to the old bare FontMeasurer.
        let Ok(mut measurer) = lumen_paint::MultiFontMeasurer::new(&font) else {
            return;
        };
        // BUG-128 parity with the shell's measurer (`page_pipeline.rs`):
        // without the system faces every non-@font-face family fell back to
        // bundled Inter metrics, so a same-tick flush laid text out on
        // different line heights than the committed tree the shell paints —
        // `getBoundingClientRect` and click hit-testing then disagreed by a
        // line or more (WPT `focus-visible-018-2`).
        measurer.set_system_faces(flush_system_faces());
        for wf in self.web_fonts.lock().unwrap_or_else(|e| e.into_inner()).iter() {
            measurer.register_web_font(wf);
        }
        let viewport = lumen_core::geom::Size::new(vw, vh);
        // BUG-560: install the engine thread's same-tick focus mirror before
        // laying out, so `:focus`/`:focus-within`/`:focus-visible` resolve
        // against the target `.focus()` just requested instead of the
        // thread-local's untouched "nothing focused" default (a real relayout
        // does the equivalent via `set_interactive_state` on the shell thread —
        // this flush runs on the engine thread, which never gets that call).
        // `:active` stays unset; `:hover` comes from the pointer mirror (BUG-1458).
        let focus_node = current_focus.map(lumen_dom::NodeId::from_raw);
        lumen_layout::set_interactive_state(current_hover.map(lumen_dom::NodeId::from_raw), focus_node, None);
        // CSS UI L4 §3.3: `:focus-visible` reads `KEYBOARD_FOCUS` alongside
        // `FOCUS_NID` — without this the engine-thread flush always matched
        // "mouse focus" and the WPT `:focus-visible` ring never appeared on
        // keyboard-driven focus.
        lumen_layout::set_keyboard_focus(current_keyboard);
        // CSS Overflow L5 §3.3: `::scroll-marker:focus`/`::scroll-button():focus`
        // and the element-level `:focus*` guards read this — same-tick twin of
        // the shell's `set_pseudo_focus` on the painted relayout.
        lumen_layout::set_pseudo_focus(match current_pseudo {
            Some((o, k, c)) => lumen_layout::PseudoFocus {
                origin: o,
                kind: k,
                container: c,
            },
            None => lumen_layout::PseudoFocus::NONE,
        });
        // BUG-1211: try the incremental restyle path first — a full
        // `layout_measured_with_counters` recomputes the *entire* tree's
        // cascade+layout on every same-tick accessor read after a mutation,
        // which is quadratic over a script that reads-after-writes N times in
        // a loop on a large real-site DOM (cnn/udemy/dailymail — see
        // `bugs/BUG-1211-OPEN.md`). Falls back to the full path whenever the
        // incremental one's preconditions (see `try_incremental_flush`)
        // don't hold — same-tick correctness (BUG-493) is identical either
        // way, only the cost differs.
        let _flush_scope = lumen_core::profile::scope("maybe_flush");
        let touched_scope = lumen_core::profile::scope("flush.touched_clone");
        let touched = self
            .dom_touched
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        drop(touched_scope);
        // BUG-935 S55: what changed in the document since the previous flush's
        // basis, from the document itself rather than from the JS bindings —
        // drained under this guard, so nothing can mutate between here and the
        // layout it licenses. `None` on the very first flush (starts the
        // record) and for a replaced document; either way no reuse is licensed.
        let content_journal = doc_guard.take_content_journal();
        // CQ-SCROLL-STATE-2: the fresh tree starts every scroller at offset 0 and gets the
        // offsets back only after the layout (`restore_scroll_positions` below) — the
        // `scroll-state()` queries of the layout itself read them from here.
        // CSS Overflow L5 §3.2: `::scroll-button():enabled`/`:disabled` читают
        // стороны прокрутки из тех же подсказок — по дереву ПРОШЛОГО флаша
        // (см. `scroll_button_edges` ниже).
        let need_scroll_edges = lumen_layout::sheet_has_scroll_button_state(&sheet);
        let need_marker_states = lumen_layout::sheet_has_scroll_marker_target_state(&sheet);
        // `ScrollHints::markers` feeds `:target-*` matching INSIDE the
        // cascade below — pseudo-element styles are baked into the boxes
        // then, so the relations must be resolved BEFORE layout. The fresh
        // tree does not exist yet; the previous flush's basis tree does —
        // relations are recomputed on it with the CURRENT explicit
        // current-target map and CURRENT scroll offsets (same-tick
        // `scrollLeft=`/activation are already in the mirrors), which is
        // what makes `getComputedStyle(::scroll-marker)` same-tick honest.
        // First flush (no basis) falls back to the stored relations.
        // §3.1.8: для выбора активного маркера смещение контейнера —
        // «eventual scroll position» его smooth-анимации (финал), а не
        // промежуточный кадр; `ScrollHints::offsets` ниже остаётся
        // фактическим — `scroll-state()` обязан видеть текущую прокрутку.
        // Метрики вьюпорта для групп viewport-скроллера (корневой элемент):
        // scrollport — вьюпорт, смещение — прокрутка страницы.
        let marker_vp = lumen_layout::MarkerViewport {
            size: (viewport.width, viewport.height),
            offset: self.page_scroll(),
        };
        let marker_scroll_offsets = need_marker_states.then(|| {
            let mut o = self
                .scroll_states
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .clone();
            for (&raw, &(x, y)) in self
                .smooth_scroll_targets
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .iter()
            {
                let e = o.entry(raw).or_insert([0.0, 0.0, 0.0, 0.0]);
                e[0] = x;
                e[1] = y;
            }
            o
        });
        let last_marker_relations = need_marker_states.then(|| {
            let explicit = self
                .shell_marker_targets
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .clone();
            let offsets = marker_scroll_offsets.clone().unwrap_or_default();
            let basis = self
                .incr_basis
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .as_ref()
                .map(|b| {
                    lumen_layout::scroll_marker_relations(&b.layout, &doc_guard, &explicit, &offsets, Some(marker_vp))
                });
            basis.unwrap_or_else(|| {
                self.scroll_marker_states
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .clone()
            })
        });
        // CSS Overflow L5 §3.1.2 — то же для anchor scroll markers
        // (`scroll-target-group: auto` + `<a>`): ключ — сам anchor, а не
        // цель; считается по тому же basis-дереву.
        let last_anchor_relations = need_marker_states.then(|| {
            let explicit = self
                .shell_marker_targets
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .clone();
            let offsets = marker_scroll_offsets.clone().unwrap_or_default();
            let basis = self
                .incr_basis
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .as_ref()
                .map(|b| {
                    lumen_layout::scroll_anchor_marker_relations(
                        &b.layout,
                        &doc_guard,
                        &explicit,
                        &offsets,
                        Some(marker_vp),
                    )
                });
            basis.unwrap_or_else(|| {
                self.scroll_anchor_marker_states
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .clone()
            })
        });
        let _scroll_hints = (lumen_layout::sheet_has_scroll_state_queries(&sheet) || need_scroll_edges || need_marker_states).then(|| {
            lumen_layout::install_scroll_hints(lumen_layout::ScrollHints {
                offsets: self.scroll_states.lock().unwrap_or_else(|e| e.into_inner()).clone(),
                page: self.page_scroll(),
                edges: self.scroll_button_edges.lock().unwrap_or_else(|e| e.into_inner()).clone(),
                markers: last_marker_relations.clone().unwrap_or_default(),
                anchor_markers: last_anchor_relations.clone().unwrap_or_default(),
            })
        });
        let incr_scope_guard = lumen_core::profile::scope("flush.try_incremental");
        let incr = self.try_incremental_flush(
            &doc_guard, &sheet, viewport, &measurer, current_focus, current_hover, current_keyboard, current_pseudo, &touched, content_journal.as_ref(),
        );
        // BUG-1211 (post-collectors): `incr_scope` is `Some((dirty_roots,
        // prev_node_ids))` only when the incremental cascade+layout path
        // above actually ran — `dirty_roots` is where the fresh tree changed
        // (used to find the subtrees the four post-layout collectors below
        // need to re-walk), `prev_node_ids` is every node id those same
        // subtrees owned in the *previous* flush's tree (used to evict their
        // stale cache entries first, including ones for nodes removed from
        // the DOM since — see `try_incremental_flush`'s doc comment). `None`
        // means the full path ran and every collector below must rebuild its
        // whole-document map from scratch, same as before this slice.
        drop(incr_scope_guard);
        let (mut layout_root, mut counters, mut incr_scope, mut cached_rollups) = match incr {
            Some((lr, c, dirty_roots, prev_node_ids, prev_node_raw_ids, content_nodes, scroll_rollups)) => {
                (lr, c, Some((dirty_roots, prev_node_ids, prev_node_raw_ids, content_nodes)), scroll_rollups)
            }
            None => {
                let (lr, c) =
                    lumen_layout::layout_measured_with_counters(&doc_guard, &sheet, viewport, &measurer);
                (lr, c, None, lumen_layout::RollupCache::default())
            }
        };
        lumen_layout::clear_interactive_state();
        // BUG-504 part 10: the fresh tree above starts every scroll container
        // at `scroll_x`/`scroll_y == 0.0` (box-tree construction default) —
        // unlike a real relayout, this one-off flush tree never goes through
        // `graft_geometry`'s clone-unchanged-subtrees step, which is what
        // normally carries a prior scroll offset forward. Reapply the
        // pre-flush cache's offsets through `set_scroll_position`, which
        // clamps to the fresh (possibly now-different) scrollable extent and
        // zeroes out containers whose `overflow` just became `clip` — the
        // exact same rule a same-tick `scrollLeft`/`scrollTop` read after
        // e.g. `el.style.overflow = 'clip'` must observe.
        let scroll_scope = lumen_core::profile::scope("flush.scroll_restore");
        // BUG-935 срез 63: one walk for the whole map instead of one DFS per
        // container (`restore_scroll_positions`); the map is read under its
        // lock rather than cloned.
        lumen_layout::restore_scroll_positions(
            &mut layout_root,
            &self.scroll_states.lock().unwrap_or_else(|e| e.into_inner()),
        );
        // CSS Overflow L5 §3.1.7: `:target-*` стили `::scroll-marker` запекаются
        // в каскад по `ScrollHints::markers` — кандидату, посчитанному по дереву
        // ПРОШЛОГО флаша (или пустому на первом). Если на свежем дереве
        // отношения другие, запечённые стили отстают навсегда: incremental
        // путь переиспользует кэш и relations-пересчёт сам по себе рестайл не
        // запускает. Один лишний полный проход с relations свежего дерева
        // сходится сразу (relations зависят от геометрии слабо), а стоит он
        // только на флашах, где активный маркер реально сменился.
        if need_marker_states {
            let explicit = self
                .shell_marker_targets
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .clone();
            let offsets = self
                .scroll_states
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .clone();
            let moffs = marker_scroll_offsets.clone().unwrap_or_default();
            let used = last_marker_relations.clone().unwrap_or_default();
            let used_anchor = last_anchor_relations.clone().unwrap_or_default();
            let fresh0 =
                lumen_layout::scroll_marker_relations(&layout_root, &doc_guard, &explicit, &moffs, Some(marker_vp));
            let fresh0_anchor = lumen_layout::scroll_anchor_marker_relations(
                &layout_root,
                &doc_guard,
                &explicit,
                &moffs,
                Some(marker_vp),
            );
            if fresh0 != used || fresh0_anchor != used_anchor {
                let _hints2 = lumen_layout::install_scroll_hints(lumen_layout::ScrollHints {
                    offsets: offsets.clone(),
                    page: self.page_scroll(),
                    edges: self
                        .scroll_button_edges
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .clone(),
                    markers: fresh0,
                    anchor_markers: fresh0_anchor,
                });
                // `clear_interactive_state` выше уже снял focus/hover/pseudo —
                // второй проход должен видеть те же `:focus*`/`::scroll-*:focus`,
                // что и первый.
                lumen_layout::set_interactive_state(
                    current_hover.map(lumen_dom::NodeId::from_raw),
                    focus_node,
                    None,
                );
                lumen_layout::set_keyboard_focus(current_keyboard);
                lumen_layout::set_pseudo_focus(match current_pseudo {
                    Some((o, k, c)) => lumen_layout::PseudoFocus {
                        origin: o,
                        kind: k,
                        container: c,
                    },
                    None => lumen_layout::PseudoFocus::NONE,
                });
                let (mut lr2, c2) =
                    lumen_layout::layout_measured_with_counters(&doc_guard, &sheet, viewport, &measurer);
                lumen_layout::restore_scroll_positions(
                    &mut lr2,
                    &self.scroll_states.lock().unwrap_or_else(|e| e.into_inner()),
                );
                layout_root = lr2;
                counters = c2;
                // Дерево второго прохода собрано не incremental-движком —
                // scoped dirty-план и rollup-кэш первого прохода к нему не
                // относятся, коллекторы идут полным путём.
                incr_scope = None;
                cached_rollups = lumen_layout::RollupCache::default();
                lumen_layout::clear_interactive_state();
            }
        }
        // CSS Overflow L5: входы pseudo-стилей scroll-контролов, которые
        // scoped dirty-план не видит — `:target-*` отношения маркеров и
        // стороны прокрутки кнопок. Считаются один раз по готовому дереву;
        // изменение любого из них (или pseudo-focus выше) заставляет
        // `pseudo_styles_needed`-блок ниже собрать pseudo-стили целиком,
        // а не хранить записи для nid вне плана.
        // CSS Overflow L5 §2.1: relations resolved on THIS flush's tree with
        // the shell-pushed explicit current-target map — `:target-current`
        // survives scroll clears and group re-creation in the same tick,
        // where a pre-relayout snapshot would lag one flush.
        let fresh_marker_relations = need_marker_states.then(|| {
            let explicit = self
                .shell_marker_targets
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .clone();
            let offsets = marker_scroll_offsets.clone().unwrap_or_default();
            lumen_layout::scroll_marker_relations(&layout_root, &doc_guard, &explicit, &offsets, Some(marker_vp))
        });
        let fresh_anchor_relations = need_marker_states.then(|| {
            let explicit = self
                .shell_marker_targets
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .clone();
            let offsets = marker_scroll_offsets.clone().unwrap_or_default();
            lumen_layout::scroll_anchor_marker_relations(
                &layout_root,
                &doc_guard,
                &explicit,
                &offsets,
                Some(marker_vp),
            )
        });
        let marker_states_changed = fresh_marker_relations.as_ref().is_some_and(|m| {
            *m != *self.scroll_marker_states.lock().unwrap_or_else(|e| e.into_inner())
        }) || fresh_anchor_relations.as_ref().is_some_and(|m| {
            *m != *self
                .scroll_anchor_marker_states
                .lock()
                .unwrap_or_else(|e| e.into_inner())
        });
        let fresh_scroll_edges = need_scroll_edges.then(|| {
            lumen_layout::scroll_state_edges(&layout_root, viewport)
        });
        let scroll_edges_changed = fresh_scroll_edges.as_ref().is_some_and(|e| {
            *e != *self.scroll_button_edges.lock().unwrap_or_else(|e| e.into_inner())
        });
        // Relations resolved this flush vs the ones baked into the previous
        // snapshot — catches `:target-*` flips the positional comparison
        // (`marker_states_changed`) cannot see, e.g. an explicit activation
        // whose geometry did not move.
        let marker_relations_changed =
            *self.last_flushed_marker_relations.lock().unwrap_or_else(|e| e.into_inner())
                != fresh_marker_relations
                || *self
                    .last_flushed_anchor_relations
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    != fresh_anchor_relations;
        let pseudo_inputs_changed = pseudo_changed
            || marker_states_changed
            || marker_relations_changed
            || scroll_edges_changed;
        // BUG-1211 (post-collectors): when the incremental cascade+layout
        // path ran, the four collectors below re-walk only what could have
        // changed instead of the whole document — they were, until that slice,
        // always O(whole document) regardless of how small the incremental delta
        // was, which is what left BUG-1211 open even after the cascade+layout
        // part went incremental (see the bug file's "Частичный фикс" entry:
        // ~90-120ms per flush here, vs. 2-12µs for cascade+layout, on N=1500).
        //
        // BUG-1238: "what could have changed" is wider than the `dirty_roots`
        // subtrees — a sibling after a resized box is translated wholesale and an
        // ancestor may have grown, neither named by a root. `ScopedCollection`
        // walks the fresh tree for those too (pruning at subtrees the cascade
        // left alone whose published rect did not move). `prev_node_ids`
        // (computed against the tree *before* this restyle, back in
        // `try_incremental_flush`) is evicted first so a node the mutation
        // removed from the DOM does not linger in the caches with stale
        // geometry/style forever.
        drop(scroll_scope);
        let collect_scope = lumen_core::profile::scope("flush.collectors");
        let collect_t0 = std::time::Instant::now();
        // BUG-935 срез 70: the plan outlives the collectors — the scroll-state cache is
        // refreshed from it below.
        let mut scoped_plan: Option<lumen_layout::ScopedCollection<'_>> = None;
        let mut plan_census = (0usize, 0usize);
        // BUG-935 срез 78: the ids to evict by when the box build's release list stands in for the
        // previous tree's dirty-area listing (`released_evict_on`); `(index-keyed, raw-keyed)`.
        let mut evict_sets: Option<(lumen_core::id_hash::IdSet<u32>, lumen_core::id_hash::IdSet<u32>)> = None;
        if let Some((dirty_roots, prev_node_ids, _, content_nodes)) = &incr_scope {
            let released_on = self.released_evict_on();
            let mut lr = self.layout_rects.lock().unwrap_or_else(|e| e.into_inner());
            let plan_scope = lumen_core::profile::scope("flush.collect_plan");
            // BUG-935 срез 59: which elements the cascade really changed, so the
            // computed-style collector leaves the rest of a dirty root alone. Only
            // worth building when that collector runs on the scoped path, and only
            // with a complete content record (it names the nodes whose subtree
            // changed without a style change of their own).
            //
            // BUG-935 срез 70: the same record lets every collector leave the unchanged
            // subtrees of a dirty root alone, so it is also built for a page that never
            // reads a computed style.
            let styles_on = self.computed_styles_needed.load(Ordering::Relaxed)
                && self.computed_styles_collected.load(Ordering::Relaxed)
                && !style_skip_disabled()
                && !self.style_skip_off.load(Ordering::Relaxed);
            let prune_on = !scope_prune_disabled() && !self.scope_prune_off.load(Ordering::Relaxed);
            let changed = if styles_on || prune_on {
                let _changed_scope = lumen_core::profile::scope("flush.changed_nodes");
                content_nodes
                    .as_ref()
                    .and_then(|content| lumen_layout::ChangedNodes::new(&doc_guard, &counters, content))
            } else {
                None
            };
            let plan = lumen_layout::ScopedCollection::plan_with(
                &layout_root,
                dirty_roots,
                counters.clean_subtrees(),
                counters.custom_only_subtrees(),
                &lr,
                viewport,
                changed.as_ref(),
                lumen_layout::PlanOptions {
                    styles: styles_on,
                    prune: prune_on,
                    ids: !released_on || verify_scope_prune(),
                },
            );
            drop(plan_scope);
            let evict_scope = lumen_core::profile::scope("flush.evict_ids");
            if released_on {
                let released = counters.take_released().unwrap_or_default();
                let (mut index, mut raw) = (released.index, released.raw);
                plan.evictable(&mut index, &mut raw);
                evict_sets = Some((index, raw));
            }
            let prev_node_ids = evict_sets.as_ref().map_or(prev_node_ids, |(index, _)| index);
            drop(evict_scope);
            let (pruned_boxes, planned_items) = plan.census();
            self.scope_pruned.fetch_add(pruned_boxes as u64, Ordering::Relaxed);
            plan_census = (pruned_boxes, planned_items);
            let rects_scope = lumen_core::profile::scope("flush.collect_layout_rects");
            for nid in prev_node_ids {
                if !plan.keeps_published_in_doc(&doc_guard, *nid) {
                    lr.remove(nid);
                }
            }
            plan.collect_layout_rects(&doc_guard, &mut lr);
            drop(lr);
            drop(rects_scope);
            {
                let _client_scope = lumen_core::profile::scope("flush.collect_client_rects");
                let mut cr = self.client_rects.lock().unwrap_or_else(|e| e.into_inner());
                for nid in prev_node_ids {
                    if !plan.keeps_published_in_doc(&doc_guard, *nid) {
                        cr.remove(nid);
                    }
                }
                plan.collect_client_rects(&doc_guard, &mut cr);
            }
            if self.computed_styles_needed.load(Ordering::Relaxed) {
                let _styles_scope = lumen_core::profile::scope("flush.collect_computed_styles");
                self.snapshot_transition_stale(&layout_root);
                let mut cs = self.computed_styles.lock().unwrap_or_else(|e| e.into_inner());
                // BUG-1211 (post-collectors) regression: `computed_styles`
                // is collected lazily (first read only, guarded by
                // `computed_styles_collected`) — the flush that FIRST turns
                // `computed_styles_needed` on is not necessarily the same
                // flush that has a non-empty `dirty_roots` (BUG-935 S44's
                // "a different native consumed the real-flush pass first"
                // already means it usually isn't: e.g. `.focus()`'s
                // scroll-into-view read runs the real flush, THEN
                // `getComputedStyle` sets `computed_styles_needed` on the
                // NEXT flush, whose `dirty_roots` is empty because nothing
                // changed since). Scoping to the plan in that case would leave
                // the entire map empty forever — fall back to one full collect
                // exactly when this is that first-ever collect, same as the
                // always-on `layout_rects`/`client_rects` above got for free
                // by never being gated.
                if self.computed_styles_collected.load(Ordering::Relaxed) && counters.cq_boxless().is_empty() {
                    let mut kept = 0u64;
                    for nid in prev_node_ids {
                        if plan.keeps_computed_style(*nid) {
                            kept += 1;
                        } else {
                            cs.remove(nid);
                        }
                    }
                    self.style_entries_kept.fetch_add(kept, Ordering::Relaxed);
                    let stats = plan.collect_computed_styles(&doc_guard, viewport, &mut cs);
                    // BUG-1480/BUG-1684: an element that lost its box in this restyle
                    // (`style.display = 'inline'` on an empty `div`) was evicted above
                    // and no box collects it any more — republish its cascaded style.
                    for nid in prev_node_ids {
                        if !cs.contains_key(nid) {
                            lumen_layout::publish_boxless_computed_style(&counters, *nid, &mut cs);
                        }
                    }
                    if lumen_paint::frame_log_enabled() {
                        eprintln!(
                            "[engine] style collect {stats:?} evicted_prev={} dirty_roots={}",
                            prev_node_ids.len(),
                            dirty_roots.len()
                        );
                    }
                } else {
                    *cs = lumen_layout::collect_computed_styles(
                        &layout_root, &doc_guard, Some(&counters), viewport,
                    );
                }
                self.computed_styles_collected.store(true, Ordering::Relaxed);
            }
            scoped_plan = Some(plan);
        } else {
            *self.layout_rects.lock().unwrap_or_else(|e| e.into_inner()) =
                lumen_layout::collect_layout_rects(&layout_root, &doc_guard);
            *self.client_rects.lock().unwrap_or_else(|e| e.into_inner()) =
                lumen_layout::collect_client_rects(&layout_root, &doc_guard);
            // BUG-935 S44: skip while the page has never read `computed_styles`
            // (via `getComputedStyle`/`computedStyleMap()`/`_lumen_request_scroll`)
            // — same rationale as the two collectors below. The setting native
            // calls `maybe_flush` right after, so a page's very first read still
            // forces a real collect here rather than serving a stale/empty map.
            if self.computed_styles_needed.load(Ordering::Relaxed) {
                self.snapshot_transition_stale(&layout_root);
                *self.computed_styles.lock().unwrap_or_else(|e| e.into_inner()) =
                    lumen_layout::collect_computed_styles(&layout_root, &doc_guard, Some(&counters), viewport);
                self.computed_styles_collected.store(true, Ordering::Relaxed);
            }
        }
        if std::env::var_os("LUMEN_BCR_DEBUG").is_some() {
            eprintln!(
                "[bcr-flush] layout_rects len={} scoped={}",
                self.layout_rects.lock().unwrap_or_else(|e| e.into_inner()).len(),
                scoped_plan.is_some()
            );
        }
        *self.anchor_scrollers.lock().unwrap_or_else(|e| e.into_inner()) = counters.anchor_scrollers().clone();
        // PERF-ANIM-CANDIDATES: unconditional — the collect is one field check
        // per styled node plus a scan of the pseudo cache, far cheaper than
        // the DOM walk it replaces, and gating it on a `_needed` flag would
        // race the same way `computed_styles`' first collect did (BUG-1211).
        *self.animation_candidates.lock().unwrap_or_else(|e| e.into_inner()) =
            counters.styles().animation_candidates();
        // BUG-1468: sticky geometry is cheap and rare — a full walk on both the scoped and
        // full paths (no DOM lock, no measurement), so a sticky box's stuck shift is fresh
        // after any flush, incremental or not.
        *self.sticky_geoms.lock().unwrap_or_else(|e| e.into_inner()) =
            lumen_layout::collect_sticky_geoms(&layout_root);
        let collect_ms = collect_t0.elapsed().as_secs_f64() * 1000.0;
        drop(collect_scope);
        if incr_scope.is_some() {
            self.incremental_flushes.fetch_add(1, Ordering::Relaxed);
        }
        // BUG-935 S43: skip while the page has never read the corresponding
        // cache — see the fields' doc comments. Each of the two natives that
        // can set the flag calls `maybe_flush` right after, so a page's very
        // first read still forces a real collect here rather than serving a
        // stale/empty map.
        //
        // BUG-1211: pseudo styles/custom properties/text frags are NOT
        // scoped to `incr_scope` — they are far rarer reads (most pages
        // never touch `::before`/`::after` computed style, CSS custom
        // properties or `CSS.highlights`), so they stay full-document,
        // gated only by their existing `_needed` flags, matching the
        // pre-BUG-1211 behaviour exactly.
        //
        // BUG-935 срез 95: all but the text frags are scoped now. rbc.ru reads both, and the
        // whole-document walk plus the drop of the previous map (a `HashMap<String, String>` of
        // ~150 properties per pseudo box) was 57 % of its forced-flush time (5,4 of 9,4 s over 104
        // flushes). Both entries are functions of a box's style alone, so what the plan collects
        // (everything a dirty root rebuilt) is all there is to refresh; the ids the flush evicts
        // for the geometry caches are the ones evicted here.
        // BUG-935 срез 100: the text-fragment table follows the same plan (keyed by text node,
        // which owns no box — see `ScopedCollection::collect_text_frag_rects`).
        // `LUMEN_NO_SCOPE_PRUNE=1` (the way back for the scoped collectors) brings the whole-document
        // walk of all three back as well.
        let scoped_ids = incr_scope
            .as_ref()
            .filter(|_| !scope_prune_disabled() && !self.scope_prune_off.load(Ordering::Relaxed))
            .map(|(_, prev_node_ids, _, _)| evict_sets.as_ref().map_or(prev_node_ids, |(index, _)| index));
        if self.pseudo_styles_needed.load(Ordering::Relaxed) {
            let _pseudo_scope = lumen_core::profile::scope("flush.pseudo_styles");
            let mut pseudo = self.pseudo_computed_styles.lock().unwrap_or_else(|e| e.into_inner());
            match (&scoped_plan, scoped_ids) {
                (Some(plan), Some(ids))
                    if self.pseudo_styles_collected.load(Ordering::Relaxed)
                        && !pseudo_inputs_changed =>
                {
                    for nid in ids {
                        if !plan.keeps_published_in_doc(&doc_guard, *nid) {
                            lumen_layout::forget_pseudo_computed_styles(&mut pseudo, *nid);
                        }
                    }
                    plan.collect_pseudo_computed_styles(&mut pseudo);
                    if verify_scope_prune() {
                        // Entries of nodes the tree has no box for any more (a detached subtree the
                        // shell's own, older snapshot still named) are not what this checks: no read
                        // of a live element can reach them.
                        let full = lumen_layout::collect_pseudo_computed_styles(&layout_root);
                        let stale = full.iter().filter(|(k, v)| pseudo.get(*k) != Some(*v)).count();
                        if stale > 0 {
                            eprintln!(
                                "[verify] scope-prune STALE pseudo styles: held {} full {} stale {stale}",
                                pseudo.len(),
                                full.len()
                            );
                        }
                    }
                }
                _ => *pseudo = lumen_layout::collect_pseudo_computed_styles(&layout_root),
            }
            self.pseudo_styles_collected.store(true, Ordering::Relaxed);
        }
        if self.custom_props_needed.load(Ordering::Relaxed) {
            let _custom_scope = lumen_core::profile::scope("flush.custom_props");
            let mut custom = self.custom_properties.lock().unwrap_or_else(|e| e.into_inner());
            match (&scoped_plan, scoped_ids) {
                (Some(plan), Some(ids))
                    if self.custom_props_collected.load(Ordering::Relaxed) =>
                {
                    for nid in ids {
                        if !plan.keeps_published_in_doc(&doc_guard, *nid) {
                            custom.remove(nid);
                        }
                    }
                    plan.collect_custom_properties(viewport, &mut custom);
                    // Box-less `@container`-restyled elements own no box the plan
                    // walks — publish their maps the way the whole-document collect
                    // does, so the scoped path does not have to fall back for them.
                    for (id, style) in counters.cq_boxless() {
                        let idx = id.index() as u32;
                        if style.custom_props.is_empty() {
                            custom.remove(&idx);
                        } else {
                            custom.entry(idx).or_insert_with(|| {
                                lumen_layout::custom_props_map_for_style(style, viewport)
                            });
                        }
                    }
                    if verify_scope_prune() {
                        let full = lumen_layout::collect_custom_properties_for(&layout_root, Some(&counters), viewport);
                        let stale = full.iter().filter(|(k, v)| custom.get(*k) != Some(*v)).count();
                        if stale > 0 {
                            eprintln!(
                                "[verify] scope-prune STALE custom properties: held {} full {} stale {stale}",
                                custom.len(),
                                full.len()
                            );
                        }
                    }
                }
                _ => *custom = lumen_layout::collect_custom_properties_for(&layout_root, Some(&counters), viewport),
            }
            self.custom_props_collected.store(true, Ordering::Relaxed);
        }
        if self.text_frags_needed.load(Ordering::Relaxed) {
            let _text_frags_scope = lumen_core::profile::scope("flush.text_frags");
            let mut frags = self.text_frag_rects.lock().unwrap_or_else(|e| e.into_inner());
            // BUG-935 срез 100: the same scoping as the pseudo/custom maps — the runs a dirty root
            // rebuilt are the only ones whose fragments can differ, and a first-ever collect
            // (nothing published yet) stays whole-document.
            match (&scoped_plan, scoped_ids) {
                (Some(plan), Some(_))
                    if self.text_frags_collected.load(Ordering::Relaxed)
                        && counters.cq_boxless().is_empty() =>
                {
                    plan.collect_text_frag_rects(&doc_guard, &mut frags);
                    if verify_scope_prune() {
                        let full = lumen_layout::collect_text_frag_rects(&layout_root, &doc_guard);
                        let stale = full.iter().filter(|(k, v)| frags.get(*k) != Some(*v)).count()
                            + frags.keys().filter(|k| !full.contains_key(*k)).count();
                        if stale > 0 {
                            eprintln!(
                                "[verify] scope-prune STALE text frags: held {} full {} stale {stale}",
                                frags.len(),
                                full.len()
                            );
                        }
                    }
                }
                _ => *frags = lumen_layout::collect_text_frag_rects(&layout_root, &doc_guard),
            }
            self.text_frags_collected.store(true, Ordering::Relaxed);
        }
        if self.pseudo_rects_needed.load(Ordering::Relaxed) {
            *self.pseudo_rects.lock().unwrap_or_else(|e| e.into_inner()) =
                lumen_layout::collect_pseudo_rects(&layout_root, viewport);
            self.pseudo_rects_collected.store(true, Ordering::Relaxed);
        }
        // BUG-1211: scroll containers ARE scoped — cheap per box (a handful
        // of field reads, no ancestor context needed) but still an
        // O(document) walk pre-scoping, and every same-tick flush refreshes
        // this cache unconditionally (no `_needed` gate), so it was paying
        // the full-document cost on every single incremental flush.
        let scroll_collect_scope = lumen_core::profile::scope("flush.scroll_collect");
        let mut next_rollups = lumen_layout::RollupCache::default();
        if let Some((dirty_roots, _, prev_node_raw_ids, _)) = &incr_scope {
            let prev_node_raw_ids = evict_sets.as_ref().map_or(prev_node_raw_ids, |(_, raw)| raw);
            let mut ss = self.scroll_states.lock().unwrap_or_else(|e| e.into_inner());
            // BUG-935 срез 70: the boxes the plan collected — a dirty root's subtree minus what it
            // left alone, plus the boxes above it — instead of every dirty root whole.
            let containers = match &scoped_plan {
                Some(plan) => {
                    for nid in prev_node_raw_ids {
                        if !plan.keeps_scroll_state(*nid) {
                            ss.remove(nid);
                        }
                    }
                    // BUG-935 срез 77: the subtrees the plan left alone are folded in from the
                    // rollups the previous flush kept with the tree they came from.
                    if scroll_rollup_cache_disabled() || self.scroll_rollup_off.load(Ordering::Relaxed) {
                        plan.scroll_containers()
                    } else {
                        let (containers, kept, (served, walked)) =
                            plan.scroll_containers_cached(std::mem::take(&mut cached_rollups));
                        next_rollups = kept;
                        self.scroll_rollup_served.fetch_add(u64::from(served), Ordering::Relaxed);
                        self.scroll_rollup_walked.fetch_add(u64::from(walked), Ordering::Relaxed);
                        containers
                    }
                }
                None => {
                    for nid in prev_node_raw_ids {
                        ss.remove(nid);
                    }
                    let scoped_roots = lumen_layout::find_dirty_root_boxes(&layout_root, dirty_roots);
                    lumen_layout::collect_scroll_containers_for_js_state_scoped(&scoped_roots)
                }
            };
            for c in containers {
                ss.insert(c.node.raw(), [c.scroll_x, c.scroll_y, c.scroll_width, c.scroll_height]);
            }
        } else {
            *self.scroll_states.lock().unwrap_or_else(|e| e.into_inner()) =
                lumen_layout::collect_scroll_containers_for_js_state(&layout_root)
                    .iter()
                    .map(|c| (c.node.raw(), [c.scroll_x, c.scroll_y, c.scroll_width, c.scroll_height]))
                    .collect();
        }
        drop(scroll_collect_scope);
        // CSS Overflow L5 §3.2: стороны прокрутки контейнеров по ГОТОВОМУ
        // дереву — их прочитает `ScrollHints::edges` следующего флаша для
        // `::scroll-button():enabled`/`:disabled`.
        if need_scroll_edges && let Some(edges) = fresh_scroll_edges {
            *self.scroll_button_edges.lock().unwrap_or_else(|e| e.into_inner()) = edges;
        }
        // CSS Overflow L5 §3.1.7: отношения `::scroll-marker` по ГОТОВОМУ
        // дереву — `ScrollHints::markers` следующего флаша для `:target-*`.
        // Явной current-target здесь нет (она живёт в шелле) — выбор
        // позиционный.
        if need_marker_states && let Some(markers) = fresh_marker_relations.clone() {
            *self.scroll_marker_states.lock().unwrap_or_else(|e| e.into_inner()) = markers;
        }
        if need_marker_states && let Some(anchors) = fresh_anchor_relations.clone() {
            *self
                .scroll_anchor_marker_states
                .lock()
                .unwrap_or_else(|e| e.into_inner()) = anchors;
        }
        if verify_scope_prune() {
            self.verify_pruned(scoped_plan.as_ref(), &layout_root, &doc_guard, &counters, viewport, &sheet, &measurer);
        }
        drop(scoped_plan);
        // BUG-1211: publish this flush's tree/cascade as the next same-tick
        // flush's incremental basis. This can be published even when the
        // full path just ran (not only the incremental one) — the full
        // recompute produced a fresh cascade+layout too, and either is a
        // valid starting point for the next flush's incremental attempt.
        //
        // BUG-935 S56: both are *moved* in, after the collectors are done with
        // them. Publishing a deep copy up front cost 25 of a 52 ms flush on the
        // 1500-div stand (the layout was 6) and left the original to be freed at
        // the end of the call. The tree carries the scroll offsets restored
        // above, which is what the next flush would restore onto it anyway
        // (`graft_geometry` carries a reused subtree's offset forward).
        let basis_scope = lumen_core::profile::scope("flush.basis_publish");
        *self.incr_basis.lock().unwrap_or_else(|e| e.into_inner()) = Some(IncrFlushBasis {
            layout: layout_root,
            cascade: counters.into_styles(),
            viewport: [vw, vh],
            sheet_revision: sheet.revision(),
            sheet: Arc::clone(&sheet),
            focus: current_focus,
            hover: current_hover,
            keyboard_focus: current_keyboard,
            pseudo_focus: current_pseudo,
            touch_epoch: touched.epoch,
            scroll_rollups: next_rollups,
            shadow_adopted_gen: doc_guard.shadow_adopted_gen(),
        });
        drop(basis_scope);
        self.hit_tree_stale.store(true, Ordering::Relaxed);
        self.never_flushed.store(false, Ordering::Relaxed);
        // A new style snapshot is live: the transitions overlay compares against it
        // (`_lumen_style_epoch`).
        self.style_epoch.fetch_add(1, Ordering::Relaxed);
        *self
            .last_flushed_focus
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = current_focus;
        *self.last_flushed_hover.lock().unwrap_or_else(|e| e.into_inner()) = current_hover;
        self.last_flushed_keyboard_focus.store(current_keyboard, Ordering::Relaxed);
        *self
            .last_flushed_pseudo_focus
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = current_pseudo;
        *self
            .last_flushed_marker_relations
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = fresh_marker_relations;
        *self
            .last_flushed_anchor_relations
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = fresh_anchor_relations;
        // CSSOM-8 вариант C: `cssom_deltas` itself is never cleared — it is
        // replayed onto every future cascade rebuild too (see the field's doc
        // comment) — only the "has something changed since the last flush"
        // gate resets.
        self.sheet_sync.dirty.store(false, Ordering::Relaxed);
        // BUG-935 S34: only `flush_stale` resets here — `dom_dirty` is the
        // scheduler's own signal and stays untouched by this flush.
        self.flush_stale.store(false, Ordering::Relaxed);
        // BUG-935 срез 53: the cost and path of every real flush, so a live
        // `[js-stall]` sample can be matched to its forced-reflow count.
        if lumen_paint::frame_log_enabled() {
            eprintln!(
                "[engine] maybe_flush done {:.1}ms (rect collectors {:.1}ms) path={} dirty_roots={} touched={} planned={} pruned_subtrees={}",
                flush_t0.elapsed().as_secs_f64() * 1000.0,
                collect_ms,
                if incr_scope.is_some() { "incremental" } else { "full" },
                incr_scope.as_ref().map_or(0, |(roots, _, _, _)| roots.len()),
                touched.nodes.len(),
                plan_census.1,
                plan_census.0,
            );
        }
    }

    /// BUG-935 срез 70, `LUMEN_VERIFY_SCOPE_PRUNE=1`: for every box of a subtree the flush left
    /// alone, checks that a full collect of the fresh tree gives what the *previous* flush's full
    /// collect gave, or else what the caches already hold — the claim the pruning rests on is "nothing
    /// in this subtree changed", and what the caches hold is not the thing to compare with alone: the shell publishes geometry measured with
    /// the page's own fonts, the flush measures with the bundled one, so the two differ for text
    /// whatever was pruned. Runs after every flush (the shadow must follow full-path ones too).
    #[allow(clippy::too_many_arguments)]
    fn verify_pruned(
        &self,
        plan: Option<&lumen_layout::ScopedCollection<'_>>,
        layout_root: &lumen_layout::LayoutBox,
        doc: &lumen_dom::Document,
        counters: &lumen_layout::CounterMap,
        viewport: lumen_core::geom::Size,
        sheet: &Arc<lumen_css_parser::Stylesheet>,
        measurer: &lumen_paint::MultiFontMeasurer,
    ) {
        let full_rects = lumen_layout::collect_layout_rects(layout_root, doc);
        // The truth: a layout from scratch of the same document.
        let (truth_root, _) = lumen_layout::layout_measured_with_counters(doc, sheet, viewport, measurer);
        let truth_rects = lumen_layout::collect_layout_rects(&truth_root, doc);
        let full_client = lumen_layout::collect_client_rects(layout_root, doc);
        let full_styles = lumen_layout::collect_computed_styles(layout_root, doc, Some(counters), viewport);
        let mut full_scroll = std::collections::HashMap::new();
        for c in lumen_layout::collect_scroll_containers_for_js_state(layout_root) {
            full_scroll.insert(c.node.raw(), [c.scroll_x, c.scroll_y, c.scroll_width, c.scroll_height]);
        }
        let mut shadow = self.verify_shadow.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(plan) = plan.filter(|_| shadow.valid) {
            let (ids, raw_ids) = plan.pruned_node_ids();
            let held_rects = self.layout_rects.lock().unwrap_or_else(|e| e.into_inner());
            let held_client = self.client_rects.lock().unwrap_or_else(|e| e.into_inner());
            let held_styles = self.computed_styles.lock().unwrap_or_else(|e| e.into_inner());
            let held_scroll = self.scroll_states.lock().unwrap_or_else(|e| e.into_inner());
            let mut bad = 0usize;
            let mut report = |what: &str, id: u32, before: String, now: String| {
                bad += 1;
                if bad <= 6 {
                    // The path from the root to the node, with the pruned subtree's top marked.
                    let mut who = String::from("?");
                    let mut stack = vec![(layout_root, 0usize)];
                    let mut path: Vec<&lumen_layout::LayoutBox> = Vec::new();
                    while let Some((b, depth)) = stack.pop() {
                        path.truncate(depth);
                        path.push(b);
                        if b.node.index() as u32 == id || b.node.raw() == id {
                            who = path
                                .iter()
                                .rev()
                                .take(10)
                                .map(|a| {
                                    let tag = doc.get(a.node).element_name().map_or("#node".to_string(), |q| q.local.to_string());
                                    let class = match &doc.get(a.node).data {
                                        lumen_dom::NodeData::Element { attrs, .. } => attrs
                                            .iter()
                                            .find(|x| x.name.local == "class")
                                            .map_or(String::new(), |x| x.value.chars().take(30).collect()),
                                        _ => String::new(),
                                    };
                                    format!(
                                        "
    {}<{tag} .{class}> pos={:?} disp={:?} now={:?} prev_flush={:?} held={:?}",
                                        if ids.contains(&(a.node.index() as u32)) { "P " } else { "  " },
                                        a.style.position, a.style.display,
                                        full_rects.get(&(a.node.index() as u32)),
                                        shadow.rects.get(&(a.node.index() as u32)),
                                        held_rects.get(&(a.node.index() as u32)),
                                    )
                                })
                                .collect::<String>();
                            break;
                        }
                        stack.extend(b.children.iter().rev().map(|c| (c, depth + 1)));
                    }
                    eprintln!("[verify] scope-prune STALE {what} node={id} {who}
  previous flush: {before}
  this flush:     {now}");
                }
            };
            // Stale: the flush's own layout changed since the previous flush AND the cache does not hold the new
            // value. (A cache that differs from both is the shell's geometry, measured with the page's fonts.)
            for &id in ids {
                if shadow.rects.get(&id) != full_rects.get(&id) && held_rects.get(&id) != full_rects.get(&id) {
                    report("rect", id, format!("{:?}", shadow.rects.get(&id)), format!("{:?} (held {:?})", full_rects.get(&id), held_rects.get(&id)));
                }
                if shadow.client.get(&id) != full_client.get(&id) && held_client.get(&id) != full_client.get(&id) {
                    report("client-rects", id, format!("{:?}", shadow.client.get(&id)), format!("{:?}", full_client.get(&id)));
                }
                if self.computed_styles_collected.load(Ordering::Relaxed)
                    && shadow.styles.get(&id) != full_styles.get(&id)
                    && held_styles.get(&id) != full_styles.get(&id)
                {
                    let diff: Vec<String> = match (held_styles.get(&id), full_styles.get(&id)) {
                        (Some(h), Some(f)) => f
                            .iter()
                            .filter(|(k, v)| h.get(k) != Some(*v))
                            .take(4)
                            .map(|(k, v)| format!("{k}: {:?} -> {v:?}", h.get(k)))
                            .collect(),
                        (h, f) => vec![format!("entry held {} now {}", h.is_some(), f.is_some())],
                    };
                    report("computed-style", id, "entry".into(), diff.join("; "));
                }
            }
            for &raw in raw_ids {
                if shadow.scroll.get(&raw) != full_scroll.get(&raw) && held_scroll.get(&raw) != full_scroll.get(&raw) {
                    report("scroll", raw, format!("{:?}", shadow.scroll.get(&raw)), format!("{:?} (held {:?})", full_scroll.get(&raw), held_scroll.get(&raw)));
                }
            }
            let held_wrong = ids.iter().filter(|id| held_rects.get(id) != truth_rects.get(id)).count();
            let now_wrong = ids.iter().filter(|id| full_rects.get(id) != truth_rects.get(id)).count();
            eprintln!(
                "[verify] scope-prune checked {} boxes: {bad} stale; against a layout from scratch: cache differs {held_wrong}, incremental tree differs {now_wrong}",
                ids.len()
            );
        }
        *shadow = VerifyShadow {
            valid: true,
            rects: full_rects,
            client: full_client,
            styles: full_styles,
            scroll: full_scroll,
        };
    }

    /// BUG-935 срез 74: [`Self::node_index_cache`], locked for the flush, holding the restyle index
    /// of `sheet`: the one the last flush built for the same revision of the sheet in a document
    /// that agrees on shadow roots (the only part of the document the index reads), otherwise one
    /// scanned afresh. `LUMEN_NO_NODE_INDEX_CACHE=1` scans every time.
    fn lock_node_index(
        &self,
        doc: &lumen_dom::Document,
        sheet: &Arc<lumen_css_parser::Stylesheet>,
    ) -> std::sync::MutexGuard<'_, Option<CachedNodeIndex>> {
        let shadow = doc.has_author_shadow_roots();
        let mut slot = self.node_index_cache.lock().unwrap_or_else(|e| e.into_inner());
        let fresh = !node_index_cache_disabled()
            && slot.as_ref().is_some_and(|c| c.revision == sheet.revision() && c.shadow == shadow);
        if !fresh {
            self.node_index_builds.fetch_add(1, Ordering::Relaxed);
            *slot = Some(CachedNodeIndex {
                revision: sheet.revision(),
                shadow,
                index: lumen_layout::style::restyle_node_index_shared(doc, sheet),
            });
        }
        slot
    }

    /// BUG-935 срез 78: whether a flush evicts by the ids the box build released ([`released_evict_disabled`]).
    fn released_evict_on(&self) -> bool {
        !released_evict_disabled() && !self.released_evict_off.load(Ordering::Relaxed)
    }

    /// BUG-1211: attempt the incremental cascade+layout path instead of a
    /// full [`lumen_layout::layout_measured_with_counters`] recompute.
    ///
    /// Mirrors `Lumen::try_relayout_raf_incremental` (`crates/shell/src/
    /// relayout.rs`) — the JS-mutation branch of that function is the exact
    /// precedent this reimplements for the engine thread's own same-tick
    /// flush, using the same `RestyleDelta`/`layout_mutation_incremental_restyle`
    /// primitives (BUG-341). Returns `None` whenever any precondition that
    /// path also requires doesn't hold, so the caller falls back to the full
    /// recompute — same-tick correctness (BUG-493) never depends on which
    /// branch ran, only the cost does:
    ///
    /// * no previous basis yet ([`FlushHandles::incr_basis`] is `None` — the
    ///   first flush after navigation/creation, or the last one fell back);
    /// * the viewport or the stylesheet's [`lumen_css_parser::
    ///   StylesheetRevision`] changed since the basis was taken — either can
    ///   affect any node's cascade, so nothing in the old tree is safely
    ///   reusable (mirrors BUG-743's rationale in `relayout.rs`);
    /// * [`super::dom_touched::DomTouched::unattributed_since`] the basis — an untracked
    ///   mutation primitive (`execCommand`, contenteditable, Shadow DOM
    ///   attach) whose reach `dirty_roots` cannot express.
    ///
    /// `:hover`/`:active` are never tracked by this flush (the module doc
    /// comment's "Known remaining approximation") and stay unset in both
    /// paths, so unlike `relayout.rs` there is no third interactive-state
    /// axis to fold into `dirty_roots` here — only the focus transition.
    #[allow(clippy::too_many_arguments)]
    fn try_incremental_flush(
        &self,
        doc: &lumen_dom::Document,
        sheet: &Arc<lumen_css_parser::Stylesheet>,
        viewport: lumen_core::geom::Size,
        measurer: &lumen_paint::MultiFontMeasurer,
        current_focus: Option<u32>,
        current_hover: Option<u32>,
        current_keyboard: bool,
        current_pseudo: Option<(u32, u8, u32)>,
        touched: &super::dom_touched::DomTouched,
        content_journal: Option<&std::collections::HashSet<lumen_dom::NodeId>>,
    ) -> Option<IncrFlushResult> {
        // BUG-935 срез 58: why a flush fell back to the full path — on a live
        // page every flush was `path=full` and nothing said which of the
        // preconditions below refused.
        let declined = |why: &str| {
            if lumen_paint::frame_log_enabled() {
                eprintln!("[engine] incr declined: {why}");
            }
        };
        let mut basis_guard = self.incr_basis.lock().unwrap_or_else(|e| e.into_inner());
        let Some(basis) = basis_guard.take() else {
            declined("no basis");
            return None;
        };
        // BUG-935 срез 81: only an untracked mutation *since the basis* counts — the bare flag
        // is drained by nobody under the engine thread, and once set it sent every later flush
        // of the page down the full path.
        if touched.unattributed_since(basis.touch_epoch) {
            declined("unattributed mutation");
            return None;
        }
        // `shadowRoot.adoptedStyleSheets` меняет теневые листы, которые
        // incremental-ветка не перечитывает (они собираются в
        // `build_shadow_sheets` только полным проходом) — её собственный
        // датчик, как у `sheet_revision` для документного листа.
        if basis.shadow_adopted_gen != doc.shadow_adopted_gen() {
            declined("shadow adopted stylesheets changed");
            return None;
        }
        // CSS Overflow L5 §3.3: pseudo-element `:focus*` rules live outside the
        // element cascade the incremental path diffs — a marker→marker move
        // (same container nid, different origin) is invisible to
        // `focus_changed` here, so decline to the full path.
        if basis.pseudo_focus != current_pseudo {
            declined("pseudo focus changed");
            return None;
        }
        if basis.viewport != [viewport.width, viewport.height] {
            declined(&format!(
                "viewport changed {:?} -> {:?}",
                basis.viewport,
                [viewport.width, viewport.height]
            ));
            return None;
        }
        // BUG-935 срез 64: a different sheet no longer forces the full path by itself — the
        // style rules that were added, removed or moved name the elements to restyle (срез 93:
        // `@media`/`@supports` blocks count too; BUG-1837: so do rules with a pseudo-element).
        // A difference in anything else (`@layer`, `@property`, …) still does.
        let sheet_roots_scope = lumen_core::profile::scope("incr.sheet_delta");
        let sheet_delta_roots: std::collections::HashSet<lumen_dom::NodeId> =
            if basis.sheet_revision == sheet.revision() {
                std::collections::HashSet::new()
            } else {
                let delta_off = sheet_delta_disabled() || self.sheet_delta_off.load(Ordering::Relaxed);
                let changed = (!delta_off).then(|| basis.sheet.changed_style_rules(sheet)).flatten();
                let declined_sheet = |why: String| {
                    if lumen_paint::frame_log_enabled() {
                        eprintln!("[engine] incr declined: stylesheet revision changed ({why})");
                    }
                };
                if delta_off {
                    declined_sheet("sheet delta switched off".to_owned());
                    return None;
                }
                let Some(changed) = &changed else {
                    declined_sheet(format!(
                        "non-style-rule fields differ: {:?}",
                        basis.sheet.fields_differing_from_style_rules(sheet)
                    ));
                    return None;
                };
                match lumen_layout::style::restyle_roots_for_rule_changes(doc, changed) {
                    Ok(roots) => roots,
                    Err(why) => {
                        declined_sheet(format!("{} changed rules: {why}", changed.len()));
                        return None;
                    }
                }
            };
        drop(sheet_roots_scope);
        // BUG-1211: `touched.nodes`/`touched.touch_gen` are never drained by
        // this flush (see `FlushHandles::dom_touched`'s doc comment) — they
        // keep accruing every attributed mutation since the shell's own
        // tracker last drained them, which can include nodes already folded
        // into an earlier incremental basis. Diff against `basis.
        // touch_epoch` (the `DomTouched::epoch` watermark this basis was
        // taken at) rather than using the whole accrued set: a node whose
        // last touch predates the basis is already reflected in `basis.
        // cascade`/`basis.layout`, and recomputing its subtree again on
        // every subsequent flush is exactly the quadratic-over-reads cost
        // this incremental path exists to avoid. An earlier revision of
        // this function diffed against a per-flush snapshot of `touched.
        // nodes` itself (a plain `HashSet`, no per-node generation), which
        // is unsound: a node touched again *after* being folded into a
        // basis is indistinguishable from one touched only before it once
        // both are just "present in the set", so a second same-tick
        // mutation to an already-seen node silently dropped out of
        // `dirty_roots`.
        let new_touched_scope = lumen_core::profile::scope("incr.new_touched");
        let shallow_off = shallow_roots_disabled() || self.shallow_roots_off.load(Ordering::Relaxed);
        // BUG-1211: a node whose every touch since the basis was a plain attribute write is
        // reported by name, so the root-set can ask which selectors could react to it
        // (`el.style.width = …` rarely widens); anything else (child list, text, dirty value)
        // stays `Unattributed` and widens to the parent as before. BUG-935 срез 81: the
        // classification is `DomTouched::changes_since`, shared with the UI thread.
        let owned_changes = touched.changes_since(basis.touch_epoch, !shallow_off, true);
        let new_touched: std::collections::HashSet<lumen_dom::NodeId> =
            owned_changes.iter().map(|&(n, _)| n).collect();
        drop(new_touched_scope);
        let tp0 = std::time::Instant::now();
        let index_scope = lumen_core::profile::scope("incr.node_index");
        let mut node_index_slot = self.lock_node_index(doc, sheet);
        let Some(CachedNodeIndex { index: node_index, .. }) = node_index_slot.as_mut() else {
            declined("no restyle index");
            return None;
        };
        node_index.set_attr_narrowing(!shallow_off && !attr_local_roots_disabled());
        drop(index_scope);
        let tp_index = tp0.elapsed();
        let roots_scope = lumen_core::profile::scope("incr.root_set");
        let mut dirty_roots = std::collections::HashSet::new();
        let changes: Vec<(lumen_dom::NodeId, lumen_layout::style::NodeChange<'_>)> =
            owned_changes.iter().map(|(n, c)| (*n, c.as_node_change())).collect();
        let change_log: Vec<String> = if lumen_paint::frame_log_enabled() {
            changes
                .iter()
                .map(|(n, c)| {
                    let tag = doc.get(*n).element_name().map_or_else(|| "#node".to_string(), |q| q.local.to_string());
                    format!("{tag}:{c:?}")
                })
                .collect()
        } else {
            Vec::new()
        };
        // BUG-935 срез 82: a node the basis cascade has no style for is recascaded whole when its
        // parent's child-list change reaches it — its own writes widen nothing.
        let roots = lumen_layout::style::restyle_roots_for_node_changes_with_basis(
            doc,
            changes.iter().copied(),
            &*node_index,
            &|n| !fresh_node_roots_enabled() || basis.cascade.contains_key(&n),
            Some((basis.touch_epoch, touched.epoch)),
        );
        dirty_roots.extend(roots.deep);
        let point_roots = roots.point;
        let sheet_delta_count = sheet_delta_roots.len();
        self.sheet_delta_used.fetch_add(sheet_delta_count as u64, Ordering::Relaxed);
        dirty_roots.extend(sheet_delta_roots);
        let shallow_roots = roots.shallow;
        self.shallow_roots_used.fetch_add(shallow_roots.len() as u64, Ordering::Relaxed);
        let focus_changed = basis.focus != current_focus;
        // CSS UI L4 §3.3: a keyboard↔pointer flip moves no focus nid, so
        // `focus_changed` alone misses it — `:focus-visible` rules must still
        // be invalidated and the focused node's chain restyled.
        let keyboard_changed = basis.keyboard_focus != current_keyboard;
        let hover_changed = basis.hover != current_hover;
        // PERF-INVALIDATION-S1 — the rules these changes can flip, for the cascade's
        // restricted path. A changed sheet makes the previous pass's rule refs unusable, and
        // the index itself refuses documents/sheets it cannot model (shadow roots, `@scope`).
        let invalidation = (basis.sheet_revision == sheet.revision())
            .then(|| {
                node_index.invalidated_rules(doc, &changes, hover_changed, focus_changed || keyboard_changed)
            })
            .flatten();
        if focus_changed || keyboard_changed {
            // The UA `:focus-visible` ring (`apply_ua_focus_ring`) matches any
            // focused element purely off the interactive-state mirrors — no
            // author rule names it, so `restyle_state_index` (built from the
            // page sheet) cannot see which nodes need recomputing. Without
            // these unconditional roots a same-tick flush kept serving the
            // pre-transition outline (WPT `focus-visible-017-2`: sequential
            // `.focus()` calls returned the stale ring for every element but
            // the first). Both endpoints must restyle: the old target loses
            // `:focus`/`:focus-visible`, the new one gains them.
            if let Some(prev) = basis.focus.map(lumen_dom::NodeId::from_raw) {
                dirty_roots.insert(prev);
            }
            if let Some(cur) = current_focus.map(lumen_dom::NodeId::from_raw) {
                dirty_roots.insert(cur);
            }
            let state_index = lumen_layout::style::restyle_state_index(doc, sheet);
            if focus_changed {
                dirty_roots.extend(lumen_layout::style::restyle_root_set_for_state_change(
                    doc, basis.focus.map(lumen_dom::NodeId::from_raw), current_focus.map(lumen_dom::NodeId::from_raw), &state_index,
                ));
            }
            if keyboard_changed {
                dirty_roots.extend(lumen_layout::style::restyle_root_set_for_modality_change(
                    doc, current_focus.map(lumen_dom::NodeId::from_raw), &state_index,
                ));
            }
        }
        // BUG-1458: the same transition for the pointer. One `state_index` per pass.
        if basis.hover != current_hover {
            let state_index = lumen_layout::style::restyle_state_index(doc, sheet);
            dirty_roots.extend(lumen_layout::style::restyle_root_set_for_state_change(
                doc, basis.hover.map(lumen_dom::NodeId::from_raw), current_hover.map(lumen_dom::NodeId::from_raw), &state_index,
            ));
        }
        drop(roots_scope);
        let tp_roots = tp0.elapsed();
        // BUG-935 S55: a complete per-node content record licenses reuse of
        // every box subtree the cascade left alone (`clean_subtrees`) — before
        // this, every flush rebuilt and re-compared the whole box tree even when
        // one `style.width` had changed (26 + 25 ms of a 55 ms layout on the
        // 1500-div stand). The journal is the document's own record; the JS
        // tracker's nodes are added as a belt-and-braces union. Anything the
        // journal cannot vouch for — no baseline, or a shadow tree / `<slot>`
        // involved (see `journal_touches_shadow`) — stays `Untracked`.
        let content_nodes: Option<std::collections::HashSet<lumen_dom::NodeId>> = match content_journal {
            Some(journal) if !content_journal_disabled() => match doc.journal_shadow_touch(journal) {
                None => Some(journal.iter().chain(new_touched.iter()).copied().collect()),
                Some(id) => {
                    if lumen_paint::frame_log_enabled() {
                        let tag = doc.get(id).element_name().map_or_else(|| "#node".to_string(), |n| n.local.to_string());
                        eprintln!("[engine] content record dropped: shadow tree touched at <{tag}> (node {})", id.index());
                    }
                    None
                }
            },
            _ => None,
        };
        let content_dirty = match &content_nodes {
            Some(nodes) => lumen_layout::counters::ContentDirty::Nodes(nodes),
            None => lumen_layout::counters::ContentDirty::Untracked,
        };
        // BUG-1211 (post-collectors): snapshot which nodes the touched
        // subtrees owned in the *previous* (`basis.layout`) tree before it
        // is moved into `layout_mutation_incremental_restyle` below — the
        // caller needs this to evict stale cache entries (including ones
        // for a node removed from the DOM by this same mutation, which the
        // *fresh* tree's subtree scan below can never see) before
        // re-inserting from the fresh subtree. Taken against `dirty_roots`
        // before it moves into `delta`.
        //
        // BUG-935 срез 60: the *scope* of the flush — what the collectors and the cache
        // eviction treat as changed — is the deep roots plus the shallow ones' whole
        // subtrees; the cascade itself restyles less than that.
        let scope_roots: lumen_core::id_hash::IdSet<lumen_dom::NodeId> =
            dirty_roots.iter().chain(shallow_roots.iter()).copied().collect();
        let prev_ids_scope = lumen_core::profile::scope("incr.prev_node_ids");
        let (prev_node_ids, prev_node_raw_ids) = if self.released_evict_on() {
            Default::default()
        } else {
            lumen_layout::collect_dirty_subtree_ids(&basis.layout, &scope_roots)
        };
        drop(prev_ids_scope);
        let (deep_count, shallow_count) = (dirty_roots.len(), shallow_roots.len());
        let has_dependency = node_index.has_has_dependency();
        let root_tags: Vec<String> = scope_roots
            .iter()
            .map(|&r| doc.get(r).element_name().map_or_else(|| "#node".to_string(), |n| n.local.to_string()))
            .collect();
        // BUG-935 срез 92: кто именно глубокий корень — тег, class и размер поддерева (первые 12).
        let deep_log: Vec<String> = if lumen_paint::frame_log_enabled() {
            dirty_roots
                .iter()
                .take(12)
                .map(|&r| {
                    let n = doc.get(r);
                    let tag = n.element_name().map_or_else(|| "#node".to_string(), |q| q.local.to_string());
                    let class = match &n.data {
                        lumen_dom::NodeData::Element { attrs, .. } => attrs
                            .iter()
                            .find(|a| a.name.local.eq_ignore_ascii_case("class"))
                            .map_or(String::new(), |a| a.value.chars().take(40).collect()),
                        _ => String::new(),
                    };
                    let mut size = 0usize;
                    let mut stack = vec![r];
                    while let Some(id) = stack.pop() {
                        size += 1;
                        stack.extend(doc.get(id).children.iter().copied());
                    }
                    format!("{tag}.{class}({size})")
                })
                .collect()
        } else {
            Vec::new()
        };
        let content_tracked = matches!(content_dirty, lumen_layout::counters::ContentDirty::Nodes(_));
        let journal_len = content_journal.map(|j| j.len());
        // PERF-FORCE-REUSE: nodes whose own attributes were written (or whose
        // change is unattributed) — the forced-reuse licence in the cascade
        // must not fire on them or below them: procedural UA/quirks passes
        // read ancestor attributes (`<td>` padding ← `<table cellpadding>`)
        // that neither the matched-rule record nor inherited equality sees.
        // `ChildList*` stays out — helpers read attributes, not child lists.
        let attr_changed: lumen_core::id_hash::IdSet<lumen_dom::NodeId> = changes
            .iter()
            .filter(|(_, c)| {
                matches!(
                    c,
                    lumen_layout::style::NodeChange::Attr(_)
                        | lumen_layout::style::NodeChange::AttrFrom { .. }
                        | lumen_layout::style::NodeChange::Unattributed
                )
            })
            .map(|(n, _)| *n)
            .collect();
        let delta = lumen_layout::counters::RestyleDelta { invalidation, attr_changed: Some(attr_changed),
            prev_styles: basis.cascade,
            dirty_roots,
            shallow_roots,
            point_roots,
            content_dirty,
        };
        let scroll_rollups = basis.scroll_rollups;
        let null_hp = lumen_core::ext::NullHyphenationProvider;
        lumen_layout::counters::set_incremental_restyle(true);
        lumen_layout::box_tree::set_incremental_box_build(true);
        let tp_prev = tp0.elapsed();
        let _ = lumen_layout::counters::take_cascade_stats();
        let layout_scope = lumen_core::profile::scope("incr.layout_mutation");
        let result = lumen_layout::box_tree::layout_mutation_incremental_restyle(
            doc, sheet, viewport, measurer, &null_hp, false, basis.layout, delta,
        );
        drop(layout_scope);
        lumen_layout::box_tree::set_incremental_box_build(false);
        lumen_layout::counters::set_incremental_restyle(false);
        if lumen_paint::frame_log_enabled() {
            // BUG-935 срез 66: сколько элементов каскад пересчитал, а сколько взял из кэша.
            eprintln!("[engine] incr cascade {:?}", lumen_layout::counters::take_cascade_stats());
            eprintln!("[engine] incr deep roots: {deep_log:?}");
            eprintln!("[engine] incr stages: index={:.1} roots={:.1} prev={:.1} layout_done={:.1} content_tracked={content_tracked} journal={journal_len:?} has_dependency={has_dependency} sheet_roots={sheet_delta_count} deep={deep_count} shallow={shallow_count} roots={root_tags:?} changes={change_log:?}", tp_index.as_secs_f64()*1e3, tp_roots.as_secs_f64()*1e3, tp_prev.as_secs_f64()*1e3, tp0.elapsed().as_secs_f64()*1e3);
        }
        Some((result.0, result.1, scope_roots, prev_node_ids, prev_node_raw_ids, content_nodes, scroll_rollups))
    }

    /// CSSOM-8 вариант C: replay every recorded CSSOM write onto a throwaway
    /// clone of `sheet` — see [`super::sheet_sync::patched_cascade`] for the
    /// index translation and ordering. `None` when there is nothing recorded
    /// (the common case — most pages never call `CSSStyleSheet.insertRule`/
    /// `.deleteRule`/write `.style`), so the caller can skip the clone.
    ///
    /// BUG-493: the registry is reconciled with the DOM first, so a `<style>`
    /// the script inserted after the shell last pushed `sheet` still takes
    /// part (its text is merged whole — the shell's sheet predates it). And
    /// when `sheet` is itself the shell's already-patched cascade
    /// (`V8JsRuntime::patch_cascade`, recognised by its revision), the edits
    /// are replayed onto the pristine sheet it was made from instead, so they
    /// are never applied twice.
    pub(crate) fn cssom_patched_sheet(
        &self,
        sheet: &Arc<lumen_css_parser::Stylesheet>,
    ) -> Option<Arc<lumen_css_parser::Stylesheet>> {
        self.sheet_sync.sync();
        let base = self
            .sheet_sync
            .pristine
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .rev()
            .find(|(rev, _)| *rev == sheet.revision())
            .map_or_else(|| Arc::clone(sheet), |(_, pristine)| Arc::clone(pristine));
        let nodes = self
            .sheet_sync
            .nodes
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let deltas = self
            .sheet_sync
            .deltas
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let shadow = self
            .sheet_sync
            .shadow_owned
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let epoch = self.sheet_sync.epoch.load(Ordering::Relaxed);
        let mut cache = self.patched_sheet_cache.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(c) = cache.as_ref()
            && c.base_revision == base.revision()
            && c.epoch == epoch
            && c.shadow == *shadow
            && c.nodes.len() == nodes.len()
            && c.nodes.iter().zip(nodes.iter()).all(|((n, s), e)| *n == e.node && Arc::ptr_eq(s, &e.sheet))
        {
            return c.result.clone();
        }
        let touched = self.sheet_sync.state_touched.lock().unwrap_or_else(|e| e.into_inner());
        let removed = self.sheet_sync.removed.lock().unwrap_or_else(|e| e.into_inner());
        let result = match super::sheet_sync::patched_cascade(&base, &nodes, &deltas, &shadow, &touched, &removed, true) {
            Some(patched) => Some(Arc::new(patched)),
            // Nothing to replay onto the pristine sheet — the shell's patched
            // one carries edits that were since dropped, so use the pristine.
            None if !Arc::ptr_eq(&base, sheet) => Some(base.clone()),
            None => None,
        };
        *cache = Some(PatchedSheetCache {
            base_revision: base.revision(),
            epoch,
            nodes: nodes.iter().map(|e| (e.node, Arc::clone(&e.sheet))).collect(),
            shadow: shadow.clone(),
            result: result.clone(),
        });
        result
    }
}
