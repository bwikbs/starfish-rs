//! Intrinsic widths (E89-M1, CSS Sizing 3 §5.1): the min-content and
//! max-content width of a box's content, for shrink-to-fit sizing (CSS 2.1
//! §10.3.5 / §10.3.7: floats, inline-blocks, absolutely positioned boxes) and
//! for flex base sizes and table columns.
//!
//! The box is laid out twice on a fresh containing block — once very wide
//! (no soft wrap: max-content) and once at width 0 (every break taken:
//! min-content) — and its laid-out content is then read back in a way that
//! does not depend on the probe width: a line counts the span of its
//! fragments (so `text-align` offsets cancel), a block child counts its own
//! content recursively plus its padding, border and non-auto margins, and a
//! box with a fixed width counts that width.

use starfish_dom::Document;
use starfish_style::{
    Clear, ColumnSpan, ComputedStyle, Visibility, ContentSize, Direction, Display, FlexWrap, Float, Length,
    Position, StyledTree, TrackSize,
};

use crate::block::{clamp_size, content_from_specified, layout_block_sized, resolve_or_zero};
use crate::boxtree::{is_normal_flow, style_of, BoxKind, LayoutBox};
use crate::cache::{LayoutCache, MeasureKey, MeasureKind};
use crate::dimensions::{Dimensions, Rect};
use crate::float::FloatContext;
use crate::grid::{automatic_minimum, lanes, start_edges, sub_lines, with_implicit};
use crate::measure::{ImageSource, TextMeasurer};
use crate::tracks::{size_tracks, Need, Room};

/// The probe width for max-content.
// shortcut: a line wider than this is measured as this wide; harmless while
// shrink-to-fit takes min(max-content, available).
pub(crate) const MAX_PROBE: f32 = 100_000.0;

/// E158-M4: what percentages of margins and paddings are of in a containing block `cbw`
/// wide: nothing while its max-content width is being found (CSS Sizing 3 §5.2.1).
pub(crate) fn edge_base(cbw: f32) -> f32 {
    if cbw > MAX_PROBE / 2.0 { 0.0 } else { cbw }
}

/// Content-box widths of a box (padding, border and margins excluded).
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct ContentWidths {
    pub min: f32,
    pub max: f32,
}

impl ContentWidths {
    /// Shrink-to-fit (CSS 2.1 §10.3.5): `min(max(min-content, avail), max-content)`.
    pub(crate) fn fit(self, avail: f32) -> f32 {
        avail.max(self.min).min(self.max)
    }
}

/// Min- and max-content widths of `b`'s content box. Probes a clone on cache
/// miss so `b`'s inline children are not left split by the width-0 probe.
/// Memoized per element for the current layout pass. E135-M4: `def_h` is the
/// definite content height the box will have, where its style alone does not
/// give it at a probe width.
#[allow(clippy::too_many_arguments)]
pub(crate) fn content_widths(
    b: &mut LayoutBox,
    def_h: Option<f32>,
    styled: &StyledTree,
    doc: &Document,
    m: &dyn TextMeasurer,
    images: &dyn ImageSource,
    cache: &LayoutCache,
) -> ContentWidths {
    let mut probe_box: Option<LayoutBox> = None;
    // E151-M1: (its own edges are not taken from the room of its content).
    let edges = {
        let s = style_of(styled, b);
        let sides = [&s.margin_left, &s.margin_right, &s.padding_left, &s.padding_right];
        sides.iter().map(|l| resolve_or_zero(l, 0.0).max(0.0)).sum::<f32>()
    };
    let mut probe = |width: f32, kind: MeasureKind, at_min: bool| {
        let mut key = MeasureKey::of(b, kind, 0.0);
        if let Some(k) = &mut key {
            k.def_h = def_h.map(f32::to_bits);
        }
        let compute = || {
            let target = probe_box.get_or_insert_with(|| LayoutBox { probe: true, ..b.fresh() });
            let cb = Dimensions {
                content: Rect {
                    x: 0.0,
                    y: 0.0,
                    width,
                    height: 0.0,
                },
                ..Dimensions::default()
            };
            let mut floats = FloatContext::default();
            let before = (cache.at_min.replace(at_min), cache.at_max.replace(!at_min));
            layout_block_sized(
                target, cb, None, None, def_h, styled, doc, m, images, &mut floats, cache,
            );
            cache.at_min.set(before.0);
            cache.at_max.set(before.1);
            content_extent(target, styled, at_min)
        };
        cache.measure(key, compute)
    };
    let max = probe(MAX_PROBE + edges, MeasureKind::MaxContent, false);
    let min = probe(0.0, MeasureKind::MinContent, true);
    ContentWidths {
        min: min.min(max),
        max,
    }
}

/// The width `b`'s laid-out children need: the widest child, or for a row
/// flex container the sum of its items and gaps (single-line at min-content
/// only when it does not wrap).
fn content_extent(b: &LayoutBox, styled: &StyledTree, at_min: bool) -> f32 {
    // E89-M7: a replaced block (img/svg/form control) has no children; its
    // intrinsic width is its laid-out content width.
    if b.replaced_block {
        return b.dimensions.content.width;
    }
    let s = style_of(styled, b);
    // E142-M5: (a line or an anonymous box borrows its element's style).
    // shortcut: the columns of a grid do not count either; upgrade when a page
    // contains the size of a grid with tracks of its own.
    let contained = b.own_style(styled).and_then(|s| s.size_contained().0);
    if let Some(w) = contained.filter(|_| b.kind != BoxKind::LineBox) {
        return w;
    }
    // E141-M6: a vertical box is as wide as its lines or blocks side by side,
    // whatever the probe's width.
    let grid = matches!(s.display, Display::Grid | Display::InlineGrid);
    let flex = matches!(s.display, Display::Flex | Display::InlineFlex);
    if matches!(s.display, Display::Table | Display::InlineTable) {
        return b.dimensions.content.width; // E108-M7
    }
    // (The rows a subgrid takes are as wide as the probe.)
    let tracks = grid && sub_lines(&s)[1].is_none();
    if s.writing_mode.is_vertical() && (tracks || s.width != Length::Auto && !flex) {
        return b.dimensions.content.width;
    }
    if s.writing_mode.is_vertical() && s.width == Length::Auto {
        let flows = |c: &&LayoutBox| {
            let s = style_of(styled, c);
            c.kind == BoxKind::LineBox || is_normal_flow(&s) || s.float != Float::None
        };
        if grid {
            // shortcut: rows of a subgrid across its grid are taken to have one item each;
            // size them as the tracks of the grid when a page has more.
            return b.children.iter().filter_map(|c| contribution(c, styled, at_min)).sum();
        }
        let boxes = b.children.iter().filter(flows).map(|c| c.dimensions.margin_box());
        let span = |(l, r): (f32, f32), c: Rect| (l.min(c.x), r.max(c.x + c.width));
        let (left, right) = boxes.fold((f32::INFINITY, f32::NEG_INFINITY), span);
        return (right - left).max(0.0);
    }
    // E213-M4: what is stacked along the row.
    if let Some(v) = b.grid_tracks.as_ref().filter(|_| lanes::grid_axis(&s) == Some(1)).and_then(|t| t[0].stacked) {
        return v;
    }
    if grid {
        return grid_extent(b, &s, styled, at_min);
    }
    let row_flex = matches!(s.display, Display::Flex | Display::InlineFlex)
        && crate::flex::main_is_horizontal(&s);
    // At min-content a wrapping row flex container has one item per line.
    let sum_items = row_flex && (s.flex_wrap == FlexWrap::Nowrap || !at_min);
    let (mut sum, mut max, mut n) = (0.0_f32, 0.0_f32, 0);
    // E133-M6: at max-content the floats that nothing in the flow follows yet.
    let mut beside = 0.0_f32;
    // E206-M5: the lines of a column flex container are side by side.
    let lines = !at_min && s.flex_wrap != FlexWrap::Nowrap && !row_flex
        && matches!(s.display, Display::Flex | Display::InlineFlex);
    let (mut before, mut end) = (0.0_f32, None::<(f32, f32)>);
    let columns = s.is_multicol();
    let mut spanners = 0.0_f32;
    let block = !at_min && !matches!(s.display, Display::Flex | Display::InlineFlex);
    for c in &b.children {
        // E206-M4: a collapsed item takes no room along the row.
        if row_flex && style_of(styled, c).visibility == Visibility::Collapse {
            continue;
        }
        // E119-M5: a row flex item with an `aspect-ratio` is as wide as the
        // height it was given (stretched, say) makes it.
        let ratio = |c: &LayoutBox| {
            let s = style_of(styled, c);
            c.kind == BoxKind::BlockContainer
                && s.width == Length::Auto
                && crate::block::box_ratio(&s).is_some()
                && !matches!(s.position, Position::Absolute | Position::Fixed)
        };
        let w = match row_flex && ratio(c) {
            true => Some(c.dimensions.margin_box().width),
            false => contribution(c, styled, at_min),
        };
        let w = if row_flex { w.map(|w| by_basis(c, w, styled, at_min)) } else { w };
        let w = match w {
            Some(w) if block => Some(beside_floats(c, w, styled, &mut beside)),
            w => w,
        };
        let spans = |c: &LayoutBox| {
            c.kind != BoxKind::LineBox && style_of(styled, c).column_span == ColumnSpan::All
        };
        if let Some(w) = w.filter(|_| columns && spans(c)) {
            spanners = spanners.max(w);
        } else if let Some(w) = w {
            if lines {
                let now = c.dimensions.margin_box();
                // (It starts over: this one is not after the last one.)
                let starts = end.is_some_and(|(top, bottom)| match s.flex_direction.is_reverse() {
                    true => now.y + now.height > top + 0.01,
                    false => now.y < bottom - 0.01,
                });
                if starts {
                    before += std::mem::take(&mut max) + resolve_or_zero(&s.column_gap, 0.0);
                }
                end = Some((now.y, now.y + now.height));
            }
            sum += w;
            max = max.max(w);
            n += 1;
        }
    }
    // E142-M3: a box as wide as its columns.
    if columns {
        let count = s.column_count.unwrap_or(1).max(1) as f32;
        let gaps = crate::multicol::column_gap(&s, 0.0) * (count - 1.0);
        return match s.column_width {
            Some(Length::Px(w)) if at_min => max.min(w),
            Some(Length::Px(w)) => max.max(w) * count + gaps,
            _ => max * count + gaps,
        }
        .max(spanners);
    }
    if lines {
        before + max
    } else if sum_items && n > 0 {
        sum + resolve_or_zero(&s.column_gap, 0.0) * (n - 1) as f32
    } else {
        max
    }
}

/// E206-M5: what the item `c` of a row adds, `w` wide: no more than its flex basis if it
/// does not grow, no less if it does not shrink (Flexbox §9.9.1).
// shortcut: a basis in percent or of the content does not count.
fn by_basis(c: &LayoutBox, w: f32, styled: &StyledTree, at_min: bool) -> f32 {
    let s = style_of(styled, c);
    let (Length::Px(basis), true) = (&s.flex_basis, c.own_style(styled).is_some()) else { return w };
    let d = &c.dimensions;
    let pb = d.border_box().width - d.content.width;
    // (An `auto` margin adds nothing.)
    let margins = resolve_or_zero(&s.margin_left, 0.0) + resolve_or_zero(&s.margin_right, 0.0);
    let (edges, used) = (pb + margins, d.border_box().width + margins);
    let basis = content_from_specified(*basis, s.box_sizing, pb);
    let basis = clamp_size(basis, &s.min_width, &s.max_width, 0.0, s.box_sizing, pb) + edges;
    match (s.flex_grow > 0.0, s.flex_shrink > 0.0) {
        // It has that width, and its automatic minimum.
        (false, false) => used,
        (false, true) if !at_min => w.min(used.max(basis)),
        (true, false) => w.max(basis),
        _ => w,
    }
}

/// E133-M6: the max-content width of the child `c`, `w` wide, with the floats
/// it is beside: other floats up to one that clears them, a line, a box with a
/// flow of its own; of another block they do not make the content wider.
fn beside_floats(c: &LayoutBox, w: f32, styled: &StyledTree, floats: &mut f32) -> f32 {
    let s = style_of(styled, c);
    if c.kind == BoxKind::BlockContainer || c.replaced_block {
        if s.float != Float::None {
            let before = if s.clear == Clear::None { *floats } else { 0.0 };
            *floats = before + w;
            return *floats;
        }
        if c.collapse.is_some() {
            *floats = 0.0;
            return w;
        }
    }
    // (A forced break ends what is beside them.)
    let line = match c.kind {
        BoxKind::AnonymousBlock => c.children.first().and_then(|l| contribution(l, styled, false)),
        _ => Some(w),
    };
    w.max(line.unwrap_or(0.0) + std::mem::take(floats))
}

/// E108-M4: the width the columns of grid container `b` need, and the gaps.
// shortcut: with `repeat(auto-fill)` the items are as in one column.
fn grid_extent(b: &LayoutBox, s: &ComputedStyle, styled: &StyledTree, at_min: bool) -> f32 {
    let mut needs = Vec::new();
    let (template, auto) = (&s.grid_template_columns, &s.grid_auto_columns);
    let gap = resolve_or_zero(&s.column_gap, 0.0);
    let rtl = s.direction == Direction::Rtl;
    let lead = b.grid_tracks.as_ref().map_or(0, |t| t[0].lead); // E201-M2
    if lanes::grid_axis(s) == Some(0) {
        // (A subgrid is not asked twice, or many in each other take for ever.)
        let counts = lanes::by_content(&s.grid_template_columns, &s.grid_template_columns_autorepeat);
        let width = |c: &LayoutBox| {
            let s = style_of(styled, c);
            let sub = !s.writing_mode.is_vertical() && c.grid_cols.is_some() && sub_lines(&s)[0].is_some();
            if sub && !counts { Some(0.0) } else { contribution(c, styled, at_min) }
        };
        let widths: Vec<_> = b.children.iter().map(width).collect();
        let items: Vec<_> = b.children.iter().zip(&widths).filter(|c| c.0.grid_cols.is_some()).map(|(c, w)| {
            let at = c.grid_cols.unwrap_or((0, 1));
            ((!lanes::is_auto(style_of(styled, c).grid_column)).then_some(at), at.1 - at.0, w.unwrap_or(0.0))
        }).collect();
        let (list, empty) = lanes::columns_for(s, lead, &items);
        column_needs(b, styled, (at_min, rtl), (0, list.len()), (gap, [0.0; 3]), (&empty, &widths), &mut needs);
        let open = |to: usize| to - empty.iter().take(to).filter(|e| **e).count();
        let (spans, widths): (Vec<_>, Vec<_>) = needs.into_iter().map(|((s, e), _, w)| ((open(s), open(e)), w)).unzip();
        let list: Vec<_> = (0..list.len()).filter(|&t| !empty.get(t).is_some_and(|e| *e)).map(|t| list[t]).collect();
        return columns_extent(&list, gap, &spans, &widths, at_min);
    }
    column_needs(b, styled, (at_min, rtl), (0, usize::MAX), (gap, [0.0; 3]), (&[], &[]), &mut needs);
    let (spans, widths): (Vec<_>, Vec<_>) = needs.into_iter().map(|(at, _, w)| (at, w)).unzip();
    if s.grid_template_columns_autorepeat.is_some() {
        return widths.into_iter().fold(crate::grid::repeated_width(s, gap), f32::max);
    }
    let cols = spans.iter().map(|s| s.1).fold(lead + template.len(), usize::max);
    let mut list = crate::grid::before_first(auto, lead);
    list.extend_from_slice(template);
    columns_extent(&with_implicit(&list, auto, cols), gap, &spans, &widths, at_min)
}

/// The width of the columns `list` with items in the `spans` as wide as `widths`.
fn columns_extent(list: &[TrackSize], gap: f32, spans: &[(usize, usize)], widths: &[f32], at_min: bool) -> f32 {
    let room = if at_min { Room::MinContent } else { Room::MaxContent(0.0) };
    // E141-M7: over several columns, one of them flexible, the automatic minimum
    // is 0 (Grid §6.6).
    let least = |i: usize| automatic_minimum(&list[spans[i].0..spans[i].1], 0.0, gap).is_none();
    let mut need = |i: usize, need: Need| match need {
        Need::Minimum if spans[i].1 - spans[i].0 > 1 && least(i) => 0.0,
        _ => widths[i],
    };
    let sizes = size_tracks(list, room, gap, spans, &mut need, false);
    sizes.iter().sum::<f32>() + gap * list.len().saturating_sub(1) as f32
}

/// The columns each item of grid container `b` is in, and its outer width.
/// E141-M3: those of a subgrid in place of it, with what is around them there.
/// `rtl`: the columns of the outermost grid run from the right. `range`: the
/// columns of it that `b` itself is in; then its gap and what lies at its
/// start, at its end and at its lines between them. `empty`: E213-M4: the columns of grid
/// lanes that no item to place is in; `widths`: of the children, where known. `out`: the
/// columns, those of all of the item where it is an empty subgrid, the width.
fn column_needs(
    b: &LayoutBox,
    styled: &StyledTree,
    (at_min, rtl): (bool, bool),
    range: (usize, usize),
    (gap, edges): (f32, [f32; 3]),
    (empty, widths): (&[bool], &[Option<f32>]),
    out: &mut Vec<((usize, usize), (usize, usize), f32)>,
) {
    let own = style_of(styled, b);
    let back = (own.direction == Direction::Rtl) != rtl;
    for (n, c) in b.children.iter().enumerate() {
        let style = style_of(styled, c);
        let places = c.grid_cols.and_then(|_| lanes::column_places(&own, &style, range.1 - range.0, empty));
        let auto = places.is_some();
        let places: Vec<_> = places.map_or_else(|| vec![c.grid_cols], |p| p.into_iter().map(Some).collect());
        let places: Vec<_> = places.into_iter().map(|at| match at {
            Some((s, e)) if back => (range.1 - e, range.1 - s),
            Some((s, e)) => (range.0 + s, range.0 + e),
            None => (0, 1),
        }).collect();
        let around = |(s, e): (usize, usize)| {
            (if s == range.0 { edges[0] } else { edges[2] }, if e == range.1 { edges[1] } else { edges[2] })
        };
        if !style.writing_mode.is_vertical() && c.grid_cols.is_some() && sub_lines(&style)[0].is_some() {
            let own = start_edges(&style, 0.0, 0, rtl);
            let inner = match &style.column_gap {
                Length::Auto => gap,
                l => resolve_or_zero(l, 0.0),
            };
            let filled = c.children.iter().any(|c| c.grid_cols.is_some());
            let auto = auto && filled;
            let mut found = Vec::new();
            let mut seen = Vec::new();
            for &at in &places {
                let (before, after) = around(at);
                if auto && seen.contains(&(before, after)) {
                    continue;
                }
                seen.push((before, after));
                let edges = [before + own.0, after + own.1, edges[2] + (inner - gap) / 2.0];
                column_needs(c, styled, (at_min, rtl), at, (inner, edges), (&[], &[]), &mut found);
                if !filled {
                    let side = |t: usize, of: usize, edge: f32| if t == of { edge } else { edges[2].max(0.0) };
                    found.extend((at.0..at.1).map(|t| ((t, t + 1), at, side(t, at.0, edges[0]) + side(t + 1, at.1, edges[1]))));
                }
            }
            if !auto {
                out.append(&mut found);
                continue;
            }
            // E213-M6: what is in a subgrid to place counts at each line it could be at.
            let mut most = std::collections::BTreeMap::new();
            for (at, whole, w) in found {
                let m = most.entry((whole.1 - whole.0, at.0 - whole.0, at.1 - whole.0)).or_insert(w);
                *m = w.max(*m);
            }
            for ((span, from, to), w) in most {
                out.extend(lanes::starts_within(&places, span).into_iter().map(|s| ((s + from, s + to), (s, s + span), w)));
            }
        } else if let Some(w) = widths.get(n).copied().unwrap_or_else(|| contribution(c, styled, at_min)) {
            out.extend(places.into_iter().map(|at| (at, at, around(at).0 + w + around(at).1)));
        }
    }
}

/// The outer width one child adds, or `None` if it takes no part.
fn contribution(c: &LayoutBox, styled: &StyledTree, at_min: bool) -> Option<f32> {
    match c.kind {
        BoxKind::LineBox => {
            // E133-M6: the floats placed on the line; at min-content they are
            // above or below its words.
            let (mut max, mut sum, mut any) = (0.0_f32, 0.0, false);
            let floats = c.children.iter().filter(|k| k.oof_on_line);
            for w in floats.filter_map(|k| contribution(k, styled, at_min)) {
                (max, sum, any) = (max.max(w), sum + w, true);
            }
            let words = line_span(c);
            return match any {
                false => words,
                true if at_min => Some(max.max(words.unwrap_or(0.0))),
                true => Some(sum + words.unwrap_or(0.0)),
            };
        }
        // An outside marker hangs in the margin.
        BoxKind::Marker => return None,
        _ => {}
    }
    let s = style_of(styled, c);
    if matches!(s.position, Position::Absolute | Position::Fixed) {
        return None;
    }
    let d = &c.dimensions;
    // Percentages of margins and paddings (E158-M4) count as 0: they depend on the width
    // being found. (An anonymous box has the style of another, but no padding.)
    let px = |l: &Length| resolve_or_zero(l, 0.0);
    let padding = |l: &Length, used: f32| match l {
        Length::Px(_) => used,
        l => px(l).clamp(0.0, used.max(0.0)),
    };
    let pb = padding(&s.padding_left, d.padding.left)
        + padding(&s.padding_right, d.padding.right)
        + d.border.left
        + d.border.right;
    let edges = pb + px(&s.margin_left) + px(&s.margin_right);
    // E119-M2: a block whose `aspect-ratio` and definite height set its width.
    let pb_v = d.padding.top + d.padding.bottom + d.border.top + d.border.bottom;
    let ratio = s.width == Length::Auto
        && crate::block::box_ratio(&s).is_some()
        && crate::block::definite_height(&s, c.cb_height, pb_v).is_some();
    let fixed = matches!(s.width, Length::Px(_))
        || ratio
        || matches!(s.width, Length::Content(ContentSize::Min | ContentSize::Max)) // E108-M4
        || matches!(s.display, Display::Table | Display::InlineTable)
        || c.replaced_block
        || !matches!(c.kind, BoxKind::BlockContainer | BoxKind::AnonymousBlock);
    // (Of what is part a percentage the rest counts for `min-width` only, CSS Sizing 3
    // §5.2.1.)
    let least = match s.min_width {
        Length::Percent(_) => Length::Auto,
        _ => s.min_width.clone(),
    };
    let most = match s.max_width {
        Length::Px(_) => s.max_width.clone(),
        _ => Length::Auto,
    };
    let inner = if let (Length::Px(w), BoxKind::BlockContainer, false) = (&s.width, c.kind, matches!(s.display, Display::Table | Display::InlineTable)) {
        // E108-M7: not what a flex container without room shrank it to.
        let w = content_from_specified(*w, s.box_sizing, pb);
        clamp_size(w, &least, &most, 0.0, s.box_sizing, pb)
    } else if fixed {
        d.content.width
    } else if crate::block::box_ratio(&s).is_some() && s.width == Length::Auto {
        // E119-M2: within the min / max-height transferred through the ratio.
        let mut t = std::borrow::Cow::Borrowed(&*s);
        crate::block::transfer_min_max(&mut t, 0.0, c.cb_height);
        let w = content_extent(c, styled, at_min);
        clamp_size(w, &t.min_width, &t.max_width, 0.0, s.box_sizing, pb)
    } else {
        // E151-M17: its content, but no less and no more than it says.
        let w = content_extent(c, styled, at_min);
        clamp_size(w, &least, &most, 0.0, s.box_sizing, pb)
    };
    Some(inner + edges)
}

/// Span of a line's fragments: rightmost margin edge − leftmost, so the
/// line's alignment offset cancels.
fn line_span(line: &LayoutBox) -> Option<f32> {
    fn walk(b: &LayoutBox, lo: &mut f32, hi: &mut f32, start: f32) {
        // E91-M3: an out-of-flow box carried on a line takes no inline space,
        // nor does a list marker outside of it.
        let outside = b.kind == BoxKind::Marker && b.dimensions.content.x < start;
        if b.oof_on_line || outside {
            return;
        }
        if matches!(
            b.kind,
            BoxKind::TextRun
                | BoxKind::Marker
                | BoxKind::Image
                | BoxKind::Svg
                | BoxKind::InlineBlock
                | BoxKind::FormControl
                | BoxKind::Media
                | BoxKind::Canvas
                | BoxKind::Embed
                | BoxKind::InlineBox
        ) {
            let mb = b.dimensions.margin_box();
            *lo = lo.min(mb.x);
            *hi = hi.max(mb.x + mb.width);
            return;
        }
        for c in &b.children {
            walk(c, lo, hi, start);
        }
    }
    let (mut lo, mut hi) = (f32::INFINITY, f32::NEG_INFINITY);
    for c in &line.children {
        walk(c, &mut lo, &mut hi, line.dimensions.content.x);
    }
    (hi >= lo).then_some((hi - lo + line.lead).max(0.0))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::boxtree::{build_box_tree, BoxStyleRef};
    use crate::measure::NoImages;
    use starfish_css::parse_stylesheet;
    use starfish_dom::NodeId;
    use starfish_html::parse;
    use starfish_style::{style_tree, Viewport};

    /// 10 px per character.
    struct Fixed;
    impl TextMeasurer for Fixed {
        fn measure(&self, text: &str, _font: &crate::FontQuery) -> f32 {
            text.chars().count() as f32 * 10.0
        }
    }

    fn find_mut(b: &mut LayoutBox, id: NodeId) -> Option<&mut LayoutBox> {
        if b.style == BoxStyleRef::Node(id) && b.kind != BoxKind::LineBox {
            return Some(b);
        }
        b.children.iter_mut().find_map(|c| find_mut(c, id))
    }

    /// Content widths of the element with id `t`.
    fn widths(html: &str, css: &str) -> ContentWidths {
        let doc = parse(html);
        let styled = style_tree(&doc, &[parse_stylesheet(css)]);
        let root_el = doc
            .children(doc.root())
            .into_iter()
            .find(|&n| doc.tag_name(n).is_some())
            .unwrap();
        let mut root = build_box_tree(&doc, &styled, root_el, Viewport::from_width(800.0), &NoImages);
        let mut stack = vec![doc.root()];
        let t = std::iter::from_fn(|| {
            let n = stack.pop()?;
            stack.extend(doc.children(n));
            Some(n)
        })
        .find(|&n| doc.get_attribute(n, "id") == Some("t"))
        .unwrap();
        let b = find_mut(&mut root, t).unwrap();
        content_widths(b, None, &styled, &doc, &Fixed, &NoImages, &LayoutCache::default())
    }

    #[test]
    fn text_max_is_one_line_min_is_longest_word() {
        let w = widths("<div id=t>ab cdef g</div>", "");
        assert_eq!(w.max, 90.0);
        assert_eq!(w.min, 40.0);
    }

    /// E158-M4: the widths are those of Chrome.
    #[test]
    fn percentages_of_edges_are_of_nothing() {
        for inner in [
            "<p>abcd</p>",
            "<div style='display:grid'><p>abcd</p></div>",
            "<div style='display:flex'><p>abcd</p></div>",
            "<span class=e>abcd</span>",
            "<i style='display:inline-block' class=e>abcd</i>",
        ] {
            let css = "p,.e{margin:0 10%;padding:0 calc(10% + 5px)}";
            assert_eq!(widths(&format!("<div id=t>{inner}</div>"), css).max, 50.0, "{inner}");
        }
        // Those of a box with a width of its own are of that.
        let w = widths("<div id=t><div style='width:200px'><p>a</p></div></div>", "p{padding:10%}");
        assert_eq!(w.max, 200.0);
    }

    /// E108-M4: no fragment has the preserved spaces a line starts with.
    #[test]
    fn preserved_leading_spaces_count() {
        let pre = "#t{white-space:pre;text-align:center}";
        assert_eq!(widths("<div id=t>    </div>", pre).max, 40.0);
        assert_eq!(widths("<div id=t>a\n  bc</div>", pre).max, 40.0);
        let w = widths("<div id=t>ab cde</div>", "#t{white-space:pre-wrap}");
        assert_eq!((w.max, w.min), (60.0, 30.0));
    }

    #[test]
    fn alignment_and_nesting_add_only_edges() {
        let w = widths(
            "<div id=t><p>abc</p><div class=b>abcde</div></div>",
            "p{margin:0;text-align:center} .b{padding:0 5px;border:2px solid;margin:0 auto 0 3px}",
        );
        // widest child: 50 + 2×5 padding + 2×2 border + 3 margin (auto → 0)
        assert_eq!(w.max, 67.0);
        assert_eq!(w.min, 67.0);
    }

    #[test]
    fn fixed_width_child_and_out_of_flow() {
        let w = widths(
            "<div id=t><div class=f></div><div class=a>abcdefghijklmnop</div></div>",
            ".f{width:120px;height:1px} .a{position:absolute}",
        );
        assert_eq!(w, ContentWidths { min: 120.0, max: 120.0 });
    }

    /// E133-M6: floats are beside each other and the text at max-content.
    #[test]
    fn floats_count_beside_what_follows() {
        let of = |html: &str| {
            let css = "i{float:left;width:30px;height:5px} i.c{clear:left} p{margin:0}";
            let w = widths(&format!("<div id=t>{html}</div>"), css);
            (w.min, w.max)
        };
        assert_eq!(of("<i></i>ab c"), (30.0, 70.0));
        assert_eq!(of("<i></i>ab<br>abcdef"), (60.0, 60.0));
        assert_eq!(of("<i></i><i></i>"), (30.0, 60.0));
        assert_eq!(of("<i></i><i class=c></i>"), (30.0, 30.0));
        assert_eq!(of("<i></i><p>ab</p>"), (30.0, 30.0));
        assert_eq!(of("<i></i><p style='overflow:hidden'>ab</p>"), (30.0, 50.0));
    }

    #[test]
    fn row_flex_sums_items() {
        let w = widths(
            "<div id=t><div>abc</div><div>de</div></div>",
            "#t{display:flex;column-gap:4px}",
        );
        assert_eq!(w.max, 54.0);
        assert_eq!(w.min, 54.0);
        let w = widths(
            "<div id=t><div>abc</div><div>de</div></div>",
            "#t{display:flex;flex-wrap:wrap}",
        );
        assert_eq!(w, ContentWidths { min: 30.0, max: 50.0 });
        // An item with a width does not shrink (E108-M7).
        let w = widths("<div id=t><div></div></div>", "#t{display:flex} #t div{width:20px;max-width:15px}");
        assert_eq!(w, ContentWidths { min: 15.0, max: 15.0 });
    }

    #[test]
    fn fit_clamps_between_min_and_max() {
        let w = ContentWidths { min: 40.0, max: 90.0 };
        assert_eq!(w.fit(200.0), 90.0);
        assert_eq!(w.fit(60.0), 60.0);
        assert_eq!(w.fit(10.0), 40.0);
    }
}
