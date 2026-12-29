//! E108-M9: borders and outlines whose sides differ or aren't solid
//! (`PaintCmd::Border`), as Chrome draws them.

use starfish_css::Rgba;
use starfish_layout::{EdgeSizes, Rect};
use starfish_style::BorderStyle;
use tiny_skia::{FillRule, LineCap, Mask, Path, PathBuilder, Pixmap, PremultipliedColorU8, Stroke, StrokeDash, Transform};

use crate::display::{inset_radius, Radii};
use crate::raster::append_rounded_rect;

/// One side of a border.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Side {
    pub width: f32,
    pub color: Rgba,
    pub style: BorderStyle,
}

/// Draw the `sides` (top, right, bottom, left) of `rect` with the outer corners
/// `radius`, where `seen` (whole pixels: left, top, right, bottom) is.
pub(crate) fn draw(pixmap: &mut Pixmap, rect: &Rect, radius: &Radii, sides: &[Side; 4], seen: [i32; 4]) {
    let (w, h) = (seen[2] - seen[0], seen[3] - seen[1]);
    let Some(mut mask) = Mask::new(w.max(0) as u32, h.max(0) as u32) else { return };
    let to_mask = Transform::from_translate(-seen[0] as f32, -seen[1] as f32);
    let shown = |s: &Side| s.width > 0.0 && s.color.a > 0 && !s.style.is_none();
    let mut done = [false; 4];
    for i in 0..4 {
        if done[i] || !shown(&sides[i]) {
            continue;
        }
        // The sides that have the same shapes.
        let dashed = matches!(sides[i].style, BorderStyle::Dashed | BorderStyle::Dotted);
        let same: [bool; 4] = std::array::from_fn(|k| {
            let s = &sides[k];
            shown(s) && s.style == sides[i].style && (!dashed || s.width == sides[i].width)
        });
        (0..4).for_each(|k| done[k] |= same[k]);
        for (path, look) in shapes(rect, radius, sides, i) {
            mask.clear();
            // Dashes meet in the corners; rings have holes.
            let rule = if dashed { FillRule::Winding } else { FillRule::EvenOdd };
            mask.fill_path(&path, rule, true, to_mask);
            let colors: [Option<Rgba>; 4] =
                std::array::from_fn(|k| same[k].then(|| shade(sides[k].color, look, k == 0 || k == 3)));
            blend(pixmap, &mask, rect, sides, &colors, (seen[0], seen[1]));
        }
    }
}

/// How the colour of a side changes.
#[derive(Clone, Copy, PartialEq)]
enum Look {
    Plain,
    Inset,
    Outset,
}

/// What side `i` draws, all around the box: paths to fill.
fn shapes(rect: &Rect, radius: &Radii, sides: &[Side; 4], i: usize) -> Vec<(Path, Look)> {
    // The box inside these widths.
    let inside = |width: &dyn Fn(usize) -> f32| {
        let w: [f32; 4] = std::array::from_fn(width);
        let edges = EdgeSizes { top: w[0], right: w[1], bottom: w[2], left: w[3] };
        let (width, height) = (rect.width - w[1] - w[3], rect.height - w[0] - w[2]);
        (Rect { x: rect.x + w[3], y: rect.y + w[0], width, height }, inset_radius(*radius, &edges))
    };
    let rings = |boxes: &[(Rect, Radii)]| {
        let mut pb = PathBuilder::new();
        for (rect, radius) in boxes.iter().filter(|b| b.0.width > 0.0 && b.0.height > 0.0) {
            append_rounded_rect(&mut pb, rect, radius);
        }
        pb.finish()
    };
    let (outer, inner) = (inside(&|_| 0.0), inside(&|i| sides[i].width));
    let Side { width, style, .. } = sides[i];
    let mut out = Vec::new();
    let mut add = |path: Option<Path>, look| out.extend(path.map(|p| (p, look)));
    match style {
        BorderStyle::Double if width >= 3.0 => {
            let stripes = [outer, inside(&|i| (sides[i].width / 3.0).round()), inside(&|i| (sides[i].width * 2.0 / 3.0).round()), inner];
            add(rings(&stripes), Look::Plain);
        }
        BorderStyle::Groove | BorderStyle::Ridge if width >= 2.0 => {
            // The odd pixel goes to the top left.
            let half = inside(&|i| match i {
                0 | 3 => (sides[i].width / 2.0).ceil(),
                _ => (sides[i].width / 2.0).floor(),
            });
            let (a, b) = match style {
                BorderStyle::Groove => (Look::Inset, Look::Outset),
                _ => (Look::Outset, Look::Inset),
            };
            add(rings(&[outer, half]), a);
            add(rings(&[half, inner]), b);
        }
        BorderStyle::Dashed | BorderStyle::Dotted => {
            let (b, r) = inside(&|i| sides[i].width / 2.0);
            add(dashes(&b, &r, sides, width, style == BorderStyle::Dotted), Look::Plain);
        }
        BorderStyle::Inset => add(rings(&[outer, inner]), Look::Inset),
        BorderStyle::Outset => add(rings(&[outer, inner]), Look::Outset),
        _ => add(rings(&[outer, inner]), Look::Plain),
    }
    out
}

/// The dashes along the middle of a border: around `b`, or with square corners
/// over the length of each side.
fn dashes(b: &Rect, radius: &Radii, sides: &[Side; 4], width: f32, dotted: bool) -> Option<Path> {
    let mut all = PathBuilder::new();
    let mut stroke = |path: Option<Path>, len: f32, closed: bool| {
        // Round dots end where the line does.
        let round = dotted && width > 3.0;
        let (on, off) = dash(len + if round && !closed { width } else { 0.0 }, width, dotted, closed);
        let stroke = Stroke {
            width,
            line_cap: if round { LineCap::Round } else { LineCap::Butt },
            dash: StrokeDash::new(if round { vec![0.01, on + off - 0.02] } else { vec![on, off] }, 0.0),
            ..Default::default()
        };
        let path = path.and_then(|p| match &stroke.dash {
            Some(d) => p.dash(d, 1.0),
            None => Some(p),
        });
        if let Some(p) = path.and_then(|p| p.stroke(&stroke, 1.0)) {
            all.push_path(&p);
        }
    };
    if !radius.is_zero() {
        let r = radius.fit(b.width, b.height);
        // Ramanujan's length of a quarter of an ellipse, instead of the corner.
        let corner = |i: usize| {
            let (x, y) = (r.x[i], r.y[i]);
            let around = 3.0 * (x + y) - ((3.0 * x + y) * (x + 3.0 * y)).sqrt();
            around * std::f32::consts::FRAC_PI_4 - x - y
        };
        let mut pb = PathBuilder::new();
        append_rounded_rect(&mut pb, b, radius);
        stroke(pb.finish(), 2.0 * (b.width + b.height) + (0..4).map(corner).sum::<f32>(), true);
        return all.finish();
    }
    if dotted && width <= 3.0 && width.fract() == 0.0 {
        let (l, t, h) = (b.x, b.y, width / 2.0);
        for (i, _) in sides.iter().enumerate().filter(|(_, s)| s.width == width) {
            let (first, last, len) = match i % 2 {
                0 => (sides[3], sides[1], b.width),
                _ => (sides[0], sides[2], b.height),
            };
            let before = first.width / 2.0;
            for (from, n) in squares(before + len + last.width / 2.0, width) {
                let r = match i {
                    0 => Rect { x: l - before + from, y: t - h, width: n, height: width },
                    2 => Rect { x: l - before + from, y: t + b.height - h, width: n, height: width },
                    3 => Rect { x: l - h, y: t - before + from, width, height: n },
                    _ => Rect { x: l + b.width - h, y: t - before + from, width, height: n },
                };
                if let Some(r) = tiny_skia::Rect::from_xywh(r.x, r.y, r.width, r.height) {
                    all.push_rect(r);
                }
            }
        }
        return all.finish();
    }
    let half = |i: usize| if dotted && width > 3.0 { 0.0 } else { sides[i].width / 2.0 };
    let (l, t, r, bot) = (b.x, b.y, b.x + b.width, b.y + b.height);
    let lines = [
        ((l - half(3), t), (r + half(1), t)),
        ((r, t - half(0)), (r, bot + half(2))),
        ((l - half(3), bot), (r + half(1), bot)),
        ((l, t - half(0)), (l, bot + half(2))),
    ];
    for (_, (from, to)) in sides.iter().zip(lines).filter(|(s, _)| s.width == width) {
        let mut pb = PathBuilder::new();
        pb.move_to(from.0, from.1);
        pb.line_to(to.0, to.1);
        stroke(pb.finish(), (to.0 - from.0) + (to.1 - from.1), false);
    }
    all.finish()
}

/// The dashes or dots of a line of text `len` long; `t` thick.
pub(crate) fn dashed_line(from: (f32, f32), to: (f32, f32), len: f32, t: f32, dotted: bool) -> Option<Path> {
    let width = t.round().max(1.0);
    let round = dotted && width > 3.0;
    let (on, gap) = match dotted && !round {
        true => (width, width),
        false => dash(len, width, dotted, false),
    };
    // Round dots end where the line does.
    let by = if round { t / 2.0 / len } else { 0.0 };
    let (dx, dy) = ((to.0 - from.0) * by, (to.1 - from.1) * by);
    let mut pb = PathBuilder::new();
    pb.move_to(from.0 + dx, from.1 + dy);
    pb.line_to(to.0 - dx, to.1 - dy);
    let stroke = Stroke {
        width: t,
        line_cap: if round { LineCap::Round } else { LineCap::Butt },
        ..Default::default()
    };
    let dashes = if round { vec![0.01, on + gap - 0.02] } else { vec![on, gap] };
    let line = pb.finish()?;
    match StrokeDash::new(dashes, 0.0) {
        Some(d) => line.dash(&d, 1.0)?.stroke(&stroke, 1.0),
        None => line.stroke(&stroke, 1.0),
    }
}

/// Where the dots of a thin line are, and how long: on whole pixels, one at each
/// end and the others as far from both.
fn squares(len: f32, width: f32) -> Vec<(f32, f32)> {
    let inner = len - 2.0 * width;
    if inner <= 0.0 {
        return vec![(0.0, len)];
    }
    let mut n = (inner / (2.0 * width)).floor();
    // Two halves of one, instead of one next to both.
    let halves = width == 3.0 && inner % 6.0 == 0.0;
    n -= halves as i32 as f32;
    let first = width + ((inner - (2.0 * n - 1.0) * width) / 2.0).floor();
    let end = width + halves as i32 as f32;
    let between = (0..n as usize).map(|i| (first + 2.0 * width * i as f32, width));
    std::iter::once((0.0, end)).chain(between).chain([(len - end, end)]).collect()
}

/// The lengths of the dashes and gaps on a line of `len`: with a whole number of
/// them, and a dash at both ends of one that isn't closed.
pub(crate) fn dash(len: f32, width: f32, dotted: bool, closed: bool) -> (f32, f32) {
    let (on, off) = match dotted {
        true => (width, width),
        false if width >= 3.0 => (width * 2.0, width),
        false => (width * 3.0, width * 2.0),
    };
    if len <= on * 2.0 {
        return (len.max(on), off); // one
    }
    if !dotted && len <= on * 2.0 + off {
        let by = len / (on * 2.0 + off);
        return (on * by, off * by);
    }
    let ends = if closed { 0.0 } else { 1.0 };
    let fewer = ((len + ends * off) / (on + off)).floor();
    let gap = |n: f32| (len - n * on) / (n - ends);
    let (wide, narrow) = (gap(fewer), gap(fewer + 1.0));
    (on, if narrow <= 0.0 || (wide - off).abs() < (narrow - off).abs() { wide } else { narrow })
}

/// Draw `colors` (of the sides that have one) through `mask`, each pixel in that
/// of the side it belongs to.
fn blend(pixmap: &mut Pixmap, mask: &Mask, rect: &Rect, sides: &[Side; 4], colors: &[Option<Rgba>; 4], at: (i32, i32)) {
    let widths = sides.map(|s| s.width);
    // The corners are divided from the outer to the inner one.
    let side = |x: f32, y: f32| {
        let far = [y - rect.y, rect.x + rect.width - x, rect.y + rect.height - y, x - rect.x];
        let part = |i: usize| if widths[i] > 0.0 { far[i] / widths[i] } else { f32::INFINITY };
        (1..4).fold(0, |best, i| if part(i) < part(best) { i } else { best })
    };
    let one = colors[0].filter(|_| colors.iter().all(|c| *c == colors[0]));
    let premul = |c: Option<Rgba>| {
        let c = c.unwrap_or(Rgba { r: 0, g: 0, b: 0, a: 0 });
        let a = c.a as f32 / 255.0;
        [c.r as f32 * a, c.g as f32 * a, c.b as f32 * a, c.a as f32]
    };
    let of = colors.map(premul);
    let stride = pixmap.width() as usize;
    let mut fill = |color: [f32; 4], covers: &[u8], from: usize| {
        if color[3] == 0.0 {
            return;
        }
        let whole = color.map(|c| c.round() as u8);
        let whole = PremultipliedColorU8::from_rgba(whole[0], whole[1], whole[2], whole[3]).filter(|_| color[3] == 255.0);
        for (p, &cover) in pixmap.pixels_mut()[from..].iter_mut().zip(covers).filter(|(_, c)| **c > 0) {
            if let Some(c) = whole.filter(|_| cover == 255) {
                *p = c;
                continue;
            }
            let cover = cover as f32 / 255.0;
            let under = 1.0 - color[3] / 255.0 * cover;
            let mix = |c: f32, p: u8| (c * cover + p as f32 * under).round().min(255.0) as u8;
            let a = mix(color[3], p.alpha());
            let [r, g, b] = [mix(color[0], p.red()), mix(color[1], p.green()), mix(color[2], p.blue())].map(|v| v.min(a));
            *p = PremultipliedColorU8::from_rgba(r, g, b, a).unwrap_or(*p);
        }
    };
    let w = mask.width() as usize;
    for (row, covers) in mask.data().chunks_exact(w.max(1)).enumerate() {
        let start = (row as i32 + at.1) as usize * stride + at.0 as usize;
        if one.is_some() {
            fill(of[0], covers, start);
            continue;
        }
        let place = |x: usize| ((x as i32 + at.0) as f32, (row as i32 + at.1) as f32);
        let all = |x: usize, first: usize| {
            let (fx, fy) = place(x);
            [(0.0, 0.0), (1.0, 0.0), (0.0, 1.0), (1.0, 1.0)].iter().all(|d| side(fx + d.0, fy + d.1) == first)
        };
        let mut x = 0;
        while let Some(skip) = covers[x..].iter().position(|c| *c > 0) {
            x += skip;
            let (fx, fy) = place(x);
            let first = side(fx, fy);
            if all(x, first) {
                // E187-M1: the part of a side is convex, so it goes on up to one end.
                let (mut last, mut end) = (x, w);
                while end - last > 1 {
                    let middle = (last + end) / 2;
                    if all(middle, first) { last = middle } else { end = middle }
                }
                fill(of[first], &covers[x..end], start + x);
                x = end;
            } else {
                let mut sum = [0.0; 4];
                for k in 0..16 {
                    let c = of[side(fx + (k % 4) as f32 / 4.0 + 0.125, fy + (k / 4) as f32 / 4.0 + 0.125)];
                    (0..4).for_each(|i| sum[i] += c[i] / 16.0);
                }
                fill(sum, &covers[x..x + 1], start + x);
                x += 1;
            }
        }
    }
}

/// The colour of a side at the `top_left` or not.
fn shade(c: Rgba, look: Look, top_left: bool) -> Rgba {
    if look == Look::Plain {
        return c;
    }
    let by = |c: Rgba, part: f32| {
        let max = c.r.max(c.g).max(c.b) as f32 / 255.0;
        if max == 0.0 {
            let v = (part.max(0.0) * 255.0) as u8;
            return Rgba { r: v, g: v, b: v, a: c.a };
        }
        let of = |v: u8| (v as f32 * (max + part).clamp(0.0, 1.0) / max) as u8;
        Rgba { r: of(c.r), g: of(c.g), b: of(c.b), a: c.a }
    };
    let dark = (look == Look::Inset) == top_left;
    let linear = |v: u8| ((v as f32 / 255.0 + 0.055) / 1.055).powf(2.4);
    if 0.2126 * linear(c.r) + 0.7152 * linear(c.g) + 0.0722 * linear(c.b) < 0.014 {
        // Too dark for a darker one to be told from it.
        let c = by(c, 0.33);
        return if dark { c } else { by(c, 0.33) };
    }
    match dark {
        true => by(c, -0.33),
        false if c.r.min(c.g).min(c.b) >= 0xeb => c,
        false => by(c, 0.33),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// E187-M1: each pixel that is of one side only has the colour of that side.
    #[test]
    fn sides_meet_on_the_diagonals() {
        let color = |r, g, a| Rgba { r, g, b: 9, a };
        let side = |width, color| Side { width, color, style: BorderStyle::Solid };
        let colors = [color(200, 0, 255), color(0, 200, 0), color(90, 90, 255), color(0, 90, 128)];
        let sides = [side(30.0, colors[0]), side(10.0, colors[1]), side(20.0, colors[2]), side(40.0, colors[3])];
        let rect = Rect { x: 0.0, y: 0.0, width: 100.0, height: 80.0 };
        let mut to = Pixmap::new(100, 80).unwrap();
        draw(&mut to, &rect, &Radii::default(), &sides, [0, 0, 100, 80]);
        for (i, p) in to.pixels().iter().enumerate() {
            let (x, y) = ((i % 100) as f32, (i / 100) as f32);
            let nearest = |x: f32, y: f32| {
                let far = [y / 30.0, (100.0 - x) / 10.0, (80.0 - y) / 20.0, x / 40.0];
                (1..4).fold(0, |best, i| if far[i] < far[best] { i } else { best })
            };
            let n = nearest(x, y);
            if (1..4).any(|c| nearest(x + (c % 2) as f32, y + (c / 2) as f32) != n) {
                continue; // between two
            }
            let hole = (40.0..90.0).contains(&x) && (30.0..60.0).contains(&y);
            let c = if hole { color(0, 0, 0) } else { colors[n] };
            let c = tiny_skia::ColorU8::from_rgba(c.r, c.g, c.b, c.a).premultiply();
            let near = |a: u8, b: u8| a.abs_diff(b) <= 1;
            assert!(near(p.red(), c.red()) && near(p.green(), c.green()) && p.alpha() == c.alpha(), "{x} {y}: {p:?} {c:?}");
        }
    }

    #[test]
    fn dashes_fit() {
        assert_eq!(dash(150.0, 10.0, false, false), (20.0, 12.5));
        assert_eq!(dash(150.0, 10.0, true, false), (10.0, 10.0));
        assert_eq!(dash(45.0, 10.0, false, false), (18.0, 9.0));
        assert_eq!(dash(100.0, 10.0, false, true), (20.0, 40.0 / 3.0));
    }

    #[test]
    fn thin_dots_are_whole() {
        let line = |len, w| {
            let mut s = vec![b' '; len as usize];
            for (from, n) in squares(len, w) {
                s[from as usize..(from + n) as usize].fill(b'#');
            }
            String::from_utf8(s).unwrap()
        };
        assert_eq!(line(21.0, 1.0), "# # # # # # # # # # #");
        assert_eq!(line(20.0, 2.0), "## ##  ##  ##  ## ##");
        assert_eq!(line(24.0, 3.0), "####   ###   ###    ####");
    }

    #[test]
    fn corners_are_divided() {
        let red = Rgba { r: 255, g: 0, b: 0, a: 255 };
        let none = Rgba { a: 0, ..red };
        let side = |color| Side { width: 10.0, color, style: BorderStyle::Solid };
        let rect = Rect { x: 0.0, y: 0.0, width: 20.0, height: 20.0 };
        let mut pm = Pixmap::new(20, 20).unwrap();
        let sides = [side(none), side(none), side(red), side(none)];
        draw(&mut pm, &rect, &[0.0; 4].into(), &sides, [0, 0, 20, 20]);
        let a = |x, y| pm.pixel(x, y).unwrap().alpha();
        assert_eq!((a(10, 15), a(2, 19), a(0, 10), a(10, 5)), (255, 255, 0, 0));
        // Through a pixel of the corner: in part.
        assert!((90..166).contains(&a(4, 15)), "{}", a(4, 15));
    }
}
