use lumen_core::geom::Size;

fn layout_div(css: &str, viewport_w: f32, viewport_h: f32) -> super::LayoutBox {
    let html = "<div></div>";
    let doc = lumen_html_parser::parse(html);
    let sheet = lumen_css_parser::parse(css);
    let root = super::layout(&doc, &sheet, Size::new(viewport_w, viewport_h));
    // html box > body box > div box
    fn find_empty_block(b: &super::LayoutBox) -> Option<&super::LayoutBox> {
        for child in &b.children {
            if matches!(child.kind, super::BoxKind::Block) && child.children.is_empty() {
                return Some(child);
            }
            if let Some(found) = find_empty_block(child) {
                return Some(found);
            }
        }
        None
    }
    find_empty_block(&root).cloned().expect("empty Block not found in layout tree")
}

/// Border box of the first `<canvas>` box produced by laying out `html`+`css`.
fn canvas_border_box(html: &str, css: &str) -> (f32, f32) {
    let doc = lumen_html_parser::parse(html);
    let sheet = lumen_css_parser::parse(css);
    let root = super::layout(&doc, &sheet, Size::new(800.0, 600.0));
    fn find(b: &super::LayoutBox) -> Option<&super::LayoutBox> {
        if matches!(b.kind, super::BoxKind::Canvas { .. }) {
            return Some(b);
        }
        b.children.iter().find_map(find)
    }
    let c = find(&root).expect("Canvas box not found in layout tree");
    (c.rect.width, c.rect.height)
}

/// BUG-099 — HTML Rendering §15.4.1 leaves `<canvas>` out of the elements
/// whose dimension attributes map to the `width`/`height` properties: the
/// bitmap size is the *intrinsic* (content-box) size. Under `box-sizing:
/// border-box` the border must therefore grow the border box, not shrink
/// the bitmap — Edge lays TEST-57's `c3` out at 186×156, not 180×150.
#[test]
fn canvas_intrinsic_size_is_a_content_box_under_border_box_sizing() {
    assert_eq!(
        canvas_border_box(
            r#"<canvas width="180" height="150"></canvas>"#,
            "*{box-sizing:border-box;margin:0;padding:0}canvas{border:3px solid red}",
        ),
        (186.0, 156.0),
    );
}

/// The same element under the default `content-box` sizing — the border box
/// has always been intrinsic + border there, so the fix must not move it.
#[test]
fn canvas_intrinsic_size_unchanged_under_content_box_sizing() {
    assert_eq!(
        canvas_border_box(
            r#"<canvas width="180" height="150"></canvas>"#,
            "*{margin:0;padding:0}canvas{border:3px solid red}",
        ),
        (186.0, 156.0),
    );
}

/// BUG-441 — a form control renders its *current* value: the runtime
/// («dirty») value once it has one, the `value=` attribute / child text
/// only until then. Before the fix the box tree read the attribute, so a
/// field the user typed into or a script assigned kept painting the old
/// text (`el.value = 'ZZ'` → screen still empty).
#[test]
fn form_control_paints_runtime_value_over_the_default() {
    let html = r#"<input id="i" value="default"><textarea id="t">seed</textarea>"#;
    let mut doc = lumen_html_parser::parse(html);
    // Find the two controls by tag — the arena is small and ordered.
    let (mut input, mut textarea) = (None, None);
    for i in 0..doc.node_count() {
        let id = lumen_dom::NodeId::from_index(i);
        match doc.get(id).element_name().map(|q| q.local.as_str()) {
            Some("input") => input = Some(id),
            Some("textarea") => textarea = Some(id),
            _ => {}
        }
    }
    let (input, textarea) = (input.expect("<input>"), textarea.expect("<textarea>"));

    let sheet = lumen_css_parser::parse("");
    let defaults = collect_form_control_values(&super::layout(
        &doc,
        &sheet,
        Size::new(800.0, 600.0),
    ));
    assert_eq!(defaults, vec!["default".to_string(), "seed".to_string()]);

    doc.set_control_value(input, "typed");
    doc.set_control_value(textarea, "edited");
    let runtime = collect_form_control_values(&super::layout(
        &doc,
        &sheet,
        Size::new(800.0, 600.0),
    ));
    assert_eq!(runtime, vec!["typed".to_string(), "edited".to_string()]);
}

/// BUG-441 — a textarea's text is inline content laid out from its DOM
/// children, so the runtime value has to replace those children in the box
/// tree; otherwise `el.value = …` updated `FormControlKind::Textarea`
/// (which the painter ignores) while the screen kept the markup text.
#[test]
fn textarea_lays_out_runtime_value_instead_of_child_text() {
    let html = "<textarea>seed</textarea>";
    let mut doc = lumen_html_parser::parse(html);
    let ta = (0..doc.node_count())
        .map(lumen_dom::NodeId::from_index)
        .find(|&id| {
            doc.get(id).element_name().map(|q| q.local.as_str()) == Some("textarea")
        })
        .expect("<textarea>");
    let sheet = lumen_css_parser::parse("");

    let before = concat_inline_text(&super::layout(&doc, &sheet, Size::new(800.0, 600.0)));
    assert_eq!(before, "seed");

    doc.set_control_value(ta, "line1\nline2");
    let after = concat_inline_text(&super::layout(&doc, &sheet, Size::new(800.0, 600.0)));
    // The forced break between the two lines contributes an empty segment.
    assert_eq!(after, "line1line2");
    // The child text node is untouched — it is the default value.
    assert_eq!(doc.dirty_value(ta), Some("line1\nline2"));
}

/// Every glyph half an `em` wide — enough to check a `cols`-scaled width.
struct HalfEmMeasurer;

impl crate::TextMeasurer for HalfEmMeasurer {
    fn char_width(&self, _: char, size: f32) -> f32 {
        0.5 * size
    }
}

/// Border box of the first `<textarea>` box produced by laying out `html`+`css`
/// with a measurer (`measured: true`) or through the headless `layout()` entry.
fn textarea_border_box_with(html: &str, css: &str, measured: bool) -> (f32, f32) {
    let doc = lumen_html_parser::parse(html);
    let sheet = lumen_css_parser::parse(css);
    let viewport = Size::new(800.0, 600.0);
    let root = if measured {
        crate::box_tree::entry::layout_measured(&doc, &sheet, viewport, &HalfEmMeasurer)
    } else {
        super::layout(&doc, &sheet, viewport)
    };
    fn find(b: &super::LayoutBox) -> Option<&super::LayoutBox> {
        if matches!(b.kind, super::BoxKind::FormControl { kind: super::FormControlKind::Textarea { .. } }) {
            return Some(b);
        }
        b.children.iter().find_map(find)
    }
    let ta = find(&root).expect("Textarea box not found in layout tree");
    (ta.rect.width, ta.rect.height)
}

fn textarea_border_box(html: &str, css: &str) -> (f32, f32) {
    textarea_border_box_with(html, css, true)
}

/// HTML Rendering §15.5.4 — `rows`/`cols` size a `<textarea>` whose dimensions
/// the author left to the UA: `rows` lines of its own line box, `cols` advances
/// of `x` plus the scrollbar gutter. The UA default (200×48 px) ignored both —
/// a `rows="123"` skill text on portal.nextera.ru showed three lines (2026-11-27).
#[test]
fn textarea_rows_and_cols_size_the_unsized_field() {
    // The UA box has a 1px border and no padding: border box = content + 2.
    let (plain_w, plain_h) = textarea_border_box("<textarea></textarea>", "");
    let (w1, h1) = textarea_border_box(r#"<textarea rows="1" cols="1"></textarea>"#, "");
    let (w10, h10) = textarea_border_box(r#"<textarea rows="10" cols="10"></textarea>"#, "");
    assert!((h10 - h1 - 9.0 * (h1 - 2.0)).abs() < 0.01, "height grows by rows × line-height: {h1} → {h10}");
    // Width: `cols` × half an `em` (the measurer) + the 12px scrollbar gutter + the border.
    assert_eq!(w1, 22.0, "one column: 8 + 12 + 2");
    assert!((w10 - w1 - 9.0 * 8.0).abs() < 0.01, "width grows by cols × the \"x\" advance: {w1} → {w10}");
    assert!(h10 > plain_h, "ten lines are taller than the UA default: {h10} vs {plain_h}");
    assert_ne!(w10, plain_w, "cols replaces the UA width: {w10} vs {plain_w}");

    // The headless entry has no measurer: `rows` still counts, `cols` waits for one.
    let (_, headless_h10) = textarea_border_box_with(r#"<textarea rows="10"></textarea>"#, "", false);
    assert!(headless_h10 > plain_h, "rows sizes the field without a measurer too: {headless_h10}");
    let (headless_w10, _) = textarea_border_box_with(r#"<textarea cols="10"></textarea>"#, "", false);
    assert_eq!(headless_w10, plain_w, "no metric to scale cols by");

    // Not a positive integer: sizes like no attribute at all.
    for attr in ["rows=\"0\"", "rows=\"-1\"", "rows=\"abc\""] {
        let (_, h) = textarea_border_box(&format!("<textarea {attr}></textarea>"), "");
        assert_eq!(h, plain_h, "{attr} keeps the UA height");
    }
    // The HTML integer parse: surrounding space and a fraction are tolerated.
    let (_, h5) = textarea_border_box(r#"<textarea rows=" 5 "></textarea>"#, "");
    let (_, h_frac) = textarea_border_box(r#"<textarea rows="5.7"></textarea>"#, "");
    assert!((h5 - (h1 + 4.0 * (h1 - 2.0))).abs() < 0.01, "rows=\" 5 \" is five lines");
    assert!((h_frac - h5).abs() < 0.01, "rows=\"5.7\" is five lines");

    // An author `height`/`width` wins, and an author `line-height` counts.
    let (w, h) = textarea_border_box(r#"<textarea rows="10" cols="10"></textarea>"#, "textarea{height:100px;width:120px}");
    assert_eq!((w, h), (122.0, 102.0));
    let (_, h) = textarea_border_box(r#"<textarea rows="10"></textarea>"#, "textarea{line-height:30px}");
    assert!((h - 302.0).abs() < 0.05, "ten lines of 30px plus the border: {h}");
    // The derived size is a content size: under `box-sizing: border-box` the
    // padding goes on top of the ten lines instead of eating into them. The
    // border is the author's own: with the UA one, an author `padding` takes
    // the border out of the box arithmetic (2px) — a separate, older defect.
    let (_, h) = textarea_border_box(
        r#"<textarea rows="10"></textarea>"#,
        "textarea{box-sizing:border-box;padding:8px 10px;border:1px solid #888}",
    );
    assert!((h - (h10 + 16.0)).abs() < 0.01, "border-box keeps the ten lines and adds the padding: {h}");
    // `field-sizing: content` keeps its own intrinsic pass.
    let (_, h) = textarea_border_box(r#"<textarea rows="10"></textarea>"#, "textarea{field-sizing:content}");
    assert!(h < h10, "field-sizing: content ignores rows: {h} vs {h10}");
}

/// Concatenated text of every inline segment in the tree.
fn concat_inline_text(root: &super::LayoutBox) -> String {
    let mut out = String::new();
    fn walk(b: &super::LayoutBox, out: &mut String) {
        if let super::BoxKind::InlineRun { segments, .. } = &b.kind {
            for s in segments {
                out.push_str(&s.text);
            }
        }
        for child in &b.children {
            walk(child, out);
        }
    }
    walk(root, &mut out);
    out
}

/// Painted text of every `<input>`/`<textarea>` box, in tree order.
fn collect_form_control_values(root: &super::LayoutBox) -> Vec<String> {
    let mut out = Vec::new();
    fn walk(b: &super::LayoutBox, out: &mut Vec<String>) {
        if let super::BoxKind::FormControl { kind } = &b.kind {
            match kind {
                super::FormControlKind::Input { value_text, .. } => {
                    out.push(value_text.clone())
                }
                super::FormControlKind::Textarea { value_text, .. } => {
                    out.push(value_text.clone())
                }
                _ => {}
            }
        }
        for child in &b.children {
            walk(child, out);
        }
    }
    walk(root, &mut out);
    out
}

/// An author-specified CSS `width`/`height` keeps its ordinary `border-box`
/// meaning — the intrinsic-size fill-in is skipped entirely.
#[test]
fn canvas_explicit_css_size_is_not_grown_by_the_border() {
    assert_eq!(
        canvas_border_box(
            r#"<canvas width="180" height="150"></canvas>"#,
            "*{box-sizing:border-box;margin:0;padding:0}\
             canvas{border:3px solid red;width:100px;height:80px}",
        ),
        (100.0, 80.0),
    );
}

/// IFC-3: `<canvas>` — UA-дефолт `display: inline`, как `<img>` (IFC-2), так
/// что рядом с текстом оно делит строку, а не разрывает абзац на три.
#[test]
fn canvas_shares_line_box_with_text() {
    let doc = lumen_html_parser::parse(
        r#"<div>before<canvas width="10" height="10"></canvas>after</div>"#,
    );
    let sheet = lumen_css_parser::parse("");
    let root = super::layout(&doc, &sheet, Size::new(800.0, 600.0));
    fn find_div(b: &super::LayoutBox) -> Option<&super::LayoutBox> {
        if matches!(b.kind, super::BoxKind::Block)
            && !b.children.is_empty()
            && b.children.iter().any(|c| matches!(c.kind, super::BoxKind::InlineBlockRow))
        {
            return Some(b);
        }
        b.children.iter().find_map(find_div)
    }
    let div = find_div(&root).expect("div with InlineBlockRow not found");
    assert_eq!(div.children.len(), 1, "строка должна быть одна, а не {}", div.children.len());
    let row = &div.children[0];
    assert_eq!(row.children.len(), 3, "got {}", row.children.len());
    assert!(matches!(row.children[0].kind, super::BoxKind::InlineRun { .. }));
    assert!(matches!(row.children[1].kind, super::BoxKind::Canvas { .. }));
    assert!(matches!(row.children[2].kind, super::BoxKind::InlineRun { .. }));
}

/// IFC-3: `<audio controls>` — тот же UA-дефолт `display: inline`, что и у
/// `<canvas>`/`<video>`/`<iframe>`; без `controls` бокс 0×0 (HTML §4.8.10), но
/// atomic inline-level статус тот же, поэтому проверяем на варианте с
/// controls, где у бокса есть реальная высота.
#[test]
fn audio_shares_line_box_with_text() {
    let doc = lumen_html_parser::parse(
        r#"<div>before<audio src="clip.mp3" controls></audio>after</div>"#,
    );
    let sheet = lumen_css_parser::parse("");
    let root = super::layout(&doc, &sheet, Size::new(800.0, 600.0));
    fn find_div(b: &super::LayoutBox) -> Option<&super::LayoutBox> {
        if matches!(b.kind, super::BoxKind::Block)
            && !b.children.is_empty()
            && b.children.iter().any(|c| matches!(c.kind, super::BoxKind::InlineBlockRow))
        {
            return Some(b);
        }
        b.children.iter().find_map(find_div)
    }
    let div = find_div(&root).expect("div with InlineBlockRow not found");
    assert_eq!(div.children.len(), 1, "строка должна быть одна, а не {}", div.children.len());
    let row = &div.children[0];
    assert_eq!(row.children.len(), 3, "got {}", row.children.len());
    assert!(matches!(row.children[0].kind, super::BoxKind::InlineRun { .. }));
    assert!(matches!(row.children[1].kind, super::BoxKind::Audio { .. }));
    assert!(matches!(row.children[2].kind, super::BoxKind::InlineRun { .. }));
}

/// Строит один текстовый сегмент с заданным `font-variant-caps`.
fn caps_seg(text: &str, caps: crate::style::FontVariantCaps) -> super::InlineSegment {
    let mut style = crate::style::ComputedStyle::root();
    style.font_size = 20.0;
    style.font_variant_caps = caps;
    super::InlineSegment {
        text: text.to_string(),
        style: std::sync::Arc::new(style),
        pre_space: 0.0,
        post_space: 0.0,
        is_element_box: false,
        effect_scopes: Vec::new(),
        img_src: None,
        img_is_lazy: false,
        img_width: 0.0,
        forced_break: false,
        pseudo_kind: super::PseudoKind::None,
        source_node: lumen_dom::NodeId::from_index(0),
        source_char_offset: 0,
        bidi_level: 0,
        bidi_scopes: Vec::new(),
        bidi_isolate: None,
    }
}

#[test]
fn caps_synthesis_skipped_for_normal_and_titling() {
    use crate::style::FontVariantCaps;
    // Normal нечего синтезировать; titling-caps уходит фичей `titl`,
    // а не геометрией — режущий проход обязан пропустить оба.
    for caps in [FontVariantCaps::Normal, FontVariantCaps::TitlingCaps] {
        assert!(super::caps_synthesis(&[caps_seg("Hello", caps)], None).is_none());
    }
}

#[test]
fn caps_synthesis_small_caps_splits_and_shrinks_lowercase() {
    use crate::style::FontVariantCaps;
    let (segs, no_break) =
        super::caps_synthesis(&[caps_seg("Hello", FontVariantCaps::SmallCaps)], None)
            .expect("small-caps must be synthesized");
    assert_eq!(segs.len(), 2);
    assert_eq!(segs[0].text, "H");
    assert_eq!(segs[1].text, "ELLO");
    assert!((segs[0].style.font_size - 20.0).abs() < f32::EPSILON);
    assert!((segs[1].style.font_size - 20.0 * super::SMALL_CAPS_SCALE).abs() < f32::EPSILON);
    // Разрез прошёл внутри слова — перенос перед хвостом запрещён.
    assert_eq!(no_break, vec![false, true]);
}

#[test]
fn caps_synthesis_allows_break_after_whitespace() {
    use crate::style::FontVariantCaps;
    let (segs, no_break) =
        super::caps_synthesis(&[caps_seg("go home", FontVariantCaps::SmallCaps)], None)
            .expect("small-caps must be synthesized");
    // "GO" | " " | "HOME": пробел — отдельный Plain-прогон.
    assert_eq!(segs.iter().map(|s| s.text.as_str()).collect::<Vec<_>>(), ["GO", " ", "HOME"]);
    // Перенос перед "HOME" разрешён: слева от него пробел.
    assert_eq!(no_break, vec![false, true, false]);
}

#[test]
fn caps_synthesis_all_small_caps_shrinks_uppercase_too() {
    use crate::style::FontVariantCaps;
    let (segs, _) =
        super::caps_synthesis(&[caps_seg("Hi!", FontVariantCaps::AllSmallCaps)], None)
            .expect("all-small-caps must be synthesized");
    // Буквы — один уменьшенный прогон, `!` остаётся полноразмерным.
    assert_eq!(segs.iter().map(|s| s.text.as_str()).collect::<Vec<_>>(), ["HI", "!"]);
    assert!((segs[0].style.font_size - 20.0 * super::SMALL_CAPS_SCALE).abs() < f32::EPSILON);
    assert!((segs[1].style.font_size - 20.0).abs() < f32::EPSILON);
}

#[test]
fn caps_synthesis_unicase_shrinks_uppercase_without_recasing() {
    use crate::style::FontVariantCaps;
    let (segs, _) = super::caps_synthesis(&[caps_seg("Hi", FontVariantCaps::Unicase)], None)
        .expect("unicase must be synthesized");
    // `unicase`: заглавная становится капителью, строчная не трогается.
    assert_eq!(segs.iter().map(|s| s.text.as_str()).collect::<Vec<_>>(), ["H", "i"]);
    assert!((segs[0].style.font_size - 20.0 * super::SMALL_CAPS_SCALE).abs() < f32::EPSILON);
    assert!((segs[1].style.font_size - 20.0).abs() < f32::EPSILON);
}

#[test]
fn caps_synthesis_keeps_non_cased_scripts_full_size() {
    use crate::style::FontVariantCaps;
    // У иероглифов нет регистра — уменьшать их нельзя, хотя
    // is_alphabetic() для них истинно.
    let (segs, _) = super::caps_synthesis(&[caps_seg("漢a", FontVariantCaps::AllSmallCaps)], None)
        .expect("all-small-caps must be synthesized");
    assert_eq!(segs.iter().map(|s| s.text.as_str()).collect::<Vec<_>>(), ["漢", "A"]);
    assert!((segs[0].style.font_size - 20.0).abs() < f32::EPSILON);
}

#[test]
fn caps_synthesis_baseline_compensation_lowers_capitals() {
    use crate::style::{FontVariantCaps, VerticalAlign};
    let (segs, _) =
        super::caps_synthesis(&[caps_seg("ab", FontVariantCaps::SmallCaps)], None)
            .expect("small-caps must be synthesized");
    // apply_inline_vertical_align центрирует content-area по half-leading:
    // без компенсации капитель всплыла бы над базовой линией соседей.
    // px = (big − small)·(0.5 − ascent_ratio) = 4·(0.5 − 0.8) = −1.2,
    // а отрицательный `length` опускает фрагмент вниз.
    let VerticalAlign::Length(px) = segs[0].style.vertical_align else {
        panic!("capital run must carry a baseline correction");
    };
    assert!((px - (-1.2)).abs() < 1e-4, "px = {px}");
}

#[test]
fn caps_synthesis_respects_author_vertical_align() {
    use crate::style::{FontVariantCaps, VerticalAlign};
    let mut seg = caps_seg("ab", FontVariantCaps::SmallCaps);
    std::sync::Arc::make_mut(&mut seg.style).vertical_align = VerticalAlign::Super;
    let (segs, _) = super::caps_synthesis(&[seg], None).expect("must be synthesized");
    // Автор задал выравнивание явно — компенсацию не навязываем.
    assert_eq!(segs[0].style.vertical_align, VerticalAlign::Super);
}

#[test]
fn caps_synthesis_keeps_source_offsets_monotonic() {
    use crate::style::FontVariantCaps;
    let (segs, _) =
        super::caps_synthesis(&[caps_seg("Hello", FontVariantCaps::SmallCaps)], None)
            .expect("must be synthesized");
    // Смещения в исходном тексте нужны Selection/Range — они обязаны
    // указывать на начало своего прогона в ОРИГИНАЛЕ, не в поднятом тексте.
    assert_eq!(segs[0].source_char_offset, 0);
    assert_eq!(segs[1].source_char_offset, 1);
}

#[test]
fn anon_style_resets_float_clear_position() {
    // BUG-152: anonymous boxes must not inherit the parent's non-inherited
    // float/clear/position (CSS 2.1 §9.2.2.1) — an anon InlineRun cloning a
    // floated parent re-entered the parent's float branch and overlapped
    // following block siblings.
    use crate::style::{ClearSide, ComputedStyle, FloatSide, Position};
    let mut parent = ComputedStyle::root();
    parent.float_side = FloatSide::Left;
    parent.clear = ClearSide::Both;
    parent.position = Position::Absolute;
    let anon = super::anon_style(&parent);
    assert_eq!(anon.float_side, FloatSide::None);
    assert_eq!(anon.clear, ClearSide::None);
    assert_eq!(anon.position, Position::Static);
}

#[test]
fn aspect_ratio_height_from_width() {
    // width: 200px, aspect-ratio: 2/1 → height should be 100px border-box
    let div = layout_div("div { width: 200px; aspect-ratio: 2/1; }", 800.0, 600.0);
    assert_eq!(div.rect.width, 200.0);
    assert_eq!(div.rect.height, 100.0);
}

#[test]
fn aspect_ratio_16_9() {
    // width: 160px, aspect-ratio: 16/9 → height = 160 * 9/16 = 90px
    let div = layout_div("div { width: 160px; aspect-ratio: 16/9; }", 800.0, 600.0);
    assert_eq!(div.rect.width, 160.0);
    assert!((div.rect.height - 90.0).abs() < 0.5, "height={}", div.rect.height);
}

#[test]
fn aspect_ratio_explicit_height_wins() {
    // Explicit height overrides aspect-ratio.
    let div = layout_div("div { width: 200px; height: 50px; aspect-ratio: 2/1; }", 800.0, 600.0);
    assert_eq!(div.rect.width, 200.0);
    assert_eq!(div.rect.height, 50.0);
}

#[test]
fn aspect_ratio_no_height_without_ratio() {
    // Without aspect-ratio, height collapses to 0 for empty div.
    let div = layout_div("div { width: 200px; }", 800.0, 600.0);
    assert_eq!(div.rect.width, 200.0);
    assert_eq!(div.rect.height, 0.0);
}

fn find_by_id_all<'a>(b: &'a super::LayoutBox, doc: &lumen_dom::Document, id: &str) -> Option<&'a super::LayoutBox> {
    if let lumen_dom::NodeData::Element { attrs, .. } = &doc.get(b.node).data
        && attrs.iter().any(|a| a.name.local == "id" && a.value == id)
    {
        return Some(b);
    }
    for child in &b.children {
        if let Some(f) = find_by_id_all(child, doc, id) { return Some(f); }
    }
    None
}

fn find_markers(b: &super::LayoutBox, out: &mut Vec<super::LayoutBox>) {
    if matches!(b.kind, super::BoxKind::Marker { .. }) { out.push(b.clone()); }
    for c in &b.children { find_markers(c, out); }
}

fn collect_seg_text(b: &super::LayoutBox, out: &mut String) {
    if let super::BoxKind::InlineRun { segments, .. } = &b.kind {
        for s in segments { out.push_str(&s.text); }
    }
    for c in &b.children { collect_seg_text(c, out); }
}

mod intrinsic_and_wrap;
mod flow_modes;
mod object_embed;
mod inline_absolute;
mod inline_line_growth;
mod pseudo_first_line;
mod inside_marker_run;

mod generated_float;
mod scroll_markers;
mod shapes_and_contain;
mod flex_align_content;
mod flex_baseline;
mod flex_column_wrap;
mod multicol_rows;
mod multicol_break_inside;
mod multicol_grid_fragments;
mod multicol_forced_break;
mod multicol_nested_break;
mod multicol_mixed_break;
mod multicol_wrap_margin;
mod multicol_orphans;
mod multicol_flex;
mod multicol_vertical;
mod multicol_grid_flow;
mod multicol_table;
mod multicol_oof;
mod multicol_flow;
mod flex_axes;
mod flex_balance;

mod svg_transform_and_misc;
mod bug341_differential;
mod bug341_in_place_reuse;
mod bug935_attr_local_roots;
mod bug935_fresh_node_roots;
mod bug935_child_list_ends;
mod bug935_shallow_roots;
mod bug935_cascade_bench;
mod bug935_invalidation;
mod bug935_has_diff;
mod bug935_svg_root_children;
mod bug1287_svg_percent_lengths;
mod bug1291_relative_inline_block;
mod bug1545_baseline_shift_html;
mod bug1547_list_markers;
mod perf16_shadow_sheets;
mod bfc_margin_collapse;
mod layout_box_drop;
mod block_flow_trampoline;
mod flex_trampoline;
mod grid_trampoline;
mod grid_empty_tracks;
mod grid_lanes;
mod grid_subgrid_contribution;
mod grid_subgrid_rows;
mod grid_subgrid_line_names;
mod grid_track_limit;
mod bug1848_container_flex_clamp;
mod container_min_max_height;
mod grid_overflow_align;
mod grid_item_percent_height;
mod grid_item_percent_inset;
mod flex_column_percent_height;
mod flex_auto_min_size;
mod flex_factor_below_one;
mod table_trampoline;
mod table_caption_layout;
mod table_cell_percent;
mod table_height;
mod table_visibility_collapse;
mod table_shrink_to_fit;
mod table_valign;
mod atomic_text_align;
mod nowrap_atomic_inline;
mod table_blockify;
mod table_anon;
mod table_collapse_fixed;
mod table_collapse_conflict;
mod table_min_width;
mod baseline_containers;
mod grid_baseline2;
mod grid_intrinsic_ratio;
mod aspect_ratio_from_height;
mod grid_stretch_keeps_padding;
mod grid_replaced_stretch;
mod line_clamp_flow;
mod webkit_box_legacy;
mod multicol_trampoline;
mod multicol_span;
mod vertical_trampoline;
mod vertical_row;
mod vertical_float;
mod vertical_shapes;
mod vertical_margins;
mod block_in_inline_slice;
mod empty_block_collapse;
mod negative_margin_collapse;
mod shrink_to_fit_margins;
mod flex_vwm3;
mod flex_vwm4;
mod flex_vwm5;
mod flex_vwm6;
mod fixed_cb;
mod anchor_scroll;
mod anchor_inline;
mod empty_inline_rects;
mod anchor_transform;
mod anchor_order;
mod abs_auto_margins;
mod relative_offset_flow;
mod vertical_positioned;
mod grid_vwm;
mod grid_fr_rows;
mod grid_percent_rows;
mod grid_abspos;
mod grid_rtl;
mod fieldset_legend;
mod ruby_pipeline;
mod cv_hidden_geometry;
mod pre_wrap;
mod tab_size;
mod segment_break;
mod ws_only_text;
mod nbsp_no_wrap;
mod svg_inline_replaced;
mod table_vwm;
mod bug1371_bidi_override_nested;
mod unicode_bidi_element_scope;
mod bug1382_inline_margin_right;
mod box_decoration_clone_inline;
mod text_emphasis_line_growth;
mod textq5_shaped_measure;
mod align_self_wpt;
mod align_content_block;
mod abs_static_align;
mod bug1669_webkit_center;
mod bug1470_abs_inline;
mod replaced_auto_margins;
mod grid_fr_auto;
