//! E148-M2: what is drawn on a plane in space, as it is seen: the group is drawn
//! at least as large as its nearest part, then each pixel takes the part of it that is
//! behind it.

use std::cell::Cell;

use starfish_layout::{invert3, Map, Rect};
use tiny_skia::Pixmap;

use crate::display::PaintCmd;
use crate::font::FontDb;
use crate::image_store::ImageStore;
use crate::raster::{drawn_px, px_empty, px_grow, px_meet, px_of, run_cmds, Px, PX_EMPTY};

/// The most pixels, and the most samples of one on each axis.
const LAYER: f64 = (1 << 23) as f64;
const SAMPLES: i32 = 5;

/// A picture with more pixels in perspective than this gets the rest of them
/// roughly: at their own size, and one sample for each.
const FINE: f64 = (1 << 26) as f64;

thread_local! {
    /// How many layers of planes the one being drawn is in.
    static DEPTH: Cell<i32> = const { Cell::new(0) };
    /// The pixels of this picture that were drawn so far.
    static DRAWN: Cell<f64> = const { Cell::new(0.0) };
}

#[cfg(test)]
thread_local! {
    /// (tests) The pixels of all layers.
    static LAYERS: Cell<u64> = const { Cell::new(0) };
}

/// Another picture begins.
pub(crate) fn begin() {
    DRAWN.set(0.0);
}

/// Draw `group` on `dst` through `m` (`PaintCmd::PushPerspective`), in the pixel
/// rows `rows` at least. Returns the area it can have changed.
pub(crate) fn draw(
    dst: &mut Pixmap,
    group: &[PaintCmd],
    m: &[f32; 9],
    rows: Option<(f32, f32)>,
    fonts: &FontDb,
    images: &ImageStore,
) -> Px {
    let m = m.map(f64::from);
    let Some(inv) = invert3(&m) else { return PX_EMPTY }; // seen from the side
    let map = Map::of_plane(&m);
    let mut canvas = [0, 0, dst.width() as i32, dst.height() as i32];
    if let Some((top, bottom)) = rows {
        canvas = px_meet(canvas, [0, top.floor() as i32, i32::MAX, bottom.ceil() as i32]);
    }
    // The part of it that is on the canvas, if there is an end to that.
    let (drawn, reach) = drawn_px(group, Some(fonts));
    let mut area = px_grow(drawn, reach);
    let [l, t, r, b] = canvas.map(|v| v as f32);
    let corners = [(l, t), (r, t), (r, b), (l, b)].map(|p| map.back(p).map(|p| p.0));
    if let [Some(p), Some(q), Some(r), Some(s)] = corners {
        let (xs, ys) = ([p.0, q.0, r.0, s.0], [p.1, q.1, r.1, s.1]);
        let least = |v: [f32; 4]| v.into_iter().fold(f32::INFINITY, f32::min);
        let most = |v: [f32; 4]| v.into_iter().fold(f32::NEG_INFINITY, f32::max);
        area = px_meet(area, px_grow(px_of(least(xs), least(ys), most(xs), most(ys)), 2));
    }
    if px_empty(area) || px_empty(canvas) {
        return PX_EMPTY;
    }
    let size = |a: i32, b: i32| f64::from(b) - f64::from(a);
    let (w, h) = (size(area[0], area[2]), size(area[1], area[3]));
    let r = Rect { x: area[0] as f32, y: area[1] as f32, width: w as f32, height: h as f32 };
    let seen = map.seen(r);
    let seen = px_of(seen.x, seen.y, seen.x + seen.width, seen.y + seen.height);
    let seen = px_meet(px_grow(seen, 1), canvas);
    if px_empty(seen) {
        return PX_EMPTY;
    }
    // How large one of its pixels gets, at the nearest corner of the part.
    let large = [(0.0, 0.0), (w, 0.0), (w, h), (0.0, h)].map(|(x, y)| {
        let (x, y) = (f64::from(area[0]) + x, f64::from(area[1]) + y);
        let [px, py, pw] = [0, 3, 6].map(|i| m[i] * x + m[i + 1] * y + m[i + 2]);
        if pw <= 1e-3 {
            return f64::INFINITY; // it goes past the eye
        }
        let along = |c: usize| {
            ((m[c] - px / pw * m[6 + c]) / pw, (m[3 + c] - py / pw * m[6 + c]) / pw)
        };
        let ((a, b), (c, d)) = (along(0), along(1));
        // (One pulled askew is long, but not as large.)
        a.hypot(b).max(c.hypot(d)).min(1.5 * (a * d - b * c).abs().sqrt())
    });
    // (A whole number of times, so that boxes start and end on its pixels.)
    let most = (large.into_iter().fold(1.0, f64::max).min(8.0) - 0.5).ceil();
    // No more than there is to see of it: a corner can be next to the eye.
    let outline = map.outline(r);
    let row = |y| {
        let (from, to) = span(&outline, y);
        size(from.max(seen[0]), to.min(seen[2])).max(0.0)
    };
    let shown: f64 = (seen[1]..seen[3]).map(row).sum();
    let rough = DRAWN.get() > FINE;
    DRAWN.set(DRAWN.get() + shown);
    let most = if rough { 1.0 } else { most.min((4.0 * shown / (w * h)).sqrt().ceil()).max(1.0) };
    // One in another is drawn on that at its full size; past the fourth they take
    // less and less, so that all of them take no more than six times the first.
    let depth = DEPTH.get();
    let pixels = if depth == 0 { LAYER } else { shown * 0.5f64.powi((depth - 4).max(0)) };
    let s = most.min((pixels.min(LAYER) / (w * h)).sqrt());
    let at = [(f64::from(area[0]) * s).floor() - 1.0, (f64::from(area[1]) * s).floor() - 1.0];
    let (lw, lh) = ((w * s).ceil() as u32 + 3, (h * s).ceil() as u32 + 3);
    let Some(mut layer) = Pixmap::new(lw, lh) else { return PX_EMPTY };
    #[cfg(test)]
    LAYERS.set(LAYERS.get() + u64::from(lw) * u64::from(lh));
    let [s32, x, y] = [s, -at[0], -at[1]].map(|v| v as f32);
    let mut cmds = Vec::with_capacity(group.len() + 2);
    cmds.push(PaintCmd::PushTransform { matrix: [s32, 0.0, 0.0, s32, x, y] });
    cmds.extend_from_slice(group);
    cmds.push(PaintCmd::PopTransform);
    crate::shift::bake_transforms(&mut cmds);
    DEPTH.set(depth + 1);
    run_cmds(&mut layer, &cmds, lw, lh, None, fonts, images);
    DEPTH.set(depth);
    // From the pixels of `dst` to those of the layer.
    let row = |r: usize, d: f64| -> [f32; 3] {
        std::array::from_fn(|c| (inv[r * 3 + c] * s - inv[6 + c] * d) as f32)
    };
    let to = [row(0, at[0]), row(1, at[1]), std::array::from_fn(|c| inv[6 + c] as f32)];
    // Only where there is something on it, a pixel more on each side.
    let ink = inked(&layer);
    let x = (f64::from(ink[0]) - 1.0 + at[0]) / s;
    let y = (f64::from(ink[1]) - 1.0 + at[1]) / s;
    let (w, h) = (size(ink[0], ink[2]) + 2.0, size(ink[1], ink[3]) + 2.0);
    let r = Rect { x: x as f32, y: y as f32, width: (w / s) as f32, height: (h / s) as f32 };
    let outline = map.outline(r);
    if !px_empty(ink) {
        warp(dst, &layer, &to, seen, &outline, if rough { 1 } else { SAMPLES });
    }
    seen
}

/// The part of `layer` with anything on it.
fn inked(layer: &Pixmap) -> Px {
    let mut ink = PX_EMPTY;
    for (y, row) in layer.data().chunks_exact(layer.width() as usize * 4).enumerate() {
        let Some(from) = row.iter().position(|v| *v != 0) else { continue };
        let to = row.iter().rposition(|v| *v != 0).unwrap_or(from);
        let (y, from, to) = (y as i32, from as i32 / 4, to as i32 / 4 + 1);
        ink = match ink {
            PX_EMPTY => [from, y, to, y + 1],
            [l, t, r, _] => [l.min(from), t, r.max(to), y + 1],
        };
    }
    ink
}

/// The first and last x of the convex `outline` in the pixel row `y`, and a pixel
/// more on each side.
fn span(outline: &[[f64; 3]], y: i32) -> (i32, i32) {
    let (top, bottom) = (f64::from(y) - 1.0, f64::from(y) + 2.0);
    let (mut lo, mut hi) = (f64::INFINITY, f64::NEG_INFINITY);
    for (i, a) in outline.iter().enumerate() {
        let b = &outline[(i + 1) % outline.len()];
        let mut put = |x: f64| (lo, hi) = (lo.min(x), hi.max(x));
        if (top..=bottom).contains(&a[1]) {
            put(a[0]);
        }
        for y in [top, bottom] {
            if (a[1] < y) != (b[1] < y) {
                put(a[0] + (b[0] - a[0]) * (y - a[1]) / (b[1] - a[1]));
            }
        }
    }
    ((lo - 1.0).floor() as i32, (hi + 1.0).ceil() as i32)
}

/// Put `src` over the pixels `area` of `dst` in `outline`, each of which is at `to`
/// in it; `samples`: the most on each axis.
fn warp(
    dst: &mut Pixmap,
    src: &Pixmap,
    to: &[[f32; 3]; 3],
    area: Px,
    outline: &[[f64; 3]],
    samples: i32,
) {
    let (width, height) = (src.width(), src.height());
    let from = src.data();
    // A pixel of `src`; outside of it there is nothing.
    let pixel = |x: i32, y: i32| -> u32 {
        if x as u32 >= width || y as u32 >= height {
            return 0;
        }
        let i = (y as usize * width as usize + x as usize) * 4;
        from[i..i + 4].try_into().map_or(0, u32::from_le_bytes)
    };
    let [a, b, q] = to;
    let stride = dst.width() as usize;
    for y in area[1]..area[3] {
        let (from_x, to_x) = span(outline, y);
        let (mut x, to_x) = (area[0].max(from_x), area[2].min(to_x));
        while x < to_x {
            // Eight pixels lie as on a plane straight ahead, unless it is near.
            let from_x = x;
            let cy = y as f32 + 0.5;
            let near = |x: f32| q[0] * x + q[1] * cy + q[2];
            let ends = (near(x as f32), near(x as f32 + 8.0));
            let flat = ends.0 > 0.0 && (ends.0 - ends.1).abs() < 0.1 * ends.0;
            x = if flat { to_x.min(x + 8) } else { x + 1 };
            let cx = (from_x + x) as f32 / 2.0;
            let w = near(cx);
            if w <= 0.0 {
                continue; // behind the eye
            }
            let u = (a[0] * cx + a[1] * cy + a[2]) / w;
            let v = (b[0] * cx + b[1] * cy + b[2]) / w;
            let step = |i: usize| ((a[i] - u * q[i]) / w, (b[i] - v * q[i]) / w);
            let (right, down) = (step(0), step(1));
            // What one pixel covers is taken in steps of one of `src`, two where that
            // is many: a sample is between four pixels. It goes along the longer side,
            // and across that as far as it is wide.
            let (l, m) = (right.0.hypot(right.1), down.0.hypot(down.1));
            let across = (right.0 * down.1 - right.1 * down.0).abs() / l.max(m);
            let count = |s: f32| if s <= 2.0 { s - 0.25 } else { s * 0.6 };
            let count = |s| (count(s) as i32 + 1).min(samples);
            let nx = count(if l >= m { l } else { across });
            let ny = count(if l >= m { across } else { m });
            let (dx, dy) = (1.0 / nx as f32, 1.0 / ny as f32);
            // In 1/65536 of a pixel: the first sample, and from one to the next.
            let fixed = |v: f32| (v * 65536.0) as i32;
            let (ox, oy) = (from_x as f32 + dx / 2.0 - cx, dy / 2.0 - 0.5);
            // (And 1/32: it is taken in 1/16, rounded.)
            let half = 0.5 - 1.0 / 32.0;
            let first = [
                fixed(u - half + right.0 * ox + down.0 * oy),
                fixed(v - half + right.1 * ox + down.1 * oy),
            ];
            let next = [fixed(right.0 * dx), fixed(right.1 * dx)];
            let lower = [fixed(down.0 * dy), fixed(down.1 * dy)];
            let of = dx * dy / 256.0;
            for k in 0..x - from_x {
                let mut sum = [0u32; 4];
                for j in 0..ny {
                    let at = |c: usize, i: i32| {
                        let along = next[c].wrapping_mul(k * nx + i);
                        first[c].wrapping_add(along).wrapping_add(lower[c].wrapping_mul(j))
                    };
                    for i in 0..nx {
                        let (u, v) = (at(0, i), at(1, i));
                        let (fu, fv) = ((u >> 12 & 15) as u32, (v >> 12 & 15) as u32);
                        let (u, v) = (u >> 16, v >> 16);
                        let four =
                            [pixel(u, v), pixel(u + 1, v), pixel(u, v + 1), pixel(u + 1, v + 1)];
                        // Two colours at once, in 16 bits each.
                        let parts = |shift: u32| {
                            let c = four.map(|p| p >> shift & 0xff_00ff);
                            let top = c[0] * (16 - fu) + c[1] * fu;
                            top * (16 - fv) + (c[2] * (16 - fu) + c[3] * fu) * fv
                        };
                        let [a, b, c, d] = four;
                        let (p, q) = match a == b && a == c && a == d {
                            true => ((a & 0xff_00ff) << 8, a & 0xff00_ff00),
                            false => (parts(0), parts(8)),
                        };
                        let four = [p & 0xffff, q & 0xffff, p >> 16, q >> 16];
                        (0..4).for_each(|k| sum[k] += four[k]);
                    }
                }
                let over = sum.map(|v| (v as f32 * of + 0.5) as u32);
                if over[3] == 0 {
                    continue;
                }
                let i = (y as usize * stride + (from_x + k) as usize) * 4;
                let under = &mut dst.data_mut()[i..i + 4];
                let left = 255 - over[3];
                if left == 0 {
                    under.copy_from_slice(&over.map(|v| v as u8));
                    continue;
                }
                // (Rounded alike, so no colour gets above its alpha.)
                for (d, o) in under.iter_mut().zip(over) {
                    *d = (o + (u32::from(*d) * left + 127) / 255) as u8;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use starfish_net::{LocalLoader, Url};

    /// The pixels of the layers a page with `body` takes, 800px wide.
    fn layers(body: &str) -> u64 {
        let base = Url::parse("http://example.com/").unwrap();
        let html = format!("<body style='margin:0;font:16px/20px sans-serif'>{body}");
        let page = crate::Page::load(&html, &base, 800.0, &LocalLoader, Default::default());
        super::LAYERS.set(0);
        page.render(800.0, 0.0);
        super::LAYERS.get()
    }

    // E148-M7
    #[test]
    fn a_layer_is_as_large_as_its_text() {
        let text = "Some longer description of it".repeat(2);
        let one = "transform:perspective(600px) rotateY(5deg)";
        let n = layers(&format!("<div style='height:20px;width:500px;{one}'>{text}</div>"));
        assert!(n > 20 * 300 && n < 100 * 600, "{n}");
    }

    #[test]
    fn planes_in_planes_take_no_more_than_side_by_side() {
        let nested = |n: usize, style: &str| {
            let one = format!(
                "<div style='background:#0101;padding:1px;height:60px;{style};\
                 transform:perspective(900px) rotateY(1deg)'>"
            );
            layers(&(one.repeat(n) + &"</div>".repeat(n)))
        };
        let one = nested(1, "");
        assert!(one >= 800 * 60);
        // (Each is a little larger than what it is in.)
        assert!(nested(20, "") < 20 * 3 * one, "{} {one}", nested(20, ""));
        // Where each one needs the layer of that around it, too, they get smaller.
        let (ten, forty) = (nested(10, "overflow:hidden"), nested(40, "overflow:hidden"));
        assert!(forty < ten * 3 / 2 && ten < 12 * one, "{ten} {forty} {one}");
    }
}
