//! E108-M7: the grid track sizing algorithm (CSS Grid §12.3–§12.8), the same
//! for columns and rows.

use starfish_style::{MinMaxSize, TrackSize};

/// The space an axis has for its tracks.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Room {
    Definite(f32),
    /// As much as the items want, at least this much for the flexible tracks
    /// (`min-height`).
    MaxContent(f32),
    /// As little as the items can do with.
    MinContent,
}

/// What an item asks for (its outer size).
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Need {
    Minimum,
    MinContent,
    MaxContent,
}

struct Track {
    min: MinMaxSize,
    max: MinMaxSize,
    /// The limit of `fit-content()`.
    cap: Option<f32>,
    base: f32,
    limit: f32,
    /// Its limit was found from the items in this round.
    growable: bool,
}

impl Track {
    fn new(size: TrackSize, percent_of: Option<f32>) -> Track {
        use MinMaxSize as M;
        let (min, max, cap) = match size {
            TrackSize::Px(v) => (M::Px(v), M::Px(v), None),
            TrackSize::Percent(p) => (M::Percent(p), M::Percent(p), None),
            TrackSize::Calc { px, percent } => (M::Calc { px, percent }, M::Calc { px, percent }, None),
            TrackSize::Fr(f) => (M::Auto, M::Fr(f), None),
            TrackSize::Auto => (M::Auto, M::Auto, None),
            TrackSize::MinMax(min, max) => (min, max, None),
            TrackSize::MinContent => (M::MinContent, M::MinContent, None),
            TrackSize::MaxContent => (M::MaxContent, M::MaxContent, None),
            TrackSize::FitContent(v) => (M::Auto, M::MaxContent, Some(v)),
        };
        // A percentage of a size not known yet is `auto`.
        let known = |s| match (s, percent_of) {
            (M::Percent(p), Some(of)) => M::Px(p / 100.0 * of),
            (M::Calc { px, percent }, Some(of)) => M::Px((px + percent / 100.0 * of).max(0.0)),
            (M::Percent(_) | M::Calc { .. }, None) => M::Auto,
            _ => s,
        };
        let (min, max) = (known(min), known(max));
        // (E151-M4: a percentage of a size not known yet is no limit.)
        let cap = cap.map(known).and_then(|c| if let M::Px(v) = c { Some(v) } else { None });
        let min = if matches!(min, M::Fr(_)) { M::Auto } else { min };
        let base = if let M::Px(v) = min { v.max(0.0) } else { 0.0 };
        let limit = if let M::Px(v) = max { v.max(base) } else { f32::INFINITY };
        Track { min, max, cap, base, limit, growable: false }
    }

    fn flex(&self) -> Option<f32> {
        match self.max {
            MinMaxSize::Fr(f) => Some(f.max(0.0)),
            _ => None,
        }
    }

    fn min_is(&self, kinds: &[MinMaxSize]) -> bool {
        kinds.contains(&self.min)
    }

    fn max_is(&self, kinds: &[MinMaxSize]) -> bool {
        kinds.contains(&self.max)
    }
}

/// The used sizes of the tracks `list` with `gap` between them, which hold
/// `items` (the tracks `start..end` of each); `need(i, …)` is what item `i`
/// asks for. `stretch`: leftover space goes to the `auto` tracks.
pub(crate) fn size_tracks(
    list: &[TrackSize],
    room: Room,
    gap: f32,
    items: &[(usize, usize)],
    need: &mut dyn FnMut(usize, Need) -> f32,
    stretch: bool,
) -> Vec<f32> {
    // E213-M6: those in the same tracks count as one, with the most that any needs (Grid 3
    // §3.4.2): in grid lanes an item is in every track.
    let mut same = std::collections::BTreeMap::<(usize, usize), Vec<usize>>::new();
    items.iter().enumerate().for_each(|(i, &at)| same.entry(at).or_default().push(i));
    let (items, same): (Vec<_>, Vec<_>) = same.into_iter().unzip();
    let items = &items[..];
    let mut known = vec![[None; 3]; items.len()];
    let need = &mut |i: usize, n: Need| -> f32 {
        let most = || same[i].iter().map(|&i| need(i, n)).reduce(f32::max).unwrap_or(0.0);
        *known[i][n as usize].get_or_insert_with(most)
    };
    let definite = if let Room::Definite(v) = room { Some(v) } else { None };
    let mut tracks: Vec<Track> = list.iter().map(|&t| Track::new(t, definite)).collect();

    // §12.5: the items in one track first, then those over two, …; those over
    // a flexible track last.
    let flexes = |tracks: &[Track], (a, b): (usize, usize)| tracks[a..b].iter().any(|t| t.flex().is_some());
    let mut spans: Vec<usize> = items.iter().map(|i| i.1 - i.0).collect();
    spans.sort_unstable();
    spans.dedup();
    for span in spans.into_iter().map(Some).chain([None]) {
        let group: Vec<usize> = (0..items.len())
            .filter(|&i| match span {
                Some(n) => items[i].1 - items[i].0 == n && !flexes(&tracks, items[i]),
                None => flexes(&tracks, items[i]),
            })
            .collect();
        if !group.is_empty() {
            fit_items(&mut tracks, gap, items, &group, need, span.is_none());
        }
    }
    for t in &mut tracks {
        if t.limit == f32::INFINITY {
            t.limit = t.base;
        }
    }

    let gaps = gap * tracks.len().saturating_sub(1) as f32;
    let total = |tracks: &[Track]| tracks.iter().map(|t| t.base).sum::<f32>() + gaps;
    // §12.6 Maximize.
    match room {
        Room::Definite(space) => {
            let mut free = space - total(&tracks);
            loop {
                let open: Vec<usize> =
                    (0..tracks.len()).filter(|&i| tracks[i].limit > tracks[i].base).collect();
                if free <= 0.001 || open.is_empty() {
                    break;
                }
                let share = free / open.len() as f32;
                for i in open {
                    let t = &mut tracks[i];
                    let d = share.min(t.limit - t.base);
                    // Sums of fractions must not leave a track just below its limit.
                    t.base = if d < share { t.limit } else { t.base + d };
                    free -= d;
                }
            }
        }
        Room::MaxContent(_) => tracks.iter_mut().for_each(|t| t.base = t.limit),
        Room::MinContent => {}
    }

    // §12.7 Expand flexible tracks.
    if tracks.iter().any(|t| t.flex().is_some()) {
        let fr = match room {
            Room::Definite(space) => fraction(&tracks, space, gap),
            Room::MinContent => 0.0,
            Room::MaxContent(at_least) => {
                let own = tracks.iter().filter_map(|t| Some(t.base / t.flex()?.max(1.0)));
                let mut fr = own.fold(0.0, f32::max);
                for (i, &(a, b)) in items.iter().enumerate() {
                    if flexes(&tracks, (a, b)) {
                        fr = fr.max(fraction(&tracks[a..b], need(i, Need::MaxContent), gap));
                    }
                }
                let sizes = tracks.iter().map(|t| t.base.max(fr * t.flex().unwrap_or(0.0)));
                if sizes.sum::<f32>() + gaps < at_least {
                    fr = fraction(&tracks, at_least, gap);
                }
                fr
            }
        };
        for t in &mut tracks {
            t.base = t.base.max(fr * t.flex().unwrap_or(0.0));
        }
    }

    // §12.8 Stretch `auto` tracks.
    let autos = tracks.iter().filter(|t| t.max == MinMaxSize::Auto).count();
    let space = match room {
        Room::Definite(v) | Room::MaxContent(v) => v,
        Room::MinContent => 0.0,
    };
    let free = space - total(&tracks);
    if stretch && autos > 0 && free > 0.0 {
        for t in tracks.iter_mut().filter(|t| t.max == MinMaxSize::Auto) {
            t.base += free / autos as f32;
        }
    }
    tracks.into_iter().map(|t| t.base).collect()
}

/// §12.5 for the items `group`, which span as many tracks as each other, or
/// all a flexible one.
fn fit_items(
    tracks: &mut [Track],
    gap: f32,
    items: &[(usize, usize)],
    group: &[usize],
    need: &mut dyn FnMut(usize, Need) -> f32,
    flexible: bool,
) {
    use MinMaxSize as M;
    let grows = |t: &Track| !flexible || t.flex().is_some();
    let content = [M::Auto, M::MinContent, M::MaxContent];
    let rounds: [(Need, &[M]); 3] = [
        (Need::Minimum, &content),
        (Need::MinContent, &content[1..]),
        (Need::MaxContent, &content[2..]),
    ];
    for (kind, mins) in rounds {
        if !tracks.iter().any(|t| t.min_is(mins)) {
            continue;
        }
        let mut planned = vec![0.0f32; tracks.len()];
        for &i in group {
            let (a, b) = items[i];
            let to: Vec<usize> =
                (a..b).filter(|&n| tracks[n].min_is(mins) && grows(&tracks[n])).collect();
            if to.is_empty() {
                continue;
            }
            let used = tracks[a..b].iter().map(|t| t.base).sum::<f32>() + gap * (b - a - 1) as f32;
            let mut space = need(i, kind) - used;
            let mut grown = vec![0.0f32; tracks.len()];
            // Up to the limits of the tracks, then past those of the ones whose
            // maximum is the content.
            let mut open = to.clone();
            while space > 0.001 && !open.is_empty() && !flexible {
                let share = space / open.len() as f32;
                open.retain(|&n| {
                    let left = tracks[n].limit - tracks[n].base - grown[n];
                    let d = share.min(left);
                    grown[n] += d;
                    space -= d;
                    left > share
                });
            }
            if space > 0.001 {
                let maxes: &[M] = if kind == Need::MaxContent { &[M::Auto, M::MaxContent] } else { &content };
                let mut over: Vec<usize> = to.iter().copied().filter(|&n| tracks[n].max_is(maxes)).collect();
                if over.is_empty() {
                    over = to;
                }
                let sum: f32 = over.iter().filter_map(|&n| tracks[n].flex()).sum();
                for &n in &over {
                    grown[n] += match tracks[n].flex() {
                        Some(f) if sum > 0.0 => space * f / sum,
                        _ => space / over.len() as f32,
                    };
                }
            }
            planned.iter_mut().zip(grown).for_each(|(p, g)| *p = p.max(g));
        }
        for (t, p) in tracks.iter_mut().zip(planned) {
            t.base += p;
            t.limit = t.limit.max(t.base);
        }
    }
    if flexible {
        return;
    }
    tracks.iter_mut().for_each(|t| t.growable = false);
    let rounds: [(Need, &[M]); 2] =
        [(Need::MinContent, &content), (Need::MaxContent, &[M::Auto, M::MaxContent])];
    for (kind, maxes) in rounds {
        let mut planned = vec![None::<f32>; tracks.len()];
        for &i in group {
            let (a, b) = items[i];
            let to: Vec<usize> = (a..b).filter(|&n| tracks[n].max_is(maxes)).collect();
            if to.is_empty() {
                continue;
            }
            let size = |t: &Track| if t.limit.is_finite() { t.limit } else { t.base };
            let used = tracks[a..b].iter().map(size).sum::<f32>() + gap * (b - a - 1) as f32;
            let mut space = (need(i, kind) - used).max(0.0);
            let free = |n: &usize| tracks[*n].limit == f32::INFINITY || tracks[*n].growable;
            let mut over: Vec<usize> = to.iter().copied().filter(free).collect();
            if over.is_empty() {
                over = to;
            }
            let mut left = over.len() as f32;
            for &n in &over {
                let t = &tracks[n];
                // `fit-content()` stops at its limit.
                let most = match t.cap {
                    Some(cap) => (cap.max(t.base) - size(t)).max(0.0),
                    None => f32::INFINITY,
                };
                let d = (space / left).min(most);
                space -= d;
                left -= 1.0;
                planned[n] = Some(planned[n].unwrap_or(0.0).max(d));
            }
        }
        for (t, p) in tracks.iter_mut().zip(planned) {
            if let Some(p) = p {
                t.growable = t.limit == f32::INFINITY && kind == Need::MinContent;
                t.limit = if t.limit.is_finite() { t.limit + p } else { t.base + p };
            }
        }
    }
}

/// §12.7.1: the size of an `fr` with which `tracks` fill `space`.
fn fraction(tracks: &[Track], space: f32, gap: f32) -> f32 {
    let gaps = gap * tracks.len().saturating_sub(1) as f32;
    let mut fixed: Vec<bool> = tracks.iter().map(|t| t.flex().is_none()).collect();
    loop {
        let taken: f32 = tracks.iter().zip(&fixed).filter(|t| *t.1).map(|t| t.0.base).sum();
        let sum: f32 = tracks.iter().zip(&fixed).filter(|t| !t.1).filter_map(|t| t.0.flex()).sum();
        let fr = ((space - taken - gaps) / sum.max(1.0)).max(0.0);
        let mut again = false;
        for (t, fixed) in tracks.iter().zip(&mut fixed) {
            if !*fixed && fr * t.flex().unwrap_or(0.0) < t.base {
                (*fixed, again) = (true, true);
            }
        }
        if !again {
            return fr;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use MinMaxSize as M;
    use TrackSize as T;

    /// `items`: (start, end, min-content, max-content).
    fn sizes(list: &[T], room: Room, items: &[(usize, usize, f32, f32)]) -> Vec<f32> {
        let spans: Vec<_> = items.iter().map(|i| (i.0, i.1)).collect();
        let mut need = |i: usize, n| if n == Need::MaxContent { items[i].3 } else { items[i].2 };
        size_tracks(list, room, 10.0, &spans, &mut need, true)
    }

    #[test]
    fn flexible_tracks_hold_their_items() {
        let two = [T::Fr(1.0), T::Fr(1.0)];
        assert_eq!(sizes(&two, Room::Definite(210.0), &[]), [100.0, 100.0]);
        // `1fr` is `minmax(auto, 1fr)`.
        let wide = [(0, 1, 150.0, 400.0)];
        assert_eq!(sizes(&two, Room::Definite(210.0), &wide), [150.0, 50.0]);
        let zero = [T::MinMax(M::Px(0.0), M::Fr(1.0)), T::Fr(1.0)];
        assert_eq!(sizes(&zero, Room::Definite(210.0), &wide), [100.0, 100.0]);
        // Of no given size: an `fr` is what the neediest track asks for.
        assert_eq!(sizes(&[T::Fr(1.0), T::Fr(2.0)], Room::MaxContent(0.0), &wide), [400.0, 800.0]);
        // `min-height` with `auto 1fr`.
        let rows = [(0, 1, 20.0, 20.0), (1, 2, 30.0, 30.0)];
        assert_eq!(sizes(&[T::Auto, T::Fr(1.0)], Room::MaxContent(200.0), &rows), [20.0, 170.0]);
    }

    #[test]
    fn content_tracks_grow_to_their_limits() {
        let items = [(0, 1, 20.0, 100.0), (1, 2, 30.0, 40.0)];
        let autos = [T::Auto, T::Auto];
        // Not enough for both: each grows as much until it has all it wants.
        assert_eq!(sizes(&autos, Room::Definite(110.0), &items), [60.0, 40.0]);
        assert_eq!(sizes(&autos, Room::MinContent, &items), [20.0, 30.0]);
        // Leftover space stretches them.
        assert_eq!(sizes(&autos, Room::Definite(170.0), &items), [110.0, 50.0]);
        let kinds = [T::FitContent(M::Px(50.0)), T::MinContent, T::Px(5.0)];
        assert_eq!(sizes(&kinds, Room::Definite(500.0), &items), [50.0, 30.0, 5.0]);
        // E151-M4: a percentage of the room.
        let tenth = [T::FitContent(M::Percent(10.0)), T::Auto];
        assert_eq!(sizes(&tenth, Room::Definite(500.0), &items), [50.0, 440.0]);
        // An item over two tracks widens both, past a fixed one only the other.
        let over = [(0, 2, 110.0, 110.0)];
        assert_eq!(sizes(&autos, Room::MaxContent(0.0), &over), [50.0, 50.0]);
        assert_eq!(sizes(&[T::Px(30.0), T::Auto], Room::MaxContent(0.0), &over), [30.0, 70.0]);
    }
}
