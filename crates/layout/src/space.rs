//! E148-M1: where a transform takes the points of a box, in the plane or in
//! space (CSS Transforms 2). Paint, hit testing, `getBoundingClientRect` and the
//! scrollable overflow all ask here.

use starfish_style::{from_2d, matrix4, mul4, perspective4, to_2d, translate4, TransformFn};
use starfish_dom::Document;
use starfish_style::{ComputedStyle, Display, Mat4, SpaceFn, StyledTree, IDENTITY4};

use crate::boxtree::{BoxKind, BoxStyleRef, LayoutBox};
use crate::dimensions::Rect;
use crate::rects::{concat, transform_about, transform_of, Matrix};

/// Nearer to the eye than this (`w`, 1 being where the page is) nothing is seen.
const NEAR: f64 = 1.0 / 1024.0;

/// A `w` as small as this is 0 but for rounding: just beside the eye.
const NONE: f64 = 1e-6;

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
        if m[3] == 0.0 && m[7] == 0.0 && m[15] > NONE {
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

    /// The box around what is seen of `r`; it can be without an end where `r` goes
    /// past the eye.
    pub fn seen(&self, r: Rect) -> Rect {
        match self {
            Map::Flat(m) => crate::rects::transformed(*m, r),
            _ => around(self.outline(r).iter().map(|p| [p[0], p[1]])),
        }
    }

    /// The box around the corners of `r`, for scripts and the scrollable overflow.
    /// As in Chrome (not in CSS Transforms 2 §9) one behind the eye is where the
    /// division puts it, on the other side, so this has an end.
    pub fn rect(&self, r: Rect) -> Rect {
        if let Map::Flat(m) = self {
            return crate::rects::transformed(*m, r);
        }
        let (x, y) = (r.x + r.width, r.y + r.height);
        let corners = [(r.x, r.y), (x, r.y), (x, y), (r.x, y)];
        around(corners.into_iter().map(|(x, y)| {
            let [x, y, _, w] = self.at(x, y);
            // (Not divided, it is a way from the place of the box.)
            if w.abs() < NONE {
                return [f64::from(r.x) + x, f64::from(r.y) + y];
            }
            [x / w, y / w]
        }))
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

/// The box around some points; empty without any.
fn around(points: impl Iterator<Item = [f64; 2]>) -> Rect {
    let (mut lo, mut hi) = ([f64::INFINITY; 2], [f64::NEG_INFINITY; 2]);
    for p in points {
        (0..2).for_each(|i| (lo[i], hi[i]) = (lo[i].min(p[i]), hi[i].max(p[i])));
    }
    if lo[0] > hi[0] {
        return Rect::default();
    }
    let (x, y) = (lo[0] as f32, lo[1] as f32);
    Rect { x, y, width: (hi[0] - lo[0]) as f32, height: (hi[1] - lo[1]) as f32 }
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

/// `transform` with `translate`, `rotate` and `scale` about the point (x, y), for
/// the border box `bb`: `None` when all of it stays in the plane.
pub(crate) fn in_space(style: &ComputedStyle, (x, y): (f32, f32), bb: &Rect) -> Option<Map> {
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
    let z = style.space.as_ref().map_or(0.0, |s| s.origin_z);
    Some(Map::of(&about((x, y, z), &m)))
}

/// E148-M4: whether the style `s` moves its SVG element, which has a `transform`
/// attribute or not.
pub fn moves_svg(s: &ComputedStyle, attr: bool) -> bool {
    let own = s.transform_declared || !s.transform.is_empty() || s.individual_transform.is_some();
    own || s.transform_origin_declared && attr
}

/// E148-M4: what an SVG element with the style `s` is moved by: its `transform`,
/// declared or that of the attribute, and `translate`, `rotate` and `scale`, about
/// its origin; percentages are of the box `bb`.
pub fn svg_transform(s: &ComputedStyle, bb: &Rect, attr: Option<Matrix>) -> Matrix {
    let (x, y) = match s.transform_origin_declared {
        true => (s.transform_origin.0.resolve(bb.width), s.transform_origin.1.resolve(bb.height)),
        false => (0.0, 0.0),
    };
    let (x, y) = (bb.x + x, bb.y + y);
    // (A picture has no depth: what `perspective()` does to it is left out.)
    let m = transform_about(s, (x, y), bb).flattened().plane().map(|v| v as f32);
    let own = [m[0], m[3], m[1], m[4], m[2], m[5]];
    match attr.filter(|_| !s.transform_declared && s.transform.is_empty()) {
        None => own,
        Some(attr) => {
            let by = |x, y| [1.0, 0.0, 0.0, 1.0, x, y];
            concat(own, concat(concat(by(x, y), attr), by(-x, -y)))
        }
    }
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

/// `b` is the box of an element: an inline one is no box to transform, but stands
/// between those around and in it.
fn has_element(b: &LayoutBox) -> bool {
    of_element(b) || b.kind == BoxKind::InlineBox && !matches!(b.style, BoxStyleRef::Anonymous(_))
}

/// The parent of `b` is an inline element, so `b` is not in the space of the block
/// around that: `perspective` and `preserve-3d` are for children only.
pub fn in_inline(b: &LayoutBox, styled: &StyledTree, doc: &Document) -> bool {
    let BoxStyleRef::Node(n) = b.style else { return false };
    let up = std::iter::successors(doc.parent(n), |&n| doc.parent(n));
    let mut shown = up.filter_map(|n| styled.get(n)).filter(|s| s.display != Display::Contents);
    shown.next().is_some_and(|s| s.display == Display::Inline)
}

/// `b`, a child in a space, has a place of its own there: it is seen also when the
/// side of its parent that it is on is not.
pub fn has_plane(b: &LayoutBox, styled: &StyledTree) -> bool {
    let own = |s: &ComputedStyle| s.will_change_cb || s.backface_visibility_hidden;
    transform_of(b, styled).is_some()
        || preserves_3d(b, styled)
        || of_element(b) && b.own_style(styled).is_some_and(own)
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

    /// Of what is seen on the plane of the box, without what is around it in space.
    /// What is in another box in between is there: a child has the space of its
    /// parent, not of its containing block.
    pub fn flat(self) -> Place {
        Place { plane: self.map(), space: None }
    }

    /// The places of what is in `b`, which is at `self` and scrolled by `by`: in the
    /// flow, absolutely positioned and fixed; `around`: those around `b`.
    pub fn within(
        self,
        around: [Place; 3],
        b: &LayoutBox,
        styled: &StyledTree,
        by: (f32, f32),
    ) -> [Place; 3] {
        let mut inner = self.inside(b, styled);
        if by != (0.0, 0.0) {
            inner = inner.moved(Map::Flat([1.0, 0.0, 0.0, 1.0, -by.0, -by.1]));
        }
        let outer = |p: Place| if has_element(b) { p.flat() } else { p };
        let (absolute, fixed) = b.holds(styled);
        [
            inner,
            if absolute { inner } else { outer(around[1]) },
            if fixed { inner } else { outer(around[2]) },
        ]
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
        if self.space.is_none() && lens.is_none() || !has_element(b) {
            return self;
        }
        Place { plane: self.map(), space: lens }
    }

    /// Of the box `b` in it.
    // shortcut: without a `doc`, for the scrollable overflow, a block in an inline
    // element is taken for a child of the block around that.
    pub fn of(self, b: &LayoutBox, styled: &StyledTree, doc: Option<&Document>) -> Place {
        if self.space.is_some() && doc.is_some_and(|d| in_inline(b, styled, d)) {
            return self.flat().of(b, styled, None);
        }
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

    #[test]
    fn a_corner_beside_the_eye_is_not_divided() {
        // A door that is open, its edge at the eye but for rounding; as Chrome has it.
        let r = Rect { x: 0.0, y: 0.0, width: 300.0, height: 200.0 };
        let door = Rect { x: 20.0, y: 20.0, ..r };
        let turn = SpaceFn::Rotate([0.0, 1.0, 0.0], -90f32.to_radians()).matrix((0.0, 0.0));
        let turn = about((20.0, 120.0, 0.0), &turn);
        let eye = about((170.0, 120.0, 0.0), &perspective4(300.0));
        let door = Map::of(&mul4(&eye, &turn)).rect(door);
        let door = [door.x, door.y, door.width, door.height].map(f32::round);
        assert_eq!(door, [-130.0, -80.0, 150.0, 300.0]);
        // As far as that: all of it is there.
        let at = about((150.0, 100.0, 0.0), &perspective4(299.99997));
        let near = Map::of(&mul4(&at, &translate4(0.0, 0.0, 299.99997)));
        assert_eq!((near.rect(r).width, near.flattened().rect(r).width), (300.0, 300.0));
    }

    #[test]
    fn a_plane_past_the_eye_has_a_box_with_an_end() {
        let turn = SpaceFn::Rotate([1.0, 0.0, 0.0], 75f32.to_radians()).matrix((0.0, 0.0));
        let m = Map::of(&about((400.0, 500.0, 0.0), &mul4(&perspective4(200.0), &turn)));
        let r = Rect { x: -400.0, y: 200.0, width: 1600.0, height: 600.0 };
        // As Chrome has it, and what is painted: down to the end of any window.
        let b = m.rect(r);
        assert_eq!(((b.x + b.width).round(), (b.y + b.height).round()), (2182.0, 468.0));
        assert!(m.seen(r).height > 10_000.0);
    }
}
