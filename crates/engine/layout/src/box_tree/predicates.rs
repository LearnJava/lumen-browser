//! CSS Scrollbars L1 §6.2 scrollbar-gutter reservation and replaced-box
//! element-name predicates (`is_{image,video,canvas,audio,iframe,picture}_element`).
//!
//! Перенесено батчем SPLIT-BT19 из `crates/engine/layout/src/box_tree.rs`
//! (анкер `const SCROLLBAR_GUTTER_AUTO` до конца головного региона файла)
//! без правок тел.

use super::*;

/// Layout-side gutter width for `scrollbar-width: auto` in CSS px.
///
/// Must match `SCROLLBAR_WIDTH` constant in `lumen_paint::display_list` so that
/// the space reserved in layout equals the painted scrollbar track width.
// CSS: scrollbar-width — P4: if the paint-side constant changes, update this too.
pub(crate) const SCROLLBAR_GUTTER_AUTO: f32 = 12.0;

/// Layout-side gutter width for `scrollbar-width: thin` in CSS px.
///
/// Must match `SCROLLBAR_WIDTH_THIN` in `lumen_paint::display_list`.
// CSS: scrollbar-width — P4: keep in sync with SCROLLBAR_WIDTH_THIN in display_list.rs.
const SCROLLBAR_GUTTER_THIN: f32 = 6.0;

/// CSS Scrollbars L1 §6.2 — inline-axis (horizontal) scrollbar gutter reservation.
///
/// Lumen renders overlay scrollbars, so by default (`scrollbar-gutter: auto`)
/// the scrollbar track overlaps content and no space is reserved in layout.
/// With `scrollbar-gutter: stable`, the UA must always reserve the gutter to
/// prevent layout shift when the scrollbar appears or disappears.
///
/// Returns the CSS px width to subtract from `content_width` before laying out children.
/// Only non-zero when `overflow-y` is `scroll`, `auto` or `hidden` AND `scrollbar-gutter`
/// is `stable` or `stable both-edges` AND `scrollbar-width` is not `none`. `hidden`
/// establishes a scroll container per CSS Overflow L3 §3.3 (still programmatically
/// scrollable via script even though the UA never paints a scrollbar for it), so
/// `stable` reserves its gutter the same as `scroll`/`auto` — WPT
/// `css/css-overflow/scrollbar-gutter-001.html` "overflow hidden, scrollbar-gutter
/// stable" asserts exactly this. `visible` and `clip` are excluded: `visible` never
/// establishes a scroll container, and `clip` explicitly disables the scrolling
/// machinery outright (CSS Overflow L3 §3.4), so neither can ever show a scrollbar.
///
// CSS: scrollbar-width, scrollbar-gutter — P4: verify SCROLLBAR_GUTTER_* match
// SCROLLBAR_WIDTH / SCROLLBAR_WIDTH_THIN in lumen_paint::display_list.
pub(crate) fn scrollbar_gutter_inline(s: &ComputedStyle) -> f32 {
    let can_scroll_y = matches!(
        s.overflow_y,
        Overflow::Scroll | Overflow::Auto | Overflow::Hidden
    );
    if !can_scroll_y || s.scrollbar_hidden_y {
        return 0.0;
    }
    let unit = match s.scrollbar_width {
        ScrollbarWidth::None => return 0.0,
        ScrollbarWidth::Auto => SCROLLBAR_GUTTER_AUTO,
        ScrollbarWidth::Thin => SCROLLBAR_GUTTER_THIN,
    };
    match s.scrollbar_gutter {
        ScrollbarGutter::Auto => 0.0,
        // `stable` reserves gutter on the end edge only.
        ScrollbarGutter::Stable => unit,
        // `stable both-edges` mirrors the gutter on the start edge as well
        // so the content remains centred even when the scrollbar appears.
        ScrollbarGutter::StableBothEdges => unit * 2.0,
    }
}

/// CSS Scrollbars L1 §6.2 — inline-start-edge offset for `scrollbar-gutter:
/// stable both-edges`.
///
/// `scrollbar_gutter_inline` already removes `2 × unit` from `content_width`
/// for `both-edges`, but that alone only narrows the content box — it leaves
/// children flush against the same inline-start edge as `stable`'s
/// end-edge-only reservation. `both-edges` mirrors the gutter onto the start
/// edge too, so children must additionally start `unit` further in. Returns
/// `0.0` for `Stable`/`Auto` (their reservation is end-edge-only, no shift)
/// and for `Overflow::Visible`/`Overflow::Clip` (same eligibility as
/// `scrollbar_gutter_inline`). WPT `css/css-overflow/scrollbar-gutter-001.html`
/// "overflow …, scrollbar-gutter stable both-edges" asserts
/// `container.offsetLeft < content.offsetLeft` for exactly this reason.
///
/// `both-edges` shifts the same physical amount regardless of direction — a
/// gutter is reserved on both physical sides, so the start edge always moves
/// in by one unit no matter which logical edge is "start". Plain `stable`
/// differs: in LTR it reserves the gutter on the physical *right* (inline-end),
/// so the physical-left origin never moves — but in RTL the inline-end is the
/// physical *left*, so the gutter sits where children start from and the
/// whole content box must shift right by the full unit instead. WPT
/// `css/css-overflow/scrollbar-gutter-rtl-001.html` asserts exactly this:
/// `container.offsetLeft < content.offsetLeft` for plain `stable` once
/// `direction: rtl` is in effect, not just for `stable both-edges`.
pub(crate) fn scrollbar_gutter_inline_start(s: &ComputedStyle) -> f32 {
    match s.scrollbar_gutter {
        // Symmetric reservation — direction-independent.
        ScrollbarGutter::StableBothEdges => scrollbar_gutter_inline(s) / 2.0,
        // Single-edge reservation lands on the physical-left origin only
        // under RTL (inline-end == physical left there).
        ScrollbarGutter::Stable if s.direction == Direction::Rtl => scrollbar_gutter_inline(s),
        _ => 0.0,
    }
}

/// CSS Scrollbars L1 §6.2 — block-axis (vertical) scrollbar gutter reservation.
///
/// Returns the CSS px height to subtract from available content height when a
/// horizontal scrollbar's gutter must be reserved (`overflow-x: scroll/auto` +
/// `scrollbar-gutter: stable`). `both-edges` mirrors the gutter onto the
/// opposite (block-start, physical top) edge too, exactly like
/// `scrollbar_gutter_inline` does for the inline axis — WPT
/// `css/css-overflow/scrollbar-gutter-vertical-{lr,rl}-001.html` asserts the
/// `both-edges` content box is strictly shorter than plain `stable`'s, which
/// only holds if `both-edges` reserves `2 × unit`, not `unit` (contrary to an
/// earlier, incorrect reading of the spec here).
///
// CSS: scrollbar-width, scrollbar-gutter — the block-axis gutter reduces the
// content height handed to children (see `children_available_height` in
// `layout_dispatch.rs`, and `content_inline` in `vertical.rs` for vertical
// writing modes, where the block axis is physically horizontal and this
// function is the one that applies), mirroring the inline-axis
// `scrollbar_gutter_inline` reduction of `content_width`. Includes `hidden`
// for the same reason `scrollbar_gutter_inline` does — see its doc comment.
pub(crate) fn scrollbar_gutter_block(s: &ComputedStyle) -> f32 {
    let can_scroll_x = matches!(
        s.overflow_x,
        Overflow::Scroll | Overflow::Auto | Overflow::Hidden
    );
    if !can_scroll_x || s.scrollbar_hidden_x {
        return 0.0;
    }
    let unit = match s.scrollbar_width {
        ScrollbarWidth::None => return 0.0,
        ScrollbarWidth::Auto => SCROLLBAR_GUTTER_AUTO,
        ScrollbarWidth::Thin => SCROLLBAR_GUTTER_THIN,
    };
    match s.scrollbar_gutter {
        ScrollbarGutter::Auto => 0.0,
        ScrollbarGutter::Stable => unit,
        ScrollbarGutter::StableBothEdges => unit * 2.0,
    }
}

/// CSS Scrollbars L1 §6.2 — block-start-edge offset for `scrollbar-gutter:
/// stable both-edges` on the block axis (see `scrollbar_gutter_block`).
///
/// Mirrors `scrollbar_gutter_inline_start`: `scrollbar_gutter_block` alone
/// only narrows the content box, leaving children flush against the same
/// physical-top edge a horizontal scrollbar's classic bottom-only gutter
/// would. `both-edges` mirrors the reservation onto the top edge too, so
/// children must start `unit` further down. Returns `0.0` for
/// `Stable`/`Auto` (end-edge-only reservation, no shift — WPT asserts
/// `container.offsetTop == content.offsetTop` for plain `stable`) and for
/// `Overflow::Visible`/`Overflow::Clip` (via `scrollbar_gutter_block`'s own
/// eligibility gate). Neither vertical-writing-mode test file this was
/// written against (`scrollbar-gutter-vertical-{lr,rl}-001.html`) exercises
/// `direction: rtl`, so unlike `scrollbar_gutter_inline_start` this has no
/// direction branch — add one (keyed on `s.direction`, not the block-flow
/// `vertical-lr`/`vertical-rl` distinction, which only affects the *other*
/// axis) if a future WPT file needs it.
pub(crate) fn scrollbar_gutter_block_start(s: &ComputedStyle) -> f32 {
    match s.scrollbar_gutter {
        ScrollbarGutter::StableBothEdges => scrollbar_gutter_block(s) / 2.0,
        _ => 0.0,
    }
}

/// HTML-имя элемента `<img>` для распознавания replaced-боксов в layout.
/// Tag-name в DOM хранится lower-case (HTML5 tree-builder), поэтому
/// сравнение точное, без `eq_ignore_ascii_case`.
///
/// OBJECT-1: `<object>`/`<embed>`, чей ресурс декодировался как картинка,
/// тоже replaced-бокс изображения (HTML LS §4.8.6/§4.8.7) — см.
/// [`embedded_image`].
pub(crate) fn is_image_element(doc: &Document, id: NodeId) -> bool {
    match &doc.get(id).data {
        NodeData::Element { name, .. } if name.local == "img" => true,
        NodeData::Element { .. } => embedded_image(doc, id).is_some(),
        _ => false,
    }
}

/// URL ресурса `<object data>` / `<embed src>`, который имеет смысл пробовать
/// как картинку (OBJECT-1). `None` — не эти теги, атрибута нет/пуст, либо
/// автор явно назвал не-картиночный тип (`type="text/html"`,
/// `application/pdf`, …): HTML LS §4.8.7 шаг 4 доверяет `type`, пока не
/// пришёл ответ, и тянуть документ декодером картинок незачем. Тип ответа
/// здесь не виден — решает декодер по сигнатуре байтов.
pub(crate) fn embedded_resource_url(node: &lumen_dom::Node) -> Option<&str> {
    let url = node.embedded_content_src()?;
    if let Some(ty) = node.get_attr("type") {
        let ty = ty.trim();
        if !ty.is_empty() && !ty.get(..6).is_some_and(|p| p.eq_ignore_ascii_case("image/")) {
            return None;
        }
    }
    Some(url)
}

/// Декодированная картинка, которую представляет `<object>`/`<embed>`
/// (OBJECT-1): `(url, intrinsic width, intrinsic height)`. Шелл кладёт её в
/// `Document::set_embedded_image` через [`crate::apply_intrinsic_size`].
pub(crate) fn embedded_image(doc: &Document, id: NodeId) -> Option<(&str, u32, u32)> {
    let url = embedded_resource_url(doc.get(id))?;
    doc.embedded_image(id, url)
}

/// HTML-имя `<video>` для распознавания media replaced-боксов в layout.
pub(crate) fn is_video_element(doc: &Document, id: NodeId) -> bool {
    matches!(
        &doc.get(id).data,
        NodeData::Element { name, .. } if name.local == "video"
    )
}

/// WebVTT §7.2 (VTT-RENDER-S4): в UA-тени `<video>` лежит контейнер cue —
/// `div[data-lumen-vtt=container]`, который ставит `Document::set_vtt_cues`
/// (срез S3); роль — [`lumen_dom::UaVttRole::Container`] по
/// [`Document::ua_vtt_role`]. Только с ним `<video>` строит детей
/// (поддерево cue); без него — прежнее поведение, детей нет. Для не-video —
/// `false` (дешёвый отказ по имени до обхода детей).
pub(crate) fn video_has_vtt_cue_tree(doc: &Document, flat: &FlatTree, id: NodeId) -> bool {
    is_video_element(doc, id)
        && flat.children_of(doc, id).iter().any(|&c| {
            matches!(doc.ua_vtt_role(c), Some((lumen_dom::UaVttRole::Container, _)))
        })
}

/// HTML-имя `<canvas>` для распознавания replaced-боксов рисовалки в layout.
pub(crate) fn is_canvas_element(doc: &Document, id: NodeId) -> bool {
    matches!(
        &doc.get(id).data,
        NodeData::Element { name, .. } if name.local == "canvas"
    )
}

/// WICG html-in-canvas (`layoutsubtree`): у `<canvas>` с этим атрибутом
/// fallback-дети раскладываются как обычное поддерево — их рисует только
/// `drawElementImage` в bitmap канваса, replaced-рисовалка на странице их не
/// обходит (BUG-1798). Без атрибута дети не строятся, как у всякого replaced.
pub(crate) fn canvas_has_layout_subtree(doc: &Document, id: NodeId) -> bool {
    is_canvas_element(doc, id) && doc.get(id).get_attr("layoutsubtree").is_some()
}

/// HTML-имя `<audio>` для распознавания media replaced-боксов в layout.
pub(crate) fn is_audio_element(doc: &Document, id: NodeId) -> bool {
    matches!(
        &doc.get(id).data,
        NodeData::Element { name, .. } if name.local == "audio"
    )
}

/// HTML-имя `<iframe>` для распознавания встроенных документов в layout.
///
/// OBJECT-1 срез 2: `<object>`/`<embed>`, чей ресурс шелл признал документом,
/// раскладываются тем же боксом — см. [`embedded_document_url`].
pub(crate) fn is_iframe_element(doc: &Document, id: NodeId) -> bool {
    match &doc.get(id).data {
        NodeData::Element { name, .. } if name.local == "iframe" => true,
        NodeData::Element { .. } => embedded_document_url(doc, id).is_some(),
        _ => false,
    }
}

/// Адрес вложенного документа, который представляет `<object>`/`<embed>`
/// (OBJECT-1 срез 2; HTML LS §4.8.6/§4.8.7) — сырой `data`/`src`, он же ключ
/// заглушки, на место которой шелл вклеивает содержимое фрейма. `None` —
/// не эти теги либо ресурс ещё не признан документом (`Document::
/// set_embedded_document`).
pub(crate) fn embedded_document_url(doc: &Document, id: NodeId) -> Option<&str> {
    let url = doc.get(id).embedded_content_src()?;
    (doc.embedded_document(id, url) == Some(true)).then_some(url)
}

/// HTML-имя `<picture>` — обёртка над `<source>`-кандидатами и одним
/// `<img>`-fallback-ом. Сам по себе пиктур ничего не рендерит, его
/// единственная роль — переадресовать source-selection на inner `<img>`.
pub(crate) fn is_picture_element(doc: &Document, id: NodeId) -> bool {
    matches!(
        &doc.get(id).data,
        NodeData::Element { name, .. } if name.local == "picture"
    )
}

/// `<fieldset>` — HTML Rendering §15.3.13: образует BFC и несёт rendered legend.
pub(crate) fn is_fieldset_element(doc: &Document, id: NodeId) -> bool {
    matches!(
        &doc.get(id).data,
        NodeData::Element { name, .. } if name.local == "fieldset"
    )
}

/// `<legend>`, прямой ребёнок `<fieldset>`.
pub(crate) fn is_fieldset_legend(doc: &Document, id: NodeId) -> bool {
    matches!(&doc.get(id).data, NodeData::Element { name, .. } if name.local == "legend")
        && doc.get(id).parent.is_some_and(|p| is_fieldset_element(doc, p))
}

/// Блокификация `display` у legend внутри fieldset (HTML Rendering §15.3.13): inline-уровень и
/// табличные значения становятся `block` (текст в таком legend и так ложится в анонимную ячейку,
/// а `display: table` на обычных элементах движок раскладывает неверно), `inline-flex`/`inline-grid`
/// — своими блочными парами. `None` — значение уже блочное.
pub(crate) fn blockified_legend_display(d: Display) -> Option<Display> {
    Some(match d {
        Display::Inline | Display::InlineBlock | Display::TableRowGroup | Display::TableHeaderGroup
        | Display::TableFooterGroup | Display::TableRow | Display::TableColumnGroup | Display::TableColumn
        | Display::TableCell | Display::TableCaption | Display::WebkitInlineBox | Display::Table
        | Display::InlineTable => Display::Block,
        Display::InlineFlex => Display::Flex,
        Display::InlineGrid => Display::Grid,
        _ => return None,
    })
}

/// Индекс rendered legend среди боксов-детей `<fieldset>` (HTML Rendering §15.3.13): первый
/// `<legend>`-ребёнок, у которого есть бокс и который не плавает и не абсолютен. Стоит он в
/// разметке где угодно — рисуется всегда на верхней границе.
pub(crate) fn rendered_legend_index(doc: &Document, children: &[LayoutBox]) -> Option<usize> {
    children.iter().position(|c| {
        c.origin.role == BoxRole::Element
            && !matches!(c.kind, BoxKind::Skip)
            && c.style.float_side == FloatSide::None
            && !matches!(c.style.position, Position::Absolute | Position::Fixed)
            && matches!(
                &doc.get(c.node).data,
                NodeData::Element { name, .. } if name.local == "legend"
            )
    })
}

/// HTML-имя `<ruby>` для распознавания GAP-RUBYBOX box-tree интеграции.
/// `<rb>`/`<rt>`/`<rp>`/`<rtc>` остаются простым UA `Display::Inline`
/// (BUG-614 fallback, `style/ua.rs`) — только сам `<ruby>` элемент получает
/// собственный `BoxKind::Ruby`, что решает, какие дети идут в base-группу, а
/// какие — в annotation-группу (см. `build.rs`'s `is_ruby_text_element`).
pub(crate) fn is_ruby_element(doc: &Document, id: NodeId) -> bool {
    matches!(
        &doc.get(id).data,
        NodeData::Element { name, .. } if name.local == "ruby"
    )
}

/// HTML-имя `<rb>` — отдельная база ruby-сегмента (GAP-RUBYBOX-2): каждая
/// `<rb>` — своя колонка, с которой по индексу спариваются `<rt>` уровня.
pub(crate) fn is_ruby_base_element(doc: &Document, id: NodeId) -> bool {
    matches!(
        &doc.get(id).data,
        NodeData::Element { name, .. } if name.local == "rb"
    )
}

/// HTML-имя `<rt>` — ruby-text annotation child of `<ruby>` or `<rtc>`
/// (GAP-RUBYBOX). Consecutive bare `<rt>`s form one anonymous annotation
/// level; inside an `<rtc>` they are that container's annotations.
pub(crate) fn is_ruby_text_element(doc: &Document, id: NodeId) -> bool {
    matches!(
        &doc.get(id).data,
        NodeData::Element { name, .. } if name.local == "rt"
    )
}

/// HTML-имя `<rp>` — ruby fallback parenthesis (CSS Ruby L1 §4.3). Rendered
/// only by UAs without ruby support; since GAP-RUBYBOX gives `<ruby>` real
/// geometry, `<rp>` content is excluded from both the base and annotation
/// groups so it doesn't visually duplicate the parenthesis-free layout.
pub(crate) fn is_ruby_parenthesis_element(doc: &Document, id: NodeId) -> bool {
    matches!(
        &doc.get(id).data,
        NodeData::Element { name, .. } if name.local == "rp"
    )
}

/// HTML-имя `<rtc>` — ruby-text container (CSS Ruby L1 §2.1): один уровень
/// аннотаций со своим `ruby-position` (GAP-RUBYBOX-2, `build.rs`'s
/// `build_ruby_box`).
pub(crate) fn is_ruby_text_container_element(doc: &Document, id: NodeId) -> bool {
    matches!(
        &doc.get(id).data,
        NodeData::Element { name, .. } if name.local == "rtc"
    )
}

/// `<video>`/`<canvas>`/`<audio>`/`<iframe>` — replaced media/embedded-document
/// элементы, которым IFC-3 даёт тот же inline-level статус, что IFC-2 дала
/// `<img>` (UA-дефолт `display: inline` — [`default_display`]). Отдельная
/// функция для мест, где `<img>` разбирается своей веткой (у неё уже была
/// собственная float/out-of-flow обработка до IFC-3) и не должна задваиваться.
pub(crate) fn is_inline_replaced_media_element(doc: &Document, id: NodeId) -> bool {
    is_video_element(doc, id)
        || is_canvas_element(doc, id)
        || is_audio_element(doc, id)
        || is_iframe_element(doc, id)
        // BUG-1354: a replaced `<svg>` in flow is inline-level (CSS 2.1 §10.3.2).
        || is_svg_root(doc, id)
}
