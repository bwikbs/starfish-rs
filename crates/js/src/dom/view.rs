//! E105-M3b: the window around the document — its size, scroll position and
//! media — as scripts see it (`view.js`), and what the host tells and asks
//! about it. A page rendered without a window has one 4:3 of its width, which
//! only its scripts scroll.

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;

use boa_engine::object::builtins::JsArray;
use boa_engine::object::ObjectInitializer;
use boa_engine::{
    js_string, Context, Finalize, JsObject, JsResult, JsString, JsValue,
    Trace,
};
use starfish_css::parse_media_query;
use starfish_dom::{NodeId, Pointer, PointerType};
use starfish_style::{media_matches, PointerKind, Viewport};

use super::{geometry, type_err, wrap_node, DomState, NativeFn, NodeHandle};
use crate::HostRequest;

const SHIM: &str = include_str!("view.js");

/// Observer rounds that animation frames cause before the next `reset`: a
/// page drained in virtual time must not lay itself out thousands of times.
const MAX_ROUNDS: u32 = 100;

/// What an `update` depends on: the document's version, the window's size and
/// scroll position.
type Seen = (u64, (f32, f32), (f32, f32));

/// Window state in `DomState`.
#[derive(Trace, Finalize, Default)]
pub(crate) struct View {
    /// How far the window is scrolled (CSS px).
    #[unsafe_ignore_trace]
    pub scroll: Cell<(f32, f32)>,
    /// E185: the visual viewport's scale and its place in the window, once there was one.
    #[unsafe_ignore_trace]
    zoom: Cell<Option<[f32; 3]>>,
    /// The height of the page the host shows; `None` before the first frame
    /// and without a window.
    #[unsafe_ignore_trace]
    page_height: Cell<Option<f32>>,
    /// `view.js`'s hooks.
    hooks: boa_gc::GcRefCell<Option<JsObject>>,
    /// Some observer has a target.
    #[unsafe_ignore_trace]
    watching: Cell<bool>,
    /// What the observers were last run for (`None`: a new one waits).
    #[unsafe_ignore_trace]
    seen: Cell<Option<Seen>>,
    #[unsafe_ignore_trace]
    rounds: Cell<u32>,
    /// E177-M1: the active pointers, by `pointerId`.
    #[unsafe_ignore_trace]
    pointers: RefCell<BTreeMap<u32, Held>>,
}

/// An active pointer (Pointer Events).
#[derive(Clone, Copy, Default)]
struct Held {
    pointer: Pointer,
    /// It has a button down, or is a finger on the screen.
    down: bool,
    /// The element that has it, and the one that is to have it from its next event on
    /// (`setPointerCapture`).
    captor: Option<NodeId>,
    pending: Option<NodeId>,
}

fn with<R>(ctx: &Context, f: impl FnOnce(&DomState) -> R) -> Option<R> {
    ctx.realm().host_defined().get::<DomState>().map(f)
}

/// E177-M3: the host says that the user points with fingers (`pointer: coarse`).
pub(crate) fn touch_screen(ctx: &Context) -> bool {
    with(ctx, |s| s.viewport.get().prefs.pointer == PointerKind::Coarse).unwrap_or(false)
}

/// Evaluate `view.js` with its natives. Runs after the interface objects and
/// the timers exist.
pub(crate) fn install(ctx: &mut Context) {
    if let Err(e) = try_install(ctx) {
        debug_assert!(false, "view shim failed: {e}");
    }
}

fn try_install(ctx: &mut Context) -> JsResult<()> {
    let shim = ctx.eval_shared(SHIM)?;
    let shim = shim.as_callable().ok_or_else(|| type_err("view shim is not a function"))?;
    let natives: [(&str, NativeFn); 22] = [
        ("size", size),
        ("zoom", zoom), // E185
        ("offset", offset),
        ("scrollWindow", scroll_window),
        ("scrollElement", scroll_element),
        ("scrollable", scrollable),
        ("box", box_of),
        ("boxes", boxes_of),
        ("rangeBoxes", range_boxes), // E151-M3
        ("pointIn", point_in), // E156-M1
        ("elementsAt", elements_at),
        ("matches", matches),
        ("watch", watch),
        ("report", super::report::report_error), // E150-M8: `onerror`, too
        ("capture", capture), // E105-M4, E177-M1
        ("capturing", capturing),
        ("pressed", pressed),
        ("open", super::write::open),
        ("write", super::write::write),
        ("writeln", super::write::writeln),
        ("close", super::write::close),
        ("readyState", super::write::ready_state),
    ];
    let mut init = ObjectInitializer::new(ctx);
    for (name, f) in natives {
        init.function(super::on_arg(f), JsString::from(name), 0);
    }
    let native = init.build();
    let hooks = shim.call(&JsValue::undefined(), &[native.into()], ctx)?;
    with(ctx, |s| *s.view.hooks.borrow_mut() = hooks.as_object());
    Ok(())
}

/// E177-M1: `capture(id, element | null)`: the pointer's events go there from its next one on.
fn capture(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let node = args.get(1).and_then(|v| v.as_object()).and_then(|o| o.downcast_ref::<NodeHandle>().map(|h| h.id));
    with(ctx, |s| {
        if let Some(p) = s.view.pointers.borrow_mut().get_mut(&(num(args, 0) as u32)) {
            p.pending = node;
        }
    });
    Ok(JsValue::undefined())
}

/// `capturing(id)`: the element that `capture` was called with last.
fn capturing(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let id = num(args, 0) as u32;
    let node = with(ctx, |s| s.view.pointers.borrow().get(&id).and_then(|p| p.pending)).flatten();
    node.map_or(Ok(JsValue::null()), |n| wrap_node(n, ctx).map(JsValue::from))
}

/// `pressed(id)`: whether that pointer is down; `undefined` when there is no such pointer.
fn pressed(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let id = num(args, 0);
    let down = with(ctx, |s| s.view.pointers.borrow().get(&(id as u32)).map(|p| p.down)).flatten();
    // The mouse is there before it first moves.
    let down = down.or((id == 1.0).then_some(false)).filter(|_| id.fract() == 0.0);
    Ok(down.map_or(JsValue::undefined(), JsValue::from))
}

/// An event of `pointer` is about to be fired in this document.
pub(crate) fn arrive(ctx: &Context, pointer: Pointer, down: bool) {
    with(ctx, |s| {
        let mut pointers = s.view.pointers.borrow_mut();
        // Fingers that are up and were not heard of again (in a frame).
        pointers.retain(|&id, p| id == pointer.id || p.down || p.pointer.kind != PointerType::Touch);
        let held = pointers.entry(pointer.id).or_default();
        (held.pointer, held.down) = (pointer, down);
    });
}

/// The pointer `id` is no more.
pub(crate) fn gone(ctx: &Context, id: u32) {
    with(ctx, |s| s.view.pointers.borrow_mut().remove(&id));
}

/// `node` is to have the pointer `id` from its next event on.
pub(crate) fn set_capture(ctx: &Context, id: u32, node: Option<NodeId>) {
    with(ctx, |s| {
        if let Some(p) = s.view.pointers.borrow_mut().get_mut(&id) {
            p.pending = node;
        }
    });
}

/// The element that has the pointer `id`.
pub(crate) fn captured(ctx: &Context, id: u32) -> Option<NodeId> {
    with(ctx, |s| s.view.pointers.borrow().get(&id).and_then(|p| p.captor)).flatten()
}

/// "Process pending pointer capture" (Pointer Events §4.1.3.2), before each event of the
/// pointer `id`. Returns the element that has it now. `lose`: only the end of a capture;
/// the pointer goes to what is returned before that hears of the new one.
pub(crate) fn settle(ctx: &mut Context, id: u32, lose: bool) -> Option<NodeId> {
    let connected = |ctx: &Context, n: NodeId| with(ctx, |s| s.doc.borrow().is_connected(n)) == Some(true);
    let held = with(ctx, |s| s.view.pointers.borrow().get(&id).copied()).flatten()?;
    let pending = held.pending.filter(|&n| connected(ctx, n));
    if pending != held.pending {
        set_capture(ctx, id, None);
    }
    if pending == held.captor {
        return pending;
    }
    let tell = |ty: &str, node: NodeId, ctx: &mut Context| {
        // One that left the document lost it all the same: the document hears of that.
        let node = match connected(ctx, node) {
            true => node,
            false => with(ctx, |s| s.doc.borrow().root()).unwrap_or(node),
        };
        let Ok(node) = wrap_node(node, ctx) else { return };
        let Pointer { kind, primary, .. } = held.pointer;
        let args = [
            JsString::from(ty).into(),
            node.into(),
            id.into(),
            JsString::from(kind.name()).into(),
            primary.into(),
        ];
        hook(ctx, "captured", &args);
    };
    // Before the page hears of it: a listener may remove the element.
    let now = |ctx: &Context, captor: Option<NodeId>| {
        with(ctx, |s| {
            if let Some(p) = s.view.pointers.borrow_mut().get_mut(&id) {
                p.captor = captor;
            }
        });
    };
    if let Some(old) = held.captor {
        now(ctx, None);
        tell("lostpointercapture", old, ctx);
    }
    if let Some(new) = pending.filter(|_| !lose) {
        now(ctx, pending);
        tell("gotpointercapture", new, ctx);
    }
    pending
}

fn hook(ctx: &mut Context, name: &str, args: &[JsValue]) {
    let hooks = with(ctx, |s| s.view.hooks.borrow().clone()).flatten();
    let call = hooks.and_then(|h| h.get(JsString::from(name), ctx).ok());
    if let Some(f) = call.as_ref().and_then(JsValue::as_callable) {
        let run = f.call(&JsValue::undefined(), args, ctx).and_then(|steps| in_steps(&steps, ctx));
        if let Err(e) = run {
            super::script::record(ctx, format!("{e}"));
        }
    }
}

/// E145-M10: the rest of a hook that is a generator, with the microtasks after each step.
fn in_steps(steps: &JsValue, ctx: &mut Context) -> JsResult<()> {
    let Some(steps) = steps.as_object() else { return Ok(()) };
    let next = steps.get(js_string!("next"), ctx)?;
    let next = next.as_callable().ok_or_else(|| type_err("not a generator"))?;
    loop {
        let step = next.call(&steps.clone().into(), &[], ctx)?;
        crate::after_callback(ctx);
        let step = step.as_object().ok_or_else(|| type_err("not a step"))?;
        if step.get(js_string!("done"), ctx)?.to_boolean() {
            return Ok(());
        }
    }
}

/// The host shows the document in this viewport, scrolled by `scroll`, in a
/// page `page_height` high (`None`: not painted yet). Tells the scripts what
/// changed; they run when the caller drains the queues.
pub(crate) fn set(
    ctx: &mut Context,
    viewport: Viewport,
    mut scroll: (f32, f32),
    page_height: Option<f32>,
) {
    let changed = with(ctx, |s| {
        // Scripts scrolled, and the host does not know yet.
        let asked = |r: &HostRequest| matches!(r, HostRequest::Scroll(_));
        if s.requests.borrow().iter().any(asked) {
            scroll = s.view.scroll.get();
        }
        s.view.page_height.set(page_height);
        let old = s.viewport.replace(viewport);
        let resized = (old.width, old.height) != (viewport.width, viewport.height);
        let media = resized || old.prefs != viewport.prefs;
        if media {
            s.shown.take();
        }
        (resized, media, s.view.scroll.replace(scroll) != scroll)
    });
    if let Some((resized, media, moved)) = changed {
        if media || moved {
            hook(ctx, "changed", &[resized.into(), moved.into()]);
        }
    }
}

/// E185: the user zoomed the window, or moved it over the zoomed page.
pub(crate) fn set_zoom(ctx: &mut Context, new: [f32; 3]) {
    let old = with(ctx, |s| s.view.zoom.replace(Some(new))).flatten().unwrap_or([1.0, 0.0, 0.0]);
    if old != new {
        hook(ctx, "zoomed", &[(old[0] != new[0]).into(), (old[1..] != new[1..]).into()]);
    }
}

/// Run the observers if something they look at changed. Returns whether it
/// did. `frame`: as an animation frame of many.
pub(crate) fn update(ctx: &mut Context, frame: bool) -> bool {
    let due = with(ctx, |s| {
        let v = &s.view;
        let vp = s.viewport.get();
        let now = (s.doc.borrow().mutation_version(), (vp.width, vp.height), v.scroll.get());
        let rounds = v.rounds.get();
        if !v.watching.get() || v.seen.get() == Some(now) || frame && rounds >= MAX_ROUNDS {
            return false;
        }
        v.seen.set(Some(now));
        v.rounds.set(rounds + 1);
        true
    });
    if due == Some(true) {
        hook(ctx, "update", &[]);
    }
    due == Some(true)
}

/// A new host event: `update` may run again in animation frames.
pub(crate) fn reset_budget(ctx: &Context) {
    with(ctx, |s| s.view.rounds.set(0));
}

fn pair((x, y): (f32, f32), ctx: &mut Context) -> JsValue {
    JsArray::from_iter([JsValue::from(x), JsValue::from(y)], ctx).into()
}

fn node_arg(args: &[JsValue]) -> JsResult<NodeHandle> {
    NodeHandle::from_this(args.first().unwrap_or(&JsValue::undefined()))
}

/// The number `args[i]` (`view.js` passes finite ones).
fn num(args: &[JsValue], i: usize) -> f32 {
    args.get(i).and_then(JsValue::as_number).unwrap_or(0.0) as f32
}

/// `size()`: `[width, height, devicePixelRatio]`.
fn size(_t: &JsValue, _a: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let vp = with(ctx, |s| s.viewport.get()).unwrap_or(800.0.into());
    let parts = [vp.width, vp.height, vp.prefs.dpr].map(JsValue::from);
    Ok(JsArray::from_iter(parts, ctx).into())
}

/// `zoom()`: [scale, x, y] of the visual viewport.
fn zoom(_t: &JsValue, _a: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let zoom = with(ctx, |s| s.view.zoom.get()).flatten().unwrap_or([1.0, 0.0, 0.0]);
    Ok(JsArray::from_iter(zoom.map(JsValue::from), ctx).into())
}

/// `offset([element])`: how far it (or the window) is scrolled.
fn offset(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let at = match args.first() {
        Some(_) => {
            let h = node_arg(args)?;
            let at = h.shared.borrow().scroll_offset(h.id);
            at
        }
        None => with(ctx, |s| s.view.scroll.get()).unwrap_or_default(),
    };
    Ok(pair(at, ctx))
}

/// `scrollWindow(x, y)`: returns whether that moved it.
fn scroll_window(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let extent = geometry::page_extent(ctx)?;
    let moved = with(ctx, |s| {
        let vp = s.viewport.get();
        // The host's height is the painted one, but may be out of date.
        // shortcut: the host does not scroll sideways, so neither do scripts
        // in a window; pass x on when the shell can.
        let (width, height) = match s.view.page_height.get() {
            Some(h) => (vp.width, h.max(extent.1)),
            None => extent,
        };
        let to = (
            num(args, 0).min(width - vp.width).max(0.0),
            num(args, 1).min(height - vp.height).max(0.0),
        );
        let moved = s.view.scroll.replace(to) != to;
        if moved {
            s.requests.borrow_mut().push(HostRequest::Scroll(to.1));
        }
        moved
    });
    Ok(moved.unwrap_or(false).into())
}

/// `scrollElement(element, x, y)`: as `scrollWindow`.
fn scroll_element(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let id = node_arg(args)?.id;
    geometry::scroll_to(ctx, id, (num(args, 1), num(args, 2))).map(JsValue::from)
}

/// `scrollable(element, clips)`: whether scripts can scroll it; `clips`:
/// whether it cuts off what is outside of it.
fn scrollable(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let clips = args.get(1).is_some_and(JsValue::to_boolean);
    geometry::is_scroller(ctx, node_arg(args)?.id, clips).map(JsValue::from)
}

/// `box(element, which)`: see `view.js`.
fn box_of(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let id = node_arg(args)?.id;
    let which = args.get(1).and_then(JsValue::as_string).map(|s| s.to_std_string_escaped());
    let rect = geometry::client_box(ctx, id, which.as_deref().unwrap_or("border"))?;
    Ok(rect.map_or(JsValue::null(), |r| rect_array(r, ctx)))
}

fn rect_array(r: starfish_layout::Rect, ctx: &mut Context) -> JsValue {
    let parts = [r.x, r.y, r.width, r.height].map(JsValue::from);
    JsArray::from_iter(parts, ctx).into()
}

/// `boxes(element)`: the border box of each of its lines, as `box`.
pub(super) fn boxes_of(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let rects = geometry::client_boxes(ctx, node_arg(args)?.id, "border")?;
    let rects: Vec<_> = rects.into_iter().map(|r| rect_array(r, ctx)).collect();
    Ok(JsArray::from_iter(rects, ctx).into())
}

/// `rangeBoxes(range)`: the boxes of what is in it, as `boxes`.
fn range_boxes(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let range = args.first().cloned().unwrap_or_default();
    let points = super::range::points_of(&range, ctx).ok_or_else(|| type_err("not a Range"))?;
    let rects = geometry::range_boxes(ctx, (points.1, points.2))?;
    let rects: Vec<_> = rects.into_iter().map(|r| rect_array(r, ctx)).collect();
    Ok(JsArray::from_iter(rects, ctx).into())
}

/// `pointIn(element, x, y)`: that point of the window in the element, or null (E156-M1).
fn point_in(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let id = NodeHandle::from_this(args.first().unwrap_or(&JsValue::undefined()))?.id;
    let at = geometry::offset_in(ctx, id, (num(args, 1), num(args, 2)))?;
    let Some(at) = at.filter(|p| p.0.is_finite() && p.1.is_finite()) else { return Ok(JsValue::null()) };
    Ok(JsArray::from_iter([at.0, at.1].map(JsValue::from), ctx).into())
}

/// `elementsAt(x, y)`: the elements at a point of the window, the topmost
/// first.
fn elements_at(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let found = geometry::elements_at(ctx, (num(args, 0), num(args, 1)))?;
    let out = JsArray::new(ctx)?;
    for id in found {
        let el = wrap_node(id, ctx)?;
        out.push(el, ctx)?;
    }
    Ok(out.into())
}

fn matches(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let query = args.first().cloned().unwrap_or_default().to_string(ctx)?;
    let query = query.to_std_string_escaped();
    if query.trim().is_empty() {
        return Ok(true.into());
    }
    let query = parse_media_query(&query);
    let vp = with(ctx, |s| s.viewport.get()).unwrap_or(800.0.into());
    Ok(media_matches(&query, vp).into())
}

/// `watch(any)`: the observers changed; `any` of them has a target.
fn watch(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let any = args.first().is_some_and(JsValue::to_boolean);
    with(ctx, |s| {
        s.view.watching.set(any);
        s.view.seen.set(None);
    });
    Ok(JsValue::undefined())
}
