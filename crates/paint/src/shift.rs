//! E108-M4: moving and scaling paint commands. A translation or an even scale
//! needs no layer: its content is drawn where and as large as it ends up, so it
//! is sharp, and there even when it starts outside the page.

use starfish_layout::Rect;
use starfish_style::{GradientStop, GradientStopPos, LengthPct, RadialSize};

use crate::display::PaintCmd;
use crate::svg_filter::{Light, PrimitiveKind};

/// `(s, x, y)`: scaled by `s`, then moved by `(x, y)`.
type Place = (f32, f32, f32);

/// Draw the content of every translation (`translate()`, a scrolled box) and
/// even scale in its place and drop the `PushTransform` / `PopTransform` pair.
pub(crate) fn bake_transforms(cmds: &mut Vec<PaintCmd>) {
    let mut kinds = kinds(cmds).into_iter();
    // The placement in force, and around each open transform: the one outside
    // it, and whether it was dropped.
    let mut at = (1.0, 0.0, 0.0);
    let mut open: Vec<(Place, bool)> = Vec::new();
    cmds.retain_mut(|c| {
        match c {
            // E148-M2: what is in it is drawn as it is seen (`raster.rs`).
            PaintCmd::PushPerspective { .. } => {
                kinds.next();
                place(c, at);
                open.push((at, false));
                at = (1.0, 0.0, 0.0);
            }
            PaintCmd::PushTransform { .. } => {
                let kind = kinds.next().unwrap_or(Kind::Fixed);
                open.push((at, kind == Kind::Even));
                place(c, at);
                let PaintCmd::PushTransform { matrix: m } = c else { unreachable!() };
                if kind == Kind::Even {
                    at = (m[0], m[4], m[5]);
                    return false;
                }
                // The layer of a scaled turn is drawn as large as it ends up.
                let scale = m[0].hypot(m[1]).max(m[2].hypot(m[3]));
                at = (1.0, 0.0, 0.0);
                if kind == Kind::Uneven && (0.01..100.0).contains(&scale) && (scale - 1.0).abs() > 1e-3 {
                    at.0 = scale;
                    m[..4].iter_mut().for_each(|v| *v /= scale);
                }
            }
            PaintCmd::PopTransform => {
                let (outer, dropped) = open.pop().unwrap_or((at, false));
                at = outer;
                return !dropped;
            }
            _ => place(c, at),
        }
        true
    });
}

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    /// `place` does its work: a translation or an even scale.
    Even,
    /// A turn, a skew, …: needs a layer, whose content can be scaled.
    Uneven,
    /// A layer whose content can only be drawn at its own size.
    Fixed,
}

/// The kind of each `PushTransform` in order.
fn kinds(cmds: &[PaintCmd]) -> Vec<Kind> {
    let mut out: Vec<Kind> = Vec::new();
    // The open transforms: the index in `out`, and whether a translation.
    let mut open: Vec<(usize, bool)> = Vec::new();
    for cmd in cmds {
        if let PaintCmd::PushTransform { matrix: m @ [a, b, c, d, ..] } = cmd {
            let even = *b == 0.0 && *c == 0.0 && *a > 0.0 && (a - d).abs() < 1e-4 * a;
            let even = even && m.iter().all(|v| v.is_finite());
            open.push((out.len(), even && (*a, *d) == (1.0, 1.0)));
            out.push(if even { Kind::Even } else { Kind::Uneven });
        } else if matches!(cmd, PaintCmd::PushPerspective { .. }) {
            open.push((out.len(), false));
            out.push(Kind::Fixed);
        } else if matches!(cmd, PaintCmd::PopTransform) {
            open.pop();
        } else if !scalable(cmd) {
            if let Some(&(scaled, _)) = open.iter().rev().find(|t| !t.1) {
                out[scaled] = Kind::Fixed;
            }
        }
    }
    out
}

/// Whether `place` can scale `c`.
// shortcut: filters, masks, clip paths and text clips are only moved; scale
// them too when a page shows one blurred by a `scale()`.
fn scalable(c: &PaintCmd) -> bool {
    match c {
        PaintCmd::PushLayer { filter, mask, .. } => filter.is_empty() && mask.is_none(),
        PaintCmd::SvgShape { stroke_style, .. } => !stroke_style.non_scaling,
        PaintCmd::ApplyBackdropFilter { .. }
        | PaintCmd::PushTextClip { .. }
        | PaintCmd::PushClipPath { .. }
        | PaintCmd::PushSvgMask { .. }
        | PaintCmd::PushSvgFilter { .. } => false,
        _ => true,
    }
}

/// Move a command list by `by`; what is inside a transform moves with it.
pub(crate) fn shift_all(cmds: &mut [PaintCmd], by: (f32, f32)) {
    let mut depth = 0u32;
    for c in cmds {
        if matches!(c, PaintCmd::PopTransform) {
            depth = depth.saturating_sub(1);
        }
        if depth == 0 {
            place(c, (1.0, by.0, by.1));
        }
        if matches!(c, PaintCmd::PushTransform { .. } | PaintCmd::PushPerspective { .. }) {
            depth += 1;
        }
    }
}

/// Scale (what `scalable` allows) and move `cmd`.
fn place(cmd: &mut PaintCmd, (s, dx, dy): Place) {
    if (s, dx, dy) == (1.0, 0.0, 0.0) {
        return;
    }
    let len = |v: &mut f32| *v *= s;
    let rect = |r: &mut Rect| {
        *r = Rect { x: r.x * s + dx, y: r.y * s + dy, width: r.width * s, height: r.height * s };
    };
    let point = |p: &mut (f32, f32)| *p = (p.0 * s + dx, p.1 * s + dy);
    let matrix = |m: &mut [f32; 6]| {
        *m = m.map(|v| v * s);
        (m[4], m[5]) = (m[4] + dx, m[5] + dy);
    };
    let stops = |stops: &mut [GradientStop]| {
        for p in stops.iter_mut().flat_map(|s| [&mut s.pos, &mut s.hint]).flatten() {
            if let GradientStopPos::Px(v) | GradientStopPos::Calc { px: v, .. } = p {
                *v *= s;
            }
        }
    };
    let pair = |(x, y): &mut (LengthPct, LengthPct)| {
        for l in [x, y] {
            if let LengthPct::Px(v) | LengthPct::Calc { px: v, .. } = l {
                *v *= s;
            }
        }
    };
    match cmd {
        PaintCmd::FillRect { rect: r, radius, .. }
        | PaintCmd::PushClip { rect: r, radius } => {
            rect(r);
            *radius = radius.map(|v| v * s);
        }
        PaintCmd::GradientRect { rect: r, radius, gradient, .. } => {
            rect(r);
            *radius = radius.map(|v| v * s);
            stops(&mut gradient.stops);
        }
        PaintCmd::ConicRect { rect: r, radius, gradient, .. } => {
            rect(r);
            *radius = radius.map(|v| v * s);
            pair(&mut gradient.position);
        }
        PaintCmd::RadialRect { rect: r, radius, gradient, .. } => {
            rect(r);
            *radius = radius.map(|v| v * s);
            stops(&mut gradient.stops);
            pair(&mut gradient.position);
            if let RadialSize::Radii(x, y) = &mut gradient.size {
                let mut radii = (*x, *y);
                pair(&mut radii);
                (*x, *y) = radii;
            }
        }
        PaintCmd::BoxShadow { rect: r, radius, blur, spread, offset, .. } => {
            rect(r);
            *radius = radius.map(|v| v * s);
            len(blur);
            len(spread);
            *offset = (offset.0 * s, offset.1 * s);
        }
        PaintCmd::ImageBlit { dest: r, .. }
        | PaintCmd::PushClipPath { border_box: r, .. }
        | PaintCmd::Canvas { rect: r, .. } => rect(r),
        PaintCmd::ApplyBackdropFilter { rect: r, graph, clips, .. } => {
            rect(r);
            graph.iter_mut().chain(clips).for_each(|c| place(c, (1.0, dx, dy)));
        }
        PaintCmd::StrokeLine { from, to, width, .. } => {
            point(from);
            point(to);
            len(width);
        }
        PaintCmd::GlyphRun {
            origin,
            font_size,
            ascent,
            letter_spacing,
            word_spacing,
            ..
        } => {
            point(origin);
            [font_size, ascent, letter_spacing, word_spacing].into_iter().for_each(len);
        }
        PaintCmd::GlyphShadow {
            origin,
            font_size,
            ascent,
            letter_spacing,
            word_spacing,
            blur,
            ..
        } => {
            point(origin);
            [font_size, ascent, letter_spacing, word_spacing, blur].into_iter().for_each(len);
        }
        PaintCmd::GradientPart { rect: r, .. } => rect(r),
        PaintCmd::Border { rect: r, radius, sides } => {
            rect(r);
            *radius = radius.map(|v| v * s);
            sides.iter_mut().for_each(|side| len(&mut side.width));
        }
        PaintCmd::FillRing {
            outer,
            outer_radius,
            inner,
            inner_radius,
            ..
        } => {
            rect(outer);
            rect(inner);
            *outer_radius = outer_radius.map(|v| v * s);
            *inner_radius = inner_radius.map(|v| v * s);
        }
        PaintCmd::PushLayer { mask, .. } => {
            let layers = mask.iter_mut().flat_map(|m| &mut m.layers);
            layers.for_each(|l| shift_all(&mut l.cmds, (dx, dy)));
        }
        PaintCmd::Tiles { rect: r, radius, tile, image, .. } => {
            rect(r);
            rect(tile);
            *radius = radius.map(|v| v * s);
            place(image, (s, 0.0, 0.0));
        }
        PaintCmd::PushTextClip { glyphs } => glyphs.iter_mut().for_each(|g| point(&mut g.origin)),
        PaintCmd::PushTransform { matrix: m } | PaintCmd::SvgShape { transform: m, .. } => matrix(m),
        PaintCmd::PushPerspective { matrix: m } => {
            for i in 0..3 {
                (m[i], m[3 + i]) = (m[i] * s + m[6 + i] * dx, m[3 + i] * s + m[6 + i] * dy);
            }
        }
        PaintCmd::PushSvgClip { geoms } => geoms.iter_mut().for_each(|(_, m, _)| matrix(m)),
        PaintCmd::PushSvgMask { mask_cmds } => shift_all(mask_cmds, (dx, dy)),
        PaintCmd::PushSvgFilter { filter: f } => {
            rect(&mut f.region);
            let u = &mut f.to_user;
            (u[4], u[5]) = (u[4] - u[0] * dx - u[2] * dy, u[5] - u[1] * dx - u[3] * dy);
            for p in &mut f.graph.primitives {
                rect(&mut p.area);
                match &mut p.kind {
                    PrimitiveKind::Image { cmds, .. } => shift_all(cmds, (dx, dy)),
                    PrimitiveKind::Lighting { light: Some(Light::Point(at)), .. } => {
                        (at[0], at[1]) = (at[0] + dx, at[1] + dy);
                    }
                    PrimitiveKind::Lighting { light: Some(Light::Spot { at, to, .. }), .. } => {
                        (at[0], at[1]) = (at[0] + dx, at[1] + dy);
                        (to[0], to[1]) = (to[0] + dx, to[1] + dy);
                    }
                    _ => {}
                }
            }
        }
        PaintCmd::PopLayer
        | PaintCmd::PushBgGroup
        | PaintCmd::PopBgGroup
        | PaintCmd::PopTextClip
        | PaintCmd::PopTransform
        | PaintCmd::PopClip => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fill(x: f32) -> PaintCmd {
        let rect = Rect { x, y: 1.0, width: 2.0, height: 3.0 };
        PaintCmd::FillRect {
            rect,
            color: starfish_style::Rgba { r: 0, g: 0, b: 0, a: 255 },
            radius: Default::default(),
            blend: Default::default(),
        }
    }

    fn push(a: f32, b: f32, e: f32) -> PaintCmd {
        PaintCmd::PushTransform { matrix: [a, b, -b, a, e, 0.0] }
    }

    #[test]
    fn moves_and_even_scales_are_baked() {
        let layer = |radius: f32| PaintCmd::PushLayer {
            opacity: 1.0,
            filter: vec![starfish_style::FilterFn::Blur(radius)],
            blend: Default::default(),
            mask: None,
        };
        let pop = || PaintCmd::PopTransform;
        let mut cmds = vec![push(2.0, 0.0, 10.0), push(1.0, 0.0, 5.0), fill(1.0), pop()];
        // A turn stays a layer, drawn at its final size.
        cmds.extend([push(0.0, 1.0, 3.0), push(1.0, 0.0, 4.0), fill(1.0), pop(), pop(), pop()]);
        // A filter is not scaled: its scale stays, a move inside it is baked.
        cmds.extend([push(3.0, 0.0, 0.0), push(1.0, 0.0, 4.0), layer(1.0), fill(1.0)]);
        cmds.extend([PaintCmd::PopLayer, pop(), pop(), fill(0.0)]);
        bake_transforms(&mut cmds);
        let double = |x: f32| {
            let mut c = fill(0.0);
            if let PaintCmd::FillRect { rect, .. } = &mut c {
                *rect = Rect { x, y: 2.0, width: 4.0, height: 6.0 };
            }
            c
        };
        let mut want = vec![double(22.0), push(0.0, 1.0, 16.0), double(10.0), pop()];
        want.extend([push(3.0, 0.0, 0.0), layer(1.0), fill(5.0), PaintCmd::PopLayer, pop(), fill(0.0)]);
        assert_eq!(cmds, want);
    }
}
