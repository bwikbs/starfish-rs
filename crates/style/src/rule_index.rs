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

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use starfish_css::{
    Combinator, Compound, PseudoElement, Rule, Selector, SelectorPart, Specificity,
    TransitionPseudo,
};
use starfish_dom::{Document, NodeId};

use crate::cascade::Origin;
use crate::matching::{in_scope, matches_memo, HasMemo};

/// One selector: `(sheet, rule within sheet, selector within rule, index into
/// `RuleIndex::ancestor_reqs`)`. Ordering by this tuple is the cascade's
/// precedence-base order (the last field is unique per selector).
type Entry = (u32, u32, u32, u32);

/// A matched rule: `(sheet, rule within sheet, max matching specificity, how near its
/// `@scope` is)`.
pub(crate) type RuleMatch = (u32, u32, Specificity, u32);

/// The compound `matching::matches` starts from.
fn subject(sel: &Selector) -> Option<&Compound> {
    sel.parts.iter().rev().find_map(|p| match p {
        SelectorPart::Compound(c) => Some(c),
        SelectorPart::Combinator(_) => None,
    })
}

#[derive(Default)]
struct Buckets {
    by_id: HashMap<String, Vec<Entry>>,
    by_class: HashMap<String, Vec<Entry>>,
    by_tag: HashMap<String, Vec<Entry>>,
    universal: Vec<Entry>,
}

impl Buckets {
    fn insert(&mut self, sel: &Selector, e: Entry, uses: &HashMap<&str, u32>) {
        match subject(sel) {
            Some(c) if !c.ids.is_empty() => self.by_id.entry(c.ids[0].clone()).or_default().push(e),
            // E171-M5: by the class the fewest selectors have: `.dir.a1`, `.dir.a2`, … would
            // all be tried for each element that is a `.dir`.
            Some(c) if !c.classes.is_empty() => {
                let rare = c.classes.iter().min_by_key(|c| uses.get(c.as_str()));
                self.by_class.entry(rare.cloned().unwrap_or_default()).or_default().push(e)
            }
            Some(c) if c.tag.is_some() => {
                let tag = c.tag.clone().unwrap_or_default();
                self.by_tag.entry(tag).or_default().push(e)
            }
            _ => self.universal.push(e),
        }
    }

    /// The non-empty buckets holding every selector that could match
    /// `element`. Each is sorted (entries are pushed in `Entry` order); a
    /// repeated class (`class="a a"`) yields its bucket twice.
    // E93-M3: buckets instead of one merged, sorted copy — `matches` sorts its
    // (far fewer) matches instead.
    fn candidates(&self, doc: &Document, element: NodeId) -> Vec<&[Entry]> {
        let class = match self.by_class.is_empty() {
            true => "",
            false => doc.get_attribute(element, "class").unwrap_or(""),
        };
        std::iter::once(Some(&self.universal))
            .chain([doc
                .get_attribute(element, "id")
                .and_then(|id| self.by_id.get(id))])
            .chain(class.split_ascii_whitespace().map(|c| self.by_class.get(c)))
            .chain([doc.tag_name(element).and_then(|t| self.by_tag.get(t))])
            .flatten()
            .filter(|v| !v.is_empty())
            .map(Vec::as_slice)
            .collect()
    }
}

/// Hash of one id (`b'#'`), class (`b'.'`) or tag (`b't'`) feature.
// E93-M3: FNV-1a instead of SipHash (hashed per ancestor feature; a collision
// only keeps a candidate).
fn feature_hash(kind: u8, name: &str) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in std::iter::once(kind).chain(name.bytes()) {
        h = (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3);
    }
    h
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

/// E93-M3: per-`style_tree`-call memo of each node's "inclusive" features —
/// the id / class / tag hashes of it and every element ancestor (the nodes
/// `matching::match_from` walks for `>` and descendant), sorted + deduped —
/// built down the tree from the parent's entry, so an element's ancestor set
/// is its parent's entry, shared by its own and its pseudos' matching.
// E94-M5: plus the call's `:has()` memo (`.1`), over the same sheets.
#[derive(Default)]
pub(crate) struct AncestorMemo(RefCell<Vec<Option<Rc<[u64]>>>>, HasMemo);

impl AncestorMemo {
    /// The features of `element`'s element ancestors.
    fn ancestors(&self, doc: &Document, element: NodeId) -> Rc<[u64]> {
        match doc.parent(element) {
            Some(p) => self.inclusive(doc, p),
            None => Rc::from([]),
        }
    }

    fn inclusive(&self, doc: &Document, n: NodeId) -> Rc<[u64]> {
        // Walk up to the nearest memoized node, then fill the chain back down.
        let mut chain = Vec::new();
        let mut base: Rc<[u64]> = Rc::from([]);
        {
            let memo = self.0.borrow();
            let mut cur = Some(n);
            while let Some(c) = cur {
                if let Some(Some(v)) = memo.get(c.index() as usize) {
                    base = v.clone();
                    break;
                }
                chain.push(c);
                cur = doc.parent(c);
            }
        }
        let mut memo = self.0.borrow_mut();
        for c in chain.into_iter().rev() {
            if let Some(tag) = doc.tag_name(c) {
                let mut v = base.to_vec();
                let class = doc.get_attribute(c, "class").unwrap_or("");
                let own = [feature_hash(b't', tag)]
                    .into_iter()
                    .chain(doc.get_attribute(c, "id").map(|id| feature_hash(b'#', id)))
                    .chain(
                        class
                            .split_ascii_whitespace()
                            .map(|c| feature_hash(b'.', c)),
                    );
                for h in own {
                    if let Err(i) = v.binary_search(&h) {
                        v.insert(i, h); // keeps `v` sorted + deduped
                    }
                }
                base = v.into();
            }
            let i = c.index() as usize;
            if memo.len() <= i {
                memo.resize(i + 1, None);
            }
            memo[i] = Some(base.clone());
        }
        base
    }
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
    pub(crate) fn new(sheets: &[(Origin, Vec<(&Rule, u32)>)]) -> Self {
        let mut index = RuleIndex {
            element: Buckets::default(),
            pseudo: Vec::new(),
            ancestor_reqs: Vec::new(),
        };
        // In how many subjects each class is.
        let mut uses: HashMap<&str, u32> = HashMap::new();
        let selectors = sheets.iter().flat_map(|(_, rules)| rules).flat_map(|(r, _)| &r.selectors);
        for class in selectors.filter_map(subject).flat_map(|c| &c.classes) {
            *uses.entry(class).or_default() += 1;
        }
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
                    buckets.insert(sel, e, &uses);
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
        // E93-M3: the call's ancestor-feature memo.
        memo: &AncestorMemo,
    ) -> Vec<RuleMatch> {
        if doc.in_transition(element) {
            return if pe.is_none() { self.in_transition(doc, element, sheets) } else { Vec::new() };
        }
        let buckets = match pe {
            None => &self.element,
            Some(pe) => match self.pseudo.iter().find(|(p, _)| p == pe) {
                Some((_, b)) => b,
                None => return Vec::new(),
            },
        };
        let mut out: Vec<RuleMatch> = Vec::new();
        let mut anc: Option<Rc<[u64]>> = None; // looked up on first need
        let parts = buckets.candidates(doc, element);
        for &(si, ri, sj, ai) in parts.iter().copied().flatten() {
            let reqs = &self.ancestor_reqs[ai as usize];
            if !reqs.is_empty() {
                let anc = anc.get_or_insert_with(|| memo.ancestors(doc, element));
                if reqs.iter().any(|r| anc.binary_search(r).is_err()) {
                    continue;
                }
            }
            let rule = sheets[si as usize].1[ri as usize].0;
            let sel = &rule.selectors[sj as usize];
            // (What `:has()` finds is kept for the elements of any scope.)
            let hm = Some(&memo.1).filter(|_| rule.scope.is_none());
            if let Some(near) = in_scope(doc, element, None, rule, || matches_memo(doc, element, sel, hm)) {
                out.push((si, ri, sel.specificity, near));
            }
        }
        // E93-M3: one bucket is already in (sheet, rule) order; several are
        // interleaved. Then keep one entry per rule with its max specificity.
        if parts.len() > 1 {
            out.sort_unstable();
        }
        out.dedup_by(|later, kept| {
            let same = (later.0, later.1) == (kept.0, kept.1);
            if same {
                (kept.2, kept.3) = (kept.2, kept.3).max((later.2, later.3));
            }
            same
        });
        out
    }

    /// E234-M2: the rules for a pseudo-element of the view transition.
    fn in_transition(&self, doc: &Document, node: NodeId, sheets: &[(Origin, Vec<(&Rule, u32)>)]) -> Vec<RuleMatch> {
        let root = doc.originating(node);
        let mut out: Vec<RuleMatch> = Vec::new();
        for (pe, buckets) in &self.pseudo {
            let PseudoElement::Transition(t) = pe else { continue };
            if !is_transition(doc, node, t) {
                continue;
            }
            for &(si, ri, sj, _) in buckets.candidates(doc, root).into_iter().flatten() {
                let rule = sheets[si as usize].1[ri as usize].0;
                let sel = &rule.selectors[sj as usize];
                if let Some(near) = in_scope(doc, root, None, rule, || matches_memo(doc, root, sel, None)) {
                    out.push((si, ri, sel.specificity, near));
                }
            }
        }
        // (One rule once, as above.)
        out.sort_unstable_by_key(|m| (m.0, m.1, std::cmp::Reverse((m.2, m.3))));
        out.dedup_by_key(|m| (m.0, m.1));
        out
    }
}

/// E234-M2: whether `node` is such a pseudo-element.
fn is_transition(doc: &Document, node: NodeId, t: &TransitionPseudo) -> bool {
    let attr = |name| doc.get_attribute(node, name).unwrap_or("");
    doc.tag_name(node) == Some(t.tag)
        && t.name.as_ref().is_none_or(|n| n == attr("name"))
        && t.classes.iter().all(|c| attr("class").split(' ').any(|own| own == c))
        && (!t.only_child || doc.prev_sibling(node).is_none() && doc.next_sibling(node).is_none())
}

#[cfg(test)]
mod e91_tests {
    use super::*;
    use crate::matching::matches;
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
                    out.push((si as u32, ri as u32, b, 0));
                }
            }
        }
        out
    }

    /// E171-M5: a class that most selectors have does not make them all candidates.
    #[test]
    fn selectors_are_found_by_their_rarest_class() {
        let sheet = parse_stylesheet(".all.a {} .all.b, .c.all {} .all {}");
        let sheets = [(Origin::Author, sheet.rules.iter().zip(0..).collect::<Vec<_>>())];
        let doc = parse("<p class='all a'></p>");
        let p = elements(&doc).into_iter().find(|&n| doc.tag_name(n) == Some("p")).unwrap();
        let index = RuleIndex::new(&sheets);
        let tried: usize = index.element.candidates(&doc, p).iter().map(|b| b.len()).sum();
        assert_eq!(tried, 2);
        assert_eq!(index.matches(&doc, p, &sheets, None, &AncestorMemo::default()).len(), 2);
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
        let memo = AncestorMemo::default();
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
                assert_eq!(index.matches(&doc, el, &sheets, pe.as_ref(), &memo), want);
            }
        }
        assert!(nonempty > 20, "the sheet should actually match things");
    }
}

#[cfg(test)]
mod e94_tests {
    use super::*;
    use crate::matching::matches;
    use starfish_css::parse_stylesheet;
    use starfish_html::parse;

    // E94-M5: one memo shared by every element and side gives the same
    // `:has()` answers as matching each selector from scratch.
    #[test]
    fn has_memo_matches_unmemoised() {
        let doc = parse(
            "<div class=c><table class=t><tr><th>a</th><th class=x>b</th></tr></table></div>\
             <div class=c><table class=t><tr><th>c</th></tr></table><p class=y>d</p></div>\
             <ul><li class=x>1</li><li>2<b class=x>3</b></li><li class=y>4</li></ul>",
        );
        let author = parse_stylesheet(
            ".c .t:has(.x) th, .c:has(> .y) table, li:has(+ .y), li:has(~ .y)::before, \
             ul:has(li .x) li, :not(.c):has(.x) > *, :is(.t:has(th)) tr { color: red; \
             content: 'x' } .t:has(.nope) th { color: blue }",
        );
        let sheets = vec![(
            Origin::Author,
            author
                .rules
                .iter()
                .map(|r| (r, crate::UNLAYERED))
                .collect::<Vec<_>>(),
        )];
        let index = RuleIndex::new(&sheets);
        let memo = AncestorMemo::default();
        let mut stack = vec![doc.root()];
        let mut hits = 0;
        while let Some(el) = stack.pop() {
            stack.extend(doc.children(el));
            if doc.tag_name(el).is_none() {
                continue;
            }
            for pe in [None, Some(PseudoElement::Before)] {
                let got = index.matches(&doc, el, &sheets, pe.as_ref(), &memo);
                let want: Vec<RuleMatch> = sheets[0]
                    .1
                    .iter()
                    .enumerate()
                    .filter_map(|(ri, (rule, _))| {
                        let spec = rule
                            .selectors
                            .iter()
                            .filter(|s| s.pseudo_element() == pe.as_ref() && matches(&doc, el, s))
                            .map(|s| s.specificity)
                            .max()?;
                        Some((0, ri as u32, spec, 0))
                    })
                    .collect();
                hits += got.len();
                assert_eq!(got, want);
            }
        }
        assert!(hits > 5, "the sheet should actually match things");
        assert!(!memo.1.borrow().is_empty(), "the memo is used");
    }
}
