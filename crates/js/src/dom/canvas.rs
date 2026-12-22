//! E20-M1/M2: the `<canvas>` 2D rendering context. js can't rasterize (a
//! paint→js cycle), so the context records a `Vec<CanvasOp>` into the `dom`
//! arena (keyed by the canvas NodeId); paint replays those ops into a backing
//! pixmap and composites it into the canvas box. dom has no css dep, so colors
//! and fonts are resolved here ([`starfish_css::parse_color`],
//! [`parse_canvas_font`]) and stored already-resolved in the op stream.
//!
//! E100-M5: the API surface (`CanvasRenderingContext2D`, `Path2D`,
//! `ImageData`, `DOMMatrix`, the state getters, save/restore, the path mirror
//! for `isPointInPath`) lives in `canvas.js`; this file keeps the natives it
//! calls: `op` (record one `CanvasOp`), `color`, `gradient` / `pattern`,
//! `svgPath`, and `pixels` / `png`, which rasterize the op list so far through
//! paint's [`set_canvas_rasterizer`] hook.

use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};

use boa_engine::class::{Class, ClassBuilder};
use boa_engine::object::builtins::{JsArray, JsArrayBuffer, JsUint8ClampedArray};
use boa_engine::object::ObjectInitializer;
use boa_engine::property::Attribute;
use boa_engine::{
    js_string, Context, Finalize, JsData, JsObject, JsResult, JsValue, NativeFunction, Source,
    Trace,
};
use starfish_dom::{
    CanvasColor, CanvasGradient, CanvasGradientKind, CanvasImage, CanvasImageSrc, CanvasLineCap,
    CanvasLineJoin, CanvasOp, CanvasPattern, CanvasTextAlign, CanvasTextBaseline, Document, NodeId,
};
use starfish_layout::FontQuery;
use starfish_net::{ResourceLoader, Url};
use starfish_style::{FontKerning, FontStyle, FontWeight};

use super::{type_err, NodeHandle};

// E100-M5: `Path2D("M…")` reuses paint's SVG path parser (paint depends on js,
// so the file is compiled into this crate too rather than copied).
#[allow(dead_code)]
#[path = "../../../paint/src/svg_path.rs"]
mod svg_path;

/// E100-M5: paint's canvas rasterizer — the canvas's straight-alpha RGBA
/// pixels (backing width × height) for its op list so far; the loader and
/// document base fetch `<img>` sources. js can't call paint directly.
pub type CanvasRasterizer =
    fn(&Document, NodeId, Option<(&dyn ResourceLoader, &Url)>) -> Option<(u32, u32, Vec<u8>)>;

/// The last rasterized canvas: its document (E143-M10) and NodeId, the ops it
/// was built from, and the pixels. A `getImageData` loop with no drawing in
/// between hits this.
type PixelCache =
    Option<(Weak<RefCell<Document>>, NodeId, Vec<CanvasOp>, Rc<(u32, u32, Vec<u8>)>)>;

thread_local! {
    static RASTERIZER: Cell<Option<CanvasRasterizer>> = const { Cell::new(None) };
    static PIXELS: RefCell<PixelCache> = const { RefCell::new(None) };
}

/// E100-M5: install paint's rasterizer (per thread; a later call replaces
/// it). Without one, `getImageData` reads transparent black.
pub fn set_canvas_rasterizer(f: CanvasRasterizer) {
    RASTERIZER.with(|r| r.set(Some(f)));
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
    let shim = ctx.eval(Source::from_bytes(SHIM))?;
    let shim = shim
        .as_callable()
        .ok_or_else(|| type_err("canvas shim is not a function"))?;
    let natives: [(&str, super::NativeFn, usize); 11] = [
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
    ];
    let mut init = ObjectInitializer::new(ctx);
    for (name, f, len) in natives {
        init.function(NativeFunction::from_fn_ptr(f), js_string!(name), len);
    }
    init.property(js_string!("document"), document.clone(), Attribute::all()); // E149-M6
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

/// `color(css)`: `[r, g, b, a]` (0–255) or `null` when the color doesn't parse.
fn color(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let s = text(args, 0, ctx)?;
    let Some(c) = starfish_css::parse_color(&s) else {
        return Ok(JsValue::null());
    };
    let v: Vec<JsValue> = [c.r, c.g, c.b, c.a].iter().map(|&x| x.into()).collect();
    Ok(JsArray::from_iter(v, ctx).into())
}

/// `measure(text, font)`: `[width, ascent, descent]` in px.
fn measure(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let (text, font) = (text(args, 0, ctx)?, text(args, 1, ctx)?);
    let font = parse_canvas_font(&font).ok_or_else(|| type_err("not a font"))?;
    let q = FontQuery {
        family: &font.family,
        style: if font.italic { FontStyle::Italic } else { FontStyle::Normal },
        weight: FontWeight(font.weight),
        size: font.size_px,
        letter_spacing: 0.0,
        word_spacing: 0.0,
        features: &[],
        kerning: FontKerning::Auto,
        variations: &[],
    };
    // A worker has no document: the default measurer.
    let m = ctx.realm().host_defined().get::<super::DomState>().map(|s| s.measurer.borrow().clone());
    let m = m.unwrap_or_else(super::geometry::text_measurer);
    let line = m.line_metrics(&q);
    let all = [m.measure(&text, &q), line.ascent, line.descent].map(JsValue::from);
    Ok(JsArray::from_iter(all, ctx).into())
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
        // shortcut: `hanging` draws as `top` and `ideographic` as `bottom`;
        // give them their own baselines when a test measures them.
        "textBaseline" => CanvasOp::SetTextBaseline(match text(a, 0, ctx)?.as_str() {
            "top" | "hanging" => CanvasTextBaseline::Top,
            "middle" => CanvasTextBaseline::Middle,
            "bottom" | "ideographic" => CanvasTextBaseline::Bottom,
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
        "font" => {
            let Some(p) = parse_canvas_font(&text(a, 0, ctx)?) else {
                return Ok(JsValue::null());
            };
            let size = p.size_px;
            h.shared.borrow_mut().canvas_push(
                h.id,
                CanvasOp::SetFont {
                    size_px: p.size_px,
                    family: p.family,
                    weight: p.weight,
                    italic: p.italic,
                },
            );
            return Ok(JsValue::from(size));
        }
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
            let Some((source, taints)) = image_source(a.first(), Some(&h), ctx) else {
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
    let mut doc = h.shared.borrow_mut();
    doc.canvas_push(h.id, op);
    if tainted {
        doc.canvas_taint(h.id);
    }
    Ok(JsValue::undefined())
}

/// An `<img>` or `<canvas>` element as an image source, drawn on the canvas `on`
/// (`None`: for a pattern). E143-M10: and whether it taints what it is drawn on;
/// the image is taken now, so what is checked is what is painted.
fn image_source(
    v: Option<&JsValue>,
    on: Option<&NodeHandle>,
    ctx: &mut Context,
) -> Option<(CanvasImageSrc, bool)> {
    let h = v?.as_object()?.downcast_ref::<NodeHandle>()?.clone();
    let tag = h.shared.borrow().tag_name(h.id).map(str::to_string);
    match tag.as_deref()? {
        "img" => {
            let (image, tainted) = super::resource::drawn(ctx, &h)?;
            Some((CanvasImageSrc::Image(image), tainted))
        }
        "canvas" => {
            let tainted = h.shared.borrow().canvas_tainted(h.id);
            // A canvas of another document has no id in this one: its bitmap.
            if on.is_some_and(|on| !Rc::ptr_eq(&on.shared, &h.shared)) {
                let bm = bitmap(&h, ctx);
                let png = CanvasImage::new(encode_png(bm.0, bm.1, &bm.2));
                return Some((CanvasImageSrc::Image(png), tainted));
            }
            Some((CanvasImageSrc::Canvas(h.id), tainted))
        }
        _ => None,
    }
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
/// `gradient(x0, y0, r0, x1, y1, r1)` → a radial one.
fn gradient(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let mut f = [0.0f32; 6];
    for (i, slot) in f.iter_mut().enumerate() {
        *slot = num(args, i, ctx)?;
    }
    let kind = if args.len() >= 6 {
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

/// `pattern(image, repetition)` → a `CanvasPattern`. A `<canvas>` source is
/// snapshotted now (its size and op list), as the spec copies its bitmap.
// shortcut: a snapshot whose ops draw yet another canvas leaves that inner
// draw unflattened (paint skips it); flatten here if a test nests them.
fn pattern(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let rep = text(args, 1, ctx)?; // E143-M10: before the source, as in `op`
    let Some((mut source, tainted)) = image_source(args.first(), None, ctx) else {
        return Ok(JsValue::null());
    };
    if let CanvasImageSrc::Canvas(id) = source {
        let h = node(args, 0)?;
        let doc = h.shared.borrow();
        let dim = |k: &str, d: f32| {
            doc.get_attribute(id, k)
                .and_then(|s| s.trim().parse::<f32>().ok())
                .unwrap_or(d)
        };
        source = CanvasImageSrc::CanvasSnapshot {
            backing: (dim("width", 300.0), dim("height", 150.0)),
            ops: doc
                .canvas_ops(id)
                .map(<[CanvasOp]>::to_vec)
                .unwrap_or_default(),
        };
    }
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

/// The canvas's whole bitmap so far (width, height, straight RGBA), through
/// paint's rasterizer, reusing the last result while the op list is unchanged.
fn bitmap(h: &NodeHandle, ctx: &mut Context) -> Rc<(u32, u32, Vec<u8>)> {
    let res = super::loader_and_base(ctx);
    let doc = h.shared.borrow();
    let ops = doc.canvas_ops(h.id).unwrap_or_default();
    let dim = |k: &str, d: u32| {
        doc.get_attribute(h.id, k)
            .and_then(|s| s.trim().parse::<f64>().ok())
            .filter(|n| n.is_finite() && *n >= 0.0)
            .map_or(d, |n| n as u32)
    };
    let (w, ht) = (dim("width", 300), dim("height", 150));
    let hit = PIXELS.with(|c| match &*c.borrow() {
        Some((of, id, o, px))
            if std::ptr::eq(of.as_ptr(), Rc::as_ptr(&h.shared))
                && (*id, px.0, px.1) == (h.id, w, ht)
                && o == ops =>
        {
            Some(px.clone())
        }
        _ => None,
    });
    if let Some(px) = hit {
        return px;
    }
    let res = res.as_ref().map(|(l, b)| (*l, b));
    let px = RASTERIZER
        .with(Cell::get)
        .and_then(|f| f(&doc, h.id, res))
        .unwrap_or_else(|| (w, ht, vec![0; (w * ht * 4) as usize]));
    let px = Rc::new(px);
    PIXELS.with(|c| {
        *c.borrow_mut() = Some((Rc::downgrade(&h.shared), h.id, ops.to_vec(), px.clone()));
    });
    px
}

/// E143-M10: every reader of a canvas's pixels starts here: a `SecurityError`
/// for a tainted one.
fn readable(h: &NodeHandle, ctx: &mut Context) -> JsResult<Rc<(u32, u32, Vec<u8>)>> {
    if h.shared.borrow().canvas_tainted(h.id) {
        let message = "The canvas has been tainted by cross-origin data.";
        return Err(super::interfaces::dom_err(ctx, "SecurityError", message));
    }
    Ok(bitmap(h, ctx))
}

/// `pixels(canvas, x, y, w, h)`: a `Uint8ClampedArray` of the `w`×`h` rect at
/// `(x, y)` (integers, `w`/`h` > 0); pixels outside the bitmap are transparent.
fn pixels(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let h = node(args, 0)?;
    let (x, y) = (num(args, 1, ctx)? as i64, num(args, 2, ctx)? as i64);
    let (w, ht) = (num(args, 3, ctx)? as i64, num(args, 4, ctx)? as i64);
    let bm = readable(&h, ctx)?;
    let (bw, bh, src) = (bm.0 as i64, bm.1 as i64, &bm.2);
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
    let buf = JsArrayBuffer::from_object(super::blob::array_buffer(&out, ctx)?)?;
    Ok(JsUint8ClampedArray::from_array_buffer(buf, ctx)?.into())
}

/// `png(canvas)`: the bitmap as PNG bytes (an `ArrayBuffer`).
fn png(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let h = node(args, 0)?;
    let bm = readable(&h, ctx)?;
    Ok(super::blob::array_buffer(&encode_png(bm.0, bm.1, &bm.2), ctx)?.into())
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

/// A parsed subset of the CSS `font` shorthand. MVP scope (documented limits):
/// recognizes leading `italic`/`oblique`, a `bold`/`normal`/numeric weight, a
/// size token with a `px`/`pt`/`em`/`%` unit, and a comma-joined family list.
/// Other shorthand parts (font-variant, line-height, font-stretch) are ignored.
/// Units: `px` 1:1; `pt`→px ×4/3; `em`/`%` are treated relative to a 10px base
/// (`em`→×10, `%`→/100×10) since this recorder has no element context.
pub(crate) struct ParsedFont {
    pub size_px: f32,
    pub family: Vec<String>,
    pub weight: u16,
    pub italic: bool,
}

/// Parse the `font` shorthand subset. Returns `None` if no size token is found
/// (a size is required by the spec; an unparseable font is ignored on set).
pub(crate) fn parse_canvas_font(s: &str) -> Option<ParsedFont> {
    let mut italic = false;
    let mut weight: u16 = 400;
    let mut size_px: Option<f32> = None;
    // Tokens up to and including the size token are style/weight/size; everything
    // after the size token is the family (which may itself contain commas/spaces).
    let trimmed = s.trim();
    // Find the size token first by scanning whitespace-split tokens.
    let mut size_end = 0usize; // byte offset just past the size token
    let mut found = false;
    let mut search_from = 0usize;
    for tok in trimmed.split_whitespace() {
        // Locate this token's byte range within `trimmed`.
        let off = trimmed[search_from..].find(tok).unwrap() + search_from;
        search_from = off + tok.len();
        let lower = tok.to_ascii_lowercase();
        if let Some(px) = parse_size_token(&lower) {
            size_px = Some(px);
            size_end = off + tok.len();
            found = true;
            break;
        }
        match lower.as_str() {
            "italic" | "oblique" => italic = true,
            "bold" => weight = 700,
            "normal" => weight = 400,
            _ => {
                if let Ok(w) = lower.parse::<u16>() {
                    if (100..=900).contains(&w) {
                        weight = w;
                    }
                }
            }
        }
    }
    if !found {
        return None;
    }
    let size_px = size_px?;
    // Remainder = family list (comma-separated; strip quotes + whitespace).
    let family: Vec<String> = trimmed[size_end..]
        .split(',')
        .map(|f| f.trim().trim_matches(['"', '\'']).to_string())
        .filter(|f| !f.is_empty())
        .collect();
    let family = if family.is_empty() {
        vec!["sans-serif".to_string()]
    } else {
        family
    };
    Some(ParsedFont {
        size_px,
        family,
        weight,
        italic,
    })
}

/// Parse a size token like `16px`/`12pt`/`2em`/`150%` into px. `None` if the
/// token does not end in a recognized unit or the numeric part is invalid.
fn parse_size_token(tok: &str) -> Option<f32> {
    let (num, factor) = if let Some(n) = tok.strip_suffix("px") {
        (n, 1.0)
    } else if let Some(n) = tok.strip_suffix("pt") {
        (n, 4.0 / 3.0)
    } else if let Some(n) = tok.strip_suffix("em") {
        (n, 10.0)
    } else if let Some(n) = tok.strip_suffix('%') {
        (n, 10.0 / 100.0)
    } else {
        return None;
    };
    let v: f32 = num.parse().ok()?;
    if v.is_finite() && v > 0.0 {
        Some(v * factor)
    } else {
        None
    }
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
    stops: Rc<RefCell<Vec<(f32, CanvasColor)>>>,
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
        CanvasGradient {
            kind: self.kind,
            stops: self.stops.borrow().clone(),
        }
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
    let Some(rgba) = starfish_css::parse_color(&color_str) else {
        return Ok(JsValue::undefined());
    };
    let obj = match this.as_object() {
        Some(o) => o,
        None => return Ok(JsValue::undefined()),
    };
    if let Some(g) = obj.downcast_ref::<CanvasGradientObj>() {
        g.stops
            .borrow_mut()
            .push((offset as f32, color_to_canvas(rgba)));
    }
    Ok(JsValue::undefined())
}
