// ── CSS Overflow L5: ::scroll-marker-group / ::scroll-marker / ::scroll-button() (SCROLL-MARKERS) ──

use super::super::{BoxRole, LayoutBox, PseudoKind};

fn lay(html: &str, css: &str) -> LayoutBox {
    super::super::layout(
        &lumen_html_parser::parse(html),
        &lumen_css_parser::parse(css),
        lumen_core::geom::Size::new(800.0, 600.0),
    )
}

/// Every box of pseudo `kind`, pre-order.
fn pseudo_boxes(b: &LayoutBox, kind: PseudoKind, out: &mut Vec<(f32, f32, usize)>) {
    if b.origin.role == BoxRole::Pseudo(kind) && !matches!(b.kind, super::super::BoxKind::InlineRun { .. } | super::super::BoxKind::Skip) {
        out.push((b.rect.width, b.rect.height, b.children.len()));
    }
    for c in &b.children {
        pseudo_boxes(c, kind, out);
    }
}

fn boxes_of(root: &LayoutBox, kind: PseudoKind) -> Vec<(f32, f32, usize)> {
    let mut v = Vec::new();
    pseudo_boxes(root, kind, &mut v);
    v
}

/// WPT `css-overflow/scroll-markers/scroll-marker-006.html`: nested containers; absolute and
/// fixed targets belong to a group only through their containing block.
#[test]
fn markers_go_to_the_nearest_container_group() {
    let root = lay(
        r#"<div class="container uncontained marker">
  <div class="marker"></div>
  <div class="container marker">
    <div class="marker"></div><div class="marker"></div><div class="marker"></div>
    <div class="uncontained marker" style="position:absolute;"></div>
    <div class="uncontained marker" style="position:fixed;"></div>
    <div class="container marker contain_abs">
      <div class="marker" style="position:absolute;"></div>
      <div class="uncontained marker" style="position:fixed;"></div>
      <div class="container contain_all">
        <div class="marker"></div>
        <div class="marker" style="position:fixed;"></div>
        <div class="marker"></div><div class="marker"></div>
      </div>
      <div class="marker"></div><div class="marker"></div><div class="marker"></div>
    </div>
  </div>
  <div class="marker"></div><div class="marker"></div>
</div>
<div class="uncontained marker"></div>"#,
        ".container{scroll-marker-group:before;overflow:hidden}
         .container::scroll-marker-group{display:flex;height:25px}
         .marker::scroll-marker{display:block;width:25px;height:25px;content:'';background:green}
         .contain_abs{position:relative} .contain_all{contain:layout}
         .uncontained::scroll-marker{z-index:100;content:'ERROR';background:red}",
    );
    let groups = boxes_of(&root, PseudoKind::ScrollMarkerGroup);
    assert_eq!(groups.len(), 4, "one group per container: {groups:?}");
    for (_, h, n) in &groups {
        assert_eq!(*n, 4, "each group holds four markers: {groups:?}");
        assert_eq!(*h, 25.0);
    }
    let markers = boxes_of(&root, PseudoKind::ScrollMarker);
    assert_eq!(markers.len(), 16);
    assert!(markers.iter().all(|&(w, h, _)| w == 25.0 && h == 25.0), "{markers:?}");
}

/// WPT `scroll-buttons-001.html`: `::scroll-button()` is generated on a plain `div`, as a sibling
/// before it; two 100x50 buttons stack into the reference's 100x100 rectangle.
#[test]
fn scroll_buttons_are_preceding_siblings() {
    let root = lay(
        "<div></div>",
        "div::scroll-button(block-end){content:'';background:green;display:flex;height:50px;width:100px;border:none}
         div::scroll-button(block-start){content:'';background:green;display:flex;height:50px;width:100px;border:none}",
    );
    let start = boxes_of(&root, PseudoKind::ScrollButtonBlockStart);
    let end = boxes_of(&root, PseudoKind::ScrollButtonBlockEnd);
    assert_eq!(start, vec![(100.0, 50.0, 0)]);
    assert_eq!(end, vec![(100.0, 50.0, 0)]);
    assert!(boxes_of(&root, PseudoKind::ScrollButtonInlineStart).is_empty(), "no content, no button");
}

/// A physical alias in the selector reaches the logical box through the writing mode.
#[test]
fn scroll_button_physical_alias() {
    let root = lay(
        "<div></div>",
        "div::scroll-button(down){content:'';display:flex;height:10px;width:20px}",
    );
    assert_eq!(boxes_of(&root, PseudoKind::ScrollButtonBlockEnd), vec![(22.0, 12.0, 0)]);
    let root = lay(
        "<div style=\"writing-mode:vertical-rl\"></div>",
        "div::scroll-button(down){content:'';display:flex;height:10px;width:20px}",
    );
    assert_eq!(boxes_of(&root, PseudoKind::ScrollButtonInlineEnd), vec![(22.0, 12.0, 0)]);
}

/// WPT `root-scroll-button.html`: with no author box styling the button looks like Lumen's
/// `<button>` — 1px border and 21px content height around the text.
#[test]
fn scroll_button_has_the_ua_button_look() {
    let root = lay("<div></div>", "div::scroll-button(down){content:'x';width:30px}");
    assert_eq!(boxes_of(&root, PseudoKind::ScrollButtonBlockEnd), vec![(32.0, 23.0, 1)]);
}

/// The group of WPT `scroll-marker-group-003.html`: no rendered box while empty and unstyled (a
/// `Skip` box keeps its computed style for CSSOM), a laid-out box once a rule gives it a display.
#[test]
fn empty_unstyled_group_has_no_box() {
    // `scroll-marker-group` действует только на scroll container — без `overflow`
    // группы нет вовсе (WPT `scroll-marker-group-010`).
    let html = "<div id=t style=\"overflow:hidden\"><li></li><li></li></div>";
    let root = lay(html, "div{scroll-marker-group:after}");
    assert!(boxes_of(&root, PseudoKind::ScrollMarkerGroup).is_empty());
    let root = lay(html, "div{scroll-marker-group:after} div::scroll-marker-group{display:flex;height:20px;width:100px}");
    assert_eq!(boxes_of(&root, PseudoKind::ScrollMarkerGroup), vec![(100.0, 20.0, 0)]);
}

/// WPT `scroll-target-group-003.html`: `scroll-marker-group: after` на
/// scroll-контейнере + `::scroll-marker` с `counter()` в content — группа
/// и маркеры обязаны построиться (регрессия: полоса под скроллером пустая).
#[test]
fn after_group_with_counter_content_on_scroller() {
    let root = lay(
        r##"<div id="wrapper"><a href="#t1">t1</a><a href="#t2">t2</a></div>
           <div id="scroller">
             <div id="t1"></div><div id="t2"></div><div id="t3"></div><div id="t4"></div>
           </div>"##,
        r#"#wrapper{scroll-target-group:auto}
         #scroller{overflow:auto;height:130px;width:100px;scroll-marker-group:after;counter-reset:t}
         #scroller div{width:100px;height:100px;margin:5px;counter-increment:t}
         #scroller div::scroll-marker{content:'t' counter(t);color:red}
         #scroller div::scroll-marker:target-current{color:green}"#,
    );
    let groups = boxes_of(&root, PseudoKind::ScrollMarkerGroup);
    assert_eq!(groups.len(), 1, "group boxes: {groups:?}");
    // All-inline markers merge into ONE anonymous `InlineRun` of the group
    // (normal IFC behaviour — see `group_inline_levels`): per-marker identity
    // lives on the segments (`pseudo_kind`/`source_node` = target), not on
    // boxes. Четыре разных target'а = четыре маркера.
    let mut targets = std::collections::HashSet::new();
    fn marker_segs(b: &LayoutBox, out: &mut std::collections::HashSet<lumen_dom::NodeId>) {
        if let super::super::BoxKind::InlineRun { segments, .. } = &b.kind {
            for s in segments {
                if s.pseudo_kind == PseudoKind::ScrollMarker {
                    out.insert(s.source_node);
                }
            }
        }
        for c in &b.children {
            marker_segs(c, out);
        }
    }
    marker_segs(&root, &mut targets);
    assert_eq!(targets.len(), 4, "marker targets");
}

/// WPT `root-scroll-marker.html` / `root-scroll-button.html`: the root element has no parent to be
/// a sibling in — its group and buttons are children of its own box.
#[test]
fn root_element_owns_its_group_and_buttons() {
    let root = lay(
        "<div></div><div></div>",
        ":root{scroll-marker-group:before}
         :root::scroll-marker-group{display:block;height:20px}
         :root::scroll-button(block-end){content:'down';position:absolute;top:0}
         div::scroll-marker{content:'';display:block;width:10px;height:10px}",
    );
    let groups = boxes_of(&root, PseudoKind::ScrollMarkerGroup);
    assert_eq!(groups.len(), 1);
    assert_eq!(groups[0].2, 2, "one marker per <div>");
    assert_eq!(boxes_of(&root, PseudoKind::ScrollButtonBlockEnd).len(), 1);
}

/// WPT `root-scroll-marker.html`: `position: fixed` + `width: auto` на
/// `::scroll-marker-group` — shrink-to-fit по маркерам, а не `contain: size`
/// (UA флаг обходится для out-of-flow группы в `size_contained_content_width`).
#[test]
fn abspos_group_shrink_to_fit_counts_markers() {
    let root = lay(
        "<div></div><div></div><div></div>",
        "body{margin:0}
         :root{scroll-marker-group:before}
         :root::scroll-marker-group{border:3px solid black;padding:5px;height:20px;display:block;position:fixed;top:0}
         div{width:600px;height:300px;margin-bottom:20px}
         div::scroll-marker{content:'';width:10px;height:10px;display:inline-block;margin-right:4px}
         div:last-of-type::scroll-marker{margin-right:0px}",
    );
    fn find(b: &LayoutBox, out: &mut Vec<f32>) {
        if b.origin.role == BoxRole::Pseudo(PseudoKind::ScrollMarkerGroup) {
            out.push(b.rect.width);
        }
        for c in &b.children {
            find(c, out);
        }
    }
    let mut widths = Vec::new();
    find(&root, &mut widths);
    assert_eq!(widths, vec![54.0], "3 маркера по 10px + margin 4+4 + padding 10 + border 6");
}

// WPT `scroll-marker-selection-in-2d`: `::scroll-marker-group` несёт UA
// `contain: size !important`, но при определённых `width`/`height` items
// всё равно размеряют grid-дорожки (CSS Containment L3 §3.1) — border
// маркера входит в ширину его колонки.
#[test]
fn grid_group_definite_size_counts_marker_border_tracks() {
    let root = lay(
        r#"<div class="scroller"><div class="space"></div><div class="box a"></div><div class="box b"></div></div>"#,
        ".scroller{width:200px;height:200px;position:relative;border:solid;scroll-marker-group:after;overflow:scroll}
         .scroller::scroll-marker-group{height:100px;width:200px;border:solid;display:grid;grid-auto-flow:column;white-space:nowrap}
         .box{position:absolute;height:50px;width:50px}
         .a{top:0;left:100px}.b{top:100px;left:0}
         .a::scroll-marker{height:40px;width:40px;display:inline-block;content:'';background:teal;border:3px solid blue}
         .b::scroll-marker{height:40px;width:40px;display:inline-block;content:'';background:brown}
         .space{height:800px;width:800px;position:absolute}",
    );
    fn markers<'a>(b: &'a LayoutBox, out: &mut Vec<&'a LayoutBox>) {
        if b.origin.role == BoxRole::Pseudo(PseudoKind::ScrollMarker) {
            out.push(b);
        }
        for c in &b.children {
            markers(c, out);
        }
    }
    let mut ms = Vec::new();
    markers(&root, &mut ms);
    ms.sort_by(|a, b| a.rect.x.total_cmp(&b.rect.x));
    assert_eq!(ms.len(), 2);
    // Колонки разные (auto-flow: column), border маркера A (3px×2) входит
    // в ширину его трека: 40 content + 6 border = 46.
    assert!(ms[0].rect.x < ms[1].rect.x, "маркеры в разных колонках: {:?}", ms.iter().map(|m| m.rect).collect::<Vec<_>>());
    assert_eq!(ms[0].rect.width, 46.0);
    assert_eq!(ms[1].rect.width, 40.0);
}
