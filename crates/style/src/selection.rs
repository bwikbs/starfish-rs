//! E101-M2: the `::selection` highlight colours. `::selection` rules are
//! not part of the cascade (no element pays for them): the painter asks for
//! an element's highlight colours when it paints a selection.

use starfish_css::{parse_color, PseudoElement, Rgba, Stylesheet};
use starfish_dom::{Document, NodeId};

/// The (`color`, `background-color`) the author's `::selection` rules give
/// the selected text of `element` — its own, else the nearest ancestor's
/// with one (highlight styles inherit). `None`: no rule applies.
// shortcut: top-level rules in source order only — no specificity,
// `!important`, layers or `@media` blocks, and plain colours only (no
// `currentcolor` / `var()`); cascade it as a pseudo when a page needs more.
pub fn selection_colors(
    doc: &Document,
    sheets: &[Stylesheet],
    element: NodeId,
) -> Option<(Option<Rgba>, Option<Rgba>)> {
    let rules: Vec<_> = sheets
        .iter()
        .flat_map(|s| &s.rules)
        .filter(|r| r.queries.is_none() && r.selectors.iter().any(is_selection))
        .collect();
    if rules.is_empty() {
        return None;
    }
    std::iter::successors(Some(element), |&n| doc.parent(n)).find_map(|n| {
        let (mut found, mut color, mut background) = (false, None, None);
        for rule in &rules {
            let applies = |s| is_selection(s) && crate::matching::in_scope(doc, n, None, rule, || crate::matches(doc, n, s)).is_some();
            if !rule.selectors.iter().any(applies) {
                continue;
            }
            found = true;
            for d in &rule.declarations {
                let value = parse_color(d.value.raw.trim());
                match d.name.as_str() {
                    "color" => color = value.or(color),
                    "background-color" | "background" => background = value.or(background),
                    _ => {}
                }
            }
        }
        found.then_some((color, background))
    })
}

fn is_selection(s: &starfish_css::Selector) -> bool {
    s.pseudo_element() == Some(&PseudoElement::Selection)
}

#[cfg(test)]
mod e101_tests {
    use super::*;

    #[test]
    fn selection_rules_give_the_highlight_colours_and_stay_out_of_the_cascade() {
        let doc = starfish_html::parse(
            "<body><p id=p>a <b id=b>b</b></p><div id=d>c</div><i id=i>d</i>",
        );
        let id = |id: &str| {
            let mut ids = (0..doc.node_count()).map(NodeId::from_index);
            ids.find(|n| doc.get_attribute(*n, "id") == Some(id)).unwrap()
        };
        let sheet = starfish_css::parse_stylesheet(
            "p::selection { color: red; background-color: #00f }\
             div::selection { background: lime } p { color: black }",
        );
        let sheets = [sheet];
        let red = parse_color("red");
        // Its own rule, an ancestor's, one property only, none.
        assert_eq!(selection_colors(&doc, &sheets, id("p")), Some((red, parse_color("#00f"))));
        assert_eq!(selection_colors(&doc, &sheets, id("b")), Some((red, parse_color("blue"))));
        assert_eq!(selection_colors(&doc, &sheets, id("d")), Some((None, parse_color("lime"))));
        assert_eq!(selection_colors(&doc, &sheets, id("i")), None);
        // The rule does not style the element itself.
        let styled = crate::style_tree(&doc, &sheets);
        assert_eq!(Some(styled.computed(id("p")).color), parse_color("black"));
    }
}
