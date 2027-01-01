//! E226-M1: where a scroll container comes to rest (CSS Scroll Snap 1).

use starfish_style::{ComputedStyle, Position, PseudoElement, StyledTree};

use crate::boxtree::{BoxKind, BoxStyleRef, LayoutBox};
use crate::rects::transform_of;
use crate::space::Map;
use crate::Rect;
use starfish_dom::{Document, NodeId, SnapTarget, Snapped};

/// An element that a scroll container snaps to; each pair is for x and y, and from the
/// start of the snapport of the container when that is not scrolled.
struct Area {
    of: SnapTarget,
    /// From, to.
    side: [(f32, f32); 2],
    align: [Option<Align>; 2],
    always: bool,
}

#[derive(Clone, Copy, PartialEq)]
enum Align {
    Start,
    Center,
    End,
}

/// A position on one axis (not a number: anywhere), and where the other axis may be for its
/// area to be seen.
#[derive(Clone, Copy)]
struct Found {
    at: f32,
    seen: (f32, f32),
}

impl Found {
    fn with(&self, other: &Found) -> bool {
        let within = |at: f32, (from, to): (f32, f32)| !(at <= from || at >= to);
        within(self.at, other.seen) && within(other.at, self.seen)
    }
}

/// A scroll container with a `scroll-snap-type`.
pub struct Snapper {
    /// The size of its snapport.
    size: [f32; 2],
    range: [(f32, f32); 2],
    axes: [bool; 2],
    mandatory: bool,
    /// Whether the block axis is that of x.
    pub(crate) vertical: bool,
    areas: Vec<Area>,
}

/// As it is there now: whether two positions are the same.
fn same(a: f32, b: f32) -> bool {
    (a - b).abs() < 0.1
}

impl Snapper {
    /// That of the box `b`; `window`: `b` is the root element's, and what scrolls is the
    /// window, of this size over a page of that, with the writing mode of this style.
    #[allow(clippy::type_complexity)]
    pub fn of(
        b: &LayoutBox,
        styled: &StyledTree,
        window: Option<((f32, f32), (f32, f32), &ComputedStyle)>,
    ) -> Option<Snapper> {
        let style = b.own_style(styled)?;
        let kind = style.scroll_snap.as_ref()?.snap_type.as_deref()?;
        let lines = window.map_or(style, |w| w.2);
        let vertical = lines.writing_mode.is_vertical();
        let axes = match kind.split_whitespace().next()? {
            "x" => [true, false],
            "y" => [false, true],
            "both" => [true, true],
            "inline" => [!vertical, vertical],
            "block" => [vertical, !vertical],
            _ => return None,
        };
        let (port, range) = match window {
            Some((size, page, _)) => {
                let range = [(0.0, (page.0 - size.0).max(0.0)), (0.0, (page.1 - size.1).max(0.0))];
                (Rect { x: 0.0, y: 0.0, width: size.0, height: size.1 }, range)
            }
            None if b.overflow(styled).scrolls() => (b.dimensions.padding_box(), b.scroll_range(styled)),
            None => return None,
        };
        let pad = style.scroll_padding();
        let side = |i: usize, of: f32| pad[i].resolve(of).max(0.0);
        let (top, right) = (side(0, port.height), side(1, port.width));
        let (bottom, left) = (side(2, port.height), side(3, port.width));
        let size = [(port.width - left - right).max(0.0), (port.height - top - bottom).max(0.0)];
        let holds = if window.is_some() { (true, false) } else { b.holds(styled) };
        let mut walk = Walk { styled, container: lines, from: (port.x + left, port.y + top), size, areas: Vec::new(), known: Default::default() };
        let holds = [true, holds.0, holds.1];
        b.children.iter().for_each(|c| walk.see(c, holds, &Map::Flat([1.0, 0.0, 0.0, 1.0, 0.0, 0.0])));
        let mandatory = kind.split_whitespace().nth(1) == Some("mandatory");
        Some(Snapper { size, range, axes, mandatory, vertical, areas: walk.areas })
    }

    fn clamp(&self, axis: usize, at: f32) -> f32 {
        at.min(self.range[axis].1).max(self.range[axis].0)
    }

    /// Where the area `a` rests on `axis`.
    fn rest(&self, a: &Area, axis: usize) -> Option<Found> {
        let ((from, to), size) = (a.side[axis], self.size[axis]);
        let at = match a.align[axis].filter(|_| self.axes[axis])? {
            Align::Start => from,
            Align::End => to - size,
            Align::Center => (from + to - size) / 2.0,
        };
        Some(Found { at: self.clamp(axis, at), seen: self.seen(a, axis) })
    }

    fn seen(&self, a: &Area, axis: usize) -> (f32, f32) {
        let (from, to) = a.side[1 - axis];
        // (An empty one is seen also at the edge.)
        let more = if to > from { 0.0 } else { 0.1 };
        (from - self.size[1 - axis] - more, to + more)
    }

    /// The position on `axis` nearest to `to`, which is seen with `cross`; `from`: only
    /// further in the direction from there. `stops`: only of `scroll-snap-stop: always`,
    /// the first.
    fn nearest(&self, axis: usize, to: f32, from: Option<f32>, cross: &Found, stops: bool) -> Option<Found> {
        // `proximity` is up to the browser; this is what Chrome does.
        let mut least = if self.mandatory || stops { f32::INFINITY } else { self.size[axis] / 3.0 };
        let base = from.filter(|_| stops).unwrap_or(to);
        let mut best = None;
        for a in self.areas.iter().filter(|a| a.always || !stops) {
            let Some(rest) = self.rest(a, axis) else { continue };
            let free = if stops { Vec::new() } else { self.free(a, axis, to, cross) };
            for at in std::iter::once(rest.at).chain(free) {
                let found = Found { at, ..rest };
                let back = from.is_some_and(|from| same(at, from) || (at > from) != (to > from));
                let far = (at - base).abs();
                if far < least && !back && found.with(cross) {
                    (least, best) = (far, Some(found));
                }
            }
        }
        best
    }

    /// Within an area larger than the snapport it may be anywhere where no other area comes
    /// in: the position nearest to `to` in each of the gaps between those.
    fn free(&self, a: &Area, axis: usize, to: f32, cross: &Found) -> Vec<f32> {
        let ((from, end), size) = (a.side[axis], self.size[axis]);
        if end - from <= size {
            return Vec::new();
        }
        let inside = |s: &(f32, f32)| s.1 > from && s.0 < end && !(s.0 <= from && s.1 >= end);
        let seen = |o: &&Area| {
            let (least, most) = self.seen(o, axis);
            o.align[axis].is_some() && !(cross.at <= least || cross.at >= most)
        };
        let mut others: Vec<_> = self.areas.iter().filter(seen).map(|o| o.side[axis]).filter(inside).collect();
        others.sort_by(|a, b| a.0.total_cmp(&b.0));
        let (mut gap, mut out) = (from, Vec::new());
        for (start, stop) in others.into_iter().chain([(end, end)]) {
            if start > gap || gap == from {
                out.push(self.clamp(axis, to.min(start - size).max(gap)));
            }
            gap = gap.max(stop);
        }
        out
    }

    fn best(&self, axis: usize, to: f32, from: Option<f32>, onward: bool, cross: &Found) -> Option<Found> {
        let found = self.nearest(axis, to, from.filter(|_| onward), cross, false);
        let stop = from.and_then(|from| Some((from, self.nearest(axis, to, Some(from), cross, true)?)));
        match (found, stop) {
            (Some(f), Some((from, s))) if (s.at - from).abs() > (f.at - from).abs() => Some(f),
            (_, Some((_, s))) => Some(s),
            (None, None) if onward && self.mandatory => self.nearest(axis, to, None, cross, false),
            (found, None) => found,
        }
    }

    /// Where a scroll to `to` ends; `from`: one that went by some distance, from there, where
    /// it does not end again when it goes `onward`.
    pub fn snap(&self, to: (f32, f32), from: Option<(f32, f32)>, onward: bool) -> (f32, f32) {
        let to = [self.clamp(0, to.0), self.clamp(1, to.1)];
        let from = from.map(|f| [f.0, f.1]);
        let any = |at: f32| Found { at, seen: (f32::NEG_INFINITY, f32::INFINITY) };
        let best = |axis: usize, cross: &Found| {
            let start = from.map(|f| f[axis]);
            // (It did not go anywhere on this axis.)
            if start.is_some_and(|s| same(s, to[axis])) {
                return self.nearest(axis, to[axis], None, cross, false).filter(|f| same(f.at, to[axis]));
            }
            self.best(axis, to[axis], start, onward && start.is_some(), cross)
        };
        // Each where it is best; when not both of them can be seen there, one of them, and the
        // other where it can be: what is nearer.
        let (mut x, mut y) = (best(0, &any(f32::NAN)), best(1, &any(f32::NAN)));
        match (x, y) {
            // (Others than these two may be there as well.)
            (Some(a), Some(b)) if self.aligned((a.at, b.at)).iter().all(|on| !on.is_empty()) => {}
            (Some(a), Some(b)) => {
                let far = |f: Option<(Found, Found)>| f.map_or(f32::INFINITY, |(x, y)| (x.at - to[0]).hypot(y.at - to[1]));
                let (with_x, with_y) = (best(1, &a).map(|y| (a, y)), best(0, &b).map(|x| (x, b)));
                let (first, second) = if far(with_x) < far(with_y) { (with_x, with_y) } else { (with_y, with_x) };
                (x, y) = first.or(second).unzip();
            }
            (Some(_), None) => x = best(0, &any(to[1])),
            (None, Some(_)) => y = best(1, &any(to[0])),
            (None, None) => {}
        }
        (x.map_or(to[0], |f| f.at), y.map_or(to[1], |f| f.at))
    }

    /// What is aligned on each axis when it is scrolled to `at`, in tree order.
    pub fn aligned(&self, at: (f32, f32)) -> [Vec<SnapTarget>; 2] {
        let at = [at.0, at.1];
        std::array::from_fn(|axis| {
            let cross = Found { at: at[1 - axis], seen: (f32::NEG_INFINITY, f32::INFINITY) };
            let on = self.areas.iter().filter(|a| self.holds(a, axis, at[axis], &cross));
            on.map(|a| a.of).collect()
        })
    }

    /// Whether the area `a` lets it rest at `at`.
    fn holds(&self, a: &Area, axis: usize, at: f32, cross: &Found) -> bool {
        let Some(rest) = self.rest(a, axis).filter(|r| r.with(cross)) else { return false };
        same(rest.at, at) || self.free(a, axis, at, cross).into_iter().any(|f| same(f, at))
    }

    /// Where it is when `of` is aligned on `axis` (`None`: that has no such position).
    pub fn rest_of(&self, of: SnapTarget, axis: usize) -> Option<f32> {
        let a = self.areas.iter().find(|a| a.of == of)?;
        Some(self.rest(a, axis)?.at)
    }
}

/// What the scroll container `container` snaps to.
struct Walk<'a> {
    styled: &'a StyledTree,
    container: &'a ComputedStyle,
    /// Where its snapport starts.
    from: (f32, f32),
    size: [f32; 2],
    areas: Vec<Area>,
    /// The area of each.
    known: std::collections::HashMap<SnapTarget, usize>,
}

impl Walk<'_> {
    /// `moves`: whether the container moves what is in the flow there, and the absolutely
    /// positioned and the fixed boxes.
    fn see(&mut self, b: &LayoutBox, moves: [bool; 3], map: &Map) {
        if moves == [false; 3] {
            return;
        }
        let own = b.own_style(self.styled).filter(|_| !matches!(b.kind, BoxKind::LineBox | BoxKind::TextRun));
        let mine = match own.map_or(Position::Static, |s| s.position) {
            Position::Absolute => moves[1],
            Position::Fixed => moves[2],
            _ => moves[0],
        };
        let moved = transform_of(b, self.styled).map(|m| map.then(&m));
        let map = moved.as_ref().unwrap_or(map);
        let snap = own.and_then(|s| Some((s, s.scroll_snap.as_ref()?)));
        if let Some((s, align)) = snap.filter(|_| mine).and_then(|(s, snap)| Some((s, snap.snap_align.as_deref()?))) {
            self.add(b, s, align, map);
        }
        // What is in another one is for that.
        let inner = mine && !own.is_some_and(|_| b.overflow(self.styled).scrolls());
        let holds = b.holds(self.styled);
        let moves = [inner, if holds.0 { inner } else { moves[1] }, if holds.1 { inner } else { moves[2] }];
        b.children.iter().for_each(|c| self.see(c, moves, map));
    }

    fn add(&mut self, b: &LayoutBox, s: &ComputedStyle, align: &str, map: &Map) {
        let r = map.rect(b.dimensions.border_box());
        let m = s.scroll_margin();
        let (x, y) = (r.x - self.from.0, r.y - self.from.1);
        let side = [(x - m[3], x + r.width + m[1]), (y - m[0], y + r.height + m[2])];
        let of = target(&b.style);
        if let Some(&i) = self.known.get(&of) {
            // Another part of it, on another line or in another column.
            let a = &mut self.areas[i];
            a.side = [0, 1].map(|i| (a.side[i].0.min(side[i].0), a.side[i].1.max(side[i].1)));
            return;
        }
        // The axes are those of the container, or of the box when it is larger than that.
        let larger = side.iter().zip(self.size).any(|(s, size)| s.1 - s.0 > size);
        let by = if larger { s } else { self.container };
        let mut words = align.split_whitespace();
        let block = words.next().unwrap_or("none");
        let inline = words.next().unwrap_or(block);
        let of_word = |word: &str, far: bool| match word {
            "start" => Some(if far { Align::End } else { Align::Start }),
            "end" => Some(if far { Align::Start } else { Align::End }),
            "center" => Some(Align::Center),
            _ => None,
        };
        let (block, inline) = (of_word(block, by.writing_mode.from_right()), of_word(inline, by.starts_far()));
        let align = if by.writing_mode.is_vertical() { [block, inline] } else { [inline, block] };
        let always = s.scroll_snap.as_ref().is_some_and(|s| s.always);
        self.known.insert(of, self.areas.len());
        self.areas.push(Area { of, side, align, always });
    }
}

fn target(of: &BoxStyleRef) -> SnapTarget {
    let part = match of {
        BoxStyleRef::Generated { side: PseudoElement::Before, .. } => 1,
        BoxStyleRef::Generated { side: PseudoElement::After, .. } => 2,
        BoxStyleRef::Generated { .. } => 3,
        _ => 0,
    };
    (of.node(), part)
}

fn up(doc: &Document, n: NodeId) -> impl Iterator<Item = NodeId> + '_ {
    std::iter::successors(Some(n), |&n| doc.composed_parent(n))
}

/// Whether the focus is in it, and the target of the fragment.
fn worth(doc: &Document, t: &SnapTarget) -> (bool, bool) {
    let has = |n: Option<NodeId>| t.1 == 0 && n.is_some_and(|n| up(doc, n).any(|n| n == t.0));
    (has(doc.interaction().focus), has(doc.interaction().target))
}

/// E226-M2: of the targets `on` an axis the one to stay with when the layout changes, where
/// those on the other axis are `other`: that which has the focus, the one of the fragment,
/// one for both axes, the innermost one, the first.
fn preferred(doc: &Document, on: &[SnapTarget], other: &[SnapTarget]) -> Option<SnapTarget> {
    // (What has another one in it.)
    let outer = |t: &SnapTarget| {
        on.iter().any(|o| o != t && up(doc, o.0).skip(usize::from(o.1 == 0)).any(|n| n == t.0) && t.1 == 0)
    };
    // (Of several with the same worth `max_by_key` takes the last.)
    on.iter().rev().max_by_key(|t| (worth(doc, t), !outer(t), other.contains(t))).copied()
}

impl Snapper {
    /// That of the window, if it snaps, of this size over the page `root`.
    pub fn of_window(root: &LayoutBox, styled: &StyledTree, doc: &Document, size: (f32, f32)) -> Option<Snapper> {
        let id = root.style.node();
        let body = doc.children(id).into_iter().find(|&n| doc.tag_name(n) == Some("body"));
        let lines = styled.get(body.unwrap_or(id))?;
        Snapper::of(root, styled, Some((size, crate::page_extent(root, styled, doc, size), lines)))
    }

    /// What `on`, as in [`Snapped`], makes the snap targets on the block and the inline axis.
    pub fn targets(&self, doc: &Document, on: &[Vec<SnapTarget>; 2]) -> [Option<SnapTarget>; 2] {
        let of = |axis: usize| preferred(doc, &on[axis], &on[1 - axis]);
        if self.vertical { [of(0), of(1)] } else { [of(1), of(0)] }
    }

    /// E226-M2: where it is from `was` on when it is laid out again: where it stays with what
    /// it was aligned with, else at the nearest.
    pub fn stay(&self, doc: &Document, was: Option<&Snapped>, at: (f32, f32)) -> Snapped {
        let at = [at.0, at.1];
        let any = |axis: usize| Found { at: at[axis], seen: (f32::NEG_INFINITY, f32::INFINITY) };
        let to = |axis: usize| {
            let on = &was?.on;
            let there: Vec<_> = on[axis].iter().copied().filter(|&t| self.rest_of(t, axis).is_some()).collect();
            let target = preferred(doc, &there, &on[1 - axis])?;
            let area = self.areas.iter().find(|a| a.of == target)?;
            let (from, end) = area.side[axis];
            // It covers the snapport: there it stays, unless another one is in it now.
            let covers = from <= at[axis] && end >= at[axis] + self.size[axis];
            if covers && !self.holds(area, axis, at[axis], &any(1 - axis)) {
                return None;
            }
            let rest = self.rest(area, axis)?;
            Some((worth(doc, &target), if covers { Found { at: at[axis], ..rest } } else { rest }))
        };
        let free = |kept: &Found, axis: usize| self.nearest(axis, at[axis], None, kept, false).map_or(at[axis], |f| f.at);
        let (x, y) = match (to(0), to(1)) {
            (Some((_, x)), Some((_, y))) if x.with(&y) => (x.at, y.at),
            // Not both can be seen: that with the focus or of the fragment, or on the block axis.
            (Some((a, x)), Some((b, _))) if a > b || a == b && self.vertical => (x.at, free(&x, 1)),
            (_, Some((_, y))) => (free(&y, 0), y.at),
            (Some((_, x)), None) => (x.at, free(&x, 1)),
            (None, None) => self.snap((at[0], at[1]), None, false),
        };
        let mut on = self.aligned((x, y));
        // What became aligned only now is none of them.
        for (on, was) in on.iter_mut().zip(was.iter().flat_map(|w| &w.on)) {
            if on.iter().any(|t| was.contains(t)) {
                on.retain(|t| was.contains(t));
            }
        }
        Snapped { at: (x, y), on, moving: false }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::{box_for, build, find_id, FixedMeasurer};
    use crate::{layout, NoImages};

    /// That of `#s`, 100 px wide and high, and the document.
    fn snapper(kind: &str, inside: &str) -> (Snapper, Document) {
        let css = format!(
            "#s {{ width: 100px; height: 100px; overflow: hidden; position: relative; scroll-snap-type: {kind} }}
             i {{ position: absolute; display: block; width: 40px; scroll-snap-align: start none }}"
        );
        let end = "<i style='top:1900px;left:1900px;height:100px;scroll-snap-align:none'></i>";
        let (doc, styled) = build(&format!("<html><body><div id=s>{inside}{end}</div></body></html>"), &css);
        let root = layout(&doc, &styled, 400.0, &FixedMeasurer { per: 10.0 }, &NoImages);
        let s = Snapper::of(box_for(&root, find_id(&doc, "s")).unwrap(), &styled, None).unwrap();
        (s, doc)
    }

    #[test]
    fn where_it_comes_to_rest() {
        let areas = "<i style='top:0;height:50px'></i><i style='top:200px;height:500px'></i>\
                     <i style='top:400px;height:50px'></i><i style='top:800px;height:50px;scroll-snap-stop:always'></i>\
                     <i style='top:1000px;height:50px'></i>";
        let (s, _) = snapper("y mandatory", areas);
        let to = |y: f32, from: Option<f32>, onward| s.snap((0.0, y), from.map(|f| (0.0, f)), onward).1;
        assert_eq!((to(90.0, None, false), to(120.0, None, false)), (0.0, 200.0));
        // In the large one it may be anywhere but where the small one comes in.
        assert_eq!((to(250.0, None, false), to(320.0, None, false), to(460.0, None, false)), (250.0, 300.0, 460.0));
        // Onward it leaves where it was; neither passes the one where it always stops.
        assert_eq!((to(40.0, Some(0.0), true), to(40.0, Some(0.0), false)), (200.0, 0.0));
        assert_eq!((to(1000.0, Some(600.0), true), to(1000.0, Some(600.0), false), to(1000.0, None, false)), (800.0, 800.0, 1000.0));
        // By proximity only from near by.
        let (s, _) = snapper("y", areas);
        assert_eq!((s.snap((0.0, 30.0), None, false).1, s.snap((0.0, 60.0), None, false).1), (0.0, 60.0));
    }

    #[test]
    fn both_axes_have_something_to_see() {
        // Of two at the same place on one axis the other one is seen.
        let four = [(0, 0), (1000, 0), (0, 1000), (1000, 1000)];
        let four = four.map(|(x, y)| format!("<i style='left:{x}px;top:{y}px;height:40px;scroll-snap-align:start'></i>"));
        let (s, _) = snapper("both mandatory", &four.concat());
        assert_eq!(s.snap((900.0, 800.0), None, false), (1000.0, 1000.0));
        // With none in the corner, the nearer one.
        let (s, _) = snapper("both mandatory", &four[..3].concat());
        assert_eq!(s.snap((900.0, 800.0), None, false), (1000.0, 0.0));
    }

    #[test]
    fn it_stays_with_what_it_is_snapped_to() {
        let areas = |b: u32| format!("<i id=a style='top:200px;height:50px'></i><i id=b style='top:{b}px;height:50px'></i>");
        let (s, mut doc) = snapper("y mandatory", &areas(200));
        let now = s.stay(&doc, None, (0.0, 180.0));
        assert_eq!((now.at.1, now.on[1].len()), (200.0, 2));
        // The first one; or that with the focus.
        let (later, _) = snapper("y mandatory", &areas(300));
        assert_eq!(later.stay(&doc, Some(&now), now.at).at.1, 200.0);
        doc.set_interaction(starfish_dom::Interaction { focus: Some(find_id(&doc, "b")), ..doc.interaction() });
        let moved = later.stay(&doc, Some(&now), now.at);
        assert_eq!((moved.at.1, moved.on[1].len()), (300.0, 1));
        // What comes to the same place is not one of them.
        let (again, _) = snapper("y mandatory", &areas(200));
        assert_eq!(again.stay(&doc, Some(&moved), moved.at).on[1].len(), 1);
    }
}
