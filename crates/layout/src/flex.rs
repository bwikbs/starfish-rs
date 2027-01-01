//! Flex layout (E2-M3): a parallel layout mode dispatched from `layout_block`
//! when a box's `display` is `flex` / `inline-flex`. E108-M7: the flex layout
//! algorithm (Flexbox §9).
//!
//! The container's width/position is already resolved by `layout_block` before
//! `layout_flex` is called; this module lays out the in-flow children (flex
//! items) along a main axis with grow/shrink + cross-axis alignment, positions
//! them with absolute coordinates via `translate_box`, and returns the
//! container's content-box height.

use std::borrow::Cow;

use starfish_dom::Document;
use starfish_style::{
    AlignItems, ComputedStyle, ContentSize, Display, FlexWrap, JustifyContent,
    Length, Position, StyledTree, Visibility,
};

use crate::block::{
    clamp_height, clamp_size, content_from_specified, content_sizes, layout_block,
    layout_block_sized, ratio_height, ratio_width, relative_offset, resolve, resolve_or_zero,
    specified_content_height,
};
use crate::boxtree::{is_normal_flow, style_of, BoxKind, BoxStyleRef, LayoutBox};
use crate::cache::{LayoutCache, MeasureKey, MeasureKind};
use crate::dimensions::{Dimensions, Rect};
use crate::float::FloatContext;
use crate::gaps::{in_strips, Room, Rules, Strip};
use crate::grid::content_offsets;
use crate::inline::{
    drop_percent, item_baseline, replaced_ratio, replaced_size, slack, translate_box,
};
use crate::intrinsic::{content_widths, ContentWidths};
use crate::measure::{ImageSource, TextMeasurer};

/// Sizes closer than this are the same.
const EPSILON: f32 = 0.01;

/// What laying out an item needs besides it.
struct Cx<'a> {
    styled: &'a StyledTree,
    doc: &'a Document,
    m: &'a dyn TextMeasurer,
    images: &'a dyn ImageSource,
    cache: &'a LayoutCache<'a>,
    /// The content width of the container.
    cbw: f32,
    /// E119-M4: the container is measured for its content widths.
    probe: bool,
}

impl Cx<'_> {
    /// Lay out `child` at a content width `w` (its own without one) and, for
    /// what is in it, a content height `h`.
    fn layout(&self, child: &mut LayoutBox, w: Option<f32>, h: Option<f32>) {
        let cb = Dimensions {
            content: Rect { x: 0.0, y: 0.0, width: self.cbw, height: 0.0 },
            ..Dimensions::default()
        };
        let mut floats = FloatContext::default();
        let Cx { styled, doc, m, images, cache, .. } = *self;
        layout_block_sized(child, cb, None, w, h, styled, doc, m, images, &mut floats, cache);
        let s = style_of(styled, child);
        let margin = &mut child.dimensions.margin;
        margin.left = resolve_or_zero(&s.margin_left, self.cbw);
        margin.right = resolve_or_zero(&s.margin_right, self.cbw);
    }

    fn widths(&self, child: &mut LayoutBox) -> ContentWidths {
        item_content_widths(child, self.cbw, self.styled, self.doc, self.m, self.images, self.cache)
    }

    /// The height of `child`'s content, whatever its `height`.
    fn content_height(&self, child: &LayoutBox) -> f32 {
        let key = MeasureKey::of(child, MeasureKind::FlexContentHeight, self.cbw);
        let compute = || {
            let mut probe = LayoutBox { auto_height: true, ..child.fresh() };
            self.layout(&mut probe, None, None);
            probe.dimensions.content.height + probe.legend_extra()
        };
        self.cache.measure(key, compute)
    }

    /// E119-M4: the same at a content width `w`.
    fn content_height_at(&self, child: &LayoutBox, w: f32) -> f32 {
        let key = MeasureKey::of(child, MeasureKind::FlexContentHeightAt, w);
        let compute = || {
            let mut probe = LayoutBox { auto_height: true, ..child.fresh() };
            self.layout(&mut probe, Some(w), None);
            probe.dimensions.content.height + probe.legend_extra()
        };
        self.cache.measure(key, compute)
    }

    /// Whether `b` lays out its children over its whole height.
    fn fills_height(&self, b: &LayoutBox) -> bool {
        use Display::{Flex, Grid, InlineFlex, InlineGrid};
        matches!(style_of(self.styled, b).display, Flex | InlineFlex | Grid | InlineGrid)
            || matches!(b.style, BoxStyleRef::Node(n) if self.doc.tag_name(n) == Some("button"))
    }

    /// Whether what is in `child` depends on its height.
    fn uses_height(&self, child: &LayoutBox) -> bool {
        let percent = |l: &Length| !matches!(l, Length::Auto | Length::Px(_) | Length::Content(_));
        let in_percent = |c: &LayoutBox| match c.style {
            BoxStyleRef::Anonymous(_) => self.uses_height(c),
            _ => {
                let s = style_of(self.styled, c);
                // E141-M2: so does how far a relative box is moved.
                let moved = percent(&s.top) || percent(&s.bottom);
                let sized = percent(&s.height) || percent(&s.min_height) || percent(&s.max_height);
                sized || moved && s.position == Position::Relative
            }
        };
        self.fills_height(child) || child.children.iter().any(in_percent)
    }
}

/// Per-item working state. Sizes are of the content box.
struct FlexItem<'a> {
    /// Index into the container's `children` Vec.
    idx: usize,
    style: Cow<'a, ComputedStyle>, // E96-M6: borrowed, not cloned
    /// Flex base size, and the limits of the main size.
    base: f32,
    min: f32,
    max: f32,
    /// Resolved main size after grow/shrink.
    used: f32,
    /// Margins, borders and padding on each axis.
    main_edges: f32,
    cross_edges: f32,
    align: AlignItems,
    /// It is as large as its line.
    stretch: bool,
    /// `auto` margins at the start and end of each axis.
    auto_main: (bool, bool),
    auto_cross: (bool, bool),
    /// Outer cross size after the item is laid out at its used main size.
    cross: f32,
    /// E206-M2: where it is aligned by it, its baseline from the left or the top of its
    /// margin box, and whether it goes to the right or the bottom of its line.
    baseline: Option<(f32, bool)>,
    /// It is laid out (again) at the height of its line, for what is in it.
    follows_line: bool,
    /// E206-M4: the main size it is laid out at.
    laid: Option<f32>,
    /// It is collapsed.
    strut: bool,
}

impl FlexItem<'_> {
    fn hypothetical(&self) -> f32 {
        self.base.min(self.max).max(self.min)
    }
}

/// One flex line: a range of the items.
struct FlexLine {
    items: std::ops::Range<usize>,
    cross: f32,
    /// E206-M2: how far the baselines shared at its left or top are from there, and the
    /// others from its right or bottom.
    shared: [f32; 2],
}

impl FlexLine {
    fn new(items: std::ops::Range<usize>) -> FlexLine {
        FlexLine { items, cross: 0.0, shared: [0.0; 2] }
    }
}

/// E220-M3: the sides of the items (top, right, bottom, left) that lie at the start and the
/// end of the main and of the cross axis, those whose margins the `margin-trim` of the
/// container takes off (CSS Box 4 §4.3.2).
struct Trim {
    main: [Option<usize>; 2],
    cross: [Option<usize>; 2],
}

impl Trim {
    fn of(s: &ComputedStyle) -> Option<Trim> {
        let on = crate::margins::trimmed_sides(s);
        let (far, main) = (crate::grid::Axes::of_content(s).far, usize::from(!main_is_horizontal(s)));
        let of = |i: usize| {
            let mut sides = [[3, 1], [0, 2]][i];
            if far[i] {
                sides.reverse();
            }
            sides.map(|side| Some(side).filter(|&s| on[s]))
        };
        (on != [false; 4]).then(|| Trim { main: of(main), cross: of(1 - main) })
    }

    /// Mark the `children` that are on the `lines`.
    fn lines(&self, children: &mut [LayoutBox], lines: &[Vec<usize>]) {
        for (n, line) in lines.iter().enumerate() {
            for (i, &child) in line.iter().enumerate() {
                let at = [(self.main[0], i == 0), (self.main[1], i + 1 == line.len()),
                    (self.cross[0], n == 0), (self.cross[1], n + 1 == lines.len())];
                for side in at.into_iter().filter_map(|(side, here)| side.filter(|_| here)) {
                    children[child].margins_off[side] = true;
                }
            }
        }
    }

    /// What an item loses as the first and as the last one of a line.
    fn main_margins(&self, s: &ComputedStyle, cbw: f32) -> (f32, f32) {
        let margins = [&s.margin_top, &s.margin_right, &s.margin_bottom, &s.margin_left];
        let [first, last] = self.main.map(|side| side.map_or(0.0, |side| resolve_or_zero(margins[side], cbw)));
        (first, last)
    }
}

/// Lay out a flex container's in-flow children. Returns the container's
/// content-box height (cross extent for row, main extent for column).
#[allow(clippy::too_many_arguments)]
pub(crate) fn layout_flex(
    b: &mut LayoutBox,
    self_style: &ComputedStyle,
    def_h: Option<f32>,
    styled: &StyledTree,
    doc: &Document,
    m: &dyn TextMeasurer,
    images: &dyn ImageSource,
    cache: &LayoutCache,
) -> f32 {
    let dir = self_style.flex_direction;
    let row = main_is_horizontal(self_style);
    let content = b.dimensions.content;
    let cx = Cx { styled, doc, m, images, cache, cbw: content.width, probe: b.probe };

    // The content height within the container's min / max-height.
    let d = b.dimensions;
    let pb_v = d.padding.top + d.padding.bottom + d.border.top + d.border.bottom;
    let pb_h = d.padding.left + d.padding.right + d.border.left + d.border.right;
    let cb_height = b.cb_height;
    let limit = |h: f32| clamp_height(h, self_style, cb_height, pb_v);
    // E141-M6: in a vertical writing mode an `auto` width is that of the content.
    let width = (!self_style.writing_mode.is_vertical() || self_style.width != Length::Auto)
        .then_some(content.width);
    let limit_w = |w: f32| {
        let (min, max) = (&self_style.min_width, &self_style.max_width);
        clamp_size(w, min, max, content.width, self_style.box_sizing, pb_h)
    };
    // E95-M4: `def_h` (this container's flexed / stretched size as a flex
    // item, Flexbox §9.8) is definite too, so nested flex app shells resolve.
    // E119-M4: so is the height an `aspect-ratio` gives it.
    let height = def_h
        .or_else(|| specified_content_height(b, self_style).map(limit))
        .or_else(|| ratio_height(self_style, content.width, pb_h, pb_v).map(limit));
    let (main_size, cross_size) = if row { (width, height) } else { (height, width) };
    let limit_main = |v| if row { limit_w(v) } else { limit(v) };
    let limit_cross = |v| if row { limit(v) } else { limit_w(v) };
    let single = self_style.flex_wrap == FlexWrap::Nowrap;
    // E141-M2: a percentage is of the container's own content box.
    let gap = |l, of: Option<f32>| resolve_or_zero(l, of.unwrap_or(0.0));
    let (row_gap, col_gap) = (&self_style.row_gap, &self_style.column_gap);
    let (main_gap, cross_gap) = if dir.is_row() { (col_gap, row_gap) } else { (row_gap, col_gap) };
    let (main_gap, cross_gap) = (gap(main_gap, main_size), gap(cross_gap, cross_size));

    let mut children = std::mem::take(&mut b.children);
    // E107-M2: lay out and paint in order-modified document order (Flexbox
    // §5.4): a stable sort by `order`; `b.children` keeps it, so paint follows.
    sort_by_order(&mut children, styled);

    // --- The items, their base sizes and limits (§9.2). ---
    // E221-M4: `stretch` across the lines, `cross` high.
    let fill = |child: &mut LayoutBox, cross: Option<f32>| {
        child.fill = None;
        let s = style_of(styled, child);
        let size = s.stretches().then(|| {
            let around = crate::block::around(&s, content.width)[usize::from(row)];
            let size = cross.map(|v| (v - around).max(0.0));
            if row { [None, size] } else { [size, None] }
        });
        drop(s);
        child.fill = size;
    };
    let item = |child: &mut LayoutBox, idx: usize| {
        if is_normal_flow(&style_of(styled, child)) {
            fill(child, cross_size.filter(|_| row || !cx.probe)); // (A width that is not known yet.)
        }
        let style = style_of(styled, child);
        let style = content_sizes(child, style, content.width, None, styled, doc, m, images, cache);
        // float/abs/fixed are not flex items (M3 §6).
        is_normal_flow(&style).then(|| flex_item(child, idx, style, &cx, self_style, main_size, cross_size))
    };
    let trim = Trim::of(self_style).filter(|_| cache.trims);
    if cache.trims {
        children.iter_mut().for_each(|c| c.margins_off = [false; 4]);
    }
    if let Some(trim) = trim.as_ref().filter(|_| single) {
        let flows: Vec<usize> = (0..children.len()).filter(|&i| is_normal_flow(&style_of(styled, &children[i]))).collect();
        trim.lines(&mut children, &[flows]);
    }
    let mut items: Vec<FlexItem> = children.iter_mut().enumerate().filter_map(|(i, c)| item(c, i)).collect();
    let outer = |it: &FlexItem| it.hypothetical() + it.main_edges;

    let room = match main_size {
        _ if single => f32::INFINITY,
        Some(v) => v,
        None => limit_main(f32::INFINITY),
    };
    // E220-M3: the lines are those that the trimmed items make.
    let trimmed = trim.filter(|_| !single).map(|trim| {
        let lines = collect_lines(&items, room, main_gap, &outer, &|it| trim.main_margins(&it.style, content.width));
        let of = |l: &FlexLine| items[l.items.clone()].iter().map(|it| it.idx).collect();
        trim.lines(&mut children, &lines.iter().map(of).collect::<Vec<_>>());
        for it in &mut items {
            let child = &mut children[it.idx];
            if child.margins_off != [false; 4] {
                *it = item(child, it.idx).expect("it was one");
            }
        }
        lines.into_iter().map(|l| l.items).collect::<Vec<_>>()
    });
    let gaps = |l: &FlexLine| main_gap * l.items.len().saturating_sub(1) as f32;
    let own_main = main_size;
    let mut collapses = items.iter().any(|it| it.style.visibility == Visibility::Collapse);
    let (mut lines, main_size) = loop {
        // --- Lines (§9.3). ---
        let mut lines = match &trimmed {
            Some(lines) => lines.iter().cloned().map(FlexLine::new).collect(),
            None => collect_lines(&items, room, main_gap, &outer, &|_| (0.0, 0.0)),
        };
        let main_size = own_main.unwrap_or_else(|| {
            let of = |l: &FlexLine| items[l.items.clone()].iter().map(outer).sum::<f32>() + gaps(l);
            limit_main(lines.iter().map(of).fold(0.0, f32::max))
        });

        // --- Main sizes (§9.7). ---
        for line in &lines {
            flex_line(&mut items[line.items.clone()], main_size - gaps(line));
        }

        // --- Cross sizes (§9.4). ---
        for it in &mut items {
            let child = &mut children[it.idx];
            // (The second time, with collapsed items, most are as they were.)
            if it.strut || it.laid == Some(it.used) {
                continue;
            }
            it.laid = Some(it.used);
            if row {
                let stretched = height.filter(|_| single && it.stretch);
                if let Some(h) = stretched {
                    cx.layout(child, Some(it.used), Some(stretched_height(it, h, content.width)));
                } else {
                    // A box whose content follows its height may be laid out again
                    // for that of its line: take the height it had at this width
                    // before, so that nested containers do not double the work.
                    it.follows_line = it.stretch && cx.uses_height(child);
                    let key = MeasureKey::of(child, MeasureKind::FlexRowHeight, it.used)
                        // (A collapsed one is not laid out again.)
                        .filter(|_| it.follows_line && it.style.visibility != Visibility::Collapse);
                    let known = key.and_then(|k| cache.known(k));
                    if let Some(h) = known {
                        it.cross = h + it.cross_edges;
                        continue;
                    }
                    cx.layout(child, Some(it.used), None);
                    cache.measure(key, || child.dimensions.content.height + child.legend_extra());
                }
                child.dimensions.content.width = it.used;
                it.cross = child.dimensions.margin_box().height;
            } else {
                // E141-M7: in a probe an image is as wide as it is, not as the probe.
                let own = cx.probe && child.replaced_block;
                let width = width.filter(|_| it.stretch && single && !own);
                layout_in_column(child, it, width, height.is_some(), &cx);
            }
        }
        // (That of upright text is its middle.)
        let central = self_style.writing_mode.is_vertical() && !self_style.on_its_side();
        let shares = |it: &&mut FlexItem| !it.strut && matches!(it.align, AlignItems::Baseline | AlignItems::LastBaseline);
        // (Where that is of one alone does not matter; to find it looks deep into the item.)
        let alone = items.iter_mut().filter(shares).nth(1).is_none();
        for it in items.iter_mut().filter(shares) {
            let last = it.align == AlignItems::LastBaseline;
            let of = |b: &LayoutBox| item_baseline(b, &it.style, last, (usize::from(row), central), doc, styled, m);
            let at = if alone { 0.0 } else { of(&children[it.idx]) };
            it.baseline = Some((at, baseline_far(&it.style, self_style) != last));
        }
        for line in &mut lines {
            let items = &items[line.items.clone()];
            let mut around = [[0.0f32; 2]; 2];
            for it in items {
                let Some((at, far)) = it.baseline else { continue };
                let [before, after] = &mut around[usize::from(far)];
                (*before, *after) = (before.max(at), after.max(it.cross - at));
            }
            line.shared = [around[0][0], around[1][1]];
            let least = around.map(|[before, after]| before + after);
            line.cross = items.iter().map(|it| it.cross).fold(least[0].max(least[1]), f32::max);
        }
        if !std::mem::take(&mut collapses) {
            break (lines, main_size);
        }
        // E206-M4: a collapsed item takes no room but in the cross size of its line (§4.4);
        // the lines are made again without it.
        // shortcut: items that grow into its room are laid out twice, in each such container
        // in another; keep the first layout of them if a page nests many. The gap beside it
        // stays; leave it out when a page has both.
        for line in &lines {
            for it in items[line.items.clone()].iter_mut().filter(|it| it.style.visibility == Visibility::Collapse) {
                let child = &mut children[it.idx];
                *child = child.fresh();
                (it.base, it.min, it.max, it.used, it.main_edges, it.cross_edges) = (0.0, 0.0, 0.0, 0.0, 0.0, 0.0);
                (it.auto_main, it.auto_cross, it.stretch, it.baseline) = ((false, false), (false, false), false, None);
                (it.align, it.cross, it.strut) = (AlignItems::FlexStart, line.cross, true);
            }
        }
    };
    let lines_gap = cross_gap * lines.len().saturating_sub(1) as f32;
    let lines_cross = lines.iter().map(|l| l.cross).sum::<f32>() + lines_gap;
    let known = cross_size.is_some();
    let cross_size = cross_size.unwrap_or_else(|| limit_cross(lines_cross));
    let (mut lead, mut between) = (0.0, 0.0);
    if single {
        lines.iter_mut().for_each(|l| l.cross = cross_size);
    } else if self_style.align_content == JustifyContent::Normal {
        let each = (cross_size - lines_cross).max(0.0) / lines.len() as f32;
        lines.iter_mut().for_each(|l| l.cross += each);
    } else {
        let free = cross_size - lines_cross;
        (lead, between) = content_offsets(from_start(self_style, false, free), free, lines.len());
    }

    // --- Stretch the items to their lines (§9.4 step 11). ---
    for line in &lines {
        for it in items[line.items.clone()].iter_mut().filter(|it| !(single && known || it.strut)) {
            let child = &mut children[it.idx];
            if child.fill.is_none() {
                continue;
            }
            fill(child, Some(line.cross));
            it.style = style_of(styled, child);
            if row {
                cx.layout(child, Some(it.used), None);
                child.dimensions.content.width = it.used;
                it.cross = child.dimensions.margin_box().height;
            } else {
                layout_in_column(child, it, None, height.is_some(), &cx);
            }
        }
        for it in items[line.items.clone()].iter_mut().filter(|it| it.stretch) {
            let child = &mut children[it.idx];
            if row {
                let h = stretched_height(it, line.cross, content.width);
                if it.follows_line {
                    cx.layout(child, Some(it.used), Some(h));
                    child.dimensions.content.width = it.used;
                }
                child.dimensions.content.height = crate::table::at_least_rows(child, &it.style, h);
                it.cross = child.dimensions.margin_box().height;
            } else if !single || !known {
                layout_in_column(child, it, Some(line.cross), height.is_some(), &cx);
            }
        }
    }

    // --- Place the items: main axis (§9.5), cross axis (§9.6). ---
    let rtl = self_style.starts_far();
    // E141-M6: the inline and the block axis that run from the right or the
    // bottom (a vertical inline axis with `direction: rtl` does).
    let block_end = self_style.writing_mode.from_right();
    let (main_end, cross_end) = if dir.is_row() { (rtl, block_end) } else { (block_end, rtl) };
    let reverse = dir.is_reverse() != main_end;
    let turned = self_style.flex_wrap == FlexWrap::WrapReverse;
    let flip = turned != cross_end;
    let mut line_start = lead;
    let rules = Rules::of(self_style); // E214-M2
    let mut strips: Vec<Strip> = Vec::new();
    for line in &lines {
        let items = &items[line.items.clone()];
        let used: f32 = items.iter().map(|it| it.used + it.main_edges).sum();
        let free = main_size - gaps(line) - used;
        let autos: u8 = items.iter().map(|it| u8::from(it.auto_main.0) + u8::from(it.auto_main.1)).sum();
        let (start, spread) = match autos {
            0 => content_offsets(from_start(self_style, true, free), free, items.len()),
            _ => (0.0, 0.0),
        };
        let mut at = start;
        let mut strip = Strip { from: line_start, to: line_start + line.cross, gaps: Vec::new() };
        for (nth, it) in items.iter().enumerate() {
            let child = &mut children[it.idx];
            let main = auto_margins(it.auto_main, free, autos);
            let free = line.cross - it.cross;
            let autos = u8::from(it.auto_cross.0) + u8::from(it.auto_cross.1);
            let cross = auto_margins(it.auto_cross, free, autos);
            let aligned = match it.align {
                _ if autos > 0 => 0.0,
                AlignItems::FlexEnd => free,
                AlignItems::Center | AlignItems::AnchorCenter => free / 2.0,
                // E132-M2; E206-M1: the start by the writing mode where it overflows.
                AlignItems::SafeEnd | AlignItems::SafeCenter if free < 0.0 => if turned { free } else { 0.0 },
                AlignItems::SafeEnd => free,
                AlignItems::SafeCenter => free / 2.0,
                AlignItems::Baseline | AlignItems::LastBaseline => {
                    let (at, far) = it.baseline.unwrap_or_default();
                    let at = if far { line.cross - line.shared[1] - at } else { line.shared[0] - at };
                    if flip { free - at } else { at }
                }
                _ => 0.0,
            };
            // The outer start of the item on each axis, from the left / top.
            let (main_outer, cross_outer) =
                (it.used + it.main_edges + main.0 + main.1, it.cross + cross.0 + cross.1);
            let place = |at: f32, outer: f32, room: f32, mirror: bool| {
                if mirror { room - at - outer } else { at }
            };
            let main_at = place(at, main_outer, main_size, reverse);
            let cross_at = place(line_start + aligned, cross_outer, cross_size, flip);
            at += main_outer + main_gap + spread;
            if rules.is_some() && nth + 1 < items.len() {
                strip.gaps.push((at - main_gap - spread, at, true));
            }

            let shift = relative_offset(&it.style, content.width, child.cb_height, rtl);
            let cur = child.dimensions.margin_box();
            let margin = &mut child.dimensions.margin;
            let ((left, right), (top, bottom), x, y) =
                if row { (main, cross, main_at, cross_at) } else { (cross, main, cross_at, main_at) };
            (margin.left, margin.right) = (margin.left + left, margin.right + right);
            (margin.top, margin.bottom) = (margin.top + top, margin.bottom + bottom);
            let dx = content.x + x + left - (cur.x - shift.0);
            let dy = content.y + y + top - (cur.y - shift.1);
            translate_box(child, dx, dy);
        }
        line_start += line.cross + cross_gap + between;
        strips.push(strip);
    }
    b.gap_lines = rules.map_or(Vec::new(), |rules| {
        let (size, far) = ((main_size, cross_size), (main_end, cross_end));
        let room = match row {
            true => Room { size, far },
            false => Room { size: (size.1, size.0), far: (far.1, far.0) },
        };
        in_strips(rules, &strips, usize::from(dir.is_row()), row, size, (dir.is_reverse(), turned), room)
    });

    b.children = children;
    let (width, height) = if row { (main_size, cross_size) } else { (cross_size, main_size) };
    b.dimensions.content.width = width;
    height
}

/// E141-M6: the one place that maps the main axis of a flex container to a
/// physical one: a row runs down in a vertical writing mode.
pub(crate) fn main_is_horizontal(s: &ComputedStyle) -> bool {
    s.flex_direction.is_row() != s.writing_mode.is_vertical()
}

/// E206-M1: `justify-content` (`main`) or `align-content` of the flex container `s`, whose
/// content leaves `free` space on that axis, with the sides that the writing mode or the
/// page names as those of the flex axis.
pub(crate) fn from_start(s: &ComputedStyle, main: bool, free: f32) -> JustifyContent {
    use JustifyContent::*;
    let row = s.flex_direction.is_row();
    let across = main_is_horizontal(s) == main;
    let start = crate::grid::Axes::of(s).far[usize::from(!across)];
    let reversed = if main { s.flex_direction.is_reverse() } else { s.flex_wrap == FlexWrap::WrapReverse };
    // Whether a side at the right or the bottom, or else at the left or the top, is asked for.
    let side = |far: bool| if far == (start != reversed) { FlexStart } else { FlexEnd };
    let (dist, safe) = match main {
        true => (s.justify_content, s.justify_content_safe),
        false => (s.align_content, s.align_content_safe),
    };
    match dist {
        _ if free < 0.0 && safe == Some(true) => side(start),
        Start => side(start),
        End => side(!start),
        // (On an axis without a left or a right they are the start.)
        Left | Right if !across && !row => side(start),
        Left => side(false),
        Right => side(true),
        d => d,
    }
}

/// E206-M1: `a` of an item styled `item`, with the sides of the lines of its flex container:
/// `wrap-reverse` turns those (E202-M3), not the ones by a writing mode.
pub(crate) fn cross_side(a: AlignItems, item: &ComputedStyle, container: &ComputedStyle) -> AlignItems {
    use AlignItems::*;
    let i = usize::from(main_is_horizontal(container));
    let side = crate::grid::own_side(a, item, crate::grid::Axes::of(container), i);
    match (side, a) {
        (FlexStart, SelfStart | SelfEnd | Start | End) if container.flex_wrap == FlexWrap::WrapReverse => FlexEnd,
        (FlexEnd, SelfStart | SelfEnd | Start | End) if container.flex_wrap == FlexWrap::WrapReverse => FlexStart,
        _ => side,
    }
}

/// E206-M2: whether the first baselines of such an item are shared at the right or the
/// bottom of its line (CSS Align 3 §9.2): where the lines of its text begin, or without any
/// on this axis those of its container; `wrap-reverse` turns that.
fn baseline_far(item: &ComputedStyle, container: &ComputedStyle) -> bool {
    let start = match item.writing_mode {
        _ if main_is_horizontal(container) => false,
        w if w.is_vertical() => w.from_right(),
        _ => crate::grid::Axes::of(container).far[0],
    };
    start != (container.flex_wrap == FlexWrap::WrapReverse)
}

/// E135-M2: a stable sort of a flex or grid container's children by `order`.
pub(crate) fn sort_by_order(children: &mut Vec<LayoutBox>, styled: &StyledTree) {
    let keys: Vec<i32> = children.iter().map(|c| order_key(styled, c)).collect();
    if keys.iter().any(|&k| k != 0) {
        let mut keyed: Vec<(i32, LayoutBox)> = keys.into_iter().zip(children.drain(..)).collect();
        keyed.sort_by_key(|(k, _)| *k);
        children.extend(keyed.into_iter().map(|(_, c)| c));
    }
}

/// E107-M2: a flex container child's `order`. Anonymous items have the initial
/// 0; out-of-flow children paint as `order: 0` too (Flexbox §5.4).
fn order_key(styled: &StyledTree, child: &LayoutBox) -> i32 {
    if matches!(child.style, BoxStyleRef::Anonymous(_)) {
        return 0;
    }
    let s = style_of(styled, child);
    if !is_normal_flow(&s) {
        return 0;
    }
    s.order
}

/// The flex item `child` of a container with the sizes `main_size` and
/// `cross_size`, where they are definite: its base size (§9.2 step 3) and the
/// limits of its main size, its automatic minimum among them (§4.5).
fn flex_item<'a>(
    child: &mut LayoutBox,
    idx: usize,
    style: Cow<'a, ComputedStyle>,
    cx: &Cx,
    container: &ComputedStyle,
    main_size: Option<f32>,
    cross_size: Option<f32>,
) -> FlexItem<'a> {
    let s = &*style;
    let row = main_is_horizontal(container);
    let px = |l: &Length| resolve_or_zero(l, cx.cbw);
    let pb_h = px(&s.padding_left) + px(&s.padding_right) + s.border_left_width + s.border_right_width;
    let pb_v = px(&s.padding_top) + px(&s.padding_bottom) + s.border_top_width + s.border_bottom_width;
    let edges_h = pb_h + px(&s.margin_left) + px(&s.margin_right);
    let edges_v = pb_v + px(&s.margin_top) + px(&s.margin_bottom);
    let is_auto = |l: &Length| matches!(l, Length::Auto);
    let auto_h = (is_auto(&s.margin_left), is_auto(&s.margin_right));
    let auto_v = (is_auto(&s.margin_top), is_auto(&s.margin_bottom));
    let (pb, main_edges, cross_edges) = if row { (pb_h, edges_h, edges_v) } else { (pb_v, edges_v, edges_h) };
    let (auto_main, auto_cross) = if row { (auto_h, auto_v) } else { (auto_v, auto_h) };

    let align = match s.align_self.or(container.align_items) {
        AlignItems::Normal => AlignItems::Stretch, // E95-M4: in flex
        // E206-M2: it has no baseline to share then.
        AlignItems::Baseline | AlignItems::LastBaseline if auto_cross.0 || auto_cross.1 => AlignItems::FlexStart,
        a => cross_side(a, s, container),
    };
    let cross_auto = is_auto(if row { &s.height } else { &s.width });
    let stretch = align == AlignItems::Stretch && cross_auto && !auto_cross.0 && !auto_cross.1;

    // E90-M2: against an indefinite main size a percentage is `auto`.
    let main_len = |l: &Length| {
        let known = match (main_size, l) {
            (None, Length::Px(_)) | (Some(_), _) => resolve(l, main_size.unwrap_or(0.0)),
            _ => None,
        };
        known.map(|v| content_from_specified(v.max(0.0), s.box_sizing, pb))
    };
    let (own_size, min, max) =
        if row { (&s.width, &s.min_width, &s.max_width) } else { (&s.height, &s.min_height, &s.max_height) };
    // E108-M7: a minimum is 0 then, not the automatic one.
    let min_size = main_len(min).or((!matches!(min, Length::Px(_) | Length::Auto | Length::Content(_))).then_some(0.0));
    let (size, max_size) = (main_len(own_size), main_len(max));
    let max = max_size.unwrap_or(f32::INFINITY);

    // A ratio and a cross size give the main size.
    let image = child.replaced_block && child.kind != BoxKind::FormControl;
    let ratio = if image { replaced_ratio(child, s, cx.doc, cx.images) } else { s.aspect_ratio };
    let stretched = cross_size
        .filter(|_| stretch && container.flex_wrap == FlexWrap::Nowrap)
        .map(|c| match row {
            true => clamp_size(
                (c - cross_edges).max(0.0),
                &drop_percent(&s.min_height, cross_size),
                &drop_percent(&s.max_height, cross_size),
                c, s.box_sizing, pb_v,
            ),
            false => clamp_size((c - cross_edges).max(0.0), &s.min_width, &s.max_width, c, s.box_sizing, pb_h),
        });
    // E119-M4: a box's ratio sizes its main axis from its own definite cross
    // size too (a percentage only once the container is not being measured),
    // through `box-sizing` as a block does; its min-content size is at least
    // its content's.
    let own_cross = |l: &Length, of: Option<f32>, pb: f32| {
        let v = match l {
            Length::Px(v) => *v,
            Length::Percent(_) if cx.probe => return None,
            l => resolve(l, of?)?,
        };
        Some(content_from_specified(v, s.box_sizing, pb))
    };
    let cross_def = match row {
        _ if image => stretched,
        true => stretched.or_else(|| {
            let h = own_cross(&s.height, cross_size, pb_v)?;
            Some(clamp_height(h, s, cross_size, pb_v))
        }),
        // (An `auto` width is fit-content then.)
        false => stretched.or_else(|| {
            let percent = cx.probe && matches!(s.width, Length::Percent(_));
            let fit = (s.width == Length::Auto || percent) && ratio.is_some();
            let w = own_cross(&s.width, Some(cx.cbw), pb_h)
                .or_else(|| fit.then(|| cx.widths(child).fit(cx.cbw - cross_edges)))?;
            let (min, max) = (&s.min_width, &s.max_width);
            Some(clamp_size(w, min, max, cx.cbw, s.box_sizing, pb_h))
        }),
    };
    let transferred = match image {
        true => {
            let r = ratio.filter(|r| *r > 0.0);
            r.zip(cross_def).map(|(r, c)| if row { c * r } else { c / r })
        }
        false if row => cross_def.and_then(|c| ratio_width(s, c, pb_h, pb_v)),
        false => cross_def.and_then(|c| ratio_height(s, c, pb_h, pb_v)),
    };
    // E119-M4: the content sizes of an `auto` main size are within the min /
    // max cross sizes transferred through the ratio (not its flexed size).
    let transfer = |l: &Length| {
        let c = match l {
            Length::Auto | Length::Content(_) => return None,
            l if row => drop_percent(l, cross_size),
            l => l.clone(),
        };
        match row {
            true => {
                let c = resolve(&c, cross_size.unwrap_or(0.0))?;
                ratio_width(s, content_from_specified(c, s.box_sizing, pb_v), pb_h, pb_v)
            }
            false => {
                let c = resolve(&c, cx.cbw)?;
                ratio_height(s, content_from_specified(c, s.box_sizing, pb_h), pb_h, pb_v)
            }
        }
    };
    let (cross_min, cross_max) =
        if row { (&s.min_height, &s.max_height) } else { (&s.min_width, &s.max_width) };
    let (t_min, t_max) = match !image && size.is_none() {
        true => (transfer(cross_min), transfer(cross_max)),
        false => (None, None),
    };
    let mut widths = None;
    let mut content_of = |child: &mut LayoutBox, kind: ContentSize| {
        if let Some(v) = transferred {
            match cross_def {
                Some(c) if !image && kind == ContentSize::Min && !row => {
                    return v.max(cx.content_height_at(child, c));
                }
                _ if !image && kind == ContentSize::Min => return v.max(cx.widths(child).min),
                _ => return v,
            }
        }
        if image {
            // E135-M5: nor do its main size's limits count yet (§9.2 step 3).
            let mut s = s.clone();
            let own = match row {
                true => [&mut s.width, &mut s.min_width, &mut s.max_width],
                false => [&mut s.height, &mut s.min_height, &mut s.max_height],
            };
            own.into_iter().for_each(|l| *l = Length::Auto);
            let (w, h) = replaced_size(child, &s, cx.cbw, cx.doc, cx.images);
            return if row { w } else { h };
        }
        if !row {
            return cx.content_height(child);
        }
        let w = *widths.get_or_insert_with(|| cx.widths(child));
        match kind {
            ContentSize::Min => w.min,
            ContentSize::Max => w.max,
            ContentSize::Fit => w.fit(cx.cbw - main_edges),
            ContentSize::Stretch => w.max, // (Of no known size: those with one are seen to below.)
        }
    };
    let mut content = |child: &mut LayoutBox, kind: ContentSize| {
        content_of(child, kind).min(t_max.unwrap_or(f32::INFINITY)).max(t_min.unwrap_or(0.0))
    };
    let base = match &s.flex_basis {
        // E221-M2
        Length::Content(ContentSize::Stretch) if main_size.is_some() => (main_size.unwrap_or(0.0) - main_edges).max(0.0),
        Length::Content(k) => content(child, *k),
        Length::Auto => size.unwrap_or_else(|| content(child, ContentSize::Max)),
        l => main_len(l).unwrap_or_else(|| content(child, ContentSize::Max)),
    };
    let min = min_size.unwrap_or_else(|| {
        // E151-M8: an `<svg>` has `overflow: hidden` by the UA sheet of browsers, for
        // which ours has `clip`: an icon shrinks. (Its container is as wide as it for
        // all that.)
        let icon = child.kind == BoxKind::Svg && !s.overflow.visible();
        let icon = icon && !cx.cache.at_min.get();
        if s.overflow.scrolls() || icon {
            return 0.0;
        }
        // E206-M5: a control that can be small counts as 0 what it asks for in percent
        // (CSS Sizing 3 §5.2.2).
        let percent = !matches!(own_size, Length::Auto | Length::Px(_) | Length::Content(_));
        let small = percent && child.kind == BoxKind::FormControl && {
            let kind = crate::form::form_control_kind(cx.doc, child.style.node());
            !matches!(kind, None | Some(crate::form::FormControl::Button))
        };
        let size = if small { size.and(resolve(own_size, 0.0)).map(|v| v.max(0.0)) } else { size };
        content(child, ContentSize::Min).min(size.unwrap_or(f32::INFINITY)).min(max)
    });
    // E206-M5: a table is at least as wide as its content, whatever it says.
    let table = row && matches!(s.display, Display::Table | Display::InlineTable);
    let min = if table { min.max(cx.widths(child).min) } else { min };
    FlexItem {
        idx,
        base,
        min,
        max,
        used: base,
        main_edges,
        cross_edges,
        align,
        stretch,
        auto_main,
        auto_cross,
        cross: 0.0,
        baseline: None,
        follows_line: false,
        laid: None,
        strut: false,
        style,
    }
}

/// E89-M3: intrinsic content widths (min, max) of a row flex item.
/// Uses `intrinsic::content_widths`, with a local workaround for replaced
/// boxes (`replaced_block`), which have no children so `content_widths` would
/// return 0.
#[allow(clippy::too_many_arguments)]
pub(crate) fn item_content_widths(
    child: &mut LayoutBox,
    cbw: f32,
    styled: &StyledTree,
    doc: &Document,
    m: &dyn TextMeasurer,
    images: &dyn ImageSource,
    cache: &LayoutCache,
) -> ContentWidths {
    if child.replaced_block {
        // E141-M2: the content of a form control does not follow a percentage.
        let own = child.kind == BoxKind::FormControl
            && !matches!(style_of(styled, child).width, Length::Px(_));
        let cbw = if own { crate::intrinsic::MAX_PROBE } else { cbw };
        let cb = Dimensions {
            content: Rect {
                x: 0.0,
                y: 0.0,
                width: cbw,
                height: 0.0,
            },
            ..Dimensions::default()
        };
        let mut floats = FloatContext::default();
        layout_block(child, cb, styled, doc, m, images, &mut floats, cache);
        let w = child.dimensions.content.width;
        return ContentWidths { min: w, max: w };
    }
    if child.children.is_empty() {
        // E215-M4
        let w = child.own_style(styled).and_then(|s| s.size_contained().0).unwrap_or(0.0);
        return ContentWidths { min: w, max: w };
    }
    // E96-M6: `content_widths` probes its own lazy clone (E89-M7), only on a
    // cache miss, so `child` is never left laid out at a probe width.
    content_widths(child, None, styled, doc, m, images, cache)
}

/// Break the items into lines `room` long (§9.3).
fn collect_lines(
    items: &[FlexItem],
    room: f32,
    gap: f32,
    outer: &dyn Fn(&FlexItem) -> f32,
    trimmed: &dyn Fn(&FlexItem) -> (f32, f32),
) -> Vec<FlexLine> {
    let mut lines = Vec::new();
    let (mut start, mut used) = (0, 0.0);
    for (i, it) in items.iter().enumerate() {
        let (size, (first, last)) = (outer(it), trimmed(it));
        if i > start && used + size - last > room + slack(room) {
            lines.push(FlexLine::new(start..i));
            (start, used) = (i, 0.0);
        }
        used += size + gap - if i == start { first } else { 0.0 };
    }
    lines.push(FlexLine::new(start..items.len()));
    lines
}

/// Resolve the flexible lengths of a line's items, which have `room` without
/// the gaps (§9.7).
fn flex_line(items: &mut [FlexItem], room: f32) {
    let hypothetical: f32 = items.iter().map(|it| it.hypothetical() + it.main_edges).sum();
    let grows = hypothetical < room;
    let mut open: Vec<usize> = Vec::new();
    for (i, it) in items.iter_mut().enumerate() {
        let (factor, size) = (if grows { it.style.flex_grow } else { it.style.flex_shrink }, it.hypothetical());
        if factor == 0.0 || (grows && it.base > size) || (!grows && it.base < size) {
            it.used = size;
        } else {
            it.used = it.base;
            open.push(i);
        }
    }
    let free = |items: &[FlexItem]| room - items.iter().map(|it| it.used + it.main_edges).sum::<f32>();
    let initial = free(items);
    while !open.is_empty() {
        open.iter().for_each(|&i| items[i].used = items[i].base);
        let factor = |it: &FlexItem| if grows { it.style.flex_grow } else { it.style.flex_shrink };
        let factors: f32 = open.iter().map(|&i| factor(&items[i])).sum();
        let mut free = free(items);
        // Factors under 1 in all take only that part of the space.
        if factors < 1.0 && (initial * factors).abs() < free.abs() {
            free = initial * factors;
        }
        let weight = |it: &FlexItem| if grows { it.style.flex_grow } else { it.style.flex_shrink * it.base };
        let weights: f32 = open.iter().map(|&i| weight(&items[i])).sum();
        // What the limits added in all decides which items are done.
        let mut violation = 0.0;
        let mut over: Vec<f32> = Vec::with_capacity(open.len());
        for &i in &open {
            let it = &mut items[i];
            let share = if weights > 0.0 && free != 0.0 { free * (weight(it) / weights) } else { 0.0 };
            let want = it.base + share;
            it.used = want.min(it.max).max(it.min).max(0.0);
            over.push(it.used - want);
            violation += it.used - want;
        }
        let done = |by: f32| violation == 0.0 || (violation > 0.0 && by > 0.0) || (violation < 0.0 && by < 0.0);
        let mut over = over.into_iter();
        open.retain(|_| !over.next().is_some_and(done));
    }
}

/// The content height of `it` stretched to a line `cross` high.
fn stretched_height(it: &FlexItem, cross: f32, cbw: f32) -> f32 {
    let s = &it.style;
    let margins = resolve_or_zero(&s.margin_top, cbw) + resolve_or_zero(&s.margin_bottom, cbw);
    let (min, max) = (drop_percent(&s.min_height, Some(cross)), drop_percent(&s.max_height, Some(cross)));
    clamp_size((cross - it.cross_edges).max(0.0), &min, &max, cross, s.box_sizing, it.cross_edges - margins)
}

/// Lay out an item of a column at its used height: as wide as a line of width
/// `line`, else as its content or its `width` makes it.
fn layout_in_column(child: &mut LayoutBox, it: &mut FlexItem, line: Option<f32>, definite: bool, cx: &Cx) {
    let s = &it.style;
    let margins = resolve_or_zero(&s.margin_left, cx.cbw) + resolve_or_zero(&s.margin_right, cx.cbw);
    let pb = it.cross_edges - margins;
    // E151-M17: (as `content_sizes` does for blocks).
    let wide = cx.cache.at_max.get() && cx.cbw > crate::intrinsic::MAX_PROBE / 2.0;
    let wide = wide && child.kind == BoxKind::BlockContainer;
    let max = match s.max_width {
        Length::Px(_) if wide => &Length::Auto,
        _ => &s.max_width,
    };
    let clamp = |w: f32| clamp_size(w, &s.min_width, max, cx.cbw, s.box_sizing, pb);
    let width = match line {
        Some(w) => Some(clamp((w - it.cross_edges).max(0.0))),
        None if matches!(s.width, Length::Auto) && !child.replaced_block => {
            // E119-M4: a ratio gives it from the used height.
            let v_margins = resolve_or_zero(&s.margin_top, cx.cbw) + resolve_or_zero(&s.margin_bottom, cx.cbw);
            let w = ratio_width(s, it.used, pb, it.main_edges - v_margins);
            Some(clamp(w.unwrap_or_else(|| cx.widths(child).fit(cx.cbw - it.cross_edges))))
        }
        // E206-M3: so does that of an image (which is as wide as it is in a probe).
        None if !cx.probe && matches!(s.width, Length::Auto) && child.kind != BoxKind::FormControl => {
            replaced_ratio(child, s, cx.doc, cx.images).filter(|r| *r > 0.0).map(|r| clamp(it.used * r))
        }
        None => None,
    };
    // E94-M6: in a definite-height column the post-flexing main size is
    // definite (§9.8 rule 2). Else percentages inside do not see it.
    // shortcut: those of a flex or grid container's children do.
    // E141-M2: so they do when the item has a height, which this one is instead of.
    // E206-M5: nor does it depend on the container where it can not flex (rule 3).
    let fixed = matches!(s.flex_basis, Length::Px(_)) && s.flex_grow == 0.0 && s.flex_shrink == 0.0;
    let sees = definite
        || fixed
        || matches!(s.height, Length::Px(_))
        || (it.used - it.base).abs() > EPSILON && cx.fills_height(child);
    let height = sees.then_some(it.used);
    cx.layout(child, width, height);
    child.dimensions.content.height = crate::table::at_least_rows(child, &it.style, it.used);
    it.cross = child.dimensions.margin_box().width;
}

/// What each of an item's margins gets of the `free` space `autos` share.
fn auto_margins(auto: (bool, bool), free: f32, autos: u8) -> (f32, f32) {
    let each = if autos > 0 { free.max(0.0) / f32::from(autos) } else { 0.0 };
    (if auto.0 { each } else { 0.0 }, if auto.1 { each } else { 0.0 })
}

#[cfg(test)]
mod e89_tests {
    use crate::boxtree::{BoxKind, BoxStyleRef, LayoutBox};
    use crate::measure::{NoImages, TextMeasurer};
    use crate::{layout, FontQuery};
    use starfish_css::parse_stylesheet;
    use starfish_dom::{Document, NodeId};
    use starfish_html::parse;
    use starfish_style::style_tree;

    /// 10 px per character.
    struct Fixed;
    impl TextMeasurer for Fixed {
        fn measure(&self, text: &str, _font: &FontQuery) -> f32 {
            text.chars().count() as f32 * 10.0
        }
    }

    fn find_id(doc: &Document, target: &str) -> NodeId {
        let mut stack = vec![doc.root()];
        while let Some(n) = stack.pop() {
            if doc.get_attribute(n, "id") == Some(target) {
                return n;
            }
            stack.extend(doc.children(n));
        }
        panic!("id={target:?} not found");
    }

    fn box_for<'a>(b: &'a LayoutBox, id: NodeId) -> Option<&'a LayoutBox> {
        if b.style == BoxStyleRef::Node(id) && b.kind != BoxKind::LineBox {
            return Some(b);
        }
        b.children.iter().find_map(|c| box_for(c, id))
    }

    fn run(html: &str, css: &str, vw: f32) -> (Document, LayoutBox) {
        let doc = parse(html);
        let styled = style_tree(&doc, &[parse_stylesheet(css)]);
        let root = layout(&doc, &styled, vw, &Fixed, &NoImages);
        (doc, root)
    }

    #[test]
    fn flex_wrap_ul_short_lis_stay_on_one_row_at_text_width() {
        let (doc, root) = run(
            "<html><body><ul id='u' style='display:flex;flex-wrap:wrap'>\
             <li id='a'>one</li><li id='b'>two</li><li id='c'>three</li>\
             </ul></body></html>",
            "body,ul,li{margin:0;padding:0;list-style:none}",
            400.0,
        );
        let a = box_for(&root, find_id(&doc, "a")).unwrap();
        let b = box_for(&root, find_id(&doc, "b")).unwrap();
        let c = box_for(&root, find_id(&doc, "c")).unwrap();
        // Text widths: "one"=30, "two"=30, "three"=50.
        assert_eq!(a.dimensions.content.width, 30.0);
        assert_eq!(b.dimensions.content.width, 30.0);
        assert_eq!(c.dimensions.content.width, 50.0);
        // All on one row (same y) and laid out side by side.
        assert_eq!(a.dimensions.content.y, b.dimensions.content.y);
        assert_eq!(b.dimensions.content.y, c.dimensions.content.y);
        assert_eq!(a.dimensions.content.x, 0.0);
        assert_eq!(b.dimensions.content.x, 30.0);
        assert_eq!(c.dimensions.content.x, 60.0);
    }

    #[test]
    fn justify_space_between_short_items_at_edges_natural_widths() {
        let (doc, root) = run(
            "<html><body><div id='f' style='display:flex;justify-content:space-between;width:300px'>\
             <div id='l'>left</div><div id='r'>right</div>\
             </div></body></html>",
            "body,div{margin:0}",
            400.0,
        );
        let l = box_for(&root, find_id(&doc, "l")).unwrap();
        let r = box_for(&root, find_id(&doc, "r")).unwrap();
        assert_eq!(l.dimensions.content.width, 40.0);
        assert_eq!(r.dimensions.content.width, 50.0);
        assert_eq!(l.dimensions.content.x, 0.0);
        assert_eq!(r.dimensions.content.x, 250.0);
    }

    #[test]
    fn nav_flex_inline_links_blockify_into_two_items() {
        let (doc, root) = run(
            "<html><body><nav id='n' style='display:flex;justify-content:space-between;width:200px'>\
             <a id='a' href='#'>Home</a> <a id='b' href='#'>About</a>\
             </nav></body></html>",
            "body,nav{margin:0}",
            400.0,
        );
        let nav = box_for(&root, find_id(&doc, "n")).unwrap();
        assert_eq!(nav.children.len(), 2);
        let a = box_for(&root, find_id(&doc, "a")).unwrap();
        let b = box_for(&root, find_id(&doc, "b")).unwrap();
        assert_eq!(a.kind, BoxKind::BlockContainer);
        assert_eq!(b.kind, BoxKind::BlockContainer);
        assert_eq!(a.dimensions.content.width, 40.0);
        assert_eq!(b.dimensions.content.width, 50.0);
        assert_eq!(a.dimensions.content.x, 0.0);
        assert_eq!(b.dimensions.content.x, 150.0);
    }

    #[test]
    fn item_never_shrinks_below_longest_word() {
        // Container 100px; item A has "a superlong" (max=110, min=90);
        // item B has "x y z" (max=50, min=10). A must not shrink below 90.
        let (doc, root) = run(
            "<html><body><div id='f' style='display:flex;width:100px'>\
             <div id='a'>a superlong</div><div id='b'>x y z</div>\
             </div></body></html>",
            "body,div{margin:0}",
            400.0,
        );
        let a = box_for(&root, find_id(&doc, "a")).unwrap();
        let b = box_for(&root, find_id(&doc, "b")).unwrap();
        assert_eq!(a.dimensions.content.width, 90.0);
        assert_eq!(b.dimensions.content.width, 10.0);
    }

    #[test]
    fn overflow_hidden_and_min_width_zero_allow_shrinking_below_min_content() {
        let (doc, root) = run(
            "<html><body>\
             <div style='display:flex;width:40px'><div id='oh' style='overflow:hidden'>superlong</div></div>\
             <div style='display:flex;width:40px'><div id='mz' style='min-width:0'>superlong</div></div>\
             </body></html>",
            "body,div{margin:0}",
            400.0,
        );
        let oh = box_for(&root, find_id(&doc, "oh")).unwrap();
        let mz = box_for(&root, find_id(&doc, "mz")).unwrap();
        assert_eq!(oh.dimensions.content.width, 40.0);
        assert_eq!(mz.dimensions.content.width, 40.0);
    }

    #[test]
    fn auto_min_size_capped_by_definite_width() {
        // Item has definite width 50px, text min-content 90px, container 40px.
        // Automatic minimum size = min(90, 50) = 50px, so it stays at 50px (not 90px).
        let (doc, root) = run(
            "<html><body><div style='display:flex;width:40px'>\
             <div id='a' style='width:50px'>superlong</div>\
             </div></body></html>",
            "body,div{margin:0}",
            400.0,
        );
        let a = box_for(&root, find_id(&doc, "a")).unwrap();
        assert_eq!(a.dimensions.content.width, 50.0);
    }

    /// E108-M4: `float` has no effect on a flex or grid item.
    #[test]
    fn a_floated_item_is_an_item() {
        for display in ["flex", "grid;grid-template-columns:1fr 1fr"] {
            let html = format!(
                "<div style='display:{display}'><p id=a style='float:left;width:50px;height:20px'>\
                 </p><p id=f>b</p></div>"
            );
            let doc = parse(&html);
            let styled = style_tree(&doc, &[]);
            let root = crate::layout_default(&doc, &styled, 400.0);
            let mut widths = Vec::new();
            root.walk(&mut |b| {
                if doc.get_attribute(b.style.node(), "id") == Some("a") {
                    widths.push((b.dimensions.content.width, b.dimensions.content.height));
                }
            });
            assert_eq!(widths, [(50.0, 20.0)], "{display}");
        }
    }

    #[test]
    fn mixed_block_inline_and_text_blockify_separately() {
        let (doc, root) = run(
            "<html><body><div id='f' style='display:flex;width:300px'>\
             <div id='d'>blk</div><span id='s'>inl</span> raw\
             </div></body></html>",
            "body,div{margin:0}",
            400.0,
        );
        let f = box_for(&root, find_id(&doc, "f")).unwrap();
        // 3 items: <div>, <span>, and anonymous wrapper for " raw".
        assert_eq!(f.children.len(), 3);
        let d = box_for(&root, find_id(&doc, "d")).unwrap();
        let s = box_for(&root, find_id(&doc, "s")).unwrap();
        assert_eq!(d.dimensions.content.width, 30.0);
        assert_eq!(s.dimensions.content.width, 30.0);
        assert_eq!(s.dimensions.content.x, 30.0);
    }

    #[test]
    fn padded_auto_width_flex_item_stays_single_line() {
        let (doc, root) = run(
            "<html><body><nav style='display:flex;width:300px'>\
             <a id='a' href='#' style='padding:0 15px;line-height:20px'>Home</a>\
             </nav></body></html>",
            "body,nav{margin:0}",
            400.0,
        );
        let a = box_for(&root, find_id(&doc, "a")).unwrap();
        assert_eq!(a.dimensions.content.width, 40.0);
        assert_eq!(a.dimensions.content.height, 20.0);
    }

    #[test]
    fn grid_inline_children_blockify_into_separate_cells() {
        let (doc, root) = run(
            "<html><body><div id='g' style='display:grid;grid-template-columns:100px 100px;width:200px'>\
             <a id='a' href='#'>One</a> <a id='b' href='#'>Two</a>\
             </div></body></html>",
            "body,div{margin:0}",
            400.0,
        );
        let a = box_for(&root, find_id(&doc, "a")).unwrap();
        let b = box_for(&root, find_id(&doc, "b")).unwrap();
        assert_eq!(a.dimensions.content.x, 0.0);
        assert_eq!(b.dimensions.content.x, 100.0);
    }
}

#[cfg(test)]
mod e90_tests {
    use crate::boxtree::{BoxKind, BoxStyleRef, LayoutBox};
    use crate::dimensions::Rect;
    use crate::measure::{NoImages, TextMeasurer};
    use crate::{layout, FontQuery};
    use starfish_css::parse_stylesheet;
    use starfish_dom::{Document, NodeId};
    use starfish_html::parse;
    use starfish_style::style_tree;

    /// 10 px per character.
    struct Fixed;
    impl TextMeasurer for Fixed {
        fn measure(&self, text: &str, _font: &FontQuery) -> f32 {
            text.chars().count() as f32 * 10.0
        }
    }

    fn find_id(doc: &Document, target: &str) -> NodeId {
        let mut stack = vec![doc.root()];
        while let Some(n) = stack.pop() {
            if doc.get_attribute(n, "id") == Some(target) {
                return n;
            }
            stack.extend(doc.children(n));
        }
        panic!("id={target:?} not found");
    }

    fn box_for(b: &LayoutBox, id: NodeId) -> Option<&LayoutBox> {
        if b.style == BoxStyleRef::Node(id) && b.kind != BoxKind::LineBox {
            return Some(b);
        }
        b.children.iter().find_map(|c| box_for(c, id))
    }

    /// Lay out `html` (with 20 px lines, no margins) and return the content
    /// rects of the elements with the given ids.
    fn rects(html: &str, ids: &[&str]) -> Vec<Rect> {
        let doc = parse(html);
        let css = "body,main,footer,div{margin:0;line-height:20px}";
        let styled = style_tree(&doc, &[parse_stylesheet(css)]);
        let root = layout(&doc, &styled, 400.0, &Fixed, &NoImages);
        ids.iter()
            .map(|id| {
                box_for(&root, find_id(&doc, id))
                    .unwrap()
                    .dimensions
                    .content
            })
            .collect()
    }

    // E108-M7
    #[test]
    fn a_percentage_minimum_of_an_unknown_height_is_zero() {
        let html = "<div style='display:flex;flex-direction:column;max-height:20px'>\
                    <div id=a style='min-height:50%'><p style='margin:0;height:30px'></p></div>\
                    <div id=b style='flex:none'>b</div></div>";
        let r = rects(html, &["a", "b"]);
        assert_eq!((r[0].height, r[1].y), (0.0, 0.0));
    }

    #[test]
    fn the_first_line_has_the_baseline_and_a_scroll_container_keeps_it_inside() {
        // The item of 20 px on the first line is aligned with the text after it.
        let html = |style: &str, of_first: &str| format!("<div style='display:flex;align-items:baseline'>\
            <div style='display:flex;flex-wrap:wrap;width:20px;height:40px;align-items:flex-start;{style}'>\
            <p style='margin:0;width:20px;{of_first}'>a</p><p style='margin:0;width:20px;align-self:baseline'>b</p></div>\
            <div id=x>x</div></div>");
        let y = |style, of_first| rects(&html(style, of_first), &["x"])[0].y;
        assert_eq!(y("", ""), 0.0);
        assert_eq!(y("", "margin-top:90px"), 90.0);
        assert!(y("overflow:hidden", "margin-top:90px") < 40.0);
    }

    #[test]
    fn sticky_footer_min_height_is_shared_by_flex_grow() {
        let r = rects(
            "<html><body id='b' style='display:flex;flex-direction:column;min-height:300px'>\
             <main id='m' style='flex:1'>content</main><footer id='f'>foot</footer>\
             </body></html>",
            &["b", "m", "f"],
        );
        assert_eq!(r[0].height, 300.0);
        assert_eq!((r[1].y, r[1].height), (0.0, 280.0));
        assert_eq!((r[2].y, r[2].height), (280.0, 20.0));
    }

    #[test]
    fn auto_height_column_flex_items_keep_content_heights() {
        // `flex: 1` (basis 0px) and a percentage basis against the indefinite
        // column height both size to content instead of collapsing to 0.
        let r = rects(
            "<html><body><div id='c' style='display:flex;flex-direction:column'>\
             <div id='a' style='flex:1'>aa</div>\
             <div id='p' style='flex-basis:50%'>bb</div><div id='z'>cc</div>\
             </div></body></html>",
            &["c", "a", "p", "z"],
        );
        assert_eq!(r[0].height, 60.0);
        assert_eq!((r[1].y, r[1].height), (0.0, 20.0));
        assert_eq!((r[2].y, r[2].height), (20.0, 20.0));
        assert_eq!((r[3].y, r[3].height), (40.0, 20.0));
    }

    #[test]
    fn auto_height_column_max_height_shrinks_items() {
        let r = rects(
            "<html><body><div id='c' style='display:flex;flex-direction:column;max-height:100px'>\
             <div id='a' style='height:80px'>a</div><div id='b' style='height:80px'>b</div>\
             </div></body></html>",
            &["c", "a", "b"],
        );
        assert_eq!(r[0].height, 100.0);
        assert_eq!((r[1].y, r[1].height), (0.0, 50.0));
        assert_eq!((r[2].y, r[2].height), (50.0, 50.0));
    }
}

#[cfg(test)]
mod e91_tests {
    use crate::boxtree::{BoxKind, BoxStyleRef, LayoutBox};
    use crate::dimensions::Dimensions;
    use crate::measure::{NoImages, TextMeasurer};
    use crate::{layout, FontQuery};
    use starfish_css::parse_stylesheet;
    use starfish_dom::{Document, NodeId};
    use starfish_html::parse;
    use starfish_style::style_tree;

    /// 10 px per character.
    struct Fixed;
    impl TextMeasurer for Fixed {
        fn measure(&self, text: &str, _font: &FontQuery) -> f32 {
            text.chars().count() as f32 * 10.0
        }
    }

    fn find_id(doc: &Document, target: &str) -> NodeId {
        let mut stack = vec![doc.root()];
        while let Some(n) = stack.pop() {
            if doc.get_attribute(n, "id") == Some(target) {
                return n;
            }
            stack.extend(doc.children(n));
        }
        panic!("id={target:?} not found");
    }

    fn box_for(b: &LayoutBox, id: NodeId) -> Option<&LayoutBox> {
        if b.style == BoxStyleRef::Node(id) && b.kind != BoxKind::LineBox {
            return Some(b);
        }
        b.children.iter().find_map(|c| box_for(c, id))
    }

    /// Lay out `html` at width 800 (20 px lines, no margins) and return the
    /// box dimensions of the elements with the given ids.
    fn dims(html: &str, ids: &[&str]) -> Vec<Dimensions> {
        let doc = parse(html);
        let css = "body,div,p{margin:0;line-height:20px}";
        let styled = style_tree(&doc, &[parse_stylesheet(css)]);
        let root = layout(&doc, &styled, 800.0, &Fixed, &NoImages);
        ids.iter()
            .map(|id| box_for(&root, find_id(&doc, id)).unwrap().dimensions)
            .collect()
    }

    #[test]
    fn percent_width_item_lays_children_out_at_its_used_width() {
        let d = dims(
            "<div style='display:flex;width:600px'><div style='width:60%'>left</div>\
             <div id='i' style='width:30%;padding-left:10%'>\
             <a id='a' style='display:inline-block;width:100%'>Get Started</a>\
             <p id='p'>Version</p></div></div>",
            &["i", "a", "p"],
        );
        assert_eq!(d[0].content.width, 180.0);
        assert_eq!(d[0].padding.left, 60.0); // against the container, not the item
        assert_eq!(d[1].content.width, 180.0);
        assert_eq!(d[2].content.width, 180.0);
    }

    #[test]
    fn shrunk_px_item_lays_children_out_at_its_used_width() {
        let d = dims(
            "<div style='display:flex;width:200px'>\
             <div id='i' style='width:300px;flex-shrink:1'><div id='c' style='width:100%'></div></div>\
             </div>",
            &["i", "c"],
        );
        assert_eq!(d[0].content.width, 200.0);
        assert_eq!(d[1].content.width, 200.0);
    }

    #[test]
    fn border_box_item_keeps_its_box_sizing_for_height() {
        let d = dims(
            "<div style='display:flex'><div id='i' style='width:50%;box-sizing:border-box;\
             padding:8px;min-height:50px'>x</div></div>",
            &["i"],
        );
        assert_eq!(d[0].content.width, 400.0 - 16.0);
        assert_eq!(d[0].content.height, 50.0 - 16.0);
    }

    #[test]
    fn percent_height_flex_container_resolves_against_definite_parent() {
        let d = dims(
            "<div style='height:300px'><div>x</div>\
             <div id='f' style='display:flex;height:100%'></div></div>",
            &["f"],
        );
        assert_eq!(d[0].content.height, 300.0);
    }

    #[test]
    fn stretched_row_item_gives_children_a_definite_height() {
        // Flexbox §9.8 rule 1: the item is stretched to the 200 px line.
        let d = dims(
            "<div style='display:flex;height:200px'><div id='i' style='padding:5px'>\
             <div id='f' style='display:flex;height:50%'></div></div></div>",
            &["i", "f"],
        );
        assert_eq!(d[0].content.height, 190.0);
        assert_eq!(d[1].content.height, 95.0);
    }
}

#[cfg(test)]
mod e94_tests {
    use crate::grid::e93_tests::content;

    #[test]
    fn stretched_row_item_is_definite_for_a_block_child() {
        let html = "<div style='display:flex;height:200px'><div>\
                    <div id=c style='height:50%'></div></div></div>";
        assert_eq!(content(html, "c").height, 100.0);
    }

    #[test]
    fn flexed_column_item_is_definite_for_its_children() {
        let html = "<div style='display:flex;flex-direction:column;height:300px'>\
                    <div style='height:100px'></div><div id=i style='flex:1'>\
                    <div id=c style='height:100%'></div></div></div>";
        assert_eq!(content(html, "i").height, 200.0);
        assert_eq!(content(html, "c").height, 200.0);
        // A non-stretched item too.
        let html = "<div style='display:flex;flex-direction:column;height:300px;\
                    align-items:flex-start'><div id=i style='flex:1'>\
                    <div id=c style='height:50%;width:10px'></div></div></div>";
        assert_eq!(content(html, "c").height, 150.0);
        // An auto-height column's items stay indefinite.
        let html = "<div style='display:flex;flex-direction:column'><div style='flex:1'>\
                    <div id=c style='height:100%'></div></div></div>";
        assert_eq!(content(html, "c").height, 0.0);
    }

    #[test]
    fn fixed_percent_height_and_insets_use_the_viewport() {
        let vh = starfish_style::Viewport::from_width(500.0).height;
        let html = "<div style='height:3000px'></div>\
                    <div id=f style='position:fixed;top:0;height:100%'></div>\
                    <div id=b style='position:fixed;bottom:0;height:10px'></div>\
                    <div id=t style='position:fixed;top:50%;height:10px'></div>";
        assert_eq!(content(html, "f").height, vh);
        assert_eq!(content(html, "b").y, vh - 10.0);
        assert_eq!(content(html, "t").y, vh / 2.0);
    }

    #[test]
    fn table_height_is_shared_by_auto_rows() {
        let html = "<table style='height:200px;border-spacing:0'>\
                    <tr id=r1><td id=c1 style='padding:0'><div style='height:20px'></div></td></tr>\
                    <tr id=r2><td style='padding:0'><div style='height:60px'></div></td></tr></table>";
        // Proportional to the rows' content heights; the cells stretch with them.
        assert_eq!(content(html, "r1").height, 50.0);
        assert_eq!(content(html, "r2").height, 150.0);
        assert_eq!(content(html, "c1").height, 50.0);
        // A row with a specified height keeps it; the auto row takes the rest.
        let html = "<table style='height:200px;border-spacing:0'>\
                    <tr id=r1 style='height:30px'><td>x</td></tr><tr id=r2><td>x</td></tr></table>";
        assert_eq!(content(html, "r1").height, 30.0);
        assert_eq!(content(html, "r2").height, 170.0);
    }

    #[test]
    fn grid_item_with_its_own_height_is_not_stretched() {
        let html = "<div style='display:grid;grid-template-rows:200px'>\
                    <div id=i style='height:40px'></div></div>";
        assert_eq!(content(html, "i").height, 40.0);
    }
}

#[cfg(test)]
mod e95_tests {
    use crate::grid::e93_tests::content;

    #[test]
    fn nested_flex_container_item_is_definite_for_its_items() {
        // Column in column (app shell).
        let html = "<div style='display:flex;flex-direction:column;height:300px'>\
                    <div style='flex:1;display:flex;flex-direction:column'>\
                    <div style='flex:1'><div id=t style='height:100%'></div></div></div></div>";
        assert_eq!(content(html, "t").height, 300.0);
        // Row in column: the flexed row's stretched items fill it.
        let html = "<div style='display:flex;flex-direction:column;height:300px'>\
                    <div style='height:100px'></div><div style='flex:1;display:flex'>\
                    <div><div id=t style='height:50%'></div></div></div></div>";
        assert_eq!(content(html, "t").height, 100.0);
        // Column in row: the stretched column's flexed items fill it.
        let html = "<div style='display:flex;height:300px'>\
                    <div style='display:flex;flex-direction:column'>\
                    <div style='height:100px'></div><div style='flex:1'>\
                    <div id=t style='height:100%'></div></div></div></div>";
        assert_eq!(content(html, "t").height, 200.0);
    }

    #[test]
    fn abs_box_without_positioned_ancestor_uses_the_viewport() {
        let vh = starfish_style::Viewport::from_width(500.0).height;
        let html = "<div style='height:3000px'></div>\
                    <div id=h style='position:absolute;top:0;height:50%'></div>\
                    <div id=b style='position:absolute;bottom:0;height:10px'></div>\
                    <div id=t style='position:absolute;top:50%;height:10px'></div>";
        assert_eq!(content(html, "h").height, vh / 2.0);
        assert_eq!(content(html, "b").y, vh - 10.0);
        assert_eq!(content(html, "t").y, vh / 2.0);
    }
}

#[cfg(test)]
mod e107_tests {
    use crate::boxtree::{BoxKind, BoxStyleRef, LayoutBox};
    use crate::grid::e93_tests::content;
    use starfish_css::parse_stylesheet;
    use starfish_html::parse;
    use starfish_style::style_tree;

    const ITEMS: &str = "<div id=a style='order:2;width:10px;height:5px'></div>\
                         <div id=p style='order:-5;position:absolute'></div>\
                         <div id=b style='width:20px;height:5px'></div>\
                         <div id=d style='width:5px;height:5px'></div>\
                         <div id=c style='order:-1;width:30px;height:5px'></div>";

    #[test]
    fn order_sorts_items_stably_along_the_main_axis() {
        let html = format!("<div style='display:flex'>{ITEMS}</div>");
        let x = |id| content(&html, id).x;
        assert_eq!([x("c"), x("b"), x("d"), x("a")], [0.0, 30.0, 50.0, 55.0]);
        // row-reverse: order-modified document order starts at the right edge.
        let html = format!("<div style='display:flex;flex-direction:row-reverse'>{ITEMS}</div>");
        let x = |id| content(&html, id).x;
        assert_eq!(
            [x("c"), x("b"), x("d"), x("a")],
            [470.0, 450.0, 445.0, 435.0]
        );
    }

    #[test]
    fn order_sets_paint_order_and_abs_children_count_as_zero() {
        let doc = parse(&format!("<div id=f style='display:flex'>{ITEMS}</div>"));
        let styled = style_tree(&doc, &[parse_stylesheet("body{margin:0}")]);
        let root = crate::layout(&doc, &styled, 500.0, &crate::DefaultMeasurer, &NoImg);
        fn find<'a>(doc: &starfish_dom::Document, b: &'a LayoutBox) -> Option<&'a LayoutBox> {
            if let BoxStyleRef::Node(n) = b.style {
                if b.kind != BoxKind::LineBox && doc.get_attribute(n, "id") == Some("f") {
                    return Some(b);
                }
            }
            b.children.iter().find_map(|c| find(doc, c))
        }
        let ids: Vec<&str> = find(&doc, &root)
            .unwrap()
            .children
            .iter()
            .filter_map(|c| match c.style {
                BoxStyleRef::Node(n) => doc.get_attribute(n, "id"),
                _ => None,
            })
            .collect();
        // Paint walks `children`: c (-1), then p (abs: 0) in DOM order with b, d.
        assert_eq!(ids, ["c", "p", "b", "d", "a"]);
    }

    struct NoImg;
    impl crate::measure::ImageSource for NoImg {
        fn intrinsic_size(&self, _src: &str) -> Option<(f32, f32)> {
            None
        }
    }
}
