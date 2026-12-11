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
    if let NodeData::Element { attrs, .. } = &mut doc.get_mut(body).data
        && let Some(attr) = attrs.iter_mut().find(|a| a.name.local.eq_ignore_ascii_case("data-layout"))
    {
        attr.value = value.to_string();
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

/// PRISM-6: скин «Призма» раскладывается как макет — одна линия на всё окно,
/// рейка слева, вьюпорт в рамке, строка статуса внизу. Падение = селекторы
/// `body[data-skin="prism"]` не доходят до каскада (классическая лента вкладок
/// осталась бы видимой, статус-строки не было бы в раскладке).
#[test]
fn prism_skin_lays_out_full_width_topline_rail_and_status_line() {
    let (mut doc, sheet) = asset_doc();
    let model = lumen_chrome::ChromeModel {
        skin: "prism".to_owned(),
        layout_vertical: true,
        ..lumen_chrome::ChromeModel::default()
    };
    let _touched = lumen_chrome::bind_model_tracked(&mut doc, &model);
    let layout = lumen_layout::layout(&doc, &sheet, Size::new(1920.0, 1056.0));
    let rect_of = |nid: lumen_dom::NodeId| {
        lumen_layout::find_box_by_node(&layout, nid).map(|bx| bx.rect)
    };
    let body = doc.body().expect("asset has <body>");
    let topline =
        find_first_by_class(&doc, body, "toolbar").expect("asset has .toolbar");
    let tab_strip =
        find_first_by_class(&doc, body, "hbar-row1").expect("asset has .hbar-row1");
    let sidebar = doc.find_by_id("sidebar").expect("asset has #sidebar");
    let content = doc.find_by_id("contentArea").expect("asset has #contentArea");
    let status = doc.find_by_id("prismStatus").expect("prism skin has #prismStatus");

    let topline = rect_of(topline).expect(".toolbar must lay out at the top");
    assert_eq!((topline.x, topline.y, topline.width), (0.0, 0.0, 1920.0), "top line spans the window");
    assert!(rect_of(tab_strip).is_none(), "the classic tab strip is hidden");
    let sidebar = rect_of(sidebar).expect("#sidebar is the rail");
    assert_eq!(sidebar.x, 0.0, "rail flush left");
    let content = rect_of(content).expect("#contentArea is the page host");
    assert!(content.x >= sidebar.width, "page sits right of the rail");
    assert!(content.width < 1920.0 - sidebar.width, "page keeps its frame margin");
    let status = rect_of(status).expect("status line lays out");
    assert_eq!((status.y, status.height), (1056.0 - 24.0, 24.0), "status line pinned to the bottom");
}

/// PRISM-12: центр спектрометра сети — клик по столбикам открывает журнал
/// (действие на `#prismSpectro`, столбики его не перекрывают).
#[test]
fn prism_spectrometer_hits_the_network_journal() {
    let (mut doc, sheet) = asset_doc();
    let model = lumen_chrome::ChromeModel {
        skin: "prism".to_owned(),
        network: lumen_chrome::ChromeNetworkModel {
            spectro: vec![
                lumen_chrome::ChromeSpectroBar { blocked: false, height_px: 8 },
                lumen_chrome::ChromeSpectroBar { blocked: true, height_px: 4 },
                lumen_chrome::ChromeSpectroBar { blocked: false, height_px: 15 },
            ],
            ..Default::default()
        },
        ..lumen_chrome::ChromeModel::default()
    };
    let _touched = lumen_chrome::bind_model_tracked(&mut doc, &model);
    let layout = lumen_layout::layout(&doc, &sheet, Size::new(1920.0, 1056.0));
    let action_at = |hit: &lumen_paint::HitTestResult| {
        hit.path.iter().find_map(|&nid| {
            doc.get(nid)
                .get_attr("data-action")
                .and_then(lumen_chrome::ChromeAction::from_attr_value)
        })
    };
    let bx = lumen_layout::find_box_by_selector(&layout, &doc, "#prismSpectro")
        .expect("the spectrometer has a box in the prism layout");
    let centre = Point::new(bx.rect.x + bx.rect.width / 2.0, bx.rect.y + bx.rect.height / 2.0);
    let hit = lumen_paint::hit_test(centre, &layout).expect("a click on the spectrometer hits the chrome");
    assert_eq!(
        action_at(&hit),
        Some(lumen_chrome::ChromeAction::ToggleNetwork),
        "nothing may cover the spectrometer at its centre"
    );
}

/// PRISM-16: карточка превью вкладки стоит справа от рейки на `top` из
/// модели — иначе она накрыла бы строку, на которую смотрит мышь.
#[test]
fn prism_tab_preview_sits_right_of_the_rail_at_the_model_top() {
    let (mut doc, sheet) = asset_doc();
    let model = lumen_chrome::ChromeModel {
        skin: "prism".to_owned(),
        tab_preview: lumen_chrome::ChromeTabPreviewModel {
            open: true,
            title: "Вкладка".to_owned(),
            url: "https://example.com/".to_owned(),
            meta: "аккаунт: Обычная · 1 в истории".to_owned(),
            top: 120.0,
        },
        ..lumen_chrome::ChromeModel::default()
    };
    lumen_chrome::bind_model(&mut doc, &model);
    let layout = lumen_layout::layout(&doc, &sheet, Size::new(1920.0, 1056.0));
    let card = lumen_layout::find_box_by_selector(&layout, &doc, "#prismTabPreview")
        .expect("the open preview card lays out");
    let sidebar = doc.find_by_id("sidebar").expect("asset has #sidebar");
    let rail = lumen_layout::find_box_by_node(&layout, sidebar).expect("rail lays out");
    assert!(
        card.rect.x >= rail.rect.right(),
        "the card starts right of the rail (card x {}, rail right {})",
        card.rect.x,
        rail.rect.right()
    );
    assert!((card.rect.y - 120.0).abs() < 1.0, "card top comes from the model: {}", card.rect.y);
}

/// PRISM-19: Peek-карточка встаёт в угол из модели (у курсора), и её кнопки
/// разрешаются в свои действия — иначе карточка рисовалась бы, но не нажималась.
#[test]
fn prism_link_peek_sits_at_the_cursor_and_its_buttons_work() {
    let (mut doc, sheet) = asset_doc();
    let model = lumen_chrome::ChromeModel {
        skin: "prism".to_owned(),
        link_peek: lumen_chrome::ChromeLinkPeekModel {
            open: true,
            title: "Документация".to_owned(),
            url: "https://example.com/docs".to_owned(),
            workspace: "пространстве «Работа»".to_owned(),
            account: "аккаунт «Личный»".to_owned(),
            ws_color: "#8B5CF6".to_owned(),
            acct_color: "#1F9D55".to_owned(),
            left: 400.0,
            top: 300.0,
        },
        ..lumen_chrome::ChromeModel::default()
    };
    let _touched = lumen_chrome::bind_model_tracked(&mut doc, &model);
    let layout = lumen_layout::layout(&doc, &sheet, Size::new(1920.0, 1056.0));
    let card = lumen_layout::find_box_by_selector(&layout, &doc, "#prismLinkPeek")
        .expect("the open peek card lays out");
    assert!((card.rect.x - 400.0).abs() < 1.0, "card left comes from the model: {}", card.rect.x);
    assert!((card.rect.y - 300.0).abs() < 1.0, "card top comes from the model: {}", card.rect.y);
    let action_at = |hit: &lumen_paint::HitTestResult| {
        hit.path.iter().find_map(|&nid| {
            doc.get(nid)
                .get_attr("data-action")
                .and_then(lumen_chrome::ChromeAction::from_attr_value)
        })
    };
    let wants = |id: &str, want: lumen_chrome::ChromeAction| {
        let bx = lumen_layout::find_box_by_node(
            &layout,
            doc.find_by_id(id).unwrap_or_else(|| panic!("asset has #{id}")),
        )
        .unwrap_or_else(|| panic!("#{id} has a box in the prism layout"));
        let centre = Point::new(bx.rect.x + bx.rect.width / 2.0, bx.rect.y + bx.rect.height / 2.0);
        let hit = lumen_paint::hit_test(centre, &layout)
            .unwrap_or_else(|| panic!("a click on #{id} hits the chrome"));
        assert_eq!(action_at(&hit), Some(want), "nothing may cover #{id} at its centre");
    };
    wants(lumen_chrome::ids::PRISM_LINK_PEEK_OPEN, lumen_chrome::ChromeAction::OpenLinkPeek);
    wants(lumen_chrome::ids::PRISM_LINK_PEEK_CLOSE, lumen_chrome::ChromeAction::CloseLinkPeek);
}

/// PRISM-18: центр кнопки 🌓 в линзе разрешается в `ToggleNightMode`./// Линза видна только на http(s) (`bind_prism`), поэтому адрес в модели —
/// настоящий; тест ловит перекрытие, из-за которого кнопка рисовалась бы, но
/// не нажималась.
#[test]
fn prism_night_button_hits_its_own_action() {
    let (mut doc, sheet) = asset_doc();
    let model = lumen_chrome::ChromeModel {
        skin: "prism".to_owned(),
        omnibox: lumen_chrome::OmniboxModel {
            value: "https://example.com/".to_owned(),
            ..lumen_chrome::OmniboxModel::default()
        },
        ..lumen_chrome::ChromeModel::default()
    };
    let _touched = lumen_chrome::bind_model_tracked(&mut doc, &model);
    let layout = lumen_layout::layout(&doc, &sheet, Size::new(1920.0, 1056.0));
    let action_at = |hit: &lumen_paint::HitTestResult| {
        hit.path.iter().find_map(|&nid| {
            doc.get(nid)
                .get_attr("data-action")
                .and_then(lumen_chrome::ChromeAction::from_attr_value)
        })
    };
    let bx = lumen_layout::find_box_by_node(
        &layout,
        doc.find_by_id(lumen_chrome::ids::PRISM_LENS_NIGHT).expect("asset has #prismLensNight"),
    )
    .expect("the night button has a box in the prism layout");
    let centre = Point::new(bx.rect.x + bx.rect.width / 2.0, bx.rect.y + bx.rect.height / 2.0);
    let hit = lumen_paint::hit_test(centre, &layout).expect("a click on the night button hits the chrome");
    assert_eq!(
        action_at(&hit),
        Some(lumen_chrome::ChromeAction::ToggleNightMode),
        "nothing may cover the night button at its centre"
    );
}

/// PRISM-10: клик в центр звезды «В закладки» разрешается в `BookmarkCurrentPage`.
/// В скине «Призма» `.omnibox-actions` — абсолютно позиционированный слой над
/// полем адреса, и если он окажется под `input`, кнопка рисуется, но не
/// нажимается; тест ловит именно такое перекрытие боевой раскладкой.
#[test]
fn prism_bookmark_star_hits_its_own_action() {
    let (mut doc, sheet) = asset_doc();
    let model = lumen_chrome::ChromeModel { skin: "prism".to_owned(), ..lumen_chrome::ChromeModel::default() };
    let _touched = lumen_chrome::bind_model_tracked(&mut doc, &model);
    let layout = lumen_layout::layout(&doc, &sheet, Size::new(1920.0, 1056.0));
    let action_at = |hit: &lumen_paint::HitTestResult| {
        hit.path.iter().find_map(|&nid| {
            doc.get(nid)
                .get_attr("data-action")
                .and_then(lumen_chrome::ChromeAction::from_attr_value)
        })
    };
    let bx = lumen_layout::find_box_by_selector(&layout, &doc, "[data-action=\"bookmark-current-page\"]")
        .expect("the bookmark star has a box in the prism layout");
    let centre = Point::new(bx.rect.x + bx.rect.width / 2.0, bx.rect.y + bx.rect.height / 2.0);
    let hit = lumen_paint::hit_test(centre, &layout).expect("a click on the star hits the chrome");
    assert_eq!(
        action_at(&hit),
        Some(lumen_chrome::ChromeAction::BookmarkCurrentPage),
        "nothing may cover the star at its centre"
    );
}

/// PRISM-15: центр кнопки ✦ «Знания» разрешается в `ToggleKnowledge`.
/// Кнопка живёт в `.prism-right` верхней строки; тест ловит перекрытие, из-за
/// которого она рисовалась бы, но не нажималась.
#[test]
fn prism_knowledge_button_hits_its_action() {
    let (mut doc, sheet) = asset_doc();
    let model = lumen_chrome::ChromeModel { skin: "prism".to_owned(), ..lumen_chrome::ChromeModel::default() };
    let _touched = lumen_chrome::bind_model_tracked(&mut doc, &model);
    let layout = lumen_layout::layout(&doc, &sheet, Size::new(1920.0, 1056.0));
    let action_at = |hit: &lumen_paint::HitTestResult| {
        hit.path.iter().find_map(|&nid| {
            doc.get(nid)
                .get_attr("data-action")
                .and_then(lumen_chrome::ChromeAction::from_attr_value)
        })
    };
    let bx = lumen_layout::find_box_by_selector(&layout, &doc, "#prismKnowBtn")
        .expect("the knowledge button has a box in the prism layout");
    let centre = Point::new(bx.rect.x + bx.rect.width / 2.0, bx.rect.y + bx.rect.height / 2.0);
    let hit = lumen_paint::hit_test(centre, &layout).expect("a click on the button hits the chrome");
    assert_eq!(
        action_at(&hit),
        Some(lumen_chrome::ChromeAction::ToggleKnowledge),
        "nothing may cover the knowledge button at its centre"
    );
}

/// PRISM-13: центр кнопок карточки веса разрешается в их действия —
/// карточка висит над страницей и ничего их не перекрывает.
#[test]
fn prism_weight_card_buttons_hit_their_own_actions() {
    let (mut doc, sheet) = asset_doc();
    let model = lumen_chrome::ChromeModel {
        skin: "prism".to_owned(),
        page_weight: lumen_chrome::ChromePageWeightModel {
            open: true,
            label: "1.4 МБ".to_owned(),
            js_ms: Some(640),
            heavy: true,
        },
        ..lumen_chrome::ChromeModel::default()
    };
    let _touched = lumen_chrome::bind_model_tracked(&mut doc, &model);
    let layout = lumen_layout::layout(&doc, &sheet, Size::new(1920.0, 1056.0));
    let action_at = |hit: &lumen_paint::HitTestResult| {
        hit.path.iter().find_map(|&nid| {
            doc.get(nid)
                .get_attr("data-action")
                .and_then(lumen_chrome::ChromeAction::from_attr_value)
        })
    };
    for (selector, want) in [
        ("[data-action=\"sleep-tab\"]", lumen_chrome::ChromeAction::SleepTab),
        ("[data-action=\"reload-no-cache\"]", lumen_chrome::ChromeAction::ReloadNoCache),
    ] {
        let bx = lumen_layout::find_box_by_selector(&layout, &doc, selector)
            .unwrap_or_else(|| panic!("{selector} has a box in the prism layout"));
        let centre = Point::new(bx.rect.x + bx.rect.width / 2.0, bx.rect.y + bx.rect.height / 2.0);
        let hit = lumen_paint::hit_test(centre, &layout).expect("a click on the card button hits the chrome");
        assert_eq!(action_at(&hit), Some(want), "nothing may cover {selector}");
    }
}

/// PRISM-17: центр заголовка группы в рейке разрешается в `ToggleGroup` —
/// заголовок рисуется, но не нажимался бы, если б его перекрывала строка.
#[test]
fn prism_group_head_hits_its_own_action() {
    let (mut doc, sheet) = asset_doc();
    let model = lumen_chrome::ChromeModel {
        skin: "prism".to_owned(),
        tabs: vec![lumen_chrome::ChromeTabModel {
            id: 1,
            title: "Одна".to_owned(),
            active: true,
            sleeping: false,
            loading: false,
            is_child: false,
            tree: None,
            container_color: None,
            group: None,
        }],
        tab_groups: vec![lumen_chrome::ChromeTabGroupHeadModel {
            group_id: 3,
            name: "Проект".to_owned(),
            color: "#8B5CF6".to_owned(),
            count: 2,
            collapsed: false,
            before_row: 0,
        }],
        ..lumen_chrome::ChromeModel::default()
    };
    let _touched = lumen_chrome::bind_model_tracked(&mut doc, &model);
    let layout = lumen_layout::layout(&doc, &sheet, Size::new(1920.0, 1056.0));
    let action_at = |hit: &lumen_paint::HitTestResult| {
        hit.path.iter().find_map(|&nid| {
            doc.get(nid)
                .get_attr("data-action")
                .and_then(lumen_chrome::ChromeAction::from_attr_value)
        })
    };
    let bx = lumen_layout::find_box_by_selector(&layout, &doc, ".tab-group-head")
        .expect("the group header has a box in the prism layout");
    let centre = Point::new(bx.rect.x + bx.rect.width / 2.0, bx.rect.y + bx.rect.height / 2.0);
    let hit = lumen_paint::hit_test(centre, &layout).expect("a click on the header hits the chrome");
    assert_eq!(
        action_at(&hit),
        Some(lumen_chrome::ChromeAction::ToggleGroup),
        "nothing may cover the group header at its centre"
    );
}

/// PRISM-20: угловые засечки рамки лежат в четырёх углах вьюпорта — 14×14,
/// с отступом 6 px от краёв `#contentArea` (макет `.corner`, prism-v2.html:155).
#[test]
fn prism_frame_corners_sit_at_the_viewport_corners() {
    let (mut doc, sheet) = asset_doc();
    let model = lumen_chrome::ChromeModel {
        skin: "prism".to_owned(),
        ..lumen_chrome::ChromeModel::default()
    };
    let _touched = lumen_chrome::bind_model_tracked(&mut doc, &model);
    let layout = lumen_layout::layout(&doc, &sheet, Size::new(1920.0, 1056.0));
    let content = doc.find_by_id("contentArea").expect("asset has #contentArea");
    let host = lumen_layout::find_box_by_node(&layout, content)
        .expect("prism lays out #contentArea")
        .rect;
    let corners = doc
        .find_by_id(lumen_chrome::ids::PRISM_CORNERS)
        .expect("asset has #prismCorners");
    let ticks: Vec<lumen_dom::NodeId> = doc
        .get(corners)
        .children
        .iter()
        .copied()
        .filter(|&c| doc.get(c).get_attr("class").is_some_and(|s| s.contains("pcorner")))
        .collect();
    assert_eq!(ticks.len(), 4, "the asset has four corner ticks");
    let want = [
        (host.x + 6.0, host.y + 6.0),
        (host.x + host.width - 20.0, host.y + 6.0),
        (host.x + 6.0, host.y + host.height - 20.0),
        (host.x + host.width - 20.0, host.y + host.height - 20.0),
    ];
    for (&tick, &(x, y)) in ticks.iter().zip(want.iter()) {
        let bx = lumen_layout::find_box_by_node(&layout, tick)
            .expect("the corner tick lays out under the prism skin");
        for (got, exp, what) in
            [(bx.rect.x, x, "x"), (bx.rect.y, y, "y"), (bx.rect.width, 14.0, "w"), (bx.rect.height, 14.0, "h")]
        {
            assert!((got - exp).abs() < 0.51, "corner tick {what}: {got} vs {exp}");
        }
    }
}

/// PRISM-20: полоска аккаунта на строке рейки — короткая пилюля 3×12 цвета
/// контейнера (макет `.tstripe`), точка `.tab-acct` остаётся кнопкой выбора.
#[test]
fn prism_account_row_carries_the_mock_stripe() {
    let (mut doc, sheet) = asset_doc();
    let model = lumen_chrome::ChromeModel {
        skin: "prism".to_owned(),
        tabs: vec![lumen_chrome::ChromeTabModel {
            id: 1,
            title: "Одна".to_owned(),
            active: true,
            sleeping: false,
            loading: false,
            is_child: false,
            tree: None,
            container_color: Some("#3B82F6".to_owned()),
            group: None,
        }],
        ..lumen_chrome::ChromeModel::default()
    };
    let _touched = lumen_chrome::bind_model_tracked(&mut doc, &model);
    let layout = lumen_layout::layout(&doc, &sheet, Size::new(1920.0, 1056.0));
    let list = doc.find_by_id(lumen_chrome::ids::SB_TABS).expect("asset has #sbTabs");
    let row = doc
        .get(list)
        .children
        .iter()
        .copied()
        .find(|&c| doc.get(c).get_attr("class").is_some_and(|s| s.contains("tab-row")))
        .expect("the rail lists the model row");
    let kids: Vec<lumen_dom::NodeId> = doc.get(row).children.clone();
    let stripe = kids
        .iter()
        .copied()
        .find(|&c| doc.get(c).get_attr("class").is_some_and(|s| s.contains("container-stripe")))
        .expect("the account row carries a container stripe");
    let bx = lumen_layout::find_box_by_node(&layout, stripe).expect("the stripe lays out");
    assert_eq!((bx.rect.width, bx.rect.height), (3.0, 12.0), "the stripe is the mock pill");
    let dot = kids
        .iter()
        .copied()
        .find(|&c| doc.get(c).get_attr("class").is_some_and(|s| s.contains("tab-acct")))
        .expect("the dot stays as the picker button");
    assert!(lumen_layout::find_box_by_node(&layout, dot).is_some(), "the dot has a box");
}
