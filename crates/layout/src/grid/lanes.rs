//! E213: `display: grid-lanes` (CSS Grid 3): tracks on one axis, the grid axis, along
//! which the items stack on the other. The tracks are sized as those of any grid, with an
//! item to place taken for one at every line it could start at (§3.4).

use super::*;
use starfish_style::{FitTolerance, LengthPct};

/// The grid axis of the grid lanes container `s`, 0 where its lanes are columns (§2.3);
/// `None` for another box.
pub(crate) fn grid_axis(s: &ComputedStyle) -> Option<usize> {
    let columns = s.grid_template_columns.is_empty() && s.grid_template_columns_autorepeat.is_none() && s.subgrid_columns.is_none();
    let rows = s.grid_template_rows.is_empty() && s.grid_template_rows_autorepeat.is_none() && s.subgrid_rows.is_none();
    let by_rows = s.grid_lanes_direction.rows.unwrap_or(columns && !rows);
    let grid = matches!(s.display, Display::Grid | Display::InlineGrid);
    (s.grid_lanes && grid).then_some(usize::from(by_rows))
}

/// Whether an item with this `grid-column` or `grid-row` is to be placed.
pub(crate) fn is_auto(line: GridLine) -> bool {
    use GridPlacement as P;
    let at = |side| matches!(side, P::Line(_) | P::Named { span: false, .. });
    !at(line.start) && !at(line.end)
}

/// The style of an item without what it cannot have: a subgrid on the axis `i` it is
/// stacked on.
pub(super) fn item_style(s: Cow<ComputedStyle>, i: usize) -> Cow<ComputedStyle> {
    if sub_lines_in(&s)[i].is_none() {
        return s;
    }
    let mut s = s.into_owned();
    let own = i ^ usize::from(s.writing_mode.is_vertical());
    *[&mut s.subgrid_columns, &mut s.subgrid_rows][own] = None;
    Cow::Owned(s)
}

/// How many tracks lanes with `explicit` ones have for the items, each the lines it is at
/// or else how many it spans; and which of those that `fit` made are taken for empty (§3.3.1).
pub(super) fn tracks_for(
    items: &[(Option<(usize, usize)>, usize)],
    explicit: usize,
    fit: &std::ops::Range<usize>,
) -> (usize, Vec<bool>) {
    let n = items.iter().map(|(at, span)| at.map_or(*span, |a| a.1)).fold(explicit.max(1), usize::max);
    if fit.is_empty() {
        return (n, Vec::new());
    }
    let mut empty = vec![true; n];
    for (start, end) in items.iter().filter_map(|i| i.0) {
        empty[start..end].fill(false);
    }
    let spans = items.iter().filter(|i| i.0.is_none()).map(|i| i.1).sum();
    // (The first ones, as WPT has it, taken or not; the text can mean the first free ones.)
    empty.iter_mut().take(spans).for_each(|e| *e = false);
    empty.iter_mut().enumerate().for_each(|(t, e)| *e &= fit.contains(&t));
    (n, empty)
}

/// The lines an item over `span` tracks can start at: not where one of them is `empty`,
/// if there is another.
pub(super) fn starts(span: usize, n: usize, empty: &[bool]) -> Vec<usize> {
    let all = 0..=n.saturating_sub(span);
    let open: Vec<usize> = all.clone().filter(|&s| empty.is_empty() || !empty[s..s + span].contains(&true)).collect();
    if open.is_empty() { all.collect() } else { open }
}

/// What the tracks of a repetition and those around it count with for the number of times
/// it fits: `(the others, one repetition)`, where a track is as large as the items make it
/// that could be in it (§3.1.1). `spans`: of the items; `need` as for `size_tracks`.
pub(crate) fn hypothetical(
    list: &[TrackSize],
    repeat: &GridAutoRepeat,
    room: Option<f32>,
    gap: f32,
    spans: &[usize],
    need: &mut dyn FnMut(usize, Need) -> f32,
) -> (Vec<f32>, Vec<f32>) {
    let len = repeat.tracks.len();
    let most = spans.iter().copied().max().unwrap_or(1);
    let times = ((2 * len + most).saturating_sub(2) / len).clamp(1, (MAX_TRACKS as usize / len).max(1));
    let mut all = list.to_vec();
    all.splice(repeat.at..repeat.at, repeat.tracks.iter().copied().cycle().take(len * times));
    // A percentage is one of the container, as when the tracks are laid out.
    let fixed = |t: &TrackSize| if of_percent(t) && room.is_some() { TrackSize::Px(fixed_size(*t, room.unwrap_or(0.0))) } else { *t };
    let all: Vec<TrackSize> = all.iter().map(fixed).collect();
    let copies: Vec<(usize, usize)> = spans.iter().enumerate()
        .flat_map(|(i, &span)| starts(span.min(all.len()), all.len(), &[]).into_iter().map(move |s| (i, s)))
        .collect();
    let at: Vec<(usize, usize)> = copies.iter().map(|&(i, s)| (s, s + spans[i].min(all.len()))).collect();
    let sizes = size_tracks(&all, Room::MaxContent(0.0), gap, &at, &mut |i, n| need(copies[i].0, n), false);
    // One with a definite size counts with that, as it does in any grid; none is empty.
    let sizes: Vec<f32> = sizes.iter().zip(&all).map(|(v, t)| v.max(fixed_size(*t, 0.0)).max(1.0)).collect();
    let end = repeat.at + len * times;
    let each = (0..len).map(|i| (0..times).map(|t| sizes[repeat.at + t * len + i]).fold(0.0, f32::max)).collect();
    ([&sizes[..repeat.at], &sizes[end..]].concat(), each)
}

/// Whether the items have a say in how often `repeat` fits.
pub(crate) fn by_content(list: &[TrackSize], repeat: &Option<GridAutoRepeat>) -> bool {
    use MinMaxSize as M;
    let content = |s: &M| matches!(s, M::Auto | M::MinContent | M::MaxContent | M::Fr(_));
    let is = |t: &TrackSize| match t {
        TrackSize::Auto | TrackSize::MinContent | TrackSize::MaxContent | TrackSize::FitContent(_) | TrackSize::Fr(_) => true,
        TrackSize::MinMax(a, b) => content(a) && content(b),
        _ => false,
    };
    repeat.as_ref().is_some_and(|r| r.tracks.iter().chain(list).any(is))
}

/// E213-M4: the columns of the lanes `s` of no known width for its items, `(the columns one
/// is in, how many it spans, its width)`, and which of these are taken for empty.
pub(crate) fn columns_for(s: &ComputedStyle, lead: usize, items: &[(Option<(usize, usize)>, usize, f32)]) -> (Vec<TrackSize>, Vec<bool>) {
    let (list, repeat) = (&s.grid_template_columns, &s.grid_template_columns_autorepeat);
    let gap = resolve_or_zero(&s.column_gap, 0.0);
    let spans: Vec<usize> = items.iter().map(|i| i.1).collect();
    let sizes = repeat.as_ref().filter(|_| by_content(list, repeat))
        .map(|r| hypothetical(list, r, None, gap, &spans, &mut |i, _| items[i].2));
    let mut t = Cow::Borrowed(s);
    crate::block::transfer_min_max(&mut t, 0.0, None);
    let axis = Axis::new(list, repeat, &[], 0.0, gap, width_limit(&t), sizes.as_ref());
    let mut all = before_first(&s.grid_auto_columns, lead);
    all.extend(axis.tracks);
    let fit = axis.fit.start + lead..axis.fit.end + lead;
    let at: Vec<_> = items.iter().map(|i| (i.0, i.1)).collect();
    let cells = s.grid_template_areas.first().map_or(0, Vec::len) + lead;
    let (n, empty) = tracks_for(&at, all.len().max(cells), &fit);
    (with_implicit(&all, &s.grid_auto_columns, n), empty)
}

/// The lines an item of the lanes `s`, `c` styled `item`, can start at with the columns it
/// spans, `n` in all; `None`: it is in those it was laid out in.
pub(crate) fn column_places(s: &ComputedStyle, item: &ComputedStyle, n: usize, empty: &[bool]) -> Option<Vec<(usize, usize)>> {
    if grid_axis(s) != Some(0) || !is_auto(item.grid_column) {
        return None;
    }
    let span = axis_span(item.grid_column, sub_lines_in(item)[0]).min(n.max(1));
    Some(starts(span, n, empty).into_iter().map(|s| (s, s + span)).collect())
}

/// The lines something over `span` tracks can start at within one of the `places`.
pub(crate) fn starts_within(places: &[(usize, usize)], span: usize) -> Vec<usize> {
    let mut all: Vec<usize> = places.iter().flat_map(|&(s, e)| s..(e + 1).saturating_sub(span)).collect();
    all.sort_unstable();
    all.dedup();
    all
}

/// E213-M6: the items in a subgrid that is to place in grid lanes: they count at every line
/// they could be at, wherever they are in it (§3.4.1).
#[derive(Default)]
pub(super) struct Anywhere<'a> {
    places: Vec<(usize, usize)>,
    /// What was around it where it has been looked into; it is the same at most lines.
    seen: Vec<(f32, f32)>,
    pub found: Vec<Leaf<'a>>,
}

impl<'a> Anywhere<'a> {
    /// Whether what is in it is to be looked for, `at` these lines.
    pub(super) fn is_new(&mut self, at: (usize, usize), around: (f32, f32)) -> bool {
        self.places.push(at);
        let new = !self.seen.contains(&around);
        if new {
            self.seen.push(around);
        }
        new
    }

    /// All that was found, at each of the lines.
    pub(super) fn take(&mut self) -> Vec<Leaf<'a>> {
        let Anywhere { places, found, .. } = std::mem::take(self);
        let mut most: Vec<Leaf> = Vec::new();
        let mut index = std::collections::HashMap::new();
        for l in found {
            let key = (l.idx, l.path.clone(), l.style.is_some(), l.whole.1 - l.whole.0, l.at.0 - l.whole.0);
            let i = *index.entry(key).or_insert(most.len());
            match most.get_mut(i) {
                Some(m) => m.extra = m.extra.max(l.extra),
                None => most.push(l),
            }
        }
        let at = |l: Leaf<'a>| {
            let (whole, at) = (l.whole, l.at);
            starts_within(&places, whole.1 - whole.0).into_iter().map(move |s| Leaf {
                at: (s + at.0 - whole.0, s + at.1 - whole.0),
                whole: (s, s + whole.1 - whole.0),
                ..l.clone()
            })
        };
        most.into_iter().flat_map(at).collect()
    }
}

/// Where an item is: its first track, and how far along the stacking axis.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Spot {
    pub start: usize,
    pub at: f32,
}

/// §4.4: the lanes as they are filled.
pub(super) struct Lanes<'a> {
    pub tracks: &'a Tracks,
    pub empty: &'a [bool],
    /// Between items on the stacking axis.
    pub gap: f32,
    pub tolerance: f32,
    pub dense: bool,
    /// The last track comes first.
    pub reverse: bool,
    /// Per track, where the next item goes.
    ends: Vec<f32>,
    /// Per track, the spaces skipped: from the start of one to that of the item after it.
    holes: Vec<Vec<(f32, f32)>>,
    /// The line after the last item placed, counted as the tracks come.
    cursor: usize,
}

impl<'a> Lanes<'a> {
    pub(super) fn new(tracks: &'a Tracks, empty: &'a [bool], gap: f32, tolerance: f32, s: &ComputedStyle) -> Self {
        let n = tracks.count();
        let dense = s.grid_lanes_dense || s.grid_auto_flow_dense;
        Lanes {
            tracks, empty, gap, tolerance, dense, reverse: s.grid_lanes_direction.track_reverse,
            ends: vec![0.0; n], holes: vec![Vec::new(); n], cursor: 0,
        }
    }

    /// The lines an item can start at, as the tracks come.
    fn lines(&self, at: Option<usize>, span: usize) -> Vec<usize> {
        let mut lines = at.map_or_else(|| starts(span, self.ends.len(), self.empty), |at| vec![at]);
        if self.reverse {
            lines.reverse();
        }
        lines
    }

    /// The number of `start` for an item over `span` tracks as they come.
    fn nth(&self, start: usize, span: usize) -> usize {
        if self.reverse { self.ends.len() - span - start } else { start }
    }

    /// Where the next item goes if nothing is skipped.
    pub(super) fn next(&self, at: Option<usize>, span: usize) -> Spot {
        let lines = self.lines(at, span);
        let end = |s: usize| self.ends[s..s + span].iter().copied().fold(0.0, f32::max);
        let least = lines.iter().map(|&s| end(s)).fold(f32::INFINITY, f32::min);
        let mut tied = lines.iter().copied().filter(|&s| end(s) <= least + self.tolerance + 0.001);
        let after = tied.clone().find(|&s| self.nth(s, span) >= self.cursor);
        let start = after.or_else(|| tied.next()).unwrap_or(0);
        Spot { start, at: end(start) }
    }

    /// Put an item that is `outer` long at `spot`, or, when dense, in a space before it.
    pub(super) fn put(&mut self, at: Option<usize>, span: usize, spot: Spot, outer: f32) -> Spot {
        let outer = (outer + self.gap).max(0.0);
        let hole = if self.dense { self.hole(at, span, spot, outer) } else { None };
        if hole.is_none() {
            self.cursor = self.nth(spot.start, span) + span;
        }
        let spot = hole.unwrap_or(spot);
        for t in spot.start..spot.start + span {
            let (from, to) = (spot.at, spot.at + outer);
            if self.ends[t] <= from {
                self.holes[t].push((self.ends[t], from));
                self.ends[t] = to;
                continue;
            }
            if let Some(i) = self.holes[t].iter().position(|h| h.0 <= from && to <= h.1 + 0.01) {
                let hole = self.holes[t].remove(i);
                self.holes[t].extend([(hole.0, from), (to, hole.1)]);
            }
        }
        for t in spot.start..spot.start + span {
            self.holes[t].retain(|h| h.1 - h.0 > 0.01);
        }
        spot
    }

    /// The first space before `spot` that is `outer` long, in tracks as wide (§4.3).
    fn hole(&self, at: Option<usize>, span: usize, spot: Spot, outer: f32) -> Option<Spot> {
        let wide = |s: usize| self.tracks.span_extent(s, s + span);
        let fits = |t: usize, y: f32| {
            y >= self.ends[t] || self.holes[t].iter().any(|h| h.0 <= y && y + outer <= h.1 + 0.01)
        };
        let first = |s: usize| {
            let tracks = s..s + span;
            let froms = tracks.clone().flat_map(|t| self.holes[t].iter().map(|h| h.0).chain([self.ends[t]]));
            let y = froms.filter(|&y| y < spot.at && tracks.clone().all(|t| fits(t, y))).reduce(f32::min)?;
            Some(Spot { start: s, at: y })
        };
        let same = |s: &usize| (wide(*s) - wide(spot.start)).abs() < 0.01;
        let all: Vec<Spot> = self.lines(at, span).into_iter().filter(same).filter_map(first).collect();
        let least = all.iter().map(|s| s.at).reduce(f32::min)?;
        all.into_iter().find(|s| s.at <= least + self.tolerance)
    }

    /// How far the items reach.
    pub(super) fn total(&self) -> f32 {
        (self.ends.iter().copied().fold(0.0, f32::max) - self.gap).max(0.0)
    }
}

/// The tie threshold of `s`, whose grid axis is `room` long.
pub(super) fn tolerance(s: &ComputedStyle, room: f32) -> f32 {
    match &s.fit_tolerance {
        FitTolerance::Normal => s.font_size,
        FitTolerance::Infinite => f32::INFINITY,
        FitTolerance::Within(LengthPct::Px(v)) => *v,
        FitTolerance::Within(l) => l.resolve(room).max(0.0),
    }
}

/// §6.4: how much is free after each item, `(tracks, from, to)` on the stacking axis,
/// up to the next one in its tracks or to the end, `total`.
pub(super) fn free_after(items: &[((usize, usize), f32, f32)], n: usize, gap: f32, total: f32) -> Vec<f32> {
    let mut lanes: Vec<Vec<usize>> = vec![Vec::new(); n];
    for (i, item) in items.iter().enumerate() {
        (item.0 .0..item.0 .1).for_each(|t| lanes[t].push(i));
    }
    let mut free: Vec<f32> = items.iter().map(|i| total - i.2).collect();
    for lane in &mut lanes {
        lane.sort_by(|&a, &b| items[a].1.total_cmp(&items[b].1));
        for w in lane.windows(2) {
            free[w[0]] = free[w[0]].min(items[w[1]].1 - gap - items[w[0]].2);
        }
    }
    free.iter().map(|f| f.max(0.0)).collect()
}

#[cfg(test)]
mod tests {
    use super::super::e93_tests::content;

    /// Where `id` is among `<i>`s that are 10 px high if they do not say so.
    fn at(css: &str, items: &str, id: &str) -> (f32, f32, f32, f32) {
        let items = items.replace("<i style='", "<i STYLE='height:10px;").replace("<i id=a style='", "<i id=a STYLE='height:10px;");
        let items = items.replace("<i id=b style='", "<i id=b STYLE='height:10px;").replace("<i>", "<i style='height:10px'>");
        let items = ["a", "b", "c"].iter().fold(items, |all, n| all.replace(&format!("<i id={n}>"), &format!("<i id={n} style='height:10px'>")));
        let r = content(&format!("<div id=g style='display:grid-lanes;fit-tolerance:0;{css}'>{items}</div>"), id);
        (r.x, r.y, r.width, r.height)
    }

    /// Each item goes to the least filled lane; `dense` fills what a wide one skipped.
    #[test]
    fn items_go_to_the_shortest_lane() {
        let cols = "grid-template-columns:20px 20px 20px;gap:5px;";
        let items = "<i style='height:30px'></i><i style='height:20px'></i><i></i><i id=a></i><i id=b style='grid-column:span 2'></i><i id=c></i>";
        assert_eq!(at(cols, items, "a"), (50.0, 15.0, 20.0, 10.0));
        assert_eq!(at(cols, items, "b"), (25.0, 30.0, 45.0, 10.0));
        assert_eq!(at(cols, items, "c"), (0.0, 35.0, 20.0, 10.0));
        assert_eq!(at(cols, items, "g").3, 45.0);
        // Within the tolerance they go on in order.
        assert_eq!(at(&format!("{cols}fit-tolerance:infinite"), items, "a").0, 0.0);
        let gap = "<i id=a style='height:30px'></i><i style='grid-column:2'></i><i style='grid-column:1/3'></i><i id=b style='height:15px'></i>";
        assert_eq!(at(&format!("{cols}grid-lanes-pack:dense"), gap, "b"), (50.0, 0.0, 20.0, 15.0));
        assert_eq!(at("grid-template-columns:20px 20px;gap:5px;grid-lanes-pack:dense", gap, "b"), (25.0, 15.0, 20.0, 15.0));
    }

    /// Lanes that are rows, and both ways to turn them.
    #[test]
    fn lanes_along_rows() {
        let rows = "width:100px;grid-template-rows:20px 20px;";
        let items = "<i id=a style='width:30px'></i><i id=b style='width:10px'></i><i id=c>ab</i>";
        assert_eq!(["a", "b", "c"].map(|i| at(rows, items, i).0), [0.0, 0.0, 10.0]);
        assert_eq!(at(rows, items, "c").1, 20.0);
        let turned = format!("{rows}grid-lanes-direction:row fill-reverse track-reverse");
        assert_eq!(["a", "b"].map(|i| (at(&turned, items, i).0, at(&turned, items, i).1)), [(70.0, 20.0), (90.0, 0.0)]);
        assert_eq!(at(&format!("{rows}display:inline-grid-lanes;width:auto"), items, "g").2, 30.0);
    }

    /// An item to place counts for every track; so does how often one of them fits.
    #[test]
    fn tracks_are_sized_by_every_item() {
        let cols = "grid-template-columns:auto auto;justify-content:start;";
        assert_eq!(at(cols, "<i>ab</i><i id=a style='width:50px'></i>", "a").0, 50.0);
        let many = "width:100px;grid-template-columns:repeat(auto-fill,auto);justify-content:start";
        assert_eq!(at(many, "<i>ab</i><i style='width:30px'></i><i id=a>a</i><i id=b>a</i>", "a").0, 60.0);
        assert_eq!(at(many, "<i>ab</i><i style='width:30px'></i><i id=a>a</i><i id=b>a</i>", "b").0, 0.0);
    }

    /// The last item of a lane has what is free after it.
    #[test]
    fn items_are_aligned_in_what_is_free_after_them() {
        let items = "<i style='height:50px'></i><i id=a></i>";
        let y = |css: &str| at(&format!("grid-template-columns:20px 20px;{css}"), items, "a").1;
        assert_eq!((y(""), y("align-items:end"), y("align-items:center")), (0.0, 40.0, 20.0));
        assert_eq!(y("height:80px;align-content:end"), 30.0);
    }

    /// What is in a subgrid to place counts in each track it could be in, with the edges
    /// of the subgrid there.
    #[test]
    fn items_of_a_subgrid_count_in_every_track() {
        let sub = "<i id=a STYLE='display:grid;grid-template-columns:subgrid;grid-column:span 2;padding-left:5px'><b style='width:20px'></b></i>";
        let items = format!("{sub}<i id=b style='grid-column:3'></i>");
        let css = "display:inline-grid-lanes;grid-template-columns:auto auto auto";
        assert_eq!((at(css, &items, "a").2, at(css, &items, "b").0, at(css, &items, "g").2), (45.0, 50.0, 75.0));
    }

    /// The first baseline is the highest of the first items with one in each column.
    #[test]
    fn baselines_are_those_of_the_ends_of_the_lanes() {
        let y = |css: &str| {
            let g = "display:inline-grid-lanes;grid-template-columns:20px 20px;fit-tolerance:0";
            let items = "<b style='height:30px'></b><b style='padding-top:10px'>a</b><b>b</b>";
            let r = content(&format!("<p style='display:flex;align-items:{css}'><b id=t>x</b><b style='{g}'>{items}</b></p>"), "t");
            r.y
        };
        assert_eq!(y("baseline") - y("start"), 10.0);
        assert!(y("last baseline") > y("baseline"));
    }
}
