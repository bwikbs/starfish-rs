//! Animatable-value interpolation (E17-M1). Simple per-type lerps used by the
//! `apply_animations` pass to resolve a static frame at a given time.

use crate::computed::{BoxShadow, ClipRadius, ClipShape, Corners, FilterFn};
use crate::computed::{Length, LengthPct, TextShadow, TransformFn};
use crate::SpaceFn; // E139-M22
use starfish_css::Rgba;

/// Linear interpolation of two `f32`s at fraction `t` (`t=0`→`a`, `t=1`→`b`).
pub(crate) fn lerp_f32(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

/// RGBA interpolation (incl. alpha).
pub(crate) fn lerp_rgba(a: Rgba, b: Rgba, t: f32) -> Rgba {
    mix_rgba(a, b, 1.0 - t, t)
}

/// So much of each colour, added, premultiplied (E139-M3: CSS Color 4 §12.3).
pub(crate) fn mix_rgba(a: Rgba, b: Rgba, wa: f32, wb: f32) -> Rgba {
    let (wa, wb) = (wa * a.a as f32, wb * b.a as f32);
    let alpha = (wa + wb).clamp(0.0, 255.0);
    let c = |a: u8, b: u8| match alpha > 0.0 {
        true => ((a as f32 * wa + b as f32 * wb) / alpha).round().clamp(0.0, 255.0) as u8,
        false => 0,
    };
    Rgba { r: c(a.r, b.r), g: c(a.g, b.g), b: c(a.b, b.b), a: alpha.round() as u8 }
}

/// The px and the percentage `l` adds up, if that is what it is.
fn parts(l: &Length) -> Option<(f32, f32)> {
    match *l {
        Length::Px(v) => Some((v, 0.0)),
        Length::Percent(p) => Some((0.0, p)),
        Length::Calc { px, percent } => Some((px, percent)),
        _ => None,
    }
}

/// Interpolate two [`Length`]s; a pair with `auto`, a content size or a
/// `min()` falls back to discrete (`b` if `t>=0.5`, else `a`).
pub(crate) fn lerp_length(a: &Length, b: &Length, t: f32) -> Length {
    match (a, b) {
        (Length::Px(x), Length::Px(y)) => Length::Px(lerp_f32(*x, *y, t)),
        (Length::Percent(x), Length::Percent(y)) => Length::Percent(lerp_f32(*x, *y, t)),
        _ => match (parts(a), parts(b)) {
            // E108-M9: as `0` to `100%`
            (Some((ax, ap)), Some((bx, bp))) => {
                Length::Calc { px: lerp_f32(ax, bx, t), percent: lerp_f32(ap, bp, t) }
            }
            _ if t >= 0.5 => b.clone(),
            _ => a.clone(),
        },
    }
}

/// Interpolate two [`LengthPct`]s (same rules as [`lerp_length`]). Used by
/// [`lerp_transform`]'s componentwise translate path (E17-M2).
pub(crate) fn lerp_lengthpct(a: LengthPct, b: LengthPct, t: f32) -> LengthPct {
    match (a, b) {
        (LengthPct::Px(x), LengthPct::Px(y)) => LengthPct::Px(lerp_f32(x, y, t)),
        (LengthPct::Percent(x), LengthPct::Percent(y)) => LengthPct::Percent(lerp_f32(x, y, t)),
        // E108-M9
        _ => {
            let ((ax, ap), (bx, bp)) = (a.parts(), b.parts());
            LengthPct::Calc { px: lerp_f32(ax, bx, t), percent: lerp_f32(ap, bp, t) }
        }
    }
}

/// Interpolate `border-radius` corner-wise (E17-M3): each of TL/TR/BR/BL lerps
/// independently as an `f32`.
pub(crate) fn lerp_radius(a: [f32; 4], b: [f32; 4], t: f32) -> [f32; 4] {
    [
        lerp_f32(a[0], b[0], t),
        lerp_f32(a[1], b[1], t),
        lerp_f32(a[2], b[2], t),
        lerp_f32(a[3], b[3], t),
    ]
}

/// Interpolate `box-shadow` (E17-M3). E95-M3: lists — the shorter list is
/// padded with transparent zero-shadows (taking the other side's `inset`), then
/// each pair's offsets/blur/spread lerp as floats (blur clamped to ≥ 0) and the
/// colour per channel. A pair with differing `inset` makes the whole value
/// discrete (CSS Backgrounds §7.2).
pub(crate) fn lerp_box_shadow(la: &[BoxShadow], lb: &[BoxShadow], t: f32) -> Vec<BoxShadow> {
    let zero = |inset| BoxShadow {
        offset_x: 0.0,
        offset_y: 0.0,
        blur: 0.0,
        spread: 0.0,
        color: Rgba {
            r: 0,
            g: 0,
            b: 0,
            a: 0,
        },
        inset,
    };
    let n = la.len().max(lb.len());
    let mut out = Vec::with_capacity(n);
    for i in 0..n {
        let (a, b) = match (la.get(i), lb.get(i)) {
            (Some(a), Some(b)) => (*a, *b),
            (Some(a), None) => (*a, zero(a.inset)),
            (None, Some(b)) => (zero(b.inset), *b),
            (None, None) => unreachable!(),
        };
        if a.inset != b.inset {
            return if t < 0.5 { la } else { lb }.to_vec();
        }
        out.push(BoxShadow {
            offset_x: lerp_f32(a.offset_x, b.offset_x, t),
            offset_y: lerp_f32(a.offset_y, b.offset_y, t),
            blur: lerp_f32(a.blur, b.blur, t).max(0.0),
            spread: lerp_f32(a.spread, b.spread, t),
            color: lerp_rgba(a.color, b.color, t),
            inset: a.inset,
        });
    }
    out
}

/// E138-M10: `None` if one does not turn into the other (CSS Shapes 1 §4).
pub(crate) fn mix_shapes(
    a: &Option<ClipShape>,
    b: &Option<ClipShape>,
    t: f32,
) -> Option<ClipShape> {
    use ClipShape::{Circle, Ellipse, EvenOdd, Mix, Path, Polygon, Shape, Url};
    let same = std::mem::discriminant::<ClipShape>;
    // E139-M15: there is nothing between radii that are keywords.
    let keyword = |s: &Option<ClipShape>| match s {
        Some(ClipShape::Circle { r, .. }) => !matches!(r, ClipRadius::Length(_)),
        Some(ClipShape::Ellipse { rx, ry, .. }) => {
            [rx, ry].iter().any(|r| !matches!(r, ClipRadius::Length(_)))
        }
        _ => false,
    };
    if keyword(a) || keyword(b) {
        return None;
    }
    match (a.as_ref()?, b.as_ref()?) {
        (Url(_), _) | (_, Url(_)) => None,
        (EvenOdd(a), EvenOdd(b)) => {
            let mixed = mix_shapes(&Some((**a).clone()), &Some((**b).clone()), t)?;
            Some(EvenOdd(Box::new(mixed)))
        }
        // E139-M15: one with more corners is another.
        (Polygon(a), Polygon(b)) if a.len() != b.len() => None,
        (a @ (Path(_) | Shape(_)), b @ (Path(_) | Shape(_))) => {
            Some(Mix(Box::new((a.clone(), b.clone(), t))))
        }
        // E212-M7: these are such a shape themselves, also when one of them has no size.
        (a @ (Circle { .. } | Ellipse { .. }), b) if same(a) == same(b) => between(a, b, t),
        (a, b) if same(a) == same(b) => Some(Mix(Box::new((a.clone(), b.clone(), t)))),
        _ => None,
    }
}

/// E139-M15: the shape `t` of the way from `a` to `b`, which a style is given
/// as; `None` where only their paths are mixed.
pub(crate) fn between(a: &ClipShape, b: &ClipShape, t: f32) -> Option<ClipShape> {
    use ClipShape::{Circle, Ellipse, Inset, Polygon};
    let len = |a: &LengthPct, b: &LengthPct| {
        let ((ax, ap), (bx, bp)) = (a.parts(), b.parts());
        LengthPct::Calc { px: lerp_f32(ax, bx, t), percent: lerp_f32(ap, bp, t) }
    };
    let radius = |a: &ClipRadius, b: &ClipRadius| {
        let (ClipRadius::Length(a), ClipRadius::Length(b)) = (a, b) else { return None };
        let (px, percent) = len(a, b).parts();
        // Not below 0, where that can be told.
        let below = px.min(percent) < 0.0 && px.max(percent) <= 0.0;
        let zero = LengthPct::Px(0.0);
        Some(ClipRadius::Length(if below { zero } else { LengthPct::Calc { px, percent } }))
    };
    Some(match (a, b) {
        (Circle { r, cx, cy }, Circle { r: r2, cx: x2, cy: y2 }) => {
            Circle { r: radius(r, r2)?, cx: len(cx, x2), cy: len(cy, y2) }
        }
        (Ellipse { rx, ry, cx, cy }, Ellipse { rx: r2, ry: s2, cx: x2, cy: y2 }) => {
            Ellipse { rx: radius(rx, r2)?, ry: radius(ry, s2)?, cx: len(cx, x2), cy: len(cy, y2) }
        }
        (Polygon(a), Polygon(b)) if a.len() == b.len() => {
            let points = a.iter().zip(b);
            Polygon(points.map(|(a, b)| (len(&a.0, &b.0), len(&a.1, &b.1))).collect())
        }
        (
            Inset { top, right, bottom, left, round },
            Inset { top: t2, right: r2, bottom: b2, left: l2, round: round2 },
        ) => {
            let none = Corners { px: [0.0; 4], pct: [0.0; 4], v: None };
            let corners = |a: &Corners, b: &Corners| {
                let mix = |a: [f32; 4], b: [f32; 4]| {
                    std::array::from_fn(|i| lerp_f32(a[i], b[i], t).max(0.0))
                };
                let own = |c: &Corners| c.v.as_deref().copied().unwrap_or([c.px, c.pct]);
                let (v, w) = (own(a), own(b));
                Corners {
                    px: mix(a.px, b.px),
                    pct: mix(a.pct, b.pct),
                    v: (a.v.is_some() || b.v.is_some())
                        .then(|| Box::new([mix(v[0], w[0]), mix(v[1], w[1])])),
                }
            };
            let round = (round.is_some() || round2.is_some()).then(|| {
                let of = |c: &Option<Box<Corners>>| c.as_deref().unwrap_or(&none).clone();
                Box::new(corners(&of(round), &of(round2)))
            });
            Inset {
                top: len(top, t2),
                right: len(right, r2),
                bottom: len(bottom, b2),
                left: len(left, l2),
                round,
            }
        }
        _ => return None,
    })
}

/// E108-M6: two `filter` lists (Filter Effects 1 §interpolation): function by
/// function where both have the same ones, the missing ones from their
/// identity; otherwise the one nearer `t`.
pub(crate) fn lerp_filter(la: &[FilterFn], lb: &[FilterFn], t: f32) -> Vec<FilterFn> {
    use FilterFn::*;
    let identity = |f: &FilterFn| match f {
        Blur(_) => Some(Blur(0.0)),
        Grayscale(_) => Some(Grayscale(0.0)),
        Sepia(_) => Some(Sepia(0.0)),
        Invert(_) => Some(Invert(0.0)),
        HueRotate(_) => Some(HueRotate(0.0)),
        Brightness(_) => Some(Brightness(1.0)),
        Contrast(_) => Some(Contrast(1.0)),
        Saturate(_) => Some(Saturate(1.0)),
        Opacity(_) => Some(Opacity(1.0)),
        DropShadow { color, .. } => Some(DropShadow { dx: 0.0, dy: 0.0, blur: 0.0, color: Rgba { a: 0, ..*color } }),
        Url(_) => None,
    };
    let pair = |a: &FilterFn, b: &FilterFn| {
        let l = |x: f32, y: f32| lerp_f32(x, y, t);
        // E139-M3: past the ends they stay what a function takes.
        let part = |x: f32, y: f32| l(x, y).clamp(0.0, 1.0);
        Some(match (a, b) {
            (Blur(x), Blur(y)) => Blur(l(*x, *y).max(0.0)),
            (Grayscale(x), Grayscale(y)) => Grayscale(part(*x, *y)),
            (Sepia(x), Sepia(y)) => Sepia(part(*x, *y)),
            (Invert(x), Invert(y)) => Invert(part(*x, *y)),
            (HueRotate(x), HueRotate(y)) => HueRotate(l(*x, *y)),
            (Brightness(x), Brightness(y)) => Brightness(l(*x, *y).max(0.0)),
            (Contrast(x), Contrast(y)) => Contrast(l(*x, *y).max(0.0)),
            (Saturate(x), Saturate(y)) => Saturate(l(*x, *y).max(0.0)),
            (Opacity(x), Opacity(y)) => Opacity(part(*x, *y)),
            (DropShadow { dx, dy, blur, color }, DropShadow { dx: x2, dy: y2, blur: b2, color: c2 }) => DropShadow {
                dx: l(*dx, *x2),
                dy: l(*dy, *y2),
                blur: l(*blur, *b2).max(0.0),
                color: lerp_rgba(*color, *c2, t),
            },
            _ => return None,
        })
    };
    let n = la.len().max(lb.len());
    let out: Option<Vec<FilterFn>> = (0..n)
        .map(|i| match (la.get(i), lb.get(i)) {
            (Some(a), Some(b)) => pair(a, b),
            (Some(a), None) => pair(a, &identity(a)?),
            (None, Some(b)) => pair(&identity(b)?, b),
            (None, None) => None,
        })
        .collect();
    out.unwrap_or_else(|| if t < 0.5 { la } else { lb }.to_vec())
}

/// The identity value of the same kind as `f` (E17-M2). Used to pad the shorter
/// transform list so both sides have the same length before interpolating.
fn identity_of(f: &TransformFn) -> TransformFn {
    match f {
        TransformFn::Translate(..) => {
            TransformFn::Translate(LengthPct::Px(0.0), LengthPct::Px(0.0))
        }
        TransformFn::Scale(..) => TransformFn::Scale(1.0, 1.0),
        TransformFn::Rotate(_) => TransformFn::Rotate(0.0),
        TransformFn::Skew(..) => TransformFn::Skew(0.0, 0.0),
        TransformFn::Matrix(_) => TransformFn::Matrix([1.0, 0.0, 0.0, 1.0, 0.0, 0.0]),
        TransformFn::Space(_) => TransformFn::Matrix([1.0, 0.0, 0.0, 1.0, 0.0, 0.0]), // E148-M1
    }
}

/// Multiply two 2D affine matrices in `[a,b,c,d,e,f]` (= tiny-skia `from_row`
/// `sx,ky,kx,sy,tx,ty`) layout: `r = x * y` (apply `y` to points first, then
/// `x`). Mirrors `Transform::pre_concat` used by `display.rs::compose_transform`.
fn mat_mul(x: [f32; 6], y: [f32; 6]) -> [f32; 6] {
    // x: sx=x[0] ky=x[1] kx=x[2] sy=x[3] tx=x[4] ty=x[5]
    [
        x[0] * y[0] + x[2] * y[1],
        x[1] * y[0] + x[3] * y[1],
        x[0] * y[2] + x[2] * y[3],
        x[1] * y[2] + x[3] * y[3],
        x[0] * y[4] + x[2] * y[5] + x[4],
        x[1] * y[4] + x[3] * y[5] + x[5],
    ]
}

/// One [`TransformFn`] → a `[a,b,c,d,e,f]` 2D affine, mirroring
/// `display.rs::fn_matrix` (from_row order `sx,ky,kx,sy,tx,ty`). Origin-free
/// (interpolation is origin-independent) and `Percent` translates fold to `0.0`
/// — style has no box dimensions (documented MVP limitation).
fn fn_affine(f: &TransformFn) -> [f32; 6] {
    let lp = |v: LengthPct| v.parts().0;
    match *f {
        TransformFn::Translate(x, y) => [1.0, 0.0, 0.0, 1.0, lp(x), lp(y)],
        TransformFn::Scale(sx, sy) => [sx, 0.0, 0.0, sy, 0.0, 0.0],
        TransformFn::Rotate(t) => [t.cos(), t.sin(), -t.sin(), t.cos(), 0.0, 0.0],
        TransformFn::Skew(ax, ay) => [1.0, ay.tan(), ax.tan(), 1.0, 0.0, 0.0],
        TransformFn::Matrix(m) => m,
        // E148-M1: seen from the front.
        TransformFn::Space(s) => {
            let m = s.matrix((0.0, 0.0));
            [m[0], m[1], m[4], m[5], m[12], m[13]].map(|v| v as f32)
        }
    }
}

/// Collapse a transform list to a single `[a,b,c,d,e,f]` affine by left-to-right
/// composition (`f1·f2·…·fn`), mirroring `display.rs::compose_transform` minus
/// the origin terms.
fn collapse(list: &[TransformFn]) -> [f32; 6] {
    let mut acc = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];
    for f in list {
        acc = mat_mul(acc, fn_affine(f));
    }
    acc
}

/// E139-M3: `a` and `b` accumulated (CSS Transforms 1 §12): function by
/// function where they have the same ones.
pub(crate) fn add_transform(a: &[TransformFn], b: &[TransformFn]) -> Option<Vec<TransformFn>> {
    use TransformFn::{Rotate, Scale, Skew, Translate};
    let sum = |a: LengthPct, b: LengthPct| {
        let ((ax, ap), (bx, bp)) = (a.parts(), b.parts());
        match (ap + bp == 0.0, ax + bx == 0.0) {
            (true, _) => LengthPct::Px(ax + bx),
            (_, true) => LengthPct::Percent(ap + bp),
            _ => LengthPct::Calc { px: ax + bx, percent: ap + bp },
        }
    };
    let n = a.len().max(b.len());
    let pair = |i: usize| match (a.get(i), b.get(i)) {
        (Some(a), Some(b)) => Some(match (*a, *b) {
            (Translate(ax, ay), Translate(bx, by)) => Translate(sum(ax, bx), sum(ay, by)),
            (Scale(ax, ay), Scale(bx, by)) => Scale(ax + bx - 1.0, ay + by - 1.0),
            (Rotate(a), Rotate(b)) => Rotate(a + b),
            (Skew(ax, ay), Skew(bx, by)) => Skew(ax + bx, ay + by),
            // E139-M22
            (a, b) => match (SpaceFn::of(&a)?, SpaceFn::of(&b)?) {
                (SpaceFn::Translate(ax, ay, az), SpaceFn::Translate(bx, by, bz)) => {
                    SpaceFn::Translate(sum(ax, bx), sum(ay, by), az + bz)
                }
                (SpaceFn::Scale(ax, ay, az), SpaceFn::Scale(bx, by, bz)) => {
                    SpaceFn::Scale(ax + bx - 1.0, ay + by - 1.0, az + bz - 1.0)
                }
                (SpaceFn::Rotate(v, a), SpaceFn::Rotate(w, b)) if v == w => {
                    SpaceFn::Rotate(v, a + b)
                }
                (SpaceFn::Perspective(a), SpaceFn::Perspective(b)) => {
                    SpaceFn::Perspective(1.0 / (1.0 / a + 1.0 / b))
                }
                _ => return None,
            }
            .plain(),
        }),
        (Some(f), None) | (None, Some(f)) => Some(*f),
        _ => None,
    };
    let pairs: Option<Vec<TransformFn>> = (0..n).map(pair).collect();
    // E139-M22: in space one after the other, as `add` has them.
    let space = |f: &TransformFn| matches!(f, TransformFn::Space(_));
    if pairs.is_none() && a.iter().chain(b).any(space) {
        return None;
    }
    pairs.or_else(|| {
        let (a, b) = (Parts::of(collapse(a))?, Parts::of(collapse(b))?);
        let sum = a.zip(&b, |a, b| a + b, |a, b| a + b - 1.0);
        Some(vec![TransformFn::Matrix(sum.matrix())])
    })
}

/// A 2D matrix taken apart (CSS Transforms 1 §12.3): translation, scale, angle
/// in degrees and what is left of it.
struct Parts {
    translate: [f32; 2],
    scale: [f32; 2],
    angle: f32,
    rest: [f32; 4],
}

impl Parts {
    /// `None` for a matrix that cannot be inverted.
    fn of([a, b, c, d, e, f]: [f32; 6]) -> Option<Parts> {
        let mut scale = [a.hypot(b), c.hypot(d)];
        let det = a * d - b * c;
        if det == 0.0 {
            return None;
        }
        if det < 0.0 {
            let k = if a < d { 0 } else { 1 };
            scale[k] = -scale[k];
        }
        let (a, b, c, d) = (a / scale[0], b / scale[0], c / scale[1], d / scale[1]);
        // What is left without the rotation of the first row.
        let (cs, sn) = (a, -b);
        let rest = [cs * a + sn * c, cs * b + sn * d, cs * c - sn * a, cs * d - sn * b];
        Some(Parts { translate: [e, f], scale, angle: b.atan2(a).to_degrees(), rest })
    }

    fn matrix(&self) -> [f32; 6] {
        let (sn, cs) = self.angle.to_radians().sin_cos();
        let ([x, y], [sx, sy]) = (self.translate, self.scale);
        let [m11, m12, m21, m22] = self.rest;
        let m = mat_mul([m11, m12, m21, m22, x, y], [cs, sn, -sn, cs, 0.0, 0.0]);
        mat_mul(m, [sx, 0.0, 0.0, sy, 0.0, 0.0])
    }

    fn zip(&self, o: &Parts, f: impl Fn(f32, f32) -> f32, unit: impl Fn(f32, f32) -> f32) -> Parts {
        let (p, q) = (self.rest, o.rest);
        Parts {
            translate: [f(self.translate[0], o.translate[0]), f(self.translate[1], o.translate[1])],
            scale: [unit(self.scale[0], o.scale[0]), unit(self.scale[1], o.scale[1])],
            angle: f(self.angle, o.angle),
            rest: [unit(p[0], q[0]), f(p[1], q[1]), f(p[2], q[2]), unit(p[3], q[3])],
        }
    }
}

/// Two matrices `t` apart (CSS Transforms 1 §12.3); one that cannot be
/// inverted turns at the middle.
fn lerp_matrix(ma: [f32; 6], mb: [f32; 6], t: f32) -> [f32; 6] {
    let (Some(mut a), Some(mut b)) = (Parts::of(ma), Parts::of(mb)) else {
        return if t < 0.5 { ma } else { mb };
    };
    // A flip of both axes is a half turn.
    if a.scale[0] < 0.0 && b.scale[1] < 0.0 || a.scale[1] < 0.0 && b.scale[0] < 0.0 {
        a.scale = a.scale.map(|s| -s);
        a.angle += if a.angle < 0.0 { 180.0 } else { -180.0 };
    }
    // The short way round.
    if (a.angle - b.angle).abs() > 180.0 {
        if a.angle > b.angle { a.angle -= 360.0 } else { b.angle -= 360.0 }
    }
    a.zip(&b, |a, b| lerp_f32(a, b, t), |a, b| lerp_f32(a, b, t)).matrix()
}

/// Interpolate two `transform` function lists at fraction `t` (E17-M2):
/// function by function as long as both have the same ones (the shorter list
/// goes on with the identity of the other's), E139-M3: the rest as a matrix.
pub(crate) fn lerp_transform(a: &[TransformFn], b: &[TransformFn], t: f32) -> Vec<TransformFn> {
    if let Some(v) = crate::space::lerp(a, b, t) {
        return v; // E148-M1
    }
    let n = a.len().max(b.len());
    let mut out = Vec::with_capacity(n);
    for i in 0..n {
        let x = a.get(i).copied().unwrap_or_else(|| identity_of(&b[i]));
        let y = b.get(i).copied().unwrap_or_else(|| identity_of(&a[i]));
        out.push(match (x, y) {
            (TransformFn::Translate(ax, ay), TransformFn::Translate(bx, by)) => {
                TransformFn::Translate(lerp_lengthpct(ax, bx, t), lerp_lengthpct(ay, by, t))
            }
            (TransformFn::Scale(asx, asy), TransformFn::Scale(bsx, bsy)) => {
                TransformFn::Scale(lerp_f32(asx, bsx, t), lerp_f32(asy, bsy, t))
            }
            (TransformFn::Rotate(ar), TransformFn::Rotate(br)) => {
                TransformFn::Rotate(lerp_f32(ar, br, t))
            }
            (TransformFn::Skew(aax, aay), TransformFn::Skew(bax, bay)) => {
                TransformFn::Skew(lerp_f32(aax, bax, t), lerp_f32(aay, bay, t))
            }
            (TransformFn::Matrix(a), TransformFn::Matrix(b)) => {
                TransformFn::Matrix(lerp_matrix(a, b, t))
            }
            _ => {
                let rest = |l: &[TransformFn]| collapse(l.get(i..).unwrap_or(&[]));
                out.push(TransformFn::Matrix(lerp_matrix(rest(a), rest(b), t)));
                break;
            }
        });
    }
    out
}

/// E139-M2: whether there is a way from `a` to `b`: function by function, or
/// as matrices that can be inverted.
pub(crate) fn mixes(a: &[TransformFn], b: &[TransformFn]) -> bool {
    // E139-M22: `space::lerp` always finds a way.
    if a.iter().chain(b).any(|f| matches!(f, TransformFn::Space(_))) {
        return true;
    }
    let kind = std::mem::discriminant::<TransformFn>;
    let same = a.iter().zip(b).take_while(|(a, b)| {
        kind(a) == kind(b) && !matches!(a, TransformFn::Matrix(_))
    });
    let n = same.count();
    let rest = |l: &[TransformFn]| Parts::of(collapse(&l[n..])).is_some();
    let matrix = |f: &TransformFn| matches!(f, TransformFn::Matrix(_));
    let plain = !a[n..].iter().chain(&b[n..]).any(matrix);
    plain && n == a.len().min(b.len()) || rest(a) && rest(b)
}

/// So much of each `text-shadow` list, added; a missing one is transparent.
pub(crate) fn mix_text_shadow(
    la: &[TextShadow],
    lb: &[TextShadow],
    wa: f32,
    wb: f32,
) -> Vec<TextShadow> {
    let color = Rgba { r: 0, g: 0, b: 0, a: 0 };
    let none = TextShadow { offset_x: 0.0, offset_y: 0.0, blur: 0.0, color };
    let pair = |i: usize| {
        let (a, b) = (la.get(i).unwrap_or(&none), lb.get(i).unwrap_or(&none));
        TextShadow {
            offset_x: a.offset_x * wa + b.offset_x * wb,
            offset_y: a.offset_y * wa + b.offset_y * wb,
            blur: (a.blur * wa + b.blur * wb).max(0.0),
            color: mix_rgba(a.color, b.color, wa, wb),
        }
    };
    (0..la.len().max(lb.len())).map(pair).collect()
}

/// `a` and `b` accumulated (Filter Effects 1 §accumulation) where they have
/// the same functions as far as both go.
pub(crate) fn add_filter(la: &[FilterFn], lb: &[FilterFn]) -> Option<Vec<FilterFn>> {
    use FilterFn::*;
    let pair = |i: usize| match (la.get(i), lb.get(i)) {
        (Some(a), Some(b)) => Some(match (a, b) {
            (Blur(a), Blur(b)) => Blur(a + b),
            (Grayscale(a), Grayscale(b)) => Grayscale(a + b),
            (Sepia(a), Sepia(b)) => Sepia(a + b),
            (Invert(a), Invert(b)) => Invert(a + b),
            (HueRotate(a), HueRotate(b)) => HueRotate(a + b),
            (Brightness(a), Brightness(b)) => Brightness(a + b - 1.0),
            (Contrast(a), Contrast(b)) => Contrast(a + b - 1.0),
            (Saturate(a), Saturate(b)) => Saturate(a + b - 1.0),
            (Opacity(a), Opacity(b)) => Opacity(a + b - 1.0),
            (
                DropShadow { dx, dy, blur, color },
                DropShadow { dx: x, dy: y, blur: b, color: c },
            ) => DropShadow {
                dx: dx + x,
                dy: dy + y,
                blur: blur + b,
                color: mix_rgba(*color, *c, 1.0, 1.0),
            },
            _ => return None,
        }),
        (a, b) => a.or(b).cloned(),
    };
    (0..la.len().max(lb.len())).map(pair).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lerp_rgba_midpoint() {
        let a = Rgba {
            r: 0,
            g: 0,
            b: 0,
            a: 255,
        };
        let b = Rgba {
            r: 255,
            g: 100,
            b: 50,
            a: 255,
        };
        let m = lerp_rgba(a, b, 0.5);
        assert_eq!((m.r, m.g, m.b, m.a), (128, 50, 25, 255));
    }

    #[test]
    fn lerp_length_px() {
        assert_eq!(
            lerp_length(&Length::Px(10.0), &Length::Px(20.0), 0.5),
            Length::Px(15.0)
        );
        // mixed → discrete.
        assert_eq!(
            lerp_length(&Length::Px(10.0), &Length::Auto, 0.6),
            Length::Auto
        );
        assert_eq!(
            lerp_length(&Length::Px(10.0), &Length::Auto, 0.4),
            Length::Px(10.0)
        );
    }

    #[test]
    fn lerp_f32_endpoints() {
        assert_eq!(lerp_f32(2.0, 8.0, 0.0), 2.0);
        assert_eq!(lerp_f32(2.0, 8.0, 1.0), 8.0);
        assert_eq!(lerp_f32(2.0, 8.0, 0.25), 3.5);
    }

    #[test]
    fn lerp_transform_rotate_matched() {
        let a = [TransformFn::Rotate(0.0)];
        let b = [TransformFn::Rotate(std::f32::consts::FRAC_PI_2)]; // 90deg
        let out = lerp_transform(&a, &b, 0.5);
        match out.as_slice() {
            [TransformFn::Rotate(r)] => {
                assert!((r - std::f32::consts::FRAC_PI_4).abs() < 1e-5, "{r}")
            }
            other => panic!("expected single Rotate, got {other:?}"),
        }
    }

    #[test]
    fn lerp_transform_translate_matched() {
        let a = [TransformFn::Translate(
            LengthPct::Px(0.0),
            LengthPct::Px(10.0),
        )];
        let b = [TransformFn::Translate(
            LengthPct::Px(100.0),
            LengthPct::Px(30.0),
        )];
        let out = lerp_transform(&a, &b, 0.5);
        assert_eq!(
            out.as_slice(),
            [TransformFn::Translate(
                LengthPct::Px(50.0),
                LengthPct::Px(20.0)
            )]
        );
    }

    #[test]
    fn lerp_transform_mismatched_matrix_fallback() {
        // rotate ↔ scale differ → matrix fallback. At t=0.5 the result is the
        // midpoint of each side's collapsed affine.
        let a = [TransformFn::Rotate(0.0)]; // identity
        let b = [TransformFn::Scale(3.0, 3.0)];
        let out = lerp_transform(&a, &b, 0.5);
        match out.as_slice() {
            [TransformFn::Matrix(m)] => {
                // identity = [1,0,0,1,0,0], scale3 = [3,0,0,3,0,0] → mid [2,0,0,2,0,0].
                assert!((m[0] - 2.0).abs() < 1e-5, "{m:?}");
                assert!((m[3] - 2.0).abs() < 1e-5, "{m:?}");
                assert!(m[1].abs() < 1e-5 && m[2].abs() < 1e-5);
            }
            other => panic!("expected Matrix fallback, got {other:?}"),
        }
    }

    #[test]
    fn lerp_transform_identity_pad() {
        // none ↔ translate: empty list padded with Translate identity.
        let a: [TransformFn; 0] = [];
        let b = [TransformFn::Translate(
            LengthPct::Px(0.0),
            LengthPct::Px(40.0),
        )];
        let out = lerp_transform(&a, &b, 0.5);
        assert_eq!(
            out.as_slice(),
            [TransformFn::Translate(
                LengthPct::Px(0.0),
                LengthPct::Px(20.0)
            )]
        );
    }

    #[test]
    fn lerp_radius_per_corner() {
        let a = [0.0, 10.0, 20.0, 30.0];
        let b = [10.0, 30.0, 20.0, 0.0];
        assert_eq!(lerp_radius(a, b, 0.5), [5.0, 20.0, 20.0, 15.0]);
    }

    #[test]
    fn lerp_filter_pads_with_identity() {
        // E108-M6
        assert_eq!(lerp_filter(&[FilterFn::Blur(20.0)], &[], 0.5), vec![FilterFn::Blur(10.0)]);
        let (a, b) = ([FilterFn::Invert(1.0)], [FilterFn::Blur(4.0)]);
        assert_eq!(lerp_filter(&a, &b, 0.4), a.to_vec(), "different functions: discrete");
        assert_eq!(lerp_filter(&a, &b, 0.6), b.to_vec());
    }

    #[test]
    fn lerp_box_shadow_some_some_and_none_some() {
        let a = BoxShadow {
            offset_x: 0.0,
            offset_y: 0.0,
            blur: 0.0,
            spread: 0.0,
            color: Rgba {
                r: 0,
                g: 0,
                b: 0,
                a: 255,
            },
            inset: false,
        };
        let b = BoxShadow {
            offset_x: 10.0,
            offset_y: 20.0,
            blur: 4.0,
            spread: 2.0,
            color: Rgba {
                r: 0,
                g: 0,
                b: 0,
                a: 255,
            },
            inset: false,
        };
        let m = lerp_box_shadow(&[a], &[b], 0.5)[0];
        assert_eq!(
            (m.offset_x, m.offset_y, m.blur, m.spread),
            (5.0, 10.0, 2.0, 1.0)
        );
        // None ↔ None → None.
        assert!(lerp_box_shadow(&[], &[], 0.5).is_empty());
        // None ↔ Some: absent side pads with a transparent zero-shadow, so at the
        // midpoint the offsets halve and the alpha is half of `b`'s.
        let m2 = lerp_box_shadow(&[], &[b], 0.5)[0];
        assert_eq!((m2.offset_x, m2.offset_y), (5.0, 10.0));
        assert_eq!(m2.color.a, 128);
        // E95-M3: inset ↔ outset is discrete.
        let bi = BoxShadow { inset: true, ..b };
        assert_eq!(lerp_box_shadow(&[a], &[bi], 0.4), vec![a]);
        assert_eq!(lerp_box_shadow(&[a], &[bi], 0.6), vec![bi]);
    }

    #[test]
    fn lerp_lengthpct_px_and_mixed() {
        assert_eq!(
            lerp_lengthpct(LengthPct::Px(0.0), LengthPct::Px(10.0), 0.5),
            LengthPct::Px(5.0)
        );
        assert_eq!(
            lerp_lengthpct(LengthPct::Px(8.0), LengthPct::Percent(100.0), 0.5),
            LengthPct::Calc { px: 4.0, percent: 50.0 }
        );
    }
}
