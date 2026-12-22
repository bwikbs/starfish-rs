//! E148-M1: transforms in space (CSS Transforms 2): the functions that leave the
//! plane and 4 × 4 matrices.

use crate::{LengthPct, TransformFn};

/// Column by column: the point (x, y, z, 1) goes to x·m[0..4] + y·m[4..8] + ….
pub type Mat4 = [f64; 16];

pub const IDENTITY4: Mat4 =
    [1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0];

/// A transform function in space; one that stays in the plane is one of the
/// others of [`TransformFn`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum SpaceFn {
    Translate(LengthPct, LengthPct, f32),
    Scale(f32, f32, f32),
    /// An axis of any length, and an angle in radians.
    Rotate([f32; 3], f32),
    /// From how far one looks, in px; infinite: `perspective(none)`.
    Perspective(f32),
    Matrix([f32; 16]),
}

/// The properties next to `transform` that only boxes in space, or SVG content,
/// have.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Space {
    pub perspective: Option<f32>,
    pub perspective_origin: (LengthPct, LengthPct),
    /// The third value of `transform-origin`.
    pub origin_z: f32,
    pub transform_box: TransformBox,
}

impl Default for Space {
    fn default() -> Self {
        let center = LengthPct::Percent(50.0);
        Space {
            perspective: None,
            perspective_origin: (center, center),
            origin_z: 0.0,
            transform_box: TransformBox::ViewBox,
        }
    }
}

/// `transform-box`. A CSS box has no other box than its border box but `ContentBox`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TransformBox {
    ContentBox,
    BorderBox,
    FillBox,
    StrokeBox,
    ViewBox,
}

/// The sine and cosine of an angle; exact for quarters of a turn, which an angle
/// in radians is not.
pub fn sin_cos(angle: f32) -> (f32, f32) {
    let (s, c) = angle.sin_cos();
    let whole = |v: f32| if (v - v.round()).abs() < 1e-6 { v.round() } else { v };
    // (Near ±1 a sine or cosine is much closer than the angle is.)
    if s.abs() < 1e-6 || c.abs() < 1e-6 { (whole(s), whole(c)) } else { (s, c) }
}

/// First `b`, then `a`.
pub fn mul4(a: &Mat4, b: &Mat4) -> Mat4 {
    std::array::from_fn(|i| (0..4).map(|k| a[k * 4 + i % 4] * b[i / 4 * 4 + k]).sum())
}

/// `[a, b, c, d, e, f]` in space.
pub fn from_2d(m: [f32; 6]) -> Mat4 {
    let [a, b, c, d, e, f] = m.map(f64::from);
    [a, b, 0.0, 0.0, c, d, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, e, f, 0.0, 1.0]
}

/// `m` as a matrix of the plane, if it is one.
pub fn to_2d(m: &Mat4) -> Option<[f32; 6]> {
    let flat = (0..16).all(|i| matches!(i, 0 | 1 | 4 | 5 | 12 | 13) || m[i] == IDENTITY4[i]);
    flat.then(|| [m[0], m[1], m[4], m[5], m[12], m[13]].map(|v| v as f32))
}

/// What things at a distance of `d` px from the eye look like; one closer than
/// 1px is at 1px (CSS Transforms 2 §9).
pub fn perspective4(d: f32) -> Mat4 {
    let mut m = IDENTITY4;
    m[11] = -1.0 / f64::from(d.max(1.0));
    m
}

pub fn translate4(x: f32, y: f32, z: f32) -> Mat4 {
    let mut m = IDENTITY4;
    m[12..15].copy_from_slice(&[x, y, z].map(f64::from));
    m
}

impl SpaceFn {
    /// Its matrix; percentages are of `size`.
    pub fn matrix(&self, size: (f32, f32)) -> Mat4 {
        match *self {
            SpaceFn::Translate(x, y, z) => translate4(x.resolve(size.0), y.resolve(size.1), z),
            SpaceFn::Scale(x, y, z) => {
                let mut m = IDENTITY4;
                (m[0], m[5], m[10]) = (x.into(), y.into(), z.into());
                m
            }
            SpaceFn::Perspective(d) => perspective4(d),
            SpaceFn::Matrix(m) => m.map(f64::from),
            SpaceFn::Rotate(axis, angle) => {
                let [x, y, z] = axis.map(f64::from);
                let len = (x * x + y * y + z * z).sqrt();
                if len == 0.0 || !len.is_finite() {
                    return IDENTITY4;
                }
                let (x, y, z) = (x / len, y / len, z / len);
                let (s, c) = match sin_cos(angle) {
                    (s, c) if s == 0.0 || c == 0.0 => (s.into(), c.into()),
                    _ => f64::from(angle).sin_cos(),
                };
                let t = 1.0 - c;
                [
                    t * x * x + c, t * x * y + s * z, t * x * z - s * y, 0.0,
                    t * x * y - s * z, t * y * y + c, t * y * z + s * x, 0.0,
                    t * x * z + s * y, t * y * z - s * x, t * z * z + c, 0.0,
                    0.0, 0.0, 0.0, 1.0,
                ]
            }
        }
    }

    /// `self`, or the function of the plane it is.
    pub(crate) fn plain(self) -> TransformFn {
        match self {
            SpaceFn::Translate(x, y, 0.0) => TransformFn::Translate(x, y),
            SpaceFn::Scale(x, y, 1.0) => TransformFn::Scale(x, y),
            SpaceFn::Rotate([0.0, 0.0, z], a) if z != 0.0 => TransformFn::Rotate(a * z.signum()),
            SpaceFn::Matrix(m) => match to_2d(&m.map(f64::from)) {
                Some(m) => TransformFn::Matrix(m),
                None => TransformFn::Space(self),
            },
            _ => TransformFn::Space(self),
        }
    }

    /// The function of space that `f` is.
    pub(crate) fn of(f: &TransformFn) -> Option<SpaceFn> {
        Some(match *f {
            TransformFn::Translate(x, y) => SpaceFn::Translate(x, y, 0.0),
            TransformFn::Scale(x, y) => SpaceFn::Scale(x, y, 1.0),
            TransformFn::Rotate(a) => SpaceFn::Rotate([0.0, 0.0, 1.0], a),
            TransformFn::Matrix(m) => SpaceFn::Matrix(from_2d(m).map(|v| v as f32)),
            TransformFn::Skew(..) => return None,
            TransformFn::Space(s) => s,
        })
    }

    fn identity(&self) -> SpaceFn {
        let zero = LengthPct::Px(0.0);
        match *self {
            SpaceFn::Translate(..) => SpaceFn::Translate(zero, zero, 0.0),
            SpaceFn::Scale(..) => SpaceFn::Scale(1.0, 1.0, 1.0),
            SpaceFn::Rotate(axis, _) => SpaceFn::Rotate(axis, 0.0),
            SpaceFn::Perspective(_) => SpaceFn::Perspective(f32::INFINITY),
            SpaceFn::Matrix(_) => SpaceFn::Matrix(IDENTITY4.map(|v| v as f32)),
        }
    }
}

/// The matrix of a whole list; percentages are of `size`.
pub fn matrix4(fns: &[TransformFn], size: (f32, f32)) -> Mat4 {
    fns.iter().fold(IDENTITY4, |m, f| {
        let n = match (f, SpaceFn::of(f)) {
            (TransformFn::Skew(x, y), _) => from_2d([1.0, y.tan(), x.tan(), 1.0, 0.0, 0.0]),
            (_, Some(s)) => s.matrix(size),
            _ => IDENTITY4,
        };
        mul4(&m, &n)
    })
}

/// Between two lists of which one leaves the plane; `None` when neither does.
// shortcut: lists with other functions are mixed entry by entry of their
// matrices, percentages left out; decompose them (CSS Transforms 2 §13) when a
// page animates from one to the other.
pub(crate) fn lerp(a: &[TransformFn], b: &[TransformFn], t: f32) -> Option<Vec<TransformFn>> {
    if !a.iter().chain(b).any(|f| matches!(f, TransformFn::Space(_))) {
        return None;
    }
    let pair = |i: usize| {
        let (x, y) = (a.get(i).and_then(SpaceFn::of), b.get(i).and_then(SpaceFn::of));
        let x = x.or_else(|| y.filter(|_| i >= a.len()).map(|f| f.identity()))?;
        let y = y.or_else(|| Some(x.identity()).filter(|_| i >= b.len()))?;
        mix(x, y, t).map(SpaceFn::plain)
    };
    let each: Option<Vec<TransformFn>> = (0..a.len().max(b.len())).map(pair).collect();
    Some(each.unwrap_or_else(|| {
        let (a, b) = (matrix4(a, (0.0, 0.0)), matrix4(b, (0.0, 0.0)));
        let m = std::array::from_fn(|i| crate::interpolate::lerp_f32(a[i] as f32, b[i] as f32, t));
        vec![SpaceFn::Matrix(m).plain()]
    }))
}

fn mix(a: SpaceFn, b: SpaceFn, t: f32) -> Option<SpaceFn> {
    use crate::interpolate::{lerp_f32 as l, lerp_lengthpct};
    Some(match (a, b) {
        (SpaceFn::Translate(x, y, z), SpaceFn::Translate(x2, y2, z2)) => {
            SpaceFn::Translate(lerp_lengthpct(x, x2, t), lerp_lengthpct(y, y2, t), l(z, z2, t))
        }
        (SpaceFn::Scale(x, y, z), SpaceFn::Scale(x2, y2, z2)) => {
            SpaceFn::Scale(l(x, x2, t), l(y, y2, t), l(z, z2, t))
        }
        (SpaceFn::Rotate(p, a), SpaceFn::Rotate(q, b)) => rotation(unit(p), a, unit(q), b, t),
        (SpaceFn::Perspective(a), SpaceFn::Perspective(b)) => {
            let near = l(1.0 / a.max(1.0), 1.0 / b.max(1.0), t);
            SpaceFn::Perspective(if near > 0.0 { 1.0 / near } else { f32::INFINITY })
        }
        (SpaceFn::Matrix(a), SpaceFn::Matrix(b)) => {
            SpaceFn::Matrix(std::array::from_fn(|i| l(a[i], b[i], t)))
        }
        _ => return None,
    })
}

fn unit(v: [f32; 3]) -> [f32; 3] {
    let len = v.iter().map(|c| c * c).sum::<f32>().sqrt();
    if len > 0.0 && len.is_finite() { v.map(|c| c / len) } else { [0.0, 0.0, 1.0] }
}

/// CSS Transforms 2 §12: about one axis the angle changes, else the way between
/// the two (as quaternions) is taken.
fn rotation(p: [f32; 3], a: f32, q: [f32; 3], b: f32, t: f32) -> SpaceFn {
    let dot: f32 = (0..3).map(|i| p[i] * q[i]).sum();
    if dot > 1.0 - 1e-5 || a == 0.0 || b == 0.0 {
        let axis = if a == 0.0 { q } else { p };
        return SpaceFn::Rotate(axis, crate::interpolate::lerp_f32(a, b, t));
    }
    let quaternion = |v: [f32; 3], a: f32| {
        let (s, c) = (f64::from(a) / 2.0).sin_cos();
        [f64::from(v[0]) * s, f64::from(v[1]) * s, f64::from(v[2]) * s, c]
    };
    let (m, n) = (quaternion(p, a), quaternion(q, b));
    let cos = (0..4).map(|i| m[i] * n[i]).sum::<f64>().clamp(-1.0, 1.0);
    let (n, cos) = if cos < 0.0 { (n.map(|v| -v), -cos) } else { (n, cos) };
    let (angle, t) = (cos.acos(), f64::from(t));
    let (x, y) = match angle.sin() {
        s if s > 1e-6 => (((1.0 - t) * angle).sin() / s, (t * angle).sin() / s),
        _ => (1.0 - t, t),
    };
    let r: [f64; 4] = std::array::from_fn(|i| x * m[i] + y * n[i]);
    let angle = 2.0 * r[3].clamp(-1.0, 1.0).acos();
    SpaceFn::Rotate([r[0] as f32, r[1] as f32, r[2] as f32], angle as f32)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn functions_of_space_mix_as_they_turn() {
        let y = [0.0, 1.0, 0.0];
        let turn = |deg: f32| TransformFn::Space(SpaceFn::Rotate(y, deg.to_radians()));
        // A card in the middle of its turn stands on its edge.
        assert_eq!(lerp(&[turn(0.0)], &[turn(180.0)], 0.5), Some(vec![turn(90.0)]));
        // `none` is no turn, also where a move goes with it.
        let there = [TransformFn::Translate(LengthPct::Px(8.0), LengthPct::Px(0.0)), turn(60.0)];
        let half = [TransformFn::Translate(LengthPct::Px(4.0), LengthPct::Px(0.0)), turn(30.0)];
        assert_eq!(lerp(&[], &there, 0.5), Some(half.to_vec()));
        assert_eq!(lerp(&there[..1], &half[..1], 0.5), None);
        // Another axis: half of a quarter turn about x and one about y.
        let x = TransformFn::Space(SpaceFn::Rotate([1.0, 0.0, 0.0], 90f32.to_radians()));
        let m = matrix4(&lerp(&[x], &[turn(90.0)], 0.5).unwrap(), (0.0, 0.0));
        assert!((m[0] - m[5]).abs() < 1e-6 && m[0] > 0.5 && m[0] < 1.0, "{m:?}");
    }

    #[test]
    fn four_eighths_of_a_turn_are_a_half() {
        let one = TransformFn::Space(SpaceFn::Rotate([1.0, 0.0, 0.0], 45f32.to_radians()));
        let m = matrix4(&[one; 4], (0.0, 0.0));
        let want = SpaceFn::Scale(1.0, -1.0, -1.0).matrix((0.0, 0.0));
        assert!(m.iter().zip(want).all(|(a, b)| (a - b).abs() < 1e-6), "{m:?}");
    }
}
