//! E212: the geometry of shapes: corners, `clip-path`, `offset-path`, and what
//! `shape-outside` leaves of a float for the lines beside it.

use starfish_style::{
    ClipGeometryBox, ClipShape, ComputedStyle, LengthPct, ShapeCmd, ShapeControl, ShapeFrom, ShapeKind, ShapeOutside,
};

use crate::dimensions::{EdgeSizes, Rect};
use crate::measure::{ImageSource, TextMeasurer};
use crate::svg_path::{parse_path_data, PathOp};
use crate::turn::Frame;
use crate::LayoutBox;

/// The outline of a rounded rect, closed, from the end of its top left corner on.
fn rounded(b: Rect, r: Radii) -> Vec<(f32, f32)> {
    const N: usize = 24; // samples of a corner
    let r = r.fit(b.width, b.height);
    let (right, bottom) = (b.x + b.width, b.y + b.height);
    // Per corner (TL, TR, BR, BL): itself, and which way its centre is.
    let at = [(b.x, b.y, 1.0, 1.0), (right, b.y, -1.0, 1.0), (right, bottom, -1.0, -1.0), (b.x, bottom, 1.0, -1.0)];
    let mut out = Vec::new();
    for i in [1, 2, 3, 0] {
        let ((x, y, dx, dy), rx, ry) = (at[i], r.x[i], r.y[i]);
        let steps = if rx > 0.0 { N } else { 0 };
        for k in 0..=steps {
            let (sin, cos) = (k as f32 / N as f32 * std::f32::consts::FRAC_PI_2).sin_cos();
            // Every other corner starts at its vertical side.
            let (sin, cos) = if i % 2 == 1 { (sin, cos) } else { (cos, sin) };
            out.push((x + dx * rx * (1.0 - sin), y + dy * ry * (1.0 - cos)));
        }
    }
    out.insert(0, out[out.len() - 1]);
    out
}

/// The corners of the `area` of a box with this style (CSS Shapes 1 §2). `b`: its
/// border box; `m`, `e`: its margins, and the edges between that and the area.
pub fn area_corners(s: &ComputedStyle, b: Rect, area: ClipGeometryBox, m: &EdgeSizes, e: &EdgeSizes) -> Radii {
    let r = used_radius(s, b);
    match area {
        ClipGeometryBox::BorderBox => r,
        ClipGeometryBox::PaddingBox | ClipGeometryBox::ContentBox => inset_radius(r, e),
        ClipGeometryBox::MarginBox => {
            // A small radius grows by less, down to none for a square corner.
            let grown = |r: f32, m: f32| match r / m {
                q if m > 0.0 && q < 1.0 => r + m * (1.0 + (q - 1.0).powi(3)),
                _ => (r + m).max(0.0),
            };
            let (x, y) = ([m.left, m.right, m.right, m.left], [m.top, m.top, m.bottom, m.bottom]);
            Radii { x: std::array::from_fn(|i| grown(r.x[i], x[i])), y: std::array::from_fn(|i| grown(r.y[i], y[i])) }
        }
    }
}

/// What `shape-outside` makes of a float: lines, in the coordinates of its layout. Between
/// the outermost ones no text goes.
#[derive(Debug)]
pub(crate) struct Outline {
    lines: Vec<[(f32, f32); 2]>,
    margin: f32,
}

/// Less than this is not beside a line.
pub(crate) const TOUCH: f32 = 1.0 / 64.0;

impl Outline {
    /// The outline of the float `b`; `mb`: its margin box where it is placed, in a containing
    /// block `cbw` wide. `None`: the margin box itself.
    pub(crate) fn of(
        b: &LayoutBox,
        s: &ComputedStyle,
        (mb, cbw): (Rect, f32),
        frame: Frame,
        images: &dyn ImageSource,
        m: &dyn TextMeasurer,
    ) -> Option<Outline> {
        let shape = s.shape_outside.as_deref()?;
        // Shapes are as on the page, however its lines go.
        let d = &b.dimensions;
        let own = d.margin_box();
        let boxed = |a: ClipGeometryBox| {
            frame.rect_back(match a {
                ClipGeometryBox::MarginBox => own,
                ClipGeometryBox::BorderBox => d.border_box(),
                ClipGeometryBox::PaddingBox => d.padding_box(),
                ClipGeometryBox::ContentBox => d.content_box(),
            })
        };
        let between = |o: Rect, i: Rect| EdgeSizes {
            top: i.y - o.y,
            left: i.x - o.x,
            right: o.x + o.width - i.x - i.width,
            bottom: o.y + o.height - i.y - i.height,
        };
        let closed = |p: Vec<(f32, f32)>| p.windows(2).map(|w| [w[0], w[1]]).collect::<Vec<_>>();
        let (area, mut lines) = match shape {
            ShapeOutside::Area(a) => {
                let (r, border) = (boxed(*a), boxed(ClipGeometryBox::BorderBox));
                let margins = between(boxed(ClipGeometryBox::MarginBox), border);
                let corners = area_corners(s, border, *a, &margins, &between(border, r));
                (r, closed(rounded(Rect { x: 0.0, y: 0.0, ..r }, corners)))
            }
            ShapeOutside::Shape(shape, a) => (boxed(*a), closed(shape_perimeter(shape, &boxed(*a)))),
            ShapeOutside::Image(image) => {
                let r = boxed(ClipGeometryBox::ContentBox);
                let image = &crate::responsive::shape_image(image);
                let rows = images.filled_rows(image, (r.width, r.height), s.shape_image_threshold, m)?;
                let mut lines = Vec::new();
                let mut top = 0;
                for same in rows.chunk_by(|a, b| a == b) {
                    let (y, end) = (top as f32, (top + same.len()) as f32);
                    if let Some((left, right)) = same[0] {
                        let r = Rect { x: left as f32, y, width: (right - left) as f32, height: end - y };
                        lines.extend(closed(rounded(r, Radii::default())));
                    }
                    top += same.len();
                }
                (r, lines)
            }
        };
        let to = |(x, y): (f32, f32)| {
            let p = frame.rect(Rect { x: area.x + x, y: area.y + y, ..Rect::default() });
            (p.x + mb.x - own.x, p.y + mb.y - own.y)
        };
        lines.iter_mut().for_each(|l| *l = l.map(to));
        Some(Outline { lines, margin: s.shape_margin.resolve(cbw).max(0.0) })
    }

    #[cfg(test)]
    pub(crate) fn in_box(shape: &ClipShape, b: Rect, margin: f32) -> Outline {
        let points: Vec<_> = shape_perimeter(shape, &b).into_iter().map(|(x, y)| (b.x + x, b.y + y)).collect();
        Outline { lines: points.windows(2).map(|w| [w[0], w[1]]).collect(), margin }
    }

    /// How far left and right it goes between `top` and `bottom`, if it is there at all.
    pub(crate) fn extent(&self, top: f32, bottom: f32) -> Option<(f32, f32)> {
        let bottom = bottom.max(top + 2.0 * TOUCH);
        let m = self.margin;
        let (mut left, mut right) = (f32::INFINITY, f32::NEG_INFINITY);
        for &[a, b] in &self.lines {
            let (a, b) = if a.1 <= b.1 { (a, b) } else { (b, a) };
            if b.1 < top - m || a.1 > bottom + m {
                continue;
            }
            // Its x at `y`, which is on it.
            let flat = b.1 - a.1 < 1e-4;
            let x_at = |y: f32| a.0 + (b.0 - a.0) * (y - a.1) / (b.1 - a.1);
            let mut add = |x: f32, m: f32| (left, right) = (left.min(x - m), right.max(x + m));
            // The part beside the line.
            let (y0, y1) = (a.1.max(top), b.1.min(bottom));
            // (One of an outline that is high enough ends at others. A flat outline is empty.)
            if flat && m > 0.0 && a.1 > top + TOUCH && a.1 < bottom - TOUCH {
                [a.0, b.0].into_iter().for_each(|x| add(x, m));
            } else if !flat && y1 - y0 > TOUCH {
                [x_at(y0), x_at(y1)].into_iter().for_each(|x| add(x, m));
            }
            // The parts above and below reach it by what is left of the margin.
            let reach = |d: f32| (m * m - d * d).max(0.0).sqrt();
            for (from, to) in [(a.1, b.1.min(top)), (a.1.max(bottom), b.1)] {
                let above = to <= top;
                let far = |y: f32| if above { top - y } else { y - bottom };
                let (near, end) = if above { (far(to), far(from)) } else { (far(from), far(to)) };
                if from > to || near < 0.0 || near >= m - TOUCH {
                    continue;
                }
                if flat {
                    [a.0, b.0].into_iter().for_each(|x| add(x, reach(near)));
                    continue;
                }
                let end = end.min(m);
                let x = |d: f32| x_at(if above { top - d } else { bottom + d });
                // Where the most of `x + reach` is, for either side.
                let slope = (b.0 - a.0) / (b.1 - a.1);
                let best = (slope.abs() * m / slope.hypot(1.0)).clamp(near, end.max(near));
                [near, end, best].into_iter().for_each(|d| add(x(d), reach(d)));
            }
        }
        (left <= right).then_some((left, right))
    }
}

/// E96-M5: corner radii TL, TR, BR, BL — horizontal `x`, vertical `y` (equal
/// for circular corners, built with `[r; 4].into()`). A corner with either
/// radius zero is square; all square = sharp corners (the fast path).
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Radii {
    pub x: [f32; 4],
    pub y: [f32; 4],
}

impl From<[f32; 4]> for Radii {
    fn from(r: [f32; 4]) -> Self {
        Radii { x: r, y: r }
    }
}

impl Radii {
    /// E108-M9: scaled down together until adjacent radii fit each side of a box
    /// (CSS Backgrounds §5.5); a corner with a zero radius is square.
    pub fn fit(self, w: f32, h: f32) -> Radii {
        let square = |i: usize| self.x[i] <= 0.0 || self.y[i] <= 0.0;
        let x: [f32; 4] = std::array::from_fn(|i| if square(i) { 0.0 } else { self.x[i] });
        let y: [f32; 4] = std::array::from_fn(|i| if square(i) { 0.0 } else { self.y[i] });
        let fit = |len: f32, a: f32, b: f32| if a + b > len { len.max(0.0) / (a + b) } else { 1.0 };
        let f = fit(w, x[0], x[1]).min(fit(w, x[3], x[2])).min(fit(h, y[0], y[3])).min(fit(h, y[1], y[2]));
        Radii { x: x.map(|v| v * f), y: y.map(|v| v * f) }
    }

    /// Every corner square (a corner is square when either radius is ≤ 0).
    pub fn is_zero(&self) -> bool {
        (0..4).all(|i| self.x[i] <= 0.0 || self.y[i] <= 0.0)
    }

    /// Apply `f` to every horizontal and vertical radius.
    pub fn map(self, f: impl Fn(f32) -> f32) -> Radii {
        Radii {
            x: self.x.map(&f),
            y: self.y.map(&f),
        }
    }
}

/// E92-M3: used corner radii — the px radii plus `%` radii resolved against the
/// border box `bb`. E96-M5: a `%` resolves against the width (horizontal) and
/// height (vertical), so a non-square box gets elliptical corners (a square one
/// stays circular, as before: a `%` over 50 is clamped in the painter); the
/// `a / b` vertical radii come from `border_radius_v`.
pub fn used_radius(s: &ComputedStyle, bb: Rect) -> Radii {
    let v = s.border_radius_v.as_deref();
    corners(s.border_radius, s.border_radius_pct, v, (bb.width, bb.height))
}

/// The radii (`v`: the vertical ones) in a box of this size.
pub fn corners(px: [f32; 4], pct: [f32; 4], v: Option<&[[f32; 4]; 2]>, (w, h): (f32, f32)) -> Radii {
    let (vpx, vpct) = v.map_or((px, pct), |v| (v[0], v[1]));
    Radii { x: resolve_radius(px, pct, w), y: resolve_radius(vpx, vpct, h) }.fit(w, h)
}

/// E96-M5: px radii plus `%` radii of the side length `len`.
fn resolve_radius(px: [f32; 4], pct: [f32; 4], len: f32) -> [f32; 4] {
    std::array::from_fn(|i| px[i] + pct[i] / 100.0 * len.max(0.0))
}

/// The corners of a box inside the one with the corners `r` (CSS Backgrounds
/// §5.3): `x` is less by the left / right edge, `y` by the top / bottom one.
pub fn inset_radius(r: Radii, border: &EdgeSizes) -> Radii {
    // Per corner (TL, TR, BR, BL): its left/right border, then its top/bottom one.
    let sides = [
        (border.left, border.top),
        (border.right, border.top),
        (border.right, border.bottom),
        (border.left, border.bottom),
    ];
    Radii {
        x: std::array::from_fn(|i| (r.x[i] - sides[i].0).max(0.0)),
        y: std::array::from_fn(|i| (r.y[i] - sides[i].1).max(0.0)),
    }
}

/// E69-M3: sample a basic-shape perimeter as a CLOSED polyline in path-local
/// space (relative to the box top-left). Resolves the shape against the box's
/// border box `bb`, mirroring `raster::clip_shape_path`'s geometry. Curves
/// (circle/ellipse) are sampled into fixed-count segments.
pub fn shape_perimeter(shape: &ClipShape, bb: &Rect) -> Vec<(f32, f32)> {
    const N: usize = 96; // samples around a full ellipse/circle
    let (w, h) = (bb.width, bb.height);
    match shape {
        ClipShape::Circle { r, cx, cy } => {
            let (clx, cly) = (cx.resolve(w), cy.resolve(h));
            let rad = r.circle((w, h), (clx, cly));
            (0..=N)
                .map(|i| {
                    let a = i as f32 / N as f32 * std::f32::consts::TAU;
                    (clx + rad * a.cos(), cly + rad * a.sin())
                })
                .collect()
        }
        ClipShape::Ellipse { rx, ry, cx, cy } => {
            let (clx, cly) = (cx.resolve(w), cy.resolve(h));
            let rrx = rx.axis(w, clx);
            let rry = ry.axis(h, cly);
            (0..=N)
                .map(|i| {
                    let a = i as f32 / N as f32 * std::f32::consts::TAU;
                    (clx + rrx * a.cos(), cly + rry * a.sin())
                })
                .collect()
        }
        ClipShape::Inset {
            top,
            right,
            bottom,
            left,
            round,
        } => {
            let t = top.resolve(h);
            let r = right.resolve(w);
            let b = bottom.resolve(h);
            let l = left.resolve(w);
            let (x0, y0) = (l, t);
            let (x1, y1) = ((w - r).max(l), (h - b).max(t));
            let r = round.as_ref().map_or(Radii::default(), |c| corners(c.px, c.pct, c.v.as_deref(), (w, h)));
            rounded(Rect { x: x0, y: y0, width: x1 - x0, height: y1 - y0 }, r)
        }
        ClipShape::Polygon(pts) => {
            let mut v: Vec<(f32, f32)> = pts
                .iter()
                .map(|(px, py)| (px.resolve(w), py.resolve(h)))
                .collect();
            if let Some(&first) = v.first() {
                v.push(first); // close the loop
            }
            v
        }
        // E70-M1: path() — flatten the SVG path data (already path-local).
        ClipShape::Path(data) => flatten_path(data),
        ClipShape::EvenOdd(shape) => shape_perimeter(shape, bb),
        ClipShape::Url(_) | ClipShape::Mix(_) => Vec::new(),
        ClipShape::Shape(cmds) => flatten_path(&shape_path_data(cmds, (bb.width, bb.height))),
    }
}

/// E138-M4: `shape()` as path data in a box of the size `(w, h)`.
pub fn shape_path_data(cmds: &[ShapeCmd], (w, h): (f32, f32)) -> String {
    use std::fmt::Write;
    let point = |p: &(LengthPct, LengthPct)| (p.0.resolve(w), p.1.resolve(h));
    let (mut cur, mut start, mut out) = ((0.0, 0.0), (0.0, 0.0), String::new());
    for c in cmds {
        let (x, y) = point(&c.end);
        let end = match c.kind {
            _ if c.by => (cur.0 + x, cur.1 + y),
            ShapeKind::HLine => (x, cur.1),
            ShapeKind::VLine => (cur.0, y),
            _ => (x, y),
        };
        let mut controls = |letter: &str, list: &[ShapeControl]| {
            out.push_str(letter);
            for p in list {
                let from = match p.from {
                    ShapeFrom::Start => cur,
                    ShapeFrom::End => end,
                    ShapeFrom::Origin => (0.0, 0.0),
                };
                let (x, y) = point(&p.at);
                let _ = write!(out, "{} {} ", from.0 + x, from.1 + y);
            }
        };
        match &c.kind {
            ShapeKind::Move => {
                start = end;
                controls("M", &[]);
            }
            ShapeKind::Line | ShapeKind::HLine | ShapeKind::VLine => controls("L", &[]),
            ShapeKind::Curve(list) => controls(if list.len() == 1 { "Q" } else { "C" }, list),
            ShapeKind::Smooth(list) => controls(if list.is_empty() { "T" } else { "S" }, list),
            ShapeKind::Arc { radii: (rx, ry), rotate, large, cw } => {
                // One percentage is of the box's diagonal, by the square root of 2.
                let both = w.hypot(h) / std::f32::consts::SQRT_2;
                let (rx, ry) = match ry {
                    Some(ry) => (rx.resolve(w), ry.resolve(h)),
                    None => (rx.resolve(both), rx.resolve(both)),
                };
                let _ = write!(out, "A{rx} {ry} {rotate} {} {} ", *large as u8, *cw as u8);
            }
            ShapeKind::Close => {
                out.push('Z');
                cur = start;
                continue;
            }
        }
        let _ = write!(out, "{} {} ", end.0, end.1);
        cur = end;
    }
    out
}

/// E69-M1: flatten SVG path ops into a polyline (path order). Curves are
/// sampled into fixed-count segments; multiple subpaths concatenate (MVP).
pub fn flatten_path(data: &str) -> Vec<(f32, f32)> {
    flatten_ops(&parse_path_data(data))
}

pub fn flatten_ops(ops: &[PathOp]) -> Vec<(f32, f32)> {
    const N: usize = 24; // samples per curve
    let mut pts: Vec<(f32, f32)> = Vec::new();
    let mut cur = (0.0f32, 0.0f32);
    let mut sub_start = (0.0f32, 0.0f32);
    for op in ops {
        match *op {
            PathOp::MoveTo(x, y) => {
                cur = (x, y);
                sub_start = cur;
                pts.push(cur);
            }
            PathOp::LineTo(x, y) => {
                cur = (x, y);
                pts.push(cur);
            }
            PathOp::QuadTo(cx, cy, x, y) => {
                let (x0, y0) = cur;
                for i in 1..=N {
                    let t = i as f32 / N as f32;
                    let mt = 1.0 - t;
                    let bx = mt * mt * x0 + 2.0 * mt * t * cx + t * t * x;
                    let by = mt * mt * y0 + 2.0 * mt * t * cy + t * t * y;
                    pts.push((bx, by));
                }
                cur = (x, y);
            }
            PathOp::CubicTo(c1x, c1y, c2x, c2y, x, y) => {
                let (x0, y0) = cur;
                for i in 1..=N {
                    let t = i as f32 / N as f32;
                    let mt = 1.0 - t;
                    let bx = mt * mt * mt * x0
                        + 3.0 * mt * mt * t * c1x
                        + 3.0 * mt * t * t * c2x
                        + t * t * t * x;
                    let by = mt * mt * mt * y0
                        + 3.0 * mt * mt * t * c1y
                        + 3.0 * mt * t * t * c2y
                        + t * t * t * y;
                    pts.push((bx, by));
                }
                cur = (x, y);
            }
            PathOp::Close => {
                cur = sub_start;
                pts.push(cur);
            }
        }
    }
    pts
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_margin_is_round() {
        // A square from (0, 0) to (10, 10), 5 px around it.
        let all = ClipShape::Inset { top: LengthPct::Px(0.0), right: LengthPct::Px(0.0), bottom: LengthPct::Px(0.0), left: LengthPct::Px(0.0), round: None };
        let o = Outline::in_box(&all, Rect { x: 0.0, y: 0.0, width: 10.0, height: 10.0 }, 5.0);
        let near = |top: f32, bottom: f32, right: f32| {
            let (l, r) = o.extent(top, bottom).unwrap();
            assert!((r - right).abs() < 0.02 && (l + right - 10.0).abs() < 0.02, "{top} to {bottom}: {l} {r}");
        };
        near(2.0, 4.0, 15.0);
        near(13.0, 20.0, 14.0); // 3 below: 4 is left at the side
        near(-9.0, -4.0, 13.0);
        assert_eq!(o.extent(15.0, 20.0), None);
        // The nearest point of a slope is not one of its ends.
        let tri = ClipShape::Polygon([(0.0, 0.0), (10.0, 10.0), (0.0, 10.0)].map(|(x, y)| (LengthPct::Px(x), LengthPct::Px(y))).to_vec());
        let o = Outline::in_box(&tri, Rect { x: 0.0, y: 0.0, width: 10.0, height: 10.0 }, 2.0);
        let (_, r) = o.extent(3.0, 4.0).unwrap();
        assert!((r - (4.0 + 2.0 * 2.0f32.sqrt())).abs() < 0.02, "{r}");
    }

    #[test]
    fn corners_of_a_margin_box() {
        let mut s = ComputedStyle::initial();
        s.border_radius = [10.0, 40.0, 0.0, 20.0];
        let b = Rect { x: 0.0, y: 0.0, width: 200.0, height: 200.0 };
        let m = EdgeSizes { top: 20.0, right: 20.0, bottom: 20.0, left: 20.0 };
        let r = area_corners(&s, b, ClipGeometryBox::MarginBox, &m, &EdgeSizes::default());
        assert_eq!(r.x, [10.0 + 20.0 * 0.875, 60.0, 0.0, 40.0]);
    }
}
