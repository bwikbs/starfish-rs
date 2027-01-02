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
    /// `None`: the `on<type>` handler (`handler.rs`, E108-M2).
    pub cb: Option<JsObject>,
    #[unsafe_ignore_trace]
    pub capture: bool,
    #[unsafe_ignore_trace]
    pub once: bool,
    #[unsafe_ignore_trace]
    pub passive: bool,
    #[unsafe_ignore_trace]
    pub removed: Rc<Cell<bool>>,
    /// E145-M10: the window whose script added it.
    pub by: Option<JsObject>,
}

impl Listener {
    pub fn handler() -> Listener {
        let removed = Default::default();
        Listener { cb: None, capture: false, once: false, passive: false, removed, by: None }
    }
}

// --- hidden event state (see interfaces.js) ---

pub(crate) fn hidden(event: &JsObject, key: &str, ctx: &mut Context) -> JsValue {
    event
        .get(JsString::from(format!("__sf_{key}")), ctx)
        .unwrap_or_default()
}

fn flag(event: &JsObject, key: &str, ctx: &mut Context) -> bool {
    hidden(event, key, ctx).to_boolean()
}

pub(crate) fn set_hidden(event: &JsObject, key: &str, v: impl Into<JsValue>, ctx: &mut Context) {
    let _ = event.set(JsString::from(format!("__sf_{key}")), v.into(), false, ctx);
}

/// `event.target = target` for events the host builds before dispatching.
pub(crate) fn set_target(event: &JsObject, target: JsValue, ctx: &mut Context) {
    set_hidden(event, "target", target, ctx);
}

// --- registration ---

/// E232-M1: the old name of the events of type `ty`, where they have one.
pub(crate) fn legacy_type(ty: &str) -> Option<&'static str> {
    Some(match ty {
        "animationend" => "webkitAnimationEnd",
        "animationiteration" => "webkitAnimationIteration",
        "animationstart" => "webkitAnimationStart",
        "transitionend" => "webkitTransitionEnd",
        _ => return None,
    })
}

/// The listener-registry key of an `EventTarget` `this`: a node's arena index,
/// `WINDOW_KEY` for the window (or a bare `addEventListener(…)` call), else a
/// key minted once per object (`new EventTarget()`).
pub(crate) fn target_key(this: &JsValue, ctx: &mut Context) -> JsResult<(u32, Option<NodeHandle>)> {
    let Some(obj) = this.as_object() else {
        return Ok((WINDOW_KEY, None));
    };
    if let Some(h) = obj.downcast_ref::<NodeHandle>() {
        return Ok((event_target_index(&h), Some(h.clone())));
    }
    if obj == ctx.global_object() || obj == *ctx.realm().global_this() {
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
    let (key, node) = target_key(this, ctx)?;
    let ty = arg_str(args, 0, ctx)?;
    let opts = args.get(2);
    let capture = capture_of(opts, ctx)?;
    // E108-M5: DOM's default passive value: scrolling input listened to on
    // the window, the document, its root or body element does not block.
    let top = |h: &NodeHandle| {
        let doc = h.shared.borrow();
        let root = doc.root();
        let html = doc.children(root).into_iter().find(|&c| doc.tag_name(c).is_some());
        h.id == root || Some(h.id) == html
            || doc.tag_name(h.id) == Some("body") && doc.parent(h.id) == html
    };
    let scrolling = matches!(ty.as_str(), "wheel" | "mousewheel" | "touchstart" | "touchmove");
    let mut passive = scrolling && (key == WINDOW_KEY || node.as_ref().is_some_and(top));
    let (mut once, mut signal) = (false, None);
    if let Some(o) = opts.and_then(JsValue::as_object) {
        once = o.get(js_string!("once"), ctx)?.to_boolean();
        let p = o.get(js_string!("passive"), ctx)?;
        if !p.is_undefined() {
            passive = p.to_boolean();
        }
        let sig = o.get(js_string!("signal"), ctx)?;
        if !sig.is_undefined() && !sig.is_object() {
            return Err(super::type_err(
                "addEventListener: 'signal' is not an AbortSignal",
            ));
        }
        signal = sig.as_object();
    }
    // E198-M1: the options are read also when there is no listener.
    let Some(cb) = args.get(1).and_then(JsValue::as_object) else {
        return Ok(JsValue::undefined());
    };
    if let Some(s) = &signal {
        if s.get(js_string!("aborted"), ctx)?.to_boolean() {
            return Ok(JsValue::undefined());
        }
    }
    let by = crate::frames::registrant(ctx);
    // E161-M5: a handler that is there comes before this listener.
    let handler = is_plain(key, node.as_ref(), ctx) && property_handler(this, &ty, ctx).is_some();
    if let Some(state) = ctx.realm().host_defined().get::<DomState>() {
        let mut map = state.listeners.borrow_mut();
        let v = map.entry((key, ty.clone())).or_default();
        if handler && v.iter().all(|l| l.cb.is_some()) {
            v.push(Listener::handler());
        }
        if v.iter().any(|l| l.cb.as_ref() == Some(&cb) && l.capture == capture) {
            return Ok(JsValue::undefined());
        }
        v.push(Listener {
            cb: Some(cb.clone()),
            capture,
            once,
            passive,
            removed: Rc::new(Cell::new(false)),
            by,
        });
    }
    super::animation::note_listener(ctx, &ty); // E139-M9
    if let Some(h) = node.as_ref().filter(|_| ty == "slotchange") {
        // E232-M2: where a node was moved from is to be known.
        // shortcut: not for an `onslotchange`; do it there too when a page has one.
        h.shared.borrow_mut().set_journal(true);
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
                let hit = l.cb.as_ref() == Some(cb) && l.capture == capture;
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

/// E162-M3: `document.open()`: nothing listens to `nodes`, of the current document, or to
/// its window any more.
pub(crate) fn forget(ctx: &Context, nodes: &std::collections::HashSet<u32>) {
    let host = ctx.realm().host_defined();
    let Some(state) = host.get::<DomState>() else { return };
    let gone = |key: u32| key == WINDOW_KEY || nodes.contains(&key);
    state.listeners.borrow_mut().retain(|(key, _), list| {
        let keep = !gone(*key);
        list.iter().filter(|_| !keep).for_each(|l| l.removed.set(true));
        keep
    });
    state.handlers.borrow_mut().retain(|(key, _), _| !gone(*key));
}

// --- the Event object ---

/// E146-M4: `event(prototype, type, bubbles, cancelable, composed, time, isTrusted)`: an
/// event object with its state.
pub(crate) fn create(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let arg = |i: usize| args.get(i).cloned().unwrap_or_default();
    let path = JsArray::new(ctx)?;
    let trusted = arg(6).as_object();
    let trusted = trusted.and_then(boa_engine::object::builtins::JsFunction::from_object);
    let hidden = Attribute::WRITABLE | Attribute::CONFIGURABLE;
    let mut init = ObjectInitializer::new(ctx);
    init.property(js_string!("__sf_type"), arg(1), hidden)
        .property(js_string!("__sf_bubbles"), arg(2), hidden)
        .property(js_string!("__sf_cancelable"), arg(3), hidden)
        .property(js_string!("__sf_composed"), arg(4), hidden)
        .property(js_string!("__sf_target"), JsValue::null(), hidden)
        .property(js_string!("__sf_current"), JsValue::null(), hidden)
        .property(js_string!("__sf_phase"), 0, hidden)
        .property(js_string!("__sf_stop"), false, hidden)
        .property(js_string!("__sf_imm"), false, hidden)
        .property(js_string!("__sf_canceled"), false, hidden)
        .property(js_string!("__sf_passive"), false, hidden)
        .property(js_string!("__sf_dispatch"), false, hidden)
        .property(js_string!("__sf_trusted"), false, hidden)
        .property(js_string!("__sf_init"), true, hidden)
        .property(js_string!("__sf_sent"), false, hidden)
        .property(js_string!("__sf_path"), path, hidden)
        .property(js_string!("__sf_ts"), arg(5), hidden)
        .accessor(js_string!("isTrusted"), trusted, None, Attribute::ENUMERABLE);
    let event = init.build();
    event.set_prototype(arg(0).as_object());
    Ok(event.into())
}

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
        "dblclick" | "mousedown" | "mouseup" | "mousemove"
        | "mouseover" | "mouseout" | "mouseenter" | "mouseleave" => "MouseEvent",
        // E105-M4
        "click" | "auxclick" | "contextmenu" | "pointerdown" | "pointerup" | "pointermove" | "pointerrawupdate" | "pointerover" | "pointerout"
        | "pointerenter" | "pointerleave" | "pointercancel" => "PointerEvent",
        "keydown" | "keyup" | "keypress" => "KeyboardEvent",
        "focus" | "blur" | "focusin" | "focusout" => "FocusEvent",
        "input" | "beforeinput" => "InputEvent",
        // E101-M5
        "compositionstart" | "compositionupdate" | "compositionend" => "CompositionEvent",
        "wheel" => "WheelEvent",
        "touchstart" | "touchmove" | "touchend" | "touchcancel" => "TouchEvent", // E177-M3
        "submit" => "SubmitEvent",
        "drag" | "dragstart" | "dragenter" | "dragleave" | "dragover" | "drop" | "dragend" => "DragEvent", // E179-M1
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
    // E190-M5: one of ours that a page sends again is the page's.
    if flag(&event, "sent", ctx) {
        set_hidden(&event, "trusted", false, ctx);
    }
    let target = if handle.is_none() && key == WINDOW_KEY {
        ctx.realm().global_this().clone().into()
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
    /// E112-M4: the (retargeted) `event.relatedTarget` they see, when it is a node.
    related: Option<JsValue>,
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
/// `composed` and the root is the target's own tree root. E112-M4: with a
/// `related` target, the path ends where it would leave a tree for the node
/// the related target is retargeted to (DOM §2.9 step 5.9.6).
fn node_path(doc: &Document, start: NodeId, composed: bool, related: Option<NodeId>) -> Vec<NodeId> {
    let target_root = tree_root(doc, start);
    let mut ids = vec![start];
    let mut cur = start;
    let mut target = start;
    loop {
        let next = match doc.kind(cur) {
            NodeKind::ShadowRoot(_) if !composed && cur == target_root => None,
            NodeKind::ShadowRoot(_) | NodeKind::Document => doc.parent(cur),
            _ => doc.assigned_slot(cur).or_else(|| doc.parent(cur)),
        };
        let next = next.filter(|&n| {
            let root = tree_root(doc, target);
            if std::iter::successors(Some(n), |&p| doc.parent(p)).any(|p| p == root) {
                return true;
            }
            target = n;
            related.is_none_or(|r| retarget(doc, r, n) != n)
        });
        match next {
            Some(n) if ids.len() < 4096 => {
                ids.push(n);
                cur = n;
            }
            _ => return ids,
        }
    }
}

fn own_document(ctx: &mut Context) -> Option<JsValue> {
    let root = super::doc_state_shared(ctx).ok()?.borrow().root();
    wrap_node(root, ctx).ok().map(JsValue::from)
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
    set_hidden(event, "sent", true, ctx);
    let mut path: Vec<PathItem> = Vec::new();
    match &handle {
        Some(h) => {
            let composed = flag(event, "composed", ctx);
            let related = hidden(event, "relatedTarget", ctx)
                .as_object()
                .and_then(|o| o.downcast_ref::<NodeHandle>().map(|r| (*r).clone()))
                .filter(|r| std::rc::Rc::ptr_eq(&r.shared, &h.shared))
                .map(|r| r.id);
            let (ids, top_is_doc) = {
                let doc = h.shared.borrow();
                // E112-M4: no path when the related target is the target, retargeted.
                let none = related.is_some_and(|r| r != h.id && retarget(&doc, r, h.id) == h.id);
                let ids = if none { Vec::new() } else { node_path(&doc, h.id, composed, related) };
                let top = *ids.last().unwrap_or(&h.id);
                let main = top == doc.root() && matches!(doc.kind(top), NodeKind::Document);
                let targets: Vec<(NodeId, Option<NodeId>)> =
                    ids.iter().map(|&n| (retarget(&doc, h.id, n), related.map(|r| retarget(&doc, r, n)))).collect();
                ((ids, targets), main)
            };
            for (&id, &(t, r)) in ids.0.iter().zip(&ids.1) {
                let Ok(value) = wrap_node(id, ctx) else {
                    continue;
                };
                let Ok(tv) = wrap_node(t, ctx) else { continue };
                let related = r.and_then(|r| wrap_node(r, ctx).ok()).map(JsValue::from);
                path.push(PathItem {
                    value: value.into(),
                    key: id.index(),
                    node: Some(NodeHandle {
                        shared: h.shared.clone(),
                        id,
                    }),
                    target: tv.into(),
                    related,
                });
            }
            if top_is_doc && ty != "load" {
                let top_target = path.last().map(|p| p.target.clone()).unwrap_or_default();
                let related = path.last().and_then(|p| p.related.clone());
                path.push(PathItem {
                    value: ctx.realm().global_this().clone().into(),
                    key: WINDOW_KEY,
                    node: None,
                    target: top_target,
                    related,
                });
            }
        }
        None => {
            // E233-M3: "legacy target override": the document, for those the engine fires.
            let over = key == WINDOW_KEY && matches!(ty.as_str(), "load" | "pageshow" | "pagehide" | "unload");
            let over = (over && flag(event, "trusted", ctx)).then(|| own_document(ctx)).flatten();
            path.push(PathItem {
                value: target.clone(),
                key,
                node: None,
                target: over.unwrap_or_else(|| target.clone()),
                related: None,
            });
            // E106-M2: the parent of a target that is not a node (DOM "get the
            // parent"), as a script sets it: an IndexedDB request's
            // transaction, a transaction's database.
            let mut at = target.clone();
            for _ in 0..8 {
                let parent = at.as_object().and_then(|o| o.get(js_string!("__sf_parent"), ctx).ok());
                let Some(parent) = parent.filter(JsValue::is_object) else { break };
                let Ok((key, _)) = target_key(&parent, ctx) else { break };
                path.push(PathItem { value: parent.clone(), key, node: None, target: target.clone(), related: None });
                at = parent;
            }
        }
    }
    let values: Vec<JsValue> = path.iter().map(|p| p.value.clone()).collect();
    let arr = JsArray::from_iter(values, ctx);
    set_hidden(event, "path", arr, ctx);
    // E112-M4: per entry, 1 = a closed shadow root, 2 = the target's slot in a
    // closed tree (DOM "root-of-closed-tree" / "slot-in-closed-tree"), for
    // `composedPath()`.
    let flags: Vec<JsValue> = path
        .iter()
        .enumerate()
        .map(|(i, p)| {
            let Some(n) = &p.node else { return 0.into() };
            let doc = n.shared.borrow();
            let closed = |r: Option<NodeId>| r.and_then(|r| doc.shadow_mode(r)) == Some(starfish_dom::ShadowMode::Closed);
            let root_closed = closed(Some(n.id));
            // The slot a node before it on the path is assigned to.
            let prev = i.checked_sub(1).and_then(|j| path[j].node.as_ref());
            let slot_closed = prev.is_some_and(|t| doc.assigned_slot(t.id) == Some(n.id))
                && closed(doc.enclosing_shadow_root(n.id));
            (i32::from(root_closed) | (i32::from(slot_closed) << 1)).into()
        })
        .collect();
    let flags = JsArray::from_iter(flags, ctx);
    set_hidden(event, "pathflags", flags, ctx);
    let bubbles = flag(event, "bubbles", ctx);
    // E112-M4: clearTargets, decided before the listeners run: the last entry
    // with a target of its own has its target or related target in a shadow tree.
    let in_shadow = |v: &JsValue| {
        v.as_object().and_then(|o| o.downcast_ref::<NodeHandle>().map(|h| (*h).clone())).is_some_and(|n| {
            let doc = n.shared.borrow();
            matches!(doc.kind(tree_root(&doc, n.id)), NodeKind::ShadowRoot(_))
        })
    };
    let own = path.iter().rev().find(|p| p.value == p.target);
    let clear = own.is_some_and(|p| in_shadow(&p.target) || p.related.as_ref().is_some_and(in_shadow));

    // (An event at the window alone may say that it is at the document.)
    let aimed = |p: &PathItem| p.value == p.target || path.len() == 1;

    // Capture pass (target last), then target + bubble pass.
    for item in path.iter().rev() {
        let at_target = aimed(item);
        invoke(item, &ty, event, true, if at_target { 2 } else { 1 }, ctx);
    }
    for item in &path {
        let at_target = aimed(item);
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
    let last = path.iter().rev().find(|p| bubbles || aimed(p));
    let fin = if clear { JsValue::null() } else { last.map(|p| p.target.clone()).unwrap_or_default() };
    set_hidden(event, "target", fin, ctx);
    if let Some(r) = last.and_then(|p| p.related.clone()) {
        set_hidden(event, "relatedTarget", if clear { JsValue::null() } else { r }, ctx);
    }
    !flag(event, "canceled", ctx)
}

/// Run the listeners of one path entry for one phase.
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
    if let Some(r) = &item.related {
        set_hidden(event, "relatedTarget", r.clone(), ctx); // E112-M4
    }
    set_hidden(event, "phase", phase, ctx);
    set_hidden(event, "current", item.value.clone(), ctx);
    // E108-M5: `mousewheel`, the legacy name, where nothing listens to `wheel`.
    let ty = if ty == "wheel" && !listened(item.key, "wheel", ctx) { "mousewheel" } else { ty };
    // E232-M1: so the old names of these, which the event has then.
    let old = legacy_type(ty).unwrap_or(ty);
    if old != ty && flag(event, "trusted", ctx) && !listened(item.key, ty, ctx) && !super::handler::appeared(item.key, item.node.as_ref(), ty, &[], ctx) {
        set_hidden(event, "type", JsString::from(old), ctx);
        run_listeners(item.key, item.node.as_ref(), old, event, &item.value, Some(capture), ctx);
        set_hidden(event, "type", JsString::from(ty), ctx);
        return;
    }
    let handled = run_listeners(item.key, item.node.as_ref(), ty, event, &item.value, Some(capture), ctx);
    if handled || capture || !is_plain(item.key, item.node.as_ref(), ctx) || flag(event, "imm", ctx) {
        return;
    }
    run_property_handler(ty, event, &item.value, ctx);
}

/// E108-M2: an `XMLHttpRequest`, a worker, …: `target.on<type>` is a plain property.
fn is_plain(key: u32, node: Option<&NodeHandle>, ctx: &Context) -> bool {
    node.is_none() && (key != WINDOW_KEY || !in_window(ctx))
}

fn property_handler(target: &JsValue, ty: &str, ctx: &mut Context) -> Option<JsObject> {
    target.as_object()?.get(JsString::from(format!("on{ty}")), ctx).ok()?.as_object()
}

fn run_property_handler(ty: &str, event: &JsObject, target: &JsValue, ctx: &mut Context) {
    if let Some(f) = property_handler(target, ty, ctx) {
        let run = |ctx: &mut Context| super::handler::call(&f, false, ty, event, target, ctx);
        if let Err(e) = with_event(Some(event), &f, ctx, run) {
            set_hidden(event, "threw", true, ctx); // E106-M2: IndexedDB aborts
            record_throw(&e, ctx);
        }
        crate::after_callback(ctx);
    }
}

/// E230-M3: whether `window.event` is none for the listeners at `node`: in a shadow tree.
pub(super) fn is_hidden(node: Option<&NodeHandle>) -> bool {
    node.is_some_and(|h| {
        let doc = h.shared.borrow();
        doc.has_shadow_trees() && (doc.shadow_mode(h.id).is_some() || doc.enclosing_shadow_root(h.id).is_some())
    })
}

/// E232-M1: run what calls `callback` with `event` as the `window.event` of the window that
/// the callback is of.
pub(super) fn with_event<R>(
    event: Option<&JsObject>,
    callback: &JsObject,
    ctx: &mut Context,
    run: impl FnOnce(&mut Context) -> R,
) -> R {
    let realm = crate::frames::home(callback, ctx);
    let now = |e: Option<JsObject>| {
        let host = realm.host_defined();
        host.get::<DomState>().and_then(|s| std::mem::replace(&mut *s.event.borrow_mut(), e))
    };
    let outer = now(event.cloned());
    let result = run(ctx);
    now(outer);
    result
}

/// E232-M1: `callback` threw `e`: its own window hears of it.
pub(crate) fn throw_at_home(e: &boa_engine::JsError, callback: &JsObject, ctx: &mut Context) {
    let own = Some(crate::frames::home(callback, ctx)).filter(|r| r != ctx.realm());
    let own = own.map(|r| crate::frames::enter(ctx, r));
    record_throw(e, ctx);
    if let Some(old) = own {
        crate::frames::leave(ctx, old);
    }
}

fn listened(key: u32, ty: &str, ctx: &Context) -> bool {
    let state = ctx.realm().host_defined();
    let state = state.get::<DomState>();
    state.is_some_and(|s| s.listeners.borrow().get(&(key, ty.to_string())).is_some_and(|v| !v.is_empty()))
}

/// E108-M5: an event of `types` (`wheel`, `touchmove`) is cancelable when a listener on
/// its way may cancel it: also one outside of the shadow tree, or an `on…` attribute.
fn blocking_listener(target: NodeId, types: &[&str], doc: &starfish_dom::Document, ctx: &Context) -> bool {
    let state = ctx.realm().host_defined();
    let Some(state) = state.get::<DomState>() else { return false };
    let map = state.listeners.borrow();
    let way = || std::iter::successors(Some(target), |&n| doc.composed_parent(n));
    let blocks = |k: u32, ty: &str| map.get(&(k, ty.to_string())).is_some_and(|v| v.iter().any(|l| !l.passive));
    types.iter().any(|ty| {
        let on = format!("on{ty}");
        blocks(WINDOW_KEY, ty) || way().any(|n| blocks(n.index(), ty) || doc.get_attribute(n, &on).is_some())
    })
}

/// E190-M3: whether an event `ty` at `target` has a listener on its way.
pub(crate) fn heard(target: NodeId, ty: &str, ctx: &Context) -> bool {
    let way: Vec<NodeId> = {
        let state = ctx.realm().host_defined();
        let Some(state) = state.get::<DomState>() else { return false };
        let doc = state.doc.borrow();
        let way: Vec<_> = std::iter::successors(Some(target), |&n| doc.composed_parent(n)).collect();
        if way.iter().any(|&n| doc.get_attribute(n, &format!("on{ty}")).is_some()) {
            return true;
        }
        way
    };
    listened(WINDOW_KEY, ty, ctx) || way.iter().any(|n| listened(n.index(), ty, ctx))
}

fn in_window(ctx: &Context) -> bool {
    ctx.realm().host_defined().get::<DomState>().is_some_and(|s| s.window.get())
}

/// Call the listeners registered under `(index, ty)` on a snapshot of the
/// list; `capture: None` runs both kinds (lifecycle events fired directly).
/// Whether the handler had its place among them.
fn run_listeners(
    index: u32,
    node: Option<&NodeHandle>,
    ty: &str,
    event: &JsObject,
    current: &JsValue,
    capture: Option<bool>,
    ctx: &mut Context,
) -> bool {
    let mut listeners: Vec<Listener> = match ctx.realm().host_defined().get::<DomState>() {
        Some(state) => state
            .listeners
            .borrow()
            .get(&(index, ty.to_string()))
            .cloned()
            .unwrap_or_default(),
        None => Vec::new(),
    };
    if capture != Some(true) && super::handler::appeared(index, node, ty, &listeners, ctx) {
        listeners.insert(0, Listener::handler());
    }
    let handled = listeners.iter().any(|l| l.cb.is_none());
    let shown = (!listeners.is_empty() && !is_hidden(node)).then_some(event);
    for l in listeners {
        if l.removed.get() || capture.is_some_and(|c| c != l.capture) {
            continue;
        }
        let Some(cb) = &l.cb else {
            if is_plain(index, node, ctx) {
                run_property_handler(ty, event, current, ctx);
            } else if let Err(e) = super::handler::run(index, node, ty, event, current, ctx) {
                record_throw(&e, ctx);
            }
            crate::after_callback(ctx);
            if flag(event, "imm", ctx) {
                break;
            }
            continue;
        };
        if l.once {
            remove_listener(index, ty, cb, l.capture, ctx);
        }
        if l.passive {
            set_hidden(event, "passive", true, ctx);
        }
        let result = crate::frames::run_as(l.by.as_ref(), ctx, |ctx| with_event(shown, cb, ctx, |ctx| {
            if cb.is_callable() {
                return cb.call(current, &[event.clone().into()], ctx);
            }
            match cb.get(js_string!("handleEvent"), ctx)?.as_callable() {
                Some(f) => f.call(&cb.clone().into(), &[event.clone().into()], ctx),
                None => Err(super::type_err("listener has no handleEvent method")),
            }
        }));
        if l.passive {
            set_hidden(event, "passive", false, ctx);
        }
        if let Err(e) = result {
            set_hidden(event, "threw", true, ctx); // E106-M2: IndexedDB aborts
            // E207-M4: the window hears of it that the listener is from (E232-M1: not who added it).
            throw_at_home(&e, cb, ctx);
        }
        crate::after_callback(ctx);
        if flag(event, "imm", ctx) {
            break;
        }
    }
    handled
}

/// Fire the `(target, type)` listeners at one node only (no path). `current` is
/// `this` / `currentTarget`.
pub(crate) fn fire_at(
    h: &NodeHandle,
    ty: &str,
    event: &JsObject,
    current: &JsValue,
    ctx: &mut Context,
) {
    set_hidden(event, "current", current.clone(), ctx);
    set_hidden(event, "phase", 2, ctx);
    run_listeners(event_target_index(h), Some(h), ty, event, current, None, ctx);
}

/// E85-M3: fire a trusted, non-bubbling event at the window (`popstate`, `hashchange`,
/// E233-M3: `pageshow`, `beforeunload`, …): listeners, then the `window.on<type>` property.
/// `props` are of its interface.
pub(crate) fn fire_at_window(ty: &str, props: &[(&str, JsValue)], ctx: &mut Context) {
    let win = JsValue::from(ctx.realm().global_this().clone());
    let iface = match ty {
        "popstate" => "PopStateEvent",
        "hashchange" => "HashChangeEvent",
        "pageshow" | "pagehide" => "PageTransitionEvent",
        "beforeunload" => "BeforeUnloadEvent",
        _ => "Event",
    };
    let mut init = ObjectInitializer::new(ctx);
    let page = matches!(ty, "pageshow" | "pagehide");
    init.property(js_string!("cancelable"), page || ty == "beforeunload", Attribute::all());
    init.property(js_string!("bubbles"), page, Attribute::all());
    for (k, v) in props {
        init.property(JsString::from(*k), v.clone(), Attribute::all());
    }
    let init = init.build();
    let ev = construct(iface, ty, init, ctx);
    set_hidden(&ev, "trusted", true, ctx);
    dispatch(&win, WINDOW_KEY, None, &ev, ctx);
}

/// Remember a caught listener / inline-handler throw for the host dispatch.
pub(crate) fn record_throw(e: &boa_engine::JsError, ctx: &mut Context) {
    #[cfg(feature = "workers")]
    if crate::worker::scope::report_throw(ctx, e) {
        return;
    }
    let Some(message) = super::report::exception(ctx, e) else { return }; // E108-M2
    if let Some(state) = ctx.realm().host_defined().get::<DomState>() {
        state.event_errors.borrow_mut().push(message);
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
    // E114-M4: a text control the user changed since it got the focus fires
    // `change` as it loses it, before `blur` (as Chrome does).
    super::selection::moved(ctx, ty == "selectionchange"); // E153-M9
    super::observer::record_edits(ctx);
    // E195-M1: HTML "activation triggering input event".
    let is = |k: &str, v: &str| init.strings.contains(&(k, v));
    if match ty {
        "keydown" => !is("key", "Escape"),
        "mousedown" | "touchend" => true,
        "pointerdown" => is("pointerType", "mouse"),
        "pointerup" => !is("pointerType", "mouse"),
        _ => false,
    } {
        crate::frames::activate(ctx);
    }
    let mut changed = Vec::new();
    if ty == "blur" && user_change(target, ctx) {
        changed = dispatch_host_event(target, "change", crate::EventInit::default(), ctx).1;
    }
    if ty == "submit" {
        let go = by_user(&[js_string!("submit").into()], target, ctx);
        return (!go.is_none_or(|go| go.to_boolean()), changed);
    }
    let (prevented, mut errors) = dispatch_host_event(target, ty, init, ctx);
    changed.append(&mut errors);
    if ty == "click" && !prevented {
        by_user(&[js_string!("click").into()], target, ctx); // E154-M4
    }
    if ty == "keydown" && !prevented {
        if let Some((_, key)) = init.strings.iter().find(|(k, _)| *k == "key") {
            let args = [js_string!("key").into(), JsString::from(*key).into(), init.modifiers[1].into()];
            by_user(&args, target, ctx);
        }
    }
    let enter = ty == "keypress" && init.strings.contains(&("key", "Enter"));
    if enter && !prevented && !multi_line(target, ctx) && user_change(target, ctx) {
        note_focus_value(target, "focus", ctx);
        changed.extend(dispatch_host_event(target, "change", crate::EventInit::default(), ctx).1);
    }
    (prevented, changed)
}

/// E153-M9: run the page's part (html.js) of what the user did at `target`.
fn by_user(what: &[JsValue], target: NodeId, ctx: &mut Context) -> Option<JsValue> {
    let hook = ctx.realm().host_defined().get::<DomState>()?.user_hook.borrow().clone()?;
    let node = super::wrap_node(target, ctx).ok()?;
    let mut args = what.to_vec();
    args.insert(1, node.into());
    hook.call(&JsValue::undefined(), &args, ctx).ok()
}

/// E114-M4: note what the change on blur needs — the value of a text
/// control as it gets the focus (`focus`), the user's edits (a trusted
/// `input`) — and, at `blur`, whether the value went on to differ from that
/// one (HTML: "the user commits the change"). A script's `.value` alone
/// fires none.
/// E153-M3: so does Enter in an `<input>`, if the page lets it.
fn user_change(target: NodeId, ctx: &mut Context) -> bool {
    let realm = ctx.realm().clone();
    let host = realm.host_defined();
    let Some(state) = host.get::<DomState>() else {
        return false;
    };
    let noted = state.focus_value.take();
    noted.is_some_and(|(n, before, edited)| {
        n == target && edited && state.doc.borrow().control_value(n) != before
    })
}

fn multi_line(target: NodeId, ctx: &mut Context) -> bool {
    let state = ctx.realm().host_defined().get::<DomState>().map(|s| s.doc.clone());
    state.is_some_and(|doc| doc.borrow().tag_name(target) == Some("textarea"))
}

fn note_focus_value(target: NodeId, ty: &str, ctx: &mut Context) {
    let realm = ctx.realm().clone();
    let host = realm.host_defined();
    let Some(state) = host.get::<DomState>() else {
        return;
    };
    let mut noted = state.focus_value.borrow_mut();
    match ty {
        "focus" => {
            let doc = state.doc.borrow();
            let text = match doc.tag_name(target) {
                Some("textarea") => true,
                Some("input") => matches!(
                    doc.input_kind(target),
                    Some("text" | "search" | "tel" | "url" | "email" | "password" | "number")
                ),
                _ => false,
            };
            *noted = text.then(|| (target, doc.control_value(target), false));
        }
        "input" => {
            if let Some((_, _, edited)) = noted.as_mut().filter(|(n, ..)| *n == target) {
                *edited = true;
            }
        }
        _ => {}
    }
}

fn dispatch_host_event(
    target: NodeId,
    ty: &str,
    init: crate::EventInit<'_>,
    ctx: &mut Context,
) -> (bool, Vec<String>) {
    note_focus_value(target, ty, ctx); // E114-M4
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
    for (k, v) in init.strings.iter().filter(|(k, _)| !k.starts_with("text/")) {
        props.push((JsString::from(*k), JsString::from(*v).into()));
    }
    // E191-M1: these are what an edit puts in.
    let of = |ty: &str| init.strings.iter().find(|(k, _)| *k == ty).map(|(_, v)| *v);
    if let Some(text) = of("text/plain") {
        if let Ok(data) = super::clipboard::transfer(text, of("text/html").unwrap_or_default(), ctx) {
            props.push((js_string!("dataTransfer"), data));
        }
    }
    for (k, v) in init.numbers {
        props.push((JsString::from(*k), (*v).into()));
    }
    // E105-M4
    let interface = host_interface(ty);
    if matches!(interface, "MouseEvent" | "PointerEvent" | "KeyboardEvent" | "TouchEvent" | "DragEvent") {
        for (k, held) in ["ctrlKey", "shiftKey", "altKey"].into_iter().zip(init.modifiers) {
            props.push((JsString::from(k), held.into()));
        }
    }
    if let Some((_, key)) = init.strings.iter().find(|(k, _)| interface == "KeyboardEvent" && *k == "key") {
        let (code, number) = key_codes(key, ty == "keypress");
        props.push((js_string!("code"), JsString::from(code).into()));
        props.push((js_string!("keyCode"), number.into()));
        props.push((js_string!("which"), number.into()));
        if ty == "keypress" {
            props.push((js_string!("charCode"), number.into())); // E153-M9
        }
    }
    // Of a pointer, or of none (Pointer Events).
    if ty == "click" && !init.strings.iter().any(|(k, _)| *k == "pointerType") {
        props.push((js_string!("pointerId"), (-1).into()));
    }
    if let Some(data) = init.data {
        props.push((js_string!("dataTransfer"), data.clone().into())); // E179-M1
    }
    // E177-M3
    if interface == "TouchEvent" {
        props.extend(touch_lists(init.touches, target, ctx));
    }
    // E157-M7: the window, and the other element of a move from one to the other.
    if interface.ends_with("Event") && !matches!(interface, "Event" | "InputEvent" | "SubmitEvent") {
        props.push((js_string!("view"), ctx.realm().global_this().clone().into()));
        let other = init.related.filter(|n| n.index() < shared.borrow().node_count());
        if let Some(other) = other.and_then(|n| wrap_node(n, ctx).ok()) {
            props.push((js_string!("relatedTarget"), other.into()));
        }
    }
    let stays = matches!(ty, "mouseenter" | "mouseleave" | "pointerenter" | "pointerleave");
    let focus = matches!(ty, "focus" | "blur");
    // E114-M4: `input` and `change` cannot be cancelled, and `change` stays
    // in its shadow tree (HTML, UI Events).
    let cancelable = match ty {
        _ if init.uncancelable => false,
        "wheel" => blocking_listener(target, &["wheel", "mousewheel"], &shared.borrow(), ctx),
        // E177-M3
        "touchstart" | "touchmove" => blocking_listener(target, &[ty], &shared.borrow(), ctx),
        "touchcancel" | "pointercancel" | "pointerrawupdate" => false,
        "input" | "change" | "focusin" | "focusout" => false,
        _ if stays || focus => false,
        _ => true,
    };
    let dict = ObjectInitializer::new(ctx)
        .property(js_string!("bubbles"), !(init.no_bubble || stays || focus), Attribute::all())
        .property(js_string!("cancelable"), cancelable, Attribute::all())
        .property(js_string!("composed"), ty != "change" && !stays, Attribute::all())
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
        let list = got.as_ref().is_some_and(|g| g.is_object()) && interface == "TouchEvent"; // E177-M3
        if got.as_ref() != Some(&v) && !list && !got.is_some_and(|g| g.is_boolean()) {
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
    if ty == "beforeinput" {
        set_target_range(&ev, &shared, target, init.strings, ctx);
    }
    let handle = NodeHandle { shared, id: target };
    let kept = dispatch(&node.into(), target.index(), Some(handle), &ev, ctx);
    (!kept, take(ctx))
}

/// E177-M3: `touches`, `targetTouches` and `changedTouches` of an event at `target`.
fn touch_lists(touches: &[starfish_dom::TouchPoint], target: NodeId, ctx: &mut Context) -> Vec<(JsString, JsValue)> {
    let mut lists: [Vec<JsValue>; 3] = Default::default();
    for t in touches {
        let Ok(node) = wrap_node(t.target, ctx) else { continue };
        let init = ObjectInitializer::new(ctx)
            .property(js_string!("identifier"), t.id, Attribute::all())
            .property(js_string!("target"), node, Attribute::all())
            .build();
        let force = if t.down { 1.0 } else { 0.0 };
        for (k, v) in [
            ("clientX", t.client.0),
            ("clientY", t.client.1),
            ("screenX", t.client.0),
            ("screenY", t.client.1),
            ("pageX", t.page.0),
            ("pageY", t.page.1),
            ("radiusX", 0.5),
            ("radiusY", 0.5),
            ("force", force),
        ] {
            let _ = init.set(JsString::from(k), v, false, ctx);
        }
        let made = super::interfaces::ctor(ctx, "Touch").and_then(|c| c.construct(&[init.into()], None, ctx).ok());
        let Some(touch) = made else { continue };
        for (list, on) in lists.iter_mut().zip([t.down, t.down && t.target == target, t.changed]) {
            if on {
                list.push(touch.clone().into());
            }
        }
    }
    let names = ["touches", "targetTouches", "changedTouches"].into_iter().zip(lists);
    names
        .map(|(name, list)| (JsString::from(name), boa_engine::object::builtins::JsArray::from_iter(list, ctx).into()))
        .collect()
}

/// E157-M4: what `getTargetRanges()` gives in an editing host: [node, offset, node, offset].
fn set_target_range(ev: &JsObject, doc: &super::SharedDoc, target: NodeId, init: &[(&str, &str)], ctx: &mut Context) {
    let range = {
        let doc = doc.borrow();
        let ty = init.iter().find(|(k, _)| *k == "inputType").map_or("", |(_, v)| *v);
        let control = matches!(doc.tag_name(target), Some("input" | "textarea"));
        let host = starfish_dom::editing::editing_host(&doc, target).filter(|_| !control);
        host.and_then(|h| starfish_dom::editing::target_range(&doc, Some(h), ty))
    };
    let Some((s, e)) = range else { return };
    let (Ok(a), Ok(b)) = (wrap_node(s.node, ctx), wrap_node(e.node, ctx)) else { return };
    let range = [a.into(), JsValue::from(s.offset), b.into(), JsValue::from(e.offset)];
    let range = boa_engine::object::builtins::JsArray::from_iter(range, ctx);
    set_hidden(ev, "targetRange", range, ctx);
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

#[cfg(test)]
mod e114_tests {
    use crate::ScriptSession;
    use starfish_net::LocalLoader;
    use std::rc::Rc;

    // E114-M4: the host's `input` cannot be cancelled; `change` comes before
    // `blur` when the user's edits left a value other than the one at focus.
    #[test]
    fn a_user_edit_fires_change_before_blur() {
        let html = "<input id=i value=a><script>var i = document.getElementById('i');\
             i.oninput = (e) => console.log('input', e.cancelable, e.composed);\
             i.onchange = (e) => console.log('change', e.cancelable, e.composed, e.bubbles);\
             i.onblur = () => console.log('blur');</script>";
        let base = starfish_net::Url::parse("file:///x/index.html").unwrap();
        let doc = starfish_html::parse(html);
        let (mut s, _) =
            ScriptSession::start(doc, &base, Rc::new(LocalLoader), Rc::new(Vec::new()), 800.0);
        let i = (0..s.document().node_count())
            .map(starfish_dom::NodeId::from_index)
            .find(|&n| s.document().get_attribute(n, "id") == Some("i"))
            .unwrap();
        let said = |s: &mut ScriptSession, ty: &str| {
            let out = s.dispatch_event(i, ty);
            out.console.into_iter().map(|m| m.text).collect::<Vec<_>>()
        };
        said(&mut s, "focus");
        s.document_mut().set_control_value(i, "ab");
        assert_eq!(said(&mut s, "input"), ["input false true"]);
        assert_eq!(said(&mut s, "blur"), ["change false false true", "blur"]);
        // Edited back to the value at focus, or set by a script only: none.
        said(&mut s, "focus");
        said(&mut s, "input");
        assert_eq!(said(&mut s, "blur"), ["blur"]);
        said(&mut s, "focus");
        s.document_mut().set_control_value(i, "c");
        assert_eq!(said(&mut s, "blur"), ["blur"]);
    }
}
