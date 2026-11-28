use super::*;

/// CSS Scoping L1 — collect each shadow tree's author stylesheet, keyed by its
/// shadow-host `NodeId`, from the `<style>` elements inside every shadow root.
///
/// These sheets are installed via [`crate::style::set_shadow_sheets`] at the start
/// of every layout pass so the cascade can apply `:host`/`:host()`/`::slotted()`
/// rules in their proper scope. The page's document `<style>` is collected
/// separately by the shell (`extract_style_blocks`), which does NOT descend into
/// shadow roots — so the two collections never overlap.
pub(super) fn build_shadow_sheets(doc: &Document) -> std::collections::HashMap<NodeId, Stylesheet> {
    let mut map = std::collections::HashMap::new();
    for (host, sr) in doc.shadow_hosts() {
        let mut css = String::new();
        collect_shadow_style_css(doc, sr, &mut css);
        // `shadowRoot.adoptedStyleSheets` материализованы JS-нативами в
        // `Document::shadow_adopted_css` (у layout нет доступа к V8-реестру
        // конструируемых листов). По CSS Scoping adopted-листы идут после
        // `<style>`-элементов того же теневого корня.
        if let Some(adopted) = doc.shadow_adopted_css(sr) {
            css.push_str(adopted);
            css.push('\n');
        }
        if !css.trim().is_empty() {
            map.insert(host, lumen_css_parser::parse(&css));
        }
    }
    map
}

/// Concatenate the text of all `<style>` elements within a shadow subtree.
/// Walks DOM children only; nested shadow roots are not DOM children, so a nested
/// host's own `<style>` stays in its own scope (collected by the outer loop).
fn collect_shadow_style_css(doc: &Document, id: NodeId, out: &mut String) {
    let node = doc.get(id);
    if let NodeData::Element { name, .. } = &node.data
        && name.local == "style"
    {
        for &child in &node.children {
            if let NodeData::Text(s) = &doc.get(child).data {
                out.push_str(s);
                out.push('\n');
            }
        }
        return;
    }
    for &child in &node.children {
        collect_shadow_style_css(doc, child, out);
    }
}

/// Lay out a document without a text measurer. For tests and headless dump modes.
/// Invalidates the rule-index cache before the cascade so stale hits are impossible.
pub fn layout(doc: &Document, sheet: &Stylesheet, viewport: Size) -> LayoutBox {
    // Prevent stale RULE_IDX_CACHE hits when a new sheet lands at the same address as a freed one.
    crate::content_visibility::reset_cv_skipped();
    let root_style = ComputedStyle::root();
    let flat = build_flat_tree(doc);
    crate::style::set_shadow_sheets(build_shadow_sheets(doc));
    super::shape_resolve::install_shape_images(doc);
    let mut counters = precompute_counters(doc, sheet, viewport, &flat, false);
    // PERF-PSEUDO-PRE: pseudo probes below resolve the workers' match records.
    let _pseudo_cache_scope = crate::counters::install_pseudo_cache(counters.pseudo_cache_arc());
    let registry = build_counter_style_registry(sheet);
    let mut root = build_box(doc, sheet, doc.root(), &root_style, viewport, &flat, &counters, &registry, false, None);
    propagate_body_writing_mode(doc, &mut root, viewport);
    let (gw, gx, gh, gy) = propagate_viewport_scrollbar_gutter(doc, &mut root);
    let init_pcb = Rect::new(0.0, 0.0, viewport.width, viewport.height);
    let null_hp = NullHyphenationProvider;
    lay_out(
        &mut root,
        gx,
        gy,
        viewport.width - gw,
        Some(viewport.height - gh),
        None,
        viewport,
        init_pcb,
        &null_hp,
        false,
    );
    apply_first_line_pseudo_styles(&mut root, doc, sheet, viewport, false);
    // CSS Container Queries L1: second pass applies @container rules + re-layout.
    apply_container_styles(&mut root, doc, sheet, viewport, None, &null_hp, false, &mut counters);
    // CSS Anchor Positioning L1: post-layout pass repositions anchored elements.
    apply_anchor_positions(&mut root, doc, &mut counters, viewport);
    // CSS Pseudo-elements L4 §3.1: split first formatted lines into own boxes (BB-1).
    split_first_line_boxes(&mut root);
    #[cfg(debug_assertions)]
    crate::invariants::check_geometry(&root);
    root
}

/// Layout without a text measurer. For tests and headless modes; uses `layout_measured_hyp` with `dark_mode=false`.
pub fn layout_measured(
    doc: &Document,
    sheet: &Stylesheet,
    viewport: Size,
    measurer: &dyn TextMeasurer,
) -> LayoutBox {
    let null_hp = NullHyphenationProvider;
    layout_measured_hyp(doc, sheet, viewport, measurer, &null_hp, false)
}

/// Like [`layout_measured`], but also returns the [`CounterMap`] (BUG-489) —
/// a caller that feeds the result to [`collect_computed_styles`] needs it so
/// that collector can publish the resolved style of `display: contents`
/// elements, whose own `LayoutBox` `flatten_contents` eliminates from the tree.
pub fn layout_measured_with_counters(
    doc: &Document,
    sheet: &Stylesheet,
    viewport: Size,
    measurer: &dyn TextMeasurer,
) -> (LayoutBox, CounterMap) {
    let null_hp = NullHyphenationProvider;
    layout_measured_hyp_with_counters(doc, sheet, viewport, measurer, &null_hp, false)
}

/// Layout with a real hyphenation provider (for `hyphens: auto`).
/// `dark_mode` drives `@media (prefers-color-scheme: dark)` matching throughout
/// the cascade — shell reads the value from `Lumen.dark_mode` (OS preference via winit).
pub fn layout_measured_hyp(
    doc: &Document,
    sheet: &Stylesheet,
    viewport: Size,
    measurer: &dyn TextMeasurer,
    hp: &dyn HyphenationProvider,
    dark_mode: bool,
) -> LayoutBox {
    layout_measured_hyp_with_counters(doc, sheet, viewport, measurer, hp, dark_mode).0
}

/// Like [`layout_measured_hyp`], but also returns the [`CounterMap`] the cascade
/// pass produced (BUG-341 S2).
///
/// The `CounterMap` carries the full per-node `ComputedStyle` cascade cache (its
/// `styles` field — see [`CounterMap::styles`]) that `build_box` reused. Persisting
/// it across interaction cycles is the foundation of the incremental cascade
/// (BUG-341 S3+): the incremental path must reproduce this exact map for the same
/// final state, and the `incr == full` differential tests assert that.
///
/// [`layout_measured_hyp`] is a thin wrapper that discards the map, so this
/// function carries the real body and there is no behavioural difference between
/// them.
pub fn layout_measured_hyp_with_counters(
    doc: &Document,
    sheet: &Stylesheet,
    viewport: Size,
    measurer: &dyn TextMeasurer,
    hp: &dyn HyphenationProvider,
    dark_mode: bool,
) -> (LayoutBox, CounterMap) {
    let _prof = lumen_core::profile::scope("layout_measured_hyp");
    lumen_core::tracy_zone!("layout_measured_hyp");
    // Invalidate the rule-index cache before each layout pass to prevent
    // stale hits when a new stylesheet lands at the same pointer as a freed one.
    crate::content_visibility::reset_cv_skipped();
    let root_style = ComputedStyle::root();
    let flat = build_flat_tree(doc);
    crate::style::set_shadow_sheets(build_shadow_sheets(doc));
    super::shape_resolve::install_shape_images(doc);
    let mut counters = {
        let _prof = lumen_core::profile::scope("precompute_counters");
        lumen_core::tracy_zone!("precompute_counters");
        precompute_counters(doc, sheet, viewport, &flat, dark_mode)
    };
    // PERF-PSEUDO-PRE: pseudo probes below resolve the workers' match records.
    let _pseudo_cache_scope = crate::counters::install_pseudo_cache(counters.pseudo_cache_arc());
    let registry = build_counter_style_registry(sheet);
    let mut root = {
        let _prof = lumen_core::profile::scope("build_box");
        lumen_core::tracy_zone!("build_box");
        build_box(doc, sheet, doc.root(), &root_style, viewport, &flat, &counters, &registry, dark_mode, None)
    };
    propagate_body_writing_mode(doc, &mut root, viewport);
    let (gw, gx, gh, gy) = propagate_viewport_scrollbar_gutter(doc, &mut root);
    // GAP-CSSANIM срез 9: patch in this frame's animated `height` overrides
    // (CSS transition/`@keyframes`) before layout resolves box sizes, so a
    // real relayout — not just the paint-side compositor patch — propagates
    // the live interpolated height to `rect`/`content_rect` and, through
    // them, to `getBoundingClientRect()`/`getClientRects()`. `is_empty()`
    // short-circuits the walk on the overwhelming common case (no animated
    // height active anywhere on the page).
    if crate::style::animated_heights_active() {
        apply_animated_heights(&mut root);
    }
    // CSS Fonts L5 §4 — resolve `font-size-adjust` against the real font x-height
    // before measurement, so both line wrapping and paint use the scaled size.
    apply_font_size_adjust(&mut root, measurer);
    // FONTLOAD-14 (BUG-467): resolve `line-height: normal` from real font
    // metrics — after font-size-adjust (so it sees the adjusted size), before
    // `lay_out` (paint/hit-test/selection read `LayoutBox::used_line_height`
    // without a measurer of their own).
    resolve_used_line_height(&mut root, measurer);
    let init_pcb = Rect::new(0.0, 0.0, viewport.width, viewport.height);
    {
        let _prof = lumen_core::profile::scope("lay_out");
        lumen_core::tracy_zone!("lay_out");
        lay_out(
            &mut root,
            gx,
            gy,
            viewport.width - gw,
            Some(viewport.height - gh),
            Some(measurer),
            viewport,
            init_pcb,
            hp,
            false,
        );
    }
    {
        let _prof = lumen_core::profile::scope("post_layout_passes");
        lumen_core::tracy_zone!("post_layout_passes");
        {
            let _prof = lumen_core::profile::scope_detail("post.first_line");
            apply_first_line_pseudo_styles(&mut root, doc, sheet, viewport, dark_mode);
        }
        {
            let _prof = lumen_core::profile::scope_detail("post.container_styles");
            apply_container_styles(&mut root, doc, sheet, viewport, Some(measurer), hp, dark_mode, &mut counters);
        }
        // CSS Anchor Positioning L1: post-layout pass repositions anchored elements.
        {
            let _prof = lumen_core::profile::scope_detail("post.anchor_positions");
            apply_anchor_positions(&mut root, doc, &mut counters, viewport);
        }
        // CSS Pseudo-elements L4 §3.1: split first formatted lines into own boxes (BB-1).
        {
            let _prof = lumen_core::profile::scope_detail("post.split_first_line");
            split_first_line_boxes(&mut root);
        }
    }
    #[cfg(debug_assertions)]
    crate::invariants::check_geometry(&root);
    (root, counters)
}

/// Incremental re-layout pass: skips clean subtrees, re-lays out only dirty ones.
///
/// `root` must be a previously laid-out `LayoutBox` (from `layout_measured_hyp`).
/// Call [`crate::incremental::mark_dirty`] on changed nodes first.
///
/// Internally enables [`INCREMENTAL_LAYOUT_MODE`] so that `lay_out` returns early
/// (translating the subtree to its new position) for any node with
/// [`crate::incremental::DirtyBits::CLEAN`]. After this call all dirty bits are
/// cleared automatically via [`crate::incremental::clear_dirty`].
///
/// Parameters match `lay_out` / `layout_measured_hyp`. Phase 0 limitation:
/// container-query re-evaluation and anchor positioning are not re-run here
/// (they rely on a full layout pass); add a full `layout_measured_hyp` call when
/// those features are required.
#[allow(clippy::too_many_arguments)]
pub fn lay_out_incremental(
    root: &mut LayoutBox,
    start_x: f32,
    start_y: f32,
    available_width: f32,
    available_height: Option<f32>,
    measurer: Option<&dyn TextMeasurer>,
    viewport: Size,
    pcb: Rect,
    hp: &dyn HyphenationProvider,
) {
    lay_out_incremental_begin(
        root, start_x, start_y, available_width, available_height, measurer, viewport, pcb, hp,
    );
    lay_out_incremental_finish(root);
}

/// First half of [`lay_out_incremental`]: enables [`INCREMENTAL_LAYOUT_MODE`]
/// and runs `lay_out`, leaving the dirty bits **set** and the mode **on**.
///
/// Post-layout passes that re-lay out subtrees themselves — `apply_container_styles`'s
/// size-container child pass — must run inside this window: with the mode on,
/// `lay_out` translates [`DirtyBits::CLEAN`] subtrees instead of re-laying them,
/// which is what makes the container pass O(changed) rather than O(container
/// subtree) on every flush. The caller must pair this with
/// [`lay_out_incremental_finish`] once those passes are done.
#[allow(clippy::too_many_arguments)]
pub(crate) fn lay_out_incremental_begin(
    root: &mut LayoutBox,
    start_x: f32,
    start_y: f32,
    available_width: f32,
    available_height: Option<f32>,
    measurer: Option<&dyn TextMeasurer>,
    viewport: Size,
    pcb: Rect,
    hp: &dyn HyphenationProvider,
) {
    INCREMENTAL_LAYOUT_MODE.with(|m| m.set(true));
    lay_out(root, start_x, start_y, available_width, available_height, measurer, viewport, pcb, hp, false);
}

/// Second half of [`lay_out_incremental`]: clears every dirty bit, leaves
/// [`INCREMENTAL_LAYOUT_MODE`], and runs the geometry invariants check.
pub(crate) fn lay_out_incremental_finish(root: &mut LayoutBox) {
    INCREMENTAL_LAYOUT_MODE.with(|m| m.set(false));
    crate::incremental::clear_dirty(root);
    #[cfg(debug_assertions)]
    crate::invariants::check_geometry(root);
}

/// Streaming incremental layout (PH1-2b).
///
/// Builds a fresh box tree from `doc` + `sheet` — which, during a streaming load,
/// grows by nodes appended at the end each tick — then reuses laid-out geometry
/// from `prev` (the previous tick's result) for every subtree whose node id, box
/// kind payload and computed style are unchanged. Only new or changed subtrees
/// are re-laid-out; unchanged prefix siblings are repositioned in O(1) by the
/// `lay_out` incremental fast path (a zero-delta translate when content is merely
/// appended below them).
///
/// `prev` must be a tree produced by an earlier `layout_streaming_incremental`
/// or `layout_measured*` call on an ancestor DOM of `doc` (same, stable node ids
/// — the incremental tree builder only appends new ids). When the stylesheet
/// changed since `prev` was built, the per-box style comparison naturally marks
/// the affected boxes dirty and re-lays them out.
///
/// Post-layout passes (container queries, anchor positioning, first-line split)
/// are NOT re-run here — same Phase 0 limitation as [`lay_out_incremental`]. The
/// final `LoadDone` pipeline applies them via a full `layout_measured_hyp`.
#[allow(clippy::too_many_arguments)]
pub fn layout_streaming_incremental(
    doc: &Document,
    sheet: &Stylesheet,
    viewport: Size,
    measurer: &dyn TextMeasurer,
    hp: &dyn HyphenationProvider,
    dark_mode: bool,
    prev: &LayoutBox,
) -> LayoutBox {
    layout_streaming_incremental_with_counters(doc, sheet, viewport, measurer, hp, dark_mode, prev).0
}

/// Like [`layout_streaming_incremental`], but also returns the [`CounterMap`]
/// the full cascade pass produced (BUG-935 S13) — same relationship
/// [`layout_measured_hyp_with_counters`] has to [`layout_measured_hyp`].
///
/// This path already runs a full cascade (`precompute_counters`) internally;
/// it previously discarded the resulting map instead of handing it back, which
/// is why [`layout_mutation_incremental`] (its caller) had nothing to seed
/// [`crate::counters::CascadeStyles`] with for the next cycle — see that
/// function's doc comment.
#[allow(clippy::too_many_arguments)]
pub fn layout_streaming_incremental_with_counters(
    doc: &Document,
    sheet: &Stylesheet,
    viewport: Size,
    measurer: &dyn TextMeasurer,
    hp: &dyn HyphenationProvider,
    dark_mode: bool,
    prev: &LayoutBox,
) -> (LayoutBox, CounterMap) {
    streaming_incremental_inner(doc, sheet, viewport, measurer, hp, dark_mode, prev, false, None)
}

/// Streaming incremental layout with an incremental cascade (PERF-STREAM-CASCADE).
///
/// Same contract as [`layout_streaming_incremental_with_counters`], but the
/// style pass is [`crate::counters::incremental_precompute_counters`] driven
/// by `delta` instead of a full [`precompute_counters`]: only the delta's
/// roots and their affected descendants pay `compute_style`; the rest reuse
/// `delta.prev_styles`. The caller owns diffing the growing streaming DOM
/// into `delta` (see `Lumen::paint_partial_dom`) and must set
/// [`crate::counters::set_incremental_restyle`] around the call, exactly like
/// `layout_mutation_incremental_restyle`'s caller does.
#[allow(clippy::too_many_arguments)]
pub fn layout_streaming_incremental_delta(
    doc: &Document,
    sheet: &Stylesheet,
    viewport: Size,
    measurer: &dyn TextMeasurer,
    hp: &dyn HyphenationProvider,
    dark_mode: bool,
    prev: &LayoutBox,
    delta: crate::counters::RestyleDelta<'_>,
) -> (LayoutBox, CounterMap) {
    streaming_incremental_inner(doc, sheet, viewport, measurer, hp, dark_mode, prev, false, Some(delta))
}

/// `defer_clear` — leave [`INCREMENTAL_LAYOUT_MODE`] on and the dirty bits set
/// on return; the caller must run [`lay_out_incremental_finish`] after its own
/// post-`lay_out` passes (see [`layout_mutation_incremental_with_counters`]).
#[allow(clippy::too_many_arguments)]
fn streaming_incremental_inner(
    doc: &Document,
    sheet: &Stylesheet,
    viewport: Size,
    measurer: &dyn TextMeasurer,
    hp: &dyn HyphenationProvider,
    dark_mode: bool,
    prev: &LayoutBox,
    defer_clear: bool,
    delta: Option<crate::counters::RestyleDelta<'_>>,
) -> (LayoutBox, CounterMap) {
    crate::content_visibility::reset_cv_skipped();
    let root_style = ComputedStyle::root();
    let flat = build_flat_tree(doc);
    crate::style::set_shadow_sheets(build_shadow_sheets(doc));
    super::shape_resolve::install_shape_images(doc);
    let counters = match delta {
        Some(d) => crate::counters::incremental_precompute_counters(doc, sheet, viewport, &flat, dark_mode, d),
        None => precompute_counters(doc, sheet, viewport, &flat, dark_mode),
    };
    // PERF-PSEUDO-PRE: pseudo probes below resolve the workers' match records.
    let _pseudo_cache_scope = crate::counters::install_pseudo_cache(counters.pseudo_cache_arc());
    let registry = build_counter_style_registry(sheet);
    let mut root = build_box(doc, sheet, doc.root(), &root_style, viewport, &flat, &counters, &registry, dark_mode, None);
    apply_font_size_adjust(&mut root, measurer);
    // FONTLOAD-14 (BUG-467): see `layout_measured_hyp` — runs on the fresh
    // tree, before `graft_geometry`, so grafted-clean subtrees keep this
    // pass's freshly-resolved value (graft never copies `used_line_height`
    // from `prev`).
    resolve_used_line_height(&mut root, measurer);
    // Every freshly-built box needs layout; graft clears the bit on reusable
    // subtrees so the incremental pass only re-lays-out new/changed content.
    crate::incremental::mark_subtree_dirty(&mut root);
    crate::incremental::graft_geometry(&mut root, prev);
    let init_pcb = Rect::new(0.0, 0.0, viewport.width, viewport.height);
    if defer_clear {
        lay_out_incremental_begin(
            &mut root, 0.0, 0.0, viewport.width, Some(viewport.height), Some(measurer), viewport, init_pcb, hp,
        );
    } else {
        lay_out_incremental(
            &mut root, 0.0, 0.0, viewport.width, Some(viewport.height), Some(measurer), viewport, init_pcb, hp,
        );
    }
    (root, counters)
}

/// Incremental re-layout for JS DOM mutations (ADR-016 M4).
///
/// Functionally equivalent to [`layout_measured_hyp`] but avoids re-computing
/// geometry for subtrees whose [`crate::style::ComputedStyle`] did not change:
/// the cascade runs in full (same as [`layout_measured_hyp`]), then
/// [`crate::incremental::graft_geometry`] copies laid-out rects from `prev` for
/// unchanged subtrees (marking them [`crate::incremental::DirtyBits::CLEAN`]),
/// and only dirty subtrees are re-laid-out by [`lay_out_incremental`]. All
/// post-layout passes (container queries, anchor positioning, `::first-line`
/// split) run afterwards, matching [`layout_measured_hyp`] semantics exactly.
///
/// Typical speedup: ~10× on a single-node class toggle on a large page (the
/// unchanged siblings are translated in O(k), not re-laid-out). For mutations
/// where every node's style changes (e.g. a viewport-wide media query flip) the
/// overhead of `graft_geometry` is small compared to the full geometry pass.
///
/// `prev` must be a tree produced by an earlier [`layout_measured_hyp`] or
/// `layout_mutation_incremental` call on a compatible DOM (same stable node ids).
/// When `prev` is unavailable (first load) call [`layout_measured_hyp`] instead.
#[allow(clippy::too_many_arguments)]
pub fn layout_mutation_incremental(
    doc: &Document,
    sheet: &Stylesheet,
    viewport: Size,
    measurer: &dyn TextMeasurer,
    hp: &dyn HyphenationProvider,
    dark_mode: bool,
    prev: &LayoutBox,
) -> LayoutBox {
    layout_mutation_incremental_with_counters(doc, sheet, viewport, measurer, hp, dark_mode, prev).0
}

/// Like [`layout_mutation_incremental`], but also returns the [`CounterMap`]
/// the full cascade pass produced (BUG-935 S13).
///
/// [`layout_mutation_incremental`] already runs a full cascade internally
/// (via [`layout_streaming_incremental_with_counters`]) — this variant just
/// stops throwing the result away. A caller that persists
/// `counters.into_styles()` as the next cycle's
/// [`crate::counters::RestyleDelta::prev_styles`] turns what would otherwise
/// be a dead end into a seed for [`layout_mutation_incremental_restyle`]'s
/// cascade-skip fast path on the *following* cycle — see BUG-935's bug file,
/// S12: without this, that fast path's precondition
/// (`page_prev_cascade_styles` being `Some`) was never met by any producer
/// reachable from a continuous rAF+DOM-mutation loop, so it was structurally
/// unreachable regardless of call order.
#[allow(clippy::too_many_arguments)]
pub fn layout_mutation_incremental_with_counters(
    doc: &Document,
    sheet: &Stylesheet,
    viewport: Size,
    measurer: &dyn TextMeasurer,
    hp: &dyn HyphenationProvider,
    dark_mode: bool,
    prev: &LayoutBox,
) -> (LayoutBox, CounterMap) {
    // Full cascade + graft: unchanged-style subtrees become CLEAN. The clear is
    // deferred so `apply_container_styles` runs while the dirty bits still say
    // which subtrees this pass actually changed — its size-container child
    // re-layout then translates clean subtrees instead of re-laying them all.
    let (mut root, mut counters) = streaming_incremental_inner(
        doc, sheet, viewport, measurer, hp, dark_mode, prev, true, None,
    );
    // Post-layout passes — same set as layout_measured_hyp, same order.
    apply_first_line_pseudo_styles(&mut root, doc, sheet, viewport, dark_mode);
    apply_container_styles(&mut root, doc, sheet, viewport, Some(measurer), hp, dark_mode, &mut counters);
    lay_out_incremental_finish(&mut root);
    apply_anchor_positions(&mut root, doc, &mut counters, viewport);
    split_first_line_boxes(&mut root);
    (root, counters)
}

/// PERF-FONT-RELAYOUT: полный геометрический проход с каскадом, перенесённым
/// целиком из `prev_styles` — для relayout'ов, где от прохода, породившего
/// базис, могут отличаться **только метрики текста** (приход web-font —
/// канонический случай). DOM, лист, viewport и media-state доказуемо те же
/// (гейт `RelayoutBasisSig::same_except_fonts` на стороне shell), поэтому
/// каждый `ComputedStyle` идентичен и пересчитывать нужно лишь
/// `build_box` + `lay_out` + post-passes под новым измерителем.
///
/// В отличие от [`layout_streaming_incremental_delta`] геометрия **не**
/// graft'ится: метрики меняют позицию каждого глифа, все боксы остаются
/// dirty и lay_out проходит целиком — экономия вся в пропущенном каскаде
/// (~60-70% стоимости прохода на больших DOM).
#[allow(clippy::too_many_arguments)]
pub fn layout_metrics_relayout(
    doc: &Document,
    sheet: &Stylesheet,
    viewport: Size,
    measurer: &dyn TextMeasurer,
    hp: &dyn HyphenationProvider,
    dark_mode: bool,
    prev_styles: crate::counters::CascadeStyles,
) -> (LayoutBox, CounterMap) {
    let _prof = lumen_core::profile::scope("layout_metrics_relayout");
    crate::content_visibility::reset_cv_skipped();
    let root_style = ComputedStyle::root();
    let flat = build_flat_tree(doc);
    crate::style::set_shadow_sheets(build_shadow_sheets(doc));
    super::shape_resolve::install_shape_images(doc);
    // Пустая дельта: ни один узел не recompute'ится — walk только
    // пересобирает счётчики/цитаты (они последовательное состояние, их
    // нельзя переносить из прошлого прохода вслепую).
    let delta = crate::counters::RestyleDelta {
        prev_styles,
        dirty_roots: std::collections::HashSet::new(),
        shallow_roots: std::collections::HashSet::new(),
        point_roots: std::collections::HashSet::new(),
        content_dirty: crate::counters::ContentDirty::Nothing,
        invalidation: None, attr_changed: None,
    };
    crate::counters::set_incremental_restyle(true);
    let mut counters =
        crate::counters::incremental_precompute_counters(doc, sheet, viewport, &flat, dark_mode, delta);
    crate::counters::set_incremental_restyle(false);
    // PERF-PSEUDO-PRE: pseudo probes below resolve the workers' match records.
    let _pseudo_cache_scope = crate::counters::install_pseudo_cache(counters.pseudo_cache_arc());
    let registry = build_counter_style_registry(sheet);
    let mut root = build_box(doc, sheet, doc.root(), &root_style, viewport, &flat, &counters, &registry, dark_mode, None);
    apply_font_size_adjust(&mut root, measurer);
    resolve_used_line_height(&mut root, measurer);
    crate::incremental::mark_subtree_dirty(&mut root);
    let init_pcb = Rect::new(0.0, 0.0, viewport.width, viewport.height);
    lay_out_incremental(
        &mut root, 0.0, 0.0, viewport.width, Some(viewport.height), Some(measurer), viewport, init_pcb, hp,
    );
    // Post-layout passes — тот же набор и порядок, что у
    // `layout_mutation_incremental_with_counters`.
    apply_first_line_pseudo_styles(&mut root, doc, sheet, viewport, dark_mode);
    apply_container_styles(&mut root, doc, sheet, viewport, Some(measurer), hp, dark_mode, &mut counters);
    lay_out_incremental_finish(&mut root);
    apply_anchor_positions(&mut root, doc, &mut counters, viewport);
    split_first_line_boxes(&mut root);
    (root, counters)
}

/// BUG-341 S5: incremental re-layout for a pure interactive-state transition
/// (`:hover`/`:focus`/`:active`), combining the S3 incremental cascade with
/// [`layout_mutation_incremental`]'s existing geometry-graft reuse.
///
/// Like [`layout_mutation_incremental`], but the cascade itself only
/// re-derives `delta.dirty_roots` and their subtrees
/// ([`crate::counters::incremental_precompute_counters`]) instead of every
/// node — the dominant cost S1's profiling found (brief §1,
/// `precompute_counters` at 53% of the cycle). BUG-341 S15: box-build is
/// skipped too when [`set_incremental_box_build`] is on — whole `LayoutBox`
/// subtrees are cloned from `prev` wherever [`CounterMap::clean_subtrees`]
/// licenses it ([`incremental_build_box`]) — and [`crate::incremental::
/// graft_geometry`] then reuses the layout geometry the same way it already
/// did. With the flag off this builds fresh boxes with the plain `build_box`,
/// exactly like [`layout_streaming_incremental`] does.
///
/// `delta.prev_styles` must be the [`CounterMap::styles`] this same document
/// produced on the previous cycle (this function's own returned `CounterMap`,
/// or [`layout_measured_hyp_with_counters`] for the first cycle). The caller
/// is responsible for only using this entry point when nothing besides
/// interactive state changed since `prev` — `delta.dom_content_stable` must be
/// `true` (a DOM/attribute mutation can change content `build_box` reads,
/// e.g. text or attribute values, in ways a style-only comparison does not
/// catch) and `delta.dirty_roots` should come from
/// [`crate::style::restyle_root_set_for_state_change`]. See
/// [`crate::counters::RestyleDelta`]'s own doc comment for the full
/// correctness precondition.
///
/// BUG-341 S19: `prev` is taken **by value** — this pass moves the reusable
/// subtrees out of it into the tree it returns rather than copying them, so the
/// previous tree does not survive the call. Callers persist the *returned* tree
/// as the next cycle's `prev`; one that also needs the old tree afterwards must
/// clone it before handing it over.
///
/// Returns the fresh `CounterMap` alongside the tree so the caller can carry
/// its `styles()` forward as the next cycle's `prev_styles`.
#[allow(clippy::too_many_arguments)]
pub fn layout_mutation_incremental_restyle(
    doc: &Document,
    sheet: &Stylesheet,
    viewport: Size,
    measurer: &dyn TextMeasurer,
    hp: &dyn HyphenationProvider,
    dark_mode: bool,
    mut prev: LayoutBox,
    delta: crate::counters::RestyleDelta<'_>,
) -> (LayoutBox, CounterMap) {
    // Stage scopes deliberately reuse `layout_measured_hyp_with_counters`'
    // names so `LUMEN_PROFILE_TREE=1` yields a directly comparable split of
    // the *incremental* path — BUG-341 §1's profile only ever described the
    // full pass, and every slice since S3 has been reasoning from it.
    let _prof = lumen_core::profile::scope("layout_mutation_incremental_restyle");
    crate::content_visibility::reset_cv_skipped();
    let root_style = ComputedStyle::root();
    let flat = {
        let _prof = lumen_core::profile::scope("build_flat_tree");
        build_flat_tree(doc)
    };
    {
        // BUG-341 S26: scoped because it was per-pass whole-document work that the delta cannot
        // shrink (it asked `is_shadow_host` of every node) and so invisible to every stage profile
        // this track had taken. PERF-16 срез 5: it now walks the host map, so the cost is the
        // number of shadow hosts.
        let _prof = lumen_core::profile::scope("build_shadow_sheets");
        crate::style::set_shadow_sheets(build_shadow_sheets(doc));
        super::shape_resolve::install_shape_images(doc);
    }
    // BUG-935 срез 78: the flush's scope — what the JS-visible caches treat as changed — is taken
    // before the delta is consumed; the ids the build releases from it are read off `prev` below.
    let released_scope: lumen_core::id_hash::IdSet<lumen_dom::NodeId> =
        delta.dirty_roots.iter().chain(delta.shallow_roots.iter()).copied().collect();
    let mut counters = {
        let _prof = lumen_core::profile::scope("precompute_counters");
        crate::counters::incremental_precompute_counters(doc, sheet, viewport, &flat, dark_mode, delta)
    };
    // PERF-PSEUDO-PRE: pseudo probes below resolve the workers' match records.
    let _pseudo_cache_scope = crate::counters::install_pseudo_cache(counters.pseudo_cache_arc());
    if verify_incremental_cascade() {
        // BUG-935 срез 92: `LUMEN_VERIFY_INCR_CASCADE=1` — самопроверка живого прогона. Каскад с нуля
        // против того, что оставила инкрементальная дельта: расхождение = устаревший стиль на странице.
        let full = precompute_counters(doc, sheet, viewport, &flat, dark_mode);
        let stale: Vec<lumen_dom::NodeId> = full
            .styles()
            .iter()
            // `!=` alone also fires on a style that holds a NaN (never equal to itself); the dump tells those apart.
            .filter(|(id, style)| {
                counters.styles().get(id).is_none_or(|got| got != *style && format!("{got:?}") != format!("{style:?}"))
            })
            .map(|(id, _)| *id)
            .collect();
        let extra = counters.styles().keys().filter(|id| !full.styles().contains_key(id)).count();
        if stale.is_empty() && extra == 0 {
            eprintln!("[verify] incr cascade: {} styles, equal to a full cascade", full.styles().len());
        } else {
            let sample: Vec<String> = stale
                .iter()
                .take(8)
                .map(|&id| format!("{}#{}", doc.get(id).element_name().map_or("?".to_string(), |q| q.local.to_string()), id.raw()))
                .collect();
            eprintln!(
                "[verify] incr cascade: РАСХОЖДЕНИЕ — {} of {} styles differ, {extra} extra; first: {sample:?}",
                stale.len(),
                full.styles().len()
            );
            for &id in stale.iter().take(2) {
                if let (Some(want), Some(got)) = (full.styles().get(&id), counters.styles().get(&id)) {
                    let (want, got) = (format!("{want:#?}"), format!("{got:#?}"));
                    let diff: Vec<String> = want
                        .lines()
                        .zip(got.lines())
                        .filter(|(w, g)| w != g)
                        .take(6)
                        .map(|(w, g)| format!("full `{}` / incr `{}`", w.trim(), g.trim()))
                        .collect();
                    eprintln!("[verify]   #{} differs in: {diff:?}", id.raw());
                }
            }
        }
    }
    let registry = {
        // BUG-341 S26: likewise per-pass, sheet-wide and delta-independent.
        let _prof = lumen_core::profile::scope("counter_style_registry");
        build_counter_style_registry(sheet)
    };
    let mut root = {
        let _prof = lumen_core::profile::scope("build_box");
        // BUG-341 S15: reuse whole `LayoutBox` subtrees from `prev` wherever
        // `CounterMap::clean_subtrees` licenses it (the S4 mechanism), instead
        // of rebuilding a tree that `graft_geometry` is about to graft straight
        // back onto the previous geometry. S4's own measurement rejected this
        // because `index_by_node`'s whole-prev-tree hash outweighed the ~8%
        // `build_box` share it saved; both halves of that trade have since
        // moved — `build_box` is now ~60% of the incremental cycle (S14's
        // profile) and, after S13/S14, the dirty set on a chrome interaction is
        // empty, so `clean_subtrees` licenses nearly the whole tree.
        // BUG-341 S19: this is where `prev` is consumed — the reusable subtrees
        // are moved into the tree being built, not copied out of it.
        if incremental_box_build_enabled() {
            let (built, unplaced) = super::build::incremental_build_box_unplaced(
                doc, sheet, doc.root(), &root_style, viewport, &flat, &counters, &registry, dark_mode, &mut prev,
            );
            let _prof = lumen_core::profile::scope("released_ids");
            counters.set_released(crate::incremental::released_ids(&prev, &unplaced, &released_scope));
            built
        } else {
            counters.set_released(crate::incremental::released_ids(&prev, &[], &released_scope));
            build_box(doc, sheet, doc.root(), &root_style, viewport, &flat, &counters, &registry, dark_mode, None)
        }
    };
    {
        // BUG-341 S26: two whole-tree walks between the build and graft stages,
        // both previously unscoped.
        let _prof = lumen_core::profile::scope("post_build_tree_walks");
        apply_font_size_adjust(&mut root, measurer);
        // FONTLOAD-14 (BUG-467): see `layout_measured_hyp` / `layout_streaming_incremental`.
        resolve_used_line_height(&mut root, measurer);
    }
    {
        let _prof = lumen_core::profile::scope("graft_geometry");
        // Every freshly-built box needs layout; graft clears the bit on reusable
        // subtrees so the incremental pass only re-lays-out new/changed content.
        crate::incremental::mark_subtree_dirty(&mut root);
        // BUG-341 S13: `prev` is a laid-out tree, so its styles carry the used
        // values `lay_out` wrote back into them; `delta.prev_styles` is the
        // unpolluted cascade those boxes were built from, and lets the graft
        // tell "the author's style changed" from "layout wrote its own output
        // here last cycle". Without it, 81 of the chrome document's 318 boxes
        // were rejected on style every single hover flip — every one of them
        // differing only in those used-value fields — plus 41 ancestors
        // dragged along by the reject propagation.
        // BUG-341 S19: `prev` is a husked tree by now — the reusable subtrees
        // are in `root`, and every position they came from carries
        // `DirtyBits::MOVED_OUT`. The graft skips those on the S18 claim before
        // it ever looks at the husk, and rejects any it reaches without one.
        // BUG-341 S24: the delta's cache was moved into `counters` and rewritten
        // in place, so the "what was `prev` built from" view now comes from
        // there — live entries for everything this pass reused, displaced ones
        // for everything it recomputed.
        crate::incremental::graft_geometry_with_cascade(&mut root, &prev, Some(counters.prev_cascade()));
    }
    let init_pcb = Rect::new(0.0, 0.0, viewport.width, viewport.height);
    {
        let _prof = lumen_core::profile::scope("lay_out");
        // Dirty bits stay set through `apply_container_styles`: its size-container
        // child re-layout translates clean subtrees (INCREMENTAL_LAYOUT_MODE is
        // still on) instead of re-laying out every container descendant.
        lay_out_incremental_begin(
            &mut root, 0.0, 0.0, viewport.width, Some(viewport.height), Some(measurer), viewport, init_pcb, hp,
        );
    }
    {
        let _prof = lumen_core::profile::scope("post_layout_passes");
        // Post-layout passes — same set as layout_measured_hyp/layout_mutation_incremental, same order.
        apply_first_line_pseudo_styles(&mut root, doc, sheet, viewport, dark_mode);
        apply_container_styles(&mut root, doc, sheet, viewport, Some(measurer), hp, dark_mode, &mut counters);
        lay_out_incremental_finish(&mut root);
        apply_anchor_positions(&mut root, doc, &mut counters, viewport);
        split_first_line_boxes(&mut root);
    }
    (root, counters)
}

/// CSS Fonts L5 §4 — used `font-size` after applying `font-size-adjust`.
///
/// The aspect value of the rendered font is `x_height_px(size) / size`. To make
/// the text's x-height equal `adjust × size`, the size is scaled by
/// `adjust / aspect`. `None` (initial) and `Auto` (use the first available
/// font's own aspect — a no-op for a single font) leave the size unchanged.
pub(crate) fn font_size_adjust_used(style: &ComputedStyle, m: &dyn TextMeasurer) -> f32 {
    use crate::style::FontSizeAdjust;
    let size = style.font_size;
    match style.font_size_adjust {
        FontSizeAdjust::None | FontSizeAdjust::Auto => size,
        FontSizeAdjust::Value(z) => {
            let xh = m.x_height_px(size);
            if size > 0.0 && xh > 0.0 {
                let aspect = xh / size;
                size * z / aspect
            } else {
                size
            }
        }
    }
}

/// Apply `font-size-adjust` to a single style in place (CSS Fonts L5 §4).
///
/// Mutates `font_size` to the x-height-normalised used size. Because an absolute
/// `line-height` (`<length>`/`<percentage>`/`em`/`rem`) computes to a fixed line
/// box that must NOT rescale with the used font-size, the ratio-encoded
/// `line_height` is corrected inversely so the absolute line box stays constant
/// (CSS2 §10.8.1). Relative line-heights (`normal`/`<number>`) keep their ratio
/// and scale with the new size, as the spec requires.
fn apply_font_size_adjust_to_style(style: &mut ComputedStyle, m: &dyn TextMeasurer) {
    use crate::style::FontSizeAdjust;
    if matches!(style.font_size_adjust, FontSizeAdjust::None) {
        return;
    }
    let old_size = style.font_size;
    let new_size = font_size_adjust_used(style, m);
    style.font_size = new_size;
    if !style.line_height_is_relative && new_size > 0.0 {
        style.line_height = style.line_height * old_size / new_size;
    }
}

/// GAP-CSSANIM срез 9: post-build pass overriding `style.height` on every box
/// with an active animated height (installed by
/// [`crate::style::set_animated_heights`]), run after `build_box` and before
/// `lay_out` — the same insertion point [`apply_font_size_adjust`] uses, for
/// the same reason: mutating the style here, once, before layout resolves
/// sizes, makes `lay_out` size the box itself off the animated value, which
/// then flows into `rect`/`content_rect` like any other height.
///
/// The `Arc::make_mut` reach only happens for boxes actually named by the
/// (typically tiny — the animation set of one frame) override map; every
/// other box on the page keeps sharing its cascade-cached style unchanged.
fn apply_animated_heights(b: &mut LayoutBox) {
    if let Some(h) = crate::style::animated_height_for(b.node) {
        Arc::make_mut(&mut b.style).height = Some(h);
    }
    for child in &mut b.children {
        apply_animated_heights(child);
    }
}

/// CSS Fonts L5 §4 — post-build pass rewriting `font_size` wherever
/// `font-size-adjust` is a number, using the measurer's real x-height.
///
/// Runs after `build_box` and before `lay_out`: mutating `style.font_size` here
/// makes both inline measurement and the display list (which reads
/// `frag.style.font_size`) pick up the scaled size from a single source. Inline
/// text segments carry their own cloned style, so they are adjusted too.
pub(crate) fn apply_font_size_adjust(b: &mut LayoutBox, m: &dyn TextMeasurer) {
    // BUG-935 срез 76: a subtree moved out of `prev` (`REUSED_SUBTREE` on its root) went
    // through this pass last cycle — descending again would not only re-walk every box
    // of it but apply `font-size-adjust` a second time to an already adjusted size.
    if b.dirty.contains(crate::incremental::DirtyBits::REUSED_SUBTREE) {
        return;
    }
    // BUG-341 S12: the `None` test lives here rather than only inside
    // `apply_font_size_adjust_to_style`, because reaching for `Arc::make_mut`
    // on a style shared with the cascade cache would deep-copy it — on every
    // box of the document, for a property almost no box sets.
    if !matches!(b.style.font_size_adjust, crate::style::FontSizeAdjust::None) {
        apply_font_size_adjust_to_style(Arc::make_mut(&mut b.style), m);
    }
    if let BoxKind::InlineRun { segments, .. } = &mut b.kind {
        for seg in segments.iter_mut() {
            if !matches!(seg.style.font_size_adjust, crate::style::FontSizeAdjust::None) {
                apply_font_size_adjust_to_style(Arc::make_mut(&mut seg.style), m);
            }
        }
    }
    for child in &mut b.children {
        apply_font_size_adjust(child, m);
    }
}

/// CSS2 §10.8.1 — used line-height in px for `style`. Single choke point for
/// what was previously the `font_size * line_height` computation duplicated
/// across ~10 call sites (`layout_dispatch.rs`, `pseudo_text.rs`,
/// `selection.rs`, `text_iter.rs`, `lib.rs`, `vertical.rs`, paint's
/// `text_run.rs`/`hit_test.rs`, shell's `forms.rs`) — all of them now read
/// [`LayoutBox::used_line_height`], written once per layout pass by
/// [`resolve_used_line_height`].
///
/// FONTLOAD-14 (BUG-467) built this choke point to let `line-height: normal`
/// resolve against real font metrics instead of the flat `1.2`
/// approximation, but its first attempt (`ascent_px + descent_px`) regressed
/// TEST-02/04/18/21/56/83/150/151/155 against Edge and was reverted to the
/// flat multiplier. Root cause (found by FONTLOAD-14, fixed here): summing
/// `OwnedFontMetrics::ascent_px` + `descent_px` mixed two different
/// denominators — `ascent_px` normalises against `ascent_units +
/// descent_units`, `descent_px` against `units_per_em` — so for the bundled
/// Inter font that sum came out to `~1.04 × font_size` (well below `1.2`,
/// hence the regression), not the `~1.21 × font_size` a single consistent
/// `units_per_em` denominator gives. FONTLOAD-15 (BUG-467) adds
/// [`TextMeasurer::normal_line_height_px`] specifically to normalise all
/// three components (`ascent`/`descent`/`line-gap`) against `units_per_em`
/// uniformly, instead of reusing `ascent_px`/`descent_px`/`line_gap_px`
/// (kept unchanged — `BoxKind::InlineBlockRow`'s strut in this file's
/// `layout_dispatch` sibling depends on their current, IFC-1-validated
/// values for *relative* baseline alignment, which tolerates the mismatch
/// that an *absolute* line height does not).
///
/// FONTLOAD-14 also left an open hypothesis — that Edge/DirectWrite uses
/// `OS/2.usWinAscent`/`usWinDescent` rather than `sTypoAscender`/
/// `sTypoDescender` — as the more promising fix. `normal_line_height_px`
/// implements the OpenType-recommended selection (`fsSelection`'s
/// `USE_TYPO_METRICS` bit picks typo vs win metrics) for spec correctness
/// and for `@font-face` faces where the two differ, but this does **not**
/// move the needle for the deterministic pixel corpus specifically: bundled
/// Inter (the only face the corpus ever resolves to, `primary_metrics`
/// always `None`) sets `USE_TYPO_METRICS`, and its `win_ascent`/`win_descent`
/// happen to equal `typo_ascender`/`|typo_descender|` exactly — the
/// denominator fix above is what changes behaviour here, not the metric
/// source choice.
///
/// `<number>`/`<length>` values are unaffected either way — the ratio
/// already carries the used value (see `style::apply_line_height_value` and
/// `apply_font_size_adjust_to_style`'s inverse correction for absolute
/// line-heights).
pub(crate) fn used_line_height_px(style: &ComputedStyle, m: &dyn TextMeasurer) -> f32 {
    if style.line_height_is_normal {
        m.normal_line_height_px_with_families(style.font_size, &style.font_family)
    } else {
        style.font_size * style.line_height
    }
}

/// [`used_line_height_px`] the way a control sized in whole lines counts it
/// (HTML Rendering §15.5.4, a `<textarea>`'s `rows`). Under `normal` that is
/// the line box the IFC strut builds — ascent, descent and line gap each
/// rounded to whole pixels, as Blink does (BUG-782, FONTLOAD-10) — not the
/// raw sum: Consolas at 13.33px makes a 15px line in Chrome, its raw metrics
/// add up to 15.47.
pub(crate) fn line_box_height_px(style: &ComputedStyle, m: &dyn TextMeasurer) -> f32 {
    if !style.line_height_is_normal {
        return style.font_size * style.line_height;
    }
    let (fs, families) = (style.font_size, &style.font_family);
    m.ascent_px_with_families(fs, families).round()
        + m.descent_px_with_families(fs, families).round()
        + m.line_gap_px_with_families(fs, families).round()
}

/// Whole-tree pass writing [`LayoutBox::used_line_height`] from real font
/// metrics (FONTLOAD-14, BUG-467) — see [`used_line_height_px`]. Runs
/// alongside [`apply_font_size_adjust`] (same call sites, same ordering
/// requirement: after `build_box`/`apply_font_size_adjust` so it reads the
/// post-adjustment `font_size`, before `lay_out`/`graft_geometry` so every
/// box — reused or freshly laid out — already carries the resolved value).
///
/// Deliberately does NOT touch `b.style` (see `LayoutBox::used_line_height`'s
/// doc comment for why: `style` is `Arc`-shared with the cascade cache, and
/// `normal` is the default `line-height` — writing into it would force
/// `Arc::make_mut` to deep-copy nearly every box in the document).
pub(crate) fn resolve_used_line_height(b: &mut LayoutBox, m: &dyn TextMeasurer) {
    // BUG-935 срез 76: see `apply_font_size_adjust` — a reused subtree already carries the
    // line height resolved from the very style it still has.
    if b.dirty.contains(crate::incremental::DirtyBits::REUSED_SUBTREE) {
        return;
    }
    b.used_line_height = used_line_height_px(&b.style, m);
    for child in &mut b.children {
        resolve_used_line_height(child, m);
    }
}

/// Parse inline HTML from an `<iframe srcdoc="...">` attribute (HTML spec §4.8.5).
///
/// Returns the parsed `Document` ready for sub-document layout. The document
/// has no base URL — relative resource references inside `srcdoc` HTML are
/// interpreted as `about:blank`-relative (effectively unresolvable until
/// Phase 1 navigation wiring).
pub fn build_iframe_document(srcdoc: &str) -> Document {
    lumen_html_parser::parse(srcdoc)
}

/// CSS Backgrounds §3.11.1 — the canvas background color.
///
/// CSS Backgrounds L3 §2.11.2 — «The Canvas Background and the Root
/// Element»: if the root element (`<html>`) has no own background
/// (`background-color: transparent` AND `background-image: none`), the
/// **used value** for the canvas background is `<body>`'s background
/// instead. This covers legacy pages (`body { background: red }`), where
/// otherwise the color would paint only within body's own box and never
/// reach the viewport above/below it.
///
/// BUG-1103: this computes the propagated color **read-only**, straight off
/// `html`/`body`'s own unmutated `ComputedStyle` — it does not move
/// `background-color`/`background-image` between the two elements' styles
/// the way an earlier revision did. That mutation ran on the exact `Arc`
/// later serialized into the `computed_styles` cache
/// (`lib.rs::collect_computed_styles`), so it leaked into CSSOM on both
/// ends: `getComputedStyle(body)` lost a value it should still report, and
/// `getComputedStyle(documentElement)` gained one it never authored. Reading
/// here instead of mutating at build time means `body`'s own box keeps
/// painting its own background at its own rect exactly as before (correct:
/// a solid opaque color painted twice — once by this canvas clear, once by
/// body's own `FillRect` — is an idempotent overwrite, not a composite), and
/// CSSOM is never touched. Only two call sites read this, both AFTER the
/// box tree already has its final styles: `crates/shell/src/frames.rs` and
/// `.../window_event/redraw_requested.rs`.
///
/// The renderer clears the **entire** surface to the returned color so the
/// page background fills the viewport even when the root element's box is
/// shorter or narrower than the window — e.g. a fixed 1024×720 page in a
/// maximized window, where painting only the root box's rect would leave the
/// rest of the canvas the UA-default white.
///
/// Returns `None` (→ UA-default white clear) when neither element has a
/// fully opaque background color: a translucent background must composite
/// over the UA canvas, which the owning element's own background `FillRect`
/// already handles within its own rect — extending a translucent color's
/// canvas coverage beyond that rect is not implemented (deferred in
/// BUG-1103, narrow edge case: `<html>` box taller than `<body>`'s with no
/// own background of its own).
pub fn canvas_background_color(root: &LayoutBox) -> Option<crate::style::Color> {
    let html = root.children.iter().find(|c| is_element_box_kind(&c.kind))?;
    let html_has_bg =
        html.style.background_color.is_some() || !html.style.background_layers.is_empty();
    let source = if html_has_bg {
        html
    } else {
        let body = first_child_element_box(html, html.node)?;
        // CSS Containment: layout/paint/size/style containment on either the root or the
        // `<body>` stops the `<body>` background from reaching the canvas (BUG-1398).
        if blocks_background_propagation(html) || blocks_background_propagation(body) {
            return None;
        }
        body
    };
    let color = source.style.background_color?.to_color_opt()?;
    (color.a == 255).then_some(color)
}

/// `contain` values that cut the root-background propagation (CSS Containment L1/L2 §`contain`).
fn blocks_background_propagation(b: &LayoutBox) -> bool {
    let c = b.style.contain.0;
    c & (ContainFlags::SIZE.0 | ContainFlags::LAYOUT.0 | ContainFlags::PAINT.0 | ContainFlags::STYLE.0) != 0
}

/// Boxes an element can generate as its principal box — `html` / `body` may carry
/// `display: table` / `flow-root` besides plain `block` (BUG-1363).
fn is_element_box_kind(kind: &BoxKind) -> bool {
    matches!(kind, BoxKind::Block | BoxKind::FlowRoot | BoxKind::Table)
}

/// First child element box under `parent`, looking through the anonymous wrappers that
/// share `owner`'s node (CSS 2.1 §17.2.1 table wrappers under `display: table`).
fn first_child_element_box(parent: &LayoutBox, owner: NodeId) -> Option<&LayoutBox> {
    parent.children.iter().find_map(|child| {
        if child.node != owner {
            is_element_box_kind(&child.kind).then_some(child)
        } else {
            first_child_element_box(child, owner)
        }
    })
}

/// CSS Writing Modes L3 §8 (Principal Writing Mode): when `<html>` has a `<body>` child, the
/// `writing-mode`/`direction`/`text-orientation` of that body — not of the root — set the mode of
/// the root element and the initial containing block, whatever `<html>` itself declares
/// (WPT `wm-propagation-body-032…055`). `<body>` keeps its own value. Like the gutter pass this
/// runs only on the non-incremental entry points, and only touches `<html>`'s style `Arc` when
/// the values actually differ, so the common horizontal page keeps its shared pointer.
fn propagate_body_writing_mode(doc: &Document, root: &mut LayoutBox, viewport: Size) {
    let Some(html_idx) = root.children.iter().position(|c| is_html_element_named(doc, c.node, "html")) else {
        return;
    };
    let html_box = &mut root.children[html_idx];
    let principal = html_box
        .children
        .iter()
        .find(|c| is_html_element_named(doc, c.node, "body"))
        .map_or(&html_box.style, |body| &body.style);
    let (wm, dir, orient) = (principal.writing_mode, principal.direction, principal.text_orientation);
    let set = |s: &mut ComputedStyle| {
        s.writing_mode = wm;
        s.direction = dir;
        s.text_orientation = orient;
    };
    let hs = &html_box.style;
    if hs.writing_mode != wm || hs.direction != dir || hs.text_orientation != orient {
        set(Arc::make_mut(&mut html_box.style));
    }
    if wm != crate::style::WritingMode::HorizontalTb {
        // The document box stands for the ICB: in the principal mode it is a same-mode parent of
        // `<html>` (not an orthogonal flow) and, being the viewport, has a definite block size.
        let rs = Arc::make_mut(&mut root.style);
        set(rs);
        rs.width = Some(Length::Px(viewport.width));
    }
}

/// CSS Overflow L4 §"scrollbar-gutter propagation" — `scrollbar-gutter` on the
/// root element (`:root`, i.e. `<html>`) reserves its gutter against the
/// **viewport**, unlike the same property on any other element
/// (`scrollbar_gutter_inline`/`_block`, which reserve space between a box and
/// its own children). Concretely: `document.documentElement.offsetWidth` must
/// come out narrower than `window.innerWidth` by the gutter unit, while
/// `<body>` (and everything under it) keeps exactly `<html>`'s own
/// `offsetWidth` — no *second*, interior reservation between `<html>` and
/// `<body>` the way a plain scrolling element would apply to its children.
/// Only `:root`'s own declared value counts: a `scrollbar-gutter` on `<body>`
/// (or deeper) must NOT propagate to the viewport (WPT
/// `scrollbar-gutter-propagation-006.html`), so this only ever reads the
/// `<html>` box's own style.
///
/// Because the initial value of `overflow` is `visible` and the CSS Overflow
/// spec's UA note has `visible` on the root propagate to the viewport as
/// `auto` (a page is always scrollable regardless), eligibility here maps
/// `Visible` to `Auto` on a scratch copy of `<html>`'s style before deferring
/// to the same `scrollbar_gutter_inline`/`_block` eligibility gate every other
/// element uses — unlike a plain element, `:root` does not need an explicit
/// `overflow: auto/scroll/hidden` to reserve its gutter (WPT
/// `-propagation-001`/`-002` declare no `overflow` at all).
///
/// Returns `(inline_reserve, inline_start_shift, block_reserve,
/// block_start_shift)` — CSS px to subtract from the top-level `lay_out`
/// call's available width/height and to add to its start `x`/`y`, mirroring
/// exactly what `content_x`/`content_width`/`children_available_height` do
/// for any other scrolling element. As a side effect, `<html>`'s own
/// `scrollbar_gutter` is reset to `Auto` whenever a non-zero reservation is
/// returned, so the normal per-element machinery does not reserve the *same*
/// gutter a second time, between `<html>` and `<body>`.
///
/// Deliberately wired only into the non-incremental entry points ([`layout`],
/// [`layout_measured_hyp_with_counters`]) — every navigation goes through one
/// of these for its first layout pass. The incremental restyle/mutation paths
/// ([`layout_streaming_incremental`], [`layout_mutation_incremental_restyle`])
/// are left untouched: `Arc::make_mut`-ing `<html>`'s style here would give it
/// a fresh `Arc` on every call regardless of whether the author's declaration
/// changed, which risks defeating the cascade-cache/graft style-pointer reuse
/// BUG-341's incremental machinery depends on for *any* page with a
/// `scrollbar-gutter` on `:root` — a perf regression out of proportion to
/// this fix, and untested by any of these WPT files (all one-shot `test()`,
/// not `async_test` mutating `:root` after load).
fn propagate_viewport_scrollbar_gutter(doc: &Document, root: &mut LayoutBox) -> (f32, f32, f32, f32) {
    let Some(html_idx) = root.children.iter().position(|c| is_html_element_named(doc, c.node, "html")) else {
        return (0.0, 0.0, 0.0, 0.0);
    };
    let html_box = &mut root.children[html_idx];
    if matches!(html_box.style.scrollbar_gutter, ScrollbarGutter::Auto) {
        return (0.0, 0.0, 0.0, 0.0);
    }
    let mut viewport_style = (*html_box.style).clone();
    if viewport_style.overflow_x == Overflow::Visible {
        viewport_style.overflow_x = Overflow::Auto;
    }
    if viewport_style.overflow_y == Overflow::Visible {
        viewport_style.overflow_y = Overflow::Auto;
    }
    let w_reserve = scrollbar_gutter_inline(&viewport_style);
    let x_shift = scrollbar_gutter_inline_start(&viewport_style);
    let h_reserve = scrollbar_gutter_block(&viewport_style);
    let y_shift = scrollbar_gutter_block_start(&viewport_style);
    if w_reserve > 0.0 || h_reserve > 0.0 {
        Arc::make_mut(&mut html_box.style).scrollbar_gutter = ScrollbarGutter::Auto;
    }
    (w_reserve, x_shift, h_reserve, y_shift)
}

fn is_html_element_named(doc: &Document, id: NodeId, want: &str) -> bool {
    matches!(
        doc.get(id).element_name(),
        Some(q) if q.local.eq_ignore_ascii_case(want)
    )
}

/// Является ли DOM-узел inline-контентом (non-whitespace текст или inline-элемент).
///
/// True for Unicode control characters (Cc: C0, DEL, C1) that browsers render as
/// invisible zero-advance — EXCEPT tab/LF/CR, which carry white-space semantics
/// (CSS Text L3 §4.1). Such characters are stripped at the inline-item level so a
/// stray control byte never produces a visible line box (BUG-120: Edge renders
/// U+0001 invisible, Lumen drew a 19.2px text line shifting content below).
pub(crate) fn is_invisible_control(c: char) -> bool {
    c.is_control() && c != '\t' && c != '\n' && c != '\r'
}

/// CSS Text L3 §3: whitespace the `white-space` property is allowed to collapse
/// or convert. U+00A0 (NBSP) is Unicode `White_Space=Yes` and so passes
/// `char::is_whitespace()`, but CSS never collapses it regardless of `white-space`
/// value — a text node made of nothing but NBSP is not "whitespace-only" content
/// (BUG-791 срез 7: a flex container's `Дзен на<!-- -->&nbsp;<span>…` lost the
/// NBSP anonymous item entirely, joining the words with no gap).
pub(crate) fn is_collapsible_whitespace(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\n' | '\r' | '\u{0c}')
}

/// A text node that generates no inline content under `white_space`: made only of
/// invisible controls and of white space the property collapses away (CSS 2.1
/// §9.2.2.1 — "white space content that would subsequently be collapsed away does
/// not generate any anonymous inline boxes"). `pre`/`pre-wrap`/`break-spaces` keep
/// every space and tab, `pre-line` keeps the newline; characters outside the
/// document white space (U+3000…, see [`is_collapsible_whitespace`]) are content
/// in every mode (BUG-1327).
pub(crate) fn is_discardable_text(s: &str, white_space: crate::WhiteSpace) -> bool {
    s.chars().all(|c| {
        is_invisible_control(c)
            || (is_collapsible_whitespace(c)
                && !white_space.preserves_whitespace()
                && !(c == '\n' && white_space.preserves_newlines()))
    })
}

/// Word separators for line breaking: Unicode white space except the
/// no-break spaces U+00A0, U+202F, U+2007 (UAX #14 class GL), which are not CSS
/// document white space (CSS Text L3 §4.1.1) and must stay inside the word
/// (BUG-1323). The other Unicode spaces (U+1680, U+2000…200A, U+205F, IDEOGRAPHIC
/// SPACE U+3000) are not document white space either: each keeps its own width
/// and is never folded into U+0020 (BUG-1462). As UAX #14 class BA they stay break
/// opportunities, which `line_break::break_opportunities` finds inside the word.
pub(crate) fn is_wrap_whitespace(c: char) -> bool {
    c.is_whitespace()
        && !matches!(c, '\u{a0}' | '\u{1680}' | '\u{2000}'..='\u{200a}' | '\u{202f}' | '\u{205f}' | '\u{3000}')
}

/// `str::split_whitespace` over [`is_wrap_whitespace`].
pub(crate) fn split_css_whitespace(s: &str) -> impl Iterator<Item = &str> {
    s.split(is_wrap_whitespace).filter(|w| !w.is_empty())
}

/// Removes invisible control characters (see [`is_invisible_control`]) from `s`.
/// Borrows the input unchanged when no such characters are present (common case).
pub(crate) fn strip_invisible_controls(s: &str) -> std::borrow::Cow<'_, str> {
    if s.contains(is_invisible_control) {
        std::borrow::Cow::Owned(s.chars().filter(|&c| !is_invisible_control(c)).collect())
    } else {
        std::borrow::Cow::Borrowed(s)
    }
}


/// BUG-935 срез 92: `LUMEN_VERIFY_INCR_CASCADE=1` — после каждого инкрементального каскада пересчитать
/// его с нуля и напечатать (`[verify] incr cascade: …`), совпали ли стили. Стоит полного каскада на флаш:
/// только для проверки живой страницы, не для замеров времени. Читается один раз на процесс.
fn verify_incremental_cascade() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("LUMEN_VERIFY_INCR_CASCADE").is_some_and(|v| v != "0"))
}
