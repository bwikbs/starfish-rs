//! The flat display list (M5 §3): a pre-order walk of the box tree turning each
//! box into background/border fill-rects and each text run into a glyph run, in
//! correct paint order (parent before child; bg → border → text).

use starfish_dom::{Document, NodeId};
use starfish_layout::{Map, Place}; // E148-M2
use starfish_style::TransformBox; // E148-M4
use starfish_layout::{
    control_label, file_input_label, form_control_kind, input_display, meter_region,
    range_fraction, range_values, select_listbox_rows, select_listbox_rows_list,
    select_option_label, selected_option_text, textarea_lines, textarea_value, BoxKind, BoxStyleRef, EdgeSizes, FontQuery,
    FormControl, LayoutBox, MeterRegion, Rect, SelectRow, TextFlavor, FILE_BUTTON_LABEL,
    FILE_BUTTON_PAD_H,
};
use starfish_style::{ShapeCmd, ShapeControl, ShapeFrom, ShapeKind}; // E138-M4
use starfish_style::{
    BgGeometryBox, BgImage, BlendMode, SvgValue,
    BorderStyle, BoxShadow,
    BgSize, ClipGeometryBox, ClipShape,
    ComputedStyle, ConicGradient, Direction, EmphasisMark, EmphasisShape, FilterFn, Float,
    FontKerning, FontStyle, FontWeight, GradientStop, GradientStopPos,
    Isolation, Length,
    LengthPct,
    LinearGradient, ObjectFit, OffsetAnchor, OffsetPath, OffsetPathValue, OffsetRotate, Outline, Overflow, Position, PseudoElement, RadialGradient, Rgba,
    ScrollbarWidth, StyledTree, TextAlign, TextDecorationLine, TextDecorationStyle, TextOrientation,
    Visibility,
};
use tiny_skia::Transform;

use crate::background::{self, Boxes, Sources}; // E108-M9
use crate::border::Side; // E108-M9
use crate::border_image;
use crate::decoration;
use crate::svg_viewport;
use crate::font::FontDb;
use crate::image_store::{ImageStore, ParsedSvg};

// Re-export the mask types so the rasterizer can refer to them via `crate::display`.
pub use starfish_style::{MaskComposite, MaskMode};

/// E96-M5: corner radii TL, TR, BR, BL — horizontal `x`, vertical `y` (equal
/// for circular corners, built with `[r; 4].into()`). A corner with either
/// radius zero is square; all square = sharp corners (the fast path).
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Radii {
    pub x: [f32; 4],
    pub y: [f32; 4],
}

impl From<[f32; 4]> for Radii {
    fn from(r: [f32; 4]) -> Self {
        Radii { x: r, y: r }
    }
}

impl Radii {
    /// E108-M9: scaled down together until adjacent radii fit each side of a box
    /// (CSS Backgrounds §5.5); a corner with a zero radius is square.
    pub(crate) fn fit(self, w: f32, h: f32) -> Radii {
        let square = |i: usize| self.x[i] <= 0.0 || self.y[i] <= 0.0;
        let x: [f32; 4] = std::array::from_fn(|i| if square(i) { 0.0 } else { self.x[i] });
        let y: [f32; 4] = std::array::from_fn(|i| if square(i) { 0.0 } else { self.y[i] });
        let fit = |len: f32, a: f32, b: f32| if a + b > len { len.max(0.0) / (a + b) } else { 1.0 };
        let f = fit(w, x[0], x[1]).min(fit(w, x[3], x[2])).min(fit(h, y[0], y[3])).min(fit(h, y[1], y[2]));
        Radii { x: x.map(|v| v * f), y: y.map(|v| v * f) }
    }

    /// Every corner square (a corner is square when either radius is ≤ 0).
    pub fn is_zero(&self) -> bool {
        (0..4).all(|i| self.x[i] <= 0.0 || self.y[i] <= 0.0)
    }

    /// Apply `f` to every horizontal and vertical radius.
    pub fn map(self, f: impl Fn(f32) -> f32) -> Radii {
        Radii {
            x: self.x.map(&f),
            y: self.y.map(&f),
        }
    }
}

/// A resolved `mask` (E21-M3), the top layer first: their combined coverage
/// multiplies the offscreen layer's alpha on pop.
#[derive(Debug, Clone, PartialEq)]
pub struct MaskBox {
    pub layers: Vec<MaskLayer>,
}

/// What a layer of a mask draws, and how its coverage comes from that.
#[derive(Debug, Clone, PartialEq)]
pub struct MaskLayer {
    pub mode: MaskMode,
    pub composite: MaskComposite,
    pub cmds: Vec<PaintCmd>,
}

/// E47-M2: one text run's glyph parameters, used to build a glyph coverage mask
/// for `background-clip: text`. The same shaping inputs as a `GlyphRun`/
/// `GlyphShadow` (minus paint color) — the rasterizer re-shapes the run and
/// accumulates each glyph's coverage into the clip mask.
#[derive(Debug, Clone, PartialEq)]
pub struct TextClipGlyph {
    pub origin: (f32, f32),
    pub text: String,
    pub font_size: f32,
    pub weight: FontWeight,
    pub style: FontStyle,
    pub family: Vec<String>,
    pub ascent: f32,
    pub letter_spacing: f32,
    pub word_spacing: f32,
    pub features: Vec<([u8; 4], u32)>,
    pub kerning: FontKerning,
    pub variations: Vec<([u8; 4], f32)>,
}

/// A device-space (page-space) paint command. Coordinates are f32 page pixels;
/// the rasterizer rounds. Colors are straight (non-premultiplied) `Rgba`.
#[derive(Debug, Clone, PartialEq)]
pub enum PaintCmd {
    /// A filled rectangle (a background or one border edge). `radius` is per
    /// corner (TL,TR,BR,BL); all-zero = sharp corners (the fast path).
    FillRect {
        rect: Rect,
        color: Rgba,
        radius: Radii,
        /// Blend mode against the backdrop (E21-M2). `Normal` (the default for
        /// every emit site except a `background-blend-mode` group) → source-over.
        blend: BlendMode,
    },
    /// A dotted, dashed or wavy line of a text decoration, `width` thick, whose
    /// middle goes from `from` to `to`.
    StrokeLine {
        from: (f32, f32),
        to: (f32, f32),
        width: f32,
        color: Rgba,
        style: TextDecorationStyle,
    },
    /// A run of text. `origin` is the content rect's top-left; the baseline is
    /// `origin.1 + ascent`.
    GlyphRun {
        origin: (f32, f32),
        text: String,
        font_size: f32,
        weight: FontWeight,
        style: FontStyle,
        /// The run's font-family list (owned; the run outlives the style borrow).
        family: Vec<String>,
        color: Rgba,
        ascent: f32,
        /// letter-spacing px added after each char (E6-M3 §6).
        letter_spacing: f32,
        /// word-spacing px added at each space (E6-M3 §6).
        word_spacing: f32,
        /// E46-M1 `font-feature-settings`: (tag, value) pairs threaded into the
        /// painter's `shape()` so paint reproduces the measured run; empty = none.
        features: Vec<([u8; 4], u32)>,
        /// E46-M1 `font-kerning`: `None` disables `kern`.
        kerning: FontKerning,
        /// E46-M3 `font-variation-settings`: variable-font (axis, coord) pairs
        /// set on the face before shaping; empty = none.
        variations: Vec<([u8; 4], f32)>,
    },
    /// Blit a decoded image into `dest`. `src` is the raw `<img>` src; the
    /// rasterizer looks the pixels up in the `ImageStore` (E2-M4 §7). `src_crop`
    /// is the source sub-rect (in SOURCE pixels) to sample — object-fit maps it
    /// into `dest` (E15-M1). `smooth` selects bilinear (vs nearest) sampling per
    /// `image-rendering`. The default `object-fit: fill` + `image-rendering: auto`
    /// gives `src_crop` = the full image rect + `smooth: false` (byte-identical
    /// to the original nearest-neighbour stretch).
    ImageBlit {
        dest: Rect,
        src: String,
        src_crop: Rect,
        smooth: bool,
        /// Blend mode against the backdrop (E21-M2). `Normal` everywhere except a
        /// `background-blend-mode` group → source-over.
        blend: BlendMode,
    },
    /// A linear-gradient-filled rect (E2-M5 §1.4), optionally rounded.
    GradientRect {
        rect: Rect,
        gradient: LinearGradient,
        radius: Radii,
        /// Blend mode against the backdrop (E21-M2). `Normal` everywhere except a
        /// `background-blend-mode` group → source-over.
        blend: BlendMode,
    },
    /// A radial-gradient-filled rect (E16-M3), optionally rounded.
    RadialRect {
        rect: Rect,
        gradient: RadialGradient,
        radius: Radii,
        /// Blend mode against the backdrop (E21-M2). `Normal` everywhere except a
        /// `background-blend-mode` group → source-over.
        blend: BlendMode,
    },
    /// A conic-gradient-filled rect (E16-M3), optionally rounded.
    ConicRect {
        rect: Rect,
        gradient: ConicGradient,
        radius: Radii,
        /// Blend mode against the backdrop (E21-M2). `Normal` everywhere except a
        /// `background-blend-mode` group → source-over.
        blend: BlendMode,
    },
    /// E108-M9: the border (top, right, bottom, left) with the outer box `rect`.
    Border { rect: Rect, radius: Radii, sides: [Side; 4] },
    /// E108-M9: the part `crop` of a gradient of the size `size`, over `rect`.
    GradientPart { rect: Rect, crop: Rect, size: (f32, f32), image: BgImage },
    /// E108-M9: `image`, drawn over `tile`'s size at the origin, at `tile` and
    /// again beside it along the `repeat` axes, where that is in `rect`.
    Tiles {
        rect: Rect,
        radius: Radii,
        tile: Rect,
        repeat: (bool, bool),
        image: Box<PaintCmd>,
        blend: BlendMode,
    },
    /// A text-shadow glyph layer (E16-M3): the same shaped run as a `GlyphRun`,
    /// painted at the shadow offset in the shadow color, optionally blurred. Emitted
    /// just before the matching `GlyphRun`.
    GlyphShadow {
        origin: (f32, f32),
        text: String,
        font_size: f32,
        weight: FontWeight,
        style: FontStyle,
        family: Vec<String>,
        color: Rgba,
        ascent: f32,
        letter_spacing: f32,
        word_spacing: f32,
        /// E46-M1: see `GlyphRun`.
        features: Vec<([u8; 4], u32)>,
        /// E46-M1: see `GlyphRun`.
        kerning: FontKerning,
        /// E46-M3: see `GlyphRun`.
        variations: Vec<([u8; 4], f32)>,
        /// Gaussian blur radius in px (0 = sharp).
        blur: f32,
    },
    /// A rounded border drawn as a ring: the area between the outer
    /// (border-box) rounded path and the inner (padding-box) rounded path,
    /// filled with `color`. The interior is left untouched so a transparent
    /// background shows through (E2-M5 §5.2).
    FillRing {
        outer: Rect,
        outer_radius: Radii,
        inner: Rect,
        inner_radius: Radii,
        color: Rgba,
    },
    /// An outset box-shadow behind the box (E2-M5 §3.3). E95-M3: `inset` = an
    /// inner shadow; `rect`/`radius` are then the padding box and inner radii.
    BoxShadow {
        rect: Rect,
        radius: Radii,
        color: Rgba,
        blur: f32,
        spread: f32,
        offset: (f32, f32),
        inset: bool,
    },
    /// Begin an offscreen layer wrapping the box + its subtree (§4.2). The layer
    /// is composited at `opacity` on pop; `filter` (E21-M1) is applied to the
    /// layer pixels before compositing (empty = none); `blend` (E21-M2,
    /// `mix-blend-mode`) selects the composite mode against the backdrop (`Normal`
    /// = source-over).
    PushLayer {
        opacity: f32,
        filter: Vec<FilterFn>,
        blend: BlendMode,
        /// `mask-image` (E21-M3): when `Some`, the layer's alpha is multiplied by
        /// the mask source's coverage (after `filter`) before compositing. `None`
        /// = no mask (byte-identical to the pre-M3 layer).
        mask: Option<MaskBox>,
    },
    /// Composite the current layer at its opacity, after applying its filter (§4.2).
    PopLayer,
    /// Apply a `backdrop-filter` (E21-M3) to the current backdrop region `rect`
    /// in place: snapshot the destination's `rect`, filter it, and draw it back.
    /// Emitted BEFORE the box's own `PushLayer`, so it filters the parent backdrop
    /// rather than the box's own fresh layer. Empty `filter` = no-op.
    /// E138-M2: a list with a `url()` in it is in `graph` instead: the layers of
    /// `filter_layers`, the first function's last.
    /// E138-M9: `clips`: the `Push*Clip*`s that cut the result.
    ApplyBackdropFilter {
        rect: Rect,
        filter: Vec<FilterFn>,
        graph: Vec<PaintCmd>,
        clips: Vec<PaintCmd>,
    },
    /// Begin an isolated background sub-layer for `background-blend-mode` (E21-M2):
    /// the bg color + each image layer are drawn into a transparent offscreen, the
    /// later layers blending with the earlier ones, then the group is composited
    /// source-over onto the backdrop (isolation).
    PushBgGroup,
    /// Composite the current bg group source-over onto the backdrop (E21-M2).
    PopBgGroup,
    /// E47-M2: begin a `background-clip: text` layer. The bracketed background
    /// commands are drawn into an offscreen layer; on `PopTextClip` the layer's
    /// alpha is multiplied by the union of `glyphs`' coverage (true glyph shapes),
    /// so the background only shows through the element's text. Empty `glyphs`
    /// (no text descendants) masks everything away (nothing paints).
    PushTextClip { glyphs: Vec<TextClipGlyph> },
    /// Composite the current text-clip layer, masked by its glyph coverage.
    PopTextClip,
    /// Begin an offscreen transform layer wrapping the box + its subtree. The
    /// subtree is painted at its normal absolute position into the layer; the
    /// layer is composited back via `draw_pixmap` with `matrix` (E5-M3 §4).
    /// `matrix` is a,b,c,d,e,f (→ `Transform::from_row`).
    PushTransform { matrix: [f32; 6] },
    /// E148-M2: the same (it ends with `PopTransform` too) for a matrix in space:
    /// row by row, where the point (x, y, 1) goes, as x and y times w, and w.
    PushPerspective { matrix: Box<[f32; 9]> },
    /// Composite the current transform layer through its matrix.
    PopTransform,
    /// Begin a clip region for `overflow: hidden|clip` (E13-M4): children/floats/
    /// positioned descendants painted until the matching `PopClip` are clipped to
    /// `rect` (the padding box), with per-corner `radius`. The box's own bg/border
    /// are emitted before the push, so they are not clipped.
    PushClip { rect: Rect, radius: Radii },
    /// Begin a `clip-path` region (E32-M1): the box (bg/border + content +
    /// descendants) is clipped to `shape` resolved against `border_box`. Closed
    /// by `PopClip`.
    PushClipPath { shape: ClipShape, border_box: Rect },
    /// E38-M3: begin an SVG `clip-path="url(#cp)"` region: the referencing
    /// element (shape or `<g>` subtree) painted until the matching `PopClip` is
    /// clipped to the UNION of `geoms` (each a clipPath child shape's user-space
    /// geometry + its device transform `[a,b,c,d,e,f]`). Closed by `PopClip`.
    /// `clipPathUnits=userSpaceOnUse` only (MVP); union = non-zero fill of all
    /// child paths into one mask.
    PushSvgClip { geoms: Vec<ClipGeom> },
    /// E55-M3: begin an SVG `mask="url(#m)"` region. The referencing element
    /// (shape or subtree) is painted into an offscreen layer until the matching
    /// `PopLayer`; on pop, the layer's premultiplied bytes are multiplied by the
    /// luminance × alpha coverage of `mask_cmds` (the `<mask>`'s children rendered
    /// into a scratch pixmap). A white mask shape → fully visible; black/absent →
    /// hidden. This is a TRUE luminance mask (not a clip-to-shapes approximation).
    PushSvgMask { mask_cmds: Vec<PaintCmd> },
    /// E100-M2: begin an SVG `<filter>` region (`filter="url(#f)"` on an SVG
    /// element, or `filter: url(#f)` on a box). The element is painted into an
    /// offscreen layer until the matching `PopLayer`; on pop the filter graph
    /// runs over its region and the output replaces the element's painting.
    PushSvgFilter {
        filter: Box<crate::svg_filter::SvgFilter>,
    },
    /// Composite the clip layer back through its clip mask (E13-M4).
    PopClip,
    /// A single SVG shape, flattened from an `<svg>` subtree at build time
    /// (E9-M1 §5.2). `transform` (a,b,c,d,e,f) is the effective user→canvas
    /// transform (viewBox · ancestor `<g>` · own `transform`, E9-M3 §1);
    /// geometry is in user coords. `fill`/`stroke` are already alpha-folded
    /// (shape opacity × paint opacity); `None` ⇒ no paint. (E9-M3 §4)
    SvgShape {
        geom: SvgGeom,
        transform: [f32; 6],
        fill: Option<SvgPaint>,
        /// Fill rule for the geometry (E9-M2 §5).
        fill_rule: SvgFillRule,
        stroke: Option<SvgPaint>,
        /// Stroke width in USER units (scaled by `transform`).
        stroke_width: f32,
        /// Stroke line cap (E9-M2 §5).
        stroke_cap: SvgLineCap,
        /// Stroke line join (E9-M2 §5).
        stroke_join: SvgLineJoin,
        /// Dash pattern etc. beyond width/cap/join (E74). Default ⇒ solid.
        stroke_style: SvgStrokeStyle,
        /// The shape's user-space bounding box (objectBoundingBox mapping, §4.4).
        bbox: Rect,
    },
    /// A `<canvas>` 2D bitmap (E20-M1): `ops` are replayed into a transparent
    /// `backing` (CSS-px) pixmap, then that pixmap is scaled/composited into
    /// `rect` (the canvas content box) source-over.
    Canvas {
        rect: Rect,
        /// Backing pixmap size in canvas-coordinate px (width attr, height attr).
        backing: (f32, f32),
        ops: Vec<starfish_dom::CanvasOp>,
    },
}

/// A resolved SVG paint: a solid color or a gradient (E9-M3 §4.1).
#[derive(Debug, Clone, PartialEq)]
pub enum SvgPaint {
    Color(Rgba),
    Gradient(SvgGradient),
}

/// A gradient fully resolved at build time except the objectBoundingBox→user
/// mapping, which raster applies once it knows the shape's bbox (E9-M3 §4.4).
#[derive(Debug, Clone, PartialEq)]
pub struct SvgGradient {
    pub kind: GradKind,
    /// Reuses `{color, pos}` (resolve_stops-compatible, E9-M3 §4.2).
    pub stops: Vec<starfish_style::GradientStop>,
    pub units: GradUnits,
    /// E108-M4: `gradientTransform`.
    pub transform: [f32; 6],
    /// E108-M4: `spreadMethod`.
    pub spread: GradSpread,
}

/// E108-M4: `spreadMethod`: what is painted past the last stop.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GradSpread {
    Pad,
    Reflect,
    Repeat,
}

/// The gradient geometry: linear endpoints or a radial center+radius (§4.1).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum GradKind {
    Linear { x1: f32, y1: f32, x2: f32, y2: f32 },
    Radial { cx: f32, cy: f32, r: f32 },
}

/// `gradientUnits` (§4.1).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GradUnits {
    ObjectBoundingBox,
    UserSpaceOnUse,
}

/// `id` → resolved gradient (E9-M3 §4.2).
type GradientRegistry = std::collections::HashMap<String, SvgGradient>;

/// The geometry of one SVG basic shape, in user-space coordinates (E9-M1 §5.2).
/// NOTE: not `Copy` — `Path` carries a `Vec` (E9-M2 §3.1).
#[derive(Debug, Clone, PartialEq)]
pub enum SvgGeom {
    /// Rectangle (`rx`/`ry` corner radii; 0 ⇒ sharp).
    Rect {
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        rx: f32,
        ry: f32,
    },
    /// Ellipse (circle ⇒ `rx == ry == r`).
    Ellipse { cx: f32, cy: f32, rx: f32, ry: f32 },
    /// Line (stroke only; fill ignored).
    Line { x1: f32, y1: f32, x2: f32, y2: f32 },
    /// A `<path>` (or polygon/polyline) as an absolute op list (E9-M2).
    Path(Vec<crate::svg_path::PathOp>),
}

/// A shape of a `<clipPath>`, its matrix, and its `clip-rule` (E138-M3).
pub type ClipGeom = (SvgGeom, [f32; 6], SvgFillRule);

/// SVG `fill-rule` (E9-M2 §5).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SvgFillRule {
    NonZero,
    EvenOdd,
}

/// SVG `stroke-linecap` (E9-M2 §5).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SvgLineCap {
    Butt,
    Round,
    Square,
}

/// SVG `stroke-linejoin` (E9-M2 §5).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SvgLineJoin {
    Miter,
    Round,
    Bevel,
}

/// SVG initial `stroke-miterlimit` (also tiny-skia's default).
const SVG_DEFAULT_MITER_LIMIT: f32 = 4.0;

/// SVG stroke parameters beyond width/cap/join (E74). `Default` is the SVG
/// initial state (a solid stroke, miter limit 4), so shapes without these
/// properties paint exactly as before.
#[derive(Debug, Clone, PartialEq)]
pub struct SvgStrokeStyle {
    /// `stroke-dasharray` in user units, already normalized (E74-M1): an even
    /// number (≥ 2) of non-negative finite lengths with a positive sum.
    /// `None` ⇒ solid.
    pub dash: Option<Vec<f32>>,
    /// `stroke-dashoffset` in user units (only meaningful with `dash`).
    pub dash_offset: f32,
    /// `stroke-miterlimit` (E74-M2): ≥ 1, initial 4.
    pub miter_limit: f32,
    /// `paint-order` puts `stroke` before `fill` (E74-M3): stroke first, so the
    /// fill covers the stroke's inner half.
    pub stroke_first: bool,
    /// `vector-effect: non-scaling-stroke` (E74-M3): width and dashes are in
    /// canvas px, unaffected by the shape's transform.
    pub non_scaling: bool,
}

impl Default for SvgStrokeStyle {
    fn default() -> Self {
        SvgStrokeStyle {
            dash: None,
            dash_offset: 0.0,
            miter_limit: SVG_DEFAULT_MITER_LIMIT,
            stroke_first: false,
            non_scaling: false,
        }
    }
}

/// Does a `paint-order` value paint the stroke before the fill (E74-M3)?
fn paint_order_stroke_first(v: &str) -> bool {
    let order = paint_order(v);
    order.iter().position(|w| *w == "stroke") < order.iter().position(|w| *w == "fill")
}

/// The order a `paint-order` value gives: it is `normal` or a list of `fill` /
/// `stroke` / `markers`; those omitted follow in this order. Invalid values
/// (unknown or repeated keywords) ⇒ `normal`.
fn paint_order(v: &str) -> [&str; 3] {
    let normal = ["fill", "stroke", "markers"];
    let words: Vec<&str> = v.split_whitespace().collect();
    if words.iter().any(|w| !normal.contains(w))
        || (1..words.len()).any(|i| words[..i].contains(&words[i]))
    {
        return normal;
    }
    let mut order = words.iter().copied().chain(normal.into_iter().filter(|w| !words.contains(w)));
    std::array::from_fn(|_| order.next().expect("three different words"))
}

/// Parse a `stroke-dasharray` value (E74-M1). Lengths are comma and/or
/// whitespace separated unitless/px user lengths. Per SVG, an odd-length list
/// is repeated to make it even; `none`, an empty or unparseable list, any
/// negative value, or an all-zero sum ⇒ `None` (render solid).
fn parse_dasharray(s: &str, length: impl Fn(&str) -> Option<f32>) -> Option<Vec<f32>> {
    let s = s.trim();
    if s.eq_ignore_ascii_case("none") {
        return None;
    }
    // Commas and/or whitespace separate values; an empty slot between commas
    // (`5,,3`, a leading/trailing comma) makes the whole list invalid.
    let mut v = Vec::new();
    for part in s.split(',') {
        let mut any = false;
        for t in part.split_whitespace() {
            v.push(length(t).filter(|x| *x >= 0.0)?);
            any = true;
        }
        if !any {
            return None;
        }
    }
    if v.is_empty() || v.iter().sum::<f32>() <= 0.0 {
        return None;
    }
    if v.len() % 2 == 1 {
        v.extend_from_within(..);
    }
    Some(v)
}

impl PaintCmd {
    /// E148-M2: begin what `m` transforms.
    pub(crate) fn through(m: Map) -> PaintCmd {
        match m {
            Map::Flat(matrix) => PaintCmd::PushTransform { matrix },
            Map::Deep(_) => {
                PaintCmd::PushPerspective { matrix: Box::new(m.plane().map(|v| v as f32)) }
            }
        }
    }
}

/// Construct a sharp-cornered fill rect (the common case; radius `[0;4]`).
fn fill(rect: Rect, color: Rgba) -> PaintCmd {
    PaintCmd::FillRect {
        rect,
        color,
        radius: [0.0; 4].into(),
        blend: BlendMode::Normal,
    }
}

/// Paint role of a box, deciding which pass paints its subtree (§5). Order of
/// precedence: positioned > float > in-flow.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Role {
    InFlow,
    Float,
    Positioned,
}

pub(crate) fn role(b: &LayoutBox, styled: &StyledTree) -> Role {
    // Only genuine element boxes carry float/position; line/anonymous/text/marker
    // boxes borrow the container's style ref, so never reclassify them.
    let replaced = matches!(
        b.kind(),
        BoxKind::Image
            | BoxKind::Svg
            | BoxKind::FormControl
            | BoxKind::Media
            | BoxKind::Canvas
            | BoxKind::Embed
    );
    if !replaced
        && !matches!(
            b.kind(),
            BoxKind::BlockContainer | BoxKind::InlineBlock | BoxKind::InlineBox
        )
    {
        return Role::InFlow;
    }
    let Some(s) = b.own_style(styled) else {
        return Role::InFlow;
    };
    // E91-M6: a replaced box has its own role only when it is its element's box
    // (`Node`). A `content: url()` image borrows its pseudo's `Generated` ref, and
    // a `list-style-image` marker borrows the `<li>`'s ref (flagged, as in the
    // inline pass, by `text == list_style_image`).
    // shortcut: an `<img>` whose src equals an inherited `list-style-image` url
    // reads as a marker (stays in flow), fix if layout tags marker boxes.
    if replaced && !own_replaced_box(b, s) {
        return Role::InFlow;
    }
    if s.position != Position::Static {
        Role::Positioned
    } else if s.float != Float::None {
        Role::Float
    } else {
        Role::InFlow
    }
}

/// E91-M6: true when a replaced box is its element's own box (`Node`); a
/// `content: url()` image borrows its pseudo's `Generated` ref and a
/// `list-style-image` marker the `<li>`'s ref (flagged by `text ==
/// list_style_image`, as in the inline pass).
fn own_replaced_box(b: &LayoutBox, s: &ComputedStyle) -> bool {
    matches!(b.style, BoxStyleRef::Node(_))
        && !(b.kind() == BoxKind::Image && s.list_style_image.as_deref() == b.text())
}

/// E92-M3: used corner radii — the px radii plus `%` radii resolved against the
/// border box `bb`. E96-M5: a `%` resolves against the width (horizontal) and
/// height (vertical), so a non-square box gets elliptical corners (a square one
/// stays circular, as before: a `%` over 50 is clamped in the painter); the
/// `a / b` vertical radii come from `border_radius_v`.
pub(crate) fn used_radius(s: &ComputedStyle, bb: Rect) -> Radii {
    let v = s.border_radius_v.as_deref();
    corners(s.border_radius, s.border_radius_pct, v, (bb.width, bb.height))
}

/// The radii (`v`: the vertical ones) in a box of this size.
pub(crate) fn corners(px: [f32; 4], pct: [f32; 4], v: Option<&[[f32; 4]; 2]>, (w, h): (f32, f32)) -> Radii {
    let (vpx, vpct) = v.map_or((px, pct), |v| (v[0], v[1]));
    Radii { x: resolve_radius(px, pct, w), y: resolve_radius(vpx, vpct, h) }.fit(w, h)
}

/// E96-M5: px radii plus `%` radii of the side length `len`.
fn resolve_radius(px: [f32; 4], pct: [f32; 4], len: f32) -> [f32; 4] {
    std::array::from_fn(|i| px[i] + pct[i] / 100.0 * len.max(0.0))
}

/// The display list of the laid-out box tree, in the order of `order::walk`.
pub fn build_display_list(
    root: &LayoutBox,
    styled: &StyledTree,
    fonts: &FontDb,
    images: &ImageStore,
    doc: &Document,
    canvas: (f32, f32),
) -> Vec<PaintCmd> {
    let mut out = Vec::new();
    let src = Sources { styled, fonts, images };
    emit_canvas_background(root, doc, canvas, src, &mut out);
    let canvas = out.len();
    let mut painter = Painter { styled, fonts, images, doc, out: &mut out, ends: Vec::new() };
    crate::order::walk(root, styled, doc, &mut painter);
    if needs_layer(root, styled) {
        // The root's filter and opacity apply to the canvas background too.
        let layer = |c: &PaintCmd| matches!(c, PaintCmd::PushLayer { .. });
        if let Some(at) = out.iter().position(layer) {
            out[..=at].rotate_left(canvas);
        }
    }
    out
}

/// The element whose background is the canvas's (CSS Backgrounds 3 §2.11.2):
/// the root, or the `<body>` of an HTML root that has none.
fn canvas_source(doc: &Document, styled: &StyledTree, root: NodeId) -> Option<NodeId> {
    let paints = |n: &NodeId| {
        styled.get(*n).is_some_and(|s| {
            s.display != starfish_style::Display::None
                && (s.background_color.a != 0 || !s.background_layers.is_empty())
        })
    };
    let mut body = std::iter::successors(doc.first_child(root), |&c| doc.next_sibling(c));
    let body = || {
        let found = body.find(|&n| doc.tag_name(n) == Some("body"));
        let kept = |n| styled.get(n).is_some_and(|s| s.contains()); // E142-M5
        found.filter(|&b| doc.tag_name(root) == Some("html") && !kept(root) && !kept(b))
    };
    styled.get(root).filter(|s| s.display != starfish_style::Display::None)?;
    Some(root).filter(paints).or_else(body).filter(paints)
}

/// `b` is the box of `canvas_source`, whose background is painted already.
fn gives_canvas(b: &LayoutBox, styled: &StyledTree, doc: &Document) -> bool {
    let BoxStyleRef::Node(n) = b.style else { return false };
    let root = match doc.tag_name(n) {
        Some("body") => doc.parent(n),
        _ => Some(n).filter(|&n| doc.parent(n) == Some(doc.root())),
    };
    root.is_some_and(|r| {
        doc.parent(r) == Some(doc.root()) && canvas_source(doc, styled, r) == Some(n)
    })
}

/// E108-M4: the background of the canvas, positioned as the root box's own.
fn emit_canvas_background(
    root: &LayoutBox,
    doc: &Document,
    (width, height): (f32, f32),
    src: Sources<'_>,
    out: &mut Vec<PaintCmd>,
) {
    let source = canvas_source(doc, src.styled, root.style.node());
    let Some(style) = source.and_then(|n| src.styled.get(n)) else { return };
    let mut style = style.clone();
    style.background_color_clip = BgGeometryBox::BorderBox;
    for layer in &mut style.background_layers {
        layer.clip = BgGeometryBox::BorderBox;
    }
    let canvas = (Rect { x: 0.0, y: 0.0, width, height }, [0.0; 4].into());
    let boxes = Boxes::of(root.dimensions(), &style);
    background::emit(&boxes, Some(canvas), &style, src, out);
}

/// `order::Visit` for the display list.
struct Painter<'a> {
    styled: &'a StyledTree,
    fonts: &'a FontDb,
    images: &'a ImageStore<'a>,
    doc: &'a Document,
    out: &'a mut Vec<PaintCmd>,
    /// What ends each open box and clip.
    ends: Vec<Vec<PaintCmd>>,
}

/// E148-M5: the whole pixels a clip ends on.
fn to_pixels(r: Rect) -> Rect {
    let (x, y) = (r.x.round(), r.y.round());
    let (right, bottom) = ((r.x + r.width).round(), (r.y + r.height).round());
    Rect { x, y, width: right - x, height: bottom - y }
}

impl<'a> crate::order::Visit<'a> for Painter<'_> {
    fn open(&mut self, b: &'a LayoutBox, m: Option<Map>) {
        let Painter { styled, fonts, images, doc, .. } = *self;
        let out = &mut *self.out;
        let mut ends = Vec::new();
        // The transform is outside of the opacity layer (E5-M3 §3.2).
        if let Some(m) = m {
            ends.extend(vec![PaintCmd::PopTransform; push_transform(b, m, out)]);
        }
        let mut clips = Vec::new();
        // E32-M1: of the whole box, background and border too.
        match clip_path_of(b, styled) {
            // E138-M3: one that names no `<clipPath>` clips nothing.
            Some((ClipShape::Url(url), rect)) => {
                let geoms = box_clip_geoms(doc, styled, &url, rect);
                clips.extend(geoms.map(|geoms| PaintCmd::PushSvgClip { geoms }));
            }
            Some((shape, border_box)) => clips.push(PaintCmd::PushClipPath { shape, border_box }),
            None => {}
        }
        if let Some(rect) = clip_rect_of(b, styled) {
            clips.push(PaintCmd::PushClip { rect, radius: [0.0; 4].into() });
        }
        // E21-M3: filters what is under this box, so it comes before its layer.
        // E108-M6: not of the root, which has nothing under it.
        let root = matches!(b.style, BoxStyleRef::Node(n) if doc.parent(n) == Some(doc.root()));
        if let Some((rect, filter)) = backdrop_of(b, styled).filter(|_| !root) {
            // E138-M2: a `url()` to a missing `<filter>` drops the whole list.
            let graph = match has_url(&filter) {
                // There may be a frame's or a link's pixels behind it: tainted.
                true => filter_layers(b, &filter, rect, true, doc, images),
                false => Some(Vec::new()),
            };
            if let Some(graph) = graph {
                let filter = if graph.is_empty() { filter } else { Vec::new() };
                // E138-M9: it is cut as the box itself is, and by its corners.
                let mut clips = clips.clone();
                let radius = b.style(styled).map_or(Radii::default(), |s| used_radius(s, rect));
                if !radius_is_zero(radius) {
                    clips.push(PaintCmd::PushClip { rect, radius });
                }
                out.push(PaintCmd::ApplyBackdropFilter { rect, filter, graph, clips });
            }
        }
        // E100-M2: `url(#f)` filters add nested layers.
        if let Some(mut l) = layer_effect(b, Sources { styled, fonts, images }) {
            // E138-M3: the clips cut what the filter makes, too (Filter Effects 1 §3).
            let inside = if clips.is_empty() { Vec::new() } else { std::mem::take(&mut l.1) };
            let n = push_layer_effect(b, &l, styled, doc, images, out);
            ends.extend(vec![PaintCmd::PopLayer; n]);
            ends.extend(vec![PaintCmd::PopClip; clips.len()]);
            out.append(&mut clips);
            if !inside.is_empty() {
                let l = (1.0, inside, BlendMode::Normal, None);
                let n = push_layer_effect(b, &l, styled, doc, images, out);
                ends.extend(vec![PaintCmd::PopLayer; n]);
            }
        }
        ends.extend(vec![PaintCmd::PopClip; clips.len()]);
        out.append(&mut clips);
        ends.reverse();
        self.ends.push(ends);
    }

    fn close(&mut self) {
        self.out.extend(self.ends.pop().unwrap_or_default());
    }

    fn enter(&mut self, b: &'a LayoutBox) {
        let mut ends = Vec::new();
        if let Some((mut rect, radius)) = clip_of(b, self.styled) {
            // E148-M5: it ends on whole pixels, as the box does.
            if radius_is_zero(radius) {
                rect = to_pixels(rect);
            }
            self.out.push(PaintCmd::PushClip { rect, radius });
            ends.push(PaintCmd::PopClip);
        }
        // E37-M2: the content moves by the scroll offset inside the clip.
        if let Some((x, y)) = scroll_offset_of(b, self.styled, self.doc) {
            self.out.push(PaintCmd::PushTransform { matrix: [1.0, 0.0, 0.0, 1.0, -x, -y] });
            ends.push(PaintCmd::PopTransform);
        }
        ends.reverse();
        self.ends.push(ends);
    }

    fn leave(&mut self) {
        self.close();
    }

    fn paint(&mut self, b: &'a LayoutBox) {
        emit_self(b, self.styled, self.fonts, self.images, self.doc, self.out);
    }

    fn lines(&mut self, b: &'a LayoutBox) {
        emit_border_lines(b, self.out);
    }

    fn bars(&mut self, b: &'a LayoutBox) {
        self.out.extend(scrollbar_of(b, self.styled, self.doc).into_iter().flatten());
    }
}

/// Whether `b` has an effect on all that is in it at once, which makes it a
/// stacking context (E54-M2).
pub(crate) fn has_effects(b: &LayoutBox, styled: &StyledTree) -> bool {
    needs_layer(b, styled)
        || layer_transform(b, styled).is_some()
        || clip_path_of(b, styled).is_some()
        || clip_rect_of(b, styled).is_some()
        || b.contained(styled) != (false, false) // E142-M1
        // E148-M2: CSS Transforms 2 §4.2, §8; CSS Will Change 1 §3.
        || !matches!(b.kind(), BoxKind::LineBox | BoxKind::InlineBox | BoxKind::TextRun)
            && b.own_style(styled).is_some_and(|s| {
                s.transform_style_preserve3d || s.perspective().is_some() || s.will_change_cb
            })
}

/// E90-M8: whether `b` applies its element's effects (transform, layer, clips,
/// scroll): not when it borrows `parent`'s style ref (line / anonymous / text
/// boxes of a block).
pub(crate) fn owns_effects(b: &LayoutBox, parent: &LayoutBox) -> bool {
    // E108-M7: those in an anonymous box borrow the ref of the element around it.
    let borrowed = matches!(parent.style, BoxStyleRef::Anonymous(n) if b.style == BoxStyleRef::Node(n));
    b.style != parent.style && !borrowed
}

/// Whether a box needs an offscreen layer —
/// when `opacity < 1.0` OR a non-empty `filter` OR `mix-blend-mode != Normal` OR
/// a `mask` OR a `backdrop-filter` OR `isolation: isolate` (which forces a group
/// so descendant blending is confined to this subtree), else `None` (the fast
/// path, byte-identical to no layer). (E2-M5 §4.2, E21-M1/M2/M3, E32-M3)
fn needs_layer(b: &LayoutBox, styled: &StyledTree) -> bool {
    b.own_style(styled).is_some_and(|s| {
        s.opacity < 1.0
            || !s.filter.is_empty()
            || s.mix_blend_mode != BlendMode::Normal
            || !s.mask.is_empty()
            || s.isolation == Isolation::Isolate
            // E138-M1: a Backdrop Root: a `backdrop-filter` in it sees only the group.
            || !s.backdrop_filter.is_empty()
            || s.will_change_root
            || s.view_transition_named
    })
}

/// The (opacity, filter, blend, mask) of that layer.
fn layer_effect(
    b: &LayoutBox,
    src: Sources<'_>,
) -> Option<(f32, Vec<FilterFn>, BlendMode, Option<MaskBox>)> {
    let s = b.own_style(src.styled).filter(|_| needs_layer(b, src.styled))?;
    let layers = background::masks(b.dimensions(), s, src);
    let mask = (!layers.is_empty()).then_some(MaskBox { layers });
    Some((s.opacity, s.filter.clone(), s.mix_blend_mode, mask))
}

/// E100-M2: push the layer `layer_effect` asks for. A `url(#f)` in its
/// filter list becomes a `PushSvgFilter` inside it, each CSS function its own
/// layer, nested so the list applies first to last. A `url()` to a missing
/// `<filter>` drops the whole list (spec). Returns how many layers were
/// pushed (each popped by a `PopLayer`).
#[allow(clippy::too_many_arguments)]
fn push_layer_effect(
    b: &LayoutBox,
    (opacity, filter, blend, mask): &(f32, Vec<FilterFn>, BlendMode, Option<MaskBox>),
    styled: &StyledTree,
    doc: &Document,
    images: &ImageStore,
    out: &mut Vec<PaintCmd>,
) -> usize {
    let has_url = has_url(filter);
    out.push(PaintCmd::PushLayer {
        opacity: *opacity,
        filter: if has_url { Vec::new() } else { filter.clone() },
        blend: *blend,
        mask: mask.clone(),
    });
    // A frame or plugin's content may be cross-origin: no `url()` filter
    // reads it (the security rule browsers apply).
    // shortcut: same-origin, unsandboxed frames are skipped too; check the
    // frame's origin if pages filter their own frames.
    let frame = matches!(
        doc.tag_name(b.style.node()),
        Some("iframe" | "embed" | "object")
    );
    if !has_url || frame {
        return 1;
    }
    // The bounding box takes in what the box's descendants paint (transforms too).
    let ink = box_ink_bounds(b, styled, Place::default());
    let layers = filter_layers(b, filter, ink, false, doc, images).unwrap_or_default();
    let n = layers.len();
    out.extend(layers);
    1 + n
}

fn has_url(filter: &[FilterFn]) -> bool {
    filter.iter().any(|f| matches!(f, FilterFn::Url(_)))
}

/// One layer for each function of `filter`, the first one's innermost (last),
/// for what `b` has in `ink`. `None`: a `<filter>` is missing.
fn filter_layers(
    b: &LayoutBox,
    filter: &[FilterFn],
    ink: Rect,
    tainted: bool,
    doc: &Document,
    images: &ImageStore,
) -> Option<Vec<PaintCmd>> {
    // E104-M5: without `svg-filters` a `url()` is a missing filter.
    if cfg!(not(feature = "svg-filters")) {
        return None;
    }
    // The user space of a box: its border box, origin at the top left.
    let bb = b.dimensions().border_box();
    let target = crate::svg_filter::Target {
        bbox: Rect {
            x: ink.x - bb.x,
            y: ink.y - bb.y,
            width: ink.width,
            height: ink.height,
        },
        m: [1.0, 0.0, 0.0, 1.0, bb.x, bb.y],
        viewport: (bb.width, bb.height),
    };
    // A link in or around the box may paint `:visited` colors.
    // shortcut: SVG elements' sources are never tainted; walk their links
    // too if that matters.
    let is_link =
        |n: NodeId| doc.tag_name(n) == Some("a") && doc.get_attribute(n, "href").is_some();
    let link = tainted || {
        let mut up = Some(b.style.node());
        let mut found = false;
        while let Some(n) = up {
            found |= is_link(n);
            up = doc.parent(n);
        }
        let mut stack = doc.children(b.style.node());
        while let Some(n) = stack.pop().filter(|_| !found) {
            found |= is_link(n);
            stack.extend(doc.children(n));
        }
        found
    };
    let mut layers = Vec::new();
    for f in filter.iter().rev() {
        let FilterFn::Url(u) = f else {
            layers.push(PaintCmd::PushLayer {
                opacity: 1.0,
                filter: vec![f.clone()],
                blend: BlendMode::Normal,
                mask: None,
            });
            continue;
        };
        // shortcut: only same-document `url(#id)` filters resolve; an
        // external `file.svg#id` counts as missing.
        let n = u
            .strip_prefix('#')
            .and_then(|id| svg_find_by_id(doc, id))
            .filter(|&n| doc.tag_name(n) == Some("filter"))?;
        // shortcut: an `feImage` element reference paints nothing on a box.
        layers.push(
            match crate::svg_filter::resolve(doc, n, &target, images, &mut |_| Vec::new()) {
                Some(mut sf) => {
                    sf.tainted = link;
                    PaintCmd::PushSvgFilter {
                        filter: Box::new(sf),
                    }
                }
                // An empty filter region: the box renders nothing.
                None => PaintCmd::PushLayer {
                    opacity: 1.0,
                    filter: vec![FilterFn::Opacity(0.0)],
                    blend: BlendMode::Normal,
                    mask: None,
                },
            },
        );
    }
    Some(layers)
}

/// E100-M2: the page bounds of `b`'s border box and its descendants', each
/// through the transforms below `b` (`at`; `b`'s own is applied outside).
// shortcut: overflow clips are not applied to the descendants; intersect
// with the clip box if filtered scrollers get oversized regions.
fn box_ink_bounds(b: &LayoutBox, styled: &StyledTree, at: Place) -> Rect {
    let bb = b.dimensions().border_box();
    let mut r = at.map().map_or(bb, |m| m.seen(bb));
    let at = at.inside(b, styled);
    for c in b.children() {
        let to = layer_transform(c, styled).map_or(at, |m| at.moved(m));
        let cr = box_ink_bounds(c, styled, to);
        if cr.width <= 0.0 || cr.height <= 0.0 {
            continue;
        }
        let (x0, y0) = (r.x.min(cr.x), r.y.min(cr.y));
        let (x1, y1) = (
            (r.x + r.width).max(cr.x + cr.width),
            (r.y + r.height).max(cr.y + cr.height),
        );
        r = Rect {
            x: x0,
            y: y0,
            width: x1 - x0,
            height: y1 - y0,
        };
    }
    r
}

/// The backdrop-filter region for a box (E21-M3): `Some((border_box, filter))`
/// when `backdrop-filter` is non-empty, else `None` (no backdrop snapshot).
fn backdrop_of(b: &LayoutBox, styled: &StyledTree) -> Option<(Rect, Vec<FilterFn>)> {
    let s = b.own_style(styled)?;
    if s.backdrop_filter.is_empty() || hidden(b, styled) || s.opacity <= 0.0 {
        None
    } else {
        // E108-M6: the box's opacity fades what it filters, too.
        let fade = (s.opacity < 1.0).then_some(FilterFn::Opacity(s.opacity));
        Some((b.dimensions().border_box(), s.backdrop_filter.iter().cloned().chain(fade).collect()))
    }
}

/// The clip region (padding box + inset corner radii) for a box with
/// `overflow: hidden|clip`, else `None` for `visible` (the fast path, E13-M4).
pub(crate) fn clip_of(b: &LayoutBox, styled: &StyledTree) -> Option<(Rect, Radii)> {
    let s = b.style(styled)?;
    // (An `<svg>` clips what it paints itself.)
    let overflow = b.overflow(styled);
    if overflow.visible() || b.kind() == BoxKind::Svg {
        return None;
    }
    let d = b.dimensions();
    let mut rect = b.clip_edge(styled); // E142-M1
    let plain = rect == d.padding_box();
    // Containment seldom cuts anything: spare the layer, and its rounding.
    if s.overflow.visible() && b.children().iter().all(|c| shown_within(c, rect, styled)) {
        return None;
    }
    // E108-M7: the legend of a fieldset is on its border.
    if b.legend.is_some() {
        rect.y -= d.border.top;
        rect.height += d.border.top;
    }
    // E108-M8: `clip` one way leaves what reaches out the other way, around no corner.
    const FAR: f32 = 100_000.0;
    if overflow.x == Overflow::Visible {
        rect = Rect { x: rect.x - FAR, width: rect.width + 2.0 * FAR, ..rect };
    } else if overflow.y == Overflow::Visible {
        rect = Rect { y: rect.y - FAR, height: rect.height + 2.0 * FAR, ..rect };
    } else {
        let bb = d.border_box();
        let radius = used_radius(s, bb);
        if plain {
            return Some((rect, inset_radius(radius, &d.border)));
        }
        // E142-M1: the corners of the border box as far in or out as the edge;
        // a sharp one stays sharp.
        let by = EdgeSizes {
            top: rect.y - bb.y,
            left: rect.x - bb.x,
            right: bb.x + bb.width - rect.x - rect.width,
            bottom: bb.y + bb.height - rect.y - rect.height,
        };
        let grown = inset_radius(radius, &by);
        let round = |i: usize| radius.x[i] > 0.0 && radius.y[i] > 0.0;
        let sharp = |v: [f32; 4]| std::array::from_fn(|i| if round(i) { v[i] } else { 0.0 });
        return Some((rect, Radii { x: sharp(grown.x), y: sharp(grown.y) }));
    }
    Some((rect, Radii::default()))
}

/// E142-M1: whether all that `b` and what is in it paint is surely in `r`.
fn shown_within(b: &LayoutBox, r: Rect, styled: &StyledTree) -> bool {
    let bb = b.dimensions().border_box();
    let inside = bb.x >= r.x
        && bb.y >= r.y
        && bb.x + bb.width <= r.x + r.width
        && bb.y + bb.height <= r.y + r.height;
    let plain = b.style(styled).is_none_or(|s| {
        s.box_shadow.is_empty() && s.text_shadow.is_empty() && s.outline.style.is_none()
    });
    inside
        && plain
        && !needs_layer(b, styled)
        && layer_transform(b, styled).is_none()
        && b.children().iter().all(|c| shown_within(c, r, styled))
}

// E37-M1: overlay vertical scrollbar geometry.
const SCROLLBAR_WIDTH: f32 = 12.0;
// E37-M3: `scrollbar-width: thin` paints a narrower bar.
const SCROLLBAR_WIDTH_THIN: f32 = 6.0;
const SCROLLBAR_TRACK_COLOR: Rgba = Rgba {
    r: 0xf0,
    g: 0xf0,
    b: 0xf0,
    a: 0xff,
};
const SCROLLBAR_THUMB_COLOR: Rgba = Rgba {
    r: 0xc0,
    g: 0xc0,
    b: 0xc0,
    a: 0xff,
};
const SCROLLBAR_THUMB_RADIUS: f32 = 6.0;

/// A scroll container's padding box and how wide and high what is in it is
/// (E37-M1), at least that box.
pub(crate) fn scroll_geometry(b: &LayoutBox, styled: &StyledTree) -> Option<(Rect, f32, f32)> {
    let pad = b.dimensions().padding_box();
    if !b.overflow(styled).scrolls() || pad.height <= 0.0 {
        return None;
    }
    let (scroll_width, scroll_height) = b.scroll_extent(styled);
    Some((pad, scroll_width, scroll_height))
}

/// E37-M2: how far a scroll box is scrolled: the stored offset, which can be more
/// than its content allows, clamped. `None`: not at all.
pub(crate) fn scroll_offset_of(b: &LayoutBox, styled: &StyledTree, doc: &Document) -> Option<(f32, f32)> {
    let (sx, sy) = doc.scroll_offset(b.style.node());
    if (sx, sy) == (0.0, 0.0) && snap_axes(b, styled).is_none() {
        return None;
    }
    let (pad, scroll_width, scroll_height) = scroll_geometry(b, styled)?;
    let max_x = (scroll_width - pad.width).max(0.0);
    let max_y = (scroll_height - pad.height).max(0.0);
    let mut x = sx.clamp(0.0, max_x);
    let mut y = sy.clamp(0.0, max_y);
    // E60-M3: if the box is a snap container (`scroll-snap-type` with a non-empty
    // axis), snap the clamped offset to the nearest snap-aligned child along each
    // requested axis. Re-clamp after snapping. Non-snap boxes skip this entirely
    // (byte-identical to E37-M2).
    if let Some((snap_x, snap_y)) = snap_axes(b, styled) {
        if snap_x {
            if let Some(t) = nearest_snap_offset(b, styled, pad, x, false) {
                x = t.clamp(0.0, max_x);
            }
        }
        if snap_y {
            if let Some(t) = nearest_snap_offset(b, styled, pad, y, true) {
                y = t.clamp(0.0, max_y);
            }
        }
    }
    if x == 0.0 && y == 0.0 {
        return None;
    }
    Some((x, y))
}

/// E60-M3: the requested snap axes `(x, y)` from `scroll-snap-type` on the
/// CONTAINER. `None` when the box has no `scroll-snap-type` (or it is `none` /
/// empty) — the common case, which skips all snap geometry. The stored string is
/// the raw value (e.g. `"y mandatory"`, `"both proximity"`, `"x"`); we only need
/// the axis keyword (first token). `mandatory` and `proximity` both snap in the
/// MVP.
fn snap_axes(b: &LayoutBox, styled: &StyledTree) -> Option<(bool, bool)> {
    let s = b.style(styled)?;
    let snap = s.scroll_snap.as_ref()?;
    let ty = snap.snap_type.as_deref()?;
    let axis = ty.split_whitespace().next()?;
    match axis {
        "x" => Some((true, false)),
        "y" => Some((false, true)),
        "both" => Some((true, true)),
        _ => None, // `none` / unknown → no snapping.
    }
}

/// E60-M3: among the container's in-flow children that carry `scroll-snap-align`
/// (start/center/end), the snap offset NEAREST to `current` along one axis
/// (`vertical` true → y, false → x). `None` when there are no snap targets (the
/// offset is left at its clamped E37-M2 value).
///
/// For each axis the candidate offset aligns the child's snap-area edge to the
/// snapport edge, where the snapport is the padding box inset by `scroll-padding`
/// and the child's snap area is its border box outset by `scroll-margin`:
///   - start:  child.start - snapport_pad_start
///   - end:    child.end + snap_margin_end - (snapport_extent - snapport_pad_end)
///   - center: child_center - snapport_center
///
/// (all in the scroll container's content coordinate space, i.e. an offset from
/// the unscrolled position).
fn nearest_snap_offset(
    b: &LayoutBox,
    styled: &StyledTree,
    pad: Rect,
    current: f32,
    vertical: bool,
) -> Option<f32> {
    // snapport = padding box inset by the container's `scroll-padding` (% against
    // the snapport extent on that axis).
    let sp = b.style(styled).map(|s| s.scroll_padding()).unwrap_or([LengthPct::Px(0.0); 4]);
    let (pad_start, pad_end, port_extent, port_origin) = if vertical {
        (
            sp[0].resolve(pad.height),
            sp[2].resolve(pad.height),
            pad.height,
            pad.y,
        )
    } else {
        (
            sp[3].resolve(pad.width),
            sp[1].resolve(pad.width),
            pad.width,
            pad.x,
        )
    };
    let mut best: Option<f32> = None;
    for child in b.children() {
        let cs = match child.style(styled) {
            Some(s) => s,
            None => continue,
        };
        let align = match cs.scroll_snap.as_ref().and_then(|s| s.snap_align.as_deref()) {
            Some(a) => a,
            None => continue,
        };
        // `scroll-snap-align` may be two values (block / inline); the relevant
        // one for this axis is the last token for inline (x) and first for block
        // (y). MVP: take the matching token, default to the single value.
        let align = snap_align_for_axis(align, vertical);
        if align == "none" || align.is_empty() {
            continue;
        }
        let cb = child.dimensions().border_box();
        let (c_start, c_extent) = if vertical {
            (cb.y - port_origin, cb.height)
        } else {
            (cb.x - port_origin, cb.width)
        };
        // child snap area = border box outset by the child's scroll-margin.
        let (m_start, m_end) = if vertical {
            (cs.scroll_margin()[0], cs.scroll_margin()[2])
        } else {
            (cs.scroll_margin()[3], cs.scroll_margin()[1])
        };
        let area_start = c_start - m_start;
        let area_end = c_start + c_extent + m_end;
        let offset = match align {
            "start" => area_start - pad_start,
            "end" => area_end - (port_extent - pad_end),
            "center" => {
                let area_center = (area_start + area_end) / 2.0;
                let port_center = (pad_start + (port_extent - pad_end)) / 2.0;
                area_center - port_center
            }
            _ => continue,
        };
        match best {
            Some(prev) if (prev - current).abs() <= (offset - current).abs() => {}
            _ => best = Some(offset),
        }
    }
    best
}

/// E60-M3: pick the `scroll-snap-align` keyword for one axis. The property is
/// `<align>{1,2}` (block then inline). One value applies to both axes; two values
/// → first = block (vertical), second = inline (horizontal).
fn snap_align_for_axis(align: &str, vertical: bool) -> &str {
    let mut it = align.split_whitespace();
    let first = it.next().unwrap_or("");
    match it.next() {
        Some(second) => {
            if vertical {
                first
            } else {
                second
            }
        }
        None => first,
    }
}

/// E37-M1/M2: the OVERLAY vertical-scrollbar paint commands (track + thumb) for a
/// scroll box. `None` for non-scroll boxes (the fast path, byte-identical to no
/// scrollbar). Painted ON TOP of the box's content (not clipped), so the caller
/// emits them after `PopClip`.
///
/// The scrollbar is an overlay at the right edge of the padding box; it does NOT
/// reserve a gutter, so layout is unchanged. The thumb height is
/// `clientHeight / scrollHeight * trackHeight`; its top reflects the applied
/// `scrollTop` (E37-M2): `applied_y / scrollHeight * trackHeight`.
fn scrollbar_of(b: &LayoutBox, styled: &StyledTree, doc: &Document) -> Option<Vec<PaintCmd>> {
    if hidden(b, styled) {
        return None;
    }
    let (pad, _scroll_width, scroll_height) = scroll_geometry(b, styled)?;
    // E108-M8: `auto` has one just when there is more to see (half a pixel of noise).
    // shortcut: none is drawn at the bottom.
    match b.overflow(styled).y {
        Overflow::Scroll => {}
        Overflow::Auto if scroll_height > pad.height + 0.5 => {}
        _ => return None,
    }
    // E37-M3: `scrollbar-width`/`scrollbar-color` style the overlay scrollbar.
    let (sb_width_kind, sb_color) = b
        .style(styled)
        .map_or((ScrollbarWidth::Auto, None), |s| {
            (s.scrollbar_width, s.scrollbar_color)
        });
    let width = match sb_width_kind {
        ScrollbarWidth::None => return None, // hidden: no paint.
        ScrollbarWidth::Thin => SCROLLBAR_WIDTH_THIN,
        ScrollbarWidth::Auto => SCROLLBAR_WIDTH,
    };
    let (thumb_color, track_color) =
        sb_color.unwrap_or((SCROLLBAR_THUMB_COLOR, SCROLLBAR_TRACK_COLOR));
    let client_height = pad.height;
    let track = Rect {
        x: pad.x + pad.width - width,
        y: pad.y,
        width,
        height: client_height,
    };
    // thumb height proportional to the visible fraction; clamped to [min, track].
    let ratio = (client_height / scroll_height).min(1.0);
    let thumb_height = (track.height * ratio).max(width).min(track.height);
    // E37-M2: thumb top reflects the applied (clamped) scrollTop.
    let applied_y = scroll_offset_of(b, styled, doc).map_or(0.0, |(_, y)| y);
    // E107-M2: clamp the offset, not `y + h - thumb`: that rounds below `y`
    // when the thumb fills the track (min > max panic).
    let thumb_top = track.y
        + ((applied_y / scroll_height) * track.height).clamp(0.0, track.height - thumb_height);
    let thumb = Rect {
        x: track.x + 1.0,
        y: thumb_top,
        width: width - 2.0,
        height: thumb_height,
    };
    Some(vec![
        PaintCmd::FillRect {
            rect: track,
            color: track_color,
            radius: [0.0; 4].into(),
            blend: BlendMode::Normal,
        },
        PaintCmd::FillRect {
            rect: thumb,
            color: thumb_color,
            radius: [SCROLLBAR_THUMB_RADIUS; 4].into(),
            blend: BlendMode::Normal,
        },
    ])
}

/// The box's `clip-path` shape + border box, if set (E32-M1).
fn clip_path_of(b: &LayoutBox, styled: &StyledTree) -> Option<(ClipShape, Rect)> {
    let s = b.own_style(styled)?;
    if s.clip_path.is_none() && s.clip_geometry_box.is_none() {
        return None;
    }
    // E70-M2: resolve the shape against the geometry-box reference rect
    // (default `border-box`).
    let d = b.dimensions();
    let rect = match s.clip_geometry_box.unwrap_or(ClipGeometryBox::BorderBox) {
        ClipGeometryBox::BorderBox => d.border_box(),
        ClipGeometryBox::PaddingBox => d.padding_box(),
        ClipGeometryBox::ContentBox => d.content_box(),
        ClipGeometryBox::MarginBox => {
            // E138-M3: a length as it is set, though a block that is not as wide as
            // what it is in has more, and an inline box none above and below.
            let set = |l: &Length, used: f32| if let Length::Px(v) = l { *v } else { used };
            d.border_box().expanded_by(&EdgeSizes {
                top: set(&s.margin_top, d.margin.top),
                right: set(&s.margin_right, d.margin.right),
                bottom: set(&s.margin_bottom, d.margin.bottom),
                left: set(&s.margin_left, d.margin.left),
            })
        }
    };
    let shape = match &s.clip_path {
        Some(shape) => shape.clone(),
        // Box-only `clip-path: <geometry-box>` → clip exactly to that rect via
        // an `inset(0)` (which against `rect` yields `rect` itself), with the
        // corners of the box (E108-M9).
        None => ClipShape::Inset {
            top: LengthPct::Px(0.0),
            right: LengthPct::Px(0.0),
            bottom: LengthPct::Px(0.0),
            left: LengthPct::Px(0.0),
            round: {
                let (bb, r) = (d.border_box(), used_radius(s, d.border_box()));
                let side = |b: f32, p: f32, m: f32| match s.clip_geometry_box {
                    Some(ClipGeometryBox::PaddingBox) => b,
                    Some(ClipGeometryBox::ContentBox) => b + p,
                    Some(ClipGeometryBox::MarginBox) => -m,
                    _ => 0.0,
                };
                let edges = EdgeSizes {
                    top: side(d.border.top, d.padding.top, d.margin.top),
                    right: side(d.border.right, d.padding.right, d.margin.right),
                    bottom: side(d.border.bottom, d.padding.bottom, d.margin.bottom),
                    left: side(d.border.left, d.padding.left, d.margin.left),
                };
                let square = r.is_zero() || bb.width <= 0.0;
                let Radii { x, y } = inset_radius(r, &edges);
                (!square).then(|| Box::new(starfish_style::Corners { px: x, pct: [0.0; 4], v: Some(Box::new([y, [0.0; 4]])) }))
            },
        },
    };
    Some((shape, rect))
}

/// E108-M9: what `clip` leaves of the positioned box `b`.
// shortcut: such a box is a stacking context; give it a clip of its own in
// `order.rs` if the `z-index` of what is in one matters.
pub(crate) fn clip_rect_of(b: &LayoutBox, styled: &StyledTree) -> Option<Rect> {
    let s = b.own_style(styled)?;
    let [top, right, bottom, left] = *s.clip.as_deref()?;
    if !matches!(s.position, Position::Absolute | Position::Fixed) {
        return None;
    }
    let bb = b.dimensions().border_box();
    let (x, y) = (left.unwrap_or(0.0), top.unwrap_or(0.0));
    let width = (right.unwrap_or(bb.width) - x).max(0.0);
    let height = (bottom.unwrap_or(bb.height) - y).max(0.0);
    Some(Rect { x: bb.x + x, y: bb.y + y, width, height })
}

/// The composed transform matrix for a box with a non-empty `transform`, else
/// `None`. Computed against the box's border-box + origin (E5-M3 §2).
pub(crate) fn layer_transform(b: &LayoutBox, styled: &StyledTree) -> Option<Map> {
    // An inline box is not transformable (CSS Transforms 1 §2).
    if matches!(b.kind(), BoxKind::LineBox | BoxKind::InlineBox | BoxKind::TextRun | BoxKind::Marker) {
        return None;
    }
    let s = b.own_style(styled)?;
    // E45-M1: an individual translate/rotate/scale also triggers a layer.
    // E69-M1: a motion `offset` (offset-path) also triggers a layer.
    if s.transform.is_empty() && s.individual_transform.is_none() && s.offset.is_none() {
        return None;
    }
    Some(compose_transform(s, &b.dimensions().border_box()))
}

/// E108-M4: open `b`'s transform `m`; returns how many to close. A box is
/// drawn on whole pixels, so anything but a translation turns and scales the
/// box as drawn: one between two pixels would come out blurred.
fn push_transform(b: &LayoutBox, m: Map, out: &mut Vec<PaintCmd>) -> usize {
    let push = PaintCmd::through;
    let at = b.dimensions().border_box();
    let (x, y) = (at.x.round() - at.x, at.y.round() - at.y);
    let moves = matches!(m, Map::Flat([1.0, 0.0, 0.0, 1.0, ..]));
    if moves || (x, y) == (0.0, 0.0) {
        out.push(push(m));
        return 1;
    }
    let by = |x, y| Map::Flat([1.0, 0.0, 0.0, 1.0, x, y]);
    out.push(push(by(x, y).then(&m).then(&by(-x, -y))));
    out.push(push(by(x, y)));
    2
}

/// E83-M3: `visibility: hidden | collapse` — the box paints nothing of its own
/// and is not hit-tested, but keeps its layout space and its transform / clip /
/// layer brackets, so a `visible` descendant paints where it always would.
pub(crate) fn hidden(b: &LayoutBox, styled: &StyledTree) -> bool {
    // E116-M3: or past a `text-overflow` ellipsis.
    b.ellipsis_hidden
        || b.style(styled)
            .is_some_and(|s| s.visibility != Visibility::Visible)
}

/// The transform of a box with the border box `bb`.
fn compose_transform(style: &ComputedStyle, bb: &Rect) -> Map {
    let m = starfish_layout::transform_matrix(style, bb);
    // E69-M1/M2: a motion `offset` moves the WHOLE transformed box onto the path
    // point and (M2) rotates it about its center by the path tangent + offset-rotate.
    // It applies outside (after) the element's own transform → pre_concat the
    // composed matrix onto the motion transform.
    if let Some(o) = &style.offset {
        if let Some((tgt_x, tgt_y, tangent)) = offset_path_place(o, bb) {
            // Final orientation: Auto(extra) = tangent + extra; Fixed(a) = a.
            let angle = match o.rotate {
                OffsetRotate::Auto(extra) => tangent + extra,
                OffsetRotate::Fixed(a) => a,
            };
            // E69-M3: the ANCHOR point of the box rides the path and is the
            // rotation pivot. `auto` = box center (M1/M2 behavior); a `<position>`
            // resolves against the box size, relative to the box top-left.
            let (ax, ay) = match o.anchor {
                OffsetAnchor::Auto => (bb.x + bb.width / 2.0, bb.y + bb.height / 2.0),
                OffsetAnchor::Position(x, y) => {
                    (bb.x + x.resolve(bb.width), bb.y + y.resolve(bb.height))
                }
            };
            // Rotate the box about its anchor, then move that anchor onto the path
            // point: translate(target) · rotate(angle) · translate(-anchor).
            // tiny-skia `from_rotate` takes DEGREES (and matches
            // `TransformFn::Rotate`'s sign — same cos/sin row layout).
            let motion = Transform::from_translate(tgt_x, tgt_y)
                .pre_concat(Transform::from_rotate(angle.to_degrees()))
                .pre_concat(Transform::from_translate(-ax, -ay));
            let Transform { sx, ky, kx, sy, tx, ty } = motion;
            return Map::Flat([sx, ky, kx, sy, tx, ty]).then(&m);
        }
    }
    m
}

/// E69-M1/M2/M3: the ABSOLUTE device point where the box's anchor rides
/// `offset-path` at `offset-distance`, plus (M2) the path TANGENT angle (rad) at
/// that point. Returns `None` for `offset-path: none`.
///
/// The path's origin is the box top-left (MVP: `offset-position` = top-left), so
/// a point `(px, py)` in path space maps to `(bb.x + px, bb.y + py)`. For
/// `ray(<angle>)` (E69-M3) the ray emanates from the box center in the CSS
/// gradient-angle direction `(sinθ, -cosθ)` (0deg = up, 90deg = right, clockwise,
/// matching the linear-gradient convention); the tangent is the ray direction.
/// For a basic shape (E69-M3) the shape perimeter is sampled as a closed
/// polyline. The translate / pivot using this point is computed by the caller.
fn offset_path_place(o: &OffsetPath, bb: &Rect) -> Option<(f32, f32, f32)> {
    match &o.path {
        OffsetPathValue::None => None,
        // ray(): point = center + d·(sinθ, -cosθ); tangent = ray direction.
        OffsetPathValue::Ray { angle } => {
            // `%` on a ray is treated as 0 (MVP — see computed.rs note).
            let d = o.distance.parts().0;
            let (dx, dy) = (angle.sin(), -angle.cos());
            let cx = bb.x + bb.width / 2.0;
            let cy = bb.y + bb.height / 2.0;
            Some((cx + d * dx, cy + d * dy, dy.atan2(dx)))
        }
        OffsetPathValue::Path(data) => {
            let pts = flatten_path(data);
            sample_polyline(&pts, o.distance, bb.x, bb.y)
        }
        OffsetPathValue::Shape(shape) => {
            let pts = shape_perimeter(shape, bb);
            sample_polyline(&pts, o.distance, bb.x, bb.y)
        }
    }
}

/// E69-M3: arc-length sample a polyline `pts` (in path-local space) at
/// `distance`, returning the ABSOLUTE point `(ox+px, oy+py)` plus the tangent
/// angle (rad). `(ox, oy)` is the path origin (the box top-left). Shared by
/// `path()` and basic-shape `offset-path`s. Empty polyline → `None`.
fn sample_polyline(
    pts: &[(f32, f32)],
    distance: LengthPct,
    ox: f32,
    oy: f32,
) -> Option<(f32, f32, f32)> {
    if pts.is_empty() {
        return None;
    }
    let mut seg_len = Vec::with_capacity(pts.len().saturating_sub(1));
    let mut total = 0.0f32;
    for w in pts.windows(2) {
        let l = (w[1].0 - w[0].0).hypot(w[1].1 - w[0].1);
        seg_len.push(l);
        total += l;
    }
    let dist = distance.resolve(total).clamp(0.0, total);

    let (px, py, tangent) = if total == 0.0 {
        (pts[0].0, pts[0].1, 0.0)
    } else {
        let mut acc = 0.0f32;
        let last = seg_len.len().saturating_sub(1);
        let mut pt = pts[pts.len() - 1];
        let mut seg = last;
        for (i, &l) in seg_len.iter().enumerate() {
            if acc + l >= dist {
                let t = if l > 0.0 { (dist - acc) / l } else { 0.0 };
                let a = pts[i];
                let bp = pts[i + 1];
                pt = (a.0 + (bp.0 - a.0) * t, a.1 + (bp.1 - a.1) * t);
                seg = i;
                break;
            }
            acc += l;
        }
        let a = pts[seg];
        let bp = pts[seg + 1];
        let tan = (bp.1 - a.1).atan2(bp.0 - a.0);
        (pt.0, pt.1, tan)
    };
    Some((ox + px, oy + py, tangent))
}

/// E69-M3: sample a basic-shape perimeter as a CLOSED polyline in path-local
/// space (relative to the box top-left). Resolves the shape against the box's
/// border box `bb`, mirroring `raster::clip_shape_path`'s geometry. Curves
/// (circle/ellipse) are sampled into fixed-count segments.
fn shape_perimeter(shape: &ClipShape, bb: &Rect) -> Vec<(f32, f32)> {
    const N: usize = 96; // samples around a full ellipse/circle
    let (w, h) = (bb.width, bb.height);
    match shape {
        ClipShape::Circle { r, cx, cy } => {
            let (clx, cly) = (cx.resolve(w), cy.resolve(h));
            let rad = r.circle((w, h), (clx, cly));
            (0..=N)
                .map(|i| {
                    let a = i as f32 / N as f32 * std::f32::consts::TAU;
                    (clx + rad * a.cos(), cly + rad * a.sin())
                })
                .collect()
        }
        ClipShape::Ellipse { rx, ry, cx, cy } => {
            let (clx, cly) = (cx.resolve(w), cy.resolve(h));
            let rrx = rx.axis(w, clx);
            let rry = ry.axis(h, cly);
            (0..=N)
                .map(|i| {
                    let a = i as f32 / N as f32 * std::f32::consts::TAU;
                    (clx + rrx * a.cos(), cly + rry * a.sin())
                })
                .collect()
        }
        ClipShape::Inset {
            top,
            right,
            bottom,
            left,
            ..
        } => {
            let t = top.resolve(h);
            let r = right.resolve(w);
            let b = bottom.resolve(h);
            let l = left.resolve(w);
            let (x0, y0) = (l, t);
            let (x1, y1) = ((w - r).max(l), (h - b).max(t));
            vec![(x0, y0), (x1, y0), (x1, y1), (x0, y1), (x0, y0)]
        }
        ClipShape::Polygon(pts) => {
            let mut v: Vec<(f32, f32)> = pts
                .iter()
                .map(|(px, py)| (px.resolve(w), py.resolve(h)))
                .collect();
            if let Some(&first) = v.first() {
                v.push(first); // close the loop
            }
            v
        }
        // E70-M1: path() — flatten the SVG path data (already path-local).
        ClipShape::Path(data) => flatten_path(data),
        ClipShape::EvenOdd(shape) => shape_perimeter(shape, bb),
        ClipShape::Url(_) | ClipShape::Mix(_) => Vec::new(),
        ClipShape::Shape(cmds) => flatten_path(&shape_path_data(cmds, (bb.width, bb.height))),
    }
}

/// E138-M4: `shape()` as path data in a box of the size `(w, h)`.
pub(crate) fn shape_path_data(cmds: &[ShapeCmd], (w, h): (f32, f32)) -> String {
    use std::fmt::Write;
    let point = |p: &(LengthPct, LengthPct)| (p.0.resolve(w), p.1.resolve(h));
    let (mut cur, mut start, mut out) = ((0.0, 0.0), (0.0, 0.0), String::new());
    for c in cmds {
        let (x, y) = point(&c.end);
        let end = match c.kind {
            _ if c.by => (cur.0 + x, cur.1 + y),
            ShapeKind::HLine => (x, cur.1),
            ShapeKind::VLine => (cur.0, y),
            _ => (x, y),
        };
        let mut controls = |letter: &str, list: &[ShapeControl]| {
            out.push_str(letter);
            for p in list {
                let from = match p.from {
                    ShapeFrom::Start => cur,
                    ShapeFrom::End => end,
                    ShapeFrom::Origin => (0.0, 0.0),
                };
                let (x, y) = point(&p.at);
                let _ = write!(out, "{} {} ", from.0 + x, from.1 + y);
            }
        };
        match &c.kind {
            ShapeKind::Move => {
                start = end;
                controls("M", &[]);
            }
            ShapeKind::Line | ShapeKind::HLine | ShapeKind::VLine => controls("L", &[]),
            ShapeKind::Curve(list) => controls(if list.len() == 1 { "Q" } else { "C" }, list),
            ShapeKind::Smooth(list) => controls(if list.is_empty() { "T" } else { "S" }, list),
            ShapeKind::Arc { radii: (rx, ry), rotate, large, cw } => {
                // One percentage is of the box's diagonal, by the square root of 2.
                let both = w.hypot(h) / std::f32::consts::SQRT_2;
                let (rx, ry) = match ry {
                    Some(ry) => (rx.resolve(w), ry.resolve(h)),
                    None => (rx.resolve(both), rx.resolve(both)),
                };
                let _ = write!(out, "A{rx} {ry} {rotate} {} {} ", *large as u8, *cw as u8);
            }
            ShapeKind::Close => {
                out.push('Z');
                cur = start;
                continue;
            }
        }
        let _ = write!(out, "{} {} ", end.0, end.1);
        cur = end;
    }
    out
}

/// E69-M1: flatten SVG path ops into a polyline (path order). Curves are
/// sampled into fixed-count segments; multiple subpaths concatenate (MVP).
fn flatten_path(data: &str) -> Vec<(f32, f32)> {
    flatten_ops(&crate::svg_path::parse_path_data(data))
}

fn flatten_ops(ops: &[crate::svg_path::PathOp]) -> Vec<(f32, f32)> {
    const N: usize = 24; // samples per curve
    let mut pts: Vec<(f32, f32)> = Vec::new();
    let mut cur = (0.0f32, 0.0f32);
    let mut sub_start = (0.0f32, 0.0f32);
    for op in ops {
        match *op {
            crate::svg_path::PathOp::MoveTo(x, y) => {
                cur = (x, y);
                sub_start = cur;
                pts.push(cur);
            }
            crate::svg_path::PathOp::LineTo(x, y) => {
                cur = (x, y);
                pts.push(cur);
            }
            crate::svg_path::PathOp::QuadTo(cx, cy, x, y) => {
                let (x0, y0) = cur;
                for i in 1..=N {
                    let t = i as f32 / N as f32;
                    let mt = 1.0 - t;
                    let bx = mt * mt * x0 + 2.0 * mt * t * cx + t * t * x;
                    let by = mt * mt * y0 + 2.0 * mt * t * cy + t * t * y;
                    pts.push((bx, by));
                }
                cur = (x, y);
            }
            crate::svg_path::PathOp::CubicTo(c1x, c1y, c2x, c2y, x, y) => {
                let (x0, y0) = cur;
                for i in 1..=N {
                    let t = i as f32 / N as f32;
                    let mt = 1.0 - t;
                    let bx = mt * mt * mt * x0
                        + 3.0 * mt * mt * t * c1x
                        + 3.0 * mt * t * t * c2x
                        + t * t * t * x;
                    let by = mt * mt * mt * y0
                        + 3.0 * mt * mt * t * c1y
                        + 3.0 * mt * t * t * c2y
                        + t * t * t * y;
                    pts.push((bx, by));
                }
                cur = (x, y);
            }
            crate::svg_path::PathOp::Close => {
                cur = sub_start;
                pts.push(cur);
            }
        }
    }
    pts
}

/// Emit this box's own paint commands (bg/border, or text for text/marker runs).
fn emit_self(
    b: &LayoutBox,
    styled: &StyledTree,
    fonts: &FontDb,
    images: &ImageStore,
    doc: &Document,
    out: &mut Vec<PaintCmd>,
) {
    if hidden(b, styled) {
        return;
    }
    // E92-M3: a replaced element's own box paints its shadow / background /
    // border like any element box; its content (in the content box) is clipped
    // to the content-edge corner radii. Form controls draw their own chrome.
    let replaced = matches!(
        b.kind(),
        BoxKind::Image | BoxKind::Svg | BoxKind::Media | BoxKind::Canvas | BoxKind::Embed
    );
    let mut clipped = false;
    if let Some(s) = b
        .style(styled)
        .filter(|s| replaced && own_replaced_box(b, s))
    {
        emit_box(b, styled, fonts, images, true, out);
        let d = b.dimensions();
        let radius = used_radius(s, d.border_box());
        if !radius_is_zero(radius) {
            let edge = starfish_layout::EdgeSizes {
                top: d.border.top + d.padding.top,
                right: d.border.right + d.padding.right,
                bottom: d.border.bottom + d.padding.bottom,
                left: d.border.left + d.padding.left,
            };
            out.push(PaintCmd::PushClip {
                rect: d.content_box(),
                radius: inset_radius(radius, &edge),
            });
            clipped = true;
        }
    }
    match b.kind() {
        BoxKind::TextRun | BoxKind::Marker => emit_text(b, styled, fonts, out),
        BoxKind::Image => emit_image(b, styled, fonts, images, doc, out),
        BoxKind::Svg => emit_svg(b, styled, fonts, images, doc, out),
        BoxKind::Media => emit_media(b, styled, images, doc, out),
        // E104-M5: without `canvas` the box keeps its background and border.
        BoxKind::Canvas if cfg!(feature = "canvas") => emit_canvas(b, doc, out),
        BoxKind::Canvas => {}
        BoxKind::Embed => emit_embed(b, styled, fonts, images, doc, out), // E61-M2
        BoxKind::FormControl => emit_form_control(b, styled, fonts, images, doc, out),
        // E47-M2: `background-clip: text` brackets the box's background with a
        // glyph-coverage clip built from the element's own descendant text runs.
        _ if bg_clip_is_text(b.style(styled).unwrap_or(&ComputedStyle::initial())) => {
            let glyphs = collect_text_clip_glyphs(b, styled, fonts);
            out.push(PaintCmd::PushTextClip { glyphs });
            emit_box(b, styled, fonts, images, true, out);
            out.push(PaintCmd::PopTextClip);
        }
        _ if gives_canvas(b, styled, doc) => emit_box(b, styled, fonts, images, false, out),
        _ => emit_box(b, styled, fonts, images, true, out),
    }
    if clipped {
        out.push(PaintCmd::PopClip);
    }
}

/// E47-M2: true iff this element's background should be clipped to its text
/// glyphs — the color clip or any layer clip is `BgGeometryBox::Text`.
fn bg_clip_is_text(style: &ComputedStyle) -> bool {
    style.background_color_clip == BgGeometryBox::Text
        || style
            .background_layers
            .iter()
            .any(|l| l.clip == BgGeometryBox::Text)
}

/// E47-M2: gather the glyph parameters of every TextRun descendant of `b` (the
/// element painting a `background-clip: text` background). Mirrors the horizontal
/// path of `emit_text`. Vertical writing modes / markers are skipped (MVP — the
/// coverage just omits them). The collected runs build the glyph clip mask.
fn collect_text_clip_glyphs(
    b: &LayoutBox,
    styled: &StyledTree,
    fonts: &FontDb,
) -> Vec<TextClipGlyph> {
    let mut out = Vec::new();
    collect_text_clip_rec(b, styled, fonts, &mut out);
    out
}

fn collect_text_clip_rec(
    b: &LayoutBox,
    styled: &StyledTree,
    fonts: &FontDb,
    out: &mut Vec<TextClipGlyph>,
) {
    if b.kind() == BoxKind::TextRun {
        if let (Some(style), Some(text)) = (b.style(styled), b.text()) {
            if !text.is_empty() && !style.writing_mode.is_vertical() {
                let c = b.dimensions().content;
                let q = FontQuery {
                    family: &style.font_family,
                    style: style.font_style,
                    weight: style.font_weight,
                    size: style.font_size,
                    letter_spacing: style.letter_spacing,
                    word_spacing: style.word_spacing,
                    features: style.font_features(),
                    kerning: style.font_kerning,
                    variations: style.font_variations(),
                };
                let lm = fonts.line_metrics(&q);
                out.push(TextClipGlyph {
                    origin: (c.x, c.y),
                    text: text.to_string(),
                    font_size: style.font_size,
                    weight: style.font_weight,
                    style: style.font_style,
                    family: style.font_family.clone(),
                    ascent: lm.ascent,
                    letter_spacing: style.letter_spacing,
                    word_spacing: style.word_spacing,
                    features: style.effective_font_features(),
                    kerning: style.font_kerning,
                    variations: style.font_variations().to_vec(),
                });
            }
        }
    }
    for child in b.children() {
        collect_text_clip_rec(child, styled, fonts, out);
    }
}

// --- E14-M2: native form-control colors ---
/// The UA box border / unchecked outline color (#767676).
const FC_BORDER: Rgba = Rgba {
    r: 0x76,
    g: 0x76,
    b: 0x76,
    a: 255,
};
/// The control background (white).
const FC_BG: Rgba = Rgba {
    r: 0xff,
    g: 0xff,
    b: 0xff,
    a: 255,
};
/// E72-M3: the UA push-button background (#e9e9ed), used by the file input's
/// "Choose File" button chrome.
const FC_BTN_BG: Rgba = Rgba {
    r: 0xe9,
    g: 0xe9,
    b: 0xed,
    a: 255,
};
/// E152-M5: the colour of an arrow in a field: that of its text in a dark scheme.
fn mark_color(style: &ComputedStyle) -> Rgba {
    if style.dark { style.color } else { FC_MARK }
}

/// The check mark / radio dot / dropdown-arrow color (#333333).
const FC_MARK: Rgba = Rgba {
    r: 0x33,
    g: 0x33,
    b: 0x33,
    a: 255,
};
/// E72-M1: the listbox selected-row highlight (#1e90ff dodger blue).
const LISTBOX_HILITE: Rgba = Rgba {
    r: 0x1e,
    g: 0x90,
    b: 0xff,
    a: 255,
};
// --- E39-M1: gauge (progress/meter) colors ---
/// The progress/meter track (#e6e6e6).
const GAUGE_TRACK: Rgba = Rgba {
    r: 0xe6,
    g: 0xe6,
    b: 0xe6,
    a: 255,
};
/// The <progress> fill (#2680eb blue).
const PROGRESS_FILL: Rgba = Rgba {
    r: 0x26,
    g: 0x80,
    b: 0xeb,
    a: 255,
};
/// The <meter> fill (#22aa22 green).
const METER_FILL: Rgba = Rgba {
    r: 0x22,
    g: 0xaa,
    b: 0x22,
    a: 255,
};
/// E116-M2: the <meter> fill out of the optimum region (#ddbb33 yellow).
const METER_SUBOPTIMUM_FILL: Rgba = Rgba {
    r: 0xdd,
    g: 0xbb,
    b: 0x33,
    a: 255,
};
/// E116-M2: the <meter> fill in the even-less-good region (#dd4444 red).
const METER_EVEN_LESS_GOOD_FILL: Rgba = Rgba {
    r: 0xdd,
    g: 0x44,
    b: 0x44,
    a: 255,
};

/// Emit a native form control. E14-M1 text controls (input/textarea/button) draw
/// a UA box + clipped text via `emit_text_control`; E14-M2 choice controls draw
/// their own shapes: checkbox/radio at a fixed 13×13, `<select>` as a UA field
/// with the selected option's text + a dropdown arrow.
fn emit_form_control(
    b: &LayoutBox,
    styled: &StyledTree,
    fonts: &FontDb,
    images: &ImageStore,
    doc: &Document,
    out: &mut Vec<PaintCmd>,
) {
    let id = b.style.node();
    let Some(kind) = form_control_kind(doc, id) else {
        emit_box(b, styled, fonts, images, true, out);
        return;
    };
    // E51-M2: `appearance: none` strips the UA control chrome (tick/dot/dropdown
    // triangle/range track+thumb/color swatch). The control then renders as a
    // plain box styled only by author CSS, so paint its own background/border via
    // the normal box path and skip all the chrome below. Text controls
    // (TextInput/TextArea/Button) already paint only their box + text content via
    // `emit_text_control` (no hard-coded chrome beyond the box itself), so they
    // fall through unchanged — their text content still renders.
    let appearance_none = b
        .style(styled)
        .is_some_and(|s| used_appearance_none(s, &kind, doc, id));
    if appearance_none
        && matches!(
            kind,
            FormControl::Checkbox { .. }
                | FormControl::Radio { .. }
                | FormControl::Color
                | FormControl::Range
                | FormControl::File
        )
    {
        emit_box(b, styled, fonts, images, true, out);
        return;
    }
    // E51-M1: `accent-color` (inherited). `None` = `auto` → keep the UA colors.
    // E116-M3: a translucent one is used over the Canvas colour, as browsers do.
    let dark = b.style(styled).is_some_and(|s| s.dark);
    let canvas = starfish_css::dark_system_color("canvas").filter(|_| dark);
    let canvas = canvas.unwrap_or(Rgba { r: 255, g: 255, b: 255, a: 255 });
    let over_canvas = |c: Rgba| {
        let a = c.a as f32 / 255.0;
        let mix = |v: u8, on: u8| (v as f32 * a + on as f32 * (1.0 - a)).round() as u8;
        Rgba {
            r: mix(c.r, canvas.r),
            g: mix(c.g, canvas.g),
            b: mix(c.b, canvas.b),
            a: 255,
        }
    };
    let accent = b
        .style(styled)
        .and_then(|s| s.accent_color)
        .map(over_canvas);
    match kind {
        FormControl::Checkbox { checked } => emit_checkbox(b, checked, accent, out),
        FormControl::Radio { checked } => emit_radio(b, checked, accent, out),
        // E116-M2: without its native look a select keeps its text, a gauge
        // draws its primitive bar.
        FormControl::Select => emit_select(b, styled, fonts, images, doc, !appearance_none, out),
        FormControl::Color => emit_color(b, doc, out),
        FormControl::Range => emit_range(b, doc, accent, out),
        FormControl::Progress { value, max } if appearance_none => {
            let frac = (value >= 0.0).then(|| range_fraction(value, 0.0, max));
            emit_box(b, styled, fonts, images, true, out);
            emit_primitive_gauge(b, frac, PRIMITIVE_PROGRESS, out);
        }
        FormControl::Meter { value, min, max } if appearance_none => {
            let value_bar = match meter_region(doc, id) {
                MeterRegion::Optimum => &METER_OPTIMUM,
                MeterRegion::Suboptimum => &METER_SUBOPTIMUM,
                MeterRegion::EvenLessGood => &METER_EVEN_LESS_GOOD,
            };
            emit_box(b, styled, fonts, images, true, out);
            let frac = Some(range_fraction(value, min, max));
            emit_primitive_gauge(b, frac, (&METER_BAR, value_bar), out);
        }
        FormControl::Progress { value, max } => emit_progress(b, value, max, accent, out),
        FormControl::Meter { value, min, max } => {
            let region = meter_region(doc, id);
            emit_meter(b, value, min, max, accent, region, out)
        }
        FormControl::File => emit_file_input(b, styled, fonts, doc, out),
        _ => emit_text_control(b, styled, fonts, images, doc, kind, out),
    }
}

/// E116-M1: the used `appearance` is `none` when computed so, or when an
/// author background / border disables the widget's native look; a checkbox,
/// radio or range keeps it (Chrome; the WPT references are native), and a
/// drop-down select becomes `menulist-button`, which looks as it does.
fn used_appearance_none(
    style: &ComputedStyle,
    kind: &FormControl,
    doc: &Document,
    id: NodeId,
) -> bool {
    let keeps = match kind {
        FormControl::Checkbox { .. } | FormControl::Radio { .. } | FormControl::Range => true,
        FormControl::Select => select_listbox_rows(doc, id).is_none(),
        _ => false,
    };
    style.appearance_none || (style.appearance_fallback && !keeps)
}

/// Build an `SvgShape` for a single basic geometry with an identity transform
/// (geom already in canvas px) + optional solid fill/stroke (E14-M2).
fn emit_shape(
    geom: SvgGeom,
    fill: Option<Rgba>,
    stroke: Option<Rgba>,
    stroke_width: f32,
    out: &mut Vec<PaintCmd>,
) {
    let bbox = geom_bbox(&geom);
    out.push(PaintCmd::SvgShape {
        geom,
        transform: [1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
        fill: fill.map(SvgPaint::Color),
        fill_rule: SvgFillRule::NonZero,
        stroke: stroke.map(SvgPaint::Color),
        stroke_width,
        stroke_cap: SvgLineCap::Round,
        stroke_join: SvgLineJoin::Round,
        stroke_style: SvgStrokeStyle::default(),
        bbox,
    });
}

/// Emit `<input type=checkbox>` (E14-M2): a white box with a #767676 outline;
/// when checked, a #333333 tick polyline inside it.
fn emit_checkbox(b: &LayoutBox, checked: bool, accent: Option<Rgba>, out: &mut Vec<PaintCmd>) {
    let cb = b.dimensions().content;
    // Box, inset 0.5px so the 1px stroke sits inside the 13×13 content rect.
    emit_shape(
        SvgGeom::Rect {
            x: cb.x + 0.5,
            y: cb.y + 0.5,
            w: cb.width - 1.0,
            h: cb.height - 1.0,
            rx: 0.0,
            ry: 0.0,
        },
        Some(FC_BG),
        Some(FC_BORDER),
        1.0,
        out,
    );
    if checked {
        let pts = [
            (cb.x + 0.20 * cb.width, cb.y + 0.55 * cb.height),
            (cb.x + 0.42 * cb.width, cb.y + 0.78 * cb.height),
            (cb.x + 0.80 * cb.width, cb.y + 0.25 * cb.height),
        ];
        // E51-M1: tint the checked tick with accent-color (`None` keeps #333333).
        emit_shape(
            SvgGeom::Path(crate::svg_path::points_to_ops(&pts, false)),
            None,
            Some(accent.unwrap_or(FC_MARK)),
            2.0,
            out,
        );
    }
}

/// Emit `<input type=radio>` (E14-M2): a white circle with a #767676 outline;
/// when checked, a filled #333333 centre dot.
fn emit_radio(b: &LayoutBox, checked: bool, accent: Option<Rgba>, out: &mut Vec<PaintCmd>) {
    let cb = b.dimensions().content;
    let cx = cb.x + cb.width / 2.0;
    let cy = cb.y + cb.height / 2.0;
    let min = cb.width.min(cb.height);
    let r = min / 2.0 - 0.5;
    emit_shape(
        SvgGeom::Ellipse {
            cx,
            cy,
            rx: r,
            ry: r,
        },
        Some(FC_BG),
        Some(FC_BORDER),
        1.0,
        out,
    );
    if checked {
        // E51-M1: tint the checked dot with accent-color (`None` keeps #333333).
        emit_shape(
            SvgGeom::Ellipse {
                cx,
                cy,
                rx: 0.25 * min,
                ry: 0.25 * min,
            },
            Some(accent.unwrap_or(FC_MARK)),
            None,
            0.0,
            out,
        );
    }
}

/// Emit `<input type=color>` (E14-M3): a UA-bordered field whose interior is a
/// solid swatch filled with the parsed `value` colour (defaulting to black).
fn emit_color(b: &LayoutBox, doc: &Document, out: &mut Vec<PaintCmd>) {
    let cb = b.dimensions().content;
    let id = b.style.node();
    let swatch = doc
        .get_attribute(id, "value")
        .and_then(starfish_css::parse_color)
        .unwrap_or(Rgba {
            r: 0,
            g: 0,
            b: 0,
            a: 255,
        });
    // Outer field: bordered like the other UA controls.
    emit_shape(
        SvgGeom::Rect {
            x: cb.x + 0.5,
            y: cb.y + 0.5,
            w: cb.width - 1.0,
            h: cb.height - 1.0,
            rx: 0.0,
            ry: 0.0,
        },
        Some(FC_BG),
        Some(FC_BORDER),
        1.0,
        out,
    );
    // Inner swatch: the value colour, inset 2px, no stroke.
    emit_shape(
        SvgGeom::Rect {
            x: cb.x + 2.0,
            y: cb.y + 2.0,
            w: (cb.width - 4.0).max(0.0),
            h: (cb.height - 4.0).max(0.0),
            rx: 0.0,
            ry: 0.0,
        },
        Some(swatch),
        None,
        0.0,
        out,
    );
}

/// Emit `<input type=range>` (E14-M3): a thin #767676 track with a white #767676-
/// outlined circular thumb positioned at the value's fraction between min/max.
fn emit_range(b: &LayoutBox, doc: &Document, accent: Option<Rgba>, out: &mut Vec<PaintCmd>) {
    let cb = b.dimensions().content;
    let id = b.style.node();
    let (value, min, max) = range_values(doc, id);
    let frac = range_fraction(value, min, max);
    let cy = cb.y + cb.height / 2.0;
    let r = cb.height / 2.0 - 1.0;
    let tx0 = cb.x + r;
    let tx1 = cb.x + cb.width - r;
    // Track: a thin rectangle spanning the thumb's travel.
    emit_shape(
        SvgGeom::Rect {
            x: tx0,
            y: cy - 1.5,
            w: (tx1 - tx0).max(0.0),
            h: 3.0,
            rx: 0.0,
            ry: 0.0,
        },
        Some(FC_BORDER),
        None,
        0.0,
        out,
    );
    // Thumb: a circle centred at the value fraction along the track.
    // E51-M1: tint the thumb with accent-color (`None` keeps the white #FFFFFF).
    let cx = tx0 + frac * (tx1 - tx0);
    emit_shape(
        SvgGeom::Ellipse {
            cx,
            cy,
            rx: r,
            ry: r,
        },
        Some(accent.unwrap_or(FC_BG)),
        Some(FC_BORDER),
        1.0,
        out,
    );
}

/// E39-M1: emit a gauge bar — a rounded #e6e6e6 track filling the content box,
/// then a `fill` rectangle from the left whose width is `frac` of the track.
/// `frac` is already clamped to 0..1 by the caller.
fn emit_gauge(b: &LayoutBox, frac: f32, fill: Rgba, out: &mut Vec<PaintCmd>) {
    let cb = b.dimensions().content;
    let radius = (cb.height / 2.0).min(4.0);
    // Track: the whole content box.
    out.push(PaintCmd::FillRect {
        rect: cb,
        color: GAUGE_TRACK,
        radius: [radius; 4].into(),
        blend: BlendMode::Normal,
    });
    // Fill: from the left, `frac` of the width.
    let fw = (frac.clamp(0.0, 1.0) * cb.width).max(0.0);
    if fw > 0.0 {
        out.push(PaintCmd::FillRect {
            rect: Rect {
                x: cb.x,
                y: cb.y,
                width: fw,
                height: cb.height,
            },
            color: fill,
            radius: [radius; 4].into(),
            blend: BlendMode::Normal,
        });
    }
}

/// Emit `<progress>` (E39-M1). Determinate: fill = `value/max` (clamped). The
/// indeterminate sentinel (`value < 0`, i.e. no/invalid `value` attribute) draws
/// a moderate 0.5 fill as the MVP indeterminate state (no animation).
fn emit_progress(b: &LayoutBox, value: f32, max: f32, accent: Option<Rgba>, out: &mut Vec<PaintCmd>) {
    let frac = if value < 0.0 || max <= 0.0 {
        // Indeterminate MVP: a half-filled track.
        0.5
    } else {
        (value / max).clamp(0.0, 1.0)
    };
    // E51-M1: tint the fill with accent-color (`None` keeps the #2680eb blue).
    emit_gauge(b, frac, accent.unwrap_or(PROGRESS_FILL), out);
}

/// Emit `<meter>` (E39-M1). Fill = `(value-min)/(max-min)` (clamped); `0` for an
/// empty/reversed span (`max <= min`).
fn emit_meter(
    b: &LayoutBox,
    value: f32,
    min: f32,
    max: f32,
    accent: Option<Rgba>,
    region: MeterRegion,
    out: &mut Vec<PaintCmd>,
) {
    let frac = range_fraction(value, min, max);
    // E51-M1: tint the fill with accent-color (`None` keeps the #22aa22 green).
    // E116-M2: a value out of the optimum region is yellow, or red.
    let fill = match region {
        MeterRegion::Optimum => accent.unwrap_or(METER_FILL),
        MeterRegion::Suboptimum => METER_SUBOPTIMUM_FILL,
        MeterRegion::EvenLessGood => METER_EVEN_LESS_GOOD_FILL,
    };
    emit_gauge(b, frac, fill, out);
}

/// E116-M2: the stops of a top-to-bottom gradient, one hex RGB colour each,
/// at 0, 20, 45, 55 and 100 % (Chrome's meter gradients).
type Shades = [u32; 5];
/// E116-M2: Chrome's `::-webkit-meter-bar` and value gradients (`html.css`).
const METER_BAR: Shades = [0xdddddd, 0xeeeeee, 0xcccccc, 0xcccccc, 0xdddddd];
const METER_OPTIMUM: Shades = [0xaadd77, 0xcceeaa, 0x77aa33, 0x77aa33, 0xaadd77];
const METER_SUBOPTIMUM: Shades = [0xffee77, 0xffffcc, 0xddbb33, 0xddbb33, 0xffee77];
const METER_EVEN_LESS_GOOD: Shades = [0xff7777, 0xffcccc, 0xdd4444, 0xdd4444, 0xff7777];
/// E116-M2: Chrome's `::-webkit-progress-bar` (gray) and `-value` (green).
const PRIMITIVE_PROGRESS: (&Shades, &Shades) = (&[0x808080; 5], &[0x008000; 5]);

/// E116-M2: a gauge with `appearance: none` as Chrome's shadow parts draw it:
/// the bar over the content box, the value from the start (none when
/// indeterminate), each a top-to-bottom gradient.
// shortcut: left to right only, and the parts take no author styles
// (`::-webkit-meter-bar` …); when a page styles them.
fn emit_primitive_gauge(
    b: &LayoutBox,
    frac: Option<f32>,
    (bar, value): (&Shades, &Shades),
    out: &mut Vec<PaintCmd>,
) {
    let cb = b.dimensions().content;
    let paint = |rect: Rect, shades: &Shades, out: &mut Vec<PaintCmd>| {
        let rgb = |c: u32| Rgba {
            r: (c >> 16) as u8,
            g: (c >> 8) as u8,
            b: c as u8,
            a: 255,
        };
        let at = [0.0, 0.2, 0.45, 0.55, 1.0];
        let stops = shades.iter().zip(at).map(|(&c, f)| GradientStop {
            color: rgb(c),
            wide: None,
            pos: Some(GradientStopPos::Frac(f)),
            hint: None,
        });
        out.push(PaintCmd::GradientRect {
            rect,
            gradient: LinearGradient {
                angle_deg: 180.0,
                corner: None,
                stops: stops.collect(),
                repeating: false,
                mix: starfish_css::ColorMix::SRGB,
            },
            radius: [0.0; 4].into(),
            blend: BlendMode::Normal,
        });
    };
    paint(cb, bar, out);
    let width = frac.unwrap_or(0.0) * cb.width;
    if width > 0.0 {
        paint(Rect { width, ..cb }, value, out);
    }
}

/// Emit `<select>` (E14-M2): the UA field box (`emit_box`), the selected option's
/// text (left, vertically centered, clipped to the text slot), then a #333333
/// down-triangle in the arrow slot on the right.
fn emit_select(
    b: &LayoutBox,
    styled: &StyledTree,
    fonts: &FontDb,
    images: &ImageStore,
    doc: &Document,
    arrow: bool, // E116-M2: `false` with `appearance: none`
    out: &mut Vec<PaintCmd>,
) {
    emit_box(b, styled, fonts, images, true, out);

    let initial = ComputedStyle::initial();
    let style = b.style(styled).unwrap_or(&initial);
    let id = b.style.node();
    let cb = b.dimensions().content;

    // E72-M1: `<select size=N>` / `<select multiple>` render as a listbox — a
    // bordered field (already painted by emit_box) with one row per visible
    // option; selected rows get a blue highlight + white text. No arrow.
    if let Some(rows) = select_listbox_rows(doc, id) {
        emit_select_listbox(b, style, fonts, doc, id, cb, rows, out);
        return;
    }

    let arrow_w = match arrow {
        true => style.font_size.min(16.0),
        false => 0.0,
    };
    let text_w = (cb.width - arrow_w).max(0.0);

    let text = selected_option_text(doc, id);
    if !text.is_empty() {
        let q = FontQuery {
            family: &style.font_family,
            style: style.font_style,
            weight: style.font_weight,
            size: style.font_size,
            letter_spacing: style.letter_spacing,
            word_spacing: style.word_spacing,
            features: style.font_features(), // E46-M1
            kerning: style.font_kerning,
            variations: style.font_variations(), // E46-M3
        };
        let lm = fonts.line_metrics(&q);
        let ty = cb.y + (cb.height - (lm.ascent + lm.descent)) / 2.0;
        let clip = Rect {
            x: cb.x,
            y: cb.y,
            width: text_w,
            height: cb.height,
        };
        out.push(PaintCmd::PushClip {
            rect: clip,
            radius: [0.0; 4].into(),
        });
        out.push(PaintCmd::GlyphRun {
            origin: (cb.x + 4.0, ty),
            text,
            font_size: style.font_size,
            weight: style.font_weight,
            style: style.font_style,
            family: style.font_family.clone(),
            color: style.color,
            ascent: lm.ascent,
            letter_spacing: style.letter_spacing,
            word_spacing: style.word_spacing,
            features: style.effective_font_features(), // E46-M2
            kerning: style.font_kerning,
            variations: style.font_variations().to_vec(), // E46-M3
        });
        out.push(PaintCmd::PopClip);
    }

    if !arrow {
        return;
    }
    // Down-triangle in the arrow slot.
    let acx = cb.x + text_w + arrow_w / 2.0;
    let acy = cb.y + cb.height / 2.0;
    let pts = [
        (acx - 0.30 * arrow_w, acy - 0.18 * arrow_w),
        (acx + 0.30 * arrow_w, acy - 0.18 * arrow_w),
        (acx, acy + 0.18 * arrow_w),
    ];
    emit_shape(
        SvgGeom::Path(crate::svg_path::points_to_ops(&pts, true)),
        Some(mark_color(style)),
        None,
        0.0,
        out,
    );
}

/// E72-M1: paint a `<select>` listbox body: `rows` option rows clipped to the
/// field box (already drawn by `emit_box`). Each row shows its option's label,
/// left-padded; selected rows get a blue highlight rect behind white text. For a
/// single-select listbox (no option carries `selected`), the first option is the
/// default-selected row (HTML's selection default). No dropdown arrow.
#[allow(clippy::too_many_arguments)]
fn emit_select_listbox(
    b: &LayoutBox,
    style: &ComputedStyle,
    fonts: &FontDb,
    doc: &Document,
    id: NodeId,
    cb: Rect,
    rows: u32,
    out: &mut Vec<PaintCmd>,
) {
    let _ = b;
    let listbox_rows = select_listbox_rows_list(doc, id);
    if listbox_rows.is_empty() {
        return;
    }
    let multiple = doc.get_attribute(id, "multiple").is_some();
    let any_selected = listbox_rows
        .iter()
        .any(|r| matches!(r, SelectRow::Option { selected: true, .. }));
    // Single-select listbox with no explicit selection: the first OPTION is
    // highlighted (matches `selected_option_text`'s default-selected rule).
    let default_first = !multiple && !any_selected;
    let first_option = listbox_rows
        .iter()
        .position(|r| matches!(r, SelectRow::Option { .. }));

    let q = FontQuery {
        family: &style.font_family,
        style: style.font_style,
        weight: style.font_weight,
        size: style.font_size,
        letter_spacing: style.letter_spacing,
        word_spacing: style.word_spacing,
        features: style.font_features(),
        kerning: style.font_kerning,
        variations: style.font_variations(),
    };
    let lm = fonts.line_metrics(&q);
    let row_h = cb.height / rows as f32;
    let pad_x = 2.0;
    // E72-M2: nested options sit one extra `font_size` step to the right of the
    // base padding; group labels and direct options use the base padding.
    let indent = style.font_size;
    let white = Rgba {
        r: 0xff,
        g: 0xff,
        b: 0xff,
        a: 255,
    };

    // Clip the rows to the field box.
    out.push(PaintCmd::PushClip {
        rect: cb,
        radius: [0.0; 4].into(),
    });
    let visible = (rows as usize).min(listbox_rows.len());
    for (i, row) in listbox_rows.iter().take(visible).enumerate() {
        let ry = cb.y + i as f32 * row_h;
        let ty = ry + (row_h - (lm.ascent + lm.descent)) / 2.0;
        match row {
            // E72-M2: an `<optgroup>` header — bold, non-selectable, base padding.
            SelectRow::Group(label) => {
                if label.is_empty() {
                    continue;
                }
                out.push(PaintCmd::GlyphRun {
                    origin: (cb.x + pad_x, ty),
                    text: label.clone(),
                    font_size: style.font_size,
                    weight: FontWeight(700),
                    style: style.font_style,
                    family: style.font_family.clone(),
                    color: style.color,
                    ascent: lm.ascent,
                    letter_spacing: style.letter_spacing,
                    word_spacing: style.word_spacing,
                    features: style.effective_font_features(),
                    kerning: style.font_kerning,
                    variations: style.font_variations().to_vec(),
                });
            }
            SelectRow::Option {
                id: opt,
                selected,
                indented,
            } => {
                let selected = *selected || (Some(i) == first_option && default_first);
                let color = if selected {
                    // Highlight rect (blue) behind the row.
                    out.push(PaintCmd::FillRect {
                        rect: Rect {
                            x: cb.x,
                            y: ry,
                            width: cb.width,
                            height: row_h,
                        },
                        color: LISTBOX_HILITE,
                        radius: [0.0; 4].into(),
                        blend: BlendMode::Normal,
                    });
                    white
                } else {
                    style.color
                };
                let label = select_option_label(doc, *opt);
                if label.is_empty() {
                    continue;
                }
                let extra = if *indented { indent } else { 0.0 };
                out.push(PaintCmd::GlyphRun {
                    origin: (cb.x + pad_x + extra, ty),
                    text: label,
                    font_size: style.font_size,
                    weight: style.font_weight,
                    style: style.font_style,
                    family: style.font_family.clone(),
                    color,
                    ascent: lm.ascent,
                    letter_spacing: style.letter_spacing,
                    word_spacing: style.word_spacing,
                    features: style.effective_font_features(),
                    kerning: style.font_kerning,
                    variations: style.font_variations().to_vec(),
                });
            }
        }
    }
    out.push(PaintCmd::PopClip);
}

/// E108-M7: the height of one line of text in the form control styled `s`.
pub(crate) fn control_row_height(s: &ComputedStyle, fonts: &FontDb) -> f32 {
    starfish_layout::used_line_height(s, &fonts.line_metrics(&crate::caret_font(s)))
}

/// E134-M2: how far `line` of text control `id` starts from the left of its
/// content box, `width` wide: by `text-align`, not over the chrome on the right
/// of an input. The spaces that end a line of a `<textarea>` hang.
// shortcut: a line wider than the box starts at its left also in
// `direction: rtl`; at the right when controls scroll to their caret.
pub(crate) fn control_line_x(
    doc: &Document,
    id: NodeId,
    style: &ComputedStyle,
    width: f32,
    line: &str,
    measure: &dyn Fn(&str) -> f32,
) -> f32 {
    let rtl = style.direction == Direction::Rtl;
    let part = match style.text_align {
        TextAlign::Left => return 0.0,
        TextAlign::Center => 0.5,
        TextAlign::Right => 1.0,
        TextAlign::Start | TextAlign::Justify => rtl as u8 as f32,
        TextAlign::End => !rtl as u8 as f32,
    };
    if part == 0.0 {
        return 0.0;
    }
    let (line, chrome) = match form_control_kind(doc, id) {
        Some(FormControl::TextArea) => (line.trim_end_matches(' '), 0.0),
        Some(kind @ FormControl::TextInput { flavor, .. })
            if flavor != TextFlavor::Plain && !used_appearance_none(style, &kind, doc, id) =>
        {
            (line, style.font_size)
        }
        _ => (line, 0.0),
    };
    (width - chrome - measure(line)).max(0.0) * part
}

/// Emit a native text form control (E14-M1): its UA bg+border (via `emit_box`),
/// then the displayed text clipped to the content box. `<input>` text is
/// vertically centered; `<button>` centers; `<textarea>` starts at the top.
fn emit_text_control(
    b: &LayoutBox,
    styled: &StyledTree,
    fonts: &FontDb,
    images: &ImageStore,
    doc: &Document,
    kind: FormControl,
    out: &mut Vec<PaintCmd>,
) {
    // Background + border come for free from the box's ComputedStyle.
    emit_box(b, styled, fonts, images, true, out);

    let initial = ComputedStyle::initial();
    let style = b.style(styled).unwrap_or(&initial);
    let id = b.style.node();

    // E58-M1: UA chrome for number/search/date-like flavors (drawn on top of the
    // field box, before the value text, so it shows even for an empty value).
    // `appearance:none` strips the indicator (the field still renders its box +
    // value text), matching the E51-M2 chrome-suppression rule.
    if let FormControl::TextInput { flavor, .. } = kind {
        // E116-M3: `textfield` takes a search field's chrome away too.
        let textfield = style.appearance_textfield && flavor == TextFlavor::Search;
        if !used_appearance_none(style, &kind, doc, id) && !textfield {
            emit_input_chrome(b, style, flavor, out);
        }
    }

    let grey = Rgba {
        r: 0x75,
        g: 0x75,
        b: 0x75,
        a: 255,
    };
    // E35-M2: text style used for the placeholder run. When an `input::placeholder`
    // rule produced a pseudo style, its color/font properties drive the placeholder
    // text; otherwise we keep the control's own style + the hard-coded grey, leaving
    // the no-rule path byte-identical.
    let mut text_style = style;
    let (text, is_placeholder) = match kind {
        FormControl::TextInput { password, .. } => input_display(doc, id, password),
        // E84-M4: an empty textarea shows its `placeholder`, like an input.
        FormControl::TextArea => match textarea_value(doc, id) {
            v if v.is_empty() => {
                let p = doc.get_attribute(id, "placeholder").unwrap_or("");
                // E143-M7: a carriage return breaks the line, too.
                (p.replace("\r\n", "\n").replace('\r', "\n"), true)
            }
            v => (v, false),
        },
        FormControl::Button => (control_label(doc, id), false),
        // Choice controls are dispatched to their own emitters upstream.
        _ => unreachable!("non-text control in emit_text_control"),
    };
    if text.is_empty() {
        return;
    }
    let color = if is_placeholder {
        match styled.pseudo_style(id, PseudoElement::Placeholder) {
            Some(ps) => {
                text_style = ps;
                ps.color
            }
            None => grey,
        }
    } else {
        style.color
    };
    // E84-M4: a textarea row is as tall as layout sizes `rows` with: the
    // control's own (not the placeholder pseudo's) line height.
    let line_h = control_row_height(style, fonts);
    let style = text_style;

    let q = FontQuery {
        family: &style.font_family,
        style: style.font_style,
        weight: style.font_weight,
        size: style.font_size,
        letter_spacing: style.letter_spacing,
        word_spacing: style.word_spacing,
        features: style.font_features(), // E46-M1
        kerning: style.font_kerning,
        variations: style.font_variations(), // E46-M3
    };
    let lm = fonts.line_metrics(&q);
    let cb = b.dimensions().content;
    let measure = |s: &str| fonts.advance_width(s, &q);
    let measured = measure(&text);
    let line_x = |line: &str| cb.x + control_line_x(doc, id, style, cb.width, line, &measure);

    let (tx, ty) = match kind {
        FormControl::Button => (
            cb.x + (cb.width - measured) / 2.0,
            cb.y + (cb.height - (lm.ascent + lm.descent)) / 2.0,
        ),
        FormControl::TextInput { .. } => {
            (line_x(&text), cb.y + (cb.height - (lm.ascent + lm.descent)) / 2.0)
        }
        FormControl::TextArea => (cb.x, cb.y + (line_h - lm.ascent - lm.descent) / 2.0),
        _ => unreachable!("non-text control in emit_text_control"),
    };
    // E84-M4: a textarea paints one run per wrapped line, from the top.
    // shortcut: always `pre-wrap` (`wrap="off"` / `white-space: pre` not
    // honoured) and no scrolling — lines past the box are clipped; upgrade when
    // textareas scroll.
    // E101-M3: the selected chars of a focused control's value.
    let selected = match (kind, is_placeholder) {
        (FormControl::Button, _) | (_, true) => Vec::new(),
        _ => {
            let textarea = kind == FormControl::TextArea;
            let heights = (line_h, if textarea { line_h } else { lm.ascent + lm.descent });
            let at = (&line_x as &dyn Fn(&str) -> f32, ty);
            crate::textsel::highlight(doc, id, &text, textarea, at, cb.width, heights, &measure)
        }
    };
    let runs: Vec<(f32, f32, String)> = if kind == FormControl::TextArea {
        textarea_lines(&text, cb.width, &measure)
            .into_iter()
            .enumerate()
            .filter(|(_, r)| !r.is_empty())
            .map(|(i, r)| {
                let line: String = text.chars().skip(r.start).take(r.len()).collect();
                (line_x(&line), ty + i as f32 * line_h, line)
            })
            .collect()
    } else {
        vec![(tx, ty, text)]
    };

    out.push(PaintCmd::PushClip {
        rect: to_pixels(cb),
        radius: [0.0; 4].into(),
    });
    // shortcut: a fixed highlight under the text (no `::selection`, the text
    // keeps its colour); use the pseudo style E101-M2 computes when wanted.
    for rect in selected {
        let color = crate::selection::highlight(style);
        out.push(PaintCmd::FillRect { rect, color, radius: [0.0; 4].into(), blend: BlendMode::Normal });
    }
    for (tx, ty, text) in runs {
        out.push(PaintCmd::GlyphRun {
            origin: (tx, ty),
            text,
            font_size: style.font_size,
            weight: style.font_weight,
            style: style.font_style,
            family: style.font_family.clone(),
            color,
            ascent: lm.ascent,
            letter_spacing: style.letter_spacing,
            word_spacing: style.word_spacing,
            features: style.effective_font_features(), // E46-M2
            kerning: style.font_kerning,
            variations: style.font_variations().to_vec(), // E46-M3
        });
    }
    out.push(PaintCmd::PopClip);
}

/// E72-M3: emit `<input type=file>`: a UA push button ("Choose File") on the
/// left, followed by a filename label ("No file chosen" or the `value` basename).
/// The button chrome (a #767676 2px-bordered #e9e9ed box with the centered label)
/// is drawn explicitly here since the file input has no UA box of its own; its
/// width matches the layout sizing (label advance + `FILE_BUTTON_PAD_H` per side).
/// The filename label is plain text, vertically centered, a `ch` gap to the right.
fn emit_file_input(
    b: &LayoutBox,
    styled: &StyledTree,
    fonts: &FontDb,
    doc: &Document,
    out: &mut Vec<PaintCmd>,
) {
    let initial = ComputedStyle::initial();
    let style = b.style(styled).unwrap_or(&initial);
    let id = b.style.node();
    let cb = b.dimensions().content;

    let q = FontQuery {
        family: &style.font_family,
        style: style.font_style,
        weight: style.font_weight,
        size: style.font_size,
        letter_spacing: style.letter_spacing,
        word_spacing: style.word_spacing,
        features: style.font_features(),
        kerning: style.font_kerning,
        variations: style.font_variations(),
    };
    let lm = fonts.line_metrics(&q);

    // Button portion: label advance + UA padding/border per side, full height.
    let btn_label_w = fonts.advance_width(FILE_BUTTON_LABEL, &q);
    let btn_w = btn_label_w + FILE_BUTTON_PAD_H * 2.0;
    // Button chrome: #e9e9ed fill + #767676 2px border, inset 1px so the 2px
    // stroke sits inside the button rect.
    emit_shape(
        SvgGeom::Rect {
            x: cb.x + 1.0,
            y: cb.y + 1.0,
            w: (btn_w - 2.0).max(0.0),
            h: (cb.height - 2.0).max(0.0),
            rx: 0.0,
            ry: 0.0,
        },
        Some(FC_BTN_BG),
        Some(FC_BORDER),
        2.0,
        out,
    );
    // Centered "Choose File" label inside the button.
    let text_h = lm.ascent + lm.descent;
    let label_origin = (
        cb.x + (btn_w - btn_label_w) / 2.0,
        cb.y + (cb.height - text_h) / 2.0,
    );
    out.push(PaintCmd::GlyphRun {
        origin: label_origin,
        text: FILE_BUTTON_LABEL.to_string(),
        font_size: style.font_size,
        weight: style.font_weight,
        style: style.font_style,
        family: style.font_family.clone(),
        color: FC_MARK,
        ascent: lm.ascent,
        letter_spacing: style.letter_spacing,
        word_spacing: style.word_spacing,
        features: style.effective_font_features(),
        kerning: style.font_kerning,
        variations: style.font_variations().to_vec(),
    });

    // Filename label to the right of the button (a `ch`-width gap), in text color.
    let filename = file_input_label(doc, id);
    let ch = fonts.advance_width("0", &q).max(1.0);
    let fx = cb.x + btn_w + ch;
    let fy = cb.y + (cb.height - text_h) / 2.0;
    out.push(PaintCmd::PushClip {
        rect: cb,
        radius: [0.0; 4].into(),
    });
    out.push(PaintCmd::GlyphRun {
        origin: (fx, fy),
        text: filename,
        font_size: style.font_size,
        weight: style.font_weight,
        style: style.font_style,
        family: style.font_family.clone(),
        color: style.color,
        ascent: lm.ascent,
        letter_spacing: style.letter_spacing,
        word_spacing: style.word_spacing,
        features: style.effective_font_features(),
        kerning: style.font_kerning,
        variations: style.font_variations().to_vec(),
    });
    out.push(PaintCmd::PopClip);
}

/// E58-M1: draw the UA chrome indicator for a text-input flavor at the right edge
/// of the field. `Plain` draws nothing (byte-identical to a plain text input).
/// - `Number`: two stacked #333333 triangles (up ▲ / down ▼) — a spinner.
/// - `Search`: a small magnifier dot (a #767676 circle outline).
/// - `DateLike`: a single #333333 down-triangle picker indicator.
///
/// The arrow slot is `font_size` wide on the right; the field's value text is
/// painted afterwards over the full content box (it clips to `cb`), matching the
/// existing text-input layout.
fn emit_input_chrome(
    b: &LayoutBox,
    style: &ComputedStyle,
    flavor: TextFlavor,
    out: &mut Vec<PaintCmd>,
) {
    if flavor == TextFlavor::Plain {
        return;
    }
    let cb = b.dimensions().content;
    let (font_size, mark) = (style.font_size, mark_color(style));
    let slot_w = font_size.min(cb.width);
    let acx = cb.x + cb.width - slot_w / 2.0;
    match flavor {
        TextFlavor::Plain => {}
        TextFlavor::Number => {
            // Two small triangles stacked: up over down, centered in the slot.
            let cy = cb.y + cb.height / 2.0;
            let tw = 0.24 * font_size;
            let th = 0.16 * font_size;
            let gap = 0.10 * font_size;
            // Up triangle (apex above its baseline).
            let up = [
                (acx, cy - gap - th),
                (acx - tw, cy - gap),
                (acx + tw, cy - gap),
            ];
            // Down triangle (apex below its baseline).
            let down = [
                (acx - tw, cy + gap),
                (acx + tw, cy + gap),
                (acx, cy + gap + th),
            ];
            emit_shape(
                SvgGeom::Path(crate::svg_path::points_to_ops(&up, true)),
                Some(mark),
                None,
                0.0,
                out,
            );
            emit_shape(
                SvgGeom::Path(crate::svg_path::points_to_ops(&down, true)),
                Some(mark),
                None,
                0.0,
                out,
            );
        }
        TextFlavor::DateLike => {
            // A single down-triangle picker indicator (mirrors the <select> arrow).
            let acy = cb.y + cb.height / 2.0;
            let pts = [
                (acx - 0.30 * font_size, acy - 0.18 * font_size),
                (acx + 0.30 * font_size, acy - 0.18 * font_size),
                (acx, acy + 0.18 * font_size),
            ];
            emit_shape(
                SvgGeom::Path(crate::svg_path::points_to_ops(&pts, true)),
                Some(mark),
                None,
                0.0,
                out,
            );
        }
        TextFlavor::Search => {
            // A small magnifier dot: a #767676 circle outline in the slot.
            let acy = cb.y + cb.height / 2.0;
            let r = 0.22 * font_size;
            emit_shape(
                SvgGeom::Ellipse {
                    cx: acx,
                    cy: acy,
                    rx: r,
                    ry: r,
                },
                None,
                Some(FC_BORDER),
                (0.08 * font_size).max(1.0),
                out,
            );
        }
    }
}

/// Emit shadow + background + border for an element box. Routes between the
/// sharp fast path (no rounding → existing 4-edge borders) and the rounded
/// uniform-border approximation (E2-M5 §5.2). E108-M4: `background`: not the
/// canvas's (`gives_canvas`).
fn emit_box(
    b: &LayoutBox,
    styled: &StyledTree,
    fonts: &FontDb,
    images: &ImageStore,
    background: bool,
    out: &mut Vec<PaintCmd>,
) {
    // E93-M7: line boxes and anonymous boxes borrow the element's style ref;
    // painting them would repeat its shadow and background once per line (a
    // translucent background came out doubled). Only the principal box paints.
    if matches!(b.style, BoxStyleRef::Anonymous(_))
        || matches!(b.kind(), BoxKind::LineBox | BoxKind::AnonymousBlock)
    {
        return;
    }
    let Some(style) = b.style(styled) else { return };
    // E108-M7: CSS 2.1 §17.6.1.1.
    if style.hide_empty_cells
        && style.display == starfish_style::Display::TableCell
        && style.border_collapse == starfish_style::BorderCollapse::Separate
        && b.children().iter().all(|c| {
            let position = c.own_style(styled).map(|s| s.position);
            matches!(position, Some(Position::Absolute | Position::Fixed))
        })
    {
        return;
    }
    let d = b.painted_dimensions();
    let bb = d.border_box();
    let radius = used_radius(style, bb); // E92-M3

    // 1. box-shadow (behind everything). E95-M3: outer layers back to front
    // (the first listed is on top); inset layers go above the background.
    for s in style.box_shadow.iter().rev().filter(|s| !s.inset) {
        emit_shadow(bb, radius, *s, out);
    }

    let pad_box = d.padding_box();
    let src = Sources { styled, fonts, images };
    let boxes = Boxes::of(&d, style);
    let emit_insets = |out: &mut Vec<PaintCmd>| {
        let irad = inset_radius(radius, &d.border);
        for s in style.box_shadow.iter().rev().filter(|s| s.inset) {
            emit_shadow(pad_box, irad, *s, out);
        }
    };
    if background {
        // Under an opaque border the background would show along its edge.
        let covered = !radius.is_zero()
            && b.border_lines.is_none()
            && sides_of(b, style).iter().all(|s| {
                s.color.a == 255 && !matches!(s.style, BorderStyle::Dashed | BorderStyle::Dotted | BorderStyle::Double)
            });
        background::emit(&boxes, covered.then_some(boxes.padding), style, src, out);
    }
    emit_insets(out); // E95-M3: above the background, below the border
    if !border_image::emit(b, style, src, out) {
        let gap = push_legend_gap(b, out);
        emit_borders(b, style, out);
        if gap {
            out.push(PaintCmd::PopClip);
        }
    }

    // column rules (E18-M2): a vertical stroke centered in each inter-column gap.
    // Skipped entirely for non-multicol boxes and invisible rules (byte-identical).
    if (style.column_count.is_some() || style.column_width.is_some())
        && style.column_rule_width > 0.0
        && !style.column_rule_style.is_none()
        && style.column_rule_color.a != 0
    {
        emit_column_rules(b, style, out);
    }

    // outline (E16-M3): drawn AFTER bg + border, OUTSIDE the border box. Skipped
    // for the common no-outline case (byte-identical).
    let o = style.outline;
    if !o.style.is_none() && o.width > 0.0 && o.color.a != 0 {
        emit_outline(bb, radius, o, out);
    }
}

/// Emit the column rules of a multi-column box (E18-M2): a line in the middle of
/// each gap between two columns with content (E142-M3: as layout put them).
fn emit_column_rules(b: &LayoutBox, style: &ComputedStyle, out: &mut Vec<PaintCmd>) {
    let (content, width) = (b.dimensions().content, style.column_rule_width);
    for r in &b.column_rules {
        let (x, y) = (content.x + r.x - width / 2.0, content.y + r.y);
        let rect = Rect { x, y, width, height: r.height };
        emit_line(rect, true, style.column_rule_color, style.column_rule_style, out);
    }
}

/// The outline (E16-M3), `outline-offset` away from the border box with the
/// corners `radius`.
fn emit_outline(border_box: Rect, radius: Radii, o: Outline, out: &mut Vec<PaintCmd>) {
    let by = o.offset + o.width;
    let rect = Rect {
        x: border_box.x - by,
        y: border_box.y - by,
        width: border_box.width + 2.0 * by,
        height: border_box.height + 2.0 * by,
    };
    if rect.width > 0.0 && rect.height > 0.0 {
        let radius = radius.map(|r| if r > 0.0 { (r + by).max(0.0) } else { 0.0 });
        let side = Side { width: o.width, color: o.color, style: o.style };
        emit_sides(rect, radius, [side; 4], out);
    }
}

/// E95-M3: `bb`/`radius` are the border box and outer radii for an outer
/// shadow, the padding box and inner radii for an inset one.
fn emit_shadow(bb: Rect, radius: Radii, s: BoxShadow, out: &mut Vec<PaintCmd>) {
    if s.color.a == 0 {
        return;
    }
    out.push(PaintCmd::BoxShadow {
        rect: bb,
        radius,
        color: s.color,
        blur: s.blur.max(0.0),
        spread: s.spread,
        offset: (s.offset_x, s.offset_y),
        inset: s.inset,
    });
}

fn radius_is_zero(r: Radii) -> bool {
    r.is_zero()
}

/// The corners of a box inside the one with the corners `r` (CSS Backgrounds
/// §5.3): `x` is less by the left / right edge, `y` by the top / bottom one.
pub(crate) fn inset_radius(r: Radii, border: &EdgeSizes) -> Radii {
    // Per corner (TL, TR, BR, BL): its left/right border, then its top/bottom one.
    let sides = [
        (border.left, border.top),
        (border.right, border.top),
        (border.right, border.bottom),
        (border.left, border.bottom),
    ];
    Radii {
        x: std::array::from_fn(|i| (r.x[i] - sides[i].0).max(0.0)),
        y: std::array::from_fn(|i| (r.y[i] - sides[i].1).max(0.0)),
    }
}

/// Emit an `<img>`: an `ImageBlit` if the image decoded, else a 1px grey
/// placeholder border around a non-zero broken-image box (§7.3). A 0×0 broken
/// image (no attrs) paints nothing. `object-fit`/`object-position` map the
/// decoded pixels into the content box; `image-rendering` selects the sampler
/// (E15-M1).
fn emit_image(
    b: &LayoutBox,
    styled: &StyledTree,
    fonts: &FontDb,
    images: &ImageStore,
    doc: &Document,
    out: &mut Vec<PaintCmd>,
) {
    let Some(src) = b.text() else { return };
    let dest = b.dimensions().content;
    if dest.width <= 0.0 || dest.height <= 0.0 {
        return; // collapsed broken image → nothing
    }
    // E15-M3: an `<img src=*.svg>` renders via the inline-SVG painter into the
    // img content box (vector, crisp). Checked before the raster peek (an SVG
    // ref never has a raster cache entry).
    if let Some(parsed) = images.peek_svg(src) {
        // E108-M9: on whole pixels, as the pixels of other images.
        // (Browsers lay out in 64ths, so 99.99999 is 100.)
        let snap = |v: f32| ((v * 64.0).round() / 64.0).round();
        let (x, y) = (snap(dest.x), snap(dest.y));
        let dest = Rect { x, y, width: snap(dest.x + dest.width) - x, height: snap(dest.y + dest.height) - y };
        let initial = ComputedStyle::initial();
        let s = b.style(styled).unwrap_or(&initial);
        let size = |size| background::tile_size(size, parsed.natural, (dest.width, dest.height));
        let (w, h) = match s.object_fit {
            ObjectFit::Fill => (dest.width, dest.height),
            ObjectFit::Contain => size(BgSize::Contain),
            ObjectFit::Cover => size(BgSize::Cover),
            ObjectFit::None => size(BgSize::Auto),
            ObjectFit::ScaleDown => {
                let (a, b) = (size(BgSize::Auto), size(BgSize::Contain));
                if a.0 < b.0 { a } else { b }
            }
        };
        let (px, py) = s.object_position;
        let at = Rect { x: x + px.resolve(dest.width - w), y: y + py.resolve(dest.height - h), width: w, height: h };
        // E149-M4: also where `object-position` moves it out.
        let clips = leaves(dest, at);
        out.extend(clips.then_some(PaintCmd::PushClip { rect: dest, radius: [0.0; 4].into() }));
        emit_svg_into(parsed, fonts, images, at, out);
        out.extend(clips.then_some(PaintCmd::PopClip));
        return;
    }
    if let Some(img) = images.peek(src) {
        emit_image_blit(b, styled, src, img, dest, out);
        return;
    }
    // Broken image with a non-zero box → 1px grey placeholder border.
    let grey = Rgba {
        r: 0x80,
        g: 0x80,
        b: 0x80,
        a: 255,
    };
    let edges = [
        Rect {
            x: dest.x,
            y: dest.y,
            width: dest.width,
            height: 1.0,
        },
        Rect {
            x: dest.x,
            y: dest.y + dest.height - 1.0,
            width: dest.width,
            height: 1.0,
        },
        Rect {
            x: dest.x,
            y: dest.y,
            width: 1.0,
            height: dest.height,
        },
        Rect {
            x: dest.x + dest.width - 1.0,
            y: dest.y,
            width: 1.0,
            height: dest.height,
        },
    ];
    for rect in edges {
        out.push(fill(rect, grey));
    }
    // E15-M3: a broken image with non-empty `alt` text shows that text, clipped
    // to the box (the no-alt path above is unchanged — no glyph run emitted).
    if let Some(alt) = doc
        .get_attribute(b.style.node(), "alt")
        .filter(|a| !a.is_empty())
    {
        let initial = ComputedStyle::initial();
        let s = b.style(styled).unwrap_or(&initial);
        let q = FontQuery {
            family: &s.font_family,
            style: s.font_style,
            weight: s.font_weight,
            size: s.font_size,
            letter_spacing: s.letter_spacing,
            word_spacing: s.word_spacing,
            features: s.font_features(), // E46-M1
            kerning: s.font_kerning,
            variations: s.font_variations(), // E46-M3
        };
        let lm = fonts.line_metrics(&q);
        out.push(PaintCmd::PushClip {
            rect: dest,
            radius: [0.0; 4].into(),
        });
        out.push(PaintCmd::GlyphRun {
            origin: (dest.x + 2.0, dest.y + 2.0),
            text: alt.to_string(),
            font_size: s.font_size,
            weight: s.font_weight,
            style: s.font_style,
            family: s.font_family.clone(),
            color: s.color,
            ascent: lm.ascent,
            letter_spacing: s.letter_spacing,
            word_spacing: s.word_spacing,
            features: s.effective_font_features(), // E46-M2
            kerning: s.font_kerning,
            variations: s.font_variations().to_vec(), // E46-M3
        });
        out.push(PaintCmd::PopClip);
    }
}

/// Emit the `ImageBlit` for a decoded raster image mapped into `dest` per
/// `object-fit`/`object-position`/`image-rendering` (E15-M1). Shared by `<img>`
/// and a `<video poster>` (E15-M3). The default `object-fit: fill` +
/// `image-rendering: auto` stays byte-identical to the nearest-neighbour stretch.
fn emit_image_blit(
    b: &LayoutBox,
    styled: &StyledTree,
    src: &str,
    img: &crate::image_store::DecodedImage,
    dest: Rect,
    out: &mut Vec<PaintCmd>,
) {
    let initial = ComputedStyle::initial();
    let s = b.style(styled).unwrap_or(&initial);
    let (iw, ih) = (img.width as f32, img.height as f32);
    // FAST PATH: object-fit:fill → full crop into the full box. This keeps
    // the blit byte-identical to the original nearest-neighbour stretch.
    let (drect, src_crop) = if s.object_fit == ObjectFit::Fill {
        (
            dest,
            Rect {
                x: 0.0,
                y: 0.0,
                width: iw,
                height: ih,
            },
        )
    } else {
        fit_image(dest, iw, ih, s.object_fit, s.object_position)
    };
    let smooth = background::is_smooth(s);
    let clips = leaves(dest, drect); // E149-M4
    out.extend(clips.then_some(PaintCmd::PushClip { rect: dest, radius: [0.0; 4].into() }));
    out.push(PaintCmd::ImageBlit {
        dest: drect,
        src: src.to_string(),
        src_crop,
        smooth,
        blend: BlendMode::Normal,
    });
    out.extend(clips.then_some(PaintCmd::PopClip));
}

/// Emit a `<video>`/`<audio>` (E15-M3): a `<video poster>` blits the poster like
/// an `<img>`; a posterless `<video>`/`<audio>` paints a placeholder box (video:
/// a dark box + a white play triangle; audio: a dark box).
fn emit_media(
    b: &LayoutBox,
    styled: &StyledTree,
    images: &ImageStore,
    doc: &Document,
    out: &mut Vec<PaintCmd>,
) {
    let dest = b.dimensions().content;
    if dest.width <= 0.0 || dest.height <= 0.0 {
        return;
    }
    // `text` carries the `<video poster>` url (audio → None). A decoded poster
    // blits like an `<img>`; otherwise the placeholder box.
    let mut poster_painted = false;
    if let Some(poster) = b.text() {
        if let Some(img) = images.peek(poster) {
            // E61-M3: a poster is `object-fit: contain` in the UA sheet; E149-M4: a page
            // may say otherwise.
            let (iw, ih) = (img.width as f32, img.height as f32);
            let initial = ComputedStyle::initial();
            let s = b.style(styled).unwrap_or(&initial);
            let (drect, src_crop) = fit_image(dest, iw, ih, s.object_fit, s.object_position);
            let clips = leaves(dest, drect);
            out.extend(clips.then_some(PaintCmd::PushClip { rect: dest, radius: [0.0; 4].into() }));
            out.push(PaintCmd::ImageBlit {
                dest: drect,
                src: poster.to_string(),
                src_crop,
                smooth: false,
                blend: BlendMode::Normal,
            });
            out.extend(clips.then_some(PaintCmd::PopClip));
            poster_painted = true;
        }
    }
    let is_video = doc.tag_name(b.style.node()) == Some("video");
    if !poster_painted {
        emit_media_placeholder(dest, is_video, out);
    }
    // E61-M1: a `<video controls>`/`<audio controls>` paints a bottom control
    // bar over the poster/placeholder. Gated on the `controls` attr so a media
    // element without it is byte-identical to E15-M3.
    if doc.get_attribute(b.style.node(), "controls").is_some() {
        emit_media_controls(dest, out);
    }
}

/// Paint the E61-M1 media control bar: a dark bar along the bottom of `dest`
/// holding a small left-aligned play triangle and a thin rounded timeline track
/// (with a filled head + knob). Static chrome only — no interaction.
fn emit_media_controls(dest: Rect, out: &mut Vec<PaintCmd>) {
    // Bar: ~24px tall, clamped so it never exceeds half the box (tiny boxes).
    let bar_h = 24.0_f32.min(dest.height * 0.5);
    if bar_h <= 0.0 {
        return;
    }
    let bar = Rect {
        x: dest.x,
        y: dest.y + dest.height - bar_h,
        width: dest.width,
        height: bar_h,
    };
    let bar_bg = Rgba {
        r: 0,
        g: 0,
        b: 0,
        a: 153, // ~0.6 alpha
    };
    out.push(fill(bar, bar_bg));

    let light = Rgba {
        r: 0xee,
        g: 0xee,
        b: 0xee,
        a: 255,
    };
    // Play triangle on the left, inscribed in the bar with a small inset.
    let pad = (bar_h * 0.3).max(1.0);
    let tri_h = bar_h - 2.0 * pad;
    let tri_w = tri_h * 0.85;
    let tx = bar.x + pad;
    let ty = bar.y + pad;
    let pts = [
        (tx, ty),
        (tx, ty + tri_h),
        (tx + tri_w, ty + tri_h * 0.5),
    ];
    emit_shape(
        SvgGeom::Path(crate::svg_path::points_to_ops(&pts, true)),
        Some(light),
        None,
        0.0,
        out,
    );

    // Timeline track: a thin rounded bar spanning the rest of the width.
    let track_x = tx + tri_w + pad;
    let track_h = (bar_h * 0.18).max(2.0);
    let track_y = bar.y + (bar_h - track_h) * 0.5;
    let track_w = bar.x + bar.width - pad - track_x;
    if track_w <= 0.0 {
        return;
    }
    let r = track_h * 0.5;
    let track_dim = Rgba {
        r: 0x88,
        g: 0x88,
        b: 0x88,
        a: 255,
    };
    out.push(PaintCmd::FillRect {
        rect: Rect {
            x: track_x,
            y: track_y,
            width: track_w,
            height: track_h,
        },
        color: track_dim,
        radius: [r; 4].into(),
        blend: BlendMode::Normal,
    });
    // Filled head (~15% of the track) at the start, in the light colour.
    let head_w = (track_w * 0.15).min(track_w);
    out.push(PaintCmd::FillRect {
        rect: Rect {
            x: track_x,
            y: track_y,
            width: head_w,
            height: track_h,
        },
        color: light,
        radius: [r; 4].into(),
        blend: BlendMode::Normal,
    });
}

/// Emit a `<canvas>` (E20-M1): replay the recorded 2D ops into a backing pixmap
/// and composite it into the content box. No recorded ops (or an undrawn canvas
/// — `getContext` never called) → nothing emitted (a transparent box).
fn emit_canvas(b: &LayoutBox, doc: &Document, out: &mut Vec<PaintCmd>) {
    let dest = b.dimensions().content;
    if dest.width <= 0.0 || dest.height <= 0.0 {
        return;
    }
    let id = b.style.node();
    let ops = match doc.canvas_ops(id) {
        Some(ops) if !ops.is_empty() => ops,
        _ => return,
    };
    // The backing bitmap is sized by the canvas width/height attrs (default
    // 300×150), independent of the CSS-laid-out box size (the spec's intrinsic
    // size); raster scales it into `dest`.
    let bw = canvas_side(doc, id, "width").unwrap_or(300.0);
    let bh = canvas_side(doc, id, "height").unwrap_or(150.0);
    if bw <= 0.0 || bh <= 0.0 {
        return;
    }
    out.push(PaintCmd::Canvas {
        rect: dest,
        backing: (bw, bh),
        ops: ops.to_vec(),
    });
}

/// The `width` / `height` attribute of a `<canvas>`.
fn canvas_side(doc: &Document, id: NodeId, name: &str) -> Option<f32> {
    svg_viewport::length(doc, id, name, doc.get_attribute(id, name)?)
}

/// Paint a media placeholder (E15-M3): a dark fill over `dest`, plus — for video
/// — a centered white play triangle sized to ~0.2× the smaller box dimension.
fn emit_media_placeholder(dest: Rect, is_video: bool, out: &mut Vec<PaintCmd>) {
    let dark = Rgba {
        r: 0x33,
        g: 0x33,
        b: 0x33,
        a: 255,
    };
    out.push(fill(dest, dark));
    if is_video {
        let white = Rgba {
            r: 0xff,
            g: 0xff,
            b: 0xff,
            a: 255,
        };
        let cx = dest.x + dest.width / 2.0;
        let cy = dest.y + dest.height / 2.0;
        let r = 0.2 * dest.width.min(dest.height);
        // A right-pointing triangle centered on (cx, cy), roughly inscribed in a
        // circle of radius `r`.
        let pts = [(cx - 0.5 * r, cy - r), (cx - 0.5 * r, cy + r), (cx + r, cy)];
        emit_shape(
            SvgGeom::Path(crate::svg_path::points_to_ops(&pts, true)),
            Some(white),
            None,
            0.0,
            out,
        );
    }
}

/// Emit an `<embed>`/`<object>` placeholder (E61-M2): a 1px grey
/// border around the content box plus the element's `src`/`data` URL label
/// (carried in `b.text`) drawn centered, clipped to the box. No cross-document
/// content is loaded. Mirrors the broken-image alt-text path for the label.
/// E99-M2: an `<iframe>` paints its child document instead.
fn emit_embed(
    b: &LayoutBox,
    styled: &StyledTree,
    fonts: &FontDb,
    images: &ImageStore,
    doc: &Document,
    out: &mut Vec<PaintCmd>,
) {
    let dest = b.dimensions().content;
    if dest.width <= 0.0 || dest.height <= 0.0 {
        return;
    }
    // E99-M2: the child frame's pixels, rendered for this content box (so
    // already cut to it) and filed in `images` by `frames::render_children`;
    // nothing for a frame without a document (a bare box tree: no page).
    if doc.tag_name(b.style.node()) == Some("iframe") {
        let src = crate::frames::frame_key(b.style.node());
        if let Some(img) = images.peek(&src) {
            let (width, height) = (img.width as f32, img.height as f32);
            out.push(PaintCmd::ImageBlit {
                dest: Rect { x: dest.x, y: dest.y, width, height },
                src,
                src_crop: Rect { x: 0.0, y: 0.0, width, height },
                smooth: false,
                blend: BlendMode::Normal,
            });
        }
        return;
    }
    // 1px grey border around the box (same colour as the broken-image border).
    let grey = Rgba {
        r: 0x80,
        g: 0x80,
        b: 0x80,
        a: 255,
    };
    let edges = [
        Rect {
            x: dest.x,
            y: dest.y,
            width: dest.width,
            height: 1.0,
        },
        Rect {
            x: dest.x,
            y: dest.y + dest.height - 1.0,
            width: dest.width,
            height: 1.0,
        },
        Rect {
            x: dest.x,
            y: dest.y,
            width: 1.0,
            height: dest.height,
        },
        Rect {
            x: dest.x + dest.width - 1.0,
            y: dest.y,
            width: 1.0,
            height: dest.height,
        },
    ];
    // E93-M5: a CSS border already frames the box; no grey outline inside it.
    let bd = b.dimensions().border;
    if bd.top <= 0.0 && bd.right <= 0.0 && bd.bottom <= 0.0 && bd.left <= 0.0 {
        for rect in edges {
            out.push(fill(rect, grey));
        }
    }
    // The src/data URL label, drawn centered (vertically) and clipped. Skipped
    // when there is no URL.
    let Some(label) = b.text().filter(|t| !t.is_empty()) else {
        return;
    };
    let initial = ComputedStyle::initial();
    let s = b.style(styled).unwrap_or(&initial);
    let q = FontQuery {
        family: &s.font_family,
        style: s.font_style,
        weight: s.font_weight,
        size: s.font_size,
        letter_spacing: s.letter_spacing,
        word_spacing: s.word_spacing,
        features: s.font_features(),
        kerning: s.font_kerning,
        variations: s.font_variations(),
    };
    let lm = fonts.line_metrics(&q);
    let cy = dest.y + (dest.height - lm.ascent - lm.descent) / 2.0;
    out.push(PaintCmd::PushClip {
        rect: dest,
        radius: [0.0; 4].into(),
    });
    out.push(PaintCmd::GlyphRun {
        origin: (dest.x + 2.0, cy.max(dest.y)),
        text: label.to_string(),
        font_size: s.font_size,
        weight: s.font_weight,
        style: s.font_style,
        family: s.font_family.clone(),
        color: s.color,
        ascent: lm.ascent,
        letter_spacing: s.letter_spacing,
        word_spacing: s.word_spacing,
        features: s.effective_font_features(),
        kerning: s.font_kerning,
        variations: s.font_variations().to_vec(),
    });
    out.push(PaintCmd::PopClip);
}

/// Map a decoded `iw`×`ih` image into the content box `cb` per `object-fit` +
/// `object-position`, returning `(dest_rect, src_crop)` where `src_crop` is in
/// SOURCE pixels (E15-M1). `Fill` is handled on the fast path by the caller but
/// is implemented here too for completeness.
fn fit_image(
    cb: Rect,
    iw: f32,
    ih: f32,
    fit: ObjectFit,
    pos: (LengthPct, LengthPct),
) -> (Rect, Rect) {
    let full = Rect {
        x: 0.0,
        y: 0.0,
        width: iw,
        height: ih,
    };
    match fit {
        ObjectFit::Fill => (cb, full),
        ObjectFit::Contain => {
            let s = (cb.width / iw).min(cb.height / ih);
            let (dw, dh) = (iw * s, ih * s);
            let dx = cb.x + pos.0.resolve(cb.width - dw);
            let dy = cb.y + pos.1.resolve(cb.height - dh);
            (Rect { x: dx, y: dy, width: dw, height: dh }, full)
        }
        ObjectFit::Cover => {
            let s = (cb.width / iw).max(cb.height / ih);
            let sw = (cb.width / s).min(iw);
            let sh = (cb.height / s).min(ih);
            let sx = pos.0.resolve(iw - sw);
            let sy = pos.1.resolve(ih - sh);
            if sx < 0.0 || sy < 0.0 || sx + sw > iw || sy + sh > ih {
                let at = Rect { x: cb.x - sx * s, y: cb.y - sy * s, width: iw * s, height: ih * s };
                return (at, full);
            }
            (
                cb,
                Rect {
                    x: sx,
                    y: sy,
                    width: sw,
                    height: sh,
                },
            )
        }
        ObjectFit::None => fit_none(cb, iw, ih, pos),
        ObjectFit::ScaleDown => {
            // The smaller of `none` and `contain` (CSS: pick whichever yields a
            // smaller rendered size). When the image fits, `none` (1:1) is
            // smaller; otherwise `contain` shrinks it.
            if iw <= cb.width && ih <= cb.height {
                fit_none(cb, iw, ih, pos)
            } else {
                fit_image(cb, iw, ih, ObjectFit::Contain, pos)
            }
        }
    }
}

/// E149-M4: whether `at` reaches out of the box `cb`, by more than the error of a sum.
fn leaves(cb: Rect, at: Rect) -> bool {
    at.x < cb.x - 0.01
        || at.y < cb.y - 0.01
        || at.x + at.width > cb.x + cb.width + 0.01
        || at.y + at.height > cb.y + cb.height + 0.01
}

/// `object-fit: none` (E15-M1): the image at its intrinsic size, positioned by
/// `object-position`, clipped to the box on each axis. Returns `(dest, src_crop)`
/// at a 1:1 scale (a pixel-accurate sub-rect of the source mapped to the matching
/// dest sub-rect). A fully off-box image yields a zero-area dest.
fn fit_none(cb: Rect, iw: f32, ih: f32, pos: (LengthPct, LengthPct)) -> (Rect, Rect) {
    // Top-left of the intrinsic-size image inside the box.
    let off_x = pos.0.resolve(cb.width - iw);
    let off_y = pos.1.resolve(cb.height - ih);
    let (dx, sx, dw) = intersect_axis(cb.x, cb.width, off_x, iw);
    let (dy, sy, dh) = intersect_axis(cb.y, cb.height, off_y, ih);
    (
        Rect {
            x: dx,
            y: dy,
            width: dw,
            height: dh,
        },
        Rect {
            x: sx,
            y: sy,
            width: dw,
            height: dh,
        },
    )
}

/// Intersect a 1:1-placed image span with the box span on one axis. The image's
/// box-relative start is `off` and its length is `len`; the box starts at
/// `box_start` with length `box_len`. Returns `(dest_start, src_start, span)`:
/// the device-space dest position, the source-pixel offset into the image, and
/// the visible length (0 if disjoint).
fn intersect_axis(box_start: f32, box_len: f32, off: f32, len: f32) -> (f32, f32, f32) {
    // Visible range in box-relative coords: [max(0,off), min(box_len, off+len)).
    let vis_start = off.max(0.0);
    let vis_end = (off + len).min(box_len);
    let span = (vis_end - vis_start).max(0.0);
    let dest_start = box_start + vis_start;
    // Source offset: how far into the image the visible part begins.
    let src_start = (vis_start - off).max(0.0);
    (dest_start, src_start, span)
}

// --- E9-M1: inline SVG shape flattening ---

/// Flatten an `<svg>` box's DOM subtree into self-contained `SvgShape`/text
/// commands (E9-M1 §5.3, extended E9-M3). Computes the viewBox→box transform,
/// collects the gradient registry once, then recursively walks the svg DOM
/// threading the accumulated transform + inherited paint context (§1.1).
fn emit_svg(
    b: &LayoutBox,
    styled: &StyledTree,
    fonts: &FontDb,
    images: &ImageStore, // E55-M1: SVG `<image>` blits decoded pixels
    doc: &Document,
    out: &mut Vec<PaintCmd>,
) {
    let dest = b.dimensions().content;
    let id = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];
    let drawn = paint_svg(doc, styled, fonts, images, b.style.node(), dest, id, out);
    if !b.overflow(styled).visible() {
        clip_svg(out, drawn, dest, [1.0, 0.0, 0.0, 1.0, 0.0, 0.0]);
    }
}

/// Flatten the SVG file `svg` of an image into `out`, mapping its viewBox onto
/// the device-space `dest` rect (E15-M3).
pub(crate) fn emit_svg_into(
    svg: &ParsedSvg,
    fonts: &FontDb,
    images: &ImageStore, // E55-M1: SVG `<image>` blits decoded pixels
    dest: Rect,
    out: &mut Vec<PaintCmd>,
) {
    emit_svg_at(svg, fonts, images, dest, [1.0, 0.0, 0.0, 1.0, 0.0, 0.0], out);
}

/// E138-M7: the same, `dest` in the space of the matrix `m`.
pub(crate) fn emit_svg_at(
    svg: &ParsedSvg,
    fonts: &FontDb,
    images: &ImageStore,
    dest: Rect,
    m: [f32; 6],
    out: &mut Vec<PaintCmd>,
) {
    // E137-M1: in its own styles; the node ids are not those of the page.
    let drawn = paint_svg(&svg.doc, &svg.styled, fonts, images, svg.svg_id, dest, m, out);
    clip_svg(out, drawn, dest, m);
}

/// Flatten the `<svg>` element `svg_id` of `doc` into `out` (E9-M1 §5.3), not
/// clipped to `dest`: where in `out` it starts.
#[allow(clippy::too_many_arguments)]
pub(crate) fn paint_svg(
    doc: &Document,
    styled: &StyledTree,
    fonts: &FontDb,
    images: &ImageStore,
    svg_id: NodeId,
    dest: Rect,
    m: [f32; 6],
    out: &mut Vec<PaintCmd>,
) -> usize {
    let from = out.len();
    let Some((root_t, _inside)) = svg_viewport::enter(doc, svg_id, dest) else { return from };
    let t = to_transform(m).pre_concat(to_transform(root_t));
    let root_t = [t.sx, t.ky, t.kx, t.sy, t.tx, t.ty];
    let grads = collect_gradients(doc, styled, svg_id);
    let ctx = SvgCtx::of(doc, styled, svg_id); // E137-M1: also from the HTML around it
    for child in doc.children(svg_id) {
        walk_svg(doc, styled, fonts, images, child, root_t, &ctx, &grads, 0, out); // E38-M1
    }
    from
}

/// E108-M9: clip what `out` has from `from` on to the viewport `rect` under the
/// matrix `m`, if it reaches out of it.
fn clip_svg(out: &mut Vec<PaintCmd>, from: usize, rect: Rect, m: [f32; 6]) {
    let Some(b) = svg_cmds_bounds(&out[from..]) else { return };
    let to = transformed_bounds(m, rect);
    let e = 0.01;
    let within = b.x >= to.x - e
        && b.y >= to.y - e
        && b.x + b.width <= to.x + to.width + e
        && b.y + b.height <= to.y + to.height + e;
    if !within {
        out.insert(from, PaintCmd::PushSvgClip { geoms: vec![(rect_geom(rect), m, SvgFillRule::NonZero)] });
        out.push(PaintCmd::PopClip);
    }
}

fn rect_geom(r: Rect) -> SvgGeom {
    SvgGeom::Rect { x: r.x, y: r.y, w: r.width, h: r.height, rx: 0.0, ry: 0.0 }
}

/// E108-M9: the children of the `<svg>` or `<symbol>` `id` in the viewport `rect`
/// it makes in the user space `eff`.
#[allow(clippy::too_many_arguments)]
fn walk_svg_viewport(
    doc: &Document,
    styled: &StyledTree,
    fonts: &FontDb,
    images: &ImageStore,
    id: NodeId,
    rect: Rect,
    eff: [f32; 6],
    ctx: &SvgCtx,
    grads: &GradientRegistry,
    depth: usize,
    out: &mut Vec<PaintCmd>,
) {
    if styled.get(id).is_some_and(|s| s.display == starfish_style::Display::None) {
        return; // E137-M5: the `<symbol>` of a `<use>`
    }
    let Some((m, _inside)) = svg_viewport::enter(doc, id, rect) else { return };
    let t = to_transform(eff).pre_concat(to_transform(m));
    let t = [t.sx, t.ky, t.kx, t.sy, t.tx, t.ty];
    let child_ctx = ctx.inherit(doc, styled, id);
    let from = out.len();
    let clips = svg_overflow(doc, id).as_deref() != Some("visible");
    let walk = || {
        for c in doc.children(id) {
            walk_svg(doc, styled, fonts, images, c, t, &child_ctx, grads, depth, out);
        }
    };
    crate::svg_hit::within(walk, |a| {
        if clips {
            a.clip(&[(rect_geom(rect), eff, SvgFillRule::NonZero)]);
        }
    });
    if clips {
        clip_svg(out, from, rect, eff);
    }
}

/// The `overflow` of the viewport of `id`.
fn svg_overflow(doc: &Document, id: NodeId) -> Option<String> {
    svg_style_prop(doc.get_attribute(id, "style"), "overflow")
        .or_else(|| doc.get_attribute(id, "overflow").map(str::to_string))
}

#[cfg(test)]
thread_local! {
    /// (tests) How many boxes of containers were measured.
    static MEASURED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

type Measured = std::collections::HashMap<(NodeId, [u32; 2]), Rect>;

/// Inherited presentation context threaded down the svg walk (E9-M3 §2.1). Only
/// the cheap, common SVG-inherited paints; everything else is read per-element.
#[derive(Clone)]
struct SvgCtx {
    fill: Option<String>,
    stroke: Option<String>,
    stroke_width: Option<String>,
    /// The other inherited stroke properties (E74-M2), indexed like
    /// `SVG_INHERITED_STROKE`.
    stroke_extra: [Option<String>; SVG_INHERITED_STROKE.len()],
    /// E137-M3: the markers and, M4, the targets of `<use>` it is in the content
    /// of: none is drawn in itself.
    open: Vec<NodeId>,
    /// E137-M4: `context-fill` and `context-stroke`.
    context: Option<std::rc::Rc<[ContextPaint; 2]>>,
    /// E148-M7: the boxes of containers measured so far, in a viewport of a size.
    boxes: std::rc::Rc<std::cell::RefCell<Measured>>,
}

/// E137-M4: the paint of the shape a marker is on, or of a `<use>`, for the
/// content of the marker or the instance (SVG 2 §13.2): a value other than a
/// `context-` one, and the box and user space (to device) a paint server is in.
#[derive(Clone)]
struct ContextPaint {
    value: String,
    bbox: Rect,
    space: [f32; 6],
}

/// Stroke properties that cascade from an ancestor `<g>`/`<svg>` beyond
/// `stroke`/`stroke-width` (E74-M2; all are `inherited: yes` in SVG), plus
/// `paint-order` (E74-M3, also inherited).
const SVG_INHERITED_STROKE: [&str; 13] = [
    "stroke-linecap",
    "stroke-linejoin",
    "stroke-miterlimit",
    "stroke-dasharray",
    "stroke-dashoffset",
    "stroke-opacity",
    "paint-order",
    "marker-start", // E137-M3
    "marker-mid",
    "marker-end",
    "fill-opacity", // E137-M5
    "fill-rule",
    "text-anchor",
];

impl SvgCtx {
    fn root() -> Self {
        SvgCtx {
            fill: None,
            stroke: None,
            stroke_width: None,
            stroke_extra: Default::default(),
            open: Vec::new(),
            context: None,
            boxes: Default::default(),
        }
    }

    /// E108-M9: what the children of `id` inherit: the content of a pattern,
    /// mask or marker has it from there, not from what refers to it.
    fn of(doc: &Document, styled: &StyledTree, id: NodeId) -> Self {
        let outer = doc.parent(id).map_or_else(SvgCtx::root, |p| SvgCtx::of(doc, styled, p));
        outer.inherit(doc, styled, id)
    }

    /// E137-M4: the paint `v` stands for; `None`: it is not a `context-` one.
    fn context_paint(&self, v: &str) -> Option<ContextPaint> {
        let i = ["context-fill", "context-stroke"].iter().position(|k| v.eq_ignore_ascii_case(k))?;
        let paint = self.context.as_ref().map(|c| c[i].clone());
        // `none` out of a context.
        let none = || ContextPaint { value: "none".into(), bbox: Rect::default(), space: [0.0; 6] };
        Some(paint.unwrap_or_else(none))
    }

    /// E137-M4: the context for what `id` instantiates, in its user space `space`;
    /// `bbox` measures it (just for a paint server).
    fn context_of(
        &self,
        doc: &Document,
        styled: &StyledTree,
        id: NodeId,
        space: [f32; 6],
        bbox: impl FnOnce() -> Rect,
    ) -> Option<std::rc::Rc<[ContextPaint; 2]>> {
        let own = self.inherit(doc, styled, id);
        // One of the context around it, else its value.
        let paints = [(own.fill, "black"), (own.stroke, "none")].map(|(v, initial)| {
            let v = v.as_deref().map_or(initial, str::trim);
            // (`currentcolor` is that of the element painted.)
            self.context_paint(v).ok_or_else(|| v.to_string())
        });
        let server = |v: &String| parse_url_ref(v).is_some();
        let measured = paints.iter().any(|p| p.as_ref().is_err_and(server));
        let bbox = if measured { bbox() } else { Rect::default() };
        let paint = |value| ContextPaint { value, bbox, space };
        Some(std::rc::Rc::new(paints.map(|p| p.unwrap_or_else(paint))))
    }

    /// The inherited value of one of `SVG_INHERITED_STROKE` (E74-M2).
    fn inherited_stroke(&self, name: &str) -> Option<String> {
        let i = SVG_INHERITED_STROKE.iter().position(|n| *n == name)?;
        self.stroke_extra[i].clone()
    }

    /// A child context where each paint is this element's own attr/inline-style
    /// value if present, else the parent's (so `<g fill=red>` cascades, §2.2).
    fn inherit(&self, doc: &Document, styled: &StyledTree, id: NodeId) -> SvgCtx {
        let own = |name: &str| -> Option<String> {
            svg_prop(doc, styled, id, name)
                // `inherit` defers to the inherited context (E74 review).
                .filter(|v| !v.trim().eq_ignore_ascii_case("inherit"))
        };
        SvgCtx {
            fill: own("fill").or_else(|| self.fill.clone()),
            stroke: own("stroke").or_else(|| self.stroke.clone()),
            stroke_width: own("stroke-width").or_else(|| self.stroke_width.clone()),
            stroke_extra: std::array::from_fn(|i| {
                own(SVG_INHERITED_STROKE[i]).or_else(|| self.stroke_extra[i].clone())
            }),
            open: self.open.clone(),
            context: self.context.clone(),
            boxes: self.boxes.clone(),
        }
    }
}

/// Recursively walk one svg DOM node, painting shapes/text with the effective
/// transform (E9-M3 §2.2). `<g>`/`<svg>`/`<a>` recurse with the composed
/// transform + inherited context; `<defs>`/gradients/metadata paint nothing.
#[allow(clippy::too_many_arguments)]
fn walk_svg(
    doc: &Document,
    styled: &StyledTree,
    fonts: &FontDb,
    images: &ImageStore, // E55-M1: SVG `<image>` blits decoded pixels
    id: NodeId,
    parent_t: [f32; 6],
    ctx: &SvgCtx,
    grads: &GradientRegistry,
    depth: usize, // E38-M1: <use> expansion depth, bounded against cycles
    out: &mut Vec<PaintCmd>,
) {
    let Some(tag) = doc.tag_name(id) else { return }; // skip text/comment nodes
    if styled.get(id).is_some_and(|s| s.display == starfish_style::Display::None) {
        return; // E137-M1
    }
    let eff = svg_space(doc, styled, id, parent_t, || {
        // A container's box is around what it paints.
        let size = ["width", "height"].map(|name| percent(doc, id, name, "100%").to_bits());
        if let Some(b) = ctx.boxes.borrow().get(&(id, size)) {
            return *b;
        }
        let bounds = || {
            let black = || {
                ContextPaint { value: "black".into(), bbox: Rect::default(), space: UNIT }
            };
            let mut cmds = Vec::new();
            #[cfg(test)]
            MEASURED.set(MEASURED.get() + 1);
            if depth < SVG_USE_DEPTH_CAP {
                let ctx = SvgCtx { context: Some([black(), black()].into()), ..ctx.clone() };
                walk_svg_unclipped(
                    doc, styled, fonts, images, id, tag, UNIT, &ctx, grads, depth, &mut cmds,
                );
            }
            svg_cmds_bounds(&cmds)
        };
        let shape = build_geom(doc, styled, id).map(|g| geom_bbox(&g));
        let b = shape.or_else(|| crate::svg_hit::aside(bounds)).unwrap_or_default();
        ctx.boxes.borrow_mut().insert((id, size), b);
        b
    });
    // E55-M3: `filter="url(#f)"` (feGaussianBlur) and `mask="url(#m)"` bracket the
    // WHOLE element (its clip-path + paint) in an offscreen layer. `mask`/`filter`
    // themselves are defs (handled in the render-nothing arm) and are never their
    // own bracket targets. Filter wraps the mask layer (filter applies first, then
    // the mask multiplies — matching the CSS layer order).
    // (E156-M3: what is hit is not what a mask or a filter makes of it.)
    if tag != "mask" && tag != "filter" && tag != "clipPath" && !crate::svg_hit::collecting() {
        // E100-M2: the referenced `<filter>`; a lone blur keeps the E55-M3
        // blur layer, any other graph paints the element into `inner` first
        // (its bounding box places the filter region).
        // E104-M5: without `svg-filters` the element paints unfiltered.
        let filter = svg_filter_of(doc, id).filter(|_| cfg!(feature = "svg-filters"));
        let blur = filter.and_then(|f| svg_filter_blur(doc, f));
        let mask_cmds = svg_mask_cmds(doc, styled, fonts, images, id, eff, grads, depth);
        if filter.is_some() || mask_cmds.is_some() {
            let graph = filter.filter(|_| blur.is_none());
            let mut inner = Vec::new();
            let out_ = &mut *out;
            let out: &mut Vec<PaintCmd> = if graph.is_some() {
                &mut inner
            } else {
                &mut *out_
            };
            if let Some(stddev) = blur {
                out.push(PaintCmd::PushLayer {
                    opacity: 1.0,
                    filter: vec![FilterFn::Blur(stddev)],
                    blend: BlendMode::Normal,
                    mask: None,
                });
            }
            let has_mask = mask_cmds.is_some();
            if let Some(mc) = mask_cmds {
                out.push(PaintCmd::PushSvgMask { mask_cmds: mc });
            }
            walk_svg_clipped(doc, styled, fonts, images, id, tag, eff, ctx, grads, depth, out);
            // Pop innermost-first: mask layer (PopLayer), then filter layer.
            if has_mask {
                out.push(PaintCmd::PopLayer);
            }
            if blur.is_some() {
                out.push(PaintCmd::PopLayer);
            }
            if let Some(f) = graph {
                let mut element = |n: NodeId| {
                    let mut v = Vec::new();
                    // An feImage cycle through this element stays bounded.
                    if depth < SVG_USE_DEPTH_CAP {
                        walk_svg(
                            doc,
                            styled,
                            fonts,
                            images,
                            n,
                            eff,
                            ctx,
                            grads,
                            depth + 8,
                            &mut v,
                        );
                    }
                    v
                };
                svg_filter_bracket(doc, images, id, f, eff, inner, &mut element, out_);
            }
            return;
        }
    }
    walk_svg_clipped(doc, styled, fonts, images, id, tag, eff, ctx, grads, depth, out);
}

/// E100-M2: bracket `inner` (an SVG element's painting, `eff` its user to
/// device matrix) with `<filter>` `f`. An element that paints nothing, or
/// whose filter region is empty, renders nothing.
#[allow(clippy::too_many_arguments)]
fn svg_filter_bracket(
    doc: &Document,
    images: &ImageStore,
    id: NodeId,
    f: NodeId,
    eff: [f32; 6],
    inner: Vec<PaintCmd>,
    element: &mut dyn FnMut(NodeId) -> Vec<PaintCmd>,
    out: &mut Vec<PaintCmd>,
) {
    let Some(dev) = svg_cmds_bounds(&inner) else {
        return;
    };
    let bbox = match to_transform(eff).invert() {
        Some(i) => transformed_bounds([i.sx, i.ky, i.kx, i.sy, i.tx, i.ty], dev),
        None => return,
    };
    let target = crate::svg_filter::Target {
        bbox,
        m: eff,
        viewport: crate::svg_filter::viewport(doc, id),
    };
    if let Some(sf) = crate::svg_filter::resolve(doc, f, &target, images, element) {
        out.push(PaintCmd::PushSvgFilter {
            filter: Box::new(sf),
        });
        out.extend(inner);
        out.push(PaintCmd::PopLayer);
    }
}

/// E100-M2: the device-space bounds of SVG paint commands (shapes, images,
/// text); `None` when they paint nothing.
// shortcut: a text run's box is estimated (0.6em per char, 1.2em high);
// measure the glyphs if filtered SVG text with objectBoundingBox regions
// looks off.
fn svg_cmds_bounds(cmds: &[PaintCmd]) -> Option<Rect> {
    let id = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];
    let mut stack: Vec<[f32; 6]> = vec![id];
    let mut acc: Option<Rect> = None;
    for c in cmds {
        let top = stack.last().copied().unwrap_or(id);
        let cat = |m: [f32; 6]| {
            let t = to_transform(top).pre_concat(to_transform(m));
            [t.sx, t.ky, t.kx, t.sy, t.tx, t.ty]
        };
        let r = match c {
            PaintCmd::PushTransform { matrix } => {
                stack.push(cat(*matrix));
                continue;
            }
            PaintCmd::PopTransform => {
                stack.pop();
                continue;
            }
            PaintCmd::SvgShape {
                transform, bbox, ..
            } => transformed_bounds(cat(*transform), *bbox),
            PaintCmd::ImageBlit { dest, .. } => transformed_bounds(top, *dest),
            PaintCmd::GlyphRun {
                origin,
                text,
                font_size,
                ..
            } => transformed_bounds(
                top,
                Rect {
                    x: origin.0,
                    y: origin.1,
                    width: text.chars().count() as f32 * font_size * 0.6,
                    height: font_size * 1.2,
                },
            ),
            _ => continue,
        };
        acc = Some(match acc {
            None => r,
            Some(a) => {
                let (x0, y0) = (a.x.min(r.x), a.y.min(r.y));
                let x1 = (a.x + a.width).max(r.x + r.width);
                let y1 = (a.y + a.height).max(r.y + r.height);
                Rect {
                    x: x0,
                    y: y0,
                    width: x1 - x0,
                    height: y1 - y0,
                }
            }
        });
    }
    acc
}

/// E38-M3 + E55-M3: apply `clip-path` (if any), then walk the element. Factored
/// out of `walk_svg` so the E55-M3 `mask`/`filter` bracket can wrap the clip too.
#[allow(clippy::too_many_arguments)]
fn walk_svg_clipped(
    doc: &Document,
    styled: &StyledTree,
    fonts: &FontDb,
    images: &ImageStore,
    id: NodeId,
    tag: &str,
    eff: [f32; 6],
    ctx: &SvgCtx,
    grads: &GradientRegistry,
    depth: usize,
    out: &mut Vec<PaintCmd>,
) {
    // E38-M3: a `<clipPath>` directly walked paints nothing (handled in the
    // render-nothing arm below); but a referencing element with
    // `clip-path="url(#cp)"` is clipped to the union of cp's child shapes.
    // `clipPath` itself is excluded so its own children are never clip targets.
    if tag != "clipPath" {
        if let Some(geoms) = svg_clip_geoms(doc, styled, id, eff) {
            if crate::svg_hit::collecting() {
                let walk = || walk_svg_unclipped(doc, styled, fonts, images, id, tag, eff, ctx, grads, depth, out);
                return crate::svg_hit::within(walk, |a| a.clip(&geoms));
            }
            out.push(PaintCmd::PushSvgClip { geoms });
            walk_svg_unclipped(doc, styled, fonts, images, id, tag, eff, ctx, grads, depth, out);
            out.push(PaintCmd::PopClip);
            return;
        }
    }
    walk_svg_unclipped(doc, styled, fonts, images, id, tag, eff, ctx, grads, depth, out);
}

/// E38-M3: the body of `walk_svg` after `clip-path` handling — dispatches one
/// element by `tag` with its already-computed effective transform `eff`.
#[allow(clippy::too_many_arguments)]
fn walk_svg_unclipped(
    doc: &Document,
    styled: &StyledTree,
    fonts: &FontDb,
    images: &ImageStore, // E55-M1: SVG `<image>` blits decoded pixels
    id: NodeId,
    tag: &str,
    eff: [f32; 6],
    ctx: &SvgCtx,
    grads: &GradientRegistry,
    depth: usize,
    out: &mut Vec<PaintCmd>,
) {
    match tag {
        "svg" => {
            let side = |name| attr_opt_f(doc, styled, id, name);
            let size = |name| side(name).unwrap_or_else(|| percent(doc, id, name, "100%"));
            let (x, y) = (attr_f(doc, styled, id, "x"), attr_f(doc, styled, id, "y"));
            let rect = Rect { x, y, width: size("width"), height: size("height") };
            walk_svg_viewport(doc, styled, fonts, images, id, rect, eff, ctx, grads, depth, out);
        }
        "g" | "a" | "switch" => {
            let child_ctx = ctx.inherit(doc, styled, id);
            // E148-M4: just the first of a `<switch>` (SVG 2 §5.8).
            // shortcut: whichever language `systemLanguage` asks for but an empty
            // one; compare it with the user's when a page offers several.
            let picks = |c: &NodeId| {
                doc.tag_name(*c).is_some() && doc.get_attribute(*c, "systemLanguage") != Some("")
            };
            let mut inside = doc.children(id);
            if tag == "switch" {
                inside = inside.into_iter().find(picks).into_iter().collect();
            }
            for c in inside {
                walk_svg(doc, styled, fonts, images, c, eff, &child_ctx, grads, depth, out);
            }
        }
        "use" => {
            let walk = || walk_svg_use(doc, styled, fonts, images, id, eff, ctx, grads, depth, out); // E38-M1
            crate::svg_hit::within(walk, |a| a.of(id));
        }
        "image" | "text" if crate::svg_hit::collecting() => {
            let size = |name| attr_f(doc, styled, id, name);
            let image = || Rect { x: size("x"), y: size("y"), width: size("width"), height: size("height") };
            let rect = if tag == "image" { Some(image()) } else { svg_text_box(doc, styled, fonts, id, ctx) };
            // SVG 2 §16.5.1: all of a cell of text is hit when any of it would be.
            let any = crate::svg_hit::takes(styled, id, (true, false));
            let rule = (any.0 || any.1).then_some(SvgFillRule::NonZero);
            if let Some(r) = rect {
                crate::svg_hit::add(id, &rect_geom(r), eff, (rule, None));
            }
        }
        // E55-M1: <image href x y width height> blits a decoded raster (or an
        // already-parsed SVG file) into the local (x,y,w,h) rect, bracketed by the
        // element's effective SVG transform.
        "image" => emit_svg_image(doc, styled, fonts, images, id, eff, out),
        // E38-M1: <symbol> is a template; rendered only via <use>, never directly.
        // E38-M2: <pattern> is a fill template; painted only via fill="url(#id)".
        // E38-M3: a directly-walked <clipPath> paints nothing (it's a clip
        // template, used only via clip-path="url(#id)").
        // E55-M2: a directly-walked <marker> paints nothing (it's a vertex
        // template, used only via marker-start/-mid/-end / the `marker` shorthand).
        // E55-M3: a directly-walked <mask>/<filter> paints nothing — they are
        // defs-like templates, applied only via mask="url(#m)" / filter="url(#f)".
        "defs" | "symbol" | "pattern" | "clipPath" | "marker" | "mask" | "filter"
        | "linearGradient" | "radialGradient" | "stop" | "title" | "desc"
        | "metadata" => {}
        "text" => emit_svg_text(doc, styled, fonts, id, eff, ctx, grads, false, out),
        _ => {
            if crate::svg_hit::collecting() {
                return svg_shape_area(doc, styled, id, eff, ctx, grads);
            }
            // E38-M2: a shape filled by a <pattern> tiles the pattern's children
            // across (clipped to) the shape's bbox; otherwise the normal path.
            let from = out.len();
            if !walk_svg_pattern_fill(doc, styled, fonts, images, id, eff, ctx, grads, depth, out) {
                out.extend(build_shape(doc, styled, id, eff, ctx, grads));
            }
            // E55-M2: paint vertex markers (marker-start/-end / `marker`) AFTER
            // the shape, oriented by the path tangent (`orient="auto"`).
            let at = out.len();
            emit_svg_markers(doc, styled, fonts, images, id, eff, ctx, grads, depth, out);
            // E137-M3: unless `paint-order` has them before it or within.
            let order = svg_prop(doc, styled, id, "paint-order").filter(|v| v != "inherit");
            let order = order.or_else(|| ctx.inherited_stroke("paint-order")).unwrap_or_default();
            if at == out.len() || at == from {
                return;
            }
            match paint_order(&order.to_ascii_lowercase()) {
                ["markers", ..] => out[from..].rotate_left(at - from),
                [_, "markers", _] => {
                    let mut over = out[at - 1].clone();
                    if let (
                        PaintCmd::SvgShape { fill: f0, stroke: s0, stroke_style, .. },
                        PaintCmd::SvgShape { fill: f1, stroke: s1, .. },
                    ) = (&mut out[at - 1], &mut over)
                    {
                        if stroke_style.stroke_first {
                            (*f0, *s1) = (None, None);
                        } else {
                            (*s0, *f1) = (None, None);
                        }
                        out.push(over);
                    }
                }
                _ => {}
            }
        }
    }
}

/// E38-M1: max `<use>`-expansion depth, bounding cycles (use → target → use → …).
const SVG_USE_DEPTH_CAP: usize = 32;

/// E38-M1: instantiate a `<use href="#id" x y>`. `use_t` is the use element's
/// effective matrix (parent · its `transform`); we further translate the instance
/// by the use's `x`/`y`. If the target is a `<symbol>`/`<svg>` template, its
/// CHILDREN are walked; otherwise the target element itself. Bounded by `depth`.
#[allow(clippy::too_many_arguments)]
fn walk_svg_use(
    doc: &Document,
    styled: &StyledTree,
    fonts: &FontDb,
    images: &ImageStore, // E55-M1: SVG `<image>` blits decoded pixels
    id: NodeId,
    use_t: [f32; 6],
    ctx: &SvgCtx,
    grads: &GradientRegistry,
    depth: usize,
    out: &mut Vec<PaintCmd>,
) {
    if depth >= SVG_USE_DEPTH_CAP {
        return; // cycle guard
    }
    let href = doc
        .get_attribute(id, "href")
        .or_else(|| doc.get_attribute(id, "xlink:href"));
    let Some(href) = href else { return };
    let target_id = href.strip_prefix('#').unwrap_or(href);
    let target = svg_find_by_id(doc, target_id).filter(|t| !ctx.open.contains(t));
    let Some(target) = target else { return };
    // The instance is translated by x/y after the use's own transform (SVG: a
    // `<use>` is `transform · translate(x,y)`).
    let (x, y) = (attr_f(doc, styled, id, "x"), attr_f(doc, styled, id, "y"));
    let inst_t = to_transform(use_t).pre_concat(Transform::from_translate(x, y));
    let inst_t = [inst_t.sx, inst_t.ky, inst_t.kx, inst_t.sy, inst_t.tx, inst_t.ty];
    // fill/stroke set on the <use> cascade into the instance.
    let mut child_ctx = ctx.inherit(doc, styled, id);
    // E137-M4: a box to measure is that of the content, all of it painted.
    child_ctx.open.push(target);
    child_ctx.context = ctx.context_of(doc, styled, id, use_t, || {
        let black = || ContextPaint { value: "black".into(), bbox: Rect::default(), space: use_t };
        let mut all = SvgCtx { context: Some([black(), black()].into()), ..ctx.clone() };
        all.open.push(target);
        let mut cmds = Vec::new();
        let node = doc.tag_name(target).filter(|t| !matches!(*t, "symbol" | "svg")).map(|_| target);
        crate::svg_hit::aside(|| {
            for n in node.map_or_else(|| doc.children(target), |n| vec![n]) {
                // (+ 8: a long chain of these ends soon.)
                walk_svg(doc, styled, fonts, images, n, inst_t, &all, grads, depth + 8, &mut cmds);
            }
        });
        let back = to_transform(use_t).invert();
        let bounds = svg_cmds_bounds(&cmds).zip(back);
        bounds.map_or(Rect::default(), |(b, t)| {
            transformed_bounds([t.sx, t.ky, t.kx, t.sy, t.tx, t.ty], b)
        })
    });
    match doc.tag_name(target) {
        Some("symbol" | "svg") => {
            // As large as the `<use>` says, else the template.
            let size = |name| {
                let own = attr_opt_f(doc, styled, id, name)
                    .or_else(|| attr_opt_f(doc, styled, target, name));
                own.unwrap_or_else(|| percent(doc, id, name, "100%"))
            };
            let rect = Rect { x: 0.0, y: 0.0, width: size("width"), height: size("height") };
            walk_svg_viewport(doc, styled, fonts, images, target, rect, inst_t, &child_ctx, grads, depth + 1, out);
        }
        Some(_) => {
            walk_svg(
                doc,
                styled,
                fonts,
                images,
                target,
                inst_t,
                &child_ctx,
                grads,
                depth + 1,
                out,
            );
        }
        None => {}
    }
}

/// E38-M1: DFS the whole document for an element whose `id` attribute equals
/// `target_id` (SVG ids are document-unique in practice). `None` if absent.
fn svg_find_by_id(doc: &Document, target_id: &str) -> Option<NodeId> {
    fn rec(doc: &Document, id: NodeId, target: &str) -> Option<NodeId> {
        if doc.get_attribute(id, "id") == Some(target) {
            return Some(id);
        }
        for c in doc.children(id) {
            if let Some(found) = rec(doc, c, target) {
                return Some(found);
            }
        }
        None
    }
    rec(doc, doc.root(), target_id)
}

/// E38-M2: max tile count per axis for a `<pattern>` fill (mirrors the
/// background-tiling cap so a tiny tile over a huge bbox can't explode).
const SVG_PATTERN_MAX_TILES_PER_AXIS: usize = 4096;

/// E38-M2: if shape `id`'s resolved `fill` is `url(#p)` where `#p` is a
/// `<pattern>` and the shape's user-space bounding box is cheaply computable
/// (rect/circle/ellipse — MVP), tile the pattern's children across the bbox
/// clipped to it, returning `true` (the caller then skips `build_shape`). Any
/// other case returns `false` so the normal solid/gradient/none path runs
/// unchanged (byte-identical).
// shortcut: a pattern has no `href` to another one; follow it when a page
// shares tiles that way.
#[allow(clippy::too_many_arguments)]
fn walk_svg_pattern_fill(
    doc: &Document,
    styled: &StyledTree,
    fonts: &FontDb,
    images: &ImageStore, // E55-M1: SVG `<image>` blits decoded pixels
    id: NodeId,
    eff: [f32; 6],
    ctx: &SvgCtx,
    grads: &GradientRegistry,
    depth: usize,
    out: &mut Vec<PaintCmd>,
) -> bool {
    if depth >= SVG_USE_DEPTH_CAP {
        return false; // recursion guard (pattern child referencing the shape, etc.)
    }
    // Resolve `fill` like resolve_paints: own style/attr, then inherited ctx.
    let fill_v = svg_prop(doc, styled, id, "fill")
        .filter(|v| v != "inherit")
        .or_else(|| ctx.fill.clone());
    let Some(fill_v) = fill_v else { return false };
    // E137-M4: one of the context lies as it does there.
    let context = ctx.context_paint(fill_v.trim());
    let fill_v = context.as_ref().map_or(fill_v.as_str(), |c| c.value.as_str());
    let Some(pat_id) = parse_url_ref(fill_v.trim()) else {
        return false;
    };
    let Some(pat) = svg_find_by_id(doc, pat_id) else {
        return false;
    };
    if doc.tag_name(pat) != Some("pattern") {
        return false; // url(#…) to a gradient/etc. → normal path resolves it
    }
    let Some(geom) = build_geom(doc, styled, id) else { return false };
    let bbox = geom_bbox(&geom);
    if matches!(geom, SvgGeom::Line { .. }) || bbox.width <= 0.0 || bbox.height <= 0.0 {
        return false;
    }
    // What the tiles cover, in the user space `space` they are in.
    let (mut covered, mut space) = (bbox, eff);
    let mut bbox = bbox;
    if let Some(c) = &context {
        let Some(back) = to_transform(c.space).invert() else { return false };
        let t = back.pre_concat(to_transform(eff));
        covered = transformed_bounds([t.sx, t.ky, t.kx, t.sy, t.tx, t.ty], bbox);
        (bbox, space) = (c.bbox, c.space);
    }
    // patternUnits: objectBoundingBox (default) → x/y/w/h are fractions of the
    // bbox; userSpaceOnUse → absolute user-space lengths.
    let units = |name: &str, or: &str| doc.get_attribute(pat, name).unwrap_or(or) != "userSpaceOnUse";
    let side = |name: &str, of: f32| match units("patternUnits", "objectBoundingBox") {
        true => grad_coord(doc.get_attribute(pat, name), 0.0) * of,
        false => attr_f(doc, styled, pat, name),
    };
    let obb = units("patternUnits", "objectBoundingBox");
    let tile = Rect {
        x: side("x", bbox.width) + if obb { bbox.x } else { 0.0 },
        y: side("y", bbox.height) + if obb { bbox.y } else { 0.0 },
        width: side("width", bbox.width),
        height: side("height", bbox.height),
    };
    if tile.width <= 0.0 || tile.height <= 0.0 {
        return false; // degenerate tile → paint nothing for this fill
    }
    // E108-M9: the tiles that reach the shape in the space they are laid out in.
    let own = effective_transform([1.0, 0.0, 0.0, 1.0, 0.0, 0.0], doc.get_attribute(pat, "patternTransform"));
    let Some(back) = to_transform(own).invert() else { return false };
    let over = transformed_bounds([back.sx, back.ky, back.kx, back.sy, back.tx, back.ty], covered);
    let range = |from: f32, len: f32, at: f32, step: f32| {
        let first = ((from - at) / step + 1e-3).floor();
        let count = ((from + len - at) / step - first - 1e-3).ceil().max(1.0) as usize;
        (0..count.min(SVG_PATTERN_MAX_TILES_PER_AXIS)).map(move |i| at + (first + i as f32) * step)
    };
    let content = match units("patternContentUnits", "userSpaceOnUse") {
        true => Transform::from_scale(bbox.width, bbox.height),
        false => Transform::identity(),
    };
    out.push(PaintCmd::PushSvgClip { geoms: vec![(geom, eff, SvgFillRule::NonZero)] });
    let child_ctx = SvgCtx::of(doc, styled, pat);
    let space = to_transform(space).pre_concat(to_transform(own));
    for y in range(over.y, over.height, tile.y, tile.height) {
        for x in range(over.x, over.width, tile.x, tile.width) {
            let at = Rect { x, y, ..tile };
            let has_view_box = doc.get_attribute(pat, "viewBox").is_some();
            let inside = has_view_box.then(|| svg_viewport::enter(doc, pat, at)).flatten();
            let m = match &inside {
                Some((m, _)) => to_transform(*m),
                None => Transform::from_translate(x, y).pre_concat(content),
            };
            let t = space.pre_concat(m);
            let from = out.len();
            for c in doc.children(pat) {
                let t = [t.sx, t.ky, t.kx, t.sy, t.tx, t.ty];
                walk_svg(doc, styled, fonts, images, c, t, &child_ctx, grads, depth + 1, out);
            }
            clip_svg(out, from, at, [space.sx, space.ky, space.kx, space.sy, space.tx, space.ty]);
        }
    }
    out.push(PaintCmd::PopClip);
    // The stroke is over it.
    if let Some(PaintCmd::SvgShape { geom, transform, fill_rule, stroke: Some(stroke), stroke_width, stroke_cap, stroke_join, stroke_style, bbox, .. }) =
        build_shape(doc, styled, id, eff, ctx, grads)
    {
        let stroke = Some(stroke);
        out.push(PaintCmd::SvgShape { geom, transform, fill: None, fill_rule, stroke, stroke_width, stroke_cap, stroke_join, stroke_style, bbox });
    }
    true
}

/// E38-M2: device-space axis-aligned bounds of `rect` mapped through `m`
/// (a,b,c,d,e,f). Exact for axis-aligned transforms; an over-approximation for
/// rotation/skew (acceptable MVP clip).
pub(crate) fn transformed_bounds(m: [f32; 6], rect: Rect) -> Rect {
    let t = to_transform(m);
    let corners = [
        (rect.x, rect.y),
        (rect.x + rect.width, rect.y),
        (rect.x, rect.y + rect.height),
        (rect.x + rect.width, rect.y + rect.height),
    ];
    let (mut minx, mut miny) = (f32::INFINITY, f32::INFINITY);
    let (mut maxx, mut maxy) = (f32::NEG_INFINITY, f32::NEG_INFINITY);
    for (cx, cy) in corners {
        let dx = t.sx * cx + t.kx * cy + t.tx;
        let dy = t.ky * cx + t.sy * cy + t.ty;
        minx = minx.min(dx);
        miny = miny.min(dy);
        maxx = maxx.max(dx);
        maxy = maxy.max(dy);
    }
    Rect {
        x: minx,
        y: miny,
        width: maxx - minx,
        height: maxy - miny,
    }
}

/// The effective matrix `parent · parse_transform_attr(attr)` (E9-M3 §1.3).
fn effective_transform(parent: [f32; 6], attr: Option<&str>) -> [f32; 6] {
    let p = to_transform(parent);
    let m = match attr {
        Some(s) => p.pre_concat(to_transform(parse_transform_attr(s))),
        None => p,
    };
    [m.sx, m.ky, m.kx, m.sy, m.tx, m.ty]
}

const UNIT: [f32; 6] = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];

/// E148-M4: the user space of the SVG element `id` in `parent`: moved by its
/// `transform`, declared or the attribute, and by `translate`, `rotate` and `scale`
/// about its `transform-origin`. `bbox`: the box around it, in its own space.
// shortcut: `bbox` leaves out how wide the stroke is at a corner (`stroke-box`),
// and text is measured roughly.
fn svg_space(
    doc: &Document,
    styled: &StyledTree,
    id: NodeId,
    parent: [f32; 6],
    bbox: impl FnOnce() -> Rect,
) -> [f32; 6] {
    let attr = doc.get_attribute(id, "transform");
    let moved = |s: &&ComputedStyle| starfish_layout::moves_svg(s, attr.is_some());
    let Some(s) = styled.get(id).filter(moved) else { return effective_transform(parent, attr) };
    // CSS Transforms 1 §9: percentages, and the origin, are of this box.
    let bb = match s.space.as_ref().map_or(TransformBox::ViewBox, |s| s.transform_box) {
        TransformBox::ViewBox => {
            let side = |name| percent(doc, id, name, "100%");
            Rect { x: 0.0, y: 0.0, width: side("width"), height: side("height") }
        }
        TransformBox::StrokeBox | TransformBox::BorderBox => {
            let b = bbox();
            let stroked = svg_prop(doc, styled, id, "stroke").is_some_and(|v| v.trim() != "none");
            let width = if stroked {
                svg_stroke_width(doc, styled, id, &SvgCtx::root())
            } else {
                0.0
            };
            Rect {
                x: b.x - width / 2.0,
                y: b.y - width / 2.0,
                width: b.width + width,
                height: b.height + width,
            }
        }
        _ => bbox(),
    };
    let own = starfish_layout::svg_transform(s, &bb, attr.map(parse_transform_attr));
    let p = to_transform(parent).pre_concat(to_transform(own));
    [p.sx, p.ky, p.kx, p.sy, p.tx, p.ty]
}

/// `[a,b,c,d,e,f]` → tiny-skia `Transform`.
pub(crate) fn to_transform(m: [f32; 6]) -> Transform {
    Transform::from_row(m[0], m[1], m[2], m[3], m[4], m[5])
}

/// Parse an SVG `transform` attribute (a function list) into a 3×2 matrix
/// a,b,c,d,e,f (E9-M3 §1.2). List applied left-to-right (`f1·f2·…`). E148-M4: an
/// error anywhere, as an empty/absent string → identity.
fn parse_transform_attr(s: &str) -> [f32; 6] {
    let mut acc = Transform::identity();
    let mut rest = s.trim();
    while !rest.is_empty() {
        let Some((t, after)) = first_transform(rest) else { return UNIT };
        acc = acc.pre_concat(t);
        rest = after.trim_start();
        rest = rest.strip_prefix(',').map_or(rest, str::trim_start);
    }
    [acc.sx, acc.ky, acc.kx, acc.sy, acc.tx, acc.ty]
}

/// The function `s` starts with, and what comes after it.
fn first_transform(s: &str) -> Option<(Transform, &str)> {
    let (name, rest) = s.split_once('(')?;
    let (args, rest) = rest.split_once(')')?;
    let args = crate::svg_path::parse_numbers(args)?;
    Some((transform_fn_matrix(name.trim_end(), &args)?, rest))
}

/// One SVG transform function name + args → a tiny-skia `Transform` (§1.2).
/// Angles are degrees. Unknown/malformed → `None`.
fn transform_fn_matrix(name: &str, a: &[f32]) -> Option<Transform> {
    let most = match name {
        "translate" | "scale" => 2,
        "rotate" if a.len() == 1 || a.len() == 3 => 3,
        "skewX" | "skewY" => 1,
        "matrix" => 6,
        _ => return None,
    };
    if a.len() > most {
        return None;
    }
    Some(match name {
        "translate" => Transform::from_translate(*a.first()?, a.get(1).copied().unwrap_or(0.0)),
        "scale" => {
            let sx = *a.first()?;
            Transform::from_scale(sx, a.get(1).copied().unwrap_or(sx))
        }
        "rotate" => {
            let r = Transform::from_rotate(*a.first()?); // degrees
            match (a.get(1), a.get(2)) {
                (Some(&cx), Some(&cy)) => Transform::from_translate(cx, cy)
                    .pre_concat(r)
                    .pre_concat(Transform::from_translate(-cx, -cy)),
                _ => r,
            }
        }
        "skewX" => Transform::from_row(1.0, 0.0, a.first()?.to_radians().tan(), 1.0, 0.0, 0.0),
        "skewY" => Transform::from_row(1.0, a.first()?.to_radians().tan(), 0.0, 1.0, 0.0, 0.0),
        "matrix" => {
            if a.len() != 6 {
                return None;
            }
            Transform::from_row(a[0], a[1], a[2], a[3], a[4], a[5])
        }
        _ => return None,
    })
}

/// Resolved paints for a shape (E9-M1 §5.4, extended E9-M2 §5, E9-M3 §4.3).
struct Paints {
    fill: Option<SvgPaint>,
    stroke: Option<SvgPaint>,
    stroke_width: f32,
    fill_rule: SvgFillRule,
    cap: SvgLineCap,
    join: SvgLineJoin,
    stroke_style: SvgStrokeStyle,
}

/// Build the user-space `SvgGeom` for a basic-shape element, or `None` for an
/// unknown tag (`defs`/…) or a degenerate shape. (Factored from `build_shape`
/// so E38-M3 `<clipPath>` children can reuse the geometry.)
fn build_geom(doc: &Document, styled: &StyledTree, id: NodeId) -> Option<SvgGeom> {
    let tag = doc.tag_name(id)?;
    let geom = match tag {
        "rect" => {
            let (x, y) = (attr_f(doc, styled, id, "x"), attr_f(doc, styled, id, "y"));
            let w = attr_f(doc, styled, id, "width");
            let h = attr_f(doc, styled, id, "height");
            if w <= 0.0 || h <= 0.0 {
                return None;
            }
            // rx/ry: if only one is given, it mirrors the other; clamp to half.
            let rx_a = attr_opt_f(doc, styled, id, "rx");
            let ry_a = attr_opt_f(doc, styled, id, "ry");
            let (rx, ry) = match (rx_a, ry_a) {
                (Some(rx), Some(ry)) => (rx, ry),
                (Some(rx), None) => (rx, rx),
                (None, Some(ry)) => (ry, ry),
                (None, None) => (0.0, 0.0),
            };
            let rx = rx.max(0.0).min(w / 2.0);
            let ry = ry.max(0.0).min(h / 2.0);
            SvgGeom::Rect { x, y, w, h, rx, ry }
        }
        "circle" => {
            let r = attr_f(doc, styled, id, "r");
            if r <= 0.0 {
                return None;
            }
            SvgGeom::Ellipse {
                cx: attr_f(doc, styled, id, "cx"),
                cy: attr_f(doc, styled, id, "cy"),
                rx: r,
                ry: r,
            }
        }
        "ellipse" => {
            // E137-M1: a negative one is no value; without it, as the other.
            let radius = |name| attr_opt_f(doc, styled, id, name).filter(|r| *r >= 0.0);
            let rx = radius("rx").or_else(|| radius("ry")).unwrap_or(0.0);
            let ry = radius("ry").unwrap_or(rx);
            if rx <= 0.0 || ry <= 0.0 {
                return None;
            }
            SvgGeom::Ellipse {
                cx: attr_f(doc, styled, id, "cx"),
                cy: attr_f(doc, styled, id, "cy"),
                rx,
                ry,
            }
        }
        "line" => SvgGeom::Line {
            x1: attr_f(doc, styled, id, "x1"),
            y1: attr_f(doc, styled, id, "y1"),
            x2: attr_f(doc, styled, id, "x2"),
            y2: attr_f(doc, styled, id, "y2"),
        },
        "path" => {
            // E137-M1: `d` is a property too.
            let ops = crate::svg_path::parse_path_data(path_data(doc, styled, id));
            if ops.is_empty() {
                return None; // empty/missing d → nothing
            }
            SvgGeom::Path(ops)
        }
        "polygon" | "polyline" => {
            let pts = crate::svg_path::parse_points(doc.get_attribute(id, "points").unwrap_or(""));
            if pts.len() < 2 {
                return None;
            }
            SvgGeom::Path(crate::svg_path::points_to_ops(&pts, tag == "polygon"))
        }
        _ => return None, // unknown / unsupported tag (M3)
    };
    Some(geom)
}

/// The path data of a `<path>`.
fn path_data<'a>(doc: &'a Document, styled: &'a StyledTree, id: NodeId) -> &'a str {
    match styled.get(id).and_then(|s| s.svg_property("d")) {
        Some(SvgValue::Text(d)) => d,
        _ => doc.get_attribute(id, "d").unwrap_or(""),
    }
}

/// E38-M3: if element `id` has `clip-path="url(#cp)"` (attribute or
/// `style="clip-path:url(#cp)"`) and `#cp` is a `<clipPath>` with usable child
/// shapes, collect each child's `(SvgGeom, eff_transform)`. `eff_transform` is
/// the referencing element's effective transform (clipPathUnits defaults to
/// userSpaceOnUse → the clip shapes share the referencing element's user space).
/// Returns `None` (paint unclipped) if there's no `clip-path`, `#cp` is missing/
/// not a clipPath, or it has no usable shapes — graceful degradation.
fn svg_clip_geoms(
    doc: &Document,
    styled: &StyledTree,
    id: NodeId,
    eff: [f32; 6],
) -> Option<Vec<ClipGeom>> {
    let cp_v = svg_style_prop(doc.get_attribute(id, "style"), "clip-path")
        .or_else(|| doc.get_attribute(id, "clip-path").map(str::to_string))?;
    let cp_id = parse_url_ref(cp_v.trim())?;
    clip_geoms(doc, styled, svg_find_by_id(doc, cp_id)?, eff)
}

/// E138-M3: the same for `clip-path: url(#id)` on a box: its user space starts
/// at the corner of `rect`, its reference box (CSS Masking 1 §5.1).
fn box_clip_geoms(
    doc: &Document,
    styled: &StyledTree,
    url: &str,
    rect: Rect,
) -> Option<Vec<ClipGeom>> {
    let cp = svg_find_by_id(doc, url.strip_prefix('#')?)?;
    let of_box = doc.get_attribute(cp, "clipPathUnits") == Some("objectBoundingBox");
    let (w, h) = if of_box { (rect.width, rect.height) } else { (1.0, 1.0) };
    clip_geoms(doc, styled, cp, [w, 0.0, 0.0, h, rect.x, rect.y])
}

/// What `cp`, if a `<clipPath>`, has in it, in the space `eff`.
// shortcut: no `<text>`, no `<use>` and no `clip-path` of its own; add them when
// a page clips with one.
fn clip_geoms(
    doc: &Document,
    styled: &StyledTree,
    cp: NodeId,
    eff: [f32; 6],
) -> Option<Vec<ClipGeom>> {
    if doc.tag_name(cp) != Some("clipPath") {
        return None;
    }
    let set = |id, name: &str| {
        let own = svg_style_prop(doc.get_attribute(id, "style"), name);
        own.or_else(|| doc.get_attribute(id, name).map(str::to_string))
    };
    let eff = svg_space(doc, styled, cp, eff, Rect::default);
    let mut geoms = Vec::new();
    for c in doc.children(cp) {
        if let Some(geom) = build_geom(doc, styled, c) {
            // Each clip child may carry its own `transform` (composed onto the
            // referencing element's effective user→device matrix).
            let ct = svg_space(doc, styled, c, eff, || geom_bbox(&geom));
            let rule = match set(c, "clip-rule").or_else(|| set(cp, "clip-rule")) {
                Some(r) if r.trim() == "evenodd" => SvgFillRule::EvenOdd,
                _ => SvgFillRule::NonZero,
            };
            geoms.push((geom, ct, rule));
        }
    }
    if geoms.is_empty() {
        None
    } else {
        Some(geoms)
    }
}

/// E55-M3 / E100-M2: the `<filter>` element `id` references with
/// `filter="url(#f)"` (attribute or `style="filter:url(#f)"`); `None` when
/// there is none or `#f` is missing / not a `<filter>` (no filter applies).
fn svg_filter_of(doc: &Document, id: NodeId) -> Option<NodeId> {
    let f_v = svg_style_prop(doc.get_attribute(id, "style"), "filter")
        .or_else(|| doc.get_attribute(id, "filter").map(str::to_string))?;
    let f_id = parse_url_ref(f_v.trim())?;
    let f = svg_find_by_id(doc, f_id)?;
    (doc.tag_name(f) == Some("filter")).then_some(f)
}

/// E55-M3: a `<filter>` that is one plain `feGaussianBlur` (isotropic, on the
/// source, default region and units) paints as a CSS blur layer with
/// `stdDeviation` passed straight through as `FilterFn::Blur(stdDeviation)`.
/// E100-M2: any other filter runs the graph (`svg_filter_bracket`).
// shortcut: this path keeps the CSS blur's radius convention (box radius
// sigma/2, softer than the graph's spec blur) and skips the region clip;
// route it through the graph once the CSS `blur()` radius follows the spec.
fn svg_filter_blur(doc: &Document, f: NodeId) -> Option<f32> {
    use crate::svg_filter::{Edge, FilterInput, PrimitiveKind};
    let attrs = ["x", "y", "width", "height", "filterUnits", "primitiveUnits"];
    if attrs.iter().any(|a| doc.get_attribute(f, a).is_some()) {
        return None;
    }
    let graph = crate::svg_filter::FilterGraph::build(doc, f);
    match graph.primitives.as_slice() {
        [p] if p.subregion.iter().all(Option::is_none)
            && matches!(
                p.inputs.as_slice(),
                [FilterInput::Previous | FilterInput::SourceGraphic]
            ) =>
        {
            match p.kind {
                PrimitiveKind::GaussianBlur {
                    std_dev: (x, y),
                    edge: Edge::None,
                } if x == y && x > 0.0 => Some(x),
                _ => None,
            }
        }
        _ => None,
    }
}

/// E55-M3: if element `id` has `mask="url(#m)"` (attribute or `style="mask:..."`)
/// and `#m` is a `<mask>` with usable children, render those children into a flat
/// command list (in the referencing element's user space — `maskContentUnits`
/// defaults to userSpaceOnUse). On pop the rasterizer multiplies the element layer
/// by these commands' luminance × alpha (a TRUE luminance mask). `None` (no mask
/// bracket) if there's no mask, `#m` is missing/not a `<mask>`, or it produced no
/// paint — graceful degradation.
#[allow(clippy::too_many_arguments)]
fn svg_mask_cmds(
    doc: &Document,
    styled: &StyledTree,
    fonts: &FontDb,
    images: &ImageStore,
    id: NodeId,
    eff: [f32; 6],
    grads: &GradientRegistry,
    depth: usize,
) -> Option<Vec<PaintCmd>> {
    let m_v = svg_style_prop(doc.get_attribute(id, "style"), "mask")
        .or_else(|| doc.get_attribute(id, "mask").map(str::to_string))?;
    let m_id = parse_url_ref(m_v.trim())?;
    let m = svg_find_by_id(doc, m_id)?;
    if doc.tag_name(m) != Some("mask") {
        return None;
    }
    let mut cmds = Vec::new();
    let child_ctx = SvgCtx::of(doc, styled, m);
    for c in doc.children(m) {
        walk_svg(doc, styled, fonts, images, c, eff, &child_ctx, grads, depth, &mut cmds);
    }
    if cmds.is_empty() {
        None
    } else {
        Some(cmds)
    }
}

/// Build an `SvgShape` for one element child, or `None` for an unknown tag
/// (`defs`/…) or a degenerate shape. `transform` is the effective matrix (§1.3).
fn build_shape(
    doc: &Document,
    styled: &StyledTree,
    id: NodeId,
    transform: [f32; 6],
    ctx: &SvgCtx,
    grads: &GradientRegistry,
) -> Option<PaintCmd> {
    let geom = build_geom(doc, styled, id)?;

    let p = resolve_paints(doc, styled, id, transform, ctx, grads);
    // A line never fills; a shape with neither fill nor stroke paints nothing.
    let fill = if matches!(geom, SvgGeom::Line { .. }) {
        None
    } else {
        p.fill
    };
    if fill.is_none() && p.stroke.is_none() {
        return None;
    }
    let bbox = geom_bbox(&geom);
    Some(PaintCmd::SvgShape {
        geom,
        transform,
        fill,
        fill_rule: p.fill_rule,
        stroke: p.stroke,
        stroke_width: p.stroke_width,
        stroke_cap: p.cap,
        stroke_join: p.join,
        stroke_style: p.stroke_style,
        bbox,
    })
}

/// E156-M3: where the shape `id` is hit.
// shortcut: a `<pattern>` counts as no paint but for `fill` and `all`; have
// `parse_svg_paint` say that there is one when a page clicks on such a shape.
fn svg_shape_area(
    doc: &Document,
    styled: &StyledTree,
    id: NodeId,
    eff: [f32; 6],
    ctx: &SvgCtx,
    grads: &GradientRegistry,
) {
    let Some(geom) = build_geom(doc, styled, id) else { return };
    let p = resolve_paints(doc, styled, id, eff, ctx, grads);
    let line = matches!(geom, SvgGeom::Line { .. });
    let (fill, stroke) = crate::svg_hit::takes(styled, id, (p.fill.is_some(), p.stroke.is_some()));
    let stroked = || (crate::raster::svg_stroke(p.stroke_width, p.cap, p.join, &p.stroke_style), p.stroke_style.non_scaling);
    let parts = ((fill && !line).then_some(p.fill_rule), (stroke && p.stroke_width > 0.0).then(stroked));
    crate::svg_hit::add(id, &geom, eff, parts);
}

/// E156-M3: the box around the text of a `<text>`, or of an element in one, in its
/// user space.
// shortcut: along a `<textPath>` about where the glyphs are, unturned.
fn svg_text_box(doc: &Document, styled: &StyledTree, fonts: &FontDb, id: NodeId, ctx: &SvgCtx) -> Option<Rect> {
    let mut cmds = Vec::new();
    // (Drawn or not.)
    let ctx = SvgCtx { fill: None, ..ctx.clone() };
    emit_svg_text(doc, styled, fonts, id, UNIT, &ctx, &GradientRegistry::default(), true, &mut cmds);
    let runs = cmds.iter().filter_map(|c| match c {
        PaintCmd::GlyphRun { origin, text, font_size, weight, style, family, ascent, .. } => {
            let q = FontQuery {
                family,
                style: *style,
                weight: *weight,
                size: *font_size,
                letter_spacing: 0.0,
                word_spacing: 0.0,
                features: &[],
                kerning: FontKerning::Auto,
                variations: &[],
            };
            let height = ascent + fonts.line_metrics(&q).descent;
            Some(Rect { x: origin.0, y: origin.1, width: fonts.advance_width(text, &q), height })
        }
        _ => None,
    });
    runs.reduce(around)
}

/// E156-M3: [`svg_text_box`] for `getBBox`, and the length of its text.
#[cfg(feature = "js")]
pub(crate) fn svg_text_extent(doc: &Document, styled: &StyledTree, fonts: &FontDb, id: NodeId) -> Option<Rect> {
    let ctx = doc.parent(id).map_or_else(SvgCtx::root, |p| SvgCtx::of(doc, styled, p));
    svg_text_box(doc, styled, fonts, id, &ctx)
}

fn around(a: Rect, b: Rect) -> Rect {
    let (x, y) = (a.x.min(b.x), a.y.min(b.y));
    let (right, bottom) = ((a.x + a.width).max(b.x + b.width), (a.y + a.height).max(b.y + b.height));
    Rect { x, y, width: right - x, height: bottom - y }
}

/// E55-M2: a marker placement on a shape: a user-space vertex and the angle an
/// `orient="auto"` marker has there (radians).
#[derive(Debug, Clone, Copy, PartialEq)]
struct MarkerVertex {
    x: f32,
    y: f32,
    angle: f32,
}

/// E137-M3: the vertices of the path `ops`, whose segments end at `ends`, with
/// their directions (SVG 2 §13.7.2): between that of the segment before and that
/// of the one after; a closed subpath goes on from its end to its start.
fn marker_vertices(ops: &[crate::svg_path::PathOp], ends: &[usize]) -> Vec<MarkerVertex> {
    use crate::svg_path::PathOp;
    type P = (f32, f32);
    /// A point and the directions of the segments to it and from it.
    struct At(P, Option<P>, Option<P>);
    let dir = |a: P, b: P| (a != b).then_some((b.0 - a.0, b.1 - a.1));
    let mut at: Vec<At> = Vec::new();
    let (mut from, mut start) = (0, 0);
    for &end in ends {
        // `cur`: where a segment of several ops is.
        let mut cur = at.last().map_or((0.0, 0.0), |v| v.0);
        let mut to = None; // its direction at its end
        let (mut opens, mut closes) = (false, end == from);
        for op in &ops[from..end] {
            let ctrl: Vec<P> = match *op {
                PathOp::MoveTo(x, y) => {
                    cur = (x, y);
                    start = at.len();
                    at.push(At(cur, None, None));
                    opens = true;
                    continue;
                }
                PathOp::Close => {
                    closes = true;
                    continue;
                }
                PathOp::LineTo(x, y) => vec![cur, (x, y)],
                PathOp::QuadTo(a, b, x, y) => vec![cur, (a, b), (x, y)],
                PathOp::CubicTo(a, b, c, d, x, y) => vec![cur, (a, b), (c, d), (x, y)],
            };
            opens = false;
            let last = ctrl[ctrl.len() - 1];
            let first = ctrl.iter().find_map(|&p| dir(cur, p));
            to = ctrl.iter().rev().find_map(|&p| dir(p, last)).or(to);
            if let Some(v) = at.last_mut().filter(|v| cur == v.0) {
                v.2 = first; // over that of a subpath just closed
            }
            cur = last;
        }
        from = end;
        if closes {
            let Some(&At(first, _, out)) = at.get(start) else { continue };
            let last = at.len() - 1;
            // (One of no length goes on as the one before it.)
            let d = dir(at[last].0, first);
            at[last].2 = d.or(out);
            let d = d.or(at[last].1);
            at[start].1 = d;
            if at[last].0 == first && last != start {
                start = last; // it is closed already
                continue;
            }
            start = at.len();
            at.push(At(first, d, out));
        } else if !opens {
            let to = to.or(at.last().and_then(|v| v.1));
            at.push(At(cur, to, None));
        }
    }
    let angle = |v: &At| match (v.1, v.2) {
        (Some(i), Some(o)) => {
            use std::f32::consts::PI;
            let (i, o) = (i.1.atan2(i.0), o.1.atan2(o.0));
            // Halfway there; to the left where it turns back.
            i + ((o - i + PI).rem_euclid(2.0 * PI) - PI) / 2.0
        }
        (Some(d), _) | (_, Some(d)) => d.1.atan2(d.0),
        _ => 0.0,
    };
    at.iter().map(|v| MarkerVertex { x: v.0 .0, y: v.0 .1, angle: angle(v) }).collect()
}

/// E55-M2: after painting a shape, paint its markers (E137-M3: `marker-start` on
/// the first vertex, `marker-end` on the last, `marker-mid` on those between). A
/// directly-walked `<marker>` paints nothing.
#[allow(clippy::too_many_arguments)]
fn emit_svg_markers(
    doc: &Document,
    styled: &StyledTree,
    fonts: &FontDb,
    images: &ImageStore,
    id: NodeId,
    eff: [f32; 6],
    ctx: &SvgCtx,
    grads: &GradientRegistry,
    depth: usize,
    out: &mut Vec<PaintCmd>,
) {
    if depth >= SVG_USE_DEPTH_CAP {
        return; // cycle guard (a marker child could reference more markers)
    }
    let [start, mid, end] = ["marker-start", "marker-mid", "marker-end"].map(|name| {
        let v = svg_prop(doc, styled, id, name).filter(|v| v != "inherit");
        let v = v.or_else(|| ctx.inherited_stroke(name))?;
        let m = svg_find_by_id(doc, parse_url_ref(v.trim())?)?;
        (doc.tag_name(m) == Some("marker") && !ctx.open.contains(&m)).then_some(m)
    });
    if start.is_none() && mid.is_none() && end.is_none() {
        return;
    }
    // Only shapes that have path vertices carry markers.
    let (ops, ends) = match doc.tag_name(id) {
        Some("path") => crate::svg_path::parse_segments(path_data(doc, styled, id)),
        Some("line" | "polyline" | "polygon") => {
            let ops = build_geom(doc, styled, id).map_or(Vec::new(), |g| geom_ops(&g));
            let ends = (1..=ops.len()).collect();
            (ops, ends)
        }
        _ => return,
    };
    let vertices = marker_vertices(&ops, &ends);
    let Some(last) = vertices.len().checked_sub(1) else { return };
    let mut width = svg_stroke_width(doc, styled, id, ctx);
    if svg_prop(doc, styled, id, "vector-effect").is_some_and(|v| v == "non-scaling-stroke") {
        width /= (eff[0] * eff[3] - eff[1] * eff[2]).abs().sqrt().max(f32::MIN_POSITIVE);
    }
    let bbox = || build_geom(doc, styled, id).map_or(Rect::default(), |g| geom_bbox(&g));
    let context = ctx.context_of(doc, styled, id, eff, bbox); // E137-M4
    let ctx = &SvgCtx { context, ..ctx.clone() };
    let first = vertices.first().zip(start).map(|(v, m)| (v, m, true));
    let between = vertices.iter().take(last).skip(1).filter_map(|v| Some((v, mid?, false)));
    let final_ = vertices.last().zip(end).map(|(v, m)| (v, m, false));
    for (v, m, is_start) in first.into_iter().chain(between).chain(final_) {
        paint_one_marker(
            doc, styled, fonts, images, m, v, is_start, width, eff, ctx, grads, depth, out,
        );
    }
}

/// E55-M2: draw the `<marker>` `m` at the vertex `v` of a shape with a stroke
/// `width` wide (E137-M3, SVG 2 §13.7.4): its viewport `markerWidth` by
/// `markerHeight`, times that width unless `markerUnits` says not, lies with
/// `refX`, `refY` on the vertex, turned as `orient` says.
#[allow(clippy::too_many_arguments)]
fn paint_one_marker(
    doc: &Document,
    styled: &StyledTree,
    fonts: &FontDb,
    images: &ImageStore,
    m: NodeId,
    v: &MarkerVertex,
    is_start: bool,
    width: f32,
    eff: [f32; 6],
    ctx: &SvgCtx,
    grads: &GradientRegistry,
    depth: usize,
    out: &mut Vec<PaintCmd>,
) {
    let along = v.angle.to_degrees();
    let angle = match doc.get_attribute(m, "orient").map(str::trim) {
        Some("auto") => along,
        Some("auto-start-reverse") => along + if is_start { 180.0 } else { 0.0 },
        Some(o) => {
            let digits = o.trim_end_matches(|c: char| c.is_ascii_alphabetic());
            let unit = match &o[digits.len()..] {
                "rad" => 1f32.to_degrees(),
                "grad" => 0.9,
                "turn" => 360.0,
                _ => 1.0,
            };
            digits.parse::<f32>().unwrap_or(0.0) * unit
        }
        None => 0.0,
    };
    let scale = match doc.get_attribute(m, "markerUnits") {
        Some("userSpaceOnUse") => 1.0,
        _ => width,
    };
    let length = |name, as_: &str, or| {
        doc.get_attribute(m, name).and_then(|v| svg_viewport::length(doc, m, as_, v)).unwrap_or(or)
    };
    let (w, h) = (length("markerWidth", "width", 3.0), length("markerHeight", "height", 3.0));
    let rect = Rect { x: 0.0, y: 0.0, width: w, height: h };
    let Some((view, _inside)) = svg_viewport::enter(doc, m, rect).filter(|_| scale > 0.0) else {
        return;
    };
    let view = to_transform(view);
    let mut at = tiny_skia::Point::from_xy(length("refX", "x", 0.0), length("refY", "y", 0.0));
    view.map_point(&mut at);
    let base = to_transform(eff)
        .pre_concat(Transform::from_translate(v.x, v.y))
        .pre_concat(Transform::from_rotate(angle))
        .pre_concat(Transform::from_scale(scale, scale))
        .pre_concat(Transform::from_translate(-at.x, -at.y));
    let row = |t: Transform| [t.sx, t.ky, t.kx, t.sy, t.tx, t.ty];
    let mut content = SvgCtx::of(doc, styled, m);
    content.open.clone_from(&ctx.open);
    content.open.push(m);
    content.context.clone_from(&ctx.context);
    let from = out.len();
    for c in doc.children(m) {
        let t = row(base.pre_concat(view));
        walk_svg(doc, styled, fonts, images, c, t, &content, grads, depth + 1, out);
    }
    // (`auto` does not clip a marker.)
    if !matches!(svg_overflow(doc, m).as_deref(), Some("visible" | "auto")) {
        clip_svg(out, from, rect, row(base));
    }
}

/// The user-space bounding box of a shape geometry (objectBoundingBox, §4.1).
fn geom_bbox(geom: &SvgGeom) -> Rect {
    match geom {
        &SvgGeom::Rect { x, y, w, h, .. } => Rect {
            x,
            y,
            width: w,
            height: h,
        },
        &SvgGeom::Ellipse { cx, cy, rx, ry } => Rect {
            x: cx - rx,
            y: cy - ry,
            width: 2.0 * rx,
            height: 2.0 * ry,
        },
        &SvgGeom::Line { x1, y1, x2, y2 } => Rect {
            x: x1.min(x2),
            y: y1.min(y2),
            width: (x1 - x2).abs(),
            height: (y1 - y2).abs(),
        },
        SvgGeom::Path(ops) => {
            let mut min = (f32::INFINITY, f32::INFINITY);
            let mut max = (f32::NEG_INFINITY, f32::NEG_INFINITY);
            let mut acc = |x: f32, y: f32| {
                min.0 = min.0.min(x);
                min.1 = min.1.min(y);
                max.0 = max.0.max(x);
                max.1 = max.1.max(y);
            };
            for op in ops {
                match *op {
                    crate::svg_path::PathOp::MoveTo(x, y)
                    | crate::svg_path::PathOp::LineTo(x, y) => acc(x, y),
                    crate::svg_path::PathOp::QuadTo(cx, cy, x, y) => {
                        acc(cx, cy);
                        acc(x, y);
                    }
                    crate::svg_path::PathOp::CubicTo(a, b, c, d, x, y) => {
                        acc(a, b);
                        acc(c, d);
                        acc(x, y);
                    }
                    crate::svg_path::PathOp::Close => {}
                }
            }
            if min.0 > max.0 {
                Rect {
                    x: 0.0,
                    y: 0.0,
                    width: 0.0,
                    height: 0.0,
                }
            } else {
                Rect {
                    x: min.0,
                    y: min.1,
                    width: max.0 - min.0,
                    height: max.1 - min.1,
                }
            }
        }
    }
}

fn svg_stroke_width(doc: &Document, styled: &StyledTree, id: NodeId, ctx: &SvgCtx) -> f32 {
    svg_prop(doc, styled, id, "stroke-width")
        .filter(|v| !v.trim().eq_ignore_ascii_case("inherit"))
        .or_else(|| ctx.stroke_width.clone())
        .and_then(|s| svg_viewport::length(doc, id, "stroke-width", &s))
        .unwrap_or(1.0)
        .max(0.0)
}

/// Resolve fill/stroke/stroke-width with opacity folded into alpha (E9-M1 §5.4,
/// E9-M3 §4.3). Lookup order per property: inline `style`, then the presentation
/// attribute, then the inherited `<g>` context, then the SVG initial. `url(#id)`
/// resolves to a gradient via the registry; solid colors as before.
fn resolve_paints(
    doc: &Document,
    styled: &StyledTree,
    id: NodeId,
    space: [f32; 6],
    ctx: &SvgCtx,
    grads: &GradientRegistry,
) -> Paints {
    let own = |name: &str| -> Option<String> {
        svg_prop(doc, styled, id, name)
            // `inherit` defers to the inherited context (E74 review).
            .filter(|v| !v.trim().eq_ignore_ascii_case("inherit"))
    };
    let current = styled.get(id).map(|s| s.color).unwrap_or(BLACK);

    let fill_v = own("fill").or_else(|| ctx.fill.clone());
    let stroke_v = own("stroke").or_else(|| ctx.stroke.clone());
    // E137-M4: a gradient of the context lies as it does there.
    let paint = |v: Option<String>, default| {
        let Some(c) = v.as_deref().and_then(|v| ctx.context_paint(v)) else {
            return parse_svg_paint(v.as_deref(), default, current, grads);
        };
        let mut p = parse_svg_paint(Some(&c.value), None, current, grads)?;
        if let SvgPaint::Gradient(g) = &mut p {
            let mut t = to_transform(g.transform);
            if g.units == GradUnits::ObjectBoundingBox {
                let b = c.bbox;
                t = t.post_concat(Transform::from_row(b.width, 0.0, 0.0, b.height, b.x, b.y));
            }
            let t = t.post_concat(to_transform(c.space)).post_concat(to_transform(space).invert()?);
            g.units = GradUnits::UserSpaceOnUse;
            g.transform = [t.sx, t.ky, t.kx, t.sy, t.tx, t.ty];
        }
        Some(p)
    };
    let (fill, stroke) = (paint(fill_v, Some(BLACK)), paint(stroke_v, None));
    let sw = svg_stroke_width(doc, styled, id, ctx);

    let op = own("opacity").and_then(parse_opacity).unwrap_or(1.0);
    // E74-M2: the remaining stroke properties also cascade from an ancestor.
    let inh = |name: &str| own(name).or_else(|| ctx.inherited_stroke(name));
    let fo = inh("fill-opacity").and_then(parse_opacity).unwrap_or(1.0);
    let so = inh("stroke-opacity").and_then(parse_opacity).unwrap_or(1.0);

    let fill_rule = match inh("fill-rule").as_deref().map(str::trim) {
        Some("evenodd") => SvgFillRule::EvenOdd,
        _ => SvgFillRule::NonZero,
    };
    let cap = match inh("stroke-linecap").as_deref().map(str::trim) {
        Some("round") => SvgLineCap::Round,
        Some("square") => SvgLineCap::Square,
        _ => SvgLineCap::Butt,
    };
    let join = match inh("stroke-linejoin").as_deref().map(str::trim) {
        Some("round") => SvgLineJoin::Round,
        Some("bevel") => SvgLineJoin::Bevel,
        _ => SvgLineJoin::Miter,
    };
    // E74-M1: dash pattern + offset (user units, scaled by the transform).
    let dash = inh("stroke-dasharray").and_then(|s| {
        // E137-M1: any length, also a percentage.
        parse_dasharray(&s, |v| svg_viewport::length(doc, id, "stroke-dasharray", v))
    });
    let dash_offset = if dash.is_some() {
        inh("stroke-dashoffset")
            .and_then(|s| svg_viewport::length(doc, id, "stroke-dashoffset", &s))
            .unwrap_or(0.0)
    } else {
        0.0
    };
    // E137-M2: in the units of the `pathLength`; of 0, the dashes have no end.
    let scale = dash.as_ref().and_then(|_| path_length(doc, styled, id)).and_then(|l| {
        let ops = geom_ops(&build_geom(doc, styled, id)?);
        Some(crate::smil::MotionPath::new(&ops).length() as f32 / l)
    });
    let dash = dash.filter(|_| scale.is_none_or(f32::is_finite));
    let (dash, dash_offset) = match scale.filter(|_| dash.is_some()) {
        Some(k) => (dash.map(|d| d.iter().map(|v| v * k).collect()), dash_offset * k),
        None => (dash, dash_offset),
    };
    // E74-M2: stroke-miterlimit must be ≥ 1; anything else is invalid → initial 4.
    let miter_limit = inh("stroke-miterlimit")
        .and_then(|s| s.trim().parse::<f32>().ok())
        .filter(|m| m.is_finite() && *m >= 1.0)
        .unwrap_or(SVG_DEFAULT_MITER_LIMIT);
    // E74-M3: paint-order is inherited; vector-effect is not.
    let stroke_first =
        inh("paint-order").is_some_and(|v| paint_order_stroke_first(&v.to_ascii_lowercase()));
    let non_scaling = own("vector-effect")
        .is_some_and(|v| v.trim().eq_ignore_ascii_case("non-scaling-stroke"));
    let stroke_style = SvgStrokeStyle {
        dash,
        dash_offset,
        miter_limit,
        stroke_first,
        non_scaling,
    };

    Paints {
        fill: fill.map(|p| paint_with_alpha(p, op * fo)),
        stroke: stroke.map(|p| paint_with_alpha(p, op * so)),
        stroke_width: sw,
        fill_rule,
        cap,
        join,
        stroke_style,
    }
}

/// Parse a `fill`/`stroke` value into an `SvgPaint` (E9-M3 §4.3): a `url(#id)`
/// resolves to the registered gradient (missing → `None`); else a solid color.
fn parse_svg_paint(
    value: Option<&str>,
    default: Option<Rgba>,
    current: Rgba,
    grads: &GradientRegistry,
) -> Option<SvgPaint> {
    // Absent value → the SVG initial (e.g. fill=black) via `parse_paint`.
    let Some(v) = value.map(str::trim) else {
        return parse_paint(None, default, current).map(SvgPaint::Color);
    };
    if let Some(id) = parse_url_ref(v) {
        return grads.get(id).cloned().map(SvgPaint::Gradient);
    }
    parse_paint(Some(v), default, current).map(SvgPaint::Color)
}

/// `url(#id)` → `id`, else `None` (trivial prefix/suffix strip, §4.3).
fn parse_url_ref(v: &str) -> Option<&str> {
    let rest = v.strip_prefix("url(")?.strip_suffix(')')?.trim();
    let id = rest.trim_matches(['"', '\'']).strip_prefix('#')?;
    if id.is_empty() {
        None
    } else {
        Some(id)
    }
}

/// Scale a paint's alpha by `a` (0..=1): a solid color's alpha, or every
/// gradient stop's color alpha (so fill/stroke-opacity works on gradients, §4.3).
fn paint_with_alpha(p: SvgPaint, a: f32) -> SvgPaint {
    match p {
        SvgPaint::Color(c) => SvgPaint::Color(with_alpha(c, a)),
        SvgPaint::Gradient(mut g) => {
            for s in &mut g.stops {
                s.color = with_alpha(s.color, a);
            }
            SvgPaint::Gradient(g)
        }
    }
}

const BLACK: Rgba = Rgba {
    r: 0,
    g: 0,
    b: 0,
    a: 255,
};

/// Parse an SVG paint value: absent ⇒ `default`; `none` ⇒ `None`;
/// `currentColor` ⇒ the element's CSS color; else `parse_color` (named/hex/rgb).
/// An unparseable value falls back to `default` (lenient, E9-M1 §6).
fn parse_paint(s: Option<&str>, default: Option<Rgba>, current: Rgba) -> Option<Rgba> {
    let Some(s) = s else { return default };
    let t = s.trim();
    if t.eq_ignore_ascii_case("none") {
        return None;
    }
    if t.eq_ignore_ascii_case("currentColor") {
        return Some(current);
    }
    starfish_css::parse_color(t).or(default)
}

/// Look up a property in an inline `style` string (`"fill:red;stroke:#00f"`).
/// Trivial `;`/`:`-split; the last matching declaration wins.
pub(crate) fn svg_style_prop(style: Option<&str>, name: &str) -> Option<String> {
    let style = style?;
    let mut found = None;
    for decl in style.split(';') {
        // E138-M3: nothing is after the last `;`.
        let Some((k, v)) = decl.split_once(':') else { continue };
        if k.trim().eq_ignore_ascii_case(name) {
            found = Some(v.trim().to_string());
        }
    }
    found
}

/// E137-M1: the value `id` itself has for the SVG property `name`: of the
/// cascade, else of its presentation attribute.
fn svg_prop(doc: &Document, styled: &StyledTree, id: NodeId, name: &str) -> Option<String> {
    let value = svg_value(doc, styled, id, name)?;
    // E149-M5: a system colour is that of the scheme.
    let color = matches!(name, "fill" | "stroke") && styled.get(id).is_some_and(|s| s.dark);
    let dark = || starfish_css::dark_system_color(&value.trim().to_ascii_lowercase());
    Some(match color.then(dark).flatten() {
        Some(c) => starfish_css::serialize_rgba(c),
        None => value,
    })
}

fn svg_value(doc: &Document, styled: &StyledTree, id: NodeId, name: &str) -> Option<String> {
    if let Some(s) = styled.get(id) {
        if let Some(SvgValue::Text(v)) = s.svg_property(name) {
            return Some(v.clone());
        }
        if name == "opacity" && s.opacity != 1.0 {
            return Some(s.opacity.to_string());
        }
    }
    let plain = |name: &str| {
        svg_style_prop(doc.get_attribute(id, "style"), name)
            .or_else(|| doc.get_attribute(id, name).map(str::to_string))
    };
    // (`marker` is not an attribute.)
    let marker = || svg_style_prop(doc.get_attribute(id, "style"), "marker");
    plain(name).or_else(|| marker().filter(|_| name.starts_with("marker-")))
}

/// Parse a numeric shape attribute (px/unitless), default 0 if absent/invalid.
fn attr_f(doc: &Document, styled: &StyledTree, id: NodeId, name: &str) -> f32 {
    attr_opt_f(doc, styled, id, name).unwrap_or(0.0)
}

/// Parse a numeric shape attribute, `None` if absent/invalid.
fn attr_opt_f(doc: &Document, styled: &StyledTree, id: NodeId, name: &str) -> Option<f32> {
    // E137-M1: these are properties too, but `width` / `height` not of an inner
    // `<svg>` or a `<use>`, and `x` / `y` not of text (a list there).
    let property = match name {
        "width" | "height" => matches!(doc.tag_name(id), Some("rect" | "image")),
        "x" | "y" => !matches!(doc.tag_name(id), Some("text" | "tspan")),
        _ => matches!(name, "cx" | "cy" | "r" | "rx" | "ry"),
    };
    if property {
        if let Some(s) = styled.get(id) {
            // shortcut: `width: auto` leaves the attribute, as no declaration does.
            let set = |v: &&Length| !matches!(v, Length::Auto | Length::Content(_));
            let v = match (name, s.svg_property(name)) {
                ("width", _) => Some(&s.width).filter(set),
                ("height", _) => Some(&s.height).filter(set),
                (_, Some(SvgValue::Length(v))) => Some(v),
                (_, Some(SvgValue::Text(_))) => return None, // `initial`
                (_, None) => None,
            };
            if let Some(v) = v {
                return svg_viewport::resolve(doc, id, name, v);
            }
        }
        let own = svg_style_prop(doc.get_attribute(id, "style"), name);
        if let Some(v) = own.and_then(|v| svg_viewport::length(doc, id, name, &v)) {
            return Some(v);
        }
    }
    svg_viewport::length(doc, id, name, doc.get_attribute(id, name)?)
}

/// The percentage `v` of the viewport, for attribute `name`.
fn percent(doc: &Document, id: NodeId, name: &str, v: &str) -> f32 {
    svg_viewport::length(doc, id, name, v).unwrap_or(0.0)
}

/// Parse a length value (px/unitless) to f32. `None` if non-finite/unparseable.
fn parse_len(s: &str) -> Option<f32> {
    s.trim()
        .trim_end_matches("px")
        .trim()
        .parse::<f32>()
        .ok()
        .filter(|v| v.is_finite())
}

/// Parse an opacity value (clamped to 0..=1).
fn parse_opacity(s: String) -> Option<f32> {
    s.trim().parse::<f32>().ok().map(|v| v.clamp(0.0, 1.0))
}

/// Scale a color's alpha by `a` (0..=1).
fn with_alpha(c: Rgba, a: f32) -> Rgba {
    Rgba {
        a: ((c.a as f32) * a).round().clamp(0.0, 255.0) as u8,
        ..c
    }
}

// --- E9-M3 §4.2: gradient registry ---

/// Walk the whole svg subtree collecting `id` → `SvgGradient` (gradients may
/// live in `<defs>` or anywhere; nested `<defs>` handled by the recursion).
fn collect_gradients(doc: &Document, styled: &StyledTree, svg_id: NodeId) -> GradientRegistry {
    let mut reg = GradientRegistry::new();
    collect_gradients_rec(doc, styled, svg_id, &mut reg);
    reg
}

fn collect_gradients_rec(
    doc: &Document,
    styled: &StyledTree,
    id: NodeId,
    reg: &mut GradientRegistry,
) {
    for child in doc.children(id) {
        if let Some(tag) = doc.tag_name(child) {
            match tag {
                "linearGradient" | "radialGradient" => {
                    if let Some(gid) = doc.get_attribute(child, "id") {
                        if let Some(g) = parse_gradient(doc, styled, child) {
                            reg.insert(gid.to_string(), g);
                        }
                    }
                }
                _ => {}
            }
            collect_gradients_rec(doc, styled, child, reg);
        }
    }
}

/// Parse one `<linearGradient>`/`<radialGradient>` element into an `SvgGradient`
/// (§4.2). `None` if it has no usable stops.
fn parse_gradient(doc: &Document, styled: &StyledTree, id: NodeId) -> Option<SvgGradient> {
    // E108-M4: the gradients it refers to (`href="#other"`) give the stops and
    // attributes it does not have itself; a loop of references is cut.
    let mut chain = vec![id];
    while let Some(next) = chain.last().and_then(|&n| {
        let href = doc.get_attribute(n, "href").or_else(|| doc.get_attribute(n, "xlink:href"))?;
        let target = svg_find_by_id(doc, href.trim().strip_prefix("#")?)?;
        let gradient = matches!(doc.tag_name(target), Some("linearGradient" | "radialGradient"));
        (gradient && !chain.contains(&target)).then_some(target)
    }) {
        chain.push(next);
    }
    let attr = |name: &str| chain.iter().find_map(|&n| doc.get_attribute(n, name)).map(str::trim);
    let stops = chain.iter().map(|&n| parse_stops(doc, styled, n)).find(|s| !s.is_empty())?;
    // E148-M4: in user space a percentage is one of the viewport, the default too.
    let user = attr("gradientUnits") == Some("userSpaceOnUse");
    let coord = |name: &str, default: f32| {
        let v = grad_coord(attr(name), default);
        let share = user && attr(name).is_none_or(|v| v.ends_with('%'));
        if share { v * percent(doc, id, name, "100%") } else { v }
    };
    let kind = if doc.tag_name(id) == Some("linearGradient") {
        GradKind::Linear {
            x1: coord("x1", 0.0),
            y1: coord("y1", 0.0),
            x2: coord("x2", 1.0),
            y2: coord("y2", 0.0),
        }
    } else {
        GradKind::Radial {
            cx: coord("cx", 0.5),
            cy: coord("cy", 0.5),
            r: coord("r", 0.5),
        }
    };
    Some(SvgGradient {
        kind,
        stops,
        units: match attr("gradientUnits") {
            Some("userSpaceOnUse") => GradUnits::UserSpaceOnUse,
            _ => GradUnits::ObjectBoundingBox,
        },
        transform: parse_transform_attr(attr("gradientTransform").unwrap_or_default()),
        spread: match attr("spreadMethod") {
            Some("reflect") => GradSpread::Reflect,
            Some("repeat") => GradSpread::Repeat,
            _ => GradSpread::Pad,
        },
    })
}

/// A gradient geometry coordinate: `%` → fraction; under objectBoundingBox a
/// plain number is already a 0..1 fraction (§4.2).
fn grad_coord(value: Option<&str>, default: f32) -> f32 {
    let parsed = value.and_then(|s| match s.strip_suffix('%') {
        Some(p) => p.trim().parse::<f32>().ok().map(|v| v / 100.0),
        None => parse_len(s),
    });
    parsed.unwrap_or(default)
}

/// Parse the `<stop>` children of a gradient → `{color, pos}` in document order.
fn parse_stops(
    doc: &Document,
    styled: &StyledTree,
    id: NodeId,
) -> Vec<starfish_style::GradientStop> {
    let mut out = Vec::new();
    for child in doc.children(id) {
        if doc.tag_name(child) != Some("stop") {
            continue;
        }
        let prop = |name: &str| svg_prop(doc, styled, child, name);
        let color = prop("stop-color")
            .and_then(|c| starfish_css::parse_color(c.trim()))
            .unwrap_or(BLACK);
        let so = prop("stop-opacity").and_then(parse_opacity).unwrap_or(1.0);
        // E49-M2: SVG offsets are always 0..1 fractions.
        let pos = prop("offset")
            .and_then(|o| parse_offset(&o))
            .map(starfish_style::GradientStopPos::Frac);
        out.push(starfish_style::GradientStop {
            color: with_alpha(color, so),
            wide: None,
            pos,
            hint: None,
        });
    }
    out
}

/// Parse a `<stop offset>` value (`"50%"` → 0.5, `"0.5"` → 0.5; clamp 0..1).
fn parse_offset(s: &str) -> Option<f32> {
    let s = s.trim();
    let v = if let Some(p) = s.strip_suffix('%') {
        p.trim().parse::<f32>().ok()? / 100.0
    } else {
        s.parse::<f32>().ok()?
    };
    if v.is_finite() {
        Some(v.clamp(0.0, 1.0))
    } else {
        None
    }
}

// --- E9-M3 §3: <text> / <tspan> ---

/// A resolved SVG font (owned), built from a `<text>`/`<tspan>`'s attrs (§3.2).
struct SvgFont {
    family: Vec<String>,
    size: f32,
    weight: FontWeight,
    style: FontStyle,
}

impl SvgFont {
    fn query(&self) -> FontQuery<'_> {
        FontQuery {
            family: &self.family,
            style: self.style,
            weight: self.weight,
            size: self.size,
            letter_spacing: 0.0,
            word_spacing: 0.0,
            features: &[], // E46-M1: SVG text has no font-feature-settings
            kerning: FontKerning::Auto,
            variations: &[], // E46-M3: SVG text has no font-variation-settings
        }
    }
}

/// One placed text segment (a run starting at `x`, sharing the text's baseline).
struct TextSeg {
    x: f32,
    text: String,
}

/// Emit an SVG `<text>` as a `GlyphRun` per segment, bracketed by
/// `PushTransform`/`PopTransform` with the effective matrix (E9-M3 §3.2).
#[allow(clippy::too_many_arguments)]
fn emit_svg_text(
    doc: &Document,
    styled: &StyledTree,
    fonts: &FontDb,
    id: NodeId,
    eff: [f32; 6],
    ctx: &SvgCtx,
    grads: &GradientRegistry,
    measure: bool, // E156-M3: whatever its paint is
    out: &mut Vec<PaintCmd>,
) {
    let font = svg_font(doc, styled, id, ctx, None);
    // fill: a gradient on text falls back to the first stop's color (§3.5).
    let fill_v = svg_prop(doc, styled, id, "fill")
        .filter(|v| v != "inherit")
        .or_else(|| ctx.fill.clone());
    let current = styled.get(id).map(|s| s.color).unwrap_or(BLACK);
    let context = fill_v.as_deref().and_then(|v| ctx.context_paint(v)); // E137-M4
    let fill_v = context.map(|c| c.value).or(fill_v);
    let color = match parse_svg_paint(fill_v.as_deref(), Some(BLACK), current, grads) {
        Some(SvgPaint::Color(c)) => c,
        Some(SvgPaint::Gradient(g)) => g.stops.first().map(|s| s.color).unwrap_or(BLACK),
        None if measure => BLACK,
        None => return, // fill:none → no glyphs
    };
    if color.a == 0 && !measure {
        return;
    }

    let lm = fonts.line_metrics(&font.query());

    // E73-M1: a `<textPath>` child lays the glyphs along a referenced `<path>`
    // instead of the straight baseline. Only the textPath branch activates when
    // such a child exists; a plain `<text>` renders byte-identically below.
    // E137-M2: each of several on its own path.
    let mut paths = doc.children(id);
    paths.retain(|&c| doc.tag_name(c) == Some("textPath"));
    if !paths.is_empty() {
        for tp in paths {
            emit_svg_textpath(doc, styled, fonts, tp, &font, &lm, color, eff, ctx, out);
        }
        return;
    }

    let x0 = attr_f(doc, styled, id, "x");
    let y = attr_f(doc, styled, id, "y");

    let mut runs = Vec::new();
    let mut pen_x = x0;
    collect_text_runs(doc, styled, id, &font, fonts, &mut pen_x, &mut runs);

    // text-anchor shifts every segment's x by 0 / -w/2 / -w (whole-run, §3.4).
    let anchor = svg_prop(doc, styled, id, "text-anchor").filter(|v| v != "inherit");
    let anchor = anchor.or_else(|| ctx.inherited_stroke("text-anchor")); // E137-M5
    let shift = match anchor.as_deref().map(str::trim) {
        Some("middle") => -(pen_x - x0) / 2.0,
        Some("end") => -(pen_x - x0),
        _ => 0.0,
    };

    if runs.is_empty() {
        return;
    }
    out.push(PaintCmd::PushTransform { matrix: eff });
    for seg in runs {
        if seg.text.is_empty() {
            continue;
        }
        out.push(PaintCmd::GlyphRun {
            origin: (seg.x + shift, y - lm.ascent),
            text: seg.text,
            font_size: font.size,
            weight: font.weight,
            style: font.style,
            family: font.family.clone(),
            color,
            ascent: lm.ascent,
            letter_spacing: 0.0,
            word_spacing: 0.0,
            features: Vec::new(), // E46-M1: SVG text has no font-feature-settings
            kerning: FontKerning::Auto,
            variations: Vec::new(), // E46-M3: SVG text has no font-variation-settings
        });
    }
    out.push(PaintCmd::PopTransform);
}

/// E73-M1: lay a `<textPath>`'s glyphs along its referenced `<path>`. The path
/// comes from `href`/`xlink:href` (strip the leading `#`) → `<path d=…>` →
/// `flatten_path`. Each character is placed with its CENTER on the path at the
/// running advance distance, rotated to the local tangent; the glyph baseline
/// sits ON the curve. A missing/empty path renders nothing. Emission stops once
/// the running distance exceeds the path length (no piling at the clamped end).
/// All glyph transforms compose on top of `eff` (the SVG element transform).
/// E73-M2: `startOffset` (px or %-of-length) shifts the run's start distance, and
/// `text-anchor` (on the textPath or inherited from the parent `<text>`) shifts it
/// by 0 / -textlen/2 / -textlen for start/middle/end. Glyphs whose center falls
/// before the path start (center < 0) are dropped, as are those past the end.
/// E73-M3: `letter-spacing` (px, on the textPath or inherited from the parent
/// `<text>`) is added to every glyph's advance along the path and folded into the
/// `text-anchor` `textlen`. Robustness (all from M1/M2, verified by M3 tests): a
/// missing/empty path or empty text renders nothing; text longer than the path is
/// truncated (no wrap/pile); `<tspan>` text inside the textPath contributes via the
/// recursive `collect_textpath_text`. NOTE: when a `<text>` has both direct text and
/// a `<textPath>` child, only the textPath branch renders (MVP).
#[allow(clippy::too_many_arguments)]
fn emit_svg_textpath(
    doc: &Document,
    styled: &StyledTree,
    fonts: &FontDb,
    tp: NodeId,
    font: &SvgFont,
    lm: &starfish_layout::LineMetrics,
    color: Rgba,
    eff: [f32; 6],
    ctx: &SvgCtx,
    out: &mut Vec<PaintCmd>,
) {
    let Some((mut pts, length)) = textpath_line(doc, styled, tp) else { return };
    if pts.len() < 2 {
        return;
    }
    let total: f32 = pts
        .windows(2)
        .map(|w| (w[1].0 - w[0].0).hypot(w[1].1 - w[0].1))
        .sum();
    if total <= 0.0 {
        return;
    }
    // E137-M2: along the other side, from the end back.
    if doc.get_attribute(tp, "side").is_some_and(|s| s.trim().eq_ignore_ascii_case("right")) {
        pts.reverse();
    }

    let mut text = String::new();
    collect_textpath_text(doc, tp, &mut text);
    if text.is_empty() {
        return;
    }

    let q = font.query();

    // E73-M2: `startOffset` shifts the run's START distance along the path.
    // A `<percentage>` (ends with `%`) is that fraction of the path length;
    // a plain number/length is px. Default 0.
    let start_offset = match doc.get_attribute(tp, "startOffset") {
        Some(s) => {
            let s = s.trim();
            if let Some(p) = s.strip_suffix('%') {
                // (Of a `pathLength` of 0, it is 0.)
                let total = if length == Some(0.0) { 0.0 } else { total };
                p.trim().parse::<f32>().ok().map_or(0.0, |v| v / 100.0 * total)
            } else {
                let s = s.strip_suffix("px").unwrap_or(s);
                match s.trim().parse::<f32>() {
                    // E137-M2: in the units of the `pathLength`.
                    Ok(v) if v != 0.0 => length.map_or(v, |l| v * total / l),
                    _ => 0.0,
                }
            }
        }
        None => 0.0,
    };

    // E73-M2: `text-anchor` read off the `<textPath>`, falling back to the parent
    // `<text>` (MVP). `start` (default) → no shift; `middle` → -textlen/2;
    // `end` → -textlen, where textlen is the whole run's advance width. The
    // effective start distance is `start_offset + anchor_shift`, centering /
    // ending the text at the startOffset point on the path.
    let own = |n| svg_prop(doc, styled, n, "text-anchor").filter(|v| v != "inherit");
    let anchor = own(tp).or_else(|| doc.parent(tp).and_then(own));
    let anchor = anchor.or_else(|| ctx.inherited_stroke("text-anchor")); // E137-M5
    // E73-M3: `letter-spacing` read off the `<textPath>` (style/presentation attr),
    // falling back to the parent `<text>`. Parsed as a `<length>` in px (default 0).
    // It is added to every glyph's advance along the path, spreading the run. To
    // keep `text-anchor` centering consistent with that spread, it is folded into
    // `textlen` as `advance_width(text) + letter_spacing * n` (one slot per glyph;
    // a touch wider than the strict `n-1` gaps, but simpler and within tolerance).
    let letter_spacing = svg_style_prop(doc.get_attribute(tp, "style"), "letter-spacing")
        .or_else(|| doc.get_attribute(tp, "letter-spacing").map(str::to_string))
        .or_else(|| {
            doc.parent(tp).and_then(|t| {
                svg_style_prop(doc.get_attribute(t, "style"), "letter-spacing")
                    .or_else(|| doc.get_attribute(t, "letter-spacing").map(str::to_string))
            })
        })
        .and_then(|s| {
            let s = s.trim();
            let s = s.strip_suffix("px").unwrap_or(s);
            s.trim().parse::<f32>().ok()
        })
        .unwrap_or(0.0);

    let n = text.chars().count() as f32;
    let textlen = fonts.advance_width(&text, &q) + letter_spacing * n;
    let anchor_shift = match anchor.as_deref().map(str::trim) {
        Some("middle") => -textlen / 2.0,
        Some("end") => -textlen,
        _ => 0.0,
    };

    out.push(PaintCmd::PushTransform { matrix: eff });
    let mut dist = start_offset + anchor_shift;
    for c in text.chars() {
        let s = c.to_string();
        let adv = fonts.advance_width(&s, &q);
        let center = dist + adv / 2.0;
        if center > total {
            break; // overflow: stop rather than pile glyphs at the clamped end
        }
        if center < 0.0 {
            // before the path start (negative startOffset/anchor shift): drop the
            // glyph rather than pile it at the clamped distance-0 point.
            dist += adv + letter_spacing;
            continue;
        }
        if let Some((gx, gy, tan)) = sample_polyline(&pts, LengthPct::Px(center), 0.0, 0.0) {
            // The GlyphRun is drawn at a POSITIVE local origin (0,0): its pen
            // starts at local x=0 and its baseline sits at local y=ascent, so all
            // glyph pixels are in-bounds of the per-glyph layer pixmap. The matrix
            // then maps the glyph's center/baseline anchor (adv/2, ascent) onto the
            // sampled path point (gx,gy), rotated to the local tangent:
            //   translate(gx,gy) · rotate(tan) · translate(-adv/2, -ascent).
            let m = Transform::from_translate(gx, gy)
                .pre_concat(Transform::from_rotate(tan.to_degrees()))
                .pre_concat(Transform::from_translate(-adv / 2.0, -lm.ascent));
            let matrix = [m.sx, m.ky, m.kx, m.sy, m.tx, m.ty];
            out.push(PaintCmd::PushTransform { matrix });
            out.push(PaintCmd::GlyphRun {
                origin: (0.0, 0.0),
                text: s,
                font_size: font.size,
                weight: font.weight,
                style: font.style,
                family: font.family.clone(),
                color,
                ascent: lm.ascent,
                letter_spacing: 0.0,
                word_spacing: 0.0,
                features: Vec::new(),
                kerning: FontKerning::Auto,
                variations: Vec::new(),
            });
            out.push(PaintCmd::PopTransform);
        }
        dist += adv + letter_spacing;
    }
    out.push(PaintCmd::PopTransform);
}

/// E137-M2: the line the `<textPath>` `tp` runs along, and the length its author
/// gives it: its `path`, else the shape it refers to, in the space of that.
fn textpath_line(
    doc: &Document,
    styled: &StyledTree,
    tp: NodeId,
) -> Option<(Vec<(f32, f32)>, Option<f32>)> {
    let own = doc.get_attribute(tp, "path").map(crate::svg_path::parse_path_data);
    if let Some(ops) = own.filter(|o| !o.is_empty()) {
        return Some((flatten_ops(&ops), None));
    }
    let href = doc.get_attribute(tp, "href").or_else(|| doc.get_attribute(tp, "xlink:href"))?;
    let shape = svg_find_by_id(doc, href.strip_prefix('#').unwrap_or(href))?;
    let mut pts = flatten_ops(&geom_ops(&build_geom(doc, styled, shape)?));
    let identity = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];
    let m = effective_transform(identity, doc.get_attribute(shape, "transform"));
    for p in &mut pts {
        *p = (m[0] * p.0 + m[2] * p.1 + m[4], m[1] * p.0 + m[3] * p.1 + m[5]);
    }
    Some((pts, path_length(doc, styled, shape)))
}

/// E137-M2: the length the author says the shape `id` has (`pathLength`).
fn path_length(doc: &Document, styled: &StyledTree, id: NodeId) -> Option<f32> {
    let css = match styled.get(id).and_then(|s| s.svg_property("path-length")) {
        Some(SvgValue::Text(v)) => Some(v.as_str()),
        _ => None,
    };
    let attr = |name| doc.get_attribute(id, name);
    // (The HTML parser keeps the case of an SVG attribute as written.)
    let v = css.or_else(|| attr("pathLength")).or_else(|| attr("pathlength"))?;
    v.trim().parse::<f32>().ok().filter(|v| v.is_finite() && *v >= 0.0)
}

/// E137-M2: a shape as a path, from where SVG 2 §7 has it start.
pub(crate) fn geom_ops(geom: &SvgGeom) -> Vec<crate::svg_path::PathOp> {
    let d = match geom {
        SvgGeom::Path(ops) => return ops.clone(),
        SvgGeom::Line { x1, y1, x2, y2 } => format!("M{x1} {y1}L{x2} {y2}"),
        SvgGeom::Rect { x, y, w, h, rx, ry } if *rx <= 0.0 || *ry <= 0.0 => {
            format!("M{x} {y}h{w}v{h}h{}z", -w)
        }
        SvgGeom::Rect { x, y, w, h, rx, ry } => {
            let (r, w, h) = (format!("a{rx} {ry} 0 0 1"), w - 2.0 * rx, h - 2.0 * ry);
            format!(
                "M{} {y}h{w}{r} {rx} {ry}v{h}{r} {} {ry}h{}{r} {} {}v{}{r} {rx} {}z",
                x + rx, -rx, -w, -rx, -ry, -h, -ry,
            )
        }
        SvgGeom::Ellipse { cx, cy, rx, ry } => {
            let (x, d) = (cx + rx, 2.0 * rx);
            format!("M{x} {cy}a{rx} {ry} 0 0 1 {} 0a{rx} {ry} 0 0 1 {d} 0z", -d)
        }
    };
    crate::svg_path::parse_path_data(&d)
}

/// E73-M1: concatenate a `<textPath>`'s text-node descendants (direct text and
/// `<tspan>` text — MVP), depth-first in document order.
fn collect_textpath_text(doc: &Document, id: NodeId, out: &mut String) {
    for child in doc.children(id) {
        match doc.kind(child) {
            starfish_dom::NodeKind::Text(s) => out.push_str(s),
            starfish_dom::NodeKind::Element(_) => collect_textpath_text(doc, child, out),
            _ => {}
        }
    }
}

/// E55-M1: emit an SVG `<image href x y width height>`. The href (or `xlink:href`)
/// resolves like any other image through the `ImageStore` (raster → `ImageBlit`;
/// an `*.svg` href → the inline-SVG painter). Because SVG content is transformed
/// by an arbitrary matrix (not necessarily axis-aligned) while the blit's dest is
/// an axis-aligned `Rect`, we bracket the blit with `PushTransform { eff }` /
/// `PopTransform` and paint at the LOCAL `(x,y,w,h)` rect — mirroring how
/// `emit_svg_text` applies its transform. The raster is fit `xMidYMid meet`
/// (the `preserveAspectRatio` default: scaled-to-fit-inside, centered).
fn emit_svg_image(
    doc: &Document,
    styled: &StyledTree,
    fonts: &FontDb,
    images: &ImageStore,
    id: NodeId,
    eff: [f32; 6],
    out: &mut Vec<PaintCmd>,
) {
    let Some(href) = doc
        .get_attribute(id, "href")
        .or_else(|| doc.get_attribute(id, "xlink:href"))
    else {
        return;
    };
    let href = &styled.get(id).map_or(href.to_string(), |s| s.image_src(href.to_string())); // E108-M9
    let (x, y) = (attr_f(doc, styled, id, "x"), attr_f(doc, styled, id, "y"));
    let (w, h) = (attr_f(doc, styled, id, "width"), attr_f(doc, styled, id, "height"));
    if w <= 0.0 || h <= 0.0 {
        return; // an `<image>` with no/zero box paints nothing
    }
    let dest = Rect {
        x,
        y,
        width: w,
        height: h,
    };
    out.push(PaintCmd::PushTransform { matrix: eff });
    // An `*.svg` href paints via the inline-SVG painter into the local rect.
    if let Some(parsed) = images.peek_svg(href) {
        emit_svg_into(parsed, fonts, images, dest, out);
    } else if let Some(img) = images.peek(href) {
        // `xMidYMid meet`: scale to fit inside the rect, centered.
        let (iw, ih) = (img.width as f32, img.height as f32);
        let drect = if iw > 0.0 && ih > 0.0 {
            let s = (w / iw).min(h / ih);
            let (dw, dh) = (iw * s, ih * s);
            Rect {
                x: x + (w - dw) / 2.0,
                y: y + (h - dh) / 2.0,
                width: dw,
                height: dh,
            }
        } else {
            dest
        };
        out.push(PaintCmd::ImageBlit {
            dest: drect,
            src: href.to_string(),
            src_crop: Rect {
                x: 0.0,
                y: 0.0,
                width: iw,
                height: ih,
            },
            smooth: false,
            blend: BlendMode::Normal,
        });
    }
    out.push(PaintCmd::PopTransform);
}

/// Walk a `<text>`/`<tspan>`'s children, appending segments. Bare text advances
/// the pen inline; a `<tspan x=…>` repositions the pen (§3.3).
fn collect_text_runs(
    doc: &Document,
    styled: &StyledTree,
    id: NodeId,
    font: &SvgFont,
    fonts: &FontDb,
    pen_x: &mut f32,
    out: &mut Vec<TextSeg>,
) {
    for child in doc.children(id) {
        match doc.kind(child) {
            starfish_dom::NodeKind::Text(s) => {
                if s.is_empty() {
                    continue;
                }
                let seg_x = *pen_x;
                *pen_x += fonts.advance_width(s, &font.query());
                out.push(TextSeg {
                    x: seg_x,
                    text: s.clone(),
                });
            }
            starfish_dom::NodeKind::Element(_) if doc.tag_name(child) == Some("tspan") => {
                // A tspan x/y override repositions the pen (basic; §3.3).
                if let Some(nx) = attr_opt_f(doc, styled, child, "x") {
                    *pen_x = nx;
                }
                collect_text_runs(doc, styled, child, font, fonts, pen_x, out);
            }
            _ => {}
        }
    }
}

/// Resolve the font for an SVG text element from attrs/inline-style, falling
/// back to the element's CSS style then sane defaults (§3.2). `inherit` carries
/// the parent `<text>`'s font for a `<tspan>` (unused at the top level → None).
fn svg_font(
    doc: &Document,
    styled: &StyledTree,
    id: NodeId,
    _ctx: &SvgCtx,
    inherit: Option<&SvgFont>,
) -> SvgFont {
    let style = doc.get_attribute(id, "style");
    let prop = |name: &str| -> Option<String> {
        svg_style_prop(style, name).or_else(|| doc.get_attribute(id, name).map(str::to_string))
    };
    let css = styled.get(id);

    let size = prop("font-size")
        .and_then(|s| parse_len(&s))
        .or_else(|| inherit.map(|f| f.size))
        .or_else(|| css.map(|s| s.font_size))
        .unwrap_or(16.0);

    let family = match prop("font-family") {
        Some(f) => {
            let list: Vec<String> = f
                .split(',')
                .map(|p| p.trim().trim_matches(['"', '\'']).to_string())
                .filter(|p| !p.is_empty())
                .collect();
            if list.is_empty() {
                default_family(css, inherit)
            } else {
                list
            }
        }
        None => default_family(css, inherit),
    };

    let weight = match prop("font-weight").as_deref().map(str::trim) {
        Some("bold") => FontWeight(700),
        Some("normal") => FontWeight(400),
        Some(n) => n.parse::<u16>().map(FontWeight).unwrap_or(FontWeight(400)),
        None => inherit
            .map(|f| f.weight)
            .or_else(|| css.map(|s| s.font_weight))
            .unwrap_or(FontWeight(400)),
    };
    let style_v = match prop("font-style").as_deref().map(str::trim) {
        Some("italic") => FontStyle::Italic,
        Some("oblique") => FontStyle::Oblique,
        Some("normal") => FontStyle::Normal,
        _ => inherit
            .map(|f| f.style)
            .or_else(|| css.map(|s| s.font_style))
            .unwrap_or(FontStyle::Normal),
    };

    SvgFont {
        family,
        size,
        weight,
        style: style_v,
    }
}

/// The font-family fallback: the parent text's, else the element's CSS list,
/// else sans-serif.
fn default_family(css: Option<&ComputedStyle>, inherit: Option<&SvgFont>) -> Vec<String> {
    if let Some(f) = inherit {
        return f.family.clone();
    }
    match css {
        Some(s) if !s.font_family.is_empty() => s.font_family.clone(),
        _ => vec!["sans-serif".to_string()],
    }
}

/// The border of a box (E87-M2, E108-M9).
fn emit_borders(b: &LayoutBox, style: &ComputedStyle, out: &mut Vec<PaintCmd>) {
    if b.border_lines.is_some() {
        return; // E108-M7: `emit_border_lines` of the table
    }
    let d = b.painted_dimensions();
    emit_sides(d.border_box(), used_radius(style, d.border_box()), sides_of(b, style), out);
}

/// The top, right, bottom and left border of a box.
fn sides_of(b: &LayoutBox, style: &ComputedStyle) -> [Side; 4] {
    let d = b.painted_dimensions().border;
    let widths = [d.top, d.right, d.bottom, d.left];
    std::array::from_fn(|i| Side {
        width: widths[i],
        color: style.border_color[i],
        style: style.border_style[i],
    })
}

/// E108-M9: a border with the outer box `bb` and corners `radius`.
fn emit_sides(bb: Rect, radius: Radii, sides: [Side; 4], out: &mut Vec<PaintCmd>) {
    let mut wide = sides.iter().filter(|s| s.width > 0.0);
    if wide.clone().all(|s| s.color.a == 0 || s.style.is_none()) {
        return;
    }
    // E108-M7: on whole pixels, as the raster draws it: the sides then meet.
    let (l, t) = (bb.x.round(), bb.y.round());
    let (r, bot) = ((bb.x + bb.width).round(), (bb.y + bb.height).round());
    let bb = Rect { x: l, y: t, width: r - l, height: bot - t };
    let widths = sides.map(|s| s.width);
    let edges = EdgeSizes { top: widths[0], right: widths[1], bottom: widths[2], left: widths[3] };
    // Two that meet look the same, or there is nothing to divide.
    let plain = wide.all(|s| s.style == BorderStyle::Solid)
        && (0..4).all(|i| {
            let (a, b) = (&sides[i], &sides[(i + 1) % 4]);
            a.width <= 0.0 || b.width <= 0.0 || a.color == b.color
        });
    if radius.is_zero() && plain {
        let side_h = bb.height - edges.top - edges.bottom;
        let rects = [
            (0, Rect { height: edges.top, ..bb }),
            (2, Rect { y: bot - edges.bottom, height: edges.bottom, ..bb }),
            (3, Rect { y: t + edges.top, width: edges.left, height: side_h, ..bb }),
            (1, Rect { x: r - edges.right, y: t + edges.top, width: edges.right, height: side_h }),
        ];
        let shown = rects.into_iter().filter(|(i, _)| widths[*i] > 0.0 && sides[*i].color.a != 0);
        out.extend(shown.map(|(i, rect)| fill(rect, sides[i].color)));
    } else if plain && widths.iter().all(|w| *w > 0.0) {
        let (width, height) = (bb.width - edges.left - edges.right, bb.height - edges.top - edges.bottom);
        out.push(PaintCmd::FillRing {
            outer: bb,
            outer_radius: radius,
            inner: Rect { x: l + edges.left, y: t + edges.top, width, height },
            inner_radius: inset_radius(radius, &edges),
            color: sides[0].color,
        });
    } else {
        out.push(PaintCmd::Border { rect: bb, radius, sides });
    }
}

/// E108-M7: leave out the part of the border behind the legend of a fieldset.
fn push_legend_gap(b: &LayoutBox, out: &mut Vec<PaintCmd>) -> bool {
    let Some((_, x, width)) = b.legend.filter(|l| l.2 > 0.0) else {
        return false;
    };
    let d = b.painted_dimensions();
    let (bb, right) = (d.border_box(), x + width);
    // A hole: round the other way.
    let path = format!(
        "M0 0H{}V{}H0ZM{x} 0V{}H{right}V0Z",
        bb.width, bb.height, d.border.top
    );
    out.push(PaintCmd::PushClipPath { shape: ClipShape::Path(path), border_box: bb });
    true
}

/// E108-M7: the collapsed borders of a table, over the backgrounds of its cells;
/// of a positioned part of one, over its own.
fn emit_border_lines(b: &LayoutBox, out: &mut Vec<PaintCmd>) {
    let at = b.painted_dimensions().content;
    for l in b.border_lines.iter().flatten().filter(|l| l.color.a != 0) {
        let r = Rect { x: at.x + l.rect.x, y: at.y + l.rect.y, ..l.rect };
        emit_line(r, l.vertical, l.color, l.style, out);
    }
}

/// E108-M9: a line that fills `rect`, like the left or top side of a border.
fn emit_line(rect: Rect, vertical: bool, color: Rgba, style: BorderStyle, out: &mut Vec<PaintCmd>) {
    let style = match style {
        BorderStyle::Inset => BorderStyle::Ridge,
        BorderStyle::Outset => BorderStyle::Groove,
        s => s,
    };
    let mut sides = [Side { width: 0.0, color, style }; 4];
    match vertical {
        true => sides[3].width = rect.width,
        false => sides[0].width = rect.height,
    }
    emit_sides(rect, [0.0; 4].into(), sides, out);
}

/// E108-M9: where the top of vertical text (its right) is, in the middle of its
/// part `c` of the line.
fn vertical_top(c: &Rect, lm: &starfish_layout::LineMetrics) -> f32 {
    c.x + ((c.width + lm.ascent + lm.descent) / 2.0).round()
}

/// Emit a vertical-writing-mode text run (E18-M3). The layout slot is tall and
/// narrow (`content.width` = line-height, `content.height` = inline advance).
///
/// - `sideways` / `mixed` (mixed≈sideways): rotate the whole run +90° clockwise
///   about the slot's top-left, then emit a normal horizontal `GlyphRun` at that
///   origin — the rotation lays the glyphs down the tall slot.
/// - `upright`: no rotation; one single-char `GlyphRun` per char, sharing the
///   slot's x (centered on the line column) and advancing down Y by ≈ font_size.
///   Decoration is skipped for upright (documented).
fn emit_text_vertical(
    b: &LayoutBox,
    style: &ComputedStyle,
    text: &str,
    q: &FontQuery<'_>,
    fonts: &FontDb,
    out: &mut Vec<PaintCmd>,
) {
    let c = b.dimensions().content;
    let lm = fonts.line_metrics(q);
    let ascent = lm.ascent;
    match style.text_orientation {
        TextOrientation::Upright => {
            // Stack one glyph per char down the column. Center each on the column
            // x (slot is `c.width` wide); advance Y by ≈ font_size.
            let step = style.font_size;
            let mut y = c.y;
            for ch in text.chars() {
                let mut s = String::new();
                s.push(ch);
                out.push(PaintCmd::GlyphRun {
                    origin: (c.x + (c.width - fonts.advance_width(&s, q)) / 2.0, y),
                    text: s,
                    font_size: style.font_size,
                    weight: style.font_weight,
                    style: style.font_style,
                    family: style.font_family.clone(),
                    color: style.color,
                    ascent,
                    letter_spacing: style.letter_spacing,
                    word_spacing: style.word_spacing,
                    features: style.run_features(b.half), // E46-M2
                    kerning: style.font_kerning,
                    variations: style.font_variations().to_vec(), // E46-M3
                });
                y += step;
            }
        }
        // Mixed ≈ Sideways: a single CW90-rotated horizontal run.
        TextOrientation::Mixed | TextOrientation::Sideways => {
            // Pivot the +90° clockwise rotation about `(ox,oy)`, the text's top:
            // M = T(o)·RotateCW90·T(-o). The row matrix for CW90 is
            // [0, 1, -1, 0, tx, ty] (x'=-y, y'=x, then re-translate to the pivot).
            let (ox, oy) = (vertical_top(&c, &lm), c.y);
            let m = Transform::from_translate(ox, oy)
                .pre_concat(Transform::from_row(0.0, 1.0, -1.0, 0.0, 0.0, 0.0))
                .pre_concat(Transform::from_translate(-ox, -oy));
            out.push(PaintCmd::PushTransform {
                matrix: [m.sx, m.ky, m.kx, m.sy, m.tx, m.ty],
            });
            out.push(PaintCmd::GlyphRun {
                origin: (ox, oy),
                text: text.to_string(),
                font_size: style.font_size,
                weight: style.font_weight,
                style: style.font_style,
                family: style.font_family.clone(),
                color: style.color,
                ascent,
                letter_spacing: style.letter_spacing,
                word_spacing: style.word_spacing,
                features: style.run_features(b.half), // E46-M2
                kerning: style.font_kerning,
                variations: style.font_variations().to_vec(), // E46-M3
            });
            out.push(PaintCmd::PopTransform);
        }
    }
}

fn emit_text(b: &LayoutBox, styled: &StyledTree, fonts: &FontDb, out: &mut Vec<PaintCmd>) {
    let initial = ComputedStyle::initial();
    let style = b.style(styled).unwrap_or(&initial);
    let text = b.text().unwrap_or("");
    if text.is_empty() {
        return;
    }
    let c = b.dimensions().content;
    let half = b.half.then(|| style.run_features(true));
    let q = FontQuery {
        family: &style.font_family,
        style: style.font_style,
        weight: style.font_weight,
        size: style.font_size,
        letter_spacing: style.letter_spacing,
        word_spacing: style.word_spacing,
        features: half.as_deref().unwrap_or(style.font_features()), // E46-M1, E140-M2
        kerning: style.font_kerning,
        variations: style.font_variations(), // E46-M3
    };
    let lm = fonts.line_metrics(&q);
    let symbol = || starfish_layout::marker_symbol(text, lm.ascent);
    if let Some((offset, size)) = (b.kind() == BoxKind::Marker).then(symbol).flatten() {
        // E108-M7: drawn, as fonts have them in any size.
        let top = (3.0 * (lm.ascent.round() - offset) / 2.0).floor();
        let rect = Rect { x: c.x.round(), y: (c.y + top).round(), width: size, height: size };
        let color = style.color;
        let round = |r: f32| Radii::from([r; 4]);
        out.push(match text {
            "\u{25AA}" => PaintCmd::FillRect { rect, color, radius: round(0.0), blend: BlendMode::Normal },
            "\u{25E6}" => PaintCmd::FillRing {
                outer: rect,
                outer_radius: round(size / 2.0),
                inner: Rect { x: rect.x + 1.0, y: rect.y + 1.0, width: size - 2.0, height: size - 2.0 },
                inner_radius: round(size / 2.0 - 1.0),
                color,
            },
            _ => PaintCmd::FillRect { rect, color, radius: round(size / 2.0), blend: BlendMode::Normal },
        });
        return;
    }
    // E108-M9: the lines of vertical text are drawn turned, as the text is.
    let vertical = style.writing_mode.is_vertical();
    let run = decoration::Run {
        b,
        style,
        text: if vertical { "" } else { text },
        q: &q,
        fonts,
        x: c.x,
        y: c.y,
        len: if vertical { c.height } else { c.width },
        ascent: lm.ascent,
        descent: lm.descent,
        vertical,
    };
    let has_lines = b.kind() == BoxKind::TextRun && !style.decoration_boxes().as_slice().is_empty();
    // text-shadow (E16-M3): paint the same shaped run, offset + in the shadow
    // color, just BEHIND the glyph run. A None shadow / fully transparent color
    // emits nothing (keeps shadowless pages byte-identical).
    // E96-M5: every layer, back to front (the first listed is on top).
    for s in style.text_shadow.iter().rev() {
        if s.color.a != 0 {
            // E108-M4: the lines of the text have the shadow, too.
            if b.kind() == BoxKind::TextRun && !vertical {
                let blur = s.blur > 0.0 && !style.decoration_boxes().as_slice().is_empty();
                if blur {
                    let filter = vec![FilterFn::Blur(s.blur / 2.0)];
                    out.push(PaintCmd::PushLayer { opacity: 1.0, filter, blend: BlendMode::Normal, mask: None });
                }
                let moved = decoration::Run { x: run.x + s.offset_x, y: run.y + s.offset_y, ..run };
                moved.draw(&decoration::UNDER_TEXT, Some(s.color), out);
                moved.draw(&decoration::OVER_TEXT, Some(s.color), out);
                if blur {
                    out.push(PaintCmd::PopLayer);
                }
            }
            out.push(PaintCmd::GlyphShadow {
                origin: (c.x + s.offset_x, c.y + s.offset_y),
                text: text.to_string(),
                font_size: style.font_size,
                weight: style.font_weight,
                style: style.font_style,
                family: style.font_family.clone(),
                color: s.color,
                ascent: lm.ascent,
                letter_spacing: style.letter_spacing,
                word_spacing: style.word_spacing,
                features: style.run_features(b.half), // E46-M2
                kerning: style.font_kerning,
                variations: style.font_variations().to_vec(), // E46-M3
                blur: s.blur.max(0.0),
            });
        }
    }
    // E18-M3 vertical writing modes: the layout slot is a tall narrow box
    // (w = line-height, h = inline advance). Emit a rotated/stacked glyph run.
    // Default (horizontal-tb) keeps the verbatim path below (byte-identical).
    if vertical {
        let lines = |of: &[TextDecorationLine], out: &mut Vec<PaintCmd>| {
            if has_lines {
                let (x, y) = (vertical_top(&c, &lm), c.y);
                out.push(PaintCmd::PushTransform { matrix: [0.0, 1.0, -1.0, 0.0, x + y, y - x] });
                decoration::Run { x, ..run }.draw(of, None, out);
                out.push(PaintCmd::PopTransform);
            }
        };
        lines(&decoration::UNDER_TEXT, out);
        emit_text_vertical(b, style, text, &q, fonts, out);
        lines(&decoration::OVER_TEXT, out);
        return;
    }
    if has_lines {
        run.draw(&decoration::UNDER_TEXT, None, out);
    }

    out.push(PaintCmd::GlyphRun {
        origin: (c.x, c.y),
        text: text.to_string(),
        font_size: style.font_size,
        weight: style.font_weight,
        style: style.font_style,
        family: style.font_family.clone(),
        color: style.color,
        ascent: lm.ascent,
        letter_spacing: style.letter_spacing,
        word_spacing: style.word_spacing,
        features: style.run_features(b.half), // E46-M2
        kerning: style.font_kerning,
        variations: style.font_variations().to_vec(), // E46-M3
    });
    crate::selection::paint(b, style, lm.ascent, out); // E101-M2: its selected part

    // E41-M3: text-emphasis marks — only for real text runs, never markers.
    if b.kind() == BoxKind::TextRun {
        if let Some(mark) = &style.text_emphasis {
            emit_emphasis_marks(text, &c, style, mark, &lm, fonts, &q, out);
        }
    }

    // text-decoration lines — only for real text runs, never markers (§4.1).
    if has_lines {
        run.draw(&decoration::OVER_TEXT, None, out);
    }
}

/// E41-M3: draw a `text-emphasis` mark centered over (or under) each non-space
/// base character of the run. The mark color defaults to the element's `color`.
///
/// Per-char x-centers come from cumulative `advance_width` of the char prefix
/// (so letter/word-spacing are honored). Shapes:
/// - `Dot`/`Sesame`: a small disc, radius ~0.1em. `open` → a stroked ring.
///   (Sesame is approximated by a dot.)
/// - `Circle`: a slightly larger disc/ring (~0.13em).
/// - `DoubleCircle`: an outer ring + an inner disc/ring (approximation).
/// - `Triangle`: a small filled/stroked triangle (`SvgGeom::Path`).
/// - `Str(s)`: the string drawn as a tiny `GlyphRun` (~0.5em) centered per char.
#[allow(clippy::too_many_arguments)]
fn emit_emphasis_marks(
    text: &str,
    c: &Rect,
    style: &ComputedStyle,
    mark: &EmphasisMark,
    lm: &starfish_layout::LineMetrics,
    fonts: &FontDb,
    q: &FontQuery,
    out: &mut Vec<PaintCmd>,
) {
    let color = style.text_emphasis_color.unwrap_or(style.color);
    if color.a == 0 {
        return;
    }
    let em = style.font_size;
    // Mark band: over → above the content top; under → below the descent.
    let mark_size = em * 0.25;
    let cy = if style.text_emphasis_over {
        c.y - mark_size * 0.6
    } else {
        c.y + lm.ascent + lm.descent + mark_size * 0.6
    };

    let chars: Vec<char> = text.chars().collect();
    let mut prefix = String::new();
    let mut prev_w = 0.0f32;
    for ch in chars {
        prefix.push(ch);
        let cum = fonts.advance_width(&prefix, q);
        let advance = cum - prev_w;
        let center_x = c.x + prev_w + advance / 2.0;
        prev_w = cum;
        if !starfish_layout::takes_emphasis_mark(ch) {
            continue;
        }
        emit_one_mark(center_x, cy, em, mark, color, q, fonts, out);
    }
}

/// E41-M3: emit one emphasis mark centered at `(cx, cy)`.
#[allow(clippy::too_many_arguments)]
fn emit_one_mark(
    cx: f32,
    cy: f32,
    em: f32,
    mark: &EmphasisMark,
    color: Rgba,
    q: &FontQuery,
    fonts: &FontDb,
    out: &mut Vec<PaintCmd>,
) {
    let (fill_c, stroke_c, sw) = if mark.filled {
        (Some(color), None, 0.0)
    } else {
        (None, Some(color), (em * 0.04).max(0.75))
    };
    match &mark.shape {
        // Sesame is approximated by a dot (a small disc).
        EmphasisShape::Dot | EmphasisShape::Sesame => {
            let r = em * 0.1;
            emit_shape(
                SvgGeom::Ellipse { cx, cy, rx: r, ry: r },
                fill_c,
                stroke_c,
                sw,
                out,
            );
        }
        EmphasisShape::Circle => {
            let r = em * 0.13;
            emit_shape(
                SvgGeom::Ellipse { cx, cy, rx: r, ry: r },
                fill_c,
                stroke_c,
                sw,
                out,
            );
        }
        // Approximation: an outer ring + an inner disc/ring.
        EmphasisShape::DoubleCircle => {
            let r = em * 0.14;
            emit_shape(
                SvgGeom::Ellipse { cx, cy, rx: r, ry: r },
                None,
                Some(color),
                (em * 0.04).max(0.75),
                out,
            );
            let ri = em * 0.06;
            emit_shape(
                SvgGeom::Ellipse { cx, cy, rx: ri, ry: ri },
                fill_c,
                stroke_c,
                sw,
                out,
            );
        }
        EmphasisShape::Triangle => {
            let r = em * 0.13;
            // Upward-pointing equilateral-ish triangle centered on (cx, cy).
            let pts = [
                (cx, cy - r),
                (cx - r, cy + r),
                (cx + r, cy + r),
            ];
            emit_shape(
                SvgGeom::Path(crate::svg_path::points_to_ops(&pts, true)),
                fill_c,
                stroke_c,
                sw,
                out,
            );
        }
        // Draw the string small + centered as its own glyph run.
        EmphasisShape::Str(s) => {
            let size = (em * 0.5).max(1.0);
            let w = fonts.advance_width(s, q) * (size / em.max(1.0));
            let mark_lm = fonts.line_metrics(&FontQuery { size, ..*q });
            out.push(PaintCmd::GlyphRun {
                origin: (cx - w / 2.0, cy - mark_lm.ascent / 2.0),
                text: s.clone(),
                font_size: size,
                weight: q.weight,
                style: q.style,
                family: q.family.to_vec(),
                color,
                ascent: mark_lm.ascent,
                letter_spacing: 0.0,
                word_spacing: 0.0,
                features: q.features.to_vec(), // E46-M1
                kerning: q.kerning,
                variations: q.variations.to_vec(), // E46-M3
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use starfish_css::parse_stylesheet;
    use starfish_html::parse;
    use starfish_layout::layout;
    use starfish_style::style_tree;

    use crate::font::FontMeasurer;
    use starfish_net::{file_url_from_path, LocalLoader, Url};

    fn list(html: &str, css: &str) -> Vec<PaintCmd> {
        let doc = parse(html);
        let sheet = parse_stylesheet(css);
        let styled = style_tree(&doc, &[sheet]);
        let fonts = FontDb::load().unwrap();
        let images = ImageStore::new(Url::parse("file:///").unwrap(), &LocalLoader);
        let root = layout(&doc, &styled, 800.0, &FontMeasurer(&fonts), &images);
        build_display_list(&root, &styled, &fonts, &images, &doc, root.page_extent(&styled, (0.0, 0.0)))
    }

    #[test]
    fn background_before_border_before_text() {
        let cmds = list(
            "<html><body><div id='d'><p>hi</p></div></body></html>",
            "body{margin:0} #d{background:#ff0000;border:2px solid #0000ff}",
        );
        // first fill is the div background (red), then border fills (blue),
        // then the glyph run.
        let first_bg = cmds.iter().position(
            |c| matches!(c, PaintCmd::FillRect { color, .. } if color.r == 255 && color.b == 0),
        );
        let first_border = cmds.iter().position(
            |c| matches!(c, PaintCmd::FillRect { color, .. } if color.b == 255 && color.r == 0),
        );
        let first_glyph = cmds
            .iter()
            .position(|c| matches!(c, PaintCmd::GlyphRun { .. }));
        let (bg, border, glyph) = (
            first_bg.expect("bg"),
            first_border.expect("border"),
            first_glyph.expect("glyph"),
        );
        assert!(bg < border, "bg {bg} before border {border}");
        assert!(border < glyph, "border {border} before glyph {glyph}");
    }

    #[test]
    fn div_with_bg_emits_fillrect_at_its_rect() {
        let cmds = list(
            "<html><body><div id='d'>x</div></body></html>",
            "body{margin:0} #d{width:100px;height:50px;background:#00ff00}",
        );
        let found = cmds.iter().any(|c| {
            matches!(
                c,
                PaintCmd::FillRect { color, rect, .. }
                    if color.g == 255 && color.r == 0 && rect.width == 100.0
            )
        });
        assert!(found, "expected a green 100px-wide fill rect: {cmds:?}");
    }

    #[test]
    fn transparent_no_border_emits_no_fillrect() {
        let cmds = list("<html><body><p>hi</p></body></html>", "body{margin:0}");
        assert!(
            !cmds.iter().any(|c| matches!(c, PaintCmd::FillRect { .. })),
            "no fills expected for a plain paragraph: {cmds:?}"
        );
        assert!(cmds.iter().any(|c| matches!(c, PaintCmd::GlyphRun { .. })));
    }

    #[test]
    fn text_run_carries_parent_color_and_size() {
        let cmds = list(
            "<html><body><p>hi</p></body></html>",
            "body{margin:0} p{color:#0000ff;font-size:20px}",
        );
        let glyph = cmds.iter().find_map(|c| match c {
            PaintCmd::GlyphRun {
                color,
                font_size,
                text,
                ..
            } => Some((*color, *font_size, text.clone())),
            _ => None,
        });
        let (color, fs, text) = glyph.expect("glyph run");
        assert_eq!(
            color,
            Rgba {
                r: 0,
                g: 0,
                b: 255,
                a: 255
            }
        );
        assert_eq!(fs, 20.0);
        assert_eq!(text, "hi");
    }

    // --- E2-M1: text-decoration, list markers, inline-block ---

    /// The glyph run + its content rect for the first text run matching `t`.
    fn glyph_with_origin(cmds: &[PaintCmd], t: &str) -> (f32, f32, f32) {
        cmds.iter()
            .find_map(|c| match c {
                PaintCmd::GlyphRun { origin, text, .. } if text == t => {
                    Some((origin.0, origin.1, 0.0))
                }
                _ => None,
            })
            .unwrap_or_else(|| panic!("no glyph run {t:?}"))
    }

    #[test]
    fn underline_emits_fillrect_below_baseline() {
        let cmds = list(
            "<html><body><p>hi</p></body></html>",
            "body{margin:0} p{margin:0;color:#000000;font-size:20px;text-decoration:underline}",
        );
        // exactly one fill rect (the underline) at baseline+1.
        let fills: Vec<&PaintCmd> = cmds
            .iter()
            .filter(|c| matches!(c, PaintCmd::FillRect { .. }))
            .collect();
        assert_eq!(fills.len(), 1, "expected one underline rect: {cmds:?}");
        // locate the glyph run to recover its content x/y and width.
        let (gx, gy, _) = glyph_with_origin(&cmds, "hi");
        let (rect, color) = match fills[0] {
            PaintCmd::FillRect { rect, color, .. } => (*rect, *color),
            _ => unreachable!(),
        };
        assert_eq!(rect.x, gx);
        assert!(rect.width > 0.0);
        assert_eq!(rect.height, 2.0); // a tenth of the font size
        assert_eq!(
            color,
            Rgba {
                r: 0,
                g: 0,
                b: 0,
                a: 255
            }
        );
        // y ≈ content.y + ascent + 1; assert it's below the glyph origin.
        assert!(rect.y > gy);
    }

    #[test]
    fn combined_decoration_emits_three_rects() {
        let cmds = list(
            "<html><body><p>hi</p></body></html>",
            "body{margin:0} p{margin:0;font-size:20px;\
             text-decoration-line:underline overline line-through}",
        );
        let fills = cmds
            .iter()
            .filter(|c| matches!(c, PaintCmd::FillRect { .. }))
            .count();
        assert_eq!(fills, 3, "underline+overline+line-through: {cmds:?}");
    }

    // --- E41-M1: text-decoration-color / -style ---

    #[test]
    fn decoration_color_overrides_text_color() {
        // text color black, decoration color red → the underline rect is red.
        let cmds = list(
            "<html><body><p>hi</p></body></html>",
            "body{margin:0} p{margin:0;color:#000000;font-size:20px;\
             text-decoration:underline red}",
        );
        let fills: Vec<&PaintCmd> = cmds
            .iter()
            .filter(|c| matches!(c, PaintCmd::FillRect { .. }))
            .collect();
        assert_eq!(fills.len(), 1, "expected one underline rect: {cmds:?}");
        let color = match fills[0] {
            PaintCmd::FillRect { color, .. } => *color,
            _ => unreachable!(),
        };
        assert_eq!(color, Rgba { r: 255, g: 0, b: 0, a: 255 });
    }

    #[test]
    fn decoration_double_emits_two_rects() {
        let cmds = list(
            "<html><body><p>hi</p></body></html>",
            "body{margin:0} p{margin:0;font-size:20px;\
             text-decoration:underline double}",
        );
        let fills = cmds
            .iter()
            .filter(|c| matches!(c, PaintCmd::FillRect { .. }))
            .count();
        assert_eq!(fills, 2, "double underline → two rects: {cmds:?}");
    }

    #[test]
    fn decoration_dotted_emits_stroke_line() {
        let cmds = list(
            "<html><body><p>hi</p></body></html>",
            "body{margin:0} p{margin:0;font-size:20px;\
             text-decoration:underline dotted}",
        );
        assert!(
            cmds.iter().any(|c| matches!(
                c,
                PaintCmd::StrokeLine { style: TextDecorationStyle::Dotted, .. }
            )),
            "dotted underline → a dotted StrokeLine: {cmds:?}"
        );
        // No FillRect underline in the dotted path.
        assert!(
            !cmds
                .iter()
                .any(|c| matches!(c, PaintCmd::FillRect { .. })),
            "dotted underline must not emit a FillRect: {cmds:?}"
        );
    }

    #[test]
    fn dotted_line_goes_on_through_inline_boxes() {
        // E134-M3: each run draws its part of one pattern.
        let cmds = list(
            "<html><body><p>foo<span>bar</span>baz</p></body></html>",
            "body{margin:0} p{margin:0;font-size:20px;text-decoration:underline dotted red}",
        );
        let ends = |c: &PaintCmd| match c {
            PaintCmd::StrokeLine { from, to, .. } => Some((from.0, to.0)),
            _ => None,
        };
        let ends: Vec<_> = cmds.iter().filter_map(ends).collect();
        assert!(ends.len() >= 3 && ends.iter().all(|e| *e == ends[0]), "{ends:?}");
    }

    #[test]
    fn decoration_wavy_emits_stroke_segments() {
        let cmds = list(
            "<html><body><p>hi</p></body></html>",
            "body{margin:0} p{margin:0;font-size:20px;\
             text-decoration:underline wavy}",
        );
        let wave = |c: &PaintCmd| matches!(c, PaintCmd::StrokeLine { style: TextDecorationStyle::Wavy, .. });
        assert!(cmds.iter().any(wave), "{cmds:?}");
    }

    #[test]
    fn decoration_solid_default_byte_identical() {
        // Solid + default color must keep the single-rect path (one FillRect,
        // text color), unchanged from the pre-E41 behavior.
        let cmds = list(
            "<html><body><p>hi</p></body></html>",
            "body{margin:0} p{margin:0;color:#000000;font-size:20px;text-decoration:underline}",
        );
        let fills: Vec<&PaintCmd> = cmds
            .iter()
            .filter(|c| matches!(c, PaintCmd::FillRect { .. }))
            .collect();
        assert_eq!(fills.len(), 1, "solid default → one rect: {cmds:?}");
        assert!(
            !cmds
                .iter()
                .any(|c| matches!(c, PaintCmd::StrokeLine { .. })),
            "solid default → no StrokeLine: {cmds:?}"
        );
    }

    // --- E41-M2: text-decoration-thickness / text-underline-offset ---

    #[test]
    fn decoration_thickness_sets_rect_height() {
        let cmds = list(
            "<html><body><p>hi</p></body></html>",
            "body{margin:0} p{margin:0;font-size:20px;\
             text-decoration:underline;text-decoration-thickness:4px}",
        );
        let fills: Vec<&PaintCmd> = cmds
            .iter()
            .filter(|c| matches!(c, PaintCmd::FillRect { .. }))
            .collect();
        assert_eq!(fills.len(), 1, "expected one underline rect: {cmds:?}");
        let height = match fills[0] {
            PaintCmd::FillRect { rect, .. } => rect.height,
            _ => unreachable!(),
        };
        assert_eq!(height, 4.0, "thickness:4px → rect height 4: {cmds:?}");
    }

    #[test]
    fn decoration_underline_offset_lowers_y() {
        // The same paragraph with/without a 6px offset: the offset underline's
        // y is exactly 6px lower than the default.
        let underline_y = |css: &str| {
            let cmds = list("<html><body><p>hi</p></body></html>", css);
            cmds.iter()
                .find_map(|c| match c {
                    PaintCmd::FillRect { rect, .. } => Some(rect.y),
                    _ => None,
                })
                .expect("an underline FillRect")
        };
        let base = underline_y(
            "body{margin:0} p{margin:0;font-size:20px;text-decoration:underline}",
        );
        let offset = underline_y(
            "body{margin:0} p{margin:0;font-size:20px;\
             text-decoration:underline;text-underline-offset:6px}",
        );
        // From the baseline, not from below the gap there is without one.
        assert_eq!(offset, base - 1.0 + 6.0, "offset:6px → underline 6px lower");
    }

    // --- E41-M3: text-emphasis marks ---

    #[test]
    fn emphasis_emits_one_mark_per_nonspace_char() {
        // "abcd" → 4 base chars → 4 emphasis-mark SvgShapes (above the run).
        let cmds = list(
            "<html><body><p>abcd</p></body></html>",
            "body{margin:0} p{margin:0;font-size:20px;text-emphasis:filled dot}",
        );
        let gy = cmds
            .iter()
            .find_map(|c| match c {
                PaintCmd::GlyphRun { origin, .. } => Some(origin.1),
                _ => None,
            })
            .expect("a glyph run");
        let marks: Vec<&PaintCmd> = cmds
            .iter()
            .filter(|c| matches!(c, PaintCmd::SvgShape { .. }))
            .collect();
        assert_eq!(marks.len(), 4, "one mark per base char: {cmds:?}");
        // Over marks sit above the content top (≈ glyph origin y).
        for m in &marks {
            if let PaintCmd::SvgShape { bbox, .. } = m {
                assert!(bbox.y < gy, "over mark above run top: {bbox:?} vs {gy}");
            }
        }
    }

    #[test]
    fn emphasis_skips_invisible_characters() {
        let cmds = list(
            "<html><body><p>a\u{AD}\u{200D}\u{80}\u{1FFFE}b</p></body></html>",
            "body{margin:0} p{margin:0;font-size:20px;text-emphasis:filled dot}",
        );
        let marks = cmds.iter().filter(|c| matches!(c, PaintCmd::SvgShape { .. })).count();
        assert_eq!(marks, 2, "{cmds:?}");
    }

    #[test]
    fn emphasis_skips_punctuation() {
        // E134-M4: but `&` is a word.
        let cmds = list(
            "<html><body><p>(a-b)&amp;c!</p></body></html>",
            "body{margin:0} p{margin:0;font-size:20px;text-emphasis:filled dot}",
        );
        let marks = cmds.iter().filter(|c| matches!(c, PaintCmd::SvgShape { .. })).count();
        assert_eq!(marks, 4, "{cmds:?}");
    }

    #[test]
    fn emphasis_color_overrides_text_color() {
        let cmds = list(
            "<html><body><p>x</p></body></html>",
            "body{margin:0} p{margin:0;color:#000000;font-size:20px;\
             text-emphasis:filled dot red}",
        );
        let colored = cmds.iter().any(|c| matches!(
            c,
            PaintCmd::SvgShape { fill: Some(SvgPaint::Color(col)), .. }
                if col.r == 255 && col.g == 0 && col.b == 0
        ));
        assert!(colored, "expected a red emphasis mark: {cmds:?}");
    }

    #[test]
    fn emphasis_open_uses_stroke() {
        let cmds = list(
            "<html><body><p>x</p></body></html>",
            "body{margin:0} p{margin:0;font-size:20px;text-emphasis:open circle}",
        );
        let stroked = cmds.iter().any(|c| matches!(
            c,
            PaintCmd::SvgShape { fill: None, stroke: Some(_), .. }
        ));
        assert!(stroked, "open mark → stroked (no fill): {cmds:?}");
    }

    #[test]
    fn emphasis_under_below_run() {
        let cmds = list(
            "<html><body><p>x</p></body></html>",
            "body{margin:0} p{margin:0;font-size:20px;\
             text-emphasis:filled dot;text-emphasis-position:under}",
        );
        let (_, gy, _) = glyph_with_origin(&cmds, "x");
        let below = cmds.iter().any(|c| matches!(
            c,
            PaintCmd::SvgShape { bbox, .. } if bbox.y > gy
        ));
        assert!(below, "under mark below run top: {cmds:?}");
    }

    #[test]
    fn no_emphasis_emits_no_marks() {
        // No text-emphasis → no SvgShape marks (byte-identical text path).
        let cmds = list(
            "<html><body><p>hi</p></body></html>",
            "body{margin:0} p{margin:0;font-size:20px}",
        );
        assert!(
            !cmds.iter().any(|c| matches!(c, PaintCmd::SvgShape { .. })),
            "no marks without text-emphasis: {cmds:?}"
        );
    }

    #[test]
    fn marker_emits_bullet() {
        let cmds = list(
            "<html><body><ul><li>a</li></ul></body></html>",
            "body{margin:0}",
        );
        assert!(
            cmds.iter()
                .any(|c| matches!(c, PaintCmd::FillRect { rect, .. } if rect.width == 5.0)),
            "expected a bullet: {cmds:?}"
        );
    }

    #[test]
    fn decimal_marker_emits_number_glyph() {
        let cmds = list(
            "<html><body><ol><li>x</li></ol></body></html>",
            "body{margin:0}",
        );
        assert!(
            cmds.iter()
                .any(|c| matches!(c, PaintCmd::GlyphRun { text, .. } if text == "1.")),
            "expected a '1.' glyph run: {cmds:?}"
        );
    }

    #[test]
    fn marker_pseudo_colors_bullet() {
        // E35-M1: `li::marker{color:#f00}` paints the default bullet glyph red.
        let cmds = list(
            "<html><body><ul><li>a</li></ul></body></html>",
            "body{margin:0} li::marker { color: #ff0000 }",
        );
        let bullet = cmds.iter().find_map(|c| match c {
            PaintCmd::FillRect { color, rect, .. } if rect.width == 5.0 => Some(*color),
            _ => None,
        });
        assert_eq!(
            bullet,
            Some(Rgba {
                r: 255,
                g: 0,
                b: 0,
                a: 255
            }),
            "expected a red bullet: {cmds:?}"
        );
    }

    #[test]
    fn marker_pseudo_content_replaces_text() {
        // E35-M1: `::marker{content:"X "}` replaces the bullet glyph text.
        let cmds = list(
            "<html><body><ul><li>a</li></ul></body></html>",
            "body{margin:0} li::marker { content: \"X \" }",
        );
        assert!(
            cmds.iter()
                .any(|c| matches!(c, PaintCmd::GlyphRun { text, .. } if text == "X ")),
            "expected replaced marker text 'X ': {cmds:?}"
        );
        // The default bullet glyph must be gone.
        assert!(
            !cmds
                .iter()
                .any(|c| matches!(c, PaintCmd::GlyphRun { text, .. } if text == "\u{2022}")),
            "default bullet should be replaced: {cmds:?}"
        );
    }

    #[test]
    fn first_letter_pseudo_enlarges_and_colors() {
        // E35-M3: `p::first-letter{font-size:2em;color:#c00}` → the "H" glyph
        // run paints red at the enlarged size; the rest stays default.
        let cmds = list(
            "<html><body><p>Hello</p></body></html>",
            "body{margin:0} p{font-size:16px;color:#000} \
             p::first-letter { font-size: 2em; color: #cc0000 }",
        );
        let h = cmds.iter().find_map(|c| match c {
            PaintCmd::GlyphRun {
                text,
                color,
                font_size,
                ..
            } if text == "H" => Some((*color, *font_size)),
            _ => None,
        });
        assert_eq!(
            h,
            Some((
                Rgba {
                    r: 0xcc,
                    g: 0,
                    b: 0,
                    a: 255
                },
                32.0
            )),
            "expected a red 32px 'H': {cmds:?}"
        );
        // The remainder "ello" keeps the default black, 16px.
        let rest = cmds.iter().find_map(|c| match c {
            PaintCmd::GlyphRun {
                text,
                color,
                font_size,
                ..
            } if text == "ello" => Some((*color, *font_size)),
            _ => None,
        });
        assert_eq!(
            rest,
            Some((
                Rgba {
                    r: 0,
                    g: 0,
                    b: 0,
                    a: 255
                },
                16.0
            )),
            "expected default 'ello': {cmds:?}"
        );
    }

    #[test]
    fn inline_block_paints_its_background() {
        let cmds = list(
            "<html><body><div><span class='ib'>x</span></div></body></html>",
            "body{margin:0} div{margin:0} \
             .ib{display:inline-block;width:50px;height:20px;background:#00ff00}",
        );
        let found = cmds.iter().any(|c| {
            matches!(
                c,
                PaintCmd::FillRect { color, rect, .. }
                    if color.g == 255 && color.r == 0 && rect.width == 50.0
            )
        });
        assert!(
            found,
            "expected a green 50px-wide inline-block bg: {cmds:?}"
        );
    }

    // --- E2-M2: float / positioned paint ordering ---

    /// Index of the first FillRect whose color matches a predicate.
    fn first_fill(cmds: &[PaintCmd], pred: impl Fn(&Rgba) -> bool) -> Option<usize> {
        cmds.iter()
            .position(|c| matches!(c, PaintCmd::FillRect { color, .. } if pred(color)))
    }

    #[test]
    fn paint_order_inflow_then_float_then_positioned() {
        // An in-flow div (red bg), a left float (green bg), and an absolute div
        // (blue bg): float bg paints after in-flow bg; absolute after float.
        let cmds = list(
            "<html><body><div id='wrap'>\
             <div id='n'></div>\
             <div id='f'></div>\
             <div id='a'></div>\
             </div></body></html>",
            "body{margin:0} #wrap{position:relative} \
             #n{background:#ff0000;height:20px} \
             #f{float:left;width:40px;height:20px;background:#00ff00} \
             #a{position:absolute;top:0;left:0;width:30px;height:20px;background:#0000ff}",
        );
        let red =
            first_fill(&cmds, |c| c.r == 255 && c.g == 0 && c.b == 0).expect("in-flow red bg");
        let green =
            first_fill(&cmds, |c| c.g == 255 && c.r == 0 && c.b == 0).expect("float green bg");
        let blue = first_fill(&cmds, |c| c.b == 255 && c.r == 0 && c.g == 0).expect("abs blue bg");
        assert!(red < green, "in-flow {red} before float {green}");
        assert!(green < blue, "float {green} before positioned {blue}");
    }

    // E54-M1: positioned bucket sorts by z-index (higher paints last/on top).
    #[test]
    fn paint_order_positioned_sorted_by_z_index() {
        // Two overlapping abspos boxes: #a (FIRST in source, z-index:2, red) and
        // #b (SECOND in source, z-index:1, blue). The higher z (#a) must paint
        // LAST despite coming first in source order.
        let cmds = list(
            "<html><body><div id='wrap'>\
             <div id='a'></div>\
             <div id='b'></div>\
             </div></body></html>",
            "body{margin:0} #wrap{position:relative} \
             #a{position:absolute;top:0;left:0;width:30px;height:20px;background:#ff0000;z-index:2} \
             #b{position:absolute;top:0;left:0;width:30px;height:20px;background:#0000ff;z-index:1}",
        );
        let red = first_fill(&cmds, |c| c.r == 255 && c.g == 0 && c.b == 0).expect("red z2");
        let blue = first_fill(&cmds, |c| c.b == 255 && c.r == 0 && c.g == 0).expect("blue z1");
        assert!(blue < red, "z1 blue {blue} before z2 red {red} (z-index, not source)");
    }

    // E54-M1: equal z-index keeps source/tree order (stable sort).
    #[test]
    fn paint_order_positioned_equal_z_keeps_tree_order() {
        let cmds = list(
            "<html><body><div id='wrap'>\
             <div id='a'></div>\
             <div id='b'></div>\
             </div></body></html>",
            "body{margin:0} #wrap{position:relative} \
             #a{position:absolute;top:0;left:0;width:30px;height:20px;background:#ff0000;z-index:1} \
             #b{position:absolute;top:0;left:0;width:30px;height:20px;background:#0000ff;z-index:1}",
        );
        let red = first_fill(&cmds, |c| c.r == 255 && c.g == 0 && c.b == 0).expect("red");
        let blue = first_fill(&cmds, |c| c.b == 255 && c.r == 0 && c.g == 0).expect("blue");
        assert!(red < blue, "equal z: source order (red {red} before blue {blue})");
    }

    // E54-M2: a high-z child inside a low-z positioned parent (which establishes a
    // stacking context because it has z-index) is CONFINED to the parent's context.
    // The child's z:100 cannot lift it above the parent's z:2 sibling — the whole
    // parent subtree (incl. child) paints before the sibling.
    #[test]
    fn paint_order_stacking_context_confines_child() {
        // #parent (z:1, red) contains #child (z:100, green); #sibling (z:2, blue)
        // is a sibling of #parent. Despite child z:100 > sibling z:2, the child is
        // confined to parent's z:1 context, so sibling (z:2) paints on top of the
        // whole parent subtree → child green before sibling blue.
        let cmds = list(
            "<html><body><div id='wrap'>\
             <div id='parent'><div id='child'></div></div>\
             <div id='sibling'></div>\
             </div></body></html>",
            "body{margin:0} #wrap{position:relative} \
             #parent{position:absolute;top:0;left:0;width:30px;height:20px;background:#ff0000;z-index:1} \
             #child{position:absolute;top:0;left:0;width:10px;height:10px;background:#00ff00;z-index:100} \
             #sibling{position:absolute;top:0;left:0;width:30px;height:20px;background:#0000ff;z-index:2}",
        );
        let child = first_fill(&cmds, |c| c.g == 255 && c.r == 0 && c.b == 0).expect("child green");
        let sibling = first_fill(&cmds, |c| c.b == 255 && c.r == 0 && c.g == 0).expect("sibling blue");
        assert!(
            child < sibling,
            "z:100 child confined to z:1 parent context paints before z:2 sibling \
             (child {child} before sibling {sibling})"
        );
    }

    // E54-M2: a z-index:auto positioned parent does NOT establish a stacking
    // context, so its positioned child bubbles up into the nearest context and can
    // interleave by z-index with the parent's siblings.
    #[test]
    fn paint_order_auto_positioned_parent_bubbles_child() {
        // #parent (position:absolute, z-index:auto → no context) contains #child
        // (z:5, green); #sibling (z:3, blue) is a sibling of #parent. The child
        // bubbles into #wrap's context, so child z:5 paints ABOVE sibling z:3.
        let cmds = list(
            "<html><body><div id='wrap'>\
             <div id='parent'><div id='child'></div></div>\
             <div id='sibling'></div>\
             </div></body></html>",
            "body{margin:0} #wrap{position:relative} \
             #parent{position:absolute;top:0;left:0;width:30px;height:20px;background:#ff0000} \
             #child{position:absolute;top:0;left:0;width:10px;height:10px;background:#00ff00;z-index:5} \
             #sibling{position:absolute;top:0;left:0;width:30px;height:20px;background:#0000ff;z-index:3}",
        );
        let child = first_fill(&cmds, |c| c.g == 255 && c.r == 0 && c.b == 0).expect("child green");
        let sibling = first_fill(&cmds, |c| c.b == 255 && c.r == 0 && c.g == 0).expect("sibling blue");
        assert!(
            sibling < child,
            "auto-positioned parent does not confine: z:5 child bubbles above z:3 \
             sibling (sibling {sibling} before child {child})"
        );
    }

    // E54-M3: a negative-z positioned child paints BEHIND its context's in-flow
    // content (CSS 2.1 layer 2 before layers 3-5), while a positive-z one stays in
    // front (layer 7). #wrap holds in-flow red text/bg; #neg (z:-1, green) must
    // paint before the in-flow content; #pos (z:1, blue) after it.
    #[test]
    fn paint_order_negative_z_behind_inflow() {
        // E54-M3
        let cmds = list(
            "<html><body><div id='wrap'>\
             <div id='neg'></div>\
             <div id='content'>x</div>\
             <div id='pos'></div>\
             </div></body></html>",
            "body{margin:0} #wrap{position:relative} \
             #neg{position:absolute;top:0;left:0;width:30px;height:20px;background:#00ff00;z-index:-1} \
             #content{background:#ff0000;height:20px} \
             #pos{position:absolute;top:0;left:0;width:30px;height:20px;background:#0000ff;z-index:1}",
        );
        let neg = first_fill(&cmds, |c| c.g == 255 && c.r == 0 && c.b == 0).expect("neg green");
        let content =
            first_fill(&cmds, |c| c.r == 255 && c.g == 0 && c.b == 0).expect("in-flow red bg");
        let pos = first_fill(&cmds, |c| c.b == 255 && c.r == 0 && c.g == 0).expect("pos blue");
        assert!(neg < content, "z:-1 child {neg} behind in-flow content {content}");
        assert!(content < pos, "in-flow content {content} behind z:1 child {pos}");
    }

    #[test]
    fn inflow_only_display_list_unchanged() {
        // The existing in-flow-only corpus must produce an identical display list
        // under the new three-pass build_display_list (passes 2/3 empty).
        let cmds = list(
            "<html><body><div id='d'><p>hi</p></div></body></html>",
            "body{margin:0} #d{background:#ff0000;border:2px solid #0000ff}",
        );
        // Same shape/order as background_before_border_before_text expects.
        let bg = cmds.iter().position(
            |c| matches!(c, PaintCmd::FillRect { color, .. } if color.r == 255 && color.b == 0),
        );
        let border = cmds.iter().position(
            |c| matches!(c, PaintCmd::FillRect { color, .. } if color.b == 255 && color.r == 0),
        );
        let glyph = cmds
            .iter()
            .position(|c| matches!(c, PaintCmd::GlyphRun { .. }));
        let (bg, border, glyph) = (
            bg.expect("bg"),
            border.expect("border"),
            glyph.expect("glyph"),
        );
        assert!(bg < border && border < glyph);
        // No float/positioned content → display list is exactly the in-flow walk:
        // div bg + 4 border edges + glyph = 6 commands.
        assert_eq!(cmds.len(), 6, "unexpected extra commands: {cmds:?}");
    }

    #[test]
    fn marker_is_not_decorated() {
        // <ul> with underline; the bullet must have no decoration rect.
        let cmds = list(
            "<html><body><ul><li>a</li></ul></body></html>",
            "body{margin:0} ul{text-decoration:underline} li{text-decoration:underline}",
        );
        // The bullet, and an underline of the "a" TextRun only.
        let fills = cmds
            .iter()
            .filter(|c| matches!(c, PaintCmd::FillRect { .. }))
            .count();
        assert_eq!(
            fills, 2,
            "only the text run is decorated, not the marker: {cmds:?}"
        );
    }

    // --- E2-M4: <img> display-list emission ---

    /// Write a 2×2 PNG into a fresh temp dir, returning the dir, and build the
    /// display list for `html` resolving images against that dir.
    fn list_with_fixture(html: &str, css: &str) -> Vec<PaintCmd> {
        use std::path::PathBuf;
        use std::sync::atomic::{AtomicU32, Ordering};
        static N: AtomicU32 = AtomicU32::new(0);
        let n = N.fetch_add(1, Ordering::Relaxed);
        let dir: PathBuf =
            std::env::temp_dir().join(format!("starfish-dl-{}-{n}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut img = image::RgbaImage::new(2, 2);
        img.put_pixel(0, 0, image::Rgba([255, 0, 0, 255]));
        img.save(dir.join("px.png")).unwrap();

        let doc = parse(html);
        let sheet = parse_stylesheet(css);
        let styled = style_tree(&doc, &[sheet]);
        let fonts = FontDb::load().unwrap();
        let mut images = ImageStore::new(
            file_url_from_path(&dir.join("index.html")).unwrap(),
            &LocalLoader,
        );
        // Pre-pass decode (mirror render_html).
        images.get("px.png");
        let root = layout(&doc, &styled, 800.0, &FontMeasurer(&fonts), &images);
        build_display_list(&root, &styled, &fonts, &images, &doc, root.page_extent(&styled, (0.0, 0.0)))
    }

    #[test]
    fn decoded_img_emits_imageblit() {
        let cmds = list_with_fixture(
            "<html><body><img src='px.png' width='4' height='4'></body></html>",
            "body{margin:0}",
        );
        let blit = cmds.iter().find_map(|c| match c {
            PaintCmd::ImageBlit {
                dest,
                src,
                src_crop,
                smooth,
                ..
            } => Some((*dest, src.clone(), *src_crop, *smooth)),
            _ => None,
        });
        let (dest, src, src_crop, smooth) = blit.expect("an ImageBlit command");
        assert_eq!(dest.width, 4.0);
        assert_eq!(src, "px.png");
        // Default object-fit:fill + image-rendering:auto → full crop.
        assert_eq!(
            src_crop,
            Rect {
                x: 0.0,
                y: 0.0,
                width: 2.0,
                height: 2.0
            }
        );
        assert!(smooth);
    }

    // E55-M1: an SVG `<image href x y width height>` with the image decoded emits
    // an ImageBlit at the local (x,y,w,h) rect, bracketed by PushTransform/PopTransform.
    #[test]
    fn svg_image_emits_imageblit_at_rect() {
        let cmds = list_with_fixture(
            "<html><body><svg width='100' height='100'>\
             <image href='px.png' x='10' y='10' width='40' height='40'/></svg></body></html>",
            "body{margin:0}",
        );
        // The blit must sit between a PushTransform and a PopTransform (the
        // element's effective SVG matrix).
        let blit_i = cmds
            .iter()
            .position(|c| matches!(c, PaintCmd::ImageBlit { src, .. } if src == "px.png"))
            .expect("an ImageBlit for px.png");
        assert!(
            matches!(cmds[blit_i - 1], PaintCmd::PushTransform { .. }),
            "blit must follow a PushTransform: {cmds:?}"
        );
        assert!(
            matches!(cmds[blit_i + 1], PaintCmd::PopTransform),
            "blit must precede a PopTransform: {cmds:?}"
        );
        let (dest, src_crop) = match &cmds[blit_i] {
            PaintCmd::ImageBlit { dest, src_crop, .. } => (*dest, *src_crop),
            _ => unreachable!(),
        };
        // 2×2 source fit `xMidYMid meet` into a 40×40 rect → fills it at (10,10).
        assert_eq!(
            dest,
            Rect {
                x: 10.0,
                y: 10.0,
                width: 40.0,
                height: 40.0
            }
        );
        assert_eq!(
            src_crop,
            Rect {
                x: 0.0,
                y: 0.0,
                width: 2.0,
                height: 2.0
            }
        );
    }

    // E55-M1: the legacy `xlink:href` attribute works too.
    #[test]
    fn svg_image_xlink_href_works() {
        let cmds = list_with_fixture(
            "<html><body><svg width='100' height='100'>\
             <image xlink:href='px.png' x='0' y='0' width='20' height='20'/></svg></body></html>",
            "body{margin:0}",
        );
        assert!(
            cmds.iter()
                .any(|c| matches!(c, PaintCmd::ImageBlit { src, .. } if src == "px.png")),
            "xlink:href should emit an ImageBlit: {cmds:?}"
        );
    }

    // E55-M1: `xMidYMid meet` centers a non-square fit. A 2×2 source into a
    // 40×80 rect scales to 40×40, centered vertically → dest at (0,20,40,40).
    #[test]
    fn svg_image_meet_centers_fit() {
        let cmds = list_with_fixture(
            "<html><body><svg width='100' height='100'>\
             <image href='px.png' x='0' y='0' width='40' height='80'/></svg></body></html>",
            "body{margin:0}",
        );
        let dest = cmds.iter().find_map(|c| match c {
            PaintCmd::ImageBlit { dest, src, .. } if src == "px.png" => Some(*dest),
            _ => None,
        });
        assert_eq!(
            dest,
            Some(Rect {
                x: 0.0,
                y: 20.0,
                width: 40.0,
                height: 40.0
            })
        );
    }

    // --- E55-M2: <marker> vertex markers ---

    // A `<line marker-end="url(#arrow)">` paints the arrow marker's shape at the
    // line's end vertex (100,0), oriented to the rightward tangent (angle 0).
    #[test]
    fn svg_marker_end_paints_at_end_vertex() {
        let cmds = list(
            "<html><body><svg width='200' height='100'>\
             <defs><marker id='arrow'><path d='M0,0 L10,5 L0,10 z' fill='red'/></marker></defs>\
             <line x1='0' y1='0' x2='100' y2='0' stroke='black' marker-end='url(#arrow)'/>\
             </svg></body></html>",
            "body{margin:0}",
        );
        // The marker's path shape must be emitted, placed at (100,0).
        let marker_shape = svg_shapes(&cmds).into_iter().find(|c| matches!(
            c,
            PaintCmd::SvgShape { geom: SvgGeom::Path(_), fill: Some(SvgPaint::Color(col)), .. }
                if *col == red()
        ));
        let Some(PaintCmd::SvgShape { transform, .. }) = marker_shape else {
            panic!("marker arrow path not emitted: {cmds:?}");
        };
        // tangent = 0 (rightward) ⇒ rotation is identity; translate to (100,0).
        assert!(
            approx6(*transform, [1.0, 0.0, 0.0, 1.0, 100.0, 0.0], 1e-3),
            "marker should sit at end vertex with rightward tangent: {transform:?}"
        );
    }

    // A directly-walked `<marker>` paints nothing (it is a vertex template).
    #[test]
    fn svg_marker_template_paints_nothing() {
        let cmds = list(
            "<html><body><svg width='100' height='100'>\
             <marker id='arrow'><path d='M0,0 L10,5 L0,10 z' fill='red'/></marker>\
             </svg></body></html>",
            "body{margin:0}",
        );
        assert!(
            svg_shapes(&cmds).is_empty(),
            "a directly-walked marker is a non-rendered template: {cmds:?}"
        );
    }

    // The `marker` shorthand applies to BOTH start and end vertices.
    #[test]
    fn svg_marker_shorthand_applies_to_start_and_end() {
        let cmds = list(
            "<html><body><svg width='200' height='100'>\
             <defs><marker id='dot'><circle cx='0' cy='0' r='3' fill='red'/></marker></defs>\
             <line x1='0' y1='0' x2='100' y2='0' stroke='black' style='marker:url(#dot)'/>\
             </svg></body></html>",
            "body{margin:0}",
        );
        // Two marker circles: one at (0,0), one at (100,0).
        let positions: Vec<[f32; 6]> = svg_shapes(&cmds)
            .into_iter()
            .filter_map(|c| match c {
                PaintCmd::SvgShape {
                    geom: SvgGeom::Ellipse { .. },
                    fill: Some(SvgPaint::Color(col)),
                    transform,
                    ..
                } if *col == red() => Some(*transform),
                _ => None,
            })
            .collect();
        assert_eq!(positions.len(), 2, "shorthand paints start + end: {cmds:?}");
        assert!(positions.iter().any(|t| approx6(*t, [1.0, 0.0, 0.0, 1.0, 0.0, 0.0], 1e-3)));
        assert!(positions.iter().any(|t| approx6(*t, [1.0, 0.0, 0.0, 1.0, 100.0, 0.0], 1e-3)));
    }

    // `orient="auto"` rotates the marker to the path tangent. A vertical line
    // (tangent pointing down, +90°) rotates the marker 90°.
    #[test]
    fn svg_marker_orient_auto_rotates_to_tangent() {
        let cmds = list(
            "<html><body><svg width='100' height='200'>\
             <defs><marker id='a' orient='auto'><path d='M0,0 L10,0 z' fill='red'/></marker></defs>\
             <line x1='0' y1='0' x2='0' y2='100' stroke='black' marker-end='url(#a)'/>\
             </svg></body></html>",
            "body{margin:0}",
        );
        let marker = svg_shapes(&cmds).into_iter().find_map(|c| match c {
            PaintCmd::SvgShape {
                geom: SvgGeom::Path(_),
                fill: Some(SvgPaint::Color(col)),
                transform,
                ..
            } if *col == red() => Some(*transform),
            _ => None,
        });
        let t = marker.expect("oriented marker path not emitted");
        // rotate(90°)·translate(0,100): cos90≈0, sin90≈1 ⇒ [0,1,-1,0,0,100].
        assert!(
            approx6(t, [0.0, 1.0, -1.0, 0.0, 0.0, 100.0], 1e-3),
            "marker should rotate 90° to the downward tangent: {t:?}"
        );
    }

    // A polyline's start marker sits at the first point, oriented toward the 2nd.
    #[test]
    fn svg_marker_polyline_start_vertex() {
        let cmds = list(
            "<html><body><svg width='200' height='100'>\
             <defs><marker id='m'><circle cx='0' cy='0' r='2' fill='red'/></marker></defs>\
             <polyline points='10,10 50,10 90,50' fill='none' stroke='black' marker-start='url(#m)'/>\
             </svg></body></html>",
            "body{margin:0}",
        );
        let pos = svg_shapes(&cmds).into_iter().find_map(|c| match c {
            PaintCmd::SvgShape {
                geom: SvgGeom::Ellipse { .. },
                fill: Some(SvgPaint::Color(col)),
                transform,
                ..
            } if *col == red() => Some(*transform),
            _ => None,
        });
        let t = pos.expect("polyline start marker not emitted");
        assert!(
            approx6(t, [1.0, 0.0, 0.0, 1.0, 10.0, 10.0], 1e-3),
            "start marker at first polyline point: {t:?}"
        );
    }

    // E53-M1: a `list-style-image: url(px.png)` paints the decoded image as the
    // list marker (an ImageBlit carrying that url), not a bullet glyph.
    #[test]
    fn list_style_image_marker_emits_imageblit() {
        let cmds = list_with_fixture(
            "<html><body><ul style='list-style-image:url(px.png)'><li>a</li></ul></body></html>",
            "body{margin:0}",
        );
        let marker_blit = cmds.iter().any(|c| matches!(
            c,
            PaintCmd::ImageBlit { src, .. } if src == "px.png"
        ));
        assert!(marker_blit, "the marker image should emit an ImageBlit");
    }

    #[test]
    fn srcset_density_blit_uses_chosen_url() {
        // E15-M2: with DPR 1, `a.png 1x, b.png 2x` selects the 1x candidate, and
        // the ImageBlit must carry that SAME url (decode == blit via the shared
        // resolve_img_src). We decode the chosen file so a blit is emitted.
        use std::path::PathBuf;
        use std::sync::atomic::{AtomicU32, Ordering};
        static N: AtomicU32 = AtomicU32::new(0);
        let n = N.fetch_add(1, Ordering::Relaxed);
        let dir: PathBuf =
            std::env::temp_dir().join(format!("starfish-srcset-{}-{n}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut img = image::RgbaImage::new(2, 2);
        img.put_pixel(0, 0, image::Rgba([0, 255, 0, 255]));
        img.save(dir.join("a.png")).unwrap();
        img.save(dir.join("b.png")).unwrap();

        let html =
            "<html><body><img srcset='a.png 1x, b.png 2x' width='4' height='4'></body></html>";
        let doc = parse(html);
        let sheet = parse_stylesheet("body{margin:0}");
        let styled = style_tree(&doc, &[sheet]);
        let fonts = FontDb::load().unwrap();
        let mut images = ImageStore::new(
            file_url_from_path(&dir.join("index.html")).unwrap(),
            &LocalLoader,
        );
        // Pre-pass decode the chosen (1x) candidate, mirroring render_document.
        images.get("a.png");
        let root = layout(&doc, &styled, 800.0, &FontMeasurer(&fonts), &images);
        let cmds = build_display_list(&root, &styled, &fonts, &images, &doc, root.page_extent(&styled, (0.0, 0.0)));

        let src = cmds.iter().find_map(|c| match c {
            PaintCmd::ImageBlit { src, .. } => Some(src.clone()),
            _ => None,
        });
        assert_eq!(
            src.as_deref(),
            Some("a.png"),
            "blit src must be the chosen 1x url"
        );
    }

    #[test]
    fn broken_img_emits_placeholder_border() {
        let cmds = list_with_fixture(
            "<html><body><img src='nope.png' width='10' height='10'></body></html>",
            "body{margin:0}",
        );
        // no blit
        assert!(!cmds.iter().any(|c| matches!(c, PaintCmd::ImageBlit { .. })));
        // 4 grey placeholder edges
        let grey = cmds
            .iter()
            .filter(|c| matches!(c, PaintCmd::FillRect { color, .. } if color.r == 0x80 && color.g == 0x80 && color.b == 0x80))
            .count();
        assert_eq!(grey, 4, "expected 4 placeholder border rects: {cmds:?}");
    }

    // --- E61-M2: <iframe>/<embed>/<object> placeholder ---

    #[test]
    fn embed_emits_border_and_src_label() {
        // E99-M2: an `<iframe>` paints its child document (`frames.rs`).
        let cmds = list_with_fixture(
            "<html><body><embed src='page.html' width='200' height='100'></body></html>",
            "body{margin:0}",
        );
        // No cross-document load → no blit.
        assert!(!cmds.iter().any(|c| matches!(c, PaintCmd::ImageBlit { .. })));
        // 4 grey (0x80) placeholder border edges.
        let grey = cmds
            .iter()
            .filter(|c| matches!(c, PaintCmd::FillRect { color, .. } if color.r == 0x80 && color.g == 0x80 && color.b == 0x80))
            .count();
        assert_eq!(grey, 4, "expected 4 border rects: {cmds:?}");
        // The src URL drawn as a glyph run.
        assert!(
            cmds.iter()
                .any(|c| matches!(c, PaintCmd::GlyphRun { text, .. } if text == "page.html")),
            "expected a src label glyph run: {cmds:?}"
        );
    }

    #[test]
    fn object_emits_data_label() {
        let cmds = list_with_fixture(
            "<html><body><object data='doc.pdf' width='80' height='60'></object></body></html>",
            "body{margin:0}",
        );
        assert!(
            cmds.iter()
                .any(|c| matches!(c, PaintCmd::GlyphRun { text, .. } if text == "doc.pdf")),
            "expected a data label glyph run: {cmds:?}"
        );
        let grey = cmds
            .iter()
            .filter(|c| matches!(c, PaintCmd::FillRect { color, .. } if color.r == 0x80 && color.g == 0x80 && color.b == 0x80))
            .count();
        assert_eq!(grey, 4, "expected 4 border rects: {cmds:?}");
    }

    // --- E15-M3: <img src=*.svg>, <video>/<audio>, broken-img alt ---

    /// Build a display list for `html`+`css`, writing each `(name, bytes)` into
    /// the document dir and decoding each `src` into the store (mirroring the
    /// render_document pre-pass). Used by the E15-M3 SVG-img / media / alt tests.
    fn list_with_files(
        html: &str,
        css: &str,
        files: &[(&str, &[u8])],
        decode: &[&str],
    ) -> Vec<PaintCmd> {
        use std::path::PathBuf;
        use std::sync::atomic::{AtomicU32, Ordering};
        static N: AtomicU32 = AtomicU32::new(0);
        let n = N.fetch_add(1, Ordering::Relaxed);
        let dir: PathBuf =
            std::env::temp_dir().join(format!("starfish-m3-{}-{n}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        for (name, bytes) in files {
            std::fs::write(dir.join(name), bytes).unwrap();
        }
        let doc = parse(html);
        let sheet = parse_stylesheet(css);
        let styled = style_tree(&doc, &[sheet]);
        let fonts = FontDb::load().unwrap();
        let mut images = ImageStore::new(
            file_url_from_path(&dir.join("index.html")).unwrap(),
            &LocalLoader,
        );
        for src in decode {
            images.get(src);
        }
        let root = layout(&doc, &styled, 800.0, &FontMeasurer(&fonts), &images);
        build_display_list(&root, &styled, &fonts, &images, &doc, root.page_extent(&styled, (0.0, 0.0)))
    }

    #[test]
    fn svg_img_renders_via_svg_painter() {
        let svg = b"<svg viewBox='0 0 40 30'><circle cx='20' cy='15' r='10' fill='red'/></svg>";
        let cmds = list_with_files(
            "<html><body><img src='c.svg' width='80' height='60'></body></html>",
            "body{margin:0}",
            &[("c.svg", svg)],
            &["c.svg"],
        );
        // No raster blit — it renders as SVG shapes.
        assert!(!cmds.iter().any(|c| matches!(c, PaintCmd::ImageBlit { .. })));
        // The red circle becomes an Ellipse with a red fill, scaled by the
        // viewBox(40×30)→box(80×60) transform (factor 2 on each axis).
        let found = cmds.iter().any(|c| matches!(
            c,
            PaintCmd::SvgShape { geom: SvgGeom::Ellipse { rx, ry, .. }, fill: Some(SvgPaint::Color(col)), transform, .. }
                if *col == red() && *rx == 10.0 && *ry == 10.0 && transform[0] == 2.0 && transform[3] == 2.0
        ));
        assert!(found, "expected a scaled red Ellipse: {cmds:?}");
    }

    #[test]
    fn video_poster_emits_imageblit() {
        use std::path::PathBuf;
        use std::sync::atomic::{AtomicU32, Ordering};
        static N: AtomicU32 = AtomicU32::new(0);
        let n = N.fetch_add(1, Ordering::Relaxed);
        let dir: PathBuf =
            std::env::temp_dir().join(format!("starfish-vp-{}-{n}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut img = image::RgbaImage::new(2, 2);
        img.put_pixel(0, 0, image::Rgba([255, 0, 0, 255]));
        img.save(dir.join("px.png")).unwrap();

        let doc = parse(
            "<html><body><video poster='px.png' width='100' height='50'></video></body></html>",
        );
        let sheet = parse_stylesheet("body{margin:0}");
        let styled = style_tree(&doc, &[sheet]);
        let fonts = FontDb::load().unwrap();
        let mut images = ImageStore::new(
            file_url_from_path(&dir.join("index.html")).unwrap(),
            &LocalLoader,
        );
        images.get("px.png"); // mirror the <video poster> pre-pass decode.
        let root = layout(&doc, &styled, 800.0, &FontMeasurer(&fonts), &images);
        let cmds = build_display_list(&root, &styled, &fonts, &images, &doc, root.page_extent(&styled, (0.0, 0.0)));

        let blit = cmds.iter().find_map(|c| match c {
            PaintCmd::ImageBlit { dest, src, .. } => Some((*dest, src.clone())),
            _ => None,
        });
        let (dest, src) = blit.expect("a poster ImageBlit");
        assert_eq!(src, "px.png");
        // E61-M3: the 2×2 poster is `object-fit: contain`-fitted into the 100×50
        // box: scale = min(100/2, 50/2) = 25 → 50×50, centered (x = 25, y = 0).
        assert_eq!((dest.width, dest.height), (50.0, 50.0));
        assert_eq!((dest.x, dest.y), (25.0, 0.0));
    }

    #[test]
    fn posterless_video_emits_dark_box_and_triangle() {
        let cmds = list_with_files(
            "<html><body><video width='100' height='50'></video></body></html>",
            "body{margin:0}",
            &[],
            &[],
        );
        assert!(!cmds.iter().any(|c| matches!(c, PaintCmd::ImageBlit { .. })));
        // A dark (0x33) fill over the 100×50 box.
        let dark = cmds.iter().any(|c| {
            matches!(
                c,
                PaintCmd::FillRect { color, rect, .. }
                    if color.r == 0x33 && color.g == 0x33 && color.b == 0x33
                        && rect.width == 100.0 && rect.height == 50.0
            )
        });
        assert!(dark, "expected a dark video box: {cmds:?}");
        // A white play triangle (a filled Path).
        let tri = cmds.iter().any(|c| {
            matches!(
                c,
                PaintCmd::SvgShape { geom: SvgGeom::Path(_), fill: Some(SvgPaint::Color(col)), .. }
                    if col.r == 0xff && col.g == 0xff && col.b == 0xff
            )
        });
        assert!(tri, "expected a white play triangle: {cmds:?}");
    }

    #[test]
    fn audio_emits_dark_box_no_triangle() {
        let cmds = list_with_files(
            "<html><body><audio></audio></body></html>",
            "body{margin:0}",
            &[],
            &[],
        );
        assert!(!cmds.iter().any(|c| matches!(c, PaintCmd::ImageBlit { .. })));
        // A dark box (default 300×54) but NO play triangle.
        let dark = cmds.iter().any(|c| {
            matches!(
                c,
                PaintCmd::FillRect { color, .. }
                    if color.r == 0x33 && color.g == 0x33 && color.b == 0x33
            )
        });
        assert!(dark, "expected a dark audio box: {cmds:?}");
        assert!(
            !cmds.iter().any(|c| matches!(c, PaintCmd::SvgShape { .. })),
            "audio must not paint a triangle: {cmds:?}"
        );
    }

    // --- E61-M1: media controls chrome ---

    #[test]
    fn video_controls_emits_control_bar_and_play_triangle() {
        let cmds = list_with_files(
            "<html><body><video controls width='200' height='120'></video></body></html>",
            "body{margin:0}",
            &[],
            &[],
        );
        // The dark control bar: a black-ish FillRect (~0.6 alpha) along the
        // bottom 24px, spanning the full 200px width.
        let bar = cmds.iter().any(|c| {
            matches!(
                c,
                PaintCmd::FillRect { color, rect, .. }
                    if color.a < 255 && color.r == 0 && color.g == 0 && color.b == 0
                        && rect.width == 200.0 && (rect.height - 24.0).abs() < 0.01
                        && (rect.y - (120.0 - 24.0)).abs() < 0.01
            )
        });
        assert!(bar, "expected a bottom control bar: {cmds:?}");
        // The timeline track + filled head: rounded (radius>0) light FillRects.
        let track = cmds
            .iter()
            .filter(|c| matches!(c, PaintCmd::FillRect { radius, .. } if radius.x[0] > 0.0))
            .count();
        assert!(track >= 2, "expected timeline track + head rects: {cmds:?}");
        // A play triangle (a filled Path) somewhere in the list.
        let tri = cmds
            .iter()
            .any(|c| matches!(c, PaintCmd::SvgShape { geom: SvgGeom::Path(_), .. }));
        assert!(tri, "expected a play triangle: {cmds:?}");
    }

    #[test]
    fn audio_controls_emits_control_bar() {
        let cmds = list_with_files(
            "<html><body><audio controls></audio></body></html>",
            "body{margin:0}",
            &[],
            &[],
        );
        let bar = cmds.iter().any(|c| {
            matches!(
                c,
                PaintCmd::FillRect { color, .. }
                    if color.a < 255 && color.r == 0 && color.g == 0 && color.b == 0
            )
        });
        assert!(bar, "expected a control bar for <audio controls>: {cmds:?}");
        // Rounded timeline rects present.
        let track = cmds
            .iter()
            .filter(|c| matches!(c, PaintCmd::FillRect { radius, .. } if radius.x[0] > 0.0))
            .count();
        assert!(track >= 2, "expected timeline rects: {cmds:?}");
    }

    #[test]
    fn video_without_controls_has_no_control_bar() {
        // No `controls` → byte-identical to E15-M3 (placeholder + triangle only).
        let cmds = list_with_files(
            "<html><body><video width='200' height='120'></video></body></html>",
            "body{margin:0}",
            &[],
            &[],
        );
        // No semi-transparent black bar, no rounded FillRects.
        assert!(
            !cmds.iter().any(|c| matches!(
                c,
                PaintCmd::FillRect { color, .. } if color.a < 255 && color.r == 0
            )),
            "no controls → no bar: {cmds:?}"
        );
        assert!(
            !cmds
                .iter()
                .any(|c| matches!(c, PaintCmd::FillRect { radius, .. } if radius.x[0] > 0.0)),
            "no controls → no rounded track: {cmds:?}"
        );
    }

    #[test]
    fn video_poster_contain_fit_letterboxes() {
        // E61-M3: a wide 4×1 poster in a 100×100 box → object-fit: contain
        // scales to 100×25 (scale = min(100/4, 100/1) = 25), centered vertically
        // (y = (100-25)/2 = 37.5), NOT stretched to fill the 100×100 box.
        use std::path::PathBuf;
        use std::sync::atomic::{AtomicU32, Ordering};
        static N: AtomicU32 = AtomicU32::new(0);
        let n = N.fetch_add(1, Ordering::Relaxed);
        let dir: PathBuf =
            std::env::temp_dir().join(format!("starfish-vpc-{}-{n}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let img = image::RgbaImage::new(4, 1);
        img.save(dir.join("wide.png")).unwrap();

        let doc = parse(
            "<html><body><video poster='wide.png' width='100' height='100'></video></body></html>",
        );
        let sheet = parse_stylesheet("body{margin:0}");
        let styled = style_tree(&doc, &[sheet]);
        let fonts = FontDb::load().unwrap();
        let mut images = ImageStore::new(
            file_url_from_path(&dir.join("index.html")).unwrap(),
            &LocalLoader,
        );
        images.get("wide.png");
        let root = layout(&doc, &styled, 800.0, &FontMeasurer(&fonts), &images);
        let cmds = build_display_list(&root, &styled, &fonts, &images, &doc, root.page_extent(&styled, (0.0, 0.0)));

        let dest = cmds
            .iter()
            .find_map(|c| match c {
                PaintCmd::ImageBlit { dest, .. } => Some(*dest),
                _ => None,
            })
            .expect("a poster ImageBlit");
        assert_eq!((dest.width, dest.height), (100.0, 25.0));
        assert_eq!((dest.x, dest.y), (0.0, 37.5));
    }

    #[test]
    fn track_inside_video_emits_no_box() {
        // E61-M3: <track> is metadata (display:none); it must not panic or add a
        // box. The video still paints its placeholder.
        let cmds = list_with_files(
            "<html><body><video width='100' height='50'><track kind='subtitles' \
             src='s.vtt'></video></body></html>",
            "body{margin:0}",
            &[],
            &[],
        );
        // The video placeholder (dark box) is present; no ImageBlit / no extra box
        // from the <track>.
        assert!(cmds.iter().any(|c| matches!(
            c,
            PaintCmd::FillRect { color, .. } if color.r == 0x33 && color.g == 0x33 && color.b == 0x33
        )));
    }

    #[test]
    fn broken_img_with_alt_emits_text() {
        let cmds = list_with_files(
            "<html><body><img src='nope.png' alt='cat' width='40' height='20'></body></html>",
            "body{margin:0}",
            &[],
            &["nope.png"],
        );
        assert!(!cmds.iter().any(|c| matches!(c, PaintCmd::ImageBlit { .. })));
        // Still the 4 grey placeholder edges.
        let grey = cmds
            .iter()
            .filter(|c| matches!(c, PaintCmd::FillRect { color, .. } if color.r == 0x80 && color.g == 0x80 && color.b == 0x80))
            .count();
        assert_eq!(grey, 4, "expected 4 placeholder border rects: {cmds:?}");
        // The alt text in a clipped glyph run.
        assert!(cmds.iter().any(|c| matches!(c, PaintCmd::PushClip { .. })));
        assert!(cmds
            .iter()
            .any(|c| matches!(c, PaintCmd::GlyphRun { text, .. } if text == "cat")));
        assert!(cmds.iter().any(|c| matches!(c, PaintCmd::PopClip)));
    }

    // --- E15-M1: object-fit / object-position / image-rendering emission ---

    /// Like `list_with_fixture` but writes a `iw`×`ih` image at `obj.png`, so
    /// object-fit geometry (which depends on the intrinsic vs box ratio) can be
    /// exercised.
    fn list_with_image(iw: u32, ih: u32, html: &str, css: &str) -> Vec<PaintCmd> {
        use std::path::PathBuf;
        use std::sync::atomic::{AtomicU32, Ordering};
        static N: AtomicU32 = AtomicU32::new(0);
        let n = N.fetch_add(1, Ordering::Relaxed);
        let dir: PathBuf =
            std::env::temp_dir().join(format!("starfish-of-{}-{n}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut img = image::RgbaImage::new(iw, ih);
        img.put_pixel(0, 0, image::Rgba([255, 0, 0, 255]));
        img.save(dir.join("obj.png")).unwrap();

        let doc = parse(html);
        let sheet = parse_stylesheet(&format!("{css} img{{vertical-align:top}}"));
        let styled = style_tree(&doc, &[sheet]);
        let fonts = FontDb::load().unwrap();
        let mut images = ImageStore::new(
            file_url_from_path(&dir.join("index.html")).unwrap(),
            &LocalLoader,
        );
        images.get("obj.png");
        let root = layout(&doc, &styled, 800.0, &FontMeasurer(&fonts), &images);
        build_display_list(&root, &styled, &fonts, &images, &doc, root.page_extent(&styled, (0.0, 0.0)))
    }

    /// Pull the (dest, src_crop, smooth) of the single `ImageBlit` in `cmds`.
    fn blit_of(cmds: &[PaintCmd]) -> (Rect, Rect, bool) {
        cmds.iter()
            .find_map(|c| match c {
                PaintCmd::ImageBlit {
                    dest,
                    src_crop,
                    smooth,
                    ..
                } => Some((*dest, *src_crop, *smooth)),
                _ => None,
            })
            .expect("an ImageBlit command")
    }

    #[test]
    fn object_fit_fill_is_unchanged_default() {
        // Box 8×4, image 2×2: default fill stretches the full image into the box,
        // nearest. (Byte-identity fast path.)
        let cmds = list_with_image(
            2,
            2,
            "<html><body><img src='obj.png' width='8' height='4'></body></html>",
            "body{margin:0}",
        );
        let (dest, src_crop, smooth) = blit_of(&cmds);
        assert_eq!(
            dest,
            Rect {
                x: 0.0,
                y: 0.0,
                width: 8.0,
                height: 4.0
            }
        );
        assert_eq!(
            src_crop,
            Rect {
                x: 0.0,
                y: 0.0,
                width: 2.0,
                height: 2.0
            }
        );
        assert!(smooth);
    }

    #[test]
    fn object_fit_contain_letterboxes_centered() {
        // Box 8×4, image 2×2 (square). contain → scale = min(8/2,4/2)=2 → 4×4,
        // centered horizontally: dx = (8-4)/2 = 2, dy = 0. Full crop.
        let cmds = list_with_image(
            2,
            2,
            "<html><body><img src='obj.png' width='8' height='4' style='object-fit:contain'></body></html>",
            "body{margin:0}",
        );
        let (dest, src_crop, _) = blit_of(&cmds);
        assert_eq!(
            dest,
            Rect {
                x: 2.0,
                y: 0.0,
                width: 4.0,
                height: 4.0
            }
        );
        assert_eq!(
            src_crop,
            Rect {
                x: 0.0,
                y: 0.0,
                width: 2.0,
                height: 2.0
            }
        );
    }

    #[test]
    fn object_fit_cover_fills_box_and_crops_source() {
        // Box 8×4, image 2×2. cover → scale = max(8/2,4/2)=4 → sw=8/4=2 (full),
        // sh=4/4=1 (half). Dest = box; crop = vertical half centered: sy=(2-1)/2=0.5.
        let cmds = list_with_image(
            2,
            2,
            "<html><body><img src='obj.png' width='8' height='4' style='object-fit:cover'></body></html>",
            "body{margin:0}",
        );
        let (dest, src_crop, _) = blit_of(&cmds);
        assert_eq!(
            dest,
            Rect {
                x: 0.0,
                y: 0.0,
                width: 8.0,
                height: 4.0
            }
        );
        assert_eq!(
            src_crop,
            Rect {
                x: 0.0,
                y: 0.5,
                width: 2.0,
                height: 1.0
            }
        );
    }

    #[test]
    fn object_fit_none_is_intrinsic_clipped() {
        // Box 4×4, image 8×8. none → 1:1, centered: off = (4-8)/2 = -2 each axis.
        // Visible box-relative [0,4); src offset 2; span 4. Dest = box; crop 4×4 at (2,2).
        let cmds = list_with_image(
            8,
            8,
            "<html><body><img src='obj.png' width='4' height='4' style='object-fit:none'></body></html>",
            "body{margin:0}",
        );
        let (dest, src_crop, _) = blit_of(&cmds);
        assert_eq!(
            dest,
            Rect {
                x: 0.0,
                y: 0.0,
                width: 4.0,
                height: 4.0
            }
        );
        assert_eq!(
            src_crop,
            Rect {
                x: 2.0,
                y: 2.0,
                width: 4.0,
                height: 4.0
            }
        );
    }

    #[test]
    fn object_fit_scale_down_picks_none_when_fits() {
        // Box 8×8, image 2×2 (fits) → scale-down behaves like none: 1:1, centered.
        // off = (8-2)/2 = 3; dest at (3,3) size 2×2; full crop.
        let cmds = list_with_image(
            2,
            2,
            "<html><body><img src='obj.png' width='8' height='8' style='object-fit:scale-down'></body></html>",
            "body{margin:0}",
        );
        let (dest, src_crop, _) = blit_of(&cmds);
        assert_eq!(
            dest,
            Rect {
                x: 3.0,
                y: 3.0,
                width: 2.0,
                height: 2.0
            }
        );
        assert_eq!(
            src_crop,
            Rect {
                x: 0.0,
                y: 0.0,
                width: 2.0,
                height: 2.0
            }
        );
    }

    #[test]
    fn object_fit_scale_down_picks_contain_when_larger() {
        // Box 4×4, image 8×8 (too big) → scale-down behaves like contain:
        // scale=min(4/8,4/8)=0.5 → 4×4 filling the box; full crop.
        let cmds = list_with_image(
            8,
            8,
            "<html><body><img src='obj.png' width='4' height='4' style='object-fit:scale-down'></body></html>",
            "body{margin:0}",
        );
        let (dest, src_crop, _) = blit_of(&cmds);
        assert_eq!(
            dest,
            Rect {
                x: 0.0,
                y: 0.0,
                width: 4.0,
                height: 4.0
            }
        );
        assert_eq!(
            src_crop,
            Rect {
                x: 0.0,
                y: 0.0,
                width: 8.0,
                height: 8.0
            }
        );
    }

    #[test]
    fn object_position_shifts_contain() {
        // Box 8×4, image 2×2, contain → 4×4. object-position: right top →
        // x at 100% of free (8-4=4) → dx=4; y at 0% of free (4-4=0) → dy=0.
        let cmds = list_with_image(
            2,
            2,
            "<html><body><img src='obj.png' width='8' height='4' \
             style='object-fit:contain;object-position:right top'></body></html>",
            "body{margin:0}",
        );
        let (dest, _, _) = blit_of(&cmds);
        assert_eq!(
            dest,
            Rect {
                x: 4.0,
                y: 0.0,
                width: 4.0,
                height: 4.0
            }
        );
    }

    /// E149-M4: an image does not leave its box.
    #[test]
    fn object_position_out_of_the_box_is_clipped() {
        let of = |style: &str| {
            let html = format!("<body><img src='obj.png' width='8' height='4' style='{style}'>");
            let cmds = list_with_image(2, 2, &html, "body{margin:0}");
            let clip = cmds.iter().any(|c| {
                let PaintCmd::PushClip { rect, .. } = c else { return false };
                (rect.width, rect.height) == (8.0, 4.0)
            });
            (blit_of(&cmds).0, clip)
        };
        let at = |x, y, width, height| Rect { x, y, width, height };
        let left = at(-2.0, 0.0, 4.0, 4.0);
        assert_eq!(of("object-fit:contain;object-position:-50% 0"), (left, true));
        assert_eq!(of("object-fit:cover;object-position:0 150%"), (at(0.0, -6.0, 8.0, 8.0), true));
        assert_eq!(of("object-fit:cover"), (at(0.0, 0.0, 8.0, 4.0), false));
    }

    #[test]
    fn image_rendering_selects_smooth() {
        let smooth = list_with_image(
            2,
            2,
            "<html><body><img src='obj.png' width='4' height='4' style='image-rendering:smooth'></body></html>",
            "body{margin:0}",
        );
        assert!(blit_of(&smooth).2, "smooth → bilinear");
        for kw in ["pixelated", "crisp-edges"] {
            let html = format!(
                "<html><body><img src='obj.png' width='4' height='4' style='image-rendering:{kw}'></body></html>"
            );
            let cmds = list_with_image(2, 2, &html, "body{margin:0}");
            assert!(!blit_of(&cmds).2, "{kw} → nearest");
        }
    }

    // --- E2-M5: gradient / shadow / opacity display-list emission ---

    #[test]
    fn gradient_div_emits_gradient_rect_not_fillrect_bg() {
        let cmds = list(
            "<html><body><div id='d'></div></body></html>",
            "body{margin:0} #d{width:100px;height:50px;\
             background:linear-gradient(to right, #ff0000, #0000ff)}",
        );
        let grads = cmds
            .iter()
            .filter(|c| matches!(c, PaintCmd::GradientRect { .. }))
            .count();
        assert_eq!(grads, 1, "exactly one GradientRect: {cmds:?}");
        // no solid background FillRect for this div.
        assert!(
            !cmds.iter().any(|c| matches!(
                c,
                PaintCmd::FillRect { rect, .. } if rect.width == 100.0
            )),
            "gradient bg should not emit a FillRect: {cmds:?}"
        );
    }

    #[test]
    fn box_shadow_emitted_before_background() {
        let cmds = list(
            "<html><body><div id='d'></div></body></html>",
            "body{margin:0} #d{width:50px;height:50px;background:#ffffff;\
             box-shadow:5px 5px 0 0 #000000}",
        );
        let shadow = cmds
            .iter()
            .position(|c| matches!(c, PaintCmd::BoxShadow { .. }))
            .expect("a BoxShadow command");
        let bg = cmds
            .iter()
            .position(|c| matches!(c, PaintCmd::FillRect { rect, .. } if rect.width == 50.0))
            .expect("the white background fill");
        assert!(shadow < bg, "shadow {shadow} before bg {bg}: {cmds:?}");
    }

    #[test]
    fn opacity_brackets_subtree_with_push_pop() {
        let cmds = list(
            "<html><body><div id='d'><p>x</p></div></body></html>",
            "body{margin:0} #d{opacity:0.5;background:#ff0000;width:50px;height:50px}",
        );
        let push = cmds
            .iter()
            .position(|c| matches!(c, PaintCmd::PushLayer { opacity, .. } if *opacity == 0.5))
            .expect("PushLayer{0.5}");
        let pop = cmds
            .iter()
            .rposition(|c| matches!(c, PaintCmd::PopLayer))
            .expect("PopLayer");
        let glyph = cmds
            .iter()
            .position(|c| matches!(c, PaintCmd::GlyphRun { .. }));
        assert!(push < pop, "push {push} before pop {pop}");
        if let Some(g) = glyph {
            assert!(push < g && g < pop, "glyph {g} inside the layer bracket");
        }
        // No layer for opacity == 1.
        let plain = list(
            "<html><body><div id='d'>x</div></body></html>",
            "body{margin:0} #d{background:#ff0000;width:50px;height:50px}",
        );
        assert!(!plain
            .iter()
            .any(|c| matches!(c, PaintCmd::PushLayer { .. })));
    }

    // --- E21-M1: filter forces an offscreen layer ---

    #[test]
    fn filter_forces_push_layer() {
        let cmds = list(
            "<html><body><div id='d'>x</div></body></html>",
            "body{margin:0} #d{filter:blur(2px);background:#ff0000;width:50px;height:50px}",
        );
        // opacity is 1.0 but a non-empty filter still brackets the subtree.
        let pushed = cmds.iter().any(
            |c| matches!(c, PaintCmd::PushLayer { opacity, filter, .. } if *opacity == 1.0 && !filter.is_empty()),
        );
        assert!(pushed, "filter must force a PushLayer: {cmds:?}");
        assert!(cmds.iter().any(|c| matches!(c, PaintCmd::PopLayer)));
    }

    // --- E21-M2: blend modes ---

    #[test]
    fn mix_blend_mode_forces_push_layer() {
        let cmds = list(
            "<html><body><div id='d'>x</div></body></html>",
            "body{margin:0} #d{mix-blend-mode:multiply;background:#ff0000;width:50px;height:50px}",
        );
        let pushed = cmds.iter().any(
            |c| matches!(c, PaintCmd::PushLayer { blend, .. } if *blend == BlendMode::Multiply),
        );
        assert!(pushed, "mix-blend-mode must force a PushLayer: {cmds:?}");
        assert!(cmds.iter().any(|c| matches!(c, PaintCmd::PopLayer)));
    }

    #[test]
    fn mix_blend_mode_normal_no_push_layer() {
        // Byte-identity sentinel: the initial Normal must not bracket the subtree.
        let cmds = list(
            "<html><body><div id='d'>x</div></body></html>",
            "body{margin:0} #d{background:#ff0000;width:50px;height:50px}",
        );
        assert!(
            !cmds.iter().any(|c| matches!(c, PaintCmd::PushLayer { .. })),
            "normal mix-blend-mode must not push a layer: {cmds:?}"
        );
    }

    // --- E32-M3: isolation ---

    #[test]
    fn isolation_isolate_forces_push_layer() {
        // `isolation: isolate` alone (no opacity/filter/blend/mask) still brackets
        // the subtree so descendant blending is confined to this group.
        let cmds = list(
            "<html><body><div id='d'>x</div></body></html>",
            "body{margin:0} #d{isolation:isolate;background:#ff0000;width:50px;height:50px}",
        );
        let pushed = cmds.iter().any(
            |c| matches!(c, PaintCmd::PushLayer { opacity, filter, blend, mask } if *opacity == 1.0 && filter.is_empty() && *blend == BlendMode::Normal && mask.is_none()),
        );
        assert!(pushed, "isolation:isolate must force a PushLayer: {cmds:?}");
        assert!(cmds.iter().any(|c| matches!(c, PaintCmd::PopLayer)));
    }

    #[test]
    fn isolation_auto_no_push_layer() {
        // Byte-identity sentinel: the initial `auto` must not bracket the subtree.
        let cmds = list(
            "<html><body><div id='d'>x</div></body></html>",
            "body{margin:0} #d{isolation:auto;background:#ff0000;width:50px;height:50px}",
        );
        assert!(
            !cmds.iter().any(|c| matches!(c, PaintCmd::PushLayer { .. })),
            "isolation:auto must not push a layer: {cmds:?}"
        );
    }

    #[test]
    fn background_blend_mode_emits_bg_group() {
        let cmds = list(
            "<html><body><div id='d'>x</div></body></html>",
            "body{margin:0} #d{background-image:linear-gradient(#f00,#00f),linear-gradient(#0f0,#000);background-blend-mode:multiply;width:50px;height:50px}",
        );
        assert!(
            cmds.iter().any(|c| matches!(c, PaintCmd::PushBgGroup)),
            "background-blend-mode must emit a PushBgGroup: {cmds:?}"
        );
        assert!(cmds.iter().any(|c| matches!(c, PaintCmd::PopBgGroup)));
    }

    #[test]
    fn background_blend_mode_normal_no_bg_group() {
        // Byte-identity: an empty/Normal background-blend-mode emits no group.
        let cmds = list(
            "<html><body><div id='d'>x</div></body></html>",
            "body{margin:0} #d{background-image:linear-gradient(#f00,#00f);width:50px;height:50px}",
        );
        assert!(
            !cmds.iter().any(|c| matches!(c, PaintCmd::PushBgGroup)),
            "no background-blend-mode must not emit a group: {cmds:?}"
        );
    }

    // --- E5-M1: grid item paint (no paint change — items are ordinary boxes) ---

    #[test]
    fn grid_item_backgrounds_paint_at_their_cells() {
        // 2x2 fixed grid; each item a distinct background. They paint as ordinary
        // absolutely-positioned FillRects at their grid cells.
        let cmds = list(
            "<html><body><div id='g'>\
             <div class='c' id='a'></div><div class='c' id='b'></div>\
             <div class='c' id='c'></div><div class='c' id='d'></div>\
             </div></body></html>",
            "body{margin:0} #g{margin:0;display:grid;width:200px;\
             grid-template-columns:100px 100px;grid-template-rows:50px 50px;gap:0} \
             .c{margin:0} #a{background:#ff0000} #b{background:#00ff00} \
             #c{background:#0000ff} #d{background:#ffff00}",
        );
        // item b (green) sits in the top-right cell at (100,0) 100x50.
        let green = cmds.iter().any(|c| {
            matches!(
                c,
                PaintCmd::FillRect { color, rect, .. }
                    if color.g == 255 && color.r == 0 && color.b == 0
                        && rect.x == 100.0 && rect.y == 0.0
                        && rect.width == 100.0 && rect.height == 50.0
            )
        });
        assert!(green, "green item at top-right cell (100,0): {cmds:?}");
        // item c (blue) sits in the bottom-left cell at (0,50).
        let blue = cmds.iter().any(|c| {
            matches!(
                c,
                PaintCmd::FillRect { color, rect, .. }
                    if color.b == 255 && color.r == 0 && color.g == 0
                        && rect.x == 0.0 && rect.y == 50.0
                        && rect.width == 100.0 && rect.height == 50.0
            )
        });
        assert!(blue, "blue item at bottom-left cell (0,50): {cmds:?}");
        // item d (yellow) in the bottom-right cell at (100,50).
        let yellow = cmds.iter().any(|c| {
            matches!(
                c,
                PaintCmd::FillRect { color, rect, .. }
                    if color.r == 255 && color.g == 255 && color.b == 0
                        && rect.x == 100.0 && rect.y == 50.0
            )
        });
        assert!(
            yellow,
            "yellow item at bottom-right cell (100,50): {cmds:?}"
        );
    }

    // --- E5-M3: transform display-list emission ---

    #[test]
    fn transform_brackets_subtree_with_push_pop() {
        let cmds = list(
            "<html><body><div id='d'>x</div></body></html>",
            "body{margin:0} #d{transform:translate(20px,10px);background:#ff0000;\
             width:40px;height:40px}",
        );
        let push = cmds
            .iter()
            .position(|c| matches!(c, PaintCmd::PushTransform { .. }))
            .expect("PushTransform");
        let pop = cmds
            .iter()
            .rposition(|c| matches!(c, PaintCmd::PopTransform))
            .expect("PopTransform");
        let bg = cmds
            .iter()
            .position(|c| matches!(c, PaintCmd::FillRect { rect, .. } if rect.width == 40.0))
            .expect("bg");
        assert!(push < bg && bg < pop, "bg {bg} inside [{push},{pop}]");
        // PushTransform is the first command of the subtree.
        assert_eq!(push, 0, "PushTransform should open the subtree: {cmds:?}");
    }

    #[test]
    fn no_transform_emits_no_transform_cmds() {
        let cmds = list(
            "<html><body><div id='d'>x</div></body></html>",
            "body{margin:0} #d{background:#ff0000;width:40px;height:40px}",
        );
        assert!(!cmds
            .iter()
            .any(|c| matches!(c, PaintCmd::PushTransform { .. })));
        // transform:none likewise.
        let none = list(
            "<html><body><div id='d'>x</div></body></html>",
            "body{margin:0} #d{transform:none;background:#ff0000;width:40px;height:40px}",
        );
        assert!(!none
            .iter()
            .any(|c| matches!(c, PaintCmd::PushTransform { .. })));
    }

    // --- E83-M3: visibility ---
    #[test]
    fn hidden_box_emits_no_cmds_of_its_own() {
        let html = "<html><body><div id='d'>x<ul><li>i</li></ul><input><p>kid</p></div></body></html>";
        let base = "body{margin:0} #d{background:#ff0000;border:2px solid #0000ff;\
                    outline:1px solid #00ff00;box-shadow:2px 2px #000;text-decoration:underline;\
                    height:20px;overflow:scroll;backdrop-filter:blur(2px)} \
                    #d::before{content:'gen'} p{background:#00ff00}";
        // Only the (kept) brackets of the overflow clip and, E138-M1, the group remain.
        let clip = |c: &PaintCmd| {
            use PaintCmd::*;
            matches!(c, PushClip { .. } | PopClip | PushLayer { .. } | PopLayer)
        };
        assert!(!list(html, base).iter().all(clip));
        for v in ["hidden", "collapse"] {
            let cmds = list(html, &format!("{base} #d{{visibility:{v}}}"));
            assert!(cmds.iter().all(clip), "{v}: {cmds:?}");
        }
        // A `visible` child paints exactly its own commands, the hidden parent none.
        let kid = list(html, &format!("{base} #d{{visibility:hidden}} p{{visibility:visible}}"));
        let own = |c: &&PaintCmd| match c {
            PaintCmd::FillRect { color, .. } => color.g == 255 && color.r == 0,
            PaintCmd::GlyphRun { text, .. } => text == "kid",
            c => clip(c),
        };
        assert!(kid.iter().all(|c| own(&c)), "{kid:?}");
        assert!(kid.iter().any(|c| matches!(c, PaintCmd::GlyphRun { .. })), "{kid:?}");
    }

    #[test]
    fn no_visibility_emits_same_cmds_as_visible() {
        let html = "<html><body><div id='d'>x<p>kid</p></div></body></html>";
        let css = "body{margin:0} #d{background:#ff0000;border:2px solid #0000ff}";
        let plain = list(html, css);
        assert!(!plain.is_empty());
        assert_eq!(plain, list(html, &format!("{css} #d{{visibility:visible}}")));
    }

    #[test]
    fn transform_outside_opacity_layer() {
        let cmds = list(
            "<html><body><div id='d'>x</div></body></html>",
            "body{margin:0} #d{transform:translate(10px);opacity:0.5;\
             background:#ff0000;width:40px;height:40px}",
        );
        let pt = cmds
            .iter()
            .position(|c| matches!(c, PaintCmd::PushTransform { .. }))
            .unwrap();
        let pl = cmds
            .iter()
            .position(|c| matches!(c, PaintCmd::PushLayer { .. }))
            .unwrap();
        let popl = cmds
            .iter()
            .position(|c| matches!(c, PaintCmd::PopLayer))
            .unwrap();
        let popt = cmds
            .iter()
            .position(|c| matches!(c, PaintCmd::PopTransform))
            .unwrap();
        // PushTransform, PushLayer, …, PopLayer, PopTransform
        assert!(pt < pl && pl < popl && popl < popt, "{cmds:?}");
    }

    #[test]
    fn translate_matrix_is_origin_independent() {
        let cmds = list(
            "<html><body><div id='d'>x</div></body></html>",
            "body{margin:0} #d{transform:translate(20px,10px);width:40px;height:40px}",
        );
        let m = cmds
            .iter()
            .find_map(|c| match c {
                PaintCmd::PushTransform { matrix } => Some(*matrix),
                _ => None,
            })
            .expect("a matrix");
        // pure translate is origin-independent → [1,0,0,1,20,10].
        let approx = |a: f32, b: f32| (a - b).abs() < 1e-3;
        assert!(approx(m[0], 1.0) && approx(m[1], 0.0) && approx(m[2], 0.0) && approx(m[3], 1.0));
        assert!(
            approx(m[4], 20.0) && approx(m[5], 10.0),
            "tx,ty = {},{}",
            m[4],
            m[5]
        );
    }

    // --- E45-M1: individual transform properties ---

    #[test]
    fn individual_translate_emits_transform_layer() {
        let cmds = list(
            "<html><body><div id='d'>x</div></body></html>",
            "body{margin:0} #d{translate:50px 0;width:40px;height:40px}",
        );
        let m = cmds
            .iter()
            .find_map(|c| match c {
                PaintCmd::PushTransform { matrix } => Some(*matrix),
                _ => None,
            })
            .expect("a matrix");
        let approx = |a: f32, b: f32| (a - b).abs() < 1e-3;
        assert!(approx(m[0], 1.0) && approx(m[3], 1.0));
        assert!(approx(m[4], 50.0) && approx(m[5], 0.0), "tx,ty={},{}", m[4], m[5]);
    }

    #[test]
    fn individual_props_compose_before_transform() {
        // translate:50px 0 (individual) then transform:scale(2): the effective
        // list is translate · scale, composed about the box center.
        let cmds = list(
            "<html><body><div id='d'>x</div></body></html>",
            "body{margin:0} #d{translate:50px 0;transform:scale(2);width:40px;height:40px}",
        );
        let m = cmds
            .iter()
            .find_map(|c| match c {
                PaintCmd::PushTransform { matrix } => Some(*matrix),
                _ => None,
            })
            .expect("a matrix");
        let approx = |a: f32, b: f32| (a - b).abs() < 1e-3;
        // scale 2 about center (20,20): sx=sy=2, plus the 50px translate.
        // tx = ox(1-2) + 50 = 20*(-1) + 50 = 30; ty = oy(1-2) = -20.
        assert!(approx(m[0], 2.0) && approx(m[3], 2.0), "sx,sy={},{}", m[0], m[3]);
        assert!(approx(m[4], 30.0) && approx(m[5], -20.0), "tx,ty={},{}", m[4], m[5]);
    }

    // E45-M2: rotateY(60deg) flattens to a horizontal foreshortening — the
    // transform layer's x-scale ≈ cos 60° = 0.5, y-scale unchanged.
    #[test]
    fn transform_rotatey_foreshortens_x_scale() {
        let cmds = list(
            "<html><body><div id='d'>x</div></body></html>",
            "body{margin:0} #d{transform:rotateY(60deg);width:40px;height:40px}",
        );
        let m = cmds
            .iter()
            .find_map(|c| match c {
                PaintCmd::PushTransform { matrix } => Some(*matrix),
                _ => None,
            })
            .expect("a matrix");
        let approx = |a: f32, b: f32| (a - b).abs() < 1e-3;
        assert!(approx(m[0], 0.5), "x-scale={}", m[0]);
        assert!(approx(m[3], 1.0), "y-scale={}", m[3]);
    }

    #[test]
    fn no_individual_transform_emits_no_layer() {
        let cmds = list(
            "<html><body><div id='d'>x</div></body></html>",
            "body{margin:0} #d{background:#ff0000;width:40px;height:40px}",
        );
        assert!(!cmds
            .iter()
            .any(|c| matches!(c, PaintCmd::PushTransform { .. })));
    }

    // --- E6-M1: GlyphRun carries family + style ---

    #[test]
    fn glyph_run_carries_family_and_style() {
        let cmds = list(
            "<html><body><p>hi</p></body></html>",
            "body{margin:0} p{font-family:monospace;font-style:italic}",
        );
        let run = cmds.iter().find_map(|c| match c {
            PaintCmd::GlyphRun { family, style, .. } => Some((family.clone(), *style)),
            _ => None,
        });
        let (family, style) = run.expect("glyph run");
        assert_eq!(family, vec!["monospace".to_string()]);
        assert_eq!(style, FontStyle::Italic);
    }

    #[test]
    fn glyph_run_inherits_family() {
        // child <span> with no font-family inherits the parent's list.
        let cmds = list(
            "<html><body><p>a<span>b</span></p></body></html>",
            "body{margin:0} p{font-family:serif}",
        );
        let any_serif = cmds.iter().any(|c| {
            matches!(
                c,
                PaintCmd::GlyphRun { family, .. } if family == &vec!["serif".to_string()]
            )
        });
        assert!(any_serif, "child glyph run inherits serif family: {cmds:?}");
    }

    // --- E6-M3: text-transform / spacing in the GlyphRun ---

    #[test]
    fn text_transform_uppercase_bakes_into_glyphrun() {
        let cmds = list(
            "<html><body><p>hi</p></body></html>",
            "body{margin:0} p{text-transform:uppercase}",
        );
        let text = cmds.iter().find_map(|c| match c {
            PaintCmd::GlyphRun { text, .. } => Some(text.clone()),
            _ => None,
        });
        assert_eq!(text.expect("glyph run"), "HI");
    }

    #[test]
    fn glyph_run_carries_spacing() {
        let cmds = list(
            "<html><body><p>a b</p></body></html>",
            "body{margin:0} p{letter-spacing:4px;word-spacing:7px}",
        );
        let sp = cmds.iter().find_map(|c| match c {
            PaintCmd::GlyphRun {
                letter_spacing,
                word_spacing,
                ..
            } => Some((*letter_spacing, *word_spacing)),
            _ => None,
        });
        assert_eq!(sp.expect("glyph run"), (4.0, 7.0));
    }

    #[test]
    fn rounded_bg_emits_fillrect_with_radius() {
        let cmds = list(
            "<html><body><div id='d'></div></body></html>",
            "body{margin:0} #d{width:50px;height:50px;background:#ff0000;border-radius:10px}",
        );
        let found = cmds.iter().any(|c| {
            matches!(
                c,
                PaintCmd::FillRect { radius, rect, .. }
                    if rect.width == 50.0 && *radius == Radii::from([10.0; 4])
            )
        });
        assert!(found, "expected a rounded FillRect bg: {cmds:?}");
    }

    // --- E7-M2: ::before / ::after generated content paints ---

    #[test]
    fn before_text_emits_colored_glyph() {
        let cmds = list(
            "<html><body><div>hi</div></body></html>",
            "body{margin:0} div::before { content: \"x\"; color: #ff0000 }",
        );
        let glyph = cmds.iter().find_map(|c| match c {
            PaintCmd::GlyphRun { color, text, .. } if text == "x" => Some(*color),
            _ => None,
        });
        assert_eq!(
            glyph,
            Some(Rgba {
                r: 255,
                g: 0,
                b: 0,
                a: 255
            })
        );
    }

    #[test]
    fn li_custom_bullet_before() {
        // li::before red bullet renders before the list item's text.
        let cmds = list(
            "<html><body><ul style='list-style:none'><li>One</li></ul></body></html>",
            "body{margin:0} li::before { content: \"\u{2022} \"; color: #ff0000 }",
        );
        let texts: Vec<_> = cmds
            .iter()
            .filter_map(|c| match c {
                PaintCmd::GlyphRun { text, .. } => Some(text.clone()),
                _ => None,
            })
            .collect();
        let bullet = cmds.iter().find_map(|c| match c {
            PaintCmd::GlyphRun { color, text, .. } if text.contains('\u{2022}') => Some(*color),
            _ => None,
        });
        assert_eq!(
            bullet,
            Some(Rgba {
                r: 255,
                g: 0,
                b: 0,
                a: 255
            }),
            "glyphs={texts:?}"
        );
    }

    #[test]
    fn after_text_appends() {
        let cmds = list(
            "<html><body><p><a>link</a></p></body></html>",
            "body{margin:0} a::after { content: \" \u{2197}\"; color: #0000ff }",
        );
        let texts: Vec<_> = cmds
            .iter()
            .filter_map(|c| match c {
                PaintCmd::GlyphRun { text, .. } => Some(text.clone()),
                _ => None,
            })
            .collect();
        let mark = cmds.iter().find_map(|c| match c {
            PaintCmd::GlyphRun { color, text, .. } if text.contains('\u{2197}') => Some(*color),
            _ => None,
        });
        assert_eq!(
            mark,
            Some(Rgba {
                r: 0,
                g: 0,
                b: 255,
                a: 255
            }),
            "glyphs={texts:?}"
        );
    }

    #[test]
    fn attr_chip_carries_pseudo_font_weight() {
        // `[data-tag]::before { content: attr(data-tag); font-weight: bold }`
        // — the generated glyph carries the resolved attr text + bold weight.
        let cmds = list(
            "<html><body><span data-tag='NEW'>item</span></body></html>",
            "body{margin:0} [data-tag]::before { content: attr(data-tag); font-weight: bold }",
        );
        let chip = cmds.iter().find_map(|c| match c {
            PaintCmd::GlyphRun { text, weight, .. } if text == "NEW" => Some(*weight),
            _ => None,
        });
        assert_eq!(chip, Some(FontWeight(700)));
    }

    // --- E88-M3: inline box decorations ---

    /// Index + rect of every solid `FillRect` in `color`.
    fn fills_of(cmds: &[PaintCmd], color: Rgba) -> Vec<(usize, Rect)> {
        cmds.iter()
            .enumerate()
            .filter_map(|(i, c)| match c {
                PaintCmd::FillRect { rect, color: k, .. } if *k == color => Some((i, *rect)),
                _ => None,
            })
            .collect()
    }

    /// Index + origin of the `GlyphRun` with text `t`.
    fn glyph_of(cmds: &[PaintCmd], t: &str) -> (usize, (f32, f32)) {
        cmds.iter()
            .enumerate()
            .find_map(|(i, c)| match c {
                PaintCmd::GlyphRun { text, origin, .. } if text == t => Some((i, *origin)),
                _ => None,
            })
            .unwrap_or_else(|| panic!("no glyph run {t:?}"))
    }

    #[test]
    fn mark_background_paints_per_line_behind_its_text() {
        // UA `mark { background: yellow }` across line breaks: one yellow fill
        // per line, each before (behind) that line's marked words.
        let cmds = list(
            "<html><body><p>text <mark>marked words that wrap onto the next line</mark></p></body></html>",
            "body{margin:0} p{margin:0;width:150px}",
        );
        let yellow = fills_of(
            &cmds,
            Rgba {
                r: 255,
                g: 255,
                b: 0,
                a: 255,
            },
        );
        assert!(yellow.len() >= 2, "{yellow:?}");
        let (i_marked, o_marked) = glyph_of(&cmds, "marked");
        let (i_line, o_line) = glyph_of(&cmds, "line");
        let (i_text, _) = glyph_of(&cmds, "text");
        let (first, last) = (yellow[0], yellow[yellow.len() - 1]);
        assert!(i_text < first.0 && first.0 < i_marked && last.0 < i_line);
        // Each fill starts at its line's first marked word and spans its glyphs.
        assert_eq!(first.1.x, o_marked.0);
        assert_eq!(first.1.y, o_marked.1);
        assert!(last.1.y > first.1.y && last.1.x <= o_line.0);
    }

    #[test]
    fn inline_badge_paints_background_then_border_then_text() {
        // padding 0 6px + 1px border: the bg spans the padding box, the left
        // border sits 6 + 1 px left of the text.
        let bg = Rgba {
            r: 0xcc,
            g: 0xee,
            b: 0xff,
            a: 255,
        };
        let edge = Rgba {
            r: 0x33,
            g: 0x66,
            b: 0x99,
            a: 255,
        };
        let cmds = list(
            "<html><body><p>and <span>a badge</span> after</p></body></html>",
            "body{margin:0} p{margin:0} span{background:#cef;padding:0 6px;border:1px solid #369}",
        );
        let fill = fills_of(&cmds, bg);
        let border = fills_of(&cmds, edge);
        assert_eq!(fill.len(), 1);
        assert_eq!(border.len(), 4, "four sides on a one-line fragment");
        let (i_a, o_a) = glyph_of(&cmds, "a");
        let (i_after, o_after) = glyph_of(&cmds, "after");
        assert!(fill[0].0 < border[0].0 && border[3].0 < i_a);
        let left = border.iter().map(|b| b.1.x).fold(f32::MAX, f32::min);
        assert_eq!(left, (o_a.0 - 7.0).round());
        assert_eq!(fill[0].1.x, o_a.0 - 7.0, "bg covers the border box");
        // The right padding + border take space before the next word.
        let right = fill[0].1.x + fill[0].1.width;
        assert!(o_after.0 > right, "{} > {right}", o_after.0);
        assert!(i_after > i_a);
    }

    // --- E7-M3: table paint (no paint-code change — cells/rows are normal boxes) ---

    #[test]
    fn table_cell_background_paints_at_slot() {
        // A 2×2 table where cell (0,0) has a red background → a red FillRect at
        // the cell's border box (top-left of the table, border-spacing 0).
        let cmds = list(
            "<html><body><table>\
               <tr><td id='a'>xx</td><td>yy</td></tr>\
               <tr><td>zz</td><td>ww</td></tr>\
             </table></body></html>",
            "body{margin:0} table{margin:0;border-spacing:0} td{padding:0;border:0} \
             #a{background:#ff0000}",
        );
        let red = cmds.iter().any(|c| {
            matches!(
                c,
                PaintCmd::FillRect { color, rect, .. }
                    if color.r == 255 && color.g == 0 && color.b == 0
                       && rect.x == 0.0 && rect.y == 0.0
            )
        });
        assert!(red, "expected a red cell fill at (0,0): {cmds:?}");
    }

    #[test]
    fn table_row_background_paints() {
        // A <tr> with a background → a grey FillRect spanning the row (confirms
        // the table algorithm sizes the row box).
        let cmds = list(
            "<html><body><table>\
               <tr id='r'><td>xx</td><td>yy</td></tr>\
             </table></body></html>",
            "body{margin:0} table{margin:0;border-spacing:0} td{padding:0;border:0} \
             #r{background:#888888}",
        );
        let grey = cmds.iter().any(|c| {
            matches!(
                c,
                PaintCmd::FillRect { color, rect, .. }
                    if color.r == 0x88 && color.g == 0x88 && color.b == 0x88 && rect.width > 0.0
            )
        });
        assert!(grey, "expected a grey row fill: {cmds:?}");
    }

    #[test]
    fn table_header_cell_borders_and_colspan_grid() {
        // The milestone visual: a styled table with a header row (UA bold/center
        // + a background) and a body row containing a colspan=2 cell, plus
        // per-cell borders. Confirm header bg, cell borders, and the spanning
        // cell all emit fills.
        let cmds = list(
            "<html><body><table>\
               <thead><tr><th>A</th><th>B</th></tr></thead>\
               <tbody><tr><td colspan='2'>wide</td></tr></tbody>\
             </table></body></html>",
            "body{margin:0} table{margin:0;border-spacing:2px} \
             td,th{border:1px solid #888888;padding:6px} th{background:#ddddee}",
        );
        // header background present.
        let header_bg = cmds.iter().any(|c| matches!(
            c,
            PaintCmd::FillRect { color, .. } if color.r == 0xdd && color.g == 0xdd && color.b == 0xee
        ));
        assert!(header_bg, "header bg: {cmds:?}");
        // some border fills (the #888 border color).
        let border = cmds.iter().filter(|c| matches!(
            c,
            PaintCmd::FillRect { color, .. } if color.r == 0x88 && color.g == 0x88 && color.b == 0x88
        )).count();
        assert!(border >= 2, "expected cell border fills, got {border}");
        // the colspan cell's text is laid out (a glyph run exists).
        assert!(cmds
            .iter()
            .any(|c| matches!(c, PaintCmd::GlyphRun { text, .. } if text == "wide")));
    }

    // --- E9-M1: inline SVG shape display-list emission ---

    /// Collect the SvgShape commands from a display list.
    fn svg_shapes(cmds: &[PaintCmd]) -> Vec<&PaintCmd> {
        cmds.iter()
            .filter(|c| matches!(c, PaintCmd::SvgShape { .. }))
            .collect()
    }

    fn red() -> Rgba {
        Rgba {
            r: 255,
            g: 0,
            b: 0,
            a: 255,
        }
    }
    fn blue() -> Rgba {
        Rgba {
            r: 0,
            g: 0,
            b: 255,
            a: 255,
        }
    }

    /// The solid color of an `Option<SvgPaint>` (gradient → its first stop, or
    /// `None`). Lets E9-M1/M2 tests assert solid-color fills/strokes (E9-M3 §4.1).
    fn paint_color(p: &Option<SvgPaint>) -> Option<Rgba> {
        match p {
            Some(SvgPaint::Color(c)) => Some(*c),
            Some(SvgPaint::Gradient(g)) => g.stops.first().map(|s| s.color),
            None => None,
        }
    }

    #[test]
    fn svg_rect_emits_red_fill_at_translated_coords() {
        let cmds = list(
            "<html><body><svg width='100' height='100'>\
             <rect x='10' y='10' width='80' height='80' fill='red'/></svg></body></html>",
            "body{margin:0}",
        );
        let shapes = svg_shapes(&cmds);
        assert_eq!(shapes.len(), 1, "one rect shape: {cmds:?}");
        match shapes[0] {
            PaintCmd::SvgShape {
                geom,
                transform,
                fill,
                stroke,
                ..
            } => {
                assert_eq!(
                    *geom,
                    SvgGeom::Rect {
                        x: 10.0,
                        y: 10.0,
                        w: 80.0,
                        h: 80.0,
                        rx: 0.0,
                        ry: 0.0
                    }
                );
                assert_eq!(paint_color(fill), Some(red()));
                assert_eq!(*stroke, None);
                // no viewBox → identity scale, translate to the svg box origin (0,0).
                assert_eq!(*transform, [1.0, 0.0, 0.0, 1.0, 0.0, 0.0]);
            }
            _ => unreachable!(),
        }
    }

    #[test]
    fn svg_circle_ellipse_line_geom() {
        let cmds = list(
            "<html><body><svg width='100' height='100'>\
             <circle cx='50' cy='50' r='20' fill='blue'/>\
             <ellipse cx='50' cy='25' rx='40' ry='10' fill='red'/>\
             <line x1='0' y1='0' x2='100' y2='100' stroke='black' stroke-width='4'/>\
             </svg></body></html>",
            "body{margin:0}",
        );
        let shapes = svg_shapes(&cmds);
        assert_eq!(shapes.len(), 3, "circle+ellipse+line: {cmds:?}");
        // circle → ellipse rx==ry==r, blue fill.
        assert!(matches!(shapes[0],
            PaintCmd::SvgShape { geom: SvgGeom::Ellipse { cx, cy, rx, ry }, fill: Some(SvgPaint::Color(c)), .. }
            if *cx == 50.0 && *cy == 50.0 && *rx == 20.0 && *ry == 20.0 && *c == blue()));
        // ellipse rx!=ry.
        assert!(matches!(shapes[1],
            PaintCmd::SvgShape { geom: SvgGeom::Ellipse { rx, ry, .. }, .. }
            if *rx == 40.0 && *ry == 10.0));
        // line → stroke only, no fill, stroke-width honored.
        assert!(matches!(shapes[2],
            PaintCmd::SvgShape { geom: SvgGeom::Line { x2, y2, .. }, fill: None, stroke: Some(_), stroke_width, .. }
            if *x2 == 100.0 && *y2 == 100.0 && *stroke_width == 4.0));
    }

    #[test]
    fn svg_viewbox_scales_transform() {
        // viewBox 0 0 10 10 mapped onto a 100x100 box → uniform scale ×10.
        let cmds = list(
            "<html><body><svg width='100' height='100' viewBox='0 0 10 10'>\
             <rect x='1' y='1' width='8' height='8' fill='red'/></svg></body></html>",
            "body{margin:0}",
        );
        let shapes = svg_shapes(&cmds);
        assert_eq!(shapes.len(), 1);
        match shapes[0] {
            PaintCmd::SvgShape {
                geom, transform, ..
            } => {
                // geometry stays in user coords; the transform scales.
                assert_eq!(
                    *geom,
                    SvgGeom::Rect {
                        x: 1.0,
                        y: 1.0,
                        w: 8.0,
                        h: 8.0,
                        rx: 0.0,
                        ry: 0.0
                    }
                );
                assert_eq!(*transform, [10.0, 0.0, 0.0, 10.0, 0.0, 0.0]);
            }
            _ => unreachable!(),
        }
    }

    #[test]
    fn svg_fill_none_with_stroke_emits_stroke_only() {
        let cmds = list(
            "<html><body><svg width='100' height='100'>\
             <rect x='10' y='10' width='80' height='80' fill='none' stroke='black' stroke-width='2'/>\
             </svg></body></html>",
            "body{margin:0}",
        );
        let shapes = svg_shapes(&cmds);
        assert_eq!(shapes.len(), 1);
        assert!(matches!(shapes[0],
            PaintCmd::SvgShape { fill: None, stroke: Some(_), stroke_width, .. } if *stroke_width == 2.0));
    }

    #[test]
    fn svg_color_formats_all_parse() {
        let cmds = list(
            "<html><body><svg width='90' height='30'>\
             <rect x='0' y='0' width='10' height='10' fill='#00ff00'/>\
             <rect x='10' y='0' width='10' height='10' fill='rgb(0,0,255)'/>\
             <rect x='20' y='0' width='10' height='10' fill='blue'/></svg></body></html>",
            "body{margin:0}",
        );
        let fills: Vec<Rgba> = svg_shapes(&cmds)
            .iter()
            .filter_map(|c| match c {
                PaintCmd::SvgShape { fill, .. } => paint_color(fill),
                _ => None,
            })
            .collect();
        assert_eq!(fills.len(), 3);
        assert_eq!(
            fills[0],
            Rgba {
                r: 0,
                g: 255,
                b: 0,
                a: 255
            }
        );
        assert_eq!(fills[1], blue());
        assert_eq!(fills[2], blue());
    }

    #[test]
    fn svg_default_fill_is_black() {
        // No fill attribute → SVG initial fill = black.
        let cmds = list(
            "<html><body><svg width='50' height='50'>\
             <rect x='0' y='0' width='50' height='50'/></svg></body></html>",
            "body{margin:0}",
        );
        let shapes = svg_shapes(&cmds);
        assert!(matches!(shapes[0],
            PaintCmd::SvgShape { fill: Some(SvgPaint::Color(c)), .. } if *c == BLACK));
    }

    #[test]
    fn svg_fill_opacity_folds_into_alpha() {
        let cmds = list(
            "<html><body><svg width='50' height='50'>\
             <rect x='0' y='0' width='50' height='50' fill='red' fill-opacity='0.5'/>\
             </svg></body></html>",
            "body{margin:0}",
        );
        let shapes = svg_shapes(&cmds);
        match shapes[0] {
            PaintCmd::SvgShape {
                fill: Some(SvgPaint::Color(c)),
                ..
            } => {
                assert_eq!(c.r, 255);
                // 0.5 × 255 ≈ 128.
                assert!((c.a as i32 - 128).abs() <= 1, "alpha={}", c.a);
            }
            _ => panic!("expected a filled rect: {cmds:?}"),
        }
    }

    #[test]
    fn svg_inline_style_overrides_presentation_attr() {
        let cmds = list(
            "<html><body><svg width='50' height='50'>\
             <rect x='0' y='0' width='50' height='50' fill='red' style='fill:blue'/>\
             </svg></body></html>",
            "body{margin:0}",
        );
        let shapes = svg_shapes(&cmds);
        assert!(matches!(shapes[0],
            PaintCmd::SvgShape { fill: Some(SvgPaint::Color(c)), .. } if *c == blue()));
    }

    /// E137-M1: the SVG properties of a style sheet, over the attributes.
    #[test]
    fn svg_properties_of_a_sheet() {
        let cmds = list(
            "<html><body><svg width='50' height='40'>\
             <rect y='9' width='9' height='4' fill='red'/><rect class='no' width='9' height='9'/>\
             </svg></body></html>",
            "body { margin: 0; stroke: red } rect { x: 10%; width: 2em; fill: blue }\
             .no { display: none }",
        );
        let shapes = svg_shapes(&cmds);
        assert_eq!(shapes.len(), 1);
        assert!(matches!(shapes[0], PaintCmd::SvgShape {
            geom: SvgGeom::Rect { x: 5.0, y: 9.0, w: 32.0, h: 4.0, .. },
            fill: Some(SvgPaint::Color(f)), stroke: Some(SvgPaint::Color(s)), ..
        } if *f == blue() && *s == red()), "{shapes:?}");
        // An SVG file has its own sheets, and none of the page.
        let svg = b"<svg viewBox='0 0 40 30'><style>.a { fill: blue }</style>\
                    <rect class='a' width='9' height='9'/></svg>";
        let page = "<html><body><img src='c.svg' width='80' height='60'></body></html>";
        let cmds = list_with_files(page, ".a { stroke: red }", &[("c.svg", svg)], &["c.svg"]);
        assert!(matches!(svg_shapes(&cmds)[..], [PaintCmd::SvgShape {
            fill: Some(SvgPaint::Color(f)), stroke: None, ..
        }] if *f == blue()), "{cmds:?}");
    }

    /// E149-M5: system colours in presentation attributes, on a shape and from its group.
    #[test]
    fn svg_attributes_follow_the_scheme() {
        let page = "<html><body><svg width='50' height='40'><g stroke='CanvasText'>\
             <rect width='9' height='9' fill='Canvas'/></g></svg></body></html>";
        for (scheme, canvas, text) in [("light", 255, 0), ("dark", 18, 255)] {
            let cmds = list(page, &format!(":root {{ color-scheme: {scheme} }}"));
            let grey = |v| Rgba { r: v, g: v, b: v, a: 255 };
            assert!(matches!(svg_shapes(&cmds)[..], [PaintCmd::SvgShape {
                fill: Some(SvgPaint::Color(f)), stroke: Some(SvgPaint::Color(s)), ..
            }] if (*f, *s) == (grey(canvas), grey(text))), "{scheme} {cmds:?}");
        }
    }

    /// E137-M2: `<textPath>`: its `path`, a shape, the other side, several.
    #[test]
    fn textpath_lines() {
        let runs = |content: &str| {
            let page = format!("<html><body><svg width='99' height='99'>{content}</svg></body>");
            let cmds = list(&page, "body { margin: 0 }");
            // Where the first glyph of each run starts, and its direction.
            let at = |w: &[PaintCmd]| match w {
                [PaintCmd::PushTransform { matrix: m }, PaintCmd::GlyphRun { ascent, .. }] => {
                    Some([m[4] - ascent * m[1], m[5] + ascent * m[0], m[0], m[1]].map(f32::round))
                }
                _ => None,
            };
            cmds.windows(2).filter_map(at).collect::<Vec<_>>()
        };
        let shapes = "<defs><path id=a d='M9 0H99' transform='translate(0 5)' pathLength='10'/>\
                      <circle id=c cx='50' cy='50' r='9999'/></defs>";
        let text = |t: &str| runs(&format!("{shapes}<text>{t}</text>"));
        assert_eq!(text("<textPath path='M5 9H90' href='#a'>x</textPath>"), [[5.0, 9.0, 1.0, 0.0]]);
        let right = text("<textPath path='M5 9H90' side=right>x</textPath>");
        assert_eq!(right, [[90.0, 9.0, -1.0, 0.0]]);
        let two = "<textPath href='#a' startOffset='5'>x</textPath>\
                   <textPath href='#c'>x</textPath>";
        assert_eq!(
            text(two),
            [[54.0, 5.0, 1.0, 0.0], [10049.0, 50.0, 0.0, 1.0]],
        );
    }

    /// E137-M2: dashes in the units of the `pathLength`, from the start of the shape.
    #[test]
    fn dashes_of_a_path_length() {
        let dash = |attrs: &str| {
            let page = format!(
                "<html><body><svg width='99' height='99'><rect width='20' height='30' stroke='red' \
                 stroke-dasharray='1 3' stroke-dashoffset='2' {attrs}/></svg></body></html>"
            );
            let cmds = list(&page, "");
            let Some(PaintCmd::SvgShape { stroke_style: s, .. }) = svg_shapes(&cmds).pop() else {
                panic!("no shape");
            };
            (s.dash.clone(), s.dash_offset)
        };
        assert_eq!(dash(""), (Some(vec![1.0, 3.0]), 2.0));
        assert_eq!(dash("pathLength='10'"), (Some(vec![10.0, 30.0]), 20.0));
        assert_eq!(dash("pathLength='0'").0, None);
        let circle = SvgGeom::Ellipse { cx: 5.0, cy: 5.0, rx: 4.0, ry: 4.0 };
        assert_eq!(geom_ops(&circle)[0], crate::svg_path::PathOp::MoveTo(9.0, 5.0));
        let round = SvgGeom::Rect { x: 1.0, y: 2.0, w: 9.0, h: 9.0, rx: 3.0, ry: 2.0 };
        assert_eq!(geom_ops(&round)[0], crate::svg_path::PathOp::MoveTo(4.0, 2.0));
    }

    /// E137-M3: the vertices of a path and which way it goes at them.
    #[test]
    fn vertices_of_a_path() {
        let of = |d: &str| {
            let (ops, ends) = crate::svg_path::parse_segments(d);
            let turn = |v: &MarkerVertex| v.angle.to_degrees().rem_euclid(360.0).round();
            let round = |v: &MarkerVertex| [v.x, v.y, turn(v)];
            marker_vertices(&ops, &ends).iter().map(round).collect::<Vec<_>>()
        };
        // Halfway at a corner; an arc of several curves is one segment.
        assert_eq!(of("M0 0H9V9"), [[0.0, 0.0, 0.0], [9.0, 0.0, 45.0], [9.0, 9.0, 90.0]]);
        assert_eq!(of("M0 0A9 9 0 1 1 0 .1").len(), 2);
        // The end of one subpath and the start of the next stand alone.
        assert_eq!(of("M0 0H9M9 9V20")[1..3], [[9.0, 0.0, 0.0], [9.0, 9.0, 90.0]]);
        // A closed one goes round; closing no distance is no vertex.
        let square = [[0.0, 0.0, 315.0], [9.0, 0.0, 45.0], [9.0, 9.0, 135.0], [0.0, 9.0, 225.0]];
        assert_eq!(of("M0 0H9V9H0Z")[..4], square);
        assert_eq!(of("M0 0H9V9H0Z")[4], square[0]);
        assert_eq!(of("M0 0H9V9H0V0Z").len(), 5);
        assert_eq!(of("M5 0V5Z")[0], [5.0, 0.0, 180.0]);
        assert_eq!(of("M5 5ZZZ").len(), 4);
    }

    /// E137-M3: a marker is as large as its attributes and the stroke say, lies
    /// with its reference point on the vertex, and comes when `paint-order` says.
    #[test]
    fn marker_viewports() {
        let page = |style: &str| {
            let page = format!(
                "<html><body><svg width='99' height='99'><marker id=m viewBox='0 0 10 10' refX='5' \
                 refY='10' markerWidth='4' markerHeight='4'>\
                 <rect width='10' height='10' fill='red'/></marker>\
                 <g style='stroke: blue; stroke-width: 5; marker-mid: url(#m); {style}'>\
                 <path d='M0 0H50V50'/></g></svg></body></html>"
            );
            list(&page, "body { margin: 0 }")
        };
        let cmds = page("");
        let [_, PaintCmd::SvgShape { transform, .. }] = svg_shapes(&cmds)[..] else {
            panic!("{cmds:?}");
        };
        assert!(approx6(*transform, [2.0, 0.0, 0.0, 2.0, 40.0, -20.0], 1e-3), "{transform:?}");
        let order = |v: &str| -> Vec<String> {
            let cmds = page(&format!("paint-order: {v}"));
            let one = |c: &&PaintCmd| match c {
                PaintCmd::SvgShape { geom: SvgGeom::Rect { .. }, .. } => "m",
                PaintCmd::SvgShape { fill: None, .. } => "s",
                PaintCmd::SvgShape { stroke: None, .. } => "f",
                _ => "fs",
            };
            svg_shapes(&cmds).iter().map(one).map(String::from).collect()
        };
        assert_eq!(order("normal"), ["fs", "m"]);
        assert_eq!(order("markers"), ["m", "fs"]);
        assert_eq!((order("stroke markers"), order("fill markers")), (
            ["s", "m", "f"].map(String::from).to_vec(),
            ["f", "m", "s"].map(String::from).to_vec(),
        ));
    }

    /// E137-M5: what children have from the group around them, and `display` and
    /// `color` as attributes.
    #[test]
    fn svg_group_values() {
        let cmds = list(
            "<html><body><svg width='99' height='99'><symbol id=s display='none'><rect width='9' \
             height='9'/></symbol><use href='#s'/><g fill-rule='evenodd' fill='currentcolor' \
             fill-opacity='.2' color='blue' text-anchor='end'><path d='M0 0H9V9'/>\
             <text x='50'>x</text><g display='none'><rect width='9' height='9'/></g></g>\
             </svg></body>",
            "body { margin: 0 }",
        );
        let [PaintCmd::SvgShape { fill: Some(SvgPaint::Color(c)), fill_rule, .. }] =
            svg_shapes(&cmds)[..]
        else {
            panic!("{cmds:?}");
        };
        assert_eq!((*c, *fill_rule), (Rgba { a: 51, ..blue() }, SvgFillRule::EvenOdd));
        let x = cmds.iter().find_map(|c| match c {
            PaintCmd::GlyphRun { origin, .. } => Some(origin.0),
            _ => None,
        });
        assert!(x.is_some_and(|x| x < 50.0), "{x:?}");
    }

    /// E137-M4: `context-fill` / `context-stroke` of a `<use>` and a marker, and
    /// a gradient laid over the whole of the instance.
    #[test]
    fn context_paints() {
        let fills = |content: &str| {
            let page = format!("<html><body><svg width='99' height='99'>{content}</svg></body>");
            let cmds = list(&page, "body { margin: 0 }");
            let fill = |c: &&PaintCmd| match c {
                PaintCmd::SvgShape { geom: SvgGeom::Rect { .. }, fill, .. } => fill.clone(),
                _ => None,
            };
            svg_shapes(&cmds).iter().filter_map(fill).collect::<Vec<_>>()
        };
        let color = |p: &SvgPaint| matches!(p, SvgPaint::Color(c) if *c == blue());
        let used = "<defs><g id=a color='blue'><rect width='9' height='9' fill='context-fill'/>\
                    <rect x='9' width='9' height='9' fill='context-stroke'/></g></defs>";
        // Of the `<use>`, in the colour of the content; and no stroke.
        let p = fills(&format!("{used}<use href='#a' color='red' fill='currentcolor'/>"));
        assert!(p.len() == 1 && color(&p[0]), "{p:?}");
        assert!(fills("<rect width='9' height='9' fill='context-fill'/>").is_empty());
        let marker = "<marker id=m><rect width='1' height='1' fill='context-stroke'/></marker>";
        let line = "<path d='M9 9H20' stroke='blue' style='marker-end: url(#m)'/>";
        let p = fills(&format!("{marker}{line}"));
        assert!(p.len() == 1 && color(&p[0]), "{p:?}");
        let grad = "<linearGradient id=g><stop/><stop offset='1'/></linearGradient>";
        let both = "<use href='#a' x='5' stroke='url(#g)' fill='url(#g)'/>";
        let p = fills(&format!("{grad}{used}{both}"));
        let [SvgPaint::Gradient(a), SvgPaint::Gradient(b)] = &p[..] else { panic!("{p:?}") };
        assert_eq!(a.units, GradUnits::UserSpaceOnUse);
        assert!(approx6(a.transform, [18.0, 0.0, 0.0, 9.0, 0.0, 0.0], 1e-3), "{a:?}");
        assert_eq!(a.transform, b.transform);
        // An instance of itself ends.
        fills("<g id=c><use href='#c' fill='url(#g)'/><use href='#c' fill='url(#g)'/></g>");
    }

    #[test]
    fn svg_unknown_tag_skipped() {
        // <g>/<text>/<path> are deferred → no shape; the rect still emits.
        let cmds = list(
            "<html><body><svg width='50' height='50'>\
             <g></g><text>hi</text><path/>\
             <rect x='0' y='0' width='10' height='10' fill='red'/></svg></body></html>",
            "body{margin:0}",
        );
        assert_eq!(svg_shapes(&cmds).len(), 1, "only the rect: {cmds:?}");
    }

    #[test]
    fn non_svg_page_emits_no_svg_shapes() {
        let cmds = list(
            "<html><body><div id='d'>x</div></body></html>",
            "body{margin:0} #d{background:#ff0000;width:40px;height:40px}",
        );
        assert!(svg_shapes(&cmds).is_empty());
    }

    // --- E9-M2: <path> / <polygon> / <polyline> + fill-rule / cap / join ---

    use crate::svg_path::PathOp;

    #[test]
    fn svg_path_emits_path_geom() {
        let cmds = list(
            "<html><body><svg width='100' height='100'>\
             <path d='M10 10 L90 10 L90 90 Z' fill='red'/></svg></body></html>",
            "body{margin:0}",
        );
        let shapes = svg_shapes(&cmds);
        assert_eq!(shapes.len(), 1, "one path shape: {cmds:?}");
        match shapes[0] {
            PaintCmd::SvgShape {
                geom,
                fill,
                fill_rule,
                ..
            } => {
                assert_eq!(
                    *geom,
                    SvgGeom::Path(vec![
                        PathOp::MoveTo(10.0, 10.0),
                        PathOp::LineTo(90.0, 10.0),
                        PathOp::LineTo(90.0, 90.0),
                        PathOp::Close,
                    ])
                );
                assert_eq!(paint_color(fill), Some(red()));
                assert_eq!(*fill_rule, SvgFillRule::NonZero);
            }
            _ => unreachable!(),
        }
    }

    #[test]
    fn svg_path_fill_rule_evenodd_parsed() {
        let cmds = list(
            "<html><body><svg width='100' height='100'>\
             <path d='M0 0 L10 0 L10 10 Z' fill='red' fill-rule='evenodd'/></svg></body></html>",
            "body{margin:0}",
        );
        let shapes = svg_shapes(&cmds);
        assert!(matches!(
            shapes[0],
            PaintCmd::SvgShape {
                fill_rule: SvgFillRule::EvenOdd,
                ..
            }
        ));
    }

    #[test]
    fn svg_polygon_closes_polyline_does_not() {
        let poly = list(
            "<html><body><svg width='100' height='100'>\
             <polygon points='50,5 90,90 10,90' fill='red'/></svg></body></html>",
            "body{margin:0}",
        );
        match svg_shapes(&poly)[0] {
            PaintCmd::SvgShape {
                geom: SvgGeom::Path(ops),
                ..
            } => {
                assert_eq!(*ops.last().unwrap(), PathOp::Close);
            }
            _ => panic!("expected polygon path"),
        }
        let line = list(
            "<html><body><svg width='100' height='100'>\
             <polyline points='0,0 10,0 10,10' fill='none' stroke='black'/></svg></body></html>",
            "body{margin:0}",
        );
        match svg_shapes(&line)[0] {
            PaintCmd::SvgShape {
                geom: SvgGeom::Path(ops),
                ..
            } => {
                assert!(
                    !ops.iter().any(|o| matches!(o, PathOp::Close)),
                    "polyline has no Close"
                );
            }
            _ => panic!("expected polyline path"),
        }
    }

    #[test]
    fn svg_empty_path_emits_no_command() {
        let empty = list(
            "<html><body><svg width='50' height='50'>\
             <path d='' fill='red'/></svg></body></html>",
            "body{margin:0}",
        );
        assert!(svg_shapes(&empty).is_empty(), "empty d → no command");
        let missing = list(
            "<html><body><svg width='50' height='50'>\
             <path fill='red'/></svg></body></html>",
            "body{margin:0}",
        );
        assert!(svg_shapes(&missing).is_empty(), "missing d → no command");
    }

    #[test]
    fn svg_stroke_cap_and_join_parsed() {
        let cmds = list(
            "<html><body><svg width='100' height='100'>\
             <polyline points='0,0 10,10' fill='none' stroke='black' \
             stroke-linecap='round' stroke-linejoin='bevel'/></svg></body></html>",
            "body{margin:0}",
        );
        assert!(matches!(
            svg_shapes(&cmds)[0],
            PaintCmd::SvgShape {
                stroke_cap: SvgLineCap::Round,
                stroke_join: SvgLineJoin::Bevel,
                ..
            }
        ));
    }

    // --- E74-M1: stroke-dasharray / stroke-dashoffset ---

    #[test]
    fn parse_dasharray_forms() {
        assert_eq!(parse_dasharray("10 5", parse_len), Some(vec![10.0, 5.0]));
        assert_eq!(parse_dasharray("10,5", parse_len), Some(vec![10.0, 5.0]));
        assert_eq!(
            parse_dasharray(" 4px , 2 3 1 ", parse_len),
            Some(vec![4.0, 2.0, 3.0, 1.0])
        );
        // Odd count → repeated to even (SVG 1.1 §11.4).
        assert_eq!(
            parse_dasharray("5 3 2", parse_len),
            Some(vec![5.0, 3.0, 2.0, 5.0, 3.0, 2.0])
        );
        assert_eq!(parse_dasharray("4", parse_len), Some(vec![4.0, 4.0]));
        // Zero dashes are fine as long as the sum is positive.
        assert_eq!(parse_dasharray("0 4", parse_len), Some(vec![0.0, 4.0]));
    }

    #[test]
    fn parse_dasharray_invalid_is_solid() {
        for bad in [
            "none", "NONE", "", "  ", "0", "0 0", "5 -1", "5 abc", "inf 2", "5,,", ",5",
            "5,,3", "5 3,",
        ] {
            assert_eq!(parse_dasharray(bad, parse_len), None, "{bad:?} must be solid");
        }
    }

    fn first_stroke_style(html: &str) -> SvgStrokeStyle {
        let cmds = list(html, "body{margin:0}");
        match svg_shapes(&cmds).first() {
            Some(PaintCmd::SvgShape { stroke_style, .. }) => stroke_style.clone(),
            _ => panic!("no SvgShape: {cmds:?}"),
        }
    }

    #[test]
    fn svg_dasharray_and_offset_carried_on_shape() {
        let st = first_stroke_style(
            "<html><body><svg width='100' height='20'>\
             <line x1='0' y1='10' x2='100' y2='10' stroke='black' \
             stroke-dasharray='10 5' stroke-dashoffset='3'/></svg></body></html>",
        );
        assert_eq!(st.dash, Some(vec![10.0, 5.0]));
        assert_eq!(st.dash_offset, 3.0);
        // Inline style wins over the presentation attribute.
        let st = first_stroke_style(
            "<html><body><svg width='100' height='20'>\
             <line x1='0' y1='10' x2='100' y2='10' stroke='black' \
             stroke-dasharray='10 5' style='stroke-dasharray: 2 2'/></svg></body></html>",
        );
        assert_eq!(st.dash, Some(vec![2.0, 2.0]));
    }

    #[test]
    fn svg_no_dasharray_is_default_style() {
        let st = first_stroke_style(
            "<html><body><svg width='100' height='20'>\
             <line x1='0' y1='10' x2='100' y2='10' stroke='black' \
             stroke-dashoffset='7'/></svg></body></html>",
        );
        // An offset alone (no pattern) is meaningless → exactly the default.
        assert_eq!(st, SvgStrokeStyle::default());
        let st = first_stroke_style(
            "<html><body><svg width='100' height='20'>\
             <line x1='0' y1='10' x2='100' y2='10' stroke='black' \
             stroke-dasharray='4 -2'/></svg></body></html>",
        );
        assert_eq!(st, SvgStrokeStyle::default(), "negative → solid");
    }

    // --- E74-M2: stroke-miterlimit + inherited stroke properties ---

    #[test]
    fn svg_miterlimit_parsed_and_validated() {
        let line = |attr: &str| {
            first_stroke_style(&format!(
                "<html><body><svg width='100' height='20'>\
                 <polyline points='0,0 50,10 100,0' fill='none' stroke='black' {attr}/>\
                 </svg></body></html>"
            ))
            .miter_limit
        };
        assert_eq!(line(""), 4.0, "initial");
        assert_eq!(line("stroke-miterlimit='1'"), 1.0);
        assert_eq!(line("stroke-miterlimit='10.5'"), 10.5);
        assert_eq!(line("style='stroke-miterlimit: 2'"), 2.0);
        // < 1 or junk is invalid → initial.
        assert_eq!(line("stroke-miterlimit='0.5'"), 4.0);
        assert_eq!(line("stroke-miterlimit='abc'"), 4.0);
    }

    #[test]
    fn svg_stroke_props_inherit_from_g() {
        let cmds = list(
            "<html><body><svg width='100' height='40'>\
             <g stroke='black' stroke-dasharray='4' stroke-dashoffset='1' \
                stroke-linecap='round' stroke-linejoin='bevel' stroke-miterlimit='2' \
                stroke-opacity='0.5'>\
               <line x1='0' y1='10' x2='100' y2='10'/>\
               <g><line x1='0' y1='20' x2='100' y2='20' stroke-dasharray='none' \
                   stroke-linecap='square'/></g>\
             </g></svg></body></html>",
            "body{margin:0}",
        );
        let shapes = svg_shapes(&cmds);
        assert_eq!(shapes.len(), 2, "{cmds:?}");
        match shapes[0] {
            PaintCmd::SvgShape {
                stroke: Some(SvgPaint::Color(c)),
                stroke_cap,
                stroke_join,
                stroke_style,
                ..
            } => {
                assert_eq!(*stroke_cap, SvgLineCap::Round);
                assert_eq!(*stroke_join, SvgLineJoin::Bevel);
                assert_eq!(stroke_style.dash, Some(vec![4.0, 4.0]));
                assert_eq!(stroke_style.dash_offset, 1.0);
                assert_eq!(stroke_style.miter_limit, 2.0);
                assert!((c.a as i32 - 128).abs() <= 1, "stroke-opacity inherited: {c:?}");
            }
            other => panic!("unexpected {other:?}"),
        }
        // A nested element's own value overrides the inherited one; `none`
        // turns the inherited dash pattern off.
        match shapes[1] {
            PaintCmd::SvgShape {
                stroke_cap,
                stroke_join,
                stroke_style,
                ..
            } => {
                assert_eq!(*stroke_cap, SvgLineCap::Square);
                assert_eq!(*stroke_join, SvgLineJoin::Bevel, "still inherited");
                assert_eq!(stroke_style.dash, None);
            }
            other => panic!("unexpected {other:?}"),
        }
    }

    #[test]
    fn svg_group_opacity_is_not_inherited_as_stroke_opacity() {
        // `opacity` is not an inherited property; only stroke-opacity cascades.
        let cmds = list(
            "<html><body><svg width='100' height='20'>\
             <g stroke-opacity='1'><line x1='0' y1='10' x2='100' y2='10' stroke='black'/></g>\
             </svg></body></html>",
            "body{margin:0}",
        );
        assert!(matches!(
            svg_shapes(&cmds)[0],
            PaintCmd::SvgShape { stroke: Some(SvgPaint::Color(c)), .. } if c.a == 255
        ));
    }

    #[test]
    fn svg_inherit_keyword_takes_parent_value() {
        let st = first_stroke_style(
            "<html><body><svg width='100' height='20'><g stroke-dasharray='4' stroke-miterlimit='2'>\
             <line x1='0' y1='10' x2='100' y2='10' stroke='black' \
             stroke-dasharray='inherit' style='stroke-miterlimit: INHERIT'/></g></svg></body></html>",
        );
        assert_eq!(st.dash, Some(vec![4.0, 4.0]));
        assert_eq!(st.miter_limit, 2.0);
    }

    // --- E74-M3: paint-order + vector-effect ---

    #[test]
    fn paint_order_keyword_lists() {
        for (v, want) in [
            ("normal", false),
            ("fill", false),
            ("fill stroke", false),
            ("fill markers", false), // stroke omitted → after fill
            ("markers", false),      // → markers fill stroke
            ("stroke", true),        // → stroke fill markers
            ("stroke fill", true),
            ("markers stroke", true),
            ("stroke markers fill", true),
            ("markers fill stroke", false),
            ("stroke stroke", false), // repeated → invalid → normal
            ("stroke bogus", false),
            ("", false),
        ] {
            assert_eq!(paint_order_stroke_first(v), want, "{v:?}");
        }
    }

    #[test]
    fn svg_paint_order_and_vector_effect_carried() {
        let cmds = list(
            "<html><body><svg width='100' height='40'>\
             <g paint-order='stroke' vector-effect='non-scaling-stroke'>\
               <rect width='10' height='10' stroke='black'/>\
               <rect width='10' height='10' stroke='black' style='paint-order: FILL'\
                     vector-effect='non-scaling-stroke'/>\
             </g></svg></body></html>",
            "body{margin:0}",
        );
        let styles: Vec<SvgStrokeStyle> = svg_shapes(&cmds)
            .into_iter()
            .map(|c| match c {
                PaintCmd::SvgShape { stroke_style, .. } => stroke_style.clone(),
                _ => unreachable!(),
            })
            .collect();
        // paint-order inherits from the <g>; vector-effect does not.
        assert!(styles[0].stroke_first);
        assert!(!styles[0].non_scaling, "vector-effect is not inherited");
        // Own (case-insensitive) value overrides; own vector-effect applies.
        assert!(!styles[1].stroke_first);
        assert!(styles[1].non_scaling);
    }

    // --- E9-M3: transform attribute / <g> / gradients / <text> ---

    fn approx6(a: [f32; 6], b: [f32; 6], tol: f32) -> bool {
        a.iter().zip(b.iter()).all(|(x, y)| (x - y).abs() <= tol)
    }

    #[test]
    fn parse_transform_attr_translate() {
        assert!(approx6(
            parse_transform_attr("translate(50,0)"),
            [1.0, 0.0, 0.0, 1.0, 50.0, 0.0],
            1e-4
        ));
        // single-arg translate → ty defaults to 0.
        assert!(approx6(
            parse_transform_attr("translate(7)"),
            [1.0, 0.0, 0.0, 1.0, 7.0, 0.0],
            1e-4
        ));
    }

    #[test]
    fn parse_transform_attr_rotate() {
        // rotate(90) → [0,1,-1,0,0,0].
        assert!(approx6(
            parse_transform_attr("rotate(90)"),
            [0.0, 1.0, -1.0, 0.0, 0.0, 0.0],
            1e-4
        ));
    }

    #[test]
    fn parse_transform_attr_rotate_about_center() {
        let m = to_transform(parse_transform_attr("rotate(90,10,10)"));
        let map = |x: f32, y: f32| {
            let mut p = [tiny_skia::Point::from_xy(x, y)];
            m.map_points(&mut p);
            (p[0].x, p[0].y)
        };
        // (10,10) is the fixed point; (20,10) → (10,20).
        let (fx, fy) = map(10.0, 10.0);
        assert!(
            (fx - 10.0).abs() < 1e-3 && (fy - 10.0).abs() < 1e-3,
            "fixed=({fx},{fy})"
        );
        let (ax, ay) = map(20.0, 10.0);
        assert!(
            (ax - 10.0).abs() < 1e-3 && (ay - 20.0).abs() < 1e-3,
            "mapped=({ax},{ay})"
        );
    }

    #[test]
    fn parse_transform_attr_scale_then_translate() {
        // "scale(2) translate(5,5)" composes f1·f2 → point (0,0) maps to (10,10).
        let m = to_transform(parse_transform_attr("scale(2) translate(5,5)"));
        let mut p = [tiny_skia::Point::from_xy(0.0, 0.0)];
        m.map_points(&mut p);
        assert!(
            (p[0].x - 10.0).abs() < 1e-3 && (p[0].y - 10.0).abs() < 1e-3,
            "got ({},{})",
            p[0].x,
            p[0].y
        );
    }

    #[test]
    fn parse_transform_attr_matrix_and_lenient() {
        assert!(approx6(
            parse_transform_attr("matrix(1,0,0,1,30,40)"),
            [1.0, 0.0, 0.0, 1.0, 30.0, 40.0],
            1e-4
        ));
        // empty / absent → identity.
        assert!(approx6(
            parse_transform_attr(""),
            [1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
            1e-4
        ));
        // E148-M4: an error anywhere → none applies; signs separate numbers.
        for bad in ["translate(5) x", "rotate(9,)", "rotate(9,1)", "scale(2,,2)", "skewX(1 2)"] {
            assert_eq!(parse_transform_attr(bad), UNIT, "{bad}");
        }
        let good = parse_transform_attr(" translate(5-3) , scale(2)");
        assert_eq!(good, [2.0, 0.0, 0.0, 2.0, 5.0, -3.0]);
    }

    // E148-M4: a style moves SVG content as it does boxes, about its own origin.
    #[test]
    fn a_style_transforms_svg_content() {
        let at = |rect: &str, css: &str| {
            let html = format!("<svg width='200' height='100'>{rect}</svg>");
            let css = format!("body{{margin:0}} svg{{display:block}} rect{{{css}}}");
            let cmds = list(&html, &css);
            cmds.iter().find_map(|c| match c {
                PaintCmd::SvgShape { transform, .. } => Some(transform.map(|v| v.round())),
                _ => None,
            })
        };
        let rect = "<rect x='20' y='20' width='40' height='20' transform='scale(3)'/>";
        // Of the attribute, unless a style has one; `none` is one too.
        assert_eq!(at(rect, ""), Some([3.0, 0.0, 0.0, 3.0, 0.0, 0.0]));
        assert_eq!(at(rect, "transform: none"), Some(UNIT));
        assert_eq!(at(rect, "translate: 5px"), Some([3.0, 0.0, 0.0, 3.0, 5.0, 0.0]));
        // About 0 0, and percentages are of the picture, …
        assert_eq!(at(rect, "transform: scale(2)"), Some([2.0, 0.0, 0.0, 2.0, 0.0, 0.0]));
        let half = "transform: translate(50%, 50%)";
        assert_eq!(at(rect, half), Some([1.0, 0.0, 0.0, 1.0, 100.0, 50.0]));
        let center = "transform: scale(2); transform-origin: center";
        assert_eq!(at(rect, center), Some([2.0, 0.0, 0.0, 2.0, -100.0, -50.0]));
        // … or of the box around the shape.
        let own = format!("transform-box: fill-box; {center}");
        assert_eq!(at(rect, &own), Some([2.0, 0.0, 0.0, 2.0, -40.0, -30.0]));
    }

    // E148-M7
    #[test]
    fn a_container_is_measured_once() {
        let css = "body{margin:0} svg{display:block} \
            g{transform-box:fill-box;transform-origin:100% 0;transform:scale(2)}";
        let shapes = |n: usize| {
            let g = "<g><rect x='10' y='10' width='30' height='10'/>".repeat(n) + &"</g>".repeat(n);
            MEASURED.set(0);
            let cmds = list(&format!("<svg width='200' height='100'>{g}</svg>"), css);
            cmds.into_iter().filter_map(|c| match c {
                PaintCmd::SvgShape { transform, .. } => Some(transform),
                _ => None,
            }).collect::<Vec<_>>()
        };
        assert_eq!(shapes(1), [[2.0, 0.0, 0.0, 2.0, -40.0, -10.0]]);
        // Also deeper than a `<use>` may go.
        assert_eq!(shapes(40).len(), 40);
        assert_eq!(MEASURED.get(), 40);
    }

    #[test]
    fn a_gradient_in_user_space_is_as_wide_as_the_picture() {
        let grad = "<linearGradient id='g' gradientUnits='userSpaceOnUse'>\
            <stop stop-color='red'/><stop offset='1'/></linearGradient>";
        let rect = "<rect fill='url(#g)' width='9' height='9'/>";
        let html = format!("<svg width='200' height='100'>{grad}{rect}</svg>");
        let kind = list(&html, "").into_iter().find_map(|c| match c {
            PaintCmd::SvgShape { fill: Some(SvgPaint::Gradient(g)), .. } => Some(g.kind),
            _ => None,
        });
        assert_eq!(kind, Some(GradKind::Linear { x1: 0.0, y1: 0.0, x2: 200.0, y2: 0.0 }));
    }

    #[test]
    fn svg_g_transform_composes_into_shape() {
        let cmds = list(
            "<html><body><svg width='100' height='100'>\
             <g transform='translate(50,0)'>\
             <rect x='0' y='0' width='10' height='10' fill='red'/></g></svg></body></html>",
            "body{margin:0}",
        );
        let shapes = svg_shapes(&cmds);
        assert_eq!(shapes.len(), 1);
        match shapes[0] {
            PaintCmd::SvgShape { transform, .. } => {
                // viewBox identity · translate(50,0).
                assert!(
                    approx6(*transform, [1.0, 0.0, 0.0, 1.0, 50.0, 0.0], 1e-4),
                    "{transform:?}"
                );
            }
            _ => unreachable!(),
        }
    }

    // --- E38-M1: <use>/<symbol>/<defs> instancing ---

    #[test]
    fn svg_use_instantiates_defs_target_at_offset() {
        // <use href="#c" x=20 y=20> paints the <defs> circle translated by (20,20).
        let cmds = list(
            "<html><body><svg width='100' height='100'>\
             <defs><circle id='c' r='10' cx='0' cy='0' fill='red'/></defs>\
             <use href='#c' x='20' y='20'/></svg></body></html>",
            "body{margin:0}",
        );
        let shapes = svg_shapes(&cmds);
        assert_eq!(shapes.len(), 1, "one instanced circle: {cmds:?}");
        match shapes[0] {
            PaintCmd::SvgShape {
                geom,
                transform,
                fill,
                ..
            } => {
                // Geometry stays in user coords; the +20,+20 lands in the matrix.
                assert!(matches!(geom, SvgGeom::Ellipse { cx, cy, rx, ry }
                    if *cx == 0.0 && *cy == 0.0 && *rx == 10.0 && *ry == 10.0));
                assert_eq!(paint_color(fill), Some(red()));
                assert!(
                    approx6(*transform, [1.0, 0.0, 0.0, 1.0, 20.0, 20.0], 1e-4),
                    "{transform:?}"
                );
            }
            _ => unreachable!(),
        }
    }

    #[test]
    fn svg_symbol_renders_only_via_use() {
        // A directly-walked <symbol> paints nothing; <use href="#s"> paints its rect.
        let direct = list(
            "<html><body><svg width='100' height='100'>\
             <symbol id='s'><rect x='0' y='0' width='10' height='10' fill='red'/></symbol>\
             </svg></body></html>",
            "body{margin:0}",
        );
        assert!(
            svg_shapes(&direct).is_empty(),
            "symbol is a non-rendered template: {direct:?}"
        );

        let used = list(
            "<html><body><svg width='100' height='100'>\
             <symbol id='s'><rect x='0' y='0' width='10' height='10' fill='red'/></symbol>\
             <use href='#s'/></svg></body></html>",
            "body{margin:0}",
        );
        let shapes = svg_shapes(&used);
        assert_eq!(shapes.len(), 1, "use renders the symbol's children: {used:?}");
        assert!(matches!(shapes[0],
            PaintCmd::SvgShape { geom: SvgGeom::Rect { w, h, .. }, fill: Some(SvgPaint::Color(c)), .. }
            if *w == 10.0 && *h == 10.0 && *c == red()));
    }

    #[test]
    fn svg_use_xlink_href_resolves() {
        let cmds = list(
            "<html><body><svg width='100' height='100'>\
             <defs><circle id='c' r='5' cx='0' cy='0' fill='red'/></defs>\
             <use xlink:href='#c' x='10' y='0'/></svg></body></html>",
            "body{margin:0}",
        );
        let shapes = svg_shapes(&cmds);
        assert_eq!(shapes.len(), 1, "xlink:href resolves: {cmds:?}");
        match shapes[0] {
            PaintCmd::SvgShape { transform, .. } => assert!(
                approx6(*transform, [1.0, 0.0, 0.0, 1.0, 10.0, 0.0], 1e-4),
                "{transform:?}"
            ),
            _ => unreachable!(),
        }
    }

    #[test]
    fn svg_use_cycle_terminates() {
        // <g id="g"> contains a <use href="#g"> → self-reference; must not hang.
        let cmds = list(
            "<html><body><svg width='100' height='100'>\
             <g id='g'><rect x='0' y='0' width='10' height='10' fill='red'/>\
             <use href='#g'/></g></svg></body></html>",
            "body{margin:0}",
        );
        // It terminates (the depth cap stops the recursion); the rect paints at
        // least once and the count is bounded, not infinite.
        let n = svg_shapes(&cmds).len();
        assert!(n >= 1, "the rect paints: {cmds:?}");
        assert!(n <= SVG_USE_DEPTH_CAP + 2, "recursion bounded: got {n}");
    }

    // --- E38-M2: <pattern> fills ---

    #[test]
    fn svg_pattern_fill_tiles_clipped_to_rect() {
        // A 10x10 userSpaceOnUse pattern (one circle) tiles across a 40x40 rect:
        // a PushClip to the rect, then ~16 circle tiles (4x4 grid + edge), PopClip.
        let cmds = list(
            "<html><body><svg width='100' height='100'>\
             <defs><pattern id='p' x='0' y='0' width='10' height='10' patternUnits='userSpaceOnUse'>\
             <circle cx='5' cy='5' r='3' fill='red'/></pattern></defs>\
             <rect x='0' y='0' width='40' height='40' fill='url(#p)'/></svg></body></html>",
            "body{margin:0}",
        );
        // Bracketed by exactly one PushSvgClip + PopClip.
        let pushes = cmds
            .iter()
            .filter(|c| matches!(c, PaintCmd::PushSvgClip { .. }))
            .count();
        let pops = cmds
            .iter()
            .filter(|c| matches!(c, PaintCmd::PopClip))
            .count();
        assert_eq!(pushes, 1, "one PushSvgClip: {cmds:?}");
        assert_eq!(pops, 1, "one PopClip: {cmds:?}");
        // The clip is the 40x40 rect: 4x4 tiles, each a circle.
        let shapes = svg_shapes(&cmds);
        assert_eq!(shapes.len(), 16, "4x4 circle tiles: {}", shapes.len());
        assert!(shapes.iter().all(|c| matches!(c,
            PaintCmd::SvgShape { geom: SvgGeom::Ellipse { rx, ry, .. }, fill: Some(SvgPaint::Color(col)), .. }
            if *rx == 3.0 && *ry == 3.0 && *col == red())));
    }

    #[test]
    fn svg_pattern_tile_positions_step_by_tile_size() {
        // Each tile's transform is translate(tile_x, tile_y); the first tile sits
        // at the rect origin, the next one tile-width over.
        let cmds = list(
            "<html><body><svg width='100' height='100'>\
             <defs><pattern id='p' width='10' height='10' patternUnits='userSpaceOnUse'>\
             <circle cx='5' cy='5' r='3' fill='red'/></pattern></defs>\
             <rect x='0' y='0' width='20' height='10' fill='url(#p)'/></svg></body></html>",
            "body{margin:0}",
        );
        let txs: Vec<f32> = svg_shapes(&cmds)
            .iter()
            .filter_map(|c| match c {
                PaintCmd::SvgShape { transform, .. } => Some(transform[4]),
                _ => None,
            })
            .collect();
        assert_eq!(txs, [0.0, 10.0]);
    }

    #[test]
    fn svg_pattern_object_bounding_box_units() {
        // objectBoundingBox (default): width=0.5 → tile is 0.5*40 = 20px wide.
        let cmds = list(
            "<html><body><svg width='100' height='100'>\
             <defs><pattern id='p' width='0.5' height='0.5'>\
             <circle cx='5' cy='5' r='3' fill='red'/></pattern></defs>\
             <rect x='0' y='0' width='40' height='40' fill='url(#p)'/></svg></body></html>",
            "body{margin:0}",
        );
        let txs: Vec<f32> = svg_shapes(&cmds)
            .iter()
            .filter_map(|c| match c {
                PaintCmd::SvgShape { transform, .. } => Some(transform[4]),
                _ => None,
            })
            .collect();
        assert!(txs.contains(&20.0), "obb tile is 20px wide: {txs:?}");
        assert!(!txs.contains(&10.0), "not 10px: {txs:?}");
    }

    #[test]
    fn svg_pattern_walked_directly_paints_nothing() {
        // A <pattern> reached by the walk (not via a fill) is a template.
        let cmds = list(
            "<html><body><svg width='100' height='100'>\
             <pattern id='p' width='10' height='10'>\
             <circle cx='5' cy='5' r='3' fill='red'/></pattern></svg></body></html>",
            "body{margin:0}",
        );
        assert!(
            svg_shapes(&cmds).is_empty(),
            "pattern is a non-rendered template: {cmds:?}"
        );
        assert!(
            !cmds.iter().any(|c| matches!(c, PaintCmd::PushClip { .. })),
            "no clip for a directly-walked pattern: {cmds:?}"
        );
    }

    #[test]
    fn svg_normal_fill_unchanged_by_pattern_support() {
        // A plain solid fill emits exactly one shape, no clip (byte-identical path).
        let cmds = list(
            "<html><body><svg width='100' height='100'>\
             <rect x='0' y='0' width='10' height='10' fill='red'/></svg></body></html>",
            "body{margin:0}",
        );
        assert!(!cmds.iter().any(|c| matches!(c, PaintCmd::PushClip { .. })));
        let shapes = svg_shapes(&cmds);
        assert_eq!(shapes.len(), 1);
        assert!(matches!(shapes[0],
            PaintCmd::SvgShape { fill: Some(SvgPaint::Color(c)), .. } if *c == red()));
    }

    #[test]
    fn svg_pattern_transform_view_box_and_stroke() {
        // Tiles of 10x10 twice as large: 2x2 of them fill the path, the content
        // is 5 units wide in each, and the stroke is on top.
        let cmds = list(
            "<html><body><svg width='100' height='100'>\
             <defs><pattern id='p' width='10' height='10' patternUnits='userSpaceOnUse'\
              patternTransform='scale(2)' viewBox='0 0 5 5'>\
             <rect width='5' height='5' fill='red'/></pattern></defs>\
             <path d='M0 0 L40 0 L40 40 Z' fill='url(#p)' stroke='blue'/></svg></body></html>",
            "body{margin:0}",
        );
        let shapes = svg_shapes(&cmds);
        assert_eq!(shapes.len(), 5, "{cmds:?}");
        assert!(shapes[..4].iter().all(|c| matches!(c, PaintCmd::SvgShape { transform, .. } if transform[0] == 4.0)));
        assert!(matches!(shapes[4], PaintCmd::SvgShape { fill: None, stroke: Some(_), .. }));
    }

    // --- E38-M3: <clipPath> + clip-path ---

    #[test]
    fn svg_clip_path_brackets_shape_with_circle_geom() {
        // A rect with clip-path="url(#cp)" where #cp is a circle: the list is
        // PushSvgClip (carrying the circle geom) ... the rect shape ... PopClip.
        let cmds = list(
            "<html><body><svg width='100' height='100'>\
             <defs><clipPath id='cp'><circle cx='50' cy='50' r='30'/></clipPath></defs>\
             <rect x='0' y='0' width='100' height='100' fill='red' clip-path='url(#cp)'/>\
             </svg></body></html>",
            "body{margin:0}",
        );
        // exactly one PushSvgClip ... one PopClip.
        let pushes = cmds
            .iter()
            .filter(|c| matches!(c, PaintCmd::PushSvgClip { .. }))
            .count();
        let pops = cmds
            .iter()
            .filter(|c| matches!(c, PaintCmd::PopClip))
            .count();
        assert_eq!(pushes, 1, "one PushSvgClip: {cmds:?}");
        assert_eq!(pops, 1, "one PopClip: {cmds:?}");
        // Order: PushSvgClip, then the rect shape, then PopClip.
        let push_i = cmds
            .iter()
            .position(|c| matches!(c, PaintCmd::PushSvgClip { .. }))
            .unwrap();
        let shape_i = cmds
            .iter()
            .position(|c| matches!(c, PaintCmd::SvgShape { .. }))
            .unwrap();
        let pop_i = cmds
            .iter()
            .position(|c| matches!(c, PaintCmd::PopClip))
            .unwrap();
        assert!(push_i < shape_i && shape_i < pop_i, "bracketed: {cmds:?}");
        // The clip geom is the circle (r=30), in user space.
        let geoms = cmds.iter().find_map(|c| match c {
            PaintCmd::PushSvgClip { geoms } => Some(geoms),
            _ => None,
        });
        let geoms = geoms.unwrap();
        assert_eq!(geoms.len(), 1, "one clip child: {geoms:?}");
        assert!(matches!(
            &geoms[0].0,
            SvgGeom::Ellipse { cx, cy, rx, ry }
                if *cx == 50.0 && *cy == 50.0 && *rx == 30.0 && *ry == 30.0
        ));
    }

    #[test]
    fn svg_clip_path_directly_walked_paints_nothing() {
        // A <clipPath> reached by the walk (not via clip-path=) is a template.
        let cmds = list(
            "<html><body><svg width='100' height='100'>\
             <clipPath id='cp'><circle cx='50' cy='50' r='30'/></clipPath></svg></body></html>",
            "body{margin:0}",
        );
        assert!(
            svg_shapes(&cmds).is_empty(),
            "clipPath is a non-rendered template: {cmds:?}"
        );
        assert!(
            !cmds.iter().any(|c| matches!(c, PaintCmd::PushSvgClip { .. })),
            "no PushSvgClip for a directly-walked clipPath: {cmds:?}"
        );
    }

    #[test]
    fn svg_without_clip_path_unchanged() {
        // A shape without clip-path emits no PushSvgClip (byte-identical path).
        let cmds = list(
            "<html><body><svg width='100' height='100'>\
             <rect x='0' y='0' width='10' height='10' fill='red'/></svg></body></html>",
            "body{margin:0}",
        );
        assert!(
            !cmds.iter().any(|c| matches!(c, PaintCmd::PushSvgClip { .. })),
            "no PushSvgClip without clip-path: {cmds:?}"
        );
        assert_eq!(svg_shapes(&cmds).len(), 1);
    }

    #[test]
    fn svg_clip_path_missing_ref_paints_unclipped() {
        // clip-path referencing a missing id → graceful: no PushSvgClip, shape paints.
        let cmds = list(
            "<html><body><svg width='100' height='100'>\
             <rect x='0' y='0' width='10' height='10' fill='red' clip-path='url(#nope)'/>\
             </svg></body></html>",
            "body{margin:0}",
        );
        assert!(
            !cmds.iter().any(|c| matches!(c, PaintCmd::PushSvgClip { .. })),
            "missing clipPath → unclipped: {cmds:?}"
        );
        assert_eq!(svg_shapes(&cmds).len(), 1, "shape still paints: {cmds:?}");
    }

    #[test]
    fn svg_clip_path_on_group_clips_subtree() {
        // clip-path on a <g> brackets the whole subtree (both child shapes).
        let cmds = list(
            "<html><body><svg width='100' height='100'>\
             <defs><clipPath id='cp'><circle cx='50' cy='50' r='30'/></clipPath></defs>\
             <g clip-path='url(#cp)'>\
             <rect x='0' y='0' width='40' height='40' fill='red'/>\
             <rect x='40' y='40' width='40' height='40' fill='blue'/></g></svg></body></html>",
            "body{margin:0}",
        );
        let push_i = cmds
            .iter()
            .position(|c| matches!(c, PaintCmd::PushSvgClip { .. }))
            .unwrap();
        let pop_i = cmds
            .iter()
            .rposition(|c| matches!(c, PaintCmd::PopClip))
            .unwrap();
        // Both rect shapes sit between the push and pop.
        let shapes: Vec<usize> = cmds
            .iter()
            .enumerate()
            .filter(|(_, c)| matches!(c, PaintCmd::SvgShape { .. }))
            .map(|(i, _)| i)
            .collect();
        assert_eq!(shapes.len(), 2, "two shapes: {cmds:?}");
        assert!(
            shapes.iter().all(|&i| i > push_i && i < pop_i),
            "both shapes clipped: {cmds:?}"
        );
    }

    // --- E55-M3: <mask> + basic <filter> feGaussianBlur ---

    #[cfg(feature = "svg-filters")] // E104-M5
    #[test]
    fn svg_filter_blur_brackets_shape_with_blur_layer() {
        // A rect with filter="url(#b)" where #b is a feGaussianBlur(stdDeviation=3)
        // → a PushLayer carrying a single FilterFn::Blur(3) brackets the rect.
        let cmds = list(
            "<html><body><svg width='100' height='100'>\
             <defs><filter id='b'><feGaussianBlur stdDeviation='3'/></filter></defs>\
             <rect x='10' y='10' width='40' height='40' fill='red' filter='url(#b)'/>\
             </svg></body></html>",
            "body{margin:0}",
        );
        let push_i = cmds.iter().position(|c| {
            matches!(c, PaintCmd::PushLayer { filter, .. }
                if matches!(filter.as_slice(), [FilterFn::Blur(s)] if (*s - 3.0).abs() < 1e-4))
        });
        let push_i =
            push_i.unwrap_or_else(|| panic!("filter must emit a Blur PushLayer: {cmds:?}"));
        let shape_i = cmds
            .iter()
            .position(|c| matches!(c, PaintCmd::SvgShape { .. }))
            .expect("shape");
        let pop_i = cmds
            .iter()
            .rposition(|c| matches!(c, PaintCmd::PopLayer))
            .expect("PopLayer");
        assert!(
            push_i < shape_i && shape_i < pop_i,
            "rect bracketed by the blur layer: {cmds:?}"
        );
    }

    #[test]
    fn svg_mask_brackets_shape_with_mask_layer() {
        // A rect with mask="url(#m)" where #m is a white rect → a PushSvgMask
        // brackets the rect; the mask content cmds carry the white mask shape.
        let cmds = list(
            "<html><body><svg width='100' height='100'>\
             <defs><mask id='m'><rect x='0' y='0' width='100' height='100' fill='white'/></mask></defs>\
             <rect x='10' y='10' width='40' height='40' fill='red' mask='url(#m)'/>\
             </svg></body></html>",
            "body{margin:0}",
        );
        let push_i = cmds
            .iter()
            .position(|c| matches!(c, PaintCmd::PushSvgMask { .. }))
            .unwrap_or_else(|| panic!("mask must emit a PushSvgMask: {cmds:?}"));
        // The element shape sits between the mask push and the matching PopLayer.
        let shape_i = cmds
            .iter()
            .enumerate()
            .find(|(i, c)| *i > push_i && matches!(c, PaintCmd::SvgShape { .. }))
            .map(|(i, _)| i)
            .expect("masked shape");
        let pop_i = cmds
            .iter()
            .rposition(|c| matches!(c, PaintCmd::PopLayer))
            .expect("PopLayer");
        assert!(shape_i < pop_i, "rect bracketed by the mask layer: {cmds:?}");
        // The mask content commands carry the white mask rect (luminance source).
        let mask_cmds = cmds.iter().find_map(|c| match c {
            PaintCmd::PushSvgMask { mask_cmds } => Some(mask_cmds),
            _ => None,
        });
        let mask_cmds = mask_cmds.unwrap();
        assert!(
            mask_cmds
                .iter()
                .any(|c| matches!(c, PaintCmd::SvgShape { fill: Some(SvgPaint::Color(col)), .. }
                    if col.r == 255 && col.g == 255 && col.b == 255)),
            "white mask shape in mask content: {mask_cmds:?}"
        );
    }

    #[test]
    fn svg_mask_and_filter_directly_walked_paint_nothing() {
        // A <mask>/<filter> reached by the walk (not via mask=/filter=) is a
        // template and paints nothing — no shapes, no mask/filter layer.
        let cmds = list(
            "<html><body><svg width='100' height='100'>\
             <mask id='m'><rect x='0' y='0' width='10' height='10' fill='white'/></mask>\
             <filter id='b'><feGaussianBlur stdDeviation='3'/></filter></svg></body></html>",
            "body{margin:0}",
        );
        assert!(
            svg_shapes(&cmds).is_empty(),
            "mask/filter are non-rendered templates: {cmds:?}"
        );
        assert!(
            !cmds.iter().any(|c| matches!(c, PaintCmd::PushSvgMask { .. })),
            "no mask layer for a directly-walked <mask>: {cmds:?}"
        );
        assert!(
            !cmds.iter().any(|c| matches!(c, PaintCmd::PushLayer { .. })),
            "no filter layer for a directly-walked <filter>: {cmds:?}"
        );
    }

    #[test]
    fn svg_without_mask_or_filter_unchanged() {
        // A shape without mask/filter emits no extra layer (byte-identical path).
        let cmds = list(
            "<html><body><svg width='100' height='100'>\
             <rect x='0' y='0' width='10' height='10' fill='red'/></svg></body></html>",
            "body{margin:0}",
        );
        assert!(
            !cmds
                .iter()
                .any(|c| matches!(c, PaintCmd::PushSvgMask { .. } | PaintCmd::PushLayer { .. })),
            "no mask/filter layer without mask=/filter=: {cmds:?}"
        );
        assert_eq!(svg_shapes(&cmds).len(), 1);
    }

    #[test]
    fn svg_filter_missing_or_no_blur_paints_unbracketed() {
        // filter referencing a missing id, or a <filter> with no feGaussianBlur →
        // graceful: no blur layer, the shape paints.
        let cmds = list(
            "<html><body><svg width='100' height='100'>\
             <defs><filter id='empty'></filter></defs>\
             <rect x='0' y='0' width='10' height='10' fill='red' filter='url(#nope)'/>\
             <rect x='0' y='0' width='10' height='10' fill='blue' filter='url(#empty)'/>\
             </svg></body></html>",
            "body{margin:0}",
        );
        assert!(
            !cmds.iter().any(|c| matches!(c, PaintCmd::PushLayer { .. })),
            "no blur layer for missing/blurless filter: {cmds:?}"
        );
        assert_eq!(svg_shapes(&cmds).len(), 2, "both shapes paint: {cmds:?}");
    }

    #[test]
    fn svg_nested_g_transform_composes() {
        let cmds = list(
            "<html><body><svg width='200' height='200'>\
             <g transform='translate(50,0)'><g transform='translate(0,30)'>\
             <rect x='0' y='0' width='10' height='10' fill='red'/></g></g></svg></body></html>",
            "body{margin:0}",
        );
        match svg_shapes(&cmds)[0] {
            PaintCmd::SvgShape { transform, .. } => {
                assert!(
                    approx6(*transform, [1.0, 0.0, 0.0, 1.0, 50.0, 30.0], 1e-4),
                    "{transform:?}"
                );
            }
            _ => unreachable!(),
        }
    }

    #[test]
    fn svg_g_fill_inherited_by_child() {
        let cmds = list(
            "<html><body><svg width='100' height='100'>\
             <g fill='red'><rect x='0' y='0' width='10' height='10'/></g></svg></body></html>",
            "body{margin:0}",
        );
        let shapes = svg_shapes(&cmds);
        assert_eq!(shapes.len(), 1);
        match shapes[0] {
            PaintCmd::SvgShape { fill, .. } => assert_eq!(paint_color(fill), Some(red())),
            _ => unreachable!(),
        }
    }

    #[test]
    fn svg_child_overrides_g_fill() {
        let cmds = list(
            "<html><body><svg width='100' height='100'>\
             <g fill='red'><rect x='0' y='0' width='10' height='10' fill='blue'/></g></svg></body></html>",
            "body{margin:0}",
        );
        match svg_shapes(&cmds)[0] {
            PaintCmd::SvgShape { fill, .. } => assert_eq!(paint_color(fill), Some(blue())),
            _ => unreachable!(),
        }
    }

    #[test]
    fn svg_empty_g_is_transparent_passthrough() {
        // <g> with no transform/fill → child paints as if a direct svg child.
        let cmds = list(
            "<html><body><svg width='100' height='100'>\
             <g><rect x='5' y='5' width='10' height='10' fill='red'/></g></svg></body></html>",
            "body{margin:0}",
        );
        match svg_shapes(&cmds)[0] {
            PaintCmd::SvgShape {
                transform, fill, ..
            } => {
                assert!(approx6(*transform, [1.0, 0.0, 0.0, 1.0, 0.0, 0.0], 1e-4));
                assert_eq!(paint_color(fill), Some(red()));
            }
            _ => unreachable!(),
        }
    }

    #[test]
    fn svg_linear_gradient_registry_and_fill() {
        let cmds = list(
            "<html><body><svg width='100' height='100'>\
             <defs><linearGradient id='g'>\
             <stop offset='0' stop-color='red'/><stop offset='1' stop-color='blue'/>\
             </linearGradient></defs>\
             <rect x='10' y='10' width='80' height='80' fill='url(#g)'/></svg></body></html>",
            "body{margin:0}",
        );
        let shapes = svg_shapes(&cmds);
        assert_eq!(shapes.len(), 1);
        match shapes[0] {
            PaintCmd::SvgShape {
                fill: Some(SvgPaint::Gradient(g)),
                bbox,
                ..
            } => {
                assert_eq!(g.stops.len(), 2);
                assert_eq!(g.stops[0].color, red());
                assert_eq!(g.stops[0].pos, Some(starfish_style::GradientStopPos::Frac(0.0)));
                assert_eq!(g.stops[1].color, blue());
                assert_eq!(g.stops[1].pos, Some(starfish_style::GradientStopPos::Frac(1.0)));
                assert!(matches!(g.kind, GradKind::Linear { .. }));
                assert_eq!(g.units, GradUnits::ObjectBoundingBox);
                // bbox = the rect's user rect.
                assert_eq!(bbox.x, 10.0);
                assert_eq!(bbox.width, 80.0);
            }
            _ => panic!("expected a gradient fill: {cmds:?}"),
        }
    }

    #[test]
    fn svg_gradient_user_space_on_use() {
        let cmds = list(
            "<html><body><svg width='100' height='100'>\
             <defs><linearGradient id='g' gradientUnits='userSpaceOnUse' x1='0' y1='0' x2='100' y2='0'>\
             <stop offset='0' stop-color='red'/><stop offset='1' stop-color='blue'/>\
             </linearGradient></defs>\
             <rect x='10' y='10' width='80' height='80' fill='url(#g)'/></svg></body></html>",
            "body{margin:0}",
        );
        match svg_shapes(&cmds)[0] {
            PaintCmd::SvgShape {
                fill: Some(SvgPaint::Gradient(g)),
                ..
            } => {
                assert_eq!(g.units, GradUnits::UserSpaceOnUse);
                assert!(
                    matches!(
                        g.kind,
                        GradKind::Linear {
                            x1: 0.0,
                            x2: 100.0,
                            ..
                        }
                    ),
                    "{:?}",
                    g.kind
                );
            }
            _ => panic!("expected a userSpaceOnUse gradient"),
        }
    }

    #[test]
    fn svg_radial_gradient_parsed() {
        let cmds = list(
            "<html><body><svg width='100' height='100'>\
             <defs><radialGradient id='r' cx='0.5' cy='0.5' r='0.5'>\
             <stop offset='0' stop-color='red'/><stop offset='1' stop-color='blue'/>\
             </radialGradient></defs>\
             <rect x='0' y='0' width='100' height='100' fill='url(#r)'/></svg></body></html>",
            "body{margin:0}",
        );
        match svg_shapes(&cmds)[0] {
            PaintCmd::SvgShape {
                fill: Some(SvgPaint::Gradient(g)),
                ..
            } => {
                assert!(
                    matches!(
                        g.kind,
                        GradKind::Radial {
                            cx: 0.5,
                            cy: 0.5,
                            r: 0.5
                        }
                    ),
                    "{:?}",
                    g.kind
                );
            }
            _ => panic!("expected a radial gradient"),
        }
    }

    #[test]
    fn svg_gradient_url_missing_emits_no_shape() {
        let cmds = list(
            "<html><body><svg width='100' height='100'>\
             <rect x='0' y='0' width='10' height='10' fill='url(#nope)'/></svg></body></html>",
            "body{margin:0}",
        );
        // no fill (missing ref → None), no stroke → no command at all.
        assert!(
            svg_shapes(&cmds).is_empty(),
            "url(#missing) → no paint: {cmds:?}"
        );
    }

    #[test]
    fn svg_gradient_transform_composes_with_g() {
        // a gradient rect inside a transformed <g> keeps the gradient (the
        // effective transform carries it to canvas).
        let cmds = list(
            "<html><body><svg width='200' height='200'>\
             <defs><linearGradient id='g'>\
             <stop offset='0' stop-color='red'/><stop offset='1' stop-color='blue'/>\
             </linearGradient></defs>\
             <g transform='rotate(30)'>\
             <rect x='0' y='0' width='50' height='50' fill='url(#g)'/></g></svg></body></html>",
            "body{margin:0}",
        );
        match svg_shapes(&cmds)[0] {
            PaintCmd::SvgShape {
                fill: Some(SvgPaint::Gradient(_)),
                transform,
                ..
            } => {
                // rotate(30) → non-identity off-diagonal.
                assert!(transform[1].abs() > 0.1, "rotated transform: {transform:?}");
            }
            _ => panic!("expected a gradient under a rotated g"),
        }
    }

    /// Collect the GlyphRun commands of a display list.
    fn glyph_runs(cmds: &[PaintCmd]) -> Vec<&PaintCmd> {
        cmds.iter()
            .filter(|c| matches!(c, PaintCmd::GlyphRun { .. }))
            .collect()
    }

    #[test]
    fn svg_text_emits_glyphrun_at_baseline() {
        let cmds = list(
            "<html><body><svg width='200' height='100'>\
             <text x='10' y='30' fill='red' font-size='20'>Hi</text></svg></body></html>",
            "body{margin:0}",
        );
        // bracketed by PushTransform / PopTransform.
        let push = cmds
            .iter()
            .position(|c| matches!(c, PaintCmd::PushTransform { .. }));
        let pop = cmds
            .iter()
            .rposition(|c| matches!(c, PaintCmd::PopTransform));
        let gr = cmds
            .iter()
            .position(|c| matches!(c, PaintCmd::GlyphRun { .. }));
        assert!(push.is_some() && pop.is_some() && gr.is_some(), "{cmds:?}");
        assert!(push.unwrap() < gr.unwrap() && gr.unwrap() < pop.unwrap());
        match glyph_runs(&cmds)[0] {
            PaintCmd::GlyphRun {
                origin,
                text,
                font_size,
                color,
                ascent,
                ..
            } => {
                assert_eq!(text, "Hi");
                assert_eq!(*color, red());
                assert_eq!(*font_size, 20.0);
                // origin.x = x, origin.y = y - ascent (baseline lands at y=30).
                assert!((origin.0 - 10.0).abs() < 1e-3, "x={}", origin.0);
                assert!(
                    (origin.1 - (30.0 - *ascent)).abs() < 1e-3,
                    "y={} ascent={}",
                    origin.1,
                    ascent
                );
            }
            _ => unreachable!(),
        }
    }

    // E73-M1: a `<textPath>` along a horizontal line emits one GlyphRun per char,
    // each centered (origin.x = -adv/2) and placed by a per-glyph PushTransform
    // whose tx ascends along the line (y≈50, tangent≈0 → no rotation/skew).
    #[test]
    fn svg_textpath_lays_glyphs_along_line() {
        let cmds = list(
            "<html><body><svg width='220' height='100'>\
             <path id='p' d='M0,50 L200,50'/>\
             <text font-size='20'><textPath href='#p'>ABC</textPath></text>\
             </svg></body></html>",
            "body{margin:0}",
        );
        let runs = glyph_runs(&cmds);
        assert_eq!(runs.len(), 3, "one GlyphRun per char: {cmds:?}");
        for r in &runs {
            match r {
                PaintCmd::GlyphRun { text, .. } => assert_eq!(text.chars().count(), 1),
                _ => unreachable!(),
            }
        }
        // Each GlyphRun is immediately preceded by its placement PushTransform.
        let mut txs = Vec::new();
        for (i, c) in cmds.iter().enumerate() {
            if matches!(c, PaintCmd::GlyphRun { .. }) {
                if let PaintCmd::PushTransform { matrix } = &cmds[i - 1] {
                    // a horizontal tangent → identity rotation: no skew, sy=1.
                    assert!((matrix[1]).abs() < 1e-3 && (matrix[2]).abs() < 1e-3, "{matrix:?}");
                    assert!((matrix[3] - 1.0).abs() < 1e-3, "{matrix:?}");
                    // ty = path-y(50) - ascent (baseline placed on the line at y=50).
                    assert!(matrix[5] < 50.0, "ty below path-y by ascent: {matrix:?}");
                    txs.push(matrix[4]);
                } else {
                    panic!("GlyphRun not preceded by its PushTransform: {cmds:?}");
                }
            }
        }
        assert!(txs[0] < txs[1] && txs[1] < txs[2], "ascending tx: {txs:?}");
    }

    // E73-M1: a `<textPath>` whose href resolves to nothing renders no glyphs.
    #[test]
    fn svg_textpath_missing_href_emits_nothing() {
        let cmds = list(
            "<html><body><svg width='220' height='100'>\
             <text font-size='20'><textPath href='#nope'>ABC</textPath></text>\
             </svg></body></html>",
            "body{margin:0}",
        );
        assert!(glyph_runs(&cmds).is_empty(), "no glyphs for missing path: {cmds:?}");
    }

    // E73-M1 regression: a plain `<text>` (no textPath child) is unchanged.
    #[test]
    fn svg_textpath_plain_text_unaffected() {
        let cmds = list(
            "<html><body><svg width='200' height='100'>\
             <text x='10' y='30' font-size='20'>Hi</text></svg></body></html>",
            "body{margin:0}",
        );
        let runs = glyph_runs(&cmds);
        assert_eq!(runs.len(), 1, "single run: {cmds:?}");
        match runs[0] {
            PaintCmd::GlyphRun { text, .. } => assert_eq!(text, "Hi"),
            _ => unreachable!(),
        }
    }

    // E73-M2: collect each per-glyph placement PushTransform's tx (matrix[4]),
    // in document order, for a textPath emission.
    fn textpath_txs(cmds: &[PaintCmd]) -> Vec<f32> {
        let mut txs = Vec::new();
        for (i, c) in cmds.iter().enumerate() {
            if matches!(c, PaintCmd::GlyphRun { .. }) {
                if let PaintCmd::PushTransform { matrix } = &cmds[i - 1] {
                    txs.push(matrix[4]);
                }
            }
        }
        txs
    }

    // E73-M2: `startOffset="50%"` + `text-anchor="middle"` on a horizontal path
    // M0,50 L200,50 centers the run at the midpoint (x≈100): the MIDDLE glyph's
    // tx ≈ 100, while text-anchor:start has the text START at 100.
    #[test]
    fn svg_textpath_startoffset_anchor_middle_centers() {
        let middle = list(
            "<html><body><svg width='220' height='100'>\
             <path id='p' d='M0,50 L200,50'/>\
             <text font-size='20'><textPath href='#p' startOffset='50%' text-anchor='middle'>ABC</textPath></text>\
             </svg></body></html>",
            "body{margin:0}",
        );
        let start = list(
            "<html><body><svg width='220' height='100'>\
             <path id='p' d='M0,50 L200,50'/>\
             <text font-size='20'><textPath href='#p' startOffset='50%'>ABC</textPath></text>\
             </svg></body></html>",
            "body{margin:0}",
        );
        let mtx = textpath_txs(&middle);
        let stx = textpath_txs(&start);
        assert_eq!(mtx.len(), 3, "three glyphs: {middle:?}");
        assert_eq!(stx.len(), 3, "three glyphs: {start:?}");
        // middle: the middle glyph ('B') sits at the centering point ≈ 100.
        assert!((mtx[1] - 100.0).abs() < 15.0, "middle glyph centered ≈100: {mtx:?}");
        // start: the run STARTS at 100, so the first glyph's center is ≥ 100.
        assert!(stx[0] >= 100.0, "start anchor begins at offset: {stx:?}");
        // middle centers ⇒ first glyph is left of the start-anchor's first glyph.
        assert!(mtx[0] < stx[0], "middle shifts left of start: {mtx:?} vs {stx:?}");
    }

    // E73-M2: `startOffset="20"` (px) shifts the first glyph's center to ≈20+adv/2,
    // i.e. ~20 to the right of the offset-0 first glyph (center ≈ adv/2).
    #[test]
    fn svg_textpath_startoffset_px_shifts_run() {
        let off0 = list(
            "<html><body><svg width='220' height='100'>\
             <path id='p' d='M0,50 L200,50'/>\
             <text font-size='20'><textPath href='#p'>ABC</textPath></text>\
             </svg></body></html>",
            "body{margin:0}",
        );
        let off20 = list(
            "<html><body><svg width='220' height='100'>\
             <path id='p' d='M0,50 L200,50'/>\
             <text font-size='20'><textPath href='#p' startOffset='20'>ABC</textPath></text>\
             </svg></body></html>",
            "body{margin:0}",
        );
        let a = textpath_txs(&off0);
        let b = textpath_txs(&off20);
        assert_eq!(a.len(), 3);
        assert_eq!(b.len(), 3);
        // the whole run shifts right by exactly 20px.
        assert!((b[0] - a[0] - 20.0).abs() < 1e-2, "offset 20px: {a:?} vs {b:?}");
    }

    // E73-M2 regression: no startOffset + no text-anchor (defaults) is byte-identical
    // to M1 — same glyph placement transforms as the offset-free case.
    #[test]
    fn svg_textpath_defaults_match_m1() {
        let m1 = list(
            "<html><body><svg width='220' height='100'>\
             <path id='p' d='M0,50 L200,50'/>\
             <text font-size='20'><textPath href='#p'>ABC</textPath></text>\
             </svg></body></html>",
            "body{margin:0}",
        );
        let txs = textpath_txs(&m1);
        assert_eq!(txs.len(), 3, "three glyphs: {m1:?}");
        // M1 lays the first glyph's center at adv/2 (>0), ascending thereafter.
        assert!(txs[0] > 0.0 && txs[0] < 20.0, "first glyph near start: {txs:?}");
        assert!(txs[0] < txs[1] && txs[1] < txs[2], "ascending: {txs:?}");
    }

    // E73-M3: `letter-spacing="6"` spreads the glyphs — the gap between consecutive
    // glyph centers grows by exactly 6px (advance + letter-spacing) vs the unspaced run.
    #[test]
    fn svg_textpath_letter_spacing_spreads_glyphs() {
        let none = list(
            "<html><body><svg width='320' height='100'>\
             <path id='p' d='M0,50 L300,50'/>\
             <text font-size='20'><textPath href='#p'>ABC</textPath></text>\
             </svg></body></html>",
            "body{margin:0}",
        );
        let spaced = list(
            "<html><body><svg width='320' height='100'>\
             <path id='p' d='M0,50 L300,50'/>\
             <text font-size='20'><textPath href='#p' letter-spacing='6'>ABC</textPath></text>\
             </svg></body></html>",
            "body{margin:0}",
        );
        let a = textpath_txs(&none);
        let b = textpath_txs(&spaced);
        assert_eq!(a.len(), 3, "three glyphs: {none:?}");
        assert_eq!(b.len(), 3, "three glyphs: {spaced:?}");
        // The gap between consecutive glyph centers is (advance) for `a` and
        // (advance + 6) for `b`, so the spaced gap is ~6px larger.
        let gap_a = a[1] - a[0];
        let gap_b = b[1] - b[0];
        assert!((gap_b - gap_a - 6.0).abs() < 1e-2, "gap grows by 6px: {a:?} vs {b:?}");
        let gap_a2 = a[2] - a[1];
        let gap_b2 = b[2] - b[1];
        assert!((gap_b2 - gap_a2 - 6.0).abs() < 1e-2, "second gap grows by 6px: {a:?} vs {b:?}");
    }

    // E73-M3 robustness: text longer than the path is TRUNCATED, not wrapped/piled —
    // a 40px path with 10 glyphs at font-size 20 emits fewer than 10 glyphs.
    #[test]
    fn svg_textpath_overflow_truncates() {
        let cmds = list(
            "<html><body><svg width='220' height='100'>\
             <path id='p' d='M0,50 L40,50'/>\
             <text font-size='20'><textPath href='#p'>ABCDEFGHIJ</textPath></text>\
             </svg></body></html>",
            "body{margin:0}",
        );
        let runs = glyph_runs(&cmds);
        assert!(!runs.is_empty(), "some glyphs fit on the short path: {cmds:?}");
        assert!(runs.len() < 10, "overflow truncated below text length: {} runs", runs.len());
    }

    // E73-M3 robustness: a `<tspan>` inside a `<textPath>` contributes its text —
    // `A<tspan>B</tspan>C` lays 3 glyphs A,B,C in document order.
    #[test]
    fn svg_textpath_tspan_text_contributes() {
        let cmds = list(
            "<html><body><svg width='220' height='100'>\
             <path id='p' d='M0,50 L200,50'/>\
             <text font-size='20'><textPath href='#p'>A<tspan>B</tspan>C</textPath></text>\
             </svg></body></html>",
            "body{margin:0}",
        );
        let runs = glyph_runs(&cmds);
        assert_eq!(runs.len(), 3, "three glyphs A,B,C: {cmds:?}");
        let chars: Vec<char> = runs
            .iter()
            .map(|r| match r {
                PaintCmd::GlyphRun { text, .. } => text.chars().next().unwrap(),
                _ => unreachable!(),
            })
            .collect();
        assert_eq!(chars, vec!['A', 'B', 'C'], "in order: {cmds:?}");
    }

    // E73-M3 regression: `letter-spacing` absent ⇒ byte-identical to M2 — same
    // per-glyph placement transforms as the offset/spacing-free case.
    #[test]
    fn svg_textpath_no_letter_spacing_matches_m2() {
        let cmds = list(
            "<html><body><svg width='220' height='100'>\
             <path id='p' d='M0,50 L200,50'/>\
             <text font-size='20'><textPath href='#p'>ABC</textPath></text>\
             </svg></body></html>",
            "body{margin:0}",
        );
        let txs = textpath_txs(&cmds);
        assert_eq!(txs.len(), 3, "three glyphs: {cmds:?}");
        assert!(txs[0] > 0.0 && txs[0] < 20.0, "first glyph near start: {txs:?}");
        assert!(txs[0] < txs[1] && txs[1] < txs[2], "ascending: {txs:?}");
    }

    #[test]
    fn svg_text_anchor_middle_shifts_left() {
        let start = list(
            "<html><body><svg width='200' height='100'>\
             <text x='100' y='30' font-size='20'>Hello</text></svg></body></html>",
            "body{margin:0}",
        );
        let middle = list(
            "<html><body><svg width='200' height='100'>\
             <text x='100' y='30' font-size='20' text-anchor='middle'>Hello</text></svg></body></html>",
            "body{margin:0}",
        );
        let sx = match glyph_runs(&start)[0] {
            PaintCmd::GlyphRun { origin, .. } => origin.0,
            _ => unreachable!(),
        };
        let mx = match glyph_runs(&middle)[0] {
            PaintCmd::GlyphRun { origin, .. } => origin.0,
            _ => unreachable!(),
        };
        // middle anchor shifts the run start left by half the measured width.
        assert!(mx < sx - 1.0, "middle {mx} should be left of start {sx}");
    }

    #[test]
    fn svg_tspan_inline_continuation() {
        let cmds = list(
            "<html><body><svg width='200' height='100'>\
             <text x='10' y='20' font-size='20'>A<tspan>B</tspan></text></svg></body></html>",
            "body{margin:0}",
        );
        let runs = glyph_runs(&cmds);
        assert_eq!(runs.len(), 2, "two segments A and B: {cmds:?}");
        let (ax, atext) = match runs[0] {
            PaintCmd::GlyphRun { origin, text, .. } => (origin.0, text.clone()),
            _ => unreachable!(),
        };
        let (bx, btext) = match runs[1] {
            PaintCmd::GlyphRun { origin, text, .. } => (origin.0, text.clone()),
            _ => unreachable!(),
        };
        assert_eq!(atext, "A");
        assert_eq!(btext, "B");
        // B continues the pen from after A (so its x is strictly greater).
        assert!(bx > ax, "B at {bx} should follow A at {ax}");
        assert!((ax - 10.0).abs() < 1e-3, "A starts at x=10, got {ax}");
    }

    #[test]
    fn svg_tspan_absolute_x_repositions() {
        let cmds = list(
            "<html><body><svg width='200' height='100'>\
             <text x='10' y='20' font-size='20'>A<tspan x='50'>B</tspan></text></svg></body></html>",
            "body{margin:0}",
        );
        let runs = glyph_runs(&cmds);
        let bx = match runs[1] {
            PaintCmd::GlyphRun { origin, .. } => origin.0,
            _ => unreachable!(),
        };
        assert!((bx - 50.0).abs() < 1e-3, "tspan x=50 repositions, got {bx}");
    }

    #[test]
    fn svg_text_gradient_falls_back_to_first_stop() {
        let cmds = list(
            "<html><body><svg width='200' height='100'>\
             <defs><linearGradient id='g'>\
             <stop offset='0' stop-color='red'/><stop offset='1' stop-color='blue'/>\
             </linearGradient></defs>\
             <text x='10' y='30' font-size='20' fill='url(#g)'>Hi</text></svg></body></html>",
            "body{margin:0}",
        );
        match glyph_runs(&cmds)[0] {
            PaintCmd::GlyphRun { color, .. } => {
                assert_eq!(*color, red(), "gradient text → first stop")
            }
            _ => unreachable!(),
        }
    }

    // --- E13-M4: border-style dashed/dotted/double + overflow clip ---

    #[test]
    fn borders_that_are_not_solid_are_one_command() {
        // E108-M9
        for (css, want) in [("dashed", BorderStyle::Dashed), ("double", BorderStyle::Double), ("ridge", BorderStyle::Ridge)] {
            let cmds = list(
                "<html><body><div id='d'>x</div></body></html>",
                &format!("body{{margin:0}} #d{{width:100px;height:50px;border:4px {css} #0000ff}}"),
            );
            let PaintCmd::Border { sides, rect, .. } = &cmds[0] else { panic!("{cmds:?}") };
            assert_eq!((rect.width, rect.height), (108.0, 58.0));
            assert_eq!(sides[1], Side { width: 4.0, color: blue(), style: want });
            assert!(fill_rects(&cmds).is_empty(), "{cmds:?}");
        }
    }

    // --- E87-M2: per-side borders ---

    #[test]
    fn border_top_alone_draws_only_the_top_edge() {
        let cmds = list(
            "<html><body><div id='d'></div></body></html>",
            "body{margin:0} #d{border-top:4px solid #ff0000;height:20px}",
        );
        let fills = fill_rects(&cmds);
        assert_eq!(fills.len(), 1, "{cmds:?}");
        let (r, c) = fills[0];
        assert_eq!((r.x, r.y, r.width, r.height), (0.0, 0.0, 800.0, 4.0));
        assert_eq!(c, red());
    }

    #[test]
    fn four_side_colors_meet_in_the_corners() {
        let cmds = list(
            "<html><body><div id='d'></div></body></html>",
            "body{margin:0} #d{width:100px;height:50px;border:2px solid;\
             border-color:#ff0000 #00ff00 #0000ff #000000}",
        );
        let [PaintCmd::Border { sides, .. }] = &cmds[..] else { panic!("{cmds:?}") };
        assert_eq!(sides.map(|s| (s.color.r, s.color.g, s.color.b)), [(255, 0, 0), (0, 255, 0), (0, 0, 255), (0, 0, 0)]);
        // Top and bottom only: none.
        let css = "body{margin:0} #d{height:20px;border:solid #ff0000;border-width:2px 0;border-bottom-color:#0000ff}";
        let cmds = list("<html><body><div id='d'></div></body></html>", css);
        assert_eq!(fill_rects(&cmds).len(), 2, "{cmds:?}");
    }

    #[test]
    fn side_styles_mix() {
        let cmds = list(
            "<html><body><div id='d'></div></body></html>",
            "body{margin:0} #d{height:20px;border-top:2px dashed #ff0000;\
             border-bottom:2px solid #0000ff}",
        );
        let [PaintCmd::Border { sides, .. }] = &cmds[..] else { panic!("{cmds:?}") };
        assert_eq!((sides[0].style, sides[2].style), (BorderStyle::Dashed, BorderStyle::Solid));
        assert_eq!((sides[1].width, sides[3].width), (0.0, 0.0));
    }

    #[test]
    fn solid_border_still_emits_fillrect_no_strokeline() {
        // Regression guard: solid borders keep the FillRect path, no StrokeLine.
        let cmds = list(
            "<html><body><div id='d'>x</div></body></html>",
            "body{margin:0} #d{width:100px;height:50px;border:4px solid #0000ff}",
        );
        assert!(
            cmds.iter().any(|c| matches!(
                c,
                PaintCmd::FillRect { color, .. } if color.b == 255 && color.r == 0
            )),
            "solid border must still emit FillRect: {cmds:?}"
        );
        assert!(
            !cmds
                .iter()
                .any(|c| matches!(c, PaintCmd::StrokeLine { .. })),
            "solid border must not emit StrokeLine: {cmds:?}"
        );
    }

    #[test]
    fn overflow_hidden_emits_pushclip_bracketing_children() {
        let cmds = list(
            "<html><body><div id='d'><p>hi</p></div></body></html>",
            "body{margin:0} #d{width:100px;height:50px;overflow:hidden}",
        );
        let push = cmds
            .iter()
            .position(|c| matches!(c, PaintCmd::PushClip { .. }));
        let pop = cmds.iter().position(|c| matches!(c, PaintCmd::PopClip));
        let glyph = cmds
            .iter()
            .position(|c| matches!(c, PaintCmd::GlyphRun { .. }));
        let (push, pop, glyph) = (
            push.expect("PushClip"),
            pop.expect("PopClip"),
            glyph.expect("glyph"),
        );
        assert!(
            push < glyph && glyph < pop,
            "child glyph inside clip bracket"
        );
        // The clip rect is the padding box (= border box here, no border/padding).
        if let PaintCmd::PushClip { rect, .. } = &cmds[push] {
            assert_eq!((rect.width, rect.height), (100.0, 50.0));
        }
    }

    #[test]
    fn overflow_visible_emits_no_pushclip() {
        let cmds = list(
            "<html><body><div id='d'><p>hi</p></div></body></html>",
            "body{margin:0} #d{width:100px;height:50px;overflow:visible}",
        );
        assert!(
            !cmds.iter().any(|c| matches!(c, PaintCmd::PushClip { .. })),
            "overflow:visible must not clip: {cmds:?}"
        );
    }

    // --- E14-M1: native text form controls ---

    /// Find a GlyphRun with exactly `t` and return its color.
    fn glyph_color(cmds: &[PaintCmd], t: &str) -> Option<Rgba> {
        cmds.iter().find_map(|c| match c {
            PaintCmd::GlyphRun { text, color, .. } if text == t => Some(*color),
            _ => None,
        })
    }

    #[test]
    fn input_value_glyph_with_border_and_clip() {
        let cmds = list(
            "<html><body><input value='hi'></body></html>",
            "body{margin:0}",
        );
        // The displayed value.
        assert!(
            glyph_color(&cmds, "hi").is_some(),
            "expected 'hi' glyph: {cmds:?}"
        );
        // A border FillRect in the UA border color #767676.
        assert!(
            cmds.iter().any(|c| matches!(
                c,
                PaintCmd::FillRect { color, .. }
                    if color.r == 0x76 && color.g == 0x76 && color.b == 0x76
            )),
            "expected a #767676 border fill: {cmds:?}"
        );
        // A PushClip/PopClip pair brackets the text.
        assert!(cmds.iter().any(|c| matches!(c, PaintCmd::PushClip { .. })));
        assert!(cmds.iter().any(|c| matches!(c, PaintCmd::PopClip)));
    }

    #[test]
    fn input_placeholder_is_grey() {
        let cmds = list(
            "<html><body><input placeholder='name'></body></html>",
            "body{margin:0}",
        );
        let grey = Rgba {
            r: 0x75,
            g: 0x75,
            b: 0x75,
            a: 255,
        };
        assert_eq!(
            glyph_color(&cmds, "name"),
            Some(grey),
            "placeholder grey: {cmds:?}"
        );
    }

    #[test]
    fn placeholder_pseudo_colors_text() {
        // E35-M2: `input::placeholder{color:#06c}` paints the placeholder run blue.
        let cmds = list(
            "<html><body><input placeholder='name'></body></html>",
            "body{margin:0} input::placeholder { color: #06c }",
        );
        assert_eq!(
            glyph_color(&cmds, "name"),
            Some(Rgba {
                r: 0,
                g: 0x66,
                b: 0xcc,
                a: 255
            }),
            "placeholder pseudo blue: {cmds:?}"
        );
    }

    #[test]
    fn password_masks_value() {
        let cmds = list(
            "<html><body><input type='password' value='abc'></body></html>",
            "body{margin:0}",
        );
        assert!(
            glyph_color(&cmds, "\u{2022}\u{2022}\u{2022}").is_some(),
            "expected masked bullets: {cmds:?}"
        );
    }

    #[test]
    fn textarea_shows_text_content() {
        let cmds = list(
            "<html><body><textarea>hello</textarea></body></html>",
            "body{margin:0}",
        );
        assert!(
            glyph_color(&cmds, "hello").is_some(),
            "expected 'hello' glyph: {cmds:?}"
        );
    }

    // --- E84-M4: multi-line textarea ---

    /// A glyph run's `(origin, text, font_size)`.
    type Run = ((f32, f32), String, f32);

    /// The control's clip rect and every glyph run painted inside that clip.
    fn clipped_runs(cmds: &[PaintCmd]) -> (Rect, Vec<Run>) {
        let at = cmds
            .iter()
            .position(|c| matches!(c, PaintCmd::PushClip { .. }))
            .expect("a clip");
        let PaintCmd::PushClip { rect, .. } = &cmds[at] else {
            unreachable!()
        };
        let runs = cmds[at + 1..]
            .iter()
            .take_while(|c| !matches!(c, PaintCmd::PopClip))
            .filter_map(|c| match c {
                PaintCmd::GlyphRun {
                    origin,
                    text,
                    font_size,
                    ..
                } => Some((*origin, text.clone(), *font_size)),
                _ => None,
            })
            .collect();
        (*rect, runs)
    }

    fn glyph_run_count(cmds: &[PaintCmd]) -> usize {
        cmds.iter()
            .filter(|c| matches!(c, PaintCmd::GlyphRun { .. }))
            .count()
    }

    #[test]
    fn textarea_newline_paints_two_lines() {
        let cmds = list(
            "<html><body><textarea>a\nb</textarea></body></html>",
            "body{margin:0}",
        );
        let (clip, runs) = clipped_runs(&cmds);
        assert_eq!(runs.len(), 2, "{cmds:?}");
        assert_eq!(glyph_run_count(&cmds), 2, "all runs are clipped: {cmds:?}");
        let ((x0, y0), ref t0, size) = runs[0];
        let ((x1, y1), ref t1, _) = runs[1];
        assert_eq!((t0.as_str(), t1.as_str()), ("a", "b"));
        // Top-left of the content box, one row apart.
        assert_eq!((x0, y0), (clip.x, clip.y));
        assert_eq!(x1, clip.x);
        assert!((y1 - clip.y - size * 1.2).abs() < 1.1, "{y1}");
    }

    #[test]
    fn text_controls_follow_text_align() {
        // E134-M2: each line by itself; a textarea's trailing spaces hang.
        let x = |html: &str, css: &str| -> Vec<(String, f32)> {
            let css = format!(
                "body{{margin:0}} textarea,input{{display:block;margin:0;border:0;padding:0;\
                 font:10px monospace;width:100px}} {css}"
            );
            let cmds = list(&format!("<html><body>{html}</body></html>"), &css);
            let run = |c: &PaintCmd| match c {
                PaintCmd::GlyphRun { origin, text, .. } => Some((text.clone(), origin.0)),
                _ => None,
            };
            cmds.iter().filter_map(run).collect()
        };
        let left = x("<input value='ab'>", "");
        assert_eq!(left, [("ab".to_string(), 0.0)]);
        let end = x("<input value='ab'>", "input { text-align: end }")[0].1;
        assert!(end > 50.0 && end < 100.0, "{end}");
        let rtl = x("<input value='ab'>", "input { direction: rtl }")[0].1;
        let center = x("<input value='ab'>", "input { text-align: center }")[0].1;
        assert_eq!((rtl, center), (end, end / 2.0));
        let area = x("<textarea>ab  \nab</textarea>", "textarea { text-align: right }");
        assert_eq!(area, [("ab  ".to_string(), end), ("ab".to_string(), end)]);
        // Not over the arrows of a number field; a border of its own takes them away.
        let number = |css: &str| x("<input type=number value=12>", css)[0].1;
        assert_eq!(number("input { text-align: right }"), end);
        let arrows = "input { text-align: right; border: revert }";
        assert_eq!(number(arrows), end + 2.0 - 10.0);
    }

    #[test]
    fn textarea_long_value_wraps_within_content_box() {
        let value = "aaa bbb ccc ddd eee fff ggg hhh";
        let cmds = list(
            &format!("<html><body><textarea cols='10'>{value}</textarea></body></html>"),
            "body{margin:0}",
        );
        let (clip, runs) = clipped_runs(&cmds);
        assert!(runs.len() > 1, "expected a wrap: {cmds:?}");
        let joined: String = runs.iter().map(|r| r.1.as_str()).collect();
        assert_eq!(joined, value);
        let fonts = FontDb::load().unwrap();
        for c in &cmds {
            let PaintCmd::GlyphRun {
                text,
                font_size,
                weight,
                style,
                family,
                letter_spacing,
                word_spacing,
                kerning,
                ..
            } = c
            else {
                continue;
            };
            let q = FontQuery {
                family,
                style: *style,
                weight: *weight,
                size: *font_size,
                letter_spacing: *letter_spacing,
                word_spacing: *word_spacing,
                features: &[],
                kerning: *kerning,
                variations: &[],
            };
            let w = fonts.advance_width(text, &q);
            assert!(w <= clip.width, "{text:?} is {w} wide > {}", clip.width);
        }
    }

    #[test]
    fn textarea_lines_past_the_rows_stay_inside_the_clip() {
        // No scrolling: the overflowing lines are emitted, but only inside the
        // content-box clip (so they do not paint outside the control).
        let cmds = list(
            "<html><body><textarea rows='2'>a\nb\nc\nd</textarea></body></html>",
            "body{margin:0}",
        );
        let (clip, runs) = clipped_runs(&cmds);
        assert_eq!(runs.len(), 4, "{cmds:?}");
        assert_eq!(glyph_run_count(&cmds), 4, "no run outside the clip: {cmds:?}");
        assert!(runs[2].0 .1 >= clip.y + clip.height, "3rd line is clipped out");
    }

    #[test]
    fn input_long_value_stays_one_centered_run() {
        // Single-line inputs are untouched: one run, never wrapped.
        let value = "a b c d e f g h i j k l m n o p q r s t u v w x y z a b c d e f";
        let cmds = list(
            &format!("<html><body><input value='{value}' style='height:40px'></body></html>"),
            "body{margin:0}",
        );
        let (clip, runs) = clipped_runs(&cmds);
        assert_eq!(runs.len(), 1, "{cmds:?}");
        assert_eq!(glyph_run_count(&cmds), 1);
        assert_eq!(runs[0].1, value);
        assert_eq!(runs[0].0 .0, clip.x);
        assert!(runs[0].0 .1 > clip.y, "vertically centred, not top-aligned");
    }

    #[test]
    fn empty_textarea_shows_grey_placeholder() {
        let cmds = list(
            "<html><body><textarea placeholder='note'></textarea></body></html>",
            "body{margin:0}",
        );
        let c = glyph_color(&cmds, "note").expect("placeholder glyph");
        assert_eq!((c.r, c.g, c.b), (0x75, 0x75, 0x75));
    }

    #[test]
    fn button_label_with_grey_bg() {
        let cmds = list(
            "<html><body><button>Go</button></body></html>",
            "body{margin:0}",
        );
        assert!(
            glyph_color(&cmds, "Go").is_some(),
            "expected 'Go' glyph: {cmds:?}"
        );
        // UA button background #e9e9ed.
        assert!(
            cmds.iter().any(|c| matches!(
                c,
                PaintCmd::FillRect { color, .. }
                    if color.r == 0xe9 && color.g == 0xe9 && color.b == 0xed
            )),
            "expected a #e9e9ed button bg: {cmds:?}"
        );
    }

    #[test]
    fn file_input_button_and_label() {
        // E72-M3: <input type=file> draws a "Choose File" button (with a
        // #e9e9ed chrome box) + a "No file chosen" filename label.
        let cmds = list(
            "<html><body><input type='file'></body></html>",
            "body{margin:0}",
        );
        assert!(
            glyph_color(&cmds, "Choose File").is_some(),
            "expected 'Choose File' button label: {cmds:?}"
        );
        assert!(
            glyph_color(&cmds, "No file chosen").is_some(),
            "expected 'No file chosen' label: {cmds:?}"
        );
        // The button chrome: an SvgShape filled #e9e9ed.
        assert!(
            cmds.iter().any(|c| matches!(
                c,
                PaintCmd::SvgShape { fill: Some(SvgPaint::Color(color)), .. }
                    if color.r == 0xe9 && color.g == 0xe9 && color.b == 0xed
            )),
            "expected a #e9e9ed file button chrome: {cmds:?}"
        );
    }

    #[test]
    fn file_input_shows_value_basename() {
        // E72-M3: a `value` shows its basename instead of "No file chosen".
        let cmds = list(
            "<html><body><input type='file' value='/x/y/doc.pdf'></body></html>",
            "body{margin:0}",
        );
        assert!(
            glyph_color(&cmds, "Choose File").is_some(),
            "expected 'Choose File' button label: {cmds:?}"
        );
        assert!(
            glyph_color(&cmds, "doc.pdf").is_some(),
            "expected 'doc.pdf' basename label: {cmds:?}"
        );
        assert!(
            glyph_color(&cmds, "No file chosen").is_none(),
            "should not show default label when value present: {cmds:?}"
        );
    }

    #[test]
    fn submit_and_reset_default_labels() {
        let s = list(
            "<html><body><input type='submit'></body></html>",
            "body{margin:0}",
        );
        assert!(
            glyph_color(&s, "Submit").is_some(),
            "expected 'Submit': {s:?}"
        );
        let r = list(
            "<html><body><input type='reset'></body></html>",
            "body{margin:0}",
        );
        assert!(
            glyph_color(&r, "Reset").is_some(),
            "expected 'Reset': {r:?}"
        );
    }

    #[test]
    fn non_form_page_emits_no_form_clip() {
        // Sanity: a plain paragraph never triggers the form-control paint path.
        let cmds = list("<html><body><p>hi</p></body></html>", "body{margin:0}");
        assert!(
            !cmds.iter().any(|c| matches!(c, PaintCmd::PushClip { .. })),
            "plain page must not push a form clip: {cmds:?}"
        );
    }

    // --- E14-M2: native choice form controls ---

    /// True if the list has a stroked Path SvgShape (the checkbox tick).
    fn has_stroked_path(cmds: &[PaintCmd]) -> bool {
        cmds.iter().any(|c| {
            matches!(
                c,
                PaintCmd::SvgShape {
                    geom: SvgGeom::Path(_),
                    stroke: Some(_),
                    ..
                }
            )
        })
    }

    /// True if the list has a filled-color Path SvgShape (the select arrow).
    fn has_filled_path(cmds: &[PaintCmd]) -> bool {
        cmds.iter().any(|c| {
            matches!(
                c,
                PaintCmd::SvgShape {
                    geom: SvgGeom::Path(_),
                    fill: Some(SvgPaint::Color(_)),
                    ..
                }
            )
        })
    }

    #[test]
    fn checkbox_checked_draws_tick_unchecked_does_not() {
        let unchecked = list(
            "<html><body><input type='checkbox'></body></html>",
            "body{margin:0}",
        );
        // The box outline (a rect with the #767676 stroke) is always present.
        assert!(
            unchecked.iter().any(|c| matches!(
                c,
                PaintCmd::SvgShape { geom: SvgGeom::Rect { .. }, stroke: Some(SvgPaint::Color(s)), .. }
                    if s.r == 0x76 && s.g == 0x76 && s.b == 0x76
            )),
            "checkbox box outline: {unchecked:?}"
        );
        assert!(
            !has_stroked_path(&unchecked),
            "unchecked checkbox has no tick: {unchecked:?}"
        );

        let checked = list(
            "<html><body><input type='checkbox' checked></body></html>",
            "body{margin:0}",
        );
        assert!(
            has_stroked_path(&checked),
            "checked checkbox draws a tick: {checked:?}"
        );
    }

    #[test]
    fn radio_checked_draws_filled_dot() {
        let unchecked = list(
            "<html><body><input type='radio'></body></html>",
            "body{margin:0}",
        );
        // outline circle, no filled centre dot.
        let filled_dots = |cmds: &[PaintCmd]| {
            cmds.iter()
                .filter(|c| {
                    matches!(
                        c,
                        PaintCmd::SvgShape {
                            geom: SvgGeom::Ellipse { .. },
                            fill: Some(SvgPaint::Color(f)),
                            stroke: None,
                            ..
                        } if f.r == 0x33 && f.g == 0x33 && f.b == 0x33
                    )
                })
                .count()
        };
        assert_eq!(
            filled_dots(&unchecked),
            0,
            "unchecked radio has no dot: {unchecked:?}"
        );
        let checked = list(
            "<html><body><input type='radio' checked></body></html>",
            "body{margin:0}",
        );
        assert_eq!(
            filled_dots(&checked),
            1,
            "checked radio has one filled dot: {checked:?}"
        );
    }

    #[test]
    fn select_shows_selected_text_and_arrow() {
        let cmds = list(
            "<html><body><select><option>A<option selected>Banana</select></body></html>",
            "body{margin:0}",
        );
        // selected option text.
        assert!(
            glyph_color(&cmds, "Banana").is_some(),
            "expected 'Banana' glyph: {cmds:?}"
        );
        // the unselected option is NOT a separate glyph run.
        assert!(
            glyph_color(&cmds, "A").is_none(),
            "non-selected option must not render: {cmds:?}"
        );
        // the dropdown-arrow triangle (filled Path).
        assert!(
            has_filled_path(&cmds),
            "expected an arrow triangle Path: {cmds:?}"
        );
    }

    /// E152-M5: an arrow is seen in a dark field.
    #[test]
    fn arrows_in_a_dark_scheme() {
        let fills = |scheme: &str| {
            let html = "<select><option>A</select><input type=number value=1>";
            let cmds = list(html, &format!(":root {{ color-scheme: {scheme} }}"));
            let of = |c: &PaintCmd| match c {
                PaintCmd::SvgShape { geom: SvgGeom::Path(_), fill: Some(p), .. } => {
                    Some(format!("{p:?}"))
                }
                _ => None,
            };
            cmds.iter().filter_map(of).collect::<Vec<_>>()
        };
        let (light, dark) = (fills("light"), fills("dark"));
        assert_eq!((light.len(), dark.len()), (3, 3));
        assert!(light.iter().all(|f| f.contains("r: 51")), "{light:?}");
        assert!(dark.iter().all(|f| f.contains("r: 255")), "{dark:?}");
    }

    #[test]
    fn select_empty_emits_arrow_only() {
        let cmds = list(
            "<html><body><select></select></body></html>",
            "body{margin:0}",
        );
        assert!(!cmds.iter().any(|c| matches!(c, PaintCmd::GlyphRun { .. })));
        assert!(
            has_filled_path(&cmds),
            "empty select still draws the arrow: {cmds:?}"
        );
    }

    #[test]
    fn select_listbox_rows_and_highlight() {
        // E72-M1: <select size=3> with 3 options renders 3 row labels + a blue
        // highlight rect for the selected one; no dropdown arrow.
        let cmds = list(
            "<html><body><select size='3'>\
             <option>A<option selected>B<option>C</select></body></html>",
            "body{margin:0}",
        );
        // All three option labels render as separate glyph runs.
        for label in ["A", "B", "C"] {
            assert!(
                glyph_color(&cmds, label).is_some(),
                "expected '{label}' row glyph: {cmds:?}"
            );
        }
        let glyphs = cmds
            .iter()
            .filter(|c| matches!(c, PaintCmd::GlyphRun { .. }))
            .count();
        assert_eq!(glyphs, 3, "exactly 3 row labels: {cmds:?}");
        // The selected row ("B") is painted white over a blue highlight.
        let white = Rgba {
            r: 0xff,
            g: 0xff,
            b: 0xff,
            a: 255,
        };
        assert_eq!(glyph_color(&cmds, "B"), Some(white), "selected row is white");
        let hilite = cmds.iter().any(|c| {
            matches!(c, PaintCmd::FillRect { color, .. } if *color == LISTBOX_HILITE)
        });
        assert!(hilite, "expected a blue highlight rect: {cmds:?}");
        // No dropdown arrow in listbox mode.
        assert!(
            !has_filled_path(&cmds),
            "listbox must not draw a dropdown arrow: {cmds:?}"
        );
    }

    #[test]
    fn select_listbox_optgroup_labels_and_indent() {
        // E72-M2: a listbox with two optgroups paints each group label in BOLD
        // (weight 700) at the base x, its options indented further right, and the
        // selected option still highlighted white-on-blue.
        let cmds = list(
            "<html><body><select size='7'>\
             <optgroup label='Fruit'><option>Apple<option selected>Banana</optgroup>\
             <optgroup label='Veg'><option>Carrot</optgroup></select></body></html>",
            "body{margin:0}",
        );
        // Group labels render bold (weight 700).
        let group_weight = |t: &str| {
            cmds.iter().find_map(|c| match c {
                PaintCmd::GlyphRun { text, weight, .. } if text == t => Some(*weight),
                _ => None,
            })
        };
        assert_eq!(group_weight("Fruit"), Some(FontWeight(700)), "{cmds:?}");
        assert_eq!(group_weight("Veg"), Some(FontWeight(700)), "{cmds:?}");
        // Option labels render at the inherited (non-bold) weight.
        assert_eq!(group_weight("Apple"), Some(FontWeight(400)), "{cmds:?}");
        // Selected option is white over a blue highlight.
        let white = Rgba { r: 0xff, g: 0xff, b: 0xff, a: 255 };
        assert_eq!(glyph_color(&cmds, "Banana"), Some(white), "{cmds:?}");
        assert!(
            cmds.iter()
                .any(|c| matches!(c, PaintCmd::FillRect { color, .. } if *color == LISTBOX_HILITE)),
            "expected blue highlight: {cmds:?}"
        );
        // Indentation: an option's x exceeds its group label's x.
        let origin_x = |t: &str| {
            cmds.iter().find_map(|c| match c {
                PaintCmd::GlyphRun { text, origin, .. } if text == t => Some(origin.0),
                _ => None,
            })
        };
        assert!(
            origin_x("Apple").unwrap() > origin_x("Fruit").unwrap(),
            "option must be indented past its group label: {cmds:?}"
        );
    }

    #[test]
    fn select_listbox_no_optgroup_identical_to_m1() {
        // E72-M2 regression: a listbox with only direct options renders exactly as
        // M1 — 3 glyph runs, none bold, no highlight bg behind unselected rows.
        let cmds = list(
            "<html><body><select size='3'>\
             <option>A<option selected>B<option>C</select></body></html>",
            "body{margin:0}",
        );
        let glyphs: Vec<_> = cmds
            .iter()
            .filter(|c| matches!(c, PaintCmd::GlyphRun { .. }))
            .collect();
        assert_eq!(glyphs.len(), 3, "exactly 3 row labels: {cmds:?}");
        // No bold (group) label was emitted.
        assert!(
            !cmds.iter().any(|c| matches!(
                c,
                PaintCmd::GlyphRun { weight, .. } if *weight == FontWeight(700)
            )),
            "no optgroup → no bold label: {cmds:?}"
        );
        // Selected "B" highlighted white; "A"/"C" use the field color (not white).
        let white = Rgba { r: 0xff, g: 0xff, b: 0xff, a: 255 };
        assert_eq!(glyph_color(&cmds, "B"), Some(white));
        assert_ne!(glyph_color(&cmds, "A"), Some(white));
    }

    // --- E14-M3 color / range / hidden ---

    #[test]
    fn color_swatch_fills_value_color() {
        let cmds = list(
            "<html><body><input type='color' value='#ff0000'></body></html>",
            "body{margin:0}",
        );
        // The inner swatch is a filled Rect with no stroke, in the value colour.
        let swatch = svg_shapes(&cmds).into_iter().find(|c| {
            matches!(
                c,
                PaintCmd::SvgShape {
                    geom: SvgGeom::Rect { .. },
                    fill: Some(SvgPaint::Color(f)),
                    stroke: None,
                    ..
                } if *f == red()
            )
        });
        assert!(swatch.is_some(), "expected a red swatch rect: {cmds:?}");
    }

    #[test]
    fn color_swatch_defaults_black_when_no_value() {
        let cmds = list(
            "<html><body><input type='color'></body></html>",
            "body{margin:0}",
        );
        let black = Rgba {
            r: 0,
            g: 0,
            b: 0,
            a: 255,
        };
        let swatch = svg_shapes(&cmds).into_iter().find(|c| {
            matches!(
                c,
                PaintCmd::SvgShape {
                    geom: SvgGeom::Rect { .. },
                    fill: Some(SvgPaint::Color(f)),
                    stroke: None,
                    ..
                } if *f == black
            )
        });
        assert!(
            swatch.is_some(),
            "expected a black default swatch: {cmds:?}"
        );
    }

    /// The thumb's centre-x of a range slider (the stroked ellipse).
    fn range_thumb_cx(cmds: &[PaintCmd]) -> Option<f32> {
        cmds.iter().find_map(|c| match c {
            PaintCmd::SvgShape {
                geom: SvgGeom::Ellipse { cx, .. },
                stroke: Some(_),
                ..
            } => Some(*cx),
            _ => None,
        })
    }

    #[test]
    fn range_thumb_position_tracks_value() {
        let left = list(
            "<html><body><input type='range' min='0' max='100' value='0'></body></html>",
            "body{margin:0}",
        );
        let mid = list(
            "<html><body><input type='range' min='0' max='100' value='50'></body></html>",
            "body{margin:0}",
        );
        let right = list(
            "<html><body><input type='range' min='0' max='100' value='100'></body></html>",
            "body{margin:0}",
        );
        let (l, m, r) = (
            range_thumb_cx(&left).expect("left thumb"),
            range_thumb_cx(&mid).expect("mid thumb"),
            range_thumb_cx(&right).expect("right thumb"),
        );
        assert!(
            l < m && m < r,
            "thumb moves rightward with value: {l} {m} {r}"
        );
    }

    #[test]
    fn hidden_input_emits_no_control() {
        let cmds = list(
            "<html><body><input type='hidden'></body></html>",
            "body{margin:0}",
        );
        // display:none → no form-control box, glyph, or shape from the input.
        assert!(
            svg_shapes(&cmds).is_empty(),
            "hidden input draws no shapes: {cmds:?}"
        );
        assert!(
            !cmds.iter().any(|c| matches!(c, PaintCmd::GlyphRun { .. })),
            "hidden input draws no glyph: {cmds:?}"
        );
    }

    // --- E16-M2: background-image layers (url / size / position / repeat) ---

    /// Build a display list for `html`+`css` after writing an `iw`×`ih` image
    /// named `bg.png` into the doc dir and decoding the styled bg url layers
    /// (mirroring the render_document pre-pass via `bg_url_srcs`).
    fn bg_list(html: &str, css: &str, iw: u32, ih: u32) -> Vec<PaintCmd> {
        use std::path::PathBuf;
        use std::sync::atomic::{AtomicU32, Ordering};
        static N: AtomicU32 = AtomicU32::new(0);
        let n = N.fetch_add(1, Ordering::Relaxed);
        let dir: PathBuf =
            std::env::temp_dir().join(format!("starfish-bg-{}-{n}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let img = image::RgbaImage::from_pixel(iw, ih, image::Rgba([0, 0, 255, 255]));
        img.save(dir.join("bg.png")).unwrap();

        let doc = parse(html);
        let sheet = parse_stylesheet(css);
        let styled = style_tree(&doc, &[sheet]);
        let fonts = FontDb::load().unwrap();
        let mut images = ImageStore::new(
            file_url_from_path(&dir.join("index.html")).unwrap(),
            &LocalLoader,
        );
        // Decode the bg url layers of every element (no pseudos here).
        let mut stack = vec![doc.root()];
        while let Some(id) = stack.pop() {
            if let Some(s) = styled.get(id) {
                for l in &s.background_layers {
                    if let BgImage::Url(src) = &l.image {
                        images.get(src);
                    }
                }
            }
            for c in doc.children(id) {
                stack.push(c);
            }
        }
        let root = layout(&doc, &styled, 800.0, &FontMeasurer(&fonts), &images);
        build_display_list(&root, &styled, &fonts, &images, &doc, root.page_extent(&styled, (0.0, 0.0)))
    }

    fn blits(cmds: &[PaintCmd]) -> Vec<Rect> {
        cmds.iter()
            .filter_map(|c| match c {
                PaintCmd::ImageBlit { dest, .. } => Some(*dest),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn url_bg_renders_one_blit_no_repeat() {
        let cmds = bg_list(
            "<html><body><div id='d'></div></body></html>",
            "body{margin:0} #d{width:100px;height:80px;\
             background-image:url(bg.png);background-repeat:no-repeat}",
            10,
            10,
        );
        let bs = blits(&cmds);
        assert_eq!(bs.len(), 1, "no-repeat → one tile: {cmds:?}");
        // Default size auto → 10×10 intrinsic; default position 0% 0% → top-left.
        assert_eq!(
            bs[0],
            Rect {
                x: 0.0,
                y: 0.0,
                width: 10.0,
                height: 10.0
            }
        );
        // Inside of the box there is nothing to clip.
        assert!(!cmds.iter().any(|c| matches!(c, PaintCmd::PushClip { .. })));
    }

    #[test]
    fn bg_size_cover_and_contain() {
        // Box 100×40, image 10×20 (aspect 1:2).
        let cover = bg_list(
            "<html><body><div id='d'></div></body></html>",
            "body{margin:0} #d{width:100px;height:40px;\
             background-image:url(bg.png);background-repeat:no-repeat;background-size:cover}",
            10,
            20,
        );
        // cover = max(100/10, 40/20) = 10 → 100×200.
        let PaintCmd::Tiles { tile, repeat: (false, false), .. } = &cover[0] else { panic!("{cover:?}") };
        assert_eq!((tile.width, tile.height), (100.0, 200.0));
        let contain = bg_list(
            "<html><body><div id='d'></div></body></html>",
            "body{margin:0} #d{width:100px;height:40px;\
             background-image:url(bg.png);background-repeat:no-repeat;background-size:contain}",
            10,
            20,
        );
        // contain = min(100/10, 40/20) = 2 → 20×40.
        assert_eq!(blits(&contain)[0].width, 20.0);
        assert_eq!(blits(&contain)[0].height, 40.0);
    }

    #[test]
    fn bg_position_shifts_origin() {
        let cmds = bg_list(
            "<html><body><div id='d'></div></body></html>",
            "body{margin:0} #d{width:100px;height:100px;\
             background-image:url(bg.png);background-repeat:no-repeat;\
             background-position:100% 100%}",
            10,
            10,
        );
        // 100% of (box-tile) free space: x=0+1.0*(100-10)=90, y likewise.
        assert_eq!(
            blits(&cmds)[0],
            Rect {
                x: 90.0,
                y: 90.0,
                width: 10.0,
                height: 10.0
            }
        );
    }

    #[test]
    fn bg_repeat_one_or_both_axes() {
        for (css, want) in [("repeat", (true, true)), ("repeat-x", (true, false)), ("repeat-y", (false, true))] {
            let cmds = bg_list(
                "<html><body><div id='d'></div></body></html>",
                &format!(
                    "body{{margin:0}} #d{{width:50px;height:50px;\
                     background-image:url(bg.png);background-repeat:{css}}}"
                ),
                10,
                10,
            );
            let PaintCmd::Tiles { tile, repeat, .. } = &cmds[0] else { panic!("{cmds:?}") };
            assert_eq!((tile.width, tile.height, *repeat), (10.0, 10.0, want));
        }
    }

    #[test]
    fn multiple_layers_url_over_gradient_command_order() {
        // Two layers: a url (top) over a gradient (bottom), plus a bg color.
        let cmds = bg_list(
            "<html><body><div id='d'></div></body></html>",
            "body{margin:0} #d{width:40px;height:40px;\
             background-color:#ff0000;\
             background-image:url(bg.png),linear-gradient(red,blue);\
             background-repeat:no-repeat}",
            10,
            10,
        );
        let fill = cmds.iter().position(
            |c| matches!(c, PaintCmd::FillRect { color, .. } if color.r == 255 && color.b == 0),
        );
        let grad = cmds
            .iter()
            .position(|c| matches!(c, PaintCmd::GradientRect { .. }));
        let blit = cmds
            .iter()
            .position(|c| matches!(c, PaintCmd::ImageBlit { .. }));
        let (fill, grad, blit) = (
            fill.expect("fill"),
            grad.expect("grad"),
            blit.expect("blit"),
        );
        // color first (bottom), then the gradient layer (bottom image), then the
        // url layer on top.
        assert!(fill < grad, "color before gradient");
        assert!(grad < blit, "gradient before url blit");
    }

    #[test]
    fn single_color_div_still_one_fillrect_byte_identical() {
        // A page with NO image layers must produce the SAME command sequence as
        // before E16-M2: exactly one FillRect for an opaque color, nothing else
        // background-related (an empty div paints its bg once).
        let cmds = bg_list(
            "<html><body><div id='d'></div></body></html>",
            "body{margin:0} #d{width:50px;height:50px;background:#00ff00}",
            10,
            10,
        );
        let fills: Vec<_> = cmds
            .iter()
            .filter(
                |c| matches!(c, PaintCmd::FillRect { color, .. } if color.g == 255 && color.r == 0),
            )
            .collect();
        assert_eq!(fills.len(), 1);
        assert!(!cmds.iter().any(|c| matches!(c, PaintCmd::ImageBlit { .. })));
        assert!(!cmds.iter().any(|c| matches!(c, PaintCmd::PushClip { .. })));
    }

    #[test]
    fn single_gradient_div_still_one_gradientrect_byte_identical() {
        let cmds = list(
            "<html><body><div id='d'></div></body></html>",
            "body{margin:0} #d{width:50px;height:50px;\
             background:linear-gradient(to right,#ff0000,#0000ff)}",
        );
        let grads: Vec<_> = cmds
            .iter()
            .filter(|c| matches!(c, PaintCmd::GradientRect { .. }))
            .collect();
        assert_eq!(grads.len(), 1);
        assert!(!cmds.iter().any(|c| matches!(c, PaintCmd::FillRect { .. })));
        assert!(!cmds.iter().any(|c| matches!(c, PaintCmd::ImageBlit { .. })));
    }

    #[test]
    fn broken_bg_url_emits_no_blit_no_panic() {
        let cmds = list(
            "<html><body><div id='d'></div></body></html>",
            "body{margin:0} #d{width:50px;height:50px;background-image:url(nope.png)}",
        );
        assert!(!cmds.iter().any(|c| matches!(c, PaintCmd::ImageBlit { .. })));
    }

    #[test]
    fn a_tiny_tile_is_one_command() {
        let cmds = bg_list(
            "<html><body><div id='d'></div></body></html>",
            "body{margin:0} #d{width:20000px;height:20000px;\
             background-image:url(bg.png);background-repeat:repeat}",
            1,
            1,
        );
        assert!(matches!(cmds[..], [PaintCmd::Tiles { repeat: (true, true), .. }]), "{cmds:?}");
    }

    // --- E16-M3: radial/conic gradients, text-shadow, outline ---

    #[test]
    fn radial_gradient_bg_emits_radial_rect() {
        let cmds = list(
            "<html><body><div id='d'></div></body></html>",
            "body{margin:0} #d{width:100px;height:50px;\
             background:radial-gradient(red, blue)}",
        );
        assert!(
            cmds.iter()
                .any(|c| matches!(c, PaintCmd::RadialRect { .. })),
            "expected a RadialRect: {cmds:?}"
        );
    }

    #[test]
    fn conic_gradient_bg_emits_conic_rect() {
        let cmds = list(
            "<html><body><div id='d'></div></body></html>",
            "body{margin:0} #d{width:100px;height:50px;\
             background:conic-gradient(red, blue)}",
        );
        assert!(
            cmds.iter().any(|c| matches!(c, PaintCmd::ConicRect { .. })),
            "expected a ConicRect: {cmds:?}"
        );
    }

    #[test]
    fn text_shadow_emits_glyph_shadow_before_glyph_run() {
        let cmds = list(
            "<html><body><p>hi</p></body></html>",
            "body{margin:0} p{text-shadow:2px 2px #0000ff}",
        );
        let shadow = cmds
            .iter()
            .position(|c| matches!(c, PaintCmd::GlyphShadow { .. }));
        let glyph = cmds
            .iter()
            .position(|c| matches!(c, PaintCmd::GlyphRun { .. }));
        let (s, g) = (shadow.expect("shadow"), glyph.expect("glyph"));
        assert!(s < g, "shadow {s} before glyph {g}");
    }

    #[test]
    fn outline_emits_outline_cmds() {
        let cmds = list(
            "<html><body><div id='d'></div></body></html>",
            "body{margin:0} #d{width:40px;height:40px;outline:3px solid #ff0000}",
        );
        // Solid outline → four red FillRects forming the frame outside the box.
        let reds = cmds
            .iter()
            .filter(|c| matches!(c, PaintCmd::FillRect { color, .. } if color.r == 255 && color.g == 0 && color.b == 0))
            .count();
        assert_eq!(reds, 4, "expected four outline fill rects: {cmds:?}");
    }

    #[test]
    fn no_feature_page_emits_no_new_cmds() {
        // Byte-identity sentinel: a page using none of the M3 features must emit
        // no Radial/Conic/GlyphShadow/outline commands.
        let cmds = list(
            "<html><body><div id='d'><p>hi</p></div></body></html>",
            "body{margin:0} #d{background:#ff0000;border:2px solid #0000ff}",
        );
        assert!(!cmds.iter().any(|c| matches!(
            c,
            PaintCmd::RadialRect { .. } | PaintCmd::ConicRect { .. } | PaintCmd::GlyphShadow { .. }
        )));
        // A single linear gradient still → exactly one GradientRect (unchanged).
        let grad = list(
            "<html><body><div id='d'></div></body></html>",
            "body{margin:0} #d{width:80px;height:40px;background:linear-gradient(red, blue)}",
        );
        assert_eq!(
            grad.iter()
                .filter(|c| matches!(c, PaintCmd::GradientRect { .. }))
                .count(),
            1,
            "single linear gradient → one GradientRect"
        );
    }

    #[test]
    fn cross_fade_emits_b_then_a_in_opacity_layer() {
        // E48-M3: `cross-fade(grad_a 50%, grad_b)` paints `b` first, then `a`
        // inside a PushLayer{opacity:0.5} ("a over b at alpha p"). So: two
        // GradientRects with a PushLayer(0.5) / PopLayer wrapping the second.
        let cmds = list(
            "<html><body><div id='d'></div></body></html>",
            "body{margin:0} #d{width:80px;height:40px;\
             background:cross-fade(linear-gradient(#f00,#f00) 50%, linear-gradient(#00f,#00f))}",
        );
        let grads = cmds
            .iter()
            .filter(|c| matches!(c, PaintCmd::GradientRect { .. }))
            .count();
        assert_eq!(grads, 2, "cross-fade → two GradientRects: {cmds:?}");
        // The opacity layer carries p = 0.5.
        let push = cmds.iter().position(|c| {
            matches!(c, PaintCmd::PushLayer { opacity, .. } if (*opacity - 0.5).abs() < 1e-6)
        });
        assert!(push.is_some(), "expected PushLayer(opacity=0.5): {cmds:?}");
        let push = push.unwrap();
        // `b` (first gradient) is emitted before the layer; `a` is inside it.
        let first_grad = cmds
            .iter()
            .position(|c| matches!(c, PaintCmd::GradientRect { .. }))
            .unwrap();
        assert!(first_grad < push, "b's gradient must precede the opacity layer");
        // A PopLayer closes it.
        assert!(
            cmds[push..].iter().any(|c| matches!(c, PaintCmd::PopLayer)),
            "expected PopLayer after the cross-fade opacity layer: {cmds:?}"
        );
    }

    #[test]
    fn multicol_rule_is_in_the_gap() {
        // column-count:2, gap:20, width:220 → col_w=100; the single inter-column
        // gap center sits at x = 0 + 1*100 + 0.5*20 = 110.
        let cmds = list(
            "<html><body><div id='mc'>\
             <div id='a'>a</div><div id='b'>b</div></div></body></html>",
            "body{margin:0} \
             #mc{margin:0;width:220px;column-count:2;column-gap:20px;\
             column-rule:2px solid #000} \
             #mc>div{margin:0;height:30px}",
        );
        let rule = cmds.iter().find(|c| {
            matches!(
                c,
                PaintCmd::FillRect { rect, .. } if (rect.x, rect.width) == (109.0, 2.0)
            )
        });
        assert!(
            rule.is_some(),
            "expected a column rule: {cmds:?}"
        );
    }

    #[test]
    fn multicol_three_columns_emit_two_rules_at_gap_centers() {
        // column-count:3, gap:30, width:220 → col_w = (220 - 2*30)/3 = 53.333…
        // Two inter-column gaps; centers at:
        //   i=1: 1*col_w + 0.5*gap = 53.333 + 15      = 68.333…
        //   i=2: 2*col_w + 1.5*gap = 106.667 + 45     = 151.667…
        let cmds = list(
            "<html><body><div id='mc'>\
             <div id='a'>a</div><div id='b'>b</div><div id='c'>c</div></div></body></html>",
            "body{margin:0} \
             #mc{margin:0;width:220px;column-count:3;column-gap:30px;\
             column-rule:2px solid #c00} \
             #mc>div{margin:0;height:30px}",
        );
        let xs: Vec<f32> = cmds
            .iter()
            .filter_map(|c| match c {
                PaintCmd::FillRect { rect, .. } if rect.width == 2.0 => Some(rect.x),
                _ => None,
            })
            .collect();
        assert_eq!(xs.len(), 2, "expected exactly two column rules: {cmds:?}");
        assert_eq!(xs, [67.0, 151.0], "on whole pixels");
    }

    #[test]
    fn multicol_without_rule_emits_no_stroke_line() {
        let cmds = list(
            "<html><body><div id='mc'>\
             <div id='a'>a</div><div id='b'>b</div></div></body></html>",
            "body{margin:0} \
             #mc{margin:0;width:220px;column-count:2;column-gap:20px} \
             #mc>div{margin:0;height:30px}",
        );
        assert!(
            !cmds
                .iter()
                .any(|c| matches!(c, PaintCmd::StrokeLine { .. })),
            "no column-rule → no StrokeLine: {cmds:?}"
        );
    }

    // --- E18-M3: vertical writing modes ---

    #[test]
    fn vertical_sideways_text_wraps_glyphrun_in_transform() {
        // A sideways/mixed vertical run is rotated: a PushTransform must directly
        // precede the GlyphRun, with a matching PopTransform after.
        let cmds = list(
            "<html><body><div id='v'>hi</div></body></html>",
            "body{margin:0} #v{margin:0;height:200px;writing-mode:vertical-rl}",
        );
        let glyph = cmds
            .iter()
            .position(|c| matches!(c, PaintCmd::GlyphRun { text, .. } if text == "hi"))
            .expect("glyph run");
        // The command immediately before the glyph is a PushTransform.
        assert!(
            matches!(cmds[glyph - 1], PaintCmd::PushTransform { .. }),
            "PushTransform should wrap the rotated run: {cmds:?}"
        );
        // A PopTransform follows the glyph run.
        assert!(
            cmds[glyph + 1..]
                .iter()
                .any(|c| matches!(c, PaintCmd::PopTransform)),
            "PopTransform should close the rotated run: {cmds:?}"
        );
    }

    #[test]
    fn vertical_upright_stacks_per_char_glyphruns() {
        // text-orientation:upright emits one GlyphRun per char, same x, increasing
        // y. With "AB" we expect two single-char runs.
        let cmds = list(
            "<html><body><div id='v'>AB</div></body></html>",
            "body{margin:0} \
             #v{margin:0;height:200px;writing-mode:vertical-rl;text-orientation:upright;font-size:20px}",
        );
        let runs: Vec<(f32, f32, String)> = cmds
            .iter()
            .filter_map(|c| match c {
                PaintCmd::GlyphRun { origin, text, .. } => Some((origin.0, origin.1, text.clone())),
                _ => None,
            })
            .collect();
        // two single-char runs.
        assert_eq!(runs.len(), 2, "per-char runs: {runs:?}");
        assert_eq!(runs[0].2, "A");
        assert_eq!(runs[1].2, "B");
        // Each in the middle of the column, advancing y.
        assert!((runs[0].0 - runs[1].0).abs() < 1.0, "{runs:?}");
        assert!(
            runs[1].1 > runs[0].1,
            "upright chars advance down Y: {} then {}",
            runs[0].1,
            runs[1].1
        );
        // No rotation transform for upright.
        assert!(
            !cmds
                .iter()
                .any(|c| matches!(c, PaintCmd::PushTransform { .. })),
            "upright should not rotate: {cmds:?}"
        );
    }

    #[test]
    fn horizontal_plain_text_has_no_transform() {
        // Byte-identity guard: a default (horizontal-tb) page emits the glyph run
        // with no surrounding PushTransform.
        let cmds = list("<html><body><div>hi</div></body></html>", "body{margin:0}");
        let glyph = cmds
            .iter()
            .position(|c| matches!(c, PaintCmd::GlyphRun { text, .. } if text == "hi"))
            .expect("glyph run");
        assert!(glyph == 0 || !matches!(cmds[glyph - 1], PaintCmd::PushTransform { .. }));
        assert!(
            !cmds
                .iter()
                .any(|c| matches!(c, PaintCmd::PushTransform { .. })),
            "plain horizontal text has no transform: {cmds:?}"
        );
    }

    // --- E21-M3: mask-image + backdrop-filter ---

    #[test]
    fn mask_forces_push_layer_with_mask() {
        let cmds = list(
            "<html><body><div id='d'>x</div></body></html>",
            "body{margin:0} #d{mask-image:linear-gradient(black,rgba(0,0,0,0));\
             background:#ff0000;width:50px;height:50px}",
        );
        let pushed = cmds
            .iter()
            .any(|c| matches!(c, PaintCmd::PushLayer { mask: Some(_), .. }));
        assert!(pushed, "mask must force a PushLayer{{mask:Some}}: {cmds:?}");
        assert!(cmds.iter().any(|c| matches!(c, PaintCmd::PopLayer)));
    }

    #[test]
    fn a_mask_is_drawn_in_its_boxes() {
        // E108-M9: over the border box by default, in the one it is clipped to.
        let rect = |css: &str| {
            let cmds = list(
                "<html><body><div id='d'>x</div></body></html>",
                &format!(
                    "body{{margin:0}} #d{{mask:linear-gradient(black,transparent) {css};\
                     padding:10px;border:5px solid #000;width:50px;height:50px}}"
                ),
            );
            let mask = cmds.iter().find_map(|c| match c {
                PaintCmd::PushLayer { mask: Some(mask), .. } => Some(mask.layers[0].cmds[0].clone()),
                _ => None,
            });
            match mask {
                Some(PaintCmd::GradientRect { rect, .. }) => (rect.x, rect.width),
                other => panic!("{other:?}"),
            }
        };
        assert_eq!(rect(""), (0.0, 80.0));
        assert_eq!(rect("content-box"), (15.0, 50.0));
    }

    // --- E47-M1: background-clip / background-origin ---

    // The red background-color FillRect for the box (ignores the body fill).
    fn bg_color_fill(cmds: &[PaintCmd]) -> Rect {
        cmds.iter()
            .find_map(|c| match c {
                PaintCmd::FillRect { rect, color, .. } if color.r == 255 && color.b == 0 => {
                    Some(*rect)
                }
                _ => None,
            })
            .expect("red bg-color FillRect")
    }

    #[test]
    fn bg_clip_content_box_shrinks_color_fill() {
        // padding:10px → the content box is the border box inset by 10px on each
        // side. `background-clip:content-box` must clip the color to it.
        let cmds = list(
            "<html><body><div id='d'>x</div></body></html>",
            "body{margin:0} #d{background-color:#ff0000;background-clip:content-box;\
             padding:10px;width:50px;height:50px}",
        );
        let r = bg_color_fill(&cmds);
        // content box = (10,10) 50x50; border box would be (0,0) 70x70.
        assert_eq!((r.x, r.y), (10.0, 10.0), "content-box origin: {r:?}");
        assert_eq!((r.width, r.height), (50.0, 50.0), "content-box size: {r:?}");
    }

    #[test]
    fn bg_clip_default_is_border_box_byte_identical() {
        // No background-clip → the color fills the full border box (padding-box
        // here since there's no border), exactly as pre-E47.
        let with = list(
            "<html><body><div id='d'>x</div></body></html>",
            "body{margin:0} #d{background-color:#ff0000;padding:10px;width:50px;height:50px}",
        );
        let r = bg_color_fill(&with);
        // border box = (0,0) 70x70.
        assert_eq!((r.x, r.y), (0.0, 0.0), "default = border-box origin: {r:?}");
        assert_eq!((r.width, r.height), (70.0, 70.0), "default = border-box: {r:?}");
    }

    // --- E47-M2: background-clip:text + background-attachment ---

    #[test]
    fn bg_clip_text_brackets_background_with_glyph_clip() {
        // A gradient background with `background-clip:text; color:transparent`
        // must emit the bg inside a PushTextClip/PopTextClip bracket, and the clip
        // must carry the element's text glyphs (true glyph coverage).
        let cmds = list(
            "<html><body><div id='d'>Hi</div></body></html>",
            "body{margin:0} #d{background:linear-gradient(#f00,#00f);\
             background-clip:text;color:transparent;width:80px;height:40px}",
        );
        let push = cmds
            .iter()
            .position(|c| matches!(c, PaintCmd::PushTextClip { .. }))
            .expect("PushTextClip emitted for background-clip:text");
        let pop = cmds
            .iter()
            .position(|c| matches!(c, PaintCmd::PopTextClip))
            .expect("PopTextClip emitted");
        // The gradient fill is bracketed between push and pop.
        let grad = cmds
            .iter()
            .position(|c| matches!(c, PaintCmd::GradientRect { .. }))
            .expect("GradientRect for the background");
        assert!(push < grad && grad < pop, "bg gradient inside the text clip");
        // The clip carries the element's text glyphs.
        if let PaintCmd::PushTextClip { glyphs } = &cmds[push] {
            assert!(
                glyphs.iter().any(|g| g.text.contains("Hi")),
                "text clip carries the element's glyphs: {glyphs:?}"
            );
        }
    }

    #[test]
    fn no_bg_clip_text_no_text_clip() {
        // Byte-identity sentinel: a normal gradient background emits no text clip.
        let cmds = list(
            "<html><body><div id='d'>Hi</div></body></html>",
            "body{margin:0} #d{background:linear-gradient(#f00,#00f);width:80px;height:40px}",
        );
        assert!(
            !cmds
                .iter()
                .any(|c| matches!(c, PaintCmd::PushTextClip { .. })),
            "no background-clip:text must not push a text clip: {cmds:?}"
        );
    }

    #[test]
    fn bg_attachment_fixed_anchors_gradient_to_viewport() {
        // A box offset from the origin with `background-attachment:fixed` paints
        // its gradient from the viewport top-left (0,0), not the box origin.
        let html = "<html><body><div id='d'>x</div></body></html>";
        let css = "body{margin:0} #d{background:linear-gradient(#f00,#00f);\
             background-attachment:fixed;margin-top:30px;width:50px;height:50px}";
        let window = Rect { x: 0.0, y: 0.0, width: 100.0, height: 100.0 };
        let cmds = background::in_window(window, || list(html, css)).0;
        let r = cmds
            .iter()
            .find_map(|c| match c {
                PaintCmd::Tiles { rect, tile, .. } => Some((rect.y, tile.y)),
                _ => None,
            })
            .expect("Tiles");
        assert_eq!(r, (30.0, 0.0), "in the box, from the top of the page");
    }

    #[test]
    fn bg_attachment_scroll_default_does_not_crash() {
        // Default (scroll) keeps the gradient anchored to the box (byte-identical).
        let cmds = list(
            "<html><body><div id='d'>x</div></body></html>",
            "body{margin:0} #d{background:linear-gradient(#f00,#00f);\
             margin-top:30px;width:50px;height:50px}",
        );
        let r = cmds
            .iter()
            .find_map(|c| match c {
                PaintCmd::GradientRect { rect, .. } => Some(*rect),
                _ => None,
            })
            .expect("GradientRect");
        assert_eq!(r.y, 30.0, "scroll keeps the box origin: {r:?}");
    }

    #[test]
    fn no_mask_no_push_layer() {
        // Byte-identity sentinel: no mask + no other layer trigger → no PushLayer.
        let cmds = list(
            "<html><body><div id='d'>x</div></body></html>",
            "body{margin:0} #d{background:#ff0000;width:50px;height:50px}",
        );
        assert!(
            !cmds.iter().any(|c| matches!(c, PaintCmd::PushLayer { .. })),
            "no mask must not push a layer: {cmds:?}"
        );
    }

    /// E138-M4: `shape()` as path data, and what is no `shape()`.
    #[test]
    fn shape_of_a_clip_path() {
        let data = |shape: &str| {
            let cmds = list("<p>x", &format!("p{{clip-path:shape({shape})}}"));
            cmds.iter().find_map(|c| match c {
                PaintCmd::PushClipPath { shape: ClipShape::Shape(c), .. } => {
                    Some(shape_path_data(c, (100.0, 200.0)))
                }
                _ => None,
            })
        };
        for (shape, path) in [
            ("from 10px 10%, hline by 50%, vline to bottom, close", "M10 20 L60 20 L60 200 Z"),
            ("from 0 0, line by 9px 9px, close, line by 1px 0", "M0 0 L9 9 ZL1 0 "),
            (
                "from center left, curve by 50px 0 with 10% 0 / -10% 0 from end, smooth to 100% 0",
                "M0 100 C10 100 40 100 50 100 T100 0 ",
            ),
            ("from 0 0, arc to 9px 9px of 10% 10%", "M0 0 A10 20 0 0 0 9 9 "),
            ("from 0 0, arc by 1px 1px of 2px cw large rotate 90deg", "M0 0 A2 2 90 1 1 1 1 "),
        ] {
            assert_eq!(data(shape).as_deref(), Some(path));
        }
        for bad in ["10px 10px", "from 0 0, line 5px 5px", "from 0 0, curve to 5px 5px"] {
            assert_eq!(data(bad), None, "{bad}");
        }
    }

    #[test]
    fn backdrop_filter_emits_apply_before_push() {
        let cmds = list(
            "<html><body><div id='d'>x</div></body></html>",
            "body{margin:0} #d{backdrop-filter:blur(3px);width:50px;height:50px}",
        );
        let apply = cmds
            .iter()
            .position(
                |c| matches!(c, PaintCmd::ApplyBackdropFilter { filter, .. } if !filter.is_empty()),
            )
            .expect("ApplyBackdropFilter");
        // The backdrop-filter must precede the box's own layer push so it filters
        // the parent backdrop, not the box's fresh (empty) layer.
        if let Some(push) = cmds
            .iter()
            .position(|c| matches!(c, PaintCmd::PushLayer { .. }))
        {
            assert!(
                apply < push,
                "ApplyBackdropFilter {apply} before PushLayer {push}"
            );
        }
    }

    /// E108-M6: the box's opacity fades its backdrop filter; at 0 there is none.
    #[test]
    fn backdrop_filter_fades_with_the_box() {
        let filters = |opacity: &str| {
            let css = format!("#d{{backdrop-filter:invert(1);height:5px;opacity:{opacity}}}");
            let cmds = list("<div id=d>x</div>", &css);
            cmds.into_iter().find_map(|c| match c {
                PaintCmd::ApplyBackdropFilter { filter, .. } => Some(filter),
                _ => None,
            })
        };
        assert_eq!(filters("0.5"), Some(vec![FilterFn::Invert(1.0), FilterFn::Opacity(0.5)]));
        assert_eq!(filters("0"), None);
    }

    #[test]
    fn no_backdrop_filter_no_apply() {
        // Byte-identity sentinel: empty backdrop-filter emits no ApplyBackdropFilter.
        let cmds = list(
            "<html><body><div id='d'>x</div></body></html>",
            "body{margin:0} #d{width:50px;height:50px}",
        );
        assert!(
            !cmds
                .iter()
                .any(|c| matches!(c, PaintCmd::ApplyBackdropFilter { .. })),
            "no backdrop-filter must not emit ApplyBackdropFilter: {cmds:?}"
        );
    }

    // --- E37-M1: overflow:scroll/auto overlay scrollbar ---

    /// The track + thumb FillRects matching the scrollbar palette, in emit order.
    fn scrollbar_rects(cmds: &[PaintCmd]) -> Vec<(Rect, Rgba, Radii)> {
        cmds.iter()
            .filter_map(|c| match c {
                PaintCmd::FillRect {
                    rect,
                    color,
                    radius,
                    ..
                } if *color == SCROLLBAR_TRACK_COLOR || *color == SCROLLBAR_THUMB_COLOR => {
                    Some((*rect, *color, *radius))
                }
                _ => None,
            })
            .collect()
    }

    #[test]
    fn overflow_scroll_emits_track_and_thumb() {
        // 100px-wide box, 50px tall, content 200px tall → scrollbar at right edge,
        // thumb height = 50/200 * 50 = 12.5, but clamped to >= width (12) → 12.5.
        let cmds = list(
            "<html><body><div id='d'>\
               <div id='c'></div>\
             </div></body></html>",
            "body{margin:0} #d{width:100px;height:50px;overflow:scroll} \
             #c{width:10px;height:200px}",
        );
        let bars = scrollbar_rects(&cmds);
        assert_eq!(bars.len(), 2, "track + thumb expected: {cmds:?}");
        let (track, tc, _) = bars[0];
        let (thumb, hc, hr) = bars[1];
        assert_eq!(tc, SCROLLBAR_TRACK_COLOR);
        assert_eq!(hc, SCROLLBAR_THUMB_COLOR);
        // track: 12px wide, full padding-box height (50), at the right edge (x=88).
        assert_eq!(track.width, SCROLLBAR_WIDTH);
        assert_eq!(track.height, 50.0);
        assert_eq!(track.x, 100.0 - SCROLLBAR_WIDTH);
        assert_eq!(track.y, 0.0);
        // thumb shorter than the track (clientHeight < scrollHeight), rounded.
        assert!(
            thumb.height < track.height,
            "thumb {} should be shorter than track {}",
            thumb.height,
            track.height
        );
        assert_eq!(thumb.height, 50.0 * (50.0 / 200.0));
        assert_eq!(thumb.y, track.y);
        assert_eq!(hr, Radii::from([SCROLLBAR_THUMB_RADIUS; 4]));
    }

    #[test]
    fn overflow_auto_no_scrollbar_when_content_fits() {
        // content (20px) fits in the 50px box → auto shows nothing.
        let cmds = list(
            "<html><body><div id='d'><div id='c'></div></div></body></html>",
            "body{margin:0} #d{width:100px;height:50px;overflow:auto} \
             #c{width:10px;height:20px}",
        );
        assert!(
            scrollbar_rects(&cmds).is_empty(),
            "auto + fitting content must emit no scrollbar: {cmds:?}"
        );
    }

    #[test]
    fn overflow_auto_scrollbar_when_overflowing() {
        let cmds = list(
            "<html><body><div id='d'><div id='c'></div></div></body></html>",
            "body{margin:0} #d{width:100px;height:50px;overflow:auto} \
             #c{width:10px;height:200px}",
        );
        assert_eq!(
            scrollbar_rects(&cmds).len(),
            2,
            "auto + overflowing content must emit track + thumb: {cmds:?}"
        );
    }

    #[test]
    fn overflow_hidden_emits_no_scrollbar() {
        // Byte-identity sentinel: hidden never paints a scrollbar even when
        // content overflows (it just clips).
        let cmds = list(
            "<html><body><div id='d'><div id='c'></div></div></body></html>",
            "body{margin:0} #d{width:100px;height:50px;overflow:hidden} \
             #c{width:10px;height:200px}",
        );
        assert!(
            scrollbar_rects(&cmds).is_empty(),
            "overflow:hidden must emit no scrollbar: {cmds:?}"
        );
    }

    #[test]
    fn scrollbar_painted_after_content_clip_pop() {
        // The overlay must come AFTER the box's PopClip (so it is not clipped).
        let cmds = list(
            "<html><body><div id='d'><div id='c'></div></div></body></html>",
            "body{margin:0} #d{width:100px;height:50px;overflow:scroll} \
             #c{width:10px;height:200px}",
        );
        let pop = cmds
            .iter()
            .position(|c| matches!(c, PaintCmd::PopClip))
            .expect("PopClip");
        let first_bar = cmds
            .iter()
            .position(|c| matches!(c, PaintCmd::FillRect { color, .. }
                if *color == SCROLLBAR_TRACK_COLOR))
            .expect("track FillRect");
        assert!(
            first_bar > pop,
            "scrollbar {first_bar} must be emitted after PopClip {pop}"
        );
    }

    // --- E37-M2: scroll offset (scrollTop/scrollLeft) ---

    /// Like `list`, but sets `(scrollLeft, scrollTop)` on the element whose `id`
    /// attribute equals `elem_id` before building the display list.
    fn list_scrolled(html: &str, css: &str, elem_id: &str, sx: f32, sy: f32) -> Vec<PaintCmd> {
        let mut doc = parse(html);
        let target = (0..doc.node_count())
            .map(starfish_dom::NodeId::from_index)
            .find(|&id| doc.get_attribute(id, "id") == Some(elem_id))
            .expect("element with the given id");
        doc.set_scroll_offset(target, sx, sy);
        let sheet = parse_stylesheet(css);
        let styled = style_tree(&doc, &[sheet]);
        let fonts = FontDb::load().unwrap();
        let images = ImageStore::new(Url::parse("file:///").unwrap(), &LocalLoader);
        let root = layout(&doc, &styled, 800.0, &FontMeasurer(&fonts), &images);
        build_display_list(&root, &styled, &fonts, &images, &doc, root.page_extent(&styled, (0.0, 0.0)))
    }

    #[test]
    fn scroll_offset_translates_content_inside_clip() {
        // 100x50 scroll box, content 200px tall, scrollTop = 40 → the content is
        // wrapped in a translate(0, -40) emitted between the content PushClip and
        // its PopClip.
        let cmds = list_scrolled(
            "<html><body><div id='d'><div id='c'></div></div></body></html>",
            "body{margin:0} #d{width:100px;height:50px;overflow:scroll} \
             #c{width:10px;height:200px}",
            "d",
            0.0,
            40.0,
        );
        let push_clip = cmds
            .iter()
            .position(|c| matches!(c, PaintCmd::PushClip { .. }))
            .expect("content PushClip");
        let pop_clip = cmds
            .iter()
            .position(|c| matches!(c, PaintCmd::PopClip))
            .expect("content PopClip");
        let xform = cmds
            .iter()
            .position(|c| matches!(c, PaintCmd::PushTransform { matrix } if *matrix == [1.0, 0.0, 0.0, 1.0, 0.0, -40.0]))
            .expect("content translate(0, -40)");
        assert!(
            push_clip < xform && xform < pop_clip,
            "translate {xform} must sit between PushClip {push_clip} and PopClip {pop_clip}"
        );
        // Thumb top moves down: applied_y(40)/scrollHeight(200) * track(50) = 10.
        let bars = scrollbar_rects(&cmds);
        let thumb = bars[1].0;
        assert_eq!(thumb.y, 10.0, "thumb top must reflect scrollTop");
        assert!(thumb.y > 0.0);
    }

    #[test]
    fn scroll_left_translates_content_horizontally() {
        let cmds = list_scrolled(
            "<html><body><div id='d'><div id='c'></div></div></body></html>",
            "body{margin:0} #d{width:100px;height:50px;overflow:scroll} \
             #c{width:300px;height:200px}",
            "d",
            25.0,
            0.0,
        );
        assert!(
            cmds.iter().any(|c| matches!(c, PaintCmd::PushTransform { matrix }
                if *matrix == [1.0, 0.0, 0.0, 1.0, -25.0, 0.0])),
            "scrollLeft=25 must emit translate(-25, 0): {cmds:?}"
        );
    }

    #[test]
    fn scroll_offset_clamps_to_max() {
        // scrollTop wildly past the content → clamped to scrollHeight-clientHeight
        // = 200 - 50 = 150.
        let cmds = list_scrolled(
            "<html><body><div id='d'><div id='c'></div></div></body></html>",
            "body{margin:0} #d{width:100px;height:50px;overflow:scroll} \
             #c{width:10px;height:200px}",
            "d",
            0.0,
            9999.0,
        );
        assert!(
            cmds.iter().any(|c| matches!(c, PaintCmd::PushTransform { matrix }
                if *matrix == [1.0, 0.0, 0.0, 1.0, 0.0, -150.0])),
            "scrollTop must clamp to max (150): {cmds:?}"
        );
    }

    #[test]
    fn zero_scroll_offset_emits_no_transform_byte_identical() {
        // Byte-identity sentinel: scrollTop=0 must be IDENTICAL to no scroll offset
        // (no content transform emitted around the scroll box's children).
        let html = "<html><body><div id='d'><div id='c'></div></div></body></html>";
        let css = "body{margin:0} #d{width:100px;height:50px;overflow:scroll} \
                   #c{width:10px;height:200px}";
        let baseline = list(html, css);
        let scrolled_zero = list_scrolled(html, css, "d", 0.0, 0.0);
        assert_eq!(
            scrolled_zero, baseline,
            "zero scroll offset must be byte-identical to M1"
        );
        // and the M1 thumb top stays at the track top.
        let thumb = scrollbar_rects(&baseline)[1].0;
        assert_eq!(thumb.y, 0.0);
    }

    // --- E60-M3: scroll-snap geometry ---

    /// Extract the translate-Y from the scroll box's content transform (the
    /// `f` component of the `PushTransform` matrix `[1,0,0,1,e,f]`). 0.0 when no
    /// transform is emitted (zero offset). Returns the FIRST such transform.
    fn content_translate_y(cmds: &[PaintCmd]) -> f32 {
        cmds.iter()
            .find_map(|c| match c {
                PaintCmd::PushTransform { matrix } if matrix[0] == 1.0 && matrix[3] == 1.0 => {
                    Some(matrix[5])
                }
                _ => None,
            })
            .unwrap_or(0.0)
    }

    #[test]
    fn snap_y_mandatory_aligns_second_child_start_to_top() {
        // 100x50 snap container, scrollTop=0; the 2nd child (top=100) has
        // scroll-snap-align:start → the nearest snap target to 0 is its top at
        // 100, so the content translates by -100.
        let cmds = list_scrolled(
            "<html><body><div id='d'>\
               <div class='a'></div><div class='b'></div></div></body></html>",
            "body{margin:0} \
             #d{width:100px;height:50px;overflow:scroll;scroll-snap-type:y mandatory} \
             .a{width:10px;height:100px} \
             .b{width:10px;height:100px;scroll-snap-align:start}",
            "d",
            0.0,
            0.0,
        );
        assert_eq!(
            content_translate_y(&cmds),
            -100.0,
            "2nd child start must snap to scrollport top (translate -100): {cmds:?}"
        );
    }

    #[test]
    fn snap_y_honors_scroll_padding_top() {
        // Same as above but scroll-padding-top:10 → start aligns to the snapport
        // top inset by 10, so offset = 100 - 10 = 90 → translate -90.
        let cmds = list_scrolled(
            "<html><body><div id='d'>\
               <div class='a'></div><div class='b'></div></div></body></html>",
            "body{margin:0} \
             #d{width:100px;height:50px;overflow:scroll;scroll-snap-type:y mandatory;\
                scroll-padding-top:10px} \
             .a{width:10px;height:100px} \
             .b{width:10px;height:100px;scroll-snap-align:start}",
            "d",
            0.0,
            0.0,
        );
        assert_eq!(
            content_translate_y(&cmds),
            -90.0,
            "scroll-padding-top:10 must inset the snapport (translate -90): {cmds:?}"
        );
    }

    #[test]
    fn snap_y_picks_nearest_target_to_js_scrolltop() {
        // Two snap-start children at top=100 and top=300. scrollTop=280 is nearer
        // the 2nd target (300) than the 1st (100) → snaps to 300, clamped to the
        // max offset (scrollHeight 400 - clientHeight 50 = 350) so 300 stands →
        // translate -300.
        let cmds = list_scrolled(
            "<html><body><div id='d'>\
               <div class='a'></div><div class='b'></div><div class='c'></div></div>\
             </body></html>",
            "body{margin:0} \
             #d{width:100px;height:50px;overflow:scroll;scroll-snap-type:y mandatory} \
             .a{width:10px;height:100px} \
             .b{width:10px;height:200px;scroll-snap-align:start} \
             .c{width:10px;height:100px;scroll-snap-align:start}",
            "d",
            0.0,
            280.0,
        );
        // children border-box tops: .a=0, .b=100, .c=300. snap targets 100, 300.
        // current clamped scrollTop = 280 → nearest is 300.
        assert_eq!(
            content_translate_y(&cmds),
            -300.0,
            "scrollTop 280 must snap to nearest target 300 (translate -300): {cmds:?}"
        );
    }

    #[test]
    fn snap_end_aligns_child_bottom_to_snapport_bottom() {
        // A single tall child with snap-align:end; container client 50.
        // area_end = child bottom = 200; offset = 200 - 50 = 150 → translate -150.
        let cmds = list_scrolled(
            "<html><body><div id='d'><div class='b'></div></div></body></html>",
            "body{margin:0} \
             #d{width:100px;height:50px;overflow:scroll;scroll-snap-type:y mandatory} \
             .b{width:10px;height:200px;scroll-snap-align:end}",
            "d",
            0.0,
            0.0,
        );
        assert_eq!(
            content_translate_y(&cmds),
            -150.0,
            "snap-align:end must align child bottom to snapport bottom (translate -150): {cmds:?}"
        );
    }

    #[test]
    fn snap_honors_child_scroll_margin() {
        // 2nd child top=100 with scroll-margin-top:8 and snap-align:start. The
        // snap area starts 8px above the border box → offset = 100 - 8 = 92.
        let cmds = list_scrolled(
            "<html><body><div id='d'>\
               <div class='a'></div><div class='b'></div></div></body></html>",
            "body{margin:0} \
             #d{width:100px;height:50px;overflow:scroll;scroll-snap-type:y mandatory} \
             .a{width:10px;height:100px} \
             .b{width:10px;height:100px;scroll-snap-align:start;scroll-margin-top:8px}",
            "d",
            0.0,
            0.0,
        );
        assert_eq!(
            content_translate_y(&cmds),
            -92.0,
            "scroll-margin-top:8 must outset the snap area (translate -92): {cmds:?}"
        );
    }

    #[test]
    fn no_snap_type_is_byte_identical() {
        // Byte-identity sentinel: identical markup WITHOUT scroll-snap-type (but
        // children still carry scroll-snap-align) must NOT snap — offset stays 0,
        // so output equals the no-scroll baseline.
        let html = "<html><body><div id='d'>\
               <div class='a'></div><div class='b'></div></div></body></html>";
        let css = "body{margin:0} \
             #d{width:100px;height:50px;overflow:scroll} \
             .a{width:10px;height:100px} \
             .b{width:10px;height:100px;scroll-snap-align:start}";
        let baseline = list(html, css);
        let scrolled_zero = list_scrolled(html, css, "d", 0.0, 0.0);
        assert_eq!(
            scrolled_zero, baseline,
            "no scroll-snap-type must be byte-identical (no snapping)"
        );
        assert_eq!(content_translate_y(&baseline), 0.0, "no snap → offset 0");
    }

    #[test]
    fn snap_type_without_aligned_children_is_byte_identical() {
        // A snap container whose children carry NO scroll-snap-align → no targets
        // → offset stays at the clamped E37-M2 value (here 0).
        let html = "<html><body><div id='d'>\
               <div class='a'></div><div class='b'></div></div></body></html>";
        let css = "body{margin:0} \
             #d{width:100px;height:50px;overflow:scroll;scroll-snap-type:y mandatory} \
             .a{width:10px;height:100px} .b{width:10px;height:100px}";
        let baseline = list(
            "<html><body><div id='d'>\
               <div class='a'></div><div class='b'></div></div></body></html>",
            "body{margin:0} \
             #d{width:100px;height:50px;overflow:scroll} \
             .a{width:10px;height:100px} .b{width:10px;height:100px}",
        );
        let snapped = list_scrolled(html, css, "d", 0.0, 0.0);
        assert_eq!(
            snapped, baseline,
            "snap container with no aligned children must not snap (offset 0)"
        );
    }

    // --- E37-M3: scrollbar-width / scrollbar-color ---

    #[test]
    fn scrollbar_width_none_emits_no_scrollbar() {
        // `scrollbar-width: none` hides the overlay even when content overflows.
        let cmds = list(
            "<html><body><div id='d'><div id='c'></div></div></body></html>",
            "body{margin:0} #d{width:100px;height:50px;overflow:scroll;scrollbar-width:none} \
             #c{width:10px;height:200px}",
        );
        assert!(
            scrollbar_rects(&cmds).is_empty(),
            "scrollbar-width:none must emit no scrollbar: {cmds:?}"
        );
    }

    #[test]
    fn scrollbar_width_thin_narrows_track() {
        // `scrollbar-width: thin` → 6px track at the right edge (x = 100 - 6).
        let cmds = list(
            "<html><body><div id='d'><div id='c'></div></div></body></html>",
            "body{margin:0} #d{width:100px;height:50px;overflow:scroll;scrollbar-width:thin} \
             #c{width:10px;height:200px}",
        );
        let bars = scrollbar_rects(&cmds);
        assert_eq!(bars.len(), 2, "thin still paints track + thumb: {cmds:?}");
        let track = bars[0].0;
        assert_eq!(track.width, SCROLLBAR_WIDTH_THIN);
        assert_eq!(track.x, 100.0 - SCROLLBAR_WIDTH_THIN);
    }

    #[test]
    fn scrollbar_color_recolors_thumb_and_track() {
        // `scrollbar-color: #ff0000 #0000ff` → thumb red, track blue.
        let red = Rgba { r: 0xff, g: 0, b: 0, a: 0xff };
        let blue = Rgba { r: 0, g: 0, b: 0xff, a: 0xff };
        let cmds = list(
            "<html><body><div id='d'><div id='c'></div></div></body></html>",
            "body{margin:0} \
             #d{width:100px;height:50px;overflow:scroll;scrollbar-color:#ff0000 #0000ff} \
             #c{width:10px;height:200px}",
        );
        // The default-grey filter finds nothing now (custom colors).
        assert!(
            scrollbar_rects(&cmds).is_empty(),
            "default greys must be gone: {cmds:?}"
        );
        let track = cmds.iter().find_map(|c| match c {
            PaintCmd::FillRect { rect, color, .. } if *color == blue => Some(*rect),
            _ => None,
        });
        let thumb = cmds.iter().find_map(|c| match c {
            PaintCmd::FillRect { rect, color, .. } if *color == red => Some(*rect),
            _ => None,
        });
        assert!(track.is_some(), "blue track FillRect expected: {cmds:?}");
        assert!(thumb.is_some(), "red thumb FillRect expected: {cmds:?}");
        // geometry unchanged: 12px track at the right edge.
        assert_eq!(track.unwrap().width, SCROLLBAR_WIDTH);
    }

    #[test]
    fn default_scrollbar_styling_byte_identical() {
        // Byte-identity sentinel: a scroll box with default scrollbar-width/color
        // renders IDENTICALLY to the same box without the properties (M1 greys,12px).
        let html = "<html><body><div id='d'><div id='c'></div></div></body></html>";
        let baseline = list(
            html,
            "body{margin:0} #d{width:100px;height:50px;overflow:scroll} \
             #c{width:10px;height:200px}",
        );
        let explicit = list(
            html,
            "body{margin:0} \
             #d{width:100px;height:50px;overflow:scroll;scrollbar-width:auto} \
             #c{width:10px;height:200px}",
        );
        assert_eq!(
            explicit, baseline,
            "scrollbar-width:auto must be byte-identical to M1 default"
        );
    }

    // E39-M1: gauge rendering. Collect the (rect,color) of every FillRect.
    fn fill_rects(cmds: &[PaintCmd]) -> Vec<(Rect, Rgba)> {
        cmds.iter()
            .filter_map(|c| match c {
                PaintCmd::FillRect { rect, color, .. } => Some((*rect, *color)),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn progress_emits_track_and_half_fill() {
        // E39-M1: <progress value=0.5> → a #e6e6e6 track + a #2680eb fill ~50%.
        let cmds = list(
            "<html><body><progress value=0.5></progress></body></html>",
            "body{margin:0}",
        );
        let fills = fill_rects(&cmds);
        let track = fills
            .iter()
            .find(|(_, c)| *c == GAUGE_TRACK)
            .expect("a gauge track FillRect");
        let fill = fills
            .iter()
            .find(|(_, c)| *c == PROGRESS_FILL)
            .expect("a progress fill FillRect");
        let frac = fill.0.width / track.0.width;
        assert!((frac - 0.5).abs() < 0.01, "fill ≈ 0.5 of track, got {frac}");
    }

    #[test]
    fn progress_indeterminate_emits_track_and_partial_fill() {
        // E39-M1: <progress> with no value → track + a 0.5 indeterminate fill.
        let cmds = list(
            "<html><body><progress></progress></body></html>",
            "body{margin:0}",
        );
        let fills = fill_rects(&cmds);
        let track = fills
            .iter()
            .find(|(_, c)| *c == GAUGE_TRACK)
            .expect("a gauge track FillRect");
        let fill = fills
            .iter()
            .find(|(_, c)| *c == PROGRESS_FILL)
            .expect("an indeterminate progress fill FillRect");
        let frac = fill.0.width / track.0.width;
        assert!(
            (frac - 0.5).abs() < 0.01,
            "indeterminate fill ≈ 0.5 of track, got {frac}"
        );
    }

    // --- E51-M1: accent-color tints the accented form-control fills ---
    const RED: Rgba = Rgba {
        r: 255,
        g: 0,
        b: 0,
        a: 255,
    };

    #[test]
    fn accent_color_tints_checkbox_tick() {
        // A checked checkbox with accent-color:red draws its tick in red,
        // not the default #333333.
        let cmds = list(
            "<html><body><input type='checkbox' checked></body></html>",
            "body{margin:0} input{accent-color:red}",
        );
        assert!(
            cmds.iter().any(|c| matches!(
                c,
                PaintCmd::SvgShape { geom: SvgGeom::Path(_), stroke: Some(SvgPaint::Color(s)), .. }
                    if *s == RED
            )),
            "checked checkbox tick is red: {cmds:?}"
        );
        // No leftover #333333 tick.
        assert!(
            !cmds.iter().any(|c| matches!(
                c,
                PaintCmd::SvgShape { geom: SvgGeom::Path(_), stroke: Some(SvgPaint::Color(s)), .. }
                    if s.r == 0x33 && s.g == 0x33 && s.b == 0x33
            )),
            "no default-colored tick remains: {cmds:?}"
        );
    }

    #[test]
    fn accent_color_default_checkbox_tick_byte_identical() {
        // Without accent-color the tick keeps the UA #333333 (byte-identical).
        let cmds = list(
            "<html><body><input type='checkbox' checked></body></html>",
            "body{margin:0}",
        );
        assert!(
            cmds.iter().any(|c| matches!(
                c,
                PaintCmd::SvgShape { geom: SvgGeom::Path(_), stroke: Some(SvgPaint::Color(s)), .. }
                    if s.r == 0x33 && s.g == 0x33 && s.b == 0x33
            )),
            "default checkbox tick is #333333: {cmds:?}"
        );
    }

    #[test]
    fn accent_color_tints_progress_fill() {
        // <progress value=0.5> with accent-color:red fills red, not #2680eb.
        let cmds = list(
            "<html><body><progress value=0.5></progress></body></html>",
            "body{margin:0} progress{accent-color:red}",
        );
        let fills = fill_rects(&cmds);
        assert!(
            fills.iter().any(|(_, c)| *c == RED),
            "progress fill is red: {fills:?}"
        );
        assert!(
            !fills.iter().any(|(_, c)| *c == PROGRESS_FILL),
            "no default blue fill remains: {fills:?}"
        );
    }

    #[test]
    fn accent_color_auto_progress_byte_identical() {
        // accent-color:auto → the default #2680eb fill (byte-identical to unset).
        let cmds = list(
            "<html><body><progress value=0.5></progress></body></html>",
            "body{margin:0} progress{accent-color:auto}",
        );
        let fills = fill_rects(&cmds);
        assert!(
            fills.iter().any(|(_, c)| *c == PROGRESS_FILL),
            "auto keeps the default blue progress fill: {fills:?}"
        );
    }

    #[test]
    fn meter_emits_track_and_proportional_fill() {
        // E39-M1: <meter value=0.25> → track + a #22aa22 fill ~25%.
        let cmds = list(
            "<html><body><meter value=0.25></meter></body></html>",
            "body{margin:0}",
        );
        let fills = fill_rects(&cmds);
        let track = fills
            .iter()
            .find(|(_, c)| *c == GAUGE_TRACK)
            .expect("a gauge track FillRect");
        let fill = fills
            .iter()
            .find(|(_, c)| *c == METER_FILL)
            .expect("a meter fill FillRect");
        let frac = fill.0.width / track.0.width;
        assert!((frac - 0.25).abs() < 0.01, "fill ≈ 0.25 of track, got {frac}");
    }

    // --- E51-M2: appearance: none strips UA control chrome ---

    #[test]
    fn appearance_none_checkbox_no_tick_chrome() {
        // A checked checkbox with appearance:none + author bg/border renders as a
        // plain box: NO tick polyline, NO UA #767676 box outline.
        let cmds = list(
            "<html><body><input type='checkbox' checked></body></html>",
            "body{margin:0} input{appearance:none;background:red;\
             width:20px;height:20px}",
        );
        // No UA tick.
        assert!(
            !has_stroked_path(&cmds),
            "appearance:none checkbox draws no tick: {cmds:?}"
        );
        // No UA #767676 box outline rect.
        assert!(
            !cmds.iter().any(|c| matches!(
                c,
                PaintCmd::SvgShape { geom: SvgGeom::Rect { .. }, stroke: Some(SvgPaint::Color(s)), .. }
                    if s.r == 0x76 && s.g == 0x76 && s.b == 0x76
            )),
            "appearance:none checkbox draws no UA box outline: {cmds:?}"
        );
        // The author background (red) still paints as a plain box fill.
        assert!(
            fill_rects(&cmds).iter().any(|(_, c)| *c == RED),
            "appearance:none checkbox still paints its author red background: {cmds:?}"
        );
    }

    #[test]
    fn appearance_auto_checkbox_keeps_chrome_byte_identical() {
        // appearance:auto keeps the full UA chrome — byte-identical to a plain
        // checked checkbox (tick + #767676 outline present).
        let auto = list(
            "<html><body><input type='checkbox' checked></body></html>",
            "body{margin:0} input{appearance:auto}",
        );
        let plain = list(
            "<html><body><input type='checkbox' checked></body></html>",
            "body{margin:0}",
        );
        assert_eq!(auto, plain, "appearance:auto is byte-identical to default");
        assert!(has_stroked_path(&auto), "auto keeps the tick: {auto:?}");
    }

    #[test]
    fn appearance_none_select_no_dropdown_triangle() {
        // appearance:none on a <select> suppresses the dropdown-arrow triangle.
        let cmds = list(
            "<html><body><select><option selected>Banana</select></body></html>",
            "body{margin:0} select{appearance:none}",
        );
        assert!(
            !has_filled_path(&cmds),
            "appearance:none select draws no dropdown triangle: {cmds:?}"
        );
        // E116-M2: it keeps its text.
        assert!(cmds.iter().any(|c| matches!(c, PaintCmd::GlyphRun { text, .. } if text == "Banana")));
    }

    #[test]
    fn primitive_gauges_draw_a_bar_and_their_value() {
        // E116-M2: `appearance: none` (or an author background) draws the
        // bar and the value, as Chrome's shadow parts; indeterminate: the bar.
        let gradients = |html: &str, css: &str| {
            let cmds = list(&format!("<html><body>{html}</body></html>"), css);
            let widths = cmds.iter().filter_map(|c| match c {
                PaintCmd::GradientRect { rect, .. } => Some(rect.width),
                _ => None,
            });
            widths.collect::<Vec<_>>()
        };
        let none = "body{margin:0} meter, progress {appearance:none; width:100px}";
        assert_eq!(gradients("<meter value=0.25></meter>", none), [100.0, 25.0]);
        assert_eq!(gradients("<progress value=3 max=4></progress>", none), [100.0, 75.0]);
        assert_eq!(gradients("<progress></progress>", none), [100.0]);
        let author = "body{margin:0} meter {width:100px; border-top-color: red}";
        assert_eq!(gradients("<meter value=0.5></meter>", author).len(), 2);
        assert!(gradients("<meter value=0.5></meter>", "").is_empty(), "native");
    }

    // --- E58-M1: input-type chrome (number spinner / search / date indicator) ---

    /// Count filled #333333 triangle Paths (the spinner/date indicator shapes).
    fn fc_triangle_count(cmds: &[PaintCmd]) -> usize {
        cmds.iter()
            .filter(|c| {
                matches!(
                    c,
                    PaintCmd::SvgShape {
                        geom: SvgGeom::Path(_),
                        fill: Some(SvgPaint::Color(f)),
                        ..
                    } if f.r == 0x33 && f.g == 0x33 && f.b == 0x33
                )
            })
            .count()
    }

    #[test]
    fn number_input_shows_value_and_spinner() {
        let cmds = list(
            "<html><body><input type='number' value='5'></body></html>",
            "body{margin:0}",
        );
        // The value text is painted.
        assert!(
            glyph_color(&cmds, "5").is_some(),
            "expected value '5' glyph: {cmds:?}"
        );
        // Two stacked spinner triangles (up + down).
        assert_eq!(
            fc_triangle_count(&cmds),
            2,
            "number input draws two spinner triangles: {cmds:?}"
        );
    }

    #[test]
    fn date_input_shows_value_and_indicator() {
        let cmds = list(
            "<html><body><input type='date' value='2026-01-01'></body></html>",
            "body{margin:0}",
        );
        assert!(
            glyph_color(&cmds, "2026-01-01").is_some(),
            "expected date value glyph: {cmds:?}"
        );
        // A single picker indicator triangle.
        assert_eq!(
            fc_triangle_count(&cmds),
            1,
            "date input draws one picker indicator: {cmds:?}"
        );
    }

    #[test]
    fn search_input_draws_magnifier_dot() {
        let cmds = list(
            "<html><body><input type='search' value='q'></body></html>",
            "body{margin:0}",
        );
        assert!(
            glyph_color(&cmds, "q").is_some(),
            "expected search value glyph: {cmds:?}"
        );
        // A stroked circle (magnifier dot); no spinner/picker triangles.
        let has_dot = cmds.iter().any(|c| {
            matches!(
                c,
                PaintCmd::SvgShape {
                    geom: SvgGeom::Ellipse { .. },
                    fill: None,
                    stroke: Some(SvgPaint::Color(_)),
                    ..
                }
            )
        });
        assert!(has_dot, "search input draws a magnifier dot: {cmds:?}");
        assert_eq!(
            fc_triangle_count(&cmds),
            0,
            "search input has no spinner/picker triangle: {cmds:?}"
        );
    }

    #[test]
    fn email_input_is_plain_no_chrome() {
        // type=email is a plain text field — identical chrome to plain text.
        let email = list(
            "<html><body><input type='email' value='a@b'></body></html>",
            "body{margin:0}",
        );
        let plain = list(
            "<html><body><input type='text' value='a@b'></body></html>",
            "body{margin:0}",
        );
        assert_eq!(email, plain, "type=email is byte-identical to plain text");
        assert!(
            !cmds_have_svg_shape(&email),
            "email input draws no extra chrome: {email:?}"
        );
    }

    #[test]
    fn appearance_none_number_no_spinner() {
        // appearance:none on a number input strips the spinner chrome.
        let cmds = list(
            "<html><body><input type='number' value='5'></body></html>",
            "body{margin:0} input{appearance:none}",
        );
        assert_eq!(
            fc_triangle_count(&cmds),
            0,
            "appearance:none number draws no spinner: {cmds:?}"
        );
        // The value text still renders (appearance:none keeps content).
        assert!(
            glyph_color(&cmds, "5").is_some(),
            "appearance:none number still shows its value: {cmds:?}"
        );
    }

    /// True if the list has any SvgShape (used to assert "no extra chrome").
    fn cmds_have_svg_shape(cmds: &[PaintCmd]) -> bool {
        cmds.iter()
            .any(|c| matches!(c, PaintCmd::SvgShape { .. }))
    }

    // --- E45-M3: backface-visibility culling ---

    #[test]
    fn backface_hidden_flipped_box_not_painted() {
        // rotateY(180deg) flattens (E45-M2) to Scale(cos180=-1, 1) → det = -1 < 0,
        // so the box's back faces the viewer and backface-visibility:hidden culls
        // it: no FillRect for its green background.
        let cmds = list(
            "<html><body><div id='d'>x</div></body></html>",
            "body{margin:0} #d{width:100px;height:50px;background:#00ff00; \
             transform:rotateY(180deg);backface-visibility:hidden}",
        );
        assert!(
            !cmds
                .iter()
                .any(|c| matches!(c, PaintCmd::FillRect { color, .. } if color.g == 255 && color.r == 0)),
            "flipped backface:hidden box must paint no fill: {cmds:?}"
        );
    }

    #[test]
    fn backface_visible_flipped_box_still_painted() {
        // Same flip but backface-visibility:visible (default): still painted.
        let cmds = list(
            "<html><body><div id='d'>x</div></body></html>",
            "body{margin:0} #d{width:100px;height:50px;background:#00ff00; \
             transform:rotateY(180deg);backface-visibility:visible}",
        );
        assert!(
            cmds
                .iter()
                .any(|c| matches!(c, PaintCmd::FillRect { color, .. } if color.g == 255 && color.r == 0)),
            "backface:visible box must still paint its fill: {cmds:?}"
        );
    }

    #[test]
    fn backface_hidden_front_facing_box_painted() {
        // rotateY(60deg) → Scale(cos60=0.5, 1), det = 0.5 > 0 (front-facing), so
        // even backface-visibility:hidden paints it.
        let cmds = list(
            "<html><body><div id='d'>x</div></body></html>",
            "body{margin:0} #d{width:100px;height:50px;background:#00ff00; \
             transform:rotateY(60deg);backface-visibility:hidden}",
        );
        assert!(
            cmds
                .iter()
                .any(|c| matches!(c, PaintCmd::FillRect { color, .. } if color.g == 255 && color.r == 0)),
            "front-facing backface:hidden box must paint its fill: {cmds:?}"
        );
    }

    #[test]
    fn backface_hidden_no_transform_byte_identical() {
        // Byte-identity sentinel: backface-visibility:hidden without a flipping
        // transform is identical to the untouched box.
        let html = "<html><body><div id='d'>x</div></body></html>";
        let baseline = list(html, "body{margin:0} #d{width:100px;height:50px;background:#00ff00}");
        let hidden = list(
            html,
            "body{margin:0} #d{width:100px;height:50px;background:#00ff00;backface-visibility:hidden}",
        );
        assert_eq!(hidden, baseline, "backface:hidden w/o flip must be byte-identical");
    }

    // E68-M1: border-image fixture — saves a 48x48 `frame.png` and resolves it.
    fn list_with_frame(html: &str, css: &str) -> Vec<PaintCmd> {
        use std::path::PathBuf;
        use std::sync::atomic::{AtomicU32, Ordering};
        static N: AtomicU32 = AtomicU32::new(0);
        let n = N.fetch_add(1, Ordering::Relaxed);
        let dir: PathBuf =
            std::env::temp_dir().join(format!("starfish-bi-{}-{n}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let img = image::RgbaImage::from_pixel(48, 48, image::Rgba([0, 0, 255, 255]));
        img.save(dir.join("frame.png")).unwrap();

        let doc = parse(html);
        let sheet = parse_stylesheet(css);
        let styled = style_tree(&doc, &[sheet]);
        let fonts = FontDb::load().unwrap();
        let mut images = ImageStore::new(
            file_url_from_path(&dir.join("index.html")).unwrap(),
            &LocalLoader,
        );
        images.get("frame.png");
        let root = layout(&doc, &styled, 800.0, &FontMeasurer(&fonts), &images);
        build_display_list(&root, &styled, &fonts, &images, &doc, root.page_extent(&styled, (0.0, 0.0)))
    }

    #[test]
    fn border_image_emits_eight_slice_blits() {
        let cmds = list_with_frame(
            "<html><body><div id='d'>x</div></body></html>",
            "body{margin:0} #d{width:120px;height:80px;border:16px solid #000;\
             border-image-source:url(frame.png);border-image-slice:16}",
        );
        let blits: Vec<(Rect, Rect)> = cmds
            .iter()
            .filter_map(|c| match c {
                PaintCmd::ImageBlit { dest, src, src_crop, .. } if src == "frame.png" => {
                    Some((*dest, *src_crop))
                }
                _ => None,
            })
            .collect();
        assert_eq!(blits.len(), 8, "expected 8 border-image blits: {cmds:?}");
        // Border box is 120+32 x 80+32 = 152 x 112 at origin (0,0) (body margin:0).
        let r = |x: f32, y: f32, w: f32, h: f32| Rect { x, y, width: w, height: h };
        // TL corner: dest (0,0,16,16), src (0,0,16,16).
        assert!(blits.contains(&(r(0.0, 0.0, 16.0, 16.0), r(0.0, 0.0, 16.0, 16.0))));
        // TR corner: dest (152-16,0,16,16), src (48-16,0,16,16).
        assert!(blits.contains(&(r(136.0, 0.0, 16.0, 16.0), r(32.0, 0.0, 16.0, 16.0))));
        // BR corner: dest (136,96,16,16), src (32,32,16,16).
        assert!(blits.contains(&(r(136.0, 96.0, 16.0, 16.0), r(32.0, 32.0, 16.0, 16.0))));
        // Top edge: dest (16,0,120,16), src (16,0,16,16).
        assert!(blits.contains(&(r(16.0, 0.0, 120.0, 16.0), r(16.0, 0.0, 16.0, 16.0))));
        // Left edge: dest (0,16,16,80), src (0,16,16,16).
        assert!(blits.contains(&(r(0.0, 16.0, 16.0, 80.0), r(0.0, 16.0, 16.0, 16.0))));
    }

    #[test]
    fn border_image_unresolvable_source_no_blit() {
        // Source not in the store → no border-image blit; the solid border remains.
        let cmds = list(
            "<html><body><div id='d'>x</div></body></html>",
            "body{margin:0} #d{width:120px;height:80px;border:16px solid #000;\
             border-image-source:url(missing.png);border-image-slice:16}",
        );
        assert!(
            !cmds.iter().any(|c| matches!(c, PaintCmd::ImageBlit { .. })),
            "unresolvable border-image must emit no blit: {cmds:?}"
        );
    }

    #[test]
    fn border_image_repeat_tiles_top_edge() {
        // E68-M2: `border-image-repeat: repeat` on a wide top edge tiles the
        // slice → MORE than one blit for the top edge (vs 1 for stretch).
        let cmds = list_with_frame(
            "<html><body><div id='d'>x</div></body></html>",
            "body{margin:0} #d{width:240px;height:60px;border:16px solid #000;\
             border-image-source:url(frame.png);border-image-slice:16;\
             border-image-repeat:repeat}",
        );
        // Top edge dest band: y in [0,16), x in [16, 224). Count blits there.
        let top_blits = cmds
            .iter()
            .filter(|c| match c {
                PaintCmd::ImageBlit { dest, src, .. } if src == "frame.png" => {
                    dest.y == 0.0 && dest.x >= 16.0 && dest.x < 224.0 && dest.height == 16.0
                }
                _ => false,
            })
            .count();
        assert!(top_blits > 1, "repeat should tile the top edge: {top_blits} blits");
    }

    #[test]
    fn border_image_fill_emits_center_blit() {
        // E68-M2: `... fill` emits a center blit covering the inner box.
        let cmds = list_with_frame(
            "<html><body><div id='d'>x</div></body></html>",
            "body{margin:0} #d{width:120px;height:80px;border:16px solid #000;\
             border-image-source:url(frame.png);border-image-slice:16 fill}",
        );
        // Inner box: dest (16,16,120,80), src center (16,16,16,16).
        let r = |x: f32, y: f32, w: f32, h: f32| Rect { x, y, width: w, height: h };
        let has_center = cmds.iter().any(|c| matches!(
            c,
            PaintCmd::ImageBlit { dest, src, src_crop, .. }
                if src == "frame.png"
                    && *dest == r(16.0, 16.0, 120.0, 80.0)
                    && *src_crop == r(16.0, 16.0, 16.0, 16.0)
        ));
        assert!(has_center, "fill should emit a center blit: {cmds:?}");
    }

    #[test]
    fn border_image_width_overrides_corner_thickness() {
        // E68-M2: `border-image-width: 8` (number, 8× would be huge; use a value
        // that differs from the 16px border) → corner dest thickness = the
        // border-image-width, NOT the actual border width. Default repeat=stretch
        // still emits exactly 8 slice blits (M1 regression).
        let cmds = list_with_frame(
            "<html><body><div id='d'>x</div></body></html>",
            "body{margin:0} #d{width:200px;height:120px;border:16px solid #000;\
             border-image-source:url(frame.png);border-image-slice:16;\
             border-image-width:8px}",
        );
        let blits: Vec<Rect> = cmds
            .iter()
            .filter_map(|c| match c {
                PaintCmd::ImageBlit { dest, src, .. } if src == "frame.png" => Some(*dest),
                _ => None,
            })
            .collect();
        assert_eq!(blits.len(), 8, "stretch should emit 8 blits: {cmds:?}");
        // TL corner dest must be 8x8 (the border-image-width), not 16x16.
        let r = |x: f32, y: f32, w: f32, h: f32| Rect { x, y, width: w, height: h };
        assert!(
            blits.contains(&r(0.0, 0.0, 8.0, 8.0)),
            "TL corner should be 8x8 per border-image-width: {blits:?}"
        );
    }

    #[test]
    fn border_image_default_repeat_width_byte_identical_to_m1() {
        // Default repeat (stretch) + default width (1) + no fill must match the
        // M1 path exactly: the same 8 blits as the M1 8-slice test.
        let cmds = list_with_frame(
            "<html><body><div id='d'>x</div></body></html>",
            "body{margin:0} #d{width:120px;height:80px;border:16px solid #000;\
             border-image-source:url(frame.png);border-image-slice:16}",
        );
        let blits: Vec<(Rect, Rect)> = cmds
            .iter()
            .filter_map(|c| match c {
                PaintCmd::ImageBlit { dest, src, src_crop, .. } if src == "frame.png" => {
                    Some((*dest, *src_crop))
                }
                _ => None,
            })
            .collect();
        assert_eq!(blits.len(), 8, "default border-image must emit 8 blits");
        let r = |x: f32, y: f32, w: f32, h: f32| Rect { x, y, width: w, height: h };
        // Same anchors the M1 test asserts.
        assert!(blits.contains(&(r(0.0, 0.0, 16.0, 16.0), r(0.0, 0.0, 16.0, 16.0))));
        assert!(blits.contains(&(r(16.0, 0.0, 120.0, 16.0), r(16.0, 0.0, 16.0, 16.0))));
        assert!(blits.contains(&(r(0.0, 16.0, 16.0, 80.0), r(0.0, 16.0, 16.0, 16.0))));
    }

    #[test]
    fn no_border_image_byte_identical() {
        // A plain solid border with NO border-image emits no ImageBlit and is
        // byte-identical to the untouched box.
        let html = "<html><body><div id='d'>x</div></body></html>";
        let baseline = list(html, "body{margin:0} #d{width:120px;height:80px;border:16px solid #000}");
        assert!(
            !baseline.iter().any(|c| matches!(c, PaintCmd::ImageBlit { .. })),
            "plain solid border must emit no ImageBlit"
        );
    }

    // E68-M3: a gradient source paints a gradient frame (GradientRect fills), not
    // ImageBlits.
    #[test]
    fn border_image_gradient_source_emits_gradient_fills() {
        let cmds = list(
            "<html><body><div id='d'>x</div></body></html>",
            "body{margin:0} #d{width:120px;height:80px;border:16px solid #000;\
             border-image-source:linear-gradient(45deg, red, blue)}",
        );
        let grads = cmds
            .iter()
            .filter(|c| matches!(c, PaintCmd::GradientPart { .. }))
            .count();
        // Slices of 100%, the initial ones, leave nothing for the sides.
        assert_eq!(grads, 4, "{cmds:?}");
        assert!(
            !cmds.iter().any(|c| matches!(c, PaintCmd::ImageBlit { .. })),
            "gradient source must not emit ImageBlits: {cmds:?}"
        );
    }

    // E68-M3: `border-image-outset` shifts the painted border-image rectangle
    // outward — the TL corner blit's dest origin moves to (x-10, y-10).
    #[test]
    fn border_image_outset_shifts_rectangle() {
        let cmds = list_with_frame(
            "<html><body><div id='d'>x</div></body></html>",
            "body{margin:0} #d{width:120px;height:80px;border:16px solid #000;\
             border-image-source:url(frame.png);border-image-slice:16;\
             border-image-outset:10px}",
        );
        // Border box is at (0,0); outset 10 → outer origin (-10,-10). TL corner
        // dest is 16x16 at (-10,-10).
        let r = |x: f32, y: f32, w: f32, h: f32| Rect { x, y, width: w, height: h };
        let has_tl = cmds.iter().any(|c| matches!(
            c,
            PaintCmd::ImageBlit { dest, src, .. }
                if src == "frame.png" && *dest == r(-10.0, -10.0, 16.0, 16.0)
        ));
        assert!(has_tl, "outset should shift the TL corner to (-10,-10): {cmds:?}");
    }

    /// `super::compose_transform` of a box that stays in the plane.
    fn compose_transform(style: &ComputedStyle, bb: &Rect) -> [f32; 6] {
        match super::compose_transform(style, bb) {
            Map::Flat(m) => m,
            m => panic!("{m:?}"),
        }
    }

    // E69-M1: CSS Motion Path. The box center is placed at the point
    // offset-distance along the path; the layer transform's translate moves it.
    #[test]
    fn offset_path_midpoint_translate() {
        use starfish_style::{LengthPct, OffsetAnchor, OffsetPath, OffsetPathValue, OffsetRotate};
        // 40x20 box; path is a horizontal line 0..200; distance 50% → midpoint
        // (100, 0). `offset_path_place` returns that ABSOLUTE target; the caller
        // then moves the (auto = center) anchor there → translate (100-20, 0-10).
        // Tangent of the horizontal segment is 0, so default `auto` adds no rot.
        let bb = Rect { x: 0.0, y: 0.0, width: 40.0, height: 20.0 };
        let o = OffsetPath {
            path: OffsetPathValue::Path("M0,0 L200,0".to_string()),
            distance: LengthPct::Percent(50.0),
            rotate: OffsetRotate::Auto(0.0),
            anchor: OffsetAnchor::Auto,
        };
        let (tx, ty, tangent) = offset_path_place(&o, &bb).expect("a placement");
        assert!((tx - 100.0).abs() < 1.0, "target x ≈ 100, got {tx}");
        assert!(ty.abs() < 1.0, "target y ≈ 0, got {ty}");
        assert!(tangent.abs() < 1e-4, "horizontal tangent ≈ 0, got {tangent}");

        // Composed matrix (no transform) → identity rotation/scale + that translate.
        let mut style = ComputedStyle::initial();
        style.offset = Some(Box::new(o));
        let m = compose_transform(&style, &bb);
        assert!(
            (m[0] - 1.0).abs() < 1e-4
                && m[1].abs() < 1e-4
                && m[2].abs() < 1e-4
                && (m[3] - 1.0).abs() < 1e-4,
            "tangent-0 auto → identity rotation, got {m:?}"
        );
        assert!((m[4] - 80.0).abs() < 1.0, "tx ≈ 80, got {}", m[4]);
        assert!((m[5] - (-10.0)).abs() < 1.0, "ty ≈ -10, got {}", m[5]);
    }

    // E69-M2: `offset-rotate:auto` rotates the box to the path tangent. A
    // diagonal path M0,0 L100,100 has tangent 45° → the composed matrix has a
    // 45° rotation (sx≈cos45, ky≈sin45). `offset-rotate:0deg` (Fixed) on the same
    // path keeps the box axis-aligned (pure translate, identity rotation).
    #[test]
    fn offset_rotate_auto_follows_tangent() {
        use starfish_style::{LengthPct, OffsetAnchor, OffsetPath, OffsetPathValue, OffsetRotate};
        let bb = Rect { x: 0.0, y: 0.0, width: 40.0, height: 20.0 };
        let path = OffsetPathValue::Path("M0,0 L100,100".to_string());
        let c45 = std::f32::consts::FRAC_1_SQRT_2; // cos45 = sin45

        // auto → tangent 45°.
        let mut style = ComputedStyle::initial();
        style.offset = Some(Box::new(OffsetPath {
            path: path.clone(),
            distance: LengthPct::Percent(50.0),
            rotate: OffsetRotate::Auto(0.0),
            anchor: OffsetAnchor::Auto,
        }));
        let m = compose_transform(&style, &bb);
        assert!((m[0] - c45).abs() < 1e-3, "sx ≈ cos45, got {}", m[0]);
        assert!((m[1] - c45).abs() < 1e-3, "ky ≈ sin45, got {}", m[1]);

        // Fixed 0deg → no rotation (identity), same path.
        let mut style2 = ComputedStyle::initial();
        style2.offset = Some(Box::new(OffsetPath {
            path,
            distance: LengthPct::Percent(50.0),
            rotate: OffsetRotate::Fixed(0.0),
            anchor: OffsetAnchor::Auto,
        }));
        let m2 = compose_transform(&style2, &bb);
        assert!(
            (m2[0] - 1.0).abs() < 1e-4
                && m2[1].abs() < 1e-4
                && m2[2].abs() < 1e-4
                && (m2[3] - 1.0).abs() < 1e-4,
            "Fixed(0) → identity rotation, got {m2:?}"
        );
    }

    #[test]
    fn offset_path_none_byte_identical_compose() {
        // No offset → compose_transform with only `transform` is unchanged.
        let bb = Rect { x: 0.0, y: 0.0, width: 40.0, height: 20.0 };
        let mut style = ComputedStyle::initial();
        style.transform = vec![starfish_style::TransformFn::Translate(LengthPct::Px(5.0), LengthPct::Px(7.0))];
        let baseline = compose_transform(&style, &bb);
        // Adding offset:None must not change anything.
        assert!(style.offset.is_none());
        let again = compose_transform(&style, &bb);
        assert_eq!(baseline, again);
        assert!((baseline[4] - 5.0).abs() < 1e-4 && (baseline[5] - 7.0).abs() < 1e-4);
    }

    // E69-M3: `offset-path: ray(90deg); offset-distance: 50px` moves the box
    // center +50px in x (right), ~0 in y, matching the gradient-angle convention
    // (90deg = right). The composed matrix translate carries that delta.
    #[test]
    fn offset_ray_moves_in_angle_direction() {
        use starfish_style::{LengthPct, OffsetAnchor, OffsetPath, OffsetPathValue, OffsetRotate};
        let bb = Rect { x: 0.0, y: 0.0, width: 40.0, height: 20.0 };
        let mut style = ComputedStyle::initial();
        style.offset = Some(Box::new(OffsetPath {
            path: OffsetPathValue::Ray {
                angle: std::f32::consts::FRAC_PI_2, // 90deg
            },
            distance: LengthPct::Px(50.0),
            // Fixed(0) keeps the box axis-aligned so the translate is isolated.
            rotate: OffsetRotate::Fixed(0.0),
            anchor: OffsetAnchor::Auto,
        }));
        let m = compose_transform(&style, &bb);
        // center (20,10) → target (70,10); auto anchor = center → translate (50,0).
        assert!((m[4] - 50.0).abs() < 1.0, "ray(90deg) tx ≈ +50, got {}", m[4]);
        assert!(m[5].abs() < 1.0, "ray(90deg) ty ≈ 0, got {}", m[5]);

        // ray(0deg) = up → -y.
        if let Some(o) = style.offset.as_mut() {
            o.path = OffsetPathValue::Ray { angle: 0.0 };
        }
        let mup = compose_transform(&style, &bb);
        assert!(mup[4].abs() < 1.0, "ray(0deg) tx ≈ 0, got {}", mup[4]);
        assert!((mup[5] + 50.0).abs() < 1.0, "ray(0deg) ty ≈ -50, got {}", mup[5]);
    }

    // E69-M3: `offset-anchor: left top` places the box TOP-LEFT (0,0) on the path
    // point instead of the center; the composed translate differs from the auto
    // (center) anchor by exactly (bb.width/2, bb.height/2).
    #[test]
    fn offset_anchor_shifts_placed_point() {
        use starfish_style::{LengthPct, OffsetAnchor, OffsetPath, OffsetPathValue, OffsetRotate};
        let bb = Rect { x: 0.0, y: 0.0, width: 40.0, height: 20.0 };
        let mk = |anchor| OffsetPath {
            path: OffsetPathValue::Path("M0,0 L200,0".to_string()),
            distance: LengthPct::Percent(50.0), // midpoint (100,0)
            rotate: OffsetRotate::Fixed(0.0),    // no rotation → isolate translate
            anchor,
        };
        let mut s_center = ComputedStyle::initial();
        s_center.offset = Some(Box::new(mk(OffsetAnchor::Auto)));
        let mc = compose_transform(&s_center, &bb);

        let mut s_tl = ComputedStyle::initial();
        s_tl.offset = Some(Box::new(mk(OffsetAnchor::Position(
            LengthPct::Percent(0.0),
            LengthPct::Percent(0.0),
        ))));
        let mtl = compose_transform(&s_tl, &bb);

        // top-left anchor at (0,0) lands on (100,0) → translate (100,0).
        assert!((mtl[4] - 100.0).abs() < 1.0, "left-top tx ≈ 100, got {}", mtl[4]);
        assert!(mtl[5].abs() < 1.0, "left-top ty ≈ 0, got {}", mtl[5]);
        // Differs from center anchor by (width/2, height/2) = (20,10).
        assert!((mtl[4] - mc[4] - 20.0).abs() < 1e-3, "Δtx = 20, got {}", mtl[4] - mc[4]);
        assert!((mtl[5] - mc[5] - 10.0).abs() < 1e-3, "Δty = 10, got {}", mtl[5] - mc[5]);
    }

    // E69-M3: a `circle()` offset-path samples the circle perimeter; distance 0
    // and 50% land on opposite sides of the circle (a diameter apart).
    #[test]
    fn offset_shape_circle_rides_perimeter() {
        use starfish_style::{ClipRadius, ClipShape, LengthPct, OffsetAnchor, OffsetPath, OffsetPathValue, OffsetRotate};
        let bb = Rect { x: 0.0, y: 0.0, width: 100.0, height: 100.0 };
        let shape = ClipShape::Circle {
            r: ClipRadius::Length(LengthPct::Px(40.0)),
            cx: LengthPct::Percent(50.0),
            cy: LengthPct::Percent(50.0),
        };
        let place = |d| {
            offset_path_place(
                &OffsetPath {
                    path: OffsetPathValue::Shape(shape.clone()),
                    distance: d,
                    rotate: OffsetRotate::Auto(0.0),
                    anchor: OffsetAnchor::Auto,
                },
                &bb,
            )
            .expect("a placement")
        };
        let (x0, y0, _) = place(LengthPct::Percent(0.0));
        let (x50, y50, _) = place(LengthPct::Percent(50.0));
        // Both on a circle of radius 40 centered at (50,50).
        let r0 = (x0 - 50.0).hypot(y0 - 50.0);
        let r50 = (x50 - 50.0).hypot(y50 - 50.0);
        assert!((r0 - 40.0).abs() < 1.0, "start on r=40, got {r0}");
        assert!((r50 - 40.0).abs() < 1.0, "half on r=40, got {r50}");
        // Half-way around a closed circle ≈ diametrically opposite the start.
        assert!((x50 - (100.0 - x0)).abs() < 2.0 && (y50 - (100.0 - y0)).abs() < 2.0,
            "50% is opposite 0%: start ({x0},{y0}) half ({x50},{y50})");
    }

    // E70-M2: `clip-path` resolves the shape against the named <geometry-box>.
    #[test]
    fn clip_path_geometry_box_reference_rect() {
        let html = "<div id=t></div>";
        let clip_rect = |css: &str| -> Rect {
            let cmds = list(html, css);
            cmds.iter()
                .find_map(|c| match c {
                    PaintCmd::PushClipPath { border_box, .. } => Some(*border_box),
                    _ => None,
                })
                .expect("a PushClipPath")
        };
        let base = "#t { display:block; width:100px; height:100px; padding:20px; \
            border:10px solid black; background:red; ";
        // content-box: 100x100 content area (smaller than border box).
        let content = clip_rect(&format!("{base}clip-path: inset(0) content-box }}"));
        assert!((content.width - 100.0).abs() < 0.5 && (content.height - 100.0).abs() < 0.5,
            "content box 100x100, got {content:?}");
        // border-box (explicit): content(100) + 2*padding(20) + 2*border(10) = 160.
        let border = clip_rect(&format!("{base}clip-path: inset(0) border-box }}"));
        assert!((border.width - 160.0).abs() < 0.5 && (border.height - 160.0).abs() < 0.5,
            "border box 160x160, got {border:?}");
        // No keyword → defaults to border-box, byte-identical to explicit border-box.
        let dflt = clip_rect(&format!("{base}clip-path: inset(0) }}"));
        assert_eq!(dflt, border, "default == explicit border-box");
        // Box-only `padding-box` synthesizes an inset(0) at the padding-box rect:
        // content(100) + 2*padding(20) = 140.
        let pad = list(html, &format!("{base}clip-path: padding-box }}"));
        let (shape, rect) = pad
            .iter()
            .find_map(|c| match c {
                PaintCmd::PushClipPath { shape, border_box } => Some((shape.clone(), *border_box)),
                _ => None,
            })
            .expect("a PushClipPath");
        assert!(matches!(shape, ClipShape::Inset { .. }), "box-only synthesizes inset, got {shape:?}");
        assert!((rect.width - 140.0).abs() < 0.5 && (rect.height - 140.0).abs() < 0.5,
            "padding box 140x140, got {rect:?}");
    }
}

#[cfg(test)]
mod e91_tests {
    use super::*;
    use crate::font::FontMeasurer;
    use starfish_css::parse_stylesheet;
    use starfish_html::parse;
    use starfish_layout::layout;
    use starfish_net::{file_url_from_path, LocalLoader};
    use starfish_style::style_tree;

    /// Display list of `html` with `files` written beside it (decoded up front);
    /// a 2×2 opaque `px.png` is always available.
    fn list(html: &str, files: &[(&str, &[u8])]) -> Vec<PaintCmd> {
        use std::sync::atomic::{AtomicU32, Ordering};
        static N: AtomicU32 = AtomicU32::new(0);
        let n = N.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("starfish-e91-{}-{n}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        image::RgbaImage::from_pixel(2, 2, image::Rgba([0, 255, 0, 255]))
            .save(dir.join("px.png"))
            .unwrap();
        for (name, bytes) in files {
            std::fs::write(dir.join(name), bytes).unwrap();
        }
        let doc = parse(html);
        let styled = style_tree(&doc, &[parse_stylesheet("body{margin:0}")]);
        let fonts = FontDb::load().unwrap();
        let base = file_url_from_path(&dir.join("index.html")).unwrap();
        let mut images = ImageStore::new(base, &LocalLoader);
        images.get("px.png");
        for (name, _) in files {
            images.get(name);
        }
        let root = layout(&doc, &styled, 800.0, &FontMeasurer(&fonts), &images);
        build_display_list(&root, &styled, &fonts, &images, &doc, root.page_extent(&styled, (0.0, 0.0)))
    }

    fn pos(cmds: &[PaintCmd], f: impl Fn(&PaintCmd) -> bool) -> usize {
        cmds.iter()
            .position(f)
            .unwrap_or_else(|| panic!("not found: {cmds:?}"))
    }

    fn is_blit(c: &PaintCmd) -> bool {
        matches!(c, PaintCmd::ImageBlit { .. })
    }

    fn is_blue(c: &PaintCmd) -> bool {
        matches!(c, PaintCmd::FillRect { color, .. } if color.b == 255 && color.r == 0 && color.g == 0)
    }

    fn svg_transform_of(cmds: &[PaintCmd]) -> [f32; 6] {
        cmds.iter()
            .find_map(|c| match c {
                PaintCmd::SvgShape { transform, .. } => Some(*transform),
                _ => None,
            })
            .expect("svg shape")
    }

    const LOGO: &[u8] =
        b"<svg width='144' height='144'><rect width='144' height='144' fill='red'/></svg>";

    #[test]
    fn viewboxless_svg_img_scales_to_its_box() {
        let cmds = list(
            "<body><img src='l.svg' style='width:80px;height:80px'></body>",
            &[("l.svg", LOGO)],
        );
        // The whole 144×144 drawing maps onto the 80×80 box: scale 80/144, no offset.
        let t = svg_transform_of(&cmds);
        let s = 80.0 / 144.0;
        assert!((t[0] - s).abs() < 1e-4 && (t[3] - s).abs() < 1e-4, "{t:?}");
        assert!(t[4].abs() < 1e-3 && t[5].abs() < 1e-3, "{t:?}");
    }

    #[test]
    fn viewboxless_svg_img_unscaled_keeps_intrinsic_size() {
        let cmds = list("<body><img src='l.svg'></body>", &[("l.svg", LOGO)]);
        let t = svg_transform_of(&cmds);
        assert!(
            (t[0] - 1.0).abs() < 1e-4 && (t[3] - 1.0).abs() < 1e-4,
            "{t:?}"
        );
    }

    #[test]
    fn negative_z_abs_img_paints_under_inflow_content() {
        let cmds = list(
            "<body><div style='position:relative'>\
             <div style='background:#0000ff;height:20px'></div>\
             <img src='px.png' style='position:absolute;z-index:-1;left:0;top:0;width:40px;height:40px'>\
             </div></body>",
            &[],
        );
        assert!(pos(&cmds, is_blit) < pos(&cmds, is_blue));
    }

    #[test]
    fn positive_z_abs_img_paints_over_later_positioned_sibling() {
        let cmds = list(
            "<body><img src='px.png' style='position:absolute;z-index:1;left:0;top:0;width:40px;height:40px'>\
             <div style='position:relative;background:#0000ff;height:20px'></div></body>",
            &[],
        );
        assert!(pos(&cmds, is_blit) > pos(&cmds, is_blue));
    }

    #[test]
    fn list_image_marker_does_not_take_positioned_li_role() {
        // The marker image borrows the `<li>`'s style ref; as a positioned box it
        // would re-apply the li's opacity layer.
        let cmds = list(
            "<body><ul><li style='position:relative;opacity:.5;list-style-image:url(px.png)'>a</li></ul></body>",
            &[],
        );
        let layers = cmds
            .iter()
            .filter(|c| matches!(c, PaintCmd::PushLayer { .. }))
            .count();
        assert_eq!(layers, 1, "{cmds:?}");
        assert_eq!(cmds.iter().filter(|c| is_blit(c)).count(), 1);
    }
}

#[cfg(test)]
mod e92_tests {
    use super::*;
    use crate::font::FontMeasurer;
    use starfish_css::parse_stylesheet;
    use starfish_html::parse;
    use starfish_layout::layout;
    use starfish_net::{file_url_from_path, LocalLoader};
    use starfish_style::style_tree;

    /// Display list of `html` beside a decoded 2×2 `px.png` and a red `c.svg`.
    fn list(html: &str) -> Vec<PaintCmd> {
        use std::sync::atomic::{AtomicU32, Ordering};
        static N: AtomicU32 = AtomicU32::new(0);
        let n = N.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("starfish-e92-{}-{n}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        image::RgbaImage::from_pixel(2, 2, image::Rgba([0, 255, 0, 255]))
            .save(dir.join("px.png"))
            .unwrap();
        std::fs::write(
            dir.join("c.svg"),
            "<svg xmlns='http://www.w3.org/2000/svg' width='100' height='100'>\
             <rect width='100' height='100' fill='#c33'/></svg>",
        )
        .unwrap();
        let doc = parse(html);
        let styled = style_tree(&doc, &[parse_stylesheet("body{margin:0}")]);
        let fonts = FontDb::load().unwrap();
        let base = file_url_from_path(&dir.join("index.html")).unwrap();
        let mut images = ImageStore::new(base, &LocalLoader);
        images.get("px.png");
        images.get("c.svg");
        let root = layout(&doc, &styled, 800.0, &FontMeasurer(&fonts), &images);
        build_display_list(&root, &styled, &fonts, &images, &doc, root.page_extent(&styled, (0.0, 0.0)))
    }

    fn pos(cmds: &[PaintCmd], f: impl Fn(&PaintCmd) -> bool) -> usize {
        cmds.iter()
            .position(f)
            .unwrap_or_else(|| panic!("not found: {cmds:?}"))
    }

    fn blit_dest(cmds: &[PaintCmd]) -> Rect {
        cmds.iter()
            .find_map(|c| match c {
                PaintCmd::ImageBlit { dest, .. } => Some(*dest),
                _ => None,
            })
            .expect("blit")
    }

    fn fill_of(cmds: &[PaintCmd], rgb: (u8, u8, u8)) -> Vec<Rect> {
        cmds.iter()
            .filter_map(|c| match c {
                PaintCmd::FillRect { rect, color, .. } if (color.r, color.g, color.b) == rgb => {
                    Some(*rect)
                }
                _ => None,
            })
            .collect()
    }

    #[test]
    fn framed_img_paints_background_border_and_inset_image() {
        let cmds = list(
            "<body><img src=px.png style='width:40px;height:40px;border:3px solid #0000ff;\
             padding:5px;background:#ffff00;box-shadow:2px 2px #000'></body>",
        );
        let img = blit_dest(&cmds);
        assert_eq!((img.width, img.height), (40.0, 40.0));
        // The yellow background fills the 56×56 border box under the image…
        let bg = fill_of(&cmds, (255, 255, 0));
        assert_eq!(bg.len(), 1, "{cmds:?}");
        assert_eq!((bg[0].width, bg[0].height), (56.0, 56.0));
        assert_eq!((img.x - bg[0].x, img.y - bg[0].y), (8.0, 8.0));
        // …framed by four 3 px blue sides, all before the image.
        let blue = fill_of(&cmds, (0, 0, 255));
        assert_eq!(blue.len(), 4, "{blue:?}");
        assert!(blue
            .iter()
            .any(|r| r.height == 3.0 && r.width == 56.0 && r.y == bg[0].y));
        let blit = pos(&cmds, |c| matches!(c, PaintCmd::ImageBlit { .. }));
        let first_bg = pos(
            &cmds,
            |c| matches!(c, PaintCmd::FillRect { color, .. } if color.b == 0 && color.r == 255),
        );
        assert!(first_bg < blit);
        assert!(
            cmds.iter().any(|c| matches!(c, PaintCmd::BoxShadow { .. })),
            "{cmds:?}"
        );
    }

    #[test]
    fn round_img_is_clipped_to_a_circle() {
        for src in ["px.png", "c.svg"] {
            let cmds = list(&format!(
                "<body><img src={src} style='width:40px;height:40px;border-radius:50%'></body>"
            ));
            let push = pos(&cmds, |c| matches!(c, PaintCmd::PushClip { .. }));
            let PaintCmd::PushClip { rect, radius } = &cmds[push] else {
                unreachable!()
            };
            assert_eq!(
                (rect.width, rect.height, *radius),
                (40.0, 40.0, Radii::from([20.0; 4])),
                "{src}"
            );
            let content = pos(&cmds, |c| {
                matches!(c, PaintCmd::ImageBlit { .. } | PaintCmd::SvgShape { .. })
            });
            let pop = pos(&cmds, |c| matches!(c, PaintCmd::PopClip));
            assert!(push < content && content < pop, "{src}: {cmds:?}");
        }
    }

    #[test]
    fn round_framed_img_clips_at_the_content_edge() {
        let cmds = list(
            "<body><img src=px.png style='width:40px;height:40px;border:3px solid #0000ff;\
             padding:5px;border-radius:50%'></body>",
        );
        // 50 % of 56 = 28; the content edge is 8 px further in.
        let ring = cmds.iter().find_map(|c| match c {
            PaintCmd::FillRing { outer_radius, .. } => Some(*outer_radius),
            _ => None,
        });
        assert_eq!(ring, Some(Radii::from([28.0; 4])));
        let clip = cmds.iter().find_map(|c| match c {
            PaintCmd::PushClip { rect, radius } => Some((*rect, *radius)),
            _ => None,
        });
        let (rect, radius) = clip.expect("clip");
        assert_eq!((rect.width, radius), (40.0, Radii::from([20.0; 4])));
    }

    #[test]
    fn plain_img_emits_only_the_image() {
        let cmds = list("<body><img src=px.png style='width:40px;height:40px'></body>");
        assert!(
            cmds.iter().all(|c| matches!(c, PaintCmd::ImageBlit { .. })),
            "{cmds:?}"
        );
    }
}

#[cfg(test)]
mod e93_tests {
    use super::*;
    use crate::font::FontMeasurer;
    use starfish_css::parse_stylesheet;
    use starfish_html::parse;
    use starfish_layout::layout;
    use starfish_net::{file_url_from_path, LocalLoader};
    use starfish_style::style_tree;

    /// Display list of `html` beside a decoded 10×10 `t.png`.
    fn list(html: &str) -> Vec<PaintCmd> {
        use std::sync::atomic::{AtomicU32, Ordering};
        static N: AtomicU32 = AtomicU32::new(0);
        let n = N.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("starfish-e93-{}-{n}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        image::RgbaImage::from_pixel(10, 10, image::Rgba([0, 0, 255, 255]))
            .save(dir.join("t.png"))
            .unwrap();
        let doc = parse(html);
        let styled = style_tree(&doc, &[parse_stylesheet("body{margin:0}")]);
        let fonts = FontDb::load().unwrap();
        let base = file_url_from_path(&dir.join("index.html")).unwrap();
        let mut images = ImageStore::new(base, &LocalLoader);
        images.get("t.png");
        let root = layout(&doc, &styled, 800.0, &FontMeasurer(&fonts), &images);
        build_display_list(&root, &styled, &fonts, &images, &doc, root.page_extent(&styled, (0.0, 0.0)))
    }

    fn blits(cmds: &[PaintCmd]) -> Vec<Rect> {
        cmds.iter()
            .filter_map(|c| match c {
                PaintCmd::ImageBlit { dest, .. } => Some(*dest),
                _ => None,
            })
            .collect()
    }

    fn near(a: f32, b: f32) -> bool {
        (a - b).abs() < 1e-3
    }

    /// E93-M5: `space` places the tiles that fit whole, the first and last
    /// touching the area's edges; an axis with room for fewer than two places
    /// one tile by `background-position`.
    #[test]
    fn bg_repeat_space_spreads_whole_tiles() {
        for css in [
            "background-image:url(t.png);background-repeat:space",
            "background-image:url(t.png);background-repeat:space space",
            "background:url(t.png) space",
        ] {
            let html = format!("<div style='width:45px;height:25px;{css}'></div>");
            let bs = blits(&list(&html));
            // x: 4 tiles, gap 5/3; y: 2 tiles, gap 5.
            assert_eq!(bs.len(), 8, "{css}: {bs:?}");
            let step = 10.0 + 5.0 / 3.0;
            for (i, b) in bs.iter().enumerate() {
                let (col, row) = (i % 4, i / 4);
                assert!(near(b.x, col as f32 * step), "{css}: {bs:?}");
                assert!(near(b.y, row as f32 * 15.0), "{css}: {bs:?}");
                assert!(near(b.width, 10.0) && near(b.height, 10.0), "{css}: {bs:?}");
            }
        }
        // 15px tall: one row, at `background-position` (here centred).
        let bs = blits(&list(
            "<div style='width:45px;height:15px;background:url(t.png) 0 50% space'></div>",
        ));
        assert_eq!(bs.len(), 4, "{bs:?}");
        assert!(bs.iter().all(|b| near(b.y, 2.5)), "{bs:?}");
    }

    /// E93-M5: `round` rescales the tile so a whole number fit each axis.
    #[test]
    fn bg_repeat_round_rescales_tiles() {
        for css in [
            "background-image:url(t.png);background-repeat:round",
            "background:url(t.png) round round",
        ] {
            let html = format!("<div style='width:44px;height:26px;{css}'></div>");
            let bs = blits(&list(&html));
            // 44/10 → 4 tiles of 11; 26/10 → 3 tiles of 26/3.
            assert_eq!(bs.len(), 12, "{css}: {bs:?}");
            let th = 26.0 / 3.0;
            for (i, b) in bs.iter().enumerate() {
                let (col, row) = (i % 4, i / 4);
                assert!(near(b.x, col as f32 * 11.0), "{css}: {bs:?}");
                assert!(near(b.y, row as f32 * th), "{css}: {bs:?}");
                assert!(near(b.width, 11.0) && near(b.height, th), "{css}: {bs:?}");
            }
        }
    }

    /// E93-M5: the embed placeholder's grey outline is dropped under a CSS
    /// border (and kept without one).
    #[test]
    fn embed_outline_skipped_under_css_border() {
        let grey = |cmds: &[PaintCmd]| {
            cmds.iter()
                .filter(|c| {
                    matches!(c, PaintCmd::FillRect { color, .. }
                        if (color.r, color.g, color.b) == (0x80, 0x80, 0x80))
                })
                .count()
        };
        // E99-M2: `<embed>` (an `<iframe>` paints its document, no placeholder).
        let plain = list("<embed src='p.html' width='200' height='100'>");
        assert_eq!(grey(&plain), 4, "{plain:?}");
        let bordered =
            list("<embed src='p.html' width='200' height='100' style='border:2px solid red'>");
        assert_eq!(grey(&bordered), 0, "{bordered:?}");
        assert!(
            bordered
                .iter()
                .any(|c| matches!(c, PaintCmd::GlyphRun { text, .. } if text == "p.html")),
            "label kept: {bordered:?}"
        );
    }

    /// E93-M7: a two-line block paints its shadow and translucent background
    /// once (its line boxes share its style ref and used to repeat both).
    #[test]
    fn line_boxes_do_not_repaint_the_element_box() {
        let cmds = list(
            "<div style='width:60px;background:rgba(255,0,0,.3);\
             box-shadow:0 4px 8px #000'>one two three four</div>",
        );
        let fills = cmds
            .iter()
            .filter(|c| matches!(c, PaintCmd::FillRect { color, .. } if color.a == 77))
            .count();
        let shadows = cmds
            .iter()
            .filter(|c| matches!(c, PaintCmd::BoxShadow { .. }))
            .count();
        assert_eq!((fills, shadows), (1, 1), "{cmds:?}");
    }
}

#[cfg(test)]
mod e94_tests {
    use super::*;
    use crate::font::FontMeasurer;
    use starfish_css::parse_stylesheet;
    use starfish_html::parse;
    use starfish_layout::layout;
    use starfish_net::{LocalLoader, Url};
    use starfish_style::style_tree;

    fn list(html: &str, width: f32) -> Vec<PaintCmd> {
        let doc = parse(html);
        let styled = style_tree(&doc, &[parse_stylesheet("body{margin:0;font-size:20px}")]);
        let fonts = FontDb::load().unwrap();
        let images = ImageStore::new(Url::parse("file:///").unwrap(), &LocalLoader);
        let root = layout(&doc, &styled, width, &FontMeasurer(&fonts), &images);
        build_display_list(&root, &styled, &fonts, &images, &doc, root.page_extent(&styled, (0.0, 0.0)))
    }

    /// (x, right edge, color) of each decoration rect, grouped by y.
    fn lines(cmds: &[PaintCmd]) -> Vec<(f32, Vec<(f32, f32, Rgba)>)> {
        let mut out: Vec<(f32, Vec<(f32, f32, Rgba)>)> = Vec::new();
        for c in cmds {
            if let PaintCmd::FillRect { rect, color, .. } = c {
                match out.iter_mut().find(|(y, _)| *y == rect.y) {
                    Some((_, v)) => v.push((rect.x, rect.x + rect.width, *color)),
                    None => out.push((rect.y, vec![(rect.x, rect.x + rect.width, *color)])),
                }
            }
        }
        out
    }

    fn glyph_right(cmds: &[PaintCmd], fonts: &FontDb, t: &str) -> (f32, f32) {
        cmds.iter()
            .find_map(|c| match c {
                PaintCmd::GlyphRun {
                    origin,
                    text,
                    family,
                    font_size,
                    weight,
                    style,
                    ..
                } if text == t => {
                    let q = FontQuery {
                        family,
                        style: *style,
                        weight: *weight,
                        size: *font_size,
                        letter_spacing: 0.0,
                        word_spacing: 0.0,
                        features: &[],
                        kerning: FontKerning::Auto,
                        variations: &[],
                    };
                    Some((origin.0, origin.0 + fonts.advance_width(t, &q)))
                }
                _ => None,
            })
            .unwrap()
    }

    #[test]
    fn link_underline_is_continuous_across_spaces() {
        let cmds = list("<p><a href=#>one two three</a></p>", 800.0);
        let ls = lines(&cmds);
        assert_eq!(ls.len(), 1, "{ls:?}");
        let mut segs = ls[0].1.clone();
        segs.sort_by(|a, b| a.0.total_cmp(&b.0));
        assert_eq!(segs.len(), 3);
        // Each segment ends where the next begins: no gap at the spaces.
        for w in segs.windows(2) {
            assert!((w[0].1 - w[1].0).abs() < 0.01, "gap: {segs:?}");
        }
    }

    #[test]
    fn wrapped_link_underline_stops_at_each_line_end() {
        // A narrow viewport wraps the link onto several lines.
        let fonts = FontDb::load().unwrap();
        let cmds = list("<p><a href=#>one two three four five six</a></p>", 90.0);
        let ls = lines(&cmds);
        assert!(ls.len() >= 2, "wraps: {ls:?}");
        for (_, segs) in &ls {
            let mut segs = segs.clone();
            segs.sort_by(|a, b| a.0.total_cmp(&b.0));
            for w in segs.windows(2) {
                assert!((w[0].1 - w[1].0).abs() < 0.01, "gap: {segs:?}");
            }
        }
        // No underline under a line's trailing space: the last run of every
        // line ends at its glyphs' right edge.
        let runs: Vec<&str> = cmds
            .iter()
            .filter_map(|c| match c {
                PaintCmd::GlyphRun { text, .. } => Some(text.as_str()),
                _ => None,
            })
            .collect();
        let ends: Vec<f32> = ls
            .iter()
            .map(|(_, s)| s.iter().map(|s| s.1).fold(f32::MIN, f32::max))
            .collect();
        for end in ends {
            assert!(
                runs.iter()
                    .any(|t| (glyph_right(&cmds, &fonts, t).1 - end).abs() < 0.01),
                "line end {end} is not a word's right edge"
            );
        }
    }

    #[test]
    fn separate_links_are_not_joined() {
        let cmds = list("<p><a href=#>one</a> <a href=#>two</a></p>", 800.0);
        let ls = lines(&cmds);
        let mut segs = ls[0].1.clone();
        segs.sort_by(|a, b| a.0.total_cmp(&b.0));
        assert_eq!(segs.len(), 2);
        assert!(
            segs[1].0 - segs[0].1 > 1.0,
            "the space stays bare: {segs:?}"
        );
    }

    #[test]
    fn propagated_underline_uses_decorating_box_color() {
        let cmds = list(
            "<p style='text-decoration:underline;color:#000'><span style='color:red'>x</span></p>",
            800.0,
        );
        let ls = lines(&cmds);
        assert_eq!(ls.len(), 1, "{ls:?}");
        let black = Rgba {
            r: 0,
            g: 0,
            b: 0,
            a: 255,
        };
        assert_eq!(ls[0].1[0].2, black, "black underline under red text");
        let red_glyph = cmds.iter().any(
            |c| matches!(c, PaintCmd::GlyphRun { text, color, .. } if text == "x" && color.r == 255),
        );
        assert!(red_glyph);
    }
}
#[cfg(test)]
mod e95_tests {
    use super::*;
    use crate::font::FontMeasurer;
    use starfish_css::parse_stylesheet;
    use starfish_html::parse;
    use starfish_layout::layout;
    use starfish_net::{LocalLoader, Url};
    use starfish_style::style_tree;

    fn list(html: &str) -> Vec<PaintCmd> {
        let doc = parse(html);
        let styled = style_tree(&doc, &[parse_stylesheet("body{margin:0;font-size:20px}")]);
        let fonts = FontDb::load().unwrap();
        let images = ImageStore::new(Url::parse("file:///").unwrap(), &LocalLoader);
        let root = layout(&doc, &styled, 800.0, &FontMeasurer(&fonts), &images);
        build_display_list(&root, &styled, &fonts, &images, &doc, root.page_extent(&styled, (0.0, 0.0)))
    }

    fn rects(cmds: &[PaintCmd]) -> Vec<(Rect, Rgba)> {
        cmds.iter()
            .filter_map(|c| match c {
                PaintCmd::FillRect { rect, color, .. } => Some((*rect, *color)),
                _ => None,
            })
            .collect()
    }

    fn glyph_x(cmds: &[PaintCmd], t: &str) -> f32 {
        cmds.iter()
            .find_map(|c| match c {
                PaintCmd::GlyphRun { origin, text, .. } if text == t => Some(origin.0),
                _ => None,
            })
            .unwrap()
    }

    const RED: Rgba = Rgba {
        r: 255,
        g: 0,
        b: 0,
        a: 255,
    };
    const BLUE: Rgba = Rgba {
        r: 0,
        g: 0,
        b: 255,
        a: 255,
    };

    #[test]
    fn each_decorating_box_draws_in_its_own_values() {
        let cmds = list(
            "<p style='text-decoration:underline red'>\
             <span style='text-decoration:overline blue'>x</span></p>",
        );
        let rs = rects(&cmds);
        assert_eq!(rs.len(), 2, "{rs:?}");
        let under = rs.iter().find(|r| r.1 == RED).expect("red underline");
        let over = rs.iter().find(|r| r.1 == BLUE).expect("blue overline");
        assert!(under.0.y > over.0.y, "underline below the overline: {rs:?}");
    }

    #[test]
    fn trailing_space_inside_box_is_underlined() {
        let cmds = list("<p><u>a </u>b</p>");
        let rs = rects(&cmds);
        assert_eq!(rs.len(), 1, "{rs:?}");
        let r = rs[0].0;
        assert!(
            (r.x + r.width - glyph_x(&cmds, "b")).abs() < 0.01,
            "to b: {rs:?}"
        );
        // A space outside the box stays bare.
        let cmds = list("<p><u>a</u> b</p>");
        let r = rects(&cmds)[0].0;
        assert!(
            glyph_x(&cmds, "b") - (r.x + r.width) > 1.0,
            "bare space: {r:?}"
        );
    }

    #[test]
    fn outer_box_underlines_gap_between_inner_boxes() {
        let a = "<a style='text-decoration:underline blue'>";
        let cmds = list(&format!(
            "<p style='text-decoration:underline red'>{a}x</a> {a}y</a></p>"
        ));
        let rs = rects(&cmds);
        let (x, y) = (glyph_x(&cmds, "x"), glyph_x(&cmds, "y"));
        let red = rs
            .iter()
            .find(|r| r.1 == RED && r.0.x == x)
            .expect("red under x");
        assert!(
            (red.0.x + red.0.width - y).abs() < 0.01,
            "p's line spans the gap: {rs:?}"
        );
        let blue = rs
            .iter()
            .find(|r| r.1 == BLUE && r.0.x == x)
            .expect("blue under x");
        assert!(
            y - (blue.0.x + blue.0.width) > 1.0,
            "a's line stops at x: {rs:?}"
        );
    }
}

#[cfg(test)]
mod e96_tests {
    use super::*;
    use crate::font::FontMeasurer;
    use starfish_css::parse_stylesheet;
    use starfish_html::parse;
    use starfish_layout::layout;
    use starfish_net::{LocalLoader, Url};
    use starfish_style::style_tree;

    const RED: (u8, u8, u8) = (255, 0, 0);
    const WHITE: (u8, u8, u8) = (255, 255, 255);

    fn list(html: &str) -> Vec<PaintCmd> {
        let doc = parse(html);
        let styled = style_tree(&doc, &[parse_stylesheet("body{margin:0}")]);
        let fonts = FontDb::load().unwrap();
        let images = ImageStore::new(Url::parse("file:///").unwrap(), &LocalLoader);
        let root = layout(&doc, &styled, 800.0, &FontMeasurer(&fonts), &images);
        build_display_list(&root, &styled, &fonts, &images, &doc, root.page_extent(&styled, (0.0, 0.0)))
    }

    fn fill_radius(html: &str) -> Radii {
        list(html)
            .iter()
            .find_map(|c| match c {
                PaintCmd::FillRect { radius, .. } if !radius.is_zero() => Some(*radius),
                _ => None,
            })
            .expect("rounded fill")
    }

    /// The page rendered 200px wide, as straight RGB pixels.
    fn page(html: &str) -> impl Fn(u32, u32) -> (u8, u8, u8) {
        let pm = crate::render_html_cwd(html, 200.0);
        move |x, y| {
            let p = pm.pixel(x, y).expect("in page").demultiply();
            (p.red(), p.green(), p.blue())
        }
    }

    #[test]
    fn percent_radius_on_wide_box_is_elliptical() {
        let html = "<body style='margin:0'><div style='width:200px;height:100px;\
                    background:#f00;border-radius:50%'></div></body>";
        let r = Radii {
            x: [100.0; 4],
            y: [50.0; 4],
        };
        assert_eq!(fill_radius(html), r);
        let px = page(html);
        // Outside the 100×50 ellipse (inside the pre-E96 50px circle).
        assert_eq!(px(40, 3), WHITE);
        assert_eq!(px(160, 96), WHITE);
        // Inside it, near its top / left extremes.
        assert_eq!(px(100, 2), RED);
        assert_eq!(px(2, 50), RED);
        assert_eq!(px(60, 6), RED);
    }

    #[test]
    fn percent_radius_on_square_box_stays_circular() {
        let html = "<div style='width:80px;height:80px;background:#f00;border-radius:50%'>";
        assert_eq!(fill_radius(html), Radii::from([40.0; 4]));
    }

    #[test]
    fn slash_radius_gives_vertical_radii() {
        let html = "<body style='margin:0'><div style='width:100px;height:100px;\
                    background:#f00;border-radius:20px / 40px'></div></body>";
        let r = Radii {
            x: [20.0; 4],
            y: [40.0; 4],
        };
        assert_eq!(fill_radius(html), r);
        let px = page(html);
        // Outside the 20×40 corner ellipse (inside a 20px circle), then inside.
        assert_eq!(px(2, 15), WHITE);
        assert_eq!(px(2, 30), RED);
        // Equal halves stay circular; corner expansion applies per half.
        let html = "<div style='width:100px;height:60px;background:#f00;\
                    border-radius:10px / 10px'>";
        assert_eq!(fill_radius(html), Radii::from([10.0; 4]));
        let html = "<div style='width:100px;height:60px;background:#f00;\
                    border-radius:10px 20px / 5% 30px 0'>";
        let r = Radii {
            x: [10.0, 20.0, 0.0, 20.0], // with the other one 0, too
            y: [3.0, 30.0, 0.0, 30.0],
        };
        assert_eq!(fill_radius(html), r);
    }

    #[test]
    fn elliptical_ring_clip_and_shadow_carry_both_radii() {
        let html = "<div style='width:180px;height:80px;border:10px solid #00f;\
                    border-radius:50%;overflow:hidden;box-shadow:0 0 0 4px #000'>x</div>";
        let cmds = list(html);
        let outer = Radii {
            x: [100.0; 4],
            y: [50.0; 4],
        };
        let inner = Radii {
            x: [90.0; 4],
            y: [40.0; 4],
        };
        let has = |f: &dyn Fn(&PaintCmd) -> bool| cmds.iter().any(f);
        assert!(has(&|c| matches!(c,
            PaintCmd::BoxShadow { radius, .. } if *radius == outer)));
        assert!(has(&|c| matches!(c,
            PaintCmd::FillRing { outer_radius, inner_radius, .. }
                if *outer_radius == outer && *inner_radius == inner)));
        assert!(has(&|c| matches!(c,
            PaintCmd::PushClip { radius, .. } if *radius == inner)));
    }

    #[test]
    fn sharp_box_spread_shadow_keeps_sharp_corners() {
        let html = "<body style='margin:0'><div style='height:100px;padding:20px'>\
                    <div style='width:50px;height:50px;background:#fff;\
                    box-shadow:0 0 0 10px #f00'></div></div></body>";
        let px = page(html);
        // The shadow is the 10..80 square, corners included.
        assert_eq!(px(10, 10), RED);
        assert_eq!(px(79, 79), RED);
        assert_eq!(px(9, 9), WHITE);
        // A rounded box's shadow corners still grow by the spread.
        let html = html.replace("background:#fff;", "background:#fff;border-radius:8px;");
        assert_eq!(page(&html)(10, 10), WHITE);
    }

    /// E108-M4: the underline has the shadow; without a colour it is the text's.
    #[test]
    fn text_shadow_of_a_decoration() {
        let html = "<body style='margin:0'><u style='font-size:20px;color:#00f;\
                    text-shadow:5px 3px, 1px 1px 2px red'>I</u>";
        let cmds = list(html);
        let lines: Vec<(f32, Rgba)> = cmds
            .iter()
            .filter_map(|c| match c {
                PaintCmd::FillRect { rect, color, .. } => Some((rect.x, *color)),
                _ => None,
            })
            .collect();
        let rgb = |r, g, b| Rgba { r, g, b, a: 255 };
        let want = vec![(1.0, rgb(255, 0, 0)), (5.0, rgb(0, 0, 255)), (0.0, rgb(0, 0, 255))];
        assert_eq!(lines, want);
        let blurred = |c: &&PaintCmd| matches!(c, PaintCmd::PushLayer { .. });
        assert_eq!(cmds.iter().filter(blurred).count(), 1);
    }

    #[test]
    fn text_shadow_list_paints_every_layer() {
        let html = "<body style='margin:0;height:120px'><p style='margin:0;font-size:40px;\
                    color:#000;text-shadow:30px 0 #f00, 0 30px 2px #00f'>I</p></body>";
        let cmds = list(html);
        let shadows: Vec<(Rgba, f32)> = cmds
            .iter()
            .filter_map(|c| match c {
                PaintCmd::GlyphShadow { color, blur, .. } => Some((*color, *blur)),
                _ => None,
            })
            .collect();
        // Back to front: the last listed paints first, both before the glyphs.
        let rgb = |r, g, b| Rgba { r, g, b, a: 255 };
        assert_eq!(shadows, vec![(rgb(0, 0, 255), 2.0), (rgb(255, 0, 0), 0.0)]);
        let glyphs = cmds
            .iter()
            .position(|c| matches!(c, PaintCmd::GlyphRun { .. }));
        let last = cmds
            .iter()
            .rposition(|c| matches!(c, PaintCmd::GlyphShadow { .. }));
        assert!(last < glyphs);
        // Both shadow colors reach the pixels.
        let pm = crate::render_html_cwd(html, 200.0);
        let any = |f: fn(u8, u8, u8) -> bool| {
            pm.pixels().iter().any(|p| {
                let p = p.demultiply();
                f(p.red(), p.green(), p.blue())
            })
        };
        assert!(any(|r, g, b| r > 200 && g < 60 && b < 60), "red shadow");
        assert!(any(|r, g, b| b > 200 && r < 60 && g < 60), "blue shadow");
        // One invalid layer drops the declaration (the p inherits); `none` clears.
        let html = "<div style='text-shadow:1px 1px red'>\
                    <p style='text-shadow:1px red, 2px 2px blue'>I</p>\
                    <p style='text-shadow:none'>I</p></div>";
        let n = list(html)
            .iter()
            .filter(|c| matches!(c, PaintCmd::GlyphShadow { .. }))
            .count();
        assert_eq!(n, 1);
    }

    fn clip_radius(html: &str) -> Radii {
        list(html)
            .iter()
            .find_map(|c| match c {
                PaintCmd::PushClip { radius, .. } => Some(*radius),
                _ => None,
            })
            .expect("overflow clip")
    }

    /// An elliptical corner's padding-box radii shrink per axis: `x` by the
    /// left / right border, `y` by the top / bottom one (CSS Backgrounds §5.3).
    #[test]
    fn elliptical_inner_radius_shrinks_per_axis() {
        let r = clip_radius(
            "<div style='width:200px;height:100px;border-style:solid;\
             border-width:4px 20px;border-radius:60px / 30px;overflow:hidden'>x</div>",
        );
        assert_eq!((r.x, r.y), ([40.0; 4], [26.0; 4]));
    }

    /// Circular corners too: they get elliptical by borders that differ.
    #[test]
    fn circular_inner_radius_shrinks_per_axis() {
        let r = clip_radius(
            "<div style='width:200px;height:100px;border-style:solid;\
             border-width:4px 20px;border-radius:30px;overflow:hidden'>x</div>",
        );
        assert_eq!((r.x, r.y), ([10.0; 4], [26.0; 4]));
    }
}

#[cfg(test)]
mod e107_tests {
    use super::*;
    use crate::font::FontMeasurer;
    use starfish_css::parse_stylesheet;
    use starfish_html::parse;
    use starfish_layout::layout;
    use starfish_net::{LocalLoader, Url};
    use starfish_style::style_tree;

    /// The scrollbar thumb rect of a body-level scroller at `top`, `height`.
    fn thumb(top: f32, height: f32) -> Rect {
        let doc = parse(&format!(
            "<div style='margin-top:{top}px;height:{height}px;overflow:scroll'></div>"
        ));
        let styled = style_tree(&doc, &[parse_stylesheet("body{margin:0}")]);
        let fonts = FontDb::load().unwrap();
        let images = ImageStore::new(Url::parse("file:///").unwrap(), &LocalLoader);
        let root = layout(&doc, &styled, 800.0, &FontMeasurer(&fonts), &images);
        build_display_list(&root, &styled, &fonts, &images, &doc, root.page_extent(&styled, (0.0, 0.0)))
            .iter()
            .find_map(|c| match c {
                PaintCmd::FillRect { rect, color, .. } if *color == SCROLLBAR_THUMB_COLOR => {
                    Some(*rect)
                }
                _ => None,
            })
            .expect("thumb")
    }

    /// E107-M2: a scroller whose content fits has a full-height thumb, and
    /// `y + h - h` rounds below `y` — the thumb clamp then had min > max and
    /// panicked. One row per WPT reftest, at the track y its panic reported
    /// (with a height that rounds the same way).
    #[test]
    fn full_height_thumb_at_fractional_height_does_not_panic() {
        for (top, height) in [
            (58.0, 6.2),    // css-contain/contain-paint-clip-003
            (58.0, 6.2),    // css-contain/contain-paint-clip-004
            (59.2, 4.9),    // css-flexbox/layout-algorithm_algo-cross-line-002
            (105.4, 16.3),  // css-flexbox/overflow-area-002
            (78.4, 16.3),   // css-flexbox/percentage-heights-004
            (106.4, 16.3),  // css-flexbox/percentage-size-subitems-001
            (1008.0, 16.2), // cssom-view/scrollTop-display-change
            (59.2, 4.9),    // css-grid/grid-model/grid-container-scrollbars-sizing-001
            (115.4, 12.8),  // css-grid/subgrid/scrollbar-gutter-001
            (115.4, 12.8),  // css-grid/subgrid/scrollbar-gutter-002
        ] {
            let t = thumb(top, height);
            assert_eq!((t.y, t.height), (top, height));
        }
    }

    /// E142-M1: where `overflow-clip-margin` and `contain: paint` cut.
    #[test]
    fn overflow_clip_margin_moves_the_clip() {
        let clip = |css: &str| {
            let doc = parse("<body><div id=p><div id=c></div></div>");
            let sheet = format!(
                "body{{margin:0}} #p{{width:100px;height:100px;padding:10px;\
                 border:5px solid;{css}}} \
                 #c{{width:200px;height:20px}}"
            );
            let styled = style_tree(&doc, &[parse_stylesheet(&sheet)]);
            let fonts = FontDb::load().unwrap();
            let images = ImageStore::new(Url::parse("file:///").unwrap(), &LocalLoader);
            let root = layout(&doc, &styled, 800.0, &FontMeasurer(&fonts), &images);
            fn find<'a>(b: &'a LayoutBox, doc: &Document) -> Option<&'a LayoutBox> {
                let own = doc.get_attribute(b.style.node(), "id") == Some("p");
                if own { Some(b) } else { b.children().iter().find_map(|c| find(c, doc)) }
            }
            clip_of(find(&root, &doc).unwrap(), &styled).map(|(r, _)| (r.x, r.width))
        };
        assert_eq!(clip(""), None);
        assert_eq!(clip("contain:paint"), Some((5.0, 120.0)));
        assert_eq!(clip("overflow:clip;overflow-clip-margin:7px"), Some((-2.0, 134.0)));
        assert_eq!(clip("overflow:clip;overflow-clip-margin:content-box 1px"), Some((14.0, 102.0)));
        // A scroll container is not made larger, but smaller.
        assert_eq!(clip("overflow:hidden;overflow-clip-margin:7px"), Some((5.0, 120.0)));
        assert_eq!(clip("overflow:hidden;overflow-clip-margin:content-box"), Some((15.0, 100.0)));
    }
}
