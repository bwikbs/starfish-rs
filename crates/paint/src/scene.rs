//! E148-M2: which plane of a 3D rendering context is in front of which (CSS
//! Transforms 2 §4.1).

use std::collections::BTreeSet;

use starfish_layout::{Map, Rect};

/// Depths closer than this, in px, are one: there the order of painting counts.
const SAME: f64 = 1e-2;

/// More planes than this are ordered by their middles only.
const MANY: usize = 2000;

struct Seen {
    outline: Vec<[f64; 3]>,
    /// left, top, right, bottom
    bounds: [f64; 4],
    map: Map,
}

/// The indices of `planes` (a border box and where it is), those behind first;
/// of two that do not cover each other, or are in one plane, the first one.
// shortcut: of two that go through each other the one that is nearer where they
// overlap is all in front; cut them at the line they share when a page shows it.
pub(crate) fn back_to_front(planes: &[(Rect, Option<Map>)]) -> Vec<usize> {
    let mut order: Vec<usize> = (0..planes.len()).collect();
    if planes.iter().all(|p| !matches!(p.1, Some(Map::Deep(_)))) {
        return order; // all in the plane
    }
    let seen: Vec<Seen> = planes.iter().map(|(r, m)| see(*r, *m)).collect();
    if planes.len() > MANY {
        let depth = |s: &Seen| {
            s.outline.iter().map(|p| p[2]).sum::<f64>() / s.outline.len().max(1) as f64
        };
        let depths: Vec<f64> = seen.iter().map(depth).collect();
        order.sort_by(|&a, &b| depths[a].total_cmp(&depths[b]));
        return order;
    }
    // How many are behind each one, and the ones it is behind of.
    let mut behind = vec![0usize; seen.len()];
    let mut front: Vec<Vec<usize>> = vec![Vec::new(); seen.len()];
    for b in 0..seen.len() {
        for a in 0..b {
            let near = nearer(&seen[a], &seen[b]);
            if near == 0.0 {
                continue;
            }
            let (back, over) = if near > 0.0 { (b, a) } else { (a, b) };
            front[back].push(over);
            behind[over] += 1;
        }
    }
    let mut ready: BTreeSet<usize> = order.iter().copied().filter(|&i| behind[i] == 0).collect();
    let mut left: BTreeSet<usize> = order.iter().copied().filter(|&i| behind[i] > 0).collect();
    order.clear();
    // One of a ring, each in front of the next, goes first.
    while let Some(i) = ready.pop_first().or_else(|| left.pop_first()) {
        order.push(i);
        for &o in &front[i] {
            behind[o] = behind[o].saturating_sub(1);
            if behind[o] == 0 && left.remove(&o) {
                ready.insert(o);
            }
        }
    }
    order
}

fn see(r: Rect, m: Option<Map>) -> Seen {
    let map = m.unwrap_or(Map::Flat([1.0, 0.0, 0.0, 1.0, 0.0, 0.0]));
    let outline = map.outline(r);
    let mut b = [f64::INFINITY, f64::INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY];
    for p in &outline {
        b = [b[0].min(p[0]), b[1].min(p[1]), b[2].max(p[0]), b[3].max(p[1])];
    }
    Seen { outline, bounds: b, map }
}

/// How much nearer `a` is than `b` where they cover each other; 0: not at all.
fn nearer(a: &Seen, b: &Seen) -> f64 {
    let (p, q) = (a.bounds, b.bounds);
    if !(p[0] < q[2] && q[0] < p[2] && p[1] < q[3] && q[1] < p[3]) {
        return 0.0;
    }
    let mut both: Vec<[f64; 2]> = a.outline.iter().map(|p| [p[0], p[1]]).collect();
    let turn = area(b.outline.iter().map(|p| [p[0], p[1]]));
    if turn == 0.0 {
        return 0.0;
    }
    for (i, s) in b.outline.iter().enumerate() {
        let e = &b.outline[(i + 1) % b.outline.len()];
        // Above 0: on the inner side of this edge.
        let side = |p: &[f64; 2]| {
            ((e[0] - s[0]) * (p[1] - s[1]) - (e[1] - s[1]) * (p[0] - s[0])) * turn.signum()
        };
        let mut cut = Vec::with_capacity(both.len() + 1);
        for (k, p) in both.iter().enumerate() {
            let q = &both[(k + 1) % both.len()];
            let (u, v) = (side(p), side(q));
            if u >= 0.0 {
                cut.push(*p);
            }
            if (u >= 0.0) != (v >= 0.0) {
                let t = u / (u - v);
                cut.push([p[0] + (q[0] - p[0]) * t, p[1] + (q[1] - p[1]) * t]);
            }
        }
        both = cut;
    }
    if area(both.iter().copied()).abs() < 0.5 {
        return 0.0; // side by side
    }
    let depth = |s: &Seen, p: &[f64; 2]| s.map.back((p[0] as f32, p[1] as f32)).map(|b| b.1);
    let gaps = both.iter().filter_map(|p| Some(depth(a, p)? - depth(b, p)?));
    let (n, sum) = gaps.fold((0.0, 0.0), |(n, sum), g| (n + 1.0, sum + g));
    if n > 0.0 && (sum / n).abs() > SAME { sum / n } else { 0.0 }
}

/// Twice the area; its sign says which way round the outline goes.
fn area(points: impl Iterator<Item = [f64; 2]> + Clone) -> f64 {
    let next = points.clone().skip(1).chain(points.clone().take(1));
    points.zip(next).map(|(p, q)| p[0] * q[1] - p[1] * q[0]).sum()
}

#[cfg(test)]
mod tests {
    use super::*;
    use starfish_style::{matrix4, perspective4, mul4, LengthPct, SpaceFn, TransformFn};

    #[test]
    fn a_cube_has_its_far_faces_behind() {
        let zero = LengthPct::Px(0.0);
        let face = |x: f32, y: f32| {
            let axis = if x == 0.0 { [0.0, 1.0, 0.0] } else { [1.0, 0.0, 0.0] };
            let turn = SpaceFn::Rotate(axis, (x + y).to_radians());
            let out = SpaceFn::Translate(zero, zero, 50.0);
            let m = matrix4(&[TransformFn::Space(turn), TransformFn::Space(out)], (0.0, 0.0));
            let tilt = SpaceFn::Rotate([0.0, 1.0, 0.0], 0.5).matrix((0.0, 0.0));
            let m = mul4(&mul4(&perspective4(400.0), &tilt), &m);
            (Rect { x: -50.0, y: -50.0, width: 100.0, height: 100.0 }, Some(Map::of(&m)))
        };
        // front, back, right and left, turned to the right
        let cube = [face(0.0, 0.0), face(0.0, 180.0), face(0.0, 90.0), face(0.0, -90.0)];
        let order = back_to_front(&cube);
        let at = |i: usize| order.iter().position(|&n| n == i).unwrap();
        assert!(at(1).max(at(2)) < at(0).min(at(3)), "{order:?}");
        // Nothing in space: as painted.
        let flat = (cube[0].0, None);
        assert_eq!(back_to_front(&[flat, flat, flat]), [0, 1, 2]);
    }
}
