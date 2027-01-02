//! E101-M2 / E222-M2: the styles of `::selection` and `::highlight(name)`. Their rules are
//! not part of the cascade (no element pays for them): the painter asks for the style of
//! the elements whose text is highlighted.

use std::collections::HashMap;
use std::rc::Rc;

use starfish_css::{PseudoElement, Rgba, Rule, Stylesheet};
use starfish_dom::{Document, NodeId};

use crate::cascade::{cascade_pseudo, foreign_rules, CascadeCache};
use crate::computed::{ComputedStyle, DecorationBoxes};
use crate::properties::{declaration_valid, EmContext};
use crate::{active_sheets, animate, container, counter_style_map, counters, in_root, scoped, sheet_ids, ua, StyledTree, Viewport};

/// Whether the property applies to a highlight (CSS Pseudo-Elements 4 §3.2).
pub(crate) fn applies(name: &str) -> bool {
    matches!(name, "color" | "background-color" | "background" | "text-shadow" | "-webkit-text-fill-color" | "fill" | "stroke")
        || ["--", "text-decoration", "text-underline", "-webkit-text-stroke", "stroke-"].iter().any(|p| name.starts_with(p))
}

/// Whether it styles a highlight by the size of a container: only the painter asks for that
/// style, when the sizes must be known.
pub(crate) fn asks_size(rule: &Rule) -> bool {
    rule.selectors.iter().any(|s| matches!(s.pseudo_element(), Some(PseudoElement::Selection | PseudoElement::Highlight(_))))
        && rule.declarations.iter().any(|d| d.value.raw.to_ascii_lowercase().contains("cq"))
}

/// The color a highlight has where its rules have none, or say `currentcolor`: it stands for
/// the one of the highlight below, or of the text.
const CURRENT: Rgba = Rgba { r: 1, g: 2, b: 3, a: 4 };

/// What the highlight of an element's text looks like.
#[derive(Debug)]
pub struct Highlight {
    /// `None`: the text keeps its color, or the one of the highlight below.
    pub color: Option<Rgba>,
    /// A rule gives one of the two colors: then it is for both (§3.5).
    pub colored: bool,
    /// Its colors are as `style` gives them.
    own: ComputedStyle,
}

impl Highlight {
    /// The style, where the color below is `current`.
    pub fn style(&self, current: Rgba) -> ComputedStyle {
        let mut s = self.own.clone();
        let color = self.color.unwrap_or(current);
        let set = |c: &mut Rgba| if *c == CURRENT { *c = color };
        set(&mut s.color);
        set(&mut s.background_color);
        s.text_decoration_color.as_mut().map(set);
        s.text_shadow.iter_mut().for_each(|t| set(&mut t.color));
        s
    }
}

fn is_highlight(pe: &PseudoElement) -> bool {
    matches!(pe, PseudoElement::Selection | PseudoElement::Highlight(_))
}

/// E231-M6: the style of a pseudo-element of `node` that has no box, for `getComputedStyle`.
/// `None`: there is no rule for it.
// shortcut: with counters that start here; give it the real ones when a page reads such a
// `content` back.
pub fn boxless_pseudo(doc: &Document, sheets: &[Stylesheet], vp: Viewport, tree: &StyledTree, node: NodeId, pe: &PseudoElement) -> Option<ComputedStyle> {
    with_highlights(doc, sheets, vp, tree, |of| of(node, pe)).map(|h| h.own.clone())
}

/// Gives the styles of highlights.
pub type Highlights<'a> = dyn FnMut(NodeId, &PseudoElement) -> Option<Rc<Highlight>> + 'a;

/// `f` with what gives the styles of highlights in `tree`: those of the element's own rules,
/// on top of what its parent has (they inherit, CSS Pseudo-Elements 4 §3.5). `None` when
/// there is no rule.
pub fn with_highlights<R>(
    doc: &Document,
    author_sheets: &[Stylesheet],
    vp: Viewport,
    tree: &StyledTree,
    f: impl FnOnce(&mut Highlights) -> R,
) -> R {
    let ua = ua::ua_stylesheet(doc.mode() == starfish_dom::DocumentMode::Quirks);
    let active = active_sheets(&ua, author_sheets, vp);
    let cache = CascadeCache::new(&active, sheet_ids(doc, author_sheets));
    let owned: Vec<_> = doc.shadow_hosts().into_iter().filter_map(|h| doc.shadow_root(h)).map(|sr| (sr, scoped::sheets_of(doc, sr))).collect();
    let scoped = scoped::Scoped::new(&ua, &owned, vp, &active);
    let caches = scoped.caches();
    let counter_styles = counter_style_map(author_sheets);
    let rem = animate::root_font_size(doc, tree);
    let vp = in_root(vp, animate::root_style(doc, tree));

    let own = |node: NodeId, pe: &PseudoElement, parent: Option<&Highlight>| -> Option<Highlight> {
        let style = tree.get(node)?;
        let inherits = is_highlight(pe);
        let scope = doc.near_shadow(node).then(|| doc.enclosing_shadow_root(node)).flatten().and_then(|sr| scoped.at(sr));
        let (sheets, cache) = match scope {
            Some(i) => (&scoped.lists[i], &caches[i]),
            None => (&active, &cache),
        };
        let around = container::Around { doc, tree, from: Some(node), rem, vp };
        let foreign = foreign_rules(doc, node, Some(pe), &scoped, Some(around));
        let found = cache.index.matches(doc, node, sheets, Some(pe), &cache.anc);
        if found.is_empty() && foreign.is_empty() {
            return None;
        }
        // What the rules start from: the values of the parent's highlight, and for what has
        // none (`em`, `var()`, `currentcolor`) the element's.
        let mut base = style.clone();
        if inherits {
            base.text_decoration_propagated = DecorationBoxes::NONE;
            let initial = ComputedStyle::initial();
            let from = parent.map_or(&initial, |p| &p.own);
            base.color = parent.and_then(|p| p.color).unwrap_or(CURRENT);
            base.background_color = from.background_color;
            base.text_shadow.clone_from(&from.text_shadow);
            base.text_decoration_line = from.text_decoration_line;
            base.text_decoration_color = from.text_decoration_color;
            base.text_decoration_style = from.text_decoration_style;
            base.text_decoration_thickness = from.text_decoration_thickness;
            base.text_underline_offset = from.text_underline_offset;
        }
        let ctx = EmContext { parent_font_size: style.font_size, root_font_size: rem, viewport: around.viewport(), counter_styles: &counter_styles };
        let mut counters = counters::CounterState::default();
        let (style, _) = *cascade_pseudo(doc, node, pe.clone(), &base, sheets, &cache.index, &cache.anc, ctx, Some(around), &mut counters, &foreign, !inherits)?;
        let rules = found.iter().map(|m| sheets[m.0 as usize].1[m.1 as usize].0).chain(foreign.iter().map(|f| f.rule));
        let mut declared = rules.flat_map(|r| &r.declarations).filter(|d| matches!(&*d.name, "color" | "background" | "background-color"));
        let colored = declared.any(|d| declaration_valid(&d.name, &d.value.raw) != Some(false)) || parent.is_some_and(|p| p.colored);
        Some(Highlight { color: Some(style.color).filter(|c| *c != CURRENT), colored, own: style })
    };

    let mut all: Vec<(PseudoElement, HashMap<NodeId, Option<Rc<Highlight>>>)> = Vec::new();
    f(&mut |node, pe| {
        if !is_highlight(pe) {
            return own(node, pe, None).map(Rc::new);
        }
        let at = all.iter().position(|(p, _)| p == pe).unwrap_or_else(|| {
            all.push((pe.clone(), HashMap::new()));
            all.len() - 1
        });
        let known = &mut all[at].1;
        // From the nearest element that is known, down.
        let mut way = Vec::new();
        let mut last = None;
        for n in std::iter::successors(Some(node), |&n| doc.flat_parent(n)) {
            if let Some(k) = known.get(&n) {
                last = k.clone();
                break;
            }
            way.push(n);
        }
        for n in way.into_iter().rev() {
            last = own(n, pe, last.as_deref()).map(Rc::new).or(last);
            known.insert(n, last.clone());
        }
        last
    })
}

#[cfg(test)]
mod e222_tests {
    use super::*;
    use starfish_css::parse_color;

    const NONE: Rgba = Rgba { r: 0, g: 0, b: 0, a: 0 };

    #[test]
    fn highlights_cascade_inherit_and_stay_out_of_the_elements_styles() {
        let doc = starfish_html::parse("<body><p id=p>a <b id=b>b</b></p><div id=d>c</div><i id=i>d</i>");
        let id = |id: &str| {
            let mut ids = (0..doc.node_count()).map(NodeId::from_index);
            ids.find(|n| doc.get_attribute(*n, "id") == Some(id)).unwrap()
        };
        let sheets = [starfish_css::parse_stylesheet(
            "#p::selection { color: red } p::selection { color: lime; background-color: #00f }\
             div::selection { background: lime } p { color: black; font-size: 20px }\
             b { font-size: 10px; --c: blue } b::highlight(x) { text-underline-offset: 1em; color: var(--c) }\
             p::highlight(x) { text-decoration: underline 2px } ::highlight(a, b), ::highlight(y):hover { color: red }",
        )];
        let vp = Viewport::from_width(800.0);
        let styled = crate::style_tree_vp(&doc, &sheets, vp);
        assert_eq!(Some(styled.computed(id("p")).color), parse_color("black"));
        with_highlights(&doc, &sheets, vp, &styled, |of| {
            let mut get = |i: &str, pe| of(id(i), &pe).map(|h| (h.color, h.style(NONE).background_color));
            let (red, blue, lime) = (parse_color("red"), parse_color("blue"), parse_color("lime"));
            use PseudoElement::Selection;
            let (red, blue, lime) = (red, blue.unwrap(), lime.unwrap());
            // Its own rules by specificity, its parent's, one property only, none.
            assert_eq!(get("p", Selection), Some((red, blue)));
            assert_eq!(get("b", Selection), Some((red, blue)));
            assert_eq!(get("d", Selection), Some((None, lime)));
            assert_eq!(of(id("d"), &Selection).map(|h| (h.style(lime).color, h.colored)), Some((lime, true)));
            let mut get = |i: &str, pe| of(id(i), &pe).map(|h| (h.color, h.style(NONE).background_color));
            assert_eq!(get("i", Selection), None);
            let x = PseudoElement::Highlight("x".into());
            assert_eq!(get("b", x.clone()), Some((Some(blue), NONE)));
            assert_eq!(get("b", PseudoElement::Highlight("X".into())), None);
            let b = of(id("b"), &x).unwrap().style(NONE);
            assert_eq!((b.text_underline_offset, b.text_decoration_thickness), (Some(10.0), Some(2.0)));
        });
    }
}
