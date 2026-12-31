//! Backgrounds (CSS Backgrounds 3 §3) and mask layers: where the images go.

use std::cell::Cell;

use starfish_layout::{Dimensions, EdgeSizes, NaturalSize, Rect};
use starfish_style::{
    BackgroundLayer, BgAttachment, BgGeometryBox, BgImage, BgRepeat, BgSize, BgSizeAxis, BlendMode,
    ComputedStyle, ImageRendering, LengthPct, StyledTree,
};

use crate::display::{emit_svg_into, inset_radius, used_radius, MaskLayer, PaintCmd, Radii};
use crate::font::FontDb;
use crate::image_store::ImageStore;

thread_local! {
    /// What the window shows of the page, and whether an image was put there.
    static WINDOW: Cell<(Rect, bool)> = const { Cell::new((Rect { x: 0.0, y: 0.0, width: 0.0, height: 0.0 }, false)) };
}

/// E108-M8: `f` with `background-attachment: fixed` being in `window`. Also
/// returns whether something was.
pub(crate) fn in_window<T>(window: Rect, f: impl FnOnce() -> T) -> (T, bool) {
    WINDOW.set((window, false));
    let out = f();
    (out, WINDOW.get().1)
}

/// What draws the images.
#[derive(Clone, Copy)]
pub(crate) struct Sources<'a> {
    pub styled: &'a StyledTree,
    pub fonts: &'a FontDb,
    pub images: &'a ImageStore<'a>,
}

/// The boxes a background is positioned in and clipped to, with their corners.
#[derive(Clone, Copy)]
pub(crate) struct Boxes {
    pub border: (Rect, Radii),
    pub padding: (Rect, Radii),
    pub content: (Rect, Radii),
}

impl Boxes {
    pub(crate) fn of(d: &Dimensions, style: &ComputedStyle) -> Boxes {
        let r = used_radius(style, d.border_box());
        let (b, p) = (&d.border, &d.padding);
        let both = EdgeSizes {
            top: b.top + p.top,
            right: b.right + p.right,
            bottom: b.bottom + p.bottom,
            left: b.left + p.left,
        };
        Boxes {
            border: (d.border_box(), r),
            padding: (d.padding_box(), inset_radius(r, b)),
            content: (d.content_box(), inset_radius(r, &both)),
        }
    }

    fn get(&self, b: BgGeometryBox) -> (Rect, Radii) {
        match b {
            // `text`: the glyphs are cut out of it (`PushTextClip`).
            // shortcut: `no-clip` (of a mask) clips to the border box; leave it
            // out when a masked box's shadow has to show.
            BgGeometryBox::BorderBox | BgGeometryBox::Text | BgGeometryBox::NoClip => self.border,
            BgGeometryBox::PaddingBox => self.padding,
            BgGeometryBox::ContentBox => self.content,
        }
    }
}

/// The colour, then the images of `style`, the last one first. `clip`: for a
/// `border-box` clip, when not the border box.
pub(crate) fn emit(
    boxes: &Boxes,
    clip: Option<(Rect, Radii)>,
    style: &ComputedStyle,
    src: Sources<'_>,
    out: &mut Vec<PaintCmd>,
) {
    let clip_of = |b| match (b, clip) {
        (BgGeometryBox::BorderBox, Some(clip)) => clip,
        // (A box without edges: a part of a table, shown in a cell.)
        (_, Some(clip)) if boxes.content.0 == boxes.border.0 => clip,
        _ => boxes.get(b),
    };
    // E21-M2: the layers blend with each other only: a group of their own.
    let blends = &style.background_blend_mode;
    let blended = blends.iter().any(|m| *m != BlendMode::Normal);
    if blended {
        out.push(PaintCmd::PushBgGroup);
    }
    if style.background_color.a != 0 {
        let (rect, radius) = clip_of(style.background_color_clip);
        out.push(PaintCmd::FillRect { rect, color: style.background_color, radius, blend: BlendMode::Normal });
    }
    for (i, layer) in style.background_layers.iter().enumerate().rev() {
        let mut origin = boxes.get(layer.origin).0;
        if layer.attachment == BgAttachment::Fixed {
            // shortcut: it moves with a scroller or a transformed box around it;
            // map the window into that when a page has one there.
            origin = WINDOW.get().0;
            WINDOW.set((origin, true));
        }
        let blend = if blended { blends[i % blends.len()] } else { BlendMode::Normal };
        let smooth = is_smooth(style);
        Tiling { layer, origin, clip: clip_of(layer.clip), blend, smooth }.emit(&layer.image, src, out);
    }
    if blended {
        out.push(PaintCmd::PopBgGroup);
    }
}

pub(crate) fn is_smooth(style: &ComputedStyle) -> bool {
    !matches!(style.image_rendering, ImageRendering::Pixelated | ImageRendering::CrispEdges)
}

/// What to draw for each `mask` layer of `style`, in the boxes of `d`.
pub(crate) fn masks(d: &Dimensions, style: &ComputedStyle, src: Sources<'_>) -> Vec<MaskLayer> {
    let boxes = Boxes::of(d, style);
    let layer = |m: &starfish_style::MaskSpec| {
        let layer = &m.layer;
        let mut cmds = Vec::new();
        let (origin, clip) = (boxes.get(layer.origin).0, boxes.get(layer.clip));
        Tiling { layer, origin, clip, blend: BlendMode::Normal, smooth: is_smooth(style) }
            .emit(&layer.image, src, &mut cmds);
        MaskLayer { mode: m.mode, composite: m.composite, cmds }
    };
    style.mask.iter().map(layer).collect()
}

/// E212-M3: see `ImageSource::filled_rows`.
pub(crate) fn filled_rows(
    image: &BgImage,
    (w, h): (f32, f32),
    threshold: f32,
    fonts: &FontDb,
    images: &ImageStore,
) -> Option<Vec<Option<(u32, u32)>>> {
    // shortcut: an image this large has no shape; draw it row by row when a page has one.
    let (w, h) = (w.round(), h.round());
    if !(1.0..=4096.0).contains(&w) || !(1.0..=4096.0).contains(&h) {
        return None;
    }
    let all = || BgSizeAxis::Length(LengthPct::Percent(100.0));
    let layer = BackgroundLayer { size: BgSize::Explicit(all(), all()), ..BackgroundLayer::new(image.clone()) };
    let origin = Rect { x: 0.0, y: 0.0, width: w, height: h };
    let clip = (origin, Radii::default());
    let (mut cmds, styled) = (Vec::new(), StyledTree::default());
    Tiling { layer: &layer, origin, clip, blend: BlendMode::Normal, smooth: false }
        .emit(image, Sources { styled: &styled, fonts, images }, &mut cmds);
    if cmds.is_empty() {
        return None; // (It has not come, or is none.)
    }
    let (w, h) = (w as u32, h as u32);
    let drawn = crate::raster::rasterize_rows_on(tiny_skia::Color::TRANSPARENT, &cmds, w, h, 0..h, fonts, images);
    let opaque = |p: &tiny_skia::PremultipliedColorU8| p.alpha() as f32 > threshold * 255.0;
    let row = |r: &[tiny_skia::PremultipliedColorU8]| {
        Some((r.iter().position(opaque)? as u32, r.iter().rposition(opaque)? as u32 + 1))
    };
    Some(drawn.pixels().chunks(w as usize).map(row).collect())
}

/// How one image covers a box.
struct Tiling<'a> {
    /// Its size, position and repetition.
    layer: &'a BackgroundLayer,
    origin: Rect,
    clip: (Rect, Radii),
    blend: BlendMode,
    smooth: bool,
}

/// Painter cap: never more than this many tiles per axis where each is a command
/// of its own, so a 1px image in a huge box can't blow up the display list.
const MAX_TILES_PER_AXIS: usize = 4096;

impl Tiling<'_> {
    fn emit(&self, image: &BgImage, src: Sources<'_>, out: &mut Vec<PaintCmd>) {
        // E48-M3, E215-M5: the sum of the images, all as large as the whole.
        if let BgImage::CrossFade(parts) = image {
            let area = (self.origin.width, self.origin.height);
            let (w, h) = tile_size(self.layer.size, natural_size(image, src.images), area);
            let px = |v| BgSizeAxis::Length(LengthPct::Px(v));
            let layer = BackgroundLayer { size: BgSize::Explicit(px(w), px(h)), ..self.layer.clone() };
            let group = |opacity, blend| PaintCmd::PushLayer { opacity, filter: Vec::new(), blend, mask: None };
            out.push(group(1.0, self.blend));
            for (part, weight) in parts {
                out.push(group(*weight, BlendMode::PlusLighter));
                Tiling { layer: &layer, blend: BlendMode::Normal, ..*self }.emit(part, src, out);
                out.push(PaintCmd::PopLayer);
            }
            out.push(PaintCmd::PopLayer);
            return;
        }
        // E90-M8: an SVG image tiles through the inline-SVG painter.
        let svg = match image {
            BgImage::Url(url) => src.images.peek_svg(url),
            _ => None,
        };
        let raster = match image {
            BgImage::Url(url) => src.images.peek(url),
            _ => None,
        };
        if matches!(image, BgImage::Url(_)) && raster.is_none() && svg.is_none() {
            return;
        }
        let natural = natural_size(image, src.images);
        let (origin, (clip, radius)) = (self.origin, self.clip);
        let (mut w, mut h) = tile_size(self.layer.size, natural, (origin.width, origin.height));
        if w <= 0.0 || h <= 0.0 || clip.width <= 0.0 || clip.height <= 0.0 {
            return;
        }
        let repeat = self.layer.repeat;
        // E93-M5: `round` rescales the tile to fit the area a whole number of times.
        if repeat == BgRepeat::Round {
            let fit = |t: f32, len: f32| if len > 0.0 { len / (len / t).round().max(1.0) } else { t };
            (w, h) = (fit(w, origin.width), fit(h, origin.height));
        }
        let position = self.layer.position;
        let mut x = origin.x + position.0.resolve(origin.width - w);
        let mut y = origin.y + position.1.resolve(origin.height - h);
        let mut again = match repeat {
            BgRepeat::Repeat | BgRepeat::Space | BgRepeat::Round => (true, true),
            BgRepeat::NoRepeat => (false, false),
            BgRepeat::RepeatX => (true, false),
            BgRepeat::RepeatY => (false, true),
        };
        let mut step = (w, h);
        if repeat == BgRepeat::Space {
            match space_axis(w, origin.x, origin.width) {
                Some((first, by)) => (x, step.0) = (first, by),
                None => again.0 = false,
            }
            match space_axis(h, origin.y, origin.height) {
                Some((first, by)) => (y, step.1) = (first, by),
                None => again.1 = false,
            }
        }
        // Not where one tile is enough.
        let covers = |at: f32, len: f32, from: f32, all: f32| at <= from + 0.01 && at + len >= from + all - 0.01;
        again.0 &= !covers(x, w, clip.x, clip.width);
        again.1 &= !covers(y, h, clip.y, clip.height);
        let tile = Rect { x, y, width: w, height: h };
        let pixels = raster.map_or((0, 0), |i| (i.width, i.height));
        let one = |tile: Rect, radius, blend| self.image(image, pixels, tile, radius, blend);
        if svg.is_none() && again == (false, false) {
            if tile == clip {
                let drawn = one(tile, radius, self.blend);
                // An image has no corners of its own.
                let clips = !radius.is_zero() && matches!(drawn, PaintCmd::ImageBlit { .. });
                out.extend(clips.then_some(PaintCmd::PushClip { rect: clip, radius }));
                out.push(drawn);
                out.extend(clips.then_some(PaintCmd::PopClip));
                return;
            }
            let inside = covers(clip.x, clip.width, tile.x, tile.width)
                && covers(clip.y, clip.height, tile.y, tile.height);
            if inside && radius.is_zero() {
                out.push(one(tile, radius, self.blend));
                return;
            }
        }
        if svg.is_none() && !matches!(repeat, BgRepeat::Space | BgRepeat::Round) {
            // Whole pixels, so that all tiles are the same.
            let (w, h) = (w.round().max(1.0), h.round().max(1.0));
            let local = Rect { x: 0.0, y: 0.0, width: w, height: h };
            out.push(PaintCmd::Tiles {
                rect: clip,
                radius,
                tile: Rect { x: x.round(), y: y.round(), width: w, height: h },
                repeat: again,
                image: Box::new(one(local, [0.0; 4].into(), BlendMode::Normal)),
                blend: self.blend,
            });
            return;
        }
        let mut tiles = Vec::new();
        for y in tile_starts(y, step.1, clip.y, clip.height, again.1) {
            let xs = tile_starts(x, step.0, clip.x, clip.width, again.0);
            tiles.extend(xs.iter().map(|&x| Rect { x, y, width: w, height: h }));
        }
        // (A clip takes a little off the colours at the edges of what is drawn in it.)
        let clips = !radius.is_zero() || tiles.iter().any(|t| crate::display::leaves(clip, *t));
        // shortcut: an SVG tile ignores `background-blend-mode` and is drawn
        // again for each tile; rasterise it once if a page repeats many.
        out.extend(clips.then_some(PaintCmd::PushClip { rect: clip, radius }));
        for tile in tiles {
            match svg {
                Some(p) => emit_svg_into(p, src.fonts, src.images, tile, out),
                None => out.push(one(tile, [0.0; 4].into(), self.blend)),
            }
        }
        out.extend(clips.then_some(PaintCmd::PopClip));
    }

    /// `image` drawn over `rect`.
    fn image(
        &self,
        image: &BgImage,
        (width, height): (u32, u32),
        rect: Rect,
        radius: Radii,
        blend: BlendMode,
    ) -> PaintCmd {
        match image {
            BgImage::Gradient(g) => PaintCmd::GradientRect { rect, gradient: g.clone(), radius, blend },
            BgImage::Radial(g) => PaintCmd::RadialRect { rect, gradient: g.clone(), radius, blend },
            BgImage::Conic(g) => PaintCmd::ConicRect { rect, gradient: g.clone(), radius, blend },
            BgImage::Url(src) => PaintCmd::ImageBlit {
                dest: rect,
                src: src.clone(),
                src_crop: Rect { x: 0.0, y: 0.0, width: width as f32, height: height as f32 },
                smooth: self.smooth,
                blend,
            },
            BgImage::CrossFade(_) => unreachable!("drawn as its images"),
        }
    }
}

/// E93-M5: `background-repeat: space` on one axis — the tiles that fit whole
/// spread over `[start, start + len)`, the first and last touching its edges:
/// `(first tile start, step)`. `None` when fewer than two fit (one tile is
/// placed by `background-position` instead).
fn space_axis(tile: f32, start: f32, len: f32) -> Option<(f32, f32)> {
    let n = (len / tile).floor();
    (n >= 2.0).then(|| (start, tile + (len - n * tile) / (n - 1.0)))
}

/// The natural size of `image`; a gradient has none.
fn natural_size(image: &BgImage, images: &ImageStore) -> NaturalSize {
    match image {
        BgImage::Url(url) => starfish_layout::ImageSource::natural_size(images, url).unwrap_or_default(),
        // E215-M5: the mean of those of its images that have one, by their weights.
        BgImage::CrossFade(parts) => {
            let sizes = parts.iter().map(|(i, weight)| (natural_size(i, images), *weight));
            let sized: Vec<_> = sizes.filter_map(|(n, by)| Some((n.width?, n.height?, by))).collect();
            let all: f32 = sized.iter().map(|s| s.2).sum();
            if all <= 0.0 {
                return NaturalSize::default();
            }
            let mean = |of: fn(&(f32, f32, f32)) -> f32| sized.iter().map(|s| of(s) * s.2).sum::<f32>() / all;
            NaturalSize::of(mean(|s| s.0), mean(|s| s.1))
        }
        _ => NaturalSize::default(),
    }
}

/// `background-size` of an image of `natural` size in a box of `(bw, bh)`.
pub(crate) fn tile_size(size: BgSize, natural: NaturalSize, (bw, bh): (f32, f32)) -> (f32, f32) {
    let length = |a: BgSizeAxis, basis: f32| match a {
        BgSizeAxis::Auto => None,
        BgSizeAxis::Length(l) => Some(LengthPct::resolve(l, basis).max(0.0)),
    };
    let NaturalSize { width, height, ratio } = natural;
    let across = |w: f32| ratio.map(|r| w / r).or(height).unwrap_or(bh);
    let along = |h: f32| ratio.map(|r| h * r).or(width).unwrap_or(bw);
    let fit = |cover: bool| match ratio {
        None => (bw, bh),
        Some(r) if (bw / r < bh) == cover => (bh * r, bh),
        Some(r) => (bw, bw / r),
    };
    let axes = match size {
        BgSize::Cover => return fit(true),
        BgSize::Contain => return fit(false),
        BgSize::Explicit(x, y) => (length(x, bw), length(y, bh)),
        _ => (None, None),
    };
    match axes {
        (Some(w), Some(h)) => (w, h),
        (Some(w), None) => (w, across(w)),
        (None, Some(h)) => (along(h), h),
        (None, None) => match (width, height) {
            (Some(w), Some(h)) => (w, h),
            (Some(w), None) => (w, across(w)),
            (None, Some(h)) => (along(h), h),
            (None, None) => fit(false),
        },
    }
}

/// Where the tiles start on one axis: `[first]` if not repeated, else from the
/// first one at or before `start` as far as `len`.
fn tile_starts(first: f32, step: f32, start: f32, len: f32, repeat: bool) -> Vec<f32> {
    if !repeat || step <= 0.0 {
        return vec![first];
    }
    let first = first - ((first - start) / step).ceil().max(0.0) * step;
    let n = ((start + len - first) / step).ceil().clamp(1.0, MAX_TILES_PER_AXIS as f32);
    (0..n as usize).map(|i| first + i as f32 * step).collect()
}
