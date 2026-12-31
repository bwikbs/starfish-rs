//! E214-M2: where the lines in the gaps of a container go (CSS Gaps 1 §3). What lays the
//! container out tells its gaps, cut into segments where others meet them; here these are
//! joined, and their ends moved, as `*-rule-break` and `*-rule-inset-*` ask for.

use starfish_style::{ComputedStyle, GapRule, RuleBreak, RuleVisibility};

use crate::Rect;
use crate::block::resolve_or_zero;

/// A line in a gap.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GapLine {
    /// The middle of it, with no width, from the top left of the content of its box.
    pub rect: Rect,
    pub vertical: bool,
    /// The properties it is drawn by: 0 those of the rows, 1 those of the columns.
    pub axis: usize,
    /// Which gap of how many it is in.
    pub nth: (u32, u32),
}

/// Where other gaps meet or cross one.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct Joint {
    /// The width of what meets it there.
    pub size: f32,
    /// The gap that does: its number on its axis.
    pub other: usize,
    /// There is a line in that one next to it.
    pub met: bool,
    /// An item on each side goes past it.
    pub flanked: bool,
}

/// A part of a gap between two joints.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Segment {
    pub from: f32,
    pub to: f32,
    /// An item lies across it.
    pub covered: bool,
    /// `*-rule-visibility-items` lets it be seen.
    pub shown: bool,
}

#[derive(Debug, Clone)]
pub(crate) struct Gap {
    /// The middle of it.
    pub at: f32,
    pub nth: usize,
    /// In the direction of writing.
    pub segments: Vec<Segment>,
    /// Before each segment and after the last; `None` at an edge of the container or a spanner.
    pub joints: Vec<Option<Joint>>,
}

/// How the lines of a container are drawn, of its axis 0, the row gaps, and 1.
#[derive(Clone, Copy)]
pub(crate) struct Rules<'a> {
    rules: &'a [GapRule; 2],
}

/// The size of the content, and whether what is told starts at the right or the bottom.
#[derive(Clone, Copy)]
pub(crate) struct Room {
    pub size: (f32, f32),
    pub far: (bool, bool),
}

impl<'a> Rules<'a> {
    /// Those of `s` if any are seen.
    pub(crate) fn of(s: &'a ComputedStyle) -> Option<Rules<'a>> {
        let rules = &s.gap_rules().rules;
        rules
            .iter()
            .any(GapRule::is_drawn)
            .then_some(Rules { rules })
    }

    /// Whether there is a line in `s`, a segment of a gap of the axis `axis`.
    pub(crate) fn paints(&self, axis: usize, s: &Segment) -> bool {
        self.rules[axis].is_drawn()
            && s.shown
            && (!s.covered || self.rules[axis].breaks == RuleBreak::None)
    }

    pub(crate) fn rule(&self, axis: usize) -> &GapRule {
        &self.rules[axis]
    }

    /// The lines in the `gaps` of `axis`, `of` in all; `vertical`: these go down. `crossing`:
    /// how many gaps the other axis has; `breaks`: what `normal` is here.
    pub(crate) fn lines(
        &self,
        axis: usize,
        gaps: &[Gap],
        (of, crossing): (usize, usize),
        breaks: RuleBreak,
        vertical: bool,
        room: Room,
        out: &mut Vec<GapLine>,
    ) {
        let rule = &self.rules[axis];
        if !rule.is_drawn() {
            return;
        }
        for gap in gaps {
            for (from, to) in self.parts(axis, gap, crossing, breaks) {
                let (w, h) = room.size;
                let mirrored = |v: f32, size: f32, far: bool| if far { size - v } else { v };
                let rect = if vertical {
                    let y = if room.far.1 { h - to } else { from };
                    Rect {
                        x: mirrored(gap.at, w, room.far.0),
                        y,
                        width: 0.0,
                        height: to - from,
                    }
                } else {
                    let x = if room.far.0 { w - to } else { from };
                    Rect {
                        x,
                        y: mirrored(gap.at, h, room.far.1),
                        width: to - from,
                        height: 0.0,
                    }
                };
                out.push(GapLine {
                    rect,
                    vertical,
                    axis,
                    nth: (gap.nth as u32, of as u32),
                });
            }
        }
    }

    /// From where to where lines go in `gap`.
    fn parts(&self, axis: usize, gap: &Gap, crossing: usize, normal: RuleBreak) -> Vec<(f32, f32)> {
        let rule = &self.rules[axis];
        let breaks = if rule.breaks == RuleBreak::Normal {
            normal
        } else {
            rule.breaks
        };
        let seen: Vec<bool> = gap.segments.iter().map(|s| self.paints(axis, s)).collect();
        // What is seen of what goes on over a joint is one line.
        let joined = |i: usize| match breaks {
            RuleBreak::None => true,
            RuleBreak::Normal => true,
            RuleBreak::Intersection => gap.joints[i].is_some_and(|j| j.flanked),
        };
        // `end`: 0 for a start, 1 for an end; `next`: whether the segment on the other side
        // of the joint is seen.
        let inset = |joint: Option<Joint>, next: bool, end: usize| -> f32 {
            let Some(j) = joint else {
                return rule.insets[end]
                    .as_ref()
                    .map_or(0.0, |l| resolve_or_zero(l, 0.0));
            };
            let junction = j.met || next;
            match &rule.insets[end + if junction { 2 } else { 0 }] {
                Some(l) => resolve_or_zero(l, j.size),
                None if junction => {
                    let width = self.rules[1 - axis]
                        .width
                        .at(j.other as u32, crossing as u32);
                    -(j.size + width) / 2.0
                }
                None => 0.0,
            }
        };
        let mut out = Vec::new();
        let mut i = 0;
        while i < seen.len() {
            if !seen[i] {
                i += 1;
                continue;
            }
            let first = i;
            while i + 1 < seen.len() && seen[i + 1] && joined(i + 1) {
                i += 1;
            }
            let before = first > 0 && seen[first - 1];
            let after = seen.get(i + 1).copied().unwrap_or(false);
            let start = match gap.joints[first] {
                // Behind a spanner, which is no end of a line that does not break.
                None if first > 0 && breaks == RuleBreak::None => gap.segments[first - 1].to,
                _ => gap.segments[first].from,
            };
            let from = start + inset(gap.joints[first], before, 0);
            let to = gap.segments[i].to - inset(gap.joints[i + 1], after, 1);
            if to > from {
                out.push((from, to));
            }
            i += 1;
        }
        out
    }
}

/// Of a grid of `w` by `h`: how often each cell is in one of `areas`, `(columns, rows)`.
fn covered(areas: impl Iterator<Item = [(usize, usize); 2]>, w: usize, h: usize) -> Vec<bool> {
    // The changes at the corners, summed up: a large area is not walked through.
    let mut n = vec![0i64; (w + 1) * (h + 1)];
    for [(x0, x1), (y0, y1)] in areas.filter(|[x, y]| x.0 < x.1 && y.0 < y.1) {
        for (x, y, by) in [(x0, y0, 1), (x1, y0, -1), (x0, y1, -1), (x1, y1, 1)] {
            n[y * (w + 1) + x] += by;
        }
    }
    let mut out = vec![false; w * h];
    for y in 0..h {
        let mut row = 0;
        for x in 0..w {
            row += n[y * (w + 1) + x];
            let above = if y > 0 { n[(y - 1) * (w + 1) + x] } else { 0 };
            // (`n` holds the sums from here on.)
            let sum = row + above;
            n[y * (w + 1) + x] = sum;
            out[y * w + x] = sum > 0;
        }
    }
    out
}

/// The lines of a grid whose columns and rows go from where to where, with an item on each of
/// `areas`.
pub(crate) fn in_grid(
    rules: Rules,
    tracks: [&[(f32, f32)]; 2],
    areas: &[[(usize, usize); 2]],
    room: Room,
) -> Vec<GapLine> {
    use RuleVisibility as V;
    let (w, h) = (tracks[0].len(), tracks[1].len());
    let mut out = Vec::new();
    if w == 0 || h == 0 {
        return out;
    }
    let cells = covered(areas.iter().copied(), w, h);
    // Where an item is on both sides of the gap after a column and after a row.
    let less = |i: usize| {
        areas.iter().map(move |a| {
            let mut a = *a;
            a[i].1 -= 1;
            a
        })
    };
    let across = [covered(less(0), w, h), covered(less(1), w, h)];
    let at = |v: &[bool], x: usize, y: usize| v[y * w + x];
    let segment = |i: usize, gap: usize, n: usize| {
        let (x, y) = if i == 0 { (gap, n) } else { (n, gap) };
        let (a, b) = match i {
            0 => (at(&cells, x, y), at(&cells, x + 1, y)),
            _ => (at(&cells, x, y), at(&cells, x, y + 1)),
        };
        let shown = match rules.rule(1 - i).visibility {
            V::All | V::Normal => true,
            V::Around => a || b,
            V::Between => a && b,
        };
        let (from, to) = tracks[1 - i][n];
        Segment {
            from,
            to,
            covered: at(&across[i], x, y),
            shown,
        }
    };
    // `i`: 0 for the gaps between columns, which `column-rule` is for.
    for i in [0, 1] {
        let (own, other) = (tracks[i], tracks[1 - i]);
        let gap = |g: usize| {
            let segments: Vec<Segment> = (0..other.len()).map(|n| segment(i, g, n)).collect();
            let joint = |n: usize| {
                // The gap after the track `n` of the other axis crosses it.
                let met = [g, g + 1]
                    .iter()
                    .any(|&t| rules.paints(i, &segment(1 - i, n, t)));
                let flanked = [g, g + 1].iter().all(|&t| {
                    let (x, y) = if i == 0 { (t, n) } else { (n, t) };
                    at(&across[1 - i], x, y)
                });
                Joint {
                    size: other[n + 1].0 - other[n].1,
                    other: n,
                    met,
                    flanked,
                }
            };
            let inner = (0..other.len() - 1).map(|n| Some(joint(n)));
            let joints = std::iter::once(None).chain(inner).chain([None]).collect();
            Gap {
                at: (own[g].1 + own[g + 1].0) / 2.0,
                nth: g,
                segments,
                joints,
            }
        };
        if !rules.rule(1 - i).is_drawn() {
            continue;
        }
        let gaps: Vec<Gap> = (0..own.len() - 1).map(gap).collect();
        let count = (own.len() - 1, other.len() - 1);
        rules.lines(
            1 - i,
            &gaps,
            count,
            RuleBreak::Normal,
            i == 0,
            room,
            &mut out,
        );
    }
    out
}

/// A line of a flex container, or a row of columns.
#[derive(Debug, Clone, Default)]
pub(crate) struct Strip {
    /// Where it is across.
    pub from: f32,
    pub to: f32,
    /// The gaps in it: from, to, and whether there is a line in it.
    pub gaps: Vec<(f32, f32, bool)>,
}

/// The lines between and in `strips`, which are `length` long. `along`: the axis (0 the row
/// gaps) of the gaps in a strip; `across`: whether strips lie one below the other;
/// `backwards`: the gaps in a strip, and the strips, were placed against the direction of writing.
pub(crate) fn in_strips(
    rules: Rules,
    strips: &[Strip],
    along: usize,
    across: bool,
    (length, breadth): (f32, f32),
    backwards: (bool, bool),
    room: Room,
) -> Vec<GapLine> {
    let mut out = Vec::new();
    let count = (
        strips.iter().map(|s| s.gaps.len()).sum::<usize>(),
        strips.len().saturating_sub(1),
    );
    // From where they were placed to where they are in the direction of writing.
    let turn = |(a, b): (f32, f32), size: f32, back: bool| {
        if back { (size - b, size - a) } else { (a, b) }
    };
    let between = |n: usize| (strips[n].to, strips[n + 1].from);
    let whole = |s: Segment| rules.paints(1 - along, &s);
    let any = Segment {
        from: 0.0,
        to: 0.0,
        covered: false,
        shown: true,
    };

    let mut gaps = Vec::new();
    for (n, strip) in strips.iter().enumerate() {
        let end = |n: Option<usize>| {
            let n = n.filter(|n| n + 1 < strips.len())?;
            let (a, b) = between(n);
            Some(Joint {
                size: b - a,
                other: n,
                met: whole(any),
                flanked: false,
            })
        };
        let mut joints = vec![end(n.checked_sub(1)), end(Some(n))];
        if backwards.1 {
            joints.reverse();
        }
        let (from, to) = turn((strip.from, strip.to), breadth, backwards.1);
        for &(a, b, shown) in &strip.gaps {
            let (a, b) = turn((a, b), length, backwards.0);
            let segments = vec![Segment {
                from,
                to,
                covered: false,
                shown,
            }];
            gaps.push(Gap {
                at: (a + b) / 2.0,
                nth: gaps.len(),
                segments,
                joints: joints.clone(),
            });
        }
    }
    rules.lines(along, &gaps, count, RuleBreak::None, across, room, &mut out);

    let mut first = 0;
    let mut gaps = Vec::new();
    for n in 0..count.1 {
        // Where the gaps in the two strips beside this one meet it: those that overlap at once.
        let next = first + strips[n].gaps.len();
        let numbered = |s: &Strip, from: usize| {
            s.gaps
                .iter()
                .enumerate()
                .map(move |(i, g)| (*g, from + i))
                .collect::<Vec<_>>()
        };
        let mut met = numbered(&strips[n], first);
        met.extend(numbered(&strips[n + 1], next));
        first = next;
        let mut met: Vec<_> = met
            .into_iter()
            .map(|((a, b, shown), i)| (turn((a, b), length, backwards.0), shown, i))
            .collect();
        met.sort_by(|a, b| a.0.0.total_cmp(&b.0.0));
        let (mut segments, mut joints) = (Vec::new(), vec![None]);
        let (mut from, mut last) = (0.0, None::<((f32, f32), bool, usize)>);
        for ((a, b), shown, i) in met {
            match &mut last {
                Some(l) if a <= l.0.1 => {
                    l.0.1 = l.0.1.max(b);
                    l.1 |= shown;
                }
                _ => {
                    let l = last.replace(((a, b), shown, i));
                    push(&mut segments, &mut joints, &mut from, l, &rules, along);
                }
            }
        }
        push(&mut segments, &mut joints, &mut from, last, &rules, along);
        segments.push(Segment {
            from,
            to: length,
            covered: false,
            shown: true,
        });
        joints.push(None);
        let (a, b) = turn(between(n), breadth, backwards.1);
        gaps.push(Gap {
            at: (a + b) / 2.0,
            nth: n,
            segments,
            joints,
        });
    }
    rules.lines(
        1 - along,
        &gaps,
        (count.1, count.0),
        RuleBreak::None,
        !across,
        room,
        &mut out,
    );
    out
}

/// A row of columns: from where to where it goes, how many of them have something in them, and
/// how far below it the next one starts, `None` without a gap.
#[derive(Debug, Clone, Copy)]
pub(crate) struct ColumnRow {
    pub from: f32,
    pub to: f32,
    pub filled: usize,
    pub after: Option<f32>,
}

/// The lines between the columns in `rows`, each `wide` with a gap `each`, and between these
/// rows. `n` columns fit; `fixed`: these are there with nothing in them, too.
pub(crate) fn in_columns(
    rules: Rules,
    rows: &[ColumnRow],
    (n, fixed): (usize, bool),
    (wide, each): (f32, f32),
    room: Room,
) -> Vec<GapLine> {
    use RuleVisibility as V;
    let mut out = Vec::new();
    let filled = rows
        .iter()
        .map(|r| r.filled)
        .max()
        .unwrap_or(0)
        .max(if fixed { n } else { 0 });
    let left = |c: usize| c as f32 * (wide + each);
    let shown = |v: V, a: bool, b: bool| match v {
        V::All | V::Normal => true,
        V::Around => a || b,
        V::Between => a && b,
    };
    // (`normal` is `between` for these.)
    let between = match rules.rule(1).visibility {
        V::Normal => V::Between,
        v => v,
    };
    let column = |row: &ColumnRow, g: usize| {
        let shown = shown(between, g < row.filled, g + 1 < row.filled);
        Segment {
            from: row.from,
            to: row.to,
            covered: false,
            shown,
        }
    };
    let below = |r: usize, c: usize| {
        let shown = shown(
            rules.rule(0).visibility,
            c < rows[r].filled,
            c < rows[r + 1].filled,
        );
        Segment {
            from: left(c),
            to: left(c) + wide,
            covered: false,
            shown,
        }
    };
    let gaps: Vec<usize> = (0..rows.len())
        .filter(|&r| rows[r].after.is_some())
        .collect();
    let column_gap = |g: usize| {
        let mut joints = vec![None];
        joints.extend(rows.iter().enumerate().map(|(r, row)| {
            let met = || rules.paints(0, &below(r, g)) || rules.paints(0, &below(r, g + 1));
            let other = gaps.partition_point(|&g| g < r);
            // A spanner is not beside the columns that overflow.
            let past = Joint {
                flanked: true,
                ..Joint::default()
            };
            row.after.map_or((g + 1 >= n).then_some(past), |size| {
                Some(Joint {
                    size,
                    other,
                    met: met(),
                    flanked: false,
                })
            })
        }));
        let segments = rows.iter().map(|r| column(r, g)).collect();
        Gap {
            at: left(g + 1) - each / 2.0,
            nth: g,
            segments,
            joints,
        }
    };
    let row_gap = |(nth, &r): (usize, &usize)| {
        let joint = |g: usize| {
            let met = [r, r + 1]
                .iter()
                .any(|&r| rules.paints(1, &column(&rows[r], g)));
            let flanked = rules.rule(0).insets[2..].iter().all(Option::is_none); // as in `push`
            Some(Joint {
                size: each,
                other: g,
                met,
                flanked,
            })
        };
        let joints = std::iter::once(None)
            .chain((0..n - 1).map(joint))
            .chain([None])
            .collect();
        let segments = (0..n).map(|c| below(r, c)).collect();
        Gap {
            at: (rows[r].to + rows[r + 1].from) / 2.0,
            nth,
            segments,
            joints,
        }
    };
    let (across, down) = (filled.saturating_sub(1), gaps.len());
    let columns: Vec<Gap> = (0..across).map(column_gap).collect();
    rules.lines(
        1,
        &columns,
        (across, down),
        RuleBreak::Intersection,
        true,
        room,
        &mut out,
    );
    let between: Vec<Gap> = gaps.iter().enumerate().map(row_gap).collect();
    rules.lines(
        0,
        &between,
        (down, across),
        RuleBreak::None,
        false,
        room,
        &mut out,
    );
    out
}

/// The segment that ends where `met` starts, and that joint.
fn push(
    segments: &mut Vec<Segment>,
    joints: &mut Vec<Option<Joint>>,
    from: &mut f32,
    met: Option<((f32, f32), bool, usize)>,
    rules: &Rules,
    along: usize,
) {
    let Some(((a, b), shown, other)) = met else {
        return;
    };
    segments.push(Segment {
        from: *from,
        to: a,
        covered: false,
        shown: true,
    });
    let met = rules.paints(
        along,
        &Segment {
            from: a,
            to: b,
            covered: false,
            shown,
        },
    );
    // As browsers do: two that reach over each other here are one.
    let flanked = rules.rule(1 - along).insets[2..]
        .iter()
        .all(Option::is_none);
    joints.push(Some(Joint {
        size: b - a,
        other,
        met,
        flanked,
    }));
    *from = b;
}
