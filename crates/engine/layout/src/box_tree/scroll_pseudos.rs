//! CSS Overflow L5 scroll pseudo-elements: `::scroll-marker-group`, `::scroll-marker` and
//! `::scroll-button()` box generation.
//!
//! Unlike `::before`/`::after`, none of them is a *child* of its originating element:
//! `::scroll-marker-group` and `::scroll-button()` are **siblings** of the originating box (the
//! group before or after it by `scroll-marker-group`, the buttons before it), and
//! `::scroll-marker` is a child of the group of its nearest *scroll-marker container* (the
//! nearest element with `scroll-marker-group` other than `none`). The pass therefore runs over
//! the finished `children` list of a parent, where every child's own subtree already exists.
//!
//! The root element has no parent to be a sibling in: its group and buttons are the first/last
//! children of its own box ([`inject_root_scroll_pseudos`]).
//!
//! Gaps: targets that are inline-level (`InlineRun` segments, boxes inside an `InlineBlockRow`)
//! and `scroll-target-group: auto` implicit targets generate no marker.

use super::*;

use std::collections::HashMap;

use crate::style::{Overflow, ScrollMarkerGroupPlacement, WritingMode};

/// What the pass needs from the build context — the same values `build_box_inner` holds.
pub(super) struct ScrollPseudoCx<'a> {
    /// The element whose child list is being processed. Sibling pseudo boxes carry *its* id as
    /// `LayoutBox::node` (like anonymous wrappers) and the originating element only in
    /// `origin.node`: they precede the originating box in tree order, and every "first box of a
    /// node" lookup (computed styles, geometry, hit testing) must keep finding the element's own box.
    pub host: NodeId,
    pub doc: &'a Document,
    pub sheet: &'a Stylesheet,
    pub viewport: Size,
    pub dark_mode: bool,
    pub counters: &'a CounterMap,
    pub registry: &'a CounterStyleRegistry,
}

/// One ancestor on the path from a scroll-marker container down to the candidate target.
#[derive(Clone, Copy)]
struct Anc {
    is_container: bool,
    /// `position` other than `static` — the containing block of absolutely positioned boxes.
    positioned: bool,
    /// The containing block of `position: fixed` boxes (transform, filter, layout/paint containment).
    fixed_cb: bool,
}

impl Anc {
    fn of(style: &ComputedStyle) -> Self {
        let fixed_cb = !style.transform.is_empty()
            || !style.filter.is_empty()
            || style.contain.0 & (ContainFlags::LAYOUT.0 | ContainFlags::PAINT.0) != 0;
        Anc {
            // Маркер-контейнер — только scroll container: `scroll-marker-group`
            // на обычном блоке группы не образует (WPT `scroll-marker-group-010`).
            is_container: style.scroll_marker_group.is_some() && is_scroll_container_style(style),
            positioned: style.position != Position::Static || fixed_cb,
            fixed_cb,
        }
    }
}

/// Both passes for one finished child list. Out of line on purpose: `build_box_inner` recurses once
/// per tree level, so code that only matters for a few boxes stays out of its stack frame.
#[inline(never)]
pub(super) fn inject_all_scroll_pseudos(cx: &ScrollPseudoCx, style: &ComputedStyle, children: &mut Vec<LayoutBox>) {
    inject_scroll_pseudos(cx, style, children);
    if cx.doc.document_element() == Some(cx.host) {
        inject_root_scroll_pseudos(cx, style, children);
    }
}

/// Inserts `::scroll-marker-group` and `::scroll-button()` siblings around the element boxes of
/// `children` that have them. `parent_style` is the style of the box owning `children`.
pub(super) fn inject_scroll_pseudos(
    cx: &ScrollPseudoCx,
    parent_style: &ComputedStyle,
    children: &mut Vec<LayoutBox>,
) {
    let root = cx.doc.document_element();
    let is_target = |c: &LayoutBox| is_target_box(c) && c.origin.node != root;
    let any_group = children
        .iter()
        .any(|c| is_target(c) && c.style.scroll_marker_group.is_some() && is_scroll_container_style(&c.style));
    let buttons = crate::style::sheet_targets_pseudo(cx.sheet, cx.viewport, cx.dark_mode, "scroll-button");
    if !any_group && !buttons {
        return;
    }
    let blockify = matches!(
        parent_style.display,
        Display::Flex | Display::InlineFlex | Display::Grid | Display::InlineGrid
    );
    let markers_styled = crate::style::sheet_targets_pseudo(cx.sheet, cx.viewport, cx.dark_mode, "scroll-marker");
    let old = std::mem::take(children);
    let mut out: Vec<LayoutBox> = Vec::with_capacity(old.len() + 2);
    for child in old {
        if !is_target(&child) {
            out.push(child);
            continue;
        }
        let node = child.origin.node.unwrap_or(child.node);
        let mut before: Vec<LayoutBox> = Vec::new();
        let mut after: Vec<LayoutBox> = Vec::new();
        let mut group_after = None;
        let group = if is_scroll_container_style(&child.style) {
            child
                .style
                .scroll_marker_group
                .and_then(|g| {
                    build_group(cx, node, &child.style, &child.children, markers_styled).map(|b| (g.placement, b))
                })
        } else {
            None
        };
        if let Some((placement, g)) = group {
            match placement {
                ScrollMarkerGroupPlacement::Before => before.push(g),
                ScrollMarkerGroupPlacement::After => group_after = Some(g),
            }
        }
        if buttons {
            // CSS Overflow L5 §3.2 + WPT (`scroll-button-and-scroll-marker-not-in-event-path`,
            // `scroll-buttons-enabled-ref`, `relative-box-order-of-pseudo-elements-ref`):
            // кнопки — внешние боксы сразу за элементом (после его `::after`), группа —
            // перед (`before`) или за (`after`) всей тройкой: `before` даёт
            // [group][el][buttons], `after`/нет группы — [el][buttons][group]. Кнопки идут
            // в порядке block-start, inline-start, inline-end, block-end (`BUTTONS`).
            let states = button_states(node, &child.style);
            let _guard = crate::scroll_state::install_scroll_button_states(states);
            let btns: Vec<LayoutBox> = BUTTONS
                .iter()
                .filter_map(|&kind| build_button(cx, node, &child.style, kind))
                .collect();
            drop(_guard);
            after.extend(btns);
        }
        if let Some(g) = group_after {
            after.push(g);
        }
        out.extend(group_inline_levels(cx.host, parent_style, before, blockify));
        out.push(child);
        out.extend(group_inline_levels(cx.host, parent_style, after, blockify));
    }
    *children = out;
}

/// The root element's own group and buttons (CSS Overflow L5 §scroll-marker-group: «the root
/// element has no parent to be a sibling in»): the group becomes the first (`before`) or last
/// (`after`) child of the root box, the buttons the first children behind a `before` group.
/// `children` is the finished child list of the root element's box.
pub(super) fn inject_root_scroll_pseudos(cx: &ScrollPseudoCx, style: &ComputedStyle, children: &mut Vec<LayoutBox>) {
    let buttons = crate::style::sheet_targets_pseudo(cx.sheet, cx.viewport, cx.dark_mode, "scroll-button");
    if style.scroll_marker_group.is_none() && !buttons {
        return;
    }
    let markers_styled = crate::style::sheet_targets_pseudo(cx.sheet, cx.viewport, cx.dark_mode, "scroll-marker");
    let blockify = matches!(
        style.display,
        Display::Flex | Display::InlineFlex | Display::Grid | Display::InlineGrid
    );
    let mut before: Vec<LayoutBox> = Vec::new();
    let mut after: Vec<LayoutBox> = Vec::new();
    if let Some(g) = style.scroll_marker_group
        && let Some(b) = build_group(cx, cx.host, style, children, markers_styled)
    {
        if g.placement == ScrollMarkerGroupPlacement::Before {
            before.push(b);
        } else {
            after.push(b);
        }
    }
    if buttons {
        let states = button_states(cx.host, style);
        let _guard = crate::scroll_state::install_scroll_button_states(states);
        for kind in BUTTONS {
            if let Some(b) = build_button(cx, cx.host, style, kind) {
                before.push(b);
            }
        }
    }
    let before = group_inline_levels(cx.host, style, before, blockify);
    let after = group_inline_levels(cx.host, style, after, blockify);
    children.splice(0..0, before);
    children.extend(after);
}

const BUTTONS: [PseudoKind; 4] = [
    PseudoKind::ScrollButtonBlockStart,
    PseudoKind::ScrollButtonInlineStart,
    PseudoKind::ScrollButtonInlineEnd,
    PseudoKind::ScrollButtonBlockEnd,
];

/// CSS Overflow L5 — образует ли `style` scroll container: `Hidden`/`Scroll`/`Auto` на любой
/// оси; `Visible` и `Clip` scroll-контейнера не дают (тот же критерий, что у
/// [`button_axis_scrollable`] и комментарий к [`Overflow`] в `style/values/typography.rs`).
/// Свойство `scroll-marker-group`/`::scroll-button()` на не-scroll-container ничего не
/// генерирует (WPT `scroll-marker-group-010`, `scroll-marker-group-006`).
pub(super) fn is_scroll_container_style(style: &ComputedStyle) -> bool {
    [style.used_overflow_x(), style.used_overflow_y()]
        .iter()
        .any(|o| matches!(o, Overflow::Hidden | Overflow::Scroll | Overflow::Auto))
}

/// The principal box of an element that can carry sibling pseudo-elements.
fn is_target_box(b: &LayoutBox) -> bool {
    b.origin.role == BoxRole::Element
        && b.origin.node.is_some()
        && matches!(b.kind, BoxKind::Block | BoxKind::FlowRoot | BoxKind::Table)
}

/// The flow-relative and the physical keyword a `::scroll-button()` box answers to for the
/// originating element's writing mode and direction (`("block-end", "down")` in horizontal-tb).
pub(crate) fn button_keywords(kind: PseudoKind, style: &ComputedStyle) -> (&'static str, &'static str) {
    let horizontal = style.writing_mode == WritingMode::HorizontalTb;
    let lr = matches!(style.writing_mode, WritingMode::VerticalLr | WritingMode::SidewaysLr);
    let rtl = style.direction == Direction::Rtl;
    match kind {
        PseudoKind::ScrollButtonBlockStart => {
            ("block-start", if horizontal { "up" } else if lr { "left" } else { "right" })
        }
        PseudoKind::ScrollButtonBlockEnd => {
            ("block-end", if horizontal { "down" } else if lr { "right" } else { "left" })
        }
        PseudoKind::ScrollButtonInlineStart => (
            "inline-start",
            match (horizontal, rtl) {
                (true, false) => "left",
                (true, true) => "right",
                (false, false) => "up",
                (false, true) => "down",
            },
        ),
        _ => (
            "inline-end",
            match (horizontal, rtl) {
                (true, false) => "right",
                (true, true) => "left",
                (false, false) => "down",
                (false, true) => "up",
            },
        ),
    }
}

/// CSS Overflow L5 §3.2 — is the `::scroll-button()` pseudo box `b` enabled,
/// i.e. can its scroll container still scroll toward the button's direction?
/// `edges` — [`crate::scroll_state::scroll_state_edges`] of the tree `b`
/// belongs to (computed once by the caller). Used by focus navigation and
/// activation to skip/ignore `:disabled` buttons: they are not focusable
/// and do not scroll (WPT `scroll-button-disabled-no-focus`,
/// `scroll-buttons-disabled-snapping`). Unknown data counts as enabled.
pub fn scroll_button_box_enabled(
    edges: &HashMap<u32, crate::style::EdgeFlags>,
    b: &LayoutBox,
) -> bool {
    let Some(node) = b.origin.node else {
        return true;
    };
    if !matches!(
        b.origin.role,
        BoxRole::Pseudo(
            PseudoKind::ScrollButtonBlockStart
                | PseudoKind::ScrollButtonInlineStart
                | PseudoKind::ScrollButtonInlineEnd
                | PseudoKind::ScrollButtonBlockEnd
        )
    ) {
        return true;
    }
    let kind = match b.origin.role {
        BoxRole::Pseudo(k) => k,
        _ => return true,
    };
    let (_, physical) = button_keywords(kind, &b.style);
    let Some(code) = crate::scroll_state::scroll_dir_code(physical) else {
        return true;
    };
    let idx = match code {
        crate::scroll_state::DIR_UP => 0,
        crate::scroll_state::DIR_RIGHT => 1,
        crate::scroll_state::DIR_DOWN => 2,
        crate::scroll_state::DIR_LEFT => 3,
        _ => return true,
    };
    edges
        .get(&node.raw())
        .map(|e| e.0[idx])
        // Пустая таблица — данных о прокрутке нет вовсе (нет вьюпорта),
        // считаем кнопку активной; НЕпустая без узла — контейнер не является
        // scroll-контейнером (`overflow: visible` и т.п.), кнопка `:disabled`.
        .unwrap_or(edges.is_empty())
}

/// Та же проверка, что [`scroll_button_box_enabled`], но по аргументам —
/// shell знает `kind`/container, но не сам псевдо-бокс (клик-диспетч).
pub fn scroll_button_dir_enabled(
    edges: &HashMap<u32, crate::style::EdgeFlags>,
    node: lumen_dom::NodeId,
    kind: PseudoKind,
    style: &ComputedStyle,
) -> bool {
    let (_, physical) = button_keywords(kind, style);
    let Some(code) = crate::scroll_state::scroll_dir_code(physical) else {
        return true;
    };
    let idx = match code {
        crate::scroll_state::DIR_UP => 0,
        crate::scroll_state::DIR_RIGHT => 1,
        crate::scroll_state::DIR_DOWN => 2,
        crate::scroll_state::DIR_LEFT => 3,
        _ => return true,
    };
    edges
        .get(&node.raw())
        .map(|e| e.0[idx])
        .unwrap_or(edges.is_empty())
}

/// The request string for a `::scroll-button()` box: every spelling it answers to.
fn button_request(kind: PseudoKind, style: &ComputedStyle) -> String {
    let (logical, physical) = button_keywords(kind, style);
    format!("scroll-button({logical}|{physical})")
}

/// «Можно ли ещё прокрутить контейнер в сторону кнопки» для всех четырёх
/// `::scroll-button()` узла — `(NodeId::raw(), направление)` → bool, для
/// `install_scroll_button_states`. По подсказкам прошлой раскладки, когда
/// они есть; без них — по `overflow` стиля (потенциально прокручиваемая ось).
fn button_states(node: NodeId, style: &ComputedStyle) -> HashMap<(u32, u8), bool> {
    let mut map = HashMap::with_capacity(BUTTONS.len());
    for &kind in &BUTTONS {
        let (_, physical) = button_keywords(kind, style);
        let Some(code) = crate::scroll_state::scroll_dir_code(physical) else {
            continue;
        };
        map.insert((node.raw(), code), button_can_scroll(node, physical, style));
    }
    map
}

/// Ещё ли есть куда прокручивать контейнер `node` в физическую сторону
/// `physical` (`"up"`/`"down"`/`"left"`/`"right"`).
fn button_can_scroll(node: NodeId, physical: &str, style: &ComputedStyle) -> bool {
    if let Some(edges) = crate::scroll_state::hinted_scroll_edges(node) {
        // EdgeFlags — [top, right, bottom, left].
        let idx = match physical {
            "up" => 0,
            "right" => 1,
            "down" => 2,
            "left" => 3,
            _ => return true,
        };
        return edges.0[idx];
    }
    let axis = match physical {
        "up" | "down" => style.overflow_y,
        _ => style.overflow_x,
    };
    matches!(axis, Overflow::Scroll | Overflow::Auto | Overflow::Hidden)
}

fn build_button(cx: &ScrollPseudoCx, node: NodeId, style: &ComputedStyle, kind: PseudoKind) -> Option<LayoutBox> {
    let request = button_request(kind, style);
    let ps = compute_pseudo_element_style_cached(cx.doc, node, &request, cx.sheet, style, cx.viewport, cx.dark_mode, cx.counters.pseudo_cache())?;
    if !matches!(ps.content, Content::Items(_)) {
        return None;
    }
    Some(pseudo_box(cx, node, ps, kind, vec![]))
}

/// The `::scroll-marker-group` of `container` with its markers. A group that is `display: none`,
/// or empty and unstyled, is a `BoxKind::Skip` box: nothing renders, but `getComputedStyle` still
/// finds its computed values (CSSOM: an ungenerated pseudo-element resolves to the computed value).
fn build_group(
    cx: &ScrollPseudoCx,
    node: NodeId,
    cstyle: &ComputedStyle,
    cchildren: &[LayoutBox],
    markers_styled: bool,
) -> Option<LayoutBox> {
    let mut ps = compute_pseudo_element_style_cached(
        cx.doc, node, "scroll-marker-group", cx.sheet, cstyle, cx.viewport, cx.dark_mode, cx.counters.pseudo_cache(),
    )?;
    // CSS Overflow L5 §3.1.4: UA-стиль `::scroll-marker-group { contain: size
    // !important }` — авторское `contain` его не отменяет (WPT
    // `scroll-marker-007`: `fit-content` не должен учитывать маркеры).
    // Layout containment добавлен к spec-тексту: abspos/fixed маркеры внутри
    // группы получают её как containing block (WPT `scroll-marker-008`/`009`).
    ps.contain.0 |= ContainFlags::SIZE.0 | ContainFlags::LAYOUT.0;
    let blockify = matches!(
        ps.display,
        Display::Flex | Display::InlineFlex | Display::Grid | Display::InlineGrid
    );
    let markers = if markers_styled && ps.display != Display::None {
        collect_markers(cx, node, cstyle, cchildren, blockify)
    } else {
        vec![]
    };
    let hidden = ps.display == Display::None
        || (markers.is_empty() && ps.display == Display::Block && ps.width.is_none() && ps.height.is_none());
    let items = group_inline_levels(cx.host, &ps, markers, blockify);
    let mut b = pseudo_box(cx, node, ps, PseudoKind::ScrollMarkerGroup, items);
    if hidden {
        b.kind = BoxKind::Skip;
    }
    Some(b)
}

/// `::scroll-marker` box for one target. `display: inline` (the initial value —
/// Chromium wraps such markers in an anonymous block rather than blockifying
/// them) joins the group's inline formatting as an `InlineRun` child, so its
/// text baseline-aligns exactly like ordinary inline content; every other
/// display stays an atomic/block box through [`pseudo_box`].
fn scroll_marker_box(cx: &ScrollPseudoCx, target: NodeId, mut ps: ComputedStyle, blockify: bool) -> LayoutBox {
    if !blockify && ps.display == Display::Inline {
        let segs = super::inline_build::content_to_inline_segments_as(
            &ps,
            cx.doc,
            target,
            QuoteSlot::ScrollMarker,
            PseudoKind::ScrollMarker,
            cx.viewport,
            cx.counters,
            cx.registry,
        );
        if !segs.is_empty() {
            let mut run = anon_inline_run(cx.host, &ps, segs, BoxRole::Pseudo(PseudoKind::ScrollMarker));
            run.origin.node = Some(target);
            return run;
        }
    }
    if blockify {
        // Flex/grid item: an inline-level marker is blockified (CSS 2.1 §9.7).
        ps.display = Display::Block;
    }
    pseudo_box(cx, target, ps, PseudoKind::ScrollMarker, vec![])
}

/// `::scroll-marker` boxes (tree order) of every target whose nearest marker container is
/// `container` (CSS Overflow L5 §scroll-marker): in-flow targets belong to the nearest container
/// ancestor, absolutely positioned ones to the nearest container at their containing block's level
/// or above, fixed ones likewise relative to their (transform/filter/containment) containing
/// block — a fixed box without such an ancestor belongs to no group.
fn collect_markers(cx: &ScrollPseudoCx, node: NodeId, cstyle: &ComputedStyle, cchildren: &[LayoutBox], blockify: bool) -> Vec<LayoutBox> {
    let mut out = Vec::new();
    // `chain[0]` is the container itself; `chain[i]` the element ancestors below it.
    // Each stack entry carries the *effective* ancestor chain for its box: out-of-flow
    // (`absolute`/`fixed`) subtrees are re-rooted at their containing block — ancestors
    // between the container and the CB do not contain the box, so their scroll-marker
    // groups must not claim its markers (WPT `scroll-marker-005`..`009`).
    let root_chain = std::rc::Rc::new(vec![Anc::of(cstyle)]);
    // Pre-order walk; the `Rc` chain is shared by all children of one parent.
    let mut stack: Vec<(&LayoutBox, std::rc::Rc<Vec<Anc>>)> =
        cchildren.iter().rev().map(|c| (c, std::rc::Rc::clone(&root_chain))).collect();
    while let Some((b, chain)) = stack.pop() {
        if matches!(b.origin.role, BoxRole::Pseudo(_) | BoxRole::ListMarker) {
            continue;
        }
        let is_element = b.origin.role == BoxRole::Element && b.origin.node.is_some();
        let child_chain = if is_element {
            if owned_by_root(&chain, &b.style) {
                let target = b.origin.node.unwrap_or(node);
                if let Some(ps) = compute_pseudo_element_style_cached(
                    cx.doc, target, "scroll-marker", cx.sheet, &b.style, cx.viewport, cx.dark_mode, cx.counters.pseudo_cache(),
                ) && matches!(ps.content, Content::Items(_))
                    && ps.display != Display::None
                {
                    out.push(scroll_marker_box(cx, target, ps, blockify));
                }
            }
            let mut v = (*chain).clone();
            let anc = Anc::of(&b.style);
            match b.style.position {
                Position::Absolute => match v.iter().rposition(|a| a.positioned) {
                    Some(p) => {
                        v.truncate(p + 1);
                        v.push(anc);
                        std::rc::Rc::new(v)
                    }
                    // CB выше контейнера — всё поддерево принадлежит внешним группам.
                    None => continue,
                },
                Position::Fixed => match v.iter().rposition(|a| a.fixed_cb) {
                    Some(p) => {
                        v.truncate(p + 1);
                        v.push(anc);
                        std::rc::Rc::new(v)
                    }
                    None => continue,
                },
                _ => {
                    v.push(anc);
                    std::rc::Rc::new(v)
                }
            }
        } else {
            std::rc::Rc::clone(&chain)
        };
        for c in b.children.iter().rev() {
            stack.push((c, std::rc::Rc::clone(&child_chain)));
        }
    }
    out
}

/// Whether a box with `style`, below the ancestors `chain` (`chain[0]` = the container whose
/// markers are collected), belongs to `chain[0]` rather than to a nested container.
fn owned_by_root(chain: &[Anc], style: &ComputedStyle) -> bool {
    let no_container_in = |upto: usize| !chain[1..=upto.min(chain.len() - 1)].iter().any(|a| a.is_container);
    match style.position {
        Position::Absolute => match chain.iter().rposition(|a| a.positioned) {
            Some(p) => no_container_in(p),
            None => false,
        },
        Position::Fixed => match chain.iter().rposition(|a| a.fixed_cb) {
            Some(a) => no_container_in(a),
            None => false,
        },
        _ => no_container_in(chain.len() - 1),
    }
}

/// Builds a block-container pseudo box originating from `node`; `extra` are the children that go in
/// front of the generated-content run (the group passes its markers as `extra`).
fn pseudo_box(cx: &ScrollPseudoCx, node: NodeId, ps: ComputedStyle, kind: PseudoKind, extra: Vec<LayoutBox>) -> LayoutBox {
    let segs = super::inline_build::content_to_inline_segments_as(
        &ps,
        cx.doc,
        node,
        // `::scroll-marker` читает свой снапшот счётчиков (`counters::probe_scroll_marker`),
        // а не `::before` слота origin-элемента; группа и кнопки остаются на `Before`.
        if kind == PseudoKind::ScrollMarker { QuoteSlot::ScrollMarker } else { QuoteSlot::Before },
        kind,
        cx.viewport,
        cx.counters,
        cx.registry,
    );
    let mut children = extra;
    if !segs.is_empty() {
        // The run keeps `cx.host` as `node` (first-box lookups), but its
        // `origin.node` is the pseudo-element's OWN originating element —
        // for scroll controls that is the scroll target/container `node`,
        // not the parent `host` the sibling pseudo box carries. Hit-testing
        // reads `origin.node` for `PseudoHit.origin`, and activation
        // (scroll-to-target, focus) must resolve the real originating node.
        let mut run = anon_inline_run(cx.host, &ps, segs, BoxRole::Pseudo(kind));
        run.origin.node = Some(node);
        children.push(run);
    }
    LayoutBox {
        anchor_scroll: None, cv_hidden: Vec::new(),
        node: cx.host,
        rect: Rect::ZERO,
        used_padding: None, used_line_height: ps.font_size * ps.line_height,
        grid_baselines: None,
        fieldset_legend: None,
        table_caption_inset: [0.0; 2],
        clamp_clip: None,
        subgrid_tracks: None, used_grid_tracks: None,
        style: Arc::new(ps),
        kind: BoxKind::Block,
        children,
        col_span: 1,
        row_span: 1, svg_group_transform: None, scroll_x: 0.0, scroll_y: 0.0, dirty: Default::default(),
        origin: BoxOrigin { node: Some(node), role: BoxRole::Pseudo(kind) },
    }
}

/// Wraps runs of inline-level pseudo boxes into an `InlineBlockRow` (unless the container is a
/// flex/grid one, where every box is an item); an `inline` box is laid out as `inline-block`.
fn group_inline_levels(
    host: NodeId,
    container_style: &ComputedStyle,
    boxes: Vec<LayoutBox>,
    blockify: bool,
) -> Vec<LayoutBox> {
    if blockify {
        return boxes;
    }
    // `contain` не наследуется (CSS Containment L3 §3): анонимные строки группы —
    // артефакт layout, а не потомки в смысле containment. `contain: size` группы
    // (UA `::scroll-marker-group`) клонировался бы в `anon_style` и обнулял
    // вклад маркеров в её же shrink-to-fit ширину (abspos/fixed группа,
    // WPT `root-scroll-marker`): для out-of-flow группы UA-contain:size
    // обходится в `size_contained_content_width`, но строка всё равно
    // измерялась бы как contained. Снимаем size-флаги только с обёрток.
    let mut row_style;
    let container_style = if container_style.contain.0
        & (crate::style::ContainFlags::SIZE.0 | crate::style::ContainFlags::INLINE_SIZE.0)
        != 0
    {
        row_style = container_style.clone();
        row_style.contain.0 &= !(crate::style::ContainFlags::SIZE.0
            | crate::style::ContainFlags::INLINE_SIZE.0);
        &row_style
    } else {
        container_style
    };
    // EXPERIMENT: all-inline markers merge into one InlineRun (normal IFC
    // behaviour for adjacent inline content) instead of an InlineBlockRow.
    if !boxes.is_empty()
        && boxes.iter().all(|b| {
            matches!(&b.kind, BoxKind::InlineRun { lines, .. } if lines.is_empty())
        })
    {
        let mut segs = Vec::new();
        for mut b in boxes {
            if let BoxKind::InlineRun { segments, .. } = &mut b.kind {
                segs.append(segments);
            }
        }
        // Слитый прогон — обычный анонимный inline-контент: цель каждого
        // маркера несёт `source_node`/`pseudo_kind` его сегментов
        // (`scroll_marker_relations` и hit-test читают их оттуда).
        return vec![super::inline_build::anon_inline_run(
            host,
            container_style,
            segs,
            BoxRole::AnonymousInlineRun,
        )];
    }
    let mut out = Vec::with_capacity(boxes.len());
    let mut row: Vec<LayoutBox> = Vec::new();
    for mut b in boxes {
        // `InlineRun`/`InlineSpace` — уже inline-контент (inline-level
        // `::scroll-marker`): участник текущей строки как есть, без
        // blockify в atomic inline-level бокс.
        if matches!(b.kind, BoxKind::InlineRun { .. } | BoxKind::InlineSpace) {
            row.push(b);
            continue;
        }
        // CSS 2.1 §9.7: an out-of-flow box is blockified and takes no part in a line.
        // Floats are out of flow for line layout too — they become float boxes of
        // the group, not members of an `InlineBlockRow` (WPT `scroll-marker-group-015`).
        let out_of_flow = match b.style.position {
            Position::Absolute | Position::Fixed => true,
            _ => b.style.float_side != FloatSide::None,
        };
        if out_of_flow {
            if matches!(b.style.display, Display::Inline | Display::InlineBlock) {
                Arc::make_mut(&mut b.style).display = Display::Block;
            }
            if !row.is_empty() {
                out.push(anon_inline_block_row(host, container_style, std::mem::take(&mut row)));
            }
            out.push(b);
            continue;
        }
        if matches!(
            b.style.display,
            Display::Inline | Display::InlineBlock | Display::InlineFlex | Display::InlineGrid
        ) {
            if b.style.display == Display::Inline {
                Arc::make_mut(&mut b.style).display = Display::InlineBlock;
            }
            row.push(b);
        } else {
            if !row.is_empty() {
                out.push(anon_inline_block_row(host, container_style, std::mem::take(&mut row)));
            }
            out.push(b);
        }
    }
    if !row.is_empty() {
        out.push(anon_inline_block_row(host, container_style, row));
    }
    out
}
