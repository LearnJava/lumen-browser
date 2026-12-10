//! BUG-1882: интерактивный субъект уходящего документа не должен доезжать до
//! рестайла нового — `doc.get` по чужому индексу есть паника BUG-986, роняющая
//! окно. Здесь покрыт общий фильтр `interactive_in_doc` и форма root-set'а
//! UI-ветки; сброс пары generation и базиса в `apply_loaded_page` в юнит-тест
//! не поднимается (нет Lumen-инстанса) — как job-замыкания BUG-1573.
//!
//! Второй издатель того же краха — automation-обход по паре «черновиковый
//! layout_box + уходящий layout_source» во время streaming: он закрыт флагом
//! `layout_box_draft` и guard'ом `automation_layout_doc` (живая проверка —
//! сценарий bank-tbank, 2/2 краха до фикса).

/// Арена уходящего документа больше арены входящего; `foreign` — индекс,
/// которого во входящей арене нет.
fn bug1882_docs() -> (lumen_dom::Document, lumen_dom::Document, lumen_dom::NodeId) {
    let old = lumen_html_parser::parse(concat!(
        "<!doctype html><html><body>",
        "<div id=a><p>1</p><p>2</p><p>3</p><p>4</p><p>5</p></div>",
        "<div id=b><span>x</span><span>y</span></div>",
        "</body></html>",
    ));
    let new = lumen_html_parser::parse("<!doctype html><html><body><input id=phone></body></html>");
    let foreign = old.find_by_id("b").expect("fixture has #b");
    assert!(!new.contains_id(foreign), "новая арена должна быть меньше чужого индекса");
    (old, new, foreign)
}

#[test]
fn interactive_in_doc_drops_foreign_ids_and_keeps_own() {
    let (_old, new, foreign) = bug1882_docs();
    let phone = new.find_by_id("phone").expect("fixture has #phone");
    assert_eq!(
        crate::relayout::interactive_in_doc(&new, (Some(foreign), Some(phone), Some(foreign))),
        (None, Some(phone), None),
    );
    assert_eq!(
        crate::relayout::interactive_in_doc(&new, (None, None, None)),
        (None, None, None),
    );
}

/// Отфильтрованная тройка не паникует и продолжает рестайлить законный
/// субъект нового документа.
#[test]
fn filtered_triple_keeps_the_new_documents_own_subject() {
    let (_old, new, foreign) = bug1882_docs();
    let phone = new.find_by_id("phone").expect("fixture has #phone");
    let sheet = lumen_css_parser::parse("input:hover{color:red}");
    let index = lumen_layout::style::restyle_state_index(&new, &sheet);
    let (prev_hover, _, _) =
        crate::relayout::interactive_in_doc(&new, (Some(foreign), Some(foreign), Some(foreign)));
    let roots =
        lumen_layout::style::restyle_root_set_for_state_change(&new, prev_hover, Some(phone), &index);
    assert!(roots.contains(&phone), "свой hover-субъект нового документа обязан рестайлиться");
}

/// Без фильтра чужой `prev` — та самая паника BUG-986 из карточки: защита
/// арены срабатывает внутри `ancestor_chain_inclusive` (restyle.rs).
#[test]
#[should_panic(expected = "BUG-986")]
fn unfiltered_foreign_prev_is_the_bug986_panic() {
    let (_old, new, foreign) = bug1882_docs();
    let sheet = lumen_css_parser::parse("input:hover{color:red}");
    let index = lumen_layout::style::restyle_state_index(&new, &sheet);
    let _ = lumen_layout::style::restyle_root_set_for_state_change(&new, Some(foreign), None, &index);
}

/// BUG-1882 (второй издатель): обход `find_all_by_selector` по паре
/// «layout нового документа + DOM уходящего» разыменовывает чужой NodeId
/// черновика в уходящей арене — та же паника BUG-986, что роняла окно на
/// tbank.ru во время streaming. Guard `automation_layout_doc` не даёт
/// automation-запросам взять такую пару; здесь — доказательство, что без
/// него обход действительно паникует (форма краша из бэктрейса).
#[test]
#[should_panic(expected = "BUG-986")]
fn draft_layout_against_outgoing_doc_is_the_bug986_panic() {
    // `old` — арена БОЛЬШЕ (как входящий черновик на tbank), `new` — меньше
    // (как уходящая стартовая страница): обход черновика против неё
    // разыменовывает чужой NodeId — пара, которую снимает `layout_box_draft`.
    let (big, small, _foreign) = bug1882_docs();
    let sheet = lumen_css_parser::parse("input{color:red}");
    let font = lumen_font::Font::parse(crate::assets::INTER_FONT).expect("bundled Inter");
    let measurer = crate::relayout::page_measurer(&font, &[]);
    let draft = lumen_layout::layout_measured(
        &big, &sheet, lumen_core::geom::Size::new(1024.0, 720.0), &measurer,
    );
    let _ = lumen_layout::selector_query::find_all_by_selector(&draft, &small, "input");
}
