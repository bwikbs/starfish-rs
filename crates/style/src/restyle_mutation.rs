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
//! `:empty` and the like, and to a `dir=auto` ancestor. Whatever is not
//! `:has()` reads below and after its element: with one in the sheets, the
//! ancestors and the earlier siblings of every element that changed are
//! cascaded again too — and, for a `:has()` left of a combinator, the
//! subtrees of those its compound matches. Whatever is not modelled (a
//! nested `:has()`, `:nth-child(… of S)`, shadow trees, `@scope`, counters
//! that would shift) returns `None`: the caller styles in full.

use std::collections::{HashMap, HashSet};

use starfish_css::{
    Combinator, Compound, PseudoClass, PseudoElement, Selector, SelectorPart, Stylesheet,
};
use starfish_dom::{Document, Node, NodeId, NodeKind};

use crate::cascade::Origin;
use crate::matching::compound_matches;
use crate::{
    active_rules, is_auto_direction, restyle_marked, ua, ActiveSheets, RestyleDamage, StyledTree,
    Viewport,
};

/// What the sheets' selectors read besides their subject's own tag (see the
/// module comment for the levels).
#[derive(Default)]
struct Reach<'a> {
    classes: HashMap<&'a str, u8>,
    ids: HashMap<&'a str, u8>,
    attrs: HashMap<&'a str, u8>,
    /// A pseudo-class reading attributes not named in the selector
    /// (`:checked`, `:disabled`, `:lang()`, `:any-link`…).
    other: u8,
    /// A pseudo-class reading the element's text / children (`:empty`,
    /// `:placeholder-shown`, the validity ones — a `<textarea>`'s value).
    content: Option<u8>,
    /// `:hover` and the like: they follow the hovered node's ancestors.
    state: bool,
    /// E146-M3: something reads the place of an element among the others (a
    /// structural pseudo-class, a sibling combinator).
    order: bool,
    /// `:popover-open` (the UA sheet's): a flag of the document, not a node.
    popover: bool,
    /// Some compound has a `:has()`; `in_has`: its arguments are being read.
    has: bool,
    in_has: bool,
    /// The compounds with a `:has()` left of a combinator, without it, each
    /// with its level: an element matching one may restyle that far.
    has_left: Vec<(Compound, u8)>,
}

fn widen<'a>(map: &mut HashMap<&'a str, u8>, name: &'a str, level: u8) {
    let l = map.entry(name).or_insert(level);
    *l = (*l).max(level);
}

impl<'a> Reach<'a> {
    /// `outer`: the level of the compound `sel` is an argument of.
    fn selector(&mut self, sel: &'a Selector, outer: u8) -> Result<(), ()> {
        // Right to left: the level grows with the combinators passed.
        let mut level = outer;
        for part in sel.parts.iter().rev() {
            match part {
                SelectorPart::Compound(c) => self.compound(c, level)?,
                SelectorPart::Combinator(Combinator::Descendant | Combinator::Child) => {
                    level = level.max(1)
                }
                SelectorPart::Combinator(
                    Combinator::NextSibling | Combinator::SubsequentSibling,
                ) => (level, self.order) = (2, true),
            }
        }
        Ok(())
    }

    fn compound(&mut self, c: &'a Compound, level: u8) -> Result<(), ()> {
        for class in &c.classes {
            widen(&mut self.classes, class, level);
        }
        for id in &c.ids {
            widen(&mut self.ids, id, level);
        }
        for a in &c.attrs {
            widen(&mut self.attrs, &a.name, level);
        }
        match &c.pseudo_element {
            Some(PseudoElement::Slotted(..)) => return Err(()), // shadow trees
            Some(
                PseudoElement::Before
                | PseudoElement::After
                | PseudoElement::Marker
                | PseudoElement::Placeholder
                | PseudoElement::FirstLetter
                | PseudoElement::FirstLine
                | PseudoElement::Selection,
            )
            | None => {}
        }
        for p in &c.pseudos {
            // Exhaustive: a new pseudo-class must say what it reads.
            match p {
                // The element's place among its siblings: a parent whose
                // child elements changed has its whole subtree cascaded
                // (E146-M3: or only the new ones, where nothing asks).
                PseudoClass::FirstChild
                | PseudoClass::LastChild
                | PseudoClass::OnlyChild
                | PseudoClass::NthChild(_)
                | PseudoClass::NthOfType(_)
                | PseudoClass::FirstOfType
                | PseudoClass::LastOfType
                | PseudoClass::OnlyOfType
                | PseudoClass::NthLastChild(_)
                | PseudoClass::NthLastOfType(_) => self.order = true,
                PseudoClass::Root
                | PseudoClass::Scope
                | PseudoClass::Visited
                | PseudoClass::NeverMatch => {}
                PseudoClass::Empty => self.content = self.content.max(Some(level)),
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
                | PseudoClass::Modal // E108-M5: `open` changes with it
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
                    (self.has, self.in_has) = (true, true);
                    for r in list {
                        self.selector(&r.selector, 0)?;
                    }
                    self.in_has = false;
                    if level > 0 {
                        let mut rest = c.clone();
                        rest.pseudos.retain(|p| !matches!(p, PseudoClass::Has(_)));
                        self.has_left.push((rest, level));
                    }
                }
                PseudoClass::Not(list) | PseudoClass::Is(list) | PseudoClass::Where(list) => {
                    for s in list {
                        self.selector(s, level)?;
                    }
                }
                // Every `[popover]` element is cascaded again (below).
                PseudoClass::PopoverOpen if level == 0 => self.popover = true,
                // shortcut: `:nth-child(… of S)` reaches across the
                // siblings; a sheet using it (or `:popover-open` left of a
                // combinator, or a nested `:has()`) restyles in
                // full — model them when such pages show up in mutation
                // profiles.
                PseudoClass::Has(_)
                | PseudoClass::NthChildOf { .. }
                | PseudoClass::PopoverOpen
                | PseudoClass::Host(_) => return Err(()),
            }
        }
        Ok(())
    }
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
    let ua = ua::ua_stylesheet(doc.mode() == starfish_dom::DocumentMode::Quirks);
    // Shadow scopes and `@scope` roots: matched against other trees / roots.
    if !doc.shadow_hosts().is_empty()
        || std::iter::once(&*ua)
            .chain(author_sheets)
            .any(|s| !s.scope_blocks.is_empty())
    {
        return None;
    }
    let mut active: ActiveSheets = vec![(Origin::UserAgent, active_rules(&ua, vp))];
    for s in author_sheets {
        active.push((Origin::Author, active_rules(s, vp)));
    }
    let mut reach = Reach::default();
    for (_, rules) in &active {
        for sel in rules.iter().flat_map(|(rule, _)| &rule.selectors) {
            reach.selector(sel, 0).ok()?;
        }
    }

    let is_el = |n: &NodeId| doc.tag_name(*n).is_some();
    let connected = |n: NodeId| std::iter::successors(Some(n), |&c| doc.parent(c)).last() == Some(doc.root());
    let later = |n: NodeId| {
        std::iter::successors(doc.next_element_sibling(n), |&s| doc.next_element_sibling(s))
    };
    // (element, level of the module comment).
    let mut marks: Vec<(NodeId, u8)> = Vec::new();
    // Parents whose child list may differ, and nodes that left the tree.
    let (mut parents, mut gone) = (HashSet::new(), Vec::new());
    // Elements whose text (theirs or a descendant's) may differ.
    let mut texts = HashSet::new();
    // Elements with a changed attribute.
    let mut edited = Vec::new();
    for (&n, old) in changed {
        if n.index() >= doc.node_count() {
            return None;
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
                    let mut level = 0;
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
                                let levels = flipped.filter_map(|c| reach.classes.get(c));
                                levels.copied().max().unwrap_or(0)
                            }
                            "id" => {
                                let levels = [was, now].map(|i| reach.ids.get(i).copied());
                                levels.into_iter().flatten().max().unwrap_or(0)
                            }
                            "style" => 0,
                            // Presentational hints and `:lang()` read an
                            // ancestor's attributes (a table's `border`…).
                            _ => reach.other.max(1),
                        });
                        if name == "dir" {
                            texts.insert(n); // out of / into a `dir=auto` ancestor's text
                        }
                    }
                    marks.push((n, level));
                    edited.push(n);
                }
                (NodeKind::Text(_), NodeKind::Text(_))
                | (NodeKind::Comment(_), NodeKind::Comment(_)) => texts.extend(doc.parent(n)),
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

    // The node as it was (`None`: it did not exist).
    let was = |n: NodeId| match changed.get(&n) {
        Some(old) => old.as_ref(),
        None => Some(doc.node(n)),
    };
    let element = |n: &Node| matches!(n.kind, NodeKind::Element(_));
    for &p in &parents {
        texts.insert(p);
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
        if was(p).is_some() && before == now {
            continue; // only text / comment children changed
        }
        // Counters run in document order: an element that sets one must not
        // move (one that is new or changes its own is caught by the walk).
        let mut stack = now.clone();
        while let Some(n) = stack.pop() {
            let style = tree.unsampled.get(&n).or(tree.styles.get(&n));
            if style.is_some_and(|s| crate::counters::counts(s)) {
                return None;
            }
            stack.extend(doc.children(n).into_iter().filter(is_el));
        }
        // E146-M3
        let before: HashSet<NodeId> = before.into_iter().filter(|_| !reach.order).collect();
        marks.extend(now.into_iter().filter(|n| !before.contains(n)).map(|n| (n, 1)));
    }
    for &t in &texts {
        if !is_el(&t) {
            continue;
        }
        match reach.content {
            Some(level) => marks.push((t, level)),
            None if parents.contains(&t) => marks.push((t, 0)),
            None => {}
        }
        // `dir=auto` reads the text below it.
        let up = std::iter::successors(Some(t), |&c| doc.parent(c));
        marks.extend(up.filter(|&a| is_el(&a) && is_auto_direction(doc, a)).map(|a| (a, 0)));
    }
    if reach.has {
        // What a `:has()` may have read: anything about an element that
        // changed, from it, an ancestor or an earlier sibling of it.
        for &t in edited.iter().chain(&texts) {
            let up = std::iter::successors(Some(t), |&c| doc.parent(c));
            let back = std::iter::successors(doc.prev_element_sibling(t), |&s| {
                doc.prev_element_sibling(s)
            });
            for a in up.chain(back).filter(is_el) {
                let matched = |r: &&(Compound, u8)| compound_matches(doc, a, &r.0, None);
                let level = reach.has_left.iter().filter(matched).map(|r| r.1).max();
                marks.push((a, level.unwrap_or(0)));
            }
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
            if crate::counters::counts(style) || tree.counted.contains(&n) {
                return None;
            }
            removed.push(n);
        }
        gone.extend(doc.children(n));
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
    }
    if reach.popover {
        // The open flags are not in `changed`: any may have flipped.
        let mut stack = vec![doc.root()];
        while let Some(n) = stack.pop() {
            if doc.get_attribute(n, "popover").is_some() {
                dirty.insert(n);
            }
            stack.extend(std::iter::successors(doc.first_child(n), |&c| doc.next_sibling(c)));
        }
    }
    // E103-M6: with the changed elements' styles from before, for a
    // paint-only frame (`Restyled`).
    let (_, restyled, damage) = restyle_marked(
        doc, author_sheets, &active, vp, tree, dirty, forced, at_seconds, from_tree,
    )?;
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
    tree.first_line_of.retain(|n, _| !removed.contains(n));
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
