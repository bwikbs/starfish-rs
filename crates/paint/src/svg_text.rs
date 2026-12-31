//! E160-M3: the text of an SVG `<text>` (SVG 2 §11): where each piece of it goes, and
//! the commands that draw it.

use starfish_dom::{Document, NodeId, NodeKind};
use starfish_layout::{FontQuery, LineMetrics, Rect};
use starfish_style::{ComputedStyle, Direction, StyledTree};

use crate::display::{resolve_paints, svg_prop, PaintCmd, SvgCtx, SvgGeom, SvgPaint, UNIT};
use crate::font::FontDb;
use crate::svg_path::PathOp;
use crate::svg_viewport;

/// The font of an element.
pub(crate) struct Font<'a> {
    style: &'a ComputedStyle,
    features: std::borrow::Cow<'a, [([u8; 4], u32)]>,
}

impl<'a> Font<'a> {
    pub fn of(style: &'a ComputedStyle) -> Font<'a> {
        Font {
            style,
            features: style.effective_font_features().into(),
        }
    }

    pub fn query(&self) -> FontQuery<'_> {
        let s = self.style;
        FontQuery {
            family: &s.font_family,
            style: s.font_style,
            weight: s.font_weight,
            size: s.font_size,
            letter_spacing: s.letter_spacing,
            word_spacing: s.word_spacing,
            features: &self.features,
            kerning: s.font_kerning,
            variations: s.font_variations(),
        }
    }
}

/// A piece of text of one element that goes in one line.
pub(crate) struct Run {
    /// The element its text is in.
    pub node: NodeId,
    pub text: String,
    /// The start of its baseline.
    pub at: (f32, f32),
    pub width: f32,
    /// In degrees, around `at`.
    rotate: f32,
    ascent: f32,
    descent: f32,
}

impl Run {
    pub fn rect(&self) -> Rect {
        Rect {
            x: self.at.0,
            y: self.at.1 - self.ascent,
            width: self.width,
            height: self.ascent + self.descent,
        }
    }
}

/// A character, and what is said of its place.
struct Char {
    c: char,
    node: NodeId,
    to: [Option<f32>; 2],
    by: [Option<f32>; 2],
    rotate: Option<f32>,
}

/// The text of `id` and what is in it, with white space as `xml:space` has it; for each
/// element where its text starts and ends.
fn collect(
    doc: &Document,
    styled: &StyledTree,
    id: NodeId,
    keep: bool,
    out: &mut Vec<Char>,
    parts: &mut Vec<(NodeId, usize, usize)>,
) {
    let shown = |n| {
        styled
            .get(n)
            .is_none_or(|s| s.display != starfish_style::Display::None)
    };
    let keep = doc
        .get_attribute(id, "xml:space")
        .map_or(keep, |v| v == "preserve");
    let keep = keep || styled.get(id).is_some_and(|s| !s.white_space.collapses());
    let (from, part) = (out.len(), parts.len());
    parts.push((id, from, from));
    for child in doc.children(id) {
        match doc.kind(child) {
            NodeKind::Text(s) => {
                for c in s.chars() {
                    let c = if c.is_ascii_whitespace() { ' ' } else { c };
                    if c == ' ' && !keep && out.last().is_none_or(|l| l.c == ' ') {
                        continue;
                    }
                    let (to, by, rotate) = ([None; 2], [None; 2], None);
                    out.push(Char {
                        c,
                        node: id,
                        to,
                        by,
                        rotate,
                    });
                }
            }
            NodeKind::Element(_)
                if matches!(doc.tag_name(child), Some("tspan" | "a")) && shown(child) =>
            {
                collect(doc, styled, child, keep, out, parts)
            }
            _ => {}
        }
    }
    parts[part].2 = out.len();
}

/// The lengths of a list attribute.
fn lengths(doc: &Document, styled: &StyledTree, el: NodeId, name: &str) -> Vec<f32> {
    let list = doc.get_attribute(el, name).unwrap_or("");
    let em = styled.get(el).map_or(16.0, |s| s.font_size);
    let one = |v: &str| match v.strip_suffix("em").filter(|v| !v.ends_with('r')) {
        Some(n) => n.parse::<f32>().ok().map(|n| n * em),
        // shortcut: `ex` is half an `em`; ask the font when a page needs it.
        None => match v.strip_suffix("ex") {
            Some(n) => n.parse::<f32>().ok().map(|n| n * em / 2.0),
            None => svg_viewport::length(doc, el, name, v),
        },
    };
    list.split(|c: char| c == ',' || c.is_ascii_whitespace())
        .filter(|v| !v.is_empty())
        .map_while(|v| one(v).filter(|n| n.is_finite()))
        .collect()
}

/// How far below the alphabetic baseline of the text around it that of `el` is.
fn shift(
    doc: &Document,
    styled: &StyledTree,
    ctx: &SvgCtx,
    text: NodeId,
    el: NodeId,
    lm: &LineMetrics,
) -> f32 {
    let up = || std::iter::successors(Some(el), |&n| doc.parent(n).filter(|_| n != text));
    let own = |n, name: &str| svg_prop(doc, styled, n, name).filter(|v| v != "inherit");
    let base = up()
        .find_map(|n| own(n, "alignment-baseline").or_else(|| own(n, "dominant-baseline")))
        .or_else(|| ctx.inherited_stroke("dominant-baseline"));
    let base = match base.as_deref().map(str::trim) {
        Some("middle") => lm.x_height / 2.0,
        Some("central") => (lm.ascent - lm.descent) / 2.0,
        Some("hanging") => lm.ascent * 0.8,
        Some("text-before-edge" | "before-edge" | "text-top") => lm.ascent,
        Some("text-after-edge" | "after-edge" | "ideographic" | "text-bottom") => -lm.descent,
        Some("mathematical") => lm.ascent / 2.0,
        _ => 0.0,
    };
    let moved = up().filter_map(|n| {
        let size = styled.get(n)?.font_size;
        let v = own(n, "baseline-shift")?;
        Some(match v.trim() {
            "sub" => (lm.ascent + lm.descent) / 2.0,
            "super" => -(lm.ascent + lm.descent) / 2.0,
            v => match v.strip_suffix('%') {
                Some(p) => -size * p.parse::<f32>().ok()? / 100.0,
                None => -svg_viewport::length(doc, n, "baseline-shift", v)?,
            },
        })
    });
    base + moved.sum::<f32>()
}

/// Where the text of the `<text>` `id` goes, in its user space.
pub(crate) fn runs(
    doc: &Document,
    styled: &StyledTree,
    fonts: &FontDb,
    id: NodeId,
    ctx: &SvgCtx,
) -> Vec<Run> {
    let mut chars = Vec::new();
    let mut parts = Vec::new();
    let preserve = std::iter::successors(doc.parent(id), |&n| doc.parent(n))
        .find_map(|n| doc.get_attribute(n, "xml:space"));
    let keep = preserve == Some("preserve");
    collect(doc, styled, id, keep, &mut chars, &mut parts);
    let trailing = |c: &Char| {
        c.c == ' ' && styled.get(c.node).is_none_or(|s| s.white_space.collapses())
    };
    let kept = keep || doc.get_attribute(id, "xml:space") == Some("preserve");
    if !kept && chars.last().is_some_and(trailing) {
        chars.pop();
    }
    for &(el, from, to) in &parts {
        let to = to.min(chars.len());
        for (axis, names) in [("x", "dx"), ("y", "dy")].into_iter().enumerate() {
            let at = |i: usize| (from + i < to).then_some(from + i);
            for (i, v) in lengths(doc, styled, el, names.0).into_iter().enumerate() {
                at(i).into_iter().for_each(|i| chars[i].to[axis] = Some(v));
            }
            for (i, v) in lengths(doc, styled, el, names.1).into_iter().enumerate() {
                at(i).into_iter().for_each(|i| chars[i].by[axis] = Some(v));
            }
        }
        let turns = doc.get_attribute(el, "rotate").unwrap_or("");
        let turns = crate::svg_path::parse_numbers(turns).unwrap_or_default();
        if let Some(&last) = turns.last() {
            for (i, c) in chars[from.min(to)..to].iter_mut().enumerate() {
                c.rotate = Some(turns.get(i).copied().unwrap_or(last));
            }
        }
    }
    let initial = ComputedStyle::initial();
    let style = |n| styled.get(n).unwrap_or(&initial);

    let place = |gap: f32| {
        let mut out: Vec<Run> = Vec::new();
        let mut pen = (0.0f32, 0.0f32);
        // The first run of the chunk, and where it starts.
        let mut chunk = (0, 0.0);
        let anchor = |out: &mut [Run], (first, start): (usize, f32), end: f32| {
            let Some(node) = out.get(first).map(|r| r.node) else {
                return;
            };
            let up = std::iter::successors(Some(node), |&n| doc.parent(n).filter(|_| n != id));
            let own = |n| svg_prop(doc, styled, n, "text-anchor").filter(|v| v != "inherit");
            let anchor = { up }.find_map(own).or_else(|| ctx.inherited_stroke("text-anchor"));
            let rtl = style(id).direction == Direction::Rtl;
            let by = match anchor.as_deref().map(str::trim) {
                Some("middle") => (start - end) / 2.0,
                Some("end") if !rtl => start - end,
                Some("end") => 0.0,
                _ if rtl => start - end,
                _ => 0.0,
            };
            out[first..].iter_mut().for_each(|r| r.at.0 += by);
        };
        let mut i = 0;
        while i < chars.len() {
            let c = &chars[i];
            let placed = |c: &Char| {
                c.to.iter().chain(&c.by).any(Option::is_some) || c.rotate.is_some() || gap != 0.0
            };
            let more = chars[i + 1..]
                .iter()
                .take_while(|d| d.node == c.node && !placed(d));
            let to = i + 1 + more.count();
            if i == 0 || c.to != [None; 2] {
                anchor(&mut out, chunk, pen.0);
                pen = (c.to[0].unwrap_or(pen.0), c.to[1].unwrap_or(pen.1));
                chunk = (out.len(), pen.0);
            } else {
                pen.0 += gap;
            }
            pen = (
                pen.0 + c.by[0].unwrap_or(0.0),
                pen.1 + c.by[1].unwrap_or(0.0),
            );
            let text: String = chars[i..to].iter().map(|c| c.c).collect();
            let font = Font::of(style(c.node));
            let q = font.query();
            let lm = fonts.line_metrics(&q);
            let width = fonts.advance_width(&text, &q);
            out.push(Run {
                node: c.node,
                text,
                at: (pen.0, pen.1 + shift(doc, styled, ctx, id, c.node, &lm)),
                width,
                rotate: c.rotate.unwrap_or(0.0),
                ascent: lm.ascent,
                descent: lm.descent,
            });
            pen.0 += width;
            i = to;
        }
        anchor(&mut out, chunk, pen.0);
        out
    };
    let out = place(0.0);
    // `textLength`: the space between the letters makes up for the difference.
    // shortcut: of the `<text>` only, and `lengthAdjust="spacingAndGlyphs"` as
    // `spacing`; scale the letters when a page needs it.
    let length = lengths(doc, styled, id, "textLength").first().copied();
    match length.filter(|_| chars.len() > 1 && chars.iter().skip(1).all(|c| c.to == [None; 2])) {
        Some(l) => place((l - out.iter().map(|r| r.width).sum::<f32>()) / (chars.len() - 1) as f32),
        None => out,
    }
}

/// The outlines of the letters of `run`, from its `at`.
fn outlines(fonts: &FontDb, run: &Run, q: &FontQuery) -> Vec<PathOp> {
    use tiny_skia::PathSegment as S;
    let (mut ops, mut x) = (Vec::new(), run.at.0);
    for g in fonts.shape(&run.text, q).iter() {
        if let Some(path) = fonts.glyph_outline(g.face, g.glyph_id, &g.query(q)) {
            let p = |p: tiny_skia::Point| (p.x + x + g.x_offset, p.y + run.at.1 - g.y_offset);
            ops.extend(path.segments().map(|s| match s {
                S::MoveTo(a) => PathOp::MoveTo(p(a).0, p(a).1),
                S::LineTo(a) => PathOp::LineTo(p(a).0, p(a).1),
                S::QuadTo(a, b) => PathOp::QuadTo(p(a).0, p(a).1, p(b).0, p(b).1),
                S::CubicTo(a, b, c) => {
                    PathOp::CubicTo(p(a).0, p(a).1, p(b).0, p(b).1, p(c).0, p(c).1)
                }
                S::Close => PathOp::Close,
            }));
        }
        x += g.x_advance;
    }
    ops
}

pub(crate) fn around(a: Rect, b: Rect) -> Rect {
    let (x, y) = (a.x.min(b.x), a.y.min(b.y));
    let (right, bottom) = (
        (a.x + a.width).max(b.x + b.width),
        (a.y + a.height).max(b.y + b.height),
    );
    Rect {
        x,
        y,
        width: right - x,
        height: bottom - y,
    }
}

/// Draw the `<text>` `id`: letters in one colour as text, others as the shapes they are.
#[allow(clippy::too_many_arguments)]
pub(crate) fn emit(
    doc: &Document,
    styled: &StyledTree,
    fonts: &FontDb,
    id: NodeId,
    eff: [f32; 6],
    ctx: &SvgCtx,
    grads: &crate::display::GradientRegistry,
    out: &mut Vec<PaintCmd>,
) {
    let runs = runs(doc, styled, fonts, id, ctx);
    let Some(bbox) = runs.iter().map(Run::rect).reduce(around) else {
        return;
    };
    // What an element in the `<text>` inherits.
    let context = |n: NodeId| {
        let up = std::iter::successors(Some(n), |&n| doc.parent(n).filter(|_| n != id));
        let mut outer: Vec<_> = up.skip(1).collect();
        outer.reverse();
        let from = ctx.clone();
        outer.into_iter().fold(from, |ctx, n| ctx.inherit(doc, styled, n))
    };
    out.push(PaintCmd::PushTransform { matrix: eff });
    for run in runs {
        let hidden = |s: &ComputedStyle| s.visibility != starfish_style::Visibility::Visible;
        let Some(style) = styled.get(run.node).filter(|s| !hidden(s)) else {
            continue;
        };
        let mut paints = resolve_paints(doc, styled, run.node, eff, &context(run.node), grads);
        if ctx.cut {
            (paints.fill, paints.stroke) = (Some(SvgPaint::Color(crate::svg_clip::WHITE)), None);
        }
        let font = Font::of(style);
        let turned = run.rotate != 0.0;
        if turned {
            let (sin, cos) = run.rotate.to_radians().sin_cos();
            let (x, y) = run.at;
            let to = (x - cos * x + sin * y, y - sin * x - cos * y);
            let matrix = [cos, sin, -sin, cos, to.0, to.1];
            out.push(PaintCmd::PushTransform { matrix });
        }
        // One colour is painted as text is anywhere else, the rest as shapes.
        let shape = |fill, stroke| {
            let ops = outlines(fonts, &run, &font.query());
            (!ops.is_empty()).then(|| PaintCmd::SvgShape {
                geom: SvgGeom::Path(ops),
                transform: UNIT,
                fill,
                fill_rule: crate::display::SvgFillRule::NonZero,
                stroke,
                stroke_width: paints.stroke_width,
                stroke_cap: paints.cap,
                stroke_join: paints.join,
                stroke_style: paints.stroke_style.clone(),
                bbox,
            })
        };
        let fill = match paints.fill {
            Some(SvgPaint::Color(color)) => (color.a > 0).then(|| PaintCmd::GlyphRun {
                origin: (run.at.0, run.at.1 - run.ascent),
                text: run.text.clone(),
                font_size: style.font_size,
                weight: style.font_weight,
                style: style.font_style,
                family: style.font_family.clone(),
                color,
                ascent: run.ascent,
                letter_spacing: style.letter_spacing,
                word_spacing: style.word_spacing,
                features: font.features.to_vec(),
                kerning: style.font_kerning,
                variations: style.font_variations().to_vec(),
            }),
            None => None,
            paint => shape(paint, None),
        };
        let stroke = paints.stroke.and_then(|s| shape(None, Some(s)));
        if paints.stroke_style.stroke_first {
            out.extend(stroke.into_iter().chain(fill));
        } else {
            out.extend(fill.into_iter().chain(stroke));
        }
        if turned {
            out.push(PaintCmd::PopTransform);
        }
    }
    out.push(PaintCmd::PopTransform);
}
