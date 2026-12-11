use lumen_core::geom::{Rect, Size};

// ── BUG-1875 срез 6: viewport-единицы внутри calc() в grid-auto-rows ──
//
// Живой khl-ru: `grid-auto-rows:calc(…100vw…)` даёт used-value 0px против 378.75px
// у Chrome и вертикальный runaway scrollHeight. Harness-viewport 800×600:
// 25vw = 200px, 100vw/4 = 200px.

fn rects(html: &str, css: &str, ids: &[&str]) -> Vec<Rect> {
    let doc = lumen_html_parser::parse(html);
    let sheet = lumen_css_parser::parse(&format!("body{{margin:0}}{css}"));
    let root = super::super::layout(&doc, &sheet, Size::new(800.0, 600.0));
    ids.iter()
        .map(|id| super::find_by_id_all(&root, &doc, id).unwrap_or_else(|| panic!("нет #{id}")).rect)
        .collect()
}

const TWO: &str = r#"<div id="g"><div id="a"></div><div id="b"></div></div>"#;

/// Контроль: голый `25vw` в auto-rows резолвится от viewport.
#[test]
fn auto_rows_plain_vw_resolves() {
    let r = rects(
        TWO,
        "#g{display:grid;width:400px;grid-auto-rows:25vw}",
        &["a", "b"],
    );
    assert_eq!(r[0].height, 200.0, "{:?}", r[0]);
    assert_eq!(r[1].y, 200.0, "{:?}", r[1]);
}

/// Дефект: `calc(25vw)` в auto-rows даёт 0px вместо 200px.
#[test]
fn auto_rows_calc_vw_resolves() {
    let r = rects(
        TWO,
        "#g{display:grid;width:400px;grid-auto-rows:calc(25vw)}",
        &["a", "b"],
    );
    assert_eq!(r[0].height, 200.0, "{:?}", r[0]);
    assert_eq!(r[1].y, 200.0, "{:?}", r[1]);
}

/// Смешанный calc: `calc(100vw / 4 + 10px)` = 210px.
#[test]
fn auto_rows_calc_vw_mixed_resolves() {
    let r = rects(
        TWO,
        "#g{display:grid;width:400px;grid-auto-rows:calc(100vw / 4 + 10px)}",
        &["a", "b"],
    );
    assert_eq!(r[0].height, 210.0, "{:?}", r[0]);
    assert_eq!(r[1].y, 210.0, "{:?}", r[1]);
}

/// Контроль: явные треки `grid-template-rows:calc(25vw)` — тот же резолв.
#[test]
fn template_rows_calc_vw_resolves() {
    let r = rects(
        TWO,
        "#g{display:grid;width:400px;grid-template-rows:calc(25vw)}",
        &["a", "b"],
    );
    assert_eq!(r[0].height, 200.0, "{:?}", r[0]);
    assert_eq!(r[1].y, 200.0, "{:?}", r[1]);
}

/// Контроль: колонки `grid-auto-columns:calc(25vw)` — vw в calc работает поперёк оси.
#[test]
fn auto_cols_calc_vw_resolves() {
    let r = rects(
        TWO,
        "#g{display:grid;height:100px;grid-auto-flow:column;grid-auto-columns:calc(25vw)}",
        &["a", "b"],
    );
    assert_eq!(r[0].width, 200.0, "{:?}", r[0]);
    assert_eq!(r[1].x, 200.0, "{:?}", r[1]);
}

// ── Точное зеркало khl-ru .grid-wrapper: var()-подстановка вложенного calc с 100vw ──
// --wrapper = calc(100vw - scrollbar - 124px); при viewport 800 и scrollbar 0:
// wrapper = 676, rowHeight = (676 - 3*10)/4 = 161.5.
const KHL_VARS: &str = "#g{--scrollbar-width:0px;--gutter:10px;--noOfColumns:4;\
  --noOfGutters:calc(var(--noOfColumns) - 1);\
  --wrapper:calc(100vw - var(--scrollbar-width) - 124px);\
  --rowHeight:calc((var(--wrapper) - (var(--noOfGutters) * var(--gutter))) / var(--noOfColumns));\
  display:grid;width:400px;grid-template-columns:repeat(4,minmax(0,1fr));gap:var(--gutter)}";

// 5 итемов: a–d в строке 0, e в строке 1 (4 колонки).
const FIVE: &str = r#"<div id="g"><div id="a"></div><div id="b"></div><div id="c"></div><div id="d"></div><div id="e"></div></div>"#;

/// khl: `grid-auto-rows:var(--rowHeight)` — подстановка calc с vw даёт 161.5px, не 0.
#[test]
fn khl_auto_rows_var_nested_calc_vw() {
    let r = rects(
        FIVE,
        &format!("{KHL_VARS}#g{{grid-auto-rows:var(--rowHeight)}}"),
        &["a", "e"],
    );
    assert_eq!(r[0].height, 161.5, "{:?}", r[0]);
    assert_eq!(r[1].y, 161.5 + 10.0, "{:?}", r[1]);
}

/// khl-home: `grid-auto-rows:minmax(var(--rowHeight),auto)` — min из calc с vw.
#[test]
fn khl_auto_rows_minmax_var_nested_calc_vw() {
    let r = rects(
        FIVE,
        &format!("{KHL_VARS}#g{{grid-auto-rows:minmax(var(--rowHeight),auto)}}"),
        &["a", "e"],
    );
    assert_eq!(r[0].height, 161.5, "{:?}", r[0]);
    assert_eq!(r[1].y, 161.5 + 10.0, "{:?}", r[1]);
}
