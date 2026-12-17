//! Events: `addEventListener` / `removeEventListener` / `dispatchEvent` on
//! `EventTarget.prototype` (nodes, `window`, `new EventTarget()`), and inline
//! `on*` handler compilation. Listener throws are caught (non-fatal); no
//! `GcRefCell`/`RefCell` borrow is held across a JS call (listener lists are
//! snapshotted, then run).
//!
//! E107-M4: the `Event` objects come from the `interfaces.js` shim (state in
//! hidden `__sf_*` own properties); dispatch follows DOM §2.9: an event path
//! (slots, shadow roots by `composed`, `document` → `window`), capture then
//! bubble phases, `eventPhase`, retargeting across shadow boundaries,
//! `stopImmediatePropagation`, `once` / `passive` / `signal` / `handleEvent`
//! listeners, and `on<type>` property handlers.

use std::cell::Cell;
use std::rc::Rc;

use boa_engine::object::builtins::JsArray;
use boa_engine::object::{FunctionObjectBuilder, ObjectInitializer};
use boa_engine::property::Attribute;
use boa_engine::{
    js_string, Context, Finalize, JsObject, JsResult, JsString, JsValue, NativeFunction,
    Trace,
};
use starfish_dom::{Document, NodeId, NodeKind};

use super::node::arg_str;
use super::{event_target_index, wrap_node, DomState, NodeHandle, WINDOW_KEY};

/// E107-M4: one registered listener. `removed` is shared with dispatch
/// snapshots so a listener removed mid-dispatch does not run (DOM §2.7).
#[derive(Trace, Finalize, Clone)]
pub(crate) struct Listener {
    pub cb: JsObject,
    #[unsafe_ignore_trace]
    pub capture: bool,
    #[unsafe_ignore_trace]
    pub once: bool,
    #[unsafe_ignore_trace]
    pub passive: bool,
    #[unsafe_ignore_trace]
    pub removed: Rc<Cell<bool>>,
}

// --- hidden event state (see interfaces.js) ---

fn hidden(event: &JsObject, key: &str, ctx: &mut Context) -> JsValue {
    event
        .get(JsString::from(format!("__sf_{key}")), ctx)
        .unwrap_or_default()
}

fn flag(event: &JsObject, key: &str, ctx: &mut Context) -> bool {
    hidden(event, key, ctx).to_boolean()
}

fn set_hidden(event: &JsObject, key: &str, v: impl Into<JsValue>, ctx: &mut Context) {
    let _ = event.set(JsString::from(format!("__sf_{key}")), v.into(), false, ctx);
}

/// `event.target = target` for events the host builds before dispatching.
pub(crate) fn set_target(event: &JsObject, target: JsValue, ctx: &mut Context) {
    set_hidden(event, "target", target, ctx);
}

// --- registration ---

/// The listener-registry key of an `EventTarget` `this`: a node's arena index,
/// `WINDOW_KEY` for the window (or a bare `addEventListener(…)` call), else a
/// key minted once per object (`new EventTarget()`).
fn target_key(this: &JsValue, ctx: &mut Context) -> JsResult<(u32, Option<NodeHandle>)> {
    let Some(obj) = this.as_object() else {
        return Ok((WINDOW_KEY, None));
    };
    if let Some(h) = obj.downcast_ref::<NodeHandle>() {
        return Ok((event_target_index(&h), Some(h.clone())));
    }
    if obj == ctx.global_object() {
        return Ok((WINDOW_KEY, None));
    }
    let key = js_string!("__sf_etkey");
    if let Some(n) = obj.get(key.clone(), ctx)?.as_number() {
        return Ok((n as u32, None));
    }
    let next = match ctx.realm().host_defined().get::<DomState>() {
        Some(state) => {
            let n = state.next_target_key.get();
            state.next_target_key.set(n + 1);
            n
        }
        None => return Err(super::type_err("DOM not initialized")),
    };
    obj.define_property_or_throw(
        key,
        boa_engine::property::PropertyDescriptor::builder()
            .value(next)
            .writable(false)
            .enumerable(false)
            .configurable(false),
        ctx,
    )?;
    Ok((next, None))
}

/// `capture` from a `boolean | EventListenerOptions` argument.
fn capture_of(opts: Option<&JsValue>, ctx: &mut Context) -> JsResult<bool> {
    Ok(match opts {
        Some(v) if v.is_object() => v
            .as_object()
            .map(|o| o.get(js_string!("capture"), ctx))
            .transpose()?
            .is_some_and(|c| c.to_boolean()),
        Some(v) => v.to_boolean(),
        None => false,
    })
}

/// `target.addEventListener(type, listener, options)`: a function or a
/// `{ handleEvent }` object; `options` is `capture` or `{ capture, once,
/// passive, signal }`. Same (type, listener, capture) twice → once.
pub(crate) fn add_event_listener(
    this: &JsValue,
    args: &[JsValue],
    ctx: &mut Context,
) -> JsResult<JsValue> {
    let (key, _) = target_key(this, ctx)?;
    let ty = arg_str(args, 0, ctx)?;
    let Some(cb) = args.get(1).and_then(JsValue::as_object) else {
        return Ok(JsValue::undefined());
    };
    let opts = args.get(2);
    let capture = capture_of(opts, ctx)?;
    let (mut once, mut passive, mut signal) = (false, false, None);
    if let Some(o) = opts.and_then(JsValue::as_object) {
        once = o.get(js_string!("once"), ctx)?.to_boolean();
        passive = o.get(js_string!("passive"), ctx)?.to_boolean();
        let sig = o.get(js_string!("signal"), ctx)?;
        if !sig.is_undefined() && !sig.is_object() {
            return Err(super::type_err(
                "addEventListener: 'signal' is not an AbortSignal",
            ));
        }
        signal = sig.as_object();
    }
    if let Some(s) = &signal {
        if s.get(js_string!("aborted"), ctx)?.to_boolean() {
            return Ok(JsValue::undefined());
        }
    }
    if let Some(state) = ctx.realm().host_defined().get::<DomState>() {
        let mut map = state.listeners.borrow_mut();
        let v = map.entry((key, ty.clone())).or_default();
        if v.iter().any(|l| l.cb == cb && l.capture == capture) {
            return Ok(JsValue::undefined());
        }
        v.push(Listener {
            cb: cb.clone(),
            capture,
            once,
            passive,
            removed: Rc::new(Cell::new(false)),
        });
    }
    if let Some(s) = signal {
        // `signal` abort removes the listener (AbortSignal keeps its own list).
        let remove = NativeFunction::from_copy_closure_with_captures(
            |_t, _a, (key, ty, cb, capture), ctx| {
                remove_listener(*key, ty, cb, *capture, ctx);
                Ok(JsValue::undefined())
            },
            (key, ty, cb, capture),
        );
        let realm = ctx.realm().clone();
        let f = FunctionObjectBuilder::new(&realm, remove).build();
        if let Some(add) = s.get(js_string!("addEventListener"), ctx)?.as_callable() {
            add.call(
                &s.clone().into(),
                &[js_string!("abort").into(), f.into()],
                ctx,
            )?;
        }
    }
    Ok(JsValue::undefined())
}

fn remove_listener(key: u32, ty: &str, cb: &JsObject, capture: bool, ctx: &mut Context) {
    if let Some(state) = ctx.realm().host_defined().get::<DomState>() {
        if let Some(v) = state.listeners.borrow_mut().get_mut(&(key, ty.to_string())) {
            v.retain(|l| {
                let hit = l.cb == *cb && l.capture == capture;
                if hit {
                    l.removed.set(true);
                }
                !hit
            });
        }
    }
}

/// `target.removeEventListener(type, listener, options)`. Unknown → no-op.
pub(crate) fn remove_event_listener(
    this: &JsValue,
    args: &[JsValue],
    ctx: &mut Context,
) -> JsResult<JsValue> {
    let (key, _) = target_key(this, ctx)?;
    let ty = arg_str(args, 0, ctx)?;
    let capture = capture_of(args.get(2), ctx)?;
    if let Some(cb) = args.get(1).and_then(JsValue::as_object) {
        remove_listener(key, &ty, &cb, capture, ctx);
    }
    Ok(JsValue::undefined())
}

// --- the Event object ---

/// A fresh `new Event(ty, { bubbles })` from the shim's constructor (the
/// realm's own, not a page-overwritten global).
pub(crate) fn build_event(ty: &str, bubbles: bool, ctx: &mut Context) -> JsObject {
    build_typed("Event", ty, bubbles, false, ctx)
}

fn build_typed(
    iface: &str,
    ty: &str,
    bubbles: bool,
    cancelable: bool,
    ctx: &mut Context,
) -> JsObject {
    let init = ObjectInitializer::new(ctx)
        .property(js_string!("bubbles"), bubbles, Attribute::all())
        .property(js_string!("cancelable"), cancelable, Attribute::all())
        .build();
    construct(iface, ty, init, ctx)
}

// E101-M4: `pub(crate)`, for `editing`'s `input` event.
pub(crate) fn construct(iface: &str, ty: &str, init: JsObject, ctx: &mut Context) -> JsObject {
    let made = super::interfaces::ctor(ctx, iface).and_then(|c| {
        c.construct(&[JsString::from(ty).into(), init.into()], None, ctx)
            .ok()
    });
    made.unwrap_or_else(|| JsObject::with_object_proto(ctx.intrinsics()))
}

/// The UI Events interface a host-fired event of `ty` gets.
fn host_interface(ty: &str) -> &'static str {
    match ty {
        "click" | "dblclick" | "auxclick" | "contextmenu" | "mousedown" | "mouseup"
        | "mousemove" | "mouseover" | "mouseout" | "mouseenter" | "mouseleave" => "MouseEvent",
        // E105-M4
        "pointerdown" | "pointerup" | "pointermove" | "pointerover" | "pointerout"
        | "pointerenter" | "pointerleave" | "pointercancel" => "PointerEvent",
        "keydown" | "keyup" | "keypress" => "KeyboardEvent",
        "focus" | "blur" | "focusin" | "focusout" => "FocusEvent",
        "input" | "beforeinput" => "InputEvent",
        // E101-M5
        "compositionstart" | "compositionupdate" | "compositionend" => "CompositionEvent",
        "wheel" => "WheelEvent",
        "submit" => "SubmitEvent",
        _ => "Event",
    }
}

// --- dispatch ---

/// `target.dispatchEvent(event)`. Throws `InvalidStateError` for an event
/// being dispatched or never initialized (`createEvent` without `initEvent`).
pub(crate) fn dispatch_event(
    this: &JsValue,
    args: &[JsValue],
    ctx: &mut Context,
) -> JsResult<JsValue> {
    let (key, handle) = target_key(this, ctx)?;
    let event = args
        .first()
        .and_then(JsValue::as_object)
        .filter(|o| {
            o.has_property(js_string!("__sf_init"), ctx)
                .unwrap_or(false)
        })
        .ok_or_else(|| super::type_err("dispatchEvent: parameter 1 is not of type 'Event'"))?;
    if flag(&event, "dispatch", ctx) || !flag(&event, "init", ctx) {
        return Err(super::interfaces::dom_err(
            ctx,
            "InvalidStateError",
            "The event is already being dispatched or was not initialized.",
        ));
    }
    let target = if handle.is_none() && key == WINDOW_KEY {
        ctx.global_object().into()
    } else {
        this.clone()
    };
    Ok(dispatch(&target, key, handle, &event, ctx).into())
}

/// One entry of an event path.
struct PathItem {
    value: JsValue,
    key: u32,
    node: Option<NodeHandle>,
    /// The (retargeted) `event.target` listeners here see.
    target: JsValue,
}

/// The root of `id`'s tree: the first shadow root up the parent chain (a
/// shadow root's arena parent is its host), else the topmost node.
fn tree_root(doc: &Document, id: NodeId) -> NodeId {
    let mut cur = id;
    loop {
        if matches!(doc.kind(cur), NodeKind::ShadowRoot(_)) {
            return cur;
        }
        match doc.parent(cur) {
            Some(p) => cur = p,
            None => return cur,
        }
    }
}

/// DOM "retarget A against B": lift `a` out of shadow trees that do not
/// contain `b` (shadow-including).
fn retarget(doc: &Document, mut a: NodeId, b: NodeId) -> NodeId {
    loop {
        let root = tree_root(doc, a);
        let shadow = matches!(doc.kind(root), NodeKind::ShadowRoot(_));
        let mut cur = Some(b);
        let mut contains = false;
        while let Some(n) = cur {
            if n == root {
                contains = true;
                break;
            }
            cur = doc.parent(n);
        }
        match (shadow, contains, doc.parent(root)) {
            (true, false, Some(host)) => a = host,
            _ => return a,
        }
    }
}

/// The node part of the event path from `start`: a slotted node's parent is
/// its slot; a shadow root continues to its host unless the event is not
/// `composed` and the root is the target's own tree root.
fn node_path(doc: &Document, start: NodeId, composed: bool) -> Vec<NodeId> {
    let target_root = tree_root(doc, start);
    let mut ids = vec![start];
    let mut cur = start;
    loop {
        let next = match doc.kind(cur) {
            NodeKind::ShadowRoot(_) if !composed && cur == target_root => None,
            NodeKind::ShadowRoot(_) | NodeKind::Document => doc.parent(cur),
            _ => doc.assigned_slot(cur).or_else(|| doc.parent(cur)),
        };
        match next {
            Some(n) if ids.len() < 4096 => {
                ids.push(n);
                cur = n;
            }
            _ => return ids,
        }
    }
}

/// Dispatch `event` at `target` (DOM §2.9). Returns `!defaultPrevented`.
pub(crate) fn dispatch(
    target: &JsValue,
    key: u32,
    handle: Option<NodeHandle>,
    event: &JsObject,
    ctx: &mut Context,
) -> bool {
    let ty = hidden(event, "type", ctx)
        .to_string(ctx)
        .map(|s| s.to_std_string_escaped())
        .unwrap_or_default();
    set_hidden(event, "dispatch", true, ctx);
    let mut path: Vec<PathItem> = Vec::new();
    match &handle {
        Some(h) => {
            let composed = flag(event, "composed", ctx);
            let (ids, top_is_doc) = {
                let doc = h.shared.borrow();
                let ids = node_path(&doc, h.id, composed);
                let top = *ids.last().unwrap_or(&h.id);
                let main = top == doc.root() && matches!(doc.kind(top), NodeKind::Document);
                let targets: Vec<NodeId> = ids.iter().map(|&n| retarget(&doc, h.id, n)).collect();
                ((ids, targets), main)
            };
            for (&id, &t) in ids.0.iter().zip(&ids.1) {
                let Ok(value) = wrap_node(id, ctx) else {
                    continue;
                };
                let Ok(tv) = wrap_node(t, ctx) else { continue };
                path.push(PathItem {
                    value: value.into(),
                    key: id.index(),
                    node: Some(NodeHandle {
                        shared: h.shared.clone(),
                        id,
                    }),
                    target: tv.into(),
                });
            }
            if top_is_doc && ty != "load" {
                let top_target = path.last().map(|p| p.target.clone()).unwrap_or_default();
                path.push(PathItem {
                    value: ctx.global_object().into(),
                    key: WINDOW_KEY,
                    node: None,
                    target: top_target,
                });
            }
        }
        None => path.push(PathItem {
            value: target.clone(),
            key,
            node: None,
            target: target.clone(),
        }),
    }
    let values: Vec<JsValue> = path.iter().map(|p| p.value.clone()).collect();
    let arr = JsArray::from_iter(values, ctx);
    set_hidden(event, "path", arr, ctx);
    let bubbles = flag(event, "bubbles", ctx);

    // Capture pass (target last), then target + bubble pass.
    for item in path.iter().rev() {
        let at_target = item.value == item.target;
        invoke(item, &ty, event, true, if at_target { 2 } else { 1 }, ctx);
    }
    for item in &path {
        let at_target = item.value == item.target;
        if at_target || bubbles {
            invoke(item, &ty, event, false, if at_target { 2 } else { 3 }, ctx);
        }
    }

    set_hidden(event, "phase", 0, ctx);
    set_hidden(event, "current", JsValue::null(), ctx);
    set_hidden(event, "dispatch", false, ctx);
    set_hidden(event, "stop", false, ctx);
    set_hidden(event, "imm", false, ctx);
    // The target left by the last invoke (DOM §2.9 step 5.13), cleared when
    // it lies in a shadow tree (clearTargets).
    let last = path.iter().rev().find(|p| bubbles || p.value == p.target);
    let mut fin = last.map(|p| p.target.clone()).unwrap_or_default();
    if let Some(n) = fin
        .as_object()
        .and_then(|o| o.downcast_ref::<NodeHandle>().map(|h| (*h).clone()))
    {
        let doc = n.shared.borrow();
        if matches!(doc.kind(tree_root(&doc, n.id)), NodeKind::ShadowRoot(_)) {
            fin = JsValue::null();
        }
    }
    set_hidden(event, "target", fin, ctx);
    !flag(event, "canceled", ctx)
}

/// Run the listeners of one path entry for one phase; the bubble / target
/// pass also runs the inline `on<type>` attribute or property handler.
fn invoke(
    item: &PathItem,
    ty: &str,
    event: &JsObject,
    capture: bool,
    phase: i32,
    ctx: &mut Context,
) {
    if flag(event, "stop", ctx) {
        return;
    }
    set_hidden(event, "target", item.target.clone(), ctx);
    set_hidden(event, "phase", phase, ctx);
    set_hidden(event, "current", item.value.clone(), ctx);
    run_listeners(item.key, ty, event, &item.value, Some(capture), ctx);
    if capture || flag(event, "imm", ctx) {
        return;
    }
    let ran_attr = match &item.node {
        Some(h) => run_inline_handler(h, ty, event, &item.value, ctx),
        None => false,
    };
    if !ran_attr {
        run_property_handler(ty, event, &item.value, ctx);
    }
}

/// Call the listeners registered under `(index, ty)` on a snapshot of the
/// list; `capture: None` runs both kinds (lifecycle events fired directly).
fn run_listeners(
    index: u32,
    ty: &str,
    event: &JsObject,
    current: &JsValue,
    capture: Option<bool>,
    ctx: &mut Context,
) {
    let listeners: Vec<Listener> = match ctx.realm().host_defined().get::<DomState>() {
        Some(state) => state
            .listeners
            .borrow()
            .get(&(index, ty.to_string()))
            .cloned()
            .unwrap_or_default(),
        None => Vec::new(),
    };
    for l in listeners {
        if l.removed.get() || capture.is_some_and(|c| c != l.capture) {
            continue;
        }
        if l.once {
            remove_listener(index, ty, &l.cb, l.capture, ctx);
        }
        if l.passive {
            set_hidden(event, "passive", true, ctx);
        }
        let result = if l.cb.is_callable() {
            l.cb.call(current, &[event.clone().into()], ctx)
        } else {
            match l.cb.get(js_string!("handleEvent"), ctx) {
                Ok(f) => match f.as_callable() {
                    Some(f) => f.call(&l.cb.clone().into(), &[event.clone().into()], ctx),
                    None => Err(super::type_err("listener has no handleEvent method")),
                },
                Err(e) => Err(e),
            }
        };
        if l.passive {
            set_hidden(event, "passive", false, ctx);
        }
        if let Err(e) = result {
            record_throw(&e, ctx);
        }
        if flag(event, "imm", ctx) {
            break;
        }
    }
}

/// `target.on<type> = fn` (an expando on a node wrapper, or a window global).
fn run_property_handler(ty: &str, event: &JsObject, current: &JsValue, ctx: &mut Context) {
    let handler = current
        .as_object()
        .and_then(|o| o.get(JsString::from(format!("on{ty}")), ctx).ok())
        .and_then(|f| f.as_object())
        .filter(JsObject::is_callable);
    if let Some(f) = handler {
        match f.call(current, &[event.clone().into()], ctx) {
            Ok(v) if v.as_boolean() == Some(false) => set_hidden(event, "canceled", true, ctx),
            Ok(_) => {}
            Err(e) => record_throw(&e, ctx),
        }
    }
}

/// Fire `(target, type)` listeners + the inline `on<type>` attribute handler
/// at one node only (no path). `current` is `this` / `currentTarget`.
pub(crate) fn fire_at(
    h: &NodeHandle,
    ty: &str,
    event: &JsObject,
    current: &JsValue,
    ctx: &mut Context,
) {
    fire_for_index(event_target_index(h), ty, event, current, ctx);
    run_inline_handler(h, ty, event, current, ctx);
}

/// Fire listeners registered under an explicit registry index (lifecycle
/// events without a path), at-target phase.
pub(crate) fn fire_for_index(
    index: u32,
    ty: &str,
    event: &JsObject,
    current: &JsValue,
    ctx: &mut Context,
) {
    set_hidden(event, "current", current.clone(), ctx);
    set_hidden(event, "phase", 2, ctx);
    run_listeners(index, ty, event, current, None, ctx);
}

/// E85-M3: fire a non-bubbling event at the window (`popstate`, `hashchange`):
/// listeners, then the `window.on<type>` property. `props` become data
/// properties of the event.
pub(crate) fn fire_at_window(ty: &str, props: &[(&str, JsValue)], ctx: &mut Context) {
    let win = JsValue::from(ctx.global_object());
    let ev = build_event(ty, false, ctx);
    for (k, v) in props {
        let _ = ev.set(JsString::from(*k), v.clone(), false, ctx);
    }
    dispatch(&win, WINDOW_KEY, None, &ev, ctx);
}

/// Remember a caught listener / inline-handler throw for the host dispatch.
fn record_throw(e: &boa_engine::JsError, ctx: &mut Context) {
    if let Some(state) = ctx.realm().host_defined().get::<DomState>() {
        state.event_errors.borrow_mut().push(format!("{e}"));
    }
}

/// E78-M1: fire a trusted event of type `ty` at node `target` from the host,
/// through the very path `el.dispatchEvent(…)` takes. Returns
/// `(defaultPrevented, messages of the throws it caught)`. `init` entries
/// initialise the event (E107-M4: a `MouseEvent` / `KeyboardEvent` / … by
/// type); ones its interface lacks become data properties (E79-M3 `key`,
/// `data`, …; E82-M2 numbers); `init.no_bubble` keeps it on the target.
pub(crate) fn dispatch_from_host(
    target: NodeId,
    ty: &str,
    init: crate::EventInit<'_>,
    ctx: &mut Context,
) -> (bool, Vec<String>) {
    let take = |ctx: &mut Context| match ctx.realm().host_defined().get::<DomState>() {
        Some(state) => state.event_errors.take(),
        None => Vec::new(),
    };
    take(ctx); // drop throws left over from load / an earlier dispatch
    let Ok(node) = wrap_node(target, ctx) else {
        return (false, take(ctx));
    };
    let Ok(shared) = super::doc_state_shared(ctx) else {
        return (false, take(ctx));
    };
    let mut props: Vec<(JsString, JsValue)> = Vec::new();
    for (k, v) in init.strings {
        props.push((JsString::from(*k), JsString::from(*v).into()));
    }
    for (k, v) in init.numbers {
        props.push((JsString::from(*k), (*v).into()));
    }
    // E105-M4
    let interface = host_interface(ty);
    if matches!(interface, "MouseEvent" | "PointerEvent" | "KeyboardEvent") {
        for (k, held) in ["ctrlKey", "shiftKey", "altKey"].into_iter().zip(init.modifiers) {
            props.push((JsString::from(k), held.into()));
        }
    }
    if let Some((_, key)) = init.strings.iter().find(|(k, _)| interface == "KeyboardEvent" && *k == "key") {
        let (code, number) = key_codes(key, ty == "keypress");
        props.push((js_string!("code"), JsString::from(code).into()));
        props.push((js_string!("keyCode"), number.into()));
        props.push((js_string!("which"), number.into()));
    }
    let dict = ObjectInitializer::new(ctx)
        .property(js_string!("bubbles"), !init.no_bubble, Attribute::all())
        .property(js_string!("cancelable"), true, Attribute::all())
        .property(js_string!("composed"), true, Attribute::all())
        .build();
    for (k, v) in &props {
        let _ = dict.set(k.clone(), v.clone(), false, ctx);
    }
    let ev = construct(interface, ty, dict, ctx);
    set_hidden(&ev, "trusted", true, ctx);
    // Fields the interface lacks or derives differently (`pageX` on a
    // scrolled page) become own data properties.
    for (k, v) in props {
        let got = ev.get(k.clone(), ctx).ok();
        // E101-M5: a flag the interface took from a string (`isComposing:
        // "true"`) stays the boolean it made of it.
        if got.as_ref() != Some(&v) && !got.is_some_and(|g| g.is_boolean()) {
            let _ = ev.define_property_or_throw(
                k,
                boa_engine::property::PropertyDescriptor::builder()
                    .value(v)
                    .writable(true)
                    .enumerable(true)
                    .configurable(true),
                ctx,
            );
        }
    }
    let handle = NodeHandle { shared, id: target };
    let kept = dispatch(&node.into(), target.index(), Some(handle), &ev, ctx);
    (!kept, take(ctx))
}

/// `code` and `keyCode` of a key on a US keyboard.
fn key_codes(key: &str, press: bool) -> (String, u32) {
    let mut chars = key.chars();
    if let (Some(c), None) = (chars.next(), chars.next()) {
        const SIGNS: [(&str, &str, u32); 11] = [
            (";:", "Semicolon", 186), ("=+", "Equal", 187), (",<", "Comma", 188),
            ("-_", "Minus", 189), (".>", "Period", 190), ("/?", "Slash", 191),
            ("`~", "Backquote", 192), ("[{", "BracketLeft", 219), ("\\|", "Backslash", 220),
            ("]}", "BracketRight", 221), ("'\"", "Quote", 222),
        ];
        let (code, number) = match c {
            'a'..='z' | 'A'..='Z' => {
                let c = c.to_ascii_uppercase();
                (format!("Key{c}"), c as u32)
            }
            ' ' => ("Space".into(), 32),
            _ => {
                let digit = c.to_digit(10).or_else(|| ")!@#$%^&*(".find(c).map(|i| i as u32));
                let sign = SIGNS.iter().find(|(chars, ..)| chars.contains(c));
                match (digit, sign) {
                    (Some(d), _) => (format!("Digit{d}"), 48 + d),
                    (_, Some((_, code, number))) => (code.to_string(), *number),
                    // Not on the keyboard: an input method's.
                    _ => (String::new(), 229),
                }
            }
        };
        return (code, if press { c as u32 } else { number });
    }
    let number = match key {
        "Backspace" => 8,
        "Tab" => 9,
        "Enter" => 13,
        "Shift" => 16,
        "Control" => 17,
        "Alt" => 18,
        "Escape" => 27,
        "PageUp" => 33,
        "PageDown" => 34,
        "End" => 35,
        "Home" => 36,
        "ArrowLeft" => 37,
        "ArrowUp" => 38,
        "ArrowRight" => 39,
        "ArrowDown" => 40,
        "Delete" => 46,
        _ => 0,
    };
    let side = if matches!(key, "Shift" | "Control" | "Alt") { "Left" } else { "" };
    (format!("{key}{side}"), number)
}

/// Compile + run an element's `on<type>` attribute as `function(event){ … }`.
/// Compile error / throw → caught, non-fatal. Returns whether one existed.
pub(crate) fn run_inline_handler(
    h: &NodeHandle,
    ty: &str,
    event: &JsObject,
    current: &JsValue,
    ctx: &mut Context,
) -> bool {
    let attr = format!("on{ty}");
    let body = h
        .shared
        .borrow()
        .get_attribute(h.id, &attr)
        .map(str::to_string);
    let Some(body) = body.filter(|b| !b.trim().is_empty()) else {
        return false;
    };
    if !super::csp::allows_inline(ctx, "script-src", Some(h.id), None) {
        return false; // E102-M5
    }
    let src = format!("(function(event){{ {body}\n}})");
    // E99-M3: compiled on an empty environment stack, in this realm.
    match crate::frames::eval(ctx, &src) {
        Ok(f) => {
            if let Some(f) = f.as_object().filter(boa_engine::JsObject::is_callable) {
                set_hidden(event, "current", current.clone(), ctx);
                match f.call(current, &[event.clone().into()], ctx) {
                    // E78-M1: `return false` from an inline handler cancels.
                    Ok(v) if v.as_boolean() == Some(false) => {
                        set_hidden(event, "canceled", true, ctx);
                    }
                    Ok(_) => {}
                    Err(e) => record_throw(&e, ctx),
                }
            }
        }
        Err(e) => record_throw(&e, ctx),
    }
    true
}
