use super::*;

    // --- CSS Nesting L1 ---

    fn two(a: SimpleSelector, comb: Combinator, b: SimpleSelector) -> ComplexSelector {
        ComplexSelector {
            head: CompoundSelector { parts: vec![a] },
            tail: vec![(comb, CompoundSelector { parts: vec![b] })],
        }
    }

    #[test]
    fn nesting_descendant_simple() {
        // `div { color: red; & span { color: blue; } }` →
        // 2 rules: div { color: red } and div span { color: blue }
        let s = parse("div { color: red; & span { color: blue; } }");
        assert_eq!(s.rules.len(), 2);
        assert_eq!(s.rules[0].selectors, vec![one(SimpleSelector::Type("div".into()))]);
        assert_eq!(s.rules[0].declarations[0].property, "color");
        assert_eq!(s.rules[0].declarations[0].value, "red");
        assert_eq!(
            s.rules[1].selectors,
            vec![two(SimpleSelector::Type("div".into()), Combinator::Descendant, SimpleSelector::Type("span".into()))]
        );
        assert_eq!(s.rules[1].declarations[0].property, "color");
        assert_eq!(s.rules[1].declarations[0].value, "blue");
    }

    #[test]
    fn nesting_child_combinator() {
        // `ul { & > li { list-style: none; } }`
        let s = parse("ul { & > li { list-style: none; } }");
        assert_eq!(s.rules.len(), 2);
        assert_eq!(
            s.rules[1].selectors,
            vec![two(SimpleSelector::Type("ul".into()), Combinator::Child, SimpleSelector::Type("li".into()))]
        );
        assert_eq!(s.rules[1].declarations[0].property, "list-style");
    }

    #[test]
    fn nesting_compound_join() {
        // `div { &.active { color: red; } }` → `div.active { color: red; }`
        let s = parse("div { &.active { color: red; } }");
        assert_eq!(s.rules.len(), 2);
        let sel = &s.rules[1].selectors[0];
        assert_eq!(sel.head.parts, vec![
            SimpleSelector::Type("div".into()),
            SimpleSelector::Class("active".into()),
        ]);
        assert!(sel.tail.is_empty());
    }

    #[test]
    fn nesting_bare_amp() {
        // `div { & { color: red; } }` → `div { color: red; }` (same element)
        let s = parse("div { color: blue; & { color: red; } }");
        assert_eq!(s.rules.len(), 2);
        assert_eq!(s.rules[1].selectors, vec![one(SimpleSelector::Type("div".into()))]);
        assert_eq!(s.rules[1].declarations[0].value, "red");
    }

    #[test]
    fn nesting_multiple_parent_selectors() {
        // `h1, h2 { & span { color: red; } }` → `h1 span` and `h2 span`
        let s = parse("h1, h2 { & span { color: red; } }");
        assert_eq!(s.rules.len(), 2);
        let nested_sels = &s.rules[1].selectors;
        assert_eq!(nested_sels.len(), 2);
        assert_eq!(
            nested_sels[0],
            two(SimpleSelector::Type("h1".into()), Combinator::Descendant, SimpleSelector::Type("span".into()))
        );
        assert_eq!(
            nested_sels[1],
            two(SimpleSelector::Type("h2".into()), Combinator::Descendant, SimpleSelector::Type("span".into()))
        );
    }

    #[test]
    fn nesting_deep_two_levels() {
        // `div { & p { & em { color: red; } } }` → 3 rules: div, div p, div p em
        let s = parse("div { & p { & em { color: red; } } }");
        assert_eq!(s.rules.len(), 3);
        // div p em
        let sel = &s.rules[2].selectors[0];
        assert_eq!(sel.head.parts, vec![SimpleSelector::Type("div".into())]);
        assert_eq!(sel.tail.len(), 2);
        assert_eq!(sel.tail[0].0, Combinator::Descendant);
        assert_eq!(sel.tail[0].1.parts, vec![SimpleSelector::Type("p".into())]);
        assert_eq!(sel.tail[1].0, Combinator::Descendant);
        assert_eq!(sel.tail[1].1.parts, vec![SimpleSelector::Type("em".into())]);
    }

    #[test]
    fn nesting_declarations_not_mixed_with_nested() {
        // Declarations and nested rules don't interfere
        let s = parse("p { margin: 0; & b { font-weight: bold; } padding: 5px; }");
        assert_eq!(s.rules.len(), 2);
        assert_eq!(s.rules[0].declarations.len(), 2); // margin + padding
        assert_eq!(s.rules[0].declarations[0].property, "margin");
        assert_eq!(s.rules[0].declarations[1].property, "padding");
        assert_eq!(s.rules[1].declarations[0].property, "font-weight");
    }

    // ── CSS Nesting L1 §4: implicit nesting (without `&`) ───────────────────

    #[test]
    fn implicit_nesting_class_descendant() {
        // `.parent { .child { color: blue; } }` → `.parent .child { color: blue; }`
        let s = parse(".parent { .child { color: blue; } }");
        assert_eq!(s.rules.len(), 2);
        assert_eq!(s.rules[0].selectors, vec![one(SimpleSelector::Class("parent".into()))]);
        assert!(s.rules[0].declarations.is_empty());
        // Nested rule: `.parent .child`
        let nested = &s.rules[1];
        assert_eq!(nested.selectors.len(), 1);
        assert_eq!(nested.selectors[0].head.parts, vec![SimpleSelector::Class("parent".into())]);
        assert_eq!(nested.selectors[0].tail.len(), 1);
        assert_eq!(nested.selectors[0].tail[0].0, Combinator::Descendant);
        assert_eq!(
            nested.selectors[0].tail[0].1.parts,
            vec![SimpleSelector::Class("child".into())]
        );
        assert_eq!(nested.declarations[0].property, "color");
        assert_eq!(nested.declarations[0].value, "blue");
    }

    #[test]
    fn implicit_nesting_id_descendant() {
        // `div { #hero { color: red; } }` → `div #hero { color: red; }`
        let s = parse("div { #hero { color: red; } }");
        assert_eq!(s.rules.len(), 2);
        let nested = &s.rules[1];
        assert_eq!(nested.selectors[0].head.parts, vec![SimpleSelector::Type("div".into())]);
        assert_eq!(nested.selectors[0].tail[0].0, Combinator::Descendant);
        assert_eq!(
            nested.selectors[0].tail[0].1.parts,
            vec![SimpleSelector::Id("hero".into())]
        );
    }

    #[test]
    fn implicit_nesting_pseudo_class() {
        // `.btn { :hover { opacity: 0.8; } }` → `.btn :hover { opacity: 0.8; }`
        let s = parse(".btn { :hover { opacity: 0.8; } }");
        assert_eq!(s.rules.len(), 2);
        let nested = &s.rules[1];
        assert_eq!(nested.selectors[0].tail[0].0, Combinator::Descendant);
        // :hover is PseudoClass::Unsupported("hover") since not stateful-matched
        assert_eq!(nested.declarations[0].property, "opacity");
        assert_eq!(nested.declarations[0].value, "0.8");
    }

    #[test]
    fn implicit_nesting_universal() {
        // `div { * { box-sizing: border-box; } }` → `div * { box-sizing: border-box; }`
        let s = parse("div { * { box-sizing: border-box; } }");
        assert_eq!(s.rules.len(), 2);
        let nested = &s.rules[1];
        assert_eq!(nested.selectors[0].tail[0].0, Combinator::Descendant);
        assert_eq!(
            nested.selectors[0].tail[0].1.parts,
            vec![SimpleSelector::Universal]
        );
    }

    #[test]
    fn implicit_nesting_relative_child() {
        // `ul { > li { list-style: none; } }` → `ul > li { list-style: none; }`
        let s = parse("ul { > li { list-style: none; } }");
        assert_eq!(s.rules.len(), 2);
        let nested = &s.rules[1];
        assert_eq!(nested.selectors[0].tail[0].0, Combinator::Child);
        assert_eq!(
            nested.selectors[0].tail[0].1.parts,
            vec![SimpleSelector::Type("li".into())]
        );
        assert_eq!(nested.declarations[0].property, "list-style");
    }

    #[test]
    fn implicit_nesting_relative_next_sibling() {
        // `.a { + .b { color: red; } }` → `.a + .b { color: red; }`
        let s = parse(".a { + .b { color: red; } }");
        assert_eq!(s.rules.len(), 2);
        let nested = &s.rules[1];
        assert_eq!(nested.selectors[0].tail[0].0, Combinator::NextSibling);
    }

    #[test]
    fn implicit_nesting_relative_later_sibling() {
        // `.a { ~ .b { color: red; } }` → `.a ~ .b { color: red; }`
        let s = parse(".a { ~ .b { color: red; } }");
        assert_eq!(s.rules.len(), 2);
        let nested = &s.rules[1];
        assert_eq!(nested.selectors[0].tail[0].0, Combinator::LaterSibling);
    }

    #[test]
    fn implicit_nesting_with_declarations_mixed() {
        // `.card { color: red; .title { font-weight: bold; } padding: 8px; }`
        let s = parse(".card { color: red; .title { font-weight: bold; } padding: 8px; }");
        assert_eq!(s.rules.len(), 2);
        // Parent keeps both declarations
        assert_eq!(s.rules[0].declarations.len(), 2);
        assert_eq!(s.rules[0].declarations[0].property, "color");
        assert_eq!(s.rules[0].declarations[1].property, "padding");
        // Nested rule gets its declaration
        assert_eq!(s.rules[1].declarations[0].property, "font-weight");
    }

    #[test]
    fn implicit_nesting_deep_two_levels() {
        // `div { .a { .b { color: red; } } }` → 3 rules: div, div .a, div .a .b
        let s = parse("div { .a { .b { color: red; } } }");
        assert_eq!(s.rules.len(), 3);
        let deepest = &s.rules[2];
        assert_eq!(deepest.selectors[0].head.parts, vec![SimpleSelector::Type("div".into())]);
        assert_eq!(deepest.selectors[0].tail.len(), 2);
        assert_eq!(deepest.selectors[0].tail[0].0, Combinator::Descendant);
        assert_eq!(deepest.selectors[0].tail[1].0, Combinator::Descendant);
    }

    #[test]
    fn implicit_nesting_attribute_selector() {
        // `form { [required] { border-color: red; } }` → `form [required] { border-color: red; }`
        let s = parse("form { [required] { border-color: red; } }");
        assert_eq!(s.rules.len(), 2);
        let nested = &s.rules[1];
        assert_eq!(nested.selectors[0].tail[0].0, Combinator::Descendant);
        assert_eq!(nested.declarations[0].property, "border-color");
    }

    // ── CSS Nesting L1 §5: nested at-rules ─────────────────────────────────

    #[test]
    fn nested_at_media_basic() {
        // `.card { @media (min-width: 800px) { color: blue; } }`
        // → `@media (min-width: 800px) { .card { color: blue; } }` in media_rules
        let s = parse(".card { @media (min-width: 800px) { color: blue; } }");
        assert_eq!(s.rules.len(), 1); // parent rule (no decls)
        assert_eq!(s.media_rules.len(), 1);
        let mr = &s.media_rules[0];
        assert_eq!(mr.rules.len(), 1);
        assert_eq!(mr.rules[0].selectors, vec![one(SimpleSelector::Class("card".into()))]);
        assert_eq!(mr.rules[0].declarations[0].property, "color");
        assert_eq!(mr.rules[0].declarations[0].value, "blue");
    }

    #[test]
    fn nested_at_media_with_nested_rule() {
        // `.parent { @media (max-width: 600px) { .child { color: red; } } }`
        // → `@media ... { .parent .child { color: red; } }`
        let s = parse(".parent { @media (max-width: 600px) { .child { color: red; } } }");
        assert_eq!(s.media_rules.len(), 1);
        let mr = &s.media_rules[0];
        // .parent (empty decls rule from parent) is absent since decls empty; only the nested rule
        assert!(mr.rules.iter().any(|r| {
            r.selectors.iter().any(|sel| {
                sel.head.parts == vec![SimpleSelector::Class("parent".into())]
                    && sel.tail.len() == 1
                    && sel.tail[0].1.parts == vec![SimpleSelector::Class("child".into())]
            })
        }));
        let nested = mr.rules.iter().find(|r| r.selectors[0].tail.len() == 1).unwrap();
        assert_eq!(nested.declarations[0].property, "color");
    }

    #[test]
    fn nested_at_media_mixed_decls_and_rules() {
        // `.el { @media screen { color: red; .inner { opacity: 0.5; } } }`
        // → media_rules has: [.el { color: red }, .el .inner { opacity: 0.5 }]
        let s =
            parse(".el { @media screen { color: red; .inner { opacity: 0.5; } } }");
        assert_eq!(s.media_rules.len(), 1);
        let mr = &s.media_rules[0];
        assert_eq!(mr.rules.len(), 2);
        // First rule: .el { color: red }
        assert_eq!(mr.rules[0].selectors, vec![one(SimpleSelector::Class("el".into()))]);
        assert_eq!(mr.rules[0].declarations[0].property, "color");
        // Second rule: .el .inner { opacity: 0.5 }
        assert_eq!(mr.rules[1].declarations[0].property, "opacity");
    }

    #[test]
    fn nested_at_supports() {
        // `div { @supports (display: grid) { display: grid; } }`
        // → `@supports ... { div { display: grid; } }` in supports_rules
        let s = parse("div { @supports (display: grid) { display: grid; } }");
        assert_eq!(s.supports_rules.len(), 1);
        let sr = &s.supports_rules[0];
        assert_eq!(sr.rules.len(), 1);
        assert_eq!(sr.rules[0].selectors, vec![one(SimpleSelector::Type("div".into()))]);
        assert_eq!(sr.rules[0].declarations[0].property, "display");
    }

    #[test]
    fn nested_at_layer() {
        // `.btn { @layer base { color: red; } }`
        // → `@layer base { .btn { color: red; } }` in layers
        let s = parse(".btn { @layer base { color: red; } }");
        assert_eq!(s.layers.len(), 1);
        assert_eq!(s.layers[0].name, "base");
        assert_eq!(s.layers[0].rules.len(), 1);
        assert_eq!(s.layers[0].rules[0].declarations[0].property, "color");
    }

    #[test]
    fn nested_at_container() {
        // `.grid { @container sidebar (min-width: 300px) { gap: 1rem; } }`
        let s = parse(".grid { @container sidebar (min-width: 300px) { gap: 1rem; } }");
        assert_eq!(s.container_rules.len(), 1);
        let cr = &s.container_rules[0];
        assert_eq!(cr.rules.len(), 1);
        assert_eq!(cr.rules[0].declarations[0].property, "gap");
    }

    // ──────────────── :host pseudo-class (CSS Scoping L1 §6.1) ────────────

    #[test]
    fn host_pseudo_class_simple() {
        // `:host { color: red; }` — простой :host без аргументов
        let s = parse(":host { color: red; }");
        assert_eq!(s.rules.len(), 1);
        let sel = &s.rules[0].selectors[0];
        assert_eq!(sel.head.parts.len(), 1);
        match &sel.head.parts[0] {
            SimpleSelector::PseudoClass(PseudoClass::Host(None)) => {}
            _ => panic!("Expected Host(None), got {:?}", sel.head.parts[0]),
        }
        assert_eq!(s.rules[0].declarations[0].property, "color");
    }

    #[test]
    fn host_pseudo_class_with_selector_list() {
        // `:host(.foo) { display: block; }` — :host(selector-list)
        let s = parse(":host(.foo) { display: block; }");
        assert_eq!(s.rules.len(), 1);
        let sel = &s.rules[0].selectors[0];
        match &sel.head.parts[0] {
            SimpleSelector::PseudoClass(PseudoClass::Host(Some(list))) => {
                assert_eq!(list.len(), 1);
                assert_eq!(list[0].head.parts[0], SimpleSelector::Class("foo".into()));
            }
            _ => panic!("Expected Host(Some(...)), got {:?}", sel.head.parts[0]),
        }
    }

    #[test]
    fn host_pseudo_class_multiple_selectors_in_list() {
        // `:host(.primary, .secondary) { border: 1px solid; }` — multiple selectors
        let s = parse(":host(.primary, .secondary) { border: 1px solid; }");
        assert_eq!(s.rules.len(), 1);
        let sel = &s.rules[0].selectors[0];
        match &sel.head.parts[0] {
            SimpleSelector::PseudoClass(PseudoClass::Host(Some(list))) => {
                assert_eq!(list.len(), 2);
                assert_eq!(list[0].head.parts[0], SimpleSelector::Class("primary".into()));
                assert_eq!(list[1].head.parts[0], SimpleSelector::Class("secondary".into()));
            }
            _ => panic!("Expected Host(Some(...)), got {:?}", sel.head.parts[0]),
        }
    }

    #[test]
    fn host_pseudo_class_with_complex_selector() {
        // `:host(div.wrapper) { padding: 10px; }` — complex selector inside
        let s = parse(":host(div.wrapper) { padding: 10px; }");
        assert_eq!(s.rules.len(), 1);
        let sel = &s.rules[0].selectors[0];
        match &sel.head.parts[0] {
            SimpleSelector::PseudoClass(PseudoClass::Host(Some(list))) => {
                assert_eq!(list.len(), 1);
                assert_eq!(list[0].head.parts[0], SimpleSelector::Type("div".into()));
                assert_eq!(list[0].head.parts[1], SimpleSelector::Class("wrapper".into()));
            }
            _ => panic!("Expected Host(Some(...)), got {:?}", sel.head.parts[0]),
        }
    }

    // ────────────────── ::slotted pseudo-element (CSS Scoping L1 §6.2) ──

    #[test]
    fn slotted_pseudo_element_simple() {
        // `::slotted(.slot-content) { color: blue; }` — :slotted with selector
        let s = parse("::slotted(.slot-content) { color: blue; }");
        assert_eq!(s.rules.len(), 1);
        let sel = &s.rules[0].selectors[0];
        assert_eq!(sel.head.parts.len(), 1);
        match &sel.head.parts[0] {
            SimpleSelector::PseudoElement(PseudoElementKind::Slotted(Some(list))) => {
                assert_eq!(list.len(), 1);
                assert_eq!(list[0].head.parts[0], SimpleSelector::Class("slot-content".into()));
            }
            _ => panic!("Expected Slotted(Some(...)), got {:?}", sel.head.parts[0]),
        }
    }

    #[test]
    fn slotted_pseudo_element_multiple_selectors() {
        // `::slotted(.primary, .secondary) { margin: 5px; }` — multiple selectors
        let s = parse("::slotted(.primary, .secondary) { margin: 5px; }");
        assert_eq!(s.rules.len(), 1);
        let sel = &s.rules[0].selectors[0];
        match &sel.head.parts[0] {
            SimpleSelector::PseudoElement(PseudoElementKind::Slotted(Some(list))) => {
                assert_eq!(list.len(), 2);
                assert_eq!(list[0].head.parts[0], SimpleSelector::Class("primary".into()));
                assert_eq!(list[1].head.parts[0], SimpleSelector::Class("secondary".into()));
            }
            _ => panic!("Expected Slotted(Some(...)), got {:?}", sel.head.parts[0]),
        }
    }

    #[test]
    fn slotted_pseudo_element_with_type_selector() {
        // `::slotted(input[type="text"]) { border-color: green; }` — type selector with attribute
        let s = parse("::slotted(input[type=\"text\"]) { border-color: green; }");
        assert_eq!(s.rules.len(), 1);
        let sel = &s.rules[0].selectors[0];
        match &sel.head.parts[0] {
            SimpleSelector::PseudoElement(PseudoElementKind::Slotted(Some(list))) => {
                assert_eq!(list.len(), 1);
                assert_eq!(list[0].head.parts[0], SimpleSelector::Type("input".into()));
                assert!(list[0].head.parts.iter().any(|p| matches!(p, SimpleSelector::Attribute(_))));
            }
            _ => panic!("Expected Slotted(Some(...)), got {:?}", sel.head.parts[0]),
        }
    }

    // ────────────────── ::highlight pseudo-element (CSS Highlight API L1 §3) ──

    #[test]
    fn highlight_pseudo_element_simple() {
        // `::highlight(search) { color: red; background: yellow; }` — simple name
        let s = parse("::highlight(search) { color: red; background: yellow; }");
        assert_eq!(s.rules.len(), 1);
        let sel = &s.rules[0].selectors[0];
        assert_eq!(sel.head.parts.len(), 1);
        match &sel.head.parts[0] {
            SimpleSelector::PseudoElement(PseudoElementKind::Highlight(name)) => {
                assert_eq!(name, "search");
            }
            _ => panic!("Expected Highlight(\"search\"), got {:?}", sel.head.parts[0]),
        }
    }

    #[test]
    fn highlight_pseudo_element_custom_name() {
        // `::highlight(custom-highlight-name) { ... }` — hyphenated name
        let s = parse("::highlight(custom-highlight-name) { color: blue; }");
        assert_eq!(s.rules.len(), 1);
        let sel = &s.rules[0].selectors[0];
        match &sel.head.parts[0] {
            SimpleSelector::PseudoElement(PseudoElementKind::Highlight(name)) => {
                assert_eq!(name, "custom-highlight-name");
            }
            _ => panic!("Expected Highlight with name, got {:?}", sel.head.parts[0]),
        }
    }

    #[test]
    fn highlight_pseudo_element_with_combinator() {
        // `span::highlight(spelling) { color: red; }` — type selector + highlight
        let s = parse("span::highlight(spelling) { color: red; }");
        assert_eq!(s.rules.len(), 1);
        let sel = &s.rules[0].selectors[0];
        assert_eq!(sel.head.parts.len(), 2);
        assert_eq!(sel.head.parts[0], SimpleSelector::Type("span".into()));
        match &sel.head.parts[1] {
            SimpleSelector::PseudoElement(PseudoElementKind::Highlight(name)) => {
                assert_eq!(name, "spelling");
            }
            _ => panic!("Expected Highlight pseudo-element, got {:?}", sel.head.parts[1]),
        }
    }

    // ── Customizable Select pseudo-elements (HTML/CSS «base-select») ─────────

    #[test]
    fn picker_select_pseudo_element() {
        // `::picker(select) { ... }` — functional picker pseudo-element.
        let s = parse("select::picker(select) { background: white; }");
        assert_eq!(s.rules.len(), 1);
        let sel = &s.rules[0].selectors[0];
        assert_eq!(sel.head.parts.len(), 2);
        assert_eq!(sel.head.parts[0], SimpleSelector::Type("select".into()));
        match &sel.head.parts[1] {
            SimpleSelector::PseudoElement(PseudoElementKind::Picker(arg)) => {
                assert_eq!(arg, "select");
            }
            _ => panic!("Expected Picker(\"select\"), got {:?}", sel.head.parts[1]),
        }
    }

    #[test]
    fn checkmark_and_picker_icon_pseudo_elements() {
        // Simple `::checkmark` and `::picker-icon` pseudo-elements.
        let s = parse("option::checkmark { color: green; } select::picker-icon { color: blue; }");
        assert_eq!(s.rules.len(), 2);
        match &s.rules[0].selectors[0].head.parts[1] {
            SimpleSelector::PseudoElement(PseudoElementKind::Checkmark) => {}
            other => panic!("Expected Checkmark, got {other:?}"),
        }
        match &s.rules[1].selectors[0].head.parts[1] {
            SimpleSelector::PseudoElement(PseudoElementKind::PickerIcon) => {}
            other => panic!("Expected PickerIcon, got {other:?}"),
        }
    }

    // ── @font-palette-values tests ──────────────────────────────────────────

    #[test]
    fn font_palette_values_basic() {
        let s = parse(r#"@font-palette-values --warm { font-family: "Bungee Spore"; base-palette: 0; }"#);
        assert_eq!(s.font_palette_values.len(), 1);
        let fp = &s.font_palette_values[0];
        assert_eq!(fp.name, "--warm");
        assert_eq!(fp.font_family.as_deref(), Some("Bungee Spore"));
        assert_eq!(fp.base_palette, Some(0));
        assert!(fp.override_colors.is_empty());
    }

    #[test]
    fn font_palette_values_override_colors() {
        let s = parse("@font-palette-values --cool { override-colors: 0 #ff0000, 1 #00ff00; }");
        let fp = &s.font_palette_values[0];
        assert_eq!(fp.override_colors.len(), 2);
        assert_eq!(fp.override_colors[0], (0, "#ff0000".to_string()));
        assert_eq!(fp.override_colors[1], (1, "#00ff00".to_string()));
    }

    #[test]
    fn font_palette_values_multiple_rules() {
        let s = parse(
            "@font-palette-values --a { base-palette: 1; } @font-palette-values --b { base-palette: 2; }",
        );
        assert_eq!(s.font_palette_values.len(), 2);
        assert_eq!(s.font_palette_values[0].name, "--a");
        assert_eq!(s.font_palette_values[1].name, "--b");
    }

    #[test]
    fn font_palette_values_no_double_dash_ignored() {
        // Prelude without '--' is invalid per CSS Fonts L4 §13 — treated as unknown.
        let s = parse("@font-palette-values myname { base-palette: 0; }");
        assert!(s.font_palette_values.is_empty());
    }

    #[test]
    fn font_palette_values_base_palette_none_when_absent() {
        let s = parse("@font-palette-values --x { font-family: F; }");
        assert_eq!(s.font_palette_values[0].base_palette, None);
    }

    #[test]
    fn font_palette_values_coexists_with_other_rules() {
        let s = parse(
            r#"div { color: red; } @font-palette-values --p { base-palette: 3; } p { margin: 0; }"#,
        );
        assert_eq!(s.rules.len(), 2);
        assert_eq!(s.font_palette_values.len(), 1);
        assert_eq!(s.font_palette_values[0].base_palette, Some(3));
    }

    // ── @color-profile tests ────────────────────────────────────────────────

    #[test]
    fn color_profile_basic() {
        let s = parse(r#"@color-profile --swop5c { src: url("swop5c.icc"); rendering-intent: relative-colorimetric; }"#);
        assert_eq!(s.color_profiles.len(), 1);
        let cp = &s.color_profiles[0];
        assert_eq!(cp.name, "--swop5c");
        assert_eq!(cp.src.as_deref(), Some("swop5c.icc"));
        assert_eq!(cp.rendering_intent.as_deref(), Some("relative-colorimetric"));
    }

    #[test]
    fn color_profile_src_only() {
        let s = parse(r#"@color-profile --display-p3 { src: url("display-p3.icc"); }"#);
        let cp = &s.color_profiles[0];
        assert_eq!(cp.src.as_deref(), Some("display-p3.icc"));
        assert_eq!(cp.rendering_intent, None);
    }

    #[test]
    fn color_profile_multiple_rules() {
        let s = parse(
            r#"@color-profile --a { src: url("a.icc"); } @color-profile --b { src: url("b.icc"); }"#,
        );
        assert_eq!(s.color_profiles.len(), 2);
        assert_eq!(s.color_profiles[0].name, "--a");
        assert_eq!(s.color_profiles[1].name, "--b");
    }

    #[test]
    fn color_profile_no_double_dash_ignored() {
        // Prelude without '--' is invalid per CSS Color L5 §4 — treated as unknown.
        let s = parse(r#"@color-profile myname { src: url("a.icc"); }"#);
        assert!(s.color_profiles.is_empty());
    }

    #[test]
    fn color_profile_coexists_with_other_rules() {
        let s = parse(
            r#"div { color: red; } @color-profile --p { src: url("p.icc"); } p { margin: 0; }"#,
        );
        assert_eq!(s.rules.len(), 2);
        assert_eq!(s.color_profiles.len(), 1);
        assert_eq!(s.color_profiles[0].name, "--p");
    }

    #[test]
    fn color_profile_data_is_attached_by_load_and_carried_over() {
        use std::sync::Arc;
        let css = r#"@color-profile --p { src: url("p.icc"); } @color-profile --q { }"#;
        let mut s = parse(css);
        assert!(s.color_profiles.iter().all(|c| c.data.is_none()));
        let before = s.revision();
        let mut asked = Vec::new();
        s.load_color_profiles(|src| {
            asked.push(src.to_owned());
            Some(Arc::new(vec![1, 2, 3]))
        });
        // `--q` has no `src` → never fetched, stays unloaded.
        assert_eq!(asked, ["p.icc"]);
        assert_eq!(s.color_profiles[0].data.as_deref(), Some(&vec![1, 2, 3]));
        assert!(s.color_profiles[1].data.is_none());
        assert_ne!(before, s.revision(), "attaching bytes changes the sheet");

        // A rebuilt sheet from the same CSS inherits the bytes without a fetch.
        let mut rebuilt = parse(css);
        rebuilt.carry_color_profile_data(&s);
        assert_eq!(rebuilt.color_profiles[0].data.as_deref(), Some(&vec![1, 2, 3]));
        // …but a rule whose `src` changed does not.
        let mut changed = parse(r#"@color-profile --p { src: url("other.icc"); }"#);
        changed.carry_color_profile_data(&s);
        assert!(changed.color_profiles[0].data.is_none());
    }

    // ── @function tests ─────────────────────────────────────────────────────

    /// Top-level declarations of an `@function` body (conditional groups skipped).
    fn fn_decls(f: &FunctionRule) -> Vec<&Declaration> {
        f.body.iter().filter_map(|i| if let FunctionBodyItem::Decl(d) = i { Some(d) } else { None }).collect()
    }

    #[test]
    fn function_typed_parameters_and_returns() {
        let s = parse(
            "@function --f(--a <length>: 3px, --b type(<length> | auto), --c) returns type(<number>) { result: 1; }",
        );
        let f = &s.function_rules[0];
        assert_eq!(f.parameters[0].name, "--a");
        assert_eq!(f.parameters[0].syntax.as_deref(), Some("<length>"));
        assert_eq!(f.parameters[0].default.as_deref(), Some("3px"));
        assert_eq!(f.parameters[1].syntax.as_deref(), Some("<length> | auto"));
        assert_eq!(f.parameters[2].syntax, None);
        assert_eq!(f.returns_syntax(), Some("<number>"));
    }

    #[test]
    fn function_body_keeps_conditional_groups_in_order() {
        let s = parse("@function --f() { result: 1px; @media all { result: 5px; } @supports (width: 1px) { --x: 2; } }");
        let f = &s.function_rules[0];
        assert_eq!(f.body.len(), 3);
        assert!(matches!(&f.body[1], FunctionBodyItem::Conditional { condition: LayerCondition::Media(_), items } if items.len() == 1));
        assert!(matches!(&f.body[2], FunctionBodyItem::Conditional { condition: LayerCondition::Supports(_), .. }));
    }

    #[test]
    fn function_basic_single_param() {
        let s = parse("@function --double(--x) { result: calc(var(--x) * 2); }");
        assert_eq!(s.function_rules.len(), 1);
        let f = &s.function_rules[0];
        assert_eq!(f.name, "--double");
        assert_eq!(f.parameters.len(), 1);
        assert_eq!(f.parameters[0].name, "--x");
        assert_eq!(f.parameters[0].default, None);
        assert_eq!(fn_decls(f).len(), 1);
        assert_eq!(fn_decls(f)[0].property, "result");
        assert_eq!(fn_decls(f)[0].value, "calc(var(--x) * 2)");
    }

    #[test]
    fn function_multiple_params_with_default() {
        let s = parse("@function --pad(--a, --b: 10px) { result: var(--a); }");
        let f = &s.function_rules[0];
        assert_eq!(f.parameters.len(), 2);
        assert_eq!(f.parameters[0].name, "--a");
        assert_eq!(f.parameters[0].default, None);
        assert_eq!(f.parameters[1].name, "--b");
        assert_eq!(f.parameters[1].default.as_deref(), Some("10px"));
    }

    #[test]
    fn function_zero_params() {
        let s = parse("@function --pi() { result: 3.14159; }");
        let f = &s.function_rules[0];
        assert_eq!(f.name, "--pi");
        assert!(f.parameters.is_empty());
    }

    #[test]
    fn function_returns_type_stored_raw() {
        let s = parse("@function --double(--x) returns <length> { result: calc(var(--x) * 2); }");
        let f = &s.function_rules[0];
        assert_eq!(f.returns.as_deref(), Some("<length>"));
    }

    #[test]
    fn function_local_declarations_and_result_order_preserved() {
        let s = parse(
            "@function --clamped(--min, --val, --max) { \
                 --c: clamp(var(--min), var(--val), var(--max)); \
                 result: var(--c); \
             }",
        );
        let f = &s.function_rules[0];
        assert_eq!(fn_decls(f).len(), 2);
        assert_eq!(fn_decls(f)[0].property, "--c");
        assert_eq!(fn_decls(f)[1].property, "result");
    }

    #[test]
    fn function_name_without_double_dash_ignored() {
        // Prelude must be a dashed-ident (function-token grammar); a bare
        // ident is not a valid `@function` name per CSS Functions & Mixins L1.
        let s = parse("@function double(--x) { result: var(--x); }");
        assert!(s.function_rules.is_empty());
    }

    #[test]
    fn function_multiple_rules_and_coexists_with_other_at_rules() {
        let s = parse(
            r#"@function --a() { result: 1px; } div { color: red; } @function --b() { result: 2px; }"#,
        );
        assert_eq!(s.function_rules.len(), 2);
        assert_eq!(s.function_rules[0].name, "--a");
        assert_eq!(s.function_rules[1].name, "--b");
        assert_eq!(s.rules.len(), 1);
    }

    // ── BUG-519: unsupported nested at-rule / semicolon-in-parens must not
    // corrupt parsing of a `@function`/`@mixin` body ───────────────────────

    #[test]
    fn function_body_keeps_result_after_unsupported_nested_at_rule() {
        // `@supports`/`@media`/`@container` conditional group rules nested
        // inside a `@function` body (not implemented — docs/state/CSS-SPECS.md T3) have
        // no dedicated grammar in `parse_declaration_block`, so the parser
        // falls back to `recover_to_decl_boundary`. Before the fix, that
        // recovery wasn't brace-depth-aware: it stopped at the nested
        // block's own first `;` and then mistook the nested block's own `}`
        // for the end of the whole `@function` body, silently dropping
        // `result:` (and every top-level rule after it, in a real
        // stylesheet).
        let s = parse(
            "@function --f() { \
                 @supports (width: 100px) { --unused: 1; } \
                 result: 5px; \
             } \
             div { color: red; }",
        );
        assert_eq!(s.function_rules.len(), 1);
        let f = &s.function_rules[0];
        assert_eq!(fn_decls(f).len(), 1, "the nested at-rule must be skipped, not kept, as a declaration");
        assert_eq!(fn_decls(f)[0].property, "result");
        assert_eq!(fn_decls(f)[0].value, "5px");
        assert_eq!(s.rules.len(), 1, "the sibling rule after @function must still parse");
    }

    #[test]
    fn function_body_recovers_after_deeply_nested_unsupported_at_rule() {
        let s = parse(
            "@function --f() { \
                 @media (width > 0px) { @supports (color: red) { --x: 1; } } \
                 result: PASS; \
             }",
        );
        let f = &s.function_rules[0];
        assert_eq!(fn_decls(f).len(), 1);
        assert_eq!(fn_decls(f)[0].property, "result");
        assert_eq!(fn_decls(f)[0].value, "PASS");
    }

    #[test]
    fn declaration_value_semicolon_inside_parens_is_not_truncated() {
        // CSS Values L5's `if()` uses `;` *inside* its own parens to
        // separate branches — CSS Syntax L3 §5.4.4 only ends a value at a
        // top-level `;`/`}`, so this must not be mistaken for the
        // declaration's own terminator.
        let s = parse(".box { --x: if(style(--y: 1px): PASS; else: FAIL;); width: 7px; }");
        assert_eq!(s.rules.len(), 1);
        let decls = &s.rules[0].declarations;
        assert_eq!(decls.len(), 2, "the if() value must not split into two declarations");
        assert_eq!(decls[0].property, "--x");
        assert_eq!(decls[0].value, "if(style(--y: 1px): PASS; else: FAIL;)");
        assert_eq!(decls[1].property, "width");
        assert_eq!(decls[1].value, "7px");
    }

    // ── @mixin / @apply / @contents tests (BUG-518) ─────────────────────────

    #[test]
    fn mixin_basic_single_param() {
        let s = parse("@mixin --pad(--n) { @result { margin-left: var(--n); } }");
        assert_eq!(s.mixin_rules.len(), 1);
        let m = &s.mixin_rules[0];
        assert_eq!(m.name, "--pad");
        assert_eq!(m.parameters.len(), 1);
        assert_eq!(m.parameters[0].name, "--n");
        assert_eq!(m.parameters[0].default, None);
        assert_eq!(m.parameters[0].type_syntax, None);
        let result = m.result.as_ref().expect("mixin should have @result");
        assert_eq!(result.len(), 1);
        assert_eq!(result[0], MixinResultItem::Decl(Declaration {
            flags: crate::parser::decl_content_flags("var(--n)"),
            property: "margin-left".to_string(),
            value: "var(--n)".to_string(),
            important: false,
        }));
    }

    #[test]
    fn mixin_multiple_params_with_default() {
        let s = parse("@mixin --m(--a, --b: 10px) { @result { width: var(--a); } }");
        let m = &s.mixin_rules[0];
        assert_eq!(m.parameters.len(), 2);
        assert_eq!(m.parameters[0].name, "--a");
        assert_eq!(m.parameters[0].default, None);
        assert_eq!(m.parameters[1].name, "--b");
        assert_eq!(m.parameters[1].default.as_deref(), Some("10px"));
    }

    #[test]
    fn mixin_zero_params() {
        let s = parse("@mixin --center() { @result { display: flex; } }");
        let m = &s.mixin_rules[0];
        assert_eq!(m.name, "--center");
        assert!(m.parameters.is_empty());
    }

    #[test]
    fn mixin_type_syntax_stored_raw() {
        let s = parse("@mixin --m(--len type(<length>): 1em) { @result { width: var(--len); } }");
        let m = &s.mixin_rules[0];
        assert_eq!(m.parameters[0].name, "--len");
        assert_eq!(m.parameters[0].type_syntax.as_deref(), Some("<length>"));
        assert_eq!(m.parameters[0].default.as_deref(), Some("1em"));
    }

    #[test]
    fn mixin_locals_collected_before_and_after_result() {
        // CSS Mixins L1 (`mixin-locals.html` "Locals after @result are
        // seen"): a `--x:` local declared AFTER `@result` in source order
        // is still visible when `@result` is evaluated — the parser must
        // collect both.
        let s = parse(
            "@mixin --m() { \
                 --before: red; \
                 @result { color: var(--after); } \
                 --after: green; \
             }",
        );
        let m = &s.mixin_rules[0];
        assert_eq!(m.locals.len(), 2);
        let names: Vec<&str> = m
            .locals
            .iter()
            .map(|l| match l {
                FunctionBodyItem::Decl(d) => d.property.as_str(),
                FunctionBodyItem::Conditional { .. } => "<group>",
            })
            .collect();
        assert_eq!(names, ["--before", "--after"]);
    }

    #[test]
    fn mixin_conditional_groups_wrap_locals_and_result() {
        // `mixin-conditionals.html`: `@media`/`@supports` around locals and
        // around `@result`, plus `@media` inside `@result` (BUG-1508).
        let s = parse(
            "@mixin --m() { --a: 1; @media all { --b: 2; @result { color: red; } }              @result { @media all { color: green; } } }",
        );
        let m = &s.mixin_rules[0];
        assert!(matches!(m.locals[0], FunctionBodyItem::Decl(_)));
        let FunctionBodyItem::Conditional { items, .. } = &m.locals[1] else { panic!("{:?}", m.locals) };
        assert_eq!(items.len(), 1);
        let result = m.result.as_ref().unwrap();
        assert_eq!(result.len(), 2);
        assert!(matches!(&result[0], MixinResultItem::Conditional { items, .. } if items.len() == 1));
        let MixinResultItem::Conditional { prelude, .. } = &result[1] else { panic!("{result:?}") };
        assert_eq!(prelude, "@media all");
    }

    #[test]
    fn mixin_with_invalid_parameter_list_is_dropped() {
        // `mixin-parameters.html` "Mixins with invalid parameter lists are ignored".
        let s = parse(
            "@mixin --m(junk-in-parameter-list) { @result { color: red; } }              @mixin --n(--a, ) { @result { color: red; } }              @mixin --ok() { @result { color: green; } }",
        );
        assert_eq!(s.mixin_rules.len(), 1);
        assert_eq!(s.mixin_rules[0].name, "--ok");
    }

    #[test]
    fn mixin_non_custom_declaration_at_top_level_is_discarded() {
        let s = parse("@mixin --m() { font-size: 200px; @result { color: red; } }");
        let m = &s.mixin_rules[0];
        assert!(m.locals.is_empty());
    }

    #[test]
    fn mixin_no_result_block_is_none() {
        let s = parse("@mixin --empty() {}");
        let m = &s.mixin_rules[0];
        assert_eq!(m.result, None);
    }

    #[test]
    fn mixin_name_without_double_dash_ignored() {
        let s = parse("@mixin center() { @result { display: flex; } }");
        assert!(s.mixin_rules.is_empty());
    }

    #[test]
    fn mixin_missing_argument_list_ignored() {
        // No `(...)` at all after the name — invalid per the same
        // function-token grammar `@function` enforces (confirmed against
        // the vendored `mixin-basic.html`'s `--missing-argument-list` case).
        let s = parse("@mixin --m { @result { color: red; } }");
        assert!(s.mixin_rules.is_empty());
    }

    #[test]
    fn mixin_multiple_rules_last_registration_available_for_lookup() {
        // CSS Mixins L1 (`mixin-basic.html`): a later `@mixin` of the same
        // name is the one `@apply` should resolve to — the parser itself
        // just needs to keep BOTH (cascade-time lookup picks the last).
        let s = parse(
            r#"@mixin --m() { @result { color: red; } } @mixin --m() { @result { color: green; } }"#,
        );
        assert_eq!(s.mixin_rules.len(), 2);
        assert_eq!(s.mixin_rules[1].name, "--m");
    }

    #[test]
    fn mixin_top_level_has_no_layer() {
        let s = parse("@mixin --m() { @result { color: red; } }");
        assert_eq!(s.mixin_rules[0].layer, None);
    }

    #[test]
    fn mixin_inside_named_layer_block_stamped_with_layer_name() {
        // BUG-518 срез 3 (`mixin-layers.html`): a `@mixin` declared directly
        // inside `@layer one { ... }` must carry that layer's name, so
        // `@apply` name resolution can rank it against same-named mixins in
        // other layers.
        let s = parse("@layer one { @mixin --m() { @result { color: red; } } }");
        assert_eq!(s.mixin_rules[0].layer, Some("one".to_string()));
    }

    #[test]
    fn mixin_inside_anonymous_layer_block_stamped_with_synthesized_name() {
        let s = parse("@layer { @mixin --m() { @result { color: red; } } }");
        assert_eq!(s.mixin_rules[0].layer, Some("__anon_1__".to_string()));
    }

    #[test]
    fn mixin_layer_priority_unlayered_beats_every_layer() {
        // CSS Cascade L5 §6.4.5: unlayered has the highest priority.
        let s = parse(
            "@layer one, two; \
             @mixin --m() { @result { color: red; } }",
        );
        assert_eq!(s.mixin_rules[0].layer_priority(&s.layer_order), 2);
    }

    #[test]
    fn mixin_layer_priority_later_named_layer_beats_earlier() {
        let s = parse(
            "@layer one, two; \
             @layer two { @mixin --a() { @result { color: red; } } } \
             @layer one { @mixin --b() { @result { color: red; } } }",
        );
        let a = s.mixin_rules.iter().find(|m| m.name == "--a").unwrap();
        let b = s.mixin_rules.iter().find(|m| m.name == "--b").unwrap();
        assert!(a.layer_priority(&s.layer_order) > b.layer_priority(&s.layer_order));
    }

    #[test]
    fn mixin_contents_with_fallback_parsed() {
        let s = parse("@mixin --m() { @result { @contents { color: blue; } } }");
        let m = &s.mixin_rules[0];
        let result = m.result.as_ref().unwrap();
        assert_eq!(result.len(), 1);
        let MixinResultItem::Contents { fallback } = &result[0] else {
            panic!("expected Contents item, got {:?}", result[0]);
        };
        assert_eq!(fallback.len(), 1);
        assert_eq!(fallback[0].property, "color");
        assert_eq!(fallback[0].value, "blue");
    }

    #[test]
    fn mixin_contents_without_fallback_parsed() {
        let s = parse("@mixin --m() { @result { @contents; color: green; } }");
        let m = &s.mixin_rules[0];
        let result = m.result.as_ref().unwrap();
        assert_eq!(result.len(), 2);
        assert_eq!(result[0], MixinResultItem::Contents { fallback: Vec::new() });
        assert_eq!(result[1], MixinResultItem::Decl(Declaration {
            flags: crate::parser::decl_content_flags("green"),
            property: "color".to_string(),
            value: "green".to_string(),
            important: false,
        }));
    }

    #[test]
    fn mixin_nested_apply_inside_result_parsed() {
        let s = parse("@mixin --m(--v) { @result { @apply --inner(var(--v)); } }");
        let m = &s.mixin_rules[0];
        let result = m.result.as_ref().unwrap();
        assert_eq!(result.len(), 1);
        let MixinResultItem::Apply(apply) = &result[0] else {
            panic!("expected Apply item, got {:?}", result[0]);
        };
        assert_eq!(apply.name, "--inner");
        assert_eq!(apply.args, vec!["var(--v)".to_string()]);
    }

    #[test]
    fn apply_marker_declaration_at_correct_source_position() {
        // `@apply` inside a plain style rule must not be routed through
        // `at_rules`/`parse_nested_at_rule` like `@media` — it stays a
        // marker `Declaration` at its exact position among siblings, so
        // cascade-time expansion preserves normal source-order precedence.
        let s = parse(".box { color: red; @apply --m(1px); width: 2px; }");
        assert_eq!(s.rules.len(), 1);
        let decls = &s.rules[0].declarations;
        assert_eq!(decls.len(), 3);
        assert_eq!(decls[0].property, "color");
        assert_eq!(decls[1].property, MIXIN_APPLY_MARKER);
        let apply = parse_apply_call(&decls[1].value).expect("marker value should re-parse");
        assert_eq!(apply.name, "--m");
        assert_eq!(apply.args, vec!["1px".to_string()]);
        assert_eq!(decls[2].property, "width");
    }

    #[test]
    fn apply_call_parses_name_args_and_block() {
        let apply = parse_apply_call("--m(1px, 2px) { color: green; }").unwrap();
        assert_eq!(apply.name, "--m");
        assert_eq!(apply.args, vec!["1px".to_string(), "2px".to_string()]);
        let block = apply.block.unwrap();
        assert_eq!(block.len(), 1);
        assert_eq!(block[0].property, "color");
        assert_eq!(block[0].value, "green");
    }

    #[test]
    fn apply_call_bare_no_parens_has_empty_args_and_no_block() {
        let apply = parse_apply_call("--m").unwrap();
        assert_eq!(apply.name, "--m");
        assert!(apply.args.is_empty());
        assert_eq!(apply.block, None);
    }

    #[test]
    fn apply_call_explicit_empty_parens_has_empty_args() {
        let apply = parse_apply_call("--m()").unwrap();
        assert_eq!(apply.name, "--m");
        assert!(apply.args.is_empty());
    }

    #[test]
    fn apply_call_brace_wrapped_argument_is_stripped() {
        let apply = parse_apply_call("--m({green})").unwrap();
        assert_eq!(apply.args, vec!["green".to_string()]);
    }

    // ── @result nested style rules (BUG-518 срез 2) ─────────────────────────

    #[test]
    fn mixin_result_nested_rule_parsed_with_relative_selector_and_body() {
        let s = parse("@mixin --m() { @result { &.a { color: blue; } } }");
        let m = &s.mixin_rules[0];
        let result = m.result.as_ref().unwrap();
        assert_eq!(result.len(), 1);
        let MixinResultItem::NestedRule { combinator, selectors, body } = &result[0] else {
            panic!("expected NestedRule item, got {:?}", result[0]);
        };
        // Compound join (`&.a`, no whitespace/combinator after `&`).
        assert_eq!(*combinator, None);
        assert_eq!(selectors.len(), 1);
        assert_eq!(selectors[0].head.parts, vec![SimpleSelector::Class("a".into())]);
        assert!(selectors[0].tail.is_empty());
        assert_eq!(body.len(), 1);
        assert_eq!(
            body[0],
            MixinResultItem::Decl(Declaration {
                flags: crate::parser::decl_content_flags("blue"),
            property: "color".to_string(),
            value: "blue".to_string(),
                important: false,
            })
        );
    }

    #[test]
    fn mixin_result_implicit_descendant_nested_rule_combinator_is_descendant() {
        // `.cls { ... }` with no leading `&` — CSS Nesting L1 §4 implicit
        // descendant, same as inside an ordinary style rule.
        let s = parse("@mixin --m() { @result { .cls { color: green; } } }");
        let m = &s.mixin_rules[0];
        let result = m.result.as_ref().unwrap();
        let MixinResultItem::NestedRule { combinator, selectors, .. } = &result[0] else {
            panic!("expected NestedRule item, got {:?}", result[0]);
        };
        assert_eq!(*combinator, Some(Combinator::Descendant));
        assert_eq!(selectors[0].head.parts, vec![SimpleSelector::Class("cls".into())]);
    }

    #[test]
    fn mixin_result_bare_amp_nested_rule_has_empty_selectors() {
        let s = parse("@mixin --m() { @result { & { color: teal; } } }");
        let m = &s.mixin_rules[0];
        let result = m.result.as_ref().unwrap();
        let MixinResultItem::NestedRule { selectors, .. } = &result[0] else {
            panic!("expected NestedRule item, got {:?}", result[0]);
        };
        assert!(selectors.is_empty());
    }

    #[test]
    fn mixin_result_nested_rule_can_contain_contents() {
        // `contents-rule.html`'s `&.a { @contents { color: blue; } }` shape.
        let s = parse("@mixin --m() { @result { &.a { @contents { color: blue; } } } }");
        let m = &s.mixin_rules[0];
        let result = m.result.as_ref().unwrap();
        let MixinResultItem::NestedRule { body, .. } = &result[0] else {
            panic!("expected NestedRule item, got {:?}", result[0]);
        };
        assert_eq!(body.len(), 1);
        let MixinResultItem::Contents { fallback } = &body[0] else {
            panic!("expected Contents item inside nested rule, got {:?}", body[0]);
        };
        assert_eq!(fallback[0].property, "color");
        assert_eq!(fallback[0].value, "blue");
    }

    // ── @result nested style rules — stylesheet-level materialization ───────

    #[test]
    fn mixin_result_nested_rule_implicit_descendant_materializes_new_top_level_rule() {
        // `mixin-basic.html`: `div { @apply --m1; }` where `--m1`'s
        // `@result` is `.cls { color: green; }` (implicit descendant) must
        // produce a SECOND top-level rule `div .cls { color: green; }` —
        // the flat per-element `@apply` splice never sees a `NestedRule`
        // item at all (`substitute.rs`'s `expand_mixin_result_items` skips
        // it), only this stylesheet-level pass does.
        let s = parse(
            "@mixin --m1() { @result { .cls { color: green; } } } \
             div { @apply --m1; }",
        );
        assert_eq!(s.rules.len(), 2);
        assert_eq!(s.rules[0].selectors, vec![one(SimpleSelector::Type("div".into()))]);
        assert_eq!(s.rules[0].declarations.len(), 1);
        assert_eq!(s.rules[0].declarations[0].property, MIXIN_APPLY_MARKER);
        let nested = &s.rules[1];
        assert_eq!(
            nested.selectors,
            vec![two(
                SimpleSelector::Type("div".into()),
                Combinator::Descendant,
                SimpleSelector::Class("cls".into())
            )]
        );
        assert_eq!(nested.declarations.len(), 1);
        assert_eq!(nested.declarations[0].property, "color");
        assert_eq!(nested.declarations[0].value, "green");
    }

    #[test]
    fn mixin_result_nested_rule_compound_join_uses_apply_block_over_fallback() {
        // `contents-rule.html` "Block in @apply overrides fallback": `.b {
        // @apply --m3 { color: green; } }` where `--m3`'s `@result` is
        // `&.a { @contents { color: blue; } }` (compound join) must produce
        // `.b.a { color: green; }` — the call site's own `@apply` block
        // wins over the mixin's `@contents` fallback.
        let s = parse(
            "@mixin --m3() { @result { &.a { @contents { color: blue; } } } } \
             .b { @apply --m3 { color: green; } }",
        );
        assert_eq!(s.rules.len(), 2);
        let nested = &s.rules[1];
        assert_eq!(
            nested.selectors,
            vec![ComplexSelector {
                head: CompoundSelector {
                    parts: vec![SimpleSelector::Class("b".into()), SimpleSelector::Class("a".into())],
                },
                tail: Vec::new(),
            }]
        );
        assert_eq!(nested.declarations.len(), 1);
        assert_eq!(nested.declarations[0].property, "color");
        assert_eq!(nested.declarations[0].value, "green");
    }

    #[test]
    fn mixin_result_nested_rule_uses_contents_fallback_when_apply_has_no_block() {
        // `contents-rule.html` "Fallback is used if @apply has no block":
        // `.d { @apply --m4; }` (no block at all) where `--m4`'s `@result`
        // is `&.c { @contents { color: green; } }` must fall back to the
        // mixin's own `@contents` block.
        let s = parse(
            "@mixin --m4() { @result { &.c { @contents { color: green; } } } } \
             .d { @apply --m4; }",
        );
        assert_eq!(s.rules.len(), 2);
        let nested = &s.rules[1];
        assert_eq!(
            nested.selectors,
            vec![ComplexSelector {
                head: CompoundSelector {
                    parts: vec![SimpleSelector::Class("d".into()), SimpleSelector::Class("c".into())],
                },
                tail: Vec::new(),
            }]
        );
        assert_eq!(nested.declarations[0].property, "color");
        assert_eq!(nested.declarations[0].value, "green");
    }

    #[test]
    fn mixin_result_bare_amp_nested_rule_reuses_call_site_selector() {
        // Bare `& { ... }` inside `@result` has no selectors of its own —
        // the materialized rule's selector must be exactly the call
        // site's own, not an accidental empty/duplicated selector list.
        let s = parse(
            "@mixin --m() { @result { & { color: teal; } } } \
             .e { @apply --m; }",
        );
        assert_eq!(s.rules.len(), 2);
        assert_eq!(s.rules[1].selectors, vec![one(SimpleSelector::Class("e".into()))]);
        assert_eq!(s.rules[1].declarations[0].property, "color");
        assert_eq!(s.rules[1].declarations[0].value, "teal");
    }

    #[test]
    fn mixin_result_nested_rule_unknown_mixin_produces_nothing_extra() {
        let s = parse(".x { @apply --does-not-exist; }");
        assert_eq!(s.rules.len(), 1);
    }

    #[test]
    fn mixin_result_nested_rule_no_mixins_in_sheet_is_a_no_op() {
        // `expand_mixin_nested_rules` bails out immediately when
        // `mixin_rules` is empty — a page with no `@mixin` at all pays
        // nothing extra.
        let s = parse("div { color: red; }");
        assert_eq!(s.rules.len(), 1);
    }

    #[test]
    fn mixin_result_nested_rule_resolves_stronger_layer_among_same_name() {
        // BUG-518 срез 3: the stylesheet-level nested-rule materialization
        // pass (`collect_mixin_nested_rules`) must apply the same
        // layer-priority ranking as the flat per-element `@apply` path —
        // layer `two` (declared later in `@layer one, two;`) wins over `one`
        // even though `one`'s `--m` is declared later in source.
        let s = parse(
            "@layer one, two; \
             @layer one { @mixin --m() { @result { &.a { color: red; } } } } \
             @layer two { @mixin --m() { @result { &.a { color: green; } } } } \
             div { @apply --m; }",
        );
        assert_eq!(s.rules.len(), 2);
        let nested = &s.rules[1];
        assert_eq!(nested.declarations[0].property, "color");
        assert_eq!(nested.declarations[0].value, "green");
    }

    // ── CSS Mixins CSSOM serialization (BUG-518 срез 6) ──────────────────────
    // Transcribes `mixin-cssom.tentative.html`'s five non-`insertRule`
    // subtests (1-4, 6) verbatim against `Rule::css_text`/`MixinRule::
    // css_text`. Subtest 5 (`@apply` illegal at top level — needs
    // `CSSStyleSheet.insertRule` on an *owned* sheet, which today only
    // exists on a constructed one, BUG-897/CSSOM-5) stays out of scope.

    #[test]
    fn mixin_css_text_serializes_result_with_nested_bare_amp_rule() {
        // "serialization of @mixin"
        let s = parse("@mixin --m1() { @result { color: green; & { --foo: bar; } } }");
        assert_eq!(s.mixin_rules.len(), 1);
        assert_eq!(
            s.mixin_rules[0].css_text(),
            "@mixin --m1() {\n  @result {\n  color: green;\n  & { --foo: bar; }\n}\n}",
        );
    }

    #[test]
    fn rule_css_text_serializes_bare_apply() {
        // "serialization of rule with @apply"
        let s = parse("#foo { @apply --m1; }");
        assert_eq!(s.rules[0].css_text(), "#foo {\n  @apply --m1;\n}");
    }

    #[test]
    fn mixin_css_text_serializes_result_with_contents_placeholder() {
        // "serialization of @mixin with @contents" — no explicit `;` after
        // `@contents`, exercising its implicit-semicolon-before-`}` grammar.
        let s = parse("@mixin --m2() { @result { @contents } }");
        assert_eq!(
            s.mixin_rules[0].css_text(),
            "@mixin --m2() {\n  @result {\n  @contents;\n}\n}",
        );
    }

    #[test]
    fn rule_css_text_serializes_apply_with_contents_argument() {
        // "serialization of rule with @apply and contents argument"
        let s = parse("#foo { color: red; @apply --m2 { color: green; } }");
        assert_eq!(
            s.rules[0].css_text(),
            "#foo {\n  color: red;\n  @apply --m2 { color: green; }\n}",
        );
    }

    #[test]
    fn mixin_css_text_serializes_parameters_with_type_and_default() {
        // "serialization of @mixin with parameters"
        let s = parse(
            "@mixin --m3(--arg type(<length>): 1em, --other-arg) { \
             @result { margin-left: var(--arg); } }",
        );
        assert_eq!(
            s.mixin_rules[0].css_text(),
            "@mixin --m3(--arg <length>: 1em, --other-arg) {\n  @result {\n  margin-left: var(--arg);\n}\n}",
        );
    }

    #[test]
    fn cssom_rules_includes_top_level_mixin_but_not_layered_one() {
        // A top-level `@mixin` gets its own `cssRules` entry; one declared
        // inside `@layer` does not (an `@layer` block itself has no
        // `cssRules` entry either — see `TopLevelRuleKind::Mixin`'s doc
        // comment for why `mixin_rules`'s shared vec can't use a simple
        // position count once a layered mixin sits between two tracked ones).
        let s = parse(
            "@mixin --a() {} @layer L { @mixin --b() {} } @mixin --c() {} p {}",
        );
        assert_eq!(s.mixin_rules.len(), 3);
        let rules = s.cssom_rules();
        assert_eq!(rules.len(), 3); // --a, --c, p — not --b.
        let names: Vec<&str> = rules
            .iter()
            .filter_map(|r| match r {
                CssomRuleRef::Mixin(m) => Some(m.name.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(names, ["--a", "--c"]);
    }

    #[test]
    fn delete_rule_on_a_mixin_keeps_later_mixin_tags_correct() {
        let mut s = parse("@mixin --a() {} @mixin --b() {} @mixin --c() {}");
        assert_eq!(s.mixin_rules.len(), 3);
        s.delete_rule(0).unwrap(); // removes --a
        let names: Vec<&str> = s
            .cssom_rules()
            .iter()
            .filter_map(|r| match r {
                CssomRuleRef::Mixin(m) => Some(m.name.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(names, ["--b", "--c"]);
    }

    // --- legacy `@nest` ---

    #[test]
    fn legacy_nest_amp_in_tail_position() {
        // `.card { @nest .dark & { color: white; } }` → `.dark .card`
        let s = parse(".card { color: black; @nest .dark & { color: white; } }");
        assert_eq!(s.rules.len(), 2);
        let sel = &s.rules[1].selectors[0];
        assert_eq!(sel.head.parts, vec![SimpleSelector::Class("dark".into())]);
        assert_eq!(sel.tail.len(), 1);
        assert_eq!(sel.tail[0].0, Combinator::Descendant);
        assert_eq!(sel.tail[0].1.parts, vec![SimpleSelector::Class("card".into())]);
        assert_eq!(s.rules[1].declarations[0].value, "white");
    }

    #[test]
    fn legacy_nest_compound_join_and_list() {
        // `h1, h2 { @nest &.on, .x & { } }` → `:is(h1, h2).on`, `.x :is(h1, h2)`
        let s = parse("h1, h2 { @nest &.on, .x & { color: red; } }");
        assert_eq!(s.rules.len(), 2);
        assert_eq!(s.rules[1].selectors.len(), 2);
    }

    #[test]
    fn legacy_nest_simple_parent_is_textual() {
        let s = parse("div { @nest &.on { color: red; } }");
        let sel = &s.rules[1].selectors[0];
        assert_eq!(
            sel.head.parts,
            vec![SimpleSelector::Type("div".into()), SimpleSelector::Class("on".into())]
        );
        assert!(sel.tail.is_empty());
    }

    #[test]
    fn legacy_nest_without_amp_is_invalid() {
        // Нет `&` в одном из complex-селекторов → вся rule отбрасывается,
        // соседние декларации и правила не страдают.
        let s = parse("p { color: red; @nest .a { color: blue; } @nest &.b, .c { color: blue; } margin: 0; }");
        assert_eq!(s.rules.len(), 1);
        assert_eq!(s.rules[0].declarations.len(), 2);
    }

    #[test]
    fn legacy_nest_nested_inside_nest_and_with_attr_amp() {
        let s = parse(r#"a { @nest [data-x="&"] & { @nest & b { color: red; } } }"#);
        assert_eq!(s.rules.len(), 3);
        // Родитель второго уровня — сложный селектор, подставляется как `:is(...)`.
        let sel = &s.rules[2].selectors[0];
        assert!(matches!(sel.head.parts[0], SimpleSelector::PseudoClass(PseudoClass::Is(_))));
        assert_eq!(sel.tail.len(), 1);
    }

    #[test]
    fn nested_type_selector_without_amp_is_a_descendant_rule() {
        // CSS Nesting L1 §4 (relaxed): `div { }` inside a style rule.
        let s = parse(".p { div { color: red; } --x: { a: b }; margin: 0; }");
        assert_eq!(s.rules.len(), 2);
        assert_eq!(s.rules[0].declarations.iter().filter(|d| d.property == "margin").count(), 1);
        assert_eq!(
            s.rules[1].selectors,
            vec![two(SimpleSelector::Class("p".into()), Combinator::Descendant, SimpleSelector::Type("div".into()))]
        );
    }

    #[test]
    fn nested_prelude_with_inner_amp_substitutes_it_and_nests_the_rest() {
        // `.stuff, :is(&) #inner2 { }` inside `.a`: first entry is a descendant,
        // second wraps the parent in `:is()`.
        let s = parse(".a { .stuff, :is(&) #inner2 { z-index: 1; } }");
        assert_eq!(s.rules.len(), 2);
        let sels = &s.rules[1].selectors;
        assert_eq!(sels.len(), 2);
        assert_eq!(sels[0].tail.len(), 1);
        assert!(matches!(sels[1].head.parts[0], SimpleSelector::PseudoClass(PseudoClass::Is(_))));
    }

    fn selectors_css(rules: &[Rule]) -> Vec<String> {
        rules.iter().flat_map(|r| r.selectors.iter().map(ComplexSelector::to_css_str)).collect()
    }

    #[test]
    fn nested_second_amp_in_tail_is_substituted() {
        // BUG-1445: `& + &` — второй `&` тоже подставляет родителя.
        let s = parse(".q { & + & { color: green; } }");
        assert_eq!(selectors_css(&s.rules), [".q", ".q + .q"]);
        let s = parse(".q { &.a & { color: green; } }");
        assert_eq!(selectors_css(&s.rules), [".q", ".q.a .q"]);
    }

    #[test]
    fn nested_amp_not_at_head_and_leading_combinator() {
        // BUG-1445: `.t &`, `.t > &`, `.r&`, `:not(&)`, `:is(.x) &`.
        let s = parse(".q { .t & { a: b } div & { a: b } :is(.x) & { a: b } .t > & { a: b } .r& { a: b } :not(&) { a: b } }");
        assert_eq!(
            selectors_css(&s.rules),
            [".q", ".t .q", "div .q", ":is(.x) .q", ".t > .q", ".r.q", ":not(.q)"]
        );
    }

    #[test]
    fn top_level_amp_is_scope() {
        // Nesting L1 §3.2: `&` вне вложения — `:where(:scope)` (нулевая специфичность).
        let s = parse("& .x { color: green }");
        assert_eq!(selectors_css(&s.rules), [":where(:scope) .x"]);
        let s = parse("& { color: green }");
        assert_eq!(selectors_css(&s.rules), [":where(:scope)"]);
    }

    #[test]
    fn supports_selector_amp_is_supported() {
        // `@supports selector(&)` истинно — и на верхнем уровне, и во вложении.
        let s = parse("@supports selector(&) { a { color: green } }");
        assert!(s.supports_rules[0].condition.evaluate(&[]));
        let s = parse(".q { @supports selector(&) { color: green } }");
        assert!(s.supports_rules[0].condition.evaluate(&[]));
    }

    #[test]
    fn property_with_braced_value_stays_a_declaration() {
        // CSS Syntax §5.4.4: `{}`-блок — целое значение объявления (BUG-1500),
        // а не вложенное правило с селектором `color:`.
        let s = parse("p { color: red; color: { [ var(--a) ] } }");
        assert_eq!(s.rules.len(), 1);
        let decls = &s.rules[0].declarations;
        assert_eq!(decls.len(), 2);
        assert_eq!(decls[1].property, "color");
        assert_eq!(decls[1].value, "{ [ var(--a) ] }");
        // А `a:hover { … }` по-прежнему вложенное правило.
        let s = parse("p { a:hover { color: red } }");
        assert_eq!(s.rules.len(), 2);
    }
