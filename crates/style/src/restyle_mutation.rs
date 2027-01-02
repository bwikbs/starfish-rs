//! E103-M2: restyle after a DOM mutation — cascade again only the elements
//! the changed nodes can reach, as `restyle_interaction` does for a change
//! of the interaction state (the walk, `restyle_marked`, is shared).
//!
//! What a changed node reaches is read off the sheets once per call
//! (`Reach`): each class / id / attribute name a selector tests gets the
//! widest position it is tested at —
//!
//! - 0: the subject compound only → the element itself;
//! - 1: a compound left of a descendant / child combinator → its subtree;
//! - 2: a compound left of a sibling combinator → its subtree and its later
//!   siblings' subtrees.
//!
//! A change of an element's child *elements* cascades the element and all of
//! its subtree again (structural pseudo-classes, sibling combinators,
//! inheritance into the new elements); a change of its text only matters to
//! `:empty` and the like, and to a `dir=auto` ancestor. E139-M18: a child that
//! was there before, in the same order, is cascaded again only where a rule
//! reads its place (`Reach::placed`). Whatever is not
//! `:has()` reads below and after its element: with one in the sheets, the
//! ancestors and the earlier siblings of every element that changed are
//! cascaded again too — and, for a `:has()` left of a combinator, the
//! subtrees of those its compound matches. Whatever is not modelled
//! (`slot.assign()`, counters that would shift) returns `None`: the caller styles in full.

use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use starfish_css::{
    Combinator, Compound, PseudoClass, PseudoElement, Rule, Selector, SelectorPart, Stylesheet,
};
use starfish_dom::{Document, Node, NodeId, NodeKind};

use crate::cascade::Origin;
use crate::matching::{compound_matches, nth_matches};
use crate::{
    active_sheets, is_auto_direction, restyle_marked, scoped, ua, RestyleDamage, StyledTree,
    Viewport,
};

/// What the sheets' selectors read besides their subject's own tag (see the
/// module comment for the levels).
/// E163-M3: owned, so that a tree keeps it for as long as the sheets are the same.
#[derive(Debug, Default)]
struct Reach {
    classes: HashMap<String, u8>,
    ids: HashMap<String, u8>,
    attrs: HashMap<String, u8>,
    /// A pseudo-class reading attributes not named in the selector
    /// (`:checked`, `:disabled`, `:lang()`, `:any-link`…).
    other: u8,
    /// A pseudo-class reading the element's text / children
    /// (`:placeholder-shown`, the validity ones — a `<textarea>`'s value).
    content: Option<u8>,
    /// `:empty`.
    empty: Option<u8>,
    /// `:hover` and the like: they follow the hovered node's ancestors.
    state: bool,
    /// `:popover-open` (the UA sheet's): a flag of the document, not a node.
    popover: Option<u8>,
    /// `:modal`, the same.
    modal: Option<u8>,
    /// E205-M1: a `@scope` begins where its sheet is.
    owned: bool,
    /// Some compound has a `:has()`; `in_has`: its arguments are being read.
    has: bool,
    in_has: bool,
    /// The compounds with a `:has()` left of a combinator, without it, each
    /// with its level: an element matching one may restyle that far.
    /// E163-M6: and which of `asks` says whether the answer is another, if only what is in
    /// the element counts.
    has_left: Vec<(Compound, u8, Option<usize>)>,
    /// The `:has()` of those, each once: a page has the same one in many rules.
    asks: Vec<Compound>,
    /// E164-M2: of each, whether it is about nothing but descendants: what is not in an
    /// element is in none in it.
    deep: Vec<bool>,
    /// The argument being read is about more than that.
    outside: bool,
    args: Args,
    /// E139-M18: the compounds that read the element's place among its siblings,
    /// or these, each with its level: an element for which the answer is another
    /// restyles so far.
    placed: Vec<(Compound, Place, u8)>,
    /// E164-M3: those with an `:nth-child(… of S)`, what the last compounds of `S` are, and
    /// the level.
    nth_of: Vec<(Compound, Vec<Compound>, u8)>,
    /// E139-M23: a `:has(+ …)` or `:has(~ …)`, which looks at later siblings.
    beside: bool,
    /// E163-M4: and into them.
    beside_in: bool,
    /// The argument being read begins so.
    from_beside: bool,
    /// A rule reads more of a changed list of children than that.
    whole: bool,
}

/// E163-M3: the reach of the sheets of a tree: the document's and those of the shadow
/// trees around a change, in a viewport.
#[derive(Debug)]
pub(crate) struct KeptReach {
    of: (Vec<starfish_css::SheetId>, Viewport),
    reach: Reach,
}

fn root_element(doc: &Document) -> Option<NodeId> {
    doc.children(doc.root()).into_iter().find(|&n| doc.tag_name(n).is_some())
}

/// The elements with much in them, ancestors first: what it costs to style again in vain.
fn large(doc: &Document) -> Vec<NodeId> {
    let (mut order, mut i) = (Vec::from_iter(root_element(doc)), 0);
    while let Some(&n) = order.get(i) {
        order.extend(doc.children(n).into_iter().filter(|&c| doc.tag_name(c).is_some()));
        i += 1;
    }
    let mut size: HashMap<NodeId, usize> = HashMap::new();
    for &n in order.iter().rev() {
        let own = *size.entry(n).or_default() + 1;
        if let Some(p) = doc.parent(n) {
            *size.entry(p).or_default() += own;
        }
    }
    let root = order.first().copied();
    order.retain(|n| size[n] >= 100 || doc.parent(*n) == root);
    order
}

/// E164-M2: work out for `tree`, the styles of `doc` just made in full, what the next
/// `restyle_mutation` compares with. Without it that one is right, too, but styles more.
pub fn prepare_restyle(doc: &Document, author_sheets: &[Stylesheet], vp: Viewport, tree: &mut StyledTree) {
    let ua = ua::ua_stylesheet(doc.mode() == starfish_dom::DocumentMode::Quirks);
    let active = active_sheets(&ua, author_sheets, vp);
    let of = (std::iter::once(ua.id).chain(author_sheets.iter().map(|s| s.id)).collect(), vp);
    if let Some(reach) = Reach::of(active.iter()) {
        if !reach.asks.is_empty() {
            reach.ask(doc, &large(doc), &mut tree.has_answers);
        }
        tree.reach = Some(Rc::new(KeptReach { of, reach }));
    }
}

/// E154-M5: what the arguments of all `:has()` read: with none of it changed the answers
/// are what they were. (A page with one changes an attribute in each frame.)
#[derive(Debug, Default)]
struct Args {
    classes: HashSet<String>,
    ids: HashSet<String>,
    attrs: HashSet<String>,
    /// A pseudo-class that reads an attribute (`ATTRS`) or the state of a control.
    other: bool,
    /// One that reads the text or the children of an element.
    content: bool,
    /// The place among siblings counts: any other list of children may be an answer.
    places: bool,
    /// The last compounds, without their pseudo-classes: what is found.
    found: Vec<Compound>,
}

/// The attributes pseudo-classes read (`matching::pseudo_matches`, `forms`).
const ATTRS: [&str; 28] = [
    "checked", "command", "commandfor", "contenteditable", "dir", "disabled", "form", "hidden",
    "href", "id", "is", "lang", "max", "maxlength", "min", "minlength", "multiple", "name", "open",
    "pattern", "placeholder", "popover", "readonly", "required", "selected", "step", "type", "value",
];

impl Args {
    /// Whether an element that was `old` and is `new` may be another answer.
    fn read(&self, old: &Node, new: &Node) -> bool {
        let states = match (&old.kind, &new.kind) {
            (NodeKind::Element(a), NodeKind::Element(b)) => a.state != b.state,
            _ => true,
        };
        let names = attrs(old).iter().chain(attrs(new)).map(|a| a.name.as_str());
        let mut other = names.filter(|&n| attr(old, n) != attr(new, n));
        states && (self.other || self.content)
            || other.any(|name| {
                let [was, now] = [old, new].map(|n| attr(n, name).unwrap_or(""));
                self.attrs.contains(name)
                    || (self.other || self.content) && (ATTRS.contains(&name) || name.contains(':'))
                    || match name {
                        "class" => {
                            let mut all = was.split_ascii_whitespace().chain(now.split_ascii_whitespace());
                            all.any(|c| self.classes.contains(c))
                        }
                        "id" => self.ids.contains(was) || self.ids.contains(now),
                        _ => false,
                    }
            })
    }

    /// Whether `n` coming or going, with what is in it, may be another answer.
    fn may_find(&self, doc: &Document, changed: &HashMap<NodeId, Option<Node>>, n: NodeId) -> bool {
        let (top, mut stack) = (n, vec![n]);
        while let Some(n) = stack.pop() {
            // (What went out of it before is not in it any more.)
            let links = |x: &Node| if n == top { x.links()[1..3].to_vec() } else { x.links().to_vec() };
            let other = changed.get(&n).and_then(Option::as_ref).is_some_and(|old| {
                old.kind != doc.node(n).kind || links(old) != links(doc.node(n))
            });
            if other || self.found.iter().any(|c| compound_matches(doc, n, c, None)) {
                return true;
            }
            stack.extend(doc.children(n));
        }
        false
    }
}

/// E139-M23: what a compound asks about the siblings of its element.
#[derive(Debug)]
enum Place {
    /// `:nth-child()` and the like.
    Index(PseudoClass),
    /// The element right before it (`+`).
    Next,
    /// Whether one before it (`~`) matches this, but for its pseudo-classes.
    After(Compound),
}

/// The compound without its pseudo-classes, whose answers may be others now.
fn bare(c: &Compound) -> Compound {
    let mut c = c.clone();
    c.pseudos.clear();
    c
}

/// The last compound, `bare`.
fn last(sel: &Selector) -> Option<Compound> {
    sel.parts.iter().rev().find_map(|p| match p {
        SelectorPart::Compound(c) => Some(bare(c)),
        _ => None,
    })
}

/// The place of each of `list`: from the start and the end, and the same among
/// those of its type (only with `types`), each from 1.
fn places(doc: &Document, list: &[NodeId], types: bool) -> Vec<[i32; 4]> {
    let n = list.len() as i32;
    let mut out: Vec<[i32; 4]> = (0..n).map(|i| [i + 1, n - i, 0, 0]).collect();
    if types {
        // An element keeps its name.
        for (at, back) in [(2, false), (3, true)] {
            let mut seen: HashMap<Option<&str>, i32> = HashMap::new();
            for i in 0..list.len() {
                let i = if back { list.len() - 1 - i } else { i };
                let count = seen.entry(doc.tag_name(list[i])).or_default();
                *count += 1;
                out[i][at] = *count;
            }
        }
    }
    out
}

/// The answer of the structural pseudo-class `p` at a place.
fn at_place(p: &PseudoClass, [start, end, first, last]: [i32; 4]) -> bool {
    match p {
        PseudoClass::FirstChild => start == 1,
        PseudoClass::LastChild => end == 1,
        PseudoClass::OnlyChild => start == 1 && end == 1,
        PseudoClass::NthChild(n) => nth_matches(*n, start),
        PseudoClass::NthLastChild(n) => nth_matches(*n, end),
        PseudoClass::FirstOfType => first == 1,
        PseudoClass::LastOfType => last == 1,
        PseudoClass::OnlyOfType => first == 1 && last == 1,
        PseudoClass::NthOfType(n) => nth_matches(*n, first),
        PseudoClass::NthLastOfType(n) => nth_matches(*n, last),
        _ => false,
    }
}

fn widen(map: &mut HashMap<String, u8>, name: &str, level: u8) {
    match map.get_mut(name) {
        Some(l) => *l = (*l).max(level),
        None => drop(map.insert(name.to_string(), level)),
    }
}

impl Reach {
    /// Of the rules of `lists`; `None`: it is not worked out.
    fn of<'a>(
        lists: impl Iterator<Item = &'a (Origin, Vec<(&'a Rule, u32)>)>,
    ) -> Option<Reach> {
        let mut reach = Reach::default();
        for (_, rules) in lists {
            for (rule, _) in rules {
                for sel in &rule.selectors {
                    reach.selector(sel, 0).ok()?;
                }
                // E163-M2: where a scope begins and ends is about all that is in it.
                for scope in std::iter::successors(rule.scope.as_deref(), |s| s.outer.as_deref()) {
                    reach.owned |= scope.roots.is_none();
                    for sel in scope.roots.iter().flatten().chain(&scope.limits) {
                        reach.selector(sel, 1).ok()?;
                    }
                }
            }
        }
        Some(reach)
    }

    /// E164-M2: ask what `answers` does not have of `of`, ancestors first.
    fn ask(&self, doc: &Document, of: &[NodeId], answers: &mut HashMap<(usize, NodeId), bool>) {
        let root = root_element(doc);
        for &n in of {
            for (rest, _, ask) in &self.has_left {
                if let Some(i) = ask.filter(|i| !answers.contains_key(&(*i, n))) {
                    if compound_matches(doc, n, rest, None) {
                        let nowhere = self.deep[i] && root.is_some_and(|r| answers.get(&(i, r)) == Some(&false));
                        answers.insert((i, n), !nowhere && compound_matches(doc, n, &self.asks[i], None));
                    }
                }
            }
        }
    }

    /// `outer`: the level of the compound `sel` is an argument of.
    fn selector(&mut self, sel: &Selector, outer: u8) -> Result<(), ()> {
        // Right to left: the level grows with the combinators passed.
        let mut level = outer;
        for (i, part) in sel.parts.iter().enumerate().rev() {
            match part {
                SelectorPart::Compound(c) => {
                    let before = &sel.parts[..i];
                    if let [.., left, SelectorPart::Combinator(by)] = before {
                        match (by, left) {
                            (Combinator::NextSibling, _) => self.place(c, Place::Next, level),
                            (Combinator::SubsequentSibling, SelectorPart::Compound(a)) => {
                                self.place(c, Place::After(bare(a)), level)
                            }
                            _ => {}
                        }
                    }
                    self.compound(c, level)?
                }
                SelectorPart::Combinator(Combinator::Descendant | Combinator::Child) => {
                    level = level.max(1)
                }
                SelectorPart::Combinator(
                    Combinator::NextSibling | Combinator::SubsequentSibling,
                ) => level = level.max(2),
            }
        }
        Ok(())
    }

    fn place(&mut self, c: &Compound, place: Place, level: u8) {
        // What an argument of `:has()` finds is below the changed parent, or
        // beside one above it: `has`.
        if !self.in_has {
            self.placed.push((bare(c), place, level));
        }
    }

    fn compound(&mut self, c: &Compound, mut level: u8) -> Result<(), ()> {
        match &c.pseudo_element {
            // E155-M1: the rest of the compound is about the slot.
            Some(PseudoElement::Slotted(list, _)) => {
                for s in list {
                    self.selector(s, level)?;
                }
                level = level.max(1);
            }
            // E229-M1: and of this about the host, which the part is in.
            Some(PseudoElement::Part(_, rest)) => {
                self.compound(rest, level)?;
                level = level.max(1);
            }
            Some(
                PseudoElement::Before
                | PseudoElement::After
                | PseudoElement::Marker
                | PseudoElement::Placeholder
                | PseudoElement::FirstLetter
                | PseudoElement::FirstLine
                | PseudoElement::Selection
                | PseudoElement::Highlight(_)
                | PseudoElement::Transition(_)
                | PseudoElement::Unshown,
            )
            | None => {}
        }
        if self.in_has {
            self.args.classes.extend(c.classes.iter().cloned());
            self.args.ids.extend(c.ids.iter().cloned());
            self.args.attrs.extend(c.attrs.iter().flat_map(|a| a.names()));
        }
        for class in &c.classes {
            widen(&mut self.classes, class, level);
        }
        for id in &c.ids {
            widen(&mut self.ids, id, level);
        }
        for a in &c.attrs {
            a.names().iter().for_each(|n| widen(&mut self.attrs, n, level));
        }
        let lines = Some(PseudoElement::FirstLine);
        self.whole |= c.pseudo_element == lines; // which children are on it
        for p in &c.pseudos {
            if self.in_has {
                use PseudoClass::{Empty, FirstChild, FirstOfType, InRange, Invalid, Is, LastChild};
                use PseudoClass::{LastOfType, Not, NthChild, NthChildOf, NthLastChild, NthLastOfType, NthOfType};
                use PseudoClass::{OnlyChild, OnlyOfType, OutOfRange, PlaceholderShown, Root, Valid, Where};
                // E163-M6: those of an element itself, or of its place. (`:hover` and the like
                // in a `:has()` style in full when they change.)
                use PseudoClass::{Active, Focus, FocusVisible, FocusWithin, Hover, Target};
                use PseudoClass::{AnyLink, Checked, Defined, Modal, Optional, PopoverOpen, Required, State};
                self.outside |= match p {
                    Is(l) | Not(l) | Where(l) => l.iter().any(|s| s.parts.len() > 1),
                    NthChildOf { of, .. } => of.iter().any(|s| s.parts.len() > 1),
                    FirstChild | LastChild | OnlyChild | NthChild(_) | NthLastChild(_) | FirstOfType
                    | LastOfType | OnlyOfType | NthOfType(_) | NthLastOfType(_) | Root | Empty
                    | PlaceholderShown | AnyLink | Checked | Defined | Modal | Optional
                    | PopoverOpen | Required | State(_) | Active | Focus | FocusVisible
                    | FocusWithin | Hover | Target => false,
                    _ => true,
                };
                match p {
                    Is(_) | Not(_) | Where(_) | Root => {}
                    FirstChild | LastChild | OnlyChild | NthChild(_) | NthLastChild(_) | FirstOfType
                    | LastOfType | OnlyOfType | NthOfType(_) | NthLastOfType(_) | NthChildOf { .. } => {
                        self.args.places = true
                    }
                    Empty | PlaceholderShown | Valid | Invalid | InRange | OutOfRange => {
                        (self.args.content, self.args.places) = (true, true)
                    }
                    // (Which `<option>` is chosen, which `<legend>` is the first.)
                    _ => (self.args.other, self.args.places) = (true, true),
                }
            }
            // Exhaustive: a new pseudo-class must say what it reads.
            match p {
                // The element's place among its siblings: a parent whose
                // child elements changed has its whole subtree cascaded.
                PseudoClass::FirstChild
                | PseudoClass::LastChild
                | PseudoClass::OnlyChild
                | PseudoClass::NthChild(_)
                | PseudoClass::NthOfType(_)
                | PseudoClass::FirstOfType
                | PseudoClass::LastOfType
                | PseudoClass::OnlyOfType
                | PseudoClass::NthLastChild(_)
                | PseudoClass::NthLastOfType(_) => self.place(c, Place::Index(p.clone()), level),
                PseudoClass::Root
                | PseudoClass::Scope
                | PseudoClass::Visited
                // (E234-M2: with a transition all is styled.)
                | PseudoClass::ActiveViewTransition(_)
                | PseudoClass::NeverMatch => {}
                PseudoClass::Empty => self.empty = self.empty.max(Some(level)),
                // E154-M3: a form's follows the controls in it.
                // shortcut: only where the selector names it, not `.x:invalid`.
                PseudoClass::Valid | PseudoClass::Invalid
                    if matches!(c.tag.as_deref(), Some("form" | "fieldset")) =>
                {
                    self.has = true;
                    (self.args.content, self.args.places) = (true, true);
                    if level > 0 {
                        self.has_left.push((bare(c), level, None));
                    }
                }
                PseudoClass::PlaceholderShown
                | PseudoClass::Valid
                | PseudoClass::Invalid
                | PseudoClass::InRange
                | PseudoClass::OutOfRange
                | PseudoClass::Optional => {
                    self.content = self.content.max(Some(level));
                    self.other = self.other.max(level);
                }
                PseudoClass::AnyLink
                | PseudoClass::Default
                | PseudoClass::Lang(_)
                | PseudoClass::Dir(_) // E108-M5
                | PseudoClass::Defined // E154-M3
                | PseudoClass::State(_)
                | PseudoClass::Indeterminate // E114-M3
                | PseudoClass::Checked
                | PseudoClass::Disabled
                | PseudoClass::Enabled
                | PseudoClass::Required
                | PseudoClass::ReadOnly
                | PseudoClass::ReadWrite => self.other = self.other.max(level),
                PseudoClass::Hover
                | PseudoClass::Active
                | PseudoClass::Focus
                | PseudoClass::FocusVisible
                | PseudoClass::FocusWithin
                | PseudoClass::Target => self.state = true,
                PseudoClass::Has(list) if list.is_empty() => {} // never matches
                // Its argument matches an element below or after this one
                // (`matching::has_matches_memo`), reading what a selector
                // reads around that element.
                PseudoClass::Has(list) if !self.in_has => {
                    (self.has, self.in_has, self.outside) = (true, true, false);
                    for r in list {
                        self.args.found.extend(last(&r.selector));
                        self.args.places |= r.selector.parts.iter().any(|p| {
                            matches!(
                                p,
                                SelectorPart::Combinator(
                                    Combinator::NextSibling | Combinator::SubsequentSibling
                                )
                            )
                        });
                        self.from_beside = matches!(
                            r.combinator,
                            Combinator::NextSibling | Combinator::SubsequentSibling
                        );
                        self.beside |= self.from_beside;
                        self.beside_in |= self.from_beside && r.selector.parts.len() > 1;
                        self.args.places |= self.beside;
                        self.selector(&r.selector, 0)?;
                    }
                    self.in_has = false;
                    if level > 0 {
                        let mut rest = c.clone();
                        rest.pseudos.retain(|p| {
                            !matches!(p, PseudoClass::Has(_) | PseudoClass::Host(_) | PseudoClass::HostContext(_))
                        });
                        let ask = (!self.outside).then(|| Compound {
                            tag: None,
                            ns: None,
                            universal: true,
                            ids: Vec::new(),
                            classes: Vec::new(),
                            attrs: Vec::new(),
                            pseudos: vec![p.clone()],
                            pseudo_element: None,
                        });
                        let ask = ask.map(|ask| {
                            let known = self.asks.iter().position(|a| *a == ask);
                            known.unwrap_or_else(|| {
                                self.asks.push(ask);
                                self.deep.push(list.iter().all(|r| r.combinator == Combinator::Descendant));
                                self.asks.len() - 1
                            })
                        });
                        self.has_left.push((rest, level, ask));
                    }
                }
                PseudoClass::Not(list) | PseudoClass::Is(list) | PseudoClass::Where(list) => {
                    for s in list {
                        self.selector(s, level)?;
                    }
                }
                PseudoClass::Modal => self.modal = self.modal.max(Some(level)),
                PseudoClass::PopoverOpen => self.popover = self.popover.max(Some(level)),
                // The parser has none in another.
                PseudoClass::Has(_) => return Err(()),
                // E154-M5: what `S` reads counts for all siblings.
                // E163-M4: which are all below what a `:has()` is of, but for this one.
                PseudoClass::NthChildOf { .. } if self.in_has && self.from_beside => return Err(()),
                PseudoClass::NthChildOf { of, .. } if self.in_has => {
                    for s in of {
                        self.selector(s, level)?;
                    }
                }
                PseudoClass::NthChildOf { of, .. } => {
                    self.nth_of.push((bare(c), of.iter().filter_map(last).collect(), level));
                    for s in of {
                        self.selector(s, 3)?;
                    }
                }
                // (`hosts` has those whose slots show other nodes.)
                PseudoClass::Host(None) | PseudoClass::HasSlotted => {}
                PseudoClass::HostContext(list) => {
                    for s in list {
                        self.selector(s, level.max(1))?;
                    }
                }
                PseudoClass::Host(Some(list)) => {
                    for s in list {
                        self.selector(s, level)?;
                    }
                }
            }
        }
        Ok(())
    }
}

/// E155-M1: `n` and all that is in it, shadow trees and what its slots take, too.
fn inside(doc: &Document, n: NodeId) -> Vec<NodeId> {
    let mut all = vec![n];
    let mut i = 0;
    while let Some(&n) = all.get(i) {
        all.extend(doc.children(n));
        all.extend(doc.shadow_root(n));
        all.extend(doc.slot_assigned_nodes(n));
        i += 1;
    }
    all
}

/// The attributes of an element node (none for another kind).
fn attrs(node: &Node) -> &[starfish_dom::Attr] {
    match &node.kind {
        NodeKind::Element(e) => &e.attrs,
        _ => &[],
    }
}

fn attr<'n>(node: &'n Node, name: &str) -> Option<&'n str> {
    let found = attrs(node).iter().find(|a| a.name == name);
    found.map(|a| a.value.as_str())
}

/// E103-M2: update `tree` — the styles of `doc` as it was before the nodes
/// of `changed` changed (each with what it was; `None`: created since), as
/// `Page` makes them: `style_tree_vp(doc, author_sheets, vp)`, then
/// `apply_animations` and `apply_transitions` (from `from_tree`) at
/// `at_seconds` (`None`: neither is applied) — to `doc` as it is now, cascading again only what the
/// changes can reach. The sheets, the viewport, the interaction state and
/// the clock (unless nothing in the tree animates) must be those of `tree`.
/// Returns the damage of each element whose style changed, as
/// `tree.damage_since(&old)` would list it; `None` (tree untouched) where
/// the reach is not worked out, so the caller styles in full.
pub fn restyle_mutation(
    doc: &Document,
    author_sheets: &[Stylesheet],
    vp: Viewport,
    tree: &mut StyledTree,
    changed: &HashMap<NodeId, Option<Node>>,
    at_seconds: Option<f32>,
    from_tree: Option<&StyledTree>,
) -> Option<(Vec<(NodeId, RestyleDamage)>, Vec<crate::Restyled>)> {
    // E204-M1: also where a `cq*` unit is new.
    crate::UNITS_USED.set(false);
    let ua = ua::ua_stylesheet(doc.mode() == starfish_dom::DocumentMode::Quirks);
    // E149-M5: it may be the `color-scheme` of the page.
    if changed.keys().any(|n| doc.tag_name(*n) == Some("meta")) {
        return None;
    }
    let active = active_sheets(&ua, author_sheets, vp);
    // E155-M1: the shadow trees whose rules read what changed, or have changed.
    // shortcut: a page with a view transition is styled in full at each change; mark its
    // nodes when such a page is slow.
    if doc.transition().is_some() || tree.transition_version != doc.transition_version() {
        return None;
    }
    let hosted = doc.has_shadow_trees();
    // shortcut: with `:host-context()` all is styled again; have the sheets of all trees here
    // when a page with one is slow.
    if hosted && starfish_css::host_context_seen() {
        return None;
    }
    let mut owned: Vec<(NodeId, scoped::SheetList)> = Vec::new();
    if hosted {
        let here = |n: &NodeId| n.index() < doc.node_count();
        let raised = tree.raised.iter().map(|r| r.0).chain(doc.raised().into_iter().map(|r| r.0));
        let mut trees = scoped::around(doc, changed.keys().copied().chain(raised).filter(here));
        if tree.shadow_version != doc.shadow_version() {
            if doc.has_manual_slots() {
                return None;
            }
            trees.extend(doc.shadow_hosts().into_iter().filter_map(|h| doc.shadow_root(h)));
        }
        owned.extend(trees.into_iter().map(|sr| (sr, scoped::sheets_of(doc, sr))));
    }
    let scoped = scoped::Scoped::new(&ua, &owned, vp, &active);
    // The hosts whose shadow tree has other sheets now, and (`true`) those whose slots
    // may show other nodes.
    let mut hosts: HashMap<NodeId, bool> = HashMap::new();
    for (sr, list) in &owned {
        let was = tree.scopes.get(sr);
        if !was.is_some_and(|w| std::rc::Rc::ptr_eq(w, list)) {
            // E227-M4: what is placed by a `@position-try` has the style it had.
            if was.into_iter().chain([list]).any(|l| l.iter().any(|s| !s.position_try_rules.is_empty())) {
                return None;
            }
            hosts.extend(doc.parent(*sr).map(|h| (h, was.is_none())));
        }
    }
    // E163-M3: it is about the sheets only.
    let lists = owned.iter().flat_map(|(_, list)| list.iter().map(|s| s.id));
    let ids = std::iter::once(ua.id).chain(author_sheets.iter().map(|s| s.id)).chain(lists);
    let of = (ids.collect::<Vec<_>>(), vp);
    let kept = tree.reach.take().filter(|r| r.of == of);
    let mut answers = std::mem::take(&mut tree.has_answers);
    if kept.is_none() {
        answers.clear();
    }
    let kept = match kept {
        Some(kept) => kept,
        None => {
            let lists = active.iter().chain(scoped.lists.iter().flat_map(|l| &l[1..]));
            Rc::new(KeptReach { of, reach: Reach::of(lists)? })
        }
    };
    tree.reach = Some(kept.clone());
    let reach = &kept.reach;

    let is_el = |n: &NodeId| doc.tag_name(*n).is_some();
    let connected = |n: NodeId| std::iter::successors(Some(n), |&c| doc.parent(c)).last() == Some(doc.root());
    let later = |n: NodeId| {
        std::iter::successors(doc.next_element_sibling(n), |&s| doc.next_element_sibling(s))
    };
    // (element, level of the module comment).
    let mut marks: Vec<(NodeId, u8)> = Vec::new();
    // Parents whose child list may differ, and nodes that left the tree.
    let (mut parents, mut gone) = (HashSet::new(), Vec::new());
    // E155-M1: whether a slot came, went or has another name.
    let slot = |n: NodeId| doc.tag_name(n) == Some("slot");
    let mut slots = changed.keys().any(|&n| n.index() < doc.node_count() && slot(n));
    // Elements whose text (theirs or a descendant's) may differ.
    let mut texts = HashSet::new();
    // E154-M5: elements in which a `:has()` may find something else.
    let mut asked = Vec::new();
    for (&n, old) in changed {
        if n.index() >= doc.node_count() {
            return None;
        }
        if reach.owned && matches!(doc.tag_name(n), Some("style" | "link")) {
            return None; // E205-M1
        }
        if !connected(n) {
            gone.push(n);
            continue;
        }
        let new = doc.node(n);
        let Some(old) = old else {
            parents.extend(doc.parent(n));
            continue;
        };
        if old.kind != new.kind {
            match (&old.kind, &new.kind) {
                (NodeKind::Element(a), NodeKind::Element(b)) if a.name == b.name => {
                    // E153-M7: `:checked`, `:invalid`…: what the user or a script did to a
                    // control, which no attribute says.
                    let mut level = if a.state == b.state { 0 } else { reach.other };
                    let names = a.attrs.iter().chain(&b.attrs).map(|a| a.name.as_str());
                    for name in names.filter(|&name| attr(old, name) != attr(new, name)) {
                        let (was, now) = (attr(old, name).unwrap_or(""), attr(new, name).unwrap_or(""));
                        let named = reach.attrs.get(name).copied().unwrap_or(0);
                        level = level.max(named).max(match name {
                            "class" => {
                                let (a, b): (HashSet<&str>, HashSet<&str>) = (
                                    was.split_ascii_whitespace().collect(),
                                    now.split_ascii_whitespace().collect(),
                                );
                                let flipped = a.symmetric_difference(&b);
                                let levels = flipped.filter_map(|c| reach.classes.get(*c));
                                levels.copied().max().unwrap_or(0)
                            }
                            "id" => {
                                let levels = [was, now].map(|i| reach.ids.get(i).copied());
                                levels.into_iter().flatten().max().unwrap_or(0)
                            }
                            "style" => 0,
                            // E164-M2: nor a hint nor a pseudo-class is about these.
                            _ if name.contains('-') => 0,
                            // Presentational hints and `:lang()` read an
                            // ancestor's attributes (a table's `border`…).
                            _ => reach.other.max(1),
                        });
                        if name == "slot" {
                            let host = doc.parent(n).filter(|&p| doc.shadow_root(p).is_some());
                            hosts.extend(host.map(|h| (h, true)));
                        }
                        if name == "dir" {
                            texts.insert(n); // out of / into a `dir=auto` ancestor's text
                        }
                    }
                    marks.push((n, level));
                    if reach.has && reach.args.read(old, new) {
                        asked.push(n);
                    }
                }
                (NodeKind::Text(_), NodeKind::Text(_))
                | (NodeKind::Comment(_), NodeKind::Comment(_)) => {
                    texts.extend(doc.parent(n));
                    asked.extend(doc.parent(n).filter(|_| reach.args.content));
                }
                _ => return None,
            }
        }
        let ([parent, first, last, prev, next], now) = (old.links(), new.links());
        if (first, last) != (now[1], now[2]) {
            parents.insert(n);
        }
        if (parent, prev, next) != (now[0], now[3], now[4]) {
            parents.extend(now[0]);
        }
    }

    // E154-M5: what is open, and what is modal, is not in `changed`.
    let raised = doc.raised();
    for &(n, modal) in tree.raised.symmetric_difference(&raised) {
        let level = if modal { reach.modal } else { reach.popover };
        if let Some(level) = level.filter(|_| connected(n)) {
            marks.push((n, level));
            asked.push(n);
        }
    }

    // The node as it was (`None`: it did not exist).
    let was = |n: NodeId| match changed.get(&n) {
        Some(old) => old.as_ref(),
        None => Some(doc.node(n)),
    };
    let element = |n: &Node| matches!(n.kind, NodeKind::Element(_));
    for &p in &parents {
        texts.insert(p);
        if doc.shadow_root(p).is_some() {
            hosts.insert(p, true);
        }
        // E229-M2: what a slot has is slotted on where it is in another.
        if hosted && slot(p) && doc.assigned_slot(p).is_some() {
            hosts.extend(doc.parent(p).map(|h| (h, true)));
        }
        // Its child elements as they were, against what they are.
        let mut before = Vec::new();
        let mut cur = was(p).and_then(|o| o.links()[1]);
        while let Some(c) = cur {
            let old = was(c);
            if old.is_some_and(element) {
                before.push(c);
            }
            cur = old.and_then(|o| o.links()[4]);
        }
        let now: Vec<NodeId> = doc.children(p).into_iter().filter(is_el).collect();
        if reach.args.content {
            asked.push(p); // its text
        }
        if was(p).is_some() && before == now {
            continue; // only text / comment children changed
        }
        // E139-M18: those that were here in the same order are what they were,
        // but for the rules that read their place.
        let same = |(a, b): &(&NodeId, &NodeId)| a == b;
        let head = now.iter().zip(&before).take_while(same).count();
        let (n, b) = (&now[head..], &before[head..]);
        let tail = n.iter().rev().zip(b.iter().rev()).take_while(same).count();
        let mut other = n[..n.len() - tail].iter().chain(&b[..b.len() - tail]);
        if reach.has && (reach.args.places || other.any(|&x| reach.args.may_find(doc, changed, x))) {
            asked.push(p);
        }
        let (mid, was_mid) = (&n[..n.len() - tail], &b[..b.len() - tail]);
        if hosted && !slots {
            slots = mid.iter().chain(was_mid).any(|&n| inside(doc, n).into_iter().any(slot));
        }
        let here: HashSet<NodeId> = mid.iter().copied().collect();
        let old: HashSet<NodeId> = was_mid.iter().copied().collect();
        let stayed = was_mid.iter().filter(|n| here.contains(n));
        let order = stayed.eq(mid.iter().filter(|n| old.contains(n)));
        // (E146-M7: `hints` reads which `<summary>` is the first.)
        let new: Vec<NodeId> = match reach.whole || doc.tag_name(p) == Some("details") {
            true => now.clone(),
            false => mid.iter().copied().filter(|n| !order || !old.contains(n)).collect(),
        };
        for &n in now.iter().filter(|_| new.len() < now.len()) {
            let is = |c: &Compound| compound_matches(doc, n, c, None);
            let of = reach.nth_of.iter().filter(|(c, of, _)| is(c) && of.iter().any(is));
            marks.extend(of.map(|r| (n, r.2)));
        }
        if new.len() < now.len() && !reach.placed.is_empty() {
            // E139-M23: those that stayed, by where they were and are.
            let typed = |r: &(Compound, Place, u8)| {
                use PseudoClass::{FirstOfType, LastOfType, NthLastOfType, NthOfType, OnlyOfType};
                matches!(
                    r.1,
                    Place::Index(
                        FirstOfType | LastOfType | OnlyOfType | NthOfType(_) | NthLastOfType(_)
                    )
                )
            };
            let types = reach.placed.iter().any(typed);
            let (then, at) = (places(doc, &before, types), places(doc, &now, types));
            let (b, n) = (before.len() - tail, now.len() - tail);
            let ends = (0..head).map(|i| (i, i)).chain((0..tail).map(|i| (b + i, n + i)));
            let mut stayed: Vec<(usize, usize)> = ends.collect();
            if order {
                let was = (head..b).filter(|&i| here.contains(&before[i]));
                stayed.extend(was.zip((head..n).filter(|&i| old.contains(&now[i]))));
                stayed.sort_unstable();
            }
            // The first that may match `a` and came or went.
            let may = |x: NodeId, a: &Compound| {
                let old = changed.get(&x).and_then(Option::as_ref);
                old.is_some_and(|o| o.kind != doc.node(x).kind)
                    || compound_matches(doc, x, a, None)
            };
            let first = |a: &Compound| {
                let came = (head..n).find(|&i| !(order && old.contains(&now[i])) && may(now[i], a));
                let went = (head..b)
                    .find(|&i| !(order && here.contains(&before[i])) && may(before[i], a));
                (went.unwrap_or(b + tail), came.unwrap_or(n + tail))
            };
            let from: Vec<(usize, usize)> = reach
                .placed
                .iter()
                .map(|r| match &r.1 {
                    Place::After(a) => first(a),
                    _ => (0, 0),
                })
                .collect();
            for (b, n) in stayed {
                let other = |(r, &(went, came)): &(&(Compound, Place, u8), &(usize, usize))| {
                    let another = match &r.1 {
                        Place::Index(p) => at_place(p, then[b]) != at_place(p, at[n]),
                        Place::Next => {
                            b.checked_sub(1).map(|b| before[b]) != n.checked_sub(1).map(|n| now[n])
                        }
                        Place::After(_) => b > went || n > came,
                    };
                    another && compound_matches(doc, now[n], &r.0, None)
                };
                let level = reach.placed.iter().zip(&from).filter(other).map(|r| r.0 .2).max();
                marks.extend(level.map(|level| (now[n], level)));
                if level == Some(2) {
                    break; // the later ones with it
                }
            }
        }
        // Counters run in document order: an element that sets one must not
        // move (one that is new or changes its own is caught by the walk).
        let mut stack = new.clone();
        while let Some(n) = stack.pop() {
            let style = tree.unsampled.get(&n).or(tree.styles.get(&n));
            if style.is_some_and(|s| crate::counters::counts(s)) || tree.counted.contains_key(&n) {
                return None;
            }
            stack.extend(doc.children(n));
            stack.extend(doc.shadow_root(n));
        }
        marks.extend(new.into_iter().map(|n| (n, 1)));
    }
    for &t in &texts {
        if !is_el(&t) {
            continue;
        }
        // E164-M3: only one that was empty and is not, or the other way round.
        let then = was(t).map(|old| {
            let kids = std::iter::successors(old.links()[1], |&c| was(c).and_then(|o| o.links()[4]));
            let holds = |n: &Node| match &n.kind {
                NodeKind::Text(text) => !text.is_empty(),
                kind => matches!(kind, NodeKind::Element(_)),
            };
            !kids.filter_map(was).any(holds)
        });
        if then != Some(doc.is_empty_element(t)) {
            marks.extend(reach.empty.map(|level| (t, level)));
        }
        let control = matches!(
            doc.tag_name(t),
            Some("textarea" | "select" | "option" | "optgroup" | "input" | "form" | "fieldset")
        );
        match reach.content.filter(|_| control) {
            Some(level) => marks.push((t, level)),
            // E155-M1: a block after text is not on the first line.
            None if parents.contains(&t) || !tree.first_line.is_empty() => marks.push((t, 0)),
            None => {}
        }
        // `dir=auto` reads the text below it.
        let up = std::iter::successors(Some(t), |&c| doc.parent(c));
        marks.extend(up.filter(|&a| is_el(&a) && is_auto_direction(doc, a)).map(|a| (a, 0)));
    }
    // What is out of the tree may change unseen.
    if !gone.is_empty() {
        answers.retain(|k, _| connected(k.1));
    }
    if reach.has {
        // What a `:has()` may have read about an element that changed, from it,
        // an ancestor or (`beside`) an earlier sibling of it.
        asked.sort_unstable_by_key(|n| n.index());
        asked.dedup();
        // E164-M2: what was nowhere in the page was in no element.
        let root = root_element(doc);
        let was_no = |i: usize| reach.deep[i] && root.is_some_and(|r| answers.get(&(i, r)) == Some(&false));
        let nowhere: Vec<bool> = (0..reach.asks.len()).map(was_no).collect();
        // E164-M3: with other siblings a `:has(~ …)` may have another answer.
        let beside = parents.iter().filter(|_| reach.beside).flat_map(|&p| doc.children(p));
        let mut all: Vec<NodeId> = beside.filter(is_el).collect();
        for &t in &asked {
            let up = std::iter::successors(Some(t), |&c| doc.parent(c));
            let back = |t: NodeId| {
                std::iter::successors(doc.prev_element_sibling(t), |&s| doc.prev_element_sibling(s))
            };
            // E163-M4: those of what it is in, too.
            let of = if reach.beside_in { usize::MAX } else { usize::from(reach.beside) };
            all.extend(up.clone().chain(up.take(of).flat_map(back)).filter(is_el));
        }
        all.sort_unstable_by_key(|n| n.index());
        all.dedup();
        for a in all {
            let mut level = 0;
            let mut said = vec![None; reach.asks.len()];
            for (rest, far, ask) in &reach.has_left {
                if !compound_matches(doc, a, rest, None) {
                    continue;
                }
                // E163-M6: with the answer it had, nothing but itself.
                let another = ask.is_none_or(|i| {
                    *said[i].get_or_insert_with(|| {
                        let now = compound_matches(doc, a, &reach.asks[i], None);
                        answers.insert((i, a), now).or(nowhere[i].then_some(false)) != Some(now)
                    })
                });
                if another {
                    level = level.max(*far);
                }
            }
            for i in (0..said.len()).filter(|&i| said[i].is_none()) {
                answers.remove(&(i, a)); // not asked
            }
            marks.push((a, level));
        }
    }
    // `:hover` / `:active` / `:focus-within` hold up the state node's
    // ancestors: those must be the ones they were.
    if reach.state {
        let i = doc.interaction();
        for s in [i.hover, i.active, i.focus].into_iter().flatten() {
            let moved = |&n: &NodeId| match changed.get(&n) {
                Some(Some(old)) => old.links()[0] != doc.parent(n),
                Some(None) => true,
                None => false,
            };
            if std::iter::successors(Some(s), |&c| doc.parent(c)).any(|n| moved(&n)) {
                return None;
            }
        }
    }
    // What left the tree: no counter may have left with it.
    let mut removed = Vec::new();
    while let Some(n) = gone.pop() {
        if let Some(style) = tree.unsampled.get(&n).or(tree.styles.get(&n)) {
            if crate::counters::counts(style) || tree.counted.contains_key(&n) {
                return None;
            }
            removed.push(n);
        }
        gone.extend(doc.children(n));
        gone.extend(doc.shadow_root(n));
    }

    // E155-M1: the shadow trees with other sheets or slots, whole.
    if slots {
        let trees = parents.iter().chain(changed.keys()).filter(|n| n.index() < doc.node_count());
        let own = |&n: &NodeId| doc.shadow_mode(n).map(|_| n).or_else(|| doc.enclosing_shadow_root(n));
        hosts.extend(trees.filter_map(own).filter_map(|sr| Some((doc.parent(sr)?, true))));
    }
    for (&h, _) in hosts.iter().filter(|h| connected(*h.0)) {
        marks.push((h, 1));
    }
    if hosted {
        // What is not shown any more has no style.
        let mut out: Vec<NodeId> = marks.iter().map(|m| m.0).filter(|&n| !doc.is_shown(n)).collect();
        for (&h, _) in hosts.iter().filter(|h| *h.1) {
            let all = inside(doc, h);
            // Counters run in the order of what is shown.
            let counts = |n: &NodeId| {
                let style = tree.unsampled.get(n).or(tree.styles.get(n));
                style.is_some_and(|s| crate::counters::counts(s)) || tree.counted.contains_key(n)
            };
            if all.iter().any(counts) {
                return None;
            }
            out.extend(all.into_iter().filter(|&n| doc.flat_parent(n).is_none()));
        }
        for n in out.into_iter().flat_map(|n| inside(doc, n)) {
            if tree.counted.contains_key(&n) {
                return None;
            }
            if tree.styles.contains_key(&n) {
                removed.push(n);
            }
        }
    }

    let (mut dirty, mut forced) = (HashSet::new(), HashSet::new());
    for (n, level) in marks {
        match level {
            0 => drop(dirty.insert(n)),
            _ => drop(forced.insert(n)),
        }
        if level == 2 {
            forced.extend(later(n));
        }
        if level == 3 {
            let parent = doc.parent(n);
            forced.extend(parent.filter(|&p| doc.shadow_mode(p).is_none()).or(parent.and_then(|p| doc.parent(p))));
        }
    }
    // E103-M6: with the changed elements' styles from before, for a
    // paint-only frame (`Restyled`).
    let (_, restyled, mut damage) = restyle_marked(
        doc, author_sheets, &active, vp, tree, dirty, forced, at_seconds, from_tree,
        Default::default(),
    )?;
    if !tree.queries && crate::UNITS_USED.get() {
        return None; // E204-M1
    }
    tree.raised = raised;
    reach.ask(doc, root_element(doc).as_slice(), &mut answers);
    tree.has_answers = answers;
    if hosted {
        tree.shadow_version = doc.shadow_version();
        let other = |(sr, list): &&(NodeId, scoped::SheetList)| {
            !tree.scopes.get(sr).is_some_and(|w| std::rc::Rc::ptr_eq(w, list))
        };
        let other: Vec<_> = owned.iter().filter(other).cloned().collect();
        if !other.is_empty() {
            std::rc::Rc::make_mut(&mut tree.scopes).extend(other);
        }
    }
    for &n in &removed {
        tree.styles.remove(&n);
        tree.unsampled.remove(&n);
        let pseudos = [
            &mut tree.before,
            &mut tree.after,
            &mut tree.marker,
            &mut tree.placeholder,
            &mut tree.first_letter,
            &mut tree.first_line, // E115-M3
        ];
        for map in pseudos {
            map.remove(&n);
        }
    }
    // E115-M3: the removed elements' first-line styles go with them.
    let removed: HashSet<NodeId> = removed.into_iter().collect();
    tree.first_line_of.retain(|n, _| !removed.contains(n));
    damage.retain(|d| !removed.contains(&d.0));
    Some((damage, restyled))
}

impl StyledTree {
    /// E103-M2: the first element (by node index) whose entry — its style or
    /// a pseudo-element's — differs from `other`'s, for the message of a
    /// `STARFISH_CHECK_INCREMENTAL` panic; `None` when the trees are equal.
    pub fn first_difference(&self, other: &StyledTree) -> Option<String> {
        let mut ids: Vec<NodeId> = self.styles.keys().chain(other.styles.keys()).copied().collect();
        ids.sort_unstable_by_key(|n| n.index());
        ids.dedup();
        for id in ids {
            let (a, b) = (self.styles.get(&id), other.styles.get(&id));
            if a != b {
                let (a, b) = (format!("{a:?}"), format!("{b:?}"));
                // The first field that differs (the Debug texts are long).
                let at = a.bytes().zip(b.bytes()).position(|(x, y)| x != y).unwrap_or(0);
                let from = a[..at].rfind(", ").map_or(0, |i| i + 2);
                let cut = |s: &str| s[from.min(s.len())..].chars().take(120).collect::<String>();
                return Some(format!("node {}: style `{}` != `{}`", id.index(), cut(&a), cut(&b)));
            }
            for side in crate::PSEUDO_SIDES {
                if self.pseudo(id, side.clone()) != other.pseudo(id, side.clone()) {
                    return Some(format!("node {}: {side:?} differs", id.index()));
                }
            }
        }
        None
    }
}
