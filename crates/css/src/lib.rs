//! starfish-css — a lenient, hand-rolled CSS tokenizer + parser that turns a
//! CSS source string into an in-memory stylesheet model (a list of rules, each
//! a selector list plus a declaration block).
//!
//! M2 only **parses**: no cascade, no computed values, no selector matching.
//! The one forward-looking thing computed is each selector's [`Specificity`].
//! Parsing is infallible/lenient — malformed input recovers, never panics.

mod color;
pub mod container;
pub use container::{parse_container_queries, ContainerCondition, ContainerFeature, ContainerQuery};
pub mod model;

pub use color::{split_ws_top, ColorMix, parse_color, serialize_rgba, serialize_specified_color}; // E107-M6
pub use color::{dark_system_color, parse_wide_color, WideColor}; // E149
mod math;
pub use math::{math_types, media_px, serialize_specified_math}; // E109-M3, E110-M5
pub mod parser;
pub use parser::{parse_media_query, register_layer};
pub use parser::{absolute_urls, font_format_supported, font_tech_supported}; // E152-M1
pub use parser::{font_descriptor, font_face, font_faces}; // E152-M3
pub mod selector;
mod tidy;
pub use tidy::tidy_specified; // E156-M6
pub mod tokenizer;

pub use model::{
    font_stretch_keyword, property_name, FaceDescriptors, PREFIXED,
    ColorScheme, Component, ContainerBlock, Contrast, CounterStyleRule, Declaration,
    FontFaceRule, FontFaceStyle, FontSrc, Gate, Import, Keyframe, KeyframesRule, LayerBlock, MediaBlock,
    MediaCondition, MediaFeature, MediaQuery, MediaType, Orientation, PointerKind, PropertyRule, RangeAxis,
    RangeBound, RangeFeature, Rgba, Rule, ScopeBlock, SheetId, Stylesheet,
    SupportsBlock, SupportsCondition, Value,
};
pub use selector::{
    AttrOp, AttrSelector, Combinator, Compound, Nth, PseudoClass, PseudoElement, RelativeSelector,
    Selector, SelectorPart, Specificity,
};

/// Parse a CSS source string into a [`Stylesheet`]. Infallible: at-rules are
/// skipped, bad rules/declarations are dropped, and the well-formed rest is
/// returned.
pub fn parse_stylesheet(css: &str) -> Stylesheet {
    parser::parse(css)
}

/// Parse a CSS value string into a list of [`Component`]s, reusing the same
/// classification used for declaration values. Used to re-parse `var()`
/// fallback strings. Whitespace-trimmed; no `!important` handling.
pub fn parse_component_values(s: &str) -> Vec<Component> {
    parser::parse_component_values(s)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prefixed_names() {
        // E108-M9: a line break in one of them went unseen.
        assert!(PREFIXED.iter().all(|n| n.bytes().all(|b| b == b'-' || b.is_ascii_lowercase())));
        assert_eq!(property_name("-webkit-border-radius"), "border-radius");
    }

    // --- helpers ---

    /// Format a selector back to a canonical-ish string for readable asserts.
    fn fmt_selector(s: &Selector) -> String {
        let mut out = String::new();
        for part in &s.parts {
            match part {
                SelectorPart::Compound(c) => {
                    if c.universal {
                        out.push('*');
                    }
                    if let Some(tag) = &c.tag {
                        out.push_str(tag);
                    }
                    for id in &c.ids {
                        out.push('#');
                        out.push_str(id);
                    }
                    for cls in &c.classes {
                        out.push('.');
                        out.push_str(cls);
                    }
                }
                SelectorPart::Combinator(Combinator::Descendant) => out.push(' '),
                SelectorPart::Combinator(Combinator::Child) => out.push_str(" > "),
                SelectorPart::Combinator(Combinator::NextSibling) => out.push_str(" + "),
                SelectorPart::Combinator(Combinator::SubsequentSibling) => out.push_str(" ~ "),
            }
        }
        out
    }

    /// The single compound of a one-compound selector.
    fn compound_of(s: &Selector) -> &Compound {
        s.parts
            .iter()
            .find_map(|p| match p {
                SelectorPart::Compound(c) => Some(c),
                _ => None,
            })
            .expect("a compound")
    }

    fn spec(s: &Selector) -> (u32, u32, u32) {
        (s.specificity.a, s.specificity.b, s.specificity.c)
    }

    /// Parse a single-rule stylesheet and return that rule's selectors.
    fn selectors_of(css: &str) -> Vec<Selector> {
        let sheet = parse_stylesheet(css);
        assert_eq!(
            sheet.rules.len(),
            1,
            "expected exactly one rule for {css:?}"
        );
        // move selectors out
        sheet.rules.into_iter().next().unwrap().selectors
    }

    // --- E30-M1: @property capture ---

    /// E108-M3.
    #[test]
    fn webkit_scrollbar_rules_hide_the_scrollbar() {
        let rules = |css: &str| {
            let sheet = parse_stylesheet(css);
            let rule = |r: &Rule| (r.selectors.len(), r.declarations[0].name.clone());
            sheet.rules.iter().map(rule).collect::<Vec<_>>()
        };
        let hidden = |n| vec![(n, "scrollbar-width".to_string())];
        assert_eq!(rules("::-webkit-scrollbar{height:0;width:0}"), hidden(1));
        assert_eq!(rules(".a::-webkit-scrollbar,b::-webkit-scrollbar{display:none}"), hidden(2));
        assert_eq!(rules("::-webkit-scrollbar{width:8px}"), []);
        assert_eq!(rules("::-webkit-scrollbar-thumb{width:0}"), []);
    }

    #[test]
    fn property_rule_captured_and_dropped() {
        let s = parse_stylesheet(
            "@property --gap { syntax: \"<length>\"; inherits: false; initial-value: 8px }",
        );
        assert_eq!(s.property_rules.len(), 1);
        let p = &s.property_rules[0];
        assert_eq!(p.name, "--gap");
        assert_eq!(p.syntax, "<length>");
        assert!(!p.inherits);
        assert!(p.initial.is_some());
        let s2 = parse_stylesheet("@property --x { syntax: \"<color>\" }");
        assert!(s2.property_rules.is_empty());
    }

    // --- E30-M3: syntax-validated initial ---

    #[test]
    fn property_syntax_validation() {
        // initial-value not matching <length> → the registration is dropped.
        let bad = parse_stylesheet(
            "@property --x { syntax: \"<length>\"; inherits: false; initial-value: red }",
        );
        assert!(bad.property_rules.is_empty());
        // matching length → kept.
        let ok = parse_stylesheet(
            "@property --x { syntax: \"<length>\"; inherits: false; initial-value: 8px }",
        );
        assert_eq!(ok.property_rules.len(), 1);
        // `*` needs no initial-value.
        let star = parse_stylesheet("@property --x { syntax: \"*\"; inherits: false }");
        assert_eq!(star.property_rules.len(), 1);
    }

    // --- E42-M3: @counter-style capture ---

    #[test]
    fn counter_style_rule_captured() {
        let s = parse_stylesheet("@counter-style box { system: cyclic; symbols: \"\u{25AA}\" }");
        assert_eq!(s.counter_style_rules.len(), 1);
        let c = &s.counter_style_rules[0];
        assert_eq!(c.name, "box");
        assert_eq!(c.system, "cyclic");
        assert_eq!(c.symbols, vec!["\u{25AA}".to_string()]);
        assert!(c.suffix.is_none());
        assert!(c.prefix.is_empty());
    }

    #[test]
    fn counter_style_symbols_and_suffix() {
        let s = parse_stylesheet(
            "@counter-style g { system: numeric; symbols: \"0\" \"1\" \"2\"; suffix: \")\" }",
        );
        assert_eq!(s.counter_style_rules.len(), 1);
        let c = &s.counter_style_rules[0];
        assert_eq!(c.system, "numeric");
        assert_eq!(c.symbols, vec!["0", "1", "2"]);
        assert_eq!(c.suffix.as_deref(), Some(")"));
        // A page without @counter-style captures none.
        let none = parse_stylesheet("ul { color: red }");
        assert!(none.counter_style_rules.is_empty());
    }

    // --- E28: CSS nesting ---

    fn rule_sel(sheet: &Stylesheet, i: usize) -> String {
        fmt_selector(&sheet.rules[i].selectors[0])
    }

    #[test]
    fn nesting_amp_descendant_and_parent_decls() {
        let s = parse_stylesheet(".card { color: red; & .title { color: blue } }");
        assert_eq!(s.rules.len(), 2);
        assert_eq!(rule_sel(&s, 0), ".card");
        assert_eq!(s.rules[0].declarations.len(), 1); // color: red
        assert_eq!(rule_sel(&s, 1), ".card .title");
    }

    #[test]
    fn nesting_compound_amp() {
        let s = parse_stylesheet(".card { &.active { color: red } }");
        // .card has no own declarations → only the nested rule survives.
        assert_eq!(s.rules.len(), 1);
        assert_eq!(rule_sel(&s, 0), ".card.active");
    }

    #[test]
    fn nesting_implicit_and_multilevel() {
        let s = parse_stylesheet(".a { .b { .c { color: red } } }");
        assert_eq!(s.rules.len(), 1);
        assert_eq!(rule_sel(&s, 0), ".a .b .c");
    }

    /// E140-M3: the parent applies to each selector of a nested list, and a list
    /// of parents to the nested selector as a whole.
    #[test]
    fn nesting_selector_lists() {
        let texts = |css: &str| {
            let s = parse_stylesheet(css);
            s.rules[0].selectors.iter().map(fmt_selector).collect::<Vec<_>>()
        };
        assert_eq!(texts(".a { b, i { color: red } }"), [".a b", ".a i"]);
        assert_eq!(texts(".a { &.b, i { color: red } }"), [".a.b", ".a i"]);
        assert_eq!(texts(".a, .b { i { color: red } }"), texts(":is(.a, .b) i { color: red }"));
        assert!(parse_stylesheet(".a { b,, i { color: red } }").rules.is_empty());
        // A comma in a string, in brackets, in parentheses or escaped parts nothing.
        let strings = [r#"[title="x,y"]"#, r"[title='p\,q']", r#"[title="]),"]"#];
        for one in strings.into_iter().chain([":is(b, i)", r"b\,c"]) {
            let flat = |css: String| texts(&css);
            let nested = flat(format!(".a {{ {one} {{ color: red }} }}"));
            assert_eq!(nested, flat(format!(".a {one} {{ color: red }}")), "{one}");
            assert_eq!(nested.len(), 1, "{one}");
            // Beside another selector, and as the parent.
            let list = flat(format!(".a {{ {one}, u {{ color: red }} }}"));
            assert_eq!(list, [&nested[0], ".a u"], "{one}");
            let parent = flat(format!("{one} {{ b {{ color: red }} }}"));
            assert_eq!(parent, flat(format!("{one} b {{ color: red }}")), "{one}");
        }
    }

    #[test]
    fn nesting_child_combinator() {
        let s = parse_stylesheet(".list { & > li { color: red } }");
        assert_eq!(s.rules.len(), 1);
        assert_eq!(rule_sel(&s, 0), ".list > li");
    }

    #[test]
    fn nesting_at_media_hoisted() {
        let s = parse_stylesheet(".card { color: red; @media (width >= 400px) { color: blue } }");
        assert_eq!(s.rules.len(), 1);
        assert_eq!(rule_sel(&s, 0), ".card");
        assert_eq!(s.media_blocks.len(), 1);
        assert_eq!(s.media_blocks[0].rules.len(), 1);
        assert_eq!(
            fmt_selector(&s.media_blocks[0].rules[0].selectors[0]),
            ".card"
        );
    }

    #[test]
    fn non_nested_unchanged() {
        let s = parse_stylesheet(".a { color: red } .b { color: blue }");
        assert_eq!(s.rules.len(), 2);
        assert_eq!(rule_sel(&s, 0), ".a");
        assert_eq!(rule_sel(&s, 1), ".b");
    }

    // --- §7.2 selector parsing + specificity ---

    #[test]
    fn sel_universal() {
        let sels = selectors_of("* { x: 1 }");
        assert_eq!(spec(&sels[0]), (0, 0, 0));
        assert_eq!(fmt_selector(&sels[0]), "*");
    }

    #[test]
    fn sel_tag() {
        let sels = selectors_of("div { x: 1 }");
        assert_eq!(spec(&sels[0]), (0, 0, 1));
    }

    #[test]
    fn sel_class() {
        let sels = selectors_of(".item { x: 1 }");
        assert_eq!(spec(&sels[0]), (0, 1, 0));
    }

    #[test]
    fn sel_id() {
        let sels = selectors_of("#main { x: 1 }");
        assert_eq!(spec(&sels[0]), (1, 0, 0));
    }

    #[test]
    fn sel_compound() {
        let sels = selectors_of("div.item#main { x: 1 }");
        assert_eq!(spec(&sels[0]), (1, 1, 1));
        assert_eq!(fmt_selector(&sels[0]), "div#main.item");
    }

    #[test]
    fn sel_descendant() {
        let sels = selectors_of("ul li { x: 1 }");
        assert_eq!(spec(&sels[0]), (0, 0, 2));
        assert_eq!(fmt_selector(&sels[0]), "ul li");
    }

    #[test]
    fn sel_descendant_compound() {
        let sels = selectors_of("ul li.active#first { x: 1 }");
        assert_eq!(spec(&sels[0]), (1, 1, 2));
    }

    #[test]
    fn sel_list_comma() {
        let sels = selectors_of("a, b.c { x: 1 }");
        assert_eq!(sels.len(), 2);
        assert_eq!(spec(&sels[0]), (0, 0, 1));
        assert_eq!(spec(&sels[1]), (0, 1, 1));
    }

    #[test]
    fn sel_child_combinator_stored() {
        let sels = selectors_of("div > p { x: 1 }");
        assert_eq!(spec(&sels[0]), (0, 0, 2));
        // child combinator stored
        assert!(sels[0]
            .parts
            .iter()
            .any(|p| matches!(p, SelectorPart::Combinator(Combinator::Child))));
        assert_eq!(fmt_selector(&sels[0]), "div > p");
    }

    #[test]
    fn sel_multiple_classes() {
        let sels = selectors_of(".a.b { x: 1 }");
        assert_eq!(spec(&sels[0]), (0, 2, 0));
    }

    #[test]
    fn sel_pseudo_unknown_kept_as_never_match() {
        // E7-M1: an unknown pseudo parses as a NeverMatch rule; the sheet survives.
        // (E136-M1: `:visited` has a variant of its own now.)
        use selector::PseudoClass;
        let sels = selectors_of("a:unknown { color: red }");
        let c = compound_of(&sels[0]);
        assert_eq!(c.pseudos, vec![PseudoClass::NeverMatch]);
        // pseudo-class still counts toward specificity (class-level).
        assert_eq!(spec(&sels[0]), (0, 1, 1));
    }

    #[test]
    fn sel_attr_now_parses() {
        // E7-M1: `[type=text]` is a real attribute selector now.
        use selector::AttrOp;
        let sels = selectors_of("input[type=text] { color: red }");
        let c = compound_of(&sels[0]);
        assert_eq!(c.attrs.len(), 1);
        assert_eq!(c.attrs[0].name, "type");
        assert_eq!(c.attrs[0].op, AttrOp::Equals);
        assert_eq!(c.attrs[0].value.as_deref(), Some("text"));
        assert_eq!(spec(&sels[0]), (0, 1, 1));
    }

    #[test]
    fn sel_pseudo_in_list_kept() {
        // E7-M1: a pseudo-class selector does not drop the 2-selector rule.
        let sels = selectors_of("a, b:hover { color: red }");
        assert_eq!(sels.len(), 2);
        assert_eq!(fmt_selector(&sels[0]), "a");
    }

    // --- E7-M1: attribute selectors ---

    #[test]
    fn attr_exists() {
        use selector::AttrOp;
        let sels = selectors_of("[data-x] { x: 1 }");
        let a = &compound_of(&sels[0]).attrs[0];
        assert_eq!(a.op, AttrOp::Exists);
        assert_eq!(a.value, None);
        assert_eq!(spec(&sels[0]), (0, 1, 0));
    }

    #[test]
    fn attr_operators() {
        use selector::AttrOp::*;
        for (css, op) in [
            ("[class~=foo]", Includes),
            ("[lang|=en]", DashMatch),
            ("[href^=\"https\"]", Prefix),
            ("[src$=\".png\"]", Suffix),
            ("[title*=x]", Substring),
            ("[type=text]", Equals),
        ] {
            let sels = selectors_of(&format!("{css} {{ x: 1 }}"));
            assert_eq!(compound_of(&sels[0]).attrs[0].op, op, "{css}");
        }
    }

    #[test]
    fn attr_case_insensitive_flag() {
        let sels = selectors_of("[a=b i] { x: 1 }");
        let a = &compound_of(&sels[0]).attrs[0];
        assert!(a.case_insensitive);
        assert_eq!(a.value.as_deref(), Some("b"));
    }

    #[test]
    fn attr_name_lowercased() {
        let sels = selectors_of("[Data-X] { x: 1 }");
        assert_eq!(compound_of(&sels[0]).attrs[0].name, "data-x");
    }

    // --- E7-M1: structural pseudo-classes ---

    #[test]
    fn pseudo_structural_bare() {
        use selector::PseudoClass::*;
        for (css, want) in [
            ("li:first-child", FirstChild),
            ("li:last-child", LastChild),
            ("li:only-child", OnlyChild),
            ("p:root", Root),
            ("p:empty", Empty),
        ] {
            let sels = selectors_of(&format!("{css} {{ x: 1 }}"));
            assert_eq!(compound_of(&sels[0]).pseudos[0], want, "{css}");
            assert_eq!(spec(&sels[0]), (0, 1, 1), "{css}");
        }
    }

    // E77-M2: the user-interaction pseudo-classes parse to their own variants.
    #[test]
    fn pseudo_interaction_states_parse() {
        use selector::{PseudoClass, SelectorPart};
        for (name, want) in [
            ("hover", PseudoClass::Hover),
            ("active", PseudoClass::Active),
            ("focus", PseudoClass::Focus),
            ("focus-visible", PseudoClass::FocusVisible),
            ("focus-within", PseudoClass::FocusWithin),
            ("target", PseudoClass::Target),
        ] {
            let sels = selectors_of(&format!("a:{name} {{ x: 1 }}"));
            assert_eq!(compound_of(&sels[0]).pseudos, vec![want], "{name}");
            assert_eq!(spec(&sels[0]), (0, 1, 1), "{name}");
        }
        let sels = selectors_of("a:HOVER { x: 1 }");
        assert_eq!(compound_of(&sels[0]).pseudos, vec![PseudoClass::Hover]);
        // Inside `:not(...)` (previously the whole selector was dropped).
        let sels = selectors_of("a:not(:hover) { x: 1 }");
        let PseudoClass::Not(inner) = &compound_of(&sels[0]).pseudos[0] else {
            panic!("expected :not");
        };
        assert_eq!(compound_of(&inner[0]).pseudos, vec![PseudoClass::Hover]);
        // In a complex selector: the first compound carries the pseudo.
        let sels = selectors_of("a:hover > b { x: 1 }");
        let SelectorPart::Compound(first) = &sels[0].parts[0] else {
            panic!("expected a compound first");
        };
        assert_eq!(first.pseudos, vec![PseudoClass::Hover]);
        assert_eq!(sels[0].parts.len(), 3);
    }

    // E36-M3: `:popover-open` parses to its own pseudo-class (class-level spec).
    #[test]
    fn pseudo_popover_open_parses() {
        use selector::PseudoClass;
        let sels = selectors_of("div:popover-open { x: 1 }");
        assert_eq!(compound_of(&sels[0]).pseudos[0], PseudoClass::PopoverOpen);
        assert_eq!(spec(&sels[0]), (0, 1, 1));
    }

    #[test]
    fn pseudo_nth_forms() {
        use selector::{Nth, PseudoClass};
        let cases = [
            ("li:nth-child(2)", Nth { a: 0, b: 2 }),
            ("li:nth-child(odd)", Nth { a: 2, b: 1 }),
            ("li:nth-child(even)", Nth { a: 2, b: 0 }),
            ("li:nth-child(2n)", Nth { a: 2, b: 0 }),
            ("li:nth-child(2n+1)", Nth { a: 2, b: 1 }),
            ("li:nth-child(2n-1)", Nth { a: 2, b: -1 }),
            ("li:nth-child(-n+3)", Nth { a: -1, b: 3 }),
            ("li:nth-child(n)", Nth { a: 1, b: 0 }),
        ];
        for (css, want) in cases {
            let sels = selectors_of(&format!("{css} {{ x: 1 }}"));
            assert_eq!(
                compound_of(&sels[0]).pseudos[0],
                PseudoClass::NthChild(want),
                "{css}"
            );
        }
    }

    #[test]
    fn pseudo_nth_of_type() {
        use selector::{Nth, PseudoClass};
        let sels = selectors_of("p:nth-of-type(2) { x: 1 }");
        assert_eq!(
            compound_of(&sels[0]).pseudos[0],
            PseudoClass::NthOfType(Nth { a: 0, b: 2 })
        );
    }

    #[test]
    fn pseudo_nth_bad_drops_rule() {
        assert!(parse_stylesheet("li:nth-child(foo) { x: 1 }")
            .rules
            .is_empty());
        assert!(parse_stylesheet("li:nth-child(2.5) { x: 1 }")
            .rules
            .is_empty());
    }

    #[test]
    fn pseudo_not_specificity() {
        // :not adds its argument's specificity; the :not itself adds nothing.
        let sels = selectors_of("div:not(.x) { x: 1 }");
        assert_eq!(spec(&sels[0]), (0, 1, 1)); // tag c=1 + .x b=1
        let sels2 = selectors_of(":not(#id) { x: 1 }");
        assert_eq!(spec(&sels2[0]), (1, 0, 0));
        let sels3 = selectors_of(":not(div) { x: 1 }");
        assert_eq!(spec(&sels3[0]), (0, 0, 1));
    }

    #[test]
    fn pseudo_not_inner() {
        use selector::PseudoClass;
        let sels = selectors_of("div:not(.x) { x: 1 }");
        match &compound_of(&sels[0]).pseudos[0] {
            PseudoClass::Not(inner) => {
                assert_eq!(compound_of(&inner[0]).classes, vec!["x".to_string()])
            }
            other => panic!("expected Not, got {other:?}"),
        }
        // E136-M1: complex selectors, a list, `:visited`; not an unknown one.
        let sels = selectors_of("a:not(.x .y, #z, :visited) { x: 1 }");
        assert_eq!(spec(&sels[0]), (1, 0, 1));
        for css in ["a:not(:unknown)", "a:not(.x, )", "a:not()", "a:not(::before)"] {
            assert!(parse_stylesheet(&format!("{css} {{ x: 1 }}")).rules.is_empty(), "{css}");
        }
    }

    // E136-M3
    #[test]
    fn namespaces_on_compounds() {
        let ns = |css: &str| -> Vec<Vec<Option<String>>> {
            let css = format!("@namespace 'd'; @NAMESPACE p url(u); {css} {{ x: 1 }}");
            let of = |s: &Selector| {
                let parts = s.parts.iter().filter_map(|p| match p {
                    selector::SelectorPart::Compound(c) => Some(c.ns.clone()),
                    _ => None,
                });
                parts.collect()
            };
            parse_stylesheet(&css).rules.iter().flat_map(|r| &r.selectors).map(of).collect()
        };
        let [d, p, any, none] = ["d", "u", "*", ""].map(|n| Some(n.to_string()));
        assert_eq!(ns("a .b > p|c + *|* ~ |i"), [vec![d.clone(), d.clone(), p, any, none]]);
        assert!(ns("P|a").is_empty() && ns("x|a").is_empty() && ns("a|").is_empty());
        // In `:is()` / `:not()` a subject without a type selector has none.
        let sels = selectors_of("@namespace 'd'; :not(.a .b, *) { x: 1 }");
        let selector::PseudoClass::Not(list) = &compound_of(&sels[0]).pseudos[0] else {
            panic!("expected :not");
        };
        let selector::SelectorPart::Compound(b) = &list[0].parts[2] else { panic!() };
        assert_eq!((&compound_of(&list[0]).ns, &b.ns, &compound_of(&list[1]).ns), (&d, &None, &d));
    }

    #[test]
    fn pseudo_functional_unknown_drops_rule() {
        // Still-unsupported functional pseudos drop the rule (`:lang`/`:nth-*`
        // now parse, E29; `:host(...)` now parses, E33-M3).
        for css in [":nth-col(1)"] {
            assert!(
                parse_stylesheet(&format!("{css} {{ x: 1 }}"))
                    .rules
                    .is_empty(),
                "{css} should drop"
            );
        }
    }

    #[test]
    fn pseudo_is_specificity_max() {
        // :is(#a, .b) → max((1,0,0),(0,1,0)) = (1,0,0).
        let sels = selectors_of(":is(#a, .b) { x: 1 }");
        assert_eq!(spec(&sels[0]), (1, 0, 0));
        // :is(#a, .b) on a tag adds onto the tag.
        let sels2 = selectors_of("p:is(#a, .b) { x: 1 }");
        assert_eq!(spec(&sels2[0]), (1, 0, 1));
    }

    #[test]
    fn pseudo_where_zero_specificity() {
        let sels = selectors_of(":where(#a) { x: 1 }");
        assert_eq!(spec(&sels[0]), (0, 0, 0));
        let sels2 = selectors_of("p:where(#a) { x: 1 }");
        assert_eq!(spec(&sels2[0]), (0, 0, 1)); // only the tag counts.
    }

    #[test]
    fn pseudo_has_specificity() {
        // :has() adds the max specificity among its relative selectors.
        let sels = selectors_of("div:has(.x) { x: 1 }");
        assert_eq!(spec(&sels[0]), (0, 1, 1)); // tag c=1 + .x b=1.
        let sels2 = selectors_of("div:has(#y) { x: 1 }");
        assert_eq!(spec(&sels2[0]), (1, 0, 1));
    }

    #[test]
    fn pseudo_is_parses_variants() {
        // these now parse (no longer dropped).
        for css in [
            ":is(p)",
            ":has(a)",
            ":where(.x)",
            ":is(:not(a), b)",
            "div:has(> p)",
        ] {
            assert!(
                !parse_stylesheet(&format!("{css} {{ x: 1 }}"))
                    .rules
                    .is_empty(),
                "{css} should parse"
            );
        }
    }

    // --- E7-M2: pseudo-elements ---

    #[test]
    fn pseudo_element_before_after() {
        use selector::PseudoElement;
        let sels = selectors_of("div::before { content: \"x\" }");
        assert_eq!(
            compound_of(&sels[0]).pseudo_element,
            Some(PseudoElement::Before)
        );
        assert_eq!(sels[0].pseudo_element(), Some(&PseudoElement::Before));
        // tag c=1 + pseudo-element c=1 = (0,0,2).
        assert_eq!(spec(&sels[0]), (0, 0, 2));

        let sels2 = selectors_of("a::after { content: \"x\" }");
        assert_eq!(
            compound_of(&sels2[0]).pseudo_element,
            Some(PseudoElement::After)
        );
        assert_eq!(spec(&sels2[0]), (0, 0, 2));
    }

    #[test]
    fn pseudo_element_marker() {
        // E35-M1: `li::marker` parses to PseudoElement::Marker; element-level spec.
        use selector::PseudoElement;
        let sels = selectors_of("li::marker { color: red }");
        assert_eq!(
            compound_of(&sels[0]).pseudo_element,
            Some(PseudoElement::Marker)
        );
        assert_eq!(sels[0].pseudo_element(), Some(&PseudoElement::Marker));
        // tag c=1 + pseudo-element c=1 = (0,0,2).
        assert_eq!(spec(&sels[0]), (0, 0, 2));
    }

    #[test]
    fn pseudo_element_placeholder() {
        // E35-M2: `input::placeholder` parses to PseudoElement::Placeholder.
        use selector::PseudoElement;
        let sels = selectors_of("input::placeholder { color: #06c }");
        assert_eq!(
            compound_of(&sels[0]).pseudo_element,
            Some(PseudoElement::Placeholder)
        );
        assert_eq!(sels[0].pseudo_element(), Some(&PseudoElement::Placeholder));
        // tag c=1 + pseudo-element c=1 = (0,0,2).
        assert_eq!(spec(&sels[0]), (0, 0, 2));
    }

    #[test]
    fn pseudo_element_first_letter() {
        // E35-M3: `p::first-letter` parses to PseudoElement::FirstLetter.
        use selector::PseudoElement;
        let sels = selectors_of("p::first-letter { color: #c00 }");
        assert_eq!(
            compound_of(&sels[0]).pseudo_element,
            Some(PseudoElement::FirstLetter)
        );
        assert_eq!(sels[0].pseudo_element(), Some(&PseudoElement::FirstLetter));
        // tag c=1 + pseudo-element c=1 = (0,0,2).
        assert_eq!(spec(&sels[0]), (0, 0, 2));
    }

    #[test]
    fn pseudo_element_legacy_single_colon() {
        use selector::PseudoElement;
        let sels = selectors_of("div:before { content: \"x\" }");
        assert_eq!(
            compound_of(&sels[0]).pseudo_element,
            Some(PseudoElement::Before)
        );
        let sels2 = selectors_of("a:after { content: \"x\" }");
        assert_eq!(
            compound_of(&sels2[0]).pseudo_element,
            Some(PseudoElement::After)
        );
    }

    #[test]
    fn pseudo_element_specificity_variants() {
        use selector::PseudoElement;
        // .x::before → class b=1 + pseudo-element c=1.
        let sels = selectors_of(".x::before { content: \"x\" }");
        assert_eq!(spec(&sels[0]), (0, 1, 1));
        assert_eq!(sels[0].pseudo_element(), Some(&PseudoElement::Before));
        // bare ::before → (0,0,1).
        let sels2 = selectors_of("::before { content: \"x\" }");
        assert_eq!(spec(&sels2[0]), (0, 0, 1));
    }

    // --- E33-M3: :host / ::slotted ---

    #[test]
    fn host_parses() {
        use selector::PseudoClass;
        let sels = selectors_of(":host { color: red }");
        let c = compound_of(&sels[0]);
        assert_eq!(c.pseudos, vec![PseudoClass::Host(None)]);
        // bare :host → one pseudo-class b=1.
        assert_eq!(spec(&sels[0]), (0, 1, 0));
    }

    #[test]
    fn host_functional_parses() {
        use selector::PseudoClass;
        let sels = selectors_of(":host(.x) { color: red }");
        let c = compound_of(&sels[0]);
        match &c.pseudos[..] {
            [PseudoClass::Host(Some(list))] => assert_eq!(list.len(), 1),
            other => panic!("expected :host(.x), got {other:?}"),
        }
        // :host pseudo b=1 + inner .x b=1 = (0,2,0).
        assert_eq!(spec(&sels[0]), (0, 2, 0));
        // E136-M2: one compound selector.
        assert!(parse_stylesheet(":host(a b) { x: 1 }").rules.is_empty());
    }

    #[test]
    fn slotted_parses() {
        use selector::PseudoElement;
        let sels = selectors_of("::slotted(span) { color: red }");
        match &compound_of(&sels[0]).pseudo_element {
            Some(PseudoElement::Slotted(list, None)) => assert_eq!(list.len(), 1),
            other => panic!("expected ::slotted(span), got {other:?}"),
        }
        // pseudo-element c=1 + inner `span` c=1 = (0,0,2).
        assert_eq!(spec(&sels[0]), (0, 0, 2));
        // E136-M2: a tree-abiding pseudo-element may follow, nothing else.
        assert_eq!(spec(&selectors_of("::slotted(span)::before { x: 1 }")[0]), (0, 0, 3));
        for css in ["::slotted(a)::first-line", "::slotted(a) ::before", "::slotted(a b)"] {
            assert!(parse_stylesheet(&format!("{css} {{ x: 1 }}")).rules.is_empty(), "{css}");
        }
    }

    #[test]
    fn pseudo_element_unsupported_drops_rule() {
        for css in [
            // E115-M3: `::first-line` is now supported (no longer dropped).
            // E35-M1: `::marker` is now supported (no longer dropped).
            // E35-M3: `::first-letter` is now supported (no longer dropped).
            // E101-M2: `::selection` is now supported (no longer dropped).
            "p::unknown",
        ] {
            assert!(
                parse_stylesheet(&format!("{css} {{ x: 1 }}"))
                    .rules
                    .is_empty(),
                "{css} should drop"
            );
        }
    }

    #[test]
    fn pseudo_element_trailing_simple_or_combinator_drops() {
        // A simple selector, combinator, or second pseudo-element after a
        // pseudo-element terminates the selector → rule dropped.
        for css in ["div::before.x", "div::before .x", "div::before::after"] {
            assert!(
                parse_stylesheet(&format!("{css} {{ x: 1 }}"))
                    .rules
                    .is_empty(),
                "{css} should drop"
            );
        }
    }

    // --- E7-M1: sibling combinators ---

    #[test]
    fn sibling_combinators() {
        let sels = selectors_of("h1 + p { x: 1 }");
        assert!(sels[0]
            .parts
            .iter()
            .any(|p| matches!(p, SelectorPart::Combinator(Combinator::NextSibling))));
        assert_eq!(spec(&sels[0]), (0, 0, 2));
        let sels2 = selectors_of("h1 ~ p { x: 1 }");
        assert!(sels2[0]
            .parts
            .iter()
            .any(|p| matches!(p, SelectorPart::Combinator(Combinator::SubsequentSibling))));
    }

    #[test]
    fn combinator_trailing_and_double_invalid() {
        assert!(parse_stylesheet("div + { x: 1 }").rules.is_empty());
        assert!(parse_stylesheet("a + + b { x: 1 }").rules.is_empty());
    }

    // --- §7.3 declarations / values ---

    fn one_rule(css: &str) -> Rule {
        let sheet = parse_stylesheet(css);
        assert_eq!(sheet.rules.len(), 1, "expected one rule for {css:?}");
        sheet.rules.into_iter().next().unwrap()
    }

    #[test]
    fn decl_basic_named_color() {
        let r = one_rule("p { color: red; }");
        assert_eq!(r.declarations.len(), 1);
        let d = &r.declarations[0];
        assert_eq!(d.name, "color");
        assert_eq!(d.value.raw, "red");
        assert!(!d.important);
        assert_eq!(
            d.value.components,
            vec![Component::Color(Rgba {
                r: 255,
                g: 0,
                b: 0,
                a: 255
            })]
        );
    }

    #[test]
    fn decl_no_trailing_semicolon() {
        let r = one_rule("p { color: red }");
        assert_eq!(r.declarations[0].value.raw, "red");
    }

    #[test]
    fn decl_empty_block() {
        let r = one_rule("p {}");
        assert!(r.declarations.is_empty());
    }

    #[test]
    fn decl_multi_selector_one_decl() {
        let r = one_rule("h1, h2 { margin: 0; }");
        assert_eq!(r.selectors.len(), 2);
        assert_eq!(r.declarations.len(), 1);
        assert_eq!(
            r.declarations[0].value.components,
            vec![Component::Number(0.0)]
        );
    }

    #[test]
    fn decl_dimension_and_percentage() {
        let r = one_rule(".box { width: 50%; padding: 10px 20px; }");
        assert_eq!(r.declarations.len(), 2);
        assert_eq!(
            r.declarations[0].value.components,
            vec![Component::Dimension {
                value: 50.0,
                unit: "%".into()
            }]
        );
        assert_eq!(r.declarations[1].value.raw, "10px 20px");
        assert_eq!(
            r.declarations[1].value.components,
            vec![
                Component::Dimension {
                    value: 10.0,
                    unit: "px".into()
                },
                Component::Dimension {
                    value: 20.0,
                    unit: "px".into()
                },
            ]
        );
    }

    #[test]
    fn decl_hex_colors() {
        let long = one_rule("a { color: #ff0000 }");
        let short = one_rule("a { color: #f00 }");
        let red = Component::Color(Rgba {
            r: 255,
            g: 0,
            b: 0,
            a: 255,
        });
        assert_eq!(long.declarations[0].value.components, vec![red]);
        let red2 = Component::Color(Rgba {
            r: 255,
            g: 0,
            b: 0,
            a: 255,
        });
        assert_eq!(short.declarations[0].value.components, vec![red2]);
    }

    #[test]
    fn decl_rgb_function_color() {
        let r = one_rule("b { color: rgb(0, 128, 255); }");
        assert_eq!(
            r.declarations[0].value.components,
            vec![Component::Color(Rgba {
                r: 0,
                g: 128,
                b: 255,
                a: 255
            })]
        );
    }

    #[test]
    fn decl_hsl_function_color() {
        let only_color = |css: &str| -> Rgba {
            let r = one_rule(css);
            match &r.declarations[0].value.components[..] {
                [Component::Color(c)] => *c,
                other => panic!("expected one color, got {other:?}"),
            }
        };
        assert_eq!(
            only_color("a { color: hsl(0, 100%, 50%); }"),
            Rgba {
                r: 255,
                g: 0,
                b: 0,
                a: 255
            }
        );
        assert_eq!(
            only_color("a { color: hsl(120, 100%, 50%); }"),
            Rgba {
                r: 0,
                g: 255,
                b: 0,
                a: 255
            }
        );
        assert_eq!(
            only_color("a { color: hsl(240, 100%, 50%); }"),
            Rgba {
                r: 0,
                g: 0,
                b: 255,
                a: 255
            }
        );
        let hsla = only_color("a { color: hsla(0, 100%, 50%, 0.5); }");
        assert_eq!((hsla.r, hsla.g, hsla.b), (255, 0, 0));
        assert!(
            (hsla.a as i32 - 128).abs() <= 1,
            "alpha ≈128, got {}",
            hsla.a
        );
    }

    #[test]
    fn decl_hex_alpha_colors() {
        let only_color = |css: &str| -> Rgba {
            let r = one_rule(css);
            match &r.declarations[0].value.components[..] {
                [Component::Color(c)] => *c,
                other => panic!("expected one color, got {other:?}"),
            }
        };
        // #rrggbbaa and #rgba already parse via parse_hex.
        assert_eq!(only_color("a { color: #ff000080; }").a, 128);
        assert_eq!(only_color("a { color: #f008; }").a, 0x88);
    }

    #[test]
    fn decl_important() {
        let r = one_rule("p { color: red !important; }");
        assert!(r.declarations[0].important);
        assert_eq!(r.declarations[0].value.raw, "red");
    }

    #[test]
    fn decl_important_odd_spacing() {
        let r = one_rule("p { color: red ! important; }");
        assert!(r.declarations[0].important);
        assert_eq!(r.declarations[0].value.raw, "red");
    }

    #[test]
    fn decl_bad_declaration_recovery() {
        // first decl missing colon → dropped; second survives.
        let r = one_rule("p { color red; font-size: 12px; }");
        assert_eq!(r.declarations.len(), 1);
        assert_eq!(r.declarations[0].name, "font-size");
    }

    #[test]
    fn at_rule_block_captured_as_media() {
        // E13-M3: @media is now CAPTURED into media_blocks (not dropped). The
        // top-level `rules` still hold only the non-media `div` rule.
        let sheet = parse_stylesheet("@media screen { p { color: red } } div { color: blue }");
        assert_eq!(sheet.rules.len(), 1);
        assert_eq!(fmt_selector(&sheet.rules[0].selectors[0]), "div");
        assert_eq!(sheet.media_blocks.len(), 1);
        let mb = &sheet.media_blocks[0];
        assert_eq!(mb.source_index, 0); // opened before any top-level rule
        assert_eq!(mb.query.conditions.len(), 1);
        assert_eq!(mb.query.conditions[0].media_type, MediaType::Screen);
        assert_eq!(mb.rules.len(), 1);
        assert_eq!(fmt_selector(&mb.rules[0].selectors[0]), "p");
    }

    #[test]
    fn at_rule_statement_skipped() {
        let sheet = parse_stylesheet("@import \"x.css\"; p { color: red }");
        assert_eq!(sheet.rules.len(), 1);
        assert_eq!(fmt_selector(&sheet.rules[0].selectors[0]), "p");
    }

    #[test]
    fn comment_in_value_stripped() {
        let r = one_rule("p { color: /* x */ blue; }");
        assert_eq!(r.declarations[0].value.raw, "blue");
    }

    #[test]
    fn empty_inputs() {
        assert!(parse_stylesheet("").rules.is_empty());
        assert!(parse_stylesheet("   \n\t ").rules.is_empty());
        assert!(parse_stylesheet("/* only a comment */").rules.is_empty());
    }

    #[test]
    fn multi_rule_nested_compound() {
        let sheet =
            parse_stylesheet("nav ul li a { text-decoration: none } .btn { display: block }");
        assert_eq!(sheet.rules.len(), 2);
        assert_eq!(spec(&sheet.rules[0].selectors[0]), (0, 0, 4));
        assert_eq!(spec(&sheet.rules[1].selectors[0]), (0, 1, 0));
    }

    #[test]
    fn bad_url_and_mismatched_closers() {
        // E126-M2/M3: a bad url drops its declaration; a `}` in `[ ( ] ) ]`
        // ends nothing; an unquoted url keeps its `/*`.
        let sheet = parse_stylesheet(
            "p { background: red url( { x ); color: green; background-image: url(a/*b) } \
             div { [ ( ] ) } #a { color: red } ] ; color: blue }",
        );
        let names = |i: usize| -> Vec<String> {
            sheet.rules[i].declarations.iter().map(|d| d.name.clone()).collect()
        };
        assert_eq!(sheet.rules.len(), 2);
        assert_eq!(names(0), ["color", "background-image"]);
        assert_eq!(names(1), ["color"]);
        match &sheet.rules[0].declarations[1].value.components[0] {
            Component::Function { raw_args, .. } => assert_eq!(raw_args, "a/*b"),
            other => panic!("expected url(), got {other:?}"),
        }
    }

    #[test]
    fn function_kept_verbatim() {
        let r = one_rule("div { background: url(foo.png) }");
        match &r.declarations[0].value.components[0] {
            Component::Function { name, raw_args } => {
                assert_eq!(name, "url");
                assert_eq!(raw_args, "foo.png");
            }
            other => panic!("expected function, got {other:?}"),
        }
    }

    #[test]
    fn string_escaped_multibyte_no_panic() {
        // `\é` escape before a multibyte char must not panic mid-char.
        let r = one_rule("p{content:\"\\é\"}");
        assert_eq!(
            r.declarations[0].value.components,
            vec![Component::Str("é".into())]
        );
    }

    #[test]
    fn raw_multibyte_value_no_panic() {
        // Multibyte char in a raw (delim) value position must not panic.
        let r = one_rule("p{x:£}");
        assert_eq!(r.declarations[0].value.raw, "£");
    }

    #[test]
    fn semicolon_inside_function_not_truncated() {
        let sheet = parse_stylesheet("p{grid:foo(a;b);color:red}");
        assert_eq!(sheet.rules.len(), 1);
        let decls = &sheet.rules[0].declarations;
        assert_eq!(decls.len(), 2);
        assert_eq!(decls[0].name, "grid");
        assert!(
            decls[0].value.raw.contains("foo(a;b)"),
            "grid raw was {:?}",
            decls[0].value.raw
        );
        assert_eq!(decls[1].name, "color");
    }

    #[test]
    fn nested_function_balanced() {
        let r = one_rule("p{color:rgb(rgb(0,0,0))}");
        assert_eq!(r.declarations[0].value.components.len(), 1);
        match &r.declarations[0].value.components[0] {
            Component::Function { name, raw_args } => {
                assert_eq!(name, "rgb");
                assert_eq!(raw_args, "rgb(0,0,0)");
            }
            other => panic!("expected single function, got {other:?}"),
        }
    }

    #[test]
    fn unterminated_function_no_panic() {
        // Unterminated function must not swallow the block's `}` or panic.
        let sheet = parse_stylesheet("p{x:url(abc }");
        // No panic is the primary assertion; recovery yields at most one rule.
        assert!(sheet.rules.len() <= 1);
    }

    #[test]
    fn smoke_small_stylesheet() {
        let css = "
            /* header */
            body { margin: 0; background: #fff; }
            h1, h2 { color: navy; }
            #main .content p { font-size: 14px; line-height: 1.5; }
            a:hover { color: red } /* E7-M1: kept */
            @media print { body { color: black } }
        ";
        let sheet = parse_stylesheet(css);
        // body, (h1,h2), (#main .content p), a:hover → 4 top-level rules; the
        // @media print block is captured separately (E13-M3).
        assert_eq!(sheet.rules.len(), 4);
        assert_eq!(sheet.media_blocks.len(), 1);
        assert_eq!(sheet.media_blocks[0].source_index, 4); // after all 4 rules
        assert_eq!(
            sheet.media_blocks[0].query.conditions[0].media_type,
            MediaType::Print
        );
        assert_eq!(fmt_selector(&sheet.rules[0].selectors[0]), "body");
        assert_eq!(sheet.rules[1].selectors.len(), 2);
        assert_eq!(spec(&sheet.rules[2].selectors[0]), (1, 1, 1));
        // background #fff resolved
        assert_eq!(
            sheet.rules[0].declarations[1].value.components,
            vec![Component::Color(Rgba {
                r: 255,
                g: 255,
                b: 255,
                a: 255
            })]
        );
    }

    // --- E6-M2: @font-face capture ---

    use model::{FontFaceStyle, FontSrc};

    #[test]
    fn font_face_basic_url() {
        let sheet = parse_stylesheet("@font-face { font-family: \"MyFont\"; src: url(\"a.ttf\") }");
        assert!(sheet.rules.is_empty(), "no qualified rules");
        assert_eq!(sheet.font_faces.len(), 1);
        let ff = &sheet.font_faces[0];
        assert_eq!(ff.family, "MyFont");
        assert_eq!(
            ff.src,
            vec![FontSrc::Url {
                url: "a.ttf".into(),
                format: None
            }]
        );
        assert_eq!(ff.weight, None);
        assert_eq!(ff.style, None);
    }

    #[test]
    fn font_face_format_hint() {
        let sheet = parse_stylesheet(
            "@font-face { font-family: MyFont; src: url(\"a.ttf\") format(\"truetype\") }",
        );
        let ff = &sheet.font_faces[0];
        assert_eq!(
            ff.src,
            vec![FontSrc::Url {
                url: "a.ttf".into(),
                format: Some("truetype".into())
            }]
        );
    }

    #[test]
    fn font_face_multiple_src_entries() {
        let sheet = parse_stylesheet(
            "@font-face { font-family: MyFont; \
             src: local(\"Arial\"), url(\"a.woff2\") format(\"woff2\") }",
        );
        let ff = &sheet.font_faces[0];
        assert_eq!(
            ff.src,
            vec![
                FontSrc::Local("Arial".into()),
                FontSrc::Url {
                    url: "a.woff2".into(),
                    format: Some("woff2".into())
                },
            ]
        );
    }

    /// E152-M1: an entry of `src` that is not valid or not for us does not count.
    #[test]
    fn font_face_formats_and_techs() {
        let of = |src: &str| {
            let sheet = parse_stylesheet(&format!("@font-face {{ font-family: F; src: {src} }}"));
            let of = |s: &FontSrc| match s {
                FontSrc::Url { url, .. } => url.clone(),
                FontSrc::Local(name) => format!("local {name}"),
            };
            let all = sheet.font_faces.iter().flat_map(|f| f.src.iter().map(of));
            all.collect::<Vec<_>>().join(" ")
        };
        assert_eq!(of("url(a) format(woff2) tech(variations), url(b) format('WOFF')"), "a b");
        assert_eq!(of("url(a) format('embedded-opentype'), url(b) format('svg'), url(c)"), "c");
        assert_eq!(of("url(a) tech(color-COLRv1), url(b) tech(features-opentype)"), "b");
        assert_eq!(of("url(a) tech(variations) format(woff2), url(b) format(), url(c) x()"), "");
        let src = "local(inherit), local('inherit'), local(A B) format(woff)";
        assert_eq!(of(src), "local inherit");
        let holds = |c: &str| {
            let sheet = parse_stylesheet(&format!("@supports {c} {{ p {{ color: red }} }}"));
            matches!(sheet.supports_blocks[0].condition, SupportsCondition::And(_))
        };
        assert!(holds("font-format(woff2)") && holds("font-tech(variations)"));
        assert!(!holds("font-format(svg)") && !holds("font-tech(color-SVG)"));
    }

    /// E152-M1: what a sheet names is found from the sheet.
    #[test]
    fn urls_of_a_sheet_are_made_absolute() {
        let of = |css: &str| absolute_urls(css, |u| Some(format!("http://h/{u}")));
        let absolute = "a{b:url(\"http://h/x.png\") url(\"http://h/y\" )}";
        assert_eq!(of("a{b:url(x.png) url( 'y' )}"), absolute);
        let same = "/* url(a) */ a::before{content:'url(b)\\'url(c)';fill:url(#d)} xurl(e) é";
        assert_eq!(of(same), same);
        for broken in ["url(", "url('", "/*", "'\\", "\\", "a:url(é", "url(\"a\\\"b\""] {
            of(broken);
        }
    }

    #[test]
    fn font_face_weight_and_style() {
        let sheet = parse_stylesheet(
            "@font-face { font-family: MyFont; src: url(\"a.ttf\"); \
             font-weight: 700; font-style: italic }",
        );
        let ff = &sheet.font_faces[0];
        assert_eq!(ff.weight, Some(700));
        assert_eq!(ff.style, Some(FontFaceStyle::Italic));
    }

    /// E149-M2
    #[test]
    fn font_face_descriptors() {
        let of = |css: &str| {
            let css = format!("@font-face {{ font-family: F; src: url(a.ttf); {css} }}");
            parse_stylesheet(&css).font_faces.remove(0).descriptors
        };
        let f = of(
            "font-weight: 900 100; font-stretch: condensed 125%; font-style: oblique 0deg 12deg; \
             font-variation-settings: 'wght' 500, \"wdth\" 80; size-adjust: 90%; \
             unicode-range: U+26, U+0-7F, u+4??; ascent-override: 80%; line-gap-override: normal",
        );
        assert_eq!((f.weight, f.stretch), (Some((100.0, 900.0)), Some((75.0, 125.0))));
        assert_eq!(f.slant, Some((0.0, 12.0)));
        assert_eq!(f.variations, [(*b"wght", 500.0), (*b"wdth", 80.0)]);
        assert_eq!(f.unicode_range, [(0x26, 0x26), (0, 0x7F), (0x400, 0x4FF)]);
        assert_eq!((f.size_adjust, f.metrics), (Some(0.9), [Some(0.8), None, None]));
        assert_eq!(of("font-style: normal").slant, Some((0.0, 0.0)));
        let bad = ["unicode-range: U+7F-26", "unicode-range: 26", "size-adjust: 2"];
        for bad in bad.into_iter().chain(["font-weight: auto"]) {
            assert_eq!(of(bad), FaceDescriptors::default(), "{bad}");
        }
    }

    #[test]
    fn font_face_weight_keyword_bold() {
        let sheet = parse_stylesheet(
            "@font-face { font-family: MyFont; src: url(\"a.ttf\"); font-weight: bold }",
        );
        assert_eq!(sheet.font_faces[0].weight, Some(700));
    }

    #[test]
    fn font_face_missing_family_dropped() {
        let sheet = parse_stylesheet("@font-face { src: url(\"a.ttf\") }");
        assert!(sheet.font_faces.is_empty(), "no family → dropped");
    }

    #[test]
    fn font_face_missing_src_dropped() {
        let sheet = parse_stylesheet("@font-face { font-family: \"MyFont\" }");
        assert!(sheet.font_faces.is_empty(), "no src → dropped");
    }

    #[test]
    fn font_face_alongside_rules_and_other_at_rules() {
        let sheet = parse_stylesheet(
            "@media screen { p { color: red } } \
             @font-face { font-family: \"MyFont\"; src: url(\"a.ttf\") } \
             @import \"x.css\"; \
             div { color: blue }",
        );
        // @import still skipped; div captured as a normal rule; @media captured
        // into media_blocks (E13-M3).
        assert_eq!(sheet.rules.len(), 1);
        assert_eq!(fmt_selector(&sheet.rules[0].selectors[0]), "div");
        assert_eq!(sheet.media_blocks.len(), 1);
        assert_eq!(sheet.media_blocks[0].source_index, 0);
        // the @font-face captured separately.
        assert_eq!(sheet.font_faces.len(), 1);
        assert_eq!(sheet.font_faces[0].family, "MyFont");
    }

    // --- E13-M2: value re-parsing + custom-property case ---

    #[test]
    fn parse_component_values_color() {
        let comps = parse_component_values("red");
        assert_eq!(
            comps,
            vec![Component::Color(Rgba {
                r: 255,
                g: 0,
                b: 0,
                a: 255
            })]
        );
    }

    #[test]
    fn parse_component_values_empty() {
        assert!(parse_component_values("").is_empty());
    }

    #[test]
    fn custom_prop_name_case_preserved() {
        let lower = one_rule("p { --c: red }");
        assert_eq!(lower.declarations[0].name, "--c");
        let upper = one_rule("p { --C: red }");
        assert_eq!(upper.declarations[0].name, "--C");
    }

    #[test]
    fn font_face_blockless_recovers() {
        // A blockless @font-face statement must resync and not eat the next rule.
        let sheet = parse_stylesheet("@font-face other; div { color: blue }");
        assert!(sheet.font_faces.is_empty());
        assert_eq!(sheet.rules.len(), 1);
        assert_eq!(fmt_selector(&sheet.rules[0].selectors[0]), "div");
    }

    // --- E13-M3: @media capture ---

    use model::{MediaFeature, Orientation};

    #[test]
    fn media_max_width_captured() {
        let sheet = parse_stylesheet("@media (max-width:500px){p{color:red}}");
        assert!(sheet.rules.is_empty());
        assert_eq!(sheet.media_blocks.len(), 1);
        let mb = &sheet.media_blocks[0];
        assert_eq!(mb.query.conditions.len(), 1);
        let c = &mb.query.conditions[0];
        assert!(!c.negated);
        assert_eq!(c.media_type, MediaType::All);
        assert_eq!(c.features, vec![MediaFeature::MaxWidth(500.0)]);
        assert_eq!(mb.rules.len(), 1);
        assert_eq!(fmt_selector(&mb.rules[0].selectors[0]), "p");
    }

    #[test]
    fn media_lengths_in_em_are_sixteen_px() {
        let sheet = parse_stylesheet(
            "@media screen and (min-width:30em){a{x:1}} @media (60rem < width){a{x:1}}",
        );
        let c = &sheet.media_blocks[0].query.conditions[0];
        assert_eq!(c.features, vec![MediaFeature::MinWidth(480.0)]);
        let MediaFeature::Range(r) = &sheet.media_blocks[1].query.conditions[0].features[0] else {
            panic!("range feature");
        };
        assert_eq!(r.lower.map(|b| b.value), Some(960.0));
    }

    #[test]
    fn media_screen_and_min_width() {
        let sheet = parse_stylesheet("@media screen and (min-width:400px){a{x:1}}");
        let c = &sheet.media_blocks[0].query.conditions[0];
        assert_eq!(c.media_type, MediaType::Screen);
        assert_eq!(c.features, vec![MediaFeature::MinWidth(400.0)]);
    }

    #[test]
    fn media_comma_is_or() {
        let sheet = parse_stylesheet("@media (max-width:500px), (min-height:300px){p{x:1}}");
        let q = &sheet.media_blocks[0].query;
        assert_eq!(q.conditions.len(), 2);
        assert_eq!(
            q.conditions[0].features,
            vec![MediaFeature::MaxWidth(500.0)]
        );
        assert_eq!(
            q.conditions[1].features,
            vec![MediaFeature::MinHeight(300.0)]
        );
    }

    #[test]
    fn media_not_screen() {
        let sheet = parse_stylesheet("@media not screen{p{x:1}}");
        let c = &sheet.media_blocks[0].query.conditions[0];
        assert!(c.negated);
        assert_eq!(c.media_type, MediaType::Screen);
        assert!(c.features.is_empty());
    }

    #[test]
    fn media_orientation_portrait() {
        let sheet = parse_stylesheet("@media (orientation:portrait){p{x:1}}");
        let c = &sheet.media_blocks[0].query.conditions[0];
        assert_eq!(
            c.features,
            vec![MediaFeature::Orientation(Orientation::Portrait)]
        );
    }

    /// E121-M2: `@media` / `@supports` nest, each inner block with the
    /// conditions around it; an at-rule ended by `;` does not take the next
    /// rule's block.
    #[test]
    fn conditional_blocks_nest() {
        let sheet = parse_stylesheet(
            "@supports (a: b) ; @media print { @supports (c: d) { p{} } q{} } @supports (e: f) { r{} }",
        );
        assert_eq!(sheet.media_blocks.len(), 1);
        assert_eq!(sheet.media_blocks[0].rules.len(), 1); // q
        assert_eq!(sheet.supports_blocks.len(), 2);
        assert!(matches!(
            &sheet.supports_blocks[0].gates[..],
            [Gate::Media(_)]
        ));
        assert!(sheet.supports_blocks[1].gates.is_empty());
        // E151-M16: in source order (`q` comes after `p`).
        assert!(sheet.supports_blocks[0].at_ordinal < sheet.media_blocks[0].at_ordinal);
    }

    /// E121-M3: error recovery as CSS Syntax 3 does it.
    #[test]
    fn syntax_recovery() {
        let decls = |css: &str| {
            let s = parse_stylesheet(css);
            s.rules
                .iter()
                .flat_map(|r| r.declarations.iter().map(|d| d.value.raw.clone()))
                .collect::<Vec<_>>()
        };
        // A `;` inside `[ ]` does not end an unknown at-rule.
        assert_eq!(decls("@foo [;] { p { a: x } } q { b: y }"), ["y"]);
        // A `!` that is not `!important`; an empty-selector nested rule.
        assert_eq!(decls("p { a: x ! bad; b: y; { c: z } }"), ["y"]);
        // An ID selector must be an identifier; an escaped digit is one.
        assert_eq!(decls("#6x, p { a: x } #\\36x { b: y }"), ["y"]);
        // `\` + newline continues a string; `@-1x` is not an at-keyword.
        let s = parse_stylesheet("p { content: 'a\\\nb' }");
        assert_eq!(s.rules[0].declarations[0].value.components, [Component::Str("ab".into())]);
        assert_eq!(decls("@-1x y; p { a: x } q { b: y }"), ["y"]);
        // An unknown at-rule or an invalid rule does not end the imports.
        let imports = parse_stylesheet("@foo; 1x {} @import 'a.css';").imports;
        assert_eq!(imports.iter().map(|i| i.url.as_str()).collect::<Vec<_>>(), ["a.css"]);
    }

    #[test]
    fn media_malformed_no_panic() {
        // Malformed prelude must not panic. E121-M2: the `{` is inside the
        // unclosed `(`, so the rule has no block and is dropped.
        let sheet = parse_stylesheet("@media ((( {p{}}");
        assert_eq!(sheet.media_blocks.len(), 0);
        let sheet = parse_stylesheet("@media (min-width: 1px) and (foo) {p{}}");
        let c = &sheet.media_blocks[0].query.conditions[0];
        assert!(c.features.contains(&MediaFeature::Unknown));
    }

    /// E151-M10: a pseudo-element without a box here takes nothing from the others in
    /// its list (`*, ::before, ::backdrop`), one nobody knows the whole rule.
    #[test]
    fn a_pseudo_element_without_a_box_is_valid() {
        let rules = |css| parse_stylesheet(css).rules.len();
        assert_eq!(rules("*,::backdrop{margin:0} a,::-webkit-file-upload-button{x:1}"), 2);
        assert_eq!(rules("a,::foo{x:1} a,::-moz-focus-inner{x:1} a,:backdrop{x:1}"), 1);
        let old = parse_stylesheet("::-webkit-input-placeholder{color:red}");
        let is = Some(&PseudoElement::Placeholder);
        assert_eq!(old.rules[0].selectors[0].pseudo_element(), is);
    }

    #[test]
    fn media_unknown_feature() {
        // `scan` is not modeled → Unknown (E107-M5 made `monochrome` real).
        let sheet = parse_stylesheet("@media (scan:progressive){p{x:1}}");
        let c = &sheet.media_blocks[0].query.conditions[0];
        assert_eq!(c.features, vec![MediaFeature::Unknown]);
    }

    // --- E17-M1: @keyframes capture ---

    #[test]
    fn keyframes_basic_from_pct_to() {
        let sheet =
            parse_stylesheet("@keyframes spin{from{opacity:0}50%{opacity:.5}to{opacity:1}}");
        assert!(sheet.rules.is_empty(), "no qualified rules");
        assert_eq!(sheet.keyframes.len(), 1);
        let kf = &sheet.keyframes[0];
        assert_eq!(kf.name, "spin");
        assert_eq!(kf.keyframes.len(), 3);
        assert_eq!(kf.keyframes[0].offset, 0.0);
        assert_eq!(kf.keyframes[1].offset, 0.5);
        assert_eq!(kf.keyframes[2].offset, 1.0);
        assert_eq!(kf.keyframes[0].declarations[0].name, "opacity");
    }

    #[test]
    fn keyframes_multi_selector_expands() {
        let sheet = parse_stylesheet("@keyframes k{0%,50%{opacity:0}100%{opacity:1}}");
        let kf = &sheet.keyframes[0];
        assert_eq!(kf.keyframes.len(), 3);
        assert_eq!(kf.keyframes[0].offset, 0.0);
        assert_eq!(kf.keyframes[1].offset, 0.5);
        assert_eq!(kf.keyframes[2].offset, 1.0);
        // The 0%,50% block's declarations were cloned to both keyframes.
        assert_eq!(kf.keyframes[0].declarations[0].name, "opacity");
        assert_eq!(kf.keyframes[1].declarations[0].name, "opacity");
    }

    #[test]
    fn keyframes_quoted_name_and_recovers() {
        let sheet =
            parse_stylesheet("@keyframes \"my anim\"{from{opacity:0}to{opacity:1}} div{color:red}");
        assert_eq!(sheet.keyframes.len(), 1);
        assert_eq!(sheet.keyframes[0].name, "my anim");
        // The following rule is still captured.
        assert_eq!(sheet.rules.len(), 1);
        assert_eq!(fmt_selector(&sheet.rules[0].selectors[0]), "div");
    }

    // --- E24-M2: @supports capture ---

    use model::SupportsCondition;

    #[test]
    fn supports_decl_condition() {
        let sheet = parse_stylesheet("@supports (display: grid) { p { color: red } }");
        assert!(sheet.rules.is_empty());
        assert_eq!(sheet.supports_blocks.len(), 1);
        let sb = &sheet.supports_blocks[0];
        assert_eq!(sb.source_index, 0);
        match &sb.condition {
            SupportsCondition::Decl(d) => {
                assert_eq!(d.name, "display");
                assert_eq!(d.value.raw, "grid");
                assert!(!d.important);
            }
            other => panic!("expected Decl, got {other:?}"),
        }
        assert_eq!(sb.rules.len(), 1);
        assert_eq!(fmt_selector(&sb.rules[0].selectors[0]), "p");
    }

    #[test]
    fn supports_not_condition() {
        let sheet = parse_stylesheet("@supports not (display: grid) { p { x: 1 } }");
        match &sheet.supports_blocks[0].condition {
            SupportsCondition::Not(inner) => match inner.as_ref() {
                SupportsCondition::Decl(d) => assert_eq!(d.name, "display"),
                other => panic!("expected Decl inside Not, got {other:?}"),
            },
            other => panic!("expected Not, got {other:?}"),
        }
    }

    #[test]
    fn supports_and_or_conditions() {
        let sheet = parse_stylesheet("@supports (a: 1) and (b: 2) and (c: 3) { p { x: 1 } }");
        match &sheet.supports_blocks[0].condition {
            SupportsCondition::And(parts) => assert_eq!(parts.len(), 3),
            other => panic!("expected And, got {other:?}"),
        }
        let sheet2 = parse_stylesheet("@supports (a: 1) or (b: 2) { p { x: 1 } }");
        match &sheet2.supports_blocks[0].condition {
            SupportsCondition::Or(parts) => assert_eq!(parts.len(), 2),
            other => panic!("expected Or, got {other:?}"),
        }
    }

    #[test]
    fn supports_nested_parens() {
        // `not ((a:1) and (b:2))` — nested condition inside the parens.
        let sheet = parse_stylesheet("@supports not ((a: 1) and (b: 2)) { p { x: 1 } }");
        match &sheet.supports_blocks[0].condition {
            SupportsCondition::Not(inner) => match inner.as_ref() {
                SupportsCondition::And(parts) => assert_eq!(parts.len(), 2),
                other => panic!("expected And inside Not, got {other:?}"),
            },
            other => panic!("expected Not, got {other:?}"),
        }
    }

    #[test]
    fn supports_mixed_and_or_unknown() {
        // Mixed `and`/`or` without parens is invalid → Unknown (never matches),
        // but the block's rules are still captured.
        let sheet = parse_stylesheet("@supports (a: 1) and (b: 2) or (c: 3) { p { x: 1 } }");
        assert!(matches!(
            sheet.supports_blocks[0].condition,
            SupportsCondition::Unknown
        ));
        assert_eq!(sheet.supports_blocks[0].rules.len(), 1);
    }

    #[test]
    fn supports_selector() {
        let known = |sel: &str| {
            let sheet = parse_stylesheet(&format!("@supports selector({sel}) {{ p {{ x: 1 }} }}"));
            matches!(&sheet.supports_blocks[0].condition, SupportsCondition::And(l) if l.is_empty())
        };
        for yes in ["a:hover", ":focus-visible", ":has(> p)", "a::before", ":not(.x) > b"] {
            assert!(known(yes), "{yes}");
        }
        for no in [":nonsense", ":not(:nonsense)", "a >", "", ":has()", "::nonsense", "::column"] {
            assert!(!known(no), "{no}");
        }
    }

    #[test]
    fn supports_important_stripped_into_flag() {
        let sheet = parse_stylesheet("@supports (color: red !important) { p { x: 1 } }");
        match &sheet.supports_blocks[0].condition {
            SupportsCondition::Decl(d) => {
                assert!(d.important);
                assert_eq!(d.value.raw, "red");
            }
            other => panic!("expected Decl, got {other:?}"),
        }
    }

    #[test]
    fn supports_recovers_after_block() {
        let sheet = parse_stylesheet("@supports (a: 1) { p { x: 1 } } div { color: blue }");
        assert_eq!(sheet.supports_blocks.len(), 1);
        assert_eq!(sheet.supports_blocks[0].source_index, 0);
        assert_eq!(sheet.rules.len(), 1);
        assert_eq!(fmt_selector(&sheet.rules[0].selectors[0]), "div");
    }

    // --- E24-M2: @layer capture ---

    fn layers(sheet: &Stylesheet) -> Vec<String> {
        let mut order = Vec::new();
        sheet.order_layers(&mut order, |_| true);
        order
    }

    #[test]
    fn layer_ordering_statement() {
        let sheet = parse_stylesheet("@layer base, theme; p { color: red }");
        assert_eq!(layers(&sheet), vec!["base", "theme"]);
        assert!(sheet.layer_blocks.is_empty());
        assert_eq!(sheet.rules.len(), 1);
    }

    #[test]
    fn layer_block_captured_and_registered() {
        let sheet = parse_stylesheet("@layer theme { p { color: red } }");
        assert_eq!(layers(&sheet), vec!["theme"]);
        assert_eq!(sheet.layer_blocks.len(), 1);
        let lb = &sheet.layer_blocks[0];
        assert_eq!(lb.name, "theme");
        assert_eq!(lb.source_index, 0);
        assert_eq!(lb.rules.len(), 1);
        assert_eq!(fmt_selector(&lb.rules[0].selectors[0]), "p");
    }

    #[test]
    fn layer_first_appearance_wins_in_order() {
        // The statement fixes the order; later blocks don't re-register.
        let sheet = parse_stylesheet(
            "@layer base, theme; @layer theme { p { x: 1 } } @layer base { a { x: 1 } }",
        );
        assert_eq!(layers(&sheet), vec!["base", "theme"]);
        assert_eq!(sheet.layer_blocks.len(), 2);
        assert_eq!(sheet.layer_blocks[0].name, "theme");
        assert_eq!(sheet.layer_blocks[1].name, "base");
    }

    #[test]
    fn layers_in_layers_and_without_a_name() {
        // E151-M16. (A block of two names is invalid.)
        for (css, blocks, order) in [
            ("@layer { p { x: 1 } }", 1, "(0)"),
            ("@layer a, b { p { x: 1 } }", 0, ""),
            ("@layer a.b { p { x: 1 } }", 1, "a.b a"),
            (
                "@layer a { @layer c, b; q { x: 1 } @layer b { p { x: 1 } } } @layer a.d;",
                2,
                "a.c a.b a.d a",
            ),
        ] {
            let sheet = parse_stylesheet(&format!("{css} div {{ color: blue }}"));
            assert_eq!(sheet.layer_blocks.len(), blocks, "{css}");
            assert_eq!(layers(&sheet).join(" "), order, "{css}");
            assert_eq!(sheet.rules.len(), 1, "{css}");
            assert_eq!(fmt_selector(&sheet.rules[0].selectors[0]), "div", "{css}");
        }
    }

    /// E151-M16: a layer, a `@media` and a `@supports` in one another, in order, and
    /// what else is in them.
    #[test]
    fn at_rules_in_layers_and_layers_in_them() {
        let sheet = parse_stylesheet(
            "@layer u { a{x:1} @media (width>1px) { b{x:1} @supports (x:1) { c{x:1} } d{x:1} }\
               e{x:1;@media print{y:1}}\
               @keyframes k { from{x:1} } @container (width>1px) { f{x:1} } }\
             @media (width>2px) { @layer u { g{x:1} } @keyframes l { to{x:1} }\
               @container n (width>1px) { h{x:1} } i{x:1} }",
        );
        let blocks: Vec<_> = sheet.layer_blocks.iter().map(|b| {
            let names: Vec<_> = b.rules.iter().map(|r| fmt_selector(&r.selectors[0])).collect();
            (names.join(" "), b.gates.len())
        }).collect();
        let want = [("a", 0), ("b", 1), ("c", 2), ("d", 1), ("e", 0), ("e", 1), ("g", 1)];
        assert_eq!(blocks, want.map(|(n, g)| (n.to_string(), g)));
        assert_eq!((sheet.keyframes.len(), sheet.container_blocks.len()), (2, 2));
        assert_eq!(sheet.container_blocks[1].gates.len(), 1);
        assert_eq!((sheet.media_blocks.len(), layers(&sheet).len()), (1, 1));
    }

    #[test]
    fn at_blocks_share_one_ordinal_counter() {
        // @media, @supports and @layer captured in source order get increasing
        // at_ordinals from ONE counter (the cascade's merge tiebreaker).
        let sheet = parse_stylesheet(
            "@media screen { a { x: 1 } } \
             @supports (a: 1) { b { x: 1 } } \
             @layer l { c { x: 1 } }",
        );
        assert_eq!(sheet.media_blocks[0].at_ordinal, 0);
        assert_eq!(sheet.supports_blocks[0].at_ordinal, 1);
        assert_eq!(sheet.layer_blocks[0].at_ordinal, 2);
    }

    // E62-M1: `@scope (<root>) { … }` is captured into `scope_blocks`.
    #[test]
    fn scope_block_captured() {
        let sheet = parse_stylesheet("@scope (.card) { p { color: red } } div { color: blue }");
        // The top-level `rules` hold only the non-scoped `div` rule.
        assert_eq!(sheet.rules.len(), 1);
        assert_eq!(fmt_selector(&sheet.rules[0].selectors[0]), "div");
        // One scope block with root=`.card` and one inner `p` rule.
        assert_eq!(sheet.scope_blocks.len(), 1);
        let sb = &sheet.scope_blocks[0];
        assert_eq!(sb.source_index, 0); // opened before any top-level rule
        assert_eq!(sb.root.len(), 1);
        assert_eq!(fmt_selector(&sb.root[0]), ".card");
        assert_eq!(sb.rules.len(), 1);
        assert_eq!(fmt_selector(&sb.rules[0].selectors[0]), "p");
        assert_eq!(sb.rules[0].declarations[0].name, "color");
        // E62-M2: no `to (…)` → empty limit (byte-identical to M1).
        assert!(sb.limit.is_empty());
    }

    // E62-M2: `@scope (<root>) to (<limit>) { … }` captures root + limit.
    #[test]
    fn scope_block_with_limit_captured() {
        let sheet = parse_stylesheet("@scope (.card) to (.content) { p { color: red } }");
        assert_eq!(sheet.scope_blocks.len(), 1);
        let sb = &sheet.scope_blocks[0];
        assert_eq!(sb.root.len(), 1);
        assert_eq!(fmt_selector(&sb.root[0]), ".card");
        assert_eq!(sb.limit.len(), 1);
        assert_eq!(fmt_selector(&sb.limit[0]), ".content");
        assert_eq!(sb.rules.len(), 1);
        assert_eq!(fmt_selector(&sb.rules[0].selectors[0]), "p");
    }

    // E62-M1: a stylesheet without `@scope` leaves `scope_blocks` empty
    // (byte-identical cascade path).
    #[test]
    fn no_scope_block_is_empty() {
        let sheet = parse_stylesheet("p { color: red } div { color: blue }");
        assert!(sheet.scope_blocks.is_empty());
    }

    // E62-M3: prelude-less `@scope { … }` captures a block whose root is the
    // synthetic `:root` selector (MVP: bare `@scope` scopes to the document
    // root).
    #[test]
    fn bare_scope_block_roots_at_root() {
        let sheet = parse_stylesheet("@scope { p { color: red } }");
        assert_eq!(sheet.scope_blocks.len(), 1);
        let sb = &sheet.scope_blocks[0];
        assert_eq!(sb.root.len(), 1);
        assert_eq!(
            compound_of(&sb.root[0]).pseudos.as_slice(),
            &[PseudoClass::Root]
        );
        assert!(sb.limit.is_empty());
        assert_eq!(sb.rules.len(), 1);
        assert_eq!(fmt_selector(&sb.rules[0].selectors[0]), "p");
    }

    // E62-M3: `:scope` inside a scope block parses to `PseudoClass::Scope`.
    #[test]
    fn scope_pseudo_in_scoped_rule_parses() {
        let sheet = parse_stylesheet("@scope (.card) { :scope { color: red } }");
        let sb = &sheet.scope_blocks[0];
        assert_eq!(sb.rules.len(), 1);
        assert_eq!(
            compound_of(&sb.rules[0].selectors[0]).pseudos.as_slice(),
            &[PseudoClass::Scope]
        );
    }

    // E62-M3: the nesting selector `&` parses to `PseudoClass::Scope` (modeled
    // the same as `:scope`); `& p` becomes a `:scope`-rooted descendant rule.
    #[test]
    fn a_has_takes_no_other_and_no_invalid_selector() {
        let rules = |css: &str| parse_stylesheet(css).rules.len();
        for bad in ["a:has(b:has(i))", "a:has(:not(b:has(i)))", "a:has(::before)", "a:has(b, 1)", "a:has()", "a, b:has(> c:has(d))"] {
            assert_eq!(rules(&format!("{bad} {{ top: 0 }} p {{ top: 0 }}")), 1, "{bad}");
        }
        for good in ["a:has(b):has(i)", "a:has(:is(b:has(i), u))", "a:has(b), i:has(u)"] {
            assert_eq!(rules(&format!("{good} {{ top: 0 }} p {{ top: 0 }}")), 2, "{good}");
        }
    }

    // E163-M4: `&` is the parent as a whole, wherever that begins.
    #[test]
    fn nesting_amp_is_the_whole_parent() {
        let last = |css: &str| parse_stylesheet(css).rules.last().unwrap().selectors[0].parts.clone();
        for css in [".a .b { i & { top: 0 } }", ".a > .b { i:has(> &) { top: 0 } }"] {
            assert!(format!("{:?}", last(css)).contains("Is([Selector"), "{css}");
        }
        assert_eq!(last(".a .b { & i { top: 0 } }").len(), 5);
        assert_eq!(last(".a { i & { top: 0 } }").len(), 3);
    }

    #[test]
    fn nesting_amp_parses_as_scope() {
        let sheet = parse_stylesheet("@scope (.card) { & p { color: red } }");
        let sb = &sheet.scope_blocks[0];
        let sel = &sb.rules[0].selectors[0];
        // `& p` → [Compound{:scope}, Descendant, Compound{p}].
        assert_eq!(fmt_selector(sel), " p");
        match &sel.parts[0] {
            SelectorPart::Compound(c) => {
                assert_eq!(c.pseudos.as_slice(), &[PseudoClass::Scope]);
            }
            _ => panic!("expected leading compound"),
        }
    }
}

#[cfg(test)]
mod e107_tests {
    use super::*;

    fn imports(css: &str) -> Vec<String> {
        parse_stylesheet(css).imports.into_iter().map(|i| i.url).collect()
    }

    /// E107-M5: `@import` URL forms, the trailing layer / supports / media
    /// parts, and the rules after it still parsed.
    #[test]
    fn import_urls() {
        let sheet = parse_stylesheet(
            "@charset \"utf-8\"; @import \"a.css\"; @import url(b.css); \
             @import url( 'c d.css' ) screen; @import url(\"e.css\") layer(base) \
             supports(display: grid) not print; @import 'f.css' layer; p { color: red }",
        );
        let urls: Vec<_> = sheet.imports.iter().map(|i| i.url.as_str()).collect();
        assert_eq!(urls, ["a.css", "b.css", "c d.css", "e.css", "f.css"]);
        // E151-M16: with what is after the URL.
        let rest: Vec<_> = sheet.imports.iter().map(|i| (i.layer.as_deref(), i.gates.len())).collect();
        assert_eq!(rest[..4], [(None, 0), (None, 0), (None, 1), (Some("base"), 2)]);
        assert!(rest[4].0.is_some_and(|l| l != "base") && rest[4].1 == 0);
        assert_eq!(sheet.rules.len(), 1);
        assert_eq!(
            imports("@import url(//h.test/x.css?a=1&b=2);"),
            ["//h.test/x.css?a=1&b=2"]
        );
    }

    #[test]
    fn import_dropped_when_invalid_or_print() {
        assert!(imports("@import \"a.css\" print;").is_empty());
        assert!(imports("@import \"a.css\" only print, tv;").is_empty());
        assert_eq!(imports("@import \"a.css\" print, screen;"), ["a.css"]);
        // Only at the top: after a style rule or another at-rule it is ignored.
        assert!(imports("p {} @import \"a.css\";").is_empty());
        assert!(imports("@media screen {} @import \"a.css\";").is_empty());
        assert!(imports("@namespace svg url(x); @import \"a.css\";").is_empty());
        assert_eq!(imports("@layer a, b; @import \"a.css\";"), ["a.css"]);
        // No URL, or a block → invalid; the next rule survives.
        let sheet = parse_stylesheet("@import foo; @import \"a.css\" { p {} } div { color: red }");
        assert!(sheet.imports.is_empty());
        assert_eq!(sheet.rules.len(), 1);
    }

    /// `@namespace` does not eat the following rules.
    #[test]
    fn namespace_skipped() {
        let sheet = parse_stylesheet(
            "@namespace url(http://www.w3.org/1999/xhtml); \
             @namespace svg url(\"http://www.w3.org/2000/svg\"); p { color: red } div {}",
        );
        assert_eq!(sheet.rules.len(), 2);
        assert_eq!(sheet.rules[0].declarations[0].name, "color");
    }

    #[test]
    fn media_features_parse() {
        let f = |q: &str| parse_media_query(q).conditions[0].features.clone();
        assert_eq!(
            f("(min-resolution: 192dpi)"),
            [MediaFeature::MinResolution(2.0)]
        );
        assert_eq!(f("(update: none)"), [MediaFeature::Fixed(false)]);
        let [MediaFeature::Range(r)] = &f("(max-device-width: 1in)")[..] else {
            panic!()
        };
        assert_eq!(r.axis, RangeAxis::DeviceWidth);
        assert_eq!(r.upper.map(|b| b.value), Some(96.0));
        assert_eq!(r.lower, None);
        let [MediaFeature::Range(r)] = &f("(16/9 <= aspect-ratio)")[..] else {
            panic!()
        };
        assert_eq!(r.lower.map(|b| b.value), Some(16.0 / 9.0));
        assert_eq!(f("(width < color)"), [MediaFeature::Unknown]);
        assert_eq!(f("(aspect-ratio: 1/0)"), [MediaFeature::Unknown]);
        assert_eq!(
            parse_media_query("only screen").conditions[0].media_type,
            MediaType::Screen
        );
    }
}
