//! E108-M2: event handler attributes (HTML §8.1.8.1): `el.onclick = f`,
//! `<a onclick="…">`, `window.onload` and `<body onload>`, which is the same one.
//! `html.js` defines the accessors. A handler is a [`super::event::Listener`]
//! without a callback of its own: it keeps the place where it was first set, and
//! what it calls is looked up here when its turn comes.

use boa_engine::object::builtins::JsArray;
use boa_engine::{js_string, Context, Finalize, JsObject, JsResult, JsString, JsValue, Trace};
use starfish_dom::NodeId;

use super::event::{hidden, record_throw, set_hidden, target_key, Listener};
use super::node::arg_str;
use super::{wrap_node, DomState, NodeHandle, WINDOW_KEY};

/// On elements, documents and windows.
const GLOBAL: &[&str] = &[
    "abort", "animationcancel", "animationend", "animationiteration", "animationstart", "auxclick",
    "beforeinput", "beforematch", "beforetoggle", "blur", "cancel", "canplay", "canplaythrough", "change", "click",
    "close", "command", "contextlost", "contextmenu", "contextrestored", "copy", "cuechange", "cut", "dblclick", "drag",
    "dragend", "dragenter", "dragleave", "dragover", "dragstart", "drop", "durationchange", "emptied", "ended",
    "error", "focus", "formdata", "gotpointercapture", "input", "invalid", "keydown", "keypress", "keyup", "load",
    "loadeddata", "loadedmetadata", "loadstart", "lostpointercapture", "mousedown", "mouseenter", "mouseleave",
    "mousemove", "mouseout", "mouseover", "mouseup", "paste", "pause", "play", "playing", "pointercancel",
    "pointerdown", "pointerenter", "pointerleave", "pointermove", "pointerout", "pointerover", "pointerup",
    "progress", "ratechange", "reset", "resize", "scroll", "scrollend", "scrollsnapchange",
    "scrollsnapchanging", "securitypolicyviolation", "seeked",
    "seeking", "select", "selectionchange", "selectstart", "slotchange", "stalled", "submit", "suspend",
    "timeupdate", "toggle", "transitioncancel", "transitionend", "transitionrun", "transitionstart",
    "volumechange", "waiting", "webkitanimationend", "webkitanimationiteration", "webkitanimationstart",
    "webkittransitionend", "wheel",
];
/// E177-M3: as `GLOBAL`, with a touch screen only: pages look for `ontouchstart` to
/// find out if there is one (as Chrome).
const TOUCH: &[&str] = &["touchcancel", "touchend", "touchmove", "touchstart"];
/// E190-M3: as `GLOBAL`, in a secure context only.
const SECURE: &[&str] = &["pointerrawupdate"];
/// Whether the window `global` is one.
pub(crate) fn secure(global: &JsObject, ctx: &mut Context) -> bool {
    global.get(js_string!("isSecureContext"), ctx).is_ok_and(|v| v.to_boolean())
}
/// On the window; `<body>` has them for it.
const WINDOW: &[&str] = &[
    "afterprint", "beforeprint", "beforeunload", "hashchange", "languagechange", "message", "messageerror",
    "offline", "online", "pagehide", "pageshow", "popstate", "rejectionhandled", "storage",
    "unhandledrejection", "unload",
];
/// Of `GLOBAL`, those `<body>` has for the window.
const BODY: &[&str] = &["blur", "error", "focus", "load", "resize", "scroll"];
const DOCUMENT: &[&str] = &["readystatechange", "visibilitychange"];

/// E232-M1: the event that `on<name>` is a handler for.
fn event_type(name: &str) -> String {
    let old = ["webkitAnimationEnd", "webkitAnimationIteration", "webkitAnimationStart", "webkitTransitionEnd"];
    old.into_iter().find(|t| t.eq_ignore_ascii_case(name)).unwrap_or(name).to_string()
}

fn of_window(ty: &str) -> bool {
    WINDOW.contains(&ty) || BODY.contains(&ty)
}

/// What a handler calls now.
#[derive(Trace, Finalize)]
pub(crate) struct Slot {
    func: Option<JsObject>,
    /// The attribute when `func` was set: a later value replaces it.
    #[unsafe_ignore_trace]
    seen: Option<String>,
}

/// `[global, window, document]`: the names, for `html.js`.
pub(crate) fn names(ctx: &mut Context) -> JsObject {
    let mut all = Vec::new();
    let touch = if super::view::touch_screen(ctx) { TOUCH } else { &[] };
    let secure = if secure(&ctx.global_object(), ctx) { SECURE } else { &[] };
    for list in [&[GLOBAL, touch, secure].concat(), WINDOW, DOCUMENT] {
        let list = list.iter().map(|n| JsString::from(*n).into()).collect::<Vec<JsValue>>();
        all.push(JsArray::from_iter(list, ctx).into());
    }
    if let Some(s) = ctx.realm().host_defined().get::<DomState>() {
        s.window.set(true);
    }
    JsArray::from_iter(all, ctx).into()
}

/// The target a handler named `ty` of `this` belongs to.
fn place(this: &JsValue, ty: &str, ctx: &mut Context) -> JsResult<(u32, Option<NodeHandle>)> {
    let (key, node) = target_key(this, ctx)?;
    let body = node.as_ref().is_some_and(|h| matches!(h.shared.borrow().tag_name(h.id), Some("body" | "frameset")));
    Ok(if body && of_window(ty) { (WINDOW_KEY, None) } else { (key, node) })
}

/// The element with the `on<ty>` attribute for this target, and the attribute.
fn attribute(key: u32, node: Option<&NodeHandle>, ty: &str, ctx: &Context) -> Option<(NodeId, String)> {
    let host = ctx.realm().host_defined();
    let state = host.get::<DomState>().filter(|s| s.window.get())?;
    let lower = if ty.starts_with("webkit") { ty.to_ascii_lowercase() } else { ty.to_string() };
    let (ty, name) = (lower.as_str(), format!("on{lower}"));
    let of = |doc: &starfish_dom::Document, id| Some((id, doc.get_attribute(id, &name)?.to_string()));
    match node {
        Some(h) => {
            let doc = h.shared.borrow();
            let body = matches!(doc.tag_name(h.id), Some("body" | "frameset")) && of_window(ty);
            of(&doc, h.id).filter(|_| !body && (GLOBAL.contains(&ty) || TOUCH.contains(&ty) || WINDOW.contains(&ty)))
        }
        None if key == WINDOW_KEY && of_window(ty) => {
            let doc = state.doc.borrow();
            let html = doc.children(doc.root()).into_iter().find(|&n| doc.tag_name(n) == Some("html"))?;
            let body = |&n: &NodeId| matches!(doc.tag_name(n), Some("body" | "frameset"));
            of(&doc, doc.children(html).into_iter().find(body)?)
        }
        None => None,
    }
}

/// A script gave element `h` the attribute `name`: an `on<type>` one makes a
/// handler after the listeners there are.
pub(crate) fn attribute_added(h: &NodeHandle, name: &str, ctx: &mut Context) {
    let Some(ty) = name.strip_prefix("on").map(event_type) else { return };
    let ty = ty.as_str();
    let body = matches!(h.shared.borrow().tag_name(h.id), Some("body" | "frameset"));
    let (key, node) = if body && of_window(ty) { (WINDOW_KEY, None) } else { (h.id.index(), Some(h.clone())) };
    // E232-M1: also one that is not (or not yet) in the document sets that of the window.
    if key == WINDOW_KEY && attribute(key, None, ty, ctx).is_none() {
        let code = h.shared.borrow().get_attribute(h.id, name).map(str::to_string);
        let func = code.and_then(|code| compile(key, h.id, ty, &code, ctx));
        if let Some(s) = ctx.realm().host_defined().get::<DomState>() {
            s.handlers.borrow_mut().insert((key, ty.to_string()), Slot { func, seen: None });
            let mut lists = s.listeners.borrow_mut();
            let list = lists.entry((key, ty.to_string())).or_default();
            if list.iter().all(|l| l.cb.is_some()) {
                list.push(Listener::handler());
            }
        }
        return;
    }
    let host = ctx.realm().host_defined();
    let Some(s) = host.get::<DomState>() else { return };
    let mut lists = s.listeners.borrow_mut();
    if let Some(list) = lists.get_mut(&(key, ty.to_string())) {
        if attribute(key, node.as_ref(), ty, ctx).is_some() && list.iter().all(|l| l.cb.is_some()) {
            list.push(Listener::handler());
        }
    }
}

/// Whether an attribute makes a handler that is not among the listeners yet: one
/// the parser made, which comes before them.
pub(crate) fn appeared(key: u32, node: Option<&NodeHandle>, ty: &str, listeners: &[Listener], ctx: &Context) -> bool {
    listeners.iter().all(|l| l.cb.is_some()) && attribute(key, node, ty, ctx).is_some()
}

/// The function the handler calls, compiled from the attribute when that changed.
fn current(key: u32, node: Option<&NodeHandle>, ty: &str, ctx: &mut Context) -> Option<JsObject> {
    // shortcut: the document is parsed before its scripts run, so an attribute
    // after a script that set the property does not replace it; keep where the
    // parser was when scripts run during parsing.
    let attr = attribute(key, node, ty, ctx);
    let seen = attr.as_ref().map(|a| a.1.clone());
    {
        let host = ctx.realm().host_defined();
        let slots = host.get::<DomState>()?.handlers.borrow();
        match slots.get(&(key, ty.to_string())) {
            Some(s) if s.seen == seen => return s.func.clone(),
            None if seen.is_none() => return None,
            _ => {}
        }
    }
    // Null while it is compiled: an error compiling it does not reach the old one.
    let put = |func: Option<JsObject>, ctx: &Context| {
        let slot = Slot { func, seen: seen.clone() };
        let host = ctx.realm().host_defined();
        host.get::<DomState>().map(|s| s.handlers.borrow_mut().insert((key, ty.to_string()), slot));
    };
    put(None, ctx);
    let func = attr.and_then(|(el, body)| compile(key, el, ty, &body, ctx));
    put(func.clone(), ctx);
    func
}

/// The attribute as a function, in the scope of its element, the form of that and
/// the document.
fn compile(key: u32, el: NodeId, ty: &str, body: &str, ctx: &mut Context) -> Option<JsObject> {
    if !super::csp::allows_inline(ctx, "script-src", Some(el), None) {
        return None; // E102-M5
    }
    let code = match key == WINDOW_KEY {
        true if ty == "error" => format!("(function onerror(event, source, lineno, colno, error) {{\n{body}\n}})"),
        // (Its name would hide the page's function in there.)
        true if body.contains(&format!("on{ty}")) => format!("({{ on{ty}: function (event) {{\n{body}\n}} }}).on{ty}"),
        true => format!("(function on{ty}(event) {{\n{body}\n}})"),
        false => format!(
            // No names of its own, which would hide the page's.
            "(function () {{ with (arguments[0]) with (arguments[1] || {{}}) with (arguments[2]) \
             return function on{ty}(event) {{\n{body}\n}}; }})"
        ),
    };
    let made = crate::frames::eval(ctx, &code).and_then(|f| {
        let Some(scope) = f.as_callable().filter(|_| key != WINDOW_KEY) else { return Ok(f) };
        let doc = ctx.global_object().get(js_string!("document"), ctx)?;
        let el = wrap_node(el, ctx)?;
        let form = el.get(js_string!("form"), ctx)?;
        scope.call(&JsValue::undefined(), &[doc, form, el.into()], ctx)
    });
    match made {
        Ok(f) => f.as_object(),
        Err(e) => {
            record_throw(&e, ctx);
            None
        }
    }
}

/// Call the handler (HTML §8.1.8.1 "the event handler processing algorithm").
pub(crate) fn run(
    key: u32,
    node: Option<&NodeHandle>,
    ty: &str,
    event: &JsObject,
    this: &JsValue,
    ctx: &mut Context,
) -> JsResult<()> {
    let Some(f) = current(key, node, ty, ctx) else { return Ok(()) };
    let shown = (!super::event::is_hidden(node)).then_some(event);
    super::event::with_event(shown, &f, ctx, |ctx| call(&f, key == WINDOW_KEY, ty, event, this, ctx))
}

pub(crate) fn call(
    f: &JsObject,
    window: bool,
    ty: &str,
    event: &JsObject,
    this: &JsValue,
    ctx: &mut Context,
) -> JsResult<()> {
    if !f.is_callable() {
        return Ok(());
    }
    let message = hidden(event, "message", ctx);
    let error = window && ty == "error" && !message.is_undefined();
    let args = match error {
        true => {
            let rest = ["filename", "lineno", "colno", "error"].map(|k| hidden(event, k, ctx));
            [message].into_iter().chain(rest).collect()
        }
        false => vec![event.clone().into()],
    };
    let out = f.call(this, &args, ctx)?;
    if ty == "beforeunload" {
        // E233-M3: any value cancels it, and is what it returns unless it has that.
        if out.is_null_or_undefined() {
            return Ok(());
        }
        let out = out.to_string(ctx)?;
        if let Some(own) = hidden(event, "answer", ctx).as_string() {
            set_hidden(event, "canceled", true, ctx);
            if own.is_empty() {
                set_hidden(event, "answer", out, ctx);
            }
        }
    } else if out.as_boolean() == Some(error) {
        set_hidden(event, "canceled", true, ctx);
    }
    Ok(())
}

/// `handler(target, type)`: what `target.on<type>` is.
pub(crate) fn get(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let ty = event_type(&arg_str(args, 1, ctx)?);
    let (key, node) = place(&args[0], &ty, ctx)?;
    Ok(current(key, node.as_ref(), &ty, ctx).map_or(JsValue::null(), JsValue::from))
}

/// `setHandler(target, type, value)`: `target.on<type> = value`.
pub(crate) fn set(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let ty = event_type(&arg_str(args, 1, ctx)?);
    let (key, node) = place(&args[0], &ty, ctx)?;
    let func = args.get(2).and_then(JsValue::as_object);
    let seen = attribute(key, node.as_ref(), &ty, ctx).map(|a| a.1);
    if let Some(s) = ctx.realm().host_defined().get::<DomState>() {
        let mut lists = s.listeners.borrow_mut();
        let list = lists.entry((key, ty.clone())).or_default();
        if func.is_none() {
            list.retain(|l| {
                l.removed.set(l.removed.get() || l.cb.is_none());
                l.cb.is_some()
            });
        } else if list.iter().all(|l| l.cb.is_some()) {
            list.push(Listener::handler());
        }
        s.handlers.borrow_mut().insert((key, ty.clone()), Slot { func, seen });
    }
    super::animation::note_listener(ctx, &ty); // E139-M9
    Ok(JsValue::undefined())
}
