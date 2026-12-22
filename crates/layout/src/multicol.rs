//! Multi-column layout (E18-M2, E142-M3): dispatched from `layout_block` when a
//! box has `column-count` or `column-width` set. The content between two
//! spanners (`column-span: all`) is laid out as one long column, which is then
//! cut: `parts` finds where the columns end (CSS Break 3 §4), and `split` parts
//! the boxes there.
// shortcut: one cut goes through everything side by side, and a background or a
// rounded corner starts anew in each part; upgrade with a fragment tree when a
// page breaks tables or painted boxes over columns.

use std::collections::HashMap;

use starfish_dom::Document;
use starfish_style::{
    Break, ColumnFill, ColumnSpan, ComputedStyle, Direction, Length, Overflow, Position,
    StyledTree,
};

use crate::block::{content_from_specified, layout_absolutes, layout_block, layout_block_children};
use crate::block::{relative_offset, resolve, resolve_or_zero};
use crate::boxtree::{is_out_of_flow, BoxKind, LayoutBox};
use crate::cache::LayoutCache;
use crate::dimensions::{Dimensions, Rect};
use crate::float::FloatContext;
use crate::inline::translate_box;
use crate::margins::independent;
use crate::measure::{ImageSource, TextMeasurer};

/// Resolve the used column count and column width from the available content
/// width `u`, the inter-column `gap`, and the (optional) `count`/`width`.
///
/// - width only: `used = max(1, floor((U+G)/(W+G)))`
/// - count only: `used = max(1, count)`
/// - both: `used = max(1, min(count, floor((U+G)/(W+G))))`
///
/// `col_w = (U - (used-1)*G) / used`, clamped to `>= 0`. A non-positive `W+G`
/// (degenerate width) falls back to a single column.
pub(crate) fn resolve_columns(
    u: f32,
    gap: f32,
    count: Option<u32>,
    width: Option<f32>,
) -> (u32, f32) {
    let by_width = |w: f32| -> u32 {
        let wg = w + gap;
        if wg <= 0.0 {
            1
        } else {
            (((u + gap) / wg).floor() as i32).max(1) as u32
        }
    };
    let used = match (count, width) {
        (None, Some(w)) => by_width(w),
        (Some(c), None) => c.max(1),
        (Some(c), Some(w)) => c.max(1).min(by_width(w)),
        // Should not happen (dispatch guards on at least one being set), but be
        // safe: a single column.
        (None, None) => 1,
    };
    let col_w = ((u - (used - 1) as f32 * gap) / used as f32).max(0.0);
    (used, col_w)
}

/// The used `column-gap` of a multi-column box `width` wide: `normal` is 1em.
pub(crate) fn column_gap(s: &ComputedStyle, width: f32) -> f32 {
    match &s.column_gap {
        Length::Auto => s.font_size,
        g => resolve_or_zero(g, width),
    }
}

/// Lay out the children of the multi-column container `b`, `own_h` high when that
/// is known. Returns the height of its content.
#[allow(clippy::too_many_arguments)]
pub(crate) fn layout_multicol(
    b: &mut LayoutBox,
    own_h: Option<f32>,
    s: &ComputedStyle,
    styled: &StyledTree,
    doc: &Document,
    m: &dyn TextMeasurer,
    images: &dyn ImageSource,
    cache: &LayoutCache,
) -> f32 {
    let content = b.dimensions.content;
    let gap = column_gap(s, content.width);
    let col_width_px = s.column_width.as_ref().and_then(|l| match l {
        Length::Px(p) => Some(*p),
        _ => None,
    });
    let (n, col_w) = resolve_columns(content.width, gap, s.column_count, col_width_px);
    let room = own_h.or_else(|| {
        let d = &b.dimensions;
        let edges = d.padding.top + d.padding.bottom + d.border.top + d.border.bottom;
        let cb = b.cb_height.filter(|_| s.max_height != Length::Auto);
        let max = match (&s.max_height, cb) {
            (Length::Px(p), _) => Some(*p),
            (l, Some(cb)) => resolve(l, cb),
            _ => None,
        };
        max.map(|h| content_from_specified(h, s.box_sizing, edges))
    });

    let source: Vec<LayoutBox> = b.children.iter().map(LayoutBox::fresh).collect();
    let mut rest = std::mem::take(&mut b.children);
    let (mut placed, mut rules) = (Vec::new(), Vec::new());
    let mut y = content.y;
    // The bottom margin of the spanner just above.
    let mut open = 0.0_f32;
    loop {
        let spanner = take_spanner(&mut rest, styled, doc);
        if !rest.is_empty() {
            let mut long = LayoutBox::new(BoxKind::BlockContainer, b.style.clone());
            long.children = std::mem::take(&mut rest);
            long.cb_height = b.cb_height;
            long.first_line = b.first_line && placed.is_empty();
            long.dimensions.content = Rect { y, width: col_w, height: 0.0, ..content };
            let (cb, floats) = (long.dimensions, &mut FloatContext::default());
            layout_block_children(&mut long, s, cb, styled, doc, m, images, floats, cache);
            put_absolutes(&mut long, styled, doc, m, images, cache);
            lift_floats(&mut long, styled);
            relative_boxes(&mut long, styled, -1.0);
            let room = room.map(|h| (content.y + h - y).max(0.0));
            let fills = s.column_fill == ColumnFill::Auto && spanner.is_none();
            let (h, parts) = columns(&long, styled, n, room, fills);
            // The columns at the end of a box with a height go down to its bottom.
            let rule = room.filter(|_| spanner.is_none() && own_h.is_some()).unwrap_or(h);
            for (i, part) in parts.iter().enumerate() {
                let along = i as f32 * (col_w + gap);
                let rtl = s.direction == Direction::Rtl;
                let dx = if rtl { content.width - col_w - along } else { along };
                if i > 0 {
                    let mid = along - gap / 2.0;
                    let x = if rtl { content.width - mid } else { mid };
                    rules.push(Rect { x, y: y - content.y, width: 0.0, height: rule });
                }
                let mut column = LayoutBox::new(BoxKind::BlockContainer, b.style.clone());
                (column.dimensions.content.width, column.cb_height) = (col_w, long.cb_height);
                let below = match parts.get(i + 1) {
                    Some(next) => {
                        let cut = Cut { end: part.end, floor: part.origin + h, from: next.from };
                        let kids = std::mem::take(&mut long.children);
                        let (up, down) = split_all(kids, styled, &cut);
                        long.children = down;
                        up
                    }
                    None => std::mem::take(&mut long.children),
                };
                column.children = below;
                for c in &mut column.children {
                    translate_box(c, dx, y - part.origin);
                }
                relative_boxes(&mut column, styled, 1.0);
                placed.append(&mut column.children);
            }
            y += h;
            if h > 0.0 {
                open = 0.0;
            }
        }
        let Some((mut spanner, after)) = spanner else { break };
        // The margins of two spanners in a row collapse.
        if let Some(s) = spanner.own_style(styled) {
            y -= open.min(resolve_or_zero(&s.margin_top, content.width)).max(0.0);
        }
        let at = Rect { y, height: 0.0, ..content };
        let cb = Dimensions { content: at, ..Default::default() };
        let floats = &mut FloatContext::default();
        layout_block(&mut spanner, cb, styled, doc, m, images, floats, cache);
        y += spanner.dimensions.margin_box().height;
        open = spanner.dimensions.margin.bottom;
        placed.push(spanner);
        rest = after;
    }
    b.children = placed;
    b.source = Some(source);
    b.column_rules = rules;
    y - content.y
}

/// Take the first spanner out of `children`, with what comes after it; what comes
/// before it stays. It can be in a block among them, which it divides.
// shortcut: both parts of such a block have its margin, border and padding at the
// top and the bottom, and its effects (`opacity`) are not on the spanner; upgrade
// when a page has a spanner in a decorated block.
fn take_spanner(
    children: &mut Vec<LayoutBox>,
    styled: &StyledTree,
    doc: &Document,
) -> Option<(LayoutBox, Vec<LayoutBox>)> {
    for i in 0..children.len() {
        let c = &mut children[i];
        let flows = |s: &&ComputedStyle| !c.is_inline_level() && !is_out_of_flow(s);
        let Some(s) = c.own_style(styled).filter(flows) else { continue };
        if s.column_span == ColumnSpan::All {
            let after = children.split_off(i + 1);
            return children.pop().map(|c| (c, after));
        }
        let alone = s.holds_fixed() || independent(c, s, styled, doc);
        if c.kind != BoxKind::BlockContainer || alone {
            continue;
        }
        if let Some((spanner, inner)) = take_spanner(&mut c.children, styled, doc) {
            let mut lower = shell(c);
            lower.children = inner;
            let mut after = vec![lower];
            after.append(&mut children.split_off(i + 1));
            return Some((spanner, after));
        }
    }
    None
}

/// `b` without its children.
fn shell(b: &mut LayoutBox) -> LayoutBox {
    let kids = (std::mem::take(&mut b.children), b.source.take());
    let copy = b.clone();
    (b.children, b.source) = kids;
    copy
}

/// Move the relatively positioned blocks in `b` by their offset (`sign` 1), or
/// back to where they are in the flow (-1), where the columns are cut.
fn relative_boxes(b: &mut LayoutBox, styled: &StyledTree, sign: f32) {
    let width = b.dimensions.content.width;
    for c in b.children.iter_mut().filter(|c| c.kind != BoxKind::LineBox) {
        if let Some(s) = style(c, styled).filter(|s| s.position == Position::Relative) {
            let (dx, dy) = relative_offset(s, width, c.cb_height, c.cb_rtl);
            if (dx, dy) != (0.0, 0.0) {
                translate_box(c, sign * dx, sign * dy);
            }
        }
        relative_boxes(c, styled, sign);
    }
}

/// Place the absolutely positioned boxes whose containing block is in the column:
/// they are cut with it. The others are placed with those of the page.
fn put_absolutes(
    b: &mut LayoutBox,
    styled: &StyledTree,
    doc: &Document,
    m: &dyn TextMeasurer,
    images: &dyn ImageSource,
    cache: &LayoutCache,
) {
    fn outer(b: &LayoutBox, styled: &StyledTree, held: bool) -> bool {
        let held = held || b.holds(styled).1;
        let own = |s: &ComputedStyle| s.position == Position::Fixed && !held || s.anchor.is_some();
        style(b, styled).is_some_and(own) || b.children.iter().any(|c| outer(c, styled, held))
    }
    for c in &mut b.children {
        if is_absolute(c, styled) {
            continue;
        }
        if !c.holds(styled).0 || outer(c, styled, false) {
            put_absolutes(c, styled, doc, m, images, cache);
            continue;
        }
        let none = Rect::default();
        let anchors = Default::default();
        layout_absolutes(c, (none, false), none, None, styled, doc, m, images, cache, &anchors);
        fn settle(b: &mut LayoutBox) {
            b.settled = true;
            b.children.iter_mut().for_each(settle);
        }
        settle(c);
    }
}

/// Put the floats on the lines in `b` before their line: one can be cut where a
/// line is not.
fn lift_floats(b: &mut LayoutBox, styled: &StyledTree) {
    if monolithic(b, styled) {
        return;
    }
    for mut c in std::mem::take(&mut b.children) {
        if c.kind == BoxKind::LineBox {
            let kids = std::mem::take(&mut c.children).into_iter();
            let (mut floats, rest): (Vec<_>, _) = kids.partition(|f| is_float(f, styled));
            b.children.append(&mut floats);
            c.children = rest;
        } else {
            lift_floats(&mut c, styled);
        }
        b.children.push(c);
    }
}

/// What is no distance.
const EPS: f32 = 0.05;

/// What a column takes of the long column: from `from` on, with `origin` at its
/// top, down to `end`.
struct Part {
    from: f32,
    origin: f32,
    end: f32,
}

/// The height of the columns and what is in them: in `room`, or as low as `n` of
/// them can be. `fills`: one after the other.
fn columns(
    long: &LayoutBox,
    styled: &StyledTree,
    n: u32,
    room: Option<f32>,
    fills: bool,
) -> (f32, Vec<Part>) {
    let top = long.dimensions.content.y;
    let mut low = Lows::new();
    let end = long.children.iter().map(|c| lowest(c, styled, &mut low)).fold(top, f32::max);
    let parts = |h: f32| parts(long, styled, &low, h, end);
    let total = long.dimensions.content.height;
    if fills {
        let parts = parts(room.unwrap_or(f32::INFINITY));
        // Without a height just a forced break ends a column.
        let used = parts.iter().map(|p| p.end - p.origin).fold(0.0, f32::max);
        return (room.unwrap_or(if parts.len() > 1 { used } else { total }), parts);
    }
    let tall = tallest(long, styled);
    let least = (total / n as f32).max(tall);
    let n = parts(f32::INFINITY).len().max(n as usize);
    let fits = |h: f32| parts(h).len() <= n;
    let mut h = least;
    if !fits(h) {
        // Each column is seldom short of more than the tallest thing.
        let mut low = h;
        h = least + tall;
        if !fits(h) {
            low = h;
            h = total.max(end - top).max(least);
        }
        while h - low > 0.02 {
            let mid = (low + h) / 2.0;
            *(if fits(mid) { &mut h } else { &mut low }) = mid;
        }
        let used = parts(h).iter().map(|p| p.end - p.origin).fold(0.0, f32::max);
        h = used.max(least);
    }
    let h = room.map_or(h, |r| h.min(r));
    (h, parts(h))
}

/// The highest thing in `b` that no column can end in.
fn tallest(b: &LayoutBox, styled: &StyledTree) -> f32 {
    let lines: Vec<f32> = lines(b).map(|l| l.dimensions.content.height).collect();
    let (orphans, widows) = least_lines(b, styled);
    let own = match lines.len() < orphans + widows {
        true => lines.iter().sum(),
        false => {
            let (first, last) = (&lines[..orphans], &lines[lines.len() - widows..]);
            let ends = first.iter().sum::<f32>().max(last.iter().sum());
            lines.iter().copied().fold(ends, f32::max)
        }
    };
    let blocks = b.children.iter().filter(|c| c.kind != BoxKind::LineBox);
    blocks.filter(|c| !is_absolute(c, styled)).fold(own, |most, c| {
        most.max(match monolithic(c, styled) || avoids_break(c, styled) {
            true => c.dimensions.border_box().height,
            false => tallest(c, styled),
        })
    })
}

/// Where the columns of `long` are cut when they are `h` high; `end`: of what is
/// in them.
fn parts(long: &LayoutBox, styled: &StyledTree, low: &Lows, h: f32, end: f32) -> Vec<Part> {
    let mut parts = Vec::new();
    let top = long.dimensions.content.y;
    let (mut from, mut origin) = (top, top);
    // (A page can ask for any number of columns.)
    while h > EPS && parts.len() < 1000 {
        let floor = origin + h;
        let mut y = floor;
        while let Some(up) = higher(long, (styled, low), from, (y, floor)) {
            y = up;
        }
        if end <= y + EPS {
            break;
        }
        let mut next = resume(long, (styled, low), (y, floor));
        if next.from <= from + EPS {
            next = Part { from: floor.max(from + 1.0), origin: floor.max(from + 1.0), end: floor };
        }
        parts.push(Part { from, origin, end: next.end });
        (from, origin) = (next.from, next.origin);
    }
    parts.push(Part { from, origin, end });
    parts
}

/// The top and bottom border edge.
fn extent(b: &LayoutBox) -> (f32, f32) {
    let r = b.dimensions.border_box();
    (r.y, r.y + r.height)
}

fn lines(b: &LayoutBox) -> impl Iterator<Item = &LayoutBox> {
    b.children.iter().filter(|c| c.kind == BoxKind::LineBox)
}

/// `orphans` and `widows`.
fn least_lines(b: &LayoutBox, styled: &StyledTree) -> (usize, usize) {
    b.style(styled).map_or((2, 2), |s| (s.orphans as usize, s.widows as usize))
}

/// The style of `b`, which a line borrows from the block it is in.
fn style<'a>(b: &LayoutBox, styled: &'a StyledTree) -> Option<&'a ComputedStyle> {
    b.own_style(styled).filter(|_| !matches!(b.kind, BoxKind::LineBox | BoxKind::TextRun))
}

/// Out of the flow: a float, or an absolutely positioned box that has its place.
fn is_float(b: &LayoutBox, styled: &StyledTree) -> bool {
    style(b, styled).is_some_and(is_out_of_flow) && !is_unplaced(b, styled)
}

fn is_absolute(b: &LayoutBox, styled: &StyledTree) -> bool {
    let position = style(b, styled).map(|s| s.position);
    matches!(position, Some(Position::Absolute | Position::Fixed))
}

/// An absolutely positioned box at its static position, not laid out yet.
fn is_unplaced(b: &LayoutBox, styled: &StyledTree) -> bool {
    !b.settled && is_absolute(b, styled)
}

fn avoids_break(b: &LayoutBox, styled: &StyledTree) -> bool {
    style(b, styled).is_some_and(|s| s.breaks.2.avoids_column())
}

/// Whether what is below `b` in it is not seen.
fn clips(b: &LayoutBox, styled: &StyledTree) -> bool {
    b.overflow(styled).y != Overflow::Visible && !lets_out(b, styled)
}

/// Whether an absolutely positioned box in `b` has its containing block outside.
fn lets_out(b: &LayoutBox, styled: &StyledTree) -> bool {
    let out = |c: &LayoutBox| is_absolute(c, styled) && !is_unplaced(c, styled);
    !b.holds(styled).0 && b.children.iter().any(|c| out(c) || lets_out(c, styled))
}

/// The lowest edge of the boxes in a long column, each with what is in it.
type Lows = HashMap<*const LayoutBox, f32>;

fn lowest(b: &LayoutBox, styled: &StyledTree, low: &mut Lows) -> f32 {
    let mut bottom = extent(b).1;
    if !monolithic(b, styled) && !clips(b, styled) {
        for c in b.children.iter().filter(|c| !is_unplaced(c, styled)) {
            bottom = bottom.max(lowest(c, styled, low));
        }
    }
    low.insert(b, bottom);
    bottom
}

/// Whether nothing can break in `b` (CSS Break 3 §4.1).
fn monolithic(b: &LayoutBox, styled: &StyledTree) -> bool {
    if !matches!(b.kind, BoxKind::BlockContainer | BoxKind::AnonymousBlock) || b.replaced_block {
        return true;
    }
    // (These paint what is not in their children.)
    if b.border_lines.is_some() || b.legend.is_some() || b.captions != (0.0, 0.0) {
        return true;
    }
    style(b, styled).is_some_and(|s| {
        let scrolls = s.overflow.scrolls() && !lets_out(b, styled);
        s.size_contained().1 || scrolls || s.writing_mode.is_vertical()
    })
}

/// The break wanted before `b` or the first box in it, or after `b` or the last.
fn wanted<'a>(mut b: &'a LayoutBox, styled: &StyledTree, after: bool) -> Break {
    loop {
        let breaks = style(b, styled).map_or((Break::Auto, Break::Auto, Break::Auto), |s| s.breaks);
        let own = if after { breaks.1 } else { breaks.0 };
        let flows = |c: &&'a LayoutBox| c.kind != BoxKind::LineBox && !is_float(c, styled);
        let inner = match after {
            true => b.children.iter().rev().find(flows),
            false => b.children.iter().find(flows),
        };
        match inner {
            Some(c) if own == Break::Auto => b = c,
            _ => return own,
        }
    }
}

/// Where a column with the content from `from` on, that would end at `y`, has to
/// end higher up: at a forced break, or not in the middle of something. `floor`:
/// the bottom of the column.
fn higher(
    p: &LayoutBox,
    (styled, low): (&StyledTree, &Lows),
    from: f32,
    (y, floor): (f32, f32),
) -> Option<f32> {
    if let Some(up) = between_lines(p, styled, from, y) {
        return Some(up);
    }
    let (mut before, mut past): (Option<&LayoutBox>, bool) = (None, false);
    let blocks = p.children.iter().filter(|c| c.kind != BoxKind::LineBox);
    for c in blocks.filter(|c| !is_absolute(c, styled)) {
        let (top, bottom) = extent(c);
        if top > y + EPS && std::mem::replace(&mut past, true) {
            continue; // Of those below just the first can want no break before it.
        }
        let flows = !is_float(c, styled);
        let below = low.get(&(c as *const _)).copied().unwrap_or(bottom);
        if top < from && below <= from + EPS {
            before = if flows { Some(c) } else { before };
            continue; // All of it is in a column before.
        }
        if let Some(q) = before.filter(|_| flows && top > from + EPS) {
            let breaks = [wanted(q, styled, true), wanted(c, styled, false)];
            if breaks.iter().any(|b| b.forces_column()) {
                if top < y - EPS {
                    return Some(top);
                }
            } else if breaks.iter().any(|b| b.avoids_column())
                && (extent(q).1 - EPS..=top + EPS).contains(&y)
            {
                // The last line of the box before comes along, or all of it.
                let line = q.children.last().filter(|c| c.kind == BoxKind::LineBox);
                let up = line.map_or(extent(q).0, |l| extent(l).0);
                if up > from + EPS && up < y - EPS {
                    return Some(up);
                }
            }
        }
        if flows {
            before = Some(c);
        }
        let whole = monolithic(c, styled);
        let inside = top < y - EPS && bottom > y + EPS;
        // (Nor does a column end in the border or padding above the content.)
        let edge = y < c.dimensions.content.y - EPS;
        if inside && top > from + EPS && (whole || edge || avoids_break(c, styled)) {
            return Some(top);
        }
        if whole || !inside && clips(c, styled) {
            continue;
        }
        // What sticks out of a box that ends above has the room of the column.
        let to = if bottom <= y + EPS && below <= floor + EPS { floor } else { y };
        if let Some(up) = higher(c, (styled, low), from, (to, floor)).filter(|up| *up < y - EPS) {
            // Not between the top of a box and the first one in it.
            let first = up <= c.dimensions.content.y + EPS && top > from + EPS;
            return Some(if first { up.min(top) } else { up });
        }
    }
    None
}

/// [`higher`] for a box of lines: at the top of one, with `orphans` and `widows`.
fn between_lines(p: &LayoutBox, styled: &StyledTree, from: f32, y: f32) -> Option<f32> {
    let lines: Vec<&LayoutBox> = lines(p).collect();
    let first = lines.iter().position(|l| extent(l).0 >= from - EPS)?;
    let cut = lines.iter().position(|l| extent(l).1 > y + EPS)?;
    if cut < first || extent(lines[first]).0 >= y - EPS {
        return None;
    }
    let (orphans, widows) = least_lines(p, styled);
    let mut at = cut.min(lines.len().saturating_sub(widows));
    if first == 0 && at < orphans {
        at = 0;
    }
    if at <= first {
        // All of it goes to the next column, if it is not at the top of this one.
        let top = extent(lines[first]).0;
        if first == 0 && top > from + EPS {
            return Some(top);
        }
        at = cut.max(first + 1);
    }
    Some(extent(lines.get(at)?).0).filter(|top| *top < y - EPS)
}

/// Where the content goes on after a column that ends at `y`: the margins between
/// two boxes are dropped there, but for the one below a forced break.
fn resume(p: &LayoutBox, (styled, low): (&StyledTree, &Lows), (y, floor): (f32, f32)) -> Part {
    let (mut before, mut after): (Option<f32>, Option<&LayoutBox>) = (None, None);
    let mut over: Option<Part> = None;
    for c in p.children.iter().filter(|c| !is_absolute(c, styled)) {
        let (top, bottom) = extent(c);
        let below = low.get(&(c as *const _)).copied().unwrap_or(bottom);
        if top < y - EPS && (bottom > y + EPS || below > floor + EPS) {
            let part = match monolithic(c, styled) {
                true => Part { from: bottom, origin: bottom, end: bottom },
                false => resume(c, (styled, low), (y, floor)),
            };
            if over.as_ref().is_none_or(|o| part.from < o.from) {
                over = Some(part);
            }
        } else if is_float(c, styled) {
            continue;
        } else if top < y - EPS {
            before = Some(before.map_or(bottom, |b| b.max(bottom)));
        } else if after.is_none_or(|a| top < extent(a).0) {
            after = Some(c);
        }
    }
    match (over, before, after) {
        (Some(part), ..) => part,
        (None, Some(end), Some(c)) => {
            let forced = wanted(c, styled, false).forces_column();
            let margin = if forced { c.dimensions.margin.top.max(0.0) } else { 0.0 };
            let from = extent(c).0;
            Part { from, origin: from - margin, end }
        }
        _ => Part { from: y, origin: y, end: y },
    }
}

/// Where a box is parted: the column above has content down to `end` and goes on to
/// `floor`; the one below starts with what is at `from`.
struct Cut {
    end: f32,
    floor: f32,
    from: f32,
}

fn split_all(
    kids: Vec<LayoutBox>,
    styled: &StyledTree,
    cut: &Cut,
) -> (Vec<LayoutBox>, Vec<LayoutBox>) {
    let (mut up, mut down) = (Vec::new(), Vec::new());
    for c in kids {
        let (above, below) = split(c, styled, cut);
        up.extend(above);
        down.extend(below);
    }
    (up, down)
}

/// The parts of `b` in the column above and in those below.
fn split(
    mut b: LayoutBox,
    styled: &StyledTree,
    cut: &Cut,
) -> (Option<LayoutBox>, Option<LayoutBox>) {
    let (top, bottom) = extent(&b);
    let late = top >= cut.from - EPS;
    let kept = bottom <= cut.from + EPS
        && (clips(&b, styled) || lowest(&b, styled, &mut Lows::new()) <= cut.floor + EPS);
    if monolithic(&b, styled) || is_unplaced(&b, styled) || kept {
        return if late { (None, Some(b)) } else { (Some(b), None) };
    }
    let (up, down) = split_all(std::mem::take(&mut b.children), styled, cut);
    if down.is_empty() && !late && bottom <= cut.from + EPS {
        b.children = up;
        return (Some(b), None);
    }
    if up.is_empty() && late {
        b.children = down;
        return (None, Some(b));
    }
    // A box as high as its content reaches down to the end of the column.
    let auto = style(&b, styled).is_none_or(|s| s.height == Length::Auto);
    let reaches = auto && !up.is_empty() && bottom > cut.from + EPS && cut.floor.is_finite();
    let mut lower = shell(&mut b);
    trim(&mut lower, cut.from, f32::INFINITY);
    lower.children = down;
    trim(&mut b, f32::NEG_INFINITY, cut.end);
    if reaches {
        b.dimensions.content.height += (cut.floor - cut.end).max(0.0);
    }
    b.children = up;
    (Some(b), Some(lower))
}

/// Leave of `b` what is between `lo` and `hi`: no border, padding or margin where
/// it is cut.
fn trim(b: &mut LayoutBox, lo: f32, hi: f32) {
    let (top, bottom) = extent(b);
    let d = &mut b.dimensions;
    let content = [d.content.y, d.content.y + d.content.height];
    let tops = [top, top + d.border.top, content[0], content[1], bottom - d.border.bottom, bottom];
    let kept = |i: usize| (tops[i + 1].min(hi) - tops[i].max(lo)).max(0.0);
    (d.border.top, d.padding.top, d.content.height) = (kept(0), kept(1), kept(2));
    (d.padding.bottom, d.border.bottom) = (kept(3), kept(4));
    d.content.y = top.max(lo).min(hi) + d.border.top + d.padding.top;
    let up = d.content.y - tops[2];
    for r in &mut b.column_rules {
        let (from, to) = ((r.y - up).max(0.0), (r.y - up + r.height).min(d.content.height));
        (r.y, r.height) = (from, (to - from).max(0.0));
    }
    if top < lo {
        d.margin.top = 0.0;
    }
    if bottom > hi {
        d.margin.bottom = 0.0;
    }
}
