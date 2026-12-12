//! BUG-1059: отцепление плавающих панелей хрома от полосно-обрезанного
//! дерева боксов и маршрутизация нажатия по их собственным `data-action`.

use super::*;

/// Повторяет `Lumen::chrome_action_at` без живой оболочки: ближайший предок
/// с распознанным `data-action` вдоль bubble-пути попадания.
fn action_at(doc: &lumen_dom::Document, hit: &lumen_paint::HitTestResult) -> Option<lumen_chrome::ChromeAction> {
    hit.path
        .iter()
        .find_map(|&nid| doc.get(nid).get_attr("data-action").and_then(lumen_chrome::ChromeAction::from_attr_value))
}

/// Есть ли в списке отрисовки собственная заливка бокса панели в точке `rect`.
/// Заливка привязана к целым пикселям (`background_clip_rect`), поэтому каждый край
/// может отличаться от дробного края бокса не более чем на полпикселя.
fn fills_rect(dl: &lumen_paint::DisplayList, rect: Rect) -> bool {
    let near = |a: f32, b: f32| (a - b).abs() <= 0.5;
    dl.iter().any(|cmd| {
        matches!(
            cmd,
            lumen_paint::DisplayCommand::FillRect { rect: r, .. }
            | lumen_paint::DisplayCommand::FillRoundedRect { rect: r, .. }
                if near(r.x, rect.x)
                    && near(r.y, rect.y)
                    && near(r.x + r.width, rect.x + rect.width)
                    && near(r.y + r.height, rect.y + rect.height)
        )
    })
}

/// UPD-9: `#updateBar` лежит внутри
/// `chrome_page_host_rect`, поэтому без отцепления 4-полосный клип выбросил
/// бы его целиком. Тест держит три вещи: закрытый бар не даёт бокса (нечего
/// отцеплять), открытый стоит в правом верхнем углу по CSS эталона и
/// рисуется, а нажатие на «Скачать» разрешается в `DownloadUpdate`.
#[test]
fn upd9_update_bar_detaches_paints_and_routes_its_button() {
    let (mut doc, sheet) = lumen_chrome::parse_document(chrome_preview::HTML);
    let font = lumen_font::Font::parse(INTER_FONT).expect("bundled Inter не парсится");
    let measurer = lumen_paint::FontMeasurer::new(&font).expect("FontMeasurer из bundled Inter");
    let hyp = KnuthLiangHyphenation::new();
    let viewport = Size::new(1920.0, 1040.0);
    let bar = doc.find_by_id(lumen_chrome::ids::UPDATE_BAR).expect("has #updateBar");

    let _ = lumen_chrome::bind_model_tracked(&mut doc, &lumen_chrome::ChromeModel::default());
    let mut layout = lumen_layout::layout_measured_hyp(&doc, &sheet, viewport, &measurer, &hyp, false);
    assert!(
        take_floating_panel(&mut layout, bar, lumen_chrome::ids::UPDATE_BAR).is_none(),
        "closed #updateBar is display:none — no box to detach"
    );

    let model = lumen_chrome::ChromeModel {
        update: lumen_chrome::ChromeUpdateModel {
            bar_open: true,
            title: "Доступна версия 9.9.9".to_owned(),
            meta: "Установлена 0.5.0 · 2.0 MB".to_owned(),
            action: lumen_chrome::ChromeUpdateAction::Download,
            ..lumen_chrome::ChromeUpdateModel::default()
        },
        ..lumen_chrome::ChromeModel::default()
    };
    let _ = lumen_chrome::bind_model_tracked(&mut doc, &model);
    let mut layout = lumen_layout::layout_measured_hyp(&doc, &sheet, viewport, &measurer, &hyp, false);
    let (rect, detached) = take_floating_panel(&mut layout, bar, lumen_chrome::ids::UPDATE_BAR)
        .expect("open #updateBar must be detachable");
    assert!((rect.width - 340.0).abs() < 0.5, "width {rect:?}");
    assert!((rect.right() - (1920.0 - 18.0)).abs() < 0.5, "right edge {rect:?}");
    assert!((rect.y - 92.0).abs() < 0.5, "top {rect:?}");
    assert!(rect.height > 40.0, "title row + action row, got {rect:?}");
    assert!(fills_rect(&paint_ordered(&detached.removed), rect), "bar background must paint");

    let btn = doc.find_by_id(lumen_chrome::ids::UPD_DOWNLOAD_BTN).expect("has #updDownloadBtn");
    let btn_rect = lumen_layout::find_box_by_node(&detached.removed, btn).expect("visible button has a box").rect;
    let hit = hit_test(
        Point::new(btn_rect.x + btn_rect.width / 2.0, btn_rect.y + btn_rect.height / 2.0),
        &detached.removed,
    )
    .expect("press on the button hits the bar");
    assert_eq!(action_at(&doc, &hit), Some(lumen_chrome::ChromeAction::DownloadUpdate));
    let restart = doc.find_by_id(lumen_chrome::ids::UPD_RESTART_BTN).expect("has #updRestartBtn");
    assert!(
        lumen_layout::find_box_by_node(&detached.removed, restart).is_none(),
        "restart button is hidden until the archive is staged"
    );
}

/// UX-PASSWORDS: `#loginBar` отцепляется как `#updateBar` и не налезает на него
/// по горизонтали, а кнопка «Сохранить» разрешается в `SaveLogin`.
#[test]
fn login_bar_detaches_and_routes_its_buttons() {
    let (mut doc, sheet) = lumen_chrome::parse_document(chrome_preview::HTML);
    let font = lumen_font::Font::parse(INTER_FONT).expect("bundled Inter не парсится");
    let measurer = lumen_paint::FontMeasurer::new(&font).expect("FontMeasurer из bundled Inter");
    let hyp = KnuthLiangHyphenation::new();
    let viewport = Size::new(1920.0, 1040.0);
    let bar = doc.find_by_id(lumen_chrome::ids::LOGIN_BAR).expect("has #loginBar");

    let model = lumen_chrome::ChromeModel {
        login_offer: lumen_chrome::ChromeLoginOfferModel {
            open: true,
            title: "Сохранить пароль?".to_owned(),
            meta: "example.com · anna".to_owned(),
            save_label: "Сохранить".to_owned(),
            fill: false,
            generate: false,
            never_label: String::new(),
        },
        update: lumen_chrome::ChromeUpdateModel { bar_open: true, ..Default::default() },
        ..lumen_chrome::ChromeModel::default()
    };
    let _ = lumen_chrome::bind_model_tracked(&mut doc, &model);
    let mut layout = lumen_layout::layout_measured_hyp(&doc, &sheet, viewport, &measurer, &hyp, false);
    let (rect, detached) = take_floating_panel(&mut layout, bar, lumen_chrome::ids::LOGIN_BAR)
        .expect("open #loginBar must be detachable");
    assert!(rect.right() < 1920.0 - 18.0 - 340.0 + 0.5, "не должен перекрывать #updateBar: {rect:?}");
    assert!(fills_rect(&paint_ordered(&detached.removed), rect), "bar background must paint");

    let press = |id| {
        let node = doc.find_by_id(id).expect("button id");
        let r = lumen_layout::find_box_by_node(&detached.removed, node).expect("button box").rect;
        let hit = hit_test(Point::new(r.x + r.width / 2.0, r.y + r.height / 2.0), &detached.removed)
            .expect("press hits the bar");
        action_at(&doc, &hit)
    };
    assert_eq!(press(lumen_chrome::ids::LOGIN_SAVE_BTN), Some(lumen_chrome::ChromeAction::SaveLogin));
}

/// COMPAT-MEDIA-OSDEC-WIN-BAR: `#mediaBar` отцепляется, не налезает на
/// `#updateBar`/`#loginBar`, обе кнопки разрешаются в свои действия.
#[test]
fn media_bar_detaches_and_routes_its_buttons() {
    let (mut doc, sheet) = lumen_chrome::parse_document(chrome_preview::HTML);
    let font = lumen_font::Font::parse(INTER_FONT).expect("bundled Inter не парсится");
    let measurer = lumen_paint::FontMeasurer::new(&font).expect("FontMeasurer из bundled Inter");
    let hyp = KnuthLiangHyphenation::new();
    let viewport = Size::new(1920.0, 1040.0);
    let bar = doc.find_by_id(lumen_chrome::ids::MEDIA_BAR).expect("has #mediaBar");

    let closed = lumen_chrome::ChromeModel::default();
    let _ = lumen_chrome::bind_model_tracked(&mut doc, &closed);
    let mut layout = lumen_layout::layout_measured_hyp(&doc, &sheet, viewport, &measurer, &hyp, false);
    assert!(
        take_floating_panel(&mut layout, bar, lumen_chrome::ids::MEDIA_BAR).is_none(),
        "закрытая панель не отцепляется"
    );

    let mut state = crate::media_bar::MediaBar::default();
    assert!(state.note_missing(lumen_media_native::MissingOsCodec::MediaFeaturePack));
    let model = lumen_chrome::ChromeModel {
        media_bar: state.model(),
        login_offer: lumen_chrome::ChromeLoginOfferModel {
            open: true,
            title: "Сохранить пароль?".to_owned(),
            meta: "example.com · anna".to_owned(),
            save_label: "Сохранить".to_owned(),
            ..Default::default()
        },
        update: lumen_chrome::ChromeUpdateModel { bar_open: true, ..Default::default() },
        ..lumen_chrome::ChromeModel::default()
    };
    let _ = lumen_chrome::bind_model_tracked(&mut doc, &model);
    let mut layout = lumen_layout::layout_measured_hyp(&doc, &sheet, viewport, &measurer, &hyp, false);
    let login = doc.find_by_id(lumen_chrome::ids::LOGIN_BAR).expect("has #loginBar");
    let (login_rect, _) = take_floating_panel(&mut layout, login, lumen_chrome::ids::LOGIN_BAR)
        .expect("open #loginBar must be detachable");
    let (rect, detached) = take_floating_panel(&mut layout, bar, lumen_chrome::ids::MEDIA_BAR)
        .expect("open #mediaBar must be detachable");
    assert!(rect.right() < 1920.0 - 18.0 - 340.0 + 0.5, "не должен перекрывать #updateBar: {rect:?}");
    assert!(rect.y >= login_rect.bottom() - 0.5, "не должен перекрывать #loginBar: {rect:?} / {login_rect:?}");
    assert!(fills_rect(&paint_ordered(&detached.removed), rect), "bar background must paint");

    let press = |id| {
        let node = doc.find_by_id(id).expect("button id");
        let r = lumen_layout::find_box_by_node(&detached.removed, node).expect("button box").rect;
        let hit = hit_test(Point::new(r.x + r.width / 2.0, r.y + r.height / 2.0), &detached.removed)
            .expect("press hits the bar");
        action_at(&doc, &hit)
    };
    assert_eq!(press(lumen_chrome::ids::MEDIA_INSTALL_BTN), Some(lumen_chrome::ChromeAction::OpenMediaInstall));
    assert_eq!(press(lumen_chrome::ids::MEDIA_HIDE_BTN), Some(lumen_chrome::ChromeAction::DismissMediaBar));
}

/// PRISM-21: `#autoplayBar` отцепляется, стоит под `#mediaBar` и не налезает
/// на неё, обе кнопки разрешаются в свои действия.
#[test]
fn autoplay_bar_detaches_and_routes_its_buttons() {
    let (mut doc, sheet) = lumen_chrome::parse_document(chrome_preview::HTML);
    let font = lumen_font::Font::parse(INTER_FONT).expect("bundled Inter не парсится");
    let measurer = lumen_paint::FontMeasurer::new(&font).expect("FontMeasurer из bundled Inter");
    let hyp = KnuthLiangHyphenation::new();
    let viewport = Size::new(1920.0, 1040.0);
    let bar = doc.find_by_id(lumen_chrome::ids::AUTOPLAY_BAR).expect("has #autoplayBar");

    let closed = lumen_chrome::ChromeModel::default();
    let _ = lumen_chrome::bind_model_tracked(&mut doc, &closed);
    let mut layout = lumen_layout::layout_measured_hyp(&doc, &sheet, viewport, &measurer, &hyp, false);
    assert!(
        take_floating_panel(&mut layout, bar, lumen_chrome::ids::AUTOPLAY_BAR).is_none(),
        "закрытая панель не отцепляется"
    );

    let model = lumen_chrome::ChromeModel {
        autoplay_bar: true,
        media_bar: {
            let mut state = crate::media_bar::MediaBar::default();
            let _ = state.note_missing(lumen_media_native::MissingOsCodec::MediaFeaturePack);
            state.model()
        },
        ..lumen_chrome::ChromeModel::default()
    };
    let _ = lumen_chrome::bind_model_tracked(&mut doc, &model);
    let mut layout = lumen_layout::layout_measured_hyp(&doc, &sheet, viewport, &measurer, &hyp, false);
    let (media_rect, _) = take_floating_panel(&mut layout, doc.find_by_id(lumen_chrome::ids::MEDIA_BAR).expect("has #mediaBar"), lumen_chrome::ids::MEDIA_BAR)
        .expect("open #mediaBar must be detachable");
    let (rect, detached) = take_floating_panel(&mut layout, bar, lumen_chrome::ids::AUTOPLAY_BAR)
        .expect("open #autoplayBar must be detachable");
    assert!(rect.y >= media_rect.bottom() - 0.5, "не должен перекрывать #mediaBar: {rect:?} / {media_rect:?}");
    assert!(rect.right() < 1920.0 - 378.0 + 0.5, "плашка в своей колонке: {rect:?}");
    assert!(fills_rect(&paint_ordered(&detached.removed), rect), "bar background must paint");

    let press = |id| {
        let node = doc.find_by_id(id).expect("button id");
        let r = lumen_layout::find_box_by_node(&detached.removed, node).expect("button box").rect;
        let hit = hit_test(Point::new(r.x + r.width / 2.0, r.y + r.height / 2.0), &detached.removed)
            .expect("press hits the bar");
        action_at(&doc, &hit)
    };
    assert_eq!(press(lumen_chrome::ids::AUTOPLAY_RESUME_BTN), Some(lumen_chrome::ChromeAction::ResumeAutoplay));
    assert_eq!(press(lumen_chrome::ids::AUTOPLAY_HIDE_BTN), Some(lumen_chrome::ChromeAction::DismissAutoplayBar));
}

/// PRISM-21 (живая проба): в скине «Призма» `#permPopover` висит под кнопкой
/// щитов НАД страницей — без отцепления 4-полосный клип резал его строки,
/// а клики по «✓»/«✕» уходили в страницу.
#[test]
fn perm_popover_detaches_when_open() {
    let (mut doc, sheet) = lumen_chrome::parse_document(chrome_preview::HTML);
    let font = lumen_font::Font::parse(INTER_FONT).expect("bundled Inter не парсится");
    let measurer = lumen_paint::FontMeasurer::new(&font).expect("FontMeasurer из bundled Inter");
    let hyp = KnuthLiangHyphenation::new();
    let viewport = Size::new(1920.0, 1040.0);
    let pop = doc.find_by_id(lumen_chrome::ids::PERM_POPOVER).expect("has #permPopover");

    let _ = lumen_chrome::bind_model_tracked(&mut doc, &lumen_chrome::ChromeModel::default());
    let mut layout = lumen_layout::layout_measured_hyp(&doc, &sheet, viewport, &measurer, &hyp, false);
    // Закрытый `display:none` поповер даёт у движка нулевой бокс (в отличие от
    // fixed-плашек) — «не отцепляется» здесь значит «нечего рисовать и по чему
    // попадать кликом»: либо бокса нет, либо он нулевой.
    let closed = take_floating_panel(&mut layout, pop, lumen_chrome::ids::PERM_POPOVER).map(|(r, _)| r);
    assert!(closed.is_none_or(|r| r.width == 0.0 && r.height == 0.0), "закрытый поповер не отцепляется: {closed:?}");

    let model = lumen_chrome::ChromeModel { popover_open: true, ..lumen_chrome::ChromeModel::default() };
    let _ = lumen_chrome::bind_model_tracked(&mut doc, &model);
    let mut layout = lumen_layout::layout_measured_hyp(&doc, &sheet, viewport, &measurer, &hyp, false);
    let (rect, _detached) = take_floating_panel(&mut layout, pop, lumen_chrome::ids::PERM_POPOVER)
        .expect("open #permPopover must be detachable");
    assert!(rect.width > 100.0 && rect.height > 100.0, "панель со строками: {rect:?}");
}

/// COMPAT-HANG: `#hangBar` отцепляется, три кнопки разрешаются в свои действия.
#[test]
fn hang_bar_detaches_and_routes_its_buttons() {
    let (mut doc, sheet) = lumen_chrome::parse_document(chrome_preview::HTML);
    let font = lumen_font::Font::parse(INTER_FONT).expect("bundled Inter не парсится");
    let measurer = lumen_paint::FontMeasurer::new(&font).expect("FontMeasurer из bundled Inter");
    let hyp = KnuthLiangHyphenation::new();
    let viewport = Size::new(1920.0, 1040.0);
    let bar = doc.find_by_id(lumen_chrome::ids::HANG_BAR).expect("has #hangBar");

    let closed = lumen_chrome::ChromeModel::default();
    let _ = lumen_chrome::bind_model_tracked(&mut doc, &closed);
    let mut layout = lumen_layout::layout_measured_hyp(&doc, &sheet, viewport, &measurer, &hyp, false);
    assert!(
        take_floating_panel(&mut layout, bar, lumen_chrome::ids::HANG_BAR).is_none(),
        "закрытая панель не отцепляется"
    );

    let model = lumen_chrome::ChromeModel {
        hang_bar: lumen_chrome::ChromeHangBarModel { open: true, meta: "Скрипт не отвечает 7 с.".to_owned() },
        ..lumen_chrome::ChromeModel::default()
    };
    let _ = lumen_chrome::bind_model_tracked(&mut doc, &model);
    let mut layout = lumen_layout::layout_measured_hyp(&doc, &sheet, viewport, &measurer, &hyp, false);
    let (rect, detached) = take_floating_panel(&mut layout, bar, lumen_chrome::ids::HANG_BAR)
        .expect("open #hangBar must be detachable");
    assert!(fills_rect(&paint_ordered(&detached.removed), rect), "bar background must paint");

    let press = |id| {
        let node = doc.find_by_id(id).expect("button id");
        let r = lumen_layout::find_box_by_node(&detached.removed, node).expect("button box").rect;
        let hit = hit_test(Point::new(r.x + r.width / 2.0, r.y + r.height / 2.0), &detached.removed)
            .expect("press hits the bar");
        action_at(&doc, &hit)
    };
    assert_eq!(press(lumen_chrome::ids::HANG_WAIT_BTN), Some(lumen_chrome::ChromeAction::HangWait));
    assert_eq!(press(lumen_chrome::ids::HANG_RELOAD_BTN), Some(lumen_chrome::ChromeAction::HangReload));
    assert_eq!(press(lumen_chrome::ids::HANG_STOP_BTN), Some(lumen_chrome::ChromeAction::HangStop));
}

/// UX-SECURITY-UI: `#securityBox` отцепляется как плавающая панель, обе кнопки
/// разрешаются в свои действия.
#[test]
fn security_box_detaches_and_routes_its_buttons() {
    let (mut doc, sheet) = lumen_chrome::parse_document(chrome_preview::HTML);
    let font = lumen_font::Font::parse(INTER_FONT).expect("bundled Inter не парсится");
    let measurer = lumen_paint::FontMeasurer::new(&font).expect("FontMeasurer из bundled Inter");
    let hyp = KnuthLiangHyphenation::new();
    let viewport = Size::new(1920.0, 1040.0);
    let bx = doc.find_by_id(lumen_chrome::ids::SECURITY_BOX).expect("has #securityBox");

    let model = lumen_chrome::ChromeModel {
        security: lumen_chrome::ChromeSecurityModel {
            open: true,
            title: "Ваше подключение не защищено".to_owned(),
            message: "bad.example".to_owned(),
            detail: "certificate expired".to_owned(),
            proceed_label: String::new(),
            other_browser: true,
            proceed_blocked: false,
            time_settings: true,
        },
        ..lumen_chrome::ChromeModel::default()
    };
    let _ = lumen_chrome::bind_model_tracked(&mut doc, &model);
    let mut layout = lumen_layout::layout_measured_hyp(&doc, &sheet, viewport, &measurer, &hyp, false);
    let (rect, detached) = take_floating_panel(&mut layout, bx, lumen_chrome::ids::SECURITY_BOX)
        .expect("open #securityBox must be detachable");
    assert!(fills_rect(&paint_ordered(&detached.removed), rect), "box background must paint");

    let press = |id| {
        let node = doc.find_by_id(id).expect("button id");
        let r = lumen_layout::find_box_by_node(&detached.removed, node).expect("button box").rect;
        let hit = hit_test(Point::new(r.x + r.width / 2.0, r.y + r.height / 2.0), &detached.removed)
            .expect("press hits the box");
        action_at(&doc, &hit)
    };
    assert_eq!(press(lumen_chrome::ids::SECURITY_PROCEED_BTN), Some(lumen_chrome::ChromeAction::SecurityProceed));
    assert_eq!(press(lumen_chrome::ids::SECURITY_BACK_BTN), Some(lumen_chrome::ChromeAction::SecurityBack));
    assert_eq!(
        press(lumen_chrome::ids::SECURITY_OTHER_BTN),
        Some(lumen_chrome::ChromeAction::SecurityOtherBrowser)
    );
    assert_eq!(
        press(lumen_chrome::ids::SECURITY_OTHER_ANY_BTN),
        Some(lumen_chrome::ChromeAction::SecurityOtherBrowserAny)
    );
    assert_eq!(
        press(lumen_chrome::ids::SECURITY_TIME_BTN),
        Some(lumen_chrome::ChromeAction::SecurityTimeSettings)
    );
}

/// UX-CHROME-PANELS срез 21: `#profileFrame` в анонимном профиле отцепляется,
/// покрывает окно целиком и рисует обводку; вне анонимного — не рисуется.
#[test]
fn profile_frame_covers_window_only_for_anonymous() {
    let font = lumen_font::Font::parse(INTER_FONT).expect("bundled Inter не парсится");
    let measurer = lumen_paint::FontMeasurer::new(&font).expect("FontMeasurer из bundled Inter");
    let hyp = KnuthLiangHyphenation::new();
    let viewport = Size::new(1920.0, 1040.0);
    let probe = |slug: &str| {
        let (mut doc, sheet) = lumen_chrome::parse_document(chrome_preview::HTML);
        let model = lumen_chrome::ChromeModel {
            profile_slug: Some(slug.to_owned()),
            ..lumen_chrome::ChromeModel::default()
        };
        let _ = lumen_chrome::bind_model_tracked(&mut doc, &model);
        let node = doc.find_by_id(lumen_chrome::ids::PROFILE_FRAME).expect("has #profileFrame");
        let mut layout = lumen_layout::layout_measured_hyp(&doc, &sheet, viewport, &measurer, &hyp, false);
        take_floating_panel(&mut layout, node, lumen_chrome::ids::PROFILE_FRAME)
            .map(|(rect, d)| (rect, paint_ordered(&d.removed).len()))
    };
    let (rect, cmds) = probe("anonymous").expect("anonymous: рамка есть в дереве");
    assert_eq!((rect.x, rect.y, rect.width, rect.height), (0.0, 0.0, 1920.0, 1040.0));
    assert!(cmds > 0, "обводка должна рисоваться");
    let off = probe("personal").map_or(0, |(_, n)| n);
    assert_eq!(off, 0, "вне анонимного профиля рамка не рисуется");
}
