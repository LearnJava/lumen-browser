//! UA-таблица стилей и её правки под элементы: дефолтный `display` (HTML
//! rendering §15.3), UA-хинты шрифта/цвета/выключки для конкретных тегов,
//! стили формы (`<input>`/`<button>`/`<select>`/…), `<hr>`/`<body>`/заголовки,
//! `<dialog>`, `<td>`/`<th>` padding, `[inert]`, `[hidden]`.
//!
//! Перенесено батчем SPLIT-ST11 из `crates/engine/layout/src/style.rs`
//! (анкер `fn default_display`) без правок тел: изменены только видимость
//! item-ов (`pub(in crate::style)`, кроме `ua_form_element_colors`, которая
//! была `pub` и осталась `pub`) и пути импортов.

use lumen_dom::{Document, NodeData, NodeId};

use crate::box_tree::canvas_has_layout_subtree;
use crate::style::{
    BorderStyle, BoxSizing, Color, ComputedStyle, ContentVisibility, CssColor, Cursor, Display,
    FontStyle, FontWeight, Length, LengthOrAuto, ListStyleType, OutlineColor, OutlineStyle,
    TextAlign, VerticalAlign, WhiteSpace, WritingMode,
};
use crate::style::AlignValue;
use crate::style::Interactivity;

// ──────────────── default display / declarations ────────────────

pub(in crate::style) fn default_display(doc: &Document, node: NodeId) -> Display {
    let NodeData::Element { name, .. } = &doc.get(node).data else {
        return Display::Block;
    };
    match name.local.as_str() {
        // <head> и его метаданные никогда не рендерятся как видимый контент.
        // `<source>` и `<track>` — child-кандидаты `<picture>` / `<video>` /
        // `<audio>`; реальное визуальное представление даёт inner `<img>`
        // (резолвится `pick_picture_source`) или сам media-элемент. Сами
        // эти теги в DOM есть, но layout-бокса не порождают.
        "head" | "title" | "style" | "script" | "meta" | "link" | "base" | "noscript"
        | "source" | "track" => Display::None,
        // Inline-уровневые элементы. Phase 0: пока трактуем как block — текст
        // внутри `<a>`/`<span>` будет на своей строке. Это известное ограничение.
        "a" | "span" | "b" | "i" | "em" | "strong" | "code" | "small" | "sub" | "sup"
        | "label" | "abbr" | "cite" | "q" | "mark" | "u"
        // HTML §15.3.7: <del>, <ins>, <s> — flow content, UA display = inline.
        | "del" | "ins" | "s"
        // HTML rendering §15.3.1 / §15.3.2 / §15.5 — phrasing elements with no UA
        // `display` rule are inline; before BUG-1546 the `_ => Display::Block`
        // catch-all split the text around them onto separate lines.
        | "acronym" | "bdi" | "bdo" | "big" | "data" | "dfn" | "font" | "kbd" | "nobr"
        | "output" | "samp" | "strike" | "time" | "tt" | "var" | "wbr"
        // BUG-614: <ruby>/<rb>/<rt>/<rp>/<rtc> have no dedicated box-tree wiring
        // (`RubyBox`/`lay_out_ruby` exist but no pipeline caller). Falling
        // through to the `_ => Display::Block` catch-all splits base +
        // annotation onto separate lines, corrupting reading order — worse
        // than plain "no ruby support". Treating them as inline restores the
        // spec-required fallback (base + annotation flow as sequential inline
        // text) until the full ruby box model is wired (tracked separately).
        // GAP-RUBYBOX: `<ruby>` gets a dedicated box-tree wiring — the
        // box-builder (`is_ruby_element`) special-cases the ELEMENT into
        // `BoxKind::Ruby` regardless of this UA `display`, the same pattern
        // `<img>` uses (UA `inline`, but `BoxKind::Image`) — so this entry
        // only decides the fallback CSS `display` an author sees/overrides,
        // not the box kind. `<rb>`/`<rt>`/`<rp>`/`<rtc>` stay on the BUG-614
        // fallback below: they are recognised by tag inside `build_ruby_box`
        // (base vs annotation grouping) without needing their own `Display`
        // value — falling through to the `_ => Display::Block` catch-all
        // would still split them onto separate lines outside a `<ruby>`
        // (malformed markup / no ruby ancestor), so the inline fallback stays.
        | "ruby" | "rb" | "rt" | "rp" | "rtc" => Display::Inline,
        // HTML rendering §15.3.1 — `<img>` is inline-level replaced content, so
        // it shares the line box with the text around it (icon in a button, logo
        // next to a title, avatar in a comment). It never becomes an `InlineRun`
        // segment — a segment has no height of its own (BUG-728) — but
        // `is_atomic_inline_level` picks it up as an atomic inline-level box and
        // it flows inside `InlineBlockRow` beside text and `inline-block`
        // siblings (IFC-2). Author `display:` overrides win through the cascade.
        "img" => Display::Inline,
        // HTML rendering §15.3.1 — `<video>`/`<canvas>`/`<audio>`/`<iframe>` are
        // the same class of inline-level replaced/embedded content as `<img>`,
        // just with their own `BoxKind`. Before IFC-3 they were left on the
        // `_ => Display::Block` fallback, which is why a rating badge, a small
        // canvas icon or an embedded widget next to text always took its own
        // line instead of flowing beside it. `is_atomic_inline_level` picks
        // them up the same way it picks up `<img>` (IFC-3).
        // WICG html-in-canvas (BUG-1798): `<canvas layoutsubtree>` lays out its
        // fallback children, so it needs a real block container — an atomic
        // `inline-block` (the page still paints only the replaced box; its
        // children are drawn solely by `drawElementImage`). Plain `inline`
        // would trigger block-in-inline splitting of the replaced box.
        "canvas" if canvas_has_layout_subtree(doc, node) => Display::InlineBlock,
        "video" | "canvas" | "audio" | "iframe" | "svg" => Display::Inline,
        // OBJECT-1: `<object>`/`<embed>` — тот же класс (HTML LS §15.3.1 не
        // даёт им `display: block`). С картинкой внутри это atomic inline
        // replaced-бокс (`is_image_element`), с fallback-содержимым — обычный
        // inline, потомки текут в строке родителя.
        "object" | "embed" => Display::Inline,
        // CSS 2.1 table model — UA default display values per HTML spec.
        "table" => Display::Table,
        "caption" => Display::TableCaption,
        "colgroup" => Display::TableColumnGroup,
        "col" => Display::TableColumn,
        "thead" => Display::TableHeaderGroup,
        "tbody" => Display::TableRowGroup,
        "tfoot" => Display::TableFooterGroup,
        "tr" => Display::TableRow,
        "td" | "th" => Display::TableCell,
        // CSS 2.1 — list-item UA default.
        "li" => Display::ListItem,
        // HTML rendering §15.3.1 / §15.5 — form controls are `inline-block`
        // by default, so they flow horizontally with surrounding inline content
        // (text labels, sibling controls) instead of each taking its own line.
        // Author `display:` overrides win through the normal cascade.
        "input" | "button" | "select" | "selectlist" | "textarea" | "meter" | "progress" => {
            Display::InlineBlock
        }
        // HTML rendering §15.5.3 — `<option>` is not rendered in the document
        // flow of a closed `<select>`; the selected label is read straight from
        // the DOM (`collect_select_label`) and painted by the select widget.
        // `display:none` suppresses the painted option text (which otherwise
        // leaks below/over the control) while still generating a (non-painted)
        // box, so `:disabled`/`:checked` selector matching on options keeps
        // working. `<optgroup>` stays in flow (it has no rendered text of its
        // own — only an attribute label — and must recurse so descendant option
        // styles are still computed).
        "option" => Display::None,
        // HTML rendering §15.3.1 — `slot { display: contents; }`: a slot adds an
        // inheritance step between the host and its slotted nodes, not a box.
        // `<details>`' content slot is the one exception (`apply_ua_slot`).
        "slot" => Display::Contents,
        // HTML LS §15.3.1 — an autonomous custom element has no UA `display`
        // rule, so it is `inline` like any unstyled phrasing element.
        local if is_autonomous_custom_element_name(local) => Display::Inline,
        _ => Display::Block,
    }
}

/// HTML LS §4.13.3 valid custom element name: starts with a lowercase ASCII
/// letter, contains a hyphen, and is not one of the SVG/MathML names that
/// contain one (`font-face`, `annotation-xml`, …).
fn is_autonomous_custom_element_name(local: &str) -> bool {
    const RESERVED: [&str; 8] = [
        "annotation-xml", "color-profile", "font-face", "font-face-src", "font-face-uri",
        "font-face-format", "font-face-name", "missing-glyph",
    ];
    local.starts_with(|c: char| c.is_ascii_lowercase())
        && local.contains('-')
        && !RESERVED.contains(&local)
}
/// HTML5 §14.3.3 — UA white-space for specific elements.
/// Returns `Some` only for elements that override the inherited value.
pub(in crate::style) fn ua_white_space(doc: &Document, node: NodeId) -> Option<WhiteSpace> {
    let NodeData::Element { name, .. } = &doc.get(node).data else {
        return None;
    };
    match name.local.as_str() {
        // HTML5 UA stylesheet: pre, listing, xmp, plaintext — white-space: pre
        "pre" | "listing" | "xmp" | "plaintext" => Some(WhiteSpace::Pre),
        // textarea — white-space: pre-wrap (per HTML5 rendering spec)
        "textarea" => Some(WhiteSpace::PreWrap),
        // HTML rendering §15.5 — `<nobr>` never wraps.
        "nobr" => Some(WhiteSpace::Nowrap),
        _ => None,
    }
}
/// Эмулирует UA stylesheet для font-style: HTML §15.3.3 рекомендует italic
/// для `<em>` / `<i>` / `<cite>` / `<dfn>` / `<address>` / `<var>`. Возвращает
/// `Some(Italic)` для них, `None` для остальных (= наследовать как обычно).
pub(in crate::style) fn ua_font_style(doc: &Document, node: NodeId) -> Option<FontStyle> {
    let NodeData::Element { name, .. } = &doc.get(node).data else {
        return None;
    };
    match name.local.as_str() {
        "em" | "i" | "cite" | "dfn" | "address" | "var" => Some(FontStyle::Italic),
        _ => None,
    }
}
/// Эмулирует UA stylesheet для `font-family`: HTML §15.3.2 задаёт
/// `font-family: monospace` для `<pre>` / `<code>` / `<kbd>` / `<samp>` /
/// `<tt>` (плюс исторические `<listing>` / `<xmp>` / `<plaintext>`,
/// которые уже получают `white-space: pre` рядом).
///
/// Возвращает `Some(["monospace"])` для них, `None` для остальных
/// (= наследовать как обычно). Generic-имя резолвится в конкретный системный
/// шрифт на этапе рендера/измерения (BUG-128); до этого моноширинные элементы
/// рисовались пропорциональным Inter-ом.
pub(in crate::style) fn ua_font_family(doc: &Document, node: NodeId) -> Option<Vec<String>> {
    let NodeData::Element { name, .. } = &doc.get(node).data else {
        return None;
    };
    match name.local.as_str() {
        "pre" | "code" | "kbd" | "samp" | "tt" | "listing" | "xmp" | "plaintext" => {
            Some(vec!["monospace".to_string()])
        }
        _ => None,
    }
}
/// UA stylesheet: `text-decoration` для семантических HTML-элементов
/// (HTML5 §15.3.7 + §15.3.3).
///
/// - `<del>`, `<s>` → `line-through`
/// - `<ins>`, `<u>` → `underline`
/// - `<a>` (с атрибутом `href`) → `underline`
///
/// Устанавливается ДО CSS-каскада, поэтому любое author-правило перекроет.
/// `<u>` уже в списке inline-элементов — эта функция добавляет ему decoration.
pub(in crate::style) fn apply_ua_text_decoration(doc: &Document, node: NodeId, style: &mut ComputedStyle) {
    let NodeData::Element { name, .. } = &doc.get(node).data else {
        return;
    };
    match name.local.as_str() {
        "del" | "s" => {
            style.text_decoration_line.line_through = true;
        }
        "ins" | "u" => {
            style.text_decoration_line.underline = true;
        }
        "a" if doc.get(node).get_attr("href").is_some() => {
            style.text_decoration_line.underline = true;
        }
        _ => return,
    }
    style.text_decoration_line_declared = true;
}
/// UA stylesheet: `color` для `<a href="…">`.
/// HTML5 §15.3.3: unvisited links → `color: -webkit-link` (обычно #0000ee).
/// Phase 0 не поддерживает `:visited` — все `<a>` получают link-color.
/// Возвращает `Some(color)` только если у элемента есть `href` атрибут
/// (якорные `<a>` без `href` не являются гиперссылками).
pub(in crate::style) fn ua_link_color(doc: &Document, node: NodeId) -> Option<Color> {
    let NodeData::Element { name, .. } = &doc.get(node).data else {
        return None;
    };
    if name.local.as_str() == "a" && doc.get(node).get_attr("href").is_some() {
        Some(Color { r: 0, g: 0, b: 238, a: 255 }) // #0000ee
    } else {
        None
    }
}
/// UA stylesheet: `:any-link { cursor: pointer }` (CSS UI L4 §10.7).
///
/// Без этого правила `cursor: auto` над ссылкой без авторских стилей даёт
/// стрелку: `auto` разрешается по контексту, а контекст «гиперссылка» задаёт
/// именно UA-таблица. Авторский `cursor` перекрывает хинт, как и остальные.
pub(in crate::style) fn ua_cursor(doc: &Document, node: NodeId) -> Option<Cursor> {
    crate::style::matching::forms::matches_any_link(doc, node).then_some(Cursor::Pointer)
}
/// UA stylesheet: `:focus-visible { outline: 2px auto }` (CSS UI L4 §3.3, §5.3).
///
/// Без этого правила клавиатурная навигация по странице невидима. Chrome рисует
/// кольцо 2px цветом `-webkit-focus-ring-color`; `outline-color: auto` в Lumen
/// резолвится в `currentColor` текста, поэтому цвет задаётся явно — тот же
/// синий Chrome. UA-фаза идёт до каскада, так что авторский `outline`
/// перекрывает кольцо целиком.
pub(in crate::style) fn apply_ua_focus_ring(
    doc: &Document,
    node: NodeId,
    style: &mut ComputedStyle,
) {
    if !crate::style::matching::forms::matches_focus_visible(doc, node) {
        return;
    }
    style.outline_style = OutlineStyle::Auto;
    style.outline_width = 2.0;
    style.outline_color = OutlineColor::Color(Color { r: 0, g: 95, b: 204, a: 255 });
}
/// UA stylesheet: масштаб font-size для `<small>`, `<sub>`, `<sup>`.
/// HTML5 §15.3.3: font-size: smaller (≈ 0.83× родительского).
/// CSS Ruby 1 §4: `rt, rtc { font-size: 50% }`; `<rt>` внутри `<rtc>` размер контейнера
/// не уменьшает повторно (`rtc > rt { font-size: inherit }`).
/// Возвращает `Some(factor)` — multiplier к `parent_font_size`.
pub(in crate::style) fn ua_font_size_factor(doc: &Document, node: NodeId) -> Option<f32> {
    let NodeData::Element { name, .. } = &doc.get(node).data else {
        return None;
    };
    match name.local.as_str() {
        "small" | "sub" | "sup" => Some(0.83),
        "rtc" => Some(0.5),
        "rt" => {
            let in_rtc = doc.get(node).parent.is_some_and(|p| {
                matches!(&doc.get(p).data, NodeData::Element { name, .. } if name.local.as_str() == "rtc")
            });
            (!in_rtc).then_some(0.5)
        }
        _ => None,
    }
}
/// UA stylesheet: `vertical-align` для `<sub>`/`<sup>` (HTML5 §15.3.3: sub → Sub,
/// sup → Super) и табличных элементов (HTML LS §15.3.8: `tbody, thead, tfoot, tr
/// { vertical-align: middle }`, `td, th { vertical-align: inherit }`). Атрибут
/// `valign` на них — presentational hint (§15.3.8): `top`/`middle`/`bottom`/
/// `baseline` без учёта регистра. `inherited_va` — значение родителя для `inherit`.
pub(in crate::style) fn ua_vertical_align(
    doc: &Document,
    node: NodeId,
    inherited_va: VerticalAlign,
) -> Option<VerticalAlign> {
    let NodeData::Element { name, .. } = &doc.get(node).data else {
        return None;
    };
    let tag = name.local.as_str();
    match tag {
        "sub" => return Some(VerticalAlign::Sub),
        "sup" => return Some(VerticalAlign::Super),
        "tbody" | "thead" | "tfoot" | "tr" | "td" | "th" => {}
        _ => return None,
    }
    let hinted = doc.get(node).get_attr("valign").and_then(|v| match v.trim().to_ascii_lowercase().as_str() {
        "top" => Some(VerticalAlign::Top),
        "middle" => Some(VerticalAlign::Middle),
        "bottom" => Some(VerticalAlign::Bottom),
        "baseline" => Some(VerticalAlign::Baseline),
        _ => None,
    });
    Some(hinted.unwrap_or(if matches!(tag, "td" | "th") { inherited_va } else { VerticalAlign::Middle }))
}
/// UA stylesheet: `<center>` → `text-align: -webkit-center` (HTML Rendering §15.3.3): строчное
/// содержимое центрируется, а блочные потомки (таблица с ограниченной шириной) — тоже.
pub(in crate::style) fn ua_text_align(doc: &Document, node: NodeId) -> Option<TextAlign> {
    let NodeData::Element { name, .. } = &doc.get(node).data else {
        return None;
    };
    (name.local.as_str() == "center").then_some(TextAlign::WebkitCenter)
}
/// UA stylesheet для font-weight: `<b>`, `<strong>`, `<th>`, `<h1>`–`<h6>`
/// получают bold по умолчанию (HTML §15.3.3).
pub(in crate::style) fn ua_font_weight(doc: &Document, node: NodeId) -> Option<FontWeight> {
    let NodeData::Element { name, .. } = &doc.get(node).data else {
        return None;
    };
    match name.local.as_str() {
        "b" | "strong" | "th" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
            Some(FontWeight::BOLD)
        }
        _ => None,
    }
}
/// UA stylesheet для `<hr>` (HTML5 §15.3.7 / Rendering §14.6).
///
/// Браузеры рендерят `<hr>` как 1px-линию через border-top с авто-маргинами.
/// Author CSS может перекрыть любое из этих значений.
pub(in crate::style) fn apply_ua_hr_style(doc: &Document, node: NodeId, style: &mut ComputedStyle) {
    let NodeData::Element { name, .. } = &doc.get(node).data else {
        return;
    };
    if name.local.as_str() != "hr" {
        return;
    }
    style.border_top_width = 1.0;
    style.border_top_style = BorderStyle::Solid;
    style.border_top_color = CssColor::Rgba(Color { r: 118, g: 118, b: 118, a: 255 });
    style.margin_top = LengthOrAuto::Length(Length::Em(0.5));
    style.margin_bottom = LengthOrAuto::Length(Length::Em(0.5));
    style.margin_left = LengthOrAuto::Auto;
    style.margin_right = LengthOrAuto::Auto;
}
/// UA stylesheet для `<fieldset>`/`<legend>` (HTML Rendering §15.3.13 «The fieldset and legend
/// elements»): у fieldset `margin-inline: 2px`, `padding-block: .35em .625em`,
/// `padding-inline: .75em`, `border: 2px groove` и `min-inline-size: min-content`; у legend
/// `padding-inline: 2px`. Значения логические — на физические стороны их раскладывает
/// `writing-mode`, унаследованный к этому моменту (собственный `writing-mode` fieldset'а
/// из автор-CSS приходит позже UA-фазы и сюда не попадает). Автор перекрывает любое значение.
pub(in crate::style) fn apply_ua_fieldset_style(doc: &Document, node: NodeId, style: &mut ComputedStyle) {
    let NodeData::Element { name, .. } = &doc.get(node).data else {
        return;
    };
    let vertical = !matches!(style.writing_mode, WritingMode::HorizontalTb);
    match name.local.as_str() {
        "fieldset" => {
            let two = || LengthOrAuto::Length(Length::Px(2.0));
            let (block_start, block_end, inline_side) =
                (|| Length::Em(0.35), || Length::Em(0.625), || Length::Em(0.75));
            if vertical {
                style.margin_top = two();
                style.margin_bottom = two();
                // Блок-начало — справа у `rl`, слева у `lr`.
                let rl = matches!(style.writing_mode, WritingMode::VerticalRl | WritingMode::SidewaysRl);
                style.padding_right = if rl { block_start() } else { block_end() };
                style.padding_left = if rl { block_end() } else { block_start() };
                style.padding_top = inline_side();
                style.padding_bottom = inline_side();
                style.min_height = Some(Length::MinContent);
            } else {
                style.margin_left = two();
                style.margin_right = two();
                style.padding_top = block_start();
                style.padding_bottom = block_end();
                style.padding_left = inline_side();
                style.padding_right = inline_side();
                style.min_width = Some(Length::MinContent);
            }
            let groove = CssColor::Rgba(Color { r: 240, g: 240, b: 240, a: 255 });
            style.border_top_width = 2.0;
            style.border_right_width = 2.0;
            style.border_bottom_width = 2.0;
            style.border_left_width = 2.0;
            style.border_top_style = BorderStyle::Groove;
            style.border_right_style = BorderStyle::Groove;
            style.border_bottom_style = BorderStyle::Groove;
            style.border_left_style = BorderStyle::Groove;
            style.border_top_color = groove;
            style.border_right_color = groove;
            style.border_bottom_color = groove;
            style.border_left_color = groove;
        }
        "legend" => {
            // `legend { text-align: start }` не наследуется от предка (`div[align=center] legend`
            // остаётся у начала строки), а `legend[align]` — это `justify-self` (HTML Rendering
            // §15.3.13): место legend на границе задаёт он, а не `text-align`. Значения
            // сравниваются точно, без обрезки пробелов (`align="left "` недопустим).
            style.text_align = TextAlign::Start;
            if let Some(v) = doc.get(node).get_attr("align") {
                style.justify_self = match v.to_ascii_lowercase().as_str() {
                    "left" => AlignValue::Start,
                    "center" => AlignValue::Center,
                    "right" => AlignValue::End,
                    _ => style.justify_self,
                };
            }
            let pad = || Length::Px(2.0);
            if vertical {
                style.padding_top = pad();
                style.padding_bottom = pad();
            } else {
                style.padding_left = pad();
                style.padding_right = pad();
            }
        }
        _ => {}
    }
}

/// Поля UA-стиля `<fieldset>`/`<legend>`, которые раскладываются по осям `writing-mode`: поля,
/// padding и `min-inline-size`. Снимок до UA-фазы нужен, чтобы пересчитать их, когда выяснится
/// собственный `writing-mode` элемента ([`redo_ua_fieldset_for_writing_mode`]).
#[derive(Clone)]
pub(in crate::style) struct UaFieldsetFields {
    margin: [LengthOrAuto; 4],
    padding: [Length; 4],
    min_width: Option<Length>,
    min_height: Option<Length>,
}

/// Поля `<fieldset>`/`<legend>` до UA-фазы (дёшево, снимается только для этих элементов).
pub(in crate::style) fn read_ua_fieldset_fields(doc: &Document, node: NodeId, s: &ComputedStyle) -> Option<UaFieldsetFields> {
    let NodeData::Element { name, .. } = &doc.get(node).data else { return None };
    matches!(name.local.as_str(), "fieldset" | "legend").then(|| UaFieldsetFields {
        margin: [s.margin_top.clone(), s.margin_right.clone(), s.margin_bottom.clone(), s.margin_left.clone()],
        padding: [s.padding_top.clone(), s.padding_right.clone(), s.padding_bottom.clone(), s.padding_left.clone()],
        min_width: s.min_width.clone(),
        min_height: s.min_height.clone(),
    })
}

/// Значения `writing-mode` из CSS: `None` для чего-то кроме ключевого слова режима.
pub(in crate::style) fn parse_writing_mode(val: &str) -> Option<WritingMode> {
    Some(match val.trim() {
        "horizontal-tb" | "lr" | "lr-tb" | "rl" | "rl-tb" => WritingMode::HorizontalTb,
        "vertical-rl" | "tb" | "tb-rl" => WritingMode::VerticalRl,
        "vertical-lr" | "tb-lr" => WritingMode::VerticalLr,
        "sideways-rl" => WritingMode::SidewaysRl,
        "sideways-lr" => WritingMode::SidewaysLr,
        _ => return None,
    })
}

/// UA-значения fieldset/legend логические, а UA-фаза пишет физические стороны по `writing-mode`,
/// унаследованному к этому моменту. Собственный `writing-mode` из автор-CSS приходит позже: если он
/// отличается, UA-фаза повторяется для него поверх полей `pre` — до применения автор-деклараций,
/// которые перекроют результат как обычно.
pub(in crate::style) fn redo_ua_fieldset_for_writing_mode(
    doc: &Document,
    node: NodeId,
    style: &mut ComputedStyle,
    pre: UaFieldsetFields,
    wm: WritingMode,
) {
    if style.writing_mode == wm {
        return;
    }
    let UaFieldsetFields { margin: [mt, mr, mb, ml], padding: [pt, pr, pb, pl], min_width, min_height } = pre;
    (style.margin_top, style.margin_right, style.margin_bottom, style.margin_left) = (mt, mr, mb, ml);
    (style.padding_top, style.padding_right, style.padding_bottom, style.padding_left) = (pt, pr, pb, pl);
    (style.min_width, style.min_height) = (min_width, min_height);
    style.writing_mode = wm;
    apply_ua_fieldset_style(doc, node, style);
}
/// UA stylesheet для `<body>` (HTML Rendering §14.3.3): `body { margin: 8px }`.
///
/// Без этого правила `<body>` прижимается вплотную к краю viewport, и весь
/// контент в нормальном потоке сдвинут на 8px относительно настоящих браузеров.
/// Применяется ДО CSS-каскада, поэтому author `body { margin: 0 }` или
/// `* { margin: 0 }` перекрывает его (как в большинстве graphic-тестов с reset).
///
/// BUG-204: страницы anchor-positioning (тесты 85–89) без CSS-reset расходились
/// с Edge на ~2% — Edge сдвигал `.__f`-рамку на 8px (body margin), Lumen рисовал
/// её вплотную к краю.
pub(in crate::style) fn apply_ua_body_margin(doc: &Document, node: NodeId, style: &mut ComputedStyle) {
    let NodeData::Element { name, .. } = &doc.get(node).data else {
        return;
    };
    if name.local.as_str() != "body" {
        return;
    }
    style.margin_top = LengthOrAuto::Length(Length::Px(8.0));
    style.margin_right = LengthOrAuto::Length(Length::Px(8.0));
    style.margin_bottom = LengthOrAuto::Length(Length::Px(8.0));
    style.margin_left = LengthOrAuto::Length(Length::Px(8.0));
}
/// UA stylesheet для `<h1>`–`<h6>` (HTML Rendering §15.3.3 «Sections and headings»).
///
/// Браузеры задают заголовкам увеличенный `font-size` (em относительно
/// родителя) и вертикальные `margin` (em относительно собственного
/// computed font-size). `font-weight: bold` уже выставляется `ua_font_weight`.
///
/// `font_size` пишется как computed px (`inherited.font_size * factor`) — так же,
/// как `ua_font_size_factor` для `<small>`/`<sub>`/`<sup>`; author `font-size`
/// перекроет его в font-size pre-pass. Маргины задаются как `Em`, поэтому
/// резолвятся против финального font-size заголовка на этапе layout; author CSS
/// перекроет их в main-pass каскада.
///
/// Значения (font-size factor, vertical margin em):
/// h1 2.0/0.67, h2 1.5/0.83, h3 1.17/1.0, h4 1.0/1.33, h5 0.83/1.67, h6 0.67/2.33.
pub(in crate::style) fn apply_ua_heading_style(doc: &Document, node: NodeId, inherited: &ComputedStyle, style: &mut ComputedStyle) {
    let NodeData::Element { name, .. } = &doc.get(node).data else {
        return;
    };
    let (size_factor, margin_em) = match name.local.as_str() {
        "h1" => (2.0, 0.67),
        "h2" => (1.5, 0.83),
        "h3" => (1.17, 1.0),
        "h4" => (1.0, 1.33),
        "h5" => (0.83, 1.67),
        "h6" => (0.67, 2.33),
        _ => return,
    };
    style.font_size = inherited.font_size * size_factor;
    style.margin_top = LengthOrAuto::Length(Length::Em(margin_em));
    style.margin_bottom = LengthOrAuto::Length(Length::Em(margin_em));
}
/// UA stylesheet для блочных элементов с полями (HTML Rendering §15.3.3–§15.3.7, §15.3.12):
/// `p, dl, pre, menu, ul, ol` — `margin-block: 1em`; `blockquote, figure` — `1em 40px`;
/// `dd` — `margin-inline-start: 40px`; `ul, ol, menu` — `padding-inline-start: 40px`.
/// Список, вложенный в `dir/dl/menu/ol/ul`, вертикальных полей не имеет.
/// Применяется ДО author-каскада. Направление письма не учитывается (физическая левая сторона).
pub(in crate::style) fn apply_ua_block_margins(doc: &Document, node: NodeId, style: &mut ComputedStyle) {
    let node_ref = doc.get(node);
    let NodeData::Element { name, .. } = &node_ref.data else {
        return;
    };
    let px = |v: f32| LengthOrAuto::Length(Length::Px(v));
    let tag = name.local.as_str();
    let (vertical, side) = match tag {
        "p" | "pre" => (true, None),
        "dl" | "menu" | "ul" | "ol" => (true, None),
        "blockquote" | "figure" => (true, Some(40.0)),
        "dd" => (false, Some(40.0)),
        _ => return,
    };
    if vertical {
        let nested = matches!(tag, "dl" | "menu" | "ul" | "ol") && {
            let mut cur = node_ref.parent;
            let mut found = false;
            while let Some(p) = cur {
                let p_ref = doc.get(p);
                if let NodeData::Element { name: pname, .. } = &p_ref.data
                    && matches!(pname.local.as_str(), "dir" | "dl" | "menu" | "ol" | "ul")
                {
                    found = true;
                    break;
                }
                cur = p_ref.parent;
            }
            found
        };
        let v = || if nested { px(0.0) } else { LengthOrAuto::Length(Length::Em(1.0)) };
        style.margin_top = v();
        style.margin_bottom = v();
    }
    if let Some(s) = side {
        style.margin_left = px(s);
        style.margin_right = px(if tag == "dd" { 0.0 } else { s });
    }
    if matches!(tag, "ul" | "ol" | "menu") {
        style.padding_left = Length::Px(40.0);
    }
}
/// UA-поля блока в горизонтальной интерпретации: `(margin-top, margin-right, margin-bottom,
/// margin-left, padding-left)` после UA-фазы — до того, как author-каскад мог их тронуть.
pub(in crate::style) type UaBlockBox = (LengthOrAuto, LengthOrAuto, LengthOrAuto, LengthOrAuto, Length);

/// HTML Rendering §15.3 задаёт эти поля логическими (`margin-block: 1em`, `margin-inline: 40px`,
/// `padding-inline-start: 40px`), а UA-фаза пишет физические стороны. Снимок нужен, чтобы после
/// author-каскада перенести нетронутые UA-значения на стороны вертикального режима
/// ([`swap_ua_block_box_for_vertical`]). `None` для элементов без таких полей.
pub(in crate::style) fn snapshot_ua_block_box(doc: &Document, node: NodeId, style: &ComputedStyle) -> Option<UaBlockBox> {
    let NodeData::Element { name, .. } = &doc.get(node).data else {
        return None;
    };
    matches!(
        name.local.as_str(),
        "p" | "pre" | "dl" | "menu" | "ul" | "ol" | "blockquote" | "figure" | "dd"
            | "h1" | "h2" | "h3" | "h4" | "h5" | "h6"
    )
    .then(|| {
        (
            style.margin_top.clone(),
            style.margin_right.clone(),
            style.margin_bottom.clone(),
            style.margin_left.clone(),
            style.padding_left.clone(),
        )
    })
}

/// CSS Logical L1 + HTML Rendering §15.3: в `vertical-*`/`sideways-*` UA-поля блока лежат на осях
/// режима — блочные (`margin-block`) на левой/правой стороне, строчные (`margin-inline`,
/// `padding-inline-start`) на верхней/нижней. Пара сторон, которую author-CSS не менял, переезжает;
/// тронутая автором остаётся как есть.
pub(in crate::style) fn swap_ua_block_box_for_vertical(style: &mut ComputedStyle, ua: &UaBlockBox) {
    if style.writing_mode == WritingMode::HorizontalTb {
        return;
    }
    let (top, right, bottom, left, pad_left) = ua;
    let block_untouched = style.margin_top == *top && style.margin_bottom == *bottom;
    let inline_untouched = style.margin_left == *left && style.margin_right == *right;
    if !(block_untouched && inline_untouched) {
        return;
    }
    style.margin_top = left.clone();
    style.margin_bottom = right.clone();
    style.margin_left = top.clone();
    style.margin_right = bottom.clone();
    if style.padding_left == *pad_left && *pad_left != Length::Px(0.0) {
        style.padding_top = pad_left.clone();
        style.padding_left = Length::Px(0.0);
    }
}
/// UA stylesheet для HTML form controls (HTML5 §15.5 «Rendering»).
///
/// Returns UA colors `(border, background, foreground)` for form controls.
///
/// Approximates CSS Color 4 system-color keywords (`ButtonFace`, `Field`,
/// `ButtonText`, `FieldText`) without a full system-color implementation.
/// Used by `apply_ua_form_controls` to theme controls for light/dark mode.
///
/// - Light: border #767676 / bg white (inputs) or #efefef (button) / fg black
/// - Dark:  border #616161 / bg #1e1e1e (inputs) or #3a3a3c (button) / fg white
///
/// Связка с `ComputedStyle.color_scheme` сделана: тёмный вариант берётся
/// через `color_scheme.used_dark(dark_mode)` (полная поддержка ключевых слов
/// system-color — см. `resolve_system_colors_in_style`).
pub fn ua_form_element_colors(tag: &str, dark_mode: bool) -> (CssColor, CssColor, Color) {
    if dark_mode {
        let border = CssColor::Rgba(Color { r: 97, g: 97, b: 97, a: 255 });
        let fg = Color { r: 255, g: 255, b: 255, a: 255 };
        let bg = if tag == "button" {
            CssColor::Rgba(Color { r: 58, g: 58, b: 60, a: 255 })
        } else {
            CssColor::Rgba(Color { r: 30, g: 30, b: 30, a: 255 })
        };
        (border, bg, fg)
    } else {
        let border = CssColor::Rgba(Color { r: 118, g: 118, b: 118, a: 255 });
        let fg = Color { r: 0, g: 0, b: 0, a: 255 };
        let bg = if tag == "button" {
            CssColor::Rgba(Color { r: 239, g: 239, b: 239, a: 255 })
        } else {
            CssColor::Rgba(Color { r: 255, g: 255, b: 255, a: 255 })
        };
        (border, bg, fg)
    }
}
/// Применяется ДО CSS-каскада — любой author-rule перекрывает.
/// - `<input type=hidden>` → `display: none`
/// - `<input type=checkbox|radio>` → 13×13 px
/// - `<input>` (остальные) → 174×21 px
/// - `<button>` → height 21 px
/// - `<textarea>` → 200×48 px
/// - `<select>` → height 21 px
/// - `<progress>` → 300×16 px
/// - `<meter>` → 300×16 px
/// - Все кроме hidden → border, background, color по `ua_form_element_colors`
pub(in crate::style) fn apply_ua_form_controls(doc: &Document, node: NodeId, style: &mut ComputedStyle, dark_mode: bool) {
    let NodeData::Element { name, .. } = &doc.get(node).data else { return; };
    let tag = name.local.as_str();
    match tag {
        "input" => {
            let ty = doc
                .get(node)
                .get_attr("type")
                .map(|s| s.to_ascii_lowercase())
                .unwrap_or_else(|| "text".to_string());
            match ty.trim() {
                "hidden" => {
                    style.display = Display::None;
                    return;
                }
                "checkbox" | "radio" => {
                    style.width = Some(Length::Px(13.0));
                    style.width_is_ua_default = true;
                    style.height = Some(Length::Px(13.0));
                    style.height_is_ua_default = true;
                }
                "range" => {
                    style.width = Some(Length::Px(129.0));
                    style.width_is_ua_default = true;
                    style.height = Some(Length::Px(20.0));
                    style.height_is_ua_default = true;
                    // Range input has no visible border — track/thumb are drawn by paint.
                    return;
                }
                _ => {
                    style.width = Some(Length::Px(174.0));
                    style.width_is_ua_default = true;
                    style.height = Some(Length::Px(21.0));
                    style.height_is_ua_default = true;
                }
            }
        }
        "button" => {
            style.height = Some(Length::Px(21.0));
            style.height_is_ua_default = true;
        }
        "textarea" => {
            style.width = Some(Length::Px(200.0));
            style.width_is_ua_default = true;
            style.height = Some(Length::Px(48.0));
            style.height_is_ua_default = true;
        }
        "select" => {
            style.height = Some(Length::Px(21.0));
            style.height_is_ua_default = true;
        }
        "progress" | "meter" => {
            style.width = Some(Length::Px(300.0));
            style.width_is_ua_default = true;
            style.height = Some(Length::Px(16.0));
            style.height_is_ua_default = true;
        }
        _ => return,
    }
    let (border, bg, fg) = ua_form_element_colors(tag, dark_mode);
    style.border_top_width = 1.0;
    style.border_right_width = 1.0;
    style.border_bottom_width = 1.0;
    style.border_left_width = 1.0;
    style.border_top_style = BorderStyle::Solid;
    style.border_right_style = BorderStyle::Solid;
    style.border_bottom_style = BorderStyle::Solid;
    style.border_left_style = BorderStyle::Solid;
    style.border_top_color = border;
    style.border_right_color = border;
    style.border_bottom_color = border;
    style.border_left_color = border;
    style.background_color = Some(bg);
    style.color = fg;
    style.color_css = None;
}
/// CSS Overflow L5 §scroll-marker + Chromium `scroll_marker.css`: `::scroll-marker`
/// стилизуется как непосещённая ссылка — `color: -webkit-link`,
/// `text-decoration: underline`, `cursor: pointer`. Author-правила применяются
/// после и перекрывают каждую часть (как у `::scroll-button()`).
pub(in crate::style) fn apply_ua_scroll_marker(style: &mut ComputedStyle) {
    style.color = Color { r: 0, g: 0, b: 238, a: 255 }; // #0000ee — `-webkit-link`
    style.color_css = None;
    style.text_decoration_line.underline = true;
    style.text_decoration_line_declared = true;
    style.cursor = Cursor::Pointer;
}
/// CSS Overflow L5 §scroll-buttons: `::scroll-button()` is a button-like box, so it starts with the
/// `<button>` look (1px border, face colours, 21px content height, centred text, `inline-block`; like Lumen's
/// `<button>` it has no padding and stays `content-box`);
/// author rules, applied afterwards, override each part. An author
/// `background`/`border`/`padding` (or `appearance: none`) drops this UA box
/// styling the same way it does on `<button>` — see the appearance-disabling
/// pass in `style::pseudo` (`::scroll-button` is a widget in its own right,
/// the origin element's tag is irrelevant).
pub(in crate::style) fn apply_ua_scroll_button(style: &mut ComputedStyle, dark_mode: bool) {
    let (border, bg, fg) = ua_form_element_colors("button", dark_mode);
    style.display = Display::InlineBlock;
    style.text_align = TextAlign::Center;
    for w in [
        &mut style.border_top_width,
        &mut style.border_right_width,
        &mut style.border_bottom_width,
        &mut style.border_left_width,
    ] {
        *w = 1.0;
    }
    style.border_top_style = BorderStyle::Solid;
    style.border_right_style = BorderStyle::Solid;
    style.border_bottom_style = BorderStyle::Solid;
    style.border_left_style = BorderStyle::Solid;
    style.border_top_color = border;
    style.border_right_color = border;
    style.border_bottom_color = border;
    style.border_left_color = border;
    style.height = Some(Length::Px(21.0));
    style.height_is_ua_default = true;
    style.background_color = Some(bg);
    style.color = fg;
    style.color_css = None;
}
/// CSS Basic UI L4 §4.4 — post-cascade pass: when `field-sizing: content` was set
/// by the author stylesheet, clears any UA-supplied `width`/`height` on text-entry
/// controls so that `lay_out` will call `field_sizing_content_intrinsic` instead.
///
/// Must run AFTER the CSS cascade so that author `field-sizing: content` is final.
pub(in crate::style) fn apply_ua_form_controls_field_sizing_clear(doc: &Document, node: NodeId, style: &mut ComputedStyle) {
    let NodeData::Element { name, .. } = &doc.get(node).data else { return; };
    match name.local.as_str() {
        "input" => {
            let ty = doc
                .get(node)
                .get_attr("type")
                .map(|s| s.to_ascii_lowercase())
                .unwrap_or_else(|| "text".to_string());
            // Only text-entry types are eligible; checkbox/radio/range use fixed sizes.
            match ty.trim() {
                "checkbox" | "radio" | "range" | "hidden" => {}
                _ => {
                    style.width = None;
                    style.height = None;
                }
            }
        }
        "textarea" => {
            style.width = None;
            style.height = None;
        }
        _ => {}
    }
}
/// CSS Basic UI L4 §5 — strips UA-default styling (border, padding, background)
/// from a form control under `appearance: none`.
///
/// Called *before* the author cascade (gated on the pre-scanned cascade-winning
/// `appearance` value, see `compute_style`) so author-specified
/// border/background/padding declarations apply on top of the cleared UA
/// defaults. Running this *after* the cascade (the pre-BUG-211 behaviour)
/// clobbered author values, leaving content-sized fields with width-0 borders
/// and a transparent background.
///
/// `strip_border` is false for the author-styling-disabled path (an author
/// `background-*`/`padding-*` with `appearance: auto` staying) unless the
/// author actually declared a border: the UA border is a stylesheet rule, not
/// native painting, and Chrome keeps it under background/padding restyling —
/// stripping it with them cost the portal's textarea 2px of height (L-21). An
/// explicit `appearance: none` or an author border declaration strips it
/// exactly as BUG-1277 decided.
///
/// Applies to: <input>, <button>, <select>, <textarea>, <progress>, <meter>.
pub(in crate::style) fn strip_ua_appearance_box_styling(
    doc: &Document,
    node: NodeId,
    style: &mut ComputedStyle,
    strip_border: bool,
) {
    let NodeData::Element { name, .. } = &doc.get(node).data else { return; };
    match name.local.as_str() {
        "input" | "button" | "select" | "textarea" | "progress" | "meter" => {
            if strip_border {
                // Remove UA border. The style goes too (back to the initial `none`), so a
                // lone author `border-*-width` — e.g. the computed UA value copied into an
                // appearance-disabling declaration — does not resurrect a border that the
                // `appearance: none` form of the same control does not have (BUG-1277).
                style.border_top_width = 0.0;
                style.border_right_width = 0.0;
                style.border_bottom_width = 0.0;
                style.border_left_width = 0.0;
                style.border_top_style = BorderStyle::None;
                style.border_right_style = BorderStyle::None;
                style.border_bottom_style = BorderStyle::None;
                style.border_left_style = BorderStyle::None;
            }
            // Remove UA padding
            style.padding_top = Length::Px(0.0);
            style.padding_right = Length::Px(0.0);
            style.padding_bottom = Length::Px(0.0);
            style.padding_left = Length::Px(0.0);
            // Remove UA background (fully transparent)
            style.background_color = Some(CssColor::Rgba(Color { r: 0, g: 0, b: 0, a: 0 }));
        }
        _ => {}
    }
}
/// CSS UI L4 §appearance-disabling-properties: author declarations that turn a
/// native widget (`appearance: auto`) into used `appearance: none`.
pub(in crate::style) fn is_appearance_disabling_property(prop: &str) -> bool {
    prop == "background"
        || prop == "border"
        || prop == "padding"
        || prop.starts_with("background-")
        || prop.starts_with("border-")
        || prop.starts_with("padding-")
}

/// Widgets for which the disabling properties apply (HTML LS §15.5): everything
/// except checkbox/radio/range inputs and dropdown `<select>`. A color input is in the set
/// (WPT `compute-kind-widget-fallback-color-input-ref.html`); paint keeps its swatch under
/// used `appearance: none`, so an author border/background only restyles the box.
pub(in crate::style) fn is_disableable_widget(doc: &Document, node: NodeId) -> bool {
    let n = doc.get(node);
    let NodeData::Element { name, .. } = &n.data else { return false; };
    match name.local.as_str() {
        "button" | "textarea" | "meter" | "progress" => true,
        "input" => !n.get_attr("type").is_some_and(|t| {
            let t = t.trim();
            ["checkbox", "radio", "range", "hidden"].iter().any(|k| t.eq_ignore_ascii_case(k))
        }),
        "select" => {
            n.get_attr("multiple").is_some()
                || n.get_attr("size").and_then(|v| v.trim().parse::<u32>().ok()).is_some_and(|v| v > 1)
        }
        _ => false,
    }
}
/// UA stylesheet (HTML5 §15.3.9): `<dialog>` renders block-level when open and
/// `display: none` without the `open` attribute.
///
/// The spec's UA sheet blockifies `<dialog>` through `position: absolute`;
/// until top-layer positioning exists in layout (BUG-1777 slice), the open
/// case is spelled out as `display: block` — on the engine's inline default an
/// open dialog merges into the parent's inline run and its rect keys to the
/// parent's box, which is what broke `abspos-dialog-layout.html`.
pub(in crate::style) fn apply_ua_dialog_display(doc: &Document, node: NodeId, style: &mut ComputedStyle) {
    let NodeData::Element { name, .. } = &doc.get(node).data else { return; };
    if name.local.as_str() == "dialog" {
        style.display = if doc.get(node).get_attr("open").is_some() {
            Display::Block
        } else {
            Display::None
        };
    }
}
/// UA stylesheet (HTML Rendering §15.3.8): `td, th { padding: 1px }`.
///
/// Table cells get a default 1px padding on all four sides. The legacy
/// `cellpadding` attribute on the nearest ancestor `<table>` overrides this for
/// every cell (HTML §14.3.9.1): a non-negative numeric value sets the padding,
/// so `cellpadding="0"` (ubiquitous in legacy layout tables) restores zero.
/// Applied during the pre-cascade UA phase so author `padding` declarations win.
pub(in crate::style) fn apply_ua_table_cell_padding(doc: &Document, node: NodeId, style: &mut ComputedStyle) {
    let node_ref = doc.get(node);
    let NodeData::Element { name, .. } = &node_ref.data else { return; };
    if !matches!(name.local.as_str(), "td" | "th") {
        return;
    }
    // Default 1px; an ancestor <table cellpadding=N> overrides it.
    let mut pad = 1.0_f32;
    let mut cur = node_ref.parent;
    while let Some(p) = cur {
        let p_ref = doc.get(p);
        if let NodeData::Element { name: pname, .. } = &p_ref.data
            && pname.local.as_str() == "table"
        {
            if let Some(v) = p_ref.get_attr("cellpadding")
                && let Ok(n) = v.trim().parse::<f32>()
                && n >= 0.0
            {
                pad = n;
            }
            break;
        }
        cur = p_ref.parent;
    }
    style.padding_top = Length::Px(pad);
    style.padding_right = Length::Px(pad);
    style.padding_bottom = Length::Px(pad);
    style.padding_left = Length::Px(pad);
}
/// UA stylesheet (HTML Rendering §15.3.2 / §15.3.8): `<table>` default styles.
/// `border-spacing: 2px`, `box-sizing: border-box`, `border-collapse: separate`,
/// `text-indent: 0`. Applied pre-cascade so author CSS wins.
pub(in crate::style) fn apply_ua_table_styles(doc: &Document, node: NodeId, style: &mut ComputedStyle) {
    let node_ref = doc.get(node);
    let NodeData::Element { name, .. } = &node_ref.data else { return };
    if name.local.as_str() != "table" {
        return;
    }
    // HTML spec default: border-spacing: 2px
    style.border_spacing_h = 2.0;
    style.border_spacing_v = 2.0;
    // HTML spec default: box-sizing: border-box
    style.box_sizing = BoxSizing::BorderBox;
    // HTML spec default: border-collapse: separate (already default in ComputedStyle::initial)
    // HTML spec default: text-indent: 0 (reset from parent)
    style.text_indent = Length::Px(0.0);
}
/// UA stylesheet (HTML LS §3.2.6.2 / Rendering §hiddenCSS): the `hidden`
/// attribute's presentational effect.
///
/// `hidden` (absent value or any value other than an ASCII case-insensitive
/// `until-found`) means `display: none` — the element and its subtree are
/// removed from rendering entirely. `hidden="until-found"` means
/// `content-visibility: hidden` instead: the element keeps its box (still
/// participates in layout/hit-testing per `content-visibility`'s own rules)
/// but its rendering is skipped, and — unlike plain `display: none` —
/// the subtree stays reachable for `beforematch` reveal steps (fragment
/// navigation / find-in-page / `Element.focus()` — GAP-BEFOREMATCH tracks
/// the reveal algorithm itself, not this presentational rule).
///
/// Applied during the pre-cascade UA phase, so author `display`/
/// `content-visibility` declarations override it (UA origin has the lowest
/// cascade priority) — exactly like `apply_ua_dialog_display` above.
pub(in crate::style) fn apply_ua_hidden(doc: &Document, node: NodeId, style: &mut ComputedStyle) {
    let Some(v) = doc.get(node).get_attr("hidden") else { return };
    if v.eq_ignore_ascii_case("until-found") {
        style.content_visibility = ContentVisibility::Hidden;
    } else {
        style.display = Display::None;
    }
}
/// UA stylesheet (HTML LS §15.5.4, GAP-UASHADOWSLOT): the content slot of a
/// `<details>`' UA shadow tree — `::details-content` in the spec's own sheet —
/// is `display: block`, and `content-visibility: hidden` while the element has
/// no `open` attribute. That is what hides a closed `<details>`' content: the
/// slot keeps a zero-size box, everything slotted into it is skipped.
///
/// The slot is keyed by [`lumen_dom::Document::ua_slot_role`], not by a selector: no
/// author rule can name a node of a closed UA shadow tree.
pub(in crate::style) fn apply_ua_slot(doc: &Document, node: NodeId, style: &mut ComputedStyle) {
    let Some((lumen_dom::UaSlotRole::DetailsContent, host)) = doc.ua_slot_role(node) else { return };
    style.display = Display::Block;
    if doc.get(host).get_attr("open").is_none() {
        style.content_visibility = ContentVisibility::Hidden;
    }
}
/// UA stylesheet (WebVTT §7.4 «Applying CSS properties to WebVTT Node
/// Objects», срез VTT-RENDER-S4): стили узлов поддерева cue в закрытой
/// UA-тени `<video>` — роль ставит [`lumen_dom::Document::ua_vtt_role`]
/// (срез S3), дерево строит `Document::set_vtt_cues`. Фаза — до
/// author-каскада (рядом с [`apply_ua_slot`]), поэтому авторские правила и
/// inline-геометрия cue из `cue_box_css` побеждают. Для узла вне UA-тени
/// `<video>` — no-op: роль `None`, светлое дерево функция не трогает.
///
/// `inherited` — вычисленный стиль родителя в композитном дереве: для
/// контейнера cue это боксы `<video>`, у которых `build.rs` к этому моменту
/// уже заполнил высоту (явная или UA-дефолт 150). Оттуда берётся
/// `font-size` = 5 % высоты видео (§7.4 задаёт его через `vh` от области
/// видео; по брифу среза — от высоты бокса Video).
pub(in crate::style) fn apply_ua_vtt(
    doc: &Document,
    node: NodeId,
    style: &mut ComputedStyle,
    inherited: &ComputedStyle,
) {
    use crate::style::{Overflow, OverflowWrap, Position, UnicodeBidi};
    let Some((role, _)) = doc.ua_vtt_role(node) else { return };
    match role {
        lumen_dom::UaVttRole::Container => {
            // §7.4: контейнер cue — блок размером с область видео, обрезающий
            // вылезшие cue-боксы.
            style.display = Display::Block;
            style.position = Position::Relative;
            style.width = Some(Length::Percent(100.0));
            style.height = Some(Length::Percent(100.0));
            style.overflow_x = Overflow::Hidden;
            style.overflow_y = Overflow::Hidden;
            let video_height = match inherited.height {
                Some(Length::Px(h)) if h > 0.0 => h,
                _ => 150.0,
            };
            style.font_size = video_height * 0.05;
            style.font_family = std::sync::Arc::new(vec!["sans-serif".to_string()]);
            style.color = Color::WHITE;
        }
        lumen_dom::UaVttRole::CueBox => {
            // `position: absolute` и геометрия (`left`/`width`/`top|bottom`,
            // `writing-mode`, `text-align`) лежат в inline `style` узла из
            // `cue_box_css` (author-происхождение, применится позже). Здесь —
            // только типографика §7.4.
            style.display = Display::Block;
            style.unicode_bidi = UnicodeBidi::Plaintext;
            style.overflow_wrap = OverflowWrap::BreakWord;
            style.white_space = WhiteSpace::PreLine;
        }
        lumen_dom::UaVttRole::Background => {
            // §7.4: фон cue — полупрозрачный чёрный под всем текстом cue.
            style.display = Display::Inline;
            style.background_color = Some(CssColor::Rgba(Color { r: 0, g: 0, b: 0, a: 204 }));
        }
        lumen_dom::UaVttRole::Node => {
            // §7.4: узлы cue text — `b` жирным, `i` курсивом, `u` с
            // подчёркиванием. `ruby`/`rt` по §7.4 — `display: ruby`/
            // `ruby-text`, но таких значений в `Display` нет — fallback
            // `inline` (дефолт и так inline, отдельной записи не нужно).
            let NodeData::Element { name, .. } = &doc.get(node).data else { return };
            match name.local.as_str() {
                "b" => style.font_weight = FontWeight::BOLD,
                "i" => style.font_style = FontStyle::Italic,
                "u" => style.text_decoration_line.underline = true,
                _ => {}
            }
        }
    }
}
/// UA stylesheet (HTML Rendering §15.4.2 / CSS UI L4 §6.4), нормальная часть:
/// `dialog:modal { interactivity: auto }` и `:fullscreen { interactivity: auto }`.
///
/// Модальный `<dialog>` и fullscreen-элемент вновь интерактивны внутри inert-
/// поддерева: значение `auto` перекрывает унаследованное `inert`. Применяется в
/// pre-cascade UA-фазе, поэтому author `interactivity` перекрывает его.
/// Sentinel-атрибуты `data-lumen-modal` / `data-lumen-fullscreen` ставит JS-шим
/// (см. `matching/forms.rs`, `:modal` / `:fullscreen`).
pub(in crate::style) fn apply_ua_interactivity(doc: &Document, node: NodeId, style: &mut ComputedStyle) {
    let n = doc.get(node);
    let NodeData::Element { name, .. } = &n.data else { return };
    let modal_dialog = name.local.as_str() == "dialog" && n.get_attr("data-lumen-modal").is_some();
    if modal_dialog || n.get_attr("data-lumen-fullscreen").is_some() {
        style.interactivity = Interactivity::Auto;
    }
}

/// UA stylesheet (HTML Rendering §15.4.2): `[inert] { interactivity: inert !important }`.
///
/// `!important` в UA-происхождении побеждает любое author-значение (в т.ч. `all:
/// initial` и inline `style`), поэтому вызывается после author-каскада, как
/// `<marquee> { overflow: hidden !important }`. Потомкам inert-элемента значение
/// достаётся наследованием — author `interactivity: auto` на потомке его снимает.
pub(in crate::style) fn apply_ua_inert_important(doc: &Document, node: NodeId, style: &mut ComputedStyle) {
    if doc.get(node).get_attr("inert").is_some() {
        style.interactivity = Interactivity::Inert;
    }
}

/// HTML LS `parse integer` rules (§2.3.4.1): optional leading whitespace, `+`/`-`, digits;
/// anything after the digits is ignored, no digits → `None`.
fn parse_html_integer(s: &str) -> Option<i32> {
    let s = s.trim_start_matches(|c: char| c.is_ascii_whitespace());
    let (neg, rest) = match s.as_bytes().first()? {
        b'-' => (true, &s[1..]),
        b'+' => (false, &s[1..]),
        _ => (false, s),
    };
    let digits: &str = &rest[..rest.bytes().take_while(u8::is_ascii_digit).count()];
    if digits.is_empty() {
        return None;
    }
    let v = digits.parse::<i64>().unwrap_or(i64::MAX).min(i64::from(i32::MAX));
    Some(if neg { -(v as i32) } else { v as i32 })
}

/// HTML Rendering §15.3.7 `type` attribute → `list-style-type`. `numbered` admits the `<ol>`
/// keywords (`1`/`a`/`A`/`i`/`I`, case-sensitive), `bulleted` the `<ul>` ones
/// (`disc`/`circle`/`square`, ASCII case-insensitive).
fn list_type_attr(v: &str, numbered: bool, bulleted: bool) -> Option<ListStyleType> {
    if numbered {
        match v {
            "1" => return Some(ListStyleType::Decimal),
            "a" => return Some(ListStyleType::LowerAlpha),
            "A" => return Some(ListStyleType::UpperAlpha),
            "i" => return Some(ListStyleType::LowerRoman),
            "I" => return Some(ListStyleType::UpperRoman),
            _ => {}
        }
    }
    if bulleted {
        if v.eq_ignore_ascii_case("disc") {
            return Some(ListStyleType::Disc);
        } else if v.eq_ignore_ascii_case("circle") {
            return Some(ListStyleType::Circle);
        } else if v.eq_ignore_ascii_case("square") {
            return Some(ListStyleType::Square);
        }
    }
    None
}

fn is_list_container(doc: &Document, node: NodeId) -> bool {
    matches!(&doc.get(node).data, NodeData::Element { name, .. }
        if matches!(name.local.as_str(), "ol" | "ul" | "menu" | "dir"))
}

fn is_li(doc: &Document, node: NodeId) -> bool {
    matches!(&doc.get(node).data, NodeData::Element { name, .. } if name.local.as_str() == "li")
}

/// UA stylesheet (HTML Rendering §15.3.7 «Lists»): marker type of `<ol>`/`<ul>`/`<menu>`/`<li>`
/// (`decimal`; `disc`→`circle`→`square` by list nesting; the `type` attribute) and the implicit
/// `list-item` counter — `ol, ul, menu { counter-reset: list-item }`, `li { counter-increment:
/// list-item }` — with `<ol start>`, `<ol reversed>` and `<li value>` folded into the values
/// (BUG-1547). Pre-cascade UA phase: author `list-style-type`/`counter-*` declarations win.
pub(in crate::style) fn apply_ua_list(doc: &Document, node: NodeId, style: &mut ComputedStyle) {
    let NodeData::Element { name, .. } = &doc.get(node).data else { return };
    let el = doc.get(node);
    match name.local.as_str() {
        tag @ ("ol" | "ul" | "menu" | "dir") => {
            let ordered = tag == "ol";
            let mut depth = 0usize;
            let mut cur = el.parent;
            while let Some(p) = cur {
                if is_list_container(doc, p) {
                    depth += 1;
                }
                cur = doc.get(p).parent;
            }
            style.list_style_type = el
                .get_attr("type")
                .and_then(|v| list_type_attr(v, ordered, !ordered))
                .unwrap_or(if ordered {
                    ListStyleType::Decimal
                } else {
                    match depth {
                        0 => ListStyleType::Disc,
                        1 => ListStyleType::Circle,
                        _ => ListStyleType::Square,
                    }
                });
            let mut start = 0;
            if ordered {
                let reversed = el.get_attr("reversed").is_some();
                let explicit = el.get_attr("start").and_then(parse_html_integer);
                start = match (explicit, reversed) {
                    (Some(s), false) => s.saturating_sub(1),
                    (Some(s), true) => s.saturating_add(1),
                    (None, false) => 0,
                    // HTML LS §4.4.5: a reversed list counts down from its number of items.
                    (None, true) => {
                        let items = el.children.iter().filter(|&&c| is_li(doc, c)).count();
                        i32::try_from(items).unwrap_or(i32::MAX).saturating_add(1)
                    }
                };
            }
            style.counter_reset = vec![("list-item".to_owned(), start)];
        }
        "li" => {
            let parent = el.parent;
            let in_ol = parent.is_some_and(|p| {
                matches!(&doc.get(p).data, NodeData::Element { name, .. } if name.local.as_str() == "ol")
            });
            let reversed = in_ol && parent.is_some_and(|p| doc.get(p).get_attr("reversed").is_some());
            if let Some(t) = el.get_attr("type").and_then(|v| list_type_attr(v, true, true)) {
                style.list_style_type = t;
            }
            style.counter_increment = vec![("list-item".to_owned(), if reversed { -1 } else { 1 })];
            if let Some(v) = el.get_attr("value").and_then(parse_html_integer) {
                style.counter_set = vec![("list-item".to_owned(), v)];
            }
        }
        _ => {}
    }
}
