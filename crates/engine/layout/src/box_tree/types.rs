use super::*;

/// Used track sizes (px, in layout space) and line names of both axes of a grid container; see
/// [`LayoutBox::used_grid_tracks`]. `*_names` has `tracks + 1` groups, or is empty when the axis has no names.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct UsedGridTracks {
    pub cols: Vec<f32>,
    pub rows: Vec<f32>,
    pub col_names: Vec<Vec<String>>,
    pub row_names: Vec<Vec<String>>,
}

/// One scroll container whose offset an anchor-positioned box follows; see
/// [`LayoutBox::anchor_scroll`].
#[derive(Debug, Clone, PartialEq)]
pub struct AnchorScroller {
    /// Node of the scroll container (the `PushScrollLayer::id` is its `index()`).
    pub node: NodeId,
    /// The container's current `scroll_x` / `scroll_y`, refreshed by
    /// [`crate::refresh_anchor_scroll`] whenever a scroll position changes.
    pub x: f32,
    pub y: f32,
    /// Whether the box follows the container's horizontal / vertical scrolling: an axis whose
    /// insets name another anchor stays put (`x` / `y` stay `0.0`).
    pub follow_x: bool,
    pub follow_y: bool,
}

/// CSS Anchor Positioning L1 §4.3 «Scroll Adjustment» — the scroll containers between an
/// anchor and the containing block of the box positioned against it. Their scroll offsets
/// move the anchor on screen without a relayout, so the positioned box paints under the same
/// translation. Outermost container first.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct AnchorScroll {
    pub scrollers: Vec<AnchorScroller>,
    /// ANCHOR-SCROLL-3-S3: a `position: fixed` box whose anchor is page content (not itself
    /// fixed) paints as part of the page and scrolls with it instead of being a viewport
    /// overlay — `scrollers` may be empty, the page scroll is the renderer's own.
    pub page: bool,
}

impl AnchorScroll {
    /// Sum of the offsets, i.e. the vector the box is displaced by is its negation.
    pub fn total(&self) -> (f32, f32) {
        self.scrollers.iter().fold((0.0, 0.0), |(x, y), s| (x + s.x, y + s.y))
    }
}

#[derive(Debug)]
pub struct LayoutBox {
    pub node: NodeId,
    /// Border-box rectangle: (x, y) is the top-left corner after margin,
    /// (width, height) includes padding + border but NOT margin.
    pub rect: Rect,
    /// Computed style of this box, shared with the cascade cache
    /// (`CounterMap::styles`) and with every previous-frame tree that still
    /// holds it, behind copy-on-write.
    ///
    /// BUG-341 S12: this used to be an owned `ComputedStyle` — a 3.2 KB,
    /// 302-field struct with ~30 heap-allocated fields. Every box therefore
    /// paid a deep copy in `build_box` (from the cascade cache), a second one
    /// in `lay_out_inner` (which snapshots the style to dodge the borrow
    /// checker), and a third in every whole-tree `clone()` the incremental
    /// pipeline does per frame to persist `prev`. Measured on `CC12_HOVER`:
    /// 1.2 ms of `lay_out`'s 3.7 ms, plus 1.5 ms of per-cycle bookkeeping.
    /// Behind an `Arc` all three become refcount bumps, and the handful of
    /// passes that genuinely rewrite a used value (`font-size-adjust`, flex
    /// item stretch, container queries) take the copy via
    /// [`std::sync::Arc::make_mut`] on exactly the boxes they touch.
    ///
    /// Reads are unchanged: `Arc` derefs to `ComputedStyle`, so `b.style.field`
    /// and `&b.style` (coerced to `&ComputedStyle`) both still work.
    pub style: Arc<ComputedStyle>,
    /// Used line-height in px (CSS2 §10.8.1) — `style.font_size *
    /// style.line_height` for an explicit `<number>`/`<length>`, or the box's
    /// real font metrics (`ascent + descent + lineGap`) when `line-height:
    /// normal` (FONTLOAD-14, BUG-467). Lives on `LayoutBox` rather than
    /// `style` deliberately: `style` is `Arc`-shared with the cascade cache
    /// (BUG-341 S12), and `normal` being the default line-height, writing the
    /// resolved value into it would force `Arc::make_mut` to deep-copy nearly
    /// every box's style. Set once per layout pass by the whole-tree walk
    /// [`box_tree::entry::resolve_used_line_height`] (measurer-driven, so it
    /// cannot run at box-build time); defaults to the flat `font_size *
    /// line_height` approximation at construction, for paths that build a
    /// `LayoutBox` without ever calling into that pass (tests, ad-hoc
    /// fixtures).
    pub used_line_height: f32,
    /// BUG-1345 — used `[top, right, bottom, left]` padding of a replaced box (`<img>`, `<video>`, …) in px,
    /// when any side is `em`/`rem`/`%`. Paint places the bitmap in the content box and cannot resolve those
    /// units itself (`Length::px()` answers 0 for them; `%` needs the containing block). `None` — all sides
    /// are `px`, read them from `style`. Lives here, not in `style`: `style` is `Arc`-shared (see `used_line_height`).
    pub used_padding: Option<[f32; 4]>,
    /// CSS Grid L1 §6.1 — первая и последняя базовая линия grid-контейнера,
    /// от верхней кромки его border box. Пишется раскладкой сетки (строки и
    /// выравнивание items известны только ей, по готовому дереву их не
    /// восстановить), читается моделью базовой линии [`super::baseline`] у
    /// flex/grid-родителя. `None` — не grid-контейнер или сетка без items.
    pub grid_baselines: Option<(f32, f32)>,
    /// HTML Rendering §15.3.13 — у `<fieldset>` с «rendered legend»: какой из `children` им
    /// является и как он лёг. `None` — не fieldset или legend нет.
    pub fieldset_legend: Option<FieldsetLegend>,
    /// CSS 2.1 §17.4 — у `display: table` с подписями: высота подписей `caption-side: top` и
    /// `bottom` (margin box) в px. Блок таблицы здесь — обёртка и сетка в одном, подписи лежат
    /// в его `rect`, а фон, тени и рамка принадлежат только сетке: `rect` минус эти отступы
    /// сверху и снизу. `[0.0; 2]` — подписей нет. Относительная величина, при сдвиге поддерева
    /// не меняется.
    pub table_caption_inset: [f32; 2],
    /// CSS Overflow L4 §line-clamp — у поплавка внутри контейнера, которому `line-clamp` что-то
    /// отсёк: прямоугольник (от левого верхнего угла border box поплавка), которым обрезается
    /// рисование самого поплавка и его потомков. Поплавок, не скрытый отсечкой, но торчащий за
    /// последнюю видимую строку, виден лишь до content edge контейнера. Пишет
    /// [`line_clamp_flow::apply_cut`]. `None` — обрезки нет. Относительная величина, при сдвиге
    /// поддерева не меняется.
    pub clamp_clip: Option<Rect>,
    /// Унаследованные дорожки `subgrid`-контейнера (Grid L2 §9) — для щелей `column-rule`/`row-rule`
    /// (CSS Gap Decorations L1), которые идут по дорожкам родителя. `None` — не subgrid.
    pub subgrid_tracks: Option<Box<crate::subgrid::SubgridTracks>>,
    /// CSSOM resolved value of `grid-template-columns`/`-rows` (Grid L1 §7.2.6) — used track sizes and line
    /// names of a grid container, as the layout placed them. Written by `grid_trampoline::finish_frame`;
    /// read by `resolved_geometry` for `getComputedStyle()`. `None` — not a grid container, or an
    /// orientation the grid trampoline does not record (vertical writing mode). Lives here, not in
    /// `style`: `style` is `Arc`-shared (see `used_line_height`).
    pub used_grid_tracks: Option<Box<UsedGridTracks>>,
    pub kind: BoxKind,
    pub children: Vec<LayoutBox>,
    /// HTML `colspan` attribute (table cells only). Number of columns this cell spans.
    /// Always ≥ 1; defaults to 1 for non-table-cell boxes.
    pub col_span: u32,
    /// HTML `rowspan` attribute (table cells only). Number of rows this cell spans.
    /// Always ≥ 1; defaults to 1 for non-table-cell boxes.
    pub row_span: u32,
    /// SVG `transform` attribute for `<g>` groups (Phase 2: nested transforms).
    /// Only used for Block boxes that represent SVG groups; None for all other boxes.
    pub svg_group_transform: Option<SvgTransform>,
    /// Horizontal scroll offset in CSS px for `overflow: scroll` / `overflow: auto`
    /// containers. Updated by shell on wheel/touch events via `set_scroll_position()`.
    /// Zero for non-scrollable boxes.
    pub scroll_x: f32,
    /// Vertical scroll offset in CSS px. Same semantics as `scroll_x`.
    pub scroll_y: f32,
    /// CSS Anchor Positioning L1 §4.3 — on an `absolute`/`fixed` box positioned against an
    /// anchor that sits inside scroll containers its own ancestors do not include: those
    /// containers. Written by `apply_anchor_positions`, offsets refreshed on every scroll.
    /// `None` — the box does not follow any scrolling.
    pub anchor_scroll: Option<Box<AnchorScroll>>,
    /// CSS Containment L2 §content-visibility: hidden (BUG-1400) — the subtree the box skips. A
    /// `content-visibility: hidden` box keeps no `children` (paint, hit-testing, overflow and every
    /// other tree walk see an empty box), but the geometry queries (`getBoundingClientRect`,
    /// `offset*`, `getClientRects`) must still answer as if it were laid out, so the skipped
    /// children are laid out here as a probe — by the box's own constraints, with the contents
    /// size-contained — and only `collect_layout_rects` reads them. Document-space like `children`
    /// (moved by `shift_tree`). Empty on every other box.
    pub cv_hidden: Vec<LayoutBox>,
    /// Incremental-layout dirty flags (EE-3). Only consulted during
    /// `lay_out_incremental` passes — normal `lay_out` ignores this field.
    /// Set via `mark_dirty`; cleared via `clear_dirty` / `lay_out_incremental`.
    pub dirty: crate::incremental::DirtyBits,
    /// Provenance for introspection (ADR-025 §1): where this box came from,
    /// distinct from `node` above. `node` stays the hot-path "whose style
    /// applies here" answer and is never `None`; `origin` is what
    /// `explain_element`/`ProvenanceIndex` read and correctly says "no DOM
    /// origin" instead of aliasing the document root.
    pub origin: BoxOrigin,
}

impl LayoutBox {
    /// Синтетический простой родитель вокруг `child` — `<html>`-образный корень
    /// для `StackingTree::build`, который собственные stacking-триггеры корня не
    /// оценивает: на странице корень — `<html>`, а элемент, чью картинку снимает
    /// `canvas.drawElementImage` (BUG-1798), несёт их сам (opacity/mask/
    /// backdrop-filter/blend/transform). Стиль обёртки — нейтральный
    /// `ComputedStyle::root()`: она ничего не красит и триггеров не имеет.
    pub fn synthetic_paint_root(child: &LayoutBox) -> LayoutBox {
        LayoutBox {
            node: child.node,
            rect: child.rect,
            style: std::sync::Arc::new(crate::style::ComputedStyle::root()),
            used_line_height: 0.0,
            used_padding: None,
            grid_baselines: None,
            fieldset_legend: None,
            table_caption_inset: [0.0; 2],
            clamp_clip: None,
            subgrid_tracks: None,
            used_grid_tracks: None,
            kind: BoxKind::Block,
            children: vec![child.clone()],
            col_span: 1,
            row_span: 1,
            svg_group_transform: None,
            scroll_x: 0.0,
            scroll_y: 0.0,
            anchor_scroll: None,
            cv_hidden: Vec::new(),
            dirty: Default::default(),
            origin: crate::box_tree::BoxOrigin::default(),
        }
    }
}

impl Drop for LayoutBox {
    /// LAYOUT-1 срез 2: the compiler-generated recursive drop glissade for
    /// `children: Vec<LayoutBox>` (and nested `SvgMaskContent::content`)
    /// walks the subtree depth-first on the native call stack, one frame
    /// per level — found as an independent overflow source (same shape as
    /// BUG-987) while probing LAYOUT-1 slice 1's 200000-level fixture.
    /// Draining descendants into a heap-allocated work stack instead means
    /// no single `drop` call recurses past its own direct children.
    fn drop(&mut self) {
        let mut pending: Vec<LayoutBox> = std::mem::take(&mut self.children);
        pending.append(&mut self.cv_hidden);
        if let BoxKind::SvgShape { svg_mask: Some(mask), .. } = &mut self.kind {
            pending.append(&mut mask.content);
        }
        while let Some(mut b) = pending.pop() {
            pending.append(&mut b.children);
            pending.append(&mut b.cv_hidden);
            if let BoxKind::SvgShape { svg_mask: Some(mask), .. } = &mut b.kind {
                pending.append(&mut mask.content);
            }
            // `b`'s remaining fields drop normally here — `children` and
            // `svg_mask.content` are already empty, so this recursion is
            // exactly one level deep regardless of the original subtree depth.
        }
    }
}

impl Clone for LayoutBox {
    /// Counterpart of the `Drop` impl above: `#[derive(Clone)]` recursed one
    /// native frame (~5.5 KB in the test profile) per nesting level, so
    /// cloning a ~380-deep chain overflowed a 2 MB `cargo test` worker — the
    /// wall `grid_trampoline::post_probe_item`'s reuse stash
    /// (`frame.b.children[i].clone()`) hit on a deep grid chain. Descendants are
    /// now cloned from a heap work stack instead: each entry is a source box,
    /// its shallow copy and a cursor over the boxes nested directly in it
    /// (`children`, `cv_hidden`, `SvgMaskContent::content` — the same three
    /// places `Drop` drains); a finished copy is appended to its parent's
    /// matching list, so order is preserved.
    ///
    /// Boxes embedded in other `BoxKind` payloads (ruby/MathML parts) are
    /// still cloned by the derived `BoxKind` impl — each is again an iterative
    /// clone, so native depth there grows with kind-nesting, not tree depth.
    fn clone(&self) -> Self {
        struct Pending<'a> {
            src: &'a LayoutBox,
            out: LayoutBox,
            /// Index into `src`'s nested boxes of the next one to clone.
            next: usize,
            /// Which list of the parent's copy `out` goes into.
            slot: NestedSlot,
        }
        let mut root = Pending { src: self, out: self.clone_shallow(), next: 0, slot: NestedSlot::Children };
        let mut stack: Vec<Pending<'_>> = Vec::new();
        loop {
            let top = stack.last_mut().unwrap_or(&mut root);
            let src = top.src;
            if let Some((slot, child)) = src.nested_box(top.next) {
                top.next += 1;
                stack.push(Pending { src: child, out: child.clone_shallow(), next: 0, slot });
                continue;
            }
            let Some(done) = stack.pop() else { return root.out };
            stack.last_mut().unwrap_or(&mut root).out.push_nested(done.slot, done.out);
        }
    }
}

/// Which of a `LayoutBox`'s own lists a directly nested box lives in — see
/// `LayoutBox::nested_box`.
#[derive(Clone, Copy)]
enum NestedSlot {
    Children,
    CvHidden,
    Mask,
}

impl LayoutBox {
    /// Every field cloned except the nested-box lists (`children`,
    /// `cv_hidden`, `SvgMaskContent::content`), which come back empty with the
    /// source's capacity — the per-node step of `Clone::clone`. A struct
    /// literal without `..`, so a new field fails to compile here instead of
    /// being silently left at a default.
    fn clone_shallow(&self) -> Self {
        let kind = match &self.kind {
            BoxKind::SvgShape { shape, svg_transform, svg_paint_matrix, svg_mask: Some(mask) } => BoxKind::SvgShape {
                shape: shape.clone(),
                svg_transform: svg_transform.clone(),
                svg_paint_matrix: svg_paint_matrix.clone(),
                svg_mask: Some(Box::new(SvgMaskContent {
                    content: Vec::with_capacity(mask.content.len()),
                    mode: mask.mode,
                })),
            },
            other => other.clone(),
        };
        LayoutBox {
            node: self.node,
            rect: self.rect,
            style: Arc::clone(&self.style),
            used_line_height: self.used_line_height,
            used_padding: self.used_padding,
            grid_baselines: self.grid_baselines,
            fieldset_legend: self.fieldset_legend,
            table_caption_inset: self.table_caption_inset,
            clamp_clip: self.clamp_clip,
            subgrid_tracks: self.subgrid_tracks.clone(),
            used_grid_tracks: self.used_grid_tracks.clone(),
            kind,
            children: Vec::with_capacity(self.children.len()),
            col_span: self.col_span,
            row_span: self.row_span,
            svg_group_transform: self.svg_group_transform.clone(),
            scroll_x: self.scroll_x,
            scroll_y: self.scroll_y,
            anchor_scroll: self.anchor_scroll.clone(),
            cv_hidden: Vec::with_capacity(self.cv_hidden.len()),
            dirty: self.dirty,
            origin: self.origin,
        }
    }

    /// The `i`-th box nested directly in `self`, counting `children`, then
    /// `cv_hidden`, then the `<mask>` content of an `SvgShape`.
    fn nested_box(&self, i: usize) -> Option<(NestedSlot, &LayoutBox)> {
        let (c, h) = (self.children.len(), self.cv_hidden.len());
        if let Some(b) = self.children.get(i) {
            return Some((NestedSlot::Children, b));
        }
        if let Some(b) = self.cv_hidden.get(i - c) {
            return Some((NestedSlot::CvHidden, b));
        }
        match &self.kind {
            BoxKind::SvgShape { svg_mask: Some(mask), .. } => mask.content.get(i - c - h).map(|b| (NestedSlot::Mask, b)),
            _ => None,
        }
    }

    /// Appends a finished copy to the list `slot` names. `Mask` is only ever
    /// produced for a source with a mask, whose shallow copy has one too.
    fn push_nested(&mut self, slot: NestedSlot, b: LayoutBox) {
        match slot {
            NestedSlot::Children => self.children.push(b),
            NestedSlot::CvHidden => self.cv_hidden.push(b),
            NestedSlot::Mask => {
                if let BoxKind::SvgShape { svg_mask: Some(mask), .. } = &mut self.kind {
                    mask.content.push(b);
                }
            }
        }
    }
}

/// Rendered legend у `<fieldset>` (HTML Rendering §15.3.13): первый `<legend>`-ребёнок, не
/// плавающий и не абсолютный. Раскладывается не в потоке, а на верхней границе fieldset.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FieldsetLegend {
    /// Индекс legend в `children` fieldset-бокса.
    pub idx: usize,
    /// DOM-узел legend: раскладка сверяет его с `children[idx]`, прежде чем ставить бокс на границу.
    pub node: NodeId,
    /// Раскладка нашла legend и поставила его на границу (обычный блочный путь). `false` —
    /// fieldset с flex/grid/multicol: legend остался обычным ребёнком, рамка рисуется целиком.
    pub placed: bool,
    /// На сколько рамка опущена от верхней кромки border box: середина `border-top` лежит на
    /// середине legend, и когда legend выше рамки, она уходит вниз на `(legend − border-top) / 2`.
    pub border_inset: f32,
    /// На сколько содержимое fieldset опущено ниже `border-top + padding-top`: `max(margin box
    /// legend − border-top, 0)`. Flex/grid-раскладка добавляет его к высоте контейнера.
    pub content_offset: f32,
}

/// Where a layout box came from — the identity of a box for all
/// introspection purposes (ADR-025 §1). Replaces the `NodeId::from_index(0)`
/// "no DOM origin" sentinel, which collided with the document root.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BoxOrigin {
    /// The DOM node this box belongs to, or `None` for boxes with no DOM
    /// origin (anonymous boxes, generated content). Never a sentinel value —
    /// use `None`, not `NodeId::from_index(0)`.
    pub node: Option<NodeId>,
    /// Why this box exists — disambiguates the many boxes one node can
    /// produce (an element's principal box vs. an anonymous wrapper around
    /// its inline children, for example).
    pub role: BoxRole,
}

impl Default for BoxOrigin {
    /// `node: None` + `BoxRole::Element` — used only as a placeholder for
    /// construction sites that predate provenance tracking (test fixtures,
    /// benchmark scaffolding). Production box constructors always set both
    /// fields explicitly instead of relying on this default.
    fn default() -> Self {
        BoxOrigin { node: None, role: BoxRole::Element }
    }
}

/// Disambiguates the many boxes one DOM node — or no node at all — can
/// produce (ADR-025 §1). Paired with `BoxOrigin::node` as the identity of a
/// box; `role` alone or `node` alone is never enough (an anonymous wrapper
/// must never be reported as its parent element).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BoxRole {
    /// The principal box of an element.
    Element,
    /// Anonymous block-level wrapper (CSS 2.1 §9.2.1.1) or other
    /// block-level box synthesised with no element of its own — table
    /// fixup boxes, `appearance: base-select` scaffolding, drop-cap float
    /// wrappers. `node` is the *containing* element; this role is what makes
    /// the wrapper distinguishable from it.
    AnonymousBlock,
    /// Anonymous inline-level wrapper — `anon_inline_run`,
    /// `anon_inline_block_row`, collapsed inline-block whitespace gaps.
    /// `node` is the containing element or the source text node.
    AnonymousInlineRun,
    /// Pseudo-element box or segment (`::before`, `::after`,
    /// `::first-letter`, `::first-line`, `::marker`'s content run).
    Pseudo(PseudoKind),
    /// List marker box (`::marker`'s own box, CSS Lists L3 §3).
    ListMarker,
    /// `content:` generated content with no DOM text/image node of its own.
    GeneratedContent,
    /// Scaffolding box with no rendered-page meaning at all — pre-navigation
    /// placeholders and benchmark harnesses that need a `LayoutBox` value
    /// before any real layout has run.
    Placeholder,
    /// Контейнер cue в UA-тени `<video>` (WebVTT §7.2 «Rules for updating
    /// the display of WebVTT text tracks», VTT-RENDER-S6) —
    /// `div[data-lumen-vtt=container]`, единственный ребёнок теневого
    /// корня. Роль ставит `build_box_inner` по `Document::ua_vtt_role`;
    /// `layout_dispatch::finish_after_match` запускает для такого бокса
    /// обход перекрытий cue-боксов (`box_tree::vtt_cues`).
    VttCueContainer,
}

/// Отрезок inline-контента с собственным стилем (до layout).
#[derive(Debug, Clone)]
pub struct InlineSegment {
    pub text: String,
    pub style: std::sync::Arc<ComputedStyle>,
    /// Resolved px space before this segment's first word:
    /// margin_left + border_left_width + padding_left of the inline element.
    pub pre_space: f32,
    /// Resolved px space after this segment's last word:
    /// padding_right + border_right_width + margin_right of the inline element.
    pub post_space: f32,
    /// True when this segment comes from inside an inline element box
    /// (not anonymous text directly in a block container). Used by the painter
    /// to know whether to draw the element's own background/border.
    pub is_element_box: bool,
    /// Non-None when this segment is an inline-replaced `<img>`. Contains the
    /// resolved image URL. `text` holds the alt attribute.
    pub img_src: Option<String>,
    /// `loading="lazy"` on the inline `<img>` — emit `LazyImageSlot` instead of `DrawImage`.
    pub img_is_lazy: bool,
    /// Pre-computed pixel width for image segments (0.0 for text segments).
    pub img_width: f32,
    /// True when this segment represents a forced line break (CSS §4.1: newline
    /// in white-space: pre / pre-wrap text). `text` is empty in this case.
    pub forced_break: bool,
    /// CSS structural pseudo-element role of this segment.
    /// Split out by `collect_inline_segments` before wrapping.
    /// `apply_first_letter_pseudo` looks up the `::first-letter` rule and overrides
    /// the style of segments where `pseudo_kind == PseudoKind::FirstLetter`.
    pub pseudo_kind: PseudoKind,
    /// DOM text node that produced this segment, for Selection/Range mapping.
    /// `NodeId(0)` (document root) for generated content with no DOM origin.
    pub source_node: NodeId,
    /// UTF-8 byte offset of `text[0]` within the source text node's content.
    /// Always 0 for non-pre text (whole text node → one segment after whitespace
    /// collapsing); non-zero for pre/pre-wrap segments split at `\n`.
    pub source_char_offset: u32,
    /// UAX #9 embedding level of this segment's text (even = left-to-right,
    /// odd = right-to-left). Assigned by [`crate::bidi::resolve`], which splits
    /// a segment wherever the level changes, so the value is uniform across
    /// `text`. `0` until the bidi pass runs (and for paragraphs it skips).
    pub bidi_level: u8,
    /// Enclosing inline elements whose `unicode-bidi` is not `normal`, outermost
    /// first (CSS Writing Modes L4 §2.2). Stamped by `collect_inline_segments`;
    /// [`crate::bidi::resolve`] turns each into one pair of bidi control characters
    /// around the whole element, however many segments it was split into. The
    /// block container's own `unicode-bidi` is not listed — `resolve` takes it from
    /// the block's style.
    pub bidi_scopes: Vec<BidiScope>,
    /// Innermost isolating scope ([`BidiScope::is_isolating`]) the text sits in,
    /// assigned by [`crate::bidi::resolve`]; `None` outside any inline isolate.
    /// Rule L2 never reverses a run across an isolate's boundary.
    pub bidi_isolate: Option<NodeId>,
    /// Enclosing inline elements that paint through their own layer (`opacity < 1`,
    /// `filter`), outermost first. Stamped by `collect_inline_segments`; the painter wraps the
    /// background, border and text of each run of fragments sharing a scope in one group, as it
    /// does for a block (Filter Effects L1 §3, Compositing L1 §3.1).
    pub effect_scopes: Vec<InlineEffectScope>,
}

impl InlineSegment {
    /// `source_char_offset` of the segment that stands for an empty inline element (see
    /// [`Self::is_empty_inline_marker`]). No text node has an offset this large.
    pub const EMPTY_INLINE_OFFSET: u32 = u32::MAX;

    /// A zero-width, zero-edge segment `collect_inline_segments` leaves for an inline element with
    /// no content (`<span></span>`, BUG-1558). It lays out nothing: `wrap_inline_run` skips it like
    /// any empty text, and a run made of nothing else is not built at all. It only records, in the
    /// run's `segments`, where `source_node` sits among the text around it, so that
    /// `getBoundingClientRect`/`getClientRects`/`offsetLeft` can answer for the element.
    pub fn is_empty_inline_marker(&self) -> bool {
        self.source_char_offset == Self::EMPTY_INLINE_OFFSET && self.text.is_empty()
    }
}

/// One inline element that needs an offscreen layer (see [`InlineSegment::effect_scopes`]).
#[derive(Debug, Clone)]
pub struct InlineEffectScope {
    /// The element itself — two sibling elements with equal styles are still two layers.
    pub node: NodeId,
    /// The element's own style: `opacity` and `filter` are read from it.
    pub style: std::sync::Arc<ComputedStyle>,
}

impl PartialEq for InlineEffectScope {
    fn eq(&self, other: &Self) -> bool {
        self.node == other.node
            && (std::sync::Arc::ptr_eq(&self.style, &other.style) || self.style == other.style)
    }
}

/// One inline element's `unicode-bidi` / `direction` pair (see
/// [`InlineSegment::bidi_scopes`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BidiScope {
    /// The element the scope belongs to — two sibling elements with equal values
    /// are still two scopes.
    pub node: NodeId,
    pub bidi: crate::style::UnicodeBidi,
    pub dir: crate::style::Direction,
}

impl BidiScope {
    /// `isolate`, `isolate-override` and `plaintext` isolate their content from
    /// the surrounding text (an LRI/RLI/FSI … PDI pair).
    pub fn is_isolating(&self) -> bool {
        use crate::style::UnicodeBidi::{Isolate, IsolateOverride, Plaintext};
        matches!(self.bidi, Isolate | IsolateOverride | Plaintext)
    }
}

/// Marks an inline segment as the target of a CSS structural pseudo-element.
/// `apply_first_letter_pseudo` applies `::first-letter` styles from this marker
/// without touching layout geometry.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum PseudoKind {
    /// Regular content — no pseudo-element style override.
    #[default]
    None,
    /// CSS Pseudo-elements L4 §5.1 — typographic first letter of the block.
    /// Split from the first non-whitespace text node by `collect_inline_segments`.
    /// Applied by `apply_first_letter_pseudo` via
    /// `compute_pseudo_element_style(node, "first-letter")`, which overrides `seg.style`.
    FirstLetter,
    /// `::before` generated content. Tags the `BoxRole::Pseudo` box when the
    /// pseudo-element gets its own box, and every `InlineSegment` produced by
    /// `content_to_inline_segments` when `inject_pseudo`/`push_pseudo_inline_segs`
    /// instead merges it into a sibling `InlineRun` (CSSOM-6/BUG-490) — the
    /// segment-level tag is what lets `collect_pseudo_computed_styles` find it
    /// in that case.
    Before,
    /// `::after` generated content (see `Before`).
    After,
    /// `::first-line` styled box (`BoxRole::Pseudo` tag only — applied by
    /// `split_first_line_boxes`, which works on whole boxes, not segments).
    /// Paint keys the pseudo-element's own background off this role.
    FirstLine,
    /// `::marker` list-marker content (`BoxRole::Pseudo` tag only — markers are
    /// `BoxKind::Marker` boxes, tagged `BoxRole::ListMarker` instead; this
    /// variant exists for the rare case a marker's content is itself an
    /// inline run needing a `PseudoKind`, e.g. future nested-marker content).
    Marker,
    /// `::scroll-marker` (CSS Overflow L5 §scroll-marker) — navigation marker box inside a
    /// `::scroll-marker-group`; `BoxOrigin::node` is the marker's originating (target) element.
    ScrollMarker,
    /// `::scroll-marker-group` (CSS Overflow L5 §scroll-marker-group) — container of the
    /// markers, a *sibling* of its originating element.
    ScrollMarkerGroup,
    /// `::scroll-button(block-start | up | …)` — the four flow-relative scroll buttons, preceding
    /// siblings of the scroll container. Physical `up/down/left/right` map onto these by the
    /// originating element's writing mode and direction.
    ScrollButtonBlockStart,
    /// `::scroll-button(inline-start | left | right)`; see [`PseudoKind::ScrollButtonBlockStart`].
    ScrollButtonInlineStart,
    /// `::scroll-button(inline-end)`; see [`PseudoKind::ScrollButtonBlockStart`].
    ScrollButtonInlineEnd,
    /// `::scroll-button(block-end | down)`; see [`PseudoKind::ScrollButtonBlockStart`].
    ScrollButtonBlockEnd,
}

impl PseudoKind {
    /// Whether two adjacent inline segments may share one `InlineFrag`.
    /// Historically every pseudo-kind boundary was transparent to merging
    /// (`::before`/`::first-letter` text joins surrounding words into a
    /// single `DrawText`), and only `::scroll-marker` content must stay
    /// apart: its `:target-*` colour is per-marker, so a merged frag
    /// would repaint marker and element text alike (scroll-target-group-003).
    pub fn merge_compatible(self, other: Self) -> bool {
        self == other
            || (self != PseudoKind::ScrollMarker && other != PseudoKind::ScrollMarker)
    }
}

/// Позиционированный текстовый фрагмент в строке (после layout).
/// `x` — смещение от левого края inline-контейнера до начала ТЕКСТА
/// (после border+padding inline-элемента слева).
/// `width` — ширина текста фрагмента в пикселях.
/// `padding_left` / `padding_right` — разрешённые px padding-а inline-элемента
/// для этого фрагмента (ненулевые только для первого/последнего слова сегмента).
#[derive(Debug, Clone)]
pub struct InlineFrag {
    pub x: f32,
    pub width: f32,
    /// Vertical offset within the line box (CSS vertical-align). Positive = down.
    pub y_offset: f32,
    pub text: String,
    pub style: std::sync::Arc<ComputedStyle>,
    /// Resolved padding_left of this frag's inline box start (0 if not a box start).
    pub padding_left: f32,
    /// Resolved padding_right of this frag's inline box end (0 if not a box end).
    pub padding_right: f32,
    /// True when this frag comes from an inline element box (not anonymous text).
    /// Used by the painter to draw element background/border.
    pub is_element_box: bool,
    /// This fragment carries the start (left) border + padding of its inline box: the first
    /// piece of the box, or every piece under `box-decoration-break: clone`. Under `slice` a
    /// continuation fragment has no start edge (CSS Fragmentation L3 §5.1).
    pub edge_start: bool,
    /// Same for the end (right) border + padding: the last piece, or every piece under `clone`.
    pub edge_end: bool,
    /// Non-None when this frag represents an inline-replaced `<img>`.
    /// `text` holds the alt attribute; `width` is the rendered pixel width.
    pub img_src: Option<String>,
    /// `loading="lazy"` on the inline `<img>` — emit `LazyImageSlot` instead of `DrawImage`.
    pub img_is_lazy: bool,
    /// True when this fragment lies on the first formatted line of its block container.
    /// Set by `lay_out` after `wrap_inline_run` completes.
    /// `split_first_line_boxes` applies `compute_pseudo_element_style(node, "first-line")`
    /// to the box holding the first-line frags, overriding their style.
    pub is_first_line: bool,
    /// CSS structural pseudo-element role of the source
    /// [`InlineSegment`]. Lets paint/hit-test identify generated-content
    /// fragments (`::scroll-marker` text inside a merged inline run) without
    /// a pseudo-element box of their own.
    pub pseudo_kind: PseudoKind,
    /// DOM text node that produced this fragment (for Selection/Range mapping).
    /// Matches the source `InlineSegment::source_node`. `NodeId(0)` for
    /// generated/anonymous content with no direct DOM text node.
    pub source_node: NodeId,
    /// UTF-8 byte offset of `text[0]` within the source text node's content.
    /// Computed in `wrap_inline_run` as words are taken from the segment.
    pub source_char_offset: u32,
    /// UAX #9 embedding level inherited from the source [`InlineSegment`].
    /// `align_lines` feeds it to [`crate::bidi::reorder_line`] for the L2 pass;
    /// paint feeds it to [`crate::bidi::visual_text`], which is what turns an
    /// odd level into right-to-left glyph order.
    pub bidi_level: u8,
    /// Innermost inline isolate the fragment sits in — copied from
    /// [`InlineSegment::bidi_isolate`]. Rule L2 does not reverse across it.
    pub bidi_isolate: Option<NodeId>,
    /// Later DOM text nodes whose words `wrap_inline_run` merged into this
    /// fragment, in text order (GAP-HLHITTEST). Paint wants one `DrawText`
    /// per same-style run, geometry wants one owner per character:
    /// `source_node`/`source_char_offset` describe `text[..]` up to the first
    /// entry here, each entry the rest up to the next one. Empty for the
    /// common single-source fragment. Read through
    /// [`crate::text_geometry::frag_source_spans`].
    pub merged_sources: Vec<MergedSource>,
    /// Последний фрагмент строки, оборванной принудительным переносом (`<br>`, перевод строки в
    /// `pre`/`pre-wrap`). Такая строка выравнивается по `text-align-last`, как и последняя в блоке
    /// (CSS Text L3 §7.2). Выставляет `wrap_inline_run`.
    pub forced_end: bool,
    /// Метрики подчёркивания шрифта для `text-underline-position: from-font` и
    /// `text-decoration-thickness: from-font` (BUG-1712). Заполняет раскладка блока
    /// ([`TextMeasurer::underline_metrics_with_families`]) только для фрагментов с
    /// `underline`, которым они нужны; `None` — paint рисует эвристику `auto`.
    pub font_underline: Option<crate::FontUnderlineMetrics>,
    /// See [`InlineSegment::effect_scopes`].
    pub effect_scopes: Vec<InlineEffectScope>,
}

/// Равенство по значению, но стиль сначала по указателю: фрагменты строки делят `Arc` с сегментом и
/// с прошлым деревом, а полное сравнение 302 полей `ComputedStyle` — почти вся цена `subtree_paint_eq`
/// (PERF-16, срез 3). Поля разобраны поимённо без `..`: новое поле не скомпилируется, пока его не добавят сюда.
impl PartialEq for InlineFrag {
    fn eq(&self, other: &Self) -> bool {
        let Self {
            x,
            width,
            y_offset,
            text,
            style,
            padding_left,
            padding_right,
            is_element_box,
            edge_start,
            edge_end,
            img_src,
            img_is_lazy,
            is_first_line,
            pseudo_kind,
            source_node,
            source_char_offset,
            bidi_level,
            bidi_isolate,
            merged_sources,
            forced_end,
            font_underline,
            effect_scopes,
        } = self;
        x == &other.x
            && width == &other.width
            && y_offset == &other.y_offset
            && text == &other.text
            && (std::sync::Arc::ptr_eq(style, &other.style) || style == &other.style)
            && padding_left == &other.padding_left
            && padding_right == &other.padding_right
            && is_element_box == &other.is_element_box
            && edge_start == &other.edge_start
            && edge_end == &other.edge_end
            && img_src == &other.img_src
            && img_is_lazy == &other.img_is_lazy
            && is_first_line == &other.is_first_line
            && pseudo_kind == &other.pseudo_kind
            && source_node == &other.source_node
            && source_char_offset == &other.source_char_offset
            && bidi_level == &other.bidi_level
            && bidi_isolate == &other.bidi_isolate
            && merged_sources == &other.merged_sources
            && forced_end == &other.forced_end
            && font_underline == &other.font_underline
            && effect_scopes == &other.effect_scopes
    }
}

/// Where a later DOM text node's words start inside a merged [`InlineFrag`]
/// (see [`InlineFrag::merged_sources`]).
#[derive(Debug, Clone, PartialEq)]
pub struct MergedSource {
    /// Byte offset in [`InlineFrag::text`] of this node's first word.
    pub text_byte: u32,
    /// x of that word, relative to the fragment's own `x`.
    pub x: f32,
    /// Where the previous node's glyphs end (relative x) — before the
    /// collapsed inter-node space, when there is one.
    pub prev_end_x: f32,
    /// The DOM text node the words come from.
    pub source_node: NodeId,
    /// UTF-8 byte offset of the first word within that node's content.
    pub source_char_offset: u32,
}

/// LIB-9 — resolved `<mask>` element content, attached to a masked
/// [`BoxKind::SvgShape`] by `resolve_svg_mask` (`box_tree/svg.rs`). Kept off
/// `ComputedStyle` (unlike the `SvgPaint::Gradient` LIB-5 resolved gradients
/// live on) because it carries a nested `Vec<LayoutBox>` — `ComputedStyle`
/// lives in the `style` module, which `box_tree` depends on, not the other
/// way round, so a `LayoutBox`-shaped payload can only live here.
#[derive(Debug, Clone)]
pub struct SvgMaskContent {
    /// The `<mask>` element's child shapes, resolved the same way as any
    /// other SVG subtree (`collect_svg_shapes_impl`) and laid out in the
    /// masked element's own coordinate system by
    /// `lay_out_svg_element_position` (SVG Masking L1 §8.3 default
    /// `maskContentUnits="userSpaceOnUse"`).
    pub content: Vec<LayoutBox>,
    /// SVG Masking L1 §8.3 `mask-type` read off the `<mask>` element —
    /// `Luminance` (spec default for an SVG `<mask>` source) unless the
    /// element sets `mask-type="alpha"`. Independent of `MaskLayer::mode`
    /// (CSS `mask-mode`), which governs the unrelated raster-image/gradient
    /// mask path and defaults to `Alpha` for those sources.
    pub mode: crate::style::MaskMode,
}

#[derive(Debug, Clone)]
pub enum BoxKind {
    /// Block-уровневый бокс (элемент или корень документа).
    Block,
    /// Анонимный контейнер для потока inline-контента (текст + inline-элементы).
    /// `segments` — сырые отрезки до lay_out; `lines` — позиционированные строки
    /// после lay_out. Каждая строка — `Vec<InlineFrag>`.
    /// `first_line_style` — pre-computed `::first-line` pseudo-element style for the owning
    /// element. `None` if no rule matches. Applied by `lay_out()` to frags on `lines[0]`.
    InlineRun {
        segments: Vec<InlineSegment>,
        lines: Vec<Vec<InlineFrag>>,
        /// CSS Pseudo-elements L4 §5.3: computed ::first-line style. Set during build_box(),
        /// applied in lay_out() after wrap_inline_run() to first-line frags.
        first_line_style: Option<Box<crate::style::ComputedStyle>>,
        /// IFC-4: set by the enclosing `InlineBlockRow` right before layout when
        /// this run does not start its own row — a preceding atomic inline
        /// (e.g. `<img>`) already occupies part of line 0. Holds the row's real
        /// available width, so `wrap_inline_run` re-wraps everything after line 0
        /// at the container's full width (CSS 2.1 §9.4.2: each line gets its own
        /// line box) instead of inheriting line 0's atomic-narrowed one. `None`
        /// when the run starts its own row — every line already has the right
        /// width. Always `None` again once layout of this box is done; the
        /// `InlineBlockRow` loop reads the field, not any later pass.
        row_continuation_width: Option<f32>,
        /// CSS Lists L3 §2.4 — `list-style-position: inside`: width of the
        /// marker that shares this run's first line box. Added to the first
        /// line's start offset (like `text-indent`) so only line 0 is pushed
        /// right and wrapped lines return to the content edge. Set by the
        /// parent block-flow loop right before layout (absolute, not
        /// accumulated — relayout-safe); `0.0` everywhere else.
        first_line_inset: f32,
    },
    /// Анонимный контейнер для горизонтального потока `display: inline-block`
    /// элементов. Сами дочерние боксы хранятся в `LayoutBox.children`. При
    /// layout дети раскладываются горизонтально слева направо; высота строки
    /// = высота самого высокого дочернего элемента.
    InlineBlockRow,
    /// Replaced element: изображение (`<img>`). Inline-уровневый atomic-бокс
    /// (UA-дефолт `display: inline`, IFC-2): собирается в `InlineBlockRow` и
    /// делит строку с текстом, а на базовую линию садится нижней кромкой margin
    /// box (CSS 2.1 §10.8.1 — `inline_baseline` возвращает для него `None`).
    /// `src` — путь / URL ресурса (декодирование откладывается на следующий
    /// шаг), `alt` — alternate-текст для отображения и AT, размеры берутся из
    /// `style.width`/`style.height` (которые могут происходить из CSS или
    /// HTML-атрибутов как presentational hints).
    Image {
        src: String,
        alt: String,
        /// `loading="lazy"` (HTML LS §lazy-loading): fetch deferred until proximity check.
        /// Display list emits `LazyImageSlot` instead of `DrawImage` when `true`.
        is_lazy: bool,
    },
    /// Replaced element: HTML `<video>` element (HTML spec §14).
    ///
    /// Phase 0: rendered as a grey `DrawImage` placeholder (the video src is
    /// not fetched or decoded). Intrinsic size comes from `width`/`height`
    /// HTML attributes; UA default is 300×150 CSS px (HTML spec §14.1).
    /// `poster` is the optional poster-image URL shown before playback starts.
    Video {
        /// Primary video source URL (`src` attribute).
        src: String,
        /// Poster image URL (`poster` attribute), may be empty.
        poster: String,
        /// Whether the `controls` attribute is present. Rides in the kind so
        /// the shell builds the UA panel on the UI thread without a blocking
        /// `document.lock()` — the engine thread holds that lock for seconds
        /// during JS runs (BUG-1802). Same semantics as `Audio::controls`
        /// (BUG-1719): a dynamic toggle reaches the panel at the next box
        /// rebuild.
        controls: bool,
    },
    /// Replaced element: HTML `<canvas>` element — CPU-rasterized drawing surface
    /// (HTML Living Standard §4.12.4).
    ///
    /// Phase 0: the pixel buffer is produced by JS Canvas 2D drawing operations
    /// (`canvas.getContext('2d')`) and rendered via a `DrawImage` command keyed by
    /// `canvas:{node_id}`. Intrinsic size comes from the `width`/`height` content
    /// attributes; UA defaults are 300×150 CSS px (HTML LS §4.12.4).
    Canvas {
        /// Canvas bitmap width in CSS pixels (from `width` attribute, default 300).
        width: u32,
        /// Canvas bitmap height in CSS pixels (from `height` attribute, default 150).
        height: u32,
        /// WICG html-in-canvas (BUG-1798): `<canvas layoutsubtree>` — the fallback
        /// children are laid out inside the box, but painted only by
        /// `drawElementImage` into the canvas bitmap. The page never paints them
        /// (stacking walk and hit test skip them); without the attribute the
        /// children get no boxes at all.
        layout_subtree: bool,
    },
    /// Replaced element: HTML `<audio>` element (HTML spec §4.8.10).
    ///
    /// Phase 0: no audio playback. Without `controls` attribute: 0×0 (invisible).
    /// With `controls` attribute: full-width × 40px grey bar (UA default per spec).
    /// `src` is the primary audio source URL.
    Audio {
        /// Primary audio source URL (`src` attribute), may be empty.
        src: String,
        /// Whether the `controls` attribute is present (shows a 40px control bar).
        controls: bool,
    },
    /// Replaced element: HTML `<iframe>` element (HTML spec §4.8.5).
    ///
    /// Phase 0: rendered as a grey `DrawImage` placeholder (no sub-document
    /// navigation). Intrinsic size comes from `width`/`height` HTML attributes;
    /// UA defaults are 300×150 CSS px (HTML spec §4.8.5). `src` is the URL
    /// to display in paint-side label and in JS `src` property. When `srcdoc`
    /// is `Some`, the inline HTML was parsed via [`build_iframe_document`] and
    /// is available for future Phase 1 sub-document rendering.
    Iframe {
        /// Primary document URL (`src` attribute), may be empty.
        src: String,
        /// Inline HTML content from `srcdoc` attribute (HTML spec §4.8.5).
        /// `None` if the element has no `srcdoc` attribute.
        srcdoc: Option<String>,
    },
    /// Replaced element: HTML form control (`<input>`, `<button>`, `<select>`,
    /// `<textarea>`). Phase 0: block-level replaced. Размеры берутся из
    /// `style.width`/`style.height` (UA defaults из `apply_ua_form_controls`).
    /// `kind` зарезервирован для paint-специализаций в следующих фазах.
    FormControl {
        kind: FormControlKind,
    },
    /// CSS 2.1 §17 — строка таблицы (`display: table-row`). Дочерние
    /// боксы — ячейки (`display: table-cell`), которые раскладываются
    /// горизонтально слева направо. Высота строки = max высота ячейки.
    TableRow,
    /// GAP-RUBYBOX — `<ruby>` element: atomic inline-level box (same class as
    /// `<img>`/`inline-block` — UA `display: inline`, but its own internal
    /// geometry) whose CHILDREN are already the fully composed output of
    /// [`crate::ruby::lay_out_ruby`] (base row + annotation row, pre-positioned
    /// relative to this box's own content origin). `build_box` partitions the
    /// `<ruby>` element's DOM children into a base group (everything outside
    /// `<rt>`/`<rtc>`) and one annotation box per `<rt>`, lays each group out
    /// as its own anonymous block to get real content boxes, then hands them
    /// to `RubyBox::from_style` + `lay_out_ruby`. `layout_dispatch` re-runs
    /// only the offset step (shifting the pre-positioned subtree to this
    /// box's `content_x`/`content_y`) — the internal stacking geometry itself
    /// is never recomputed by ordinary block/inline layout, which is why
    /// `ruby-position`/`ruby-align`/`ruby-merge` need no dispatcher of their
    /// own here. Paint and hit-test walk `children` exactly like `Block`
    /// (see `walk.rs`/`invariants.rs`'s `Block | FlowRoot | ...` arms).
    ///
    /// `children` are the base-group and annotation-group boxes flattened
    /// in the order `shape` describes (GAP-RUBYBOX-2: per segment its bases,
    /// then each annotation level's boxes) — built once at box-build time by
    /// `build.rs`'s `build_ruby_box`/`build_ruby_group_box` and read back by
    /// `layout_dispatch`'s `Ruby` arm after each group has been laid out
    /// normally as a Block.
    Ruby {
        /// Segment/level partition of `children`.
        shape: Box<crate::ruby::RubyShape>,
    },
    /// Схлопнутый межэлементный пробел в InlineBlockRow.
    /// Не рисуется; участвует только как горизонтальный gap между
    /// inline-block соседями (CSS white-space collapsing §4.1.2).
    InlineSpace,
    /// Не участвует в layout (whitespace, комментарий, doctype, display:none).
    Skip,
    /// CSS Lists L3 §2.1 — `::marker` pseudo-element for `display: list-item`.
    /// `text` — marker string for counter types (1., a., i., …); empty for bullet
    /// types (disc/circle/square) which are rendered as geometric shapes.
    /// `position` — inside/outside flow. `list_style_type` — used by the display-list
    /// emitter to choose geometric (disc/circle/square) vs text rendering.
    /// For `outside` (default) positioned left of the principal block, out of flow.
    /// `image` — CSS Lists L3 §2.3 `list-style-image`: resolved URL when set. When
    /// present it replaces the `list_style_type`/`text` marker (the painter emits a
    /// `DrawImage` instead of a bullet/counter). Same URL key used by
    /// `collect_background_image_requests`, so the shell fetches and registers it.
    ///
    /// `in_run` — an `inside` text marker is laid out as the first inline segment of
    /// the list item's own `InlineRun` (CSS Lists L3 §3.1: the marker is an inline box
    /// at the start of the first line) and the run paints its text; the box then only
    /// carries the `::marker` geometry and style and must not draw `text` again.
    Marker {
        text: String,
        position: ListStylePosition,
        list_style_type: ListStyleType,
        image: Option<String>,
        in_run: bool,
    },
    /// CSS Display L3 §8 — `display: flow-root`. Establishes a Block Formatting
    /// Context: contains floats, prevents margin escape. Laid out identically to
    /// Block in Phase 0; BFC float-containment wired when float layout is added.
    /// CSS: flow-root
    FlowRoot,
    /// CSS Display L3 §7.2 — `display: contents`. The element itself generates no
    /// box. Children are flattened into the parent's formatting context by
    /// `flatten_contents()` during `build_box`. Must never appear in the final
    /// layout tree that reaches `lay_out`.
    Contents,
    /// CSS 2.1 §17 — table container (`display: table` / `display: inline-table`).
    /// Direct children are `TableRowGroup` or `TableRow` boxes. Layout computes
    /// global column widths across all rows before positioning each row.
    Table,
    /// CSS 2.1 §17 — row group (`display: table-row-group`, `table-header-group`,
    /// `table-footer-group`). Rendered as a transparent wrapper; rows inside are
    /// collected by the parent `Table` box during column-width computation.
    TableRowGroup,
    /// SVG root element (`<svg>`). Acts as a replaced element in CSS flow:
    /// `rect` is its border-box in document coordinates (CSS width × height).
    /// `view_box` maps SVG user-unit space to this rect for shape coordinate transforms.
    /// Children are `SvgShape` and `Block` (for `<g>` groups) boxes.
    /// CSS: width, height (presentational hints из атрибутов), fill, stroke — из ComputedStyle.
    SvgRoot {
        /// Parsed `viewBox` attribute. `None` when attribute absent: shapes use 1:1 px mapping.
        view_box: Option<ViewBox>,
        /// Parsed `preserveAspectRatio` attribute for aspect-ratio preservation.
        preserve_aspect_ratio: PreserveAspectRatio,
    },
    /// Individual SVG shape (`<rect>`, `<circle>`, `<ellipse>`, `<line>`, `<path>`).
    /// `LayoutBox.rect` is the bounding box in *document coordinates* (post-viewBox scaling).
    /// `shape` carries the original SVG user-unit geometry for accurate paint-side rendering.
    /// CSS: fill, stroke, stroke-width, opacity — из ComputedStyle SVG-полей.
    SvgShape {
        /// Geometric primitive in SVG user units (before viewBox scaling).
        shape: SvgShapeKind,
        /// Parsed SVG `transform` presentation attribute (Phase 2: nested transforms).
        /// Composed with parent transforms during layout for accurate positioning.
        /// This is layout *input* — the element's own transform — and must never be
        /// mutated by layout (BUG-262: an inline-block `<svg>` that wraps to a new
        /// line is laid out twice; overwriting this field on the first pass poisoned
        /// the second pass, drifting the shape outside its clip).
        svg_transform: SvgTransform,
        /// Document-space paint matrix `viewport ∘ parent ∘ element`, computed by
        /// layout (`lay_out_svg_element_position`) and consumed by paint as the
        /// canvas CTM for rotate/skew (BUG-244). Layout *output* only; defaults to
        /// identity at construction. Kept separate from `svg_transform` so re-layout
        /// (inline-block wrap, incremental relayout) always recomposes from the
        /// pristine element transform rather than a previous pass's result.
        svg_paint_matrix: SvgTransform,
        /// LIB-9 — resolved `<mask>` element reference (`mask`/`mask-image:
        /// url(#id)`, or the `mask="url(#id)"` presentation attribute) when
        /// `#id` names a same-document `<mask>` element. `None` when there is
        /// no mask, or the reference does not resolve to a `<mask>` element
        /// (falls back to the existing raster-image/gradient
        /// `PushMaskImage`/`PushMask*Gradient` path via
        /// `ComputedStyle::mask_layers`, unchanged). Resolved once at
        /// box-tree construction time (`resolve_svg_mask`,
        /// `box_tree/svg.rs`) — paint has no `Document` to resolve it from.
        svg_mask: Option<Box<SvgMaskContent>>,
    },
    /// SVG text element (`<text>`, `<tspan>`, `<textPath>`).
    /// `LayoutBox.rect` is the text bounding box in *document coordinates*.
    /// Text content is measured via `TextMeasurer` and positioned according to SVG text attributes.
    /// CSS: fill, stroke, font-family, font-size — из ComputedStyle.
    /// CSS: text-anchor, dominant-baseline, dx, dy
    SvgText {
        /// Text content (concatenated from text nodes within `<text>`, `<tspan>`, `<textPath>`).
        text: String,
        /// SVG `x` attribute in user units (baseline x position). 0.0 if absent.
        x: f32,
        /// SVG `y` attribute in user units (baseline y position). 0.0 if absent.
        y: f32,
        /// SVG `dx` attribute in user units (horizontal offset). 0.0 if absent.
        dx: f32,
        /// SVG `dy` attribute in user units (vertical offset). 0.0 if absent.
        dy: f32,
        /// Text anchor alignment: start/middle/end. Defaults to "start" per SVG spec.
        text_anchor: SvgTextAnchor,
        /// Dominant baseline alignment: auto/baseline/hanging/middle/etc. Defaults to "auto" per SVG spec.
        dominant_baseline: SvgDominantBaseline,
        /// Baseline shift (sub/super/length/percentage). Defaults to `baseline` (no shift) per SVG spec.
        baseline_shift: SvgBaselineShift,
        /// Parsed SVG `transform` presentation attribute.
        svg_transform: SvgTransform,
    },
}
