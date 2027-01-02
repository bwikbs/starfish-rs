//! E20-M1/M2: the `<canvas>` 2D rendering context. js can't rasterize (a
//! paint→js cycle), so the context records a `Vec<CanvasOp>` into the `dom`
//! arena (keyed by the canvas NodeId); paint replays those ops into a backing
//! pixmap and composites it into the canvas box. dom has no css dep, so colors
//! and fonts are resolved here ([`starfish_css::parse_color`],
//! [`starfish_style::canvas`]) and stored already-resolved in the op stream.
//!
//! E100-M5: the API surface (`CanvasRenderingContext2D`, `Path2D`,
//! `ImageData`, `DOMMatrix`, the state getters, save/restore, the path mirror
//! for `isPointInPath`) lives in `canvas.js`; this file keeps the natives it
//! calls: `op` (record one `CanvasOp`), `color`, `gradient` / `pattern`,
//! `svgPath`, and `pixels` / `png`, which rasterize the op list so far through
//! paint's [`set_canvas_rasterizer`] hook.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;

use boa_engine::class::{Class, ClassBuilder};
use boa_engine::object::builtins::{JsArray, JsArrayBuffer, JsUint8ClampedArray};
use boa_engine::object::ObjectInitializer;
use boa_engine::property::Attribute;
use boa_engine::{
    js_string, Context, Finalize, JsData, JsObject, JsResult, JsValue, NativeFunction,
    Trace,
};
use starfish_dom::{
    CanvasColor, CanvasGradient, CanvasGradientKind, CanvasImage, CanvasImageSrc, CanvasLineCap,
    CanvasLineJoin, CanvasOp, CanvasPattern, CanvasPixels, CanvasTextAlign, CanvasTextBaseline,
    CanvasTextStyle,
};
use starfish_css::{ColorMix, WideColor};
use starfish_layout::{FontQuery, TextMeasurer};
use starfish_style::ComputedStyle;

use super::{type_err, NodeHandle};

use starfish_layout::svg_path;

/// E100-M5: paint's canvas rasterizer: what these ops make of a blank canvas of this
/// size, with the fonts of the measurer; `None` for one too large. js can't call paint
/// directly.
pub type CanvasRasterizer =
    fn(&[CanvasOp], (u32, u32), &dyn TextMeasurer) -> Option<CanvasPixels>;

/// E235-M1: makes the fonts a worker measures and draws text with.
pub type WorkerFonts = fn() -> Rc<dyn TextMeasurer>;

thread_local! {
    static RASTERIZER: Cell<Option<CanvasRasterizer>> = const { Cell::new(None) };
    static WORKER_FONTS: Cell<Option<WorkerFonts>> = const { Cell::new(None) };
}

/// E100-M5: install paint's rasterizer (per thread; a later call replaces
/// it). Without one, `getImageData` reads transparent black. E235-M1: the workers this
/// thread starts have it too, with `fonts`.
pub fn set_canvas_rasterizer(f: CanvasRasterizer, fonts: WorkerFonts) {
    RASTERIZER.set(Some(f));
    WORKER_FONTS.set(Some(fonts));
}

/// E235-M1: what this thread draws with, for a worker of it.
#[cfg(feature = "workers")]
pub(crate) type Tools = Option<(CanvasRasterizer, WorkerFonts, Option<super::resource::ImageSizer>)>;

#[cfg(feature = "workers")]
pub(crate) fn tools() -> Tools {
    let (draw, fonts) = RASTERIZER.get().zip(WORKER_FONTS.get())?;
    Some((draw, fonts, super::resource::image_sizer()))
}

/// E235-M1: this thread, a worker's, draws with the page's tools.
#[cfg(feature = "workers")]
pub(crate) fn use_tools(tools: Tools) {
    if let Some((draw, fonts, sizer)) = tools {
        set_canvas_rasterizer(draw, fonts);
        sizer.into_iter().for_each(super::resource::set_image_sizer);
        super::geometry::set_text_measurer(fonts());
    }
}

fn color_to_canvas(c: starfish_css::Rgba) -> CanvasColor {
    CanvasColor {
        r: c.r,
        g: c.g,
        b: c.b,
        a: c.a,
    }
}

/// `getContext` on the `Node` class: `HTMLCanvasElement.prototype.getContext`
/// (`canvas.js`) shadows it for canvases, so any other element gets `null`.
pub(crate) fn get_context(
    _this: &JsValue,
    _args: &[JsValue],
    _ctx: &mut Context,
) -> JsResult<JsValue> {
    Ok(JsValue::null())
}

const SHIM: &str = include_str!("canvas.js");

/// E100-M5: register `CanvasPattern` and evaluate `canvas.js` with its natives.
/// Runs after `interfaces::install` (it extends `HTMLCanvasElement`).
pub(crate) fn install(ctx: &mut Context, document: &JsObject) -> JsResult<()> {
    ctx.register_global_class::<CanvasPatternObj>()?;
    ctx.register_global_class::<ImageBitmap>()?; // E149-M6
    let shim = ctx.eval_shared(SHIM)?;
    let shim = shim
        .as_callable()
        .ok_or_else(|| type_err("canvas shim is not a function"))?;
    let natives: [(&str, super::NativeFn, usize); 23] = [
        ("measure", measure, 2), // E105-M3c
        ("op", op, 2),
        ("color", color, 1),
        ("init", init, 1),
        ("reset", reset, 1),
        ("pixels", pixels, 5),
        ("png", png, 1),
        ("svgPath", svg_path_native, 1),
        ("gradient", gradient, 6),
        ("pattern", pattern, 2),
        ("patternTransform", pattern_transform, 7),
        // E149-M6
        ("bitmapSize", bitmap_size, 1),
        ("bitmap", make_bitmap, 5),
        ("bitmapOf", bitmap_of, 3),
        ("decode", decode, 1),
        ("take", take, 1),
        ("show", show, 2),
        // E235-M1
        ("snap", snap, 1),
        ("task", super::message::task, 1),
        // E235-M2, M3
        ("font", font, 2),
        ("rtl", rtl, 1),
        ("valid", valid, 2),
        ("imageState", image_state, 1),
    ];
    let private = super::private(ctx)?;
    let mut init = ObjectInitializer::new(ctx);
    for (name, f, len) in natives {
        init.function(NativeFunction::from_fn_ptr(f), js_string!(name), len);
    }
    init.property(js_string!("document"), document.clone(), Attribute::all()); // E149-M6
    init.property(js_string!("private"), private, Attribute::all());
    let native = init.build();
    shim.call(&JsValue::undefined(), &[native.into()], ctx)?;
    Ok(())
}

fn node(args: &[JsValue], i: usize) -> JsResult<NodeHandle> {
    NodeHandle::from_this(args.get(i).unwrap_or(&JsValue::undefined()))
}

fn num(args: &[JsValue], i: usize, ctx: &mut Context) -> JsResult<f32> {
    Ok(args
        .get(i)
        .map(|v| v.to_number(ctx))
        .transpose()?
        .unwrap_or(0.0) as f32)
}

fn text(args: &[JsValue], i: usize, ctx: &mut Context) -> JsResult<String> {
    super::node::arg_str(args, i, ctx)
}

/// `init(canvas)`: seed the op list on the first `getContext("2d")` (a second
/// call must not wipe an already-drawn canvas).
fn init(_t: &JsValue, args: &[JsValue], _ctx: &mut Context) -> JsResult<JsValue> {
    let h = node(args, 0)?;
    let mut doc = h.shared.borrow_mut();
    if doc.canvas_ops(h.id).is_none() {
        doc.canvas_reset(h.id);
    }
    Ok(JsValue::undefined())
}

/// `reset(canvas)`: `ctx.reset()` — an empty op list is a cleared bitmap in
/// the default state.
fn reset(_t: &JsValue, args: &[JsValue], _ctx: &mut Context) -> JsResult<JsValue> {
    let h = node(args, 0)?;
    h.shared.borrow_mut().canvas_reset(h.id);
    Ok(JsValue::undefined())
}

/// `color(css)`: `[r, g, b, a]` (0–255) or `null` when the color doesn't parse. E235-M2:
/// and for one of the newer kinds its text.
fn color(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let s = text(args, 0, ctx)?;
    let Some(c) = starfish_css::parse_color(&s) else {
        return Ok(JsValue::null());
    };
    let own = starfish_css::serialize_canvas_color(&s).map(|s| js_string!(s).into());
    let v = [c.r, c.g, c.b, c.a].into_iter().map(JsValue::from).chain(own);
    let v: Vec<JsValue> = v.collect();
    Ok(JsArray::from_iter(v, ctx).into())
}

/// `measure(text, declarations, rtl)`: in px its width, the ascent and the descent of its
/// font, the font's size, how far above the alphabetic baseline the hanging and the
/// ideographic one are, and the left, top, right and bottom of its ink.
fn measure(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let (text, css) = (text(args, 0, ctx)?, text(args, 1, ctx)?);
    let rtl = args.get(2).is_some_and(JsValue::to_boolean);
    // A worker has no document: the default measurer.
    let host = ctx.realm().host_defined();
    let state = host.get::<super::DomState>();
    if let Some(s) = &state {
        s.use_font_faces(&s.sheets()); // E152-M3
    }
    let m = state.as_ref().map(|s| s.measurer.borrow().clone());
    let m = m.unwrap_or_else(super::geometry::text_measurer);
    let all = loop {
        let s = look(&css);
        let features = s.effective_font_features();
        let q = FontQuery {
            letter_spacing: s.letter_spacing,
            word_spacing: s.word_spacing,
            features: &features,
            ..starfish_layout::font_of(&s)
        };
        let (mut width, mut ink) = (0.0, None);
        for w in starfish_layout::canvas_words(&text, rtl) {
            if let Some([l, t, r, b]) = m.ink(w, &q) {
                ink = Some(starfish_layout::around(ink, [width + l, t, width + r, b]));
            }
            width += m.measure(w, &q);
        }
        let line = m.line_metrics(&q);
        let (hanging, ideographic) = m.script_baselines(&q);
        // E152-M3: with the fonts it needs.
        if !state.as_ref().is_some_and(|s| s.load_fonts()) {
            let [l, t, r, b] = ink.unwrap_or_default();
            break [width, line.ascent, line.descent, s.font_size, hanging, ideographic, l, t, r, b];
        }
    };
    drop(host);
    Ok(JsArray::from_iter(all.map(JsValue::from), ctx).into())
}

/// `op(canvas, name, ...args)`: record one op. The shim has already validated
/// the arguments (finite numbers, known keywords); `font` returns the size in
/// px (or `null` for an invalid shorthand, recording nothing).
fn op(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let h = node(args, 0)?;
    let name = text(args, 1, ctx)?;
    let a = args.get(2..).unwrap_or_default();
    let mut f = [0.0f32; 8];
    for (i, slot) in f.iter_mut().enumerate() {
        if let Some(v) = a.get(i).filter(|v| v.is_number()) {
            *slot = v.to_number(ctx)? as f32;
        }
    }
    let flag = |i: usize| a.get(i).is_some_and(JsValue::to_boolean);
    let mut tainted = false; // E143-M10
    let op = match name.as_str() {
        "fillRect" => CanvasOp::FillRect(f[0], f[1], f[2], f[3]),
        "strokeRect" => CanvasOp::StrokeRect(f[0], f[1], f[2], f[3]),
        "clearRect" => CanvasOp::ClearRect(f[0], f[1], f[2], f[3]),
        "rect" => CanvasOp::Rect(f[0], f[1], f[2], f[3]),
        "beginPath" => CanvasOp::BeginPath,
        "closePath" => CanvasOp::ClosePath,
        "fill" => CanvasOp::Fill,
        "fillEvenOdd" => CanvasOp::FillEvenOdd,
        "stroke" => CanvasOp::Stroke,
        "clip" => CanvasOp::Clip,
        "clipEvenOdd" => CanvasOp::ClipEvenOdd,
        "save" => CanvasOp::Save,
        "restore" => CanvasOp::Restore,
        "moveTo" => CanvasOp::MoveTo(f[0], f[1]),
        "lineTo" => CanvasOp::LineTo(f[0], f[1]),
        "quadraticCurveTo" => CanvasOp::QuadTo(f[0], f[1], f[2], f[3]),
        "bezierCurveTo" => CanvasOp::BezierTo(f[0], f[1], f[2], f[3], f[4], f[5]),
        "arc" => CanvasOp::Arc(f[0], f[1], f[2], f[3], f[4], flag(5)),
        "transform" => CanvasOp::Transform(f[0], f[1], f[2], f[3], f[4], f[5]),
        "setTransform" => CanvasOp::SetTransform(f[0], f[1], f[2], f[3], f[4], f[5]),
        "fillColor" | "strokeColor" => {
            let c = CanvasColor {
                r: f[0] as u8,
                g: f[1] as u8,
                b: f[2] as u8,
                a: f[3] as u8,
            };
            if name == "fillColor" {
                CanvasOp::SetFillStyle(c)
            } else {
                CanvasOp::SetStrokeStyle(c)
            }
        }
        "fillGradient" | "strokeGradient" => {
            let Some(g) = a
                .first()
                .and_then(JsValue::as_object)
                .and_then(|o| o.downcast_ref::<CanvasGradientObj>().map(|d| d.snapshot()))
            else {
                return Ok(JsValue::undefined());
            };
            if name == "fillGradient" {
                CanvasOp::SetFillStyleGradient(g)
            } else {
                CanvasOp::SetStrokeStyleGradient(g)
            }
        }
        "fillPattern" | "strokePattern" => {
            let Some(p) = a.first().and_then(JsValue::as_object).and_then(|o| {
                o.downcast_ref::<CanvasPatternObj>()
                    .map(|d| d.0.borrow().clone())
            }) else {
                return Ok(JsValue::undefined());
            };
            tainted = p.tainted;
            if name == "fillPattern" {
                CanvasOp::SetFillStylePattern(p)
            } else {
                CanvasOp::SetStrokeStylePattern(p)
            }
        }
        "lineWidth" => CanvasOp::SetLineWidth(f[0]),
        "globalAlpha" => CanvasOp::SetGlobalAlpha(f[0]),
        "miterLimit" => CanvasOp::SetMiterLimit(f[0]),
        "lineDashOffset" => CanvasOp::SetLineDashOffset(f[0]),
        "lineCap" => CanvasOp::SetLineCap(match text(a, 0, ctx)?.as_str() {
            "round" => CanvasLineCap::Round,
            "square" => CanvasLineCap::Square,
            _ => CanvasLineCap::Butt,
        }),
        "lineJoin" => CanvasOp::SetLineJoin(match text(a, 0, ctx)?.as_str() {
            "round" => CanvasLineJoin::Round,
            "bevel" => CanvasLineJoin::Bevel,
            _ => CanvasLineJoin::Miter,
        }),
        "textAlign" => CanvasOp::SetTextAlign(match text(a, 0, ctx)?.as_str() {
            "end" => CanvasTextAlign::End,
            "left" => CanvasTextAlign::Left,
            "right" => CanvasTextAlign::Right,
            "center" => CanvasTextAlign::Center,
            _ => CanvasTextAlign::Start,
        }),
        "textBaseline" => CanvasOp::SetTextBaseline(match text(a, 0, ctx)?.as_str() {
            "top" => CanvasTextBaseline::Top,
            "hanging" => CanvasTextBaseline::Hanging,
            "middle" => CanvasTextBaseline::Middle,
            "ideographic" => CanvasTextBaseline::Ideographic,
            "bottom" => CanvasTextBaseline::Bottom,
            _ => CanvasTextBaseline::Alphabetic,
        }),
        "setLineDash" => {
            let mut dash = Vec::new();
            if let Some(arr) = a.first().and_then(JsValue::as_object) {
                let arr = JsArray::from_object(arr.clone())?;
                for i in 0..arr.length(ctx)? {
                    dash.push(arr.at(i as i64, ctx)?.to_number(ctx)? as f32);
                }
            }
            CanvasOp::SetLineDash(dash)
        }
        // E235-M3: `text(declarations, rtl)`.
        "text" => {
            let style = look(&text(a, 0, ctx)?);
            let stretch = style.font_variations().iter().find(|v| v.0 == starfish_layout::FONT_STRETCH);
            let text = CanvasTextStyle {
                rtl: flag(1),
                letter_spacing: style.letter_spacing,
                word_spacing: style.word_spacing,
                no_kerning: style.font_kerning == starfish_style::FontKerning::None,
                features: style.effective_font_features(),
            };
            let mut doc = h.shared.borrow_mut();
            let font = CanvasOp::SetFont {
                size_px: style.font_size,
                family: style.font_family.clone(),
                weight: style.font_weight.0,
                italic: style.font_style != starfish_style::FontStyle::Normal,
            };
            let stretch = CanvasOp::SetFontStretch(stretch.map_or(100.0, |v| v.1));
            for op in [font, stretch, CanvasOp::SetTextStyle(text)] {
                doc.canvas_push(h.id, op);
            }
            return Ok(JsValue::undefined());
        }
        // E235-M2
        "opaque" => CanvasOp::Opaque,
        "beginLayer" => CanvasOp::BeginLayer,
        "endLayer" => CanvasOp::EndLayer,
        "fillText" | "strokeText" => {
            let text = text(a, 0, ctx)?;
            let (x, y) = (num(a, 1, ctx)?, num(a, 2, ctx)?);
            let max_width = match a.get(3) {
                Some(v) if !v.is_undefined() => Some(v.to_number(ctx)? as f32),
                _ => None,
            };
            if name == "fillText" {
                CanvasOp::FillText {
                    text,
                    x,
                    y,
                    max_width,
                }
            } else {
                CanvasOp::StrokeText {
                    text,
                    x,
                    y,
                    max_width,
                }
            }
        }
        "drawImage" => {
            // E143-M10: the numbers first: a conversion may run a script, and none
            // runs between the look at the source and the record of the op.
            let mut n = [0.0f32; 8];
            for (i, slot) in n.iter_mut().enumerate() {
                *slot = num(a, i + 1, ctx)?;
            }
            let Some((source, taints)) = image_source(a.first(), ctx) else {
                return Ok(JsValue::undefined());
            };
            tainted = taints;
            let (src_rect, dst) = match a.len() {
                9.. => (
                    Some((n[0], n[1], n[2], n[3])),
                    (n[4], n[5], Some(n[6]), Some(n[7])),
                ),
                5.. => (None, (n[0], n[1], Some(n[2]), Some(n[3]))),
                _ => (None, (n[0], n[1], None, None)),
            };
            CanvasOp::DrawImage {
                source,
                src_rect,
                dst,
            }
        }
        "putImageData" => {
            let data = super::blob::bytes_of(a.get(4).unwrap_or(&JsValue::undefined()), ctx)?
                .unwrap_or_default();
            CanvasOp::PutImageData {
                x: f[0] as i32,
                y: f[1] as i32,
                w: f[2] as u32,
                h: f[3] as u32,
                data,
            }
        }
        "composite" => CanvasOp::SetComposite(text(a, 0, ctx)?),
        "smoothing" => CanvasOp::SetImageSmoothing(flag(0)),
        "filter" => CanvasOp::SetFilter(text(a, 0, ctx)?),
        "shadow" => CanvasOp::SetShadow {
            color: CanvasColor {
                r: f[0] as u8,
                g: f[1] as u8,
                b: f[2] as u8,
                a: f[3] as u8,
            },
            blur: f[4],
            offset: (f[5], f[6]),
        },
        // `path(action, cmds)`: a Path2D as flat `[code, …args]` numbers.
        "path" => {
            let action = match text(a, 0, ctx)?.as_str() {
                "fillEvenOdd" => CanvasOp::FillEvenOdd,
                "stroke" => CanvasOp::Stroke,
                "clip" => CanvasOp::Clip,
                "clipEvenOdd" => CanvasOp::ClipEvenOdd,
                _ => CanvasOp::Fill,
            };
            CanvasOp::DrawPath {
                path: path_ops(a.get(1), ctx)?,
                op: Box::new(action),
            }
        }
        _ => return Ok(JsValue::undefined()),
    };
    let full = {
        let mut doc = h.shared.borrow_mut();
        doc.canvas_push(h.id, op);
        if tainted {
            doc.canvas_taint(h.id);
        }
        doc.canvas_is_full(h.id)
    };
    if full {
        bitmap(&h, ctx); // E149-M6: its ops become pixels
    }
    Ok(JsValue::undefined())
}

/// An `<img>`, a `<canvas>` or (E149-M6) an `ImageBitmap` as an image source. E143-M10:
/// and whether it taints what it is drawn on; the image is taken now, so what is
/// checked is what is painted.
fn image_source(v: Option<&JsValue>, ctx: &mut Context) -> Option<(CanvasImageSrc, bool)> {
    let object = v?.as_object()?;
    if let Some(b) = object.downcast_ref::<ImageBitmap>() {
        let pixels = b.pixels.borrow().clone()?;
        return Some((CanvasImageSrc::Pixels(pixels), b.tainted));
    }
    let h = object.downcast_ref::<NodeHandle>()?.clone();
    let tag = h.shared.borrow().tag_name(h.id).map(str::to_string);
    match tag.as_deref()? {
        "img" => {
            let (image, tainted) = super::resource::drawn(ctx, &h)?;
            // E235-M2: an SVG is drawn now, not when the page is.
            let source = if image.bytes.trim_ascii_start().starts_with(b"<") {
                let size = super::resource::size_of(v?, ctx)?;
                CanvasImageSrc::Pixels(drawing(&image, size)?)
            } else {
                CanvasImageSrc::Image(image)
            };
            Some((source, tainted))
        }
        "canvas" => {
            let tainted = h.shared.borrow().canvas_tainted(h.id);
            Some((CanvasImageSrc::Pixels(bitmap(&h, ctx)), tainted))
        }
        _ => None,
    }
}

/// E235-M2: the pixels of an SVG image in its own size; the last ones are kept.
// shortcut: it is not sharper where it is drawn larger; draw it in the size it is shown in
// when a page does that.
fn drawing(image: &Arc<CanvasImage>, (w, h): (f32, f32)) -> Option<Arc<CanvasPixels>> {
    thread_local! {
        static DRAWN: RefCell<Vec<(u64, Arc<CanvasPixels>)>> = const { RefCell::new(Vec::new()) };
    }
    if let Some(known) = DRAWN.with_borrow(|d| d.iter().find(|d| d.0 == image.id).map(|d| d.1.clone())) {
        return Some(known);
    }
    let source = CanvasImageSrc::Image(image.clone());
    let ops = [CanvasOp::DrawImage { source, src_rect: None, dst: (0.0, 0.0, None, None) }];
    let fonts = super::geometry::text_measurer();
    let pixels = RASTERIZER.get()?(&ops, (w.round() as u32, h.round() as u32), &*fonts)?;
    let pixels = Arc::new(pixels);
    DRAWN.with_borrow_mut(|d| {
        d.truncate(15);
        d.insert(0, (image.id, pixels.clone()));
    });
    Some(pixels)
}

/// Decode the shim's flat path commands: `0 x y` move, `1 x y` line,
/// `2 cx cy x y` quad, `3 c1x c1y c2x c2y x y` cubic, `4` close.
fn path_ops(v: Option<&JsValue>, ctx: &mut Context) -> JsResult<Vec<CanvasOp>> {
    let Some(arr) = v.and_then(JsValue::as_object) else {
        return Ok(Vec::new());
    };
    let arr = JsArray::from_object(arr.clone())?;
    let len = arr.length(ctx)?;
    let mut nums = Vec::with_capacity(len as usize);
    for i in 0..len {
        nums.push(arr.at(i as i64, ctx)?.to_number(ctx)? as f32);
    }
    let mut out = Vec::new();
    let mut i = 0;
    while i < nums.len() {
        let n = |k: usize| nums.get(i + k).copied().unwrap_or(0.0);
        let (op, used) = match nums[i] as u8 {
            0 => (CanvasOp::MoveTo(n(1), n(2)), 3),
            1 => (CanvasOp::LineTo(n(1), n(2)), 3),
            2 => (CanvasOp::QuadTo(n(1), n(2), n(3), n(4)), 5),
            3 => (CanvasOp::BezierTo(n(1), n(2), n(3), n(4), n(5), n(6)), 7),
            _ => (CanvasOp::ClosePath, 1),
        };
        out.push(op);
        i += used;
    }
    Ok(out)
}

/// `svgPath(d)`: SVG path data as the flat commands `path_ops` reads.
fn svg_path_native(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    use svg_path::PathOp as P;
    let mut out: Vec<JsValue> = Vec::new();
    for op in svg_path::parse_path_data(&text(args, 0, ctx)?) {
        let (code, pts): (u8, Vec<f32>) = match op {
            P::MoveTo(x, y) => (0, vec![x, y]),
            P::LineTo(x, y) => (1, vec![x, y]),
            P::QuadTo(a, b, x, y) => (2, vec![a, b, x, y]),
            P::CubicTo(a, b, c, d, x, y) => (3, vec![a, b, c, d, x, y]),
            P::Close => (4, vec![]),
        };
        out.push(code.into());
        out.extend(pts.into_iter().map(JsValue::from));
    }
    Ok(JsArray::from_iter(out, ctx).into())
}

/// `gradient(x0, y0, x1, y1)` → a linear `CanvasGradient`;
/// `gradient(x0, y0, r0, x1, y1, r1)` → a radial one; E235-M2: `gradient(start, x, y)` → a
/// conic one.
fn gradient(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let mut f = [0.0f32; 6];
    for (i, slot) in f.iter_mut().enumerate() {
        *slot = num(args, i, ctx)?;
    }
    let kind = if args.len() == 3 {
        CanvasGradientKind::Conic { start: f[0], x: f[1], y: f[2] } // E235-M2
    } else if args.len() >= 6 {
        CanvasGradientKind::Radial {
            x0: f[0],
            y0: f[1],
            r0: f[2],
            x1: f[3],
            y1: f[4],
            r1: f[5],
        }
    } else {
        CanvasGradientKind::Linear {
            x0: f[0],
            y0: f[1],
            x1: f[2],
            y1: f[3],
        }
    };
    Ok(CanvasGradientObj::from_data(CanvasGradientObj::new(kind), ctx)?.into())
}

/// `pattern(image, repetition)` → a `CanvasPattern`.
fn pattern(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let rep = text(args, 1, ctx)?; // E143-M10: before the source, as in `op`
    let Some((source, tainted)) = image_source(args.first(), ctx) else {
        return Ok(JsValue::null());
    };
    let p = CanvasPattern {
        source,
        repeat_x: rep == "repeat" || rep == "repeat-x",
        repeat_y: rep == "repeat" || rep == "repeat-y",
        transform: [1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
        tainted,
    };
    Ok(CanvasPatternObj::from_data(CanvasPatternObj(Rc::new(RefCell::new(p))), ctx)?.into())
}

/// `patternTransform(pattern, a, b, c, d, e, f)`: `CanvasPattern.setTransform`.
fn pattern_transform(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let mut m = [0.0f32; 6];
    for (i, slot) in m.iter_mut().enumerate() {
        *slot = num(args, i + 1, ctx)?;
    }
    if let Some(p) = args
        .first()
        .and_then(JsValue::as_object)
        .and_then(|o| o.downcast_ref::<CanvasPatternObj>().map(|p| p.0.clone()))
    {
        p.borrow_mut().transform = m;
    }
    Ok(JsValue::undefined())
}

/// The canvas's whole bitmap so far, through paint's rasterizer. E149-M6: its ops are
/// that bitmap from then on, so each of them is drawn once.
fn bitmap(h: &NodeHandle, ctx: &mut Context) -> Arc<CanvasPixels> {
    let realm = crate::frames::realm_with(ctx, &h.shared).unwrap_or(ctx.realm().clone());
    let host = realm.host_defined();
    let state = host.get::<super::DomState>();
    let fonts = state.as_ref().map(|s| s.measurer.borrow().clone());
    let fonts = fonts.unwrap_or_else(super::geometry::text_measurer);
    let doc = h.shared.borrow();
    let size = doc.canvas_size(h.id);
    let ops = doc.canvas_ops(h.id).unwrap_or_default();
    if let Some(CanvasOp::Bitmap(p)) = ops.last() {
        if (p.width, p.height) == size {
            return p.clone();
        }
    }
    let draw = RASTERIZER.with(Cell::get);
    let mut drawn = draw.and_then(|f| f(ops, size, &*fonts));
    // E152-M3: again with the fonts its text needs.
    while state.as_ref().is_some_and(|s| s.load_fonts()) {
        drawn = draw.and_then(|f| f(ops, size, &*fonts));
    }
    drop(doc);
    match drawn {
        Some(p) => {
            let p = Arc::new(p);
            let mut doc = h.shared.borrow_mut();
            if doc.canvas_layers(h.id) == 0 {
                doc.canvas_settle(h.id, p.clone());
            }
            p
        }
        None => Arc::new(CanvasPixels { width: 0, height: 0, data: Vec::new() }),
    }
}

/// E143-M10: every reader of a canvas's pixels starts here: a `SecurityError`
/// for a tainted one.
fn readable(h: &NodeHandle, ctx: &mut Context) -> JsResult<Arc<CanvasPixels>> {
    if h.shared.borrow().canvas_tainted(h.id) {
        let message = "The canvas has been tainted by cross-origin data.";
        return Err(super::interfaces::dom_err(ctx, "SecurityError", message));
    }
    Ok(bitmap(h, ctx))
}

/// Premultiplied RGBA to straight, as tiny-skia does it.
fn straight(data: &mut [u8]) {
    for p in data.chunks_exact_mut(4).filter(|p| p[3] != 255) {
        let a = f64::from(p[3]) / 255.0;
        for c in &mut p[..3] {
            *c = (f64::from(*c) / a + 0.5) as u8;
        }
    }
}

/// `pixels(canvas, x, y, w, h)`: a `Uint8ClampedArray` of the `w`×`h` rect at
/// `(x, y)` (integers, `w`/`h` > 0); pixels outside the bitmap are transparent.
fn pixels(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let h = node(args, 0)?;
    let (x, y) = (num(args, 1, ctx)? as i64, num(args, 2, ctx)? as i64);
    let (w, ht) = (num(args, 3, ctx)? as i64, num(args, 4, ctx)? as i64);
    if w.saturating_mul(ht) > 1 << 28 {
        let e = boa_engine::JsNativeError::typ().with_message("getImageData: too large");
        return Err(e.into()); // E149-M7
    }
    let bm = readable(&h, ctx)?;
    let (bw, bh, src) = (bm.width as i64, bm.height as i64, &bm.data);
    let mut out = vec![0u8; (w * ht * 4).max(0) as usize];
    for row in 0..ht {
        let sy = y + row;
        let (x0, x1) = (x.max(0), (x + w).min(bw));
        if sy < 0 || sy >= bh || x0 >= x1 {
            continue;
        }
        let s = ((sy * bw + x0) * 4) as usize;
        let d = ((row * w + x0 - x) * 4) as usize;
        let n = ((x1 - x0) * 4) as usize;
        out[d..d + n].copy_from_slice(&src[s..s + n]);
    }
    straight(&mut out);
    let buf = JsArrayBuffer::from_object(super::blob::array_buffer(&out, ctx)?)?;
    Ok(JsUint8ClampedArray::from_array_buffer(buf, ctx)?.into())
}

/// `png(canvas)`: the bitmap as PNG bytes (an `ArrayBuffer`).
fn png(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let h = node(args, 0)?;
    let bm = readable(&h, ctx)?;
    let mut data = bm.data.clone();
    straight(&mut data);
    Ok(super::blob::array_buffer(&encode_png(bm.width, bm.height, &data), ctx)?.into())
}

/// A minimal PNG encoder: 8-bit RGBA, no filtering, zlib "stored" blocks — any
/// decoder reads it; size is not a goal.
fn encode_png(w: u32, h: u32, rgba: &[u8]) -> Vec<u8> {
    fn crc32(bytes: &[u8]) -> u32 {
        let mut c = !0u32;
        for &b in bytes {
            c ^= b as u32;
            for _ in 0..8 {
                c = if c & 1 != 0 {
                    0xEDB8_8320 ^ (c >> 1)
                } else {
                    c >> 1
                };
            }
        }
        !c
    }
    fn chunk(out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
        out.extend((data.len() as u32).to_be_bytes());
        let start = out.len();
        out.extend(kind);
        out.extend(data);
        let crc = crc32(&out[start..]);
        out.extend(crc.to_be_bytes());
    }
    // Scanlines, each prefixed by filter type 0.
    let mut raw = Vec::with_capacity((h * (w * 4 + 1)) as usize);
    for row in rgba.chunks((w * 4).max(1) as usize).take(h as usize) {
        raw.push(0);
        raw.extend(row);
    }
    let mut z = vec![0x78, 0x01];
    let blocks: Vec<&[u8]> = raw.chunks(65535).collect();
    for (i, b) in blocks.iter().enumerate() {
        z.push((i + 1 == blocks.len()) as u8);
        z.extend((b.len() as u16).to_le_bytes());
        z.extend((!(b.len() as u16)).to_le_bytes());
        z.extend(*b);
    }
    if blocks.is_empty() {
        z.extend([1, 0, 0, 0xff, 0xff]);
    }
    let (mut s1, mut s2) = (1u32, 0u32);
    for &b in &raw {
        s1 = (s1 + b as u32) % 65521;
        s2 = (s2 + s1) % 65521;
    }
    z.extend(((s2 << 16) | s1).to_be_bytes());
    let mut ihdr = Vec::with_capacity(13);
    ihdr.extend(w.to_be_bytes());
    ihdr.extend(h.to_be_bytes());
    ihdr.extend([8, 6, 0, 0, 0]);
    let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
    chunk(&mut out, b"IHDR", &ihdr);
    chunk(&mut out, b"IDAT", &z);
    chunk(&mut out, b"IEND", &[]);
    out
}

// --- E20-M3: text ---

thread_local! {
    /// The styles of the texts drawn lately, by their declarations.
    static LOOKS: RefCell<HashMap<String, Rc<ComputedStyle>>> = RefCell::default();
}

/// E235-M3: the style of text with the CSS `declarations`, which are valid.
fn look(declarations: &str) -> Rc<ComputedStyle> {
    if let Some(known) = LOOKS.with_borrow(|l| l.get(declarations).cloned()) {
        return known;
    }
    let style = Rc::new(starfish_style::canvas::text(declarations));
    // (What `ex` and the like are changes when a font arrives.)
    if !["ex;", "ch;", "ic;", "cap;"].iter().any(|unit| declarations.contains(unit)) {
        LOOKS.with_borrow_mut(|l| {
            if l.len() >= 64 {
                l.clear();
            }
            l.insert(declarations.into(), style.clone());
        });
    }
    style
}

/// E235-M3: runs `f` with the style of canvas `h` in its page; `None`: it has none.
fn styled<T>(h: &NodeHandle, ctx: &mut Context, f: impl FnOnce(&ComputedStyle) -> T) -> Option<T> {
    let realm = crate::frames::realm_with(ctx, &h.shared)?;
    let host = realm.host_defined();
    let state = host.get::<super::DomState>()?;
    let tree = state.animated();
    tree.get(h.id).map(f)
}

/// `font(text, canvas)`: what `ctx.font = text` makes of `ctx.font`, `null` if nothing.
fn font(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let text = text(args, 0, ctx)?;
    let base = match node(args, 1) {
        Ok(h) => styled(&h, ctx, ComputedStyle::clone),
        Err(_) => None,
    };
    Ok(match starfish_style::canvas::font(&text, base.as_ref()) {
        Some(s) => js_string!(s).into(),
        None => JsValue::null(),
    })
}

/// `rtl(canvas)`: whether its `direction` is `rtl`.
fn rtl(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let h = node(args, 0)?;
    // (Without a style its `dir` says it, or that of what it is in.)
    let said = || {
        let doc = h.shared.borrow();
        let dir = std::iter::successors(Some(h.id), |&n| doc.parent(n)).find_map(|n| doc.get_attribute(n, "dir"));
        dir.is_some_and(|d| d.eq_ignore_ascii_case("rtl"))
    };
    let rtl = styled(&h, ctx, |s| s.direction == starfish_style::Direction::Rtl);
    Ok(rtl.unwrap_or_else(said).into())
}

/// `valid(property, value)`.
fn valid(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let (name, value) = (text(args, 0, ctx)?, text(args, 1, ctx)?);
    let wide = ["inherit", "initial", "unset", "revert", "revert-layer"];
    let wide = wide.iter().any(|w| value.trim().eq_ignore_ascii_case(w));
    let valid = !wide && !value.contains("var(") && !value.trim_end().ends_with(';');
    // (The engine cannot tell of a `url()`, or of what changes nothing.)
    let sure = starfish_style::declaration_valid(&name, &value) == Some(true) || value.contains("url(") || value.trim() == "none";
    Ok((valid && sure).into())
}

/// `imageState(img)`: `null` while it is not there, `false` for a broken one, else `true`.
fn image_state(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let done = super::resource::loaded(args.first().unwrap_or(&JsValue::undefined()), ctx)?;
    Ok(done.map_or(JsValue::null(), JsValue::from))
}

// --- E100-M5: CanvasPattern native class ---

/// The JS `CanvasPattern` object: a snapshot made by `createPattern`, whose
/// transform `setTransform` (via `patternTransform`) may still change.
#[derive(Trace, Finalize, JsData)]
pub(crate) struct CanvasPatternObj(#[unsafe_ignore_trace] Rc<RefCell<CanvasPattern>>);

impl Class for CanvasPatternObj {
    const NAME: &'static str = "CanvasPattern";
    const LENGTH: usize = 0;

    fn data_constructor(_nt: &JsValue, _args: &[JsValue], _ctx: &mut Context) -> JsResult<Self> {
        Err(type_err("Illegal constructor"))
    }

    fn init(_class: &mut ClassBuilder<'_>) -> JsResult<()> {
        Ok(())
    }
}

// --- E149-M6: ImageBitmap native class ---

/// An `ImageBitmap`. It may say it is larger than its pixels: the rest is transparent.
#[derive(Clone, Trace, Finalize, JsData)]
pub(crate) struct ImageBitmap {
    /// `None` once closed.
    #[unsafe_ignore_trace]
    pixels: Rc<RefCell<Option<Arc<CanvasPixels>>>>,
    #[unsafe_ignore_trace]
    size: (f64, f64),
    /// Made of what scripts may not read (HTML: its "origin-clean flag" is false).
    #[unsafe_ignore_trace]
    tainted: bool,
}

/// An `ImageBitmap` on its way to another realm or thread.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct BitmapData {
    pixels: Arc<CanvasPixels>,
    size: (f64, f64),
    tainted: bool,
}

impl Class for ImageBitmap {
    const NAME: &'static str = "ImageBitmap";
    const LENGTH: usize = 0;

    fn data_constructor(_nt: &JsValue, _args: &[JsValue], _ctx: &mut Context) -> JsResult<Self> {
        Err(type_err("Illegal constructor"))
    }

    fn init(class: &mut ClassBuilder<'_>) -> JsResult<()> {
        super::accessor(class, "width", |this, _, _| Ok(size_of(this)?.0.into()), None);
        super::accessor(class, "height", |this, _, _| Ok(size_of(this)?.1.into()), None);
        super::method(class, "close", 0, |this, _, _| {
            size_of(this)?;
            close(this);
            Ok(JsValue::undefined())
        });
        Ok(())
    }
}

impl ImageBitmap {
    fn object(d: BitmapData, ctx: &mut Context) -> JsResult<JsValue> {
        let pixels = Rc::new(RefCell::new(Some(d.pixels)));
        let b = ImageBitmap { pixels, size: d.size, tainted: d.tainted };
        Ok(ImageBitmap::from_data(b, ctx)?.into())
    }
}

/// `None`: `v` is no `ImageBitmap`.
fn image_bitmap(v: &JsValue) -> Option<ImageBitmap> {
    Some(v.as_object()?.downcast_ref::<ImageBitmap>()?.clone())
}

fn size_of(this: &JsValue) -> JsResult<(f64, f64)> {
    let b = image_bitmap(this).ok_or_else(|| type_err("not an ImageBitmap"))?;
    let open = b.pixels.borrow().is_some();
    Ok(if open { b.size } else { (0.0, 0.0) })
}

/// Its pixels go with the last canvas that shows them. Whether `v` was one.
pub(crate) fn close(v: &JsValue) -> bool {
    image_bitmap(v).map(|b| b.pixels.take()).is_some()
}

/// Whether `v` is a closed `ImageBitmap`; `None`: it is none at all.
pub(crate) fn closed(v: &JsValue) -> Option<bool> {
    image_bitmap(v).map(|b| b.pixels.borrow().is_none())
}

/// What a structured clone takes of `v`; `Err`: it is closed, or made of what scripts may
/// not read (HTML §4.12.5.1.21). `None`: no `ImageBitmap`.
pub(crate) fn bitmap_data(v: &JsValue) -> Option<Result<BitmapData, ()>> {
    let b = image_bitmap(v)?;
    let pixels = b.pixels.borrow().clone().filter(|_| !b.tainted);
    Some(pixels.map(|pixels| BitmapData { pixels, size: b.size, tainted: false }).ok_or(()))
}

#[cfg(feature = "idb")]
impl BitmapData {
    /// Its size, that of its pixels, and these.
    pub(crate) fn parts(&self) -> ([f64; 2], [u32; 2], &[u8]) {
        let p = &self.pixels;
        (self.size.into(), [p.width, p.height], &p.data)
    }

    pub(crate) fn of(size: [f64; 2], [width, height]: [u32; 2], data: Vec<u8>) -> Option<Self> {
        let pixels = CanvasPixels { width, height, data };
        let whole = width as usize * height as usize * 4 == pixels.data.len();
        whole.then(|| BitmapData { pixels: pixels.into(), size: size.into(), tainted: false })
    }
}

pub(crate) fn new_bitmap(d: &BitmapData, ctx: &mut Context) -> JsResult<JsValue> {
    ImageBitmap::object(d.clone(), ctx)
}

/// `bitmapSize(v)`: `[width, height]` of an `ImageBitmap`, `null` of anything else.
fn bitmap_size(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let v = args.first().cloned().unwrap_or_default();
    if closed(&v).is_none() {
        return Ok(JsValue::null());
    }
    let (w, h) = size_of(&v)?;
    Ok(JsArray::from_iter([w.into(), h.into()], ctx).into())
}

/// `bitmap(source, [width, height], [pixels across, down], [sx, sy, sw, sh, dw, dh],
/// flip, smooth)`: an `ImageBitmap` of a part of an image source, scaled.
fn make_bitmap(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let list = |i: usize, ctx: &mut Context| -> JsResult<Vec<f64>> {
        let a = args.get(i).and_then(JsValue::as_object).ok_or_else(|| type_err("no numbers"))?;
        let a = JsArray::from_object(a.clone())?;
        (0..a.length(ctx)?).map(|k| a.at(k as i64, ctx)?.to_number(ctx)).collect()
    };
    let (size, part, r) = (list(1, ctx)?, list(2, ctx)?, list(3, ctx)?);
    let flag = |i: usize| args.get(i).is_some_and(JsValue::to_boolean);
    let r: Vec<f32> = r.into_iter().map(|v| v as f32).collect();
    let all = (&size[..], &part[..], &r[..]);
    let (&[w, h], &[across, down], &[sx, sy, sw, sh, dw, dh]) = all else {
        return Err(type_err("not a part of an image"));
    };
    let Some((source, tainted)) = image_source(args.first(), ctx) else {
        return Ok(JsValue::null());
    };
    let mut ops = vec![CanvasOp::SetImageSmoothing(flag(5))];
    if flag(4) {
        ops.push(CanvasOp::SetTransform(1.0, 0.0, 0.0, -1.0, 0.0, dh));
    }
    let dst = (0.0, 0.0, Some(dw), Some(dh));
    ops.push(CanvasOp::DrawImage { source, src_rect: Some((sx, sy, sw, sh)), dst });
    let fonts = super::geometry::text_measurer();
    let draw = RASTERIZER.with(Cell::get);
    let blank = || CanvasPixels { width: 0, height: 0, data: Vec::new() };
    let pixels = draw.and_then(|f| f(&ops, (across as u32, down as u32), &*fonts));
    let pixels = pixels.unwrap_or_else(blank).into();
    ImageBitmap::object(BitmapData { pixels, size: (w, h), tainted }, ctx)
}

/// `bitmapOf(rgba, width, height)`: an `ImageBitmap` of an `ImageData`.
fn bitmap_of(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let data = super::blob::bytes_of(args.first().unwrap_or(&JsValue::undefined()), ctx)?;
    let mut data = data.unwrap_or_default();
    let (w, h) = (num(args, 1, ctx)? as u32, num(args, 2, ctx)? as u32);
    data.resize(w as usize * h as usize * 4, 0);
    for p in data.chunks_exact_mut(4).filter(|p| p[3] != 255) {
        let a = u32::from(p[3]);
        // As tiny-skia rounds.
        let by = |c: u8| {
            let v = u32::from(c) * a + 128;
            ((v + (v >> 8)) >> 8) as u8
        };
        p[..3].iter_mut().for_each(|c| *c = by(*c));
    }
    let pixels = CanvasPixels { width: w, height: h, data }.into();
    let size = (f64::from(w), f64::from(h));
    ImageBitmap::object(BitmapData { pixels, size, tainted: false }, ctx)
}

/// `decode(bytes)`: an `ImageBitmap` of the file of an image, `null` for a broken one.
fn decode(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let file = super::blob::bytes_of(args.first().unwrap_or(&JsValue::undefined()), ctx)?;
    let file = file.unwrap_or_default();
    let Some((w, h)) = super::resource::size_of_file(&file) else {
        return Ok(JsValue::null());
    };
    let source = CanvasImageSrc::Image(CanvasImage::new(file));
    let ops = [CanvasOp::DrawImage { source, src_rect: None, dst: (0.0, 0.0, None, None) }];
    let fonts = super::geometry::text_measurer();
    let draw = RASTERIZER.with(Cell::get);
    let Some(pixels) = draw.and_then(|f| f(&ops, (w, h), &*fonts)) else {
        return Ok(JsValue::null());
    };
    let size = (f64::from(w), f64::from(h));
    ImageBitmap::object(BitmapData { pixels: pixels.into(), size, tainted: false }, ctx)
}

/// `take(canvas)`: its bitmap as an `ImageBitmap`; the canvas is blank after it, in the
/// state it was in. It stays tainted: that may come from its fill style.
fn take(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let h = node(args, 0)?;
    let pixels = bitmap(&h, ctx);
    let mut doc = h.shared.borrow_mut();
    doc.canvas_clear(h.id);
    let (size, tainted) = ((pixels.width.into(), pixels.height.into()), doc.canvas_tainted(h.id));
    drop(doc);
    ImageBitmap::object(BitmapData { pixels, size, tainted }, ctx)
}

/// E235-M1: `snap(canvas)`: what it looks like now, as an `ImageBitmap`.
fn snap(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let h = node(args, 0)?;
    let pixels = bitmap(&h, ctx);
    let tainted = h.shared.borrow().canvas_tainted(h.id);
    let size = (pixels.width.into(), pixels.height.into());
    ImageBitmap::object(BitmapData { pixels, size, tainted }, ctx)
}

/// `show(canvas, bitmap)`: the canvas shows the bitmap, which is closed then.
fn show(_t: &JsValue, args: &[JsValue], _ctx: &mut Context) -> JsResult<JsValue> {
    let h = node(args, 0)?;
    let mut doc = h.shared.borrow_mut();
    doc.canvas_reset(h.id);
    if let Some(b) = args.get(1).and_then(image_bitmap) {
        if let Some(pixels) = b.pixels.take() {
            doc.canvas_push(h.id, CanvasOp::Bitmap(pixels));
        }
        if b.tainted {
            doc.canvas_taint(h.id);
        }
    }
    Ok(JsValue::undefined())
}

// --- E20-M2: CanvasGradient native class ---

/// The JS `CanvasGradient` object: a fixed geometry + a mutable list of color
/// stops (grown by `addColorStop`). Holds no GC pointers → `unsafe_ignore_trace`.
/// The stops live behind an `Rc<RefCell>` so the same object can be mutated
/// after creation and snapshotted when assigned to fillStyle/strokeStyle.
#[derive(Trace, Finalize, JsData)]
pub(crate) struct CanvasGradientObj {
    #[unsafe_ignore_trace]
    kind: CanvasGradientKind,
    #[unsafe_ignore_trace]
    /// E235-M2: and whether it is of one of the newer kinds.
    stops: Rc<RefCell<Vec<(f32, WideColor, bool)>>>,
}

impl CanvasGradientObj {
    fn new(kind: CanvasGradientKind) -> Self {
        CanvasGradientObj {
            kind,
            stops: Rc::new(RefCell::new(Vec::new())),
        }
    }

    /// Snapshot the geometry + current stops into a recordable value.
    fn snapshot(&self) -> CanvasGradient {
        let mut all = self.stops.borrow().clone();
        all.sort_by(|a, b| a.0.total_cmp(&b.0));
        let plain = |(at, c, _): &(f32, WideColor, bool)| (*at, color_to_canvas(c.rgba()));
        let mut stops: Vec<_> = all.iter().map(plain).collect();
        // E235-M2: one of the newer colours is mixed in Oklab, the older ones in sRGB.
        if let Some(mix) = ColorMix::parse("in oklab").filter(|_| all.iter().any(|s| s.2)) {
            stops.truncate(1);
            for pair in all.windows(2) {
                let (a, b) = (pair[0], pair[1]);
                const PARTS: usize = 16;
                let between = |i| {
                    let t = i as f32 / PARTS as f32;
                    (a.0 + (b.0 - a.0) * t, color_to_canvas(mix.at(a.1, b.1, t).rgba()))
                };
                stops.extend((if a.0 == b.0 { PARTS } else { 1 }..=PARTS).map(between));
            }
        }
        CanvasGradient { kind: self.kind, stops }
    }
}

impl Class for CanvasGradientObj {
    const NAME: &'static str = "CanvasGradient";
    const LENGTH: usize = 0;

    fn data_constructor(_nt: &JsValue, _args: &[JsValue], _ctx: &mut Context) -> JsResult<Self> {
        // Not directly constructible in normal use (created via the context
        // factory methods); default to an empty linear gradient if `new`'d.
        Ok(CanvasGradientObj::new(CanvasGradientKind::Linear {
            x0: 0.0,
            y0: 0.0,
            x1: 0.0,
            y1: 0.0,
        }))
    }

    fn init(class: &mut ClassBuilder<'_>) -> JsResult<()> {
        super::method(class, "addColorStop", 2, add_color_stop);
        Ok(())
    }
}

/// `addColorStop(offset, color)`: if `offset` is finite and `color` parses, push
/// the `(offset, color)` stop; otherwise ignore (MVP — spec would throw on a bad
/// color, but ignoring keeps the recorder simple and never aborts a script).
fn add_color_stop(this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let offset = match args.first() {
        Some(v) => v.to_number(ctx)?,
        None => return Ok(JsValue::undefined()),
    };
    let color_str = match args.get(1) {
        Some(v) => v.to_string(ctx)?.to_std_string_escaped(),
        None => return Ok(JsValue::undefined()),
    };
    if !offset.is_finite() {
        return Ok(JsValue::undefined());
    }
    let Some(wide) = starfish_css::parse_wide_color(&color_str) else {
        return Ok(JsValue::undefined());
    };
    let obj = match this.as_object() {
        Some(o) => o,
        None => return Ok(JsValue::undefined()),
    };
    if let Some(g) = obj.downcast_ref::<CanvasGradientObj>() {
        g.stops
            .borrow_mut()
            .push((offset as f32, wide, starfish_css::serialize_canvas_color(&color_str).is_some()));
    }
    Ok(JsValue::undefined())
}
