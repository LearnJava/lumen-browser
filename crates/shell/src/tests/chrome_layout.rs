//! Вертикальная раскладка хрома (`body[data-layout]` → `.vertical-only`/
//! `.horizontal-only`, CSS 10-chrome.css): живая проверка PRISM-3 вскрыла,
//! что переключение раскладки не меняет отрисованный хром — эти тесты
//! локализуют, на каком звене цепи рвётся (матчинг, полная раскладка).

use super::*;

fn asset_doc() -> (lumen_dom::Document, lumen_css_parser::Stylesheet) {
    lumen_chrome::parse_document(chrome_preview::HTML)
}

fn set_body_layout(doc: &mut lumen_dom::Document, value: &str) {
    let body = doc.body().expect("asset has <body>");
    if let NodeData::Element { attrs, .. } = &mut doc.get_mut(body).data {
        if let Some(attr) = attrs.iter_mut().find(|a| a.name.local.eq_ignore_ascii_case("data-layout")) {
            attr.value = value.to_string();
        }
    }
}

fn find_first_by_class(
    doc: &lumen_dom::Document,
    id: lumen_dom::NodeId,
    class: &str,
) -> Option<lumen_dom::NodeId> {
    if doc
        .get(id)
        .get_attr("class")
        .is_some_and(|c| c.split_whitespace().any(|t| t == class))
    {
        return Some(id);
    }
    for &child in &doc.get(id).children {
        if let Some(found) = find_first_by_class(doc, child, class) {
            return Some(found);
        }
    }
    None
}

fn box_exists(layout: &lumen_layout::LayoutBox, doc: &lumen_dom::Document, id: &str) -> bool {
    let nid = doc.find_by_id(id).unwrap_or_else(|| panic!("asset has #{id}"));
    lumen_layout::find_box_by_node(layout, nid).is_some()
}

fn class_box_exists(
    layout: &lumen_layout::LayoutBox,
    doc: &lumen_dom::Document,
    class: &str,
) -> bool {
    let body = doc.body().expect("asset has <body>");
    let Some(nid) = find_first_by_class(doc, body, class) else {
        panic!("asset has an element with class .{class}");
    };
    lumen_layout::find_box_by_node(layout, nid).is_some()
}

/// Статичный актив: разметка несёт `data-layout="vertical"` — сайдбар должен
/// получить боксы, нижняя полоса — нет. Падение = селектор
/// `body[data-layout="vertical"] .vertical-only` не срабатывает в каскаде.
#[test]
fn asset_vertical_layout_shows_sidebar_and_hides_hbar() {
    let (doc, sheet) = asset_doc();
    let layout = lumen_layout::layout(&doc, &sheet, Size::new(1920.0, 1056.0));
    assert!(
        box_exists(&layout, &doc, "sidebar"),
        "#sidebar (.vertical-only) must lay out under body[data-layout=vertical]"
    );
    assert!(
        !class_box_exists(&layout, &doc, "horizontal-only"),
        ".horizontal-only must not lay out under body[data-layout=vertical]"
    );
}

/// Переключение на горизонтальный и обратно полными проходами раскладки:
/// DOM-атрибут меняется, каждый `layout()` — с нуля. Падение = повторная
/// раскладка не отзывается на смену атрибута body.
#[test]
fn layout_flips_both_ways_when_body_data_layout_changes() {
    let (mut doc, sheet) = asset_doc();

    set_body_layout(&mut doc, "horizontal");
    let layout = lumen_layout::layout(&doc, &sheet, Size::new(1920.0, 1056.0));
    assert!(
        !box_exists(&layout, &doc, "sidebar"),
        "horizontal: #sidebar must not lay out"
    );
    assert!(
        class_box_exists(&layout, &doc, "horizontal-only"),
        "horizontal: .horizontal-only must lay out"
    );

    set_body_layout(&mut doc, "vertical");
    let layout = lumen_layout::layout(&doc, &sheet, Size::new(1920.0, 1056.0));
    assert!(
        box_exists(&layout, &doc, "sidebar"),
        "vertical again: #sidebar must lay out on a fresh full pass"
    );
    assert!(
        !class_box_exists(&layout, &doc, "horizontal-only"),
        "vertical again: .horizontal-only must not lay out"
    );
}

/// Тот же вызов, каким живой `relayout_chrome_host` делает первый (полный)
/// проход — `layout_measured_hyp_with_counters` с боевым измерителем: если
/// падает, дефект в самой боевой заготовке, а не в инкрементальном пути.
#[test]
fn production_full_fallback_lays_out_the_vertical_sidebar() {
    let (doc, sheet) = asset_doc();
    let measurer = crate::relayout::chrome_measurer().expect("chrome measurer available");
    let hyp = KnuthLiangHyphenation::new();
    let (layout, _counters) = lumen_layout::layout_measured_hyp_with_counters(
        &doc,
        &sheet,
        Size::new(1920.0, 1056.0),
        measurer,
        &hyp,
        false,
    );
    assert!(
        box_exists(&layout, &doc, "sidebar"),
        "production fallback must lay out #sidebar under body[data-layout=vertical]"
    );
    assert!(
        !class_box_exists(&layout, &doc, "horizontal-only"),
        "production fallback must hide .horizontal-only"
    );
}

/// Живой сценарий: бинд боевой модели (тёмная тема, одна живая вкладка) в
/// актив, затем боевой полный проход. Падение = сам бинд ломает вертикальную
/// раскладку (документ после бинда ≠ pristine-активу).
#[test]
fn bound_live_model_keeps_the_vertical_sidebar() {
    let (mut doc, sheet) = asset_doc();
    let model = lumen_chrome::ChromeModel {
        dark_theme: true,
        layout_vertical: true,
        tabs: vec![lumen_chrome::ChromeTabModel {
            id: 1,
            title: "PRISM-1 check".to_owned(),
            active: true,
            sleeping: false,
            loading: false,
            is_child: false,
            tree: None,
            container_color: None,
            group: None,
        }],
        ..lumen_chrome::ChromeModel::default()
    };
    let _touched = lumen_chrome::bind_model_tracked(&mut doc, &model);
    let measurer = crate::relayout::chrome_measurer().expect("chrome measurer available");
    let hyp = KnuthLiangHyphenation::new();
    let (layout, _counters) = lumen_layout::layout_measured_hyp_with_counters(
        &doc,
        &sheet,
        Size::new(1920.0, 1056.0),
        measurer,
        &hyp,
        true,
    );
    assert!(
        box_exists(&layout, &doc, "sidebar"),
        "after a live-model bind the full pass must still lay out #sidebar"
    );
    assert!(
        !class_box_exists(&layout, &doc, "horizontal-only"),
        "after a live-model bind the full pass must hide .horizontal-only"
    );
}
