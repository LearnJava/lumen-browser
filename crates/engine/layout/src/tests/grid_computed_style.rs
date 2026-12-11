use super::*;

// BUG-1307: `getComputedStyle()` answers the grid longhands and the gaps.

/// The `getComputedStyle()` snapshot entry of the element matching `sel` on a page laid out at 800×600.
fn grid_style_of(html: &str, css: &str, sel: &str) -> crate::StyleMap {
    let doc = lumen_html_parser::parse(html);
    let sheet = lumen_css_parser::parse(css);
    let root = layout(&doc, &sheet, Size::new(800.0, 600.0));
    let nid = find_first_dom_node_by_selector(&doc, sel).expect("selector must match").index() as u32;
    collect_computed_styles(&root, &doc, None, Size::new(800.0, 600.0))
        .remove(&nid)
        .expect("element must have a computed-style entry")
}

fn val(s: &crate::StyleMap, name: &str) -> String {
    s.get(name).cloned().unwrap_or_else(|| "<absent>".to_owned())
}

#[test]
fn initial_values_of_a_plain_element() {
    let s = grid_style_of("<html><body><div id=a></div></body></html>", "", "#a");
    for (name, want) in [
        ("grid-template-columns", "none"),
        ("grid-template-rows", "none"),
        ("grid-template-areas", "none"),
        ("grid-auto-columns", "auto"),
        ("grid-auto-rows", "auto"),
        ("grid-auto-flow", "row"),
        ("grid-column-start", "auto"),
        ("grid-row-end", "auto"),
        ("grid-column", "auto"),
        ("grid-row", "auto"),
        ("grid-area", "auto"),
        ("row-gap", "normal"),
        ("column-gap", "normal"),
        ("gap", "normal"),
    ] {
        assert_eq!(val(&s, name), want, "{name}");
    }
}

#[test]
fn auto_track_list_is_serialised_space_separated() {
    let s = grid_style_of(
        "<html><body><div id=a></div></body></html>",
        "#a{display:grid;grid-auto-rows:10px auto 2fr}",
        "#a",
    );
    assert_eq!(val(&s, "grid-auto-rows"), "10px auto 2fr");
}

#[test]
fn gaps_and_auto_tracks_are_serialised_in_px() {
    let s = grid_style_of(
        "<html><body><div id=a></div></body></html>",
        "#a{display:grid;font-size:10px;row-gap:3px;column-gap:0.5em;grid-auto-columns:minmax(2em,1fr);\
         grid-auto-rows:fit-content(4%);grid-auto-flow:row dense}",
        "#a",
    );
    assert_eq!(val(&s, "row-gap"), "3px");
    assert_eq!(val(&s, "column-gap"), "5px");
    assert_eq!(val(&s, "gap"), "3px 5px");
    assert_eq!(val(&s, "grid-row-gap"), "3px");
    assert_eq!(val(&s, "grid-auto-columns"), "minmax(20px, 1fr)");
    assert_eq!(val(&s, "grid-auto-rows"), "fit-content(4%)");
    assert_eq!(val(&s, "grid-auto-flow"), "dense");
}

// ── BUG-1875 срез 6: viewport-единицы в grid-auto-rows сериализуются в px ──
// Раньше `absolute_length` резолвил calc с `Size::ZERO`, и `calc(…100vw…)` давал
// «0px» против used-px у Chrome (живой khl-ru). Viewport 800×600: 25vw = 200px.

#[test]
fn auto_rows_plain_vw_serialises_to_px() {
    let s = grid_style_of(
        "<html><body><div id=a><i></i></div></body></html>",
        "#a{display:grid;width:400px;grid-auto-rows:25vw}",
        "#a",
    );
    assert_eq!(val(&s, "grid-auto-rows"), "200px");
}

#[test]
fn auto_rows_calc_vw_serialises_to_px_not_zero() {
    let s = grid_style_of(
        "<html><body><div id=a><i></i></div></body></html>",
        "#a{display:grid;width:400px;grid-auto-rows:calc(25vw)}",
        "#a",
    );
    assert_eq!(val(&s, "grid-auto-rows"), "200px");
}

#[test]
fn auto_rows_calc_vw_mixed_serialises_to_px() {
    let s = grid_style_of(
        "<html><body><div id=a><i></i></div></body></html>",
        "#a{display:grid;width:400px;grid-auto-rows:calc(100vw / 4 + 10px)}",
        "#a",
    );
    assert_eq!(val(&s, "grid-auto-rows"), "210px");
}

#[test]
fn auto_rows_minmax_calc_vw_resolves_min_only() {
    let s = grid_style_of(
        "<html><body><div id=a><i></i></div></body></html>",
        "#a{display:grid;width:400px;grid-auto-rows:minmax(calc(25vw),auto)}",
        "#a",
    );
    assert_eq!(val(&s, "grid-auto-rows"), "minmax(200px, auto)");
}

/// Точное зеркало khl-ru `.grid-wrapper`: var()-подстановка вложенного calc с 100vw.
/// Viewport 800, scrollbar 0: wrapper=676, rowHeight=(676-30)/4=161.5.
#[test]
fn khl_auto_rows_var_nested_calc_vw_serialises_to_px() {
    let s = grid_style_of(
        "<html><body><div id=a><i></i><i></i><i></i><i></i><i></i></div></body></html>",
        "#a{--scrollbar-width:0px;--gutter:10px;--noOfColumns:4;\
         --noOfGutters:calc(var(--noOfColumns) - 1);\
         --wrapper:calc(100vw - var(--scrollbar-width) - 124px);\
         --rowHeight:calc((var(--wrapper) - (var(--noOfGutters) * var(--gutter))) / var(--noOfColumns));\
         display:grid;width:400px;grid-template-columns:repeat(4,minmax(0,1fr));\
         grid-auto-rows:var(--rowHeight);gap:var(--gutter)}",
        "#a",
    );
    assert_eq!(val(&s, "grid-auto-rows"), "161.5px");
}

/// `%` в auto-rows остаётся как записан (базы процентов на computed-value нет).
#[test]
fn auto_rows_percent_stays_symbolic() {
    let s = grid_style_of(
        "<html><body><div id=a><i></i></div></body></html>",
        "#a{display:grid;width:400px;grid-auto-rows:calc(25% + 10px)}",
        "#a",
    );
    assert_eq!(val(&s, "grid-auto-rows"), "calc(25% + 10px)");
}

#[test]
fn equal_gaps_collapse_in_the_shorthand() {
    let s = grid_style_of("<html><body><div id=a></div></body></html>", "#a{display:grid;gap:7px}", "#a");
    assert_eq!(val(&s, "gap"), "7px");
}

#[test]
fn template_of_an_empty_grid_container_is_resolved_to_used_tracks() {
    let s = grid_style_of(
        "<html><body><div id=a><i></i><i></i><i></i><i></i></div></body></html>",
        "body{margin:0} #a{display:grid;width:300px;grid-template-columns:100px 1fr [x] 50px;\
         grid-template-rows:30px auto;grid-template-areas:'a b' 'c d'}",
        "#a",
    );
    assert_eq!(val(&s, "grid-template-columns"), "100px 150px [x] 50px");
    assert_eq!(val(&s, "grid-template-areas"), "\"a b\" \"c d\"");
    // `[x]` precedes the third track.
    assert!(val(&s, "grid-template-rows").starts_with("30px "), "{}", val(&s, "grid-template-rows"));
}

#[test]
fn implicit_tracks_and_gaps_are_part_of_the_resolved_list() {
    let s = grid_style_of(
        "<html><body><div id=a><i></i><i></i><i></i></div></body></html>",
        "body{margin:0} #a{display:grid;width:100px;grid-template-columns:20px;grid-auto-columns:10px;\
         column-gap:5px;grid-auto-flow:column}",
        "#a",
    );
    assert_eq!(val(&s, "grid-template-columns"), "20px 10px 10px");
}

#[test]
fn auto_fit_collapses_empty_tracks_to_zero() {
    let s = grid_style_of(
        "<html><body><div id=a><i></i></div></body></html>",
        "body{margin:0} #a{display:grid;width:100px;grid-template-columns:repeat(auto-fit,20px)}",
        "#a",
    );
    assert_eq!(val(&s, "grid-template-columns"), "20px 0px 0px 0px 0px");
}

#[test]
fn not_a_grid_container_keeps_the_computed_template() {
    let s = grid_style_of(
        "<html><body><div id=a></div></body></html>",
        "#a{display:block;font-size:2px;grid-template-columns:[a] 1em minmax(10%,max-content) [b];\
         grid-template-rows:repeat(auto-fill,[c] 3px [d])}",
        "#a",
    );
    assert_eq!(val(&s, "grid-template-columns"), "[a] 2px minmax(10%, max-content) [b]");
    assert_eq!(val(&s, "grid-template-rows"), "repeat(auto-fill, [c] 3px [d])");
}

#[test]
fn grid_longhand_css_wide_keyword_keeps_the_other_longhands() {
    // BUG-1875: a CSS-wide keyword on one grid longhand — including the IACVT
    // `unset` behind an unresolvable `var()` — must reset only that longhand.
    // The grouped arm used to wipe `grid-template-columns`, collapsing an
    // explicit `repeat(4,minmax(0,1fr))` to implicit content-sized tracks.
    let html = "<html><body><div id=a><i></i><i></i><i></i><i></i></div></body></html>";
    let base = "body{margin:0} #a{display:grid;width:300px;grid-template-columns:repeat(4,minmax(0,1fr))";
    let control = grid_style_of(html, &format!("{base}}}"), "#a");
    assert_eq!(val(&control, "grid-template-columns"), "75px 75px 75px 75px");
    for extra in [
        "grid-auto-rows:unset",
        "grid-auto-rows:initial",
        "grid-auto-columns:unset",
        "grid-auto-flow:unset",
        "grid-template-rows:unset",
        "grid-template-areas:unset",
        "grid-column-start:unset",
        "grid-row-end:unset",
        "--x:10px;grid-auto-rows:var(--x)",
        "grid-auto-rows:var(--undefined)",
    ] {
        let s = grid_style_of(html, &format!("{base};{extra}}}"), "#a");
        assert_eq!(val(&s, "grid-template-columns"), "75px 75px 75px 75px", "{extra}");
    }
}

#[test]
fn grid_shorthand_css_wide_keyword_resets_its_own_group() {
    let html = "<html><body><div id=a></div></body></html>";
    // `grid` resets the explicit + implicit grid, but not item placement.
    let s = grid_style_of(
        html,
        "#a{display:block;grid-template-columns:100px 200px;grid-template-rows:5px;\
         grid-auto-rows:10px;grid-auto-flow:column;grid-column-start:2;grid:unset}",
        "#a",
    );
    assert_eq!(val(&s, "grid-template-columns"), "none");
    assert_eq!(val(&s, "grid-template-rows"), "none");
    assert_eq!(val(&s, "grid-auto-rows"), "auto");
    assert_eq!(val(&s, "grid-auto-flow"), "row");
    assert_eq!(val(&s, "grid-column-start"), "2", "placement is not part of `grid`");
    // `grid-template` resets only the template, leaving the implicit grid.
    let s = grid_style_of(
        html,
        "#a{display:block;grid-template-columns:100px;grid-auto-rows:10px;grid-template:unset}",
        "#a",
    );
    assert_eq!(val(&s, "grid-template-columns"), "none");
    assert_eq!(val(&s, "grid-auto-rows"), "10px");
    // `grid-area` resets the four placement lines, not the template.
    let s = grid_style_of(
        html,
        "#a{display:block;grid-template-columns:100px;grid-column-start:2;grid-row-end:3;grid-area:unset}",
        "#a",
    );
    assert_eq!(val(&s, "grid-template-columns"), "100px");
    assert_eq!(val(&s, "grid-column-start"), "auto");
    assert_eq!(val(&s, "grid-row-end"), "auto");
}

#[test]
fn line_placement_is_serialised_in_the_shortest_form() {
    let s = grid_style_of(
        "<html><body><div id=a></div></body></html>",
        "#a{grid-column:2 / span 3 k;grid-row:i;grid-area:auto / j / auto / j}",
        "#a",
    );
    // `grid-area` overrides the longhands set before it: the check is on the last declaration.
    assert_eq!(val(&s, "grid-row-start"), "auto");
    assert_eq!(val(&s, "grid-column-start"), "j");
    assert_eq!(val(&s, "grid-area"), "auto / j");

    let s = grid_style_of(
        "<html><body><div id=a></div></body></html>",
        "#a{grid-column:2 / span 3 k;grid-row:i}",
        "#a",
    );
    assert_eq!(val(&s, "grid-column-start"), "2");
    assert_eq!(val(&s, "grid-column-end"), "span 3 k");
    assert_eq!(val(&s, "grid-column"), "2 / span 3 k");
    assert_eq!(val(&s, "grid-row"), "i");
    assert_eq!(val(&s, "grid-row-end"), "i");
    assert_eq!(val(&s, "grid-area"), "i / 2 / i / span 3 k");
}

#[test]
fn span_of_one_name_drops_the_count() {
    let s = grid_style_of(
        "<html><body><div id=a></div></body></html>",
        "#a{grid-row-start:span 1 i;grid-row-end:span 1;grid-column-start:-3 n}",
        "#a",
    );
    assert_eq!(val(&s, "grid-row-start"), "span i");
    assert_eq!(val(&s, "grid-row-end"), "span 1");
    assert_eq!(val(&s, "grid-column-start"), "-3 n");
}

// BUG-1402: multicol longhands and the `columns` shorthand in `getComputedStyle()`.

#[test]
fn multicol_longhands_and_shorthand() {
    let css = "#a { font-size: 40px; columns: 2 0.25em / 2.5em; column-fill: balance-all; column-span: all; column-wrap: nowrap }";
    let s = grid_style_of("<html><body><div id=a></div></body></html>", css, "#a");
    for (name, want) in [
        ("column-count", "2"),
        ("column-width", "10px"),
        ("column-height", "100px"),
        ("column-fill", "balance-all"),
        ("column-span", "all"),
        ("column-wrap", "nowrap"),
        ("columns", "10px 2 / 100px"),
    ] {
        assert_eq!(val(&s, name), want, "{name}");
    }
}

#[test]
fn multicol_initial_values_and_calc_width() {
    let plain = grid_style_of("<html><body><div id=a></div></body></html>", "", "#a");
    for (name, want) in [
        ("column-count", "auto"),
        ("column-width", "auto"),
        ("column-height", "auto"),
        ("column-fill", "balance"),
        ("column-span", "none"),
        ("column-wrap", "auto"),
        ("columns", "auto"),
    ] {
        assert_eq!(val(&plain, name), want, "{name}");
    }
    let calc = grid_style_of(
        "<html><body><div id=a></div></body></html>",
        "#a { font-size: 40px; column-width: calc(10px + 0.5em) }",
        "#a",
    );
    assert_eq!(val(&calc, "column-width"), "30px");
    let count = grid_style_of(
        "<html><body><div id=a></div></body></html>",
        "#a { column-count: calc(1 + 234) }",
        "#a",
    );
    assert_eq!(val(&count, "column-count"), "235");
}

#[test]
fn multicol_css_wide_keywords_and_height_only_shorthand() {
    let html = "<html><body><div id=p><div id=c></div></div></body></html>";
    let inherit = grid_style_of(
        html,
        "#p { columns: 3 80px; column-span: all; column-fill: auto } #c { columns: inherit; column-span: inherit; column-fill: inherit }",
        "#c",
    );
    for (name, want) in [("column-count", "3"), ("column-width", "80px"), ("column-span", "all"), ("column-fill", "auto")] {
        assert_eq!(val(&inherit, name), want, "inherit {name}");
    }
    let plain = grid_style_of(html, "#p { columns: 3 80px; column-span: all }", "#c");
    assert_eq!(val(&plain, "column-count"), "auto", "column-count не наследуется");
    assert_eq!(val(&plain, "column-span"), "none", "column-span не наследуется");
    let height_only = grid_style_of(html, "#c { font-size: 40px; columns: auto / 2.5em }", "#c");
    assert_eq!(val(&height_only, "columns"), "auto / 100px");
    let wrap_reset = grid_style_of(html, "#c { column-wrap: nowrap; columns: 100px / 100px }", "#c");
    assert_eq!(val(&wrap_reset, "column-wrap"), "auto");
}
