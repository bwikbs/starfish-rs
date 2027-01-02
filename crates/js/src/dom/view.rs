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
use starfish_dom::Snapped;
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
    /// E226-M2: whether the document had something with a `scroll-snap-type`.
    pub scroll_snaps: Cell<bool>,
    /// What a new layout scrolled, until its events were sent.
    #[unsafe_ignore_trace]
    pub resnapped: RefCell<Vec<NodeId>>,
    /// E207-M4: the frames' `stamp` when an animation frame last sized them, and how many did.
    #[unsafe_ignore_trace]
    fitted: Cell<(u64, u32)>,
    /// E207-M4: the frame got a size as a script asked for it, which its scripts were not told.
    unsaid: Cell<bool>,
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
    let natives: [(&str, NativeFn); 33] = [
        ("size", size),
        ("zoom", zoom), // E185
        ("offset", offset),
        ("scrollWindow", scroll_window),
        ("scrollElement", scroll_element),
        ("scrolledBy", scrolled_by),
        ("snap", snap),
        ("snapTo", snap_to),
        ("rested", rested),
        ("snapTargets", snap_targets),
        ("snappers", snappers),
        ("resnapped", resnapped),
        ("scrollable", scrollable),
        ("scrollers", scrollers), // E207
        ("scrollArea", scroll_area),
        ("scrollingBody", scrolling_body),
        ("revealFrame", reveal_frame),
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

pub(crate) fn hook(ctx: &mut Context, name: &str, args: &[JsValue]) {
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

/// E207-M4: whether this is a frame without a size, so without a box when it was last seen.
pub(crate) fn is_sizeless(ctx: &Context) -> bool {
    let vp = with(ctx, |s| s.viewport.get());
    vp.is_some_and(|vp| vp.width == 0.0 && vp.height == 0.0)
}

/// Give the frame this viewport, and tell its scripts when it is [`resized`].
pub(crate) fn fit(ctx: &Context, viewport: Viewport) {
    with(ctx, |s| {
        s.viewport.set(viewport);
        s.shown.take();
        s.view.unsaid.set(true);
    });
}

/// Tell what [`fit`] did not.
pub(crate) fn tell_fitted(ctx: &mut Context) {
    if with(ctx, |s| s.view.unsaid.take()) == Some(true) {
        hook(ctx, "changed", &[true.into(), false.into()]);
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
        s.view.unsaid.set(false);
        // Scripts scrolled, and the host does not know yet.
        let asked = |r: &HostRequest| matches!(r, HostRequest::Scroll(..));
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
        let was = s.view.scroll.replace(scroll);
        if was != scroll && s.view.scroll_snaps.get() {
            let mut doc = s.doc.borrow_mut();
            let root = doc.children(doc.root()).into_iter().find(|&n| doc.tag_name(n).is_some());
            root.into_iter().for_each(|root| doc.leave_snapped(root, was)); // E226-M3
        }
        (resized, media, was != scroll)
    });
    if let Some((resized, media, moved)) = changed {
        if media || moved {
            hook(ctx, "changed", &[resized.into(), moved.into()]);
        }
    }
}

/// E226-M3: see [`crate::ScriptSession::scroll_ended`].
pub(crate) fn scroll_ended(ctx: &mut Context, id: Option<NodeId>, onward: bool) {
    let el = id.map_or(Ok(JsValue::null()), |id| wrap_node(id, ctx).map(JsValue::from));
    if let Ok(el) = el {
        hook(ctx, "scrollEnded", &[el, onward.into()]);
    }
}

pub(crate) fn hold_page(ctx: &mut Context) {
    hook(ctx, "held", &[]);
}

/// E185: the user zoomed the window, or moved it over the zoomed page.
pub(crate) fn set_zoom(ctx: &mut Context, new: [f32; 3]) {
    let old = with(ctx, |s| s.view.zoom.replace(Some(new))).flatten().unwrap_or([1.0, 0.0, 0.0]);
    if old != new {
        hook(ctx, "zoomed", &[(old[0] != new[0]).into(), (old[1..] != new[1..]).into()]);
    }
}

/// E226-M2: before a frame: what is snapped goes where its targets are, and its events are sent.
pub(crate) fn snap_again(ctx: &mut Context) {
    if !starfish_css::snap_seen() {
        return;
    }
    let snaps = with(ctx, |s| {
        drop(s.laid_out());
        s.view.scroll_snaps.get()
    });
    if snaps == Some(true) {
        hook(ctx, "snapped", &[]);
    }
}

/// Run the observers if something they look at changed. Returns whether it
/// did. `frame`: as an animation frame of many.
pub(crate) fn update(ctx: &mut Context, frame: bool) -> bool {
    snap_again(ctx);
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
    with(ctx, |s| {
        s.view.rounds.set(0);
        s.view.fitted.set((s.view.fitted.get().0, 0));
    });
}

/// E207-M4: before an animation frame: whether to look for frames of another size, as
/// something changed and that was not done too often ([`MAX_ROUNDS`]).
pub(crate) fn may_fit_frames(ctx: &Context, stamp: u64) -> bool {
    let may = with(ctx, |s| {
        let (last, count) = s.view.fitted.get();
        let stamp = stamp.wrapping_add(s.doc.borrow().mutation_version());
        let may = last != stamp && count < MAX_ROUNDS;
        if may {
            s.view.fitted.set((stamp, count + 1));
        }
        may
    });
    may == Some(true)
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
    crate::frames::fit(ctx);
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
    if starfish_css::snap_seen() {
        geometry::laid_out(ctx)?; // E226-M2: which may move it
    }
    let at = match args.first() {
        Some(_) => {
            let h = node_arg(args)?;
            let at = h.shared.borrow().scroll_offset(h.id);
            geometry::in_range(ctx, h.id, at)?
        }
        None => with(ctx, |s| s.view.scroll.get()).unwrap_or_default(),
    };
    Ok(pair(at, ctx))
}

/// E207-M2: whether to go to a new scroll offset in steps: `args[i]` is `smooth`, or
/// `auto` where the element, or else the window, has `scroll-behavior: smooth`.
fn in_steps_to(args: &[JsValue], i: usize, id: Option<NodeId>, ctx: &mut Context) -> JsResult<bool> {
    let how = args.get(i).and_then(JsValue::as_string).map(|s| s.to_std_string_escaped());
    match how.as_deref() {
        Some("smooth") => Ok(true),
        Some("instant") => Ok(false),
        _ => geometry::scrolls_smoothly(ctx, id),
    }
}

/// `scrollWindow(x, y, how)`: returns whether that moved it; or, if it is to go in steps,
/// where to.
fn scroll_window(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let (extent, width) = (geometry::page_extent(ctx)?, geometry::page_width(ctx)?);
    let smooth = in_steps_to(args, 2, None, ctx)?;
    let mut to = (0.0, 0.0);
    let moved = with(ctx, |s| {
        let vp = s.viewport.get();
        // The host's height is the painted one, but may be out of date.
        // E197-M1: a host goes by whole pixels, and not past what is cut off.
        let (width, height) = match s.view.page_height.get() {
            Some(h) => (width.floor(), h.max(extent.1)),
            None => extent,
        };
        to = (
            num(args, 0).min(width - vp.width).max(0.0),
            num(args, 1).min(height - vp.height).max(0.0),
        );
        if smooth {
            return s.view.scroll.get() != to;
        }
        let moved = s.view.scroll.replace(to) != to;
        if moved {
            s.requests.borrow_mut().push(HostRequest::Scroll(to.0, to.1));
        }
        moved
    });
    let moved = moved.unwrap_or(false);
    Ok(if moved && smooth { pair(to, ctx) } else { moved.into() })
}

/// `scrollElement(element, x, y, how)`: as `scrollWindow`.
fn scroll_element(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let id = node_arg(args)?.id;
    let smooth = in_steps_to(args, 3, Some(id), ctx)?;
    let to = geometry::scroll_to(ctx, id, (num(args, 1), num(args, 2)), smooth)?;
    Ok(to.map_or(false.into(), |to| if smooth { pair(to, ctx) } else { true.into() }))
}

/// E226-M1: `snap(element, x, y, by)`: where the element (the root element: the window) comes
/// to rest when it is scrolled there; `by`: by some distance, from where it last was at rest
/// ('user': to where it also may go back).
fn snap(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let (id, to) = (node_arg(args)?.id, (num(args, 1), num(args, 2)));
    let by = args.get(3).is_some_and(JsValue::to_boolean);
    let onward = args.get(3).is_some_and(|v| !v.is_string());
    let at = geometry::with_snapper(ctx, id, |s, doc, at| {
        let from = doc.snapped(id).filter(|s| s.moving).map_or(at, |s| s.at);
        s.snap(to, by.then_some(from), onward)
    })?;
    Ok(at.map_or(JsValue::undefined(), |at| pair(at, ctx)))
}

/// `snapTo(element, target)`: [x, y] where the element is aligned with the target, each
/// `null` when it is not with that.
fn snap_to(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let (id, to) = (node_arg(args)?.id, node_arg(&args[1..])?.id);
    let at = geometry::with_snapper(ctx, id, |s, _, _| [0, 1].map(|axis| s.rest_of((to, 0), axis)))?;
    let at = at.unwrap_or_default().map(|v| v.map_or(JsValue::null(), |v| v.into()));
    Ok(JsArray::from_iter(at, ctx).into())
}

/// E226-M2: `rested(element, moving)`: it is where a scroll ended, or (`moving`) goes on from
/// there.
fn rested(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let id = node_arg(args)?.id;
    let moving = args.get(1).is_some_and(JsValue::to_boolean);
    if !moving {
        // (It came from there: a layout that is due must not take it back.)
        with(ctx, |s| s.doc.borrow_mut().set_snapped(id, None));
    }
    let now = geometry::with_snapper(ctx, id, |s, _, at| Snapped { at, on: s.aligned(at), moving })?;
    with(ctx, |s| {
        let mut doc = s.doc.borrow_mut();
        match now {
            Some(now) if moving => doc.leave_snapped(id, now.at),
            now => doc.set_snapped(id, now),
        }
    });
    Ok(JsValue::undefined())
}

/// E226-M4: `snapTargets(element[, x, y])`: what it is snapped to on the block and the inline
/// axis, or would be when it is scrolled there, and what tells these from others (two
/// pseudo-elements have the same element). `undefined`: it is on its way.
fn snap_targets(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let id = node_arg(args)?.id;
    let to = (args.len() > 1).then(|| (num(args, 1), num(args, 2)));
    let found = geometry::with_snapper(ctx, id, |s, doc, _| match (to, doc.snapped(id)) {
        (Some(to), _) => Some(s.targets(doc, &s.aligned(to))),
        (None, Some(now)) if !now.moving => Some(s.targets(doc, &now.on)),
        _ => None,
    })?;
    let Some(found) = found.unwrap_or(Some([None; 2])) else { return Ok(JsValue::undefined()) };
    let mut out = Vec::new();
    for target in found {
        out.push(target.map_or(Ok(JsValue::null()), |t| wrap_node(t.0, ctx).map(JsValue::from))?);
    }
    out.push(js_string!(format!("{found:?}")).into());
    Ok(JsArray::from_iter(out, ctx).into())
}

fn nodes(ids: Vec<NodeId>, ctx: &mut Context) -> JsResult<JsValue> {
    let all = ids.into_iter().map(|n| wrap_node(n, ctx).map(JsValue::from)).collect::<JsResult<Vec<_>>>()?;
    Ok(JsArray::from_iter(all, ctx).into())
}

/// `snappers()`: what has a `scroll-snap-type`.
fn snappers(_t: &JsValue, _a: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let ids = with(ctx, |s| s.laid_out().styled.snappers()).unwrap_or_default();
    nodes(ids, ctx)
}

/// `resnapped()`: what was scrolled by a new layout since it was last asked for.
fn resnapped(_t: &JsValue, _a: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let ids = with(ctx, |s| s.view.resnapped.take()).unwrap_or_default();
    nodes(ids, ctx)
}

/// E226-M4: a script gave `id` the focus: it is scrolled into view, unless it is to `stay`.
pub(crate) fn focused(ctx: &mut Context, id: NodeId, stay: bool) {
    if let Ok(el) = wrap_node(id, ctx) {
        hook(ctx, "focused", &[el.into(), stay.into()]);
    }
}

/// E225-M2: `scrolledBy(element, x, y)`: a script scrolled it from where it was.
fn scrolled_by(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let id = node_arg(args)?.id;
    with(ctx, |s| s.doc.borrow_mut().scrolled_by(id, num(args, 1), num(args, 2)));
    Ok(JsValue::undefined())
}

/// E207-M3: `scrollers(element)`: what scrolls it, from the inside: the scroll containers
/// around it, and what stands for the window.
fn scrollers(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let ids = geometry::scrollers(ctx, node_arg(args)?.id)?;
    let out = JsArray::new(ctx)?;
    for id in ids {
        let el = wrap_node(id, ctx)?;
        out.push(el, ctx)?;
    }
    Ok(out.into())
}

/// `scrollArea(element)`: [[whether its horizontal axis starts at the right, its vertical
/// one at the bottom], whether its lines are vertical, its `scroll-margin`, its
/// `scroll-padding` (each top, right, bottom, left), whether it is in a box that is stuck].
fn scroll_area(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let (far, vertical, margin, padding, stuck) = geometry::scroll_area(ctx, node_arg(args)?.id)?;
    let sides = [margin, padding].map(|s| JsArray::from_iter(s.map(JsValue::from), ctx));
    let far = JsArray::from_iter(far.map(JsValue::from), ctx);
    let [margin, padding] = sides;
    Ok(JsArray::from_iter([far.into(), vertical.into(), margin.into(), padding.into(), stuck.into()], ctx).into())
}

/// `scrollingBody()`: the `<body>` of a document in quirks mode, if that is what stands for
/// the window.
fn scrolling_body(_t: &JsValue, _a: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let body = geometry::scrolling_body(ctx)?;
    body.map_or(Ok(JsValue::null()), |n| wrap_node(n, ctx).map(JsValue::from))
}

/// `revealFrame(how, x, y, width, height)`: the document around this one, of the same
/// origin, is to show that part of the frame.
fn reveal_frame(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let Some((realm, element)) = crate::frames::embedder_of_origin(ctx) else { return Ok(JsValue::undefined()) };
    let old = crate::frames::enter(ctx, realm);
    if let Ok(el) = wrap_node(element, ctx) {
        let args: Vec<_> = std::iter::once(el.into()).chain(args.iter().cloned()).collect();
        hook(ctx, "reveal", &args);
    }
    crate::frames::leave(ctx, old);
    Ok(JsValue::undefined())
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
