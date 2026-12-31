//! E104-M3: rasterise one glyph from its outline, when it is first drawn.
//!
//! Ported from `fontdue` 0.9.3 (`font.rs`, `math.rs`, `raster.rs`; Copyright
//! (c) 2019 Joe C, used under its MIT license) so that the coverage stays
//! byte-identical, with two differences: `fontdue::Font` flattens every
//! outline of a face when it is loaded (25–29 bytes per byte of the file, 19
//! MB for DejaVu Sans), this keeps nothing; and the accumulation buffer is
//! written with checked indexing. `fontdue` is a dev-dependency now: the
//! tests compare the two over every glyph of the vendored faces.

use rustybuzz::ttf_parser::{Face, GlyphId, OutlineBuilder};

use crate::font::GlyphBitmap;

/// The size (px per em) curves are flattened for, and how far (px, twice) a
/// chord may be off: `fontdue`'s default `FontSettings::scale`.
const FLATTEN_PX: f32 = 40.0;
const FLATTEN_ERROR: f32 = 3.0;
/// E152-M1: above this size (px per em) the chords would be seen: they are closer to the
/// curve by as much as the pixels are smaller then.
const SMOOTH_PX: f32 = 64.0;

/// E152-M2: the most lines an outline is made into; the largest mask of a glyph, and
/// the most pixels its lines go through. (4096px high text is far below.) A font of a
/// page may be made to need any amount.
const MAX_LINES: usize = 1 << 20;
const MAX_PIXELS: usize = 1 << 26;
const MAX_STEPS: usize = 1 << 28;

/// Whether a mask of this size, of an outline of `lines` lines, may be made.
pub(crate) fn reasonable(width: usize, height: usize, lines: usize) -> bool {
    width.saturating_mul(height) <= MAX_PIXELS
        && width.saturating_add(height).saturating_mul(lines) <= MAX_STEPS
}

/// `v` less its whole part; unlike `f32::fract`, `-0.0` stays `-0.0`, which
/// `rasterize` (as `fontdue`) tells from `0.0`.
fn fract(v: f32) -> f32 {
    v - v as i32 as f32
}

#[derive(Copy, Clone, PartialEq, Default)]
struct Point {
    x: f32,
    y: f32,
}

/// A flattened outline edge and what stepping through its pixels needs.
struct Line {
    from: Point,
    to: Point,
    /// 1 where a whole coordinate belongs to the pixel before it: start x / y
    /// when the line goes backwards, end x / y when it goes forwards.
    nudge: [u32; 4],
    /// From the start pixel to the first pixel border crossed.
    first: [f32; 2],
    /// Both ends at the same x in the outline (before `place` rounds).
    vertical: bool,
}

impl Line {
    fn new(from: Point, to: Point, vertical: bool) -> Line {
        let start = |a: f32, b: f32| if b >= a { (0, 1.0) } else { (1, 0.0) };
        let ((nx, fx), (ny, fy)) = (start(from.x, to.x), start(from.y, to.y));
        let nudge = [nx, ny, (to.x > from.x) as u32, (to.y > from.y) as u32];
        Line { from, to, nudge, first: [fx, fy], vertical }
    }
}

/// Collects an outline as lines, in font units.
struct Outline {
    lines: Vec<Line>,
    min: Point,
    max: Point,
    start: Point,
    at: Point,
    area: f32,
    max_area: f32,
}

impl Outline {
    fn push(&mut self, a: Point, b: Point) {
        // Horizontal lines cover nothing; only exactly equal counts.
        if a.y.to_bits() == b.y.to_bits() {
            return;
        }
        self.area += (b.y - a.y) * (b.x + a.x);
        self.lines.push(Line::new(a, b, a.x.to_bits() == b.x.to_bits()));
        for p in [a, b] {
            self.min = Point { x: self.min.x.min(p.x), y: self.min.y.min(p.y) };
            self.max = Point { x: self.max.x.max(p.x), y: self.max.y.max(p.y) };
        }
    }

    /// Flatten `curve` (its point at `t`) from the current point to `end`.
    fn flatten(&mut self, end: Point, curve: impl Fn(f32) -> Point) {
        let mut stack = vec![(self.at, 0.0, end, 1.0)];
        while let Some((a, at, c, ct)) = stack.pop().filter(|_| self.lines.len() < MAX_LINES) {
            let bt = (at + ct) * 0.5;
            let b = curve(bt);
            // Twice the area of the triangle a-b-c.
            let area = (b.x - a.x) * (c.y - a.y) - (c.x - a.x) * (b.y - a.y);
            if area.abs() > self.max_area {
                stack.push((a, at, b, bt));
                stack.push((b, bt, c, ct));
            } else {
                self.push(a, c);
            }
        }
        self.at = end;
    }

    /// Move the box's top left to the origin, y down, every contour wound
    /// the same way.
    fn place(&mut self) {
        if self.lines.is_empty() {
            (self.min, self.max) = (Point::default(), Point::default());
        }
        let (min, max, reverse) = (self.min, self.max, self.area > 0.0);
        let map = |p: Point| Point { x: p.x - min.x, y: (p.y - max.y).abs() };
        for l in &mut self.lines {
            let (a, b) = if reverse { (l.to, l.from) } else { (l.from, l.to) };
            *l = Line::new(map(a), map(b), l.vertical);
        }
    }
}

impl OutlineBuilder for Outline {
    fn move_to(&mut self, x: f32, y: f32) {
        self.start = Point { x, y };
        self.at = self.start;
    }

    fn line_to(&mut self, x: f32, y: f32) {
        let next = Point { x, y };
        self.push(self.at, next);
        self.at = next;
    }

    fn quad_to(&mut self, x1: f32, y1: f32, x: f32, y: f32) {
        let (p, end) = (self.at, Point { x, y });
        self.flatten(end, |t| {
            let tm = 1.0 - t;
            let (a, b, c) = (tm * tm, 2.0 * tm * t, t * t);
            Point { x: a * p.x + b * x1 + c * x, y: a * p.y + b * y1 + c * y }
        });
    }

    fn curve_to(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, x: f32, y: f32) {
        let (p, end) = (self.at, Point { x, y });
        self.flatten(end, |t| {
            let tm = 1.0 - t;
            let (a, b) = (tm * tm * tm, 3.0 * (tm * tm) * t);
            let (c, d) = (3.0 * tm * (t * t), t * t * t);
            Point {
                x: a * p.x + b * x1 + c * x2 + d * x,
                y: a * p.y + b * y1 + c * y2 + d * y,
            }
        });
    }

    fn close(&mut self) {
        if self.start != self.at {
            self.push(self.at, self.start);
        }
        self.at = self.start;
    }
}

/// Signed-area accumulation buffer: each cell holds the change of coverage
/// at its pixel; the running sum along the rows is the coverage.
struct Accumulator {
    width: f32,
    cells: Vec<f32>,
}

impl Accumulator {
    fn add(&mut self, index: i32, height: f32, mid_x: f32) {
        // A negative index wraps to one past any buffer: not drawn.
        let pair = self.cells.get_mut(index as usize..).and_then(|c| c.first_chunk_mut::<2>());
        if let Some([a, b]) = pair {
            let m = height * mid_x;
            *a += height - m;
            *b += m;
        }
    }

    /// Add the line `l` scaled by `scale` and moved by `(ox, oy)`.
    fn line(&mut self, l: &Line, scale: f32, ox: f32, oy: f32) {
        let (x0, y0) = (l.from.x * scale + ox, l.from.y * scale + oy);
        let (x1, y1) = (l.to.x * scale + ox, l.to.y * scale + oy);
        // The pixel of each end: one ulp down where `nudge` says so.
        let cell = |v: f32, nudge: u32| f32::from_bits(v.to_bits().wrapping_sub(nudge)) as i32 as f32;
        let (start_x, start_y) = (cell(x0, l.nudge[0]), cell(y0, l.nudge[1]));
        let (end_x, end_y) = (cell(x1, l.nudge[2]), cell(y1, l.nudge[3]));
        let (mut target_x, mut target_y) = (start_x + l.first[0], start_y + l.first[1]);
        let index = |x: f32, y: f32| (x + y * self.width) as i32;
        let (mut at, end) = (index(start_x, start_y), index(end_x, end_y));
        let (dx, dy) = (l.to.x - l.from.x, l.to.y - l.from.y);
        let row = self.width as i32;

        if l.vertical {
            let sy = 1f32.copysign(y1 - y0);
            let mid_x = fract(x0);
            let mut y_prev = y0;
            for _ in 0..(start_y - end_y).abs() as i32 {
                self.add(at, y_prev - target_y, mid_x);
                at += if sy < 0.0 { -row } else { row };
                y_prev = target_y;
                target_y += sy;
            }
            self.add(end, y_prev - y1, mid_x);
            return;
        }

        // Per unit of the outline first, then scaled: the order of the
        // roundings is part of the result.
        let tdx = (if dx == 0.0 { f32::MAX } else { 1.0 / dx }) * (1.0 / scale);
        let tdy = 1.0 / dy * (1.0 / scale);
        let (dx, dy) = (dx * scale, dy * scale);
        let (sx, sy) = (1f32.copysign(tdx), 1f32.copysign(tdy));
        let mut tmx = tdx * (target_x - x0);
        let mut tmy = tdy * (target_y - y0);
        let (tdx, tdy) = (tdx.abs(), tdy.abs());
        let (mut x_prev, mut y_prev) = (x0, y0);
        for _ in 0..((start_x - end_x).abs() + (start_y - end_y).abs()) as i32 {
            let (here, x_next, y_next) = (at, target_x, target_y);
            let (x_next, y_next) = if tmx < tmy {
                let y = tmx * dy + y0;
                tmx += tdx;
                target_x += sx;
                at += sx as i32;
                (x_next, y)
            } else {
                let x = tmy * dx + x0;
                tmy += tdy;
                target_y += sy;
                at += if sy < 0.0 { -row } else { row };
                (x, y_next)
            };
            self.add(here, y_prev - y_next, fract((x_prev + x_next) / 2.0));
            (x_prev, y_prev) = (x_next, y_next);
        }
        self.add(end, y_prev - y1, fract((x_prev + x1) / 2.0));
    }

    /// The coverage of the first `len` cells, summed four at a time as
    /// `fontdue`'s SSE2 path does (float addition is not associative).
    fn coverage(&self, len: usize) -> Vec<u8> {
        let mut out = Vec::with_capacity(len + 3);
        let mut sum = 0.0;
        for c in self.cells.chunks_exact(4) {
            let (b, c_, d) = (c[1] + c[0], c[2] + c[1], c[3] + c[2]);
            let x = [c[0] + sum, b + sum, (c_ + c[0]) + sum, (d + b) + sum];
            out.extend(x.map(|v| (v * 255.9).abs() as u8));
            sum = x[3];
        }
        out.truncate(len);
        out
    }
}

/// Rasterise glyph `id` of `face` at `px` pixels per em. `px == 0` and a
/// glyph without an outline (space) give an empty mask.
/// E211-M1: the top and bottom of one that is a single box (a dash, a block element, Ahem)
/// are on whole pixels, as a hinter puts them.
pub(crate) fn rasterize(face: &Face, id: u16, px: f32) -> GlyphBitmap {
    draw(face, id, px, true)
}

/// The mask of a box from `min` to `max` (px, y up): its rows are whole.
fn bar(min: Point, max: Point, advance: f32) -> Option<GlyphBitmap> {
    let (left, right) = (min.x.floor(), max.x.ceil());
    let bottom = min.y.round();
    let top = max.y.round().max(bottom + 1.0);
    let (width, height) = ((right - left) as usize, (top - bottom) as usize);
    if !reasonable(width, height, 2) {
        return None;
    }
    let row = (0..width).map(|i| {
        let x = left + i as f32;
        (((x + 1.0).min(max.x) - x.max(min.x)).max(0.0) * 255.9) as u8
    });
    let coverage = row.collect::<Vec<_>>().repeat(height);
    Some(GlyphBitmap { width, height, left: left as i32, top: top as i32, advance, coverage })
}

fn draw(face: &Face, id: u16, px: f32, hint: bool) -> GlyphBitmap {
    let empty = GlyphBitmap { width: 0, height: 0, left: 0, top: 0, advance: 0.0, coverage: Vec::new() };
    if px <= 0.0 {
        return empty;
    }
    let upem = face.units_per_em() as f32;
    let scale = px / upem;
    let far = Point { x: f32::MAX, y: f32::MAX };
    let mut outline = Outline {
        lines: Vec::new(),
        min: far,
        max: Point { x: f32::MIN, y: f32::MIN },
        start: Point::default(),
        at: Point::default(),
        area: 0.0,
        max_area: FLATTEN_ERROR * 2.0 * (upem / FLATTEN_PX) * (SMOOTH_PX / px).min(1.0).powi(2),
    };
    face.outline_glyph(GlyphId(id), &mut outline);
    outline.place();

    let (min, max) = (outline.min, outline.max);
    // (Its horizontal edges are not in there.)
    let whole = |l: &Line| l.vertical && (l.from.y - l.to.y).abs() == max.y - min.y;
    // (One that does not fill its cell is `l` or a dash, and looks like the text beside it.)
    let wide = max.x - min.x >= face.glyph_hor_advance(GlyphId(id)).unwrap_or(0) as f32;
    let boxed = hint && wide && outline.lines.len() == 2 && outline.lines.iter().all(whole);
    let (xmin, ymin) = (min.x * scale, min.y * scale);
    let (w, h) = ((max.x - min.x) * scale, (max.y - min.y) * scale);
    let up = |v: f32| if v.is_sign_negative() { v + 1.0 } else { v };
    let ox = up(fract(xmin));
    let oy = up(fract(1.0 - fract(h) - fract(ymin)));
    let (width, height) = ((w + ox).ceil() as usize, (h + oy).ceil() as usize);
    let advance = scale * face.glyph_hor_advance(GlyphId(id)).unwrap_or(0) as f32;
    if boxed {
        let at = |p: Point| Point { x: p.x * scale, y: p.y * scale };
        return bar(at(min), at(max), advance).unwrap_or(GlyphBitmap { advance, ..empty });
    }
    if !reasonable(width, height, outline.lines.len()) {
        return GlyphBitmap { advance, ..empty };
    }
    let mut acc = Accumulator {
        width: width as f32,
        cells: vec![0.0; (width * height + 3).next_multiple_of(4)],
    };
    // Vertical lines first, as `fontdue` adds them.
    let (v, m): (Vec<&Line>, Vec<&Line>) =
        outline.lines.iter().partition(|l| l.vertical);
    for l in v.into_iter().chain(m) {
        acc.line(l, scale, ox, oy);
    }
    GlyphBitmap {
        width,
        height,
        left: xmin.floor() as i32,
        // The bottom row sits at floor(ymin) above the baseline.
        top: ymin.floor() as i32 + height as i32,
        advance,
        coverage: acc.coverage(width * height),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Compare every glyph of the face in `bytes` with `fontdue`; returns
    /// (glyphs with pixels, glyphs only we draw: `fontdue` loads what the
    /// cmap and GSUB name, and leaves the rest of a face empty).
    fn compare(bytes: &[u8], index: u32, sizes: &[f32]) -> (usize, usize) {
        let settings = fontdue::FontSettings { collection_index: index, ..Default::default() };
        let theirs = fontdue::Font::from_bytes(bytes, settings).unwrap();
        let face = Face::parse(bytes, index).unwrap();
        let (mut drawn, mut extra) = (0, 0);
        for id in 0..face.number_of_glyphs() {
            for &px in sizes {
                let (m, coverage) = theirs.rasterize_indexed(id, px);
                let ours = draw(&face, id, px, false);
                if m.width == 0 && m.advance_width == 0.0 && (ours.width > 0 || ours.advance > 0.0) {
                    extra += 1;
                    continue;
                }
                let want = (m.width, m.height, m.xmin, m.ymin + m.height as i32, m.advance_width);
                let got = (ours.width, ours.height, ours.left, ours.top, ours.advance);
                assert_eq!(got, want, "glyph {id} at {px}");
                assert!(ours.coverage == coverage, "pixels of glyph {id} at {px}");
                drawn += (m.width > 0) as usize;
            }
        }
        (drawn, extra)
    }

    #[test]
    fn every_glyph_of_the_vendored_faces_is_fontdues_bitmap() {
        for (i, bytes) in crate::font::VENDORED.iter().enumerate() {
            let (drawn, _) = compare(bytes, 0, &[13.0, 16.0, 40.5]);
            assert!(drawn > 100, "face {i}: {drawn}");
        }
    }

    /// E211-M1
    #[test]
    fn a_box_has_whole_rows() {
        let face = Face::parse(crate::font::VENDORED[0], 0).unwrap();
        let block = face.glyph_index('\u{2588}').unwrap().0;
        for px in [9.0, 13.0, 16.0, 40.5] {
            let (g, soft) = (rasterize(&face, block, px), draw(&face, block, px, false));
            // (Each edge moves by less than a row.)
            let bottom = |g: &GlyphBitmap| g.top - g.height as i32;
            assert!(g.height >= 1 && g.top.abs_diff(soft.top) <= 1 && bottom(&g).abs_diff(bottom(&soft)) <= 1);
            let row = &g.coverage[..g.width];
            assert!(row[1..g.width - 1].iter().all(|&c| c == 255), "{row:?}");
            assert!(g.coverage.chunks(g.width).all(|r| r == row));
        }
    }

    /// `cargo test -p starfish-paint --release installed_faces -- --ignored`
    #[test]
    #[ignore = "depends on the fonts of the machine"]
    fn every_glyph_of_the_installed_faces_is_fontdues_bitmap() {
        let mut db = fontdb::Database::new();
        db.load_system_fonts();
        for f in db.faces() {
            db.with_face_data(f.id, |bytes, index| {
                let settings = fontdue::FontSettings { collection_index: index, ..Default::default() };
                let ok = fontdue::Font::from_bytes(bytes, settings).is_ok();
                let counts = ok.then(|| compare(bytes, index, &[16.0]));
                println!("{} {counts:?}", f.post_script_name);
            });
        }
    }
}
