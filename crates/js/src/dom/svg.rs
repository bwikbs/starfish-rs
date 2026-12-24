//! E117-M1: the natives of `svg.js` — the document's SMIL timeline
//! (`Document::smil_time`) at the script clock. E117-M2: what a length
//! unit is in px for an element (`unitPx`). E117-M3: what SMIL animates an
//! attribute to now (`animated`) and the styles it gives (`smil_styled`),
//! through the sampler paint registers.

use boa_engine::object::builtins::JsArray;
use boa_engine::object::ObjectInitializer;
use boa_engine::{js_string, Context, JsData, JsResult, JsValue, NativeFunction, Source};
use boa_gc::{Finalize, Trace};

use starfish_css::Rgba;
use starfish_dom::{Document, NodeId};
use starfish_style::{style_tree_vp, ComputedStyle, StyledTree};

use super::{DomState, NodeHandle};

const SHIM: &str = include_str!("svg.js");
const DOM: &str = include_str!("svg_dom.js");

/// Realm host-defined: `svg_dom.js` ran (E117-M5).
#[derive(Trace, Finalize, JsData)]
struct SvgDom;

/// Evaluate `svg.js`. Runs after `interfaces::install`.
pub(crate) fn install(ctx: &mut Context) -> JsResult<()> {
    run(SHIM, ctx)
}

/// E117-M5: evaluate `svg_dom.js` once per realm — when a script first
/// meets an SVG element (`wrap_node`) or an SVG DOM type (`native.full`).
pub(crate) fn ensure_dom(ctx: &mut Context) {
    if ctx.realm().host_defined().get::<SvgDom>().is_some() {
        return;
    }
    ctx.realm().host_defined_mut().insert(SvgDom);
    if let Err(e) = run(DOM, ctx) {
        debug_assert!(false, "svg_dom shim failed: {e}");
    }
}

fn full(_t: &JsValue, _a: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    ensure_dom(ctx);
    Ok(JsValue::undefined())
}

/// Evaluate a shim and call it with the natives.
fn run(code: &str, ctx: &mut Context) -> JsResult<()> {
    let shim = ctx.eval(Source::from_bytes(code))?;
    let shim = shim
        .as_callable()
        .ok_or_else(|| super::type_err("svg shim is not a function"))?;
    let native = ObjectInitializer::new(ctx)
        .function(NativeFunction::from_fn_ptr(full), js_string!("full"), 0)
        .function(NativeFunction::from_fn_ptr(time), js_string!("time"), 0)
        .function(NativeFunction::from_fn_ptr(paused), js_string!("paused"), 0)
        .function(NativeFunction::from_fn_ptr(set), js_string!("set"), 2)
        .function(
            NativeFunction::from_fn_ptr(unit_px),
            js_string!("unitPx"),
            2,
        )
        .function(
            NativeFunction::from_fn_ptr(animated),
            js_string!("animated"),
            2,
        )
        .function(NativeFunction::from_fn_ptr(bbox), js_string!("bbox"), 1)
        .function(NativeFunction::from_fn_ptr(transform), js_string!("transform"), 6)
        .function(
            NativeFunction::from_fn_ptr(intervals),
            js_string!("intervals"),
            1,
        )
        .function(NativeFunction::from_fn_ptr(events), js_string!("events"), 2)
        .function(
            NativeFunction::from_fn_ptr(add_instance),
            js_string!("addInstance"),
            3,
        )
        .function(NativeFunction::from_fn_ptr(length), js_string!("length"), 1)
        .function(
            NativeFunction::from_fn_ptr(point_at),
            js_string!("pointAt"),
            2,
        )
        .build();
    shim.call(&JsValue::undefined(), &[native.into()], ctx)
        .map(drop)
}

/// E117-M3: the attribute and CSS values SMIL gives a document at a time
/// (seconds of document time), as (target, name, value), with the document
/// they make (none for no value).
pub type SmilSampler = fn(&Document, f32) -> (Vec<(NodeId, String, String)>, Option<Document>);

/// A sample, and the styles of its document once asked for.
struct Sample {
    values: Vec<(NodeId, String, String)>,
    doc: Option<Document>,
    styled: std::cell::OnceCell<std::rc::Rc<StyledTree>>,
}

thread_local! {
    static SAMPLER: std::cell::Cell<Option<SmilSampler>> = const { std::cell::Cell::new(None) };
    /// The last sample: (document, its mutation version, time bits).
    static LAST: std::cell::RefCell<Option<(usize, u64, u32, std::rc::Rc<Sample>)>> =
        const { std::cell::RefCell::new(None) };
}

/// The document's SMIL sample at the script clock.
fn sample(state: &DomState) -> Option<std::rc::Rc<Sample>> {
    let sampler = SAMPLER.get()?;
    let now = state.timers.borrow().now_ms as f64 / 1000.0;
    let doc = state.doc.borrow();
    let time = doc.smil_time(now) as f32;
    let key = (
        &*doc as *const Document as usize,
        doc.mutation_version(),
        time.to_bits(),
    );
    LAST.with_borrow_mut(|last| match last {
        Some((d, v, t, s)) if (*d, *v, *t) == key => Some(s.clone()),
        _ => {
            let (values, applied) = sampler(&doc, time);
            let s = std::rc::Rc::new(Sample {
                values,
                doc: applied,
                styled: Default::default(),
            });
            *last = Some((key.0, key.1, key.2, s.clone()));
            Some(s)
        }
    })
}

/// The styles of the document as SMIL animates it now, or `None` when
/// nothing is animated (then they are `DomState::styled`).
pub(crate) fn smil_styled(state: &DomState) -> Option<std::rc::Rc<StyledTree>> {
    let s = sample(state)?;
    let doc = s.doc.as_ref()?;
    let tree = s.styled.get_or_init(|| {
        let sheets = state.sheets();
        std::rc::Rc::new(style_tree_vp(doc, &sheets, state.viewport.get()))
    });
    Some(tree.clone())
}

/// E117-M4: the geometry of a shape element, which paint knows.
#[derive(Clone, Copy)]
pub struct SvgGeometry {
    /// The user-space bounding box `[x, y, width, height]`.
    pub bbox: fn(&Document, &StyledTree, NodeId) -> Option<[f64; 4]>,
    /// The length of its path.
    pub length: fn(&Document, &StyledTree, NodeId) -> Option<f64>,
    /// The point at a distance along its path.
    pub point_at: fn(&Document, &StyledTree, NodeId, f64) -> Option<[f64; 2]>,
}

/// E117-M4: the SMIL timing of a document, which paint knows.
#[derive(Clone, Copy)]
pub struct SmilTimeline {
    /// An animation element's `(begin, end)` intervals and simple duration.
    pub intervals: fn(&Document, NodeId) -> Option<(Vec<(f64, f64)>, Option<f64>)>,
    /// The (time, element, begin 0 / end 1 / repeat 2, iteration) in
    /// `(t0, t1]`, and the first such time after `t1`.
    #[allow(clippy::type_complexity)]
    pub events: fn(&Document, f64, f64) -> (Vec<(f64, NodeId, u8, u32)>, Option<f64>),
}

thread_local! {
    static GEOMETRY: std::cell::Cell<Option<SvgGeometry>> = const { std::cell::Cell::new(None) };
    static TIMELINE: std::cell::Cell<Option<SmilTimeline>> = const { std::cell::Cell::new(None) };
}

/// What animation elements report of their timing from now on (per
/// thread). Without one they have no interval and send no events.
pub fn set_smil_timeline(t: SmilTimeline) {
    TIMELINE.set(Some(t));
}

/// `intervals(element)`: `[[begin, end], …, dur]` (dur null for
/// indefinite), or null.
fn intervals(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let el = NodeHandle::from_this(args.first().unwrap_or(&JsValue::undefined()))?;
    let found = {
        let host = ctx.realm().host_defined();
        let state = host.get::<DomState>();
        match (TIMELINE.get(), state) {
            (Some(t), Some(state)) => (t.intervals)(&state.doc.borrow(), el.id),
            _ => None,
        }
    };
    let Some((ivs, dur)) = found else {
        return Ok(JsValue::null());
    };
    let mut out: Vec<JsValue> = Vec::new();
    for (b, e) in ivs {
        out.push(JsArray::from_iter([JsValue::from(b), JsValue::from(e)], ctx).into());
    }
    out.push(dur.map_or(JsValue::null(), JsValue::from));
    Ok(JsArray::from_iter(out, ctx).into())
}

/// `events(t0, t1)`: `[[[time, element, kind, iteration], …], next]`.
fn events(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let t0 = args.first().cloned().unwrap_or_default().to_number(ctx)?;
    let t1 = args.get(1).cloned().unwrap_or_default().to_number(ctx)?;
    let found = {
        let host = ctx.realm().host_defined();
        let state = host.get::<DomState>();
        match (TIMELINE.get(), state) {
            (Some(t), Some(state)) => Some((t.events)(&state.doc.borrow(), t0, t1)),
            _ => None,
        }
    };
    let (list, next) = found.unwrap_or_default();
    let mut rows: Vec<JsValue> = Vec::new();
    for (t, id, kind, iter) in list {
        let el = super::wrap_node(id, ctx)?;
        let row = [
            JsValue::from(t),
            el.into(),
            JsValue::from(kind),
            JsValue::from(iter),
        ];
        rows.push(JsArray::from_iter(row, ctx).into());
    }
    let rows = JsArray::from_iter(rows, ctx);
    Ok(JsArray::from_iter(
        [rows.into(), next.map_or(JsValue::null(), JsValue::from)],
        ctx,
    )
    .into())
}

/// `addInstance(element, time, end)`: an instance time for its timing.
fn add_instance(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let el = NodeHandle::from_this(args.first().unwrap_or(&JsValue::undefined()))?;
    let time = args.get(1).cloned().unwrap_or_default().to_number(ctx)?;
    let end = args.get(2).is_some_and(JsValue::to_boolean);
    if time.is_finite() {
        el.shared.borrow_mut().add_smil_instance(el.id, time, end);
    }
    Ok(JsValue::undefined())
}

/// What `getBBox` / `getTotalLength` / `getPointAtLength` measure from now
/// on (per thread). Without one they find nothing.
pub fn set_svg_geometry(g: SvgGeometry) {
    GEOMETRY.set(Some(g));
}

/// `f` with the document as SMIL animates it now and the element of
/// `args[0]`.
fn with_geometry<R>(
    args: &[JsValue],
    ctx: &Context,
    f: impl FnOnce(SvgGeometry, &Document, &StyledTree, NodeId) -> Option<R>,
) -> JsResult<Option<R>> {
    let el = NodeHandle::from_this(args.first().unwrap_or(&JsValue::undefined()))?;
    let host = ctx.realm().host_defined();
    let (Some(g), Some(state)) = (GEOMETRY.get(), host.get::<DomState>()) else {
        return Ok(None);
    };
    let sample = sample(state);
    let smil = smil_styled(state);
    let styled = state.animated();
    let styled = smil.as_deref().unwrap_or(&styled);
    let live = state.doc.borrow();
    let doc = sample
        .as_ref()
        .and_then(|s| s.doc.as_ref())
        .unwrap_or(&live);
    Ok(f(g, doc, styled, el.id))
}

/// `bbox(element)`: `[x, y, width, height]`, or null.
fn bbox(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let mut found = with_geometry(args, ctx, |g, doc, styled, id| (g.bbox)(doc, styled, id))?;
    if found.is_none() {
        let el = NodeHandle::from_this(args.first().unwrap_or(&JsValue::undefined()))?;
        let text = matches!(el.shared.borrow().tag_name(el.id), Some("text" | "tspan" | "textPath"));
        let b = if text { super::geometry::svg_text_box(ctx, el.id)? } else { None };
        found = b.map(|b| [b.x, b.y, b.width, b.height].map(f64::from));
    }
    match found {
        Some(b) => {
            Ok(boa_engine::object::builtins::JsArray::from_iter(b.map(JsValue::from), ctx).into())
        }
        None => Ok(JsValue::null()),
    }
}

/// E148-M4: `transform(element, hasAttribute)`: the `transform-box` of an element a
/// style moves, or null. `transform(element, attribute, x, y, width, height)`: the
/// matrix, percentages of that box; `attribute`: the one of the attribute, or null.
fn transform(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let el = NodeHandle::from_this(args.first().unwrap_or(&JsValue::undefined()))?;
    let Some((s, _)) = super::computed::style_of(&el, None, ctx) else {
        return Ok(JsValue::null());
    };
    let attr = args.get(1).cloned().unwrap_or_default();
    if args.len() < 6 {
        let moved = starfish_layout::moves_svg(&s, attr.to_boolean());
        let of = s.space.as_deref().copied().unwrap_or_default().transform_box;
        let of = moved.then(|| js_string!(format!("{of:?}")));
        return Ok(of.map_or(JsValue::null(), JsValue::from));
    }
    let mut n = [0f32; 4];
    for (n, v) in n.iter_mut().zip(&args[2..]) {
        *n = v.to_number(ctx)? as f32;
    }
    let mut m = [0f32; 6];
    if let Some(a) = attr.as_object() {
        for (i, m) in m.iter_mut().enumerate() {
            *m = a.get(i, ctx)?.to_number(ctx)? as f32;
        }
    }
    let bb = starfish_layout::Rect { x: n[0], y: n[1], width: n[2], height: n[3] };
    let m = starfish_layout::svg_transform(&s, &bb, attr.is_object().then_some(m));
    Ok(boa_engine::object::builtins::JsArray::from_iter(m.map(JsValue::from), ctx).into())
}

/// `length(element)`: the length of its path, or null.
fn length(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let l = with_geometry(args, ctx, |g, doc, styled, id| (g.length)(doc, styled, id))?;
    Ok(l.map_or(JsValue::null(), JsValue::from))
}

/// `pointAt(element, distance)`: `[x, y]`, or null.
fn point_at(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let d = args.get(1).cloned().unwrap_or_default().to_number(ctx)?;
    match with_geometry(args, ctx, |g, doc, styled, id| (g.point_at)(doc, styled, id, d))? {
        Some(p) => {
            Ok(boa_engine::object::builtins::JsArray::from_iter(p.map(JsValue::from), ctx).into())
        }
        None => Ok(JsValue::null()),
    }
}

/// What `animVal` reads from now on (per thread). Without one it is
/// `baseVal`.
pub fn set_smil_sampler(s: SmilSampler) {
    SAMPLER.set(Some(s));
}

/// E117-M3: the SVG paint properties, which paint reads from the
/// presentation attribute or the inline style: (name, initial, inherited).
// shortcut: not from style sheets, unlike paint (E137-M1); ask
// `ComputedStyle::svg_property` when a script needs those.
const PAINT_PROPS: &[(&str, &str, bool)] = &[
    ("fill", "rgb(0, 0, 0)", true),
    ("stroke", "none", true),
    ("stroke-width", "1px", true),
    ("fill-opacity", "1", true),
    ("stroke-opacity", "1", true),
    ("stop-color", "rgb(0, 0, 0)", false),
    ("stop-opacity", "1", false),
    ("flood-color", "rgb(0, 0, 0)", false),
    ("flood-opacity", "1", false),
    ("lighting-color", "rgb(255, 255, 255)", false),
];

/// The computed value of one of `PAINT_PROPS` for `el` (whose `color` is
/// `color`), in the document as SMIL animates it now; `None` for another
/// property.
pub(crate) fn paint_property(
    state: &DomState,
    el: NodeId,
    name: &str,
    color: Rgba,
) -> Option<String> {
    let &(_, initial, inherited) = PAINT_PROPS.iter().find(|p| p.0 == name)?;
    let sample = sample(state);
    let styled = state.animated();
    let live = state.doc.borrow();
    let doc = sample
        .as_ref()
        .and_then(|s| s.doc.as_ref())
        .unwrap_or(&live);
    let in_svg = |n: NodeId| {
        std::iter::successors(Some(n), |&a| doc.parent(a)).any(|a| doc.tag_name(a) == Some("svg"))
    };
    let mut at = Some(el);
    while let Some(n) = at.filter(|&n| doc.tag_name(n).is_some()) {
        let style = match sample.is_some() {
            true => doc.get_attribute(n, "style").and_then(|s| inline_prop(s, name)),
            // E139-M3: as the cascade and the animations leave it.
            false => styled.get(n).and_then(|s| s.svg_text(name)),
        };
        if style.as_deref() == Some("initial") {
            break;
        }
        let own = style.or_else(|| {
            in_svg(n)
                .then(|| doc.get_attribute(n, name))
                .flatten()
                .map(str::to_string)
        });
        if let Some(v) = own
            .as_deref()
            .map(str::trim)
            .filter(|v| !v.eq_ignore_ascii_case("inherit"))
        {
            if let Some(v) = paint_value(name, v, color) {
                return Some(v);
            }
        } else if own.is_none() && !inherited {
            break;
        }
        at = doc.parent(n);
    }
    Some(initial.to_string())
}

/// The last `name: value` of an inline style.
fn inline_prop(style: &str, name: &str) -> Option<String> {
    style
        .split(';')
        .filter_map(|d| d.split_once(':'))
        .rfind(|(k, _)| k.trim().eq_ignore_ascii_case(name))
        .map(|(_, v)| v.trim().to_string())
}

/// `v` as a computed value of the paint property `name`, or `None` when
/// it is not one.
fn paint_value(name: &str, v: &str, color: Rgba) -> Option<String> {
    if name.ends_with("opacity") {
        let n = match v.strip_suffix('%') {
            Some(p) => p.trim().parse::<f32>().ok()? / 100.0,
            None => v.parse::<f32>().ok()?,
        };
        return Some(format!("{}", n.clamp(0.0, 1.0)));
    }
    if name == "stroke-width" {
        return match v.parse::<f32>() {
            Ok(n) => Some(format!("{n}px")),
            Err(_) => Some(v.to_string()),
        };
    }
    if v.eq_ignore_ascii_case("none") && matches!(name, "fill" | "stroke") {
        return Some("none".into());
    }
    if v.starts_with("url(") {
        return Some(v.to_string());
    }
    if v.eq_ignore_ascii_case("currentcolor") {
        return Some(starfish_css::serialize_rgba(color));
    }
    starfish_css::parse_color(v).map(starfish_css::serialize_rgba)
}

/// `animated(element, name)`: the value SMIL animates `name` of `element`
/// to now, or null.
fn animated(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let el = NodeHandle::from_this(args.first().unwrap_or(&JsValue::undefined()))?;
    let name = args
        .get(1)
        .cloned()
        .unwrap_or_default()
        .to_string(ctx)?
        .to_std_string_escaped();
    let host = ctx.realm().host_defined();
    let s = host.get::<DomState>().and_then(sample);
    let found = s.and_then(|s| {
        s.values
            .iter()
            .rfind(|(id, n, _)| *id == el.id && *n == name)
            .map(|(_, _, value)| JsValue::from(js_string!(value.as_str())))
    });
    Ok(found.unwrap_or(JsValue::null()))
}

/// The script clock in seconds, with the document.
fn clock<R>(ctx: &Context, f: impl FnOnce(f64, &DomState) -> R) -> Option<R> {
    let host = ctx.realm().host_defined();
    let state = host.get::<DomState>()?;
    let now = state.timers.borrow().now_ms as f64 / 1000.0;
    Some(f(now, state))
}

/// `time()`: the document time (seconds).
fn time(_t: &JsValue, _a: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let t = clock(ctx, |now, s| s.doc.borrow().smil_time(now));
    Ok(JsValue::from(t.unwrap_or(0.0)))
}

/// `paused()`: whether a script paused the timeline.
fn paused(_t: &JsValue, _a: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let p = clock(ctx, |now, s| s.doc.borrow().smil_paused(now));
    Ok(JsValue::from(p.unwrap_or(false)))
}

/// `set(time, paused)`: the document time is `time` from now on.
fn set(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let time = args.first().cloned().unwrap_or_default().to_number(ctx)?;
    let paused = args.get(1).is_some_and(JsValue::to_boolean);
    clock(ctx, |now, s| {
        s.doc.borrow_mut().set_smil_clock(now, time, paused)
    });
    Ok(JsValue::undefined())
}

/// `unitPx(element, unit)`: one `unit` in px for `element` (its computed
/// font, the root's, the viewport), or null.
fn unit_px(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let el = NodeHandle::from_this(args.first().unwrap_or(&JsValue::undefined()))?;
    let unit = args
        .get(1)
        .cloned()
        .unwrap_or_default()
        .to_string(ctx)?
        .to_std_string_escaped();
    let host = ctx.realm().host_defined();
    let Some(state) = host.get::<DomState>() else {
        return Ok(JsValue::null());
    };
    let tree = state.animated(); // E139-M10
    let root = {
        let doc = state.doc.borrow();
        doc.children(doc.root())
            .into_iter()
            .find(|&n| doc.tag_name(n).is_some())
    };
    let style = |id| tree.get(id).cloned().unwrap_or_else(ComputedStyle::initial);
    let (own, root) = (
        style(el.id),
        root.map_or_else(ComputedStyle::initial, style),
    );
    let px = starfish_style::unit_px(&own, &root, state.viewport.get(), &unit);
    Ok(px.map_or(JsValue::null(), |p| JsValue::from(p as f64)))
}
