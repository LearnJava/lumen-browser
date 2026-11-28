use super::*;

/// GAP-RUBYBOX — builds the `BoxKind::Ruby` box for a `<ruby>` element:
/// partitions its DOM children into ruby segments and wraps every base /
/// annotation group in its own anonymous `Block` box via
/// [`build_ruby_group_box`], so `layout_dispatch`'s `Ruby` arm can lay each
/// one out with ordinary block-flow recursion before handing the resulting
/// (sized) `LayoutBox`es to [`crate::ruby::lay_out_ruby_segments`].
///
/// Segmentation (CSS Ruby L1 §2.2, GAP-RUBYBOX-2): children are walked in
/// DOM order. Base content accumulates into the current segment's bases —
/// each `<rb>` is one base, each run of other (loose) content another. An
/// annotation run follows: consecutive bare `<rt>`s form one annotation level
/// (anonymous container, `ruby-position` of the `<ruby>`), each `<rtc>` its
/// own level (`ruby-position` of the `<rtc>`; its `<rt>` children are the
/// annotations, a run of loose content inside it one more). Base content
/// after an annotation run starts a new segment, so trailing unannotated base
/// text gets its own column. `<rp>` fallback-parenthesis content is dropped
/// (CSS Ruby L1 §4.3 — only meant for UAs without ruby support), as are
/// whitespace-only text nodes between the pieces.
#[allow(clippy::too_many_arguments)]
fn build_ruby_box(
    doc: &Document,
    sheet: &Stylesheet,
    id: NodeId,
    style: &Arc<ComputedStyle>,
    viewport: Size,
    flat: &FlatTree,
    counters: &CounterMap,
    registry: &CounterStyleRegistry,
    dark_mode: bool,
    prev_index: Option<&crate::incremental::ReuseIndex>,
) -> LayoutBox {
    let group = |owner: NodeId, nodes: &[NodeId], parent: &Arc<ComputedStyle>| {
        build_ruby_group_box(
            doc, sheet, owner, nodes, parent, viewport, flat, counters, registry, dark_mode,
            prev_index,
        )
    };
    // An `<rt>` gets the same shrink-to-fit wrapper as a base group: built
    // as its own element box it was a block stretched to the whole line
    // (1008px for `ān`), so neighbouring rubies' annotations overlapped (WPT
    // `css-ruby/ruby-overhang-no-overlap.html`).
    let annotation = |node: NodeId, parent: &Arc<ComputedStyle>| group(node, &[node], parent);
    // CSS Ruby L1 §2.1: a floated or absolutely positioned `<rt>` is
    // blockified and stops being ruby text — it stays in the base level
    // (WPT `css-ruby/rt-display-blockified.html`).
    let is_annotation = |node: NodeId, parent: &ComputedStyle| {
        is_ruby_text_element(doc, node) && {
            let s = counters.style_arc(node).unwrap_or_else(|| {
                Arc::new(compute_style(doc, node, sheet, parent, viewport, dark_mode))
            });
            s.float_side == FloatSide::None
                && !matches!(s.position, Position::Absolute | Position::Fixed)
        }
    };
    let skipped = |node: NodeId| match &doc.get(node).data {
        NodeData::Comment(_) | NodeData::Doctype { .. } => true,
        NodeData::Text(t) => t.chars().all(is_wrap_whitespace),
        _ => is_ruby_parenthesis_element(doc, node),
    };

    let mut shape = crate::ruby::RubyShape::default();
    let mut children: Vec<LayoutBox> = Vec::new();
    let mut bases: Vec<LayoutBox> = Vec::new();
    let mut loose: Vec<NodeId> = Vec::new();
    let mut implicit: Vec<LayoutBox> = Vec::new();
    let mut levels: Vec<(crate::ruby::RubyPosition, Vec<LayoutBox>)> = Vec::new();

    let flush_loose = |loose: &mut Vec<NodeId>, bases: &mut Vec<LayoutBox>| {
        if !loose.is_empty() {
            bases.push(group(id, loose, style));
            loose.clear();
        }
    };
    let flush_implicit =
        |implicit: &mut Vec<LayoutBox>, levels: &mut Vec<(crate::ruby::RubyPosition, Vec<LayoutBox>)>| {
            if !implicit.is_empty() {
                levels.push((style.ruby_position, std::mem::take(implicit)));
            }
        };
    let finish_segment = |bases: &mut Vec<LayoutBox>,
                          levels: &mut Vec<(crate::ruby::RubyPosition, Vec<LayoutBox>)>,
                          shape: &mut crate::ruby::RubyShape,
                          children: &mut Vec<LayoutBox>| {
        if bases.is_empty() && levels.is_empty() {
            return;
        }
        shape.segments.push(crate::ruby::RubySegmentShape {
            bases: bases.len(),
            levels: levels
                .iter()
                .map(|(position, anns)| crate::ruby::RubyLevelShape {
                    annotations: anns.len(),
                    position: *position,
                })
                .collect(),
        });
        children.append(bases);
        for (_, anns) in levels.drain(..) {
            children.extend(anns);
        }
    };

    for &cid in flat.children_of(doc, id) {
        if skipped(cid) {
            continue;
        }
        if is_annotation(cid, style) {
            flush_loose(&mut loose, &mut bases);
            implicit.push(annotation(cid, style));
        } else if is_ruby_text_container_element(doc, cid) {
            flush_loose(&mut loose, &mut bases);
            flush_implicit(&mut implicit, &mut levels);
            let rtc_style = counters.style_arc(cid).unwrap_or_else(|| {
                Arc::new(compute_style(doc, cid, sheet, style, viewport, dark_mode))
            });
            let mut anns: Vec<LayoutBox> = Vec::new();
            let mut rtc_loose: Vec<NodeId> = Vec::new();
            for &rid in flat.children_of(doc, cid) {
                if skipped(rid) {
                    continue;
                }
                if is_annotation(rid, &rtc_style) {
                    if !rtc_loose.is_empty() {
                        anns.push(group(cid, &rtc_loose, &rtc_style));
                        rtc_loose.clear();
                    }
                    anns.push(annotation(rid, &rtc_style));
                } else {
                    rtc_loose.push(rid);
                }
            }
            if !rtc_loose.is_empty() {
                anns.push(group(cid, &rtc_loose, &rtc_style));
            }
            if !anns.is_empty() {
                levels.push((rtc_style.ruby_position, anns));
            }
        } else {
            if !implicit.is_empty() || !levels.is_empty() {
                flush_implicit(&mut implicit, &mut levels);
                finish_segment(&mut bases, &mut levels, &mut shape, &mut children);
            }
            if is_ruby_base_element(doc, cid) {
                flush_loose(&mut loose, &mut bases);
                bases.push(group(id, &[cid], style));
            } else {
                loose.push(cid);
            }
        }
    }
    flush_loose(&mut loose, &mut bases);
    flush_implicit(&mut implicit, &mut levels);
    finish_segment(&mut bases, &mut levels, &mut shape, &mut children);

    LayoutBox {
        anchor_scroll: None, cv_hidden: Vec::new(),
        node: id,
        rect: Rect::ZERO,
        used_padding: None, used_line_height: style.font_size * style.line_height,
        grid_baselines: None,
        fieldset_legend: None,
        table_caption_inset: [0.0; 2],
        clamp_clip: None,
        subgrid_tracks: None, used_grid_tracks: None,
        style: Arc::clone(style),
        kind: BoxKind::Ruby { shape: Box::new(shape) },
        children,
        col_span: 1,
        row_span: 1,
        svg_group_transform: None,
        scroll_x: 0.0,
        scroll_y: 0.0,
        dirty: Default::default(),
        origin: BoxOrigin { node: Some(id), role: BoxRole::Element },
    }
}

/// GAP-RUBYBOX — wraps an arbitrary run of `<ruby>`'s DOM children (a base
/// group, or an `<rt>`'s own children when called on those) in one anonymous
/// `Block` box, so `layout_dispatch`'s ordinary block-flow recursion can size
/// it before `lay_out_ruby` reads its `.rect`. A simplified version of the
/// main per-block children loop in `build_box_inner`: handles inline content
/// (text + inline elements, flattened into `InlineRun`s) and block-level
/// element children (built via ordinary recursion), but not float placement,
/// `::before`/`::after`, or BUG-728 nested-block-in-inline escapes — ruby
/// base/annotation content using those is rare enough that this project's
/// close-the-reachable-majority convention accepts the gap (documented in
/// the ROADMAP closure note).
#[allow(clippy::too_many_arguments)]
fn build_ruby_group_box(
    doc: &Document,
    sheet: &Stylesheet,
    owner_id: NodeId,
    group: &[NodeId],
    parent_style: &Arc<ComputedStyle>,
    viewport: Size,
    flat: &FlatTree,
    counters: &CounterMap,
    registry: &CounterStyleRegistry,
    dark_mode: bool,
    prev_index: Option<&crate::incremental::ReuseIndex>,
) -> LayoutBox {
    let mut children: Vec<LayoutBox> = Vec::new();
    let mut pending: Vec<InlineSegment> = Vec::new();
    let mut pending_escapes: Vec<InlineEscape> = Vec::new();
    let mut need_first_letter = false;
    for &cid in group {
        if matches!(&doc.get(cid).data, NodeData::Comment(_) | NodeData::Doctype { .. }) {
            continue;
        }
        if let NodeData::Text(s) = &doc.get(cid).data
            && is_discardable_text(s, parent_style.white_space)
        {
            continue;
        }
        if is_inline_content(doc, sheet, cid, parent_style, viewport, dark_mode, counters) {
            collect_inline_segments(
                doc, sheet, cid, parent_style, viewport, &mut pending, &mut pending_escapes, flat,
                counters, registry, &mut need_first_letter, dark_mode,
            );
        } else {
            if !pending.iter().all(InlineSegment::is_empty_inline_marker) {
                super::segment_break::collapse_segment_breaks(&mut pending);
                children.push(anon_inline_run(
                    owner_id, parent_style, std::mem::take(&mut pending), BoxRole::AnonymousInlineRun,
                ));
            }
            children.push(build_box_or_reuse(
                doc, sheet, cid, parent_style, viewport, flat, counters, registry, dark_mode,
                prev_index,
            ));
        }
    }
    if !pending.iter().all(InlineSegment::is_empty_inline_marker) {
        super::segment_break::collapse_segment_breaks(&mut pending);
        children.push(anon_inline_run(owner_id, parent_style, pending, BoxRole::AnonymousInlineRun));
    }
    let mut bstyle = anon_style(parent_style);
    // GAP-RUBYBOX: `display: inline-block` gives this anonymous wrapper
    // shrink-to-fit auto width (`layout_dispatch`'s pre-match width
    // computation special-cases `InlineBlock`) instead of stretching to the
    // full available inline size like a plain `Block` would — `lay_out_ruby`
    // needs each base/annotation group's REAL content width to center/stack
    // them correctly (`RubyAlign`), not the container's width.
    bstyle.display = Display::InlineBlock;
    LayoutBox {
        anchor_scroll: None, cv_hidden: Vec::new(),
        node: owner_id,
        rect: Rect::ZERO,
        used_padding: None, used_line_height: bstyle.font_size * bstyle.line_height,
        grid_baselines: None,
        fieldset_legend: None,
        table_caption_inset: [0.0; 2],
        clamp_clip: None,
        subgrid_tracks: None, used_grid_tracks: None,
        style: Arc::new(bstyle),
        kind: BoxKind::Block,
        children,
        col_span: 1,
        row_span: 1,
        svg_group_transform: None,
        scroll_x: 0.0,
        scroll_y: 0.0,
        dirty: Default::default(),
        origin: BoxOrigin { node: Some(owner_id), role: BoxRole::AnonymousBlock },
    }
}

/// Атрибут `width`/`height` корневого `<svg>`: число или CSS-длина (`10px`, `2em`, `50%`);
/// `auto` и мусор — как отсутствие. Абсолютная длина масштабируется `zoom`, как `width: Npx`.
fn svg_root_length_attr(v: &str, zoom: f32) -> Option<crate::style::Length> {
    use crate::style::Length;
    let v = v.trim();
    if let Ok(n) = v.parse::<f32>() {
        return Some(Length::Px(n * zoom));
    }
    match crate::style::parse_length(v)? {
        Length::Px(p) => Some(Length::Px(p * zoom)),
        other => Some(other),
    }
}

/// True when `node` is a `<select>`/`<selectlist>` host that opts into the
/// HTML/CSS «Customizable Select» rendering (`appearance: base-select`).
fn is_base_select_host(doc: &Document, node: NodeId) -> bool {
    matches!(
        &doc.get(node).data,
        NodeData::Element { name, .. }
            if matches!(name.local.as_str(), "select" | "selectlist")
    )
}

/// Build the author-styleable box subtree for a `<select>`/`<selectlist>` with
/// `appearance: base-select` (HTML/CSS «Customizable Select»).
///
/// Structure (Phase 0 — closed state):
/// ```text
/// FlowRoot (the <select> box, styled by author rules on `select`)
/// └── Block  trigger button — holds the `<selectedcontent>` label text
/// ```
/// Unlike the opaque native `FormControlKind::Select`, this is a real box tree,
/// so author CSS on the `<select>` (and, later, on `option`/`::picker(select)`)
/// cascades into it. The pop-up option list (`::picker(select)`) is revealed by
/// the shell as a popover on click — see `forms.rs`.
#[allow(clippy::too_many_arguments)]
fn build_base_select_box(
    doc: &Document,
    style: &ComputedStyle,
    id: NodeId,
) -> LayoutBox {
    // The trigger button shows the currently-selected option's label, mirroring
    // the `<selectedcontent>` element of the Customizable Select spec.
    let label = if is_selectlist(doc, id) {
        collect_selectlist_label(doc, id)
    } else {
        collect_select_label(doc, id)
    };

    let mut trigger_children = Vec::new();
    if !label.is_empty() {
        let seg = InlineSegment {
            text: label,
            style: Arc::new(anon_style(style)),
            pre_space: 0.0,
            post_space: 0.0,
            is_element_box: false,
            effect_scopes: Vec::new(),
            img_src: None,
            img_is_lazy: false,
            img_width: 0.0,
            forced_break: false,
            pseudo_kind: PseudoKind::None,
            source_node: id,
            source_char_offset: 0,
            bidi_level: 0,
            bidi_scopes: Vec::new(),
            bidi_isolate: None,
        };
        trigger_children.push(anon_inline_run(id, style, vec![seg], BoxRole::AnonymousInlineRun));
    }

    let mut trigger_style = anon_style(style);
    trigger_style.display = Display::Block;
    let trigger = LayoutBox {
        anchor_scroll: None, cv_hidden: Vec::new(),
        node: id,
        rect: Rect::ZERO,
        used_padding: None, used_line_height: trigger_style.font_size * trigger_style.line_height,
        grid_baselines: None,
        fieldset_legend: None,
        table_caption_inset: [0.0; 2],
        clamp_clip: None,
        subgrid_tracks: None, used_grid_tracks: None,
        style: Arc::new(trigger_style),
        kind: BoxKind::Block,
        children: trigger_children,
        col_span: 1,
        row_span: 1,
        svg_group_transform: None,
        scroll_x: 0.0,
        scroll_y: 0.0,
        dirty: Default::default(),
        // Not GeneratedContent: this mirrors the `<select>`'s own selected-option
        // label, not `content:` — closest is the anonymous UA-scaffolding wrapper.
        origin: BoxOrigin { node: Some(id), role: BoxRole::AnonymousBlock },
    };

    LayoutBox {
        anchor_scroll: None, cv_hidden: Vec::new(),
        node: id,
        rect: Rect::ZERO,
        used_padding: None, used_line_height: style.font_size * style.line_height,
        grid_baselines: None,
        fieldset_legend: None,
        table_caption_inset: [0.0; 2],
        clamp_clip: None,
        subgrid_tracks: None, used_grid_tracks: None,
        style: Arc::new(style.clone()),
        // FlowRoot: establishes a BFC and lays out the trigger as a block child,
        // regardless of the select's own (inline-block) UA display.
        kind: BoxKind::FlowRoot,
        children: vec![trigger],
        col_span: 1,
        row_span: 1,
        svg_group_transform: None,
        scroll_x: 0.0,
        scroll_y: 0.0,
        dirty: Default::default(),
        origin: BoxOrigin { node: Some(id), role: BoxRole::Element },
    }
}

/// BUG-341 S4 — per-node reuse decision point for incremental box-build.
///
/// Called wherever `build_box` recurses into a DOM child. When incremental
/// box-build is enabled and `prev_index` still holds `id`'s subtree, **takes**
/// that previous [`LayoutBox`] subtree instead of rebuilding it. Otherwise
/// falls through to a normal `build_box` call (which itself threads
/// `prev_index` down, so a dirty ancestor's clean descendants still get reused
/// at their own level).
///
/// BUG-341 S19: membership in `prev_index` *is* the reuse licence — the index
/// is built by [`crate::incremental::extract_clean_subtrees`] from exactly
/// [`CounterMap::clean_subtrees`], so the separate `clean_subtrees` test S4-S18
/// did here would be asking the same question twice. Each entry can be taken
/// only once, which is also what keeps the previous tree's boxes from ending up
/// in two places at once.
#[allow(clippy::too_many_arguments)]
pub(crate) fn build_box_or_reuse(
    doc: &Document,
    sheet: &Stylesheet,
    id: NodeId,
    inherited: &ComputedStyle,
    viewport: Size,
    flat: &FlatTree,
    counters: &CounterMap,
    registry: &CounterStyleRegistry,
    dark_mode: bool,
    prev_index: Option<&crate::incremental::ReuseIndex>,
) -> LayoutBox {
    // BUG-341 S15: the gate is `prev_index.is_some()`, NOT the
    // `INCREMENTAL_BOX_BUILD` thread-local — `build_box` fans flex/grid
    // containers out over rayon workers, whose thread-locals start at their
    // defaults (the same trap `StyleEnvSnapshot` exists for), so a thread-local
    // check here silently disabled reuse for every child of a container with 8+
    // items. Chrome is built out of exactly such containers. The flag is
    // consulted once, at `incremental_build_box`, which is what decides whether
    // an index exists at all.
    if let Some(idx) = prev_index
        && let Some(cell) = idx.get(&id)
    {
        let taken = if box_build_diagnostics_on() {
            use std::sync::atomic::Ordering::Relaxed;
            let t = std::time::Instant::now();
            let taken = cell.lock().ok().and_then(|mut slot| slot.take());
            BOX_CLONE_NS.fetch_add(t.elapsed().as_nanos() as u64, Relaxed);
            if let Some(b) = taken.as_ref() {
                BOX_CLONE_BOXES.fetch_add(count_boxes(b), Relaxed);
            }
            taken
        } else {
            cell.lock().ok().and_then(|mut slot| slot.take())
        };
        if let Some(mut subtree) = taken {
            BOX_BUILD_STATS.with(|s| {
                let mut v = s.get();
                v.reused += 1;
                s.set(v);
            });
            // BUG-341 S18: tell the two stages that follow — `mark_subtree_dirty`
            // and `graft_geometry` — that this subtree came out of `prev` itself.
            // Both of them exist to answer "may this subtree keep the previous
            // pass's geometry", and here the answer is known by construction, so
            // both can honour it at the root instead of walking the copy against
            // its own original. Only the root carries the flag: the move stops the
            // recursion, so nothing inside it can hold a claim of its own.
            subtree.dirty = crate::incremental::DirtyBits::REUSED_SUBTREE;
            // BUG-935 срез 102: a subtree carried under the custom-property licence holds the
            // previous pass's styles, whose only stale part is `custom_props`.
            if !counters.custom_only_subtrees().is_empty() {
                refresh_carried_custom_props(&mut subtree, None, counters);
            }
            return subtree;
        }
    }
    build_box(doc, sheet, id, inherited, viewport, flat, counters, registry, dark_mode, prev_index)
}

/// BUG-935 срез 102 — bring the styles of a subtree carried over under
/// [`CounterMap::custom_only_subtrees`] up to this pass's cascade.
///
/// The boxes came out of `prev`, so each still holds the style it was built from. For the nodes
/// the session's custom-property flow changed, the only difference is `custom_props`; every other
/// field of the cascade entry they were built from is by definition the same. Element boxes take
/// the cascade entry itself (the allocation swap when the carried box still holds exactly the
/// entry the previous pass handed it — `replaced_styles` — a `ComputedStyle` clone otherwise, for
/// the rare box whose style the build rewrote in place, e.g. a blockified legend). Anonymous and
/// pseudo boxes copy their parent's map when they are built (`anon_style`, `::before`/`::after`),
/// so theirs follows the parent that owns them, `parent` being that box's old and new maps.
fn refresh_carried_custom_props(
    b: &mut LayoutBox,
    parent: Option<(&crate::style::CustomProps, &crate::style::CustomProps)>,
    counters: &CounterMap,
) {
    let old_props = b.style.custom_props.clone();
    let target = if b.origin.role != BoxRole::Element {
        parent
            .filter(|(old_parent, _)| old_props.ptr_eq(old_parent))
            .map(|(_, new_parent)| new_parent.clone())
    } else if counters.custom_only_subtrees().contains(&b.node) {
        counters.style_for(b.node).map(|s| s.custom_props.clone())
    } else {
        None
    };
    if let Some(target) = target
        && !old_props.ptr_eq(&target)
    {
        match counters.replaced_styles().get(&b.node) {
            Some(prev) if Arc::ptr_eq(prev, &b.style) => {
                if let Some(fresh) = counters.style_arc(b.node) {
                    b.style = fresh;
                }
            }
            _ => Arc::make_mut(&mut b.style).custom_props = target,
        }
    }
    let new_props = b.style.custom_props.clone();
    for child in &mut b.children {
        refresh_carried_custom_props(child, Some((&old_props, &new_props)), counters);
    }
}

/// BUG-341 S4 — incremental box-build entry point.
///
/// Builds the `LayoutBox` tree rooted at `id`, **moving** whole subtrees out of
/// `prev` wherever [`CounterMap::clean_subtrees`] says it is safe to (see
/// [`build_box_or_reuse`]) instead of calling `build_box` for them. Must
/// reproduce a full `build_box` pass bit-for-bit for the same final state —
/// the `incr == full` differential tests in `incremental.rs` guard this.
///
/// BUG-341 S19: `prev` is taken by unique reference and is **gutted** by the
/// call — every reusable subtree ends up in the returned tree, and its old
/// position holds a husk (see [`crate::incremental::DirtyBits::MOVED_OUT`]).
/// The only thing a caller may still do with `prev` afterwards is hand it to
/// [`crate::incremental::graft_geometry_with_cascade`], which recognises the
/// husks; anything else must clone `prev` first.
///
/// Gated behind [`set_incremental_box_build`]: flag off (the default) makes
/// this behave exactly like `build_box(..., None)` and leaves `prev` untouched.
///
/// BUG-341 S15 wired this into [`layout_mutation_incremental_restyle`], the
/// chrome and page incremental pipelines' entry point. The full-layout entry
/// points (`layout_measured_hyp_with_counters`, `layout_streaming_incremental`)
/// still call `build_box` directly — they have no `RestyleDelta`, hence no
/// `clean_subtrees`, hence nothing to reuse.
#[allow(clippy::too_many_arguments)]
pub fn incremental_build_box(
    doc: &Document,
    sheet: &Stylesheet,
    id: NodeId,
    inherited: &ComputedStyle,
    viewport: Size,
    flat: &FlatTree,
    counters: &CounterMap,
    registry: &CounterStyleRegistry,
    dark_mode: bool,
    prev: &mut LayoutBox,
) -> LayoutBox {
    incremental_build_box_unplaced(doc, sheet, id, inherited, viewport, flat, counters, registry, dark_mode, prev).0
}

/// [`incremental_build_box`], also handing back the subtrees it took out of `prev` and did not
/// place in the new tree (BUG-935 срез 78: their ids are ones the caches must forget).
#[allow(clippy::too_many_arguments)]
pub(crate) fn incremental_build_box_unplaced(
    doc: &Document,
    sheet: &Stylesheet,
    id: NodeId,
    inherited: &ComputedStyle,
    viewport: Size,
    flat: &FlatTree,
    counters: &CounterMap,
    registry: &CounterStyleRegistry,
    dark_mode: bool,
    prev: &mut LayoutBox,
) -> (LayoutBox, Vec<LayoutBox>) {
    if !incremental_box_build_enabled() {
        let built = build_box(doc, sheet, id, inherited, viewport, flat, counters, registry, dark_mode, None);
        return (built, Vec::new());
    }
    let t = std::time::Instant::now();
    let (prev_index, visited) = crate::incremental::extract_clean_subtrees(
        prev,
        counters.clean_subtrees(),
        counters.custom_only_subtrees(),
    );
    BOX_BUILD_STATS.with(|s| {
        let mut v = s.get();
        v.prev_index_visited += visited as u32;
        s.set(v);
    });
    if box_build_diagnostics_on() {
        note_prev_index(t.elapsed().as_nanos() as u64, visited);
    }
    let built =
        build_box_or_reuse(doc, sheet, id, inherited, viewport, flat, counters, registry, dark_mode, Some(&prev_index));
    let unplaced = prev_index.into_values().filter_map(|slot| slot.into_inner().ok().flatten()).collect();
    (built, unplaced)
}

/// BUG-341 S20 — timing shim around [`build_box_inner`].
///
/// Off the census path (the overwhelmingly common case) this is one relaxed
/// atomic load and a direct call. With [`set_box_build_diagnostics`] on it
/// records the call's inclusive wall-clock into [`BOX_BUILD_TIME_LOG`]; the
/// timer lives here rather than inside the body so it covers every one of the
/// body's exit paths (`build_base_select_box`'s early return among them).
#[allow(clippy::too_many_arguments)]
pub(crate) fn build_box(
    doc: &Document,
    sheet: &Stylesheet,
    id: NodeId,
    inherited: &ComputedStyle,
    viewport: Size,
    flat: &FlatTree,
    counters: &CounterMap,
    registry: &CounterStyleRegistry,
    dark_mode: bool,
    prev_index: Option<&crate::incremental::ReuseIndex>,
) -> LayoutBox {
    if !BOX_TIME_LOG_ON.load(std::sync::atomic::Ordering::Relaxed) {
        return build_box_inner(
            doc, sheet, id, inherited, viewport, flat, counters, registry, dark_mode, prev_index,
        );
    }
    let t = std::time::Instant::now();
    let out = build_box_inner(
        doc, sheet, id, inherited, viewport, flat, counters, registry, dark_mode, prev_index,
    );
    let ns = t.elapsed().as_nanos() as u64;
    if let Ok(mut log) = BOX_BUILD_TIME_LOG.lock() {
        log.push((id, ns));
    }
    out
}

#[allow(clippy::too_many_arguments)]
fn build_box_inner(
    doc: &Document,
    sheet: &Stylesheet,
    id: NodeId,
    inherited: &ComputedStyle,
    viewport: Size,
    flat: &FlatTree,
    counters: &CounterMap,
    registry: &CounterStyleRegistry,
    dark_mode: bool,
    // BUG-341 S4/S19: `Some` when an incremental box-build pass is in progress —
    // an id→owned-subtree index carved out of the previous pass's tree,
    // consulted by `build_box_or_reuse` at every recursive call site below.
    // `None` for the full/legacy build path (all current pipeline entry points).
    prev_index: Option<&crate::incremental::ReuseIndex>,
) -> LayoutBox {
    BOX_BUILD_STATS.with(|s| {
        let mut v = s.get();
        v.built += 1;
        s.set(v);
    });
    note_box_built(id);
    // BUG-284: `precompute_counters` already ran a full document-order cascade
    // pass over this exact tree (same `inherited` chain, same sheet/viewport/
    // dark_mode) to resolve counter-reset/increment/set — reuse its cached
    // result instead of paying for an identical `compute_style` call again.
    let mut style = counters.style_arc(id).unwrap_or_else(|| {
        note_style_miss(|| {
            Arc::new(compute_style(doc, id, sheet, inherited, viewport, dark_mode))
        })
    });

    // HTML Rendering §15.3.13: a legend of a fieldset is blockified (`inline`, `inline-block`, the
    // table-internal values), and its children are built as the content of a block. The box
    // itself gets the author's `display` back below — `getComputedStyle` reads the box's style and
    // reports the computed value, not the used one (the layout of the legend blockifies it again
    // for the duration of `place_rendered_legend`).
    let legend_author_display = if is_fieldset_legend(doc, id)
        && let Some(block) = blockified_legend_display(style.display)
        && block == Display::Block
    {
        let author = style.display;
        Arc::make_mut(&mut style).display = block;
        Some(author)
    } else {
        None
    };

    // HTML/CSS «Customizable Select»: a `<select appearance:base-select>` renders
    // as an author-styleable widget tree instead of the opaque native control.
    if style.appearance == crate::style::Appearance::BaseSelect
        && style.display != Display::None
        && is_base_select_host(doc, id)
    {
        return build_base_select_box(doc, &style, id);
    }

    let kind = match &doc.get(id).data {
        // Shadow root nodes are infrastructure — never rendered directly.
        // The flat tree already maps host children to shadow root's children.
        NodeData::Text(_)
        | NodeData::Comment(_)
        | NodeData::ProcessingInstruction { .. }
        | NodeData::Doctype { .. }
        | NodeData::ShadowRoot { .. }
        | NodeData::DocumentFragment => BoxKind::Skip,
        NodeData::Document | NodeData::Element { .. } => {
            if style.display == Display::None || is_closed_popover(doc, id) || is_svg_defs(doc, id) {
                BoxKind::Skip
            } else if is_image_element(doc, id) {
                let src = resolve_image_source(doc, id, viewport);
                let alt = doc.get(id).get_attr("alt").unwrap_or("").to_string();
                // Intrinsic dimensions у выбранного `<source>` (а для голого
                // `<img>` — его собственные `width`/`height` атрибуты, куда
                // shell кладёт размер декодированной картинки) действуют как
                // presentational hint: заполняют только пустые слоты, не
                // перекрывают ни CSS-каскад, ни собственные `<img width|
                // height>` атрибуты (последние уже легли в style через
                // `apply_image_presentational_hints`). HTML5 §10 «mapped
                // attributes»: hint = UA-rule с specificity 0.
                //
                // BUG-734: когда известны ОБЕ стороны, это не два независимых
                // hint-а, а intrinsic **соотношение** — CSS Sizing L4 §4.1
                // («`aspect-ratio: auto` на замещаемом элементе = intrinsic
                // ratio») и CSS 2.1 §10.6.2. Подставлять сырое значение в
                // пустой слот нельзя: `width: 100px; height: auto` дало бы
                // 100×<intrinsic h> вместо 100×(100/ratio), а самый частый в
                // вебе `max-width: 100%` не пересчитывал бы высоту после
                // клампа ширины. Поэтому ratio уезжает в `style.aspect_ratio`
                // (если author его не задал), а сырой размер подставляется
                // ровно в одном случае «обе стороны auto» — и только в
                // ширину: высоту из неё выведет ratio-ветка, и она же
                // отработает после `min-`/`max-width`.
                // CSS Containment L1 §3.1 (BUG-1397): under `contain: size` the natural size and
                // ratio of the image do not exist — the box is sized as if it had no content.
                let size_contained = style.contain.0 & crate::style::ContainFlags::SIZE.0 != 0;
                let intrinsic_ratio = match (src.intrinsic_width, src.intrinsic_height) {
                    (Some(w), Some(h)) if w > 0 && h > 0 && !size_contained => Some((w as f32, h as f32)),
                    _ => None,
                };
                if let Some((iw, ih)) = intrinsic_ratio {
                    let st = Arc::make_mut(&mut style);
                    if st.aspect_ratio.is_none() || st.aspect_ratio_auto {
                        st.aspect_ratio = Some((iw, ih));
                    }
                    if st.width.is_none() && st.height.is_none() {
                        st.width = Some(Length::Px(iw));
                        // BUG-736: помечаем — это hint, не авторское значение,
                        // иначе flex-раскладка примет его за явную ширину и
                        // никогда не применит transferred-size через ratio.
                        st.width_is_intrinsic_hint = true;
                    }
                } else {
                    // Известна одна сторона — ratio не построить, поведение
                    // прежнее: hint заполняет пустой слот.
                    if style.width.is_none()
                        && !size_contained
                        && let Some(w) = src.intrinsic_width
                    {
                        Arc::make_mut(&mut style).width = Some(Length::Px(w as f32));
                    }
                    if style.height.is_none()
                        && !size_contained
                        && let Some(h) = src.intrinsic_height
                    {
                        Arc::make_mut(&mut style).height = Some(Length::Px(h as f32));
                    }
                }
                let is_lazy = doc.get(id).get_attr("loading")
                    .is_some_and(|v| v.eq_ignore_ascii_case("lazy"));
                BoxKind::Image { src: src.url, alt, is_lazy }
            } else if is_video_element(doc, id) {
                let node = doc.get(id);
                let src = node.get_attr("src").unwrap_or("").to_string();
                let poster = node.get_attr("poster").unwrap_or("").to_string();
                // BUG-1802: `controls` captured here so the shell's per-frame
                // UA-panel build needs no `document.lock()` on the UI thread.
                let controls = node.get_attr("controls").is_some();
                // HTML spec §14.1: UA default intrinsic size is 300×150 CSS px.
                // Explicit width/height attrs applied earlier as presentational hints;
                // fill only if still unset.
                if style.width.is_none() {
                    Arc::make_mut(&mut style).width = Some(Length::Px(300.0));
                }
                if style.height.is_none() {
                    Arc::make_mut(&mut style).height = Some(Length::Px(150.0));
                }
                BoxKind::Video { src, poster, controls }
            } else if is_canvas_element(doc, id) {
                let node = doc.get(id);
                // HTML LS §4.12.4: width/height content attributes reflect as
                // `unsigned long`; defaults are 300×150 CSS px.
                //
                // BUG-452: this was `v.trim().parse::<u32>()`, whose rules are
                // neither the spec's nor `parseInt`'s — it rejected `"100.999"`,
                // `"100em"` and `"0x100"` (§2.4.4.1 gives 100/100/**0**), so the
                // box was laid out at the 300×150 default while `canvas.width`
                // from script answered 100 off the JS mirror of the same rule.
                let cw = lumen_dom::attr_int::reflect_unsigned_long(node.get_attr("width"), 300);
                let ch = lumen_dom::attr_int::reflect_unsigned_long(node.get_attr("height"), 150);
                // The bitmap dimensions act as intrinsic size; explicit CSS
                // width/height (or presentational hints) win if already set.
                //
                // BUG-099: unlike `<img>`/`<video>`, HTML Rendering §15.4.1 does
                // NOT map the `<canvas>` dimension attributes to the `width`/
                // `height` properties — they are the element's *intrinsic* size,
                // i.e. a content-box size. Feeding them through `style.width`
                // makes `box-sizing: border-box` subtract borders and padding
                // from the bitmap, shrinking the element (TEST-57 c3: 180×150
                // instead of Edge's 186×156 border box). Add the border+padding
                // back so that the resulting *content* box stays the bitmap size.
                // % padding resolves against the containing block, unknown here —
                // it degrades to 0, same limitation as the `<img>` hint above.
                let (fill_extra_w, fill_extra_h) = match style.box_sizing {
                    BoxSizing::ContentBox => (0.0, 0.0),
                    BoxSizing::BorderBox => {
                        let em = style.font_size;
                        (
                            style.border_left_width
                                + style.border_right_width
                                + style.padding_left.resolve_or_zero(em, 0.0, viewport)
                                + style.padding_right.resolve_or_zero(em, 0.0, viewport),
                            style.border_top_width
                                + style.border_bottom_width
                                + style.padding_top.resolve_or_zero(em, 0.0, viewport)
                                + style.padding_bottom.resolve_or_zero(em, 0.0, viewport),
                        )
                    }
                };
                // Это intrinsic-подсказка, а не авторский размер (grid `stretch` у replaced
                // растягивает именно такую ось, BUG-1311); пропорция — из размера bitmap.
                //
                // BUG-1280: only when BOTH sides are `auto` — a side the author sized in CSS
                // scales the other one along the ratio (CSS 2.1 §10.3.2/§10.6.2); pinning it
                // to the bitmap size gave `width: 20px` on a 15×15 canvas a 20×15 box.
                // A percentage / `calc()` with a percent can be indefinite (`height: 100%` in an
                // auto-height parent behaves as `auto`) — those keep the bitmap-size hint.
                let em = style.font_size;
                let definite = |l: &Option<Length>, hint: bool| {
                    !hint && l.as_ref().is_some_and(|l| l.resolve(em, None, viewport).is_some())
                };
                let width_authored = definite(&style.width, style.width_is_intrinsic_hint);
                let height_authored = definite(&style.height, style.height_is_intrinsic_hint);
                // BUG-1397: `contain: size` drops the bitmap size and ratio (CSS Containment L1 §3.1).
                let size_contained = style.contain.0 & crate::style::ContainFlags::SIZE.0 != 0;
                if style.width.is_none() && !height_authored && !size_contained {
                    let st = Arc::make_mut(&mut style);
                    st.width = Some(Length::Px(cw as f32 + fill_extra_w));
                    st.width_is_intrinsic_hint = true;
                }
                if style.height.is_none() && !width_authored && !size_contained {
                    let st = Arc::make_mut(&mut style);
                    st.height = Some(Length::Px(ch as f32 + fill_extra_h));
                    st.height_is_intrinsic_hint = true;
                }
                if (style.aspect_ratio.is_none() || style.aspect_ratio_auto) && cw > 0 && ch > 0 && !size_contained {
                    Arc::make_mut(&mut style).aspect_ratio = Some((cw as f32, ch as f32));
                }
                BoxKind::Canvas { width: cw, height: ch, layout_subtree: canvas_has_layout_subtree(doc, id) }
            } else if is_audio_element(doc, id) {
                let node = doc.get(id);
                let src = node.get_attr("src").unwrap_or("").to_string();
                let controls = node.get_attr("controls").is_some();
                // HTML spec §4.8.10: without controls, <audio> has no box (0×0).
                // With controls, UA must render a control interface; we use 40px height.
                if controls {
                    if style.height.is_none() {
                        Arc::make_mut(&mut style).height = Some(Length::Px(40.0));
                    }
                } else {
                    Arc::make_mut(&mut style).width = Some(Length::Px(0.0));
                    Arc::make_mut(&mut style).height = Some(Length::Px(0.0));
                }
                BoxKind::Audio { src, controls }
            } else if is_iframe_element(doc, id) {
                let node = doc.get(id);
                // OBJECT-1 срез 2: у `<object>` адрес — в `data`.
                let src = embedded_document_url(doc, id)
                    .or_else(|| node.get_attr("src"))
                    .unwrap_or("")
                    .to_string();
                let srcdoc = node.get_attr("srcdoc").filter(|s| !s.is_empty()).map(str::to_owned);
                // HTML spec §4.8.5: UA default intrinsic size is 300×150 CSS px.
                // Explicit width/height attrs applied earlier as presentational hints;
                // fill only if still unset.
                if style.width.is_none() {
                    Arc::make_mut(&mut style).width = Some(Length::Px(300.0));
                }
                if style.height.is_none() {
                    Arc::make_mut(&mut style).height = Some(Length::Px(150.0));
                }
                BoxKind::Iframe { src, srcdoc }
            } else if is_form_control_element(doc, id) {
                let kind = {
                    let node = doc.get(id);
                    let tag = node.element_name()
                        .map(|q| q.local.as_str())
                        .unwrap_or("")
                        .to_owned();
                    match tag.as_str() {
                        "button"   => FormControlKind::Button,
                        "select"   => {
                            let selected_text = collect_select_label(doc, id);
                            FormControlKind::Select { selected_text }
                        }
                        // <selectlist> without `appearance: base-select` renders as a
                        // native-select widget (the base-select path returns earlier).
                        "selectlist" => {
                            let selected_text = collect_selectlist_label(doc, id);
                            FormControlKind::Select { selected_text }
                        }
                        "textarea" => {
                            let value_text = collect_textarea_content(doc, id);
                            FormControlKind::Textarea {
                                value_text,
                                rows: textarea_attr_count(node.get_attr("rows")),
                                cols: textarea_attr_count(node.get_attr("cols")),
                            }
                        }
                        "progress" => {
                            let max = node.get_attr("max")
                                .and_then(|v| v.trim().parse::<f32>().ok())
                                .unwrap_or(1.0)
                                .max(f32::EPSILON);
                            let value = node.get_attr("value")
                                .and_then(|v| v.trim().parse::<f32>().ok())
                                .map(|v| v.clamp(0.0, max));
                            FormControlKind::Progress { value, max }
                        }
                        "meter" => {
                            let raw_min = node.get_attr("min")
                                .and_then(|v| v.trim().parse::<f32>().ok())
                                .unwrap_or(0.0);
                            let raw_max = node.get_attr("max")
                                .and_then(|v| v.trim().parse::<f32>().ok())
                                .unwrap_or(1.0);
                            // Spec §4.10.14: if min ≥ max, reset to defaults 0/1.
                            let (min, max) = if raw_min < raw_max {
                                (raw_min, raw_max)
                            } else {
                                (0.0, 1.0)
                            };
                            let low = node.get_attr("low")
                                .and_then(|v| v.trim().parse::<f32>().ok())
                                .unwrap_or(min)
                                .clamp(min, max);
                            let high = node.get_attr("high")
                                .and_then(|v| v.trim().parse::<f32>().ok())
                                .unwrap_or(max)
                                .clamp(min, max);
                            let optimum = node.get_attr("optimum")
                                .and_then(|v| v.trim().parse::<f32>().ok())
                                .unwrap_or((min + max) / 2.0)
                                .clamp(min, max);
                            let value = node.get_attr("value")
                                .and_then(|v| v.trim().parse::<f32>().ok())
                                .unwrap_or(0.0)
                                .clamp(min, max);
                            FormControlKind::Meter { value, min, max, low, high, optimum }
                        }
                        _ => {
                            let input_type = node.input_type()
                                .unwrap_or(lumen_dom::InputType::Text);
                            if input_type == lumen_dom::InputType::Range {
                                let min = node.get_attr("min")
                                    .and_then(|v| v.trim().parse::<f32>().ok())
                                    .unwrap_or(0.0);
                                let max = node.get_attr("max")
                                    .and_then(|v| v.trim().parse::<f32>().ok())
                                    .unwrap_or(100.0);
                                let default_val = (min + max) / 2.0;
                                let value = doc.control_value(id)
                                    .trim()
                                    .parse::<f32>()
                                    .ok()
                                    .unwrap_or(default_val)
                                    .clamp(min, max);
                                FormControlKind::Range { value, min, max }
                            } else {
                                // BUG-444: the painted mark is the control's
                                // current checkedness; `checked=` is only its
                                // default.
                                let checked = doc.control_checked(id);
                                // BUG-441: the painted text is the control's
                                // current value; `value=` is only its default.
                                let value_text = doc.control_value(id).into_owned();
                                let placeholder = node.get_attr("placeholder")
                                    .unwrap_or("")
                                    .to_owned();
                                let placeholder_style = compute_pseudo_element_style_cached(
                                    doc, id, "placeholder", sheet, &style, viewport, dark_mode, counters.pseudo_cache(),
                                ).map(Box::new);
                                FormControlKind::Input { input_type, checked, value_text, placeholder, placeholder_style }
                            }
                        }
                    }
                };
                BoxKind::FormControl { kind }
            } else if matches!(style.display, Display::TableRow) {
                BoxKind::TableRow
            } else if matches!(style.display, Display::Table | Display::InlineTable) {
                BoxKind::Table
            } else if matches!(
                style.display,
                Display::TableRowGroup
                    | Display::TableHeaderGroup
                    | Display::TableFooterGroup
            ) {
                BoxKind::TableRowGroup
            } else if matches!(style.display, Display::FlowRoot) {
                BoxKind::FlowRoot
            } else if matches!(style.display, Display::Contents) {
                BoxKind::Contents
            } else if is_svg_root(doc, id) {
                // SVG root: apply width/height attributes as presentational hints.
                // CSS: width, height — if author CSS is absent, attribute values are used.
                // CSS: object-fit, object-position — P4 can override viewBox scaling (Phase 2)
                // CSS: intrinsic aspect-ratio from viewBox for replaced element sizing
                if style.width.is_none()
                    && let Some(w) = doc.get(id).get_attr("width").and_then(|v| svg_root_length_attr(v, style.effective_zoom))
                {
                    // The attribute is an author length, so `zoom` scales it like `width: Npx`.
                    Arc::make_mut(&mut style).width = Some(w);
                }
                if style.height.is_none()
                    && let Some(h) = doc.get(id).get_attr("height").and_then(|v| svg_root_length_attr(v, style.effective_zoom))
                {
                    Arc::make_mut(&mut style).height = Some(h);
                }
                BoxKind::SvgRoot {
                    view_box: parse_view_box(doc, id),
                    preserve_aspect_ratio: parse_preserve_aspect_ratio(doc, id),
                }
            } else if is_ruby_element(doc, id) {
                // GAP-RUBYBOX: return early — `build_ruby_box` builds base +
                // annotation sub-boxes and its own children directly, unlike
                // every other branch here which only decides `kind` before
                // the shared children-collection code below runs.
                return build_ruby_box(
                    doc, sheet, id, &style, viewport, flat, counters, registry, dark_mode,
                    prev_index,
                );
            } else if style.display == Display::Block && is_fieldset_element(doc, id) {
                // HTML Rendering §15.3.13: fieldset образует BFC (рамка с legend не
                // схлопывает поля с содержимым).
                BoxKind::FlowRoot
            } else {
                BoxKind::Block
            }
        }
    };

    // CSS 2.1 §17: `margin` and `padding` do not apply to row groups and rows.
    // BUG-1352
    if matches!(kind, BoxKind::TableRow | BoxKind::TableRowGroup) {
        let st = Arc::make_mut(&mut style);
        st.margin_top = LengthOrAuto::ZERO;
        st.margin_right = LengthOrAuto::ZERO;
        st.margin_bottom = LengthOrAuto::ZERO;
        st.margin_left = LengthOrAuto::ZERO;
        st.padding_top = Length::Px(0.0);
        st.padding_right = Length::Px(0.0);
        st.padding_bottom = Length::Px(0.0);
        st.padding_left = Length::Px(0.0);
    }

    let mut children = Vec::new();
    // BUG-441: a `<textarea>` renders its *current* value. Unlike `<input>`,
    // whose text the form-control painter draws from `FormControlKind`, a
    // textarea's text is ordinary inline content laid out from its DOM
    // children — and those children are only its *default* value (HTML LS
    // §4.10.11). Once the control has a runtime value, that value is laid out
    // in their place, so typing and `el.value = …` reach the screen without
    // rewriting the markup they came from.
    let textarea_runtime_value: Option<String> = match &kind {
        BoxKind::FormControl { kind: FormControlKind::Textarea { value_text, .. } }
            if doc.dirty_value(id).is_some() =>
        {
            Some(value_text.clone())
        }
        _ => None,
    };
    if let Some(value_text) = &textarea_runtime_value {
        children.push(anon_inline_run(
            id,
            &style,
            control_value_segments(id, value_text, &style),
            BoxRole::AnonymousInlineRun,
        ));
    }
    if matches!(kind, BoxKind::Block | BoxKind::FlowRoot | BoxKind::Contents | BoxKind::FormControl { .. } | BoxKind::TableRow | BoxKind::Table | BoxKind::TableRowGroup)
        || video_has_vtt_cue_tree(doc, flat, id)
        || canvas_has_layout_subtree(doc, id)
    {
        // BUG-935 срез 71: `BoxKind::SvgRoot` is deliberately not in this list — its
        // children are replaced below by `build_svg_children` (the SVG shape tree, not
        // HTML boxes), so building them here only to drop them cost a full pass over
        // every inline `<svg>` (a 340-box icon sprite = 4 ms of every same-tick flush
        // on lenta.ru).
        // CSS: :host, ::slotted — P4 wires shadow-scoped styles here
        // HTML5 §4.11.1 — <details>: when `open` attribute absent, only <summary> is rendered.
        // A `<details>` with its UA shadow tree needs no filter: the content
        // slot is `content-visibility: hidden` while closed (GAP-UASHADOWSLOT,
        // `apply_ua_slot`). The filter stays for one without it.
        let dom_children: Vec<NodeId> = if textarea_runtime_value.is_some() {
            // The default value's text nodes are replaced by the run above.
            Vec::new()
        } else if matches!(kind, BoxKind::Video { .. }) {
            // WebVTT §7.2/§7.4 (VTT-RENDER-S4): единственные дети `<video>` —
            // поддерево cue в его UA-тени, которое `Document::set_vtt_cues`
            // кладёт под корень тени как `div[data-lumen-vtt=container]`
            // (роль — `Document::ua_vtt_role`, срез S3). Без контейнера у
            // video детей нет — поведение прежнее. Проверка стоит за `||`
            // выше, поэтому для обычных элементов она не выполняется вовсе.
            if flat.children_of(doc, id).iter().any(|&c| {
                matches!(doc.ua_vtt_role(c), Some((lumen_dom::UaVttRole::Container, _)))
            }) {
                flat.children_of(doc, id).to_vec()
            } else {
                Vec::new()
            }
        } else if is_details_element(doc, id)
            && doc.get(id).get_attr("open").is_none()
            && doc.shadow_root_of(id).is_none()
        {
            flat.children_of(doc, id)
                .iter()
                .copied()
                .filter(|&cid| is_summary_element(doc, cid))
                .collect()
        } else {
            flat.children_of(doc, id).to_vec()
        };
        // CSS Grid L1 §6: all direct children of a grid/flex container are
        // "blockified" — they participate as individual items, not wrapped in
        // InlineRun. Skip the inline-collection logic for these containers.
        //
        // A table, row group or row is an item container only while every child
        // is a proper table child; one stray text run or block sends it down
        // the block-flow path below, and `table_anon::fix_children` wraps the
        // strays in anonymous rows/cells (CSS 2.1 §17.2.1, BUG-1362).
        let is_item_container = matches!(
            style.display,
            Display::Grid | Display::InlineGrid | Display::Flex | Display::InlineFlex
        ) || (matches!(
            style.display,
            Display::TableRow
                | Display::Table | Display::InlineTable
                | Display::TableRowGroup | Display::TableHeaderGroup | Display::TableFooterGroup
        ) && !dom_children.iter().any(|&cid| {
            match &doc.get(cid).data {
                NodeData::Text(s) => !is_discardable_text(s, style.white_space),
                NodeData::Element { .. } => {
                    let (d, out_of_flow) = super::inline_build::probe_display_and_flow(
                        doc, sheet, cid, &style, viewport, dark_mode, counters,
                    );
                    !out_of_flow
                        && !matches!(d, Display::None | Display::Contents)
                        && super::table_anon::display_rejected_by(style.display, d)
                }
                _ => false,
            }
        }));
        if is_item_container {
            // CSS Flexbox §4 / Grid §6: text runs directly inside a flex/grid
            // container become anonymous items. Tables keep their own
            // anonymous-box rules (text → anonymous cell), so wrap only for
            // flex/grid here.
            let wrap_text_items = matches!(
                style.display,
                Display::Flex | Display::InlineFlex | Display::Grid | Display::InlineGrid
            );

            // ADR-016 M4.1 — parallel selector matching for large item containers.
            // Siblings in a flex/grid/table container share only the immutable parent
            // style; their `compute_style` calls are fully independent. rayon worker
            // threads start with default thread-locals (no interactive state, no shadow
            // sheets), so we capture a `StyleEnvSnapshot` on the layout thread and
            // install it at the top of each closure before any style work runs.
            // The parallel path produces identical results to the sequential path;
            // item order is preserved by rayon's par_iter + collect guarantee.
            //
            // Threshold: only parallelize when the item count justifies the rayon
            // spawn overhead (~1–2 µs per closure on a warm thread pool).
            const RAYON_MIN_FLEX_CHILDREN: usize = 8;
            // BUG-341 S20: the threshold counts the children this pass will
            // really **build**, not the ones the container happens to have.
            //
            // M4.1 sized the threshold against a full pass, where every child
            // costs a cascade plus a box build and eight of them comfortably
            // outweigh the fan-out. On the incremental path since S15/S19 a
            // child that is in `prev_index` costs a `Mutex` lock and a move —
            // and on a chrome interaction nearly all of them are. Counting DOM
            // children there dispatched a worker per reused subtree to do
            // nothing: measured at ~1 ms of a 2.5 ms keystroke cycle, spread
            // over `body`/`.main-col`/`.omnibox-wrap`, each of whose *own* work
            // is ~4 µs (BUG-341 "S20" census). Same shape as S18 — the stage
            // was deciding for itself something the reuse mechanism had already
            // established.
            //
            // Non-element children are excluded from the estimate for the same
            // reason: whitespace between pretty-printed markup never enters the
            // reuse index (it holds elements only), yet it costs a `Skip` box or
            // one small anonymous item — never the cascade the threshold was
            // sized against. Counting it kept `body` above the threshold on a
            // cycle where every one of its element children was a move.
            //
            // `display: none` children are excluded too (BUG-1608): they never
            // enter the reuse index either — they have no box to move — but
            // their style is already in the cascade cache and `build_box`
            // turns them into a childless `Skip` box without descending, so
            // they cost a hash lookup, not the cascade plus box build the
            // threshold was sized against. Chrome's `body` carries an SVG
            // sprite and seven hidden overlay panels (`.info-panel` ...
            // `.profile-frame`); counting them put `body` back over the
            // threshold on every keystroke once UX-CHROME-PANELS added the
            // eighth, with `.stage` the only child genuinely rebuilt. A child
            // the cache has no style for is counted (a genuine build).
            //
            // `None` (every full-layout entry point) leaves the decision at
            // `dom_children.len()`, i.e. M4.1's behaviour byte for byte.
            let children_to_build = match prev_index {
                None => dom_children.len(),
                Some(idx) => dom_children
                    .iter()
                    .filter(|&&c| {
                        !idx.contains_key(&c)
                            && matches!(doc.get(c).data, NodeData::Element { .. })
                            && !counters.style_arc(c).is_some_and(|s| s.display == Display::None)
                    })
                    .count(),
            };
            if children_to_build >= RAYON_MIN_FLEX_CHILDREN {
                use rayon::prelude::*;
                let snap = crate::style::StyleEnvSnapshot::capture();
                // BUG-341 S15: each closure drains the tally of whatever thread
                // ran it into this shared counter, which is folded back into the
                // parent's thread below. Draining is exact even when rayon
                // work-steals a closure onto the calling thread — whatever it
                // takes from that thread's tally comes straight back in the
                // fold. Without it every box built under a container with 8+
                // items was invisible to the reuse gates.
                let par_built = std::sync::atomic::AtomicU32::new(0);
                let par_reused = std::sync::atomic::AtomicU32::new(0);
                // Nested containers a worker fans out again are folded back
                // through the same drain as `built`/`reused` below.
                let par_fanouts = std::sync::atomic::AtomicU32::new(0);
                // BUG-341 S25: same drain for the display-probe / style-miss
                // tallies, for the same reason as `built`/`reused` above.
                let par_probes = std::sync::atomic::AtomicU32::new(0);
                let par_probe_cascades = std::sync::atomic::AtomicU32::new(0);
                let par_misses = std::sync::atomic::AtomicU32::new(0);
                // BUG-341 S21: the cascade's rule index is per-thread too, so a
                // worker that has not seen this sheet builds its own. Drained
                // through the same fold as the box tallies, for the same reason
                // — otherwise the gate that asserts a pass rebuilds no index
                // would be blind to every rebuild a worker made.
                let par_index_stats = std::sync::Mutex::new(crate::style::CascadeIndexStats::default());
                // BUG-341 S23: same drain for the pseudo-element cascade census.
                // Without it the census undercounts exactly the containers this
                // branch exists for — every flex/grid container with 8+ items.
                let par_pseudo_stats =
                    std::sync::Mutex::new(crate::style::PseudoCascadeStats::default());
                let par_pseudo_sites: std::sync::Mutex<
                    std::collections::HashMap<String, crate::style::PseudoCascadeStats>,
                > = std::sync::Mutex::new(std::collections::HashMap::new());
children = dom_children.par_iter().filter_map(|&child_id| {
                    snap.install();
                    let out = if wrap_text_items && matches!(doc.get(child_id).data, NodeData::Text(_)) {
                        build_anon_text_item(
                            doc, sheet, child_id, &style, viewport, flat, counters, registry, dark_mode,
                        )
                    } else {
                        let b = build_box_or_reuse(
                            doc, sheet, child_id, &style, viewport, flat, counters, registry, dark_mode, prev_index,
                        );
                        if matches!(b.kind, BoxKind::Skip) { None } else { Some(b) }
                    };
                    let d = take_box_build_stats();
                    use std::sync::atomic::Ordering::Relaxed;
                    par_built.fetch_add(d.built, Relaxed);
                    par_reused.fetch_add(d.reused, Relaxed);
                    par_fanouts.fetch_add(d.fanouts, Relaxed);
                    par_probes.fetch_add(d.display_probes, Relaxed);
                    par_probe_cascades.fetch_add(d.display_probe_cascades, Relaxed);
                    par_misses.fetch_add(d.style_misses, Relaxed);
                    let idx_stats = crate::style::take_cascade_index_stats();
                    par_index_stats
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .add(idx_stats);
                    let ps_stats = crate::style::take_pseudo_cascade_stats();
                    par_pseudo_stats
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .add(ps_stats);
                    let ps_sites = crate::style::take_pseudo_cascade_sites();
                    if !ps_sites.is_empty() {
                        let mut acc = par_pseudo_sites.lock().unwrap_or_else(|e| e.into_inner());
                        for (k, v) in ps_sites {
                            acc.entry(k).or_default().add(v);
                        }
                    }
                    out
                }).collect();
                crate::style::add_cascade_index_stats(
                    *par_index_stats.lock().unwrap_or_else(|e| e.into_inner()),
                );
                crate::style::add_pseudo_cascade_stats(
                    *par_pseudo_stats.lock().unwrap_or_else(|e| e.into_inner()),
                );
                crate::style::add_pseudo_cascade_sites(std::mem::take(
                    &mut *par_pseudo_sites.lock().unwrap_or_else(|e| e.into_inner()),
                ));
                {
                    use std::sync::atomic::Ordering::Relaxed;
                    add_box_build_stats(BoxBuildStats {
                        built: par_built.load(Relaxed),
                        reused: par_reused.load(Relaxed),
                        // Extraction runs once, on the thread that owns `prev`
                        // — a worker never adds to this.
                        prev_index_visited: 0,
                        // This container's own dispatch, plus any a worker made.
                        fanouts: par_fanouts.load(Relaxed) + 1,
                        display_probes: par_probes.load(Relaxed),
                        display_probe_cascades: par_probe_cascades.load(Relaxed),
                        style_misses: par_misses.load(Relaxed),
                    });
                }
            } else {
                for child_id in dom_children {
                    if wrap_text_items
                        && matches!(doc.get(child_id).data, NodeData::Text(_))
                    {
                        if let Some(item) = build_anon_text_item(
                            doc, sheet, child_id, &style, viewport, flat, counters, registry, dark_mode,
                        ) {
                            children.push(item);
                        }
                        continue;
                    }
                    let child_box = build_box_or_reuse(
                        doc, sheet, child_id, &style, viewport, flat, counters, registry, dark_mode, prev_index,
                    );
                    if !matches!(child_box.kind, BoxKind::Skip) {
                        children.push(child_box);
                    }
                }
            }
            // CSS Flexbox §4 / Grid §6 — ::before / ::after on a flex or grid
            // container generate blockified flex/grid items (first and last,
            // respectively). Tables have their own anonymous-box rules, so they
            // are excluded here.
            if matches!(
                style.display,
                Display::Flex | Display::InlineFlex | Display::Grid | Display::InlineGrid
            ) {
                let before_ps = compute_pseudo_element_style_cached(
                    doc, id, "before", sheet, &style, viewport, dark_mode, counters.pseudo_cache(),
                );
                let after_ps = compute_pseudo_element_style_cached(
                    doc, id, "after", sheet, &style, viewport, dark_mode, counters.pseudo_cache(),
                );
                inject_pseudo(id, &mut children, before_ps, true, doc, viewport, counters, registry, true);
                inject_pseudo(id, &mut children, after_ps, false, doc, viewport, counters, registry, true);
            }
        } else {
        let mut i = 0;
        while i < dom_children.len() {
            let child_id = dom_children[i];
            let is_inl =
                is_inline_content(doc, sheet, child_id, &style, viewport, dark_mode, counters);
            let is_ib = !is_inl
                && is_atomic_inline_level(doc, sheet, child_id, &style, viewport, dark_mode, counters);

            if is_inl || is_ib {
                // Унифицированный сбор inline-уровневого контента: inline-элементы
                // и atomic inline-level (`inline-block`/`inline-flex`/
                // `inline-grid`) участвуют в ОДНОМ inline-контексте.
                // Межэлементный whitespace не прерывает поток.
                // Результат: InlineRun (чистый текст) или InlineBlockRow (смешанный).
                let mut row_items: Vec<LayoutBox> = Vec::new();
                let mut pending: Vec<InlineSegment> = Vec::new();
                // BUG-728: потомки inline-элементов, которым нужен собственный
                // бокс. Индексы `at` считаются по общему `pending`, поэтому
                // вектор один на весь цикл, как и `pending`.
                let mut pending_escapes: Vec<InlineEscape> = Vec::new();
                // CSS §4.1.2 white-space collapsing: whitespace between
                // inline-level siblings collapses to a single space.
                let mut had_ws = false;
                let mut had_break = false;
                // CSS Pseudo-elements L4 §5.1: first letter of this inline run hasn't been
                // split out yet. Passed through all collect_inline_segments calls in this loop.
                let mut need_first_letter = true;
                // CSS Pseudo-elements L4 §5.3: pre-compute ::first-line style once for this block.
                // BUG-341 S23: skipped outright on a sheet that never uses
                // `::first-line` as a selector subject — the cascade could only
                // return `None` there, and this runs per inline-content block.
                let first_line_style = if crate::style::sheet_targets_pseudo(sheet, viewport, dark_mode, "first-line") {
                    crate::style::compute_pseudo_element_style_cached(doc, id, "first-line", sheet, &style, viewport, dark_mode, counters.pseudo_cache())
                        .map(Box::new)
                } else {
                    None
                };
                // Track whether first_line_style has been assigned to the first InlineRun.
                let mut first_line_assigned = false;

                loop {
                    if i >= dom_children.len() {
                        break;
                    }
                    let cid = dom_children[i];
                    match &doc.get(cid).data {
                        // BUG-120: control-only text is skipped like whitespace-only,
                        // but contributes an inter-segment space only if it actually
                        // contains whitespace (a bare U+0001 is zero-advance in Edge).
                        NodeData::Text(s) if is_discardable_text(s, style.white_space) => {
                            had_ws |= s.chars().any(is_collapsible_whitespace);
                            had_break |= s.contains('\n');
                            i += 1;
                            continue;
                        }
                        NodeData::Comment(_) | NodeData::Doctype { .. } => {
                            i += 1;
                            continue;
                        }
                        _ => {}
                    }
                    if is_inline_content(doc, sheet, cid, &style, viewport, dark_mode, counters) {
                        // CSS §4.1.1 — collapsed whitespace between inline-level
                        // siblings becomes a single inter-word gap. Record it as a
                        // trailing space on the previous segment so wrap_inline_run
                        // inserts exactly one space at the boundary; without it,
                        // `<span>a</span> <span>b</span>` would join tightly.
                        if had_ws
                            && let Some(last) = pending.last_mut()
                            && !last.forced_break
                            && !last.style.white_space.preserves_whitespace()
                            && !last.text.ends_with(|c: char| is_wrap_whitespace(c))
                        {
                            let gap = super::segment_break::folded_gap(&last.text, had_break);
                            last.text.push(gap);
                        }
                        // BUG-1774: the previous sibling was an atomic inline, so
                        // `pending` is empty and the gap has no segment to trail.
                        // Lead the first new segment with it instead — the same path
                        // a bare ` foo` text node takes.
                        let lead_space = had_ws
                            && pending.is_empty()
                            && pending_escapes.is_empty()
                            && !row_items.is_empty();
                        let before = pending.len();
                        had_break = false;
                        collect_inline_segments(doc, sheet, cid, &style, viewport, &mut pending, &mut pending_escapes, flat, counters, registry, &mut need_first_letter, dark_mode);
                        if lead_space
                            && let Some(first) = pending.get_mut(before)
                            && !first.forced_break
                            && !first.style.white_space.preserves_whitespace()
                            && !first.text.starts_with(is_wrap_whitespace)
                        {
                            first.text.insert(0, ' ');
                        }
                        had_ws = false;
                        i += 1;
                    } else if is_atomic_inline_level(doc, sheet, cid, &style, viewport, dark_mode, counters)
                    {
                        if !pending.is_empty() || !pending_escapes.is_empty() {
                            let from = row_items.len();
                            split_inline_pieces(
                                doc, sheet, id, &style, viewport, flat, counters, registry,
                                dark_mode, prev_index,
                                std::mem::take(&mut pending),
                                std::mem::take(&mut pending_escapes),
                                &mut row_items,
                            );
                            assign_first_line_style(
                                &mut row_items[from..], &first_line_style, &mut first_line_assigned,
                            );
                        }
                        // Whitespace between inline-blocks → collapsed space gap.
                        if had_ws && !row_items.is_empty() {
                            let gap_style = anon_style(&style);
                            row_items.push(LayoutBox {
                                anchor_scroll: None, cv_hidden: Vec::new(),
                                node: id,
                                rect: Rect::ZERO,
                                used_padding: None, used_line_height: gap_style.font_size * gap_style.line_height,
                                grid_baselines: None,
                                fieldset_legend: None,
                                table_caption_inset: [0.0; 2],
                                clamp_clip: None,
                                subgrid_tracks: None, used_grid_tracks: None,
                                style: Arc::new(gap_style),
                                kind: BoxKind::InlineSpace,
                                children: vec![],
                                col_span: 1,
                                row_span: 1, svg_group_transform: None, scroll_x: 0.0, scroll_y: 0.0, dirty: Default::default(),
                                origin: BoxOrigin { node: Some(id), role: BoxRole::AnonymousInlineRun },
                            });
                        }
                        row_items.push(build_box_or_reuse(doc, sheet, cid, &style, viewport, flat, counters, registry, dark_mode, prev_index));
                        had_ws = false;
                        had_break = false;
                        i += 1;
                    } else if matches!(doc.get(cid).data, NodeData::Element { .. })
                        && probe_display(doc, sheet, cid, &style, viewport, dark_mode, counters)
                            == Display::None
                    {
                        // display:none не прерывает inline-контекст — CSS §9.2.4.
                        i += 1;
                    } else {
                        // CSS 2.1 §9.7: абсолютно/фиксированно позиционированный
                        // ребёнок прозрачен для строки — он НЕ разрывает inline-контекст
                        // (следующий inline остаётся в той же строке) и не занимает
                        // места. Его бокс встаёт в ряд как прозрачный участник, а
                        // статическую позицию (inline-курсор) запоминает InlineBlockRow
                        // (BUG-1470). Пробелы вокруг него схлопываются как будто его нет,
                        // поэтому `had_ws`/`had_break` здесь не сбрасываются. Float и
                        // блочный потомок, наоборот, обязаны разорвать ряд (§9.2.1.1/§9.7).
                        if super::inline_build::probe_abs_fixed(
                            doc, sheet, cid, &style, viewport, dark_mode, counters,
                        ) {
                            if !pending.is_empty() || !pending_escapes.is_empty() {
                                let from = row_items.len();
                                split_inline_pieces(
                                    doc, sheet, id, &style, viewport, flat, counters, registry,
                                    dark_mode, prev_index,
                                    std::mem::take(&mut pending),
                                    std::mem::take(&mut pending_escapes),
                                    &mut row_items,
                                );
                                assign_first_line_style(
                                    &mut row_items[from..], &first_line_style, &mut first_line_assigned,
                                );
                            }
                            row_items.push(build_box_or_reuse(
                                doc, sheet, cid, &style, viewport, flat, counters, registry,
                                dark_mode, prev_index,
                            ));
                            i += 1;
                        } else {
                            break;
                        }
                    }
                }
                if !pending.is_empty() || !pending_escapes.is_empty() {
                    let from = row_items.len();
                    split_inline_pieces(
                        doc, sheet, id, &style, viewport, flat, counters, registry,
                        dark_mode, prev_index,
                        std::mem::take(&mut pending),
                        std::mem::take(&mut pending_escapes),
                        &mut row_items,
                    );
                    assign_first_line_style(
                        &mut row_items[from..], &first_line_style, &mut first_line_assigned,
                    );
                }

                // CSS Pseudo-elements L4 §5.1 — apply ::first-letter style.
                // collect_inline_segments marks the first non-whitespace text segment
                // with PseudoKind::FirstLetter; split it here so wrap_inline_run uses
                // the override font metrics for both the letter and the remainder.
                let fl_pseudo = compute_pseudo_element_style_cached(
                    doc, id, "first-letter", sheet, &style, viewport, dark_mode, counters.pseudo_cache(),
                );
                // CSS Inline Layout L3 §5 — `initial-letter`. Effective value:
                // a ::first-letter pseudo `initial-letter` wins over the element's
                // own; `size > 1` activates the drop cap and supersedes the legacy
                // float-::first-letter path.
                let initial_letter = fl_pseudo
                    .as_ref()
                    .map(|p| (p.initial_letter_size, p.initial_letter_sink))
                    .filter(|(s, _)| *s > 1.0)
                    .or_else(|| {
                        (style.initial_letter_size > 1.0)
                            .then_some((style.initial_letter_size, style.initial_letter_sink))
                    });
                // ::first-letter / initial-letter target the block's first formatted
                // line, so only the inline group that opens the block qualifies.
                let first_group = children
                    .iter()
                    .all(|c| matches!(c.kind, BoxKind::Marker { .. }));
                if let Some((size, sink)) = initial_letter {
                    if first_group
                        && let Some(letter) = extract_initial_letter(
                            &mut row_items, &style, fl_pseudo.as_ref(), size, sink,
                        )
                    {
                        children.push(letter);
                    }
                } else if let Some(fl_style) = fl_pseudo {
                    // CSS Pseudo-elements L4 §5.2 — float ::first-letter → drop cap
                    // (BB-2): promote the letter to a block-level float sibling placed
                    // before the run.
                    if fl_style.float_side != FloatSide::None && first_group {
                        if let Some(letter) = extract_first_letter_float(&mut row_items, &fl_style) {
                            children.push(letter);
                        }
                    } else {
                        apply_first_letter_style(&mut row_items, fl_style, &style, viewport);
                    }
                }

                // BUG-728 / CSS 2.1 §9.2.1.1: блочно-уровневый бокс, всплывший
                // из inline-элемента, разрывает inline-контекст — контент до
                // него и после него образуют РАЗНЫЕ анонимные группы, а сам он
                // становится блочным сиблингом. Без escape-ов цикл вырождается
                // в прежнюю одну группу на весь ряд.
                let mut group: Vec<LayoutBox> = Vec::new();
                let flush_group = |group: &mut Vec<LayoutBox>, children: &mut Vec<LayoutBox>| {
                    match group.len() {
                        0 => {}
                        // Единственный чисто-текстовый run — без лишней обёртки.
                        1 if matches!(group[0].kind, BoxKind::InlineRun { .. }) => {
                            children.push(group.remove(0));
                        }
                        // Несколько элементов или inline-block → InlineBlockRow.
                        _ => {
                            children.push(anon_inline_block_row(id, &style, std::mem::take(group)));
                        }
                    }
                };
                for item in row_items.drain(..) {
                    if breaks_inline_row(&item) {
                        flush_group(&mut group, &mut children);
                        children.push(item);
                    } else {
                        group.push(item);
                    }
                }
                flush_group(&mut group, &mut children);
            } else {
                children.push(build_box_or_reuse(doc, sheet, child_id, &style, viewport, flat, counters, registry, dark_mode, prev_index));
                i += 1;
            }
        }
        // CSS Pseudo-elements L4 §4 — inject ::before / ::after for block-flow.
        // Only for Block / FlowRoot (not FormControl, not flex/grid item containers).
        if matches!(kind, BoxKind::Block | BoxKind::FlowRoot) {
            let before_ps =
                compute_pseudo_element_style_cached(doc, id, "before", sheet, &style, viewport, dark_mode, counters.pseudo_cache());
            let after_ps =
                compute_pseudo_element_style_cached(doc, id, "after", sheet, &style, viewport, dark_mode, counters.pseudo_cache());
            inject_pseudo(id, &mut children, before_ps, true, doc, viewport, counters, registry, false);
            inject_pseudo(id, &mut children, after_ps, false, doc, viewport, counters, registry, false);
            // CSS Lists L3 §2.1 — inject ::marker for list items.
            // ::marker comes before ::before in document order.
            if style.display == Display::ListItem {
                // BUG-1547: the marker number is the `list-item` counter (`<ol start>`, `reversed`,
                // `<li value>` fold into it in `apply_ua_list`); the sibling count is the fallback
                // for a node the counter walk left without a snapshot.
                let ordinal = counters
                    .counters(id)
                    .and_then(|snap| snap.get("list-item"))
                    .and_then(|stack| stack.last())
                    .copied()
                    .unwrap_or_else(|| li_ordinal(doc, id) as i32);
                inject_marker(id, &mut children, &style, ordinal,
                              doc, sheet, viewport, dark_mode, counters, registry);
            }
        }
        super::inline_build::give_leading_breaks_a_line(doc, &mut children);
        } // end else (non-item-container)
        // CSS Display L3 §7.2 — flatten display:contents boxes into this context.
        // Must run for ALL child-building paths (item-container and non-item-container)
        // because flex/grid/table children may include display:contents elements whose
        // Contents boxes must be unpacked before lay_out sees them.
        flatten_contents(&mut children);
        // CSS Overflow L5 — `::scroll-marker-group` / `::scroll-button()` are siblings of their
        // originating element, so they are injected into the parent's finished child list.
        if matches!(kind, BoxKind::Block | BoxKind::FlowRoot) {
            let cx = ScrollPseudoCx { host: id, doc, sheet, viewport, dark_mode, counters, registry };
            inject_all_scroll_pseudos(&cx, &style, &mut children);
        }
        // CSS 2.1 §17.2.1 — anonymous table boxes (BUG-1362).
        children = super::table_anon::fix_children(doc, id, &kind, &style, children);
    }

    // SVG root: build SVG shape children (separate from HTML box-tree flow).
    if let BoxKind::SvgRoot { view_box, .. } = &kind {
        let own_svg_size = svg_root_own_size(&style, view_box.as_ref(), viewport);
        children = build_svg_children(doc, sheet, id, &style, viewport, own_svg_size, flat, dark_mode);
    }

    // Read HTML colspan/rowspan attributes for table-cell elements.
    let (col_span, row_span) = if matches!(style.display, Display::TableColumn | Display::TableColumnGroup) {
        // HTML `span` на `<col>`/`<colgroup>`: число колонок таблицы, которое покрывает бокс.
        let sp = doc.get(id).get_attr("span").and_then(|v| v.parse::<u32>().ok()).unwrap_or(1).clamp(1, 1000);
        (sp, 1)
    } else if style.display == Display::TableCell {
        let cs = doc
            .get(id)
            .get_attr("colspan")
            .and_then(|v| v.parse::<u32>().ok())
            .unwrap_or(1)
            .max(1);
        let rs = doc
            .get(id)
            .get_attr("rowspan")
            .and_then(|v| v.parse::<u32>().ok())
            .unwrap_or(1)
            .max(1);
        (cs, rs)
    } else {
        (1, 1)
    };

    if let Some(author) = legend_author_display {
        Arc::make_mut(&mut style).display = author;
    }
    // CSS Containment L3 §4 — content-visibility: hidden suppresses the subtree: the box keeps its
    // own box and contributes no content (it is size-contained). The skipped children are not
    // dropped — `cv_hidden` carries them to the layout probe that answers geometry queries
    // (BUG-1400); every other tree walk sees an empty box.
    let cv_hidden = if style.content_visibility == crate::style::ContentVisibility::Hidden {
        std::mem::take(&mut children)
    } else {
        Vec::new()
    };
    // WebVTT §7.2 (VTT-RENDER-S6): контейнер cue в UA-тени `<video>` —
    // `div[data-lumen-vtt=container]`, роль ставит `Document::ua_vtt_role`
    // (срез S3). Отдельный `BoxRole::VttCueContainer` — маркер для
    // `finish_after_match`, который для такого бокса запускает обход
    // перекрытий cue-боксов (`box_tree::vtt_cues`); прочие узлы —
    // `BoxRole::Element` как раньше. Стоимость проверки — отказ по
    // принадлежности светлому дереву (`ua_vtt_role` возвращает `None`) для
    // каждого элемента обычных страниц.
    let role = if matches!(doc.ua_vtt_role(id), Some((lumen_dom::UaVttRole::Container, _))) {
        BoxRole::VttCueContainer
    } else {
        BoxRole::Element
    };
    let fieldset_legend = if is_fieldset_element(doc, id) && cv_hidden.is_empty() {
        rendered_legend_index(doc, &children).map(|idx| FieldsetLegend {
            idx,
            node: children[idx].node,
            placed: false,
            border_inset: 0.0,
            content_offset: 0.0,
        })
    } else {
        None
    };
    LayoutBox {
        anchor_scroll: None, cv_hidden,
        node: id,
        rect: Rect::ZERO,
        used_padding: None, used_line_height: style.font_size * style.line_height,
        grid_baselines: None,
        fieldset_legend,
        table_caption_inset: [0.0; 2],
        clamp_clip: None,
        subgrid_tracks: None, used_grid_tracks: None,
        style,
        kind,
        children,
        col_span,
        row_span,
        svg_group_transform: None, scroll_x: 0.0, scroll_y: 0.0, dirty: Default::default(),
        origin: BoxOrigin { node: Some(id), role },
    }
}


/// HTML Rendering §15.5.4 — a `<textarea>`'s `rows`/`cols` as a positive
/// integer. Zero is "not a valid non-negative integer greater than zero" and
/// leaves the UA size in place, same as an unparsable or absent attribute
/// (Chrome: `rows="0"`, `"-1"` and `"abc"` all size like no `rows` at all).
fn textarea_attr_count(attr: Option<&str>) -> Option<u32> {
    match lumen_dom::attr_int::reflect_unsigned_long(attr, 0) {
        0 => None,
        n => Some(n),
    }
}
