//! E148-M1: where a transform takes the points of a box, in the plane or in
//! space (CSS Transforms 2). Paint, hit testing, `getBoundingClientRect` and the
//! scrollable overflow all ask here.

use starfish_style::{from_2d, matrix4, mul4, perspective4, to_2d, translate4, TransformFn};
use starfish_style::{ComputedStyle, Mat4, SpaceFn, StyledTree, IDENTITY4};

use crate::boxtree::{BoxKind, BoxStyleRef, LayoutBox};
use crate::dimensions::Rect;
use crate::rects::{concat, transform_of, Matrix};

/// Nearer to the eye than this (`w`, 1 being where the page is) nothing is seen.
const NEAR: f64 = 1.0 / 1024.0;

/// A transform: of the plane, or in space.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Map {
    Flat(Matrix),
    /// Column by column, as [`Mat4`] is.
    Deep([f32; 16]),
}

impl Map {
    pub fn of(m: &Mat4) -> Map {
        to_2d(m).map_or_else(|| Map::Deep(m.map(|v| v as f32)), Map::Flat)
    }

    pub fn mat4(&self) -> Mat4 {
        match self {
            Map::Flat(m) => from_2d(*m),
            Map::Deep(m) => m.map(f64::from),
        }
    }

    /// First `inner`, then `self`.
    pub fn then(&self, inner: &Map) -> Map {
        match (self, inner) {
            (Map::Flat(a), Map::Flat(b)) => Map::Flat(concat(*a, *b)),
            _ => Map::of(&mul4(&self.mat4(), &inner.mat4())),
        }
    }

    /// As it is drawn on the plane it is seen on.
    pub fn flattened(&self) -> Map {
        let Map::Deep(m) = self else { return *self };
        let mut m = m.map(f64::from);
        for i in [2, 6, 8, 9, 11, 14] {
            m[i] = 0.0;
        }
        m[10] = 1.0;
        if m[3] == 0.0 && m[7] == 0.0 && m[15] > 0.0 {
            let w = m[15];
            [0, 1, 4, 5, 12, 13, 15].iter().for_each(|&i| m[i] /= w);
        }
        Map::of(&m)
    }

    /// The back of the box is in front (CSS Transforms 2 §4.3): what stands out
    /// of it, at z = 1, goes the other way.
    pub fn faces_away(&self) -> bool {
        let Map::Deep(m) = self else { return false };
        let m = m.map(f64::from);
        let minor = |r: [usize; 3], c: [usize; 3]| {
            let at = |i: usize, j: usize| m[c[j] * 4 + r[i]];
            at(0, 0) * (at(1, 1) * at(2, 2) - at(1, 2) * at(2, 1))
                - at(0, 1) * (at(1, 0) * at(2, 2) - at(1, 2) * at(2, 0))
                + at(0, 2) * (at(1, 0) * at(2, 1) - at(1, 1) * at(2, 0))
        };
        let row = |r: [usize; 3]| {
            [minor(r, [1, 2, 3]), minor(r, [0, 2, 3]), minor(r, [0, 1, 3]), minor(r, [0, 1, 2])]
        };
        let n = row([1, 2, 3]);
        let det = m[0] * n[0] - m[4] * n[1] + m[8] * n[2] - m[12] * n[3];
        minor([0, 1, 3], [0, 1, 3]) * det < 0.0
    }

    /// Where the point (x, y) of the plane goes: x, y and z times w, and w.
    fn at(&self, x: f32, y: f32) -> [f64; 4] {
        let (x, y) = (f64::from(x), f64::from(y));
        match self {
            Map::Flat(m) => {
                let m = m.map(f64::from);
                [m[0] * x + m[2] * y + m[4], m[1] * x + m[3] * y + m[5], 0.0, 1.0]
            }
            Map::Deep(m) => std::array::from_fn(|i| {
                f64::from(m[i]) * x + f64::from(m[4 + i]) * y + f64::from(m[12 + i])
            }),
        }
    }

    /// The outline of `r` as it is seen, without what is behind the eye: a point
    /// is x, y and how near it is.
    pub fn outline(&self, r: Rect) -> Vec<[f64; 3]> {
        let (x, y) = (r.x + r.width, r.y + r.height);
        let corners = [(r.x, r.y), (x, r.y), (x, y), (r.x, y)].map(|(x, y)| self.at(x, y));
        let mut out = Vec::with_capacity(5);
        for (i, a) in corners.iter().enumerate() {
            let b = &corners[(i + 1) % 4];
            let mut put = |p: [f64; 4]| out.push([p[0] / p[3], p[1] / p[3], p[2] / p[3]]);
            if a[3] >= NEAR {
                put(*a);
            }
            if (a[3] >= NEAR) != (b[3] >= NEAR) {
                let t = (NEAR - a[3]) / (b[3] - a[3]);
                let mut p: [f64; 4] = std::array::from_fn(|k| a[k] + (b[k] - a[k]) * t);
                p[3] = NEAR;
                put(p);
            }
        }
        out
    }

    /// The box around `r` as it is seen.
    pub fn rect(&self, r: Rect) -> Rect {
        if let Map::Flat(m) = self {
            return crate::rects::transformed(*m, r);
        }
        let (mut lo, mut hi) = ([f64::INFINITY; 2], [f64::NEG_INFINITY; 2]);
        for p in self.outline(r) {
            (0..2).for_each(|i| (lo[i], hi[i]) = (lo[i].min(p[i]), hi[i].max(p[i])));
        }
        if lo[0] > hi[0] {
            return Rect::default(); // all of it is behind the eye
        }
        let (x, y) = (lo[0] as f32, lo[1] as f32);
        Rect { x, y, width: (hi[0] - lo[0]) as f32, height: (hi[1] - lo[1]) as f32 }
    }

    /// The point of the box that is seen at `at`, and how near it is.
    pub fn back(&self, at: (f32, f32)) -> Option<((f32, f32), f64)> {
        if let Map::Flat(m) = self {
            return crate::rects::untransform(*m, at).map(|p| (p, 0.0));
        }
        let i = invert3(&self.plane())?;
        let (x, y) = (f64::from(at.0), f64::from(at.1));
        let [px, py, q] = std::array::from_fn(|r| i[r * 3] * x + i[r * 3 + 1] * y + i[r * 3 + 2]);
        if q <= 0.0 {
            return None; // behind the eye
        }
        let p = ((px / q) as f32, (py / q) as f32);
        let [_, _, z, w] = self.at(p.0, p.1);
        Some((p, z / w))
    }

    /// The inverse of [`plane`](Self::plane).
    pub fn of_plane(m: &[f64; 9]) -> Map {
        let [a, b, c, d, e, f, g, h, i] = *m;
        Map::of(&[a, d, 0.0, g, b, e, 0.0, h, 0.0, 0.0, 1.0, 0.0, c, f, 0.0, i])
    }

    /// Row by row, where (x, y, 1) of the plane goes: x and y times w, and w.
    pub fn plane(&self) -> [f64; 9] {
        let m = self.mat4();
        [m[0], m[4], m[12], m[1], m[5], m[13], m[3], m[7], m[15]]
    }
}

/// The inverse of a 3 × 3 matrix, row by row; none when it flattens all.
pub fn invert3(m: &[f64; 9]) -> Option<[f64; 9]> {
    let [a, b, c, d, e, f, g, h, i] = *m;
    let (x, y, z) = (e * i - f * h, f * g - d * i, d * h - e * g);
    let det = a * x + b * y + c * z;
    // Seen from the side, but for rounding: 1px² of it is next to nothing.
    if !det.is_finite() || det.abs() <= 1e-7 * (g.abs() + h.abs() + i.abs()).powi(3) {
        return None;
    }
    let (p, q, r) = (c * h - b * i, a * i - c * g, b * g - a * h);
    let (s, t, u) = (b * f - c * e, c * d - a * f, a * e - b * d);
    Some([x, p, s, y, q, t, z, r, u].map(|v| v / det))
}

/// `transform` with `translate`, `rotate` and `scale` about the origin, for the
/// border box `bb`: `None` when all of it stays in the plane.
pub(crate) fn in_space(style: &ComputedStyle, bb: &Rect) -> Option<Map> {
    let own = style.individual_transform.as_deref().copied().unwrap_or_default();
    let third = own.translate_z.is_some() || own.rotate_axis.is_some() || own.scale_z.is_some();
    if !third && !style.transform.iter().any(|f| matches!(f, TransformFn::Space(_))) {
        return None;
    }
    let size = (bb.width, bb.height);
    let far = own.translate_z.unwrap_or(0.0);
    let translate = own.translate.map(|(x, y)| SpaceFn::Translate(x, y, far));
    let rotate = own.rotate.map(|a| SpaceFn::Rotate(own.rotate_axis.unwrap_or([0.0, 0.0, 1.0]), a));
    let scale = own.scale.map(|(x, y)| SpaceFn::Scale(x, y, own.scale_z.unwrap_or(1.0)));
    let own = [translate, rotate, scale].into_iter().flatten();
    let m = own.fold(IDENTITY4, |m, f| mul4(&m, &f.matrix(size)));
    let m = mul4(&m, &matrix4(&style.transform, size));
    let x = bb.x + style.transform_origin.0.resolve(bb.width);
    let y = bb.y + style.transform_origin.1.resolve(bb.height);
    let z = style.space.as_ref().map_or(0.0, |s| s.origin_z);
    Some(Map::of(&about((x, y, z), &m)))
}

/// `m` about a point.
fn about((x, y, z): (f32, f32, f32), m: &Mat4) -> Mat4 {
    mul4(&mul4(&translate4(x, y, z), m), &translate4(-x, -y, -z))
}

/// The element of `b` can be transformed: it is a box, and not of a part of a line.
fn of_element(b: &LayoutBox) -> bool {
    use BoxKind::{AnonymousBlock, InlineBox, LineBox, TextRun};
    !matches!(b.style, BoxStyleRef::Anonymous(_))
        && !matches!(b.kind, LineBox | AnonymousBlock | TextRun | InlineBox)
}

/// What is directly in `b` is in one space with it.
pub fn preserves_3d(b: &LayoutBox, styled: &StyledTree) -> bool {
    of_element(b)
        && b.own_style(styled).is_some_and(|s| s.preserves_3d())
        && b.overflow(styled).visible()
}

/// The `perspective` of `b`, for what is directly in it.
pub fn lens(b: &LayoutBox, styled: &StyledTree, scrolled: (f32, f32)) -> Option<Map> {
    let s = b.own_style(styled).filter(|_| of_element(b))?;
    let d = s.perspective()?;
    let bb = b.dimensions.border_box();
    let (x, y) = s.space.as_ref()?.perspective_origin;
    let (x, y) = (bb.x + x.resolve(bb.width), bb.y + y.resolve(bb.height));
    Some(Map::of(&about((x + scrolled.0, y + scrolled.1, 0.0), &perspective4(d))))
}

/// Where a box is: `space` takes it to the plane all of its 3D rendering context
/// (CSS Transforms 2 §4.1) is seen on, `plane` that to the page. `None`: there.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Place {
    pub plane: Option<Map>,
    pub space: Option<Map>,
}

fn then(a: Option<Map>, b: Option<Map>) -> Option<Map> {
    match (a, b) {
        (Some(a), Some(b)) => Some(a.then(&b)),
        (a, b) => a.or(b),
    }
}

impl Place {
    /// All of it.
    pub fn map(&self) -> Option<Map> {
        then(self.plane, self.space.map(|m| m.flattened()))
    }

    /// The point of the box that is seen at `page`, and how near it is among what
    /// is in one space with it.
    pub fn back(&self, page: (f32, f32)) -> Option<((f32, f32), f64)> {
        let at = self.plane.map_or(Some(page), |m| m.back(page).map(|p| p.0))?;
        self.space.map_or(Some((at, 0.0)), |m| m.back(at))
    }

    /// Of what `m` moves in it.
    pub fn moved(self, m: Map) -> Place {
        match self.space {
            Some(s) => Place { space: Some(s.then(&m)), ..self },
            None if matches!(m, Map::Flat(_)) => Place { plane: then(self.plane, Some(m)), ..self },
            None => Place { space: Some(m), ..self },
        }
    }

    /// Of what is directly in `b`, which is here.
    pub fn inside(self, b: &LayoutBox, styled: &StyledTree) -> Place {
        let lens = lens(b, styled, (0.0, 0.0));
        if preserves_3d(b, styled) {
            return Place { space: then(self.space, lens), ..self };
        }
        if self.space.is_none() && lens.is_none() || !of_element(b) {
            return self;
        }
        Place { plane: self.map(), space: lens }
    }

    /// Of the box `b` in it.
    pub fn of(self, b: &LayoutBox, styled: &StyledTree) -> Place {
        transform_of(b, styled).map_or(self, |m| self.moved(m))
    }

    /// `b` is here and shows its back, which it hides.
    pub fn hides(&self, b: &LayoutBox, styled: &StyledTree) -> bool {
        self.space.is_some_and(|m| m.faces_away())
            && b.own_style(styled).is_some_and(|s| s.backface_visibility_hidden)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_map_goes_there_and_back() {
        let turn = SpaceFn::Rotate([0.0, 1.0, 0.0], 60f32.to_radians()).matrix((0.0, 0.0));
        let m = Map::of(&about((50.0, 50.0, 0.0), &mul4(&perspective4(200.0), &turn)));
        let r = Rect { x: 0.0, y: 0.0, width: 100.0, height: 100.0 };
        let [left, right] = [m.outline(r)[0], m.outline(r)[1]];
        // The left side comes nearer: it is taller, and more than half of the width.
        assert!(left[1] < 0.0 && right[1] > 0.0 && left[2] > right[2], "{left:?} {right:?}");
        let ((x, y), _) = m.back((right[0] as f32, right[1] as f32)).unwrap();
        assert!((x - 100.0).abs() < 1e-2 && y.abs() < 1e-2, "{x} {y}");
        assert!(!m.faces_away() && Map::of(&mul4(&m.mat4(), &turn)).faces_away());
        // On its plane it is seen as before.
        assert_eq!(m.flattened().rect(r), m.rect(r));
        // From the side there is nothing to see; behind the eye neither.
        let side = SpaceFn::Rotate([0.0, 1.0, 0.0], 90f32.to_radians()).matrix((0.0, 0.0));
        assert_eq!(Map::of(&side).back((0.0, 0.0)), None);
        let near = Map::of(&mul4(&perspective4(100.0), &translate4(0.0, 0.0, 150.0)));
        assert_eq!((near.outline(r), near.back((50.0, 50.0))), (Vec::new(), None));
    }
}
