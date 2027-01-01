//! Multi-column layout (E18-M2, E142-M3): dispatched from `layout_block` when a
//! box has `column-count` or `column-width` set. The content between two
//! spanners (`column-span: all`) is laid out as one long column, which is then
//! cut: `parts` finds where the columns end (CSS Break 3 §4), and `split` parts
//! the boxes there.
// shortcut: one cut goes through everything side by side, and a background or a
// rounded corner starts anew in each part; upgrade with a fragment tree when a
// page breaks tables or painted boxes over columns.

use std::collections::HashMap;

use starfish_dom::{Document, NodeId};
use starfish_style::text_box::TextBoxTrim;
use starfish_style::{
    Break, ColumnFill, ColumnSpan, ComputedStyle, Direction, Length, Overflow, Position,
    StyledTree,
};

use crate::block::{content_from_specified, layout_block, Absolutes, layout_block_children};
use crate::block::{join_trim, pass_trim, relative_offset, resolve, resolve_or_zero};
use crate::boxtree::{is_out_of_flow, BoxKind, BoxStyleRef, LayoutBox};
use crate::cache::LayoutCache;
use crate::dimensions::{Dimensions, Rect};
use crate::float::FloatContext;
use crate::gaps::{in_columns, ColumnRow, Room, Rules};
use crate::inline::{slack, translate_box};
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
            (((u + gap + slack(u)) / wg).floor() as i32).max(1) as u32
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
        Length::Px(p) => Some(p.max(1.0)),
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
    let (parts, last) = at_spanners(std::mem::take(&mut b.children), styled, doc);
    let (mut placed, rules) = (Vec::new(), Rules::of(s));
    let mut y = content.y;
    // In a column itself: the room to the end of that one, below `y`.
    let known = match b.style {
        BoxStyleRef::Node(n) => cache.rows.borrow().get(&n).copied(),
        _ => None,
    };
    let around = |y: f32| {
        known.map(|(first, others)| match y - content.y - first {
            past if past < -EPS => -past,
            past => others - (past + EPS).rem_euclid(others) + EPS,
        })
    };
    // E214-M4
    let high = s.column_height.as_ref().map(|h| resolve_or_zero(h, 0.0));
    let own = s.columns_wrap().then(|| OwnRows {
        top: content.y,
        high: high.or(room),
        gap: match &s.row_gap {
            Length::Auto => s.font_size,
            g => resolve_or_zero(g, own_h.unwrap_or(0.0)),
        },
    });
    let room = high.or(room);
    let left = |y: f32| {
        let own_left = own.as_ref().and_then(|o| o.left(y));
        around(y).map_or(own_left, |a| Some(own_left.map_or(a, |o| o.min(a))))
    };
    let begin = |y: f32| own.as_ref().map_or(y, |o| o.begin(y));
    let mut cuts: Vec<ColumnRow> = Vec::new();
    // The bottom margin of the spanner just above.
    let mut open = 0.0_f32;
    // E219-M4: the first thing in it is trimmed at the start, also in the other columns beside
    // it, and the last one at the end.
    let trims = join_trim(b.trim, s);
    let plain = trims.start || trims.end;
    let plain = plain.then(|| {
        let mut s = s.clone();
        s.text_box_trim = TextBoxTrim::default();
        s
    });
    let (mut first, ends_in) = (true, last.is_empty().then(|| parts.len().wrapping_sub(1)));
    let parts = parts.into_iter().map(|(kids, spanner)| (kids, Some(spanner)));
    for (nth, (mut kids, spanner)) in parts.chain([(last, None)]).enumerate() {
        let mut trim = TextBoxTrim { start: trims.start && first, end: trims.end && spanner.is_none() };
        if !kids.is_empty() {
            first = false;
            y = begin(y);
            let mut nested = Vec::new();
            nested_in(&kids, styled, &mut nested);
            // To lay it out again with the ends of the columns known to those in it.
            let fresh = || kids.iter().map(LayoutBox::fresh).collect::<Vec<_>>();
            // shortcut: just for the outer two of columns in columns in columns (and
            // the outer four with boxes of one column), as each level multiplies the
            // laps; share them when a page nests more.
            let (real, all) = cache.columns.get();
            if !nested.is_empty() {
                cache.columns.set((real + u32::from(n > 1), all + 1));
            }
            let again = (!nested.is_empty() && real < 2 && all < 4).then(fresh);
            for n in &nested {
                cache.rows.borrow_mut().remove(&n.0);
            }
            let mut laps = 0;
            let (mut long, rows) = loop {
                let mut long = LayoutBox::new(BoxKind::BlockContainer, b.style.clone());
                long.children = kids;
                long.cb_height = b.cb_height;
                long.first_line = b.first_line && placed.is_empty();
                long.dimensions.content = Rect { y, width: col_w, height: 0.0, ..content };
                (long.trim, long.trim_cut) = (trim, trim);
                let s = plain.as_ref().unwrap_or(s);
                let (cb, floats) = (long.dimensions, &mut FloatContext::default());
                layout_block_children(&mut long, s, cb, styled, doc, m, images, floats, cache);
                long.source = None;
                put_absolutes(&mut long, styled, doc, m, images, cache);
                lift_floats(&mut long, styled);
                relative_boxes(&mut long, styled, -1.0);
                let room = room.filter(|_| own.is_none()).map(|h| (content.y + h - y).max(0.0));
                let fills = s.column_fill == ColumnFill::Auto && spanner.is_none();
                let rows = rows(&Long::new(&long, styled), n, room, fills, &left, own.as_ref());
                match &again {
                    Some(k) if laps < 4 && plan_rows(&long, &rows, styled, cache) => {
                        (laps, kids) = (laps + 1, k.clone());
                    }
                    _ => break (long, rows),
                }
                cache.measures.borrow_mut().clear();
            };
            cache.columns.set((real, all));
            // What `measures` has can be the height of a box around one that has
            // rows, so the rows are not in its key: nothing measured with other rows
            // is there, as it is emptied when they change and when this is done.
            if laps > 0 {
                cache.measures.borrow_mut().clear();
            }
            let parts: Vec<&Part> = rows.iter().flat_map(|r| &r.parts).collect();
            let (mut k, strays) = (0, long.children.iter().any(|c| strays(c, styled)));
            let (mut lifts, mut late) = (Vec::new(), f32::NEG_INFINITY);
            if parts.len() > 1 {
                lifted(&long.children, styled, late, &mut lifts);
                lifts.sort_by(|a, b| a.0.total_cmp(&b.0));
                turn(&mut long.children);
            }
            let mut lifts = lifts.into_iter().peekable();
            for (nth, row) in rows.iter().enumerate() {
                // The columns at the end of a box with a height go down to its bottom.
                let last = spanner.is_none() && nth + 1 == rows.len();
                let bottom = own_h.filter(|_| last).map(|h| (content.y + h - row.y).max(0.0));
                let rule = bottom.unwrap_or(row.h);
                let rtl = s.direction == Direction::Rtl;
                // E214-M2
                let to = match own.as_ref().and_then(|o| o.left(row.y)).filter(|_| last) {
                    Some(left) => row.y + left,
                    None => row.y + rule,
                };
                let after = rows.get(nth + 1).filter(|_| own.is_some());
                let mut filled = 0;
                for (i, part) in row.parts.iter().enumerate() {
                    k += 1;
                    let along = i as f32 * (col_w + gap);
                    let dx = if rtl { content.width - col_w - along } else { along };
                    let mut column = LayoutBox::new(BoxKind::BlockContainer, b.style.clone());
                    (column.dimensions.content.width, column.cb_height) = (col_w, long.cb_height);
                    column.children = std::mem::take(&mut long.children);
                    if let Some(next) = parts.get(k) {
                        let (end, floor) = (part.end, part.origin + row.h);
                        let from = next.from;
                        while let Some((_, top)) = lifts.next_if(|l| l.0 < from) {
                            late = late.max(top);
                        }
                        let cut = Cut { end, floor, from, strays, late };
                        (column.children, long.children) =
                            split_all(column.children, false, styled, &cut);
                    }
                    if parts.len() > 1 {
                        turn(&mut column.children);
                    }
                    for c in &mut column.children {
                        translate_box(c, dx, row.y - part.origin);
                    }
                    relative_boxes(&mut column, styled, 1.0);
                    if !column.children.is_empty() {
                        filled = i + 1;
                    }
                    placed.append(&mut column.children);
                }
                cuts.push(ColumnRow {
                    from: row.y - content.y,
                    to: to - content.y,
                    filled,
                    after: after.map(|next| next.y - to),
                });
            }
            let end = rows.last().map_or(y, |r| r.y + r.h);
            if end > y {
                open = 0.0;
            }
            y = end;
            // E214-M4: the last row is as high as the others.
            let to = rows.last().and_then(|r| own.as_ref()?.end(r.y)).filter(|_| spanner.is_none());
            y = to.filter(|to| y <= to + 1.0).unwrap_or(y);
        }
        let Some(mut spanner) = spanner else { break };
        trim = TextBoxTrim { start: trims.start && first, end: trims.end && ends_in == Some(nth) };
        first = false;
        pass_trim(&mut spanner, trim, TextBoxTrim::default(), styled);
        y = begin(y);
        // The margins of two spanners in a row collapse.
        if let Some(s) = spanner.own_style(styled) {
            y -= open.min(resolve_or_zero(&s.margin_top, content.width)).max(0.0);
        }
        let at = Rect { y, height: 0.0, ..content };
        let cb = Dimensions { content: at, ..Default::default() };
        let floats = &mut FloatContext::default();
        layout_block(&mut spanner, cb, styled, doc, m, images, floats, cache);
        let height = spanner.dimensions.margin_box().height;
        // (E214-M4: one goes on through the gap below its row.)
        let whole = own.is_some() || monolithic(&spanner, styled) || avoids_break(&spanner, styled);
        let to = match whole {
            true => height,
            false => {
                let mut levels = Levels::new();
                note(&spanner, styled, true, &mut levels);
                needed(&spanner, styled, &levels, y).map_or(0.0, |to| to - y)
            }
        };
        if let Some(l) = left(y).filter(|l| to > l + EPS && left(y + l) > Some(l + EPS)) {
            let l = begin(y + l) - y;
            translate_box(&mut spanner, 0.0, l);
            y += l;
        }
        y += height;
        open = spanner.dimensions.margin.bottom;
        placed.push(spanner);
    }
    b.children = placed;
    b.source = Some(source);
    b.in_rows = known.is_some();
    if let Some(rules) = rules {
        let room = Room { size: (content.width, 0.0), far: (s.direction == Direction::Rtl, false) };
        b.gap_lines = in_columns(rules, &cuts, (n as usize, s.column_count.is_some()), (col_w, gap), room);
    }
    y - content.y
}

/// Part `children` at the spanners: each with what comes before it, and what is after
/// the last. One can be in a block among them, which it divides.
// shortcut: both parts of such a block have its margin, border and padding at the
// top and the bottom, and its effects (`opacity`) are not on the spanner; upgrade
// when a page has a spanner in a decorated block.
fn at_spanners(
    children: Vec<LayoutBox>,
    styled: &StyledTree,
    doc: &Document,
) -> (Vec<(Vec<LayoutBox>, LayoutBox)>, Vec<LayoutBox>) {
    let (mut parts, mut rest) = (Vec::new(), Vec::new());
    for mut c in children {
        let flows = |s: &&ComputedStyle| !c.is_inline_level() && !is_out_of_flow(s);
        if let Some(s) = c.own_style(styled).filter(flows) {
            if s.column_span == ColumnSpan::All {
                parts.push((std::mem::take(&mut rest), c));
                continue;
            }
            let alone = s.holds_fixed() || independent(&c, s, styled, doc);
            if c.kind == BoxKind::BlockContainer && !alone {
                let kids = std::mem::take(&mut c.children);
                let (inner, last) = at_spanners(kids, styled, doc);
                for (before, spanner) in inner {
                    let mut upper = shell(&mut c);
                    upper.children = before;
                    rest.push(upper);
                    parts.push((std::mem::take(&mut rest), spanner));
                }
                c.children = last;
            }
        }
        rest.push(c);
    }
    (parts, rest)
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
        let own = |s: &ComputedStyle| s.position == Position::Fixed && !held || crate::anchor::asks(s);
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
        let anchors = crate::anchor::Anchors::default();
        Absolutes { viewport: none, styled, doc, m, images, cache, anchors }.run(c, (none, crate::grid::Axes::default()));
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
    let holds = |l: &LayoutBox| l.children.iter().any(|f| is_float(f, styled));
    if !lines(b).any(holds) {
        let blocks = b.children.iter_mut().filter(|c| c.kind != BoxKind::LineBox);
        return blocks.for_each(|c| lift_floats(c, styled));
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

/// The most columns. (A page can ask for any number of them.)
const MOST: usize = 1000;

/// What a column takes of the long column: from `from` on, with `origin` at its
/// top, down to `end`.
struct Part {
    from: f32,
    origin: f32,
    end: f32,
}

/// What is cut into columns: laid out as one column down to `end`.
struct Long<'a> {
    b: &'a LayoutBox,
    styled: &'a StyledTree,
    levels: Levels<'a>,
    end: f32,
    tallest: f32,
    /// E219-M4: the lines that are trimmed at the ends of a column: where each is, and how much.
    trims: Vec<((f32, f32), (f32, f32))>,
}

/// Columns side by side, `h` high from `y` on.
struct Row {
    y: f32,
    h: f32,
    parts: Vec<Part>,
}

/// E214-M4: the rows of columns that wrap (CSS Multicol 2 §4.4): `high` where that is known,
/// from `top` on, with a gap after each.
struct OwnRows {
    top: f32,
    high: Option<f32>,
    gap: f32,
}

impl OwnRows {
    /// The start and the end of the row at `y`, or of the next where `y` is behind its end.
    // shortcut: a row is 1px high at least, or nothing would fit in any of them; as columns
    // with nothing in them do not end, that shows only with a `column-height` below that.
    fn at(&self, y: f32) -> Option<(f32, f32)> {
        let high = self.high?;
        let (each, high) = ((high + self.gap).max(1.0), high.max(1.0));
        let from = self.top + ((y - self.top + EPS) / each).floor() * each;
        let from = if y - from < high - EPS || y - from <= EPS { from } else { from + each };
        Some((from, from + high))
    }

    /// `y`, or the start of the next row where this one is full.
    fn begin(&self, y: f32) -> f32 {
        self.at(y).map_or(y, |(from, _)| y.max(from))
    }

    /// Where the row at `y` ends.
    fn end(&self, y: f32) -> Option<f32> {
        self.at(y).map(|(from, to)| to.min(from + self.high.unwrap_or(0.0)))
    }

    fn left(&self, y: f32) -> Option<f32> {
        self.at(y).map(|(from, to)| to - y.max(from))
    }
}

/// The rows of `n` columns `long` is cut into, in `room`. There is more than one
/// when the box is in a column itself and does not fit in what is `left` of it.
fn rows(
    long: &Long,
    n: u32,
    room: Option<f32>,
    fills: bool,
    left: &dyn Fn(f32) -> Option<f32>,
    own: Option<&OwnRows>,
) -> Vec<Row> {
    let top = long.b.dimensions.content.y;
    let (mut y, mut start) = (top, (top, top));
    let mut rows = Vec::new();
    loop {
        y = own.map_or(y, |o| o.begin(y));
        let room = room.map(|r| (top + r - y).max(0.0));
        let left_here = left(y).filter(|_| rows.len() < 1000);
        // Most rows are too low for the rest without a search for its height.
        let least = if fills { room.unwrap_or(0.0) } else { long.least(n, start) };
        let least = room.map_or(least, |r| least.min(r));
        let l = match left_here.filter(|l| least > l + EPS) {
            Some(l) => l,
            None => {
                let (h, parts) = columns(long, n, room, fills, start);
                // (E214-M4: more columns than that by forced breaks go on below too.)
                let more = own.is_some() && parts.len() > n as usize && rows.len() < 1000;
                let first = parts.iter().take(n as usize).map(|p| p.end - p.origin).fold(1.0, f32::max);
                let low = more.then_some(if fills { h } else { first });
                let low = low.filter(|&l| left_here.is_none_or(|left| l < left));
                match low.or(left_here).filter(|l| more || h > l + EPS) {
                    Some(l) => l,
                    None => {
                        rows.push(Row { y, h, parts });
                        return rows;
                    }
                }
            }
        };
        let mut parts = long.parts(l, start, MOST.min(n as usize));
        // What is too high for this row can go to the next, if that is higher.
        let too_high = |p: &Part| {
            let to = needed(long.b, long.styled, &long.levels, p.from);
            to.is_some_and(|to| to - p.origin > l + EPS)
        };
        let more = left(y + l) > Some(l + EPS);
        let fit = parts.iter().position(|p| more && too_high(p)).unwrap_or(n as usize);
        let fit = fit.min(n as usize);
        match parts.get(fit) {
            Some(next) => start = (next.from, next.origin),
            None => {
                rows.push(Row { y, h: l, parts });
                return rows;
            }
        }
        parts.truncate(fit);
        rows.push(Row { y, h: l, parts });
        // (The next row starts below the end of this one, however low its columns are.)
        y += l.max(left_here.unwrap_or(0.0)) + own.filter(|o| o.high.is_none()).map_or(0.0, |o| o.gap);
    }
}

/// How far down a column that starts with what is at `from` in `p` has to reach.
fn needed(p: &LayoutBox, styled: &StyledTree, levels: &Levels, from: f32) -> Option<f32> {
    let level = levels.get(&(p as *const _))?;
    let rest = &level.kids[level.kids.partition_point(|k| k.reach <= from + EPS)..];
    let mut rest = rest.iter().inspect(|_| look());
    let Kid { b: c, top, bottom, .. } = rest.find(|k| k.bottom > from + EPS)?;
    if c.kind == BoxKind::LineBox {
        let (orphans, widows) = least_lines(p, styled);
        let rest = &level.lines[level.lines.partition_point(|l| l.reach <= from + EPS)..];
        let lines = rest.iter().filter(|l| l.bottom > from + EPS);
        let lines: Vec<f32> = lines.take(orphans + widows).map(|l| l.bottom).collect();
        let whole = lines.len() < orphans + widows;
        return if whole { lines.last() } else { lines.get(orphans.max(1) - 1) }.copied();
    }
    if monolithic(c, styled) || avoids_break(c, styled) {
        return Some(*bottom);
    }
    needed(c, styled, levels, from).or(Some(*top))
}

/// Whether `b` is a multi-column box, cut into columns itself.
fn has_columns(b: &LayoutBox, styled: &StyledTree) -> bool {
    use starfish_style::Display::*;
    style(b, styled).is_some_and(|s| {
        s.is_multicol()
            && !matches!(s.display, Flex | InlineFlex | Grid | InlineGrid | Table | InlineTable)
    })
}

/// Whether `b` is one that is laid out: its children are pieces of its columns.
/// (`source`: the long column has the style of its box, too.)
fn is_cut(b: &LayoutBox, styled: &StyledTree) -> bool {
    b.source.is_some() && has_columns(b, styled)
}

/// Whether the child `c` of one is all in one row, also what is too high for it. (An
/// absolutely positioned box in it has nothing to do with the rows.)
fn is_piece(c: &LayoutBox, styled: &StyledTree) -> bool {
    fn free(b: &LayoutBox, styled: &StyledTree) -> bool {
        is_absolute(b, styled) || b.children.iter().any(|c| free(c, styled))
    }
    !spans(c, styled) && !free(c, styled)
}

/// The multi-column boxes in the column `kids`, not those in one of them: each with
/// the top and bottom of its content.
fn nested_in(kids: &[LayoutBox], styled: &StyledTree, out: &mut Vec<(NodeId, f32, f32)>) {
    for c in kids.iter().filter(|c| !monolithic(c, styled) && !is_absolute(c, styled)) {
        match c.style {
            BoxStyleRef::Node(n) if has_columns(c, styled) => {
                let r = c.dimensions.content;
                out.push((n, r.y, r.y + r.height));
            }
            _ => nested_in(&c.children, styled, out),
        }
    }
}

/// Tell the multi-column boxes in `long` that reach over the end of a column where
/// that is. Whether one of them has to be laid out again.
fn plan_rows(long: &LayoutBox, rows: &[Row], styled: &StyledTree, cache: &LayoutCache) -> bool {
    let ends: Vec<(f32, f32, f32)> =
        rows.iter().flat_map(|r| r.parts.iter().map(|p| (p.from, p.origin + r.h, r.h))).collect();
    let mut nested = Vec::new();
    nested_in(&long.children, styled, &mut nested);
    let mut plans = cache.rows.borrow_mut();
    let mut changed = false;
    for (node, top, bottom) in nested {
        let at = ends.iter().rposition(|e| e.0 <= top + EPS).unwrap_or(0);
        let (_, floor, h) = ends[at];
        if bottom <= floor + EPS || top >= floor - EPS {
            continue;
        }
        let plan = (floor - top, ends.get(at + 1).map_or(h, |e| e.2).max(1.0));
        let near = |a: f32, b: f32| (a - b).abs() < 0.1;
        if !plans.get(&node).is_some_and(|p| near(p.0, plan.0) && near(p.1, plan.1)) {
            plans.insert(node, plan);
            changed = true;
        }
    }
    changed
}

/// The height of the columns and what is in them, from `start` on: in `room`, or as
/// low as `n` of them can be. `fills`: one after the other.
fn columns(
    long: &Long,
    n: u32,
    room: Option<f32>,
    fills: bool,
    start: (f32, f32),
) -> (f32, Vec<Part>) {
    let parts = |h: f32| long.parts(h, start, MOST);
    let total = long.total(start);
    if fills {
        let parts = parts(room.unwrap_or(f32::INFINITY));
        // Without a height just a forced break ends a column.
        let used = parts.iter().map(|p| p.end - p.origin).fold(0.0, f32::max);
        return (room.unwrap_or(if parts.len() > 1 { used } else { total }), parts);
    }
    let (tall, least) = (long.tallest, long.least(n, start));
    let n = parts(f32::INFINITY).len().max(n as usize);
    let fits = |h: f32| long.parts(h, start, n.min(MOST)).len() <= n;
    let mut h = least;
    if !fits(h) {
        // Each column is seldom short of more than the tallest thing.
        let mut low = h;
        h = least + tall;
        if !fits(h) {
            low = h;
            h = total.max(long.end - start.1).max(least);
        }
        while h - low > 0.02 {
            let mid = (low + h) / 2.0;
            if mid <= low || mid >= h {
                break; // Large numbers are further apart than that.
            }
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

impl<'a> Long<'a> {
    fn new(b: &'a LayoutBox, styled: &'a StyledTree) -> Long<'a> {
        let mut levels = Levels::new();
        note(b, styled, true, &mut levels);
        let ends = b.children.iter().map(|c| lowest(c, styled));
        let end = ends.fold(b.dimensions.content.y, f32::max);
        let mut trims = Vec::new();
        trimmed(b, &mut trims);
        Long { b, styled, levels, end, tallest: tallest(b, styled), trims }
    }

    /// How high the content is from `start` on.
    fn total(&self, start: (f32, f32)) -> f32 {
        let content = self.b.dimensions.content;
        content.y + content.height - start.1
    }

    /// `n` columns of it are not lower than this.
    fn least(&self, n: u32, start: (f32, f32)) -> f32 {
        let least = (self.total(start) / n as f32).max(self.tallest);
        let most = self.trims.iter().map(|(_, (up, down))| up.max(0.0) + down.max(0.0)).fold(0.0, f32::max);
        if most > 0.0 { (least - most).max(1.0) } else { least }
    }

    /// Where columns `h` high are cut; the first starts with what is at `from`. What
    /// is left after `most` of them is one more.
    fn parts(&self, h: f32, (mut from, mut origin): (f32, f32), most: usize) -> Vec<Part> {
        let (within, end) = ((self.styled, &self.levels), self.end);
        let mut parts = Vec::new();
        while h > EPS && parts.len() < most {
            let floor = origin + h;
            let mut y = floor;
            while let Some(up) = higher(self.b, within, from, (y, floor)) {
                y = up;
            }
            if end <= y + EPS {
                break;
            }
            let mut next = resume(self.b, within, (y, floor));
            if next.from <= from + EPS {
                let from = floor.max(from + 1.0);
                next = Part { from, origin: from, end: floor };
            }
            let line = |y: f32, of: fn(&(f32, f32)) -> f32| self.trims.iter().find(|t| (of(&t.0) - y).abs() < EPS);
            let under = line(next.end, |l| l.1).map_or(0.0, |t| t.1 .1);
            let over = line(next.from, |l| l.0).map_or(0.0, |t| t.1 .0);
            parts.push(Part { from, origin, end: next.end - under });
            (from, origin) = (next.from, next.origin + over);
        }
        parts.push(Part { from, origin, end });
        parts
    }
}

/// Put the lines in `b` that are trimmed at the ends of a column in `out`.
fn trimmed(b: &LayoutBox, out: &mut Vec<((f32, f32), (f32, f32))>) {
    for c in b.children.iter().filter(|c| c.trim_cut != TextBoxTrim::default()) {
        match c.kind {
            BoxKind::LineBox => out.push((extent(c), of_line(c))),
            _ => trimmed(c, out),
        }
    }
}

/// How much is taken off the line `l` at the start and the end of a column.
fn of_line(l: &LayoutBox) -> (f32, f32) {
    let on = |trims, by| if trims { by } else { 0.0 };
    (on(l.trim_cut.start, l.spare.0), on(l.trim_cut.end, l.spare.1))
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

pub(crate) fn is_absolute(b: &LayoutBox, styled: &StyledTree) -> bool {
    let position = style(b, styled).map(|s| s.position);
    matches!(position, Some(Position::Absolute | Position::Fixed))
}

/// An absolutely positioned box at its static position, not laid out yet.
fn is_unplaced(b: &LayoutBox, styled: &StyledTree) -> bool {
    !b.settled && is_absolute(b, styled)
}

fn spans(b: &LayoutBox, styled: &StyledTree) -> bool {
    style(b, styled).is_some_and(|s| s.column_span == ColumnSpan::All)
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

/// The lowest edge of `b` with what is in it.
fn lowest(b: &LayoutBox, styled: &StyledTree) -> f32 {
    let own = extent(b).1;
    seen_in(b, styled).fold(own, |y, c| y.max(lowest(c, styled)))
}

/// Whether that is not below `y`.
fn ends_above(b: &LayoutBox, styled: &StyledTree, y: f32) -> bool {
    extent(b).1 <= y && seen_in(b, styled).all(|c| ends_above(c, styled, y))
}

/// The boxes in `b` that can reach further down than `b` does.
fn seen_in<'a>(b: &'a LayoutBox, styled: &'a StyledTree) -> impl Iterator<Item = &'a LayoutBox> {
    let whole = monolithic(b, styled) || clips(b, styled);
    let kids = if whole { &[][..] } else { &b.children };
    let kids = kids.iter().filter(move |c| !b.in_rows || !is_piece(c, styled));
    kids.filter(move |c| !is_unplaced(c, styled))
}

/// What is in a box that columns can end in. The searches for the end of a column
/// start and stop at the boxes near it, or they would go through all of the content
/// for each column.
#[derive(Default)]
struct Level<'a> {
    kids: Vec<Kid<'a>>,
    lines: Vec<Line>,
    /// Columns that nothing but their pieces is in: nothing in them ends a column.
    pieces: bool,
}

type Levels<'a> = HashMap<*const LayoutBox, Level<'a>>;

struct Line {
    top: f32,
    bottom: f32,
    /// The lowest edge of this and those before it.
    reach: f32,
}

/// A box in another, not an absolutely positioned one.
struct Kid<'a> {
    b: &'a LayoutBox,
    top: f32,
    bottom: f32,
    /// The lowest edge of what is in it, if that is seen.
    below: f32,
    /// Of this and those before it: the lowest edge of what is in them, also if it is
    /// not seen; that of those in the flow; and the last block in the flow.
    reach: f32,
    flow_end: Option<f32>,
    before: Option<usize>,
    /// From this one on: the first that can have a forced break in it or before it,
    /// and the one with the highest top.
    breaks: usize,
    highest: usize,
}

/// Note what is in `b`, and in the boxes there, in `all`. Returns the lowest edge
/// and whether there can be a forced break. `seen`: no box around `b` hides it.
fn note<'a>(
    b: &'a LayoutBox,
    styled: &StyledTree,
    seen: bool,
    all: &mut Levels<'a>,
) -> (f32, bool) {
    let mut level = Level::default();
    let (mut kids, mut forced) = (Vec::<Kid>::new(), Vec::new());
    let (mut low, mut any) = (f32::NEG_INFINITY, false);
    // Whether the last block in the flow has one.
    let mut open = false;
    for c in &b.children {
        if is_unplaced(c, styled) {
            any |= forces(c, styled);
            continue;
        }
        let ((top, bottom), line) = (extent(c), c.kind == BoxKind::LineBox);
        let piece = b.in_rows && is_piece(c, styled);
        let (mut below, mut breaks) = (bottom, false);
        if line {
            let bottom = bottom - of_line(c).1;
            let reach = level.lines.last().map_or(bottom, |l| l.reach.max(bottom));
            level.lines.push(Line { top, bottom, reach });
        } else if monolithic(c, styled) {
            breaks = forces(c, styled);
        } else {
            let clips = clips(c, styled);
            let inner = note(c, styled, seen && !piece && !clips, all);
            below = if clips { bottom } else { bottom.max(inner.0) };
            breaks = inner.1 || forces_itself(c, styled);
        }
        if !piece {
            low = low.max(below);
        }
        any |= breaks;
        if is_absolute(c, styled) {
            continue;
        }
        let (last, flows) = (kids.last(), !is_float(c, styled));
        let end = last.and_then(|k| k.flow_end);
        let before = last.and_then(|k| k.before);
        kids.push(Kid {
            b: c,
            top,
            bottom,
            below: if seen && !piece { below } else { bottom },
            reach: last.map_or(below, |k| k.reach.max(below)).max(top),
            flow_end: if flows { Some(end.map_or(bottom, |e| e.max(bottom))) } else { end },
            before: if flows && !line { Some(kids.len()) } else { before },
            breaks: 0,
            highest: 0,
        });
        forced.push(breaks || open);
        if flows && !line {
            open = breaks;
        }
    }
    let (mut breaks, mut highest) = (kids.len(), kids.len().saturating_sub(1));
    for i in (0..kids.len()).rev() {
        breaks = if forced[i] { i } else { breaks };
        highest = if kids[i].top <= kids[highest].top { i } else { highest };
        (kids[i].breaks, kids[i].highest) = (breaks, highest);
    }
    let (columns, spanners) = (is_cut(b, styled), kids.iter().any(|k| spans(k.b, styled)));
    (level.kids, level.pieces) = (kids, columns && !spanners);
    all.insert(b, level);
    // (`higher` looks at each spanner between pieces, which `low` leaves out.)
    (low, any || columns && spanners)
}

/// Whether there is a forced break before or after `b`.
fn forces_itself(b: &LayoutBox, styled: &StyledTree) -> bool {
    let forced = |s: &ComputedStyle| s.breaks.0.forces_column() || s.breaks.1.forces_column();
    style(b, styled).is_some_and(forced)
}

/// Whether there is one at `b` or a block in it.
fn forces(b: &LayoutBox, styled: &StyledTree) -> bool {
    let mut blocks = b.children.iter().filter(|c| c.kind != BoxKind::LineBox);
    forces_itself(b, styled) || blocks.any(|c| forces(c, styled))
}

/// Count a box that the search for the end of a column looks at.
fn look() {
    #[cfg(test)]
    crate::cache::COLUMN_LOOKS.with(|c| c.set(c.get() + 1));
}

/// Whether nothing can break in `b` (CSS Break 3 §4.1).
fn monolithic(b: &LayoutBox, styled: &StyledTree) -> bool {
    if !matches!(b.kind, BoxKind::BlockContainer | BoxKind::AnonymousBlock) || b.replaced_block {
        return true;
    }
    // (These paint what is not in their children.)
    if b.border_lines.is_some() || b.legend.is_some() || b.captions != Default::default() {
        return true;
    }
    style(b, styled).is_some_and(|s| {
        let scrolls = s.overflow.scrolls() && !lets_out(b, styled);
        s.size_contained().1.is_some() || scrolls || s.writing_mode.is_vertical()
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
            // (In a multi-column box just a spanner is in the columns around it.)
            Some(c) if own == Break::Auto && (spans(c, styled) || !is_cut(b, styled)) => b = c,
            _ => return own,
        }
    }
}

/// Where a column with the content from `from` on, that would end at `y`, has to
/// end higher up: at a forced break, or not in the middle of something. `floor`:
/// the bottom of the column.
fn higher(
    p: &LayoutBox,
    (styled, levels): (&StyledTree, &Levels),
    from: f32,
    (y, floor): (f32, f32),
) -> Option<f32> {
    let level = levels.get(&(p as *const _)).filter(|l| !l.pieces)?;
    // Of a multi-column box just the spanners: its columns end where this one does.
    let columns = is_cut(p, styled);
    let up = || between_lines(&level.lines, least_lines(p, styled), from, y);
    if let Some(up) = (!columns).then(up).flatten() {
        return Some(up);
    }
    let kids = &level.kids;
    let last = |i: usize| Some(kids[kids[i.checked_sub(1)?].before?].b);
    // Those before are in a column before, those up to `near` are above `y`.
    let mut i = kids.partition_point(|k| k.reach < from);
    let near = kids.partition_point(|k| k.reach < y - 2.0 * EPS);
    let (mut before, mut past): (Option<&LayoutBox>, bool) = (last(i), false);
    while i < kids.len() {
        look();
        let k = &kids[i];
        if k.breaks.min(near) > i {
            i = k.breaks.min(near);
            before = last(i);
            continue; // No column has to end in these.
        }
        i += 1;
        let Kid { b: c, top, bottom, below, .. } = *k;
        // Of those below just the first can want no break before it. (A float beside
        // lines, the only thing that is, does not.)
        let line = c.kind == BoxKind::LineBox;
        if line || top > y + EPS && std::mem::replace(&mut past, true) {
            if kids[k.highest].top > y + EPS {
                break;
            }
            continue;
        }
        let flows = !is_float(c, styled);
        if top < from && below <= from + EPS {
            before = if flows { Some(c) } else { before };
            continue; // All of it is in a column before.
        }
        if let Some(q) = before.filter(|_| flows && top > from + EPS) {
            let piece = |b| columns && !spans(b, styled);
            let breaks = [(q, true), (c, false)].map(|(b, after)| match piece(b) {
                true => Break::Auto,
                false => wanted(b, styled, after),
            });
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
        if columns && !spans(c, styled) {
            continue;
        }
        let whole = monolithic(c, styled);
        let inside = top < y - EPS && bottom > y + EPS;
        // (Nor does a column end in the border or padding above the content.)
        let edge = y < c.dimensions.content.y - EPS
            || is_cut(c, styled) && needed(c, styled, levels, top).is_some_and(|to| to > y + EPS);
        if inside && top > from + EPS && (whole || edge || avoids_break(c, styled)) {
            return Some(top);
        }
        if whole || !inside && clips(c, styled) {
            continue;
        }
        // What sticks out of a box that ends above has the room of the column.
        let to = if bottom <= y + EPS && below <= floor + EPS { floor } else { y };
        if let Some(up) = higher(c, (styled, levels), from, (to, floor)).filter(|up| *up < y - EPS) {
            // Not between the top of a box and the first one in it.
            let first = up <= c.dimensions.content.y + EPS && top > from + EPS;
            return Some(if first { up.min(top) } else { up });
        }
    }
    None
}

/// [`higher`] for a box of lines: at the top of one, with `orphans` and `widows`.
fn between_lines(
    lines: &[Line],
    (orphans, widows): (usize, usize),
    from: f32,
    y: f32,
) -> Option<f32> {
    let near = lines.partition_point(|l| l.reach < from - EPS);
    let first = near + lines[near..].iter().position(|l| l.top >= from - EPS)?;
    let cut = lines.partition_point(|l| l.reach <= y + EPS);
    if cut == lines.len() || cut < first || lines[first].top >= y - EPS {
        return None;
    }
    let mut at = cut.min(lines.len().saturating_sub(widows));
    if first == 0 && at < orphans {
        at = 0;
    }
    if at <= first {
        // All of it goes to the next column, if it is not at the top of this one.
        let top = lines[first].top;
        if first == 0 && top > from + EPS {
            return Some(top);
        }
        at = cut.max(first + 1);
    }
    Some(lines.get(at)?.top).filter(|top| *top < y - EPS)
}

/// Where the content goes on after a column that ends at `y`: the margins between
/// two boxes are dropped there, but for the one below a forced break.
fn resume(
    p: &LayoutBox,
    (styled, levels): (&StyledTree, &Levels),
    (y, floor): (f32, f32),
) -> Part {
    let level = levels.get(&(p as *const _)).filter(|l| !l.pieces);
    let kids = level.map_or(&[][..], |l| &l.kids);
    let near = kids.partition_point(|k| k.reach < y - EPS);
    let mut before = near.checked_sub(1).and_then(|i| kids[i].flow_end);
    let mut after: Option<&Kid> = None;
    let mut over: Option<Part> = None;
    let columns = is_cut(p, styled);
    for k in &kids[near..] {
        look();
        let highest = &kids[k.highest];
        if highest.top >= y - EPS {
            // All from here on are below.
            after = after.filter(|a| a.top <= highest.top).or(Some(highest));
            break;
        }
        let Kid { b: c, top, bottom, below, .. } = *k;
        if columns && !spans(c, styled) {
            continue;
        }
        if top < y - EPS && (bottom > y + EPS || below > floor + EPS) {
            let part = match monolithic(c, styled) {
                true => Part { from: bottom, origin: bottom, end: bottom },
                false => resume(c, (styled, levels), (y, floor)),
            };
            if over.as_ref().is_none_or(|o| part.from < o.from) {
                over = Some(part);
            }
        } else if top < y - EPS {
            if !is_float(c, styled) {
                before = Some(before.map_or(bottom, |b| b.max(bottom)));
            }
        } else if after.is_none_or(|a| top < a.top) {
            after = Some(k);
        }
    }
    match (over, before, after.map(|k| k.b)) {
        (Some(part), ..) => part,
        (None, Some(end), Some(c)) if !columns => {
            let forced = wanted(c, styled, false).forces_column();
            let margin = if forced { c.dimensions.margin.top.max(0.0) } else { 0.0 };
            // (With what a negative margin has above it.)
            let from = highest(c, styled).max(y);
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
    /// Whether something can be above the cut in a box below it.
    strays: bool,
    /// Something above the cut can come after a box that is not lower than this.
    late: f32,
}

/// The highest edge of `b` and of what is in it.
fn highest(b: &LayoutBox, styled: &StyledTree) -> f32 {
    if monolithic(b, styled) {
        return extent(b).0;
    }
    let kids = b.children.iter().filter(|c| !is_absolute(c, styled));
    kids.map(|c| highest(c, styled)).fold(extent(b).0, f32::min)
}

/// Whether something in `b` starts above it.
fn strays(b: &LayoutBox, styled: &StyledTree) -> bool {
    if monolithic(b, styled) {
        return false;
    }
    let top = extent(b).0 - EPS;
    let mut kids = b.children.iter().filter(|c| !is_unplaced(c, styled));
    kids.any(|c| extent(c).0 < top || strays(c, styled))
}

/// Note in `out` what in `kids` is higher than a box before it, or than the one it is
/// in, which starts at `top`: its highest edge, and where that box starts. Returns the
/// highest edge of all.
fn lifted(kids: &[LayoutBox], styled: &StyledTree, top: f32, out: &mut Vec<(f32, f32)>) -> f32 {
    let (mut high, mut low) = (f32::INFINITY, top);
    for c in kids {
        let mut edge = extent(c).0;
        let own = edge;
        if !monolithic(c, styled) && !is_unplaced(c, styled) {
            edge = edge.min(lifted(&c.children, styled, own, out));
        }
        if edge < low {
            out.push((edge, low));
        }
        (high, low) = (high.min(edge), low.max(own));
    }
    high
}

/// Turn the order of the boxes in `kids` around, at all depths: [`split_all`] takes
/// what is in a column from the end, so that the rest stays where it is.
fn turn(kids: &mut [LayoutBox]) {
    kids.reverse();
    for c in kids.iter_mut().filter(|c| c.kind != BoxKind::LineBox) {
        turn(&mut c.children);
    }
}

/// The parts of `kids`, turned around, in the column above and in those below.
/// `columns`: they are the pieces of the rows of a multi-column box.
fn split_all(
    mut kids: Vec<LayoutBox>,
    columns: bool,
    styled: &StyledTree,
    cut: &Cut,
) -> (Vec<LayoutBox>, Vec<LayoutBox>) {
    let (mut up, mut down) = (Vec::new(), Vec::new());
    while let Some(c) = kids.pop() {
        look();
        let top = extent(&c).0;
        if top >= cut.from && top > cut.late {
            kids.push(c);
            break; // So are all after it.
        }
        let (above, below) = match columns && is_piece(&c, styled) {
            true if top < cut.from - EPS => (Some(c), None),
            true => (None, Some(c)),
            false => split(c, styled, cut),
        };
        up.extend(above);
        down.extend(below);
    }
    up.reverse();
    kids.extend(down.into_iter().rev());
    (up, kids)
}

/// The parts of `b` in the column above and in those below.
fn split(
    mut b: LayoutBox,
    styled: &StyledTree,
    cut: &Cut,
) -> (Option<LayoutBox>, Option<LayoutBox>) {
    let (top, bottom) = extent(&b);
    let late = top >= cut.from - EPS;
    if late && !cut.strays {
        return (None, Some(b));
    }
    let kept = bottom <= cut.from + EPS
        && (clips(&b, styled) || ends_above(&b, styled, cut.floor + EPS));
    if monolithic(&b, styled) || is_unplaced(&b, styled) || kept {
        return if late { (None, Some(b)) } else { (Some(b), None) };
    }
    let columns = b.in_rows;
    let (up, down) = split_all(std::mem::take(&mut b.children), columns, styled, cut);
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
    // (One across is in the part that its middle is in.)
    b.gap_lines.retain_mut(|l| {
        let r = &mut l.rect;
        let (from, to) = ((r.y - up).max(0.0), (r.y - up + r.height).min(d.content.height));
        (r.y, r.height) = if l.vertical { (from, (to - from).max(0.0)) } else { (r.y - up, 0.0) };
        l.vertical || (0.0..d.content.height).contains(&r.y)
    });
    if top < lo {
        d.margin.top = 0.0;
    }
    if bottom > hi {
        d.margin.bottom = 0.0;
    }
}
