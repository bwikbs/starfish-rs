//! E148-M2: what is drawn on a plane in space, as it is seen: the group is drawn
//! at least as large as its nearest part, then each pixel takes the part of it that is
//! behind it.

use starfish_layout::{invert3, Map, Rect};
use tiny_skia::Pixmap;

use crate::display::PaintCmd;
use crate::font::FontDb;
use crate::image_store::ImageStore;
use crate::raster::{drawn_px, px_empty, px_grow, px_meet, px_of, run_cmds, Px, PX_EMPTY};

/// The most pixels, and the most samples of one on each axis.
const LAYER: f64 = (1 << 23) as f64;
const SAMPLES: f32 = 5.0;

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
    let (drawn, reach) = drawn_px(group);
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
    let seen = map.rect(r);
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
            ((m[c] - px / pw * m[6 + c]) / pw).hypot((m[3 + c] - py / pw * m[6 + c]) / pw)
        };
        along(0).max(along(1))
    });
    // (A whole number of times, so that boxes start and end on its pixels.)
    let most = large.into_iter().fold(1.0, f64::max).min(8.0).ceil();
    // No more than there is to see of it: a corner can be next to the eye.
    let shown = size(seen[0], seen[2]) * size(seen[1], seen[3]);
    let most = most.min((4.0 * shown / (w * h)).sqrt().ceil()).max(1.0);
    let s = most.min((LAYER / (w * h)).sqrt());
    let at = [(f64::from(area[0]) * s).floor() - 1.0, (f64::from(area[1]) * s).floor() - 1.0];
    let (lw, lh) = ((w * s).ceil() as u32 + 3, (h * s).ceil() as u32 + 3);
    let Some(mut layer) = Pixmap::new(lw, lh) else { return PX_EMPTY };
    let [s32, x, y] = [s, -at[0], -at[1]].map(|v| v as f32);
    let mut cmds = Vec::with_capacity(group.len() + 2);
    cmds.push(PaintCmd::PushTransform { matrix: [s32, 0.0, 0.0, s32, x, y] });
    cmds.extend_from_slice(group);
    cmds.push(PaintCmd::PopTransform);
    crate::shift::bake_transforms(&mut cmds);
    run_cmds(&mut layer, &cmds, lw, lh, None, fonts, images);
    // From the pixels of `dst` to those of the layer.
    let row = |r: usize, d: f64| -> [f32; 3] {
        std::array::from_fn(|c| (inv[r * 3 + c] * s - inv[6 + c] * d) as f32)
    };
    let to = [row(0, at[0]), row(1, at[1]), std::array::from_fn(|c| inv[6 + c] as f32)];
    warp(dst, &layer, &to, seen);
    seen
}

/// Put `src` over the pixels `area` of `dst`, each of which is at `to` in it.
fn warp(dst: &mut Pixmap, src: &Pixmap, to: &[[f32; 3]; 3], area: Px) {
    let (width, height) = (src.width() as i32, src.height() as i32);
    let from = src.data();
    // A pixel of `src`; outside of it there is nothing.
    let pixel = |x: i32, y: i32| -> [f32; 4] {
        if x < 0 || y < 0 || x >= width || y >= height {
            return [0.0; 4];
        }
        let i = (y as usize * width as usize + x as usize) * 4;
        [0, 1, 2, 3].map(|k| f32::from(from[i + k]))
    };
    let [a, b, q] = to;
    let stride = dst.width() as usize;
    for y in area[1]..area[3] {
        for x in area[0]..area[2] {
            let (cx, cy) = (x as f32 + 0.5, y as f32 + 0.5);
            let w = q[0] * cx + q[1] * cy + q[2];
            if w <= 0.0 {
                continue;
            }
            let (u, v) = ((a[0] * cx + a[1] * cy + a[2]) / w, (b[0] * cx + b[1] * cy + b[2]) / w);
            // What one pixel covers is taken in steps of one of `src`, two where that
            // is many: a sample is between four pixels.
            let step = |i: usize| ((a[i] - u * q[i]) / w).abs().max(((b[i] - v * q[i]) / w).abs());
            let count = |s: f32| if s <= 2.0 { s - 0.25 } else { s * 0.6 };
            let [nx, ny] = [step(0), step(1)].map(|s| count(s).ceil().clamp(1.0, SAMPLES));
            let far = step(0) + step(1) + 1.0;
            let beside = |at: f32, len: i32| at < -far || at > len as f32 + far;
            if beside(u, width) || beside(v, height) {
                continue;
            }
            let mut sum = [0f32; 4];
            for j in 0..ny as i32 {
                for i in 0..nx as i32 {
                    let sx = x as f32 + (i as f32 + 0.5) / nx;
                    let sy = y as f32 + (j as f32 + 0.5) / ny;
                    let w = q[0] * sx + q[1] * sy + q[2];
                    if w <= 0.0 {
                        continue;
                    }
                    let u = (a[0] * sx + a[1] * sy + a[2]) / w - 0.5;
                    let v = (b[0] * sx + b[1] * sy + b[2]) / w - 0.5;
                    let (fu, fv) = (u - u.floor(), v - v.floor());
                    let (iu, iv) = (u.floor() as i32, v.floor() as i32);
                    let corners = [
                        (pixel(iu, iv), (1.0 - fu) * (1.0 - fv)),
                        (pixel(iu.saturating_add(1), iv), fu * (1.0 - fv)),
                        (pixel(iu, iv.saturating_add(1)), (1.0 - fu) * fv),
                        (pixel(iu.saturating_add(1), iv.saturating_add(1)), fu * fv),
                    ];
                    for (p, part) in corners {
                        (0..4).for_each(|k| sum[k] += p[k] * part);
                    }
                }
            }
            let of = 1.0 / (nx * ny);
            if sum[3] * of < 0.5 {
                continue;
            }
            let i = (y as usize * stride + x as usize) * 4;
            let under = &mut dst.data_mut()[i..i + 4];
            let left = 1.0 - sum[3] * of / 255.0;
            // (Rounded alike, so no colour gets above its alpha.)
            for (d, s) in under.iter_mut().zip(sum) {
                *d = (s * of + f32::from(*d) * left + 0.5) as u8;
            }
        }
    }
}
