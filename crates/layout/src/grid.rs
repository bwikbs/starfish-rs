//! Grid layout (E5-M1): a parallel layout mode dispatched from `layout_block`
//! when a box's `display` is `grid` / `inline-grid`. See `docs/design/E5-M1.md`.
//!
//! The container's width/position is already resolved by `layout_block` before
//! `layout_grid` is called; this module resolves explicit track lists, places
//! the in-flow children (grid items) into a 2D track grid (with row-major
//! auto-placement adding implicit rows), sizes columns then rows, lays each item
//! out as a block stretched into its grid area, positions them absolutely via
//! `translate_box`, and returns the container's content-box height.

use std::borrow::Cow;

use starfish_dom::Document;
use starfish_style::{
    AlignItems, AlignSelf, AutoRepeatKind, ComputedStyle, ContentSize, Direction, GridAutoRepeat, GridLine, GridPlacement,
    Display, LineName, ListPart, NamedLine, SubgridLines, WritingMode,
    JustifyContent, Length, MinMaxSize, StyledTree, TrackSize,
};

use crate::block::{
    clamp_size, content_from_specified, layout_block, layout_block_sized, relative_offset, resolve,
    resolve_or_zero, specified_content_height,
};
use crate::boxtree::{is_normal_flow, style_of, BoxKind, LayoutBox};
use crate::cache::{LayoutCache, MeasureKey, MeasureKind};
use crate::dimensions::{Dimensions, Rect};
use crate::flex::item_content_widths;
use crate::float::FloatContext;
use crate::inline::{slack, translate_box};
use crate::intrinsic::ContentWidths;
use crate::measure::{ImageSource, TextMeasurer};
use crate::tracks::{size_tracks, Need, Room};

pub(crate) mod lanes; // E213

/// E31-M3: the tracks of one axis a subgrid takes from its grid: their sizes, the
/// gap between them and the names of the lines.
pub type SubTracks = (Vec<f32>, f32, Vec<(LineName, usize)>);

/// A fully-resolved set of tracks on one axis: each track's used px size and its
/// start offset (content-box relative, gaps folded into the offsets).
struct Tracks {
    sizes: Vec<f32>,
    offsets: Vec<f32>,
    gap: f32,
    /// E201-M2: which ones are collapsed; empty: none.
    collapsed: Vec<bool>,
}

/// E201-M1: the tracks of one axis of a grid as laid out, for `getComputedStyle`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct AxisTracks {
    pub sizes: Vec<f32>,
    /// The names in the template, by the line they are at.
    pub names: Vec<(LineName, usize)>,
    pub subgrid: bool,
    /// How many of them are before the first line of the template.
    pub(crate) lead: usize,
    /// E213-M2: on the axis that grid lanes stack their items on: how far these reach.
    pub(crate) stacked: Option<f32>,
}

/// E201-M2: what limits the number of repetitions of `auto-fill` (Grid §7.2.3.2).
#[derive(Clone, Copy)]
enum Limit {
    /// As many as fit in it.
    Most(f32),
    /// As few as fill it.
    Least(f32),
}

impl Tracks {
    fn count(&self) -> usize {
        self.sizes.len()
    }

    /// Whether track `i` is one of an `auto-fit` that nothing is in.
    fn is_collapsed(&self, i: usize) -> bool {
        self.collapsed.get(i).copied().unwrap_or(false)
    }

    /// How many tracks there are gaps between.
    fn open(&self) -> usize {
        (0..self.count()).filter(|&i| !self.is_collapsed(i)).count()
    }

    /// The tracks and the gaps between them.
    fn total(&self) -> f32 {
        self.sizes.iter().sum::<f32>() + self.gap * self.open().saturating_sub(1) as f32
    }

    /// Build line offsets from sizes + gap once sizing is done.
    fn build_offsets(&mut self) {
        self.build(0.0, 0.0);
    }

    /// Build line offsets, distributing `extra` content space per `dist` into a
    /// leading offset + between-track spacing (mirrors flex `justify_offsets`).
    fn build_offsets_distributed(&mut self, dist: JustifyContent, extra: f32) {
        let (lead, between) = match self.open() {
            0 => (0.0, 0.0),
            n => content_offsets(dist, extra, n),
        };
        self.build(lead, between);
    }

    /// E201-M2: the gaps on both sides of collapsed tracks are one (Grid §7.2.3.2).
    fn build(&mut self, lead: f32, between: f32) {
        let mut left = self.open();
        let mut off = lead;
        let mut offsets = vec![off];
        for (i, sz) in self.sizes.iter().enumerate() {
            off += sz;
            if !self.is_collapsed(i) {
                left -= 1;
                off += if left > 0 { self.gap + between } else { 0.0 };
            }
            offsets.push(off);
        }
        self.offsets = offsets;
    }

    /// From the start of track `start` to the end of track `end` - 1, with what
    /// `*-content` put between them.
    fn span_extent(&self, start: usize, end: usize) -> f32 {
        if end <= start {
            return 0.0;
        }
        (self.end_of(end) - self.offsets[start]).max(0.0) // E141-M3: a track of a subgrid may be less than its edges
    }

    /// Where the last track before line `i` that is not collapsed ends.
    fn end_of(&self, i: usize) -> f32 {
        match (0..i).rev().find(|&t| !self.is_collapsed(t)) {
            Some(t) => self.offsets[t] + self.sizes[t],
            None => self.offsets[0],
        }
    }

    /// Content-box-relative offset of line `i`.
    fn line_offset(&self, i: usize) -> f32 {
        self.offsets[i]
    }
}

/// Content distribution → (leading offset, extra between-track gap). Shared math
/// with flex's `justify_offsets`. `stretch`/`baseline` are not representable in
/// `JustifyContent`; for grid M2 the `space-*` set + start/end/center suffice.
/// E151-M19: a negative `extra` overflows at both sides or at the start.
pub(crate) fn content_offsets(dist: JustifyContent, extra: f32, n: usize) -> (f32, f32) {
    let nf = n as f32;
    let share = extra.max(0.0);
    match dist {
        JustifyContent::Normal | JustifyContent::FlexStart | JustifyContent::Start | JustifyContent::Left => (0.0, 0.0),
        JustifyContent::FlexEnd | JustifyContent::End | JustifyContent::Right => (extra, 0.0),
        JustifyContent::Center => (extra / 2.0, 0.0),
        JustifyContent::SafeEnd => (extra.max(0.0), 0.0), // E132-M2
        JustifyContent::SafeCenter => (extra.max(0.0) / 2.0, 0.0),
        JustifyContent::SpaceBetween => {
            if n > 1 {
                (0.0, share / (nf - 1.0))
            } else {
                (0.0, 0.0)
            }
        }
        JustifyContent::SpaceAround => {
            let b = share / nf;
            (b / 2.0, b)
        }
        JustifyContent::SpaceEvenly => {
            let b = share / (nf + 1.0);
            (b, b)
        }
    }
}

/// Resolve an item's effective inline/block alignment, folding `Auto` → the
/// container default. Returns (justify = inline axis, align = block axis).
/// E95-M4: `normal` is `stretch`, but `start` for a `replaced` element (both
/// axes) and, in the block axis, for an item with an `aspect-ratio` (its
/// height follows its stretched width) (Grid §6.2).
fn item_alignment(
    item: &ComputedStyle,
    container: &ComputedStyle,
    replaced: bool,
) -> (AlignItems, AlignItems) {
    let normal = |start: bool| {
        if start {
            AlignItems::FlexStart
        } else {
            AlignItems::Stretch
        }
    };
    let resolve = |sf: AlignSelf, def: AlignItems, start: bool| match sf.or(def) {
        AlignItems::Normal => normal(start),
        a => a,
    };
    // E94-M6: stretch only applies to an auto-sized axis (Grid §6.2, Box
    // Alignment §6.1); an item with its own size aligns to start.
    let sized = |a: AlignItems, l: &Length| match (a, l) {
        (AlignItems::Stretch, l) if !matches!(l, Length::Auto) => AlignItems::FlexStart,
        _ => a,
    };
    // E108-M7: nor does an item with an `auto` margin on the axis stretch.
    let unless_auto = |a: AlignItems, start: &Length, end: &Length| match (start, end) {
        (Length::Auto, _) | (_, Length::Auto) => AlignItems::FlexStart,
        _ => a,
    };
    let ratio = replaced || item.aspect_ratio.is_some();
    let inline = (item.justify_self, container.justify_items, replaced);
    let block = (item.align_self, container.align_items, ratio);
    let justify = sized(resolve(inline.0, inline.1, inline.2), &item.width);
    let justify = unless_auto(own_side(justify, item, Axes::of(container), 0), &item.margin_left, &item.margin_right);
    // shortcut: there is no baseline alignment on the row axis, which only items with lines
    // across those of the grid have; do it when a page aligns such items.
    let justify = match justify {
        AlignItems::Baseline => AlignItems::FlexStart,
        AlignItems::LastBaseline => AlignItems::FlexEnd,
        a => a,
    };
    let align = own_side(sized(resolve(block.0, block.1, block.2), &item.height), item, Axes::of(container), 1);
    (justify, unless_auto(align, &item.margin_top, &item.margin_bottom))
}

/// E203-M1: how the axes of a box lie on the page.
#[derive(Clone, Copy, Default)]
pub(crate) struct Axes {
    /// E202-M3: whether the horizontal and the vertical one start at the right or the bottom.
    pub far: [bool; 2],
    pub vertical: bool,
}

impl Axes {
    pub(crate) fn of(s: &ComputedStyle) -> Axes {
        let (lines, vertical) = (s.starts_far(), s.writing_mode.is_vertical());
        Axes { far: if vertical { [s.writing_mode.from_right(), lines] } else { [lines, s.writing_mode == WritingMode::Parallel(true)] }, vertical }
    }

    /// E227-M2: some writing mode and direction with these axes.
    pub(crate) fn lines(self) -> (WritingMode, Direction) {
        let rtl = |far: bool| if far { Direction::Rtl } else { Direction::Ltr };
        match (self.vertical, self.far[0]) {
            (false, far) => (WritingMode::HorizontalTb, rtl(far)),
            (true, true) => (WritingMode::VerticalRl, rtl(self.far[1])),
            (true, false) => (WritingMode::VerticalLr, rtl(self.far[1])),
        }
    }

    /// E207-M1: where what is in the box starts: also as `row-reverse` and `wrap-reverse`
    /// turn it.
    pub(crate) fn of_content(s: &ComputedStyle) -> Axes {
        let mut axes = Axes::of(s);
        if matches!(s.display, Display::Flex | Display::InlineFlex) {
            let main = usize::from(!crate::flex::main_is_horizontal(s));
            axes.far[main] ^= s.flex_direction.is_reverse();
            axes.far[1 - main] ^= s.flex_wrap == starfish_style::FlexWrap::WrapReverse;
        }
        axes
    }
}

/// E202-M3: the sides an item names by its own axes, or by a line, on the physical axis
/// `i` of its container.
pub(crate) fn own_side(a: AlignItems, item: &ComputedStyle, container: Axes, i: usize) -> AlignItems {
    let far = match a {
        AlignItems::SelfStart => Axes::of(item).far[i],
        AlignItems::SelfEnd => !Axes::of(item).far[i],
        AlignItems::Left => false,
        AlignItems::Right => true,
        AlignItems::Start => return AlignItems::FlexStart, // E206-M1
        AlignItems::End => return AlignItems::FlexEnd,
        _ => return a,
    };
    if far == container.far[i] { AlignItems::FlexStart } else { AlignItems::FlexEnd }
}

/// Position offset of an item of outer size `outer` within an `area` extent.
fn axis_offset(align: AlignItems, area: f32, outer: f32) -> f32 {
    let free = area - outer;
    match align {
        AlignItems::FlexEnd | AlignItems::LastBaseline => free,
        AlignItems::Center | AlignItems::AnchorCenter => free / 2.0,
        AlignItems::SafeEnd => free.max(0.0), // E132-M2
        AlignItems::SafeCenter => free.max(0.0) / 2.0,
        _ => 0.0,
    }
}

/// A placed grid item: resolved 0-based track ranges + its style/index.
struct PlacedItem<'a> {
    idx: usize,
    col_start: usize,
    col_end: usize,
    row_start: usize,
    row_end: usize,
    style: std::rc::Rc<Cow<'a, ComputedStyle>>, // E96-M6: borrowed, not cloned
}

impl<'a> PlacedItem<'a> {
    /// E213-M1: one on the tracks `at` of the axis `i`, in the one track of the other.
    fn in_lane(idx: usize, i: usize, at: (usize, usize), style: std::rc::Rc<Cow<'a, ComputedStyle>>) -> Self {
        let [(col_start, col_end), (row_start, row_end)] = if i == 0 { [at, (0, 1)] } else { [(0, 1), at] };
        PlacedItem { idx, col_start, col_end, row_start, row_end, style }
    }

    /// Its tracks on axis `i`, 0 the columns.
    fn range(&self, i: usize) -> (usize, usize) {
        [(self.col_start, self.col_end), (self.row_start, self.row_end)][i]
    }
}

/// E201-M4: how wide the tracks of `repeat(auto-fill)` make the grid container `s`
/// without its items: as many as `max-width` allows, else as `min-width` asks for.
pub(crate) fn repeated_width(s: &ComputedStyle, gap: f32) -> f32 {
    let axis = Axis::new(&s.grid_template_columns, &s.grid_template_columns_autorepeat, &[], 0.0, gap, width_limit(s), None);
    let open: Vec<f32> = axis.tracks.iter().enumerate().filter(|t| !axis.fit.contains(&t.0)).map(|t| fixed_size(*t.1, 0.0)).collect();
    open.iter().sum::<f32>() + gap * open.len().saturating_sub(1) as f32
}

/// How far the columns of a grid container `s` of no known width are repeated.
fn width_limit(s: &ComputedStyle) -> Limit {
    let edges = |l: &Length| resolve_or_zero(l, 0.0);
    let pb = edges(&s.padding_left) + edges(&s.padding_right) + s.border_left_width + s.border_right_width;
    let content = |l: &Length| match l {
        Length::Px(v) => Some(content_from_specified(*v, s.box_sizing, pb)),
        _ => None,
    };
    let least = content(&s.min_width).unwrap_or(0.0);
    content(&s.max_width).map_or(Limit::Least(least), |v| Limit::Most(v.max(least)))
}

/// E108-M7: the explicit tracks of one axis, its auto-repeat written out.
struct Axis {
    tracks: Vec<TrackSize>,
    /// The named lines in order, by the track they are before.
    names: Vec<(LineName, usize)>,
    /// The tracks `repeat(auto-fit)` made.
    fit: std::ops::Range<usize>,
    /// E201-M1: of `names`, those of the template.
    own: Vec<(LineName, usize)>,
    /// E201-M2: how many implicit tracks are before the first line; `tracks` and
    /// `fit` have them, `names` and the lines of `find` do not count them.
    lead: usize,
}

impl Axis {
    /// `room`: what percentages are of, 0 when not known. `sizes`: E213-M3: what the tracks
    /// count with, those of `list` and those repeated, where the items have a say in that.
    fn new(
        list: &[TrackSize],
        repeat: &Option<GridAutoRepeat>,
        names: &[NamedLine],
        room: f32,
        gap: f32,
        limit: Limit,
        sizes: Option<&(Vec<f32>, Vec<f32>)>,
    ) -> Axis {
        let mut tracks = list.to_vec();
        let (mut at, mut len, mut count) = (list.len(), 0, 0);
        let mut fit = 0..0;
        if let Some(r) = repeat {
            let sum = |l: &[TrackSize]| l.iter().map(|t| fixed_size(*t, room) + gap).sum::<f32>();
            let given = |l: &[f32]| l.iter().map(|v| v + gap).sum::<f32>();
            let (others, each) = sizes.map_or_else(|| (sum(list), sum(&r.tracks)), |(o, e)| (given(o), given(e)));
            (at, len) = (r.at, r.tracks.len());
            count = match limit {
                _ if each <= 0.0 => 1,
                // E151-M1
                Limit::Most(v) => ((v - others + gap + slack(v)) / each).floor() as usize,
                Limit::Least(v) => ((v - others + gap - slack(v)) / each).ceil() as usize,
            };
            count = count.clamp(1, (MAX_TRACKS as usize / len).max(1));
            let repeated = r.tracks.iter().copied().cycle().take(len * count);
            tracks.splice(at..at, repeated);
            if r.kind == AutoRepeatKind::AutoFit {
                fit = at..at + len * count;
            }
        }
        let names = Axis::lines(names, at, len, count);
        Axis { tracks, own: names.clone(), names, fit, lead: 0 }
    }

    /// E141-M3: that of a subgrid with the tracks `from` its grid.
    fn subgrid(lines: SubgridLines, names: &[NamedLine], from: &SubTracks) -> Axis {
        let all = from.0.len() + 1;
        let (at, len) = lines.repeat.unwrap_or_default();
        let count = all.saturating_sub(lines.sets) / len.max(1);
        let mut names = Axis::lines(names, at, len, count);
        names.retain(|l| l.1 < all);
        let own = names.clone();
        let theirs: Vec<_> = from.2.iter().filter(|l| !names.contains(l)).copied().collect();
        names.extend(theirs);
        names.sort_by_key(|l| l.1);
        Axis { tracks: vec![TrackSize::Auto; from.0.len()], names, fit: 0..0, own, lead: 0 }
    }

    /// The lines of `names`, with an auto-repeat of `len` tracks before track
    /// `at` written out `count` times.
    fn lines(names: &[NamedLine], at: usize, len: usize, count: usize) -> Vec<(LineName, usize)> {
        let mut lines = Vec::new();
        for n in names {
            match n.part {
                ListPart::Before => lines.push((n.name, n.line, true)),
                ListPart::Repeat => lines.extend((0..count).map(|i| (n.name, at + i * len + n.line, n.line == len))),
                ListPart::After => lines.push((n.name, n.line + len * count, false)),
            }
        }
        // At one line, the names after a repetition are before those of the next.
        let first = |l: &(LineName, usize, bool)| (l.1, !l.2);
        lines.sort_by_key(first);
        let mut lines: Vec<_> = lines.into_iter().map(|(n, l, _)| (n, l)).collect();
        lines.dedup();
        lines
    }

    /// Add the lines around each of the `areas`' names: `(name, first track,
    /// end)`.
    fn add_areas(&mut self, areas: impl Iterator<Item = (LineName, usize, usize)>) {
        for (name, start, end) in areas {
            self.names.push((name.with("-start"), start));
            self.names.push((name.with("-end"), end));
        }
        self.names.sort_by_key(|l| l.1);
    }

    /// The line (from 0, or before it) `nth` (not 0) of `name` is, in an axis
    /// of `n` tracks: all the lines outside of it have every name (Grid §8.3).
    fn named(&self, name: LineName, nth: i32, n: usize) -> i32 {
        let mut lines = self.names.iter().filter(|l| l.0 == name).map(|l| l.1 as i32);
        let (count, at) = (lines.clone().count() as i32, nth.saturating_abs() - 1);
        match nth > 0 {
            _ if at >= count && nth > 0 => (n as i32).saturating_add(nth - count),
            _ if at >= count => nth.saturating_add(count),
            true => lines.nth(at as usize).unwrap_or(0),
            false => lines.nth_back(at as usize).unwrap_or(0),
        }
    }

    /// The lines (from 0, or before it) of one axis's `GridLine`, `None` for an
    /// item to place. `n`: the number of explicit tracks.
    fn find(&self, line: GridLine, n: usize) -> Option<(i32, i32)> {
        use GridPlacement as P;
        let at = |side: P, suffix: &str| match side {
            P::Line(k) if k > 0 => Some(k - 1),
            P::Line(k) => Some((n as i32 + 1).saturating_add(k)),
            P::Named { name, nth, span: false } => {
                let edge = name.with(suffix);
                let is_area = nth == 0 && self.names.iter().any(|l| l.0 == edge);
                Some(self.named(if is_area { edge } else { name }, if nth == 0 { 1 } else { nth }, n))
            }
            _ => None,
        };
        // The line a span of `side` from the line `from` ends at.
        let over = |side: P, from: i32, way: i32| match side {
            P::Named { name, nth, .. } => {
                let mut left = nth.clamp(1, MAX_TRACKS);
                let mut at = from;
                while left > 0 {
                    at += way;
                    // (E213-M2: of the implicit lines, those on the side it looks to.)
                    let outside = if way < 0 { at < 0 } else { at > n as i32 };
                    left -= i32::from(outside || at >= 0 && self.names.contains(&(name, at as usize)));
                }
                at
            }
            side => from.saturating_add(way.saturating_mul(span_of(side) as i32)),
        };
        match (at(line.start, "-start"), at(line.end, "-end")) {
            (None, None) => None,
            (Some(a), Some(b)) => Some((a.min(b), a.max(b))),
            (Some(a), None) => Some((a, over(line.end, a, 1))),
            (None, Some(b)) => Some((over(line.start, b, -1), b)),
        }
    }

    /// Resolve one axis's `GridLine` to a concrete `(start, end)` track range,
    /// `None` for an item to place. `n`: the number of explicit tracks; `fixed`
    /// (a subgrid): there are no others.
    fn resolve(&self, line: GridLine, n: usize, fixed: bool) -> Option<(usize, usize)> {
        let (s, e) = self.find(line, n)?;
        // E108-M4: far-off lines are brought in (Grid §5.4), also from below.
        let lead = self.lead as i32;
        let (s, e) = (s.saturating_add(lead), e.saturating_add(lead));
        let last = if fixed { n.max(1) as i32 } else { MAX_TRACKS + 1 };
        let s = s.clamp(0, last - 1);
        Some((s as usize, e.clamp(s + 1, last) as usize))
    }
}

/// Whether a size of the track depends on that of the container.
fn of_percent(track: &TrackSize) -> bool {
    use MinMaxSize as M;
    let is = |s: &M| matches!(s, M::Percent(_) | M::Calc { .. });
    match track {
        TrackSize::Percent(_) | TrackSize::Calc { .. } => true,
        TrackSize::MinMax(a, b) => is(a) || is(b),
        TrackSize::FitContent(v) => is(v),
        _ => false,
    }
}

/// E50-M3: the size a track counts with for the number of repetitions (Grid
/// §7.2.3.2): its definite maximum, else its definite minimum.
fn fixed_size(track: TrackSize, of: f32) -> f32 {
    use MinMaxSize as M;
    let px = |s: M| match s {
        M::Px(v) => Some(v),
        M::Percent(p) => Some(p / 100.0 * of),
        M::Calc { px, percent } => Some((px + percent / 100.0 * of).max(0.0)),
        _ => None,
    };
    match track {
        TrackSize::Px(v) => v,
        TrackSize::FitContent(v) => px(v).unwrap_or(0.0),
        TrackSize::Percent(p) => p / 100.0 * of,
        TrackSize::Calc { px, percent } => (px + percent / 100.0 * of).max(0.0),
        TrackSize::MinMax(min, max) => {
            let least = px(min).unwrap_or(0.0);
            px(max).map_or(least, |m| m.max(least))
        }
        _ => 0.0,
    }
}

/// The named areas of `grid-template-areas` as `(name, (first column, end),
/// (first row, end))`: the box around their cells.
fn named_areas(areas: &[Vec<String>]) -> Vec<(LineName, (usize, usize), (usize, usize))> {
    let mut out: Vec<(LineName, (usize, usize), (usize, usize))> = Vec::new();
    for (r, row) in areas.iter().enumerate() {
        for (c, cell) in row.iter().enumerate().filter(|(_, cell)| *cell != ".") {
            let name = LineName::new(cell);
            match out.iter_mut().find(|a| a.0 == name) {
                Some((_, cols, rows)) => {
                    *cols = (cols.0.min(c), cols.1.max(c + 1));
                    rows.1 = r + 1;
                }
                None => out.push((name, (c, c + 1), (r, r + 1))),
            }
        }
    }
    out
}

/// E141-M3: a grid with its items placed in it, the tracks not sized yet.
struct Grid<'a> {
    axes: [Axis; 2],
    gaps: [f32; 2],
    /// How many tracks, without and with the implicit ones.
    explicit: [usize; 2],
    counts: [usize; 2],
    placed: Vec<PlacedItem<'a>>,
    /// Its columns run from the right.
    rtl: bool,
    /// E213-M1: which tracks of grid lanes are taken for empty; empty: ask `placed`.
    empty: Vec<bool>,
    /// The grid axis of grid lanes, along which there are copies of an item to place.
    lanes: Option<usize>,
}

/// E220-M4: the items at the edges of a grid lose the margins that its `margin-trim` is for
/// (CSS Box 4 §4.3.3); the tracks that `auto-fit` collapses are not there.
// shortcut: not those of grid lanes, nor of the items of a subgrid at the edges of its grid;
// upgrade when one of them can trim in another engine.
fn trim_items<'a>(grid: &mut Grid<'a>, s: &ComputedStyle, children: &mut [LayoutBox], styled: &'a StyledTree) {
    children.iter_mut().for_each(|c| c.margins_off = [false; 4]);
    let on = crate::margins::trimmed_sides(s);
    if on == [false; 4] || grid.lanes.is_some() {
        return;
    }
    let edges = [0, 1].map(|i| {
        let empty = |t: &usize| grid.axes[i].fit.contains(t) && !grid.placed.iter().any(|p| (p.range(i).0..p.range(i).1).contains(t));
        let open = |t: &usize| !empty(t);
        ((0..grid.counts[i]).find(open).unwrap_or(0), (0..grid.counts[i]).rfind(open).map_or(0, |t| t + 1))
    });
    for p in &mut grid.placed {
        let [(left, right), (top, bottom)] = [0, 1].map(|i| (p.range(i).0 <= edges[i].0, p.range(i).1 >= edges[i].1));
        let (left, right) = if grid.rtl { (right, left) } else { (left, right) };
        let at = [top, right, bottom, left];
        let c = &mut children[p.idx];
        c.margins_off = [0, 1, 2, 3].map(|i| at[i] && on[i]);
        if c.margins_off != [false; 4] {
            p.style = std::rc::Rc::new(style_of(styled, c));
        }
    }
}

/// Place the `children` of a grid container styled `s`, `room` large where that
/// is known; `subs`: the tracks a subgrid has from its grid on each axis; `sizes`: what the
/// tracks of grid lanes count with for the number of repetitions (`lanes::hypothetical`).
fn place_grid<'a>(
    children: &[LayoutBox],
    s: &ComputedStyle,
    room: [Option<f32>; 2],
    limits: [Limit; 2],
    subs: [Option<&SubTracks>; 2],
    sizes: Option<&(Vec<f32>, Vec<f32>)>,
    styled: &'a StyledTree,
) -> Grid<'a> {
    // E141-M2: a percentage gap is of the content height for the rows.
    let gaps = [(&s.column_gap, 0), (&s.row_gap, 1)].map(|(gap, i)| match subs[i] {
        Some(sub) => sub.1,
        None => resolve_or_zero(gap, room[i].unwrap_or(0.0)),
    });
    let lines = sub_lines(s);
    // E213-M1: on the axis they stack on, grid lanes are one track.
    let stacked = lanes::grid_axis(s).map(|i| 1 - i);
    let subs = [0, 1].map(|i| subs[i].filter(|_| stacked != Some(i)));
    let axis = |i: usize, list, repeat, names| match (subs[i], lines[i]) {
        _ if stacked == Some(i) => Axis::new(&[TrackSize::Auto], &None, &[], 0.0, 0.0, Limit::Most(0.0), None),
        (Some(sub), Some(lines)) => Axis::subgrid(lines, names, sub),
        // Without a grid around it `subgrid` is `none`.
        (None, Some(_)) => Axis::new(&[], &None, &[], 0.0, 0.0, Limit::Most(0.0), None),
        _ => Axis::new(list, repeat, names, room[i].unwrap_or(0.0), gaps[i], limits[i], sizes),
    };
    let mut axes = [
        axis(
            0,
            &s.grid_template_columns,
            &s.grid_template_columns_autorepeat,
            &s.grid_column_names,
        ),
        axis(1, &s.grid_template_rows, &s.grid_template_rows_autorepeat, &s.grid_row_names),
    ];
    let areas = named_areas(&s.grid_template_areas);
    // (E201-M4: an area is cut to the tracks of a subgrid.)
    let most = subs.map(|s| s.map_or(usize::MAX, |s| s.0.len()));
    if stacked != Some(0) {
        axes[0].add_areas(areas.iter().map(|a| (a.0, a.1 .0.min(most[0]), a.1 .1.min(most[0]))));
    }
    if stacked != Some(1) {
        axes[1].add_areas(areas.iter().map(|a| (a.0, a.2 .0.min(most[1]), a.2 .1.min(most[1]))));
    }
    // The explicit tracks: those of the template or of `grid-template-areas`
    // (Grid §7.3), E108-M4; a subgrid has no others than its grid's.
    let cells = [s.grid_template_areas.first().map_or(0, Vec::len), s.grid_template_areas.len()];
    let explicit = [0, 1].map(|i| match subs[i] {
        _ if stacked == Some(i) => 1,
        Some(sub) => sub.0.len(),
        None => axes[i].tracks.len().max(cells[i]),
    });
    let fixed = subs.map(|s| s.is_some());
    // E201-M2: the tracks before the first line that items ask for (Grid §8.5).
    for (i, auto) in [&s.grid_auto_columns, &s.grid_auto_rows].into_iter().enumerate() {
        let start = |c: &LayoutBox| {
            let s = style_of(styled, c);
            let line = [s.grid_column, s.grid_row][i];
            is_normal_flow(&s).then(|| axes[i].find(line, explicit[i])).flatten().map_or(0, |l| l.0)
        };
        let first = children.iter().map(start).min().unwrap_or(0).max(-MAX_TRACKS);
        let lead = if fixed[i] || first > 0 || stacked == Some(i) { 0 } else { first.unsigned_abs() as usize };
        if lead > 0 {
            let axis = &mut axes[i];
            axis.tracks.splice(0..0, before_first(auto, lead));
            axis.fit = axis.fit.start + lead..axis.fit.end + lead;
            axis.lead = lead;
        }
    }
    let all = [0, 1].map(|i| explicit[i] + axes[i].lead);
    let rtl = s.starts_far();
    if let Some(i) = stacked.map(|i| 1 - i) {
        let (placed, n, empty) = place_lanes(children, styled, &axes[i], explicit[i], all[i], fixed[i], i);
        let counts = if i == 0 { [n, 1] } else { [1, n] };
        return Grid { axes, gaps, explicit, counts, placed, rtl, empty, lanes: Some(i) };
    }
    let (placed, cols) = place_items(children, styled, s, &axes, explicit, all, fixed);
    let rows = placed.iter().map(|p| p.row_end).fold(all[1], usize::max);
    Grid { axes, gaps, explicit, counts: [cols, rows], placed, rtl, empty: Vec::new(), lanes: None }
}

/// E213-M1: the items of grid lanes with the grid axis `i`, one to place at each line it can
/// start at; the number of tracks for them, and which are taken for empty.
#[allow(clippy::too_many_arguments)]
fn place_lanes<'a>(
    children: &[LayoutBox],
    styled: &'a StyledTree,
    axis: &Axis,
    explicit: usize,
    all: usize,
    fixed: bool,
    i: usize,
) -> (Vec<PlacedItem<'a>>, usize, Vec<bool>) {
    let items: Vec<_> = children.iter().enumerate().filter_map(|(idx, c)| {
        let style = lanes::item_style(style_of(styled, c), 1 - i);
        let line = [style.grid_column, style.grid_row][i];
        is_normal_flow(&style).then(|| {
            let span = axis_span(line, sub_lines_in(&style)[i]);
            (idx, axis.resolve(line, explicit, fixed), if fixed { span.min(all) } else { span }, std::rc::Rc::new(style))
        })
    }).collect();
    let ranges: Vec<_> = items.iter().map(|i| (i.1, i.2)).collect();
    let (n, empty) = lanes::tracks_for(&ranges, all, &axis.fit);
    let mut placed = Vec::new();
    for (idx, at, span, style) in items {
        let all = at.map_or_else(|| lanes::starts(span, n, &empty), |a| vec![a.0]);
        let end = |s: usize| at.map_or(s + span, |a| a.1);
        placed.extend(all.into_iter().map(|s| PlacedItem::in_lane(idx, i, (s, end(s)), style.clone())));
    }
    (placed, n, empty)
}

/// E141-M3: the axes on which a box styled `s`, an item of a grid, is a subgrid.
pub(crate) fn sub_lines(s: &ComputedStyle) -> [Option<SubgridLines>; 2] {
    match s.display {
        Display::Grid | Display::InlineGrid => [s.subgrid_columns, s.subgrid_rows],
        _ => [None, None],
    }
}

/// E208-M2: the same as the grid that such an item is in sees it: the rows of one with lines
/// across its own go along its columns.
pub(crate) fn sub_lines_in(s: &ComputedStyle) -> [Option<SubgridLines>; 2] {
    let [cols, rows] = sub_lines(s);
    if s.writing_mode.is_vertical() { [rows, cols] } else { [cols, rows] }
}

impl<'a> Grid<'a> {
    /// How many tracks of axis `i` there are to tell of: without items the one `auto`
    /// track is not there.
    fn known(&self, i: usize, tracks: &Tracks) -> usize {
        if self.placed.is_empty() && self.explicit[i] == 0 { 0 } else { tracks.count() }
    }

    /// E201-M4: where the lines of an abs box are on axis `i`, whose content box starts
    /// `before` behind the padding edge and, `mirrored` in that length, runs from its end.
    fn edges(
        &self,
        i: usize,
        t: &Tracks,
        lines: GridLine,
        mirrored: Option<f32>,
        before: f32,
    ) -> (Option<f32>, Option<f32>) {
        let at = self.axes[i].find(lines, self.explicit[i]);
        let lead = self.axes[i].lead as i32;
        let line = |n: i32| usize::try_from(n.saturating_add(lead)).ok().filter(|&n| n <= self.known(i, t));
        let is = |side| side != GridPlacement::Auto;
        let start = at.filter(|_| is(lines.start)).and_then(|(s, _)| line(s));
        // (One that is the start line too is none, Grid §8.3.1.)
        let end = at.filter(|&(s, e)| is(lines.end) && s != e).and_then(|(_, e)| line(e));
        let start = start.map(|n| if n == t.count() { t.end_of(n) } else { t.line_offset(n) });
        let end = end.map(|n| t.end_of(n));
        let at = |v: Option<f32>| v.map(|v| before + mirrored.map_or(v, |size| size - v));
        if mirrored.is_some() { (at(end), at(start)) } else { (at(start), at(end)) }
    }

    /// E201-M1: the columns and the rows as laid out.
    fn told(&self, tracks: [&Tracks; 2], subgrid: [bool; 2]) -> std::rc::Rc<[AxisTracks; 2]> {
        std::rc::Rc::new([0, 1].map(|i| {
            let axis = &self.axes[i];
            AxisTracks {
                sizes: tracks[i].sizes[..self.known(i, tracks[i])].to_vec(),
                names: axis.own.iter().map(|&(n, l)| (n, l + axis.lead)).collect(),
                subgrid: subgrid[i],
                lead: axis.lead,
                stacked: None,
            }
        }))
    }

    /// The tracks the item `p`, a subgrid on axis `i`, takes from this grid, whose
    /// tracks there have the `sizes`; the item's area is `area` wide.
    fn hand_down(&self, p: &PlacedItem, i: usize, sizes: Option<&[f32]>, area: f32) -> SubTracks {
        let (start, end) = p.range(i);
        // E108-M6: a gap of its own takes from or gives to the tracks on each
        // side of it, half each (Chrome); `normal` is this grid's.
        let across = usize::from(p.style.writing_mode.is_vertical());
        let own = [&p.style.column_gap, &p.style.row_gap][i ^ across];
        let gap = if *own == Length::Auto { self.gaps[i] } else { resolve_or_zero(own, area) };
        let half = (self.gaps[i] - gap) / 2.0;
        let mut of = sizes.map_or(vec![0.0; end - start], |s| s[start..end].to_vec());
        let last = of.len() - 1;
        for (n, w) in of.iter_mut().enumerate() {
            *w += half * (u8::from(n > 0) + u8::from(n < last)) as f32;
        }
        // What is around its content is inside of its first and last track.
        let edges = start_edges(&p.style, area, i, self.rtl);
        of[0] -= edges.0;
        of[last] -= edges.1;
        let names = self.axes[i].names.iter().map(|&(n, l)| (n, l + self.axes[i].lead));
        let names = names.filter(|l| (start..=end).contains(&l.1));
        let mut names: Vec<_> = names.map(|(n, l)| (n, l - start)).collect();
        if Axes::of(&p.style).far[i] != (i == 0 && self.rtl) {
            of.reverse();
            names.iter_mut().for_each(|l| l.1 = end - start - l.1);
        }
        (of, gap, names)
    }

    /// The subgrid `item`, at `p` in this grid, with its own items placed.
    fn place_in(
        &self,
        item: &mut LayoutBox,
        p: &PlacedItem,
        width: Option<f32>,
        styled: &'a StyledTree,
    ) -> Grid<'a> {
        crate::flex::sort_by_order(&mut item.children, styled);
        let subs = [0, 1].map(|i| sub_lines(&p.style)[i].map(|_| self.hand_down(p, i, None, 0.0)));
        let subs = [subs[0].as_ref(), subs[1].as_ref()];
        let limits = [width.map_or(Limit::Least(0.0), Limit::Most), Limit::Least(0.0)];
        place_grid(&item.children, &p.style, [width, None], limits, subs, None, styled)
    }
}

/// An item the tracks of a grid must hold: one of its own, or (E141-M3) one in a
/// subgrid of it, further down along `path`.
#[derive(Clone)]
struct Leaf<'a> {
    idx: usize,
    /// Which of `Grid::placed` it is, or is in.
    nth: usize,
    path: Vec<usize>,
    at: (usize, usize),
    /// The tracks of the item, all of them where `at` is one of an empty subgrid.
    whole: (usize, usize),
    /// What the subgrids it is in have around it.
    extra: f32,
    /// For the height of the item: the width of its area.
    width: f32,
    /// `None`: only `extra`, for a subgrid with nothing in it.
    style: Option<std::rc::Rc<Cow<'a, ComputedStyle>>>,
}

impl Leaf<'_> {
    fn child<'b>(&self, children: &'b mut [LayoutBox]) -> &'b mut LayoutBox {
        self.path.iter().fold(&mut children[self.idx], |b, &i| &mut b.children[i])
    }
}

/// What `leaves` looks for the items with.
struct Around<'a> {
    /// The way down to this grid: the item of the outermost one, then in it.
    path: Vec<usize>,
    /// Which of the `placed` of the outermost grid it is in.
    nth: usize,
    /// Its first track in the outermost grid.
    from: usize,
    /// What lies at its start, its end and its lines between them.
    edges: (f32, f32),
    inner: f32,
    /// The columns of the outermost grid run from the right.
    rtl: bool,
    styled: &'a StyledTree,
}

impl<'a> Around<'a> {
    fn nothing(rtl: bool, styled: &'a StyledTree) -> Self {
        Around { path: Vec::new(), nth: 0, from: 0, edges: (0.0, 0.0), inner: 0.0, rtl, styled }
    }
}

/// The items of `grid` on axis `i`, a subgrid's own in place of it. `tracks`
/// gives the columns of a grid in one, for the heights of its items; `cbw`: what
/// percentages are of.
fn leaves<'a>(
    grid: &Grid<'a>,
    children: &mut [LayoutBox],
    (i, cbw): (usize, f32),
    cols: Option<&Tracks>,
    around: &Around<'a>,
    size_cols: &mut dyn FnMut(&Grid<'a>, &mut LayoutBox, &ComputedStyle, f32) -> Tracks,
    out: &mut Vec<Leaf<'a>>,
) {
    let mut any = lanes::Anywhere::default();
    for (k, p) in grid.placed.iter().enumerate() {
        let nth = if around.path.is_empty() { k } else { around.nth };
        let (start, end) = match (p.range(i), grid.counts[i]) {
            ((s, e), n) if i == 0 && grid.rtl != around.rtl => (n - e, n - s),
            (range, _) => range,
        };
        let before = if start == 0 { around.edges.0 } else { around.inner };
        let after = if end == grid.counts[i] { around.edges.1 } else { around.inner };
        let at = (around.from + start, around.from + end);
        let width = cols.map_or(0.0, |t| t.span_extent(p.col_start, p.col_end));
        // shortcut: a subgrid across its grid counts as one item, not each of those in it.
        if sub_lines_in(&p.style)[i].is_none() || p.style.writing_mode.is_vertical() {
            let (idx, path) = match around.path.split_first() {
                Some((&top, down)) => (top, [down, &[p.idx]].concat()),
                None => (p.idx, Vec::new()),
            };
            let style = Some(p.style.clone());
            out.push(Leaf { idx, nth, path, at, whole: at, extra: before + after, width, style });
            continue;
        }
        // E213-M6: what is in a subgrid to place counts at each line it could be at.
        let filled = children[p.idx].children.iter().any(|c| is_normal_flow(&style_of(around.styled, c)));
        let auto = filled && grid.lanes == Some(i) && lanes::is_auto([p.style.grid_column, p.style.grid_row][i]);
        let last = grid.placed.get(k + 1).is_none_or(|q| q.idx != p.idx);
        if auto && !any.is_new(at, (before, after)) {
            if last {
                out.append(&mut any.take());
            }
            continue;
        }
        let item = &mut children[p.idx];
        let (left, right) = item_edges(&p.style, width)[0];
        let room = (width - left - right).max(0.0);
        let sub = grid.place_in(item, p, cols.map(|_| room), around.styled);
        let own = start_edges(&p.style, cbw, i, around.rtl);
        let edges = (before + own.0, after + own.1);
        let inner = around.inner + (sub.gaps[i] - grid.gaps[i]) / 2.0;
        let into = if auto { &mut any.found } else { &mut *out };
        if sub.placed.is_empty() {
            let side = |t: usize, of: usize, edge: f32| if t == of { edge } else { inner.max(0.0) };
            into.extend((at.0..at.1).map(|t| {
                let extra = side(t, at.0, edges.0) + side(t + 1, at.1, edges.1);
                Leaf { idx: 0, nth, path: Vec::new(), at: (t, t + 1), whole: at, extra, width, style: None }
            }));
            continue;
        }
        let sub_cols = cols.map(|t| match sub_lines(&p.style)[0] {
            Some(_) => {
                let (sizes, gap, _) = grid.hand_down(p, 0, Some(&t.sizes), width);
                let mut t = Tracks { sizes, offsets: Vec::new(), gap, collapsed: Vec::new() };
                t.build_offsets();
                t
            }
            None => size_cols(&sub, item, &p.style, room),
        });
        let path = [&around.path[..], &[p.idx]].concat();
        let around = Around { path, nth, from: at.0, edges, inner, ..*around };
        leaves(&sub, &mut item.children, (i, cbw), sub_cols.as_ref(), &around, size_cols, into);
        if auto && last {
            out.append(&mut any.take());
        }
    }
}

/// E202-M2: where an item goes: its area on the page, whether the first column is at the
/// right, and how far its baseline moves it down.
struct Cell {
    area: Rect,
    from_right: bool,
    shim: f32,
    /// E213-M2: in grid lanes: the axis it is stacked on, along which it has its own size, or
    /// the one it is stretched to; `area` is then the content box of the grid.
    stack: Option<(usize, Option<f32>)>,
    /// The height percentages in it are of.
    cb_height: Option<f32>,
}

/// Lay out `item`, styled `s`, of the grid styled `self_style` and place it in its cell.
#[allow(clippy::too_many_arguments)]
fn lay_out_item(
    item: &mut LayoutBox,
    s: &ComputedStyle,
    self_style: &ComputedStyle,
    cell: &Cell,
    styled: &StyledTree,
    doc: &Document,
    m: &dyn TextMeasurer,
    images: &dyn ImageSource,
    cache: &LayoutCache,
) {
    let &Cell { area: Rect { x: abs_x, y: abs_y, width: area_w, height: area_h }, from_right, shim, stack, cb_height } = cell;
    let replaced =
        item.replaced_block && !matches!(item.kind, BoxKind::FormControl | BoxKind::Embed);
    let (justify, align) = item_alignment(s, self_style, replaced);
    let own = |to: Option<f32>| if to.is_some() { AlignItems::Stretch } else { AlignItems::FlexStart };
    let (align, to_h) = if let Some((1, to)) = stack { (own(to), to) } else { (align, None) };
    // E119-M5: an item with an `aspect-ratio` is sized as a block in the
    // inline axis when `normal`: its width from a definite height (its own,
    // or one it is stretched to), else filling (Grid §6.2).
    let normal = match s.justify_self {
        AlignSelf::Auto => self_style.justify_items == AlignItems::Normal,
        j => j == AlignSelf::Normal,
    };
    let ratio_item = !replaced && !item.replaced_block && crate::block::box_ratio(s).is_some();
    let own_h = !matches!(s.height, Length::Auto);
    let stretched = justify == AlignItems::Stretch;
    let by_ratio = ratio_item && normal && stretched && (own_h || align == AlignItems::Stretch);
    let justify = if by_ratio {
        AlignItems::FlexStart
    } else {
        justify
    };
    let (justify, to_w) = if let Some((0, to)) = stack { (own(to), to) } else { (justify, None) };

    // E141-M3: a subgrid fills its area on its grid's axes.
    let sub = sub_lines_in(s).map(|l| l.is_some());
    let justify = if sub[0] { AlignItems::Stretch } else { justify };
    let align = if sub[1] { AlignItems::Stretch } else { align };
    let cb = Dimensions {
        content: Rect {
            x: abs_x,
            y: abs_y,
            width: area_w,
            height: 0.0,
        },
        ..Dimensions::default()
    };
    let mut floats = FloatContext::default();
    // E93-M2: the grid area is the item's containing block, and its height
    // is definite once the rows are sized (Grid §6.1).
    item.cb_height = cb_height;
    // E95-M4: stretching respects min / max-width / -height; a replaced
    // item aligned to start keeps its replaced used size (ratio, max-width)
    // as `layout_block` sizes it against the area. E108-M7: an item is laid
    // out at its used size, which is definite for what is in it.
    // E108-M9: one stretched on one axis keeps its ratio on the other.
    let rz = |l: &Length| resolve_or_zero(l, area_w);
    let (margins_h, margins_v) =
        (rz(&s.margin_left) + rz(&s.margin_right), rz(&s.margin_top) + rz(&s.margin_bottom));
    let (hbpm, vbpm) = item_extras(s, area_w);
    let width = if justify == AlignItems::Stretch {
        Some((to_w.unwrap_or(area_w) - hbpm).max(0.0))
    } else if item.replaced_block || !matches!(s.width, Length::Auto) || by_ratio && own_h
        || s.writing_mode.is_vertical()
    {
        None // E108-M4: its own width, not cut to the area; E202-M2: that of its lines
    } else {
        let w = item_content_widths(item, area_w, styled, doc, m, images, cache);
        Some(w.fit((area_w - hbpm).max(0.0)))
    };
    let width = width.map(|w| {
        clamp_size(w, &s.min_width, &s.max_width, area_w, s.box_sizing, hbpm - margins_h)
    });
    let height = (align == AlignItems::Stretch).then(|| {
        let h = (to_h.unwrap_or(area_h) - vbpm).max(0.0);
        clamp_size(h, &s.min_height, &s.max_height, area_h, s.box_sizing, vbpm - margins_v)
    });
    let ratio = if replaced { crate::inline::replaced_ratio(item, s, doc, images) } else { None };
    let width = match (by_ratio && !own_h, height) {
        (true, Some(h)) => {
            let (pb_h, pb_v) = (hbpm - margins_h, vbpm - margins_v);
            crate::block::ratio_width(s, h, pb_h, pb_v).or(width)
        }
        _ => width,
    };
    let (width, height) = match (width, height, ratio) {
        (None, Some(h), Some(r)) if matches!(s.width, Length::Auto) => (Some(h * r), height),
        (Some(w), None, Some(r)) if matches!(s.height, Length::Auto) => (width, Some(w / r)),
        _ => (width, height),
    };
    layout_block_sized(
        item, cb, None, width, height, styled, doc, m, images, &mut floats, cache,
    );
    // Pin margins tight (auto → 0).
    item.dimensions.margin.left = rz(&s.margin_left);
    item.dimensions.margin.right = rz(&s.margin_right);
    let (content_w, own_h) = (item.dimensions.content.width, item.dimensions.content.height);
    let content_h = height.unwrap_or(own_h + item.legend_extra());
    let content_h = crate::table::at_least_rows(item, s, content_h);
    item.dimensions.content.height = content_h;

    // E108-M7: `auto` margins take the space left in the area (Grid §10.2).
    // (E213-M2: not those along the stacking axis: what is left is known when all are placed.)
    let auto = |l: &Length| matches!(l, Length::Auto);
    let free = |i: usize, v: f32| if stack.is_some_and(|s| s.0 == i) { 0.0 } else { v };
    let share = |free: f32, start: bool, end: bool| {
        let each = free.max(0.0) / f32::from(u8::from(start) + u8::from(end)).max(1.0);
        (if start { each } else { 0.0 }, if end { each } else { 0.0 })
    };
    let (l, r) = share(free(0, area_w - content_w - hbpm), auto(&s.margin_left), auto(&s.margin_right));
    let (t, bottom) = share(free(1, area_h - content_h - vbpm), auto(&s.margin_top), auto(&s.margin_bottom));
    let margin = &mut item.dimensions.margin;
    (margin.left, margin.right) = (margin.left + l, margin.right + r);
    (margin.top, margin.bottom) = (margin.top + t, margin.bottom + bottom);
    let (hbpm, vbpm) = (hbpm + l + r, vbpm + t + bottom);

    // Position the item's margin box within the area per the two offsets.
    let off_x = axis_offset(justify, area_w, content_w + hbpm);
    let off_x = if from_right { area_w - content_w - hbpm - off_x } else { off_x };
    let off_y = axis_offset(align, area_h, content_h + vbpm);
    let off_y = if align == AlignItems::LastBaseline { off_y - shim } else { off_y + shim };
    let cur = item.dimensions.margin_box();
    let (dx, dy) = relative_offset(s, area_w, item.cb_height, from_right); // E108-M7
    translate_box(item, (abs_x + off_x) - (cur.x - dx), (abs_y + off_y) - (cur.y - dy));
}

/// Lay out a grid container's in-flow children. Returns the container's
/// content-box height (sum of row sizes + row gaps, or the explicit height).
#[allow(clippy::too_many_arguments)]
pub(crate) fn layout_grid(
    b: &mut LayoutBox,
    self_style: &ComputedStyle,
    def_h: Option<f32>,
    styled: &StyledTree,
    doc: &Document,
    m: &dyn TextMeasurer,
    images: &dyn ImageSource,
    cache: &LayoutCache,
) -> f32 {
    // E135-M2: placement and painting take the items in `order` (Grid §6.3).
    crate::flex::sort_by_order(&mut b.children, styled);
    let content_x = b.dimensions.content.x;
    let content_y = b.dimensions.content.y;
    let content_w = b.dimensions.content.width;
    // E93-M2: a percentage height resolves against the definite containing
    // block height (`cb_height`), else acts as `auto` — not against
    // `containing.content.height` (a running y cursor, or 0 in a grid area).
    // E108-M7: `def_h`: a size the container's own container has given it.
    // E119-M5: so is the height an `aspect-ratio` gives it.
    let ratio_h = || {
        let d = &b.dimensions;
        let pb_h = d.padding.left + d.padding.right + d.border.left + d.border.right;
        let pb_v = d.padding.top + d.padding.bottom + d.border.top + d.border.bottom;
        let h = crate::block::ratio_height(self_style, d.content.width, pb_h, pb_v)?;
        Some(crate::block::clamp_height(h, self_style, b.cb_height, pb_v))
    };
    let own_h = def_h.or_else(|| specified_content_height(b, self_style));
    let explicit_h = own_h.or_else(ratio_h);

    // E31-M3: a subgrid adopts the tracks its grid gave it on an axis.
    let taken = |t: &mut Option<SubTracks>| t.take().filter(|t| !t.0.is_empty());
    let subs = [taken(&mut b.subgrid_cols), taken(&mut b.subgrid_rows)];

    // --- Place items (§4). ---
    let mut children = std::mem::take(&mut b.children);
    let room = [Some(content_w), explicit_h];
    let from = [subs[0].as_ref(), subs[1].as_ref()];
    // E201-M2: `max-height` limits the rows too, `min-height` asks for them.
    let rows = match explicit_h.or_else(|| most_h(b, self_style)) {
        Some(h) => Limit::Most(h.max(least_h(b, self_style))),
        None => Limit::Least(least_h(b, self_style)),
    };
    // E213-M3: how often a track that is sized by the items fits.
    let grid_axis = lanes::grid_axis(self_style);
    let sizes = grid_axis.and_then(|i| {
        hypothetical_sizes(i, self_style, room[i], content_w, &mut children, styled, doc, m, images, cache)
    });
    let mut grid = place_grid(&children, self_style, room, [Limit::Most(content_w), rows], from, sizes.as_ref(), styled);
    if cache.trims {
        trim_items(&mut grid, self_style, &mut children, styled);
    }
    let placed = &grid.placed;
    for p in placed {
        children[p.idx].grid_cols = Some((p.col_start, p.col_end)); // E108-M4
    }
    let given = |(sizes, gap, _): SubTracks| {
        let mut t = Tracks { sizes, offsets: Vec::new(), gap, collapsed: Vec::new() };
        t.build_offsets();
        t
    };
    let [sub_cols, sub_rows] = subs;
    let is_subgrid = [sub_cols.is_some(), sub_rows.is_some()];

    // --- Size columns (§3.3). ---
    let one = |size: f32| given((vec![size], 0.0, Vec::new()));
    let cols_tracks = match sub_cols {
        _ if grid_axis == Some(1) => one(content_w),
        Some(sub) => given(sub),
        None => size_columns(
            &grid, self_style, content_w, &mut children, styled, doc, m, images, cache,
        ),
    };
    // E31-M3: if an item is a subgrid, hand it the columns it spans so its own
    // grid pass adopts them, here to measure it.
    let hand_cols = |grid: &Grid, p: &PlacedItem, item: &mut LayoutBox| {
        let area = cols_tracks.span_extent(p.col_start, p.col_end);
        let is = sub_lines_in(&p.style)[0].is_some();
        item.subgrid_cols = is.then(|| grid.hand_down(p, 0, Some(&cols_tracks.sizes), area));
    };
    placed.iter().for_each(|p| hand_cols(&grid, p, &mut children[p.idx]));

    // E202-M1: how far each item is below the start of its area for its baseline to be
    // that of the others in its first row (Grid §10.6, §12.5); E202-M3: above the end, in
    // its last row, for the last one.
    // shortcut: an item in a subgrid does not share the baselines of the rows outside.
    let mut baselines = vec![None; placed.len()];
    for (nth, p) in placed.iter().enumerate().filter(|_| grid_axis != Some(0)) {
        let Some(last) = by_baseline(&p.style, self_style) else { continue };
        let width = cols_tracks.span_extent(p.col_start, p.col_end);
        let v = measure_item_baseline(&mut children[p.idx], &p.style, last, width, styled, doc, m, images, cache);
        baselines[nth] = Some(if last { grid.counts[1] + p.row_end - 1 } else { p.row_start }).map(|row| (row, v));
    }
    let mut of_row = vec![f32::MIN; 2 * grid.counts[1]];
    baselines.iter().flatten().for_each(|&(row, v): &(usize, f32)| of_row[row] = of_row[row].max(v));
    let shims: Vec<f32> = baselines.iter().map(|b| b.map_or(0.0, |(row, v)| of_row[row] - v)).collect();

    // --- Size rows (§3.4). ---
    let mut rows_tracks = match sub_rows {
        _ if grid_axis == Some(0) => one(0.0),
        Some(sub) => given(sub),
        None => {
            let room = match explicit_h {
                Some(h) => Room::Definite(h),
                None => Room::MaxContent(least_h(b, self_style)),
            };
            size_rows(
                &grid, self_style, room, &cols_tracks, &shims, &mut children, styled, doc, m, images, cache,
            )
        }
    };

    let total_rows_h = rows_tracks.total();
    // E151-M19: rows higher than an `aspect-ratio` makes the grid make it higher.
    let grows = own_h.is_none() && self_style.min_height == Length::Auto && !scrolls(self_style);
    if grows && explicit_h.is_some_and(|h| h < total_rows_h) {
        rows_tracks.build_offsets();
    }
    // E141-M2, E201-M4: percentages of the rows and of their gap are of the height
    // that comes out without them (Grid §7.2.1, §12.1).
    let height = total_rows_h.max(least_h(b, self_style));
    let percent = !is_subgrid[1] && grid_axis != Some(0) && grid.axes[1].tracks.iter().chain(&self_style.grid_auto_rows).any(of_percent);
    if explicit_h.is_none() && (percent || !matches!(self_style.row_gap, Length::Px(_) | Length::Auto)) {
        if !is_subgrid[1] {
            grid.gaps[1] = resolve_or_zero(&self_style.row_gap, height);
        }
        rows_tracks = if percent {
            let room = Room::Definite(height);
            size_rows(&grid, self_style, room, &cols_tracks, &shims, &mut children, styled, doc, m, images, cache)
        } else {
            distributed(
                rows_tracks.sizes, rows_tracks.collapsed, grid.gaps[1], self_style.align_content, height,
            )
        };
    }

    let rtl = grid.rtl;
    if grid_axis.is_some() {
        let known = (explicit_h, most_h(b, self_style), least_h(b, self_style));
        let (tracks, stacked) = fill_lanes(
            grid, [cols_tracks, rows_tracks], &baselines, &of_row, known, b, &mut children, self_style,
            styled, doc, m, images, cache,
        );
        b.grid_tracks = Some(tracks);
        b.children = children;
        return explicit_h.unwrap_or(stacked);
    }
    // --- Lay out + position items into their areas (§5). ---
    for (nth, p) in placed.iter().enumerate() {
        let col_off = cols_tracks.line_offset(p.col_start);
        let row_off = rows_tracks.line_offset(p.row_start);
        let area_w = cols_tracks.span_extent(p.col_start, p.col_end);
        let area_h = rows_tracks.span_extent(p.row_start, p.row_end);
        // E141-M4: the first column of a grid with `direction: rtl` is at the right.
        let abs_x = content_x + if rtl { content_w - col_off - area_w } else { col_off };
        let abs_y = content_y + row_off;

        let item = &mut children[p.idx];
        let sub = sub_lines_in(&p.style).map(|l| l.is_some());
        hand_cols(&grid, p, item);
        item.subgrid_rows =
            sub[1].then(|| grid.hand_down(p, 1, Some(&rows_tracks.sizes), area_w));
        let area = Rect { x: abs_x, y: abs_y, width: area_w, height: area_h };
        let cell = Cell { area, from_right: rtl, shim: shims[nth], stack: None, cb_height: Some(area_h) };
        lay_out_item(item, &p.style, self_style, &cell, styled, doc, m, images, cache);
    }

    // E141-M4: an abs box with lines has the area between them for containing
    // block when the grid is (Grid §9), E201-M4: also one that is in an item.
    // Without a line, or with one that is not there, it is an edge of the padding box.
    if b.holds(styled).0 {
        let pad = b.dimensions.padding;
        let area = |s: &ComputedStyle| {
            let x = grid.edges(0, &cols_tracks, s.grid_column, rtl.then_some(content_w), pad.left);
            [x, grid.edges(1, &rows_tracks, s.grid_row, None, pad.top)]
        };
        areas_below(&mut children, styled, cache.frame.get(), &area);
    }
    // E214-M2
    b.gap_lines = crate::gaps::Rules::of(self_style).map_or(Vec::new(), |rules| {
        let tracks = [&cols_tracks, &rows_tracks];
        let open = [0, 1].map(|i| {
            (0..grid.known(i, tracks[i])).filter(|&t| !tracks[i].is_collapsed(t)).collect::<Vec<_>>()
        });
        let on = [0, 1].map(|i| {
            let of = |&t: &usize| (tracks[i].offsets[t], tracks[i].offsets[t] + tracks[i].sizes[t]);
            open[i].iter().map(of).collect::<Vec<_>>()
        });
        let area = |p: &PlacedItem| {
            [0, 1].map(|i| {
                let (from, to) = p.range(i);
                (open[i].partition_point(|&t| t < from), open[i].partition_point(|&t| t < to))
            })
        };
        let areas: Vec<_> = grid.placed.iter().map(area).collect();
        let size = (content_w, explicit_h.unwrap_or(total_rows_h));
        crate::gaps::in_grid(rules, [&on[0], &on[1]], &areas, crate::gaps::Room { size, far: (rtl, false) })
    });
    b.grid_tracks = Some(grid.told([&cols_tracks, &rows_tracks], is_subgrid));
    b.children = children;
    explicit_h.unwrap_or(total_rows_h)
}

/// E213-M3: `lanes::hypothetical` for the tracks of the grid lanes styled `s` on their grid
/// axis `i`, `room` long; `None` where no item has a say in how often they are repeated.
#[allow(clippy::too_many_arguments)]
fn hypothetical_sizes(
    i: usize,
    s: &ComputedStyle,
    room: Option<f32>,
    content_w: f32,
    children: &mut [LayoutBox],
    styled: &StyledTree,
    doc: &Document,
    m: &dyn TextMeasurer,
    images: &dyn ImageSource,
    cache: &LayoutCache,
) -> Option<(Vec<f32>, Vec<f32>)> {
    let (list, repeat, gap) = match i {
        0 => (&s.grid_template_columns, &s.grid_template_columns_autorepeat, &s.column_gap),
        _ => (&s.grid_template_rows, &s.grid_template_rows_autorepeat, &s.row_gap),
    };
    if !lanes::by_content(list, repeat) || sub_lines(s)[i].is_some() {
        return None;
    }
    let of = |c: &LayoutBox| lanes::item_style(style_of(styled, c), 1 - i);
    let items: Vec<(usize, Cow<ComputedStyle>)> =
        children.iter().enumerate().map(|(n, c)| (n, of(c))).filter(|(_, s)| is_normal_flow(s)).collect();
    // (An explicit placement does not count, its span does.)
    let span = |s: &ComputedStyle| match [s.grid_column, s.grid_row][i] {
        GridLine { start: GridPlacement::Line(a), end: GridPlacement::Line(b) } if a.signum() == b.signum() => {
            a.abs_diff(b).clamp(1, MAX_TRACKS as u32) as usize
        }
        line => axis_span(line, sub_lines_in(s)[i]),
    };
    let spans: Vec<usize> = items.iter().map(|(_, s)| span(s)).collect();
    let mut need = |n: usize, need: Need| {
        let (idx, s) = &items[n];
        let child = &mut children[*idx];
        if i == 1 {
            let w = lane_width(child, s, content_w, styled, doc, m, images, cache);
            return item_extras(s, content_w).1 + measure_item_height(child, w, styled, doc, m, images, cache);
        }
        let w = item_widths(child, s, content_w, Some(f32::INFINITY), styled, doc, m, images, cache);
        match need {
            Need::Minimum => w.0,
            Need::MinContent => w.1,
            Need::MaxContent => w.2,
        }
    };
    let gap = resolve_or_zero(gap, room.unwrap_or(0.0));
    Some(lanes::hypothetical(list, repeat.as_ref()?, room, gap, &spans, &mut need))
}

/// E213-M2: how wide the area is in which an item stacked along a row has its own width:
/// `room` with what is around it, but no more than its content needs.
#[allow(clippy::too_many_arguments)]
fn lane_width(
    item: &mut LayoutBox,
    s: &ComputedStyle,
    room: f32,
    styled: &StyledTree,
    doc: &Document,
    m: &dyn TextMeasurer,
    images: &dyn ImageSource,
    cache: &LayoutCache,
) -> f32 {
    if s.width != Length::Auto || item.replaced_block || s.writing_mode.is_vertical() {
        return room;
    }
    let extra = item_extras(s, room).0;
    item_content_widths(item, room, styled, doc, m, images, cache).fit((room - extra).max(0.0)) + extra
}

/// E213-M2: lay out the items of the grid lanes `b` and stack them (Grid 3 §4.4), `known`:
/// its height, the most and the least it may be. Returns its tracks and how far they reach.
#[allow(clippy::too_many_arguments)]
fn fill_lanes(
    mut grid: Grid,
    tracks: [Tracks; 2],
    baselines: &[Option<(usize, f32)>],
    of_row: &[f32],
    known: (Option<f32>, Option<f32>, f32),
    b: &LayoutBox,
    children: &mut [LayoutBox],
    self_style: &ComputedStyle,
    styled: &StyledTree,
    doc: &Document,
    m: &dyn TextMeasurer,
    images: &dyn ImageSource,
    cache: &LayoutCache,
) -> (std::rc::Rc<[AxisTracks; 2]>, f32) {
    let i = usize::from(grid.counts[0] == 1 && lanes::grid_axis(self_style) == Some(1));
    let (explicit_h, most, least) = known;
    let content = b.dimensions.content;
    let room = if i == 0 { Some(content.width) } else { explicit_h };
    let (dist, along) = match i {
        0 => (self_style.align_content, explicit_h),
        _ => (self_style.justify_content, Some(content.width)),
    };
    let tolerance = lanes::tolerance(self_style, room.unwrap_or(0.0));
    let empty = std::mem::take(&mut grid.empty);
    let mut filled = lanes::Lanes::new(&tracks[i], &empty, grid.gaps[1 - i], tolerance, self_style);

    // Lay out the item `p` on its tracks, at the start of the stacking axis.
    let lay = |grid: &Grid, p: &PlacedItem, shim: f32, to: Option<f32>, children: &mut [LayoutBox]| {
        let (start, end) = p.range(i);
        let size = tracks[i].span_extent(start, end);
        let off = tracks[i].line_offset(start);
        let area = match i {
            0 => Rect {
                x: content.x + if grid.rtl { content.width - off - size } else { off },
                y: content.y,
                width: size,
                height: explicit_h.unwrap_or(0.0),
            },
            _ => Rect { x: content.x, y: content.y + off, width: content.width, height: size },
        };
        let item = &mut children[p.idx];
        let sub = sub_lines_in(&p.style)[i].is_some();
        let handed = sub.then(|| grid.hand_down(p, i, Some(&tracks[i].sizes), area.width));
        (item.subgrid_cols, item.subgrid_rows) = if i == 0 { (handed, None) } else { (None, handed) };
        item.grid_cols = Some((p.col_start, p.col_end)); // E108-M4
        let cb_height = if i == 0 { explicit_h } else { Some(size) };
        let cell = Cell { area, from_right: grid.rtl, shim, stack: Some((1 - i, to)), cb_height };
        lay_out_item(item, &p.style, self_style, &cell, styled, doc, m, images, cache);
        let outer = item.dimensions.margin_box();
        if i == 0 { outer.height } else { outer.width }
    };

    let copies = std::mem::take(&mut grid.placed);
    let mut items: Vec<(PlacedItem, f32, lanes::Spot, f32)> = Vec::new();
    for (nth, p) in copies.iter().enumerate() {
        if nth > 0 && copies[nth - 1].idx == p.idx {
            continue; // (Another place it could have been in.)
        }
        let (start, end) = p.range(i);
        let at = (!lanes::is_auto([p.style.grid_column, p.style.grid_row][i])).then_some(start);
        let spot = filled.next(at, end - start);
        let mut p = PlacedItem::in_lane(p.idx, i, (spot.start, spot.start + end - start), p.style.clone());
        let shim = |start: usize, end: usize| baselines[nth].map_or(0.0, |(row, v)| {
            of_row[if row < grid.counts[1] { start } else { grid.counts[1] + end - 1 }] - v
        });
        let outer = lay(&grid, &p, shim(spot.start, spot.start + end - start), None, children);
        let put = filled.put(at, end - start, spot, outer);
        if put.start != spot.start {
            p = PlacedItem::in_lane(p.idx, i, (put.start, put.start + end - start), p.style.clone());
            lay(&grid, &p, shim(put.start, put.start + end - start), None, children);
        }
        let shim = shim(put.start, put.start + end - start);
        items.push((p, shim, put, outer));
    }

    // Where they go along the stacking axis, all as one (§6.3), then each in what is free
    // after it (§6.4).
    let total = filled.total();
    let along = along.unwrap_or_else(|| total.min(most.unwrap_or(f32::INFINITY)).max(least));
    let lead = content_offsets(dist, along - total, 1).0;
    let gap = grid.gaps[1 - i];
    let spans: Vec<_> = items.iter().map(|(p, _, s, outer)| (p.range(i), s.at, s.at + (outer + gap).max(0.0) - gap)).collect();
    let free = lanes::free_after(&spans, tracks[i].count(), gap, total);
    let far = (i == 1 && grid.rtl) != self_style.grid_lanes_direction.fill_reverse;
    let stretches = |s: &ComputedStyle| match i {
        0 => s.align_self.or(self_style.align_items) == AlignItems::Stretch,
        _ => s.justify_self.or(self_style.justify_items) == AlignItems::Stretch,
    };
    for ((p, shim, spot, outer), free) in items.iter().zip(free) {
        let replaced = children[p.idx].replaced_block && !matches!(children[p.idx].kind, BoxKind::FormControl | BoxKind::Embed);
        let (justify, align) = item_alignment(&p.style, self_style, replaced);
        let (side, margins) = match i {
            0 => (align, [&p.style.margin_top, &p.style.margin_bottom]),
            _ => (justify, [&p.style.margin_left, &p.style.margin_right]),
        };
        let auto = margins.map(|l| *l == Length::Auto);
        let mut outer = *outer;
        let within = match (side, auto) {
            _ if free <= 0.0 => 0.0,
            (_, [true, true]) => free / 2.0,
            (_, [true, false]) => free,
            (_, [false, true]) => 0.0,
            // (`normal` is not `stretch` here.)
            (AlignItems::Stretch, _) if stretches(&p.style) => {
                outer = lay(&grid, p, *shim, Some(outer + free), children);
                0.0
            }
            (side, _) => axis_offset(side, outer + free, outer),
        };
        let at = lead + spot.at + within;
        let at = if far { along - at - outer } else { at };
        match i {
            0 => translate_box(&mut children[p.idx], 0.0, at),
            _ => {
                let from = if grid.rtl { content.width - outer } else { 0.0 };
                translate_box(&mut children[p.idx], at - from, 0.0);
            }
        }
    }
    for (p, ..) in &items {
        children[p.idx].lanes = p.range(i);
    }
    grid.placed = items.into_iter().map(|i| i.0).collect();

    if b.holds(styled).0 {
        // On the stacking axis there are the edges of the content box alone (§4.4.1).
        let along = along.max(0.0);
        let whole = Tracks { sizes: vec![along], offsets: vec![0.0, along], gap: 0.0, collapsed: Vec::new() };
        let on = |a: usize| if a == i { &tracks[a] } else { &whole };
        let pad = b.dimensions.padding;
        let area = |s: &ComputedStyle| {
            let x = grid.edges(0, on(0), s.grid_column, grid.rtl.then_some(content.width), pad.left);
            [x, grid.edges(1, on(1), s.grid_row, None, pad.top)]
        };
        areas_below(children, styled, cache.frame.get(), &area);
    }
    let sub = [0, 1].map(|a| a == i && sub_lines(self_style)[a].is_some() && !tracks[a].sizes.is_empty());
    let mut told = grid.told([&tracks[0], &tracks[1]], sub);
    if let Some(told) = std::rc::Rc::get_mut(&mut told) {
        told[1 - i] = AxisTracks { stacked: Some(total), ..AxisTracks::default() };
    }
    let height = if i == 0 { total } else { tracks[1].total() };
    (told, height)
}

/// E108-M4: the last track an item can start in, for `grid-column: 100000000`.
const MAX_TRACKS: i32 = 1000;

/// The tracks an item placed on no line spans; E141-M3: `sub`: a subgrid there,
/// which has as many as its sets of line names ask for.
fn axis_span(line: GridLine, sub: Option<SubgridLines>) -> usize {
    if let Some(l) = sub.filter(|_| line == GridLine::AUTO) {
        return (l.sets + l.repeat.map_or(0, |r| r.1)).clamp(2, MAX_TRACKS as usize) - 1;
    }
    match (line.start, line.end) {
        (span @ GridPlacement::Span(_), _) | (_, span) => span_of(span),
    }
}

/// The tracks one side asks for (one with a name is one track).
fn span_of(side: GridPlacement) -> usize {
    match side {
        GridPlacement::Span(n) => n.clamp(1, MAX_TRACKS as u32) as usize,
        _ => 1,
    }
}

/// E108-M4: place the items (Grid §8.5) in a grid with `n_cols` and `n_rows`
/// explicit tracks; an axis that is `fixed` (of a subgrid) gets no more. Returns them with the
/// number of columns they need. With `grid-auto-flow: column` the two axes trade roles:
/// the "cross" axis below is the one an auto-placed item moves along first.
fn place_items<'a>(
    children: &[LayoutBox],
    styled: &'a StyledTree,
    self_style: &ComputedStyle,
    [columns, rows]: &[Axis; 2],
    explicit: [usize; 2],
    [n_cols, n_rows]: [usize; 2],
    fixed: [bool; 2],
) -> (Vec<PlacedItem<'a>>, usize) {
    let dense = self_style.grid_auto_flow_dense; // E50-M3
    let by_column = self_style.grid_auto_flow_column;

    struct Pending<'a> {
        idx: usize,
        style: std::rc::Rc<Cow<'a, ComputedStyle>>,
        cross: Option<(usize, usize)>,
        main: Option<(usize, usize)>,
        cross_span: usize,
        main_span: usize,
    }
    let mut pendings: Vec<Pending> = Vec::new();
    for (idx, child) in children.iter().enumerate() {
        let cstyle = style_of(styled, child);
        if !is_normal_flow(&cstyle) {
            continue; // float/abs/fixed are not grid items.
        }
        let col = columns.resolve(cstyle.grid_column, explicit[0], fixed[0]);
        let row = rows.resolve(cstyle.grid_row, explicit[1], fixed[1]);
        let sub = sub_lines_in(&cstyle);
        let span = |at: Option<(usize, usize)>, line, i: usize| {
            let most = if fixed[i] { [n_cols, n_rows][i] } else { usize::MAX };
            at.map_or_else(|| axis_span(line, sub[i]).min(most), |(s, e)| e - s)
        };
        let col_span = span(col, cstyle.grid_column, 0);
        let row_span = span(row, cstyle.grid_row, 1);
        let (cross, main, cross_span, main_span) = match by_column {
            true => (row, col, row_span, col_span),
            false => (col, row, col_span, row_span),
        };
        pendings.push(Pending { idx, style: cstyle.into(), cross, main, cross_span, main_span });
    }

    // taken[main][cross], grown as items are placed.
    let mut taken: Vec<Vec<bool>> = Vec::new();
    let free = |taken: &[Vec<bool>], main: usize, cross: usize, p: &Pending| {
        let line = |l: &Vec<bool>| l.iter().skip(cross).take(p.cross_span).all(|t| !t);
        taken.iter().skip(main).take(p.main_span).all(line)
    };
    let mut placed: Vec<PlacedItem> = Vec::new();
    let mut place = |taken: &mut Vec<Vec<bool>>, main: usize, cross: usize, p: &Pending<'a>| {
        let (main_end, cross_end) = (main + p.main_span, cross + p.cross_span);
        taken.resize(taken.len().max(main_end), Vec::new());
        for line in &mut taken[main..main_end] {
            line.resize(line.len().max(cross_end), false);
            line[cross..cross_end].fill(true);
        }
        let (main, cross) = ((main, main_end), (cross, cross_end));
        let (col, row) = if by_column { (main, cross) } else { (cross, main) };
        placed.push(PlacedItem {
            idx: p.idx,
            col_start: col.0,
            col_end: col.1,
            row_start: row.0,
            row_end: row.1,
            style: p.style.clone(),
        });
    };

    // What a subgrid has no track for goes to its last one.
    let ends = |i: usize, n: usize| if fixed[i] { n } else { usize::MAX };
    let (last_main, last_cross) = match by_column {
        true => (ends(0, n_cols), ends(1, n_rows)),
        false => (ends(1, n_rows), ends(0, n_cols)),
    };
    // Items with both positions, then those locked to a line of the main axis.
    for p in &pendings {
        if let (Some((main, _)), Some((cross, _))) = (p.main, p.cross) {
            place(&mut taken, main, cross, p);
        }
    }
    let mut after = std::collections::HashMap::new();
    for p in &pendings {
        let (Some((main, _)), None) = (p.main, p.cross) else { continue };
        let mut cross = if dense { 0 } else { *after.get(&main).unwrap_or(&0) };
        while !free(&taken, main, cross, p) {
            cross += 1;
        }
        cross = cross.min(last_cross - p.cross_span);
        place(&mut taken, main, cross, p);
        after.insert(main, cross + p.cross_span);
    }

    // The size of the cross axis, then the rest of the items in order.
    let explicit = if by_column { n_rows } else { n_cols };
    let ends = taken.iter().map(Vec::len);
    let wanted = pendings.iter().map(|p| p.cross.map_or(p.cross_span, |(_, e)| e));
    let cross_n = ends.chain(wanted).fold(explicit.max(1), usize::max);
    let (mut main, mut cross) = (0, 0);
    for p in pendings.iter().filter(|p| p.main.is_none()) {
        if dense {
            (main, cross) = (0, 0);
        }
        if let Some((at, _)) = p.cross {
            if at < cross {
                main += 1;
            }
            cross = at;
            while !free(&taken, main, cross, p) {
                main += 1;
            }
        } else {
            while cross + p.cross_span > cross_n || !free(&taken, main, cross, p) {
                cross += 1;
                if cross + p.cross_span > cross_n {
                    (main, cross) = (main + 1, 0);
                }
            }
        }
        main = main.min(last_main - p.main_span);
        place(&mut taken, main, cross, p);
    }

    let cols = placed.iter().map(|p| p.col_end).fold(n_cols.max(1), usize::max);
    (placed, cols)
}

/// E108-M4: the explicit tracks of an axis with implicit ones up to `n`, which
/// take the sizes `auto` (`grid-auto-rows` / `-columns`) in turn.
pub(crate) fn with_implicit(explicit: &[TrackSize], auto: &[TrackSize], n: usize) -> Vec<TrackSize> {
    let auto = if auto.is_empty() { &[TrackSize::Auto] } else { auto };
    let implicit = auto.iter().cycle().take(n.saturating_sub(explicit.len()));
    explicit.iter().chain(implicit).copied().collect()
}

/// E201-M2: `lead` implicit tracks before the first line, where the pattern `auto`
/// ends.
pub(crate) fn before_first(auto: &[TrackSize], lead: usize) -> Vec<TrackSize> {
    let auto = if auto.is_empty() { &[TrackSize::Auto] } else { auto };
    let n = auto.len();
    (0..lead).map(|i| auto[(n - (lead - i) % n) % n]).collect()
}

/// E108-M4: the (horizontal, vertical) margin + border + padding a track sized
/// by an item holds besides its content.
fn item_extras(s: &ComputedStyle, cbw: f32) -> (f32, f32) {
    let [h, v] = item_edges(s, cbw);
    (h.0 + h.1, v.0 + v.1)
}

/// E141-M4: what is at the start and the end of an item on axis `i` of a grid
/// whose columns run from the right with `rtl`.
pub(crate) fn start_edges(s: &ComputedStyle, cbw: f32, i: usize, rtl: bool) -> (f32, f32) {
    let (start, end) = item_edges(s, cbw)[i];
    if i == 0 && rtl { (end, start) } else { (start, end) }
}

/// The same per side: (left, right), then (top, bottom).
fn item_edges(s: &ComputedStyle, cbw: f32) -> [(f32, f32); 2] {
    let px = |l: &Length| resolve_or_zero(l, cbw);
    [
        (
            px(&s.margin_left) + px(&s.padding_left) + s.border_left_width,
            px(&s.margin_right) + px(&s.padding_right) + s.border_right_width,
        ),
        (
            px(&s.margin_top) + px(&s.padding_top) + s.border_top_width,
            px(&s.margin_bottom) + px(&s.padding_bottom) + s.border_bottom_width,
        ),
    ]
}

/// E108-M7: what the item `child` asks of its columns, as (minimum, min-content,
/// max-content) contributions (Grid §12.5). `automatic`: what its automatic
/// minimum size stops at, or `None` when it has none over these columns.
#[allow(clippy::too_many_arguments)]
fn item_widths(
    child: &mut LayoutBox,
    s: &ComputedStyle,
    cbw: f32,
    automatic: Option<f32>,
    styled: &StyledTree,
    doc: &Document,
    m: &dyn TextMeasurer,
    images: &dyn ImageSource,
    cache: &LayoutCache,
) -> (f32, f32, f32) {
    // E158-M4: nor do its margins and paddings of percentages count (CSS Sizing 3 §5.2.1).
    let extra = item_extras(s, 0.0).0;
    let pb = extra - resolve_or_zero(&s.margin_left, 0.0) - resolve_or_zero(&s.margin_right, 0.0);
    // A percentage is one of the columns being sized: `auto` / none.
    let px = |l: &Length| match l {
        Length::Px(v) => Some(content_from_specified(v.max(0.0), s.box_sizing, pb)),
        _ => None,
    };
    let content = |l: &Length| matches!(l, Length::Content(_));
    let percent = |l: &Length| !matches!(l, Length::Px(_) | Length::Auto | Length::Content(_));
    // E119-M5: an `auto` width an `aspect-ratio` gives from a length height.
    let ratio_w = || {
        let v_margins = resolve_or_zero(&s.margin_top, cbw) + resolve_or_zero(&s.margin_bottom, cbw);
        let pb_v = item_extras(s, cbw).1 - v_margins;
        let h = match &s.height {
            Length::Px(h) => content_from_specified(*h, s.box_sizing, pb_v),
            _ => return None,
        };
        let w = crate::block::ratio_width(s, h, pb, pb_v)?;
        (s.width == Length::Auto && !child.replaced_block).then_some(w)
    };
    let own = match px(&s.width).or_else(ratio_w) {
        Some(w) if !content(&s.min_width) && !content(&s.max_width) => ContentWidths { min: w, max: w },
        // E213-M3: without the percentage an image has its natural size.
        _ if child.replaced_block && child.kind != BoxKind::FormControl && percent(&s.width) => {
            let mut auto = s.clone();
            auto.width = Length::Auto;
            let w = crate::inline::replaced_size(child, &auto, cbw, doc, images).0;
            ContentWidths { min: w, max: w }
        }
        _ => item_content_widths(child, cbw, styled, doc, m, images, cache),
    };
    let keyword = |l: &Length, or: f32| match l {
        Length::Content(ContentSize::Min) => Some(own.min),
        Length::Content(ContentSize::Max) => Some(own.max),
        Length::Content(_) => Some(or),
        l => px(l),
    };
    let width = (keyword(&s.width, own.min), keyword(&s.width, own.max));
    // An image sized by a percentage can be made as narrow as needed.
    let shrinks = child.replaced_block && (percent(&s.width) || percent(&s.max_width));
    let clamp = |v: f32| {
        let v = keyword(&s.max_width, v).map_or(v, |max| v.min(max));
        keyword(&s.min_width, v).map_or(v, |min| v.max(min))
    };
    let min = if shrinks { clamp(0.0) } else { clamp(width.0.unwrap_or(own.min)) };
    let max = clamp(width.1.unwrap_or(own.max)).max(min);
    let minimum = match (width.0, keyword(&s.min_width, own.min)) {
        (Some(_), _) => min,
        (None, Some(least)) => least,
        (None, None) if !scrolls(s) => automatic.map_or(0.0, |cap| min.min((cap - extra).max(0.0))),
        (None, None) => 0.0,
    };
    (minimum + extra, min + extra, max + extra)
}

fn scrolls(s: &ComputedStyle) -> bool {
    s.overflow.scrolls()
}

/// E108-M7: for an item over the tracks `list`, the size its automatic minimum
/// is limited to (Grid §6.6), or `None` when that is 0.
pub(crate) fn automatic_minimum(list: &[TrackSize], room: f32, gap: f32) -> Option<f32> {
    use MinMaxSize as M;
    let auto_min = |t: &TrackSize| {
        matches!(t, TrackSize::Auto | TrackSize::Fr(_) | TrackSize::FitContent(_) | TrackSize::MinMax(M::Auto, _))
    };
    let flex = |t: &TrackSize| matches!(t, TrackSize::Fr(_) | TrackSize::MinMax(_, M::Fr(_)));
    if !list.iter().any(auto_min) || list.len() > 1 && list.iter().any(flex) {
        return None;
    }
    let most = |t: &TrackSize| match t {
        TrackSize::Px(v) | TrackSize::MinMax(_, M::Px(v)) => *v,
        TrackSize::Percent(p) | TrackSize::MinMax(_, M::Percent(p)) => p / 100.0 * room,
        TrackSize::Calc { .. } | TrackSize::MinMax(_, M::Calc { .. }) => fixed_size(*t, room),
        _ => f32::INFINITY,
    };
    Some(list.iter().map(most).sum::<f32>() + gap * (list.len() - 1) as f32)
}

/// E108-M7: the content height the container's `min-height` asks for.
fn least_h(b: &LayoutBox, s: &ComputedStyle) -> f32 {
    let min = match (&s.min_height, b.cb_height) {
        (Length::Percent(_), None) => return 0.0,
        (l, h) => resolve_or_zero(l, h.unwrap_or(0.0)),
    };
    let d = &b.dimensions;
    let pb = d.padding.top + d.padding.bottom + d.border.top + d.border.bottom;
    content_from_specified(min, s.box_sizing, pb)
}

/// E201-M4: give the abs boxes whose containing block is the grid that `boxes` are in
/// what `area` says.
fn areas_below(
    boxes: &mut [LayoutBox],
    styled: &StyledTree,
    frame: crate::turn::Frame,
    area: &dyn Fn(&ComputedStyle) -> AreaEdges,
) {
    for c in boxes {
        let s = style_of(styled, c);
        c.grid_area = (!is_normal_flow(&s) && [s.grid_column, s.grid_row] != [GridLine::AUTO; 2]).then(|| (area(&s), frame));
        if !c.holds(styled).0 {
            areas_below(&mut c.children, styled, frame, area);
        }
    }
}

/// The start and end of an area on each axis, from the padding edges of its grid;
/// `None`: that edge.
pub(crate) type AreaEdges = [(Option<f32>, Option<f32>); 2];

/// E201-M2: the content height the container's `max-height` allows.
fn most_h(b: &LayoutBox, s: &ComputedStyle) -> Option<f32> {
    let max = match (&s.max_height, b.cb_height) {
        (Length::Percent(_), None) => return None,
        (l, h) => resolve(l, h.unwrap_or(0.0))?,
    };
    let d = &b.dimensions;
    let pb = d.padding.top + d.padding.bottom + d.border.top + d.border.bottom;
    Some(content_from_specified(max, s.box_sizing, pb))
}

/// E202-M1: whether the item is aligned by its baseline with those in its row, `true` for
/// its last one.
// shortcut: one with a percentage height is not, since that may depend on the row; ask
// whether it does when a page aligns such items.
fn by_baseline(item: &ComputedStyle, container: &ComputedStyle) -> Option<bool> {
    let percent = matches!(item.height, Length::Percent(_) | Length::Calc { .. });
    match item_alignment(item, container, false).1 {
        _ if percent => None,
        AlignItems::Baseline => Some(false),
        AlignItems::LastBaseline => Some(true),
        _ => None,
    }
}

/// E202-M1: the first baseline of an item from the top of its margin box, or the `last`
/// one from the bottom, `width` wide.
#[allow(clippy::too_many_arguments)]
fn measure_item_baseline(
    item: &mut LayoutBox,
    style: &ComputedStyle,
    last: bool,
    width: f32,
    styled: &StyledTree,
    doc: &Document,
    m: &dyn TextMeasurer,
    images: &dyn ImageSource,
    cache: &LayoutCache,
) -> f32 {
    let key = MeasureKey::of(item, if last { MeasureKind::GridLastBaseline } else { MeasureKind::GridBaseline }, width);
    cache.measure(key, || {
        let item = &mut item.fresh();
        let cb = Dimensions { content: Rect { x: 0.0, y: 0.0, width, height: 0.0 }, ..Dimensions::default() };
        layout_block(item, cb, styled, doc, m, images, &mut FloatContext::default(), cache);
        let at = crate::inline::item_baseline(item, style, last, (1, false), doc, styled, m);
        if last { item.dimensions.margin_box().height - at } else { at }
    })
}

/// Measure an item's content height by laying it out at `width`.
#[allow(clippy::too_many_arguments)]
fn measure_item_height(
    item: &mut LayoutBox,
    width: f32,
    styled: &StyledTree,
    doc: &Document,
    m: &dyn TextMeasurer,
    images: &dyn ImageSource,
    cache: &LayoutCache,
) -> f32 {
    // E12-M1: memoize per (node, GridHeight, width); anonymous boxes bypass.
    let key = MeasureKey::of(item, MeasureKind::GridHeight, width);
    let compute = || {
        let item = &mut item.fresh();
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
        layout_block(item, cb, styled, doc, m, images, &mut floats, cache);
        item.dimensions.content.height + item.legend_extra()
    };
    cache.measure(key, compute)
}

/// Size the column tracks of `grid`, styled `self_style`, against the definite
/// container content width.
#[allow(clippy::too_many_arguments)]
fn size_columns(
    grid: &Grid,
    self_style: &ComputedStyle,
    container_w: f32,
    children: &mut [LayoutBox],
    styled: &StyledTree,
    doc: &Document,
    m: &dyn TextMeasurer,
    images: &dyn ImageSource,
    cache: &LayoutCache,
) -> Tracks {
    let (columns, gap) = (&grid.axes[0], grid.gaps[0]);
    let list = with_implicit(&columns.tracks, &self_style.grid_auto_columns, grid.counts[0]);
    let mut items = Vec::with_capacity(grid.placed.len());
    let around = Around::nothing(grid.rtl, styled);
    let mut no_cols = |_: &Grid, _: &mut LayoutBox, _: &ComputedStyle, _: f32| unreachable!();
    leaves(grid, children, (0, container_w), None, &around, &mut no_cols, &mut items);
    let spans: Vec<(usize, usize)> = items.iter().map(|l| l.at).collect();
    let mut widths: Vec<Option<(f32, f32, f32)>> = vec![None; items.len()];
    let mut need = |i: usize, need: Need| {
        let w = *widths[i].get_or_insert_with(|| {
            let l = &items[i];
            let x = l.extra;
            let Some(s) = &l.style else { return (x, x, x) };
            let auto = automatic_minimum(&list[l.at.0..l.at.1], container_w, gap);
            let child = l.child(children);
            let w = item_widths(child, s, container_w, auto, styled, doc, m, images, cache);
            (w.0 + x, w.1 + x, w.2 + x)
        });
        match need {
            Need::Minimum => w.0,
            Need::MinContent => w.1,
            Need::MaxContent => w.2,
        }
    };
    let dist = self_style.justify_content;
    let stretch = dist == JustifyContent::Normal;
    let (sizes, collapsed) =
        size_open(grid, 0, &list, Room::Definite(container_w), &spans, &mut need, stretch);
    distributed(sizes, collapsed, gap, dist, container_w)
}

/// `size_tracks` of the tracks on axis `i` but those of an `auto-fit` that no item
/// is in: these collapse, their gaps too (E50-M3). Which ones is the second value,
/// empty for none.
fn size_open(
    grid: &Grid,
    i: usize,
    list: &[TrackSize],
    room: Room,
    spans: &[(usize, usize)],
    need: &mut dyn FnMut(usize, Need) -> f32,
    stretch: bool,
) -> (Vec<f32>, Vec<bool>) {
    let (fit, gap) = (&grid.axes[i].fit, grid.gaps[i]);
    let empty = |t: usize| if !grid.empty.is_empty() { grid.empty[t] } else { fit.contains(&t) && !grid.placed.iter().any(|p| (p.range(i).0..p.range(i).1).contains(&t)) };
    let collapsed: Vec<bool> = (0..list.len()).map(empty).collect();
    if !collapsed.contains(&true) {
        return (size_tracks(list, room, gap, spans, need, stretch), Vec::new());
    }
    let open = |to: usize| collapsed[..to].iter().filter(|c| !**c).count();
    let spans: Vec<_> = spans.iter().map(|&(s, e)| (open(s), open(e))).collect();
    let tracks: Vec<_> = list.iter().zip(&collapsed).filter(|(_, c)| !**c).map(|(t, _)| *t).collect();
    let mut sizes = size_tracks(&tracks, room, gap, &spans, need, stretch).into_iter();
    let sizes = collapsed.iter().map(|c| if *c { 0.0 } else { sizes.next().unwrap_or(0.0) }).collect();
    (sizes, collapsed)
}

/// The tracks of `sizes` in a container `room` long.
fn distributed(sizes: Vec<f32>, collapsed: Vec<bool>, gap: f32, dist: JustifyContent, room: f32) -> Tracks {
    let mut t = Tracks { sizes, offsets: Vec::new(), gap, collapsed };
    let extra = room - t.total();
    t.build_offsets_distributed(dist, extra);
    t
}

/// Size the row tracks (§3.4).
#[allow(clippy::too_many_arguments)]
fn size_rows(
    grid: &Grid,
    self_style: &ComputedStyle,
    room: Room,
    cols_tracks: &Tracks,
    shims: &[f32],
    children: &mut [LayoutBox],
    styled: &StyledTree,
    doc: &Document,
    m: &dyn TextMeasurer,
    images: &dyn ImageSource,
    cache: &LayoutCache,
) -> Tracks {
    let gap = grid.gaps[1];
    let by_row = lanes::grid_axis(self_style).is_some();
    let list = &with_implicit(&grid.axes[1].tracks, &self_style.grid_auto_rows, grid.counts[1]);
    let mut items = Vec::with_capacity(grid.placed.len());
    let around = Around::nothing(grid.rtl, styled);
    let cbw = cols_tracks.span_extent(0, cols_tracks.count());
    let mut size_cols = |sub: &Grid, item: &mut LayoutBox, s: &ComputedStyle, w: f32| {
        size_columns(sub, s, w, &mut item.children, styled, doc, m, images, cache)
    };
    leaves(grid, children, (1, cbw), Some(cols_tracks), &around, &mut size_cols, &mut items);
    items.iter_mut().filter(|l| l.path.is_empty() && l.style.is_some()).for_each(|l| l.extra += shims[l.nth]);
    let spans: Vec<(usize, usize)> = items.iter().map(|l| l.at).collect();
    let mut need = |i: usize, need: Need| {
        let l = &items[i];
        let Some(s) = &l.style else { return l.extra };
        let w = l.width;
        // E213-M2: one that is stacked along the row has its own width.
        let w = if by_row && l.path.is_empty() { lane_width(l.child(children), s, w, styled, doc, m, images, cache) } else { w };
        let extra = item_extras(s, w).1 + l.extra;
        if need == Need::Minimum && !matches!(s.height, Length::Px(_) | Length::Content(_)) {
            let edges = resolve_or_zero(&s.margin_top, w) + resolve_or_zero(&s.margin_bottom, w);
            let pb = item_extras(s, w).1 - edges;
            let least = match &s.min_height {
                Length::Px(v) => Some(content_from_specified(*v, s.box_sizing, pb)),
                _ => scrolls(s).then_some(0.0),
            };
            if let Some(v) = least {
                return v + extra;
            }
        }
        extra + measure_item_height(l.child(children), w, styled, doc, m, images, cache)
    };
    let dist = self_style.align_content;
    let stretch = dist == JustifyContent::Normal;
    let (sizes, collapsed) = size_open(grid, 1, list, room, &spans, &mut need, stretch);
    let space = match room {
        Room::Definite(space) => space,
        // E151-M19: a grid with no height of its own is as high as they are.
        Room::MaxContent(least) => {
            let open = sizes.len() - collapsed.iter().filter(|c| **c).count();
            let gaps = gap * open.saturating_sub(1) as f32;
            least.max(sizes.iter().sum::<f32>() + gaps)
        }
        Room::MinContent => unreachable!("rows have a room"),
    };
    distributed(sizes, collapsed, gap, dist, space)
}

#[cfg(test)]
pub(crate) mod e93_tests {
    use crate::boxtree::{BoxKind, BoxStyleRef, LayoutBox};
    use crate::dimensions::Rect;
    use crate::measure::{NoImages, TextMeasurer};
    use starfish_css::parse_stylesheet;
    use starfish_html::parse;
    use starfish_style::style_tree;

    struct Fixed;
    impl TextMeasurer for Fixed {
        fn measure(&self, text: &str, _font: &crate::FontQuery) -> f32 {
            text.chars().count() as f32 * 10.0
        }
    }

    /// Content rect of the element `#id` laid out at 500 px.
    pub(crate) fn content(html: &str, id: &str) -> Rect {
        let doc = parse(html);
        let styled = style_tree(&doc, &[parse_stylesheet("body{margin:0}")]);
        let root = crate::layout(&doc, &styled, 500.0, &Fixed, &NoImages);
        let mut stack = vec![doc.root()];
        let node = std::iter::from_fn(|| {
            let n = stack.pop()?;
            stack.extend(doc.children(n));
            Some(n)
        })
        .find(|&n| doc.get_attribute(n, "id") == Some(id))
        .unwrap();
        fn walk(b: &LayoutBox, n: starfish_dom::NodeId) -> Option<&LayoutBox> {
            if b.style == BoxStyleRef::Node(n) && b.kind != BoxKind::LineBox {
                return Some(b);
            }
            b.children.iter().find_map(|c| walk(c, n))
        }
        walk(&root, node).unwrap().dimensions.content
    }

    /// E201: the sizes `getComputedStyle` gives of the grid `#g`, columns / rows.
    fn tracks(html: &str) -> String {
        let doc = parse(html);
        let styled = style_tree(&doc, &[parse_stylesheet("body{margin:0} #g{display:grid}")]);
        let root = crate::layout(&doc, &styled, 500.0, &Fixed, &NoImages);
        fn walk(b: &LayoutBox) -> Option<&LayoutBox> {
            if b.grid_tracks.is_some() {
                return Some(b);
            }
            b.children.iter().find_map(walk)
        }
        let t = walk(&root).unwrap().grid_tracks.clone().unwrap();
        let text = |a: &super::AxisTracks| starfish_style::serialize::used_tracks(&a.sizes, &a.names, a.subgrid);
        format!("{} / {}", text(&t[0]), text(&t[1]))
    }

    #[test]
    fn the_tracks_as_laid_out() {
        let g = |css: &str, items: &str| tracks(&format!("<div id=g style='{css}'>{items}</div>"));
        let item = "<p style='margin:0;height:7px'></p>";
        assert_eq!(g("grid-template-columns:[a] 1fr [B] 20%", item), "[a] 400px [B] 100px / 7px");
        // Collapsed tracks take their gaps with them, also between others and in rows.
        let fit = "gap:10px;grid-template-columns:repeat(auto-fit,[x] 90px [y])";
        let at = |n| format!("<p style='margin:0;grid-area:1/{n}'></p>");
        let all = "[x] 90px [y x] 0px [y x] 90px [y x] 0px [y x] 0px [y] / 0px";
        assert_eq!(g(fit, &(at(1) + &at(3))), all);
        let html = format!("<div style='display:grid;{fit}'>{}<p id=a style='grid-area:1/3'></p></div>", at(1));
        assert_eq!(content(&html, "a").x, 100.0);
        // Before the first line.
        assert_eq!(g("grid-template-columns:[a] 9px;grid-auto-columns:3px 5px", &at(-5)), "5px 3px 5px [a] 9px / 0px");
        // As many rows as `min-height` needs, as `max-height` allows.
        let rows = "grid-template-rows:repeat(auto-fill,20px);";
        assert_eq!(g(&format!("{rows}min-height:50px"), ""), "none / 20px 20px 20px");
        assert_eq!(g(&format!("{rows}max-height:50px"), ""), "none / 20px 20px");
    }

    /// E201-M4
    #[test]
    fn lines_count_for_what_is_in_an_item() {
        let html = "<div style='display:grid;position:relative;grid:20px 30px/40px 50px;padding:3px 5px'>
            <div><div id=a style='position:absolute;inset:0;grid-area:2/2'></div>
            <div style='position:relative;height:9px'><div id=b style='position:absolute;inset:0;grid-area:2/2'></div></div></div>
            <div id=c style='position:absolute;width:1px;height:1px'></div></div>";
        let at = |id| { let r = content(html, id); (r.x, r.y, r.width, r.height) };
        assert_eq!(at("a"), (45.0, 23.0, 455.0, 33.0));
        assert_eq!((at("b").0, at("b").3), (5.0, 9.0));
        assert_eq!(at("c"), (0.0, 0.0, 1.0, 1.0), "no line: the padding box");
        let html = "<div style='display:grid;position:relative;grid:9px/40px 50px'><div id=a style='position:absolute;inset:0;grid-column:3/-1'></div></div>";
        assert_eq!((content(html, "a").x, content(html, "a").width), (90.0, 410.0), "from its last line on");
        let sub = "display:grid;position:relative;grid-column:1/3;grid:auto/subgrid;grid-template-areas:\"b a a a\"";
        let html = format!("<div style='display:grid;grid:9px/repeat(4,30px)'><div style='{sub}'><div id=a style='position:absolute;inset:0;grid-column:a'></div></div></div>");
        assert_eq!((content(&html, "a").x, content(&html, "a").width), (30.0, 30.0), "cut to the subgrid");
    }

    /// E202-M3
    #[test]
    fn an_item_names_a_side_by_its_own_direction() {
        let x = |dir: &str, own: &str| content(&format!("<div style='display:grid;width:100px;direction:{dir}'><p id=a style='margin:0;width:10px;height:5px;{own}'></p></div>"), "a").x;
        assert_eq!(x("ltr", "direction:rtl;justify-self:self-start"), 90.0);
        assert_eq!(x("rtl", "direction:rtl;justify-self:self-end"), 0.0);
        assert_eq!((x("rtl", "justify-self:left"), x("rtl", "justify-self:right")), (0.0, 90.0));
        // The last baselines of a row are as far from its end.
        let html = "<div style='display:grid;grid:60px/20px 20px;align-items:last baseline'><p id=a style='margin:0 0 10px;height:5px'></p><p id=b style='margin:0;height:20px'></p></div>";
        assert_eq!((content(html, "a").y, content(html, "b").y), (45.0, 30.0));
    }

    /// E202-M2: in `vertical-rl` the first row is at the right, the columns run down.
    #[test]
    fn a_grid_follows_its_writing_mode() {
        let g = |css: &str| format!("<div id=g style='display:grid;{css};grid:30px 40px/50px 60px'><p id=a style='margin:0'></p><p id=b style='margin:0;grid-area:2/2;width:10px;height:5px'></p></div>");
        let at = |css: &str, id| { let r = content(&g(css), id); (r.x, r.y, r.width, r.height) };
        assert_eq!(at("writing-mode:vertical-lr", "a"), (0.0, 0.0, 30.0, 50.0));
        assert_eq!(at("writing-mode:vertical-lr", "b"), (30.0, 50.0, 10.0, 5.0));
        assert_eq!(at("writing-mode:vertical-rl;width:100px", "a"), (70.0, 0.0, 30.0, 50.0));
        let rl = "writing-mode:vertical-rl;width:100px;height:200px;direction:rtl;justify-content:start";
        assert_eq!(at(rl, "b"), (60.0, 200.0 - 50.0 - 5.0, 10.0, 5.0));
        // One stretched by the grid around it does not ask for that width.
        let html = "<div style='display:inline-grid' id=o><div style='display:grid;writing-mode:vertical-rl;row-gap:5px'><p style='margin:0;width:80px'></p><p style='margin:0;width:9px'></p></div></div>";
        assert_eq!(content(html, "o").width, 94.0);
        assert_eq!((at("writing-mode:vertical-lr", "g").2, at("writing-mode:vertical-lr", "g").3), (70.0, 110.0));
    }

    /// E202-M1
    #[test]
    fn items_share_the_baseline_of_their_row() {
        let g = |css: &str, items: &str| format!("<style>i{{display:block;width:10px}}</style><div style='display:grid;grid-template-columns:20px 20px 20px;{css}'>{items}</div><p id=end style='margin:0'></p>");
        let html = g("align-items:baseline", "<i id=a style='height:20px'></i><i id=b style='height:10px;margin:30px 0 10px'></i><i id=c style='height:5px;align-self:end'></i>");
        let y = |id| content(&html, id).y;
        assert_eq!((y("a"), y("b"), y("c"), y("end")), (20.0, 30.0, 45.0, 50.0));
        // An `auto` margin goes before; a row for itself has nothing to share.
        let html = g("align-items:baseline", "<i id=a style='height:20px;margin-top:auto'></i><i style='height:50px'></i><i></i><i id=b style='height:3px'></i>");
        assert_eq!((content(&html, "a").y, content(&html, "b").y), (30.0, 50.0));
    }

    /// E201-M4: percentage rows of a grid with no height are of the height it has with
    /// them `auto`; an empty grid tells no track.
    #[test]
    fn percentage_rows_without_a_height() {
        let item = "<p style='margin:0;height:40px'></p>";
        assert_eq!(tracks(&format!("<div id=g style='grid-template-rows:25% 50%'>{item}{item}</div>")), "500px / 20px 40px");
        assert_eq!(tracks("<div id=g></div>"), "none / none");
    }

    /// E201-M2: an item over several tracks has what `space-between` puts there.
    #[test]
    fn a_span_has_the_space_between_its_tracks() {
        let css = "display:grid;grid-template-columns:100px 100px 100px;justify-content:space-between";
        let html = format!("<div style='{css}'><p id=a style='grid-column:1/3'></p></div>");
        assert_eq!(content(&html, "a").width, 300.0);
    }

    /// E151-M19: columns wider than the grid stick out where they are aligned.
    #[test]
    fn columns_overflow_where_they_are_justified() {
        let x = |justify: &str| {
            let css = format!("margin-left:200px;width:10px;justify-content:{justify}");
            let grid = "display:grid;grid-template-columns:50px 50px";
            content(&format!("<div style='{grid};{css}'><p id=a></p></div>"), "a").x
        };
        let want = [155.0, 110.0, 200.0, 200.0, 200.0];
        assert_eq!(["center", "end", "start", "space-between", "safe center"].map(x), want);
        // Not above a grid that grows with its rows.
        let css = "display:grid;align-content:center";
        let html = format!("<div style='{css}'><p id=a style='margin:0;height:90px'></div>");
        assert_eq!(content(&html, "a").y, 0.0);
        let css = "display:grid;width:100px;aspect-ratio:4;align-content:center";
        let html = format!("<div style='{css}'><p id=a style='margin:0;height:90px'></div>");
        assert_eq!(content(&html, "a").y, 0.0);
    }

    /// E135-M2: auto-placed items take the cells in `order`.
    #[test]
    fn order_comes_before_placement() {
        let html = "<div style='display:grid;grid-template-columns:50px 50px'>\
                    <p id=a style='order:2'></p><p id=b></p><p id=c style='order:-1'></p></div>";
        assert_eq!(["a", "b", "c"].map(|i| content(html, i).x), [0.0, 50.0, 0.0]);
        assert!(content(html, "a").y > content(html, "c").y);
    }

    /// E108-M4: implicit tracks and `grid-auto-flow`.
    #[test]
    fn implicit_tracks() {
        let at = |grid: &str, items: &str, id: &str| {
            let r = content(&format!("<div style='display:grid;width:200px;{grid}'>{items}</div>"), id);
            (r.x, r.y, r.width, r.height)
        };
        let three = "<p id=a style='margin:0'></p><p id=b style='margin:0'></p><p id=c style='margin:0'></p>";
        let flow = "grid-auto-flow:column;grid-auto-columns:30px 50px;grid-template-rows:20px";
        assert_eq!(at(flow, three, "c"), (80.0, 0.0, 30.0, 20.0));
        let two_rows = "grid-auto-flow:column;grid-auto-columns:30px;grid-template-rows:20px 20px";
        assert_eq!(at(two_rows, three, "c"), (30.0, 0.0, 30.0, 20.0));
        assert_eq!(at("grid-auto-rows:10px 25px", three, "c"), (0.0, 35.0, 200.0, 10.0));
        // A position past the template adds columns; sparse packing moves on.
        let far = "<p style='grid-column:3;margin:0'></p><p id=b style='margin:0'></p>";
        let cols = "grid-template-columns:40px;grid-auto-columns:10px;grid-auto-rows:5px";
        assert_eq!(at(cols, far, "b"), (0.0, 5.0, 40.0, 5.0));
        assert_eq!(at(&format!("{cols};grid-auto-flow:dense"), far, "b").1, 0.0);
        let huge = "<p id=a style='grid-column:100000000;grid-row:100000000'></p>";
        at(cols, huge, "a");
        // A float around a grid is as wide as its columns.
        let float = "<div id=f style='float:left;display:grid;grid-auto-flow:column;column-gap:5px'>\
                     <p>ab</p><p>cde</p></div>";
        assert_eq!(content(float, "f").width, 55.0);
    }

    #[test]
    fn grid_area_height_is_the_items_containing_block_height() {
        // The stretched item passes the 200 px row down to its child.
        let h = |item: &str| {
            content(
                &format!(
                    "<div style='display:grid;grid-template-rows:200px'><div {item}>\
                     <div id=c style='height:50%'></div></div></div>"
                ),
                "c",
            )
            .height
        };
        assert_eq!(h(""), 100.0);
        assert_eq!(h("style='padding:10px'"), 90.0);
        // A non-stretched auto-height item is content-sized: the percentage is auto.
        assert_eq!(h("style='align-self:start'"), 0.0);
        // The item's own percentage height resolves against its area.
        let own = content(
            "<div style='display:grid;grid-template-rows:200px'>\
             <div id=c style='height:25%;align-self:start'></div></div>",
            "c",
        );
        assert_eq!(own.height, 50.0);
    }

    #[test]
    fn relative_top_percent_resolves_against_a_definite_parent() {
        let y = |parent: &str| {
            let html = format!(
                "<div id=p style='{parent}'><div id=c style='position:relative;top:10%'>x</div></div>"
            );
            content(&html, "c").y - content(&html, "p").y
        };
        assert_eq!(y("height:300px"), 30.0);
        // An auto-height parent: the percentage acts as `auto` (no offset).
        assert_eq!(y(""), 0.0);
    }
}

#[cfg(test)]
mod e95_tests {
    use super::e93_tests::content;
    use crate::boxtree::{BoxKind, BoxStyleRef, LayoutBox};
    use crate::dimensions::Rect;
    use crate::measure::{ImageSource, TextMeasurer};
    use starfish_css::parse_stylesheet;
    use starfish_html::parse;
    use starfish_style::style_tree;

    struct Fixed;
    impl TextMeasurer for Fixed {
        fn measure(&self, text: &str, _font: &crate::FontQuery) -> f32 {
            text.chars().count() as f32 * 10.0
        }
    }

    /// Every image decodes at 40×20.
    struct Img;
    impl ImageSource for Img {
        fn intrinsic_size(&self, _src: &str) -> Option<(f32, f32)> {
            Some((40.0, 20.0))
        }
    }

    /// Content rect of the image `#i` laid out at 500 px.
    fn img(html: &str) -> Rect {
        let doc = parse(html);
        let styled = style_tree(&doc, &[parse_stylesheet("body{margin:0}")]);
        let root = crate::layout(&doc, &styled, 500.0, &Fixed, &Img);
        let mut stack = vec![doc.root()];
        let node = std::iter::from_fn(|| {
            let n = stack.pop()?;
            stack.extend(doc.children(n));
            Some(n)
        })
        .find(|&n| doc.get_attribute(n, "id") == Some("i"))
        .unwrap();
        fn walk(b: &LayoutBox, n: starfish_dom::NodeId) -> Option<&LayoutBox> {
            if b.style == BoxStyleRef::Node(n) && b.kind != BoxKind::LineBox {
                return Some(b);
            }
            b.children.iter().find_map(|c| walk(c, n))
        }
        walk(&root, node).unwrap().dimensions.content
    }

    #[test]
    fn grid_image_keeps_its_aspect_ratio() {
        let grid = "display:grid;grid-template-columns:200px;grid-template-rows:200px";
        // `normal` is `start` for a replaced item: its natural size.
        let r = img(&format!("<div style='{grid}'><img id=i src=a></div>"));
        assert_eq!((r.width, r.height), (40.0, 20.0));
        let r = img(&format!(
            "<div style='{grid}'><img id=i src=a style='width:100px'></div>"
        ));
        assert_eq!((r.width, r.height), (100.0, 50.0));
        // An explicit `stretch` still fills the area.
        let r = img(&format!(
            "<div style='{grid};place-items:stretch'><img id=i src=a></div>"
        ));
        assert_eq!((r.width, r.height), (200.0, 200.0));
        // A non-replaced item with `aspect-ratio` stretches its width only.
        let html = format!("<div style='{grid}'><div id=c style='aspect-ratio:2'></div></div>");
        let r = content(&html, "c");
        assert_eq!((r.width, r.height), (200.0, 100.0));
    }

    /// E135-M5: a flex base size is the natural size, not yet the `min-width`.
    #[test]
    fn flex_image_grows_from_its_natural_size() {
        let html = "<div style='display:flex;width:240px'>\
                    <img id=i src=a style='min-width:100px;flex:1 0 auto'>\
                    <div style='flex:1 0 0px'></div></div>";
        assert_eq!(img(html).width, 140.0);
    }

    #[test]
    fn grid_stretch_respects_max_size() {
        let html = "<div style='display:grid;grid-template-columns:200px;\
                    grid-template-rows:200px'>\
                    <div id=c style='max-width:120px;max-height:50px'></div></div>";
        let r = content(html, "c");
        assert_eq!((r.width, r.height), (120.0, 50.0));
        // A definite child sees the clamped height.
        let html = "<div style='display:grid;grid-template-rows:200px'>\
                    <div style='max-height:50px'><div id=c style='height:100%'></div></div></div>";
        assert_eq!(content(html, "c").height, 50.0);
    }

    /// E108-M4: what a track holds besides the items' content, the columns of
    /// `grid-template-areas`, free space for `auto` tracks, and tracks between
    /// min- and max-content.
    #[test]
    fn auto_tracks_hold_the_items_boxes() {
        let html = "<div id=g style='display:grid;width:100px'>\
                    <p style='margin:10px 0;padding:20px;border:3px solid;height:10px'></p></div>";
        assert_eq!(content(html, "g").height, 76.0);
        let areas = |g: &str, item: &str| {
            content(
                &format!(
                    "<div style='display:grid;width:248px;grid-template-areas:\"i t a\";{g}'>\
                     <i style='grid-area:i;width:80px'></i><p id=t style='margin:0;grid-area:t'>\
                     {item}</p><b style='grid-area:a;width:50px'></b></div>"
                ),
                "t",
            )
        };
        // 248 - 80 - 10 - 50 = 108 left, 36 for each column.
        let r = areas("", "x");
        assert_eq!((r.x, r.width), (116.0, 46.0));
        let r = areas("justify-content:start", "x");
        assert_eq!((r.x, r.width), (80.0, 10.0));
        // Max-content (230) does not fit: the text gets what is left.
        let r = areas("", "aaaaaaaaaaa bbbbbbbbbbb");
        assert_eq!((r.x, r.width), (80.0, 118.0));
    }

    /// E108-M4: `height` of a `border-box` container holds its padding.
    #[test]
    fn border_box_container_height_holds_the_padding() {
        for display in ["flex;flex-direction:column", "grid;grid-template-rows:1fr"] {
            let html = format!(
                "<div style='display:{display};box-sizing:border-box;height:200px;\
                 padding-top:150px'><div id=c style='flex:1 1 0'></div></div>"
            );
            assert_eq!(content(&html, "c").height, 50.0, "{display}");
        }
    }

    /// E108-M4: `word-break: break-word` breaks between words first, and a space
    /// eaten by a wrap is back when the lines are laid out again.
    #[test]
    fn break_word_wraps_before_it_splits() {
        let html = |text: &str| {
            format!(
                "<div style='display:flex;width:60px'><p id=c style='margin:0;line-height:20px;\
                 word-break:break-word'>{text}</p></div>"
            )
        };
        let r = content(&html("ab cdefghij"), "c");
        assert_eq!((r.width, r.height), (60.0, 60.0)); // ab | cdefgh | ij
        // One pass at 0 px puts each syllable on a line; the next one needs
        // 가나 다라 (5 characters) on one line.
        let r = content(&html("\u{AC00}\u{B098} \u{B2E4}\u{B77C}"), "c");
        assert_eq!((r.width, r.height), (50.0, 20.0));
    }
}
