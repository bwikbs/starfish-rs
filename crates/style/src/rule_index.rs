//! E91-M4: rule index for selector matching. Built once per sheet set (with
//! the `CascadeCache`), it buckets every selector by its subject (rightmost)
//! compound's id / class / tag (else universal), separately per pseudo-element,
//! so an element tests only the selectors that can possibly match it.
//!
//! Exactness: the matcher compares id, class (ASCII-whitespace split) and tag
//! by exact string equality and ANDs them with everything else in the compound,
//! so a selector keyed on one of them can only match an element carrying that
//! exact value — the bucket lookup never drops a match.
//!
//! Each selector also records the id / class / tag hashes its ancestor
//! compounds require (those joined to the subject by descendant / child
//! combinators only); a candidate is rejected without walking the tree when
//! the element's ancestors lack one. A hash collision only keeps a candidate.

use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};

use starfish_css::{
    Combinator, Compound, PseudoElement, Rule, Selector, SelectorPart, Specificity,
};
use starfish_dom::{Document, NodeId};

use crate::cascade::Origin;
use crate::matching::matches;

/// One selector: `(sheet, rule within sheet, selector within rule, index into
/// `RuleIndex::ancestor_reqs`)`. Ordering by this tuple is the cascade's
/// precedence-base order (the last field is unique per selector).
type Entry = (u32, u32, u32, u32);

/// A matched rule: `(sheet, rule within sheet, max matching specificity)`.
pub(crate) type RuleMatch = (u32, u32, Specificity);

#[derive(Default)]
struct Buckets {
    by_id: HashMap<String, Vec<Entry>>,
    by_class: HashMap<String, Vec<Entry>>,
    by_tag: HashMap<String, Vec<Entry>>,
    universal: Vec<Entry>,
}

impl Buckets {
    fn insert(&mut self, sel: &Selector, e: Entry) {
        // Same subject compound `matching::matches` starts from.
        let subject = sel.parts.iter().rev().find_map(|p| match p {
            SelectorPart::Compound(c) => Some(c),
            SelectorPart::Combinator(_) => None,
        });
        match subject {
            Some(c) if !c.ids.is_empty() => self.by_id.entry(c.ids[0].clone()).or_default().push(e),
            Some(c) if !c.classes.is_empty() => self
                .by_class
                .entry(c.classes[0].clone())
                .or_default()
                .push(e),
            Some(c) if c.tag.is_some() => {
                let tag = c.tag.clone().unwrap_or_default();
                self.by_tag.entry(tag).or_default().push(e)
            }
            _ => self.universal.push(e),
        }
    }

    /// Every selector that could match `element`, sorted and deduplicated.
    fn candidates(&self, doc: &Document, element: NodeId) -> Vec<Entry> {
        let mut out = self.universal.clone();
        if let Some(id) = doc.get_attribute(element, "id") {
            out.extend(self.by_id.get(id).into_iter().flatten());
        }
        if !self.by_class.is_empty() {
            let class = doc.get_attribute(element, "class").unwrap_or("");
            for c in class.split_ascii_whitespace() {
                out.extend(self.by_class.get(c).into_iter().flatten());
            }
        }
        if let Some(tag) = doc.tag_name(element) {
            out.extend(self.by_tag.get(tag).into_iter().flatten());
        }
        out.sort_unstable();
        out.dedup(); // a repeated class (`class="a a"`) yields its bucket twice
        out
    }
}

/// Hash of one id (`b'#'`), class (`b'.'`) or tag (`b't'`) feature.
fn feature_hash(kind: u8, name: &str) -> u64 {
    let mut h = DefaultHasher::new();
    (kind, name).hash(&mut h);
    h.finish()
}

fn push_compound_features(c: &Compound, out: &mut Vec<u64>) {
    out.extend(c.ids.iter().map(|i| feature_hash(b'#', i)));
    out.extend(c.classes.iter().map(|c| feature_hash(b'.', c)));
    out.extend(c.tag.iter().map(|t| feature_hash(b't', t)));
}

/// Features every match of `sel` needs on some element ancestor: those of the
/// compounds left of the subject up to the first sibling combinator (each such
/// compound must match an ancestor of the subject). Sorted + deduped.
fn ancestor_requirements(sel: &Selector) -> Box<[u64]> {
    let mut out = Vec::new();
    let mut parts = sel
        .parts
        .iter()
        .rev()
        .skip_while(|p| matches!(p, SelectorPart::Combinator(_)));
    parts.next(); // the subject compound
    for p in parts {
        match p {
            SelectorPart::Combinator(Combinator::Descendant | Combinator::Child) => {}
            SelectorPart::Combinator(_) => break,
            SelectorPart::Compound(c) => push_compound_features(c, &mut out),
        }
    }
    out.sort_unstable();
    out.dedup();
    out.into_boxed_slice()
}

/// The id / class / tag hashes of every element ancestor of `element` (the
/// nodes `matching::match_from` walks for `>` and descendant), sorted.
fn ancestor_features(doc: &Document, element: NodeId) -> Vec<u64> {
    let mut out = Vec::new();
    let mut cur = doc.parent(element);
    while let Some(a) = cur {
        if let Some(tag) = doc.tag_name(a) {
            out.push(feature_hash(b't', tag));
            if let Some(id) = doc.get_attribute(a, "id") {
                out.push(feature_hash(b'#', id));
            }
            let class = doc.get_attribute(a, "class").unwrap_or("");
            out.extend(
                class
                    .split_ascii_whitespace()
                    .map(|c| feature_hash(b'.', c)),
            );
        }
        cur = doc.parent(a);
    }
    out.sort_unstable();
    out.dedup();
    out
}

pub(crate) struct RuleIndex {
    /// Selectors without a pseudo-element (the element's own cascade).
    element: Buckets,
    /// Selectors per subject pseudo-element (few kinds → linear lookup).
    pseudo: Vec<(PseudoElement, Buckets)>,
    /// Per selector (`Entry.3`): its `ancestor_requirements`.
    ancestor_reqs: Vec<Box<[u64]>>,
}

impl RuleIndex {
    // shortcut: rebuilt on every `style_tree` call (cheap next to matching), cache it with the sheets if it shows in profiles.
    pub(crate) fn new(sheets: &[(Origin, Vec<(&Rule, u32)>)]) -> Self {
        let mut index = RuleIndex {
            element: Buckets::default(),
            pseudo: Vec::new(),
            ancestor_reqs: Vec::new(),
        };
        for (si, (_, rules)) in sheets.iter().enumerate() {
            for (ri, (rule, _)) in rules.iter().enumerate() {
                for (sj, sel) in rule.selectors.iter().enumerate() {
                    let e = (
                        si as u32,
                        ri as u32,
                        sj as u32,
                        index.ancestor_reqs.len() as u32,
                    );
                    index.ancestor_reqs.push(ancestor_requirements(sel));
                    let buckets = match sel.pseudo_element() {
                        None => &mut index.element,
                        Some(pe) => match index.pseudo.iter().position(|(p, _)| p == pe) {
                            Some(i) => &mut index.pseudo[i].1,
                            None => {
                                index.pseudo.push((pe.clone(), Buckets::default()));
                                &mut index.pseudo.last_mut().expect("pushed").1
                            }
                        },
                    };
                    buckets.insert(sel, e);
                }
            }
        }
        index
    }

    /// The rules with a selector whose pseudo-element is `pe` (`None` = the
    /// element itself) matching `element`, each with its max matching
    /// specificity, in precedence-base (sheet, rule) order — exactly what the
    /// full scan over every rule's every selector yields.
    pub(crate) fn matches(
        &self,
        doc: &Document,
        element: NodeId,
        sheets: &[(Origin, Vec<(&Rule, u32)>)],
        pe: Option<&PseudoElement>,
    ) -> Vec<RuleMatch> {
        let buckets = match pe {
            None => &self.element,
            Some(pe) => match self.pseudo.iter().find(|(p, _)| p == pe) {
                Some((_, b)) => b,
                None => return Vec::new(),
            },
        };
        let mut out: Vec<RuleMatch> = Vec::new();
        // shortcut: recomputed per call (element + each pseudo side), thread one per element if it shows in profiles.
        let mut anc: Option<Vec<u64>> = None; // computed on first need
        for (si, ri, sj, ai) in buckets.candidates(doc, element) {
            let reqs = &self.ancestor_reqs[ai as usize];
            if !reqs.is_empty() {
                let anc = anc.get_or_insert_with(|| ancestor_features(doc, element));
                if reqs.iter().any(|r| anc.binary_search(r).is_err()) {
                    continue;
                }
            }
            let sel = &sheets[si as usize].1[ri as usize].0.selectors[sj as usize];
            if !matches(doc, element, sel) {
                continue;
            }
            match out.last_mut() {
                Some(last) if (last.0, last.1) == (si, ri) => last.2 = last.2.max(sel.specificity),
                _ => out.push((si, ri, sel.specificity)),
            }
        }
        out
    }
}

#[cfg(test)]
mod e91_tests {
    use super::*;
    use starfish_css::parse_stylesheet;
    use starfish_html::parse;

    /// The full scan the index replaces (the pre-E91-M4 `compute_matches` /
    /// `cascade_pseudo` loops), in the same output form.
    fn full_scan(
        doc: &Document,
        el: NodeId,
        sheets: &[(Origin, Vec<(&Rule, u32)>)],
        pe: Option<&PseudoElement>,
    ) -> Vec<RuleMatch> {
        let mut out = Vec::new();
        for (si, (_, rules)) in sheets.iter().enumerate() {
            for (ri, (rule, _)) in rules.iter().enumerate() {
                let mut best: Option<Specificity> = None;
                for sel in &rule.selectors {
                    if sel.pseudo_element() == pe && matches(doc, el, sel) {
                        best = Some(best.map_or(sel.specificity, |b| b.max(sel.specificity)));
                    }
                }
                if let Some(b) = best {
                    out.push((si as u32, ri as u32, b));
                }
            }
        }
        out
    }

    fn elements(doc: &Document) -> Vec<NodeId> {
        let mut out = Vec::new();
        let mut stack = vec![doc.root()];
        while let Some(n) = stack.pop() {
            if doc.tag_name(n).is_some() {
                out.push(n);
            }
            stack.extend(doc.children(n));
        }
        out
    }

    #[test]
    fn index_matches_full_scan_on_varied_sheet() {
        let doc = parse(
            "<div id=main class='a b a'><p class=b>x<span id=s class='c'>y</span></p>\
             <ul><li class=a>1</li><li>2</li></ul><svg><foreignObject/><circle class=a/></svg>\
             <input type=text placeholder=p><ol><li>i</li></ol></div>",
        );
        let ua = parse_stylesheet("div { display: block } li { display: list-item } *|* {}");
        let author = parse_stylesheet(
            "#main, .a, p { color: red } .b.a#main > p .c { color: blue } \
             div.a, li:first-child, .a .b { margin: 1px } * { top: 0 } \
             :is(.a, p) { left: 0 } :where(#s) span, :not(.a) { right: 0 } \
             [type=text]::placeholder, input::placeholder { color: gray } \
             li::marker, .a::marker { color: green } p::before, .c::after, ::before { content: 'x' } \
             foreignObject, foreignobject, circle.a, CIRCLE { fill: red } \
             span#s.c, #s#s, .a.b.a { bottom: 0 } div:has(.c), ul li + li { width: 1px } \
             p::first-letter, :hover, #nope, .nope { height: 0 } \
             div p span, #nope span, .nope .c, svg circle, div > ul > li, #main li::marker { z-index: 1 } \
             p ~ ul li, .b + ul .a, .x + .a > p, div ol > li:first-child, :is(.a) .c { order: 1 }",
        );
        fn pairs(rules: &[Rule]) -> Vec<(&Rule, u32)> {
            rules.iter().map(|r| (r, crate::UNLAYERED)).collect()
        }
        let sheets = vec![
            (Origin::UserAgent, pairs(&ua.rules)),
            (Origin::Author, pairs(&author.rules)),
        ];
        let index = RuleIndex::new(&sheets);
        let sides = [
            None,
            Some(PseudoElement::Before),
            Some(PseudoElement::After),
            Some(PseudoElement::Marker),
            Some(PseudoElement::Placeholder),
            Some(PseudoElement::FirstLetter),
        ];
        let mut nonempty = 0;
        for el in elements(&doc) {
            for pe in &sides {
                let want = full_scan(&doc, el, &sheets, pe.as_ref());
                nonempty += usize::from(!want.is_empty());
                assert_eq!(index.matches(&doc, el, &sheets, pe.as_ref()), want);
            }
        }
        assert!(nonempty > 20, "the sheet should actually match things");
    }
}
