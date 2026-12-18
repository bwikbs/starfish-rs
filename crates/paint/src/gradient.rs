//! CSS gradients as tiny-skia shaders (CSS Images 3 §3, 4 §3).

use starfish_css::ColorMix;
use starfish_layout::Rect;
use starfish_style::{ConicGradient, GradientStop, GradientStopPos, LinearGradient, RadialGradient, RadialSize, Rgba};
use tiny_skia::{
    Color, GradientStop as SkStop, LinearGradient as SkLinear, Pixmap, Point, PremultipliedColorU8,
    RadialGradient as SkRadial, Shader, SpreadMode, Transform,
};

/// Colours at their places on the gradient line, where 1 is its end. Between
/// two of them, mixing them as they are gives what is there.
type Ramp = Vec<(f32, Rgba)>;

/// Where the stops are on a line of `len` px (§3.5.1): each at least as far as
/// those before it, the ones without a position evenly between their neighbours.
pub(crate) fn positions(stops: &[GradientStop], len: f32) -> Vec<f32> {
    let n = stops.len();
    let mut at: Vec<Option<f32>> = stops.iter().map(|s| s.pos.map(|p| place(p, len))).collect();
    if let [first, .., last] = &mut at[..] {
        first.get_or_insert(0.0);
        last.get_or_insert(1.0);
    }
    let mut out = Vec::with_capacity(n);
    let mut least = f32::NEG_INFINITY;
    for (i, p) in at.iter().enumerate() {
        match *p {
            Some(p) => {
                least = least.max(p);
                // Those just before without a position.
                let from = out.iter().rposition(|v: &f32| !v.is_nan()).map(|i| (i, out[i]));
                if let Some((j, v)) = from {
                    let step = (least - v) / (i - j) as f32;
                    (j + 1..i).for_each(|k| out[k] = v + step * (k - j) as f32);
                }
                out.push(least);
            }
            None => out.push(f32::NAN),
        }
    }
    out
}

fn place(p: GradientStopPos, len: f32) -> f32 {
    let of_len = |px: f32| if len > 0.0 { px / len } else { 0.0 };
    match p {
        GradientStopPos::Frac(f) => f,
        GradientStopPos::Px(v) => of_len(v),
        GradientStopPos::Calc { px, frac } => of_len(px) + frac,
    }
}

/// tiny-skia mixes colours as sRGB without their alpha. Where that is not what
/// CSS does, the way from one stop to the next is cut into steps.
fn ramp(stops: &[GradientStop], mix: ColorMix, len: f32) -> Ramp {
    const STEPS: usize = 64; // E108-M6: 24 strayed 14 / 255 from a hue arc
    let at = positions(stops, len);
    let mut out = vec![(at[0], stops[0].color)];
    for i in 1..stops.len() {
        let ((p, a), (q, b)) = ((at[i - 1], stops[i - 1].color), (at[i], stops[i].color));
        let half = stops[i].hint.map(|h| (place(h, len) - p) / (q - p)).filter(|_| q > p);
        let clear = |c: Rgba| Rgba { a: 0, ..c };
        match half {
            _ if q <= p => {}
            Some(h) if h <= 0.0 => out.push((p, b)),
            Some(h) if h >= 1.0 => out.push((q, a)),
            None if mix == ColorMix::SRGB && a.a == b.a => {}
            None if mix == ColorMix::SRGB && a.a == 0 => out.push((p, clear(b))),
            None if mix == ColorMix::SRGB && b.a == 0 => out.push((q, clear(a))),
            _ => out.extend((1..STEPS).map(|k| {
                let t = k as f32 / STEPS as f32;
                let way = half.map_or(t, |h| t.powf(0.5f32.ln() / h.ln()));
                (p + (q - p) * t, mix.at(a, b, way))
            })),
        }
        out.push((q, b));
    }
    out
}

/// The colour at `t`; where two stops meet, `after`: the second one's.
fn color_at(ramp: &[(f32, Rgba)], t: f32, after: bool) -> Rgba {
    let i = ramp.partition_point(|s| s.0 < t || after && s.0 == t);
    match (i.checked_sub(1).map(|i| ramp[i]), ramp.get(i)) {
        (Some((p, a)), Some(&(q, b))) => ColorMix::SRGB.at(a, b, (t - p) / (q - p)),
        (Some((_, c)), None) | (None, Some(&(_, c))) => c,
        (None, None) => Rgba { r: 0, g: 0, b: 0, a: 0 },
    }
}

/// The part of `ramp` from `from` to `to`.
fn cut(ramp: &[(f32, Rgba)], from: f32, to: f32) -> Ramp {
    let mut out = vec![(from, color_at(ramp, from, true))];
    out.extend(ramp.iter().filter(|s| s.0 > from && s.0 < to));
    out.push((to, color_at(ramp, to, false)));
    out
}

fn sk(c: Rgba) -> Color {
    Color::from_rgba8(c.r, c.g, c.b, c.a)
}

/// `ramp`, from `from` on, where `span` is all of tiny-skia's line.
fn sk_stops(ramp: &[(f32, Rgba)], from: f32, span: f32) -> Vec<SkStop> {
    ramp.iter().map(|&(p, c)| SkStop::new((p - from) / span, sk(c))).collect()
}

/// The stops, what they span on the line, and what is outside that. `Err`: one colour.
fn line_of(stops: &[GradientStop], mix: ColorMix, len: f32, repeating: bool) -> Result<(Ramp, SpreadMode), Rgba> {
    let mut ramp = ramp(stops, mix, len);
    let (first, last) = (ramp[0], ramp[ramp.len() - 1]);
    if repeating {
        return if last.0 - first.0 > 1e-6 { Ok((ramp, SpreadMode::Repeat)) } else { Err(last.1) };
    }
    // Padding takes the second colour of two at the start.
    if ramp[1].0 == first.0 {
        ramp.insert(0, (first.0 - 1.0, first.1));
    }
    Ok((ramp, SpreadMode::Pad))
}

pub(crate) fn linear(g: &LinearGradient, rect: &Rect) -> Option<Shader<'static>> {
    let (w, h) = (rect.width, rect.height);
    if w <= 0.0 || h <= 0.0 {
        return None;
    }
    // 0deg is up, growing clockwise; to a corner, the other two are in the middle.
    let (dx, dy) = match g.corner {
        Some((x, y)) => (x * h / w.hypot(h), y * w / w.hypot(h)),
        None => {
            let a = g.angle_deg.to_radians();
            (a.sin(), -a.cos())
        }
    };
    let len = (w * dx).abs() + (h * dy).abs();
    let (ramp, spread) = match line_of(&g.stops, g.mix, len, g.repeating) {
        Ok(line) => line,
        Err(c) => return Some(Shader::SolidColor(sk(c))),
    };
    let (from, to) = (ramp[0].0, ramp[ramp.len() - 1].0);
    let (cx, cy) = (rect.x + w / 2.0, rect.y + h / 2.0);
    let at = |t: f32| Point::from_xy(cx + dx * len * (t - 0.5), cy + dy * len * (t - 0.5));
    SkLinear::new(at(from), at(to), sk_stops(&ramp, from, to - from), spread, Transform::identity())
}

/// The radii of a radial gradient around (`cx`, `cy`) in a box of `w` by `h`.
fn radii(size: RadialSize, (cx, cy): (f32, f32), (w, h): (f32, f32)) -> (f32, f32) {
    let (circle, far, corner) = match size {
        RadialSize::Radii(x, y) => return (x.resolve(w), y.resolve(h)),
        RadialSize::To { circle, far, corner } => (circle, far, corner),
    };
    let pick = |a: f32, b: f32| if far { a.abs().max(b.abs()) } else { a.abs().min(b.abs()) };
    let (x, y) = (pick(cx, w - cx), pick(cy, h - cy));
    let r = match (circle, corner) {
        // As wide to high as to the sides, through the corner.
        (false, true) => return (x * 2f32.sqrt(), y * 2f32.sqrt()),
        (false, false) => return (x, y),
        (true, true) => x.hypot(y),
        (true, false) => pick(x, y),
    };
    (r, r)
}

pub(crate) fn radial(g: &RadialGradient, rect: &Rect) -> Option<Shader<'static>> {
    let (w, h) = (rect.width, rect.height);
    if w <= 0.0 || h <= 0.0 {
        return None;
    }
    let c = (g.position.0.resolve(w), g.position.1.resolve(h));
    let (rx, ry) = radii(g.size, c, (w, h));
    if rx <= 0.0 || ry <= 0.0 {
        return g.stops.last().map(|s| Shader::SolidColor(sk(s.color)));
    }
    let ramp = ramp(&g.stops, g.mix, rx);
    let (first, last) = (ramp[0].0, ramp[ramp.len() - 1].0);
    let span = if g.repeating { last - first } else { last };
    if span <= 1e-6 {
        return Some(Shader::SolidColor(sk(ramp[ramp.len() - 1].1)));
    }
    let ramp = if g.repeating {
        // The same from the centre on: the end of one period, then its start.
        let by = first.rem_euclid(span) - first;
        let two = [by - span, by].into_iter().flat_map(|by| ramp.iter().map(move |s| (s.0 + by, s.1)));
        cut(&two.collect::<Ramp>(), 0.0, span)
    } else {
        cut(&ramp, 0.0, span)
    };
    let center = Point::from_xy(rect.x + c.0, rect.y + c.1);
    let oval = Transform::from_row(1.0, 0.0, 0.0, ry / rx, 0.0, center.y * (1.0 - ry / rx));
    let spread = if g.repeating { SpreadMode::Repeat } else { SpreadMode::Pad };
    SkRadial::new(center, center, rx * span, sk_stops(&ramp, 0.0, span), spread, oval)
}

/// The pixels of a conic gradient in `rect` within `[left, top, right, bottom]`.
pub(crate) fn conic(g: &ConicGradient, rect: &Rect, [l, t, r, b]: [i32; 4]) -> Option<Pixmap> {
    let mut out = Pixmap::new(u32::try_from(r - l).ok()?, u32::try_from(b - t).ok()?)?;
    let (ramp, from) = (ramp(&g.stops, g.mix, 1.0), g.from_deg / 360.0);
    let (first, last) = (ramp[0].0, ramp[ramp.len() - 1].0);
    let cx = rect.x + g.position.0.resolve(rect.width);
    let cy = rect.y + g.position.1.resolve(rect.height);
    for (i, p) in out.pixels_mut().iter_mut().enumerate() {
        let x = (l + i as i32 % (r - l)) as f32 + 0.5 - cx;
        let y = (t + i as i32 / (r - l)) as f32 + 0.5 - cy;
        let mut turn = (x.atan2(-y) / std::f32::consts::TAU - from).rem_euclid(1.0);
        if g.repeating && last - first > 1e-6 {
            turn = first + (turn - first).rem_euclid(last - first);
        }
        let c = sk(color_at(&ramp, turn, true)).premultiply().to_color_u8();
        *p = PremultipliedColorU8::from_rgba(c.red(), c.green(), c.blue(), c.alpha())?;
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use GradientStopPos::{Frac, Px};

    const RED: Rgba = Rgba { r: 255, g: 0, b: 0, a: 255 };
    const BLUE: Rgba = Rgba { r: 0, g: 0, b: 255, a: 255 };

    fn stop(color: Rgba, pos: Option<GradientStopPos>) -> GradientStop {
        GradientStop { color, pos, hint: None }
    }

    #[test]
    fn stops_without_a_position_are_between_their_neighbours() {
        let at = |pos: &[Option<GradientStopPos>]| {
            positions(&pos.iter().map(|&p| stop(RED, p)).collect::<Vec<_>>(), 200.0)
        };
        assert_eq!(at(&[None, None, None]), [0.0, 0.5, 1.0]);
        assert_eq!(at(&[None, Some(Px(40.0)), None, None, Some(Frac(0.8))]), [0.0, 0.2, 0.4, 0.6, 0.8]);
        assert_eq!(at(&[Some(Frac(0.5)), Some(Frac(0.2)), None]), [0.5, 0.5, 1.0]);
        assert_eq!(at(&[Some(Frac(1.5)), None, None]), [1.5, 1.5, 1.5]);
    }

    #[test]
    fn colours_are_mixed_with_their_alpha() {
        let clear = Rgba { r: 0, g: 0, b: 0, a: 0 };
        let r = ramp(&[stop(clear, None), stop(BLUE, None)], ColorMix::SRGB, 1.0);
        assert_eq!(color_at(&r, 0.5, true), Rgba { a: 128, ..BLUE });
        // A hint at a quarter: half and half there.
        let hinted = GradientStop { hint: Some(Frac(0.25)), ..stop(BLUE, None) };
        let r = ramp(&[stop(RED, None), hinted], ColorMix::SRGB, 1.0);
        assert_eq!(color_at(&r, 0.25, true), Rgba { r: 128, g: 0, b: 128, a: 255 });
    }

    #[test]
    fn radii_to_sides_and_corners() {
        let to = |circle, far, corner| radii(RadialSize::To { circle, far, corner }, (30.0, 40.0), (100.0, 80.0));
        assert_eq!(to(true, false, false), (30.0, 30.0));
        assert_eq!(to(true, true, false), (70.0, 70.0));
        assert_eq!(to(true, false, true), (50.0, 50.0));
        assert_eq!(to(false, true, false), (70.0, 40.0));
        assert_eq!(to(false, true, true), (70.0 * 2f32.sqrt(), 40.0 * 2f32.sqrt()));
    }
}
