//! E227: where a box that asks for an anchor goes (CSS Anchor Positioning 1).

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use starfish_css::AnchorFn;
use starfish_dom::{Document, NodeId};
use starfish_style::anchor::{AnchorScope, AnchorData, PositionAnchor, TryOrder, TryRules, Turn};
use starfish_style::{AlignSelf, ComputedStyle, Direction, Length, Position, StyledTree, Visibility, WritingMode};

use crate::block::{is_positionable_kind, Absolutes};
use crate::boxtree::{style_of, BoxStyleRef, LayoutBox};
use crate::dimensions::Rect;
use crate::grid::Axes;

/// On a box that asks for an anchor, what came of it.
#[derive(Debug, Clone, PartialEq)]
pub struct Anchored {
    /// Its style as it is placed, in the frame there is.
    pub style: Rc<ComputedStyle>,
    /// The same as scripts see it.
    pub computed: Rc<ComputedStyle>,
    /// E227-M5: which of the ways to place it this is, and how far all was scrolled when it
    /// got to this one.
    way: usize,
    scrolled: Rc<Scrolls>,
    data: Rc<AnchorData>,
    /// Those of its containing block.
    lines: (WritingMode, Direction),
    /// By `position-visibility`.
    pub hidden: bool,
    /// Whether it goes with the window, as its anchor does, although it is fixed.
    pub follows: bool,
}

impl Anchored {
    /// E227-M6: see `Containers`.
    pub fn placed(&self) -> starfish_style::container::Placed {
        self.way.checked_sub(1).map(|i| (self.data.fallbacks[i].clone(), self.lines))
    }
}

/// How far each scroll container is scrolled, and for the document node the window.
type Scrolls = HashMap<NodeId, (f32, f32)>;

/// E227-M5: what is kept of a box from one frame to the next.
struct Kept {
    key: BoxStyleRef,
    way: usize,
    scrolled: Rc<Scrolls>,
    data: Rc<AnchorData>,
    rules: Rc<TryRules>,
}

/// At the end of a frame: how the boxes in `root` are placed now is what counts as the last
/// place that fits (CSS Anchor Positioning 1 §6.5).
pub fn remember(root: &LayoutBox, styled: &StyledTree, doc: &Document) {
    fn walk(b: &LayoutBox, rules: &Rc<TryRules>, out: &mut Vec<Kept>) {
        if let Some(a) = &b.anchored {
            out.push(Kept { key: b.style.clone(), way: a.way, scrolled: a.scrolled.clone(), data: a.data.clone(), rules: rules.clone() });
        }
        b.children.iter().for_each(|c| walk(c, rules, out));
    }
    let mut out = Vec::new();
    if root.anchors.is_some() {
        walk(root, styled.try_rules(), &mut out);
    }
    doc.layout_memory.replace((!out.is_empty()).then(|| Rc::new(out) as Rc<dyn std::any::Any>));
}

/// Hides `b` and all in it, for this layout alone.
pub(crate) fn hide(b: &mut LayoutBox, styled: &StyledTree) {
    fn unsettle(b: &mut LayoutBox) {
        b.settled = false;
        b.children.iter_mut().for_each(unsettle);
    }
    crate::clamp::hide(b, (true, true), styled);
    unsettle(b);
}

/// A box that is or may be an anchor.
struct Anchor {
    key: BoxStyleRef,
    path: Vec<usize>,
    names: Vec<String>,
    /// The tree these are of.
    tree: Option<NodeId>,
    rect: Rect,
    /// Not to be seen, wherever it is.
    hidden: bool,
}

/// A box that scrolls or cuts off what is in it.
struct Cut {
    path: Vec<usize>,
    node: NodeId,
    rect: Rect,
}

/// The anchors that are laid out by now. Boxes go by their path: which child of which.
#[derive(Default)]
pub(crate) struct Anchors {
    /// Whether any box asks for one, and the elements to know without a name.
    wanted: Option<HashSet<NodeId>>,
    list: RefCell<Vec<Anchor>>,
    /// The absolutely positioned boxes, what holds them (see `holds`), and whether they are fixed.
    absolute: RefCell<HashMap<Vec<usize>, (usize, bool)>>,
    cuts: RefCell<Vec<Cut>>,
    /// The boxes that are transformed, and whether what is in them stands out of them.
    warps: RefCell<Vec<(Vec<usize>, crate::Map, bool)>>,
    /// How far all is scrolled now.
    scrolled: RefCell<Scrolls>,
    /// Whether that counts for a box.
    follows: Cell<bool>,
}

impl Anchors {
    pub(crate) fn new(root: &LayoutBox, styled: &StyledTree, doc: &Document) -> Anchors {
        let anchors = Anchors { wanted: styled.anchors_wanted(doc), ..Anchors::default() };
        if anchors.wanted.is_some() {
            anchors.scrolled.borrow_mut().insert(doc.root(), doc.window_scroll.get());
            anchors.add(root, (styled, doc), &mut Vec::new(), false);
        }
        anchors
    }

    /// See `LayoutBox::anchors`.
    pub(crate) fn state(&self) -> Option<bool> {
        self.wanted.as_ref().map(|_| self.follows.get())
    }

    pub(crate) fn asked(&self) -> bool {
        self.wanted.is_some()
    }

    /// Adds what is in `b`, which is at `path`, but not what is still to be placed in it.
    fn add(&self, b: &LayoutBox, (styled, doc): (&StyledTree, &Document), path: &mut Vec<usize>, placed: bool) {
        let placed = placed || b.settled;
        if is_positionable_kind(b) {
            let s = style_of(styled, b);
            let names = s.anchor.as_ref().map_or(&[][..], |a| &a.names);
            let wanted = matches!(b.style, BoxStyleRef::Node(n) if self.wanted.as_ref().is_some_and(|w| w.contains(&n)));
            if !names.is_empty() || wanted {
                let (mut list, rect) = (self.list.borrow_mut(), b.dimensions.border_box());
                let own = doc.enclosing_shadow_root(b.style.node());
                let tree = s.anchor.as_ref().map_or(own, |a| a.tree(0, own));
                let hidden = s.visibility != Visibility::Visible;
                match list.iter_mut().find(|a| a.key == b.style) {
                    Some(a) => a.rect = union(a.rect, rect),
                    None => list.push(Anchor { key: b.style.clone(), path: path.clone(), names: names.to_vec(), tree, rect, hidden }),
                }
            }
            self.warps.borrow_mut().extend(crate::transform_of(b, styled).map(|m| (path.clone(), m, s.preserves_3d())));
            if b.overflow(styled).axes().contains(&true) {
                let node = b.style.node();
                self.cuts.borrow_mut().push(Cut { path: path.clone(), node, rect: b.dimensions.padding_box() });
                self.scrolled.borrow_mut().insert(node, doc.scroll_offset(node));
            }
        }
        for (i, c) in b.children.iter().enumerate() {
            if placed || !crate::multicol::is_absolute(c, styled) {
                path.push(i);
                self.add(c, (styled, doc), path, placed);
                path.pop();
            }
        }
    }

    /// `b`, absolutely positioned, is where it belongs; `holder` holds it (see `holds`).
    pub(crate) fn placed(&self, b: &LayoutBox, all: &Absolutes, path: &[usize], holder: usize, fixed: bool) {
        if self.wanted.is_some() {
            self.absolute.borrow_mut().insert(path.to_vec(), (holder, fixed));
            let from = self.list.borrow().len();
            self.add(b, (all.styled, all.doc), &mut path.to_vec(), false);
            if b.anchored.as_ref().is_some_and(|a| a.hidden) {
                self.list.borrow_mut()[from..].iter_mut().for_each(|a| a.hidden = true);
            }
        }
    }

    /// The containing blocks of the box at `path` that are absolutely positioned, or it: how
    /// deep each is, what holds it and whether it is fixed.
    fn chain(&self, path: &[usize]) -> Vec<(usize, usize, bool)> {
        let absolute = self.absolute.borrow();
        let (mut out, mut at) = (Vec::new(), Some(path.len()));
        while let Some(from) = at {
            let next = (0..=from).rev().find_map(|n| absolute.get(&path[..n]).map(|h| (n, h.0, h.1)));
            out.extend(next);
            at = next.and_then(|n| n.1.checked_sub(1));
        }
        out
    }

    /// Whether the box that is `deep` around that of `chain` is, or is in, one of its containing
    /// blocks.
    fn around(chain: &[(usize, usize, bool)], deep: usize) -> bool {
        // (It is not where a box goes from its place to what holds it.)
        chain.iter().all(|&(n, holder, _)| deep >= n || holder > deep)
    }

    /// Whether the containing block `to` of the box at `own` is one of those around the box at
    /// `path`, each that of the one before. `to`: 0 for that of the page, else 1 more than
    /// how deep the box is.
    fn holds(&self, to: usize, own: &[usize], path: &[usize]) -> bool {
        let Some(deep) = to.checked_sub(1) else { return true };
        if deep >= path.len() || own.len() < deep || path[..deep] != own[..deep] {
            return false;
        }
        Anchors::around(&self.chain(path), deep)
    }

    /// The anchor `name` (`None`: the one of the box itself, the implicit one) for the box `b`:
    /// of those that are laid out before it the last one.
    fn find(&self, name: Option<(&str, Option<NodeId>)>, b: &BoxStyleRef, at: &Around) -> Option<usize> {
        let (list, doc, styled) = (self.list.borrow(), at.all.doc, at.all.styled);
        let implicit = match b {
            BoxStyleRef::Generated { origin, .. } => Some(*origin),
            BoxStyleRef::Node(n) | BoxStyleRef::Anonymous(n) => doc.implicit_anchor(*n),
        };
        // (None in the top layer that is above the box.)
        let layers = doc.top_layer();
        let layer = |n: NodeId| {
            std::iter::successors(Some(n), |&n| doc.flat_parent(n)).find_map(|n| layers.iter().position(|&l| l == n))
        };
        let above = |a: &Anchor| !layers.is_empty() && layer(a.key.node()) > layer(b.node());
        let found = list.iter().enumerate().filter(|(_, a)| {
            let named = match name {
                Some((name, tree)) => tree == a.tree && a.names.iter().any(|n| n == name) && in_scope(name, a, b, doc, styled),
                None => matches!(a.key, BoxStyleRef::Node(n) if Some(n) == implicit),
            };
            named && !above(a) && a.path != at.path && self.holds(at.holder, at.path, &a.path)
        });
        found.max_by(|a, b| a.1.path.cmp(&b.1.path)).map(|(i, _)| i)
    }

    /// The anchor `i` in the containing block of the box `at`, with what is transformed between
    /// them (as far as it is seen from there: its bounding box).
    fn rect_of(&self, i: usize, at: &Around) -> Rect {
        let list = self.list.borrow();
        let (path, warps) = (&list[i].path, self.warps.borrow());
        let chain = self.chain(path);
        let inside = |w: &&(Vec<usize>, crate::Map, bool)| {
            w.0.len() >= at.holder && path.starts_with(&w.0) && Anchors::around(&chain, w.0.len())
        };
        let mut all: Vec<_> = warps.iter().filter(inside).collect();
        all.sort_by_key(|w| std::cmp::Reverse(w.0.len()));
        // (One that is transformed another way is only painted again otherwise.)
        self.follows.set(self.follows.get() || !all.is_empty());
        let all = all.into_iter().fold(None, |inner: Option<crate::Map>, (_, m, deep)| {
            Some(inner.map_or(*m, |inner| m.then(&if *deep { inner } else { inner.flattened() })))
        });
        all.map_or(list[i].rect, |m| m.rect(list[i].rect))
    }

    /// What scrolls or cuts off the anchor `i` in the containing block of the box `at`, from
    /// the inside.
    fn cuts_of(&self, i: usize, at: &Around) -> Vec<(NodeId, Rect)> {
        let list = self.list.borrow();
        let (path, cuts) = (&list[i].path, self.cuts.borrow());
        let chain = self.chain(path);
        let inside = |c: &&Cut| c.path.len() < path.len() && c.path.len() >= at.holder && path.starts_with(&c.path);
        let mut out: Vec<_> = cuts.iter().filter(inside).filter(|c| Anchors::around(&chain, c.path.len())).collect();
        out.sort_by_key(|c| std::cmp::Reverse(c.path.len()));
        out.into_iter().map(|c| (c.node, c.rect)).collect()
    }

    fn scrollers(&self, i: usize, at: &Around) -> Vec<NodeId> {
        self.cuts_of(i, at).into_iter().map(|c| c.0).collect()
    }

    /// Whether the window scrolls the anchor `i` but not the box `at` (1), or the other way (-1).
    fn window(&self, i: usize, at: &Around) -> f32 {
        let in_window = self.chain(&self.list.borrow()[i].path).iter().any(|c| c.1 == 0 && c.2);
        match (at.holder == 0 && at.fixed, in_window) {
            (true, false) => 1.0,
            (false, true) if at.holder == 0 => -1.0,
            _ => 0.0,
        }
    }

    /// How far the anchor `i` is from its place in the containing block of the box `at`, with
    /// all scrolled by `by`.
    fn moved(&self, i: usize, at: &Around, by: &Scrolls) -> (f32, f32) {
        let scroll = |n: NodeId| by.get(&n).copied().unwrap_or_default();
        let cuts = self.cuts_of(i, at);
        let window = self.window(i, at);
        if !cuts.is_empty() || window != 0.0 {
            self.follows.set(true);
        }
        let w = scroll(at.all.doc.root());
        let start = (-w.0 * window, -w.1 * window);
        cuts.into_iter().map(|c| scroll(c.0)).fold(start, |sum, s| (sum.0 - s.0, sum.1 - s.1))
    }

    /// Whether nothing is to be seen of the anchor `i` in the containing block of the box `at`.
    fn out_of_sight(&self, i: usize, at: &Around) -> bool {
        let scrolled = self.scrolled.borrow();
        let (mut r, hidden) = (self.list.borrow()[i].rect, self.list.borrow()[i].hidden);
        hidden || self.cuts_of(i, at).into_iter().any(|(n, cut)| {
            let by = scrolled.get(&n).copied().unwrap_or_default();
            let (x, y) = (r.x - by.0, r.y - by.1);
            let (right, bottom) = ((x + r.width).min(cut.x + cut.width), (y + r.height).min(cut.y + cut.height));
            r = Rect { x: x.max(cut.x), y: y.max(cut.y), ..r };
            (r.width, r.height) = (right - r.x, bottom - r.y);
            r.width <= 0.0 || r.height <= 0.0
        })
    }
}

fn union(a: Rect, b: Rect) -> Rect {
    let (x, y) = (a.x.min(b.x), a.y.min(b.y));
    Rect { x, y, width: (a.x + a.width).max(b.x + b.width) - x, height: (a.y + a.height).max(b.y + b.height) - y }
}

/// Whether no `anchor-scope` keeps `name` of `a` from `b`.
fn in_scope(name: &str, a: &Anchor, b: &BoxStyleRef, doc: &Document, styled: &StyledTree) -> bool {
    let up = |n: NodeId| std::iter::successors(Some(n), |&n| doc.flat_parent(n));
    let (of, own) = (a.key.node(), b.node());
    let scoped = |s: Option<&ComputedStyle>, n: NodeId| {
        let found = s.and_then(|s| s.anchor.as_ref()).filter(|a| a.scope.has(name));
        found.is_some_and(|s| matches!(s.scope, AnchorScope::All) || s.tree(1, doc.enclosing_shadow_root(n)) == a.tree)
    };
    if let BoxStyleRef::Generated { origin, side } = &a.key {
        if scoped(styled.pseudo_style(*origin, side.clone()), *origin) {
            return false;
        }
    }
    // (Nor does one in a scope look for one outside it.)
    let scope = |n: NodeId| up(n).find(|&n| scoped(styled.get(n), n));
    scope(of) == scope(own) || scope(of).is_some_and(|scope| up(own).any(|n| n == scope)) && scope(own).is_none()
}

/// Whether a box styled `s` asks for an anchor.
pub fn asks(s: &ComputedStyle) -> bool {
    matches!(s.position, Position::Absolute | Position::Fixed) && s.asks_anchor()
}

/// Where a box goes if it is placed in one way.
pub(crate) struct Place {
    /// See `Anchored`.
    style: Rc<ComputedStyle>,
    computed: Rc<ComputedStyle>,
    /// The containing block, and the part of it that `position-area` names.
    pub outer: Rect,
    pub cb: Rect,
    /// That without the insets.
    pub within: Rect,
    /// The middle of the default anchor, as a rect without a size.
    pub center: Option<Rect>,
    /// How far its default anchor was scrolled, and on which axes the box goes with it.
    moved: (f32, f32),
    follows: [bool; 2],
    /// Whether the window scrolls the anchor but not the box.
    window: bool,
}

impl Place {
    fn fits(&self, b: &LayoutBox, by: (f32, f32)) -> bool {
        let (r, mut mb) = (self.within, b.dimensions.margin_box());
        (mb.x, mb.y) = (mb.x + by.0, mb.y + by.1);
        let holds = |from: f32, size: f32, at: f32, of: f32| at >= from - 0.05 && at + of <= from + size + 0.05;
        holds(r.x, r.width, mb.x, mb.width) && holds(r.y, r.height, mb.y, mb.height)
    }
}

/// All that placing a box takes.
pub(crate) struct Around<'a> {
    pub all: &'a Absolutes<'a>,
    /// Where the box is, and what holds it (see `Anchors::holds`).
    pub path: &'a [usize],
    pub holder: usize,
    pub fixed: bool,
    pub cb: Rect,
    /// Where the box may be, if its containing block is an area of this grid.
    pub limit: Option<Rect>,
    /// What the containing block scrolls over, if it does.
    pub scrolled: Option<Rect>,
    pub axes: Axes,
    /// The writing mode and direction of the containing block.
    pub lines: (WritingMode, Direction),
}

/// Places `b`, styled `s`, which asks for an anchor: `lay` lays it out in the place it gets.
pub(crate) fn place(b: &mut LayoutBox, s: &ComputedStyle, at: &Around, mut lay: impl FnMut(&mut LayoutBox, &Place)) {
    let a = Rc::new(s.anchor.as_deref().cloned().unwrap_or_default());
    let now = Rc::new(at.all.anchors.scrolled.borrow().clone());
    // E227-M5: as it was the last time, with what it asks for the same.
    let memory = at.all.doc.layout_memory.borrow().clone();
    let kept = memory.as_deref().and_then(|m| m.downcast_ref::<Vec<Kept>>());
    let kept = kept.and_then(|m| m.iter().find(|k| k.key == b.style)).filter(|k| k.data == a && (Rc::ptr_eq(&k.rules, at.all.styled.try_rules()) || k.rules == *at.all.styled.try_rules()));
    let key = b.style.clone();
    let own = at.all.doc.enclosing_shadow_root(key.node());
    let option = |i: usize| match i.checked_sub(1) {
        None => Some((s.clone(), Turn::NONE)),
        Some(i) => at.all.styled.placed_by(at.all.doc, a.tree(3, own), s, a.fallbacks.get(i)?),
    };
    let way = |i: usize, scrolled: &Scrolls| option(i).map(|(style, turn)| at.way(&key, &style, turn, scrolled));
    let last = kept.and_then(|k| Some((k.way, k.scrolled.clone(), way(k.way, &k.scrolled)?)));
    let base = way(0, &now).expect("always there");
    let before = (!a.fallbacks.is_empty()).then(|| b.clone());
    let mut go = |b: &mut LayoutBox, i: usize, to: &Place, scrolled: &Rc<Scrolls>, fresh: &Place| {
        if let Some(before) = &before {
            b.clone_from(before);
        }
        let (style, computed, data) = (to.style.clone(), to.computed.clone(), a.clone());
        b.anchored = Some(Box::new(Anchored { style, computed, way: i, scrolled: scrolled.clone(), data, lines: at.lines, hidden: false, follows: to.window && to.follows.contains(&true) }));
        lay(b, to);
        let by = (fresh.moved.0 - to.moved.0, fresh.moved.1 - to.moved.1);
        let by = (if to.follows[0] { by.0 } else { 0.0 }, if to.follows[1] { by.1 } else { 0.0 });
        let fits = fresh.fits(b, by);
        crate::inline::translate_box(b, by.0, by.1);
        fits
    };
    let others = before.is_some();
    // (With one way to place it there is none to look for.)
    let mut found = last.as_ref().is_some_and(|(i, scrolled, to)| {
        go(b, *i, to, scrolled, &way(*i, &now).expect("as before"))
    });
    if !found && (others || last.is_none()) {
        let mut ways = vec![(0, base)];
        ways.extend((1..=a.fallbacks.len()).filter_map(|i| Some((i, way(i, &now)?))));
        let vertical = at.lines.0.is_vertical();
        let room = |w: &Place| match a.order {
            TryOrder::Normal => 0.0,
            TryOrder::MostWidth => w.within.width,
            TryOrder::MostHeight => w.within.height,
            TryOrder::MostBlockSize => if vertical { w.within.width } else { w.within.height },
            TryOrder::MostInlineSize => if vertical { w.within.height } else { w.within.width },
        };
        ways.sort_by(|a, b| room(&b.1).total_cmp(&room(&a.1)));
        // First that which it had, from where all is now, which it also gets without any.
        let had = last.as_ref().map_or(0, |l| l.0);
        let had = ways.iter().find(|w| w.0 == had).expect("one of them");
        let first = last.iter().map(|_| had);
        found = first.chain(&ways).any(|(i, to)| go(b, *i, to, &now, to));
        if !found && others {
            go(b, had.0, &had.1, &now, &had.1);
        }
    }
    let default = at.default(&key, s);
    let v = a.visibility;
    let sight = || default.is_some_and(|i| at.all.anchors.out_of_sight(i, at));
    let hidden = v.no_overflow && !found || v.anchors_visible && sight() || v.anchors_valid && default.is_none();
    b.anchored.as_mut().expect("placed above").hidden = hidden;
}

impl Around<'_> {
    /// The default anchor of `b`, styled `s`.
    fn default(&self, b: &BoxStyleRef, s: &ComputedStyle) -> Option<usize> {
        let none = AnchorData::default();
        let a = s.anchor.as_deref().unwrap_or(&none);
        let find = |name| self.all.anchors.find(name, b, self);
        let tree = || a.tree(2, self.all.doc.enclosing_shadow_root(b.node()));
        match &a.default {
            PositionAnchor::None => None,
            PositionAnchor::Normal if a.area.is_none() => None,
            PositionAnchor::Normal | PositionAnchor::Auto => find(None),
            PositionAnchor::Name(n) => find(Some((n, tree()))),
        }
    }

    /// How `b` is placed with the style `s`, whose `position-area` is turned by `turn`, with all
    /// scrolled by `scrolled`.
    fn way(&self, b: &BoxStyleRef, s: &ComputedStyle, turn: Turn, scrolled: &Scrolls) -> Place {
        let none = AnchorData::default();
        let a = s.anchor.as_deref().unwrap_or(&none);
        let default = self.default(b, s);
        let rect_of = |i: usize| {
            let (r, by) = (self.all.anchors.rect_of(i, self), self.all.anchors.moved(i, self, scrolled));
            Rect { x: r.x + by.0, y: r.y + by.1, ..r }
        };
        let outer = self.scrolled.filter(|_| default.is_some()).unwrap_or(self.cb);
        let mut follows = [a.area.is_some(); 2];
        let own = (s.writing_mode, s.direction);
        let area = a.area.zip(default).map(|(area, i)| (turn.tracks(area.tracks(self.lines, own)), rect_of(i)));
        let cb = area.map_or(outer, |(tracks, r)| {
            let on = |(from, to): (u8, u8), (cb, size): (f32, f32), (at, of): (f32, f32)| {
                let lines = [cb.min(at), at, at + of, (cb + size).max(at + of)];
                (lines[usize::from(from)], lines[usize::from(to) + 1] - lines[usize::from(from)])
            };
            let (x, width) = on(tracks[0], (outer.x, outer.width), (r.x, r.width));
            let (y, height) = on(tracks[1], (outer.y, outer.height), (r.y, r.height));
            Rect { x, y, width, height }
        });
        let mut ask = |f: &AnchorFn, slot: &'static str| {
            let i = match &f.name {
                Some(n) => self.all.anchors.find(Some((n, a.tree(4, self.all.doc.enclosing_shadow_root(b.node())))), b, self),
                None => default,
            };
            // (One that is scrolled by the same as the default one goes with that.)
            let same = |i: usize, d: usize| i == d || self.all.anchors.scrollers(i, self) == self.all.anchors.scrollers(d, self);
            if !f.size && i.zip(default).is_some_and(|(i, d)| same(i, d)) {
                follows[usize::from(["top", "bottom"].contains(&slot))] = true;
            }
            self.ask(f, slot, rect_of(i?), cb, own)
        };
        let mut style = self.all.styled.with_anchors(self.all.doc, s, &mut ask);
        let computed = Rc::new(style.clone());
        let centers = |a: AlignSelf| a == AlignSelf::AnchorCenter;
        for (i, tracks) in [0, 1].map(|i| (i, area.map(|a| a.0[i]))) {
            let justify = i == usize::from(self.axes.vertical);
            let slot = if justify { &mut style.justify_self } else { &mut style.align_self };
            let set = if i == 0 { [&style.left, &style.right] } else { [&style.top, &style.bottom] }.map(|l| *l != Length::Auto);
            if let (Some(tracks), AlignSelf::Auto | AlignSelf::Normal) = (tracks, *slot) {
                *slot = match tracks {
                    // To the inset that there is.
                    _ if set[0] != set[1] => if set[0] != self.axes.far[i] { AlignSelf::Start } else { AlignSelf::End },
                    (1, 1) => AlignSelf::Center,
                    (0, 2) => AlignSelf::AnchorCenter,
                    // To the anchor.
                    (0, _) if !self.axes.far[i] => AlignSelf::End,
                    (_, 2) if self.axes.far[i] => AlignSelf::End,
                    _ => AlignSelf::Start,
                };
            }
            let center = centers(*slot) && default.is_some();
            follows[i] |= center;
            if tracks.is_some() || center {
                let sides = match i {
                    0 => [&mut style.left, &mut style.right, &mut style.margin_left, &mut style.margin_right],
                    _ => [&mut style.top, &mut style.bottom, &mut style.margin_top, &mut style.margin_bottom],
                };
                sides.into_iter().filter(|l| **l == Length::Auto).for_each(|l| *l = Length::Px(0.0));
            }
        }
        let inset = |l: &Length, of: f32| crate::block::resolve(l, of).unwrap_or(0.0);
        let (left, top) = (inset(&style.left, cb.width), inset(&style.top, cb.height));
        let within = Rect {
            x: cb.x + left,
            y: cb.y + top,
            width: cb.width - left - inset(&style.right, cb.width),
            height: cb.height - top - inset(&style.bottom, cb.height),
        };
        let center = default.map(rect_of).map(|r| Rect { x: r.x + r.width / 2.0, y: r.y + r.height / 2.0, ..Rect::default() });
        let moved = default.map_or((0.0, 0.0), |i| self.all.anchors.moved(i, self, scrolled));
        let window = default.is_some_and(|i| self.all.anchors.window(i, self) > 0.0);
        let outer = if area.is_some() { self.limit.unwrap_or(outer) } else { outer };
        Place { style: Rc::new(style), computed, outer, cb, within, center, moved, follows, window }
    }

    /// What `f` is in the property `slot` with the anchor `r`.
    fn ask(&self, f: &AnchorFn, slot: &str, r: Rect, cb: Rect, own: (WritingMode, Direction)) -> Option<f32> {
        let side = ["top", "right", "bottom", "left"].iter().position(|s| *s == slot);
        if f.size {
            let vertical = |(mode, _): (WritingMode, Direction)| mode.is_vertical();
            let height = match &*f.what {
                "width" => false,
                "height" => true,
                "block" => !vertical(self.lines),
                "inline" => vertical(self.lines),
                "self-block" => !vertical(own),
                "self-inline" => vertical(own),
                _ => ["top", "bottom", "height"].iter().any(|s| slot.ends_with(s)),
            };
            return Some(if height { r.height } else { r.width });
        }
        let side = side?;
        let y = side % 2 == 0;
        let (low, size) = if y { (r.y, r.height) } else { (r.x, r.width) };
        // Whether the start of the axis is at its far end.
        let far = |lines: (WritingMode, Direction)| {
            let s = starfish_style::side_of(lines.0, lines.1, y == lines.0.is_vertical(), true);
            matches!(s, 1 | 2)
        };
        let inside_low = matches!(side, 0 | 3);
        let part = match (&*f.what, y) {
            ("top", true) | ("left", false) => 0.0,
            ("bottom", true) | ("right", false) => 1.0,
            ("top" | "bottom" | "left" | "right", _) => return None,
            ("inside", _) => if inside_low { 0.0 } else { 1.0 },
            ("outside", _) => if inside_low { 1.0 } else { 0.0 },
            ("center", _) => 0.5,
            ("start", _) => f32::from(u8::from(far(self.lines))),
            ("end", _) => f32::from(u8::from(!far(self.lines))),
            ("self-start", _) => f32::from(u8::from(far(own))),
            ("self-end", _) => f32::from(u8::from(!far(own))),
            (percent, _) => {
                let math = starfish_css::serialize_specified_math(&format!("calc({percent})"))?;
                let number = math.trim_start_matches("calc(").trim_end_matches(')').strip_suffix('%')?;
                let part = number.parse::<f32>().ok()? / 100.0;
                if far(self.lines) { 1.0 - part } else { part }
            }
        };
        let at = low + part * size;
        Some(match side {
            0 => at - cb.y,
            1 => cb.x + cb.width - at,
            2 => cb.y + cb.height - at,
            _ => at - cb.x,
        })
    }
}
