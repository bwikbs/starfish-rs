//! Text decoration lines (E41), where and as thick as Chrome draws them.

use starfish_css::Rgba;
use starfish_layout::{FontQuery, LayoutBox, Rect};
use starfish_style::{BlendMode, ComputedStyle, DecorationPaint, Direction, TextOrientation, TextDecorationLine, TextDecorationStyle, UnderlinePosition};
use tiny_skia::{Path, PathBuilder, PathSegment, Point};

use crate::display::PaintCmd;
use crate::font::FontDb;

/// The lines drawn before the text, and the one drawn over it.
pub(crate) const UNDER_TEXT: [TextDecorationLine; 2] = [TextDecorationLine::UNDERLINE, TextDecorationLine::OVERLINE];
pub(crate) const OVER_TEXT: [TextDecorationLine; 1] = [TextDecorationLine::LINE_THROUGH];

/// A run of text and where its lines go: from `x`, for `len`, with the text's
/// top at `y`. In vertical text, before it is turned.
pub(crate) struct Run<'a> {
    pub b: &'a LayoutBox,
    pub style: &'a ComputedStyle,
    pub text: &'a str,
    pub q: &'a FontQuery<'a>,
    pub fonts: &'a FontDb,
    pub x: f32,
    pub y: f32,
    pub len: f32,
    pub ascent: f32,
    pub descent: f32,
    pub vertical: bool,
    /// E222-M3: the lines are those of a highlight, as long as this text; how far it goes on
    /// before and after.
    pub own: Option<(f32, f32)>,
}

impl Run<'_> {
    /// Where its character `at` starts.
    pub fn x_of(&self, at: usize) -> f32 {
        // E140-M2: at most the run: one mark can be half width.
        self.x + self.fonts.advance_width(&self.part(0, at), self.q).min(self.len)
    }

    pub fn part(&self, from: usize, to: usize) -> String {
        self.text.chars().skip(from).take(to - from).collect()
    }

    /// `text`, a part of it, from `x`.
    pub fn glyphs(&self, text: String, x: f32, color: Rgba) -> PaintCmd {
        let style = self.style;
        PaintCmd::GlyphRun {
            origin: (x, self.y),
            text,
            font_size: style.font_size,
            weight: style.font_weight,
            style: style.font_style,
            family: style.font_family.clone(),
            color,
            ascent: self.ascent,
            letter_spacing: style.letter_spacing,
            word_spacing: style.word_spacing,
            features: style.run_features(self.b.half), // E46-M2
            kerning: style.font_kerning,
            variations: style.font_variations().to_vec(), // E46-M3
        }
    }

    /// The shadow of `text`, a part of it.
    pub fn shadow(&self, text: String, origin: (f32, f32), color: Rgba, blur: f32) -> PaintCmd {
        let style = self.style;
        PaintCmd::GlyphShadow {
            origin,
            text,
            font_size: style.font_size,
            weight: style.font_weight,
            style: style.font_style,
            family: style.font_family.clone(),
            color,
            ascent: self.ascent,
            letter_spacing: style.letter_spacing,
            word_spacing: style.word_spacing,
            features: style.run_features(self.b.half), // E46-M2
            kerning: style.font_kerning,
            variations: style.font_variations().to_vec(), // E46-M3
            blur,
        }
    }

    /// Draw `lines` of every box that decorates the text; `color`: of their shadow.
    pub fn draw(&self, lines: &[TextDecorationLine], color: Option<Rgba>, out: &mut Vec<PaintCmd>) {
        // E95-M5: each decorating box (E93-M4: propagated ones too) draws its own
        // lines in its own color / style / thickness (E41-M1/M2), outermost first.
        let boxes = self.style.decoration_boxes();
        let boxes = boxes.as_slice();
        // E94-M2: up to the next run on the line the box covers too (layout).
        let trail = |i: usize| if self.own.is_none() && i < self.b.deco_trail_boxes as usize { self.b.deco_trail } else { 0.0 };
        // E159-M2: and the space before the run that the box starts with.
        let (space, first, end) = self.b.deco_lead;
        let lead = |i: usize| if self.own.is_none() && (first as usize..end as usize).contains(&i) { space } else { 0.0 };
        for (i, p) in boxes.iter().enumerate() {
            for &which in lines {
                // An inner box drawing the same line over it hides it.
                let hidden = boxes.iter().enumerate().skip(i + 1).any(|(j, q)| {
                    let inner = DecorationPaint { line: p.line, ..*q };
                    q.line.contains(which) && inner == *p && trail(j) == trail(i) && lead(j) == lead(i)
                });
                if !p.line.contains(which) || hidden {
                    continue;
                }
                // E216-M3
                let font = (p.from_font != (false, false)).then(|| self.fonts.underline(self.q)).flatten();
                let t = font.filter(|_| p.from_font.0).map_or(p.thickness, |f| f.1.floor().max(1.0));
                let right = self.vertical && !self.style.on_its_side();
                let under = right || p.position == UnderlinePosition::Under;
                // `second`: how far another line is, for `double` and `wavy`.
                let (y, second) = match which {
                    TextDecorationLine::UNDERLINE if right && p.position == UnderlinePosition::Right => {
                        (-t.floor() - p.offset.unwrap_or(0.0).round(), -(t + 1.0))
                    }
                    TextDecorationLine::UNDERLINE => {
                        let gap = match font.filter(|_| p.from_font.1) {
                            Some(f) => f.0,
                            None if p.offset.is_some() => 0.0,
                            None => (t / 2.0).ceil().max(1.0),
                        };
                        let below = if under { self.descent } else { gap };
                        (self.ascent + p.shift + below + p.offset.unwrap_or(0.0).round(), t + 1.0)
                    }
                    // E216-M3: it changes sides with an underline at the right (§2.6).
                    TextDecorationLine::OVERLINE if right && p.position == UnderlinePosition::Right => {
                        (self.ascent + p.shift + self.descent, t + 1.0)
                    }
                    TextDecorationLine::OVERLINE => (-t.floor(), -(t + 1.0)),
                    // shortcut: as if the box had the text's font family.
                    _ if p.font_size != self.q.size => {
                        let ascent = self.fonts.line_metrics(&FontQuery { size: p.font_size, ..*self.q }).ascent;
                        (2.0 * ascent / 3.0 - t / 2.0, (t + 1.0).floor())
                    }
                    _ => (2.0 * self.ascent / 3.0 - t / 2.0, (t + 1.0).floor()),
                };
                let color = color.unwrap_or(p.color);
                // E216-M3: its part of the line of an inset box.
                let (mut from, mut to) = (self.x - lead(i), self.x + self.len + trail(i));
                let ends = self.b.deco_ends.as_ref().filter(|_| self.own.is_none() && p.inset != [0.0; 2]).and_then(|e| e.get(i));
                if let Some(&(left, right, first, last)) = ends {
                    let (left, right) = (self.x + left, self.x + right);
                    from = if first { left } else { from.max(left) };
                    to = if last { right } else { to.min(right) };
                    if from >= to {
                        continue;
                    }
                }
                let line = Line { run: self, x: from, y: self.y + y, t, len: to - from, color, ink: which != TextDecorationLine::LINE_THROUGH && self.style.text_decoration_skip_ink };
                match p.style {
                    TextDecorationStyle::Solid => line.solid(&[0.0], out),
                    TextDecorationStyle::Double => line.solid(&[0.0, second], out),
                    TextDecorationStyle::Wavy if which == TextDecorationLine::LINE_THROUGH => line.patterned(0.0, p.style, out),
                    style => line.patterned(second, style, out),
                }
            }
        }
    }

    /// From where to where the glyphs reach between the heights `top` and
    /// `bottom` (from the baseline), with `by` more at both sides.
    fn ink(&self, top: f32, bottom: f32, by: f32) -> Vec<(f32, f32)> {
        let mut x = self.x;
        let mut out: Vec<(f32, f32)> = Vec::new();
        if self.vertical && self.style.text_orientation == TextOrientation::Upright && !self.style.on_its_side() {
            return self.upright_ink(top, bottom, by);
        }
        let all = self.style.skips_all_ink();
        for g in self.fonts.shape(self.text, self.q).iter() {
            let at = x + g.x_offset;
            x += g.x_advance;
            // Ideographs stand on the line.
            let ideograph = self.text.get(g.cluster..).and_then(|t| t.chars().next());
            if !all && ideograph.is_some_and(|c| matches!(c, '\u{2E80}'..='\u{9FFF}' | '\u{AC00}'..='\u{D7AF}' | '\u{F900}'..='\u{FAFF}' | '\u{FF00}'..='\u{FFEF}' | '\u{20000}'..='\u{3FFFF}')) {
                continue;
            }
            let q = g.query(self.q); // E149-M1
            let Some(path) = self.fonts.glyph_outline(g.face, g.glyph_id, &q) else { continue };
            if let Some((l, r)) = crossing(&path, top + g.y_offset, bottom + g.y_offset) {
                out.push((at + l - by, at + r + by));
            }
        }
        out.sort_by(|a, b| a.0.total_cmp(&b.0));
        out
    }

    /// E216-M3: the same of text that stands upright in a vertical line, a character below
    /// the other: turned as the line is, whose top is at the right.
    fn upright_ink(&self, top: f32, bottom: f32, by: f32) -> Vec<(f32, f32)> {
        let mut out = Vec::new();
        let width = self.b.dimensions().content.width;
        let right = ((width + self.ascent + self.descent) / 2.0).round();
        for (i, c) in self.text.chars().enumerate() {
            let text = c.to_string();
            let from = right - (width - self.fonts.advance_width(&text, self.q)) / 2.0 - self.ascent;
            for g in self.fonts.shape(&text, self.q).iter() {
                let Some(path) = self.fonts.glyph_outline(g.face, g.glyph_id, &g.query(self.q)) else { continue };
                let turned = tiny_skia::Transform::from_row(0.0, -1.0, 1.0, 0.0, self.ascent, from);
                let Some(path) = (*path).clone().transform(turned) else { continue };
                if let Some((l, r)) = crossing(&path, top, bottom) {
                    let at = self.x + i as f32 * self.q.size;
                    out.push((at + l - by, at + r + by));
                }
            }
        }
        out
    }

    /// E216-M3: from where to where there are spaces the lines leave out.
    fn spaces(&self) -> Vec<(f32, f32)> {
        const FAR: f32 = 1e7;
        let ([mut left, mut right, all], blank) = (self.style.skipped_spaces(), self.b.deco_blank);
        if self.style.direction == Direction::Rtl {
            (left, right) = (right, left);
        }
        let (left, right) = (all || left && blank.0, all || right && blank.1);
        if !left && !right || self.vertical && self.style.text_orientation == TextOrientation::Upright {
            return Vec::new();
        }
        if self.text.trim().is_empty() {
            return vec![(-FAR, FAR)];
        }
        let at = |i: usize| self.x + self.fonts.advance_width(&self.text[..i], self.q);
        let (first, last) = (self.text.len() - self.text.trim_start().len(), self.text.trim_end().len());
        let mut out = Vec::new();
        if left && (blank.0 || first > 0 || self.b.deco_lead.0 > 0.0) {
            out.push((-FAR, at(first)));
        }
        if all {
            let inner = self.text[first..last].match_indices(char::is_whitespace);
            out.extend(inner.map(|(i, s)| (at(first + i), at(first + i + s.len()))));
        }
        let over = blank.1 || last < self.text.len() || self.b.deco_trail > 0.0;
        // (The space after the last letter, too.)
        let extra = if all && self.b.deco_span.1 <= 0.0 { self.q.letter_spacing.max(0.0) } else { 0.0 };
        if right && (over || extra > 0.0) {
            out.push((at(last) - extra, FAR));
        }
        out
    }
}

struct Line<'a> {
    run: &'a Run<'a>,
    x: f32,
    y: f32,
    t: f32,
    len: f32,
    color: Rgba,
    ink: bool,
}

impl Line<'_> {
    /// The parts of the line the glyphs between `top` and `bottom` leave.
    fn pieces(&self, top: f32, bottom: f32) -> Vec<(f32, f32)> {
        let (mut from, mut end) = (self.x, self.x + self.len);
        // Words of one text meet on a whole pixel: no seam.
        let (before, after) = self.run.b.deco_span;
        if before > 0.0 {
            from = from.round();
        }
        if after > 0.0 {
            end = end.round();
        }
        let baseline = self.run.y + self.run.ascent;
        let mut ink = match self.ink {
            true => self.run.ink(top - baseline, bottom - baseline, self.t.min(13.0)),
            false => Vec::new(),
        };
        let spaces = self.run.spaces();
        if !spaces.is_empty() {
            ink.extend(spaces);
            ink.sort_by(|a, b| a.0.total_cmp(&b.0));
        }
        let mut out = Vec::new();
        for (l, r) in ink {
            if l.min(end) > from {
                out.push((from, l.min(end)));
            }
            from = from.max(r);
        }
        if from < end {
            out.push((from, end));
        }
        out
    }

    /// Whole lines, each so far below the first.
    fn solid(&self, below: &[f32], out: &mut Vec<PaintCmd>) {
        let height = self.t.floor().max(1.0);
        let ys = || below.iter().map(|d| (self.y + d + 0.5).floor());
        let (top, bottom) = (ys().fold(f32::INFINITY, f32::min), ys().fold(f32::NEG_INFINITY, f32::max) + height);
        let pieces = self.pieces(top, bottom);
        for y in ys() {
            for &(l, r) in &pieces {
                let rect = Rect { x: l, y, width: r - l, height };
                out.push(PaintCmd::FillRect { rect, color: self.color, radius: [0.0; 4].into(), blend: BlendMode::Normal });
            }
        }
    }

    fn patterned(&self, second: f32, style: TextDecorationStyle, out: &mut Vec<PaintCmd>) {
        let (mut before, after) = self.run.own.unwrap_or(self.run.b.deco_span);
        if style == TextDecorationStyle::Wavy && self.run.own.is_none() {
            before = self.run.b.deco_start;
        }
        let (x, len, t) = (self.x - before, before + self.len + after, self.t);
        let (from, to, reach) = if style == TextDecorationStyle::Wavy {
            let y = (self.y + second + 0.5).floor() + 0.5;
            ((x, y), (x + len, y), wave(t).1 * 0.29 + t / 2.0 + 1.0)
        } else {
            let odd = t.round() as i32 % 2 == 1;
            let y = (self.y + t / 2.0).floor() + if odd { 0.5 } else { 0.0 };
            ((x.floor(), y), ((x + len).floor(), y), t / 2.0 + 1.0)
        };
        let (top, bottom) = (from.1 - reach, from.1 + reach);
        for (mut l, mut r) in self.pieces(top, bottom) {
            // (No seam where it goes on in the next word.)
            if self.run.own.is_some_and(|(before, _)| before > 0.0) {
                l = l.round();
            }
            if self.run.own.is_some_and(|(_, after)| after > 0.0) {
                r = r.round();
            }
            let rect = Rect { x: l, y: top, width: r - l, height: bottom - top };
            out.push(PaintCmd::PushClip { rect, radius: [0.0; 4].into() });
            out.push(PaintCmd::StrokeLine { from, to, width: t, color: self.color, style });
            out.push(PaintCmd::PopClip);
        }
    }
}

/// How long a wave of a line of `thickness` is, and how far its curves bend.
fn wave(thickness: f32) -> (f32, f32) {
    (1.0 + 2.0 * (2.0 * thickness + 0.5).round(), 0.5 + (3.0 * thickness + 0.5).round())
}

/// What a `StrokeLine` is made of; a wave goes on past its ends.
pub(crate) fn path(from: (f32, f32), to: (f32, f32), thickness: f32, style: TextDecorationStyle) -> Option<Path> {
    let (dx, dy) = (to.0 - from.0, to.1 - from.1);
    let len = (dx * dx + dy * dy).sqrt();
    if style != TextDecorationStyle::Wavy {
        let dotted = style == TextDecorationStyle::Dotted;
        return crate::border::dashed_line(from, to, len, thickness, dotted);
    }
    let (length, bend) = wave(thickness);
    // Across the line: below it, for one to the right.
    let (ux, uy) = (dx / len, dy / len);
    let at = |along: f32, across: f32| (from.0 + ux * along - uy * across, from.1 + uy * along + ux * across);
    let mut pb = PathBuilder::new();
    let start = at(-length, 0.0);
    pb.move_to(start.0, start.1);
    // Never more than this many, for a line of any length.
    for i in -1..((len / length).ceil().min(65536.0) as i32) {
        let x = i as f32 * length;
        let (a, b, end) = (at(x + length / 2.0, bend), at(x + length / 2.0, -bend), at(x + length, 0.0));
        pb.cubic_to(a.0, a.1, b.0, b.1, end.0, end.1);
    }
    let stroke = tiny_skia::Stroke { width: thickness, ..Default::default() };
    pb.finish()?.stroke(&stroke, 1.0)
}

/// From where to where `path` is between the heights `top` and `bottom`.
fn crossing(path: &Path, top: f32, bottom: f32) -> Option<(f32, f32)> {
    let b = path.bounds();
    if b.bottom() <= top || b.top() >= bottom {
        return None;
    }
    let mut reach: Option<(f32, f32)> = None;
    let mut line = |a: Point, b: Point| {
        let (a, b) = if a.y <= b.y { (a, b) } else { (b, a) };
        if b.y <= top || a.y >= bottom {
            return;
        }
        let at = |y: f32| if b.y > a.y { a.x + (b.x - a.x) * ((y.clamp(a.y, b.y) - a.y) / (b.y - a.y)) } else { a.x };
        for x in if b.y > a.y { [at(top), at(bottom)] } else { [a.x, b.x] } {
            let (l, r) = reach.unwrap_or((x, x));
            reach = Some((l.min(x), r.max(x)));
        }
    };
    let (mut first, mut last) = (Point::zero(), Point::zero());
    // A curve as this many lines.
    const N: i32 = 8;
    let mix = |points: &[Point], t: f32| {
        let mut p = points.to_vec();
        while p.len() > 1 {
            p = p.windows(2).map(|w| Point::from_xy(w[0].x + (w[1].x - w[0].x) * t, w[0].y + (w[1].y - w[0].y) * t)).collect();
        }
        p[0]
    };
    for s in path.segments() {
        let curve = match s {
            PathSegment::MoveTo(p) => {
                (first, last) = (p, p);
                continue;
            }
            PathSegment::Close => vec![last, first],
            PathSegment::LineTo(p) => vec![last, p],
            PathSegment::QuadTo(a, p) => vec![last, a, p],
            PathSegment::CubicTo(a, b, p) => vec![last, a, b, p],
        };
        let n = if curve.len() == 2 { 1 } else { N };
        for i in 0..n {
            let next = mix(&curve, (i + 1) as f32 / n as f32);
            line(last, next);
            last = next;
        }
    }
    reach
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn where_a_glyph_crosses() {
        let mut pb = PathBuilder::new();
        pb.move_to(10.0, 0.0);
        pb.line_to(20.0, 10.0);
        pb.quad_to(30.0, 20.0, 20.0, 20.0);
        pb.line_to(10.0, 20.0);
        pb.close();
        let p = pb.finish().unwrap();
        assert_eq!(crossing(&p, 4.0, 8.0), Some((10.0, 18.0)));
        assert_eq!(crossing(&p, 21.0, 25.0), None);
        let (l, r) = crossing(&p, 12.0, 18.0).unwrap();
        assert!(l == 10.0 && (23.0..26.0).contains(&r), "{l} {r}");
    }

    #[test]
    fn waves_are_whole_pixels_long() {
        assert_eq!([1.0, 1.5, 2.0, 2.5, 3.2, 4.0, 6.0].map(|t| wave(t).0), [7.0, 9.0, 11.0, 13.0, 15.0, 19.0, 27.0]);
        let p = path((5.0, 10.0), (105.0, 10.0), 4.0, TextDecorationStyle::Wavy).unwrap();
        let b = p.bounds();
        assert!(b.left() <= 5.0 && b.right() >= 105.0 && b.top() > 3.0 && b.bottom() < 17.0, "{b:?}");
    }
}
