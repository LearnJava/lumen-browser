//! Selection hit-testing: caret_at_point and selection_rects.
//!
//! Maps pixel coordinates to DOM positions (for mouse click → caret placement)
//! and DOM ranges to pixel rectangles (for selection highlight rendering).

use std::collections::HashSet;

use lumen_core::geom::Rect;
use lumen_dom::{DomPosition, NodeId, Range};
use crate::style::UserSelect;
use crate::{BoxKind, InlineFrag, LayoutBox, TextMeasurer};

/// Find the caret position (DOM node + UTF-8 byte offset) closest to a pixel point.
///
/// Walks the layout tree depth-first. For each `InlineRun` box whose vertical
/// span covers `y`, finds the closest character boundary to `x` and returns
/// the corresponding `DomPosition`. Returns `None` when `(x, y)` falls outside
/// all text content (e.g. on whitespace-only boxes or non-text regions).
pub fn caret_at_point(
    root: &LayoutBox,
    x: f32,
    y: f32,
    measurer: &dyn TextMeasurer,
) -> Option<DomPosition> {
    caret_in_box(root, x, y, measurer)
}

fn caret_in_box(
    b: &LayoutBox,
    x: f32,
    y: f32,
    measurer: &dyn TextMeasurer,
) -> Option<DomPosition> {
    if let BoxKind::InlineRun { lines, .. } = &b.kind {
        let line_h = b.used_line_height;
        if line_h > 0.0 && !lines.is_empty() {
            let rel_y = y - b.rect.y;
            if rel_y >= 0.0 && rel_y < line_h * lines.len() as f32 {
                let line_idx = ((rel_y / line_h) as usize).min(lines.len() - 1);
                if let Some(pos) = caret_in_line(b, &lines[line_idx], x, measurer) {
                    return Some(pos);
                }
            }
        }
    }
    for child in &b.children {
        if let Some(pos) = caret_in_box(child, x, y, measurer) {
            return Some(pos);
        }
    }
    None
}

/// Find caret position within a single line given absolute x.
fn caret_in_line(
    b: &LayoutBox,
    line: &[InlineFrag],
    x: f32,
    measurer: &dyn TextMeasurer,
) -> Option<DomPosition> {
    if line.is_empty() {
        return None;
    }
    let rel_x = x - b.rect.x;
    // Find first frag whose right edge is past rel_x; fall back to last frag.
    // CSS UI L4 §6.2: `user-select: none` text is not a selection endpoint —
    // a press on it starts no selection and a drag over it adds no caret stop.
    let mut frag = &line[0];
    for f in line {
        if f.text.is_empty() || f.style.user_select == UserSelect::None {
            continue;
        }
        frag = f;
        if f.x + f.width >= rel_x {
            break;
        }
    }
    if frag.text.is_empty() || frag.style.user_select == UserSelect::None {
        return None;
    }
    let frag_rel_x = (rel_x - frag.x).max(0.0);
    let byte_off = byte_offset_at_x(&frag.text, frag_rel_x, frag.style.font_size, measurer);
    Some(DomPosition {
        container: frag.source_node,
        offset: frag.source_char_offset + byte_off,
    })
}

/// Compute pixel rectangles that cover the selected `range` within the layout tree.
///
/// Each returned `Rect` spans one contiguous horizontal run of selected text on
/// one line. Coordinates are in the same space as `LayoutBox::rect` (viewport
/// pixels, top-left origin). Returns an empty `Vec` when the range is collapsed
/// or no frags match.
///
/// **Phase 1 limitation:** multi-node ranges (start and end in different text
/// nodes) only cover the start-node tail and end-node head; text nodes entirely
/// between start and end are not yet highlighted (requires document-order
/// traversal with range bookmarking).
pub fn selection_rects(
    root: &LayoutBox,
    range: &Range,
    measurer: &dyn TextMeasurer,
) -> Vec<Rect> {
    if range.is_collapsed() {
        return vec![];
    }
    let mut out = Vec::new();
    collect_selection_rects(root, range, measurer, &mut out);
    out
}

fn collect_selection_rects(
    b: &LayoutBox,
    range: &Range,
    measurer: &dyn TextMeasurer,
    out: &mut Vec<Rect>,
) {
    if let BoxKind::InlineRun { lines, .. } = &b.kind {
        let line_h = b.used_line_height;
        for (line_idx, line) in lines.iter().enumerate() {
            let line_y = b.rect.y + line_idx as f32 * line_h;
            for frag in line {
                if frag.text.is_empty() || frag.style.user_select == UserSelect::None {
                    continue;
                }
                let frag_end_byte = frag.source_char_offset + frag.text.len() as u32;
                let (px_start, px_end) = frag_selection_px(
                    frag,
                    frag.source_char_offset,
                    frag_end_byte,
                    range,
                    measurer,
                );
                if px_end > px_start {
                    out.push(Rect {
                        x: b.rect.x + frag.x + px_start,
                        y: line_y,
                        width: px_end - px_start,
                        height: line_h,
                    });
                }
            }
        }
    }
    for child in &b.children {
        collect_selection_rects(child, range, measurer, out);
    }
}

/// Compute the selected [px_start, px_end) x-range within a single frag.
///
/// Returns (0.0, 0.0) when the frag is not within the selection range.
fn frag_selection_px(
    frag: &InlineFrag,
    frag_start_byte: u32,
    frag_end_byte: u32,
    range: &Range,
    measurer: &dyn TextMeasurer,
) -> (f32, f32) {
    let font_size = frag.style.font_size;
    let text = &frag.text;

    let same_start = range.start.container == frag.source_node;
    let same_end = range.end.container == frag.source_node;

    // sel_byte_start / sel_byte_end: byte offsets within `frag.text`.
    let sel_start_in_frag = if same_start {
        // Clamp: range may start before this frag (if same node, different word)
        range.start.offset.max(frag_start_byte).min(frag_end_byte) - frag_start_byte
    } else if !same_start && !same_end {
        // Neither endpoint is in this node: selected whole only when the node
        // lies between them in document order (arena order, the same
        // approximation `lumen_dom::range_text` uses).
        if !node_between(frag.source_node, range) {
            return (0.0, 0.0);
        }
        0
    } else {
        0
    };

    let sel_end_in_frag = if same_end {
        range.end.offset.max(frag_start_byte).min(frag_end_byte) - frag_start_byte
    } else if same_start || node_between(frag.source_node, range) {
        // Range extends past this frag's node — select to end of frag
        frag.text.len() as u32
    } else {
        return (0.0, 0.0);
    };

    if sel_end_in_frag == 0 || sel_end_in_frag <= sel_start_in_frag {
        return (0.0, 0.0);
    }

    let px_start = x_at_byte(text, sel_start_in_frag as usize, font_size, measurer);
    let px_end = x_at_byte(text, sel_end_in_frag as usize, font_size, measurer);
    (px_start, px_end)
}

/// True when `node` lies strictly between the range's endpoint containers in
/// document order (arena index order — see `lumen_dom::range_text`).
pub fn node_between(node: NodeId, range: &Range) -> bool {
    let (lo, hi) = (range.start.container.index(), range.end.container.index());
    let i = node.index();
    lo < i && i < hi
}

/// Text nodes whose rendered text has computed `user-select: none`
/// (CSS UI L4 §6.2). The DOM carries no styles, so the shell hands this set to
/// `lumen_dom::range_text_filtered` to leave such text out of a copied
/// selection, matching what the highlight skips.
pub fn user_select_none_text_nodes(root: &LayoutBox) -> HashSet<NodeId> {
    fn walk(b: &LayoutBox, out: &mut HashSet<NodeId>) {
        if let BoxKind::InlineRun { lines, .. } = &b.kind {
            for frag in lines.iter().flatten() {
                if frag.style.user_select == UserSelect::None && !frag.text.is_empty() {
                    out.insert(frag.source_node);
                    out.extend(frag.merged_sources.iter().map(|m| m.source_node));
                }
            }
        }
        for c in &b.children {
            walk(c, out);
        }
    }
    let mut out = HashSet::new();
    walk(root, &mut out);
    out
}

/// What a press on `user-select: all` / `contain` text pins down.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SelectScope {
    /// `user-select: all` — the press selects the whole element atomically.
    All(Range),
    /// `user-select: contain` — a drag that starts inside stays inside.
    Contain(Range),
}

/// First and last text position of the `InlineRun`s under `b`.
fn text_span(b: &LayoutBox, first: &mut Option<DomPosition>, last: &mut Option<DomPosition>) {
    if let BoxKind::InlineRun { lines, .. } = &b.kind {
        for f in lines.iter().flatten() {
            if f.text.is_empty() || f.img_src.is_some() {
                continue;
            }
            let (end_node, end_off) = match f.merged_sources.last() {
                Some(m) => (m.source_node, m.source_char_offset + (f.text.len() as u32 - m.text_byte)),
                None => (f.source_node, f.source_char_offset + f.text.len() as u32),
            };
            if first.is_none() {
                *first = Some(DomPosition { container: f.source_node, offset: f.source_char_offset });
            }
            *last = Some(DomPosition { container: end_node, offset: end_off });
        }
    }
    for c in &b.children {
        text_span(c, first, last);
    }
}

/// Whether page point `(x, y)` lies on a line of an `InlineRun` under `b`.
fn hit_text(b: &LayoutBox, x: f32, y: f32) -> bool {
    if let BoxKind::InlineRun { lines, .. } = &b.kind {
        let line_h = b.used_line_height;
        if line_h > 0.0 && !lines.is_empty() {
            let rel_y = y - b.rect.y;
            if rel_y >= 0.0 && rel_y < line_h * lines.len() as f32 && x >= b.rect.x {
                return true;
            }
        }
    }
    b.children.iter().any(|c| hit_text(c, x, y))
}

/// The `user-select: all` / `contain` scope under page point `(x, y)`, or
/// `None` for ordinary (`auto`/`text`) text. The scope is the topmost box on
/// the path to the hit text that declares the value (the property inherits, so
/// every descendant computes to the same value), spanning all its text.
pub fn select_scope_at_point(root: &LayoutBox, x: f32, y: f32) -> Option<SelectScope> {
    fn walk(b: &LayoutBox, x: f32, y: f32, scope: Option<&LayoutBox>) -> Option<SelectScope> {
        let scope = scope.or_else(|| {
            matches!(b.style.user_select, UserSelect::All | UserSelect::Contain).then_some(b)
        });
        if let BoxKind::InlineRun { .. } = &b.kind
            && hit_text(b, x, y)
        {
            let s = scope?;
            let (mut first, mut last) = (None, None);
            text_span(s, &mut first, &mut last);
            let range = Range { start: first?, end: last? };
            return Some(if s.style.user_select == UserSelect::All {
                SelectScope::All(range)
            } else {
                SelectScope::Contain(range)
            });
        }
        b.children.iter().find_map(|c| walk(c, x, y, scope))
    }
    walk(root, x, y, None)
}

/// The text of the paragraph (the whole `InlineRun`, i.e. everything between
/// the block boundaries around it) under page point `(x, y)` — the triple-click
/// selection. `None` over no text.
pub fn paragraph_range_at_point(root: &LayoutBox, x: f32, y: f32) -> Option<Range> {
    fn walk(b: &LayoutBox, x: f32, y: f32) -> Option<Range> {
        if matches!(b.kind, BoxKind::InlineRun { .. }) && hit_text(b, x, y) {
            let (mut first, mut last) = (None, None);
            text_span(b, &mut first, &mut last);
            return Some(Range { start: first?, end: last? });
        }
        b.children.iter().find_map(|c| walk(c, x, y))
    }
    walk(root, x, y)
}

/// Clamp `pos` into `scope` (arena order, then byte offset) — the
/// `user-select: contain` drag rule.
pub fn clamp_to_range(pos: DomPosition, scope: &Range) -> DomPosition {
    let key = |p: &DomPosition| (p.container.index(), p.offset);
    if key(&pos) < key(&scope.start) {
        scope.start
    } else if key(&pos) > key(&scope.end) {
        scope.end
    } else {
        pos
    }
}

/// Compute x offset in pixels to the boundary before the character at `byte_offset`
/// within `text`. Uses `measurer` for per-character widths.
fn x_at_byte(text: &str, byte_offset: usize, font_size: f32, measurer: &dyn TextMeasurer) -> f32 {
    let mut acc = 0.0f32;
    let mut off = 0usize;
    for ch in text.chars() {
        if off >= byte_offset {
            break;
        }
        acc += measurer.char_width(ch, font_size);
        off += ch.len_utf8();
    }
    acc
}

/// Return the UTF-8 byte offset of the character boundary closest to `rel_x`
/// pixels from the start of `text`. Uses midpoint heuristic: snap to next
/// boundary if `rel_x` is past the midpoint of the current character.
fn byte_offset_at_x(
    text: &str,
    rel_x: f32,
    font_size: f32,
    measurer: &dyn TextMeasurer,
) -> u32 {
    let mut acc = 0.0f32;
    let mut off = 0usize;
    for ch in text.chars() {
        let w = measurer.char_width(ch, font_size);
        if rel_x < acc + w / 2.0 {
            return off as u32;
        }
        acc += w;
        off += ch.len_utf8();
    }
    off as u32
}

#[cfg(test)]
mod tests {
    use super::*;
    use lumen_dom::{NodeId, Selection};
    use lumen_core::geom::Rect;
    use crate::{BoxKind, InlineFrag, LayoutBox};
    use crate::style::ComputedStyle;

    struct Fixed10;
    impl TextMeasurer for Fixed10 {
        fn char_width(&self, _: char, _: f32) -> f32 { 10.0 }
    
    /// FONTLOAD-14 (BUG-467): `line-height: normal` now resolves from real
    /// font metrics (ascent + descent + lineGap) instead of a flat `1.2`.
    /// This measurer only fixes glyph width — restore the pre-FONTLOAD-14
    /// total (`1.2×size`) explicitly, since ascent(0.8)+descent(0.2)
    /// defaults alone sum to `1.0×size` and would silently change every
    /// hand-computed expectation below.
    fn line_gap_px(&self, font_size_px: f32) -> f32 {
        font_size_px * 0.2
    }
}

    fn make_frag(text: &str, x: f32, source_node: NodeId, source_char_offset: u32) -> InlineFrag {
        let width = text.chars().count() as f32 * 10.0;
        InlineFrag {
            x,
            width,
            y_offset: 0.0,
            text: text.to_string(),
            style: std::sync::Arc::new(ComputedStyle::root()),
            padding_left: 0.0,
            padding_right: 0.0,
            is_element_box: false,
            effect_scopes: Vec::new(),
            edge_start: false,
            edge_end: false,
            img_src: None,
            img_is_lazy: false,
            is_first_line: true,
            pseudo_kind: Default::default(),
            source_node,
            source_char_offset,
            bidi_level: 0,
            bidi_isolate: None,
            merged_sources: Vec::new(),
            forced_end: false,
            font_underline: None,
        }
    }

    fn make_inline_run_box(rect: Rect, lines: Vec<Vec<InlineFrag>>) -> LayoutBox {
        let style = std::sync::Arc::new(ComputedStyle::root());
        LayoutBox {
            anchor_scroll: None, cv_hidden: Vec::new(),
            origin: crate::box_tree::BoxOrigin::default(),
            node: NodeId::from_index(1),
            rect,
            used_padding: None, used_line_height: style.font_size * style.line_height,
            grid_baselines: None,
            fieldset_legend: None,
            table_caption_inset: [0.0; 2],
            clamp_clip: None,
            subgrid_tracks: None, used_grid_tracks: None,
            style,
            kind: BoxKind::InlineRun {
                segments: vec![],
                lines,
                first_line_style: None,
                row_continuation_width: None,
                first_line_inset: 0.0,
            },
            children: vec![],
            col_span: 1,
            row_span: 1,
            svg_group_transform: None, scroll_x: 0.0, scroll_y: 0.0,
            dirty: Default::default(),
        }
    }

    // ── caret_at_point ────────────────────────────────────────────────────────

    #[test]
    fn caret_at_start_of_frag() {
        let node = NodeId::from_index(2);
        let frag = make_frag("hello", 0.0, node, 0);
        let b = make_inline_run_box(Rect { x: 0.0, y: 0.0, width: 200.0, height: 19.2 }, vec![vec![frag]]);
        // Click at x=0 → before 'h' → offset 0
        let pos = caret_at_point(&b, 0.0, 5.0, &Fixed10).unwrap();
        assert_eq!(pos.container, node);
        assert_eq!(pos.offset, 0);
    }

    #[test]
    fn caret_after_first_char_midpoint() {
        let node = NodeId::from_index(2);
        let frag = make_frag("hello", 0.0, node, 0);
        let b = make_inline_run_box(Rect { x: 0.0, y: 0.0, width: 200.0, height: 19.2 }, vec![vec![frag]]);
        // 'h' spans [0,10). Midpoint at 5. Click at 6 → after 'h' → offset 1
        let pos = caret_at_point(&b, 6.0, 5.0, &Fixed10).unwrap();
        assert_eq!(pos.container, node);
        assert_eq!(pos.offset, 1);
    }

    #[test]
    fn caret_at_end_of_frag() {
        let node = NodeId::from_index(2);
        let frag = make_frag("hi", 0.0, node, 0);
        let b = make_inline_run_box(Rect { x: 0.0, y: 0.0, width: 200.0, height: 19.2 }, vec![vec![frag]]);
        // "hi" = 20px. Click at 25 → past end → offset 2
        let pos = caret_at_point(&b, 25.0, 5.0, &Fixed10).unwrap();
        assert_eq!(pos.container, node);
        assert_eq!(pos.offset, 2);
    }

    #[test]
    fn caret_uses_source_char_offset() {
        let node = NodeId::from_index(2);
        // Frag starts at byte 5 within the source node
        let frag = make_frag("world", 0.0, node, 5);
        let b = make_inline_run_box(Rect { x: 0.0, y: 0.0, width: 200.0, height: 19.2 }, vec![vec![frag]]);
        // Click at x=0 → offset = 5 + 0 = 5
        let pos = caret_at_point(&b, 0.0, 5.0, &Fixed10).unwrap();
        assert_eq!(pos.offset, 5);
    }

    #[test]
    fn caret_second_line() {
        let node = NodeId::from_index(2);
        let frag1 = make_frag("line1", 0.0, node, 0);
        let frag2 = make_frag("line2", 0.0, NodeId::from_index(3), 6);
        // line_h = 16 * 1.2 = 19.2; second line starts at y=19.2
        let b = make_inline_run_box(
            Rect { x: 0.0, y: 0.0, width: 200.0, height: 38.4 },
            vec![vec![frag1], vec![frag2]],
        );
        let pos = caret_at_point(&b, 0.0, 22.0, &Fixed10).unwrap();
        assert_eq!(pos.container, NodeId::from_index(3));
        assert_eq!(pos.offset, 6);
    }

    #[test]
    fn caret_returns_none_outside_all_text() {
        let node = NodeId::from_index(2);
        let frag = make_frag("hi", 0.0, node, 0);
        let b = make_inline_run_box(Rect { x: 0.0, y: 100.0, width: 200.0, height: 19.2 }, vec![vec![frag]]);
        // y=5 is above the inline run
        assert!(caret_at_point(&b, 5.0, 5.0, &Fixed10).is_none());
    }

    #[test]
    fn caret_with_box_x_offset() {
        let node = NodeId::from_index(2);
        let frag = make_frag("hello", 0.0, node, 0);
        // Box starts at x=50; frag at x=0 within box
        let b = make_inline_run_box(Rect { x: 50.0, y: 0.0, width: 200.0, height: 19.2 }, vec![vec![frag]]);
        // Absolute x=56 → rel_x=6 → past midpoint of 'h' → offset 1
        let pos = caret_at_point(&b, 56.0, 5.0, &Fixed10).unwrap();
        assert_eq!(pos.offset, 1);
    }

    #[test]
    fn caret_multibyte_utf8() {
        let node = NodeId::from_index(2);
        // "é" is 2 bytes in UTF-8; "ab" is 1 byte each
        let frag = make_frag("aéb", 0.0, node, 0);
        let b = make_inline_run_box(Rect { x: 0.0, y: 0.0, width: 200.0, height: 19.2 }, vec![vec![frag]]);
        // Click at x=15 → past 'a'(10) and past midpoint of 'é'(10+5=15, midpoint=15) → offset 1 (byte after 'a')
        // x=15 → acc at 'a'=0, w('a')=10, midpoint=5; x=15 >= 5 → advance; acc=10, 'é' w=10 midpoint=15; x=15 not < 15 → advance; byte_off = 1+2 = 3... let me recalculate:
        // 'a': acc=0, w=10, midpoint=5; rel_x=15 ≥ 5 → advance; off=1
        // 'é': acc=10, w=10, midpoint=15; rel_x=15 not < 15 → advance; off=3 (1+2)
        // 'b': acc=20, w=10, midpoint=25; rel_x=15 < 25 → return off=3
        let pos = caret_at_point(&b, 15.0, 5.0, &Fixed10).unwrap();
        assert_eq!(pos.offset, 3); // byte offset: a(1) + é(2) = 3
    }

    // ── selection_rects ───────────────────────────────────────────────────────

    #[test]
    fn selection_rects_empty_for_collapsed_range() {
        let node = NodeId::from_index(2);
        let frag = make_frag("hello", 0.0, node, 0);
        let b = make_inline_run_box(Rect { x: 0.0, y: 0.0, width: 200.0, height: 19.2 }, vec![vec![frag]]);
        let range = Range::collapsed(DomPosition { container: node, offset: 2 });
        assert!(selection_rects(&b, &range, &Fixed10).is_empty());
    }

    #[test]
    fn selection_rects_full_frag() {
        let node = NodeId::from_index(2);
        let frag = make_frag("hello", 0.0, node, 0);
        let b = make_inline_run_box(Rect { x: 0.0, y: 0.0, width: 200.0, height: 19.2 }, vec![vec![frag]]);
        let range = Range {
            start: DomPosition { container: node, offset: 0 },
            end: DomPosition { container: node, offset: 5 },
        };
        let rects = selection_rects(&b, &range, &Fixed10);
        assert_eq!(rects.len(), 1);
        assert!((rects[0].x - 0.0).abs() < 0.01);
        assert!((rects[0].width - 50.0).abs() < 0.01);
    }

    #[test]
    fn selection_rects_partial_frag() {
        let node = NodeId::from_index(2);
        let frag = make_frag("hello", 0.0, node, 0);
        let b = make_inline_run_box(Rect { x: 0.0, y: 0.0, width: 200.0, height: 19.2 }, vec![vec![frag]]);
        // Select "ell" = bytes 1..4 (10px each)
        let range = Range {
            start: DomPosition { container: node, offset: 1 },
            end: DomPosition { container: node, offset: 4 },
        };
        let rects = selection_rects(&b, &range, &Fixed10);
        assert_eq!(rects.len(), 1);
        assert!((rects[0].x - 10.0).abs() < 0.01, "x={}", rects[0].x);
        assert!((rects[0].width - 30.0).abs() < 0.01, "w={}", rects[0].width);
    }

    #[test]
    fn selection_rects_x_includes_box_offset() {
        let node = NodeId::from_index(2);
        let frag = make_frag("hello", 10.0, node, 0); // frag.x = 10
        let b = make_inline_run_box(Rect { x: 50.0, y: 0.0, width: 200.0, height: 19.2 }, vec![vec![frag]]);
        let range = Range {
            start: DomPosition { container: node, offset: 0 },
            end: DomPosition { container: node, offset: 5 },
        };
        let rects = selection_rects(&b, &range, &Fixed10);
        assert_eq!(rects.len(), 1);
        // x = box.x(50) + frag.x(10) + px_start(0) = 60
        assert!((rects[0].x - 60.0).abs() < 0.01, "x={}", rects[0].x);
    }

    #[test]
    fn selection_rects_two_lines() {
        let node = NodeId::from_index(2);
        let frag1 = make_frag("hello", 0.0, node, 0);
        let frag2 = make_frag("world", 0.0, node, 6);
        let b = make_inline_run_box(
            Rect { x: 0.0, y: 0.0, width: 200.0, height: 38.4 },
            vec![vec![frag1], vec![frag2]],
        );
        let range = Range {
            start: DomPosition { container: node, offset: 0 },
            end: DomPosition { container: node, offset: 11 }, // 6 + 5
        };
        let rects = selection_rects(&b, &range, &Fixed10);
        assert_eq!(rects.len(), 2, "both lines should be highlighted");
    }

    #[test]
    fn selection_rects_no_match_wrong_node() {
        let node = NodeId::from_index(2);
        let other = NodeId::from_index(3);
        let frag = make_frag("hello", 0.0, other, 0);
        let b = make_inline_run_box(Rect { x: 0.0, y: 0.0, width: 200.0, height: 19.2 }, vec![vec![frag]]);
        let range = Range {
            start: DomPosition { container: node, offset: 0 },
            end: DomPosition { container: node, offset: 5 },
        };
        assert!(selection_rects(&b, &range, &Fixed10).is_empty());
    }

    // ── Selection type ────────────────────────────────────────────────────────

    #[test]
    fn selection_default_is_empty() {
        let sel: Selection = Selection::default();
        assert!(sel.anchor.is_none());
        assert!(sel.focus.is_none());
        assert!(sel.is_collapsed());
        assert!(sel.get_range().is_none());
    }

    #[test]
    fn selection_collapse_sets_both_endpoints() {
        let mut sel = Selection::default();
        let node = NodeId::from_index(2);
        sel.collapse(DomPosition { container: node, offset: 3 });
        assert!(sel.is_collapsed());
        let r = sel.get_range().unwrap();
        assert_eq!(r.start.offset, 3);
        assert_eq!(r.end.offset, 3);
    }

    #[test]
    fn selection_extend_focus_creates_range() {
        let mut sel = Selection::default();
        let node = NodeId::from_index(2);
        sel.collapse(DomPosition { container: node, offset: 1 });
        sel.extend_focus(DomPosition { container: node, offset: 5 });
        assert!(!sel.is_collapsed());
        let r = sel.get_range().unwrap();
        assert_eq!(r.start.offset, 1);
        assert_eq!(r.end.offset, 5);
    }

    #[test]
    fn selection_extend_focus_backwards_normalises_range() {
        let mut sel = Selection::default();
        let node = NodeId::from_index(2);
        sel.collapse(DomPosition { container: node, offset: 5 });
        sel.extend_focus(DomPosition { container: node, offset: 1 });
        let r = sel.get_range().unwrap();
        // get_range normalises: start ≤ end (by offset, same node)
        assert_eq!(r.start.offset, 1);
        assert_eq!(r.end.offset, 5);
    }

    #[test]
    fn selection_clear_resets_all() {
        let mut sel = Selection::default();
        let node = NodeId::from_index(2);
        sel.collapse(DomPosition { container: node, offset: 3 });
        sel.clear();
        assert!(sel.is_collapsed());
        assert!(sel.anchor.is_none());
    }

    // ── Range type ────────────────────────────────────────────────────────────

    #[test]
    fn range_collapsed_is_same_start_end() {
        let node = NodeId::from_index(2);
        let pos = DomPosition { container: node, offset: 7 };
        let r = Range::collapsed(pos);
        assert!(r.is_collapsed());
        assert_eq!(r.start, r.end);
    }

    #[test]
    fn range_not_collapsed_when_different_offsets() {
        let node = NodeId::from_index(2);
        let r = Range {
            start: DomPosition { container: node, offset: 0 },
            end: DomPosition { container: node, offset: 1 },
        };
        assert!(!r.is_collapsed());
    }

    // ── byte_offset_at_x and x_at_byte ───────────────────────────────────────

    #[test]
    fn byte_offset_at_x_before_first_char() {
        // rel_x=0 → before midpoint of first char → offset 0
        assert_eq!(byte_offset_at_x("hello", 0.0, 16.0, &Fixed10), 0);
    }

    #[test]
    fn byte_offset_at_x_past_all_chars() {
        // rel_x=100 → past all 5 chars (50px) → offset 5
        assert_eq!(byte_offset_at_x("hello", 100.0, 16.0, &Fixed10), 5);
    }

    #[test]
    fn x_at_byte_zero_offset() {
        assert!((x_at_byte("hello", 0, 16.0, &Fixed10) - 0.0).abs() < 0.01);
    }

    #[test]
    fn x_at_byte_full_string() {
        assert!((x_at_byte("hello", 5, 16.0, &Fixed10) - 50.0).abs() < 0.01);
    }

    #[test]
    fn x_at_byte_mid_string() {
        // After "hel" = 30px
        assert!((x_at_byte("hello", 3, 16.0, &Fixed10) - 30.0).abs() < 0.01);
    }

    // ── CSS UI L4 §6.2 `user-select` ─────────────────────────────────────────

    fn frag_with_select(text: &str, x: f32, node: NodeId, us: UserSelect) -> InlineFrag {
        let mut f = make_frag(text, x, node, 0);
        let mut st = ComputedStyle::root();
        st.user_select = us;
        f.style = std::sync::Arc::new(st);
        f
    }

    fn two_frag_box(second: UserSelect) -> LayoutBox {
        // "abc" (auto, node 2, x 0..30) then "xyz" (`second`, node 3, x 30..60).
        make_inline_run_box(
            Rect { x: 0.0, y: 0.0, width: 200.0, height: 19.2 },
            vec![vec![
                frag_with_select("abc", 0.0, NodeId::from_index(2), UserSelect::Auto),
                frag_with_select("xyz", 30.0, NodeId::from_index(3), second),
            ]],
        )
    }

    fn pos(n: usize, off: u32) -> DomPosition {
        DomPosition { container: NodeId::from_index(n), offset: off }
    }

    #[test]
    fn caret_skips_user_select_none_text() {
        let b = two_frag_box(UserSelect::None);
        // x=45 is over "xyz" (none): no caret there, the press anchors nothing.
        let p = caret_at_point(&b, 45.0, 5.0, &Fixed10);
        // The scan falls back to the last selectable frag ("abc"), clamped to
        // its end — never a position inside the `none` node.
        assert_eq!(p.map(|p| p.container), Some(NodeId::from_index(2)));
    }

    #[test]
    fn caret_none_when_only_user_select_none_text() {
        let b = make_inline_run_box(
            Rect { x: 0.0, y: 0.0, width: 200.0, height: 19.2 },
            vec![vec![frag_with_select("abc", 0.0, NodeId::from_index(2), UserSelect::None)]],
        );
        assert_eq!(caret_at_point(&b, 5.0, 5.0, &Fixed10), None);
    }

    #[test]
    fn selection_rects_omit_user_select_none_frag() {
        let b = two_frag_box(UserSelect::None);
        let range = Range { start: pos(2, 0), end: pos(3, 3) };
        let rects = selection_rects(&b, &range, &Fixed10);
        assert_eq!(rects.len(), 1, "only the selectable frag is highlighted: {rects:?}");
        assert!((rects[0].x - 0.0).abs() < 0.01 && (rects[0].width - 30.0).abs() < 0.01);
    }

    #[test]
    fn selection_rects_cover_user_select_text_frag() {
        let b = two_frag_box(UserSelect::Text);
        let range = Range { start: pos(2, 0), end: pos(3, 3) };
        assert_eq!(selection_rects(&b, &range, &Fixed10).len(), 2);
    }

    #[test]
    fn selection_rects_cover_node_between_endpoints() {
        // Three nodes; the middle one has neither endpoint but sits between.
        let b = make_inline_run_box(
            Rect { x: 0.0, y: 0.0, width: 200.0, height: 19.2 },
            vec![vec![
                make_frag("aa", 0.0, NodeId::from_index(2), 0),
                make_frag("bb", 20.0, NodeId::from_index(3), 0),
                make_frag("cc", 40.0, NodeId::from_index(4), 0),
            ]],
        );
        let range = Range { start: pos(2, 0), end: pos(4, 2) };
        let rects = selection_rects(&b, &range, &Fixed10);
        assert_eq!(rects.len(), 3, "middle node is fully selected: {rects:?}");
    }

    #[test]
    fn none_text_nodes_collected_for_copy() {
        let b = two_frag_box(UserSelect::None);
        let set = user_select_none_text_nodes(&b);
        assert!(set.contains(&NodeId::from_index(3)));
        assert!(!set.contains(&NodeId::from_index(2)));
    }

    #[test]
    fn select_scope_all_spans_the_whole_element() {
        let mut b = two_frag_box(UserSelect::All);
        // The box itself declares `all` (inherited by its frags).
        let mut st = ComputedStyle::root();
        st.user_select = UserSelect::All;
        b.style = std::sync::Arc::new(st);
        match select_scope_at_point(&b, 5.0, 5.0) {
            Some(SelectScope::All(r)) => {
                assert_eq!(r.start, pos(2, 0));
                assert_eq!(r.end, pos(3, 3));
            }
            other => panic!("expected All scope, got {other:?}"),
        }
    }

    #[test]
    fn select_scope_contain_and_plain_text() {
        let mut b = two_frag_box(UserSelect::Auto);
        assert_eq!(select_scope_at_point(&b, 5.0, 5.0), None);
        let mut st = ComputedStyle::root();
        st.user_select = UserSelect::Contain;
        b.style = std::sync::Arc::new(st);
        assert!(matches!(select_scope_at_point(&b, 5.0, 5.0), Some(SelectScope::Contain(_))));
    }

    #[test]
    fn paragraph_range_spans_the_whole_inline_run() {
        let b = two_frag_box(UserSelect::Auto);
        let r = paragraph_range_at_point(&b, 5.0, 5.0).expect("text under the point");
        assert_eq!(r.start, pos(2, 0));
        assert_eq!(r.end, pos(3, 3));
        assert_eq!(paragraph_range_at_point(&b, 5.0, 500.0), None);
    }

    #[test]
    fn clamp_to_range_pins_outside_positions() {
        let scope = Range { start: pos(3, 2), end: pos(4, 5) };
        assert_eq!(clamp_to_range(pos(2, 9), &scope), scope.start);
        assert_eq!(clamp_to_range(pos(5, 0), &scope), scope.end);
        assert_eq!(clamp_to_range(pos(3, 7), &scope), pos(3, 7));
    }
}
