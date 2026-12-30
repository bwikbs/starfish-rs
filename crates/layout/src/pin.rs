//! E108-M8: where scrolling leaves `position: fixed` and `sticky` boxes (CSS
//! Positioned Layout 3 §3.4, §3.5). Layout puts them where they are with nothing
//! scrolled; [`pin`] moves them in the finished tree, so painting, hit testing
//! and what scripts read need not know. The next layout starts from the tree as
//! it was ([`unpin`]).

use starfish_style::{ComputedStyle, Display, Length, Position, StyledTree};

use crate::block::{resolve, resolve_or_zero};
use crate::boxtree::{BoxKind, LayoutBox};
use crate::dimensions::{EdgeSizes, Rect};
use crate::inline::translate_box;

/// The boxes `pin` moved, as they were, by their place in the tree.
pub(crate) type Pins = Vec<(Vec<usize>, LayoutBox)>;

struct Pin<'a> {
    styled: &'a StyledTree,
    /// What the window shows of the page.
    window: Rect,
    scrolled: &'a dyn Fn(&LayoutBox) -> (f32, f32),
    pins: Pins,
    path: Vec<usize>,
    follows: bool,
}

/// What is around a box.
#[derive(Clone, Copy)]
struct Around {
    /// The content boxes of the nearest block and the nearest table.
    block: Rect,
    table: Rect,
    /// What the nearest scroll container shows, for boxes in the flow, absolutely
    /// positioned and fixed ones; `None`: the window.
    scroller: [Option<Rect>; 3],
    /// Whether a transformed box holds the fixed ones.
    held: bool,
    /// How far the boxes around it were moved; `None`: no box was.
    moved: Option<(f32, f32)>,
}

/// Move the fixed and sticky boxes in `root` to where they are while the window
/// shows `window` of the page and the scroll containers are `scrolled`. Returns
/// whether some of them follow the window.
pub fn pin(
    root: &mut LayoutBox,
    styled: &StyledTree,
    window: Rect,
    scrolled: &dyn Fn(&LayoutBox) -> (f32, f32),
) -> bool {
    unpin(root);
    if !styled.has_pinned() {
        return false; // E146-M3: the common case
    }
    let mut p = Pin { styled, window, scrolled, pins: Vec::new(), path: Vec::new(), follows: false };
    let content = root.dimensions.content;
    let at = Around { block: content, table: content, scroller: [None; 3], held: false, moved: None };
    p.walk(root, at);
    root.pins = (!p.pins.is_empty()).then(|| Box::new(p.pins));
    p.follows
}

/// Undo `pin`.
pub fn unpin(root: &mut LayoutBox) {
    for (path, was) in root.pins.take().into_iter().flat_map(|p| *p) {
        *path.iter().fold(&mut *root, |b, &i| &mut b.children[i]) = was;
    }
}

impl Pin<'_> {
    fn walk(&mut self, b: &mut LayoutBox, mut at: Around) {
        let inline = matches!(b.kind, BoxKind::LineBox | BoxKind::TextRun | BoxKind::InlineBox);
        let own = b.own_style(self.styled).filter(|_| !matches!(b.kind, BoxKind::LineBox | BoxKind::TextRun));
        let position = own.map_or(Position::Static, |s| s.position);
        let scroller = match position {
            Position::Absolute => at.scroller[1],
            Position::Fixed => at.scroller[2],
            _ => at.scroller[0],
        };
        // E108-M6: a box placed against an anchor scrolls with the anchor.
        // shortcut: as if every anchor scrolled with the page; follow a fixed
        // anchor when a page has one.
        let anchored = own.and_then(|s| s.anchor.as_ref()).is_some_and(|a| {
            a.position_area.is_some() || a.sides.iter().any(Option::is_some)
        });
        let by = match (position, own) {
            (Position::Fixed, _) if !at.held && !anchored => {
                self.follows = true;
                let moved = at.moved.unwrap_or_default();
                (self.window.x - moved.0, self.window.y - moved.1)
            }
            (Position::Sticky, Some(s)) => {
                self.follows |= scroller.is_none();
                // shortcut: the containing block of a grid item is its area, not
                // the grid; keep the area when a page has sticky ones in rows.
                let part = matches!(
                    s.display,
                    Display::TableCell | Display::TableRow | Display::TableHeaderGroup | Display::TableRowGroup
                        | Display::TableFooterGroup
                );
                let within = if part { at.table } else { at.block };
                stick(b, s, scroller.unwrap_or(self.window), within)
            }
            _ => (0.0, 0.0),
        };
        if by != (0.0, 0.0) {
            if at.moved.is_none() {
                self.pins.push((self.path.clone(), b.clone()));
            }
            translate_box(b, by.0, by.1);
            if position == Position::Sticky {
                b.stuck = by;
            }
            let moved = at.moved.unwrap_or_default();
            at.moved = Some((moved.0 + by.0, moved.1 + by.1));
        }

        let content = b.dimensions.content;
        // E108-M6: an anonymous block is no element's containing block (Chrome).
        if !inline && b.kind != BoxKind::AnonymousBlock {
            at.block = content;
            if own.is_some_and(|s| matches!(s.display, Display::Table | Display::InlineTable)) {
                at.table = content;
            }
        }
        let mut inner = scroller;
        if !inline && b.overflow(self.styled).scrolls() {
            let by = (self.scrolled)(b);
            // As in browsers, its padding is not in view.
            let mut seen = Rect { x: content.x + by.0, y: content.y + by.1, ..content };
            // E207-M4: along an axis that is only cut off it is in view of what is around.
            let axes = b.overflow(self.styled).axes();
            if axes.contains(&false) {
                self.follows |= scroller.is_none();
                let around = scroller.unwrap_or(self.window);
                if axes[0] {
                    (seen.y, seen.height) = (around.y, around.height);
                } else {
                    (seen.x, seen.width) = (around.x, around.width);
                }
            }
            inner = Some(seen);
            // What is straight in a scroll container has all of its content to go.
            let [(left, right), (up, down)] = b.scroll_range(self.styled);
            at.block.x += left;
            at.block.width += right - left;
            at.block.y += up;
            at.block.height += down - up;
        }
        let (absolute, fixed) = b.holds(self.styled);
        // E108-M6: what the root has holds nothing in the window (Chrome).
        let fixed = fixed && !self.path.is_empty();
        at.held |= fixed;
        at.scroller =
            [inner, if absolute { inner } else { at.scroller[1] }, if fixed { inner } else { at.scroller[2] }];
        for (i, c) in b.children.iter_mut().enumerate() {
            self.path.push(i);
            self.walk(c, at);
            self.path.pop();
        }
    }
}

/// How far `b` goes to stay in what is `seen`, within its containing block.
fn stick(b: &LayoutBox, s: &ComputedStyle, seen: Rect, within: Rect) -> (f32, f32) {
    let (border, d) = (b.dimensions.border_box(), &b.dimensions);
    let EdgeSizes { mut top, mut right, mut bottom, mut left } = d.margin;
    // E108-M6: an `auto` margin keeps nothing from the containing block's edge.
    for (m, l) in [(&mut top, &s.margin_top), (&mut right, &s.margin_right), (&mut bottom, &s.margin_bottom), (&mut left, &s.margin_left)] {
        if *l == Length::Auto {
            *m = 0.0;
        }
    }
    // E207-M4: nor what is left of the line after a box narrower than that.
    right = right.min(resolve_or_zero(&s.margin_right, within.width).max(0.0));
    let axis = |from: &Length, to: &Length, view: (f32, f32), b: (f32, f32), margins: (f32, f32), cb: (f32, f32)| {
        // How far it can go each way.
        let (back, on) = ((cb.0 - (b.0 - margins.0)).min(0.0), (cb.0 + cb.1 - (b.0 + b.1 + margins.1)).max(0.0));
        let mut by = 0.0;
        // A page shown whole has no end to stick to.
        let base = if view.1.is_finite() { view.1 } else { 0.0 };
        if resolve(to, base).is_some() {
            let end = view.0 + view.1 - resolve_or_zero(to, base);
            by = (end - (b.0 + b.1)).min(0.0).max(back);
        }
        if resolve(from, base).is_some() {
            let start = view.0 + resolve_or_zero(from, base);
            by = f32::max(by, (start - b.0).min(on));
        }
        by
    };
    let x = axis(
        &s.left, &s.right, (seen.x, seen.width), (border.x, border.width), (left, right), (within.x, within.width),
    );
    let y = axis(
        &s.top, &s.bottom, (seen.y, seen.height), (border.y, border.height), (top, bottom), (within.y, within.height),
    );
    (x, y)
}
