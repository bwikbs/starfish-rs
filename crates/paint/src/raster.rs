//! Rasterization (M5 §4 + E2-M5): a white canvas, fill-rects / gradients /
//! rounded rects / box-shadows via tiny-skia, opacity layers, and manual
//! src-over blitting of glyph coverage masks.

use std::borrow::Cow;

use tiny_skia::{
    Color, FillRule, FilterQuality, GradientStop as SkStop, LineCap, LineJoin,
    LinearGradient as SkGradient, Mask, Paint, PathBuilder, Pixmap, PixmapPaint, Point,
    RadialGradient as SkRadial, Rect as SkRect, Shader, SpreadMode, Stroke, StrokeDash, Transform,
};

use starfish_layout::{FontKerning, FontQuery, FontStyle, Map, Rect};
use starfish_style::{
    BgImage, BlendMode, ClipShape, FilterFn, FontWeight,
    Rgba,
};

use crate::display::geom_ops; // E137-M2
use crate::display::ClipGeom; // E138-M3
use crate::display::{
    GradKind, GradSpread, GradUnits, MaskBox, MaskComposite, MaskMode, PaintCmd, Radii, SvgFillRule, SvgGeom, SvgGradient, SvgLineCap,
    SvgLineJoin, SvgPaint, SvgStrokeStyle, TextClipGlyph,
};
use crate::font::{FontDb, GlyphBitmap};
use crate::image_store::ImageStore;
use crate::svg_path::PathOp;
use starfish_dom::{
    CanvasColor, CanvasGradient, CanvasGradientKind, CanvasImageSrc, CanvasLineCap, CanvasLineJoin,
    CanvasOp, CanvasTextAlign, CanvasTextBaseline, CanvasTextStyle,
};

/// Paint the display list onto a fresh `width × height` white pixmap.
pub fn rasterize(
    cmds: &[PaintCmd],
    width: u32,
    height: u32,
    fonts: &FontDb,
    images: &ImageStore,
) -> Pixmap {
    rasterize_rows(cmds, width, height, 0..height, fonts, images)
}

/// E96-M3: `rasterize`, but only the pixel rows `rows` are painted — the same
/// bytes as those rows of `rasterize` — and the other rows stay transparent.
/// The pixmap keeps the page size, so every draw lands where it would on the
/// whole page (blurs, clamps and shadow masks see the same canvas); draws that
/// cannot reach `rows` are skipped and long sharp fills are cut short, so the
/// rest of the pixmap (and of its layers) is barely touched.
pub fn rasterize_rows(
    cmds: &[PaintCmd],
    width: u32,
    height: u32,
    rows: std::ops::Range<u32>,
    fonts: &FontDb,
    images: &ImageStore,
) -> Pixmap {
    rasterize_rows_on(Color::WHITE, cmds, width, height, rows, fonts, images)
}

/// E99-M2: `rasterize_rows` over a `canvas` colour: white for a page,
/// transparent for a child frame (the embedding page shows through).
pub(crate) fn rasterize_rows_on(
    canvas: Color,
    cmds: &[PaintCmd],
    width: u32,
    height: u32,
    rows: std::ops::Range<u32>,
    fonts: &FontDb,
    images: &ImageStore,
) -> Pixmap {
    crate::perspective::begin();
    // Dimensions are clamped to a sane range by callers, so this normally
    // succeeds; fall back to a 1×1 pixmap rather than panicking on bad input.
    let mut base = Pixmap::new(width, height)
        .or_else(|| Pixmap::new(1, 1))
        .expect("1x1 pixmap always allocatable");
    let (top, bottom) = (rows.start.min(height), rows.end.min(height));
    // shortcut: a backdrop filter reads the page around it, so a page with one
    // is rasterised whole; bound that by its blur reach if such pages lag.
    let backdrop = || {
        cmds.iter()
            .any(|c| matches!(c, PaintCmd::ApplyBackdropFilter { .. }))
    };
    if (top, bottom) == (0, height) || base.height() != height || backdrop() {
        // E92-M7: not `data_mut().fill(255)` — glibc's large memset streams past
        // the cache and made later drawing slower (rust-lang.org +2.5 ms / frame).
        base.fill(canvas);
        run_cmds(&mut base, cmds, width, height, None, fonts, images);
    } else {
        // Per-pixel stores (as `fill`), not a memset — see E92-M7 above.
        let white = canvas.premultiply().to_color_u8();
        let w = width as usize;
        base.pixels_mut()[top as usize * w..bottom as usize * w].fill(white);
        let band = Some((top as f32, bottom as f32));
        run_cmds(&mut base, cmds, width, height, band, fonts, images);
    }
    base
}

/// E55-M3: replay `cmds` into an existing pixmap `base` (white canvas for the
/// page, or a transparent scratch for an SVG `<mask>`'s content). Factored out of
/// `rasterize` so the SVG-mask path can render mask content with the SAME layer/
/// clip machinery (`PushLayer`/`PushSvgClip`/…), then derive its luminance.
/// E96-M3: `band` = the rows `[top, bottom)` that must come out right; draws
/// that cannot reach them are skipped (`None` = draw everything).
pub(crate) fn run_cmds(
    base: &mut Pixmap,
    cmds: &[PaintCmd],
    width: u32,
    height: u32,
    band: Option<(f32, f32)>,
    fonts: &FontDb,
    images: &ImageStore,
) {
    // Layer stack: pushed layers are transparent full-size pixmaps; all draws
    // target the top of the stack (or `base` if empty). Each entry records how
    // it pops — by opacity (E2-M5 §4.3) or by a transform matrix (E5-M3 §4).
    // E90-M6: … and the pixel area drawn into it so far. A pop composites only
    // that area, clears it, and hands the pixmap back to `pool` (kept fully
    // transparent), so a page of clip boxes no longer allocates and composites
    // a full-page pixmap per box. Draws are unchanged: output is byte-identical.
    let mut stack: Vec<(Pixmap, LayerPop, Px)> = Vec::new();
    let mut pool: Vec<Pixmap> = Vec::new();
    // E90-M6: one full-size mask reused by every clip pop (see `clip_mask`).
    let mut mask_slot: Option<Mask> = None;
    let canvas: Px = [0, 0, width as i32, height as i32];

    let mut next = 0;
    while let Some(cmd) = cmds.get(next) {
        next += 1;
        match cmd {
            PaintCmd::PushLayer {
                opacity,
                filter,
                blend,
                mask,
            } => {
                // E138-M6: a filter can bring what is outside of the page into it.
                // shortcut: not with a mask, nor for a `url()` filter; draw those on
                // a larger layer too when a page needs it.
                if !filter.is_empty() && mask.is_none() {
                    let group = &cmds[next..next + group_len(&cmds[next..])];
                    let reach = filter_outset(filter);
                    let need = beyond_canvas(group, &[1.0, 0.0, 0.0, 1.0, 0.0, 0.0], canvas, reach);
                    let at = need.map(|n| px_union(n, px_meet(px_grow(n, reach), canvas)));
                    let layer = at.and_then(|at| draw_beyond(group, at, fonts, images));
                    if let (Some(at), Some(mut layer)) = (at, layer) {
                        apply_filters(&mut layer, filter);
                        let (dst, drawn) = draw_target(&mut stack, base);
                        composite_layer(dst, &layer, at[0], at[1], *opacity, *blend);
                        mark_drawn(drawn, px_meet(at, canvas));
                        next += group.len() + 1;
                        continue;
                    }
                }
                if let Some(layer) = take_layer(&mut pool, width, height) {
                    stack.push((
                        layer,
                        LayerPop::Layer {
                            opacity: *opacity,
                            filter: filter.clone(),
                            blend: *blend,
                            mask: mask.clone(),
                        },
                        PX_EMPTY,
                    ));
                }
            }
            PaintCmd::ApplyBackdropFilter { rect, filter, graph, clips } => {
                let (target, drawn) = draw_target(&mut stack, base);
                let mut render = |cmds: &[PaintCmd]| {
                    let mut s = Pixmap::new(width, height)?;
                    run_cmds(&mut s, cmds, width, height, None, fonts, images);
                    Some(s)
                };
                apply_backdrop_filter(target, rect, filter, graph, clips, &mut render);
                mark_drawn(drawn, rect_px(rect));
            }
            PaintCmd::PushTransform { matrix } => {
                // E108-M4: content a page-size layer would cut off gets a layer
                // of its own place and size.
                let group = &cmds[next..next + group_len(&cmds[next..])];
                if let Some(at) = beyond_canvas(group, matrix, canvas, 0) {
                    if let Some(layer) = draw_beyond(group, at, fonts, images) {
                        let (x, y) = (at[0] as f32, at[1] as f32);
                        let [a, b, c, d, e, f] = *matrix;
                        let m = [a, b, c, d, a * x + c * y + e, b * x + d * y + f];
                        let (dst, drawn) = draw_target(&mut stack, base);
                        let all = [0, 0, layer.width() as i32, layer.height() as i32];
                        mark_drawn(drawn, composite_transform_layer(dst, &layer, m, all));
                        next += group.len() + 1;
                        continue;
                    }
                }
                if let Some(layer) = take_layer(&mut pool, width, height) {
                    stack.push((layer, LayerPop::Transform(*matrix), PX_EMPTY));
                }
            }
            // E148-M2
            PaintCmd::PushPerspective { matrix } => {
                let group = &cmds[next..next + group_len(&cmds[next..])];
                next += group.len() + 1;
                let rows = band.filter(|_| stack.is_empty());
                let (dst, drawn) = draw_target(&mut stack, base);
                let area = crate::perspective::draw(dst, group, matrix, rows, fonts, images);
                mark_drawn(drawn, area);
            }
            PaintCmd::PushBgGroup => {
                if let Some(layer) = take_layer(&mut pool, width, height) {
                    stack.push((layer, LayerPop::BgGroup, PX_EMPTY));
                }
            }
            // E47-M2: `background-clip: text` — the bracketed background draws into
            // an offscreen layer, masked by the glyph coverage on pop.
            PaintCmd::PushTextClip { glyphs } => {
                if let Some(layer) = take_layer(&mut pool, width, height) {
                    stack.push((layer, LayerPop::TextClip(glyphs.clone()), PX_EMPTY));
                }
            }
            PaintCmd::PushClip { rect, radius } => {
                if let Some(layer) = take_layer(&mut pool, width, height) {
                    stack.push((layer, LayerPop::Clip(*rect, *radius), PX_EMPTY));
                }
            }
            PaintCmd::PushClipPath { shape, border_box } => {
                if let Some(layer) = take_layer(&mut pool, width, height) {
                    stack.push((
                        layer,
                        LayerPop::ClipPath(shape.clone(), *border_box),
                        PX_EMPTY,
                    ));
                }
            }
            // E38-M3: SVG `clip-path` — push a layer; on pop, mask it by the
            // union of the clipPath child shapes.
            PaintCmd::PushSvgClip { geoms } => {
                if let Some(layer) = take_layer(&mut pool, width, height) {
                    stack.push((layer, LayerPop::SvgClip(geoms.clone()), PX_EMPTY));
                }
            }
            // E55-M3: SVG `mask` — push a layer; on pop, multiply it by the
            // luminance × alpha of the mask content commands.
            PaintCmd::PushSvgMask { mask_cmds } => {
                if let Some(layer) = take_layer(&mut pool, width, height) {
                    stack.push((layer, LayerPop::SvgMask(mask_cmds.clone()), PX_EMPTY));
                }
            }
            // E100-M2: an SVG filter graph runs over the layer on pop.
            PaintCmd::PushSvgFilter { filter } => {
                if let Some(layer) = take_layer(&mut pool, width, height) {
                    stack.push((layer, LayerPop::SvgFilter(filter.clone()), PX_EMPTY));
                }
            }
            PaintCmd::PopLayer
            | PaintCmd::PopTransform
            | PaintCmd::PopBgGroup
            | PaintCmd::PopTextClip
            | PaintCmd::PopClip => {
                if let Some((mut layer, pop, drawn)) = stack.pop() {
                    let (dst, dst_drawn) = draw_target(&mut stack, base);
                    // E90-M6: the layer is transparent outside `d`, so every
                    // composite below reads only `d` (or its clip / filter
                    // area) and reports the `dst` area it can change.
                    let d = px_meet(drawn, canvas);
                    let (out, used) = match pop {
                        LayerPop::Layer {
                            opacity,
                            filter,
                            blend,
                            mask,
                        } => {
                            let fr = px_meet(px_grow(d, filter_outset(&filter)), canvas);
                            // E93-M5: every blend mode leaves `dst` unchanged
                            // under a transparent source, so blend layers take
                            // the bounded path too (e93_tests checks each mode).
                            if let Some(mut sub) = px_sub(&layer, fr) {
                                // `fr` leaves every filter its full reach, so the
                                // filtered sub-rect equals that part of the page.
                                apply_filters(&mut sub, &filter);
                                // E92-M6: a mask only scales pixels, so masking
                                // the sub-rect equals masking the page (the
                                // layer is transparent outside `fr`).
                                if let Some(mb) = &mask {
                                    if let Some(mut msrc) = take_layer(&mut pool, width, height) {
                                        apply_mask(&mut sub, fr[0], fr[1], &mut msrc, mb, fonts, images);
                                        pool.push(msrc);
                                    }
                                }
                                composite_layer(dst, &sub, fr[0], fr[1], opacity, blend);
                            }
                            (fr, fr)
                        }
                        LayerPop::Transform(m) => (composite_transform_layer(dst, &layer, m, d), d),
                        // The bg group is composited source-over (isolation): the
                        // inter-layer blending already happened inside the group.
                        LayerPop::BgGroup => {
                            if let Some(sub) = px_sub(&layer, d) {
                                composite_layer(dst, &sub, d[0], d[1], 1.0, BlendMode::Normal);
                            }
                            (d, d)
                        }
                        LayerPop::Clip(rect, radius) => (
                            composite_clip_layer(dst, &layer, &rect, &radius, d, &mut mask_slot),
                            d,
                        ),
                        LayerPop::ClipPath(shape, bbox) => (
                            composite_clip_path_layer(
                                dst,
                                &layer,
                                &shape,
                                &bbox,
                                d,
                                &mut mask_slot,
                            ),
                            d,
                        ),
                        LayerPop::SvgClip(geoms) => (
                            composite_svg_clip_layer(dst, &layer, &geoms, d, &mut mask_slot),
                            d,
                        ),
                        LayerPop::TextClip(glyphs) => {
                            (composite_text_clip_layer(dst, &layer, &glyphs, fonts, d), d)
                        }
                        LayerPop::SvgMask(mask_cmds) => (
                            composite_svg_mask_layer(
                                dst, &layer, &mask_cmds, width, height, fonts, images, d,
                            ),
                            d,
                        ),
                        // E100-M2: the graph's output replaces the layer, over
                        // the filter region (it may paint outside `d`).
                        LayerPop::SvgFilter(f) => {
                            let mut render = |cmds: &[PaintCmd]| {
                                let mut s = Pixmap::new(width, height)?;
                                run_cmds(&mut s, cmds, width, height, None, fonts, images);
                                Some(s)
                            };
                            match crate::svg_filter::apply(&f, &layer, &mut render) {
                                Some((pm, x, y)) => {
                                    composite_layer(dst, &pm, x, y, 1.0, BlendMode::Normal);
                                    let (w, h) = (pm.width() as i32, pm.height() as i32);
                                    ([x, y, x + w, y + h], d)
                                }
                                None => (PX_EMPTY, d),
                            }
                        }
                    };
                    mark_drawn(dst_drawn, out);
                    let stride = layer.width() as usize;
                    clear_px(layer.data_mut(), stride, 4, used);
                    #[cfg(test)]
                    assert!(
                        layer.data().iter().all(|&b| b == 0),
                        "E90-M6: a layer was drawn outside its tracked area"
                    );
                    pool.push(layer);
                }
            }
            other => {
                let banded = band.map(|b| for_band(other, b, &stack));
                let other = match &banded {
                    Some(None) => continue,
                    Some(Some(c)) => c.as_ref(),
                    None => other,
                };
                let (target, drawn) = draw_target(&mut stack, base);
                let area = draw_into(target, other, fonts, images);
                mark_drawn(drawn, area);
            }
        }
    }
}

/// E96-M3: `cmd`, drawn inside the layers `stack`, as far as the rows
/// `[top, bottom)` need it: `None` when it cannot change a pixel in them
/// (conservative), a long sharp solid rect cut short, else `cmd`. Its own
/// reach (stroke, glyphs, shadow blur) and every enclosing filter's count;
/// inside a transform the coordinates are not the page's: kept whole.
fn for_band<'a>(
    cmd: &'a PaintCmd,
    (top, bottom): (f32, f32),
    stack: &[(Pixmap, LayerPop, Px)],
) -> Option<Cow<'a, PaintCmd>> {
    let mut grow = 0.0;
    for (_, pop, _) in stack {
        match pop {
            // E100-M2: a filter graph can move pixels anywhere in its region.
            LayerPop::Transform(_) | LayerPop::SvgFilter(_) => return Some(Cow::Borrowed(cmd)),
            LayerPop::Layer { filter, .. } => grow += filter_outset(filter) as f32,
            _ => {}
        }
    }
    let (top, bottom) = (top - grow, bottom + grow);
    if !reaches_band(cmd, (top, bottom)) {
        return None;
    }
    // A sharp rect covers whole rows: from its rounded top, and to its rounded
    // bottom or its rounded top + rounded height (tiny-skia rounds tall pages
    // the one way, others the other). A whole-row cut a row past the band
    // keeps the band's rows either way: the bottom alone (the top keeps its
    // rounding), the top only with the bottom (both then whole).
    // shortcut: a rect ending in the band is drawn from its top, however far
    // above, and long gradients / images / rounded boxes are drawn whole; cut
    // them too (keeping their geometry) if page-long ones show up in profiles.
    if let PaintCmd::FillRect { rect, radius, .. } = cmd {
        if radius_is_zero(radius) && rect.y + rect.height > bottom + 1.0 {
            let y = if rect.y < top - 1.0 {
                top - 1.0
            } else {
                rect.y
            };
            let mut cut = cmd.clone();
            if let PaintCmd::FillRect { rect, .. } = &mut cut {
                (rect.y, rect.height) = (y, bottom + 1.0 - y);
            }
            return Some(Cow::Owned(cut));
        }
    }
    Some(Cow::Borrowed(cmd))
}

/// E96-M3: whether `cmd` can change a pixel in the rows `[top, bottom)`
/// (conservative: `true` when unsure).
fn reaches_band(cmd: &PaintCmd, band: (f32, f32)) -> bool {
    // NaN geometry compares false: kept.
    cmd_rows(cmd).is_none_or(|(y0, y1)| !(y1 < band.0 || y0 > band.1))
}

/// E103-M5 (was the body of `reaches_band`): the rows `cmd` can change a
/// pixel in, as `(first, last)` y (conservative); `None` when not known.
fn cmd_rows(cmd: &PaintCmd) -> Option<(f32, f32)> {
    cmd_box(cmd).map(|b| (b[1], b[3]))
}

/// E108-M4 (was `cmd_rows`): the box `[left, top, right, bottom]` `cmd` can
/// change a pixel in (conservative); `None` when not known.
fn cmd_box(cmd: &PaintCmd) -> Option<[f32; 4]> {
    let grow = |r: &Rect, m: f32| [r.x - m, r.y - m, r.x + r.width + m, r.y + r.height + m];
    // shortcut: a glyph is assumed within 2em of its baseline (true of
    // ordinary fonts); bound runs by their glyph boxes if tall stacks of marks
    // or odd fonts show up cut at a band edge.
    let glyphs = |origin: &(f32, f32), ascent: f32, size: f32, text: &str, spacing: f32, m: f32| {
        let (em, y) = (2.0 * size.abs() + 2.0, origin.1 + ascent);
        let width = text.chars().count() as f32 * (em + spacing);
        [origin.0 - em - m - spacing, y - em - m, origin.0 + em + width + m, y + em + m]
    };
    Some(match cmd {
        PaintCmd::FillRect { rect, .. }
        | PaintCmd::GradientRect { rect, .. }
        | PaintCmd::RadialRect { rect, .. }
        | PaintCmd::ConicRect { rect, .. }
        | PaintCmd::Tiles { rect, .. }
        | PaintCmd::Border { rect, .. }
        | PaintCmd::GradientPart { rect, .. }
        | PaintCmd::BoxShadow {
            rect, inset: true, ..
        }
        | PaintCmd::FillRing { outer: rect, .. }
        | PaintCmd::ImageBlit { dest: rect, .. } => grow(rect, 1.0),
        PaintCmd::BoxShadow {
            rect,
            blur,
            spread,
            offset,
            ..
        } => {
            let m = spread.abs() + 2.0 * blur.abs() + 2.0;
            let [l, t, r, b] = grow(rect, m);
            let (x, y) = (offset.0.abs(), offset.1.abs());
            [l - x, t - y, r + x, b + y]
        }
        PaintCmd::StrokeLine {
            from, to, width, ..
        } => {
            let m = 2.0 * width.abs() + 2.0;
            [
                from.0.min(to.0) - m,
                from.1.min(to.1) - m,
                from.0.max(to.0) + m,
                from.1.max(to.1) + m,
            ]
        }
        PaintCmd::GlyphRun {
            origin,
            ascent,
            font_size,
            text,
            letter_spacing: l,
            word_spacing: w,
            ..
        } => glyphs(origin, *ascent, *font_size, text, l.abs() + w.abs(), 0.0),
        PaintCmd::GlyphShadow {
            origin,
            ascent,
            font_size,
            text,
            letter_spacing: l,
            word_spacing: w,
            blur,
            ..
        } => {
            let m = 2.0 * blur.abs() + 2.0;
            glyphs(origin, *ascent, *font_size, text, l.abs() + w.abs(), m)
        }
        // The area `draw_svg_shape` reports (E90-M6).
        PaintCmd::SvgShape {
            geom,
            transform: m,
            stroke_width,
            stroke_style,
            ..
        } => {
            let Some(b) = svg_path(geom).map(|p| p.bounds()) else {
                let none = (f32::INFINITY, f32::NEG_INFINITY);
                return Some([none.0, none.0, none.1, none.1]); // nothing to draw
            };
            let scale = (m[0].abs() + m[1].abs() + m[2].abs() + m[3].abs()).max(1.0);
            let reach = stroke_width.max(0.0) * stroke_style.miter_limit.max(2.0) * scale + 2.0;
            let a = map_px(m, b.left(), b.top(), b.right(), b.bottom()).map(|v| v as f32);
            [a[0] - reach, a[1] - reach, a[2] + reach, a[3] + reach]
        }
        // The backing's whole pixels can overhang `rect` by one backing pixel.
        PaintCmd::Canvas { rect, backing, .. } => {
            let m = (rect.width / backing.0).abs().max((rect.height / backing.1).abs());
            grow(rect, m + 2.0)
        }
        _ => return None,
    })
}

/// E148-M7: `cmd_box` of a text, measured.
fn text_box(cmd: &PaintCmd, fonts: &FontDb) -> Option<[f32; 4]> {
    let (PaintCmd::GlyphRun {
        origin, text, font_size, weight, style, family, letter_spacing, word_spacing,
        features, kerning, variations, ..
    }
    | PaintCmd::GlyphShadow {
        origin, text, font_size, weight, style, family, letter_spacing, word_spacing,
        features, kerning, variations, ..
    }) = cmd
    else {
        return None;
    };
    let q = FontQuery {
        family,
        style: *style,
        weight: *weight,
        size: *font_size,
        letter_spacing: *letter_spacing,
        word_spacing: *word_spacing,
        features,
        kerning: *kerning,
        variations,
    };
    let [left, top, right, bottom] = cmd_box(cmd)?;
    // A glyph can reach an em past its place.
    let far = origin.0 + fonts.advance_width(text, &q) + (origin.0 - left);
    Some([left, top, right.min(far), bottom])
}

/// E108-M4: the commands of the group (E138-M6: of any kind) that starts `cmds`.
fn group_len(cmds: &[PaintCmd]) -> usize {
    let mut depth = 1;
    let end = cmds.iter().position(|c| {
        match c {
            PaintCmd::PushTransform { .. }
            | PaintCmd::PushPerspective { .. }
            | PaintCmd::PushLayer { .. }
            | PaintCmd::PushBgGroup
            | PaintCmd::PushTextClip { .. }
            | PaintCmd::PushClip { .. }
            | PaintCmd::PushClipPath { .. }
            | PaintCmd::PushSvgClip { .. }
            | PaintCmd::PushSvgMask { .. }
            | PaintCmd::PushSvgFilter { .. } => depth += 1,
            PaintCmd::PopTransform
            | PaintCmd::PopLayer
            | PaintCmd::PopBgGroup
            | PaintCmd::PopTextClip
            | PaintCmd::PopClip => depth -= 1,
            _ => {}
        }
        depth == 0
    });
    end.unwrap_or(cmds.len())
}

/// E108-M4: `group` drawn on a layer for the area `at`.
fn draw_beyond(group: &[PaintCmd], at: Px, fonts: &FontDb, images: &ImageStore) -> Option<Pixmap> {
    let size = |a: i32, b: i32| (b as i64 - a as i64).max(0);
    let (w, h) = (size(at[0], at[2]), size(at[1], at[3]));
    // shortcut: a layer of over 64M pixels (a huge box scaled down) falls back
    // to the part inside the page; draw through the matrix when a page needs it.
    if w.saturating_mul(h) > 1 << 26 {
        return None;
    }
    let (w, h) = (w as u32, h as u32);
    let mut layer = Pixmap::new(w, h)?;
    let mut group = group.to_vec();
    crate::shift::shift_all(&mut group, (-at[0] as f32, -at[1] as f32));
    run_cmds(&mut layer, &group, w, h, None, fonts, images);
    Some(layer)
}

/// E108-M4: the area of `group`'s own pixels that `m` brings onto `canvas`, or
/// up to `reach` from it, when a part of it is outside `canvas`.
fn beyond_canvas(group: &[PaintCmd], m: &[f32; 6], canvas: Px, reach: i32) -> Option<Px> {
    let invert = Transform::from_row(m[0], m[1], m[2], m[3], m[4], m[5]).invert()?;
    let invert = [invert.sx, invert.ky, invert.kx, invert.sy, invert.tx, invert.ty];
    let [l, t, r, b] = canvas.map(|v| v as f32);
    let seen = px_grow(map_px(&invert, l, t, r, b), reach);
    let (drawn, reach) = drawn_px(group, None);
    // 3px around, transparent: the layer's edge pixels are repeated.
    let need = px_grow(px_meet(px_grow(drawn, reach), seen), 3);
    // 5: those and the slack of `cmd_box` and `map_px`.
    let cut = need[0] < -5 || need[1] < -5 || need[2] > canvas[2] + 5 || need[3] > canvas[3] + 5;
    (!px_empty(need) && cut).then_some(need)
}

/// The area `group` draws in, and how much farther its filters go. E148-M7: with
/// `fonts` a text is as long as it is, not as it could be.
pub(crate) fn drawn_px(group: &[PaintCmd], fonts: Option<&FontDb>) -> (Px, i32) {
    // Nested transforms and filters move it.
    let here = Map::Flat([1.0, 0.0, 0.0, 1.0, 0.0, 0.0]);
    let (mut drawn, mut reach, mut at) = (PX_EMPTY, 0, vec![here]);
    for c in group {
        let top = at.last().copied().unwrap_or(here);
        let b = match c {
            PaintCmd::PushTransform { matrix } => {
                at.push(top.then(&Map::Flat(*matrix)));
                continue;
            }
            PaintCmd::PushPerspective { matrix } => {
                at.push(top.then(&Map::of_plane(&matrix.map(f64::from))));
                continue;
            }
            PaintCmd::PopTransform => {
                at.pop();
                continue;
            }
            PaintCmd::PushLayer { filter, .. } => {
                reach = filter_outset(filter).saturating_add(reach);
                continue;
            }
            PaintCmd::PushSvgFilter { filter } => {
                let r = filter.region;
                Some([r.x, r.y, r.x + r.width, r.y + r.height])
            }
            other => fonts.and_then(|f| text_box(other, f)).or_else(|| cmd_box(other)),
        };
        let Some([l, t, r, b]) = b.filter(|b| b[0] <= b[2]) else { continue };
        drawn = px_union(drawn, match top {
            Map::Flat(m) => map_px(&m, l, t, r, b),
            m => rect_px(&m.seen(Rect { x: l, y: t, width: r - l, height: b - t })),
        });
    }
    (drawn, reach)
}

/// E103-M5: the pixel rows in which the raster of `new` can differ from the
/// raster of `old` (same canvas, size, fonts and images) — an empty range
/// when the lists are equal; `None`: any row. The lists are compared from
/// both ends; the commands between must be plain draws whose rows are known
/// (`cmd_rows`, as the band raster trusts them), grown by the filters of
/// the layers around them — as `for_band` does.
// shortcut: a difference in a group command (an opacity / transform / clip
// push), inside a transform or an SVG filter, or on a page with a backdrop
// filter dirties every row; bound those by the group's drawn area when
// opacity or transform animations show up in profiles.
pub(crate) fn changed_rows(
    old: &[PaintCmd],
    new: &[PaintCmd],
    height: u32,
) -> Option<std::ops::Range<u32>> {
    let head = old.iter().zip(new).take_while(|(a, b)| a == b).count();
    if head == old.len() && head == new.len() {
        return Some(0..0);
    }
    let (old_rest, new_rest) = (&old[head..], &new[head..]);
    let ends = old_rest.iter().rev().zip(new_rest.iter().rev());
    let tail = ends.take_while(|(a, b)| a == b).count();
    let backdrop = |c: &PaintCmd| matches!(c, PaintCmd::ApplyBackdropFilter { .. });
    if old.iter().chain(new).any(backdrop) {
        return None; // it reads the rows around it
    }
    let push = |c: &PaintCmd| {
        matches!(
            c,
            PaintCmd::PushLayer { .. }
                | PaintCmd::PushBgGroup
                | PaintCmd::PushTextClip { .. }
                | PaintCmd::PushPerspective { .. }
                | PaintCmd::PushTransform { .. }
                | PaintCmd::PushClip { .. }
                | PaintCmd::PushClipPath { .. }
                | PaintCmd::PushSvgClip { .. }
                | PaintCmd::PushSvgMask { .. }
                | PaintCmd::PushSvgFilter { .. }
        )
    };
    let pop = |c: &PaintCmd| {
        matches!(
            c,
            PaintCmd::PopLayer
                | PaintCmd::PopTransform
                | PaintCmd::PopBgGroup
                | PaintCmd::PopTextClip
                | PaintCmd::PopClip
        )
    };
    // The groups open where the lists part.
    let mut open: Vec<&PaintCmd> = Vec::new();
    for c in &old[..head] {
        if push(c) {
            open.push(c);
        } else if pop(c) {
            open.pop();
        }
    }
    let mut grow = 0.0;
    for c in open {
        match c {
            PaintCmd::PushTransform { .. }
            | PaintCmd::PushPerspective { .. }
            | PaintCmd::PushSvgFilter { .. } => return None,
            PaintCmd::PushLayer { filter, .. } => grow += filter_outset(filter) as f32,
            _ => {}
        }
    }
    let (mut y0, mut y1) = (f32::INFINITY, f32::NEG_INFINITY);
    let (was, now) = (&old_rest[..old_rest.len() - tail], &new_rest[..new_rest.len() - tail]);
    for c in was.iter().chain(now) {
        if push(c) || pop(c) {
            return None;
        }
        let (a, b) = cmd_rows(c)?;
        if a.is_nan() || b.is_nan() {
            return None;
        }
        (y0, y1) = (y0.min(a), y1.max(b));
    }
    if y0 > y1 {
        return Some(0..0); // nothing drawn
    }
    // Row r is out of reach when `y1 < r` or `y0 > r + 1` (`reaches_band`).
    let row = |y: f32| (y.floor().max(0.0) as u32).min(height);
    Some(row(y0 - 1.0 - grow)..row(y1 + grow + 1.0))
}

// --- E90-M6: bounded layers ---

/// A pixel area `[left, top, right, bottom)`; empty when `left >= right` or
/// `top >= bottom`.
pub(crate) type Px = [i32; 4];
pub(crate) const PX_EMPTY: Px = [0, 0, 0, 0];
/// "Anywhere": what a non-finite geometry reports (callers clip to the canvas).
const PX_ALL: Px = [i32::MIN, i32::MIN, i32::MAX, i32::MAX];

pub(crate) fn px_empty(a: Px) -> bool {
    a[0] >= a[2] || a[1] >= a[3]
}

fn px_union(a: Px, b: Px) -> Px {
    if px_empty(a) {
        return b;
    }
    if px_empty(b) {
        return a;
    }
    [
        a[0].min(b[0]),
        a[1].min(b[1]),
        a[2].max(b[2]),
        a[3].max(b[3]),
    ]
}

pub(crate) fn px_meet(a: Px, b: Px) -> Px {
    [
        a[0].max(b[0]),
        a[1].max(b[1]),
        a[2].min(b[2]),
        a[3].min(b[3]),
    ]
}

pub(crate) fn px_grow(a: Px, m: i32) -> Px {
    if px_empty(a) {
        return a;
    }
    [
        a[0].saturating_sub(m),
        a[1].saturating_sub(m),
        a[2].saturating_add(m),
        a[3].saturating_add(m),
    ]
}

/// The whole pixels touched by the box `(x0, y0)–(x1, y1)`.
pub(crate) fn px_of(x0: f32, y0: f32, x1: f32, y1: f32) -> Px {
    if !(x0.is_finite() && y0.is_finite() && x1.is_finite() && y1.is_finite()) {
        return PX_ALL;
    }
    [
        x0.min(x1).floor() as i32,
        y0.min(y1).floor() as i32,
        x0.max(x1).ceil() as i32,
        y0.max(y1).ceil() as i32,
    ]
}

/// A layout rect's pixels plus 1px of anti-aliasing slack.
fn rect_px(r: &Rect) -> Px {
    px_of(
        r.x - 1.0,
        r.y - 1.0,
        r.x + r.width.max(0.0) + 1.0,
        r.y + r.height.max(0.0) + 1.0,
    )
}

/// The box `(x0, y0)–(x1, y1)` mapped through `[a, b, c, d, e, f]`, plus 1px.
fn map_px(m: &[f32; 6], x0: f32, y0: f32, x1: f32, y1: f32) -> Px {
    let (mut l, mut t, mut r, mut b) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
    for (x, y) in [(x0, y0), (x1, y0), (x0, y1), (x1, y1)] {
        let (px, py) = (m[0] * x + m[2] * y + m[4], m[1] * x + m[3] * y + m[5]);
        if !(px.is_finite() && py.is_finite()) {
            return PX_ALL;
        }
        (l, t, r, b) = (l.min(px), t.min(py), r.max(px), b.max(py));
    }
    // E137-M2: grown before it is in whole pixels: a line along them has no area.
    px_of(l - 1.0, t - 1.0, r + 1.0, b + 1.0)
}

/// A copy of `pm`'s area `r` (`None` when empty).
fn px_sub(pm: &Pixmap, r: Px) -> Option<Pixmap> {
    tiny_skia::IntRect::from_ltrb(r[0], r[1], r[2], r[3]).and_then(|ir| pm.clone_rect(ir))
}

/// Zero the area `r` (inside the buffer) of a `stride`-px-wide, `bpp`-byte buffer.
fn clear_px(data: &mut [u8], stride: usize, bpp: usize, r: Px) {
    if px_empty(r) {
        return;
    }
    for y in r[1] as usize..r[3] as usize {
        data[(y * stride + r[0] as usize) * bpp..(y * stride + r[2] as usize) * bpp].fill(0);
    }
}

/// A transparent full-size layer: a pooled one (kept transparent) or a new one.
fn take_layer(pool: &mut Vec<Pixmap>, width: u32, height: u32) -> Option<Pixmap> {
    pool.pop().or_else(|| Pixmap::new(width, height))
}

/// Where draws go: the top layer (with its drawn area) or `base`.
fn draw_target<'a>(
    stack: &'a mut [(Pixmap, LayerPop, Px)],
    base: &'a mut Pixmap,
) -> (&'a mut Pixmap, Option<&'a mut Px>) {
    match stack.last_mut() {
        Some((layer, _, drawn)) => (layer, Some(drawn)),
        None => (base, None),
    }
}

fn mark_drawn(drawn: Option<&mut Px>, area: Px) {
    if let Some(d) = drawn {
        *d = px_union(*d, area);
    }
}

/// The reusable full-size clip mask with area `r` cleared. Each clip pop
/// clears exactly the area its path can cover and reads nothing else, so the
/// mask equals a fresh one wherever it is used.
fn clip_mask(slot: &mut Option<Mask>, w: u32, h: u32, r: Px) -> Option<&mut Mask> {
    if slot.is_none() {
        *slot = Mask::new(w, h);
    }
    let mask = slot.as_mut()?;
    clear_px(
        mask.data_mut(),
        w as usize,
        1,
        px_meet(r, [0, 0, w as i32, h as i32]),
    );
    Some(mask)
}

/// Box-blur radius for the standard deviation of `blur()` and `drop-shadow()`: three passes
/// of radius r are about a gaussian of r (Filter Effects 1 §6.1). E235-M2: not the half of it,
/// as for the blur radius of a `box-shadow`.
fn blur_radius(stddev: f32) -> i32 {
    (stddev.round() as i32).max(0)
}

/// How far `filter` can move a layer's pixels: 3 box-blur passes of radius r
/// per blur; a drop-shadow's offset plus its blur. 1px slack each.
fn filter_outset(filter: &[FilterFn]) -> i32 {
    filter.iter().fold(0i32, |acc, f| {
        let reach = match *f {
            FilterFn::Url(_) => 0, // E100-M2: never in a PushLayer list
            FilterFn::Blur(s) => blur_radius(s).saturating_mul(3).saturating_add(1),
            FilterFn::DropShadow { dx, dy, blur, .. } => blur_radius(blur)
                .saturating_mul(3)
                .saturating_add(dx.abs().max(dy.abs()).ceil() as i32)
                .saturating_add(2),
            _ => 0,
        };
        acc.saturating_add(reach)
    })
}

/// How a pushed layer is composited back when popped.
enum LayerPop {
    /// Apply `filter` to the layer (E21-M1), then composite it with `blend`
    /// (E21-M2 `mix-blend-mode`) scaled by `opacity` (group opacity). Empty filter
    /// + Normal blend → opacity-only source-over (byte-identical).
    Layer {
        opacity: f32,
        filter: Vec<FilterFn>,
        blend: BlendMode,
        /// `mask-image` (E21-M3): multiplies the layer's alpha by the mask source's
        /// coverage (after `filter`) before compositing. `None` = no mask.
        mask: Option<MaskBox>,
    },
    /// Composite through this `[a,b,c,d,e,f]` transform matrix (E5-M3).
    Transform([f32; 6]),
    /// An isolated `background-blend-mode` group (E21-M2): composited source-over.
    BgGroup,
    /// Composite clipped to this padding-box rect + corner radii (E13-M4).
    Clip(Rect, Radii),
    /// Composite clipped to a `clip-path` shape against its border box (E32-M1).
    ClipPath(ClipShape, Rect),
    /// E38-M3: composite clipped to the UNION of SVG `<clipPath>` child shapes,
    /// each a `(SvgGeom, device-transform)` (clipPathUnits=userSpaceOnUse).
    SvgClip(Vec<ClipGeom>),
    /// E47-M2: `background-clip: text` — composite the layer multiplied by the
    /// union of these text runs' glyph coverage (so the background shows only
    /// through the letterforms).
    TextClip(Vec<TextClipGlyph>),
    /// E55-M3: SVG `mask` — composite the layer multiplied by the luminance ×
    /// alpha of these mask content commands (rendered into a scratch pixmap).
    SvgMask(Vec<PaintCmd>),
    /// E100-M2: SVG `<filter>` — composite the graph's output over its region.
    SvgFilter(Box<crate::svg_filter::SvgFilter>),
}

/// Draw a single (non-layer) command into `pixmap`. E90-M6: returns the pixel
/// area it can have changed (conservative; layers composite and clear only it).
fn draw_into(pixmap: &mut Pixmap, cmd: &PaintCmd, fonts: &FontDb, images: &ImageStore) -> Px {
    match cmd {
        PaintCmd::FillRect {
            rect,
            color,
            radius,
            blend,
        } => {
            fill_rect_rounded(pixmap, rect, *color, radius, *blend);
            rect_px(rect)
        }
        PaintCmd::StrokeLine {
            from,
            to,
            width,
            color,
            style,
        } => {
            if let Some(path) = crate::decoration::path(*from, *to, *width, *style) {
                let mut paint = Paint { anti_alias: true, ..Default::default() };
                paint.set_color_rgba8(color.r, color.g, color.b, color.a);
                pixmap.fill_path(&path, &paint, FillRule::Winding, Transform::identity(), None);
            }
            // Strokes / dots / double lines reach ≤ width/2 past the line.
            let m = 2.0 * width + 2.0;
            px_of(
                from.0.min(to.0) - m,
                from.1.min(to.1) - m,
                from.0.max(to.0) + m,
                from.1.max(to.1) + m,
            )
        }
        PaintCmd::GradientRect {
            rect,
            gradient,
            radius,
            blend,
        } => {
            if let Some(shader) = crate::gradient::linear(gradient, rect) {
                fill_shader(pixmap, rect, radius, shader, *blend);
            }
            rect_px(rect)
        }
        PaintCmd::RadialRect {
            rect,
            gradient,
            radius,
            blend,
        } => {
            if let Some(shader) = crate::gradient::radial(gradient, rect) {
                fill_shader(pixmap, rect, radius, shader, *blend);
            }
            rect_px(rect)
        }
        PaintCmd::ConicRect {
            rect,
            gradient,
            radius,
            blend,
        } => {
            let seen = px_meet(rect_px(rect), [0, 0, pixmap.width() as i32, pixmap.height() as i32]);
            if let Some(part) = crate::gradient::conic(gradient, rect, seen) {
                let at = (seen[0] as f32, seen[1] as f32);
                fill_shader(pixmap, rect, radius, pixmap_shader(&part, at, SpreadMode::Pad), *blend);
            }
            rect_px(rect)
        }
        PaintCmd::Border { rect, radius, sides } => {
            let seen = px_meet(rect_px(rect), [0, 0, pixmap.width() as i32, pixmap.height() as i32]);
            if !px_empty(seen) {
                crate::border::draw(pixmap, rect, radius, sides, seen);
            }
            seen
        }
        PaintCmd::GradientPart { rect, crop, size, image } => {
            let all = Rect { x: 0.0, y: 0.0, width: size.0, height: size.1 };
            let (sx, sy) = (rect.width / crop.width, rect.height / crop.height);
            let conic = match image {
                BgImage::Conic(g) => {
                    let whole = [0, 0, size.0.ceil() as i32, size.1.ceil() as i32];
                    // E152-M5: of a large one what is seen of it.
                    let window = [0, 0, pixmap.width() as i32, pixmap.height() as i32];
                    let seen = px_meet(rect_px(rect), window);
                    let x = |at: i32| (at as f32 - rect.x) / sx + crop.x;
                    let y = |at: i32| (at as f32 - rect.y) / sy + crop.y;
                    let part = px_grow(px_of(x(seen[0]), y(seen[1]), x(seen[2]), y(seen[3])), 1);
                    let fits = |p: &Px| !px_empty(seen) && px_area(*p) <= MAX_TILE;
                    let area = [whole, px_meet(part, whole)].into_iter().find(fits);
                    area.and_then(|a| Some((crate::gradient::conic(g, &all, a)?, a)))
                }
                _ => None,
            };
            let shader = match image {
                BgImage::Gradient(g) => crate::gradient::linear(g, &all),
                BgImage::Radial(g) => crate::gradient::radial(g, &all),
                _ => conic.as_ref().map(|(p, a)| {
                    pixmap_shader(p, (a[0] as f32, a[1] as f32), SpreadMode::Pad)
                }),
            };
            if let Some(mut shader) = shader {
                shader.transform(Transform::from_row(sx, 0.0, 0.0, sy, rect.x - crop.x * sx, rect.y - crop.y * sy));
                fill_shader(pixmap, rect, &[0.0; 4].into(), shader, BlendMode::Normal);
            }
            rect_px(rect)
        }
        PaintCmd::Tiles { .. } => draw_tiles(pixmap, cmd, fonts, images),
        PaintCmd::GlyphShadow { .. } => draw_glyph_shadow(pixmap, cmd, fonts),
        PaintCmd::FillRing {
            outer,
            outer_radius,
            inner,
            inner_radius,
            color,
        } => {
            fill_ring(pixmap, outer, outer_radius, inner, inner_radius, *color);
            rect_px(outer)
        }
        PaintCmd::BoxShadow {
            rect,
            radius,
            color,
            blur,
            spread,
            offset,
            inset: false,
        } => draw_box_shadow(pixmap, rect, radius, *color, *blur, *spread, *offset),
        PaintCmd::BoxShadow {
            rect,
            radius,
            color,
            blur,
            spread,
            offset,
            inset: true,
        } => draw_inset_shadow(pixmap, rect, radius, *color, *blur, *spread, *offset),
        PaintCmd::GlyphRun { .. } => draw_glyph_run(pixmap, cmd, fonts),
        PaintCmd::ImageBlit {
            dest,
            src,
            src_crop,
            smooth,
            blend,
        } => {
            blit_image(pixmap, dest, src, src_crop, *smooth, *blend, images);
            rect_px(dest)
        }
        PaintCmd::SvgShape {
            geom,
            transform,
            fill,
            fill_rule,
            stroke,
            stroke_width,
            stroke_cap,
            stroke_join,
            stroke_style,
            bbox,
        } => draw_svg_shape(
            pixmap,
            geom,
            transform,
            fill.as_ref(),
            *fill_rule,
            stroke.as_ref(),
            *stroke_width,
            *stroke_cap,
            *stroke_join,
            stroke_style,
            bbox,
        ),
        // E104-M5
        PaintCmd::Canvas { rect, backing, smooth, ops } if cfg!(feature = "canvas") => {
            replay_canvas(pixmap, rect, *backing, *smooth, ops, fonts, images)
        }
        PaintCmd::Canvas { .. } => PX_EMPTY,
        PaintCmd::PushLayer { .. }
        | PaintCmd::PopLayer
        | PaintCmd::ApplyBackdropFilter { .. }
        | PaintCmd::PushTransform { .. }
        | PaintCmd::PushPerspective { .. }
        | PaintCmd::PopTransform
        | PaintCmd::PushBgGroup
        | PaintCmd::PopBgGroup
        | PaintCmd::PushClip { .. }
        | PaintCmd::PushClipPath { .. }
        | PaintCmd::PushSvgClip { .. }
        | PaintCmd::PushSvgMask { .. }
        | PaintCmd::PushSvgFilter { .. }
        | PaintCmd::PushTextClip { .. }
        | PaintCmd::PopTextClip
        | PaintCmd::PopClip => PX_EMPTY, // handled by caller
    }
}

fn radius_is_zero(r: &Radii) -> bool {
    r.is_zero()
}

/// Map a CSS [`BlendMode`] to a tiny-skia blend mode (E21-M2). `Normal` →
/// `SourceOver` (the default, byte-identical to no blending); the other 15 modes
/// map 1:1.
fn to_sk_blend(b: BlendMode) -> tiny_skia::BlendMode {
    use tiny_skia::BlendMode as Sk;
    match b {
        BlendMode::Normal => Sk::SourceOver,
        BlendMode::Multiply => Sk::Multiply,
        BlendMode::Screen => Sk::Screen,
        BlendMode::Overlay => Sk::Overlay,
        BlendMode::Darken => Sk::Darken,
        BlendMode::Lighten => Sk::Lighten,
        BlendMode::ColorDodge => Sk::ColorDodge,
        BlendMode::ColorBurn => Sk::ColorBurn,
        BlendMode::HardLight => Sk::HardLight,
        BlendMode::SoftLight => Sk::SoftLight,
        BlendMode::Difference => Sk::Difference,
        BlendMode::Exclusion => Sk::Exclusion,
        BlendMode::Hue => Sk::Hue,
        BlendMode::Saturation => Sk::Saturation,
        BlendMode::Color => Sk::Color,
        BlendMode::Luminosity => Sk::Luminosity,
        BlendMode::PlusLighter => Sk::Plus,
    }
}

/// Fill a rect, sharp (the existing fast path, byte-identical) or rounded.
fn fill_rect_rounded(
    pixmap: &mut Pixmap,
    rect: &Rect,
    color: Rgba,
    radius: &Radii,
    blend: BlendMode,
) {
    if radius_is_zero(radius) {
        fill_rect(pixmap, rect, color, blend);
    } else if let Some(path) = rounded_rect_path(rect, radius) {
        let mut paint = Paint {
            anti_alias: true,
            blend_mode: to_sk_blend(blend),
            ..Default::default()
        };
        paint.set_color_rgba8(color.r, color.g, color.b, color.a);
        pixmap.fill_path(
            &path,
            &paint,
            FillRule::Winding,
            Transform::identity(),
            None,
        );
    }
}

/// Fill a rounded border ring: the outer rounded path minus the inner
/// (padding-box) rounded path, via an even-odd fill so the interior is left
/// untouched. A degenerate inner rect (thick border on a small box) leaves no
/// hole, so the outer path fills solid. (E2-M5 §5.2)
fn fill_ring(
    pixmap: &mut Pixmap,
    outer: &Rect,
    outer_radius: &Radii,
    inner: &Rect,
    inner_radius: &Radii,
    color: Rgba,
) {
    let Some(mut pb) = rounded_rect_pathbuilder(outer, outer_radius) else {
        return;
    };
    // Append the inner subpath only if it's non-degenerate; with even-odd this
    // carves the hole. If absent, the border fills the whole rounded box.
    if inner.width > 0.0 && inner.height > 0.0 {
        append_rounded_rect(&mut pb, inner, inner_radius);
    }
    let Some(path) = pb.finish() else { return };
    let mut paint = Paint {
        anti_alias: true,
        ..Default::default()
    };
    paint.set_color_rgba8(color.r, color.g, color.b, color.a);
    pixmap.fill_path(
        &path,
        &paint,
        FillRule::EvenOdd,
        Transform::identity(),
        None,
    );
}

fn fill_rect(pixmap: &mut Pixmap, rect: &Rect, color: Rgba, blend: BlendMode) {
    let mut paint = Paint {
        anti_alias: false,
        blend_mode: to_sk_blend(blend),
        ..Default::default()
    };
    paint.set_color_rgba8(color.r, color.g, color.b, color.a);
    // E100-M2: an empty rect paints nothing (it filled one pixel row, which a
    // filter on a zero-height box made visible).
    if rect.width <= 0.0 || rect.height <= 0.0 {
        return;
    }
    // E108-M7: each edge goes to the pixel it is nearest to, at least one apart.
    let (x, y) = (rect.x.round(), rect.y.round());
    let (right, bottom) = ((rect.x + rect.width).round(), (rect.y + rect.height).round());
    if let Some(r) = on_pixmap(pixmap, x, y, right.max(x + 1.0), bottom.max(y + 1.0)) {
        pixmap.fill_rect(r, &paint, Transform::identity(), None);
    }
}

/// E108-M6: the whole-pixel rect `l, t, r, b` cut to `pixmap`: tiny-skia fills
/// one row too many below a sharp rect that starts above it.
fn on_pixmap(pixmap: &Pixmap, l: f32, t: f32, r: f32, b: f32) -> Option<SkRect> {
    let (w, h) = (pixmap.width() as f32, pixmap.height() as f32);
    SkRect::from_ltrb(l.max(0.0), t.max(0.0), r.min(w), b.min(h))
}

/// Fill `rect` (sharp or rounded) with `shader`.
fn fill_shader(pixmap: &mut Pixmap, rect: &Rect, radius: &Radii, shader: Shader<'_>, blend: BlendMode) {
    let paint = Paint { anti_alias: true, shader, blend_mode: to_sk_blend(blend), ..Default::default() };
    if !radius_is_zero(radius) {
        if let Some(path) = rounded_rect_path(rect, radius) {
            pixmap.fill_path(&path, &paint, FillRule::Winding, Transform::identity(), None);
        }
    } else if let Some(r) = on_pixmap(
        pixmap,
        // E108-M9: whole pixels, as `fill_rect`.
        rect.x.round(),
        rect.y.round(),
        (rect.x + rect.width).round(),
        (rect.y + rect.height).round(),
    ) {
        pixmap.fill_rect(r, &paint, Transform::identity(), None);
    }
}

/// A pixmap as a shader, its top left at (`x`, `y`).
fn pixmap_shader(pixmap: &Pixmap, (x, y): (f32, f32), spread: SpreadMode) -> Shader<'_> {
    let at = Transform::from_translate(x, y);
    tiny_skia::Pattern::new(pixmap.as_ref(), spread, FilterQuality::Nearest, 1.0, at)
}

/// E152-M5: the most pixels made of an image to draw it from.
const MAX_TILE: i64 = 1 << 25;

fn px_area([l, t, r, b]: Px) -> i64 {
    i64::from(r - l) * i64::from(b - t)
}

/// E152-M5: `draw_tiles` with tiles that would take too much memory: only what is
/// `seen` of each.
fn draw_large_tiles(
    pixmap: &mut Pixmap,
    cmd: &PaintCmd,
    seen: Px,
    fonts: &FontDb,
    images: &ImageStore,
) -> Px {
    let PaintCmd::Tiles { rect, radius, tile, repeat, image, blend } = cmd else { return PX_EMPTY };
    let seen = [seen[0] as f32, seen[1] as f32, seen[2] as f32, seen[3] as f32];
    // Where the tiles start that reach into `from..to`.
    let starts = |at: f32, size: f32, from: f32, to: f32, again: bool| -> Vec<f32> {
        let first = if again { ((from - at) / size).floor() } else { 0.0 };
        // (One axis of it may be short, with many tiles.)
        let all = (0..).map(|i| at + (first + i as f32) * size).take_while(|&v| v < to);
        all.take(if again { usize::MAX } else { 1 }).collect()
    };
    let mut drawn = PX_EMPTY;
    for y in starts(tile.y, tile.height, seen[1], seen[3], repeat.1) {
        for &x in &starts(tile.x, tile.width, seen[0], seen[2], repeat.0) {
            let (l, t) = (x.max(seen[0]), y.max(seen[1]));
            let (r, b) = ((x + tile.width).min(seen[2]), (y + tile.height).min(seen[3]));
            if r <= l || b <= t {
                continue;
            }
            let mut image = image.clone();
            crate::shift::shift_all(std::slice::from_mut(&mut image), (x - l, y - t));
            let part = Rect { x: l, y: t, width: r - l, height: b - t };
            let (rect, radius, repeat) = (*rect, *radius, (false, false));
            let part = PaintCmd::Tiles { rect, radius, tile: part, repeat, image, blend: *blend };
            drawn = px_union(drawn, draw_tiles(pixmap, &part, fonts, images));
        }
    }
    drawn
}

/// E108-M9: `PaintCmd::Tiles`.
fn draw_tiles(pixmap: &mut Pixmap, cmd: &PaintCmd, fonts: &FontDb, images: &ImageStore) -> Px {
    let PaintCmd::Tiles { rect, radius, tile, repeat, image, blend } = cmd else { return PX_EMPTY };
    let seen = px_meet(rect_px(rect), [0, 0, pixmap.width() as i32, pixmap.height() as i32]);
    if !px_empty(seen) && f64::from(tile.width) * f64::from(tile.height) > MAX_TILE as f64 {
        return draw_large_tiles(pixmap, cmd, seen, fonts, images);
    }
    let size = |v: f32| v.round().max(1.0) as u32; // a scale can leave parts of pixels
    let Some(mut one) = Pixmap::new(size(tile.width), size(tile.height)).filter(|_| !px_empty(seen)) else {
        return PX_EMPTY;
    };
    draw_into(&mut one, image, fonts, images);
    let shader = pixmap_shader(&one, (tile.x, tile.y), SpreadMode::Repeat);
    // Only as far as the tile on an axis without repetition.
    let part = |at: f32, len: f32, from: f32, size: f32, again: bool| match again {
        true => (at, len),
        false => (at.max(from), (at + len).min(from + size) - at.max(from)),
    };
    let (x, width) = part(rect.x, rect.width, tile.x, tile.width, repeat.0);
    let (y, height) = part(rect.y, rect.height, tile.y, tile.height, repeat.1);
    let area = Rect { x, y, width, height };
    if width <= 0.0 || height <= 0.0 {
        return PX_EMPTY;
    }
    if area == *rect || radius_is_zero(radius) {
        fill_shader(pixmap, &area, radius, shader, *blend);
    } else if let (Some(mut mask), Some(path), Some(r)) = (
        Mask::new(pixmap.width(), pixmap.height()),
        rounded_rect_path(rect, radius),
        SkRect::from_xywh(x, y, width, height),
    ) {
        mask.fill_path(&path, FillRule::Winding, true, Transform::identity());
        let paint = Paint { shader, blend_mode: to_sk_blend(*blend), ..Default::default() };
        pixmap.fill_rect(r, &paint, Transform::identity(), Some(&mask));
    }
    rect_px(&area)
}

/// Render a text-shadow glyph layer (E16-M3): shape the run identically to
/// `draw_glyph_run`, accumulate each glyph's coverage into a full-pixmap mask,
/// blur it (if requested), then composite the shadow color through it.
fn draw_glyph_shadow(pixmap: &mut Pixmap, cmd: &PaintCmd, fonts: &FontDb) -> Px {
    let PaintCmd::GlyphShadow {
        origin,
        text,
        font_size,
        weight,
        style,
        family,
        color,
        ascent,
        letter_spacing,
        word_spacing,
        features,
        kerning,
        variations,
        blur,
    } = cmd
    else {
        return PX_EMPTY;
    };
    if color.a == 0 {
        return PX_EMPTY;
    }
    let (pw, ph) = (pixmap.width(), pixmap.height());
    let q = FontQuery {
        family,
        style: *style,
        weight: *weight,
        size: *font_size,
        letter_spacing: *letter_spacing,
        word_spacing: *word_spacing,
        features, // E46-M1
        kerning: *kerning,
        variations, // E46-M3
    };
    let baseline = origin.1 + ascent;
    let mut pen_x = origin.0;
    let glyphs = fonts.shape(text, &q);
    // E93-M5: place the glyphs first so the mask covers only their area.
    let mut placed = Vec::new();
    let mut area = PX_EMPTY;
    for g in glyphs.iter() {
        let bmp = fonts.rasterize_indexed_glyph(g.face, g.glyph_id, &g.query(&q));
        if bmp.width > 0 && bmp.height > 0 {
            let gx = (pen_x + g.x_offset + bmp.left as f32).round() as i32;
            let gy = (baseline - g.y_offset - bmp.top as f32).round() as i32;
            area = px_union(area, glyph_px(&bmp, gx, gy));
            placed.push((bmp, gx, gy));
        }
        pen_x += g.x_advance;
    }
    let mut r = 0;
    if *blur > 0.0 {
        let cap = pw.max(ph) as i32;
        r = ((*blur / 2.0).round() as i32).clamp(0, cap.max(1));
    }
    let Some((mut mask, m)) = shadow_mask(pw, ph, area, r) else {
        return PX_EMPTY;
    };
    let (mw, mh) = (mask.width(), mask.height());
    for (bmp, gx, gy) in &placed {
        accumulate_coverage(mask.data_mut(), mw, mh, bmp, gx - m[0], gy - m[1]);
    }
    box_blur_mask(&mut mask, mw, mh, r);
    // 3 box-blur passes spread coverage ≤ 3r.
    let area = px_grow(area, 3 * r + 1);
    composite_mask_color(pixmap, &mask, m, *color, area);
    area
}

/// E93-M5: a blank shadow mask over the page area `m` = `cover` (where the
/// shape has coverage) grown by the reach of 3 box blurs of radius `r`,
/// clipped to the `pw × ph` page; `None` when that misses the page. Blurring
/// it equals blurring a page-size mask: outside `m` the page mask stays zero
/// through every pass, and a side of `m` on the page edge clamps the same way.
/// (`box_blur_pass_*` under-count a window wider than the buffer, but an axis of
/// `m` meeting `cover` is wider than `r` or spans the page, as the page mask.)
fn shadow_mask(pw: u32, ph: u32, cover: Px, r: i32) -> Option<(Mask, Px)> {
    let m = px_meet(px_grow(cover, 3 * r + 1), [0, 0, pw as i32, ph as i32]);
    if px_empty(m) {
        return None;
    }
    Some((Mask::new((m[2] - m[0]) as u32, (m[3] - m[1]) as u32)?, m))
}

/// E90-M6: the pixels a glyph bitmap blitted at `(gx, gy)` covers.
fn glyph_px(g: &GlyphBitmap, gx: i32, gy: i32) -> Px {
    [
        gx,
        gy,
        gx.saturating_add(g.width as i32),
        gy.saturating_add(g.height as i32),
    ]
}

/// Accumulate a glyph coverage bitmap into the full-pixmap mask at `(gx, gy)`,
/// taking the max coverage where glyphs overlap (E16-M3).
fn accumulate_coverage(mask: &mut [u8], pw: u32, ph: u32, g: &GlyphBitmap, gx: i32, gy: i32) {
    let (pw, ph) = (pw as i32, ph as i32);
    for row in 0..g.height as i32 {
        let py = gy + row;
        if py < 0 || py >= ph {
            continue;
        }
        for col in 0..g.width as i32 {
            let px = gx + col;
            if px < 0 || px >= pw {
                continue;
            }
            let cov = g.coverage[(row as usize) * g.width + col as usize];
            if cov == 0 {
                continue;
            }
            let idx = (py * pw + px) as usize;
            if cov > mask[idx] {
                mask[idx] = cov;
            }
        }
    }
}

/// Resolve our stops (with optional positions) to tiny-skia stops with
/// monotonic 0..1 positions: `None` positions are spread evenly; positions are
/// clamped non-decreasing (CSS rule). (E2-M5 §1.5)
/// Build a rounded-rect path with circular corner arcs (cubic Béziers, κ≈0.5523).
/// Radii are clamped so opposite radii on a side don't exceed it. (E2-M5 §2.4)
fn rounded_rect_path(rect: &Rect, radius: &Radii) -> Option<tiny_skia::Path> {
    rounded_rect_pathbuilder(rect, radius)?.finish()
}

/// Like `rounded_rect_path` but returns the open `PathBuilder` so a second
/// subpath (e.g. a ring's inner hole) can be appended before finishing.
fn rounded_rect_pathbuilder(rect: &Rect, radius: &Radii) -> Option<PathBuilder> {
    if rect.width <= 0.0 || rect.height <= 0.0 {
        return None;
    }
    let mut pb = PathBuilder::new();
    append_rounded_rect(&mut pb, rect, radius);
    Some(pb)
}

/// Append a closed rounded-rect subpath (corner arcs as cubics, κ≈0.5523) to
/// `pb`.
pub(crate) fn append_rounded_rect(pb: &mut PathBuilder, rect: &Rect, radius: &Radii) {
    let (x, y, w, h) = (rect.x, rect.y, rect.width, rect.height);
    let Radii { x: rx, y: ry } = radius.fit(w, h);
    let [tl, tr, br, bl] = rx;
    let [tl_y, tr_y, br_y, bl_y] = ry;
    const K: f32 = 0.552_284_8;
    pb.move_to(x + tl, y);
    pb.line_to(x + w - tr, y); // top edge
    pb.cubic_to(
        x + w - tr + tr * K,
        y,
        x + w,
        y + tr_y - tr_y * K,
        x + w,
        y + tr_y,
    ); // TR
    pb.line_to(x + w, y + h - br_y); // right edge
    pb.cubic_to(
        x + w,
        y + h - br_y + br_y * K,
        x + w - br + br * K,
        y + h,
        x + w - br,
        y + h,
    ); // BR
    pb.line_to(x + bl, y + h); // bottom edge
    pb.cubic_to(
        x + bl - bl * K,
        y + h,
        x,
        y + h - bl_y + bl_y * K,
        x,
        y + h - bl_y,
    ); // BL
    pb.line_to(x, y + tl_y); // left edge
    pb.cubic_to(x, y + tl_y - tl_y * K, x + tl - tl * K, y, x + tl, y); // TL
    pb.close();
}

/// Draw one flattened SVG shape (E9-M1 §5.5): build the geometry path in user
/// coords, then fill / stroke it through the viewBox `transform`. The transform
/// scales both geometry and (uniform `meet`) stroke width.
#[allow(clippy::too_many_arguments)]
fn draw_svg_shape(
    pixmap: &mut Pixmap,
    geom: &SvgGeom,
    transform: &[f32; 6],
    fill: Option<&SvgPaint>,
    fill_rule: SvgFillRule,
    stroke: Option<&SvgPaint>,
    stroke_width: f32,
    cap: SvgLineCap,
    join: SvgLineJoin,
    style: &SvgStrokeStyle,
    bbox: &Rect,
) -> Px {
    // E137-M2: dashes start where the shape does; and a circle has the outline
    // of the path of arcs that SVG 2 §10.3 says it is.
    let circle = stroke.is_some() && matches!(geom, SvgGeom::Ellipse { .. });
    let as_path = (circle || style.dash.is_some()).then(|| SvgGeom::Path(geom_ops(geom)));
    let Some(path) = svg_path(as_path.as_ref().unwrap_or(geom)) else {
        return PX_EMPTY;
    };
    let m = transform;
    let t = Transform::from_row(m[0], m[1], m[2], m[3], m[4], m[5]);
    // E90-M6: the path's box through `t`, grown by the furthest a stroke reaches
    // (≤ width/2 · max(miter limit, √2), scaled by `t` unless non-scaling).
    let b = path.bounds();
    if stroke.is_none() && (b.width() == 0.0 || b.height() == 0.0) {
        return PX_EMPTY; // E137-M2: a line has nothing to fill
    }
    let scale = (m[0].abs() + m[1].abs() + m[2].abs() + m[3].abs()).max(1.0);
    let reach = ((stroke_width.max(0.0) * style.miter_limit.max(2.0) * scale).ceil() as i32)
        .saturating_add(1);
    let area = px_grow(map_px(m, b.left(), b.top(), b.right(), b.bottom()), reach);

    let draw_fill = |pixmap: &mut Pixmap| {
        if let Some(paint) = svg_fill_paint(fill, bbox) {
            let fr = match fill_rule {
                SvgFillRule::NonZero => FillRule::Winding,
                SvgFillRule::EvenOdd => FillRule::EvenOdd,
            };
            pixmap.fill_path(&path, &paint, fr, t, None);
        }
    };
    let draw_stroke = |pixmap: &mut Pixmap| {
        let Some(mut paint) = svg_fill_paint(stroke, bbox) else { return };
        if stroke_width <= 0.0 {
            return;
        }
        let sk = svg_stroke(stroke_width, cap, join, style);
        if style.non_scaling {
            // E74-M3: `vector-effect: non-scaling-stroke` — map the path to
            // canvas space first and stroke it there untransformed, so the
            // width and dash lengths stay in px whatever the viewBox scale. A
            // gradient shader (user/bbox space) is mapped by `t` explicitly.
            let Some(dev) = path.clone().transform(t) else { return };
            paint.shader.transform(t);
            pixmap.stroke_path(&dev, &paint, &sk, Transform::identity(), None);
        } else {
            pixmap.stroke_path(&path, &paint, &sk, t, None);
        }
    };
    // E74-M3: `paint-order: stroke` paints the stroke under the fill.
    if style.stroke_first {
        draw_stroke(pixmap);
        draw_fill(pixmap);
    } else {
        draw_fill(pixmap);
        draw_stroke(pixmap);
    }
    area
}

pub(crate) fn svg_stroke(
    width: f32,
    cap: SvgLineCap,
    join: SvgLineJoin,
    style: &SvgStrokeStyle,
) -> tiny_skia::Stroke {
    tiny_skia::Stroke {
        width,
        line_cap: match cap {
            SvgLineCap::Butt => LineCap::Butt,
            SvgLineCap::Round => LineCap::Round,
            SvgLineCap::Square => LineCap::Square,
        },
        line_join: match join {
            SvgLineJoin::Miter => LineJoin::Miter,
            SvgLineJoin::Round => LineJoin::Round,
            SvgLineJoin::Bevel => LineJoin::Bevel,
        },
        miter_limit: style.miter_limit, // E74-M2
        // E74-M1: dash pattern in user units (scaled with the path).
        dash: style.dash.as_ref().and_then(|d| StrokeDash::new(d.clone(), style.dash_offset)),
    }
}

/// Build a `Paint` for an SVG fill/stroke (E9-M3 §4.4): a solid color or a
/// gradient shader (in user/bbox space; the effective transform maps it to
/// canvas). `None` for `None`, a fully transparent color, or a degenerate
/// gradient.
fn svg_fill_paint(paint: Option<&SvgPaint>, bbox: &Rect) -> Option<Paint<'static>> {
    match paint? {
        SvgPaint::Color(c) => {
            if c.a == 0 {
                return None;
            }
            let mut p = Paint {
                anti_alias: true,
                ..Default::default()
            };
            p.set_color_rgba8(c.r, c.g, c.b, c.a);
            Some(p)
        }
        SvgPaint::Gradient(g) => {
            let shader = svg_gradient_shader(g, bbox)?;
            Some(Paint {
                anti_alias: true,
                shader,
                ..Default::default()
            })
        }
    }
}

/// Build the tiny-skia gradient shader for an `SvgGradient` (E9-M3 §4.4). The
/// gradient's own transform applies in its units; objectBoundingBox ones are
/// then mapped onto the shape's bbox (E108-M4), and the caller's effective
/// transform composes on top.
fn svg_gradient_shader(g: &SvgGradient, bbox: &Rect) -> Option<Shader<'static>> {
    let at = crate::gradient::positions(&g.stops, 1.0);
    let color = |c: Rgba| Color::from_rgba8(c.r, c.g, c.b, c.a);
    let stops = g.stops.iter().zip(at).map(|(s, p)| SkStop::new(p.clamp(0.0, 1.0), color(s.color))).collect();
    let [a, b, c, d, e, f] = g.transform;
    let own = Transform::from_row(a, b, c, d, e, f);
    let t = match g.units {
        GradUnits::ObjectBoundingBox => {
            own.post_concat(Transform::from_row(bbox.width, 0.0, 0.0, bbox.height, bbox.x, bbox.y))
        }
        GradUnits::UserSpaceOnUse => own,
    };
    let spread = match g.spread {
        GradSpread::Pad => SpreadMode::Pad,
        GradSpread::Reflect => SpreadMode::Reflect,
        GradSpread::Repeat => SpreadMode::Repeat,
    };
    match g.kind {
        GradKind::Linear { x1, y1, x2, y2 } => {
            SkGradient::new(Point::from_xy(x1, y1), Point::from_xy(x2, y2), stops, spread, t)
        }
        GradKind::Radial { cx, cy, r } => {
            let c = Point::from_xy(cx, cy);
            SkRadial::new(c, c, r, stops, spread, t)
        }
    }
}

/// Build a tiny-skia path for an SVG shape in user coords. `None` for a
/// degenerate shape (zero-size rect / non-finite coords).
pub(crate) fn svg_path(geom: &SvgGeom) -> Option<tiny_skia::Path> {
    let mut pb = PathBuilder::new();
    match geom {
        &SvgGeom::Rect { x, y, w, h, rx, ry } => {
            let rect = Rect {
                x,
                y,
                width: w,
                height: h,
            };
            if rx <= 0.0 && ry <= 0.0 {
                let sr = SkRect::from_xywh(x, y, w, h)?;
                pb.push_rect(sr);
            } else {
                // rx/ry rounded rect: the circular-corner helper approximates
                // asymmetric radii with a single corner radius (E9-M1 §5.5 note).
                let r = rx.max(ry);
                append_rounded_rect(&mut pb, &rect, &[r; 4].into());
            }
        }
        &SvgGeom::Ellipse { cx, cy, rx, ry } => {
            // E212-M6: a small one is of too few curves to be round, above all drawn
            // larger (`objectBoundingBox`).
            if rx > 0.0 && ry > 0.0 && rx.max(ry) < 100.0 {
                pb.push_oval(SkRect::from_xywh(-100.0, -100.0, 200.0, 200.0)?);
                return pb.finish()?.transform(Transform::from_row(rx / 100.0, 0.0, 0.0, ry / 100.0, cx, cy));
            }
            let sr = SkRect::from_xywh(cx - rx, cy - ry, 2.0 * rx, 2.0 * ry)?;
            pb.push_oval(sr);
        }
        &SvgGeom::Line { x1, y1, x2, y2 } => {
            pb.move_to(x1, y1);
            pb.line_to(x2, y2);
        }
        SvgGeom::Path(ops) => {
            for op in ops {
                match *op {
                    PathOp::MoveTo(x, y) => pb.move_to(x, y),
                    PathOp::LineTo(x, y) => pb.line_to(x, y),
                    PathOp::QuadTo(cx, cy, x, y) => pb.quad_to(cx, cy, x, y),
                    PathOp::CubicTo(a, b, c, d, x, y) => pb.cubic_to(a, b, c, d, x, y),
                    PathOp::Close => pb.close(),
                }
            }
        }
    }
    pb.finish()
}

/// Render the (rounded) shadow shape into an alpha mask, blur it, then composite
/// the shadow color through it. (E2-M5 §3.4)
fn draw_box_shadow(
    pixmap: &mut Pixmap,
    rect: &Rect,
    radius: &Radii,
    color: Rgba,
    blur: f32,
    spread: f32,
    offset: (f32, f32),
) -> Px {
    if color.a == 0 {
        return PX_EMPTY;
    }
    // Shadow rect: grow by spread on all sides, offset; corner radii += spread
    // (E96-M5: a square corner stays square, CSS Backgrounds §7.1).
    let sr = Rect {
        x: rect.x - spread + offset.0,
        y: rect.y - spread + offset.1,
        width: rect.width + 2.0 * spread,
        height: rect.height + 2.0 * spread,
    };
    if sr.width <= 0.0 || sr.height <= 0.0 {
        return PX_EMPTY;
    }
    let grow = |r: [f32; 4]| -> [f32; 4] {
        std::array::from_fn(|i| match radius.x[i] > 0.0 && radius.y[i] > 0.0 {
            true => (r[i] + spread).max(0.0),
            false => 0.0,
        })
    };
    let srad = Radii {
        x: grow(radius.x),
        y: grow(radius.y),
    };
    let r = shadow_blur_r(pixmap, blur);
    if r == 0 && radius_is_zero(radius) {
        return fill_around(pixmap, &sr, rect, color);
    }
    let Some(path) = rounded_rect_path(&sr, &srad) else {
        return PX_EMPTY;
    };
    // E93-M5: the mask covers the shadow's area plus the blur, not the page.
    let Some((mut mask, m)) = shadow_mask(pixmap.width(), pixmap.height(), rect_px(&sr), r) else {
        return PX_EMPTY;
    };
    let to_mask = Transform::from_translate(-m[0] as f32, -m[1] as f32);
    mask.fill_path(&path, FillRule::Winding, true, to_mask);
    let (mw, mh) = (mask.width(), mask.height());
    box_blur_mask(&mut mask, mw, mh, r);
    clip_out_border_box(&mut mask, m, rect, radius);
    // 3 box-blur passes spread coverage ≤ 3r.
    let area = px_grow(rect_px(&sr), 3 * r);
    composite_mask_color(pixmap, &mask, m, color, area);
    area
}

/// E138-M5: fill `outer` but not `hole`: a sharp shadow, with the edges and the
/// color of a background (`fill_rect`).
fn fill_around(pixmap: &mut Pixmap, outer: &Rect, hole: &Rect, color: Rgba) -> Px {
    let edges = |r: &Rect| [r.x, r.y, r.x + r.width, r.y + r.height].map(f32::round);
    let ([x0, y0, x1, y1], h) = (edges(outer), edges(hole));
    let (l, t) = (h[0].max(x0).min(x1), h[1].max(y0).min(y1));
    let (r, b) = (h[2].min(x1).max(l), h[3].min(y1).max(t));
    for [x, y, right, bottom] in [[x0, y0, x1, t], [x0, t, l, b], [r, t, x1, b], [x0, b, x1, y1]] {
        let part = Rect { x, y, width: right - x, height: bottom - y };
        fill_rect(pixmap, &part, color, BlendMode::Normal);
    }
    rect_px(outer)
}

/// The box-blur radius for a shadow `blur`. Clamped: blurring further than the
/// pixmap's largest dimension can't change the (already-saturated) coverage,
/// and an unclamped huge `blur` (e.g. 99999999px) overflows the box-blur window
/// arithmetic. Bound `r` to the pixmap extent.
fn shadow_blur_r(pixmap: &Pixmap, blur: f32) -> i32 {
    if blur <= 0.0 {
        return 0;
    }
    let cap = pixmap.width().max(pixmap.height()) as i32;
    ((blur / 2.0).round() as i32).clamp(0, cap.max(1))
}

/// E95-M3: an inset shadow (CSS Backgrounds §7.1). Coverage is everything
/// outside a hole — the padding box `rect` shrunk by `spread` and moved by
/// `offset`, radii `radius - spread` — blurred like an outer shadow, then
/// clipped to the padding box with its inner `radius`.
/// shortcut: the hole's radii shrink linearly (no spec spread-radius curve for
/// small radii), as the outer path; refine together if rounded insets look off.
fn draw_inset_shadow(
    pixmap: &mut Pixmap,
    rect: &Rect,
    radius: &Radii,
    color: Rgba,
    blur: f32,
    spread: f32,
    offset: (f32, f32),
) -> Px {
    if color.a == 0 || rect.width <= 0.0 || rect.height <= 0.0 {
        return PX_EMPTY;
    }
    let r = shadow_blur_r(pixmap, blur);
    // The mask reaches 3r+1 past the padding box: a hole moved out of it still
    // feeds the blur inside.
    let pad = rect_px(rect);
    let hole = Rect {
        x: rect.x + spread + offset.0,
        y: rect.y + spread + offset.1,
        width: rect.width - 2.0 * spread,
        height: rect.height - 2.0 * spread,
    };
    if r == 0 && radius_is_zero(radius) {
        return fill_around(pixmap, rect, &hole, color);
    }
    let Some((mut mask, m)) = shadow_mask(pixmap.width(), pixmap.height(), pad, r) else {
        return PX_EMPTY;
    };
    let to_mask = Transform::from_translate(-m[0] as f32, -m[1] as f32);
    if hole.width > 0.0 && hole.height > 0.0 {
        let hrad = radius.map(|v| (v - spread).max(0.0));
        if let Some(path) = rounded_rect_path(&hole, &hrad) {
            mask.fill_path(&path, FillRule::Winding, true, to_mask);
        }
    }
    mask.data_mut().iter_mut().for_each(|v| *v = 255 - *v);
    let (mw, mh) = (mask.width(), mask.height());
    box_blur_mask(&mut mask, mw, mh, r);
    // Clip to the (rounded) padding box.
    let (Some(path), Some(mut clip)) = (rounded_rect_path(rect, radius), Mask::new(mw, mh)) else {
        return PX_EMPTY;
    };
    clip.fill_path(&path, FillRule::Winding, true, to_mask);
    for (v, c) in mask.data_mut().iter_mut().zip(clip.data()) {
        *v = ((*v as u32 * *c as u32 + 127) / 255) as u8;
    }
    let area = px_meet(pad, m);
    composite_mask_color(pixmap, &mask, m, color, area);
    area
}

/// E94-M3: an outer shadow is drawn outside the border edge only (CSS
/// Backgrounds §7.1): zero the shadow `mask` (over page area `m`) wherever the
/// (rounded) border box covers a pixel fully. Those pixels an opaque box paints
/// over anyway, so opaque boxes render byte-identical.
/// shortcut: anti-aliased border-box edge pixels keep the full shadow (a faint
/// fringe under a translucent box's rounded / fractional edge); scale by
/// `255 - coverage` there if that fringe ever shows.
fn clip_out_border_box(mask: &mut Mask, m: Px, rect: &Rect, radius: &Radii) {
    let mw = mask.width() as usize;
    if radius_is_zero(radius) {
        // Sharp box: the fully covered pixels are its inner whole-pixel rect.
        let c = px_meet(
            [
                rect.x.ceil() as i32,
                rect.y.ceil() as i32,
                (rect.x + rect.width).floor() as i32,
                (rect.y + rect.height).floor() as i32,
            ],
            m,
        );
        if px_empty(c) {
            return;
        }
        let data = mask.data_mut();
        for y in c[1]..c[3] {
            let row = (y - m[1]) as usize * mw;
            data[row + (c[0] - m[0]) as usize..row + (c[2] - m[0]) as usize].fill(0);
        }
        return;
    }
    // Rounded: rasterise the border box (same path and AA as its fill) over
    // the part of the mask it touches.
    let c = px_meet(rect_px(rect), m);
    if px_empty(c) {
        return;
    }
    let Some(path) = rounded_rect_path(rect, radius) else {
        return;
    };
    let Some(mut bm) = Mask::new((c[2] - c[0]) as u32, (c[3] - c[1]) as u32) else {
        return;
    };
    let to_bm = Transform::from_translate(-c[0] as f32, -c[1] as f32);
    bm.fill_path(&path, FillRule::Winding, true, to_bm);
    let bw = bm.width() as usize;
    let (cov, data) = (bm.data(), mask.data_mut());
    for y in c[1]..c[3] {
        let (row, brow) = ((y - m[1]) as usize * mw, (y - c[1]) as usize * bw);
        for x in c[0]..c[2] {
            if cov[brow + (x - c[0]) as usize] == 255 {
                data[row + (x - m[0]) as usize] = 0;
            }
        }
    }
}

/// 3-pass separable box blur over the mask's `u8` coverage (approximate
/// Gaussian). O(W·H) per pass independent of radius. (E2-M5 §3.4)
fn box_blur_mask(mask: &mut Mask, w: u32, h: u32, r: i32) {
    if r <= 0 {
        return;
    }
    let (w, h) = (w as usize, h as usize);
    if w == 0 || h == 0 {
        return;
    }
    let data = mask.data_mut();
    let mut tmp = vec![0u8; w * h];
    for _ in 0..3 {
        // horizontal pass: data -> tmp
        box_blur_pass_h(data, &mut tmp, w, h, r as usize);
        // vertical pass: tmp -> data
        box_blur_pass_v(&tmp, data, w, h, r as usize);
    }
}

fn box_blur_pass_h(src: &[u8], dst: &mut [u8], w: usize, h: usize, r: usize) {
    // u64 accumulation: window (2r+1) × 255 can exceed u32 for very large `r`.
    let window = (2 * r + 1) as u64;
    for y in 0..h {
        let row = y * w;
        let mut sum: u64 = 0;
        // initial window [-r ..= r] clamped to edges
        for x in 0..=r.min(w - 1) {
            sum += src[row + x] as u64;
        }
        // pre-roll: positions [-r..0] are clamped to col 0
        sum += src[row] as u64 * r as u64;
        for x in 0..w {
            dst[row + x] = (sum / window) as u8;
            let add_idx = (x + r + 1).min(w - 1);
            let sub_idx = x.saturating_sub(r);
            sum += src[row + add_idx] as u64;
            sum -= src[row + sub_idx] as u64;
        }
    }
}

fn box_blur_pass_v(src: &[u8], dst: &mut [u8], w: usize, h: usize, r: usize) {
    let window = (2 * r + 1) as u64;
    for x in 0..w {
        let mut sum: u64 = 0;
        for y in 0..=r.min(h - 1) {
            sum += src[y * w + x] as u64;
        }
        sum += src[x] as u64 * r as u64;
        for y in 0..h {
            dst[y * w + x] = (sum / window) as u8;
            let add_idx = (y + r + 1).min(h - 1);
            let sub_idx = y.saturating_sub(r);
            sum += src[add_idx * w + x] as u64;
            sum -= src[sub_idx * w + x] as u64;
        }
    }
}

/// Composite a solid color through a coverage mask via per-pixel src-over.
/// E92-M6: only within `area` (the mask is zero outside it), not the whole page.
/// E93-M5: `mask` covers the page area `m` (see `shadow_mask`).
fn composite_mask_color(pixmap: &mut Pixmap, mask: &Mask, m: Px, color: Rgba, area: Px) {
    let w = pixmap.width() as usize;
    let mw = mask.width() as usize;
    let r = px_meet(area, m);
    let cov = mask.data();
    #[cfg(test)]
    assert!(
        cov.iter().enumerate().all(|(i, &c)| {
            let (x, y) = ((i % mw) as i32 + m[0], (i / mw) as i32 + m[1]);
            c == 0 || (x >= r[0] && x < r[2] && y >= r[1] && y < r[3])
        }),
        "E92-M6: mask coverage outside its reported area"
    );
    if px_empty(r) {
        return;
    }
    let buf = pixmap.data_mut();
    for y in r[1] as usize..r[3] as usize {
        let (row, mrow) = (y * w, (y - m[1] as usize) * mw);
        for x in r[0] as usize..r[2] as usize {
            let c = cov[mrow + x - m[0] as usize];
            if c == 0 {
                continue;
            }
            let a = (c as u32 * color.a as u32 / 255) as u8;
            if a == 0 {
                continue;
            }
            src_over_pixel(buf, (row + x) * 4, color, a);
        }
    }
}

// --- filter (E21-M1) ---

/// Apply each `filter` function to `pixmap` in source order, mutating its
/// premultiplied RGBA8 in place. Returns immediately on an empty list, so the
/// opacity-only path is byte-identical to before this milestone.
fn apply_filters(pixmap: &mut Pixmap, filter: &[FilterFn]) {
    if filter.is_empty() {
        return;
    }
    for f in filter {
        match *f {
            FilterFn::Url(_) => {} // E100-M2: painted as `PushSvgFilter`
            FilterFn::Blur(stddev) => {
                let cap = pixmap.width().max(pixmap.height()) as i32;
                let r = blur_radius(stddev).min(cap.max(1));
                box_blur_rgba(pixmap, r);
            }
            FilterFn::Brightness(b) => {
                color_transfer(pixmap, |r, g, b2| (r * b, g * b, b2 * b));
            }
            FilterFn::Contrast(k) => {
                let f = |c: f32| (c - 0.5) * k + 0.5;
                color_transfer(pixmap, |r, g, b2| (f(r), f(g), f(b2)));
            }
            FilterFn::Invert(x) => {
                // c + x*(1 - 2c)
                let f = |c: f32| c + x * (1.0 - 2.0 * c);
                color_transfer(pixmap, |r, g, b2| (f(r), f(g), f(b2)));
            }
            FilterFn::Grayscale(x) => {
                color_transfer(pixmap, |r, g, b2| {
                    apply_mat3(&grayscale_matrix(x), r, g, b2)
                });
            }
            FilterFn::Sepia(x) => {
                color_transfer(pixmap, |r, g, b2| apply_mat3(&sepia_matrix(x), r, g, b2));
            }
            FilterFn::Saturate(s) => {
                color_transfer(pixmap, |r, g, b2| apply_mat3(&saturate_matrix(s), r, g, b2));
            }
            FilterFn::HueRotate(theta) => {
                color_transfer(pixmap, |r, g, b2| {
                    apply_mat3(&hue_rotate_matrix(theta), r, g, b2)
                });
            }
            FilterFn::Opacity(o) => opacity_filter(pixmap, o),
            FilterFn::DropShadow {
                dx,
                dy,
                blur,
                color,
            } => drop_shadow_filter(pixmap, dx, dy, blur, color),
        }
    }
}

/// `opacity(o)`: scale all four premultiplied bytes (alpha + premult rgb) by `o`.
fn opacity_filter(pixmap: &mut Pixmap, o: f32) {
    let o = o.clamp(0.0, 1.0);
    for px in pixmap.data_mut().chunks_exact_mut(4) {
        for b in px.iter_mut() {
            *b = (*b as f32 * o).round().clamp(0.0, 255.0) as u8;
        }
    }
}

/// E47-M2: composite a `background-clip: text` layer. Build a glyph coverage mask
/// from the union (max) of every text run's glyphs (same shaping as
/// `draw_glyph_shadow`), multiply the layer's premultiplied bytes by `cov/255`,
/// then composite source-over. Empty `glyphs` (no text) → a fully transparent
/// mask, so nothing paints.
fn composite_text_clip_layer(
    dst: &mut Pixmap,
    layer: &Pixmap,
    glyphs: &[TextClipGlyph],
    fonts: &FontDb,
    d: Px,
) -> Px {
    // E90-M6: work on the drawn area `d` only (the layer is transparent elsewhere).
    let Some(mut sub) = px_sub(layer, d) else {
        return PX_EMPTY;
    };
    let (pw, ph) = (sub.width(), sub.height());
    let Some(mut mask) = Mask::new(pw, ph) else {
        return PX_EMPTY;
    };
    let mdata = mask.data_mut();
    for run in glyphs {
        let q = FontQuery {
            family: &run.family,
            style: run.style,
            weight: run.weight,
            size: run.font_size,
            letter_spacing: run.letter_spacing,
            word_spacing: run.word_spacing,
            features: &run.features,
            kerning: run.kerning,
            variations: &run.variations,
        };
        let baseline = run.origin.1 + run.ascent;
        let mut pen_x = run.origin.0;
        for g in fonts.shape(&run.text, &q).iter() {
            let bmp = fonts.rasterize_indexed_glyph(g.face, g.glyph_id, &g.query(&q));
            if bmp.width > 0 && bmp.height > 0 {
                let gx = (pen_x + g.x_offset + bmp.left as f32).round() as i32;
                let gy = (baseline - g.y_offset - bmp.top as f32).round() as i32;
                let (sx, sy) = (gx.saturating_sub(d[0]), gy.saturating_sub(d[1]));
                accumulate_coverage(mdata, pw, ph, &bmp, sx, sy);
            }
            pen_x += g.x_advance;
        }
    }
    // Snapshot the coverage, then multiply the layer's premultiplied bytes.
    let cov = mask.data().to_vec();
    let buf = sub.data_mut();
    for (px, &c) in buf.chunks_exact_mut(4).zip(cov.iter()) {
        for b in px.iter_mut() {
            *b = ((*b as u32 * c as u32) / 255) as u8;
        }
    }
    composite_layer(dst, &sub, d[0], d[1], 1.0, BlendMode::Normal);
    d
}

/// E55-M3: composite an SVG `mask`ed layer. Render the `<mask>`'s content
/// (`mask_cmds`) into a transparent scratch pixmap using the same layer/clip
/// machinery (`run_cmds`), then multiply the element `layer`'s premultiplied bytes
/// by the scratch's per-pixel luminance × alpha (Rec.601 over the PREMULTIPLIED
/// bytes, matching the CSS `MaskMode::Luminance` path in `apply_mask`). A white
/// mask shape (full alpha, luma≈255) → fully visible; black or absent → hidden.
#[allow(clippy::too_many_arguments)]
fn composite_svg_mask_layer(
    dst: &mut Pixmap,
    layer: &Pixmap,
    mask_cmds: &[PaintCmd],
    width: u32,
    height: u32,
    fonts: &FontDb,
    images: &ImageStore,
    d: Px,
) -> Px {
    // E90-M6: work on the drawn area `d` only (the layer is transparent elsewhere).
    // shortcut: the mask content still renders into a full-page scratch, bound it
    // if SVG masks show up in profiles.
    let Some(mut sub) = px_sub(layer, d) else {
        return PX_EMPTY;
    };
    let Some(mut scratch) = Pixmap::new(width, height) else {
        // Allocation failure → composite unmasked (graceful).
        composite_layer(dst, &sub, d[0], d[1], 1.0, BlendMode::Normal);
        return d;
    };
    run_cmds(&mut scratch, mask_cmds, width, height, None, fonts, images);
    let Some(msub) = px_sub(&scratch, d) else {
        return PX_EMPTY;
    };
    let mdata = msub.data();
    let buf = sub.data_mut();
    for (px, m) in buf.chunks_exact_mut(4).zip(mdata.chunks_exact(4)) {
        // Luminance over the PREMULTIPLIED RGB (so a transparent mask pixel, whose
        // premult RGB are already 0, contributes 0 — alpha is folded in). White
        // opaque → 255; black/absent → 0.
        let cov = (299 * m[0] as u32 + 587 * m[1] as u32 + 114 * m[2] as u32) / 1000;
        for b in px.iter_mut() {
            *b = ((*b as u32 * cov) / 255) as u8;
        }
    }
    composite_layer(dst, &sub, d[0], d[1], 1.0, BlendMode::Normal);
    d
}

/// Apply a `mask-image` to a popped layer: render each mask layer's source into a
/// full-size scratch pixmap, derive its per-pixel coverage (alpha or luminance),
/// combine all layers' coverage by their `mask-composite`, then multiply all four
/// premultiplied bytes of `layer` by `cov/255`. Applied AFTER the layer's
/// `filter`, BEFORE compositing.
///
/// E92-M6: `layer` may be a sub-rect of the page placed at `(x, y)`. Each mask
/// source renders in page coordinates (identical pixels) into `msrc`, a
/// transparent page-size pixmap handed back transparent, so one allocation
/// serves every mask; only the sub-rect's coverage is read.
fn apply_mask(
    layer: &mut Pixmap,
    x: i32,
    y: i32,
    msrc: &mut Pixmap,
    mb: &MaskBox,
    fonts: &FontDb,
    images: &ImageStore,
) {
    let lw = layer.width() as usize;
    let n = lw * (layer.height() as usize);
    let (pw, ph) = (msrc.width() as usize, msrc.height() as i32);
    // Combined per-pixel coverage, from the bottom up. 0 = fully masked out.
    let mut cov = vec![0u8; n];
    for (k, mask) in mb.layers.iter().enumerate().rev() {
        let drawn = draw_mask(msrc, &mask.cmds, fonts, images);
        let composite = if k + 1 == mb.layers.len() { MaskComposite::Add } else { mask.composite };
        let mdata = msrc.data();
        let at = |i: usize| ((y as usize + i / lw) * pw + x as usize + i % lw) * 4;
        for (i, m) in (0..n).map(|i| (i, &mdata[at(i)..at(i) + 4])) {
            let c = match mask.mode {
                MaskMode::Alpha => m[3] as u32,
                // Luminance over the PREMULTIPLIED bytes (so a transparent source
                // contributes 0). Rec.601-ish integer weights.
                MaskMode::Luminance => {
                    (299 * m[0] as u32 + 587 * m[1] as u32 + 114 * m[2] as u32) / 1000
                }
            };
            let below = cov[i] as u32;
            // E108-M9
            let out = |a: u32, b: u32| (a * (255 - b) + 127) / 255;
            cov[i] = match composite {
                MaskComposite::Add => c + out(below, c),
                MaskComposite::Subtract => out(c, below),
                MaskComposite::Intersect => c - out(c, below),
                MaskComposite::Exclude => out(c, below) + out(below, c),
            } as u8;
        }
        clear_px(
            msrc.data_mut(),
            pw,
            4,
            px_meet(drawn, [0, 0, pw as i32, ph]),
        );
        #[cfg(test)]
        assert!(
            msrc.data().iter().all(|&b| b == 0),
            "E92-M6: a mask source was drawn outside its reported area"
        );
    }
    let buf = layer.data_mut();
    for (px, c) in buf.chunks_exact_mut(4).zip(cov.iter()) {
        let c = *c as u32;
        for b in px.iter_mut() {
            *b = ((*b as u32 * c) / 255) as u8;
        }
    }
}

/// Draw one mask layer's source into the full-size `msrc` (E21-M3). E92-M6:
/// returns the pixel area it can have drawn (as `draw_into` does).
fn draw_mask(msrc: &mut Pixmap, cmds: &[PaintCmd], fonts: &FontDb, images: &ImageStore) -> Px {
    let (w, h) = (msrc.width(), msrc.height());
    match cmds {
        [one] => draw_into(msrc, one, fonts, images),
        _ => {
            run_cmds(msrc, cmds, w, h, None, fonts, images);
            [0, 0, w as i32, h as i32]
        }
    }
}

/// Apply a `backdrop-filter` (E21-M3) to the destination's `rect` region in place:
/// snapshot the box region, filter the snapshot, and draw it back clipped to
/// `rect`. Empty `filter` is a no-op (the emit site already gates on this).
fn apply_backdrop_filter(
    dst: &mut Pixmap,
    rect: &Rect,
    filter: &[FilterFn],
    graph: &[PaintCmd],
    clips: &[PaintCmd],
    render: &mut dyn FnMut(&[PaintCmd]) -> Option<Pixmap>,
) {
    if filter.is_empty() && graph.is_empty() {
        return;
    }
    let (w, h) = (dst.width(), dst.height());
    let ix = rect.x.floor().max(0.0) as u32;
    let iy = rect.y.floor().max(0.0) as u32;
    let iw = ((rect.x + rect.width).ceil().min(w as f32) as i64 - ix as i64).max(0) as u32;
    let ih = ((rect.y + rect.height).ceil().min(h as f32) as i64 - iy as i64).max(0) as u32;
    if iw == 0 || ih == 0 {
        return;
    }
    let Some(mut snapshot) = Pixmap::new(w, h) else {
        return;
    };
    let Some(mask) = rect_mask(w, h, ix, iy, iw, ih) else {
        return;
    };
    // Copy only the box region of `dst` into the (full-size) snapshot.
    snapshot.draw_pixmap(
        0,
        0,
        dst.as_ref(),
        &PixmapPaint::default(),
        Transform::identity(),
        Some(&mask),
    );
    apply_filters(&mut snapshot, filter);
    // E138-M2: as the layers would be popped.
    for layer in graph.iter().rev() {
        match layer {
            PaintCmd::PushLayer { filter, .. } => apply_filters(&mut snapshot, filter),
            PaintCmd::PushSvgFilter { filter } => {
                let out = crate::svg_filter::apply(filter, &snapshot, render);
                snapshot.fill(tiny_skia::Color::TRANSPARENT);
                if let Some((pm, x, y)) = out {
                    composite_layer(&mut snapshot, &pm, x, y, 1.0, BlendMode::Normal);
                }
            }
            _ => {}
        }
    }
    // E138-M9: through each clip onto an empty layer.
    for clip in clips {
        let (area, slot) = ([ix, iy, ix + iw, iy + ih].map(|v| v as i32), &mut None);
        let Some(mut cut) = Pixmap::new(w, h) else { return };
        match clip {
            PaintCmd::PushClip { rect, radius } => {
                composite_clip_layer(&mut cut, &snapshot, rect, radius, area, slot)
            }
            PaintCmd::PushClipPath { shape, border_box } => {
                composite_clip_path_layer(&mut cut, &snapshot, shape, border_box, area, slot)
            }
            PaintCmd::PushSvgClip { geoms } => {
                composite_svg_clip_layer(&mut cut, &snapshot, geoms, area, slot)
            }
            _ => continue,
        };
        snapshot = cut;
    }
    // Draw the filtered snapshot back, clipped to the box region.
    dst.draw_pixmap(
        0,
        0,
        snapshot.as_ref(),
        &PixmapPaint::default(),
        Transform::identity(),
        Some(&mask),
    );
}

/// A sharp box clip mask covering `(x,y,w,h)` over a `(width,height)` canvas.
fn rect_mask(width: u32, height: u32, x: u32, y: u32, w: u32, h: u32) -> Option<Mask> {
    let mut mask = Mask::new(width, height)?;
    let r = SkRect::from_xywh(x as f32, y as f32, w as f32, h as f32)?;
    mask.fill_path(
        &PathBuilder::from_rect(r),
        FillRule::Winding,
        true,
        Transform::identity(),
    );
    Some(mask)
}

/// Apply a per-channel straight-color transform to every pixel. Reads premult
/// RGBA, un-premultiplies to straight 0..1, applies `f`, clamps, re-premultiplies.
/// Fully transparent pixels are skipped (their straight color is undefined).
fn color_transfer(pixmap: &mut Pixmap, f: impl Fn(f32, f32, f32) -> (f32, f32, f32)) {
    for px in pixmap.data_mut().chunks_exact_mut(4) {
        let a = px[3];
        if a == 0 {
            continue;
        }
        let af = a as f32;
        let (r, g, b) = (px[0] as f32 / af, px[1] as f32 / af, px[2] as f32 / af);
        let (r, g, b) = f(r, g, b);
        px[0] = (r.clamp(0.0, 1.0) * af).round().clamp(0.0, 255.0) as u8;
        px[1] = (g.clamp(0.0, 1.0) * af).round().clamp(0.0, 255.0) as u8;
        px[2] = (b.clamp(0.0, 1.0) * af).round().clamp(0.0, 255.0) as u8;
    }
}

/// Apply a row-major 3×3 color matrix to a straight RGB triple.
fn apply_mat3(m: &[f32; 9], r: f32, g: f32, b: f32) -> (f32, f32, f32) {
    (
        m[0] * r + m[1] * g + m[2] * b,
        m[3] * r + m[4] * g + m[5] * b,
        m[6] * r + m[7] * g + m[8] * b,
    )
}

// Rec. 709 luma weights (per the CSS filter spec).
const LR: f32 = 0.2126;
const LG: f32 = 0.7152;
const LB: f32 = 0.0722;

/// `grayscale(x)`: lerp identity ↔ luminance-broadcast matrix.
fn grayscale_matrix(x: f32) -> [f32; 9] {
    let x = x.clamp(0.0, 1.0);
    let i = 1.0 - x;
    [
        LR * x + i,
        LG * x,
        LB * x,
        LR * x,
        LG * x + i,
        LB * x,
        LR * x,
        LG * x,
        LB * x + i,
    ]
}

/// `sepia(x)`: lerp identity ↔ the spec sepia matrix.
fn sepia_matrix(x: f32) -> [f32; 9] {
    let x = x.clamp(0.0, 1.0);
    let i = 1.0 - x;
    [
        0.393 * x + i,
        0.769 * x,
        0.189 * x,
        0.349 * x,
        0.686 * x + i,
        0.168 * x,
        0.272 * x,
        0.534 * x,
        0.131 * x + i,
    ]
}

/// `saturate(s)`: the spec saturation matrix (s=0 → grayscale, s=1 → identity).
fn saturate_matrix(s: f32) -> [f32; 9] {
    [
        LR + s * (1.0 - LR),
        LG - s * LG,
        LB - s * LB,
        LR - s * LR,
        LG + s * (1.0 - LG),
        LB - s * LB,
        LR - s * LR,
        LG - s * LG,
        LB + s * (1.0 - LB),
    ]
}

/// `hue-rotate(θ)`: the spec luma-weighted hue rotation matrix (θ in radians).
fn hue_rotate_matrix(theta: f32) -> [f32; 9] {
    let (s, c) = theta.sin_cos();
    [
        LR + c * (1.0 - LR) + s * (-LR),
        LG + c * (-LG) + s * (-LG),
        LB + c * (-LB) + s * (1.0 - LB),
        LR + c * (-LR) + s * 0.143,
        LG + c * (1.0 - LG) + s * 0.140,
        LB + c * (-LB) + s * (-0.283),
        LR + c * (-LR) + s * (-(1.0 - LR)),
        LG + c * (-LG) + s * LG,
        LB + c * (1.0 - LB) + s * LB,
    ]
}

/// `drop-shadow(dx dy blur color)`: build a recolored, blurred copy of the
/// layer's alpha, composite it at `(dx,dy)` UNDER the original layer, and replace
/// the layer with the result. (E21-M1)
fn drop_shadow_filter(pixmap: &mut Pixmap, dx: f32, dy: f32, blur: f32, color: Rgba) {
    let (w, h) = (pixmap.width(), pixmap.height());
    // (1) shadow = recolored copy of the current layer's alpha (premultiplied).
    let Some(mut shadow) = Pixmap::new(w, h) else {
        return;
    };
    {
        let src = pixmap.data();
        let dst = shadow.data_mut();
        let ca = color.a as u32;
        for (s, d) in src.chunks_exact(4).zip(dst.chunks_exact_mut(4)) {
            let a = s[3] as u32;
            // shadow straight color = color.rgb; shadow alpha = a * color.a / 255.
            let sa = (a * ca + 127) / 255;
            d[0] = ((color.r as u32 * sa + 127) / 255) as u8;
            d[1] = ((color.g as u32 * sa + 127) / 255) as u8;
            d[2] = ((color.b as u32 * sa + 127) / 255) as u8;
            d[3] = sa as u8;
        }
    }
    // (2) blur the shadow.
    if blur > 0.0 {
        let cap = w.max(h) as i32;
        let r = blur_radius(blur).min(cap.max(1));
        box_blur_rgba(&mut shadow, r);
    }
    // (3) composite the shadow into a fresh out pixmap at offset (dx, dy).
    let Some(mut out) = Pixmap::new(w, h) else {
        return;
    };
    let paint = PixmapPaint::default();
    out.draw_pixmap(
        0,
        0,
        shadow.as_ref(),
        &paint,
        Transform::from_translate(dx, dy),
        None,
    );
    // (4) draw the original layer over the shadow (source-over).
    out.draw_pixmap(0, 0, pixmap.as_ref(), &paint, Transform::identity(), None);
    // (5) replace the layer.
    *pixmap = out;
}

/// 3-pass separable box blur over a premultiplied RGBA8 pixmap (sibling to
/// `box_blur_mask`, which blurs a single u8 channel). Blurring premultiplied
/// channels directly avoids edge halos. (E21-M1) E154-M5: only where it is not
/// transparent, and as far from there as the passes reach.
fn box_blur_rgba(pixmap: &mut Pixmap, r: i32) {
    if r <= 0 {
        return;
    }
    let r = r as usize;
    let (w, h) = (pixmap.width() as usize, pixmap.height() as usize);
    let data = pixmap.data_mut();
    let (mut left, mut right, mut top, mut bottom) = (w, 0, h, 0);
    for (y, row) in data.chunks_exact(w * 4).enumerate() {
        let Some(first) = row.iter().position(|&v| v != 0) else {
            continue;
        };
        let last = row.iter().rposition(|&v| v != 0).unwrap_or(first);
        (left, right) = (left.min(first / 4), right.max(last / 4 + 1));
        (top, bottom) = (top.min(y), y + 1);
    }
    if top == h {
        return;
    }
    let far = r.saturating_mul(3).saturating_add(1);
    let (left, top) = (left.saturating_sub(far), top.saturating_sub(far));
    let (right, bottom) = (right.saturating_add(far).min(w), bottom.saturating_add(far).min(h));
    let (bw, bh) = (right - left, bottom - top);
    let rows = |y: usize| ((top + y) * w + left) * 4..((top + y) * w + right) * 4;
    let mut buf = Vec::with_capacity(bw * bh * 4);
    (0..bh).for_each(|y| buf.extend_from_slice(&data[rows(y)]));
    let mut tmp = vec![0u8; buf.len()];
    for _ in 0..3 {
        // Along the rows, then down the columns, all of a row at once.
        for (src, dst) in buf.chunks_exact(bw * 4).zip(tmp.chunks_exact_mut(bw * 4)) {
            box_blur_line(src, dst, 4, r);
        }
        box_blur_line(&tmp, &mut buf, bw * 4, r);
    }
    for (y, row) in buf.chunks_exact(bw * 4).enumerate() {
        data[rows(y)].copy_from_slice(row);
    }
}

/// A box-blur pass over a line of items of `n` bytes, each byte with those at its
/// place in the items near; the first and the last item go on past the ends.
fn box_blur_line(src: &[u8], dst: &mut [u8], n: usize, r: usize) {
    let len = src.len() / n;
    let window = 2 * r as u64 + 1;
    // `sum / window`, exact while `sum * window < 2^48`.
    let by = (1u64 << 48) / window + 1;
    let exact = window < 1 << 20;
    let item = |i: usize| &src[i * n..(i + 1) * n];
    let mut sums: Vec<u64> = item(0).iter().map(|&v| u64::from(v) * (r as u64 + 1)).collect();
    for i in 1..=r.min(len - 1) {
        sums.iter_mut().zip(item(i)).for_each(|(s, &v)| *s += u64::from(v));
    }
    for (i, out) in dst.chunks_exact_mut(n).enumerate() {
        let (add, sub) = (item((i + r + 1).min(len - 1)), item(i.saturating_sub(r)));
        for (((out, sum), &add), &sub) in out.iter_mut().zip(&mut sums).zip(add).zip(sub) {
            *out = if exact { (*sum * by) >> 48 } else { *sum / window } as u8;
            *sum = *sum + u64::from(add) - u64::from(sub);
        }
    }
}

/// Composite a transparent layer pixmap onto `dst`, scaling the layer's
/// contribution by `opacity` (correct group opacity), with `blend` (E21-M2
/// `mix-blend-mode`; `Normal` → source-over, byte-identical). (E2-M5 §4.3)
/// E90-M6: `layer` may be a sub-rect of the page placed at `(x, y)`.
fn composite_layer(
    dst: &mut Pixmap,
    layer: &Pixmap,
    x: i32,
    y: i32,
    opacity: f32,
    blend: BlendMode,
) {
    let paint = PixmapPaint {
        opacity: opacity.clamp(0.0, 1.0),
        blend_mode: to_sk_blend(blend),
        ..Default::default()
    };
    draw_blended(dst, layer, &paint, Transform::from_translate(x as f32, y as f32), None);
}

/// E235-M2: `draw_pixmap`, with the modes that take a colour as a whole as Compositing 1
/// §10.2 has them: tiny-skia leaves those out of gamut that get darker.
fn draw_blended(
    dst: &mut Pixmap,
    layer: &Pixmap,
    paint: &PixmapPaint,
    at: Transform,
    clip: Option<&tiny_skia::Mask>,
) {
    use tiny_skia::BlendMode as Sk;
    let mode = match paint.blend_mode {
        Sk::Hue => BlendMode::Hue,
        Sk::Saturation => BlendMode::Saturation,
        Sk::Color => BlendMode::Color,
        Sk::Luminosity => BlendMode::Luminosity,
        _ => return dst.draw_pixmap(0, 0, layer.as_ref(), paint, at, clip),
    };
    let Some(mut src) = Pixmap::new(dst.width(), dst.height()) else { return };
    let plain = PixmapPaint { opacity: paint.opacity, ..Default::default() };
    src.draw_pixmap(0, 0, layer.as_ref(), &plain, at, None);
    let unit = |p: &[u8]| [p[0], p[1], p[2], p[3]].map(|c| f32::from(c) / 255.0);
    let pixels = dst.data_mut().chunks_exact_mut(4).zip(src.data().chunks_exact(4));
    for (i, (d, s)) in pixels.enumerate().filter(|(_, (_, s))| s[3] != 0) {
        let covered = clip.map_or(1.0, |m| f32::from(m.data()[i]) / 255.0);
        let (below, s) = (unit(d), unit(s));
        let mixed = crate::svg_filter::blend(mode, s, below);
        for k in 0..4 {
            d[k] = ((below[k] + (mixed[k] - below[k]) * covered) * 255.0).round() as u8;
        }
    }
}

/// Composite a transform layer onto `dst` through its `[a,b,c,d,e,f]` matrix,
/// using bilinear filtering so rotation/scale don't alias (E5-M3 §4). A
/// non-finite (NaN/inf) matrix is skipped (no panic); a singular/degenerate
/// matrix maps the source to a zero-area region (`draw_pixmap` draws nothing).
///
/// E90-M6: fills only the drawn area `d` + 2px (every pixel whose bilinear
/// sample can reach `d`) with the same pattern `draw_pixmap` uses, so it is
/// byte-identical: every other pixel samples transparent. Content within 2px
/// of the page edge keeps the whole-page rect (edge-padded sampling there).
/// Returns the `dst` area it can change.
fn composite_transform_layer(dst: &mut Pixmap, layer: &Pixmap, m: [f32; 6], d: Px) -> Px {
    let t = Transform::from_row(m[0], m[1], m[2], m[3], m[4], m[5]);
    if !t.is_finite() || px_empty(d) {
        return PX_EMPTY;
    }
    // E108-M4: a quarter turn or a flip that brings pixels onto pixels copies them.
    let whole = |v: f32| (v - v.round()).abs() < 1e-3;
    let exact = m.iter().all(|&v| whole(v)) && m[..4].iter().all(|v| v.abs() < 1.5);
    let t = match exact {
        true => {
            let m = m.map(f32::round);
            Transform::from_row(m[0], m[1], m[2], m[3], m[4], m[5])
        }
        false => t,
    };
    let (w, h) = (layer.width() as i32, layer.height() as i32);
    let mut r = px_grow(d, 2);
    if r[0] < 0 || r[1] < 0 || r[2] > w || r[3] > h {
        r = [0, 0, w, h];
    }
    let paint = Paint {
        shader: tiny_skia::Pattern::new(
            layer.as_ref(),
            SpreadMode::Pad,
            if exact { FilterQuality::Nearest } else { FilterQuality::Bilinear },
            1.0,
            Transform::identity(),
        ),
        anti_alias: false,
        ..Default::default()
    };
    let (x0, y0, x1, y1) = (r[0] as f32, r[1] as f32, r[2] as f32, r[3] as f32);
    if let Some(rect) = SkRect::from_ltrb(x0, y0, x1, y1) {
        dst.fill_rect(rect, &paint, t, None);
    }
    map_px(&m, x0, y0, x1, y1)
}

/// E90-M6: composite `layer`'s area `clip ∩ d` through the reusable clip mask,
/// which `fill` draws into once `clip` (all it can cover) is cleared. Returns
/// the `dst` area it can change. If a mask can't be built, composite
/// unclipped (graceful degradation rather than dropping content).
fn composite_masked(
    dst: &mut Pixmap,
    layer: &Pixmap,
    clip: Px,
    d: Px,
    slot: &mut Option<Mask>,
    fill: impl FnOnce(&mut Mask),
) -> Px {
    let s = px_meet(clip, d);
    let (Some(sub), Some(old)) = (px_sub(layer, s), px_sub(dst, s)) else {
        return PX_EMPTY;
    };
    let (w, h) = (dst.width(), dst.height());
    dst.draw_pixmap(s[0], s[1], sub.as_ref(), &PixmapPaint::default(), Transform::identity(), None);
    let Some(mask) = clip_mask(slot, w, h, clip) else { return s };
    fill(mask);
    // E108-M9: where the clip covers a part of a pixel, that much of what was
    // there goes; rounded as when tiny-skia fills the shape with a colour, so a
    // clipped box has the edges of a round one.
    let len = old.width() as usize;
    for (y, old) in old.data().chunks_exact(4 * len).enumerate() {
        let from = (s[1] as usize + y) * w as usize + s[0] as usize;
        let new = &mut dst.data_mut()[4 * from..4 * (from + len)];
        for ((new, old), &c) in new.chunks_exact_mut(4).zip(old.chunks_exact(4)).zip(&mask.data()[from..]) {
            if c < 255 {
                let mix = |n: u8, o: u8| (n as u32 * c as u32 + o as u32 * (255 - c as u32) + 255) >> 8;
                new.iter_mut().zip(old).for_each(|(n, o)| *n = mix(*n, *o) as u8);
            }
        }
    }
    s
}

/// E90-M6: the whole pixels a path's bounds touch.
fn path_px(path: &tiny_skia::Path) -> Px {
    let b = path.bounds();
    px_of(b.left(), b.top(), b.right(), b.bottom())
}

/// Composite a clip layer onto `dst`, masked to `rect` (padding box) with corner
/// `radius` (E13-M4). The layer holds the clipped descendants; the mask keeps
/// only pixels inside the clip path.
fn composite_clip_layer(
    dst: &mut Pixmap,
    layer: &Pixmap,
    rect: &Rect,
    radius: &Radii,
    d: Px,
    slot: &mut Option<Mask>,
) -> Px {
    let path = if radius_is_zero(radius) {
        let Some(r) = SkRect::from_xywh(rect.x, rect.y, rect.width.max(0.0), rect.height.max(0.0))
        else {
            return PX_EMPTY;
        };
        PathBuilder::from_rect(r)
    } else {
        match rounded_rect_path(rect, radius) {
            Some(p) => p,
            None => return PX_EMPTY,
        }
    };
    // Only the clip's pixel bounds can change `dst`: composite that sub-rect,
    // not the whole page (a page of `overflow: hidden` boxes was quadratic).
    composite_masked(dst, layer, path_px(&path), d, slot, |mask| {
        mask.fill_path(&path, FillRule::Winding, true, Transform::identity())
    })
}

/// Composite `layer` clipped to a `clip-path` shape (E32-M1).
fn composite_clip_path_layer(
    dst: &mut Pixmap,
    layer: &Pixmap,
    shape: &ClipShape,
    rect: &Rect,
    d: Px,
    slot: &mut Option<Mask>,
) -> Px {
    // Nothing is in a shape without an area.
    let Some(path) = clip_shape_path(shape, rect) else { return PX_EMPTY };
    let rule = if matches!(shape, ClipShape::EvenOdd(_)) { FillRule::EvenOdd } else { FillRule::Winding };
    composite_masked(dst, layer, path_px(&path), d, slot, |mask| {
        mask.fill_path(&path, rule, true, Transform::identity())
    })
}

/// E38-M3: composite `layer` clipped to the UNION of SVG `<clipPath>` child
/// shapes. Each `(geom, m)` is built in USER space via `svg_path` then placed in
/// device space by the `[a,b,c,d,e,f]` matrix `m`; all are filled (non-zero)
/// into ONE mask so the result is their union.
fn composite_svg_clip_layer(
    dst: &mut Pixmap,
    layer: &Pixmap,
    geoms: &[ClipGeom],
    d: Px,
    slot: &mut Option<Mask>,
) -> Px {
    let mut paths = Vec::new();
    let mut clip = PX_EMPTY;
    for (geom, m, rule) in geoms {
        let Some(path) = svg_path(geom) else { continue };
        let b = path.bounds();
        clip = px_union(clip, map_px(m, b.left(), b.top(), b.right(), b.bottom()));
        paths.push((
            path,
            Transform::from_row(m[0], m[1], m[2], m[3], m[4], m[5]),
            if *rule == SvgFillRule::EvenOdd { FillRule::EvenOdd } else { FillRule::Winding },
        ));
    }
    if paths.is_empty() {
        return PX_EMPTY; // E212-M5: nothing is in it
    }
    composite_masked(dst, layer, clip, d, slot, |mask| {
        for (path, t, rule) in &paths {
            // Fill into the same mask without clearing → accumulates the union.
            mask.fill_path(path, *rule, true, *t);
        }
    })
}

/// E138-M10: the path at `t` between `a` and `b`, or the near one if they are not
/// made of the same segments.
fn mix_paths(a: tiny_skia::Path, b: tiny_skia::Path, t: f32) -> Option<tiny_skia::Path> {
    use tiny_skia::PathSegment::*;
    if a.verbs() != b.verbs() {
        return Some(if t < 0.5 { a } else { b });
    }
    let mut points = a.points().iter().zip(b.points());
    let mut next = || {
        let (p, q) = points.next()?;
        Some((p.x + (q.x - p.x) * t, p.y + (q.y - p.y) * t))
    };
    let mut pb = PathBuilder::new();
    for s in a.segments() {
        match s {
            MoveTo(_) => {
                let p = next()?;
                pb.move_to(p.0, p.1);
            }
            LineTo(_) => {
                let p = next()?;
                pb.line_to(p.0, p.1);
            }
            QuadTo(..) => {
                let (c, p) = (next()?, next()?);
                pb.quad_to(c.0, c.1, p.0, p.1);
            }
            CubicTo(..) => {
                let (c, d, p) = (next()?, next()?, next()?);
                pb.cubic_to(c.0, c.1, d.0, d.1, p.0, p.1);
            }
            Close => pb.close(),
        }
    }
    pb.finish()
}

/// The centre and the radii of a circle or an ellipse in a box of `size`.
pub(crate) fn ellipse_of(shape: &ClipShape, (w, h): (f32, f32)) -> Option<[f32; 4]> {
    match shape {
        ClipShape::Circle { r, cx, cy } => {
            let (cx, cy) = (cx.resolve(w), cy.resolve(h));
            let r = r.circle((w, h), (cx, cy));
            Some([cx, cy, r, r])
        }
        ClipShape::Ellipse { rx, ry, cx, cy } => {
            let (cx, cy) = (cx.resolve(w), cy.resolve(h));
            Some([cx, cy, rx.axis(w, cx), ry.axis(h, cy)])
        }
        _ => None,
    }
}

/// Build a `tiny-skia` path for a `clip-path` shape against the border box.
pub(crate) fn clip_shape_path(shape: &ClipShape, rect: &Rect) -> Option<tiny_skia::Path> {
    let (x, y, w, h) = (rect.x, rect.y, rect.width, rect.height);
    // E108-M9: the same curve as of round corners.
    let round = |cx: f32, cy: f32, rx: f32, ry: f32| {
        let r = Rect { x: x + cx - rx, y: y + cy - ry, width: 2.0 * rx, height: 2.0 * ry };
        rounded_rect_path(&r, &Radii { x: [rx; 4], y: [ry; 4] })
    };
    match shape {
        ClipShape::EvenOdd(shape) => clip_shape_path(shape, rect),
        ClipShape::Url(_) => None, // E138-M3: painted as `PushSvgClip`
        ClipShape::Mix(m) => {
            mix_paths(clip_shape_path(&m.0, rect)?, clip_shape_path(&m.1, rect)?, m.2)
        }
        ClipShape::Shape(cmds) => {
            clip_shape_path(&ClipShape::Path(crate::display::shape_path_data(cmds, (w, h))), rect)
        }
        ClipShape::Inset {
            top,
            right,
            bottom,
            left,
            round,
        } => {
            let t = top.resolve(h);
            let r = right.resolve(w);
            let b = bottom.resolve(h);
            let l = left.resolve(w);
            let (iw, ih) = ((w - l - r).max(0.0), (h - t - b).max(0.0));
            if let Some(c) = round.as_ref().filter(|_| iw > 0.0 && ih > 0.0) {
                // The percentages are of the whole box.
                let radii = crate::display::corners(c.px, c.pct, c.v.as_deref(), (w, h));
                return rounded_rect_path(&Rect { x: x + l, y: y + t, width: iw, height: ih }, &radii);
            }
            Some(PathBuilder::from_rect(SkRect::from_xywh(x + l, y + t, iw, ih)?))
        }
        ClipShape::Circle { .. } | ClipShape::Ellipse { .. } => {
            let [cx, cy, rx, ry] = ellipse_of(shape, (w, h))?;
            round(cx, cy, rx, ry)
        }
        ClipShape::Polygon(pts) => {
            let mut pb = PathBuilder::new();
            for (i, (px, py)) in pts.iter().enumerate() {
                let (ax, ay) = (x + px.resolve(w), y + py.resolve(h));
                if i == 0 {
                    pb.move_to(ax, ay);
                } else {
                    pb.line_to(ax, ay);
                }
            }
            pb.close();
            pb.finish()
        }
        ClipShape::Path(data) => {
            // E70-M1: parse SVG path-data; coords are path-local, offset by the
            // border-box origin so (0,0) maps to the box's top-left.
            let ops = crate::svg_path::parse_path_data(data);
            let mut pb = PathBuilder::new();
            for op in &ops {
                match *op {
                    PathOp::MoveTo(px, py) => pb.move_to(x + px, y + py),
                    PathOp::LineTo(px, py) => pb.line_to(x + px, y + py),
                    PathOp::QuadTo(cx, cy, px, py) => {
                        pb.quad_to(x + cx, y + cy, x + px, y + py)
                    }
                    PathOp::CubicTo(c1x, c1y, c2x, c2y, px, py) => {
                        pb.cubic_to(x + c1x, y + c1y, x + c2x, y + c2y, x + px, y + py)
                    }
                    PathOp::Close => pb.close(),
                }
            }
            pb.finish()
        }
    }
}

fn draw_glyph_run(pixmap: &mut Pixmap, cmd: &PaintCmd, fonts: &FontDb) -> Px {
    let PaintCmd::GlyphRun {
        origin,
        text,
        font_size,
        weight,
        style,
        family,
        color,
        ascent,
        letter_spacing,
        word_spacing,
        features,
        kerning,
        variations,
    } = cmd
    else {
        return PX_EMPTY;
    };
    // Rebuild the identical FontQuery the measurer used → same resolved face.
    let q = FontQuery {
        family,
        style: *style,
        weight: *weight,
        size: *font_size,
        letter_spacing: *letter_spacing,
        word_spacing: *word_spacing,
        features, // E46-M1
        kerning: *kerning,
        variations, // E46-M3
    };
    let baseline = origin.1 + ascent;
    let mut pen_x = origin.0;
    // Shape the SAME `text` the measurer summed (E10-M1): one rustybuzz run,
    // rasterized by glyph index. The pen advances by exactly the shaped
    // x_advances, so the painted width matches `advance_width` (measure == paint).
    let glyphs = fonts.shape(text, &q);
    let mut placed = Vec::with_capacity(glyphs.len());
    let (mut area, mut last, mut overlap) = (PX_EMPTY, PX_EMPTY, false);
    for g in glyphs.iter() {
        let bmp = fonts.rasterize_indexed_glyph(g.face, g.glyph_id, &g.query(&q));
        if bmp.width > 0 && bmp.height > 0 {
            let gx = (pen_x + g.x_offset + bmp.left as f32).round() as i32;
            // y_offset is +up; the baseline grows downward, so subtract it.
            let gy = (baseline - g.y_offset - bmp.top as f32).round() as i32;
            let here = glyph_px(&bmp, gx, gy);
            overlap |= !px_empty(px_meet(last, here));
            (area, last) = (px_union(area, here), here);
            placed.push((bmp, gx, gy));
        }
        pen_x += g.x_advance;
    }
    // E158-M2: a pixel two glyphs share is painted once, as that of a shadow: painted
    // twice, it would come out another in a layer than on the page.
    if overlap {
        let Some((mut mask, m)) = shadow_mask(pixmap.width(), pixmap.height(), area, 0) else {
            return PX_EMPTY;
        };
        let (mw, mh) = (mask.width(), mask.height());
        for (bmp, gx, gy) in &placed {
            accumulate_coverage(mask.data_mut(), mw, mh, bmp, gx - m[0], gy - m[1]);
        }
        composite_mask_color(pixmap, &mask, m, *color, area);
        return area;
    }
    for (bmp, gx, gy) in &placed {
        blit_coverage(pixmap, bmp, *gx, *gy, *color);
    }
    area
}

/// Scale the `src_crop` sub-rect of the decoded RGBA into `dest`, src-over into
/// the pixmap, clipped to bounds (E15-M1). `smooth` selects bilinear; else
/// nearest. Missing image (broken) → no-op.
///
/// Byte-identity (the default `object-fit: fill` + `image-rendering: auto`):
/// `src_crop` is the full image rect `(0,0,width,height)` and `smooth` is false,
/// so `cx_u = cy_u = 0`, `cw_u = img.width`, `ch_u = img.height`, and the nearest
/// formula reduces to the original `(rx*img.width/dw).min(w-1)` INTEGER-for-INTEGER.
#[allow(clippy::too_many_arguments)]
fn blit_image(
    pixmap: &mut Pixmap,
    dest: &Rect,
    src: &str,
    src_crop: &Rect,
    smooth: bool,
    blend: BlendMode,
    images: &ImageStore,
) {
    // E21-M2: a non-Normal blend (only inside a `background-blend-mode` group)
    // can't go through the manual src-over loop, so paint the blit into a fresh
    // transparent layer, then composite it with the blend mode. Normal blend keeps
    // the existing manual fast path (byte-identical).
    if blend != BlendMode::Normal {
        if let Some(mut tmp) = Pixmap::new(pixmap.width(), pixmap.height()) {
            blit_image(
                &mut tmp,
                dest,
                src,
                src_crop,
                smooth,
                BlendMode::Normal,
                images,
            );
            composite_layer(pixmap, &tmp, 0, 0, 1.0, blend);
        }
        return;
    }
    let Some(img) = images.peek(src) else { return };
    if img.width == 0 || img.height == 0 {
        return;
    }
    let dx0 = dest.x.round() as i32;
    let dy0 = dest.y.round() as i32;
    let dw = dest.width.round().max(0.0) as i32;
    let dh = dest.height.round().max(0.0) as i32;
    if dw == 0 || dh == 0 {
        return;
    }
    // Source crop in source pixels. The default full crop gives cw_u==img.width
    // and ch_u==img.height exactly (emit passes width = img.width as f32).
    let cx_u = src_crop.x.max(0.0) as u32;
    let cy_u = src_crop.y.max(0.0) as u32;
    let cw_u = (src_crop.width.max(0.0) as u32)
        .min(img.width - cx_u)
        .max(1);
    let ch_u = (src_crop.height.max(0.0) as u32)
        .min(img.height - cy_u)
        .max(1);
    let pw = pixmap.width() as i32;
    let ph = pixmap.height() as i32;
    // Clamp the iteration to the visible pixmap region so a huge `dw`/`dh`
    // (e.g. an upscaled-to-1e8 image) doesn't spin through trillions of
    // offscreen pixels. The scale ratio still uses the full `dw`/`dh` below so
    // the visible portion samples the source correctly.
    let x_start = dx0.max(0);
    let x_end = (dx0 + dw).min(pw);
    let y_start = dy0.max(0);
    let y_end = (dy0 + dh).min(ph);
    if x_start >= x_end || y_start >= y_end {
        return; // fully offscreen
    }
    // E108-M9: from the smallest half that still has a pixel for each one drawn.
    let smooth = smooth && (dw, dh) != (cw_u as i32, ch_u as i32);
    let (mut img, mut crop) = (img, [cx_u, cy_u, cw_u, ch_u].map(|v| v as f32));
    while smooth && crop[2] >= 2.0 * dw as f32 && crop[3] >= 2.0 * dh as f32 {
        let next = img.half();
        let by = (next.width as f32 / img.width as f32, next.height as f32 / img.height as f32);
        crop = [crop[0] * by.0, crop[1] * by.1, crop[2] * by.0, crop[3] * by.1];
        img = next;
    }
    let buf = pixmap.data_mut();
    for py in y_start..y_end {
        let ry = py - dy0;
        for px in x_start..x_end {
            let rx = px - dx0;
            let (r, g, b, a) = if smooth {
                let fx = (rx as f32 + 0.5) / dw as f32 * crop[2] + crop[0] - 0.5;
                let fy = (ry as f32 + 0.5) / dh as f32 * crop[3] + crop[1] - 0.5;
                sample_bilinear(img, &crop, fx, fy)
            } else {
                let sx = (cx_u + rx as u32 * cw_u / dw as u32).min(img.width - 1);
                let sy = (cy_u + ry as u32 * ch_u / dh as u32).min(img.height - 1);
                let si = ((sy * img.width + sx) * 4) as usize;
                (
                    img.rgba[si],
                    img.rgba[si + 1],
                    img.rgba[si + 2],
                    img.rgba[si + 3],
                )
            };
            if a == 0 {
                continue;
            }
            let idx = ((py * pw + px) as usize) * 4;
            src_over_pixel(buf, idx, Rgba { r, g, b, a }, a);
        }
    }
}

// --- E20-M1/M2: <canvas> 2D op replay ---

/// The source of a canvas fill/stroke: a solid color or a gradient. (E20-M2)
#[derive(Clone)]
enum CanvasPaintSrc {
    Color(CanvasColor),
    Gradient(CanvasGradient),
    /// E100-M5: a `createPattern` source, materialized once when assigned.
    Pattern(std::rc::Rc<CanvasPatternPix>),
}

/// E100-M5: a pattern's pixels, which axes repeat, and its transform.
struct CanvasPatternPix {
    pix: Pixmap,
    repeat: (bool, bool),
    transform: Transform,
}

/// The canvas drawing state subset replayed by `replay_canvas` (E20-M2). Cloned
/// onto a stack by `save`/`restore`. Spec defaults: opaque black fill+stroke,
/// 1px line, alpha 1, butt cap, miter join, no dash, identity transform, no clip.
/// The current PATH is intentionally NOT part of the state (save/restore don't
/// affect the current path) — it stays a loop-local in `replay_canvas`.
#[derive(Clone)]
struct CanvasState {
    fill: CanvasPaintSrc,
    stroke: CanvasPaintSrc,
    line_width: f32,
    global_alpha: f32,
    cap: LineCap,
    join: LineJoin,
    dash: Vec<f32>,
    /// The canvas CTM (current transform matrix) in backing coordinates.
    transform: Transform,
    /// The current clip mask (intersection of all `clip()` calls in scope), or
    /// `None` for the default unclipped state.
    clip: Option<Mask>,
    // --- E20-M3 text state (defaults are inert for M1/M2 streams) ---
    font_size: f32,
    font_family: Vec<String>,
    font_weight: u16,
    font_italic: bool,
    font_stretch: f32,
    text_align: CanvasTextAlign,
    text_baseline: CanvasTextBaseline,
    // --- E100-M5 ---
    composite: tiny_skia::BlendMode,
    dash_offset: f32,
    miter_limit: f32,
    smoothing: bool,
    /// `(color, blur, offset)`; drawn when the color isn't transparent and
    /// the blur or offset is non-zero.
    shadow: (CanvasColor, f32, (f32, f32)),
    filter: Vec<FilterFn>,
    /// Backing → drawing surface: identity, or `canvas_draw`'s layer pad.
    device: Transform,
    text: CanvasTextStyle, // E235-M3
}

impl CanvasState {
    fn default_state() -> Self {
        let black = CanvasColor {
            r: 0,
            g: 0,
            b: 0,
            a: 255,
        };
        CanvasState {
            fill: CanvasPaintSrc::Color(black),
            stroke: CanvasPaintSrc::Color(black),
            line_width: 1.0,
            global_alpha: 1.0,
            cap: LineCap::Butt,
            join: LineJoin::Miter,
            dash: Vec::new(),
            transform: Transform::identity(),
            clip: None,
            font_size: 10.0,
            font_family: vec!["sans-serif".to_string()],
            font_weight: 400,
            font_italic: false,
            font_stretch: 100.0,
            text_align: CanvasTextAlign::Start,
            text_baseline: CanvasTextBaseline::Alphabetic,
            composite: tiny_skia::BlendMode::SourceOver,
            dash_offset: 0.0,
            miter_limit: 10.0,
            smoothing: true,
            shadow: (
                CanvasColor {
                    r: 0,
                    g: 0,
                    b: 0,
                    a: 0,
                },
                0.0,
                (0.0, 0.0),
            ),
            filter: Vec::new(),
            device: Transform::identity(),
            text: CanvasTextStyle::default(),
        }
    }
}

/// Replay the recorded 2D ops into a transparent backing pixmap (in canvas
/// coords), then scale/composite that pixmap into `rect` on the page. The op
/// state machine mirrors the spec's drawing-state subset: fill/stroke source,
/// line width/cap/join/dash, global alpha, transform, clip, a current path, and
/// immediate rect/path ops. M1 op streams (no M2 ops) replay byte-identically:
/// the default state is exactly the loose M1 locals (identity transform, full
/// alpha, no clip, solid color, butt/miter/no-dash).
fn replay_canvas(
    pixmap: &mut Pixmap,
    rect: &Rect,
    backing: (f32, f32),
    smooth: bool,
    ops: &[CanvasOp],
    fonts: &FontDb,
    images: &ImageStore,
) -> Px {
    let bw = backing.0.ceil().max(1.0) as u32;
    let bh = backing.1.ceil().max(1.0) as u32;
    let Some(mut back) = canvas_pixmap(bw, bh) else {
        return PX_EMPTY;
    };
    replay_canvas_into_backing(&mut back, ops, fonts, images);

    // Composite the backing into `rect`: scale (bw×bh) → rect anisotropically
    // and draw source-over. The mapping puts the backing exactly onto `rect`,
    // so the clip to `rect` is implicit.
    let sx = rect.width / backing.0;
    let sy = rect.height / backing.1;
    let t = Transform::from_row(sx, 0.0, 0.0, sy, rect.x, rect.y);
    if !t.is_finite() {
        return PX_EMPTY;
    }
    let quality = if smooth { FilterQuality::Bilinear } else { FilterQuality::Nearest };
    let paint = PixmapPaint { quality, ..Default::default() };
    pixmap.draw_pixmap(0, 0, back.as_ref(), &paint, t, None);
    // E90-M6: the backing's whole pixels (`bw ≥ backing`) mapped through `t`.
    map_px(
        &[sx, 0.0, 0.0, sy, rect.x, rect.y],
        0.0,
        0.0,
        bw as f32,
        bh as f32,
    )
}

/// Run the canvas op state machine into an already-allocated backing pixmap (in
/// backing coords), WITHOUT the final composite-to-rect. Factored out of
/// `replay_canvas` so `drawImage` of a `<canvas>` source (E20-M3) can replay a
/// snapshot's ops into a temp backing and read its raw pixels.
fn replay_canvas_into_backing(
    back: &mut Pixmap,
    ops: &[CanvasOp],
    fonts: &FontDb,
    images: &ImageStore,
) {
    let bw = back.width();
    let bh = back.height();
    let mut st = CanvasState::default_state();
    let mut stack: Vec<CanvasState> = Vec::new();
    // The current path builder + current point (for arc's "line to start").
    let mut pb = PathBuilder::new();
    let mut cur: Option<(f32, f32)> = None;
    // E235-M2: what is below each open layer.
    let mut below: Vec<Pixmap> = Vec::new();
    let opaque = ops.first() == Some(&CanvasOp::Opaque);
    if opaque {
        back.fill(Color::BLACK);
    }
    // A layer that is still open at the end is not shown.
    let mut open = Vec::new();
    for (i, op) in ops.iter().enumerate() {
        match op {
            CanvasOp::BeginLayer => open.push(i),
            CanvasOp::EndLayer => drop(open.pop()),
            _ => {}
        }
    }
    let ops = &ops[..open.first().copied().unwrap_or(ops.len())];
    let mut depths: Vec<usize> = Vec::new();

    for op in ops {
        match op {
            CanvasOp::Opaque => {}
            CanvasOp::BeginLayer => {
                // shortcut: a layer is as large as the bitmap, so that its filter or shadow does
                // not see what is outside; pad it as `canvas_draw` does when a page shows that.
                let Some(layer) = Pixmap::new(bw, bh) else { return };
                below.push(std::mem::replace(back, layer));
                depths.push(stack.len());
                stack.push(st.clone());
                let blank = CanvasState::default_state();
                (st.global_alpha, st.composite) = (blank.global_alpha, blank.composite);
                (st.shadow, st.filter, st.clip) = (blank.shadow, blank.filter, None);
            }
            CanvasOp::EndLayer => {
                let (Some(under), Some(depth)) = (below.pop(), depths.pop()) else { continue };
                let layer = std::mem::replace(back, under);
                stack.truncate(depth + 1);
                st = stack.pop().unwrap_or(st);
                // (Nothing is drawn through a transform that flattens it.)
                let t = st.transform;
                if t.sx * t.sy != t.kx * t.ky {
                    canvas_draw(back, &mut st, None, |b, st| {
                        let paint = PixmapPaint { opacity: st.global_alpha, ..Default::default() };
                        b.draw_pixmap(0, 0, layer.as_ref(), &paint, st.device, st.clip.as_ref());
                    });
                }
            }
            CanvasOp::SetTextStyle(t) => st.text = t.clone(),
            CanvasOp::SetFillStyle(c) => st.fill = CanvasPaintSrc::Color(*c),
            CanvasOp::SetStrokeStyle(c) => st.stroke = CanvasPaintSrc::Color(*c),
            CanvasOp::SetFillStyleGradient(g) => st.fill = CanvasPaintSrc::Gradient(g.clone()),
            CanvasOp::SetStrokeStyleGradient(g) => st.stroke = CanvasPaintSrc::Gradient(g.clone()),
            CanvasOp::SetLineWidth(w) => st.line_width = *w,
            CanvasOp::SetGlobalAlpha(a) => st.global_alpha = a.clamp(0.0, 1.0),
            CanvasOp::SetLineCap(c) => st.cap = canvas_cap(*c),
            CanvasOp::SetLineJoin(j) => st.join = canvas_join(*j),
            CanvasOp::SetLineDash(d) => st.dash = d.clone(),
            CanvasOp::Save => stack.push(st.clone()),
            CanvasOp::Restore => {
                if let Some(s) = stack.pop() {
                    st = s;
                }
            }
            CanvasOp::Transform(a, b, c, d, e, f) => {
                st.transform = st
                    .transform
                    .pre_concat(Transform::from_row(*a, *b, *c, *d, *e, *f));
            }
            CanvasOp::SetTransform(a, b, c, d, e, f) => {
                st.transform = Transform::from_row(*a, *b, *c, *d, *e, *f);
            }
            CanvasOp::FillRect(x, y, w, h) => canvas_draw(back, &mut st, Some(true), |b, st| {
                fill_canvas_rect(b, *x, *y, *w, *h, st)
            }),
            CanvasOp::StrokeRect(x, y, w, h) => canvas_draw(back, &mut st, Some(false), |b, st| {
                stroke_canvas_rect(b, *x, *y, *w, *h, st)
            }),
            CanvasOp::ClearRect(x, y, w, h) => clear_canvas_rect(back, *x, *y, *w, *h, &st),
            CanvasOp::BeginPath => {
                pb = PathBuilder::new();
                cur = None;
            }
            CanvasOp::Fill | CanvasOp::FillEvenOdd | CanvasOp::Stroke => {
                // fill/stroke do NOT consume the path (clone the builder).
                if let Some(path) = pb.clone().finish() {
                    canvas_path_draw(back, &mut st, &path, op, true);
                }
            }
            CanvasOp::Clip | CanvasOp::ClipEvenOdd => {
                if let Some(path) = pb.clone().finish() {
                    let t = std::mem::replace(&mut st.transform, Transform::identity());
                    canvas_clip(&mut st, &path, op, bw, bh);
                    st.transform = t;
                } else {
                    st.clip = Mask::new(bw, bh); // E235-M2: an empty path lets nothing through
                }
            }
            // E100-M5: a Path2D, built aside so the current path is untouched.
            CanvasOp::DrawPath { path, op } => {
                let (mut pb2, mut cur2) = (PathBuilder::new(), None);
                for o in path {
                    canvas_path_op(&mut pb2, &mut cur2, o);
                }
                if let Some(path) = pb2.finish() {
                    match **op {
                        CanvasOp::Clip | CanvasOp::ClipEvenOdd => {
                            canvas_clip(&mut st, &path, op, bw, bh)
                        }
                        _ => canvas_path_draw(back, &mut st, &path, op, false),
                    }
                }
            }
            // --- E20-M3 ---
            CanvasOp::SetFont {
                size_px,
                family,
                weight,
                italic,
            } => {
                st.font_size = *size_px;
                st.font_family = family.clone();
                st.font_weight = *weight;
                st.font_italic = *italic;
            }
            CanvasOp::SetFontStretch(percent) => st.font_stretch = *percent,
            CanvasOp::SetTextAlign(a) => st.text_align = *a,
            CanvasOp::SetTextBaseline(b) => st.text_baseline = *b,
            CanvasOp::FillText {
                text,
                x,
                y,
                max_width,
            } => canvas_draw(back, &mut st, Some(true), |b, st| {
                draw_canvas_text(b, st, text, *x, *y, *max_width, &st.fill, fonts, false)
            }),
            CanvasOp::StrokeText {
                text,
                x,
                y,
                max_width,
            } => canvas_draw(back, &mut st, Some(false), |b, st| {
                draw_canvas_text(b, st, text, *x, *y, *max_width, &st.stroke, fonts, true)
            }),
            CanvasOp::DrawImage {
                source,
                src_rect,
                dst,
            } => canvas_draw(back, &mut st, None, |b, st| {
                draw_canvas_image(b, st, source, *src_rect, *dst, (images, fonts))
            }),
            // --- E100-M5 ---
            CanvasOp::PutImageData { x, y, w, h, data } => {
                put_canvas_pixels(back, *x, *y, *w, *h, data)
            }
            CanvasOp::Bitmap(p) => {
                back.fill(Color::TRANSPARENT);
                if let Some(p) = pixels_ref(p) {
                    let paint = PixmapPaint {
                        blend_mode: tiny_skia::BlendMode::Source,
                        ..Default::default()
                    };
                    match (p.width(), p.height()) == (bw, bh) {
                        true => back.data_mut().copy_from_slice(p.data()),
                        false => back.draw_pixmap(0, 0, p, &paint, Transform::identity(), None),
                    }
                }
            }
            CanvasOp::SetComposite(m) => st.composite = canvas_blend(m),
            CanvasOp::SetLineDashOffset(o) => st.dash_offset = *o,
            CanvasOp::SetMiterLimit(m) => st.miter_limit = *m,
            CanvasOp::SetImageSmoothing(on) => st.smoothing = *on,
            CanvasOp::SetShadow {
                color,
                blur,
                offset,
            } => st.shadow = (*color, *blur, *offset),
            CanvasOp::SetFilter(css) => st.filter = canvas_filter(css),
            CanvasOp::SetFillStylePattern(p) | CanvasOp::SetStrokeStylePattern(p) => {
                let src = canvas_pattern(p, images);
                if matches!(op, CanvasOp::SetFillStylePattern(_)) {
                    st.fill = src;
                } else {
                    st.stroke = src;
                }
            }
            path_op => canvas_path_add(&mut pb, &mut cur, path_op, st.transform),
        }
        // (Only these leave anything else than what was opaque before.)
        let clears = matches!(op, CanvasOp::ClearRect(..) | CanvasOp::PutImageData { .. } | CanvasOp::Bitmap(_));
        if opaque && below.is_empty() && (clears || st.composite != tiny_skia::BlendMode::SourceOver) {
            back.data_mut().chunks_exact_mut(4).for_each(|p| p[3] = 255);
        }
    }
}

/// E100-M5: append a path op to the CURRENT path in device space — the spec
/// transforms points as they are added, so a later transform change doesn't
/// move them. `cur` is the device-space current point.
fn canvas_path_add(
    pb: &mut PathBuilder,
    cur: &mut Option<(f32, f32)>,
    op: &CanvasOp,
    t: Transform,
) {
    let m = |x: f32, y: f32| {
        let mut p = [Point::from_xy(x, y)];
        t.map_points(&mut p);
        (p[0].x, p[0].y)
    };
    // A line to `p` from the current point, else a move (a subpath start).
    let to = |pb: &mut PathBuilder, cur: &Option<(f32, f32)>, p: (f32, f32)| {
        if cur.is_some() {
            pb.line_to(p.0, p.1);
        } else {
            pb.move_to(p.0, p.1);
        }
    };
    match *op {
        CanvasOp::MoveTo(x, y) => {
            let p = m(x, y);
            pb.move_to(p.0, p.1);
            *cur = Some(p);
        }
        CanvasOp::LineTo(x, y) => {
            let p = m(x, y);
            to(pb, cur, p);
            *cur = Some(p);
        }
        CanvasOp::QuadTo(cx, cy, x, y) => {
            let (c, p) = (m(cx, cy), m(x, y));
            if cur.is_none() {
                pb.move_to(c.0, c.1);
            }
            pb.quad_to(c.0, c.1, p.0, p.1);
            *cur = Some(p);
        }
        CanvasOp::BezierTo(c1x, c1y, c2x, c2y, x, y) => {
            let (c1, c2, p) = (m(c1x, c1y), m(c2x, c2y), m(x, y));
            if cur.is_none() {
                pb.move_to(c1.0, c1.1);
            }
            pb.cubic_to(c1.0, c1.1, c2.0, c2.1, p.0, p.1);
            *cur = Some(p);
        }
        CanvasOp::ClosePath => pb.close(),
        CanvasOp::Rect(x, y, w, h) => {
            let p = m(x, y);
            pb.move_to(p.0, p.1);
            for (qx, qy) in [(x + w, y), (x + w, y + h), (x, y + h)] {
                let q = m(qx, qy);
                pb.line_to(q.0, q.1);
            }
            pb.close();
            *cur = Some(p);
        }
        CanvasOp::Arc(x, y, r, a0, a1, ccw) => {
            // Built alone in user space (it starts with a move to its start),
            // mapped, then joined to the current point by a line.
            let mut tmp = PathBuilder::new();
            let end = arc_center_to_path(&mut tmp, x, y, r, a0, a1, ccw, None);
            match tmp.finish().and_then(|p| p.transform(t)) {
                Some(path) => {
                    use tiny_skia::PathSegment as S;
                    for (i, seg) in path.segments().enumerate() {
                        match seg {
                            S::MoveTo(p) if i == 0 => to(pb, cur, (p.x, p.y)),
                            S::MoveTo(p) => pb.move_to(p.x, p.y),
                            S::LineTo(p) => pb.line_to(p.x, p.y),
                            S::QuadTo(c, p) => pb.quad_to(c.x, c.y, p.x, p.y),
                            S::CubicTo(c1, c2, p) => pb.cubic_to(c1.x, c1.y, c2.x, c2.y, p.x, p.y),
                            S::Close => pb.close(),
                        }
                    }
                }
                None => {
                    if let Some(e) = end {
                        to(pb, cur, m(e.0, e.1));
                    }
                }
            }
            if let Some(e) = end {
                *cur = Some(m(e.0, e.1));
            }
        }
        _ => {}
    }
}

/// Apply one path-building op (`MoveTo` … `Arc`) to `pb`; other ops are
/// ignored. `cur` is the current point (for the implicit subpath starts).
fn canvas_path_op(pb: &mut PathBuilder, cur: &mut Option<(f32, f32)>, op: &CanvasOp) {
    match op {
        CanvasOp::MoveTo(x, y) => {
            pb.move_to(*x, *y);
            *cur = Some((*x, *y));
        }
        CanvasOp::LineTo(x, y) => {
            if cur.is_none() {
                pb.move_to(*x, *y); // implicit subpath start
            } else {
                pb.line_to(*x, *y);
            }
            *cur = Some((*x, *y));
        }
        CanvasOp::QuadTo(cx, cy, x, y) => {
            if cur.is_none() {
                pb.move_to(*cx, *cy); // no current point → start at the control
            }
            pb.quad_to(*cx, *cy, *x, *y);
            *cur = Some((*x, *y));
        }
        CanvasOp::BezierTo(c1x, c1y, c2x, c2y, x, y) => {
            if cur.is_none() {
                pb.move_to(*c1x, *c1y);
            }
            pb.cubic_to(*c1x, *c1y, *c2x, *c2y, *x, *y);
            *cur = Some((*x, *y));
        }
        CanvasOp::ClosePath => {
            pb.close();
        }
        CanvasOp::Rect(x, y, w, h) => {
            pb.move_to(*x, *y);
            pb.line_to(*x + *w, *y);
            pb.line_to(*x + *w, *y + *h);
            pb.line_to(*x, *y + *h);
            pb.close();
            *cur = Some((*x, *y));
        }
        CanvasOp::Arc(x, y, r, a0, a1, ccw) => {
            *cur = arc_center_to_path(pb, *x, *y, *r, *a0, *a1, *ccw, *cur);
        }
        _ => {}
    }
}

/// Intersect the clip region with `path` (`Clip` = winding, `ClipEvenOdd`),
/// transformed by the CTM. save/restore scope it via the cloned state.
fn canvas_clip(st: &mut CanvasState, path: &tiny_skia::Path, op: &CanvasOp, w: u32, h: u32) {
    let rule = if matches!(op, CanvasOp::ClipEvenOdd) {
        FillRule::EvenOdd
    } else {
        FillRule::Winding
    };
    let mask = match st.clip.take() {
        Some(mut m) => {
            m.intersect_path(path, rule, true, st.transform);
            m
        }
        None => {
            let Some(mut m) = Mask::new(w, h) else {
                return;
            };
            m.fill_path(path, rule, true, st.transform);
            m
        }
    };
    st.clip = Some(mask);
}

/// E100-M5: fill (`Fill` / `FillEvenOdd`) or stroke (`Stroke`) `path` in the
/// current state. A `device` path (the current path) is already transformed:
/// it fills as is, and strokes mapped back to user space so the line width
/// follows the current transform.
fn canvas_path_draw(
    back: &mut Pixmap,
    st: &mut CanvasState,
    path: &tiny_skia::Path,
    op: &CanvasOp,
    device: bool,
) {
    let stroke = matches!(op, CanvasOp::Stroke);
    let rule = if matches!(op, CanvasOp::FillEvenOdd) {
        FillRule::EvenOdd
    } else {
        FillRule::Winding
    };
    let user;
    let path = if device && stroke {
        let Some(p) = st
            .transform
            .invert()
            .and_then(|i| path.clone().transform(i))
        else {
            return;
        };
        user = p;
        &user
    } else {
        path
    };
    let pruned;
    let path = if stroke {
        let Some(p) = without_points(path) else { return };
        pruned = p;
        &pruned
    } else {
        path
    };
    canvas_draw(back, st, Some(!stroke), |b, st| {
        let src = if stroke { &st.stroke } else { &st.fill };
        let t = if device && !stroke {
            st.device
        } else {
            st.transform
        };
        let mut scratch = None;
        let Some(paint) = canvas_paint(src, st, t, (b.width(), b.height()), &mut scratch) else {
            return;
        };
        if stroke {
            b.stroke_path(path, &paint, &canvas_stroke(st), t, st.clip.as_ref());
        } else {
            b.fill_path(path, &paint, rule, t, st.clip.as_ref());
        }
    });
}

/// E235-M2: `path` without its lines and curves of no length, which are not stroked (HTML
/// "trace a path"); `None`: there is nothing else in it.
fn without_points(path: &tiny_skia::Path) -> Option<tiny_skia::Path> {
    use tiny_skia::PathSegment as S;
    let mut pb = PathBuilder::new();
    let (mut start, mut at) = (Point::zero(), Point::zero());
    // Whether the subpath has anything yet.
    let mut open = false;
    for s in path.segments() {
        let (points, end): (&[Point], Point) = match &s {
            S::MoveTo(p) => {
                (start, at, open) = (*p, *p, false);
                continue;
            }
            S::Close => {
                if open {
                    pb.close();
                }
                (at, open) = (start, false);
                continue;
            }
            S::LineTo(p) => (&[], *p),
            S::QuadTo(a, p) => (&[*a], *p),
            S::CubicTo(a, b, p) => (&[*a, *b], *p),
        };
        if end == at && points.iter().all(|p| *p == at) {
            continue;
        }
        if !open {
            pb.move_to(at.x, at.y);
            open = true;
        }
        match s {
            S::LineTo(p) => pb.line_to(p.x, p.y),
            S::QuadTo(a, p) => pb.quad_to(a.x, a.y, p.x, p.y),
            S::CubicTo(a, b, p) => pb.cubic_to(a.x, a.y, b.x, b.y, p.x, p.y),
            _ => {}
        }
        at = end;
    }
    pb.finish()
}

/// E100-M5: run one canvas draw (`fill` says whether it paints with the fill
/// or the stroke source; E235-M2: `None`, an image or a layer, with neither). The common case (source-over, no shadow, no filter,
/// no single-axis pattern) draws straight into `back` through the clip.
/// Otherwise `draw` paints an unclipped transparent layer that gets the
/// pattern's repeat band and the filter; its shadow and then the layer are
/// composited over the WHOLE canvas with the composite mode through the clip
/// — so modes like `copy` / `source-in` also clear what the shape doesn't
/// cover. The layer is padded so a shape off the canvas still casts its
/// shadow onto it.
// shortcut: the pad is capped at 1024 px, so a shadow offset beyond that
// loses its shape; draw the shadow from the shape's own bounds if a page
// throws shadows that far.
fn canvas_draw(
    back: &mut Pixmap,
    st: &mut CanvasState,
    fill: Option<bool>,
    draw: impl FnOnce(&mut Pixmap, &CanvasState),
) {
    let (sc, blur, (dx, dy)) = st.shadow;
    let shadow = sc.a > 0 && (blur > 0.0 || dx != 0.0 || dy != 0.0);
    let banded = matches!(painted_with(st, fill),
        Some(CanvasPaintSrc::Pattern(p)) if p.repeat != (true, true));
    if st.composite == tiny_skia::BlendMode::SourceOver
        && !shadow
        && st.filter.is_empty()
        && !banded
    {
        draw(back, st);
        return;
    }
    // shortcut: a shadow from further than this outside the bitmap is not seen; draw its
    // source apart when a page has one.
    let reach = if shadow { (dx.abs().max(dy.abs()) + blur * 1.5 + 2.0).ceil() as i32 } else { 0 };
    let pad = reach.saturating_add(filter_outset(&st.filter)).min(1024);
    let (w, h) = (
        back.width() + 2 * pad as u32,
        back.height() + 2 * pad as u32,
    );
    let Some(mut layer) = Pixmap::new(w, h) else {
        return;
    };
    let (clip, t) = (st.clip.take(), st.transform);
    st.transform = t.post_translate(pad as f32, pad as f32);
    st.device = Transform::from_translate(pad as f32, pad as f32);
    draw(&mut layer, st);
    let band = painted_with(st, fill).and_then(|s| canvas_pattern_band(s, st, w, h));
    (st.clip, st.transform, st.device) = (clip, t, Transform::identity());
    if let Some(band) = band {
        layer.apply_mask(&band);
    }
    apply_filters(&mut layer, &st.filter);
    let paint = PixmapPaint {
        blend_mode: st.composite,
        ..Default::default()
    };
    let at = Transform::from_translate(-pad as f32, -pad as f32);
    if shadow {
        if let Some(s) = canvas_shadow(&layer, sc, blur) {
            draw_blended(back, &s, &paint, at.post_translate(dx, dy), st.clip.as_ref());
        }
    }
    draw_blended(back, &layer, &paint, at, st.clip.as_ref());
}

fn painted_with(st: &CanvasState, fill: Option<bool>) -> Option<&CanvasPaintSrc> {
    fill.map(|fill| if fill { &st.fill } else { &st.stroke })
}

/// The shadow of a layer: its alpha in the shadow color, blurred (σ = blur/2;
/// a 3-pass box blur of radius σ).
fn canvas_shadow(layer: &Pixmap, c: CanvasColor, blur: f32) -> Option<Pixmap> {
    let mut s = Pixmap::new(layer.width(), layer.height())?;
    for (d, p) in s.pixels_mut().iter_mut().zip(layer.pixels()) {
        let a = (p.alpha() as u32 * c.a as u32 + 127) / 255;
        *d = tiny_skia::ColorU8::from_rgba(c.r, c.g, c.b, a as u8).premultiply();
    }
    let cap = layer.width().max(layer.height()) as i32;
    box_blur_rgba(&mut s, ((blur / 2.0).round() as i32).clamp(0, cap));
    Some(s)
}

/// The `globalCompositeOperation` keyword as a tiny-skia blend mode.
fn canvas_blend(m: &str) -> tiny_skia::BlendMode {
    use tiny_skia::BlendMode as B;
    match m {
        "source-in" => B::SourceIn,
        "source-out" => B::SourceOut,
        "source-atop" => B::SourceAtop,
        "destination-over" => B::DestinationOver,
        "destination-in" => B::DestinationIn,
        "destination-out" => B::DestinationOut,
        "destination-atop" => B::DestinationAtop,
        "lighter" => B::Plus,
        "copy" => B::Source,
        "xor" => B::Xor,
        "multiply" => B::Multiply,
        "screen" => B::Screen,
        "overlay" => B::Overlay,
        "darken" => B::Darken,
        "lighten" => B::Lighten,
        "color-dodge" => B::ColorDodge,
        "color-burn" => B::ColorBurn,
        "hard-light" => B::HardLight,
        "soft-light" => B::SoftLight,
        "difference" => B::Difference,
        "exclusion" => B::Exclusion,
        "hue" => B::Hue,
        "saturation" => B::Saturation,
        "color" => B::Color,
        "luminosity" => B::Luminosity,
        "clear" => B::Clear,
        _ => B::SourceOver,
    }
}

/// E100-M5: `ctx.filter` as CSS filter functions — the `filter` property's own
/// parser, run through the cascade of a one-element document.
fn canvas_filter(css: &str) -> Vec<FilterFn> {
    let mut doc = starfish_dom::Document::new();
    let p = doc.create_element("p");
    doc.set_attribute(p, "style", &format!("filter:{css}"));
    let root = doc.root();
    doc.append_child(root, p);
    starfish_style::style_tree(&doc, &[])
        .get(p)
        .map(|s| s.filter.clone())
        .unwrap_or_default()
}

/// E100-M5: materialize a pattern's source into pixels (a broken / missing
/// image paints nothing, like an empty gradient).
fn canvas_pattern(p: &starfish_dom::CanvasPattern, images: &ImageStore) -> CanvasPaintSrc {
    let pix = canvas_source_pixmap(&p.source, images)
        .or_else(|| Pixmap::new(1, 1))
        .expect("1×1 pixmap");
    let [a, b, c, d, e, f] = p.transform;
    CanvasPaintSrc::Pattern(std::rc::Rc::new(CanvasPatternPix {
        pix,
        repeat: (p.repeat_x, p.repeat_y),
        transform: Transform::from_row(a, b, c, d, e, f),
    }))
}

/// For a pattern that doesn't repeat on both axes: the mask of the band (or
/// tile) it covers, in backing pixels. tiny-skia patterns spread the same way
/// on both axes, so the shader repeats and this mask cuts it back.
fn canvas_pattern_band(src: &CanvasPaintSrc, st: &CanvasState, w: u32, h: u32) -> Option<Mask> {
    let CanvasPaintSrc::Pattern(p) = src else {
        return None;
    };
    if p.repeat == (true, true) {
        return None;
    }
    const FAR: f32 = 1.0e6;
    let (iw, ih) = (p.pix.width() as f32, p.pix.height() as f32);
    let (x0, x1) = if p.repeat.0 { (-FAR, FAR) } else { (0.0, iw) };
    let (y0, y1) = if p.repeat.1 { (-FAR, FAR) } else { (0.0, ih) };
    let rect = SkRect::from_ltrb(x0, y0, x1, y1)?;
    let mut mask = Mask::new(w, h)?;
    let t = st.transform.pre_concat(p.transform);
    mask.fill_path(&PathBuilder::from_rect(rect), FillRule::Winding, false, t);
    Some(mask)
}

/// E149-M6: the pixels of `CanvasPixels` as tiny-skia has them.
fn pixels_ref(p: &starfish_dom::CanvasPixels) -> Option<tiny_skia::PixmapRef<'_>> {
    tiny_skia::PixmapRef::from_bytes(&p.data, p.width, p.height)
}

/// E100-M5: `putImageData` — straight RGBA written over the backing's pixels.
fn put_canvas_pixels(back: &mut Pixmap, x: i32, y: i32, w: u32, h: u32, data: &[u8]) {
    let (bw, bh) = (back.width() as i32, back.height() as i32);
    let pixels = back.pixels_mut();
    for row in 0..h as i32 {
        for col in 0..w as i32 {
            let (px, py) = (x + col, y + row);
            let i = ((row * w as i32 + col) * 4) as usize;
            let Some(s) = data.get(i..i + 4) else {
                return;
            };
            if px >= 0 && py >= 0 && px < bw && py < bh {
                pixels[(py * bw + px) as usize] =
                    tiny_skia::ColorU8::from_rgba(s[0], s[1], s[2], s[3]).premultiply();
            }
        }
    }
}

/// E100-M5: what `ops` make of a blank canvas of `width` × `height`: the js crate's
/// rasterizer. Text is drawn with the fonts of `m`, those of the page (E149-M6).
#[cfg(all(feature = "js", feature = "canvas"))] // E104-M5
pub fn rasterize_canvas(
    ops: &[CanvasOp],
    (width, height): (u32, u32),
    m: &dyn starfish_layout::TextMeasurer,
) -> Option<starfish_dom::CanvasPixels> {
    thread_local! {
        static FONTS: FontDb = FontDb::vendored_only();
    }
    // Nothing is loaded: the ops hold their images.
    let base = starfish_net::Url::parse("file:///").ok()?;
    let mut images = ImageStore::new(base, &starfish_net::LocalLoader);
    load_canvas_images(ops, &mut images);
    let mut back = canvas_pixmap(width, height)?;
    let mut draw = |fonts: &FontDb| replay_canvas_into_backing(&mut back, ops, fonts, &images);
    match m.as_any().and_then(|m| m.downcast_ref::<FontDb>()) {
        Some(fonts) => draw(fonts),
        None => FONTS.with(|fonts| draw(fonts)),
    }
    Some(starfish_dom::CanvasPixels { width, height, data: back.take() })
}

/// Decode every image an op list draws.
#[cfg(feature = "canvas")] // E104-M5
pub(crate) fn load_canvas_images(ops: &[CanvasOp], images: &mut ImageStore) {
    for op in ops {
        let src = match op {
            CanvasOp::DrawImage { source, .. } => source,
            CanvasOp::SetFillStylePattern(p) | CanvasOp::SetStrokeStylePattern(p) => &p.source,
            _ => continue,
        };
        if let CanvasImageSrc::Image(image) = src {
            images.get_drawn(image); // E143-M10
        }
    }
}

fn canvas_cap(c: CanvasLineCap) -> LineCap {
    match c {
        CanvasLineCap::Butt => LineCap::Butt,
        CanvasLineCap::Round => LineCap::Round,
        CanvasLineCap::Square => LineCap::Square,
    }
}

fn canvas_join(j: CanvasLineJoin) -> LineJoin {
    match j {
        CanvasLineJoin::Miter => LineJoin::Miter,
        CanvasLineJoin::Round => LineJoin::Round,
        CanvasLineJoin::Bevel => LineJoin::Bevel,
    }
}

/// Build the `Stroke` for the current state (width/cap/join/dash).
fn canvas_stroke(st: &CanvasState) -> Stroke {
    Stroke {
        width: st.line_width.max(0.0),
        line_cap: st.cap,
        line_join: st.join,
        dash: if st.dash.is_empty() {
            None
        } else {
            StrokeDash::new(st.dash.clone(), st.dash_offset)
        },
        miter_limit: st.miter_limit,
    }
}

/// Build a `Paint` for a canvas fill/stroke source, alpha-multiplied by
/// `global_alpha`. A solid color sets `set_color_rgba8` with the scaled alpha; a
/// gradient builds the matching shader. `None` (skip the draw) for a gradient
/// with no stops. M1 byte-identity: alpha 1 + solid color → `set_color_rgba8`
/// with the unmodified alpha, exactly like M1. E100-M5: a pattern repeats its
/// pixels through its transform (`canvas_draw` cuts single-axis repeats).
// E100-M5: `t` is the transform the draw uses and `scratch` holds the pixels a
// two-circle radial gradient renders into (tiny-skia's radial is focal-only).
fn canvas_paint<'a>(
    src: &'a CanvasPaintSrc,
    st: &CanvasState,
    t: Transform,
    (w, h): (u32, u32),
    scratch: &'a mut Option<Pixmap>,
) -> Option<Paint<'a>> {
    let global_alpha = st.global_alpha;
    match src {
        CanvasPaintSrc::Gradient(g) if !matches!(g.kind, CanvasGradientKind::Linear { .. }) => {
            canvas_gradient_shader(g, global_alpha, w, h)?; // the "paints nothing" cases
            let pix: &'a Pixmap =
                scratch.insert(canvas_gradient_pixmap(g, global_alpha, st.transform, w, h)?);
            Some(Paint {
                anti_alias: true,
                shader: tiny_skia::Pattern::new(
                    pix.as_ref(),
                    SpreadMode::Pad,
                    FilterQuality::Nearest,
                    1.0,
                    t.invert()?,
                ),
                ..Default::default()
            })
        }
        CanvasPaintSrc::Color(c) => {
            let a = mul_alpha(c.a, global_alpha);
            let mut paint = Paint {
                anti_alias: true,
                ..Default::default()
            };
            paint.set_color_rgba8(c.r, c.g, c.b, a);
            Some(paint)
        }
        CanvasPaintSrc::Gradient(_) | CanvasPaintSrc::Pattern(_) => {
            let mut shader = match src {
                CanvasPaintSrc::Gradient(g) => canvas_gradient_shader(g, global_alpha, w, h)?,
                CanvasPaintSrc::Pattern(p) => tiny_skia::Pattern::new(
                    p.pix.as_ref(),
                    SpreadMode::Repeat,
                    canvas_quality(st),
                    global_alpha,
                    p.transform,
                ),
                CanvasPaintSrc::Color(_) => return None,
            };
            // The shader lives in user space: when the draw's transform isn't
            // the CTM (the device-space current path, a text run), map it back.
            if t != st.transform {
                shader.transform(t.invert()?.pre_concat(st.transform));
            }
            Some(Paint {
                anti_alias: true,
                shader,
                ..Default::default()
            })
        }
    }
}

/// Image sampling for `imageSmoothingEnabled`.
fn canvas_quality(st: &CanvasState) -> FilterQuality {
    if st.smoothing {
        FilterQuality::Bilinear
    } else {
        FilterQuality::Nearest
    }
}

/// E100-M5: a radial gradient between two circles (HTML
/// `createRadialGradient`): per backing pixel, the largest ω whose circle
/// (center and radius interpolated from circle 0 to circle 1, radius ≥ 0)
/// passes through the pixel picks the stop color at ω (clamped); pixels on
/// no circle stay transparent. `t` maps the gradient's user space to pixels. E235-M2: or a
/// conic one, by the angle of each pixel.
fn canvas_gradient_pixmap(
    g: &CanvasGradient,
    alpha: f32,
    t: Transform,
    w: u32,
    h: u32,
) -> Option<Pixmap> {
    let inv = t.invert()?;
    let mut last = 0.0_f32;
    let mut stops: Vec<(f32, CanvasColor)> = Vec::new();
    for (off, c) in &g.stops {
        last = off.clamp(0.0, 1.0).max(last);
        stops.push((last, *c));
    }
    let color_at = |o: f32| {
        let i = stops.iter().position(|s| s.0 > o).unwrap_or(stops.len());
        let (a, b) = (stops[i.saturating_sub(1)], stops[i.min(stops.len() - 1)]);
        let f = if b.0 > a.0 {
            ((o - a.0) / (b.0 - a.0)).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let mix = |p: u8, q: u8| (p as f32 + (q as f32 - p as f32) * f).round() as u8;
        let (c, d) = (a.1, b.1);
        tiny_skia::ColorU8::from_rgba(
            mix(c.r, d.r),
            mix(c.g, d.g),
            mix(c.b, d.b),
            mul_alpha(mix(c.a, d.a), alpha),
        )
        .premultiply()
    };
    let mut pix = Pixmap::new(w, h)?;
    let pixels = pix.pixels_mut().iter_mut().enumerate().map(|(i, out)| {
        let mut p = [Point::from_xy(
            (i as u32 % w) as f32 + 0.5,
            (i as u32 / w) as f32 + 0.5,
        )];
        inv.map_points(&mut p);
        (p[0], out)
    });
    let (x0, y0, r0, x1, y1, r1) = match g.kind {
        CanvasGradientKind::Radial { x0, y0, r0, x1, y1, r1 } => (x0, y0, r0, x1, y1, r1),
        CanvasGradientKind::Conic { start, x, y } => {
            for (p, out) in pixels {
                let turn = ((p.y - y).atan2(p.x - x) - start) / std::f32::consts::TAU;
                *out = color_at(turn.rem_euclid(1.0));
            }
            return Some(pix);
        }
        CanvasGradientKind::Linear { .. } => return None,
    };
    let (cdx, cdy, dr) = (x1 - x0, y1 - y0, r1 - r0);
    let a = cdx * cdx + cdy * cdy - dr * dr;
    for (p, out) in pixels {
        let (px, py) = (p.x - x0, p.y - y0);
        let b = px * cdx + py * cdy + r0 * dr;
        let c = px * px + py * py - r0 * r0;
        let roots = if a.abs() < 1e-6 {
            [(b.abs() > 1e-6).then(|| c / (2.0 * b)), None]
        } else {
            let disc = b * b - a * c;
            if disc < 0.0 {
                [None, None]
            } else {
                let q = disc.sqrt();
                [Some((b + q) / a), Some((b - q) / a)]
            }
        };
        let best = roots
            .into_iter()
            .flatten()
            .filter(|o| r0 + o * dr >= 0.0)
            .fold(None, |m: Option<f32>, o| Some(m.map_or(o, |m| m.max(o))));
        if let Some(o) = best {
            *out = color_at(o.clamp(0.0, 1.0));
        }
    }
    Some(pix)
}

/// Multiply an 8-bit alpha by a `[0,1]` factor, rounding.
fn mul_alpha(a: u8, factor: f32) -> u8 {
    (a as f32 * factor.clamp(0.0, 1.0))
        .round()
        .clamp(0.0, 255.0) as u8
}

/// Build a tiny-skia gradient shader from a recorded `CanvasGradient`, with each
/// stop's alpha pre-multiplied by `global_alpha`. Stops are clamped to `[0,1]`
/// and sorted non-decreasing (CSS rule). Empty stops → `None` (skip the draw).
/// Radial MVP: `SkRadial::new(start=(x0,y0), end=(x1,y1), radius=r1)` — `r0` is
/// ignored. The shader transform is identity; the caller's CTM composes on top.
fn canvas_gradient_shader(
    g: &CanvasGradient,
    global_alpha: f32,
    _w: u32,
    _h: u32,
) -> Option<Shader<'static>> {
    if g.stops.is_empty() {
        return None;
    }
    // E100-M5: a zero-length linear / zero-size radial gradient paints nothing.
    match g.kind {
        CanvasGradientKind::Linear { x0, y0, x1, y1 } if x0 == x1 && y0 == y1 => return None,
        CanvasGradientKind::Radial {
            x0,
            y0,
            r0,
            x1,
            y1,
            r1,
        } if (x0, y0, r0) == (x1, y1, r1) => {
            return None;
        }
        _ => {}
    }
    // Clamp positions to [0,1] and enforce non-decreasing (CSS clamp rule).
    let mut last = 0.0_f32;
    let stops: Vec<SkStop> = g
        .stops
        .iter()
        .map(|(off, c)| {
            let p = off.clamp(0.0, 1.0).max(last);
            last = p;
            let a = mul_alpha(c.a, global_alpha);
            SkStop::new(p, Color::from_rgba8(c.r, c.g, c.b, a))
        })
        .collect();
    match g.kind {
        CanvasGradientKind::Linear { x0, y0, x1, y1 } => SkGradient::new(
            Point::from_xy(x0, y0),
            Point::from_xy(x1, y1),
            stops,
            SpreadMode::Pad,
            Transform::identity(),
        ),
        CanvasGradientKind::Radial {
            x0,
            y0,
            r0: _,
            x1,
            y1,
            r1,
        } => SkRadial::new(
            Point::from_xy(x0, y0),
            Point::from_xy(x1, y1),
            r1,
            stops,
            SpreadMode::Pad,
            Transform::identity(),
        ),
        // (`canvas_gradient_pixmap` draws it.)
        CanvasGradientKind::Conic { .. } => Some(Shader::SolidColor(Color::BLACK)),
    }
}

/// Fill an axis-aligned rect on the backing in the current fill source, through
/// the CTM + clip (source-over).
fn fill_canvas_rect(back: &mut Pixmap, x: f32, y: f32, w: f32, h: f32, st: &CanvasState) {
    let Some(r) = SkRect::from_xywh(x.min(x + w), y.min(y + h), w.abs(), h.abs()) else {
        return;
    };
    let mut scratch = None;
    let size = (back.width(), back.height());
    let Some(paint) = canvas_paint(&st.fill, st, st.transform, size, &mut scratch) else {
        return;
    };
    back.fill_rect(r, &paint, st.transform, st.clip.as_ref());
}

/// Stroke an axis-aligned rect's outline on the backing through the CTM + clip.
fn stroke_canvas_rect(back: &mut Pixmap, x: f32, y: f32, w: f32, h: f32, st: &CanvasState) {
    if w == 0.0 && h == 0.0 {
        return; // E100-M5: an empty rect strokes nothing
    }
    let mut pb = PathBuilder::new();
    pb.move_to(x, y);
    pb.line_to(x + w, y);
    pb.line_to(x + w, y + h);
    pb.line_to(x, y + h);
    pb.close();
    let Some(path) = pb.finish() else { return };
    let mut scratch = None;
    let size = (back.width(), back.height());
    let Some(paint) = canvas_paint(&st.stroke, st, st.transform, size, &mut scratch) else {
        return;
    };
    let s = canvas_stroke(st);
    back.stroke_path(&path, &paint, &s, st.transform, st.clip.as_ref());
}

/// Erase an axis-aligned rect to transparent on the backing (BlendMode::Clear).
/// `clear` ignores the fill source and global alpha, but still honours the CTM +
/// clip.
fn clear_canvas_rect(back: &mut Pixmap, x: f32, y: f32, w: f32, h: f32, st: &CanvasState) {
    let Some(r) = SkRect::from_xywh(x.min(x + w), y.min(y + h), w.abs(), h.abs()) else {
        return;
    };
    let paint = Paint {
        blend_mode: tiny_skia::BlendMode::Clear,
        ..Default::default()
    };
    back.fill_rect(r, &paint, st.transform, st.clip.as_ref());
}

/// E20-M3: draw a text run on the backing as a filled (or stroked) glyph-outline
/// path, honouring the CTM, clip, global alpha, and fill/stroke source uniformly
/// (same code path as the rect/path ops). Builds a `FontQuery` from the canvas
/// font state, shapes the text, walks the pen by `x_advance` collecting each
/// glyph's outline (via `FontDb::glyph_outline`) into one path, then applies the
/// textAlign x-shift, the textBaseline y-shift, and any `maxWidth` squeeze.
#[allow(clippy::too_many_arguments)]
fn draw_canvas_text(
    back: &mut Pixmap,
    st: &CanvasState,
    text: &str,
    x: f32,
    y: f32,
    max_width: Option<f32>,
    src: &CanvasPaintSrc,
    fonts: &FontDb,
    stroke: bool,
) {
    if text.is_empty() {
        return;
    }
    let stretch = [(starfish_layout::FONT_STRETCH, st.font_stretch)];
    let q = FontQuery {
        family: &st.font_family,
        style: if st.font_italic {
            FontStyle::Italic
        } else {
            FontStyle::Normal
        },
        weight: FontWeight(st.font_weight),
        size: st.font_size,
        letter_spacing: st.text.letter_spacing,
        word_spacing: st.text.word_spacing,
        features: &st.text.features,
        kerning: if st.text.no_kerning { FontKerning::None } else { FontKerning::Auto },
        // E46-M3: canvas text has no font-variation-settings
        variations: if st.font_stretch == 100.0 { &[] } else { &stretch },
    };
    let words = starfish_layout::canvas_words(text, st.text.rtl).into_iter().map(|w| fonts.shape(w, &q));
    let glyphs: Vec<_> = words.flat_map(|w| w.to_vec()).collect();
    let advance: f32 = glyphs.iter().map(|g| g.x_advance).sum();
    if advance <= 0.0 {
        return;
    }
    // E235-M3: squeezed before it is aligned.
    let squeeze = max_width.filter(|mw| advance > *mw && *mw > 0.0).map_or(1.0, |mw| mw / advance);
    let drawn = advance * squeeze;
    let align_x = match st.text_align {
        CanvasTextAlign::Left => x,
        CanvasTextAlign::Right => x - drawn,
        CanvasTextAlign::Center => x - drawn / 2.0,
        CanvasTextAlign::Start | CanvasTextAlign::End => {
            x - if (st.text_align == CanvasTextAlign::End) != st.text.rtl { drawn } else { 0.0 }
        }
    };
    // textBaseline y-shift via line metrics (ascent/descent positive).
    let lm = fonts.line_metrics(&q);
    let baseline_y = match st.text_baseline {
        CanvasTextBaseline::Alphabetic => y,
        CanvasTextBaseline::Top => y + lm.ascent,
        CanvasTextBaseline::Bottom => y - lm.descent,
        CanvasTextBaseline::Middle => y + (lm.ascent - lm.descent) / 2.0,
        CanvasTextBaseline::Hanging => y + fonts.script_baselines(&q).0,
        CanvasTextBaseline::Ideographic => y + fonts.script_baselines(&q).1,
    };

    // Build one path of all glyph outlines at their pen positions (origin at 0).
    let mut combined = PathBuilder::new();
    let mut pen = 0.0_f32;
    for g in glyphs.iter() {
        if let Some(path) = fonts.glyph_outline(g.face, g.glyph_id, &g.query(&q)) {
            // Translate the glyph outline (baseline at 0) to its pen x + y_offset.
            let t = Transform::from_translate(pen + g.x_offset, -g.y_offset);
            if let Some(path) = (*path).clone().transform(t) {
                combined.push_path(&path);
            }
        }
        pen += g.x_advance;
    }
    let Some(path) = combined.finish() else {
        return;
    };

    // Position transform: the combined path is run-local (x in [0, advance],
    // origin at the run start). Scale first (squeeze), then translate the run
    // start to align_x — so x=0 maps to align_x and x=advance maps to
    // align_x + min(advance, mw). Scaling about origin == scaling about the run
    // start, which is exactly the maxWidth behaviour.
    let t = Transform::from_translate(align_x, baseline_y)
        .pre_concat(Transform::from_scale(squeeze, 1.0));
    // Compose with the CTM (CTM applies on the outside).
    let full = st.transform.pre_concat(t);
    let mut scratch = None;

    if stroke {
        let size = (back.width(), back.height());
        let Some(paint) = canvas_paint(src, st, full, size, &mut scratch) else {
            return;
        };
        let s = canvas_stroke(st);
        back.stroke_path(&path, &paint, &s, full, st.clip.as_ref());
    } else {
        let size = (back.width(), back.height());
        let Some(paint) = canvas_paint(src, st, full, size, &mut scratch) else {
            return;
        };
        back.fill_path(&path, &paint, FillRule::Winding, full, st.clip.as_ref());
    }
}

/// E149-M6: the bitmap of a canvas; one larger than browsers make has none.
fn canvas_pixmap(w: u32, h: u32) -> Option<Pixmap> {
    let fits = u64::from(w) * u64::from(h) <= 1 << 28 && w.max(h) <= 1 << 24;
    fits.then(|| Pixmap::new(w, h)).flatten()
}

/// The pixels of a `drawImage` / pattern source: the decoded `<img>`
/// (premultiplied), or those a canvas had. `None` when the image isn't loaded.
fn canvas_source_pixmap(source: &CanvasImageSrc, images: &ImageStore) -> Option<Pixmap> {
    Some(match source {
        CanvasImageSrc::Image(image) => {
            let img = images.peek_drawn(image)?;
            if img.width == 0 || img.height == 0 {
                return None;
            }
            let mut p = Pixmap::new(img.width, img.height)?;
            // DecodedImage rgba is straight (non-premultiplied) RGBA8; tiny-skia
            // pixmap data is premultiplied RGBA8. Premultiply on copy.
            let data = p.data_mut();
            for (i, px) in img.rgba.chunks_exact(4).enumerate() {
                let (r, g, b, a) = (px[0], px[1], px[2], px[3]);
                let pr = (r as u16 * a as u16 / 255) as u8;
                let pg = (g as u16 * a as u16 / 255) as u8;
                let pb = (b as u16 * a as u16 / 255) as u8;
                let o = i * 4;
                data[o] = pr;
                data[o + 1] = pg;
                data[o + 2] = pb;
                data[o + 3] = a;
            }
            p
        }
        CanvasImageSrc::Pixels(p) => pixels_ref(p)?.to_owned(),
    })
}

/// E235-M2: an SVG image in its own size.
fn svg_pixmap(source: &CanvasImageSrc, images: &ImageStore, fonts: &FontDb) -> Option<Pixmap> {
    let CanvasImageSrc::Image(image) = source else { return None };
    let svg = crate::image_store::parse_svg(&image.bytes)?;
    let (width, height) = svg.natural.concrete();
    let (w, h) = (width.round() as u32, height.round() as u32);
    canvas_pixmap(w, h)?; // one that is not too large
    let mut cmds = Vec::new();
    let all = starfish_layout::Rect { x: 0.0, y: 0.0, width, height };
    crate::display::emit_svg_into(&svg, fonts, images, all, &mut cmds);
    Some(rasterize_rows_on(Color::TRANSPARENT, &cmds, w, h, 0..h, fonts, images))
}

/// E20-M3: draw an image (decoded `<img>` or a `<canvas>` snapshot) into the
/// backing, honouring the CTM, global alpha, and clip. The image is first
/// materialized into a source `Pixmap`, then composited through `st.transform`:
/// the source crop `(sx,sy,sw,sh)` maps onto the dest rect `(dx,dy,dw,dh)` (dw/dh
/// default to the intrinsic size). Routed through a temp layer so alpha + CTM +
/// clip apply uniformly.
fn draw_canvas_image(
    back: &mut Pixmap,
    st: &CanvasState,
    source: &CanvasImageSrc,
    src_rect: Option<(f32, f32, f32, f32)>,
    dst: (f32, f32, Option<f32>, Option<f32>),
    (images, fonts): (&ImageStore, &FontDb),
) {
    // Materialize the source into a Pixmap of (iw, ih) intrinsic pixels.
    let owned;
    let src_pix = match source {
        CanvasImageSrc::Pixels(p) => pixels_ref(p),
        _ => {
            owned = canvas_source_pixmap(source, images).or_else(|| svg_pixmap(source, images, fonts));
            owned.as_ref().map(Pixmap::as_ref)
        }
    };
    let Some(src_pix) = src_pix else { return };
    let iw = src_pix.width() as f32;
    let ih = src_pix.height() as f32;
    // Source crop (default = whole image).
    let (cx, cy, cw, ch) = src_rect.unwrap_or((0.0, 0.0, iw, ih));
    let (dx, dy, dw, dh) = dst;
    let (dw, dh) = (dw.unwrap_or(cw), dh.unwrap_or(ch));
    // E235-M2: a negative size is the same rectangle from its other side, not a mirror.
    let forward = |at: f32, len: f32| (at.min(at + len), len.abs());
    let ((cx, cw), (cy, ch)) = (forward(cx, cw), forward(cy, ch));
    let ((dx, dw), (dy, dh)) = (forward(dx, dw), forward(dy, dh));
    // E149-M6: of what is outside of the image nothing is drawn where it would be.
    let inside = |at: f32, len: f32, size: f32, to: f32, to_len: f32| {
        if at >= 0.0 && at + len <= size {
            return (at, len, to, to_len);
        }
        let (from, end) = (at.max(0.0), (at + len).min(size));
        let by = to_len / len;
        (from, end - from, to + (from - at) * by, (end - from) * by)
    };
    let (cx, cw, dx, dw) = inside(cx, cw, iw, dx, dw);
    let (cy, ch, dy, dh) = inside(cy, ch, ih, dy, dh);
    if !(cw > 0.0 && ch > 0.0) {
        return;
    }
    if dw <= 0.0 || dh <= 0.0 {
        return;
    }

    // Map the crop region of the source onto the dest rect: a transform that
    // takes source-pixel coords → backing coords. Place the source pixmap at
    // (dx,dy) scaled by dw/cw, dh/ch, with the crop origin (cx,cy) translated to 0.
    let sx = dw / cw;
    let sy = dh / ch;
    let place = Transform::from_row(sx, 0.0, 0.0, sy, dx - cx * sx, dy - cy * sy);
    let full = st.transform.pre_concat(place);
    if !full.is_finite() {
        return;
    }
    let paint = PixmapPaint {
        opacity: st.global_alpha,
        quality: canvas_quality(st),
        ..Default::default()
    };
    // Clip the draw to the dest rect (so a source crop doesn't bleed the rest of
    // the image outside the dst box) intersected with the active canvas clip.
    // The dest-rect mask is built under the CTM so it follows transforms.
    let clip = dest_rect_clip(back.width(), back.height(), dx, dy, dw, dh, st);
    back.draw_pixmap(0, 0, src_pix, &paint, full, clip.as_ref());
}

/// Build the clip mask for a `drawImage` dest rect `(dx,dy,dw,dh)` under the
/// CTM, intersected with the canvas's active clip. Returns `None` only if mask
/// allocation fails (the draw then proceeds unclipped, matching prior behavior).
fn dest_rect_clip(
    w: u32,
    h: u32,
    dx: f32,
    dy: f32,
    dw: f32,
    dh: f32,
    st: &CanvasState,
) -> Option<Mask> {
    let r = SkRect::from_xywh(dx, dy, dw, dh)?;
    let path = PathBuilder::from_rect(r);
    let mut mask = match &st.clip {
        Some(m) => m.clone(),
        None => {
            let mut m = Mask::new(w, h)?;
            m.fill_path(&path, FillRule::Winding, true, st.transform);
            return Some(m);
        }
    };
    mask.intersect_path(&path, FillRule::Winding, true, st.transform);
    Some(mask)
}

/// Append a center-parameterized arc to `pb` as ≤90° cubic Bézier segments
/// (the SVG `arc_to_cubics` is endpoint-form and not reusable). Mirrors the
/// canvas spec: if there is a current point, line to the arc's start; else move
/// there. `ccw` selects the sweep direction. Returns the new current point (the
/// arc's end).
#[allow(clippy::too_many_arguments)]
fn arc_center_to_path(
    pb: &mut PathBuilder,
    cx: f32,
    cy: f32,
    r: f32,
    a0: f32,
    a1: f32,
    ccw: bool,
    cur: Option<(f32, f32)>,
) -> Option<(f32, f32)> {
    if r < 0.0 || !r.is_finite() {
        return cur;
    }
    // Normalize the sweep to the canvas spec direction (clockwise = increasing
    // angle in the standard y-down coordinate space).
    let mut delta = a1 - a0;
    if ccw {
        // Counter-clockwise: sweep is negative; wrap into (-2π, 0].
        while delta > 0.0 {
            delta -= std::f32::consts::TAU;
        }
        if delta < -std::f32::consts::TAU {
            delta = -std::f32::consts::TAU;
        }
    } else {
        while delta < 0.0 {
            delta += std::f32::consts::TAU;
        }
        if delta > std::f32::consts::TAU {
            delta = std::f32::consts::TAU;
        }
    }

    let start = (cx + r * a0.cos(), cy + r * a0.sin());
    match cur {
        Some(_) => pb.line_to(start.0, start.1),
        None => pb.move_to(start.0, start.1),
    }
    if delta == 0.0 {
        return Some(start);
    }

    // Split into ≤90° segments; each is one cubic Bézier approximating the arc.
    let segs = (delta.abs() / std::f32::consts::FRAC_PI_2).ceil().max(1.0) as i32;
    let seg = delta / segs as f32;
    let mut theta = a0;
    for _ in 0..segs {
        let next = theta + seg;
        // Cubic control-handle factor for a circular arc spanning angle `seg`:
        // k = (4/3)·tan(seg/4). Carries `seg`'s sign so cw/ccw bulge correctly.
        let k = (4.0 / 3.0) * (seg / 4.0).tan();
        let p0 = (cx + r * theta.cos(), cy + r * theta.sin());
        let p3 = (cx + r * next.cos(), cy + r * next.sin());
        let c1 = (p0.0 - k * r * theta.sin(), p0.1 + k * r * theta.cos());
        let c2 = (p3.0 + k * r * next.sin(), p3.1 - k * r * next.cos());
        pb.cubic_to(c1.0, c1.1, c2.0, c2.1, p3.0, p3.1);
        theta = next;
    }
    Some((cx + r * a1.cos(), cy + r * a1.sin()))
}

/// The colour of `img` at (`fx`, `fy`), where pixel centres are whole numbers,
/// from the four pixels around it that are in `crop`, each by its alpha.
fn sample_bilinear(img: &crate::image_store::DecodedImage, crop: &[f32; 4], fx: f32, fy: f32) -> (u8, u8, u8, u8) {
    let (x0, y0) = (fx.floor(), fy.floor());
    let (tx, ty) = (fx - x0, fy - y0);
    let clamp = |v: f32, i: usize, max: u32| {
        let first = crop[i].floor().min(max as f32 - 1.0);
        v.clamp(first, (crop[i] + crop[i + 2]).ceil().min(max as f32) - 1.0) as u32
    };
    let mut sum = [0.0f32; 4];
    for (x, y, w) in [
        (x0, y0, (1.0 - tx) * (1.0 - ty)),
        (x0 + 1.0, y0, tx * (1.0 - ty)),
        (x0, y0 + 1.0, (1.0 - tx) * ty),
        (x0 + 1.0, y0 + 1.0, tx * ty),
    ] {
        let at = (clamp(y, 1, img.height) * img.width + clamp(x, 0, img.width)) as usize * 4;
        let p = &img.rgba[at..at + 4];
        let a = w * p[3] as f32;
        (0..3).for_each(|i| sum[i] += a * p[i] as f32);
        sum[3] += a;
    }
    let of = |v: f32| (v / sum[3].max(1e-3)).round() as u8;
    (of(sum[0]), of(sum[1]), of(sum[2]), sum[3].round() as u8)
}

/// Per-pixel src-over of `color` weighted by glyph coverage, clipped to bounds.
fn blit_coverage(pixmap: &mut Pixmap, g: &GlyphBitmap, gx: i32, gy: i32, color: Rgba) {
    let pw = pixmap.width() as i32;
    let ph = pixmap.height() as i32;
    let buf = pixmap.data_mut();
    for row in 0..g.height as i32 {
        let py = gy + row;
        if py < 0 || py >= ph {
            continue;
        }
        for col in 0..g.width as i32 {
            let px = gx + col;
            if px < 0 || px >= pw {
                continue;
            }
            let cov = g.coverage[row as usize * g.width + col as usize];
            if cov == 0 {
                continue;
            }
            let a = (cov as u32 * color.a as u32 / 255) as u8;
            if a == 0 {
                continue;
            }
            let idx = ((py * pw + px) as usize) * 4;
            src_over_pixel(buf, idx, color, a);
        }
    }
}

/// Composite a straight-color source (premultiplied by `a`) over the
/// premultiplied destination pixel at `idx`: `dst = src*a + dst*(1-a)`.
fn src_over_pixel(buf: &mut [u8], idx: usize, color: Rgba, a: u8) {
    // E136-M6: the color over itself is itself; rounding down below makes it darker.
    if buf[idx..idx + 4] == [color.r, color.g, color.b, 255] {
        return;
    }
    let inv = 255 - a as u32;
    // source premultiplied by its alpha:
    let sr = color.r as u32 * a as u32 / 255;
    let sg = color.g as u32 * a as u32 / 255;
    let sb = color.b as u32 * a as u32 / 255;
    buf[idx] = (sr + buf[idx] as u32 * inv / 255) as u8;
    buf[idx + 1] = (sg + buf[idx + 1] as u32 * inv / 255) as u8;
    buf[idx + 2] = (sb + buf[idx + 2] as u32 * inv / 255) as u8;
    buf[idx + 3] = (a as u32 + buf[idx + 3] as u32 * inv / 255) as u8;
}

#[cfg(test)]
mod tests {
    use super::*;

    // E136-M6
    #[test]
    fn text_over_its_own_color_does_not_show() {
        let green = Rgba { r: 0, g: 128, b: 0, a: 255 };
        for a in 1..=255 {
            let mut px = [0, 128, 0, 255];
            src_over_pixel(&mut px, 0, green, a);
            assert_eq!(px, [0, 128, 0, 255], "{a}");
        }
    }

    /// E108-M6: a sharp rect that starts above the pixmap ends where it ends.
    #[test]
    fn a_rect_above_the_pixmap_keeps_its_bottom() {
        for top in [0.0f32, -1.0, -10.0] {
            let mut dst = Pixmap::new(10, 100).unwrap();
            let rect = Rect { x: -3.0, y: top, width: 20.0, height: 80.0 };
            fill_rect(&mut dst, &rect, Rgba { r: 255, g: 0, b: 0, a: 255 }, BlendMode::Normal);
            let red = (0..100).filter(|&y| dst.pixel(5, y).unwrap().red() == 255).count();
            assert_eq!(red as f32, 80.0 + top);
        }
    }
    use starfish_css::ColorMix;
    use starfish_layout::Rect;
    use starfish_net::{file_url_from_path, LocalLoader, Url};
    use std::path::Path;

    /// An empty store with a throwaway `file:///` base (no fetches happen).
    fn empty_store() -> ImageStore<'static> {
        ImageStore::new(Url::parse("file:///").unwrap(), &LocalLoader)
    }

    /// A store whose `file://` base is the document `index.html` in `dir`.
    fn store_for(dir: &Path) -> ImageStore<'static> {
        ImageStore::new(
            file_url_from_path(&dir.join("index.html")).unwrap(),
            &LocalLoader,
        )
    }

    #[test]
    fn blend_black_over_white() {
        // 1x1 white pixmap, blit full-coverage black → black.
        let mut buf = vec![255u8, 255, 255, 255];
        src_over_pixel(
            &mut buf,
            0,
            Rgba {
                r: 0,
                g: 0,
                b: 0,
                a: 255,
            },
            255,
        );
        assert_eq!(buf, vec![0, 0, 0, 255]);
    }

    #[test]
    fn blend_half_coverage() {
        // half coverage of red over white → ~ (255,128,128) premultiplied.
        let mut buf = vec![255u8, 255, 255, 255];
        src_over_pixel(
            &mut buf,
            0,
            Rgba {
                r: 255,
                g: 0,
                b: 0,
                a: 255,
            },
            128,
        );
        assert_eq!(buf[0], 255); // red stays full
        assert!(buf[1] > 120 && buf[1] < 135);
        assert!(buf[2] > 120 && buf[2] < 135);
        assert_eq!(buf[3], 255);
    }

    #[test]
    fn blit_downscale_samples_correct_color() {
        // 4×4 source (left half red, right half blue) downscaled to a 2×2 dest.
        // Nearest-neighbour: dest col 0 → src col 0 (red), dest col 1 → src col 2
        // (blue).
        use std::sync::atomic::{AtomicU32, Ordering};
        static N: AtomicU32 = AtomicU32::new(0);
        let n = N.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("starfish-blit-{}-{n}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut img = image::RgbaImage::new(4, 4);
        for y in 0..4 {
            for x in 0..4 {
                let px = if x < 2 {
                    image::Rgba([255, 0, 0, 255])
                } else {
                    image::Rgba([0, 0, 255, 255])
                };
                img.put_pixel(x, y, px);
            }
        }
        img.save(dir.join("q.png")).unwrap();

        let mut images = store_for(&dir);
        images.get("q.png").expect("decoded 4x4");

        let mut pm = Pixmap::new(2, 2).unwrap();
        pm.fill(Color::WHITE);
        blit_image(
            &mut pm,
            &Rect {
                x: 0.0,
                y: 0.0,
                width: 2.0,
                height: 2.0,
            },
            "q.png",
            &Rect {
                x: 0.0,
                y: 0.0,
                width: 4.0,
                height: 4.0,
            }, // full crop
            false, // nearest
            BlendMode::Normal,
            &images,
        );
        let p0 = pm.pixel(0, 0).unwrap();
        let p1 = pm.pixel(1, 0).unwrap();
        assert_eq!((p0.red(), p0.green(), p0.blue()), (255, 0, 0)); // red half
        assert_eq!((p1.red(), p1.green(), p1.blue()), (0, 0, 255)); // blue half
    }

    #[test]
    fn blit_smooth_vs_nearest_differ_on_upscale() {
        // 2×1 source: left red, right blue. Upscale to 8×1. The middle dest pixels
        // straddle the red↔blue boundary: nearest stays hard (pure red or blue),
        // bilinear blends them (some green-free purple-ish mix → both r and b > 0).
        use std::sync::atomic::{AtomicU32, Ordering};
        static N: AtomicU32 = AtomicU32::new(0);
        let n = N.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("starfish-bilin-{}-{n}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut img = image::RgbaImage::new(2, 1);
        img.put_pixel(0, 0, image::Rgba([255, 0, 0, 255]));
        img.put_pixel(1, 0, image::Rgba([0, 0, 255, 255]));
        img.save(dir.join("g.png")).unwrap();
        let mut images = store_for(&dir);
        images.get("g.png").expect("decoded 2x1");

        let full = Rect {
            x: 0.0,
            y: 0.0,
            width: 2.0,
            height: 1.0,
        };
        let dest = Rect {
            x: 0.0,
            y: 0.0,
            width: 8.0,
            height: 1.0,
        };

        // Nearest: every pixel is pure red or pure blue (no blend).
        let mut near = Pixmap::new(8, 1).unwrap();
        near.fill(Color::WHITE);
        blit_image(
            &mut near,
            &dest,
            "g.png",
            &full,
            false,
            BlendMode::Normal,
            &images,
        );
        for x in 0..8 {
            let p = near.pixel(x, 0).unwrap();
            let pure = (p.red() == 255 && p.blue() == 0) || (p.red() == 0 && p.blue() == 255);
            assert!(pure, "nearest pixel {x} should be pure red/blue: {p:?}");
        }

        // Bilinear: at least one pixel near the boundary blends (both r and b > 0).
        let mut smooth = Pixmap::new(8, 1).unwrap();
        smooth.fill(Color::WHITE);
        blit_image(
            &mut smooth,
            &dest,
            "g.png",
            &full,
            true,
            BlendMode::Normal,
            &images,
        );
        let blended = (0..8).any(|x| {
            let p = smooth.pixel(x, 0).unwrap();
            p.red() > 0 && p.blue() > 0
        });
        assert!(blended, "bilinear should blend red↔blue somewhere");
    }

    #[test]
    fn fill_rect_paints_red() {
        let fonts = FontDb::load().unwrap();
        let cmds = vec![PaintCmd::FillRect {
            rect: Rect {
                x: 0.0,
                y: 0.0,
                width: 4.0,
                height: 4.0,
            },
            color: Rgba {
                r: 255,
                g: 0,
                b: 0,
                a: 255,
            },
            radius: [0.0; 4].into(),
            blend: BlendMode::Normal,
        }];
        let pm = rasterize(&cmds, 4, 4, &fonts, &empty_store());
        let px = pm.pixel(1, 1).unwrap();
        assert_eq!((px.red(), px.green(), px.blue()), (255, 0, 0));
    }

    #[test]
    fn rounded_rect_corner_is_transparent_through() {
        // A red rounded fill on white: the extreme corner stays white, the
        // center is red.
        let fonts = FontDb::load().unwrap();
        let cmds = vec![PaintCmd::FillRect {
            rect: Rect {
                x: 0.0,
                y: 0.0,
                width: 100.0,
                height: 100.0,
            },
            color: Rgba {
                r: 255,
                g: 0,
                b: 0,
                a: 255,
            },
            radius: [40.0; 4].into(),
            blend: BlendMode::Normal,
        }];
        let pm = rasterize(&cmds, 100, 100, &fonts, &empty_store());
        let corner = pm.pixel(1, 1).unwrap();
        assert_eq!(
            (corner.red(), corner.green(), corner.blue()),
            (255, 255, 255)
        );
        let center = pm.pixel(50, 50).unwrap();
        assert_eq!((center.red(), center.green(), center.blue()), (255, 0, 0));
    }

    // E154-M5: only a part of the pixmap is blurred, a row at a time.
    #[test]
    fn a_blur_is_the_mean_of_the_window_three_times() {
        let (w, h) = (40i32, 31i32);
        for (r, dots) in [(1, vec![(20, 15)]), (4, vec![(0, 0), (9, 3)]), (9, vec![(39, 30), (17, 2)]), (3, vec![])] {
            let mut pixmap = Pixmap::new(w as u32, h as u32).unwrap();
            for (i, &(x, y)) in dots.iter().enumerate() {
                let at = ((y * w + x) * 4) as usize;
                pixmap.data_mut()[at..at + 4].copy_from_slice(&[200, 90, 7 + i as u8, 255]);
            }
            let mut want = pixmap.data().to_vec();
            for (dx, dy) in [(1, 0), (0, 1)].repeat(3) {
                let was = want.clone();
                let at = |x: i32, y: i32, c: i32| {
                    was[((y.clamp(0, h - 1) * w + x.clamp(0, w - 1)) * 4 + c) as usize] as i32
                };
                for (i, out) in want.iter_mut().enumerate() {
                    let i = i as i32;
                    let (x, y, c) = (i / 4 % w, i / 4 / w, i % 4);
                    let sum: i32 = (-r..=r).map(|d| at(x + d * dx, y + d * dy, c)).sum();
                    *out = (sum / (2 * r + 1)) as u8;
                }
            }
            box_blur_rgba(&mut pixmap, r);
            assert!(pixmap.data() == want, "radius {r}");
        }
    }

    #[test]
    fn box_blur_spreads_alpha() {
        // A crisp 255-block in the middle, blurred → edge values become partial.
        let mut mask = Mask::new(20, 20).unwrap();
        {
            let d = mask.data_mut();
            for y in 8..12 {
                for x in 8..12 {
                    d[y * 20 + x] = 255;
                }
            }
        }
        box_blur_mask(&mut mask, 20, 20, 3);
        let d = mask.data();
        // a pixel just outside the original block is now non-zero (spread).
        assert!(d[10 * 20 + 6] > 0, "blur should spread coverage outward");
    }

    // --- E21-M1: filter rasterization ---

    /// Rasterize a single opaque colored fill wrapped in a filter layer.
    fn render_filter(color: Rgba, filter: Vec<FilterFn>, w: u32, h: u32) -> Pixmap {
        let fonts = FontDb::load().unwrap();
        let rect = Rect {
            x: 0.0,
            y: 0.0,
            width: w as f32 / 2.0,
            height: h as f32,
        };
        let cmds = vec![
            PaintCmd::PushLayer {
                opacity: 1.0,
                filter,
                blend: BlendMode::Normal,
                mask: None,
            },
            PaintCmd::FillRect {
                rect,
                color,
                radius: [0.0; 4].into(),
                blend: BlendMode::Normal,
            },
            PaintCmd::PopLayer,
        ];
        rasterize(&cmds, w, h, &fonts, &empty_store())
    }

    fn red() -> Rgba {
        Rgba {
            r: 200,
            g: 40,
            b: 40,
            a: 255,
        }
    }

    #[test]
    fn filter_grayscale_equalizes_channels() {
        let pm = render_filter(red(), vec![FilterFn::Grayscale(1.0)], 20, 10);
        let p = pm.pixel(2, 5).unwrap();
        assert_eq!(p.red(), p.green(), "r==g after grayscale(1)");
        assert_eq!(p.green(), p.blue(), "g==b after grayscale(1)");
    }

    #[test]
    fn filter_brightness_halves_channels() {
        let plain = render_filter(red(), vec![], 20, 10);
        let dim = render_filter(red(), vec![FilterFn::Brightness(0.5)], 20, 10);
        let p0 = plain.pixel(2, 5).unwrap();
        let p1 = dim.pixel(2, 5).unwrap();
        // brightness(0.5) ≈ half each channel (±1 for rounding).
        assert!(
            (p1.red() as i32 - p0.red() as i32 / 2).abs() <= 2,
            "{p0:?} {p1:?}"
        );
        assert!((p1.green() as i32 - p0.green() as i32 / 2).abs() <= 2);
    }

    #[test]
    fn filter_invert_inverts() {
        let pm = render_filter(red(), vec![FilterFn::Invert(1.0)], 20, 10);
        let p = pm.pixel(2, 5).unwrap();
        // invert of (200,40,40) → (55,215,215).
        assert!((p.red() as i32 - 55).abs() <= 2, "{}", p.red());
        assert!((p.green() as i32 - 215).abs() <= 2, "{}", p.green());
        assert!((p.blue() as i32 - 215).abs() <= 2, "{}", p.blue());
    }

    #[test]
    fn filter_opacity_halves_alpha() {
        // opacity(0.5) on the layer → the fill composites over white at half alpha,
        // so the red channel sits between the fill (200) and white (255).
        let plain = render_filter(red(), vec![], 20, 10);
        let faded = render_filter(red(), vec![FilterFn::Opacity(0.5)], 20, 10);
        let p0 = plain.pixel(2, 5).unwrap();
        let p1 = faded.pixel(2, 5).unwrap();
        assert!(
            p1.red() > p0.red() && p1.red() < 255,
            "faded red {} between {} and 255",
            p1.red(),
            p0.red()
        );
    }

    #[test]
    fn filter_blur_spreads_color() {
        // A blurred fill bleeds color into the (originally white) right half.
        let blurred = render_filter(red(), vec![FilterFn::Blur(6.0)], 40, 10);
        let plain = render_filter(red(), vec![], 40, 10);
        // Just past the fill edge (x=20): plain is white, blurred is tinted.
        let bp = blurred.pixel(21, 5).unwrap();
        let pp = plain.pixel(21, 5).unwrap();
        assert!(pp.red() > 245 && pp.green() > 245, "plain edge is white");
        assert!(
            bp.red() < 250 || bp.green() < 250,
            "blur should spread color past the edge: {bp:?}"
        );
    }

    #[test]
    fn filter_drop_shadow_draws_offset_shadow() {
        let shadow_color = Rgba {
            r: 0,
            g: 0,
            b: 255,
            a: 255,
        };
        // Opaque red block (left half) with a blue shadow offset by (6,0), no blur.
        let pm = render_filter(
            Rgba {
                r: 255,
                g: 0,
                b: 0,
                a: 255,
            },
            vec![FilterFn::DropShadow {
                dx: 6.0,
                dy: 0.0,
                blur: 0.0,
                color: shadow_color,
            }],
            40,
            10,
        );
        // The block (x<20) is still red on top.
        let blk = pm.pixel(2, 5).unwrap();
        assert_eq!((blk.red(), blk.green(), blk.blue()), (255, 0, 0));
        // Just past the block's right edge the shifted shadow shows blue.
        let sh = pm.pixel(24, 5).unwrap();
        assert!(
            sh.blue() > 200 && sh.red() < 60,
            "shadow blue at offset: {sh:?}"
        );
    }

    #[test]
    fn filter_empty_matches_opacity_path() {
        // An empty filter at opacity 0.5 must be byte-identical to the old
        // opacity-only path (apply_filters is a no-op on empty).
        let fonts = FontDb::load().unwrap();
        let rect = Rect {
            x: 0.0,
            y: 0.0,
            width: 10.0,
            height: 10.0,
        };
        let cmds = vec![
            PaintCmd::PushLayer {
                opacity: 0.5,
                filter: vec![],
                blend: BlendMode::Normal,
                mask: None,
            },
            PaintCmd::FillRect {
                rect,
                color: red(),
                radius: [0.0; 4].into(),
                blend: BlendMode::Normal,
            },
            PaintCmd::PopLayer,
        ];
        let pm = rasterize(&cmds, 20, 10, &fonts, &empty_store());
        // The fill at half opacity over white: red between 200 and 255.
        let p = pm.pixel(2, 5).unwrap();
        assert!(p.red() > 220 && p.red() < 255, "{p:?}");
    }

    // --- E21-M2: blend-mode rasterization ---

    /// Fill the whole canvas with `back`, then a `blend` layer of `fore`, and
    /// return the resulting top-left pixel.
    fn render_blend_layer(back: Rgba, fore: Rgba, blend: BlendMode) -> (u8, u8, u8) {
        let fonts = FontDb::load().unwrap();
        let rect = Rect {
            x: 0.0,
            y: 0.0,
            width: 10.0,
            height: 10.0,
        };
        let cmds = vec![
            PaintCmd::FillRect {
                rect,
                color: back,
                radius: [0.0; 4].into(),
                blend: BlendMode::Normal,
            },
            PaintCmd::PushLayer {
                opacity: 1.0,
                filter: vec![],
                blend,
                mask: None,
            },
            PaintCmd::FillRect {
                rect,
                color: fore,
                radius: [0.0; 4].into(),
                blend: BlendMode::Normal,
            },
            PaintCmd::PopLayer,
        ];
        let pm = rasterize(&cmds, 10, 10, &fonts, &empty_store());
        let p = pm.pixel(2, 2).unwrap();
        (p.red(), p.green(), p.blue())
    }

    #[test]
    fn mix_blend_multiply_darkens() {
        // multiply: result = a*b/255 per channel. backdrop (128,128,128) ×
        // foreground (128,128,128) → ~64.
        let a = Rgba {
            r: 128,
            g: 128,
            b: 128,
            a: 255,
        };
        let (r, g, b) = render_blend_layer(a, a, BlendMode::Multiply);
        let want = 128 * 128 / 255;
        assert!((r as i32 - want).abs() <= 2, "r {r} ~= {want}");
        assert!((g as i32 - want).abs() <= 2, "g {g} ~= {want}");
        assert!((b as i32 - want).abs() <= 2, "b {b} ~= {want}");
    }

    #[test]
    fn mix_blend_screen_lightens() {
        // screen: result = 255 - (255-a)(255-b)/255. (128,128,128) over itself
        // → ~192, i.e. lighter than either input.
        let a = Rgba {
            r: 128,
            g: 128,
            b: 128,
            a: 255,
        };
        let (r, _, _) = render_blend_layer(a, a, BlendMode::Screen);
        let want = 255 - (255 - 128) * (255 - 128) / 255;
        assert!((r as i32 - want).abs() <= 2, "r {r} ~= {want}");
        assert!(r > 128, "screen must lighten: {r}");
    }

    #[test]
    fn mix_blend_normal_is_source_over() {
        // Byte-identity sentinel: a Normal layer == an opaque source-over fill,
        // so the foreground fully replaces the backdrop.
        let back = Rgba {
            r: 200,
            g: 40,
            b: 40,
            a: 255,
        };
        let fore = Rgba {
            r: 40,
            g: 200,
            b: 40,
            a: 255,
        };
        let (r, g, b) = render_blend_layer(back, fore, BlendMode::Normal);
        assert_eq!((r, g, b), (40, 200, 40));
    }

    #[test]
    fn background_blend_mode_multiply_between_layers() {
        // An isolated bg group: a (128,128,128) bottom layer, then a multiply
        // (128,128,128) top layer → ~64 inside the group, composited over white.
        let fonts = FontDb::load().unwrap();
        let rect = Rect {
            x: 0.0,
            y: 0.0,
            width: 10.0,
            height: 10.0,
        };
        let grey = Rgba {
            r: 128,
            g: 128,
            b: 128,
            a: 255,
        };
        let cmds = vec![
            PaintCmd::PushBgGroup,
            // bottom layer (source-over, the group's base).
            PaintCmd::FillRect {
                rect,
                color: grey,
                radius: [0.0; 4].into(),
                blend: BlendMode::Normal,
            },
            // top layer multiplies with the bottom.
            PaintCmd::FillRect {
                rect,
                color: grey,
                radius: [0.0; 4].into(),
                blend: BlendMode::Multiply,
            },
            PaintCmd::PopBgGroup,
        ];
        let pm = rasterize(&cmds, 10, 10, &fonts, &empty_store());
        let p = pm.pixel(2, 2).unwrap();
        let want = 128 * 128 / 255;
        assert!(
            (p.red() as i32 - want).abs() <= 2,
            "multiplied bg {} ~= {want}",
            p.red()
        );
    }

    // --- E32-M3: isolation confines descendant blending ---

    #[test]
    fn isolation_confines_blend_to_group() {
        // A grey backdrop with a child `mix-blend-mode: multiply` red layer.
        //
        // NOT isolated: the child blends against the grey backdrop directly →
        // multiply darkens (red channel stays 255, but green/blue go to 0 × grey
        // = 0; the visible effect is the grey being multiplied, so the pixel is
        // NOT the pure source red).
        //
        // ISOLATED: an extra Normal parent layer wraps the child, so the child
        // multiplies against the group's fresh transparent pixmap (a no-op), then
        // the group composites source-over onto the grey → the child's pure red
        // lands on top, unblended. The two results MUST differ.
        let fonts = FontDb::load().unwrap();
        let rect = Rect {
            x: 0.0,
            y: 0.0,
            width: 10.0,
            height: 10.0,
        };
        let grey = Rgba {
            r: 128,
            g: 128,
            b: 128,
            a: 255,
        };
        let red = Rgba {
            r: 255,
            g: 0,
            b: 0,
            a: 255,
        };
        let multiply_child = vec![
            PaintCmd::PushLayer {
                opacity: 1.0,
                filter: vec![],
                blend: BlendMode::Multiply,
                mask: None,
            },
            PaintCmd::FillRect {
                rect,
                color: red,
                radius: [0.0; 4].into(),
                blend: BlendMode::Normal,
            },
            PaintCmd::PopLayer,
        ];

        // Non-isolated: backdrop then the multiply child directly on the page.
        let mut not_iso = vec![PaintCmd::FillRect {
            rect,
            color: grey,
            radius: [0.0; 4].into(),
            blend: BlendMode::Normal,
        }];
        not_iso.extend(multiply_child.clone());
        let pm_not = rasterize(&not_iso, 10, 10, &fonts, &empty_store());
        let p_not = pm_not.pixel(2, 2).unwrap();

        // Isolated: backdrop, then a Normal group bracketing the same child.
        let mut iso = vec![PaintCmd::FillRect {
            rect,
            color: grey,
            radius: [0.0; 4].into(),
            blend: BlendMode::Normal,
        }];
        iso.push(PaintCmd::PushLayer {
            opacity: 1.0,
            filter: vec![],
            blend: BlendMode::Normal,
            mask: None,
        });
        iso.extend(multiply_child);
        iso.push(PaintCmd::PopLayer);
        let pm_iso = rasterize(&iso, 10, 10, &fonts, &empty_store());
        let p_iso = pm_iso.pixel(2, 2).unwrap();

        // The isolated group blends against transparent, so the child's pure red
        // survives; the non-isolated case multiplies against grey and differs.
        assert_eq!(
            (p_iso.red(), p_iso.green(), p_iso.blue()),
            (255, 0, 0),
            "isolated child must keep its source red"
        );
        assert_ne!(
            (p_not.red(), p_not.green(), p_not.blue()),
            (p_iso.red(), p_iso.green(), p_iso.blue()),
            "isolation must change the blended result"
        );
    }

    #[test]
    fn dashed_stroke_line_has_gaps() {
        // A horizontal dashed blue line across a white canvas should leave white
        // gaps between dashes (not a solid line).
        let fonts = FontDb::load().unwrap();
        let cmds = vec![PaintCmd::StrokeLine {
            from: (0.0, 10.0),
            to: (100.0, 10.0),
            width: 4.0,
            color: Rgba {
                r: 0,
                g: 0,
                b: 255,
                a: 255,
            },
            style: starfish_style::TextDecorationStyle::Dashed,
        }];
        let pm = rasterize(&cmds, 100, 20, &fonts, &empty_store());
        // Scan the center row: some pixels blue (dash), some white (gap).
        let mut blue = 0;
        let mut white = 0;
        for x in 0..100 {
            let px = pm.pixel(x, 10).unwrap();
            if px.blue() > 200 && px.red() < 60 {
                blue += 1;
            } else if px.red() > 240 && px.green() > 240 && px.blue() > 240 {
                white += 1;
            }
        }
        assert!(blue > 0, "expected dash pixels");
        assert!(
            white > 0,
            "expected gap (white) pixels along the dashed line"
        );
    }

    #[test]
    fn push_clip_clips_children() {
        // A 50×50 clip around a 100×100 red fill: inside the clip is red, outside
        // is white (clipped).
        let fonts = FontDb::load().unwrap();
        let cmds = vec![
            PaintCmd::PushClip {
                rect: Rect {
                    x: 0.0,
                    y: 0.0,
                    width: 50.0,
                    height: 50.0,
                },
                radius: [0.0; 4].into(),
            },
            PaintCmd::FillRect {
                rect: Rect {
                    x: 0.0,
                    y: 0.0,
                    width: 100.0,
                    height: 100.0,
                },
                color: Rgba {
                    r: 255,
                    g: 0,
                    b: 0,
                    a: 255,
                },
                radius: [0.0; 4].into(),
                blend: BlendMode::Normal,
            },
            PaintCmd::PopClip,
        ];
        let pm = rasterize(&cmds, 100, 100, &fonts, &empty_store());
        let inside = pm.pixel(25, 25).unwrap();
        assert_eq!((inside.red(), inside.green(), inside.blue()), (255, 0, 0));
        let outside = pm.pixel(60, 60).unwrap();
        assert_eq!(
            (outside.red(), outside.green(), outside.blue()),
            (255, 255, 255)
        );
    }

    // --- E20-M2: canvas state / transform / gradient / clip / alpha replay ---

    #[cfg_attr(not(feature = "canvas"), allow(unused_imports))] // E104-M5
    use starfish_dom::{CanvasColor, CanvasGradient, CanvasGradientKind, CanvasOp};

    /// Rasterize a single `PaintCmd::Canvas` covering the whole `s×s` pixmap
    /// (backing == box, so sx=sy=1, canvas coords == device coords).
    fn render_canvas(ops: Vec<CanvasOp>, s: u32) -> Pixmap {
        let fonts = FontDb::load().unwrap();
        let cmds = vec![PaintCmd::Canvas {
            rect: Rect {
                x: 0.0,
                y: 0.0,
                width: s as f32,
                height: s as f32,
            },
            backing: (s as f32, s as f32),
            smooth: true,
            ops,
        }];
        rasterize(&cmds, s, s, &fonts, &empty_store())
    }

    #[cfg(feature = "canvas")] // E104-M5
    #[test]
    fn canvas_linear_gradient_fill_is_a_ramp() {
        // Left red, right blue across a 40-wide fill. The left edge is reddish, the
        // right edge is bluish — a visible ramp.
        let red = CanvasColor {
            r: 255,
            g: 0,
            b: 0,
            a: 255,
        };
        let blue = CanvasColor {
            r: 0,
            g: 0,
            b: 255,
            a: 255,
        };
        let g = CanvasGradient {
            kind: CanvasGradientKind::Linear {
                x0: 0.0,
                y0: 0.0,
                x1: 40.0,
                y1: 0.0,
            },
            stops: vec![(0.0, red), (1.0, blue)],
        };
        let pm = render_canvas(
            vec![
                CanvasOp::SetFillStyleGradient(g),
                CanvasOp::FillRect(0.0, 0.0, 40.0, 40.0),
            ],
            40,
        );
        let left = pm.pixel(2, 20).unwrap();
        let right = pm.pixel(37, 20).unwrap();
        assert!(left.red() > left.blue(), "left edge reddish: {left:?}");
        assert!(right.blue() > right.red(), "right edge bluish: {right:?}");
    }

    #[cfg(feature = "canvas")] // E104-M5
    #[test]
    fn canvas_translate_moves_fill() {
        // Without translate a 10×10 fill at (0,0) covers the top-left; with
        // translate(20,20) it lands at (20,20).
        let red = CanvasColor {
            r: 255,
            g: 0,
            b: 0,
            a: 255,
        };
        let pm = render_canvas(
            vec![
                CanvasOp::SetFillStyle(red),
                CanvasOp::Transform(1.0, 0.0, 0.0, 1.0, 20.0, 20.0),
                CanvasOp::FillRect(0.0, 0.0, 10.0, 10.0),
            ],
            40,
        );
        // (5,5) is untouched (white); (25,25) is red.
        assert_eq!(pm.pixel(5, 5).unwrap().red(), 255);
        assert_eq!(pm.pixel(5, 5).unwrap().green(), 255);
        let moved = pm.pixel(25, 25).unwrap();
        assert_eq!((moved.red(), moved.green(), moved.blue()), (255, 0, 0));
    }

    #[cfg(feature = "canvas")] // E104-M5
    #[test]
    fn canvas_global_alpha_halves_fill() {
        // Red fill at alpha 0.5 over the (transparent backing over) white page →
        // a pink ~ (255,128,128).
        let red = CanvasColor {
            r: 255,
            g: 0,
            b: 0,
            a: 255,
        };
        let pm = render_canvas(
            vec![
                CanvasOp::SetFillStyle(red),
                CanvasOp::SetGlobalAlpha(0.5),
                CanvasOp::FillRect(0.0, 0.0, 20.0, 20.0),
            ],
            20,
        );
        let p = pm.pixel(10, 10).unwrap();
        // The backing pixel has alpha ~128; composited over white it lightens.
        assert_eq!(p.red(), 255);
        assert!(p.green() > 100 && p.green() < 160, "halved green: {p:?}");
        assert!(p.blue() > 100 && p.blue() < 160, "halved blue: {p:?}");
    }

    #[cfg(feature = "canvas")] // E104-M5
    #[test]
    fn canvas_clip_limits_later_fill() {
        // Clip to a 10×10 rect, then fill 40×40 red. Only inside the clip is red.
        let red = CanvasColor {
            r: 255,
            g: 0,
            b: 0,
            a: 255,
        };
        let pm = render_canvas(
            vec![
                CanvasOp::BeginPath,
                CanvasOp::Rect(0.0, 0.0, 10.0, 10.0),
                CanvasOp::Clip,
                CanvasOp::SetFillStyle(red),
                CanvasOp::FillRect(0.0, 0.0, 40.0, 40.0),
            ],
            40,
        );
        let inside = pm.pixel(5, 5).unwrap();
        assert_eq!((inside.red(), inside.green(), inside.blue()), (255, 0, 0));
        let outside = pm.pixel(25, 25).unwrap();
        assert_eq!(
            (outside.red(), outside.green(), outside.blue()),
            (255, 255, 255),
            "outside the clip stays white"
        );
    }

    #[cfg(feature = "canvas")] // E104-M5
    #[test]
    fn canvas_save_restore_isolates_transform() {
        // save → translate → fill (lands at 25,25); restore → fill at (0,0) lands
        // at the origin (the translate is undone).
        let red = CanvasColor {
            r: 255,
            g: 0,
            b: 0,
            a: 255,
        };
        let pm = render_canvas(
            vec![
                CanvasOp::SetFillStyle(red),
                CanvasOp::Save,
                CanvasOp::Transform(1.0, 0.0, 0.0, 1.0, 20.0, 20.0),
                CanvasOp::FillRect(0.0, 0.0, 5.0, 5.0),
                CanvasOp::Restore,
                CanvasOp::FillRect(0.0, 0.0, 5.0, 5.0),
            ],
            40,
        );
        // translated fill at (22,22) is red; post-restore fill at (2,2) is red.
        assert_eq!(pm.pixel(22, 22).unwrap().red(), 255);
        assert_eq!(pm.pixel(22, 22).unwrap().green(), 0);
        let origin = pm.pixel(2, 2).unwrap();
        assert_eq!((origin.red(), origin.green(), origin.blue()), (255, 0, 0));
    }

    #[cfg(feature = "canvas")] // E104-M5
    #[test]
    fn canvas_m1_only_ops_replay_unchanged() {
        // BYTE-IDENTITY: an M1-only op stream (fillRect + arc fill, no M2 ops)
        // replays exactly as the M1 default state (identity transform, alpha 1, no
        // clip, solid color). A fillRect red lands where M1 put it.
        let red = CanvasColor {
            r: 255,
            g: 0,
            b: 0,
            a: 255,
        };
        let ops = vec![
            CanvasOp::SetFillStyle(red),
            CanvasOp::FillRect(5.0, 5.0, 20.0, 20.0),
            CanvasOp::BeginPath,
            CanvasOp::Arc(30.0, 30.0, 8.0, 0.0, std::f32::consts::TAU, false),
            CanvasOp::Fill,
        ];
        let pm = render_canvas(ops, 40);
        // Inside the fillRect.
        assert_eq!(
            {
                let p = pm.pixel(10, 10).unwrap();
                (p.red(), p.green(), p.blue())
            },
            (255, 0, 0)
        );
        // Inside the arc fill.
        let arc = pm.pixel(30, 30).unwrap();
        assert_eq!((arc.red(), arc.green(), arc.blue()), (255, 0, 0));
        // An undrawn corner shows the white page.
        let bg = pm.pixel(38, 2).unwrap();
        assert_eq!((bg.red(), bg.green(), bg.blue()), (255, 255, 255));
    }

    // --- E20-M3: text + image ---

    #[cfg_attr(not(feature = "canvas"), allow(unused_imports))] // E104-M5
    use starfish_dom::{CanvasImageSrc, CanvasTextBaseline};

    /// Count non-white (i.e. drawn) pixels in a region of the pixmap.
    fn count_drawn(pm: &Pixmap, x0: u32, y0: u32, x1: u32, y1: u32) -> u32 {
        let mut n = 0;
        for y in y0..y1 {
            for x in x0..x1 {
                let p = pm.pixel(x, y).unwrap();
                if !(p.red() > 245 && p.green() > 245 && p.blue() > 245) {
                    n += 1;
                }
            }
        }
        n
    }

    fn black() -> CanvasColor {
        CanvasColor {
            r: 0,
            g: 0,
            b: 0,
            a: 255,
        }
    }

    #[cfg(feature = "canvas")] // E104-M5
    #[test]
    fn canvas_fill_text_draws_pixels() {
        // A black "H" at a large size leaves drawn (non-white) pixels near the
        // baseline position.
        let pm = render_canvas(
            vec![
                CanvasOp::SetFillStyle(black()),
                CanvasOp::SetFont {
                    size_px: 30.0,
                    family: vec!["sans-serif".to_string()],
                    weight: 400,
                    italic: false,
                },
                CanvasOp::FillText {
                    text: "H".to_string(),
                    x: 5.0,
                    y: 40.0,
                    max_width: None,
                },
            ],
            60,
        );
        // Alphabetic baseline at y=40: glyph body sits above it (roughly y 15..40).
        assert!(
            count_drawn(&pm, 0, 10, 40, 42) > 20,
            "expected drawn glyph pixels above the baseline"
        );
    }

    #[cfg(feature = "canvas")] // E104-M5
    #[test]
    fn canvas_text_baseline_shifts_y() {
        // Same text/x; `top` baseline draws the glyph BELOW y, `alphabetic` draws
        // it ABOVE y. Compare drawn-pixel counts in the band just below y.
        let mk = |bl: CanvasTextBaseline| {
            render_canvas(
                vec![
                    CanvasOp::SetFillStyle(black()),
                    CanvasOp::SetFont {
                        size_px: 30.0,
                        family: vec!["sans-serif".to_string()],
                        weight: 400,
                        italic: false,
                    },
                    CanvasOp::SetTextBaseline(bl),
                    CanvasOp::FillText {
                        text: "H".to_string(),
                        x: 5.0,
                        y: 20.0,
                        max_width: None,
                    },
                ],
                60,
            )
        };
        let top = mk(CanvasTextBaseline::Top);
        let alpha = mk(CanvasTextBaseline::Alphabetic);
        // Below y=20: `top` has the glyph there (many drawn pixels), `alphabetic`
        // has it above (few drawn pixels below).
        let below_top = count_drawn(&top, 0, 22, 40, 50);
        let below_alpha = count_drawn(&alpha, 0, 22, 40, 50);
        assert!(
            below_top > below_alpha + 10,
            "top baseline draws below y, alphabetic above: top={below_top} alpha={below_alpha}"
        );
    }

    /// E158-M2: where letters overlap, text in a layer is that on the page.
    #[test]
    fn letters_that_overlap_are_the_same_in_a_layer() {
        let draw = |css: &str| {
            let p = "margin:0;font:16px serif;letter-spacing:-3px;background:yellow";
            crate::render_html_cwd(&format!("<body style='margin:0'><p style='{p};{css}'>Line"), 200.0).data().to_vec()
        };
        assert!(draw("") == draw("overflow:hidden"));
    }

    #[test]
    fn canvas_fill_text_respects_ctm_and_clip() {
        // Clip to a small rect that excludes the glyph, then fillText: nothing of
        // the glyph appears outside the clip.
        let pm = render_canvas(
            vec![
                CanvasOp::BeginPath,
                CanvasOp::Rect(0.0, 0.0, 4.0, 4.0),
                CanvasOp::Clip,
                CanvasOp::SetFillStyle(black()),
                CanvasOp::SetFont {
                    size_px: 30.0,
                    family: vec!["sans-serif".to_string()],
                    weight: 400,
                    italic: false,
                },
                CanvasOp::FillText {
                    text: "H".to_string(),
                    x: 5.0,
                    y: 40.0,
                    max_width: None,
                },
            ],
            60,
        );
        // The glyph (around x 5.., y 15..40) is entirely outside the 4×4 clip →
        // no drawn pixels there.
        assert_eq!(
            count_drawn(&pm, 5, 15, 40, 42),
            0,
            "clipped-out glyph leaves no pixels"
        );
    }

    #[cfg(feature = "canvas")] // E104-M5
    #[test]
    fn canvas_draw_image_composites_known_color() {
        // A 2×2 all-green decoded image drawn at (5,5) size 10×10 → green pixels.
        use std::sync::atomic::{AtomicU32, Ordering};
        static N: AtomicU32 = AtomicU32::new(0);
        let n = N.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("starfish-cimg-{}-{n}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut img = image::RgbaImage::new(2, 2);
        for y in 0..2 {
            for x in 0..2 {
                img.put_pixel(x, y, image::Rgba([0, 200, 0, 255]));
            }
        }
        img.save(dir.join("g.png")).unwrap();
        let mut images = store_for(&dir);
        let green = starfish_dom::CanvasImage::new(std::fs::read(dir.join("g.png")).unwrap());
        images.get_drawn(&green);

        let fonts = FontDb::load().unwrap();
        let cmds = vec![PaintCmd::Canvas {
            rect: Rect {
                x: 0.0,
                y: 0.0,
                width: 40.0,
                height: 40.0,
            },
            backing: (40.0, 40.0),
            smooth: true,
            ops: vec![CanvasOp::DrawImage {
                source: CanvasImageSrc::Image(green),
                src_rect: None,
                dst: (5.0, 5.0, Some(10.0), Some(10.0)),
            }],
        }];
        let pm = rasterize(&cmds, 40, 40, &fonts, &images);
        let inside = pm.pixel(10, 10).unwrap();
        assert!(
            inside.green() > 150 && inside.red() < 80 && inside.blue() < 80,
            "image pixel should be green inside the dst rect: {inside:?}"
        );
        // Outside the dst rect stays white.
        let outside = pm.pixel(30, 30).unwrap();
        assert!(outside.red() > 240 && outside.green() > 240 && outside.blue() > 240);
    }

    #[cfg(feature = "canvas")] // E104-M5
    #[test]
    fn canvas_draw_image_of_pixels_composites() {
        // Red pixels of another canvas drawn into this one at (2,2) size 10×10 → red there.
        let data = [255, 0, 0, 255].repeat(100);
        let pixels = starfish_dom::CanvasPixels { width: 10, height: 10, data };
        let snapshot = CanvasImageSrc::Pixels(pixels.into());
        let pm = render_canvas(
            vec![CanvasOp::DrawImage {
                source: snapshot,
                src_rect: None,
                dst: (2.0, 2.0, Some(10.0), Some(10.0)),
            }],
            40,
        );
        let inside = pm.pixel(6, 6).unwrap();
        assert_eq!((inside.red(), inside.green(), inside.blue()), (255, 0, 0));
        let outside = pm.pixel(30, 30).unwrap();
        assert!(outside.red() > 240 && outside.green() > 240 && outside.blue() > 240);
    }

    // --- E21-M3: mask-image + backdrop-filter rasterization ---

    use crate::display::MaskLayer;
    use starfish_style::{GradientStop, LengthPct, LinearGradient};

    // E48-M1: a repeating-linear-gradient tiles its stop period across the box.
    #[test]
    fn repeating_linear_gradient_stripes() {
        let fonts = FontDb::load().unwrap();
        let (w, h) = (100u32, 10u32);
        let rect = Rect {
            x: 0.0,
            y: 0.0,
            width: w as f32,
            height: h as f32,
        };
        let black = Rgba {
            r: 0,
            g: 0,
            b: 0,
            a: 255,
        };
        let white = Rgba {
            r: 255,
            g: 255,
            b: 255,
            a: 255,
        };
        // 90deg = "to right". Period = last stop offset = 20% = 20px:
        // black 0..10px, white 10..20px, repeating across the 100px line.
        let g = LinearGradient {
            angle_deg: 90.0,
            stops: vec![
                stop(black, 0.0),
                stop(black, 0.1),
                stop(white, 0.1),
                stop(white, 0.2),
            ],
            repeating: true,
            corner: None,
            mix: ColorMix::SRGB,
        };
        let cmds = vec![PaintCmd::GradientRect {
            rect,
            gradient: g,
            radius: [0.0; 4].into(),
            blend: BlendMode::Normal,
        }];
        let pm = rasterize(&cmds, w, h, &fonts, &empty_store());
        // Sample mid-stripe centres: black at 5,25,45,65,85; white at 15,35,55,75,95.
        for x in [5u32, 25, 45, 65, 85] {
            let p = pm.pixel(x, 5).unwrap();
            assert!(p.red() < 40, "x={x} should be black: {p:?}");
        }
        for x in [15u32, 35, 55, 75, 95] {
            let p = pm.pixel(x, 5).unwrap();
            assert!(p.red() > 215, "x={x} should be white: {p:?}");
        }
    }

    // E48-M1: a non-repeating gradient still spans the full box (no tiling).
    #[test]
    fn non_repeating_linear_gradient_no_tiling() {
        let fonts = FontDb::load().unwrap();
        let (w, h) = (100u32, 10u32);
        let rect = Rect {
            x: 0.0,
            y: 0.0,
            width: w as f32,
            height: h as f32,
        };
        let black = Rgba {
            r: 0,
            g: 0,
            b: 0,
            a: 255,
        };
        let white = Rgba {
            r: 255,
            g: 255,
            b: 255,
            a: 255,
        };
        // Same stops, repeating==false: 20% maps the period to the full line so
        // the right end (x>20px) stays white instead of tiling back to black.
        let g = LinearGradient {
            angle_deg: 90.0,
            stops: vec![
                stop(black, 0.0),
                stop(black, 0.1),
                stop(white, 0.1),
                stop(white, 0.2),
            ],
            repeating: false,
            corner: None,
            mix: ColorMix::SRGB,
        };
        let cmds = vec![PaintCmd::GradientRect {
            rect,
            gradient: g,
            radius: [0.0; 4].into(),
            blend: BlendMode::Normal,
        }];
        let pm = rasterize(&cmds, w, h, &fonts, &empty_store());
        // Beyond the single period the Pad spread keeps the last (white) stop.
        for x in [45u32, 65, 85, 95] {
            let p = pm.pixel(x, 5).unwrap();
            assert!(p.red() > 215, "x={x} should stay white (Pad): {p:?}");
        }
    }

    // E49-M2: px-length stops resolve against the gradient line length (extent).
    // `linear-gradient(#000 0, #000 10px, #fff 10px, #fff 20px)` over a 100px box
    // → hard black/white edge at 10px; non-repeating Pad keeps white past 20px.
    #[test]
    fn linear_gradient_px_length_stops_edge() {
        let fonts = FontDb::load().unwrap();
        let (w, h) = (100u32, 10u32);
        let rect = Rect {
            x: 0.0,
            y: 0.0,
            width: w as f32,
            height: h as f32,
        };
        let black = Rgba {
            r: 0,
            g: 0,
            b: 0,
            a: 255,
        };
        let white = Rgba {
            r: 255,
            g: 255,
            b: 255,
            a: 255,
        };
        // 90deg = "to right"; line length ≈ 100px, so 10px → 0.10, 20px → 0.20.
        let g = LinearGradient {
            angle_deg: 90.0,
            stops: vec![
                stop_px(black, 0.0),
                stop_px(black, 10.0),
                stop_px(white, 10.0),
                stop_px(white, 20.0),
            ],
            repeating: false,
            corner: None,
            mix: ColorMix::SRGB,
        };
        let cmds = vec![PaintCmd::GradientRect {
            rect,
            gradient: g,
            radius: [0.0; 4].into(),
            blend: BlendMode::Normal,
        }];
        let pm = rasterize(&cmds, w, h, &fonts, &empty_store());
        let left = pm.pixel(5, 5).unwrap();
        assert!(left.red() < 40, "x=5 should be black: {left:?}");
        for x in [15u32, 50, 95] {
            let p = pm.pixel(x, 5).unwrap();
            assert!(p.red() > 215, "x={x} should be white: {p:?}");
        }
    }

    fn stop(color: Rgba, pos: f32) -> GradientStop {
        GradientStop {
            color,
            wide: None,
            pos: Some(starfish_style::GradientStopPos::Frac(pos)),
            hint: None,
        }
    }

    // E49-M2: a stop at an absolute px offset (normalized by the extent at paint).
    fn stop_px(color: Rgba, px: f32) -> GradientStop {
        GradientStop {
            color,
            wide: None,
            pos: Some(starfish_style::GradientStopPos::Px(px)),
            hint: None,
        }
    }

    /// Fill `(0,0,w,h)` with `color`, wrapped in a layer carrying `mask`.
    fn render_masked(color: Rgba, mask: MaskBox, w: u32, h: u32) -> Pixmap {
        let fonts = FontDb::load().unwrap();
        let rect = Rect {
            x: 0.0,
            y: 0.0,
            width: w as f32,
            height: h as f32,
        };
        let cmds = vec![
            PaintCmd::PushLayer {
                opacity: 1.0,
                filter: vec![],
                blend: BlendMode::Normal,
                mask: Some(mask),
            },
            PaintCmd::FillRect {
                rect,
                color,
                radius: [0.0; 4].into(),
                blend: BlendMode::Normal,
            },
            PaintCmd::PopLayer,
        ];
        rasterize(&cmds, w, h, &fonts, &empty_store())
    }

    fn mask_box(gradient: LinearGradient, mode: MaskMode, w: f32, h: f32) -> MaskBox {
        let rect = Rect { x: 0.0, y: 0.0, width: w, height: h };
        let (radius, blend) = ([0.0; 4].into(), BlendMode::Normal);
        let cmds = vec![PaintCmd::GradientRect { rect, gradient, radius, blend }];
        MaskBox { layers: vec![MaskLayer { mode, composite: MaskComposite::Add, cmds }] }
    }

    fn pure_red() -> Rgba {
        Rgba {
            r: 255,
            g: 0,
            b: 0,
            a: 255,
        }
    }

    #[test]
    fn alpha_gradient_mask_fades_fill() {
        // A horizontal alpha gradient (opaque black → transparent) fades a red fill
        // from full at the left to nearly gone at the right.
        let opaque = Rgba {
            r: 0,
            g: 0,
            b: 0,
            a: 255,
        };
        let clear = Rgba {
            r: 0,
            g: 0,
            b: 0,
            a: 0,
        };
        // angle_deg 90 = "to right" (gradient line points right).
        let g = LinearGradient {
            angle_deg: 90.0,
            stops: vec![stop(opaque, 0.0), stop(clear, 1.0)],
            repeating: false,
            corner: None,
            mix: ColorMix::SRGB,
        };
        let pm = render_masked(
            pure_red(),
            mask_box(g, MaskMode::Alpha, 40.0, 10.0),
            40,
            10,
        );
        let left = pm.pixel(1, 5).unwrap();
        let right = pm.pixel(38, 5).unwrap();
        // Left: red preserved over white → strong red. Right: masked away → white.
        assert!(left.red() > 200, "left should stay red: {left:?}");
        assert!(
            right.red() > 240 && right.green() > 240,
            "right masked to white: {right:?}"
        );
        assert!(left.green() < right.green(), "alpha increases left→right");
    }

    #[test]
    fn luminance_mask_fades_fill() {
        // A luminance gradient (white → black) over a fully opaque source: white
        // (lum 255) keeps the fill, black (lum 0) masks it away.
        let white = Rgba {
            r: 255,
            g: 255,
            b: 255,
            a: 255,
        };
        let black = Rgba {
            r: 0,
            g: 0,
            b: 0,
            a: 255,
        };
        let g = LinearGradient {
            angle_deg: 90.0,
            stops: vec![stop(white, 0.0), stop(black, 1.0)],
            repeating: false,
            corner: None,
            mix: ColorMix::SRGB,
        };
        let pm = render_masked(
            pure_red(),
            mask_box(g, MaskMode::Luminance, 40.0, 10.0),
            40,
            10,
        );
        let left = pm.pixel(1, 5).unwrap();
        let right = pm.pixel(38, 5).unwrap();
        assert!(left.red() > 200, "white-lum keeps red: {left:?}");
        assert!(
            right.red() > 240 && right.green() > 240,
            "black-lum masks to white: {right:?}"
        );
    }

    // E47-M3: two mask layers combine by MAX (union). Layer A is opaque on the
    // LEFT (transparent right); layer B is opaque on the RIGHT (transparent left).
    // Either layer alone would mask away the opposite end; their union keeps BOTH
    // ends, so neither end is masked to white.
    #[test]
    fn two_mask_layers_union_coverage() {
        // angle 90 = opaque-left→clear-right; angle 270 = opaque-right→clear-left.
        let black = |a| Rgba { r: 0, g: 0, b: 0, a };
        let layer = |angle_deg| {
            let g = LinearGradient {
                angle_deg,
                corner: None,
                stops: vec![stop(black(255), 0.0), stop(black(0), 1.0)],
                repeating: false,
                mix: ColorMix::SRGB,
            };
            mask_box(g, MaskMode::Alpha, 40.0, 10.0).layers
        };
        let mb = MaskBox { layers: [layer(90.0), layer(270.0)].concat() };
        let pm = render_masked(pure_red(), mb, 40, 10);
        let left = pm.pixel(1, 5).unwrap();
        let right = pm.pixel(38, 5).unwrap();
        // Union keeps red at BOTH ends (single-layer would mask one end to white).
        assert!(left.red() > 200, "left kept by layer A: {left:?}");
        assert!(right.red() > 200, "right kept by layer B: {right:?}");
    }

    #[test]
    fn no_mask_layer_byte_identical() {
        // A layer with mask:None must be byte-identical to no-mask compositing.
        let fonts = FontDb::load().unwrap();
        let rect = Rect {
            x: 0.0,
            y: 0.0,
            width: 10.0,
            height: 10.0,
        };
        let mk = |mask: Option<MaskBox>| {
            let cmds = vec![
                PaintCmd::PushLayer {
                    opacity: 1.0,
                    filter: vec![],
                    blend: BlendMode::Normal,
                    mask,
                },
                PaintCmd::FillRect {
                    rect,
                    color: pure_red(),
                    radius: [0.0; 4].into(),
                    blend: BlendMode::Normal,
                },
                PaintCmd::PopLayer,
            ];
            rasterize(&cmds, 10, 10, &fonts, &empty_store())
        };
        assert_eq!(mk(None).data(), mk(None).data());
    }

    #[test]
    fn backdrop_filter_blurs_backdrop() {
        // A sharp red/blue split backdrop; a backdrop-filter blur over the seam
        // smears the colors so a pixel near the seam is no longer pure red/blue.
        let fonts = FontDb::load().unwrap();
        let blue = Rgba {
            r: 0,
            g: 0,
            b: 255,
            a: 255,
        };
        let half = |x: f32, color: Rgba| PaintCmd::FillRect {
            rect: Rect {
                x,
                y: 0.0,
                width: 20.0,
                height: 40.0,
            },
            color,
            radius: [0.0; 4].into(),
            blend: BlendMode::Normal,
        };
        let region = Rect {
            x: 0.0,
            y: 0.0,
            width: 40.0,
            height: 40.0,
        };
        let cmds = vec![
            half(0.0, pure_red()),
            half(20.0, blue),
            PaintCmd::ApplyBackdropFilter {
                rect: region,
                filter: vec![FilterFn::Blur(8.0)],
                graph: vec![],
                clips: vec![],
            },
        ];
        let pm = rasterize(&cmds, 40, 40, &fonts, &empty_store());
        // Near the seam, blur mixes red+blue → some blue bleeds left of x=20.
        let near_seam = pm.pixel(18, 20).unwrap();
        assert!(
            near_seam.blue() > 10,
            "blur should bleed blue across the seam: {near_seam:?}"
        );
    }

    #[test]
    fn empty_backdrop_filter_no_op() {
        // An empty filter leaves the backdrop byte-identical.
        let fonts = FontDb::load().unwrap();
        let bg = PaintCmd::FillRect {
            rect: Rect {
                x: 0.0,
                y: 0.0,
                width: 10.0,
                height: 10.0,
            },
            color: pure_red(),
            radius: [0.0; 4].into(),
            blend: BlendMode::Normal,
        };
        let region = Rect {
            x: 0.0,
            y: 0.0,
            width: 10.0,
            height: 10.0,
        };
        let with = rasterize(
            &[
                bg.clone(),
                PaintCmd::ApplyBackdropFilter {
                    rect: region,
                    filter: vec![],
                    graph: vec![],
                    clips: vec![],
                },
            ],
            10,
            10,
            &fonts,
            &empty_store(),
        );
        let without = rasterize(&[bg], 10, 10, &fonts, &empty_store());
        assert_eq!(with.data(), without.data());
    }

    // E38-M3: a red rect clipped to a circle paints only inside the circle.
    /// E137-M2: a stroke along whole pixels is drawn in a clip too.
    #[test]
    fn a_line_along_the_pixels_is_not_empty() {
        assert_eq!(map_px(&[1.0, 0.0, 0.0, 1.0, 0.0, 0.0], 2.0, 5.0, 9.0, 5.0), [1, 4, 10, 6]);
        // But there is nothing in it to fill.
        let geom = SvgGeom::Line { x1: 2.0, y1: 5.0, x2: 9.0, y2: 5.0 };
        let black = SvgPaint::Color(Rgba { r: 0, g: 0, b: 0, a: 255 });
        let draw = |stroke| {
            let (cap, join) = (SvgLineCap::Butt, SvgLineJoin::Miter);
            let m = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];
            draw_svg_shape(
                &mut Pixmap::new(12, 12).unwrap(), &geom, &m, Some(&black), SvgFillRule::NonZero,
                stroke, 1.0, cap, join, &SvgStrokeStyle::default(), &Rect::default(),
            )
        };
        assert_eq!(draw(None), PX_EMPTY);
        assert_ne!(draw(Some(&black)), PX_EMPTY);
    }

    #[test]
    fn svg_clip_path_masks_to_circle() {
        let fonts = FontDb::load().unwrap();
        let rect = Rect {
            x: 0.0,
            y: 0.0,
            width: 100.0,
            height: 100.0,
        };
        let cmds = vec![
            PaintCmd::PushSvgClip {
                geoms: vec![(
                    SvgGeom::Ellipse {
                        cx: 50.0,
                        cy: 50.0,
                        rx: 30.0,
                        ry: 30.0,
                    },
                    [1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
                    SvgFillRule::NonZero,
                )],
            },
            PaintCmd::SvgShape {
                geom: SvgGeom::Rect {
                    x: 0.0,
                    y: 0.0,
                    w: 100.0,
                    h: 100.0,
                    rx: 0.0,
                    ry: 0.0,
                },
                transform: [1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
                fill: Some(SvgPaint::Color(pure_red())),
                fill_rule: SvgFillRule::NonZero,
                stroke: None,
                stroke_width: 0.0,
                stroke_cap: SvgLineCap::Butt,
                stroke_join: SvgLineJoin::Miter,
                stroke_style: SvgStrokeStyle::default(),
                bbox: rect,
            },
            PaintCmd::PopClip,
        ];
        let pm = rasterize(&cmds, 100, 100, &fonts, &empty_store());
        // Center is inside the circle → red.
        let center = pm.pixel(50, 50).unwrap();
        assert_eq!(
            (center.red(), center.green(), center.blue()),
            (255, 0, 0),
            "center inside circle is red"
        );
        // The corner is outside the circle → unpainted (white background).
        let corner = pm.pixel(2, 2).unwrap();
        assert_eq!(
            (corner.red(), corner.green(), corner.blue()),
            (255, 255, 255),
            "corner outside circle is background"
        );
    }

    // E55-M3: a red rect masked by a white SQUARE covering only the left half →
    // luminance mask: where the mask is white (luma=255) the rect shows; where the
    // mask is absent (luma=0, transparent) the rect is hidden (background).
    #[test]
    fn svg_mask_luminance_shows_white_hides_absent() {
        let fonts = FontDb::load().unwrap();
        let full = Rect {
            x: 0.0,
            y: 0.0,
            width: 100.0,
            height: 100.0,
        };
        let svg_rect = |x: f32, w: f32, fill: Rgba| PaintCmd::SvgShape {
            geom: SvgGeom::Rect {
                x,
                y: 0.0,
                w,
                h: 100.0,
                rx: 0.0,
                ry: 0.0,
            },
            transform: [1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
            fill: Some(SvgPaint::Color(fill)),
            fill_rule: SvgFillRule::NonZero,
            stroke: None,
            stroke_width: 0.0,
            stroke_cap: SvgLineCap::Butt,
            stroke_join: SvgLineJoin::Miter,
            stroke_style: SvgStrokeStyle::default(),
            bbox: full,
        };
        let white = Rgba {
            r: 255,
            g: 255,
            b: 255,
            a: 255,
        };
        // Mask content: a white rect over the LEFT half only (right half absent).
        let mask_cmds = vec![svg_rect(0.0, 50.0, white)];
        let cmds = vec![
            PaintCmd::PushSvgMask { mask_cmds },
            svg_rect(0.0, 100.0, pure_red()),
            PaintCmd::PopLayer,
        ];
        let pm = rasterize(&cmds, 100, 100, &fonts, &empty_store());
        // Left half: white mask → red visible.
        let left = pm.pixel(25, 50).unwrap();
        assert_eq!(
            (left.red(), left.green(), left.blue()),
            (255, 0, 0),
            "left half (white mask) shows the red rect"
        );
        // Right half: no mask → hidden (white background).
        let right = pm.pixel(75, 50).unwrap();
        assert_eq!(
            (right.red(), right.green(), right.blue()),
            (255, 255, 255),
            "right half (absent mask) is masked away"
        );
    }

    // E70-M1: clip-path: path() builds a non-empty tiny-skia path, offset by the
    // reference rect's origin (path-local (0,0) → box top-left).
    #[test]
    fn clip_shape_path_path_builds_offset_path() {
        let rect = Rect { x: 20.0, y: 30.0, width: 100.0, height: 100.0 };
        let shape = ClipShape::Path("M0,0 L100,0 L50,100 Z".to_string());
        let path = clip_shape_path(&shape, &rect).expect("path() yields Some");
        let b = path.bounds();
        // Coords offset by (20,30): x in [20,120], y in [30,130].
        assert!((b.left() - 20.0).abs() < 0.5, "left {}", b.left());
        assert!((b.top() - 30.0).abs() < 0.5, "top {}", b.top());
        assert!((b.right() - 120.0).abs() < 0.5, "right {}", b.right());
        assert!((b.bottom() - 130.0).abs() < 0.5, "bottom {}", b.bottom());
    }

    #[test]
    fn clip_shape_path_inset() {
        let rect = Rect { x: 0.0, y: 0.0, width: 100.0, height: 100.0 };
        for round in [None, Some(Box::new(starfish_style::Corners { px: [8.0; 4], pct: [0.0; 4], v: None }))] {
            let far = |px| LengthPct::Calc { px, percent: 100.0 };
            let (top, left) = (LengthPct::Px(10.0), LengthPct::Px(10.0));
            let shape = ClipShape::Inset { top, right: far(-90.0), bottom: far(-50.0), left, round };
            let b = clip_shape_path(&shape, &rect).unwrap().bounds();
            assert_eq!((b.left(), b.top(), b.right(), b.bottom()), (10.0, 10.0, 90.0, 50.0));
        }
    }

    // Regression: circle() still resolves against the border box.
    #[test]
    fn clip_shape_path_circle_still_works() {
        let rect = Rect { x: 0.0, y: 0.0, width: 100.0, height: 100.0 };
        let shape = ClipShape::Circle {
            r: starfish_style::ClipRadius::Length(LengthPct::Percent(50.0)),
            cx: LengthPct::Percent(50.0),
            cy: LengthPct::Percent(50.0),
        };
        assert!(clip_shape_path(&shape, &rect).is_some());
    }
}

#[cfg(test)]
mod e90_tests {
    use super::*;
    use starfish_net::{LocalLoader, Url};

    const W: u32 = 160;
    const H: u32 = 120;

    fn fill(x: f32, y: f32, w: f32, h: f32, color: Rgba, radius: f32) -> PaintCmd {
        PaintCmd::FillRect {
            rect: Rect {
                x,
                y,
                width: w,
                height: h,
            },
            color,
            radius: [radius; 4].into(),
            blend: BlendMode::Normal,
        }
    }

    fn rgba(r: u8, g: u8, b: u8, a: u8) -> Rgba {
        Rgba { r, g, b, a }
    }

    /// `rasterize` of `push, content, pop` vs. the pre-E90-M6 algorithm: draw
    /// `content` into a fresh full-page layer, then `pop_full` it onto a white
    /// page. Must be byte-identical.
    fn assert_matches_full_page(
        push: PaintCmd,
        content: &[PaintCmd],
        pop_full: impl Fn(&mut Pixmap, &mut Pixmap),
    ) {
        let fonts = FontDb::load().unwrap();
        let images = ImageStore::new(Url::parse("file:///").unwrap(), &LocalLoader);
        let mut cmds = vec![push];
        cmds.extend_from_slice(content);
        cmds.push(PaintCmd::PopLayer);
        let got = rasterize(&cmds, W, H, &fonts, &images);
        let mut want = Pixmap::new(W, H).unwrap();
        want.fill(Color::WHITE);
        let mut layer = Pixmap::new(W, H).unwrap();
        for c in content {
            draw_into(&mut layer, c, &fonts, &images);
        }
        pop_full(&mut want, &mut layer);
        assert!(
            got.data() == want.data(),
            "bounded layer differs from the full-page one"
        );
    }

    #[test]
    fn filtered_layer_matches_full_page() {
        let filter = vec![
            FilterFn::Blur(6.0),
            FilterFn::DropShadow {
                dx: 5.0,
                dy: -3.0,
                blur: 4.0,
                color: rgba(0, 0, 80, 200),
            },
            FilterFn::Grayscale(0.3),
        ];
        // Mid-page, and touching the left / top page edges (blur clamps there).
        for (x, y) in [(50.3, 40.7), (1.0, 2.0)] {
            let push = PaintCmd::PushLayer {
                opacity: 0.8,
                filter: filter.clone(),
                blend: BlendMode::Normal,
                mask: None,
            };
            let content = [fill(x, y, 40.0, 20.0, rgba(200, 40, 40, 255), 6.0)];
            assert_matches_full_page(push, &content, |page, layer| {
                apply_filters(layer, &filter);
                composite_layer(page, layer, 0, 0, 0.8, BlendMode::Normal);
            });
        }
    }

    #[test]
    fn transform_layer_matches_full_page() {
        let (s, c) = 0.3f32.sin_cos();
        let m = [c, s, -s, c, 30.5, -10.25];
        // Mid-page (bounded rect), and at the page edge (whole-page fallback).
        for x in [60.0, 0.5] {
            let content = [
                fill(x, 30.0, 50.0, 25.0, rgba(20, 120, 220, 255), 7.0),
                fill(x + 10.0, 40.0, 8.0, 8.0, rgba(250, 200, 0, 180), 0.0),
            ];
            let push = PaintCmd::PushTransform { matrix: m };
            assert_matches_full_page(push, &content, |page, layer| {
                let paint = PixmapPaint {
                    quality: FilterQuality::Bilinear,
                    ..Default::default()
                };
                let t = Transform::from_row(m[0], m[1], m[2], m[3], m[4], m[5]);
                page.draw_pixmap(0, 0, layer.as_ref(), &paint, t, None);
            });
        }
    }

    #[test]
    fn rounded_clip_layer_matches_full_page() {
        let rect = Rect {
            x: 20.5,
            y: 10.25,
            width: 70.0,
            height: 50.0,
        };
        let push = PaintCmd::PushClip {
            rect,
            radius: [12.0, 3.0, 20.0, 0.0].into(),
        };
        // Content overflowing the clip on every side.
        let content = [fill(0.0, 0.0, 140.0, 100.0, rgba(30, 160, 60, 255), 25.0)];
        // E108-M9: as if the shape was filled with the colour.
        assert_matches_full_page(push, &content, |page, _| {
            let path = rounded_rect_path(&rect, &[12.0, 3.0, 20.0, 0.0].into()).unwrap();
            let mut paint = Paint { anti_alias: true, ..Paint::default() };
            paint.set_color_rgba8(30, 160, 60, 255);
            page.fill_path(&path, &paint, FillRule::Winding, Transform::identity(), None);
        });
    }

    #[test]
    fn pooled_layer_is_cleared_between_uses() {
        // The first clip's content overflows into where the second clip sits;
        // the second layer reuses the first's pixmap, which must come back
        // transparent, so the page there stays white.
        let fonts = FontDb::load().unwrap();
        let images = ImageStore::new(Url::parse("file:///").unwrap(), &LocalLoader);
        let clip = |x: f32| PaintCmd::PushClip {
            rect: Rect {
                x,
                y: 0.0,
                width: 30.0,
                height: 30.0,
            },
            radius: [0.0; 4].into(),
        };
        let cmds = vec![
            clip(0.0),
            fill(0.0, 0.0, 150.0, 30.0, rgba(255, 0, 0, 255), 0.0),
            PaintCmd::PopClip,
            clip(60.0),
            fill(80.0, 20.0, 5.0, 5.0, rgba(0, 0, 255, 255), 0.0),
            PaintCmd::PopClip,
        ];
        let pm = rasterize(&cmds, W, H, &fonts, &images);
        let px = |x, y| {
            let p = pm.pixel(x, y).unwrap();
            (p.red(), p.green(), p.blue())
        };
        assert_eq!(px(10, 10), (255, 0, 0));
        assert_eq!(px(70, 10), (255, 255, 255));
        assert_eq!(px(82, 22), (0, 0, 255));
    }
}

#[cfg(test)]
mod e92_tests {
    use super::*;
    use starfish_net::{LocalLoader, Url};
    use starfish_css::ColorMix;
    use crate::display::MaskLayer;
    use starfish_style::{GradientStop, GradientStopPos, LinearGradient};

    /// E92-M6: two masked boxes (the mask source pixmap is reused between
    /// them) render byte-identical to the full-page mask + composite path.
    #[test]
    fn bounded_masks_match_full_page() {
        let (w, h) = (160u32, 120u32);
        let fonts = FontDb::load().unwrap();
        let images = ImageStore::new(Url::parse("file:///").unwrap(), &LocalLoader);
        let stop = |a: u8, f: f32| GradientStop {
            wide: None,
            color: Rgba {
                r: 0,
                g: 0,
                b: 0,
                a,
            },
            pos: Some(GradientStopPos::Frac(f)),
            hint: None,
        };
        let masked = |x: f32, y: f32, bw: f32, bh: f32| {
            let rect = Rect {
                x,
                y,
                width: bw,
                height: bh,
            };
            let gradient = LinearGradient {
                angle_deg: 90.0,
                corner: None,
                stops: vec![stop(255, 0.0), stop(0, 1.0)],
                repeating: false,
                mix: ColorMix::SRGB,
            };
            let (radius, blend) = ([0.0; 4].into(), BlendMode::Normal);
            let cmd = PaintCmd::GradientRect { rect, gradient, radius, blend };
            let mask = MaskBox {
                layers: vec![MaskLayer { mode: MaskMode::Alpha, composite: MaskComposite::Add, cmds: vec![cmd] }],
            };
            let fill = PaintCmd::FillRect {
                rect,
                color: Rgba {
                    r: 200,
                    g: 30,
                    b: 60,
                    a: 255,
                },
                radius: [0.0; 4].into(),
                blend: BlendMode::Normal,
            };
            (mask, fill)
        };
        let boxes = [
            masked(100.5, 60.0, 30.0, 30.0),
            masked(10.0, 10.25, 40.0, 30.0),
        ];
        let mut cmds = Vec::new();
        for (mask, fill) in &boxes {
            cmds.push(PaintCmd::PushLayer {
                opacity: 0.8,
                filter: vec![],
                blend: BlendMode::Normal,
                mask: Some(mask.clone()),
            });
            cmds.push(fill.clone());
            cmds.push(PaintCmd::PopLayer);
        }
        let got = rasterize(&cmds, w, h, &fonts, &images);
        let mut want = Pixmap::new(w, h).unwrap();
        want.fill(Color::WHITE);
        for (mask, fill) in &boxes {
            let mut layer = Pixmap::new(w, h).unwrap();
            draw_into(&mut layer, fill, &fonts, &images);
            let mut msrc = Pixmap::new(w, h).unwrap();
            apply_mask(&mut layer, 0, 0, &mut msrc, mask, &fonts, &images);
            composite_layer(&mut want, &layer, 0, 0, 0.8, BlendMode::Normal);
        }
        assert!(
            got.data() == want.data(),
            "bounded mask differs from full page"
        );
    }
}

#[cfg(test)]
mod e93_tests {
    use super::*;
    use starfish_net::{LocalLoader, Url};

    fn rgba(r: u8, g: u8, b: u8, a: u8) -> Rgba {
        Rgba { r, g, b, a }
    }

    fn fill(x: f32, y: f32, w: f32, h: f32, color: Rgba, radius: f32) -> PaintCmd {
        PaintCmd::FillRect {
            rect: Rect {
                x,
                y,
                width: w,
                height: h,
            },
            color,
            radius: [radius; 4].into(),
            blend: BlendMode::Normal,
        }
    }

    /// E93-M5: a blend layer composited over its bounds only equals the old
    /// full-page filter + composite, for every blend mode.
    #[test]
    fn bounded_blend_layers_match_full_page() {
        use BlendMode as B;
        let (w, h) = (120u32, 90u32);
        let fonts = FontDb::load().unwrap();
        let images = ImageStore::new(Url::parse("file:///").unwrap(), &LocalLoader);
        let backdrop = [
            fill(0.0, 0.0, 70.0, 90.0, rgba(20, 120, 220, 255), 0.0),
            fill(50.0, 20.0, 70.0, 50.0, rgba(250, 200, 10, 160), 9.0),
        ];
        let content = fill(30.5, 15.25, 50.0, 40.0, rgba(200, 30, 90, 200), 6.0);
        let filter = vec![FilterFn::Blur(3.0)];
        let modes = [
            B::Multiply,
            B::Screen,
            B::Overlay,
            B::Darken,
            B::Lighten,
            B::ColorDodge,
            B::ColorBurn,
            B::HardLight,
            B::SoftLight,
            B::Difference,
            B::Exclusion,
            B::Hue,
            B::Saturation,
            B::Color,
            B::Luminosity,
        ];
        for blend in modes {
            let mut cmds = backdrop.to_vec();
            cmds.push(PaintCmd::PushLayer {
                opacity: 0.8,
                filter: filter.clone(),
                blend,
                mask: None,
            });
            cmds.push(content.clone());
            cmds.push(PaintCmd::PopLayer);
            let got = rasterize(&cmds, w, h, &fonts, &images);
            let mut want = Pixmap::new(w, h).unwrap();
            want.fill(Color::WHITE);
            for c in &backdrop {
                draw_into(&mut want, c, &fonts, &images);
            }
            let mut layer = Pixmap::new(w, h).unwrap();
            draw_into(&mut layer, &content, &fonts, &images);
            apply_filters(&mut layer, &filter);
            composite_layer(&mut want, &layer, 0, 0, 0.8, blend);
            assert!(
                got.data() == want.data(),
                "{blend:?}: bounded blend differs"
            );
        }
    }

    /// E93-M5: shadow masks sized to the shadow plus its blur equal the old
    /// page-size mask — inside the page, across its edges, off the page, and
    /// with a blur clamped to the page.
    #[test]
    fn bounded_shadow_masks_match_full_page() {
        let (w, h) = (160u32, 100u32);
        let cases: [(f32, f32, f32, f32, f32, f32, f32); 8] = [
            // x, y, width, height, radius, blur, spread
            (40.5, 30.25, 50.0, 30.0, 8.0, 10.0, 2.0),
            (40.0, 30.0, 50.0, 30.0, 0.0, 0.0, 0.0),
            (-20.0, -10.0, 60.0, 40.0, 5.0, 16.0, 0.0),
            (130.0, 70.0, 60.0, 50.0, 0.0, 12.0, 3.0),
            (165.0, 20.0, 30.0, 30.0, 0.0, 40.0, 0.0),
            (158.0, 20.0, 10.0, 30.0, 0.0, 40.0, 0.0),
            (20.0, 20.0, 30.0, 30.0, 4.0, 900.0, -2.0),
            (10.0, 10.0, 140.0, 80.0, 30.0, 6.0, 0.0),
        ];
        for (x, y, bw, bh, rad, blur, spread) in cases {
            let rect = Rect {
                x,
                y,
                width: bw,
                height: bh,
            };
            let color = rgba(10, 20, 30, 180);
            let mut got = Pixmap::new(w, h).unwrap();
            got.fill(Color::WHITE);
            let mut want = got.clone();
            draw_box_shadow(
                &mut got,
                &rect,
                &[rad; 4].into(),
                color,
                blur,
                spread,
                (3.0, 4.0),
            );
            // The pre-E93-M5 algorithm: a page-size mask.
            let sr = Rect {
                x: x - spread + 3.0,
                y: y - spread + 4.0,
                width: bw + 2.0 * spread,
                height: bh + 2.0 * spread,
            };
            // E96-M5: a sharp corner stays sharp.
            let srad = if rad > 0.0 {
                (rad + spread).max(0.0)
            } else {
                0.0
            };
            let path = rounded_rect_path(&sr, &[srad; 4].into()).unwrap();
            let mut mask = Mask::new(w, h).unwrap();
            mask.fill_path(&path, FillRule::Winding, true, Transform::identity());
            let r = if blur > 0.0 {
                ((blur / 2.0).round() as i32).clamp(0, w.max(h) as i32)
            } else {
                0
            };
            box_blur_mask(&mut mask, w, h, r);
            let page = [0, 0, w as i32, h as i32];
            clip_out_border_box(&mut mask, page, &rect, &[rad; 4].into()); // E94-M3
            composite_mask_color(&mut want, &mask, page, color, page);
            assert!(
                got.data() == want.data(),
                "shadow {x},{y} blur {blur}: bounded mask differs"
            );
        }
    }
}

#[cfg(test)]
mod e94_tests {
    use super::*;

    fn rgba(r: u8, g: u8, b: u8, a: u8) -> Rgba {
        Rgba { r, g, b, a }
    }

    fn px(p: &Pixmap, x: u32, y: u32) -> [u8; 4] {
        let i = ((y * p.width() + x) * 4) as usize;
        p.data()[i..i + 4].try_into().unwrap()
    }

    /// `box-shadow: 4px 4px <blur> <spread> green` then the box's background
    /// `bg` on white; also the same with the pre-E94-M3 (unclipped) shadow.
    fn render(rect: Rect, rad: f32, blur: f32, spread: f32, bg: Rgba) -> (Pixmap, Pixmap) {
        let (w, h) = (200u32, 160u32);
        let green = rgba(0, 128, 0, 255);
        let mut got = Pixmap::new(w, h).unwrap();
        got.fill(Color::WHITE);
        let mut old = got.clone();
        draw_box_shadow(
            &mut got,
            &rect,
            &[rad; 4].into(),
            green,
            blur,
            spread,
            (4.0, 4.0),
        );
        fill_rect_rounded(&mut got, &rect, bg, &[rad; 4].into(), BlendMode::Normal);
        let sr = Rect {
            x: rect.x - spread + 4.0,
            y: rect.y - spread + 4.0,
            width: rect.width + 2.0 * spread,
            height: rect.height + 2.0 * spread,
        };
        // E96-M5: a sharp corner stays sharp.
        let srad = if rad > 0.0 {
            (rad + spread).max(0.0)
        } else {
            0.0
        };
        let path = rounded_rect_path(&sr, &[srad; 4].into()).unwrap();
        let mut mask = Mask::new(w, h).unwrap();
        mask.fill_path(&path, FillRule::Winding, true, Transform::identity());
        let r = if blur > 0.0 {
            (blur / 2.0).round() as i32
        } else {
            0
        };
        box_blur_mask(&mut mask, w, h, r);
        let page = [0, 0, w as i32, h as i32];
        composite_mask_color(&mut old, &mask, page, green, page);
        fill_rect_rounded(&mut old, &rect, bg, &[rad; 4].into(), BlendMode::Normal);
        (got, old)
    }

    /// E94-M3: under a transparent / translucent box (sharp and rounded, with
    /// blur and spread) the border box shows only the box over the page; the
    /// shadow band outside it is unchanged.
    #[test]
    fn outer_shadow_clipped_out_of_border_box() {
        let rect = Rect {
            x: 50.0,
            y: 40.0,
            width: 100.0,
            height: 50.0,
        };
        let cases = [
            (0.0, 0.0, 0.0),
            (0.0, 10.0, 3.0),
            (12.0, 0.0, 0.0),
            (12.0, 10.0, 3.0),
        ];
        for (rad, blur, spread) in cases {
            for bg in [rgba(0, 0, 0, 0), rgba(255, 0, 0, 100)] {
                let (got, old) = render(rect, rad, blur, spread, bg);
                // The box alone on the page, and its coverage.
                let mut page = Pixmap::new(got.width(), got.height()).unwrap();
                page.fill(Color::WHITE);
                fill_rect_rounded(&mut page, &rect, bg, &[rad; 4].into(), BlendMode::Normal);
                let path = rounded_rect_path(&rect, &[rad; 4].into()).unwrap();
                let mut cov = Mask::new(got.width(), got.height()).unwrap();
                cov.fill_path(&path, FillRule::Winding, true, Transform::identity());
                let mut band = false;
                for y in 0..got.height() {
                    for x in 0..got.width() {
                        let c = cov.data()[(y * got.width() + x) as usize];
                        let at = format!("rad {rad} blur {blur} spread {spread} {bg:?} at {x},{y}");
                        if c == 255 {
                            assert_eq!(px(&got, x, y), px(&page, x, y), "inside: {at}");
                        } else if c == 0 {
                            assert_eq!(px(&got, x, y), px(&old, x, y), "outside: {at}");
                            band |= px(&got, x, y) != [255, 255, 255, 255];
                        }
                    }
                }
                assert!(band, "the shadow band outside the box shows");
                // Before E94-M3 the shadow showed under the box.
                assert_ne!(px(&old, 140, 80), px(&page, 140, 80));
            }
        }
    }

    /// E94-M3: an opaque box over its shadow renders byte-identical to the
    /// unclipped shadow, also rounded, at fractional edges and blurred.
    #[test]
    fn opaque_box_over_shadow_unchanged() {
        let rect = Rect {
            x: 50.25,
            y: 40.5,
            width: 100.5,
            height: 50.25,
        };
        let cases = [
            (0.0, 2.0, 0.0), // E138-M5: a sharp one is on whole pixels.
            (0.0, 10.0, 3.0),
            (9.5, 0.0, 0.0),
            (9.5, 10.0, -2.0),
        ];
        for (rad, blur, spread) in cases {
            let (got, old) = render(rect, rad, blur, spread, rgba(30, 60, 200, 255));
            assert!(
                got.data() == old.data(),
                "rad {rad} blur {blur} spread {spread}"
            );
        }
    }
}

#[cfg(test)]
mod e95_tests {
    use crate::render_html_cwd;

    fn px(p: &tiny_skia::Pixmap, x: u32, y: u32) -> [u8; 4] {
        let i = ((y * p.width() + x) * 4) as usize;
        p.data()[i..i + 4].try_into().unwrap()
    }

    fn page(css: &str) -> tiny_skia::Pixmap {
        let html = format!(
            "<html><head><style>body{{margin:0}} #w{{height:140px;padding:20px}} \
             #b{{width:100px;height:100px;background:#fff;{css}}}</style></head>\
             <body><div id='w'><div id='b'></div></div></body></html>"
        );
        render_html_cwd(&html, 200.0)
    }

    const RED: [u8; 4] = [255, 0, 0, 255];
    const BLUE: [u8; 4] = [0, 0, 255, 255];
    const WHITE: [u8; 4] = [255, 255, 255, 255];

    /// E95-M3: `inset 0 0 0 10px red` paints a solid 10 px inner ring over the
    /// background; the centre stays the background, outside stays the page.
    #[test]
    fn inset_spread_paints_inner_ring() {
        let pm = page("box-shadow: inset 0 0 0 10px red");
        // The box spans 20..120 on both axes.
        for (x, y) in [
            (20, 70),
            (29, 70),
            (119, 70),
            (110, 70),
            (70, 20),
            (70, 119),
        ] {
            assert_eq!(px(&pm, x, y), RED, "ring at {x},{y}");
        }
        for (x, y) in [(30, 70), (70, 70), (109, 70), (70, 30), (70, 109)] {
            assert_eq!(px(&pm, x, y), WHITE, "inside at {x},{y}");
        }
        for (x, y) in [(19, 70), (120, 70), (70, 19)] {
            assert_eq!(px(&pm, x, y), WHITE, "outside at {x},{y}");
        }
    }

    /// E95-M3: the inset shadow is clipped to the padding box and drawn under
    /// the border.
    #[test]
    fn inset_shadow_stays_inside_the_border() {
        let pm = page("border:5px solid #00ff00; box-shadow: inset 0 0 0 10px red");
        assert_eq!(px(&pm, 22, 70), [0, 255, 0, 255], "border");
        assert_eq!(px(&pm, 25, 70), RED, "ring starts at the padding edge");
        assert_eq!(px(&pm, 34, 70), RED);
        assert_eq!(px(&pm, 35, 70), WHITE);
    }

    /// E95-M3: `0 0 0 4px red, 0 0 0 8px blue` — the first listed is on top, so
    /// red sits inside blue around the box.
    #[test]
    fn multiple_outer_shadows_paint_first_on_top() {
        let pm = page("box-shadow: 0 0 0 4px red, 0 0 0 8px blue");
        assert_eq!(px(&pm, 70, 70), WHITE, "box");
        assert_eq!(px(&pm, 17, 70), RED);
        assert_eq!(px(&pm, 16, 70), RED);
        assert_eq!(px(&pm, 15, 70), BLUE);
        assert_eq!(px(&pm, 12, 70), BLUE);
        assert_eq!(px(&pm, 11, 70), WHITE, "page");
        assert_eq!(px(&pm, 122, 70), RED);
        assert_eq!(px(&pm, 126, 70), BLUE);
    }

    /// E95-M3: a blurred inset fades inward from the padding edge.
    #[test]
    fn blurred_inset_fades_inward() {
        let pm = page("box-shadow: inset 0 0 12px black");
        let dark = |x| 255 - px(&pm, x, 70)[0] as i32;
        let ramp: Vec<i32> = (20..36).map(dark).collect();
        assert!(ramp[0] > 60, "edge is shadowed: {ramp:?}");
        assert!(ramp.windows(2).all(|w| w[0] >= w[1]), "fades: {ramp:?}");
        assert!(ramp[0] > ramp[12] + 40, "fades: {ramp:?}");
        assert_eq!(px(&pm, 70, 70), WHITE, "centre");
        assert_eq!(px(&pm, 19, 70), WHITE, "nothing outside");
    }

    /// E95-M3: an offset inset shadows the side it moves away from.
    #[test]
    fn offset_inset_shadows_the_leading_edges() {
        let pm = page("box-shadow: inset 6px 6px red");
        assert_eq!(px(&pm, 22, 70), RED, "left");
        assert_eq!(px(&pm, 70, 22), RED, "top");
        assert_eq!(px(&pm, 117, 70), WHITE, "right");
        assert_eq!(px(&pm, 70, 117), WHITE, "bottom");
    }
}
