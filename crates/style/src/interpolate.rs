//! Animatable-value interpolation (E17-M1). Simple per-type lerps used by the
//! `apply_animations` pass to resolve a static frame at a given time.

use crate::computed::{BoxShadow, ClipShape, FilterFn, Length, LengthPct, TransformFn};
use starfish_css::Rgba;

/// Linear interpolation of two `f32`s at fraction `t` (`t=0`→`a`, `t=1`→`b`).
pub(crate) fn lerp_f32(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

/// Interpolate a `u8` channel, rounding to nearest.
pub(crate) fn lerp_u8(a: u8, b: u8, t: f32) -> u8 {
    (lerp_f32(a as f32, b as f32, t)).round().clamp(0.0, 255.0) as u8
}

/// Per-channel RGBA interpolation (incl. alpha).
pub(crate) fn lerp_rgba(a: Rgba, b: Rgba, t: f32) -> Rgba {
    Rgba {
        r: lerp_u8(a.r, b.r, t),
        g: lerp_u8(a.g, b.g, t),
        b: lerp_u8(a.b, b.b, t),
        a: lerp_u8(a.a, b.a, t),
    }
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
    use ClipShape::{EvenOdd, Mix, Path, Shape, Url};
    let same = std::mem::discriminant::<ClipShape>;
    match (a.as_ref()?, b.as_ref()?) {
        (Url(_), _) | (_, Url(_)) => None,
        (EvenOdd(a), EvenOdd(b)) => {
            let mixed = mix_shapes(&Some((**a).clone()), &Some((**b).clone()), t)?;
            Some(EvenOdd(Box::new(mixed)))
        }
        (a @ (Path(_) | Shape(_)), b @ (Path(_) | Shape(_))) => {
            Some(Mix(Box::new((a.clone(), b.clone(), t))))
        }
        (a, b) if same(a) == same(b) => Some(Mix(Box::new((a.clone(), b.clone(), t)))),
        _ => None,
    }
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
        Some(match (a, b) {
            (Blur(x), Blur(y)) => Blur(l(*x, *y).max(0.0)),
            (Grayscale(x), Grayscale(y)) => Grayscale(l(*x, *y)),
            (Sepia(x), Sepia(y)) => Sepia(l(*x, *y)),
            (Invert(x), Invert(y)) => Invert(l(*x, *y)),
            (HueRotate(x), HueRotate(y)) => HueRotate(l(*x, *y)),
            (Brightness(x), Brightness(y)) => Brightness(l(*x, *y)),
            (Contrast(x), Contrast(y)) => Contrast(l(*x, *y)),
            (Saturate(x), Saturate(y)) => Saturate(l(*x, *y)),
            (Opacity(x), Opacity(y)) => Opacity(l(*x, *y)),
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

/// Interpolate two `transform` function lists at fraction `t` (E17-M2). If, after
/// identity-padding the shorter list, every index holds the SAME function kind,
/// interpolate componentwise; otherwise collapse each side to one affine matrix
/// and lerp the six floats (the CSS "matrix fallback").
pub(crate) fn lerp_transform(a: &[TransformFn], b: &[TransformFn], t: f32) -> Vec<TransformFn> {
    if let Some(v) = crate::space::lerp(a, b, t) {
        return v; // E148-M1
    }
    let n = a.len().max(b.len());
    if n == 0 {
        return Vec::new();
    }
    // Identity-pad the shorter list with the corresponding function's identity.
    let pad = |list: &[TransformFn], other: &[TransformFn]| -> Vec<TransformFn> {
        let mut v: Vec<TransformFn> = list.to_vec();
        for f in other.iter().skip(list.len()) {
            v.push(identity_of(f));
        }
        v
    };
    let av = pad(a, b);
    let bv = pad(b, a);

    let same_kinds = av
        .iter()
        .zip(&bv)
        .all(|(x, y)| std::mem::discriminant(x) == std::mem::discriminant(y));

    if same_kinds {
        av.iter()
            .zip(&bv)
            .map(|(x, y)| match (*x, *y) {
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
                (TransformFn::Matrix(am), TransformFn::Matrix(bm)) => {
                    let mut m = [0.0; 6];
                    for i in 0..6 {
                        m[i] = lerp_f32(am[i], bm[i], t);
                    }
                    TransformFn::Matrix(m)
                }
                // Unreachable: discriminants matched above.
                _ => *x,
            })
            .collect()
    } else {
        let ma = collapse(&av);
        let mb = collapse(&bv);
        let mut m = [0.0; 6];
        for i in 0..6 {
            m[i] = lerp_f32(ma[i], mb[i], t);
        }
        vec![TransformFn::Matrix(m)]
    }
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
