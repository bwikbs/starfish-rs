//! E101-M3: the clipboard and the text-control selection for scripts.
//! `clipboard.js` builds the interfaces (`selectionStart` …, `DataTransfer`,
//! `navigator.clipboard`); the natives here read and write the document's
//! `TextSelection`s and the embedder's [`Clipboard`], and the host fires
//! `copy` / `cut` / `paste` through [`ScriptSession::dispatch_clipboard_event`].

use std::cell::RefCell;
use std::rc::Rc;

use boa_engine::object::builtins::JsArray;
use boa_engine::object::ObjectInitializer;
use boa_engine::{
    js_string, Context, Finalize, JsData, JsObject, JsResult, JsString, JsValue, NativeFunction,
    Trace,
};
use starfish_dom::{NodeId, TextSelection};

use super::{type_err, wrap_node, DomState, NodeHandle};
use crate::worker::clone::{self, Cloned};
use crate::{EventInit, EventOutcome, ScriptError, ScriptSession};

/// The clipboard as scripts and a window shell use it: plain text in, plain
/// text out. `&self`: the shell and the page's script context share one.
pub trait Clipboard {
    /// The clipboard's text ("" when it has none).
    fn get(&self) -> String;
    fn set(&self, text: &str);
    /// E191-M2: the `text/html` that was set with `text`, which the clipboard has ("": none).
    fn html(&self, _text: &str) -> String {
        String::new()
    }
    fn set_html(&self, text: &str, _html: &str) {
        self.set(text);
    }
}

/// A clipboard that lives in this process only: what a page gets until the
/// embedder hands it another ([`ScriptSession::set_clipboard`]), and what
/// tests use.
#[derive(Default)]
pub struct MemoryClipboard(RefCell<(String, String)>);

impl Clipboard for MemoryClipboard {
    fn get(&self) -> String {
        self.0.borrow().0.clone()
    }

    fn set(&self, text: &str) {
        self.set_html(text, "");
    }

    fn html(&self, _text: &str) -> String {
        self.0.borrow().1.clone()
    }

    fn set_html(&self, text: &str, html: &str) {
        *self.0.borrow_mut() = (text.to_string(), html.to_string());
    }
}

/// Realm state: the clipboard `navigator.clipboard` talks to and the shim's functions.
#[derive(Trace, Finalize, JsData)]
struct State {
    #[unsafe_ignore_trace]
    clipboard: RefCell<Rc<dyn Clipboard>>,
    fire: JsObject,
    /// E179-M1: those around an event of a drag.
    open: JsObject,
    close: JsObject,
    transfer: JsObject,
}

const SHIM: &str = include_str!("clipboard.js");

/// Evaluate `clipboard.js` with its natives. Runs after the interface
/// objects and `navigator` exist.
pub(crate) fn install(ctx: &mut Context) {
    if let Err(e) = try_install(ctx) {
        debug_assert!(false, "clipboard shim failed: {e}");
    }
}

fn try_install(ctx: &mut Context) -> JsResult<()> {
    let shim = ctx.eval_shared(SHIM)?;
    let shim = shim.as_callable().ok_or_else(|| type_err("clipboard shim is not a function"))?;
    let native = ObjectInitializer::new(ctx)
        .function(NativeFunction::from_fn_ptr(sel), js_string!("sel"), 1)
        .function(NativeFunction::from_fn_ptr(set_sel), js_string!("setSel"), 4)
        .function(NativeFunction::from_fn_ptr(read), js_string!("read"), 0)
        .function(NativeFunction::from_fn_ptr(write), js_string!("write"), 1)
        .build();
    let made = shim.call(&JsValue::undefined(), &[native.into()], ctx)?;
    let made = made.as_object().ok_or_else(|| type_err("clipboard shim returned no functions"))?;
    let mut function = |name: JsString| {
        let f = made.get(name, ctx)?.as_object();
        f.ok_or_else(|| type_err("clipboard shim returned no functions"))
    };
    let (fire, open, close) = (function(js_string!("fire"))?, function(js_string!("open"))?, function(js_string!("close"))?);
    let transfer = function(js_string!("transfer"))?;
    let clipboard: Rc<dyn Clipboard> = Rc::new(MemoryClipboard::default());
    let state = State { clipboard: RefCell::new(clipboard), fire, open, close, transfer };
    ctx.realm().host_defined_mut().insert(state);
    Ok(())
}

fn node_arg(args: &[JsValue]) -> JsResult<NodeHandle> {
    NodeHandle::from_this(args.first().unwrap_or(&JsValue::undefined()))
}

/// `sel(el)`: `[start, end, direction]` of its `TextSelection`, or null.
fn sel(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let h = node_arg(args)?;
    let Some(s) = h.shared.borrow().text_selection(h.id) else {
        return Ok(JsValue::null());
    };
    let direction = match s.backward {
        Some(true) => js_string!("backward"),
        Some(false) => js_string!("forward"),
        None => js_string!("none"),
    };
    let parts = [s.start.into(), s.end.into(), direction.into()];
    Ok(JsArray::from_iter(parts, ctx).into())
}

/// `setSel(el, start, end, direction)`.
fn set_sel(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let h = node_arg(args)?;
    let num = |i: usize, ctx: &mut Context| args.get(i).cloned().unwrap_or_default().to_u32(ctx);
    let (start, end) = (num(1, ctx)?, num(2, ctx)?);
    let direction = args.get(3).cloned().unwrap_or_default().to_string(ctx)?;
    let backward = match direction.to_std_string_escaped().as_str() {
        "backward" => Some(true),
        "forward" => Some(false),
        _ => None,
    };
    h.shared.borrow_mut().set_text_selection(h.id, TextSelection { start, end, backward });
    Ok(JsValue::undefined())
}

fn host(ctx: &Context) -> Option<Rc<dyn Clipboard>> {
    let host = ctx.realm().host_defined();
    host.get::<State>().map(|s| s.clipboard.borrow().clone())
}

/// `read()`: the clipboard's text.
fn read(_t: &JsValue, _a: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let text = host(ctx).map(|c| c.get()).unwrap_or_default();
    Ok(JsString::from(text).into())
}

/// `write(text)`.
fn write(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let text = args.first().cloned().unwrap_or_default().to_string(ctx)?;
    if let Some(c) = host(ctx) {
        c.set(&text.to_std_string_escaped());
    }
    Ok(JsValue::undefined())
}

/// Call the shim's `fire(target, type, text, html)`: (default prevented, the
/// `text/plain` and `text/html` data the listeners left).
fn fire(target: NodeId, ty: &str, (text, html): (&str, &str), ctx: &mut Context) -> JsResult<(bool, Option<(String, String)>)> {
    let fire = ctx.realm().host_defined().get::<State>().map(|s| s.fire.clone());
    let Some(fire) = fire else {
        return Ok((false, None));
    };
    let node = wrap_node(target, ctx)?;
    let args = [node.into(), JsString::from(ty).into(), JsString::from(text).into(), JsString::from(html).into()];
    let out = fire.call(&JsValue::undefined(), &args, ctx)?;
    let out = out.as_object().ok_or_else(|| type_err("no result"))?;
    let prevented = out.get(0, ctx)?.to_boolean();
    let left = [out.get(1, ctx)?, out.get(2, ctx)?].map(|v| v.as_string().map(|s| s.to_std_string_escaped()));
    let any = left.iter().any(Option::is_some);
    let [text, html] = left.map(Option::unwrap_or_default);
    Ok((prevented, any.then_some((text, html))))
}

/// E191-M1: the `dataTransfer` of an `input` event with this text and HTML.
pub(crate) fn transfer(text: &str, html: &str, ctx: &mut Context) -> JsResult<JsValue> {
    let make = ctx.realm().host_defined().get::<State>().map(|s| s.transfer.clone());
    let make = make.ok_or_else(|| type_err("no clipboard shim"))?;
    make.call(&JsValue::undefined(), &[JsString::from(text).into(), JsString::from(html).into()], ctx)
}

/// E179-M1: what the user drags, between two events of that: copied out of the realm of
/// each, as the next one may be in a frame of another origin.
pub(crate) struct Drag {
    data: Cloned,
    /// What a drop would do now (`dropEffect`).
    effect: String,
    /// E181-M2: its `text/plain`.
    text: String,
}

/// The `dataTransfer` of the event `ty` at `target` (`close` it after that).
fn open(target: NodeId, ty: &str, drag: Option<&Drag>, (text, ours): (&str, bool), ctx: &mut Context) -> JsResult<JsObject> {
    let open = ctx.realm().host_defined().get::<State>().map(|s| s.open.clone());
    let open = open.ok_or_else(|| type_err("no clipboard shim"))?;
    let (data, effect) = match drag {
        Some(d) => (clone::read(&d.data, ctx)?, d.effect.as_str()),
        None if text.is_empty() => (JsValue::null(), "none"),
        None => (JsString::from(text).into(), if ours { "move" } else { "copy" }),
    };
    let args = [JsString::from(ty).into(), wrap_node(target, ctx)?.into(), data, JsString::from(effect).into()];
    let made = open.call(&JsValue::undefined(), &args, ctx)?;
    made.as_object().ok_or_else(|| type_err("no DataTransfer"))
}

/// The event is over, its default action `prevented`. Whether an image of what is dragged
/// is wanted, after a `dragstart`.
fn close(target: NodeId, ty: &str, dt: JsObject, (prevented, field): (bool, bool), drag: &mut Option<Drag>, ctx: &mut Context) -> JsResult<bool> {
    let close = ctx.realm().host_defined().get::<State>().map(|s| s.close.clone());
    let close = close.ok_or_else(|| type_err("no clipboard shim"))?;
    let effect = drag.as_ref().map_or("none", |d| d.effect.as_str());
    let args = [JsString::from(ty).into(), wrap_node(target, ctx)?.into(), dt.into(), JsString::from(effect).into(), prevented.into(), field.into()];
    let left = close.call(&JsValue::undefined(), &args, ctx)?;
    match (left.as_object(), drag) {
        (Some(data), drag) => {
            let plain = data.get(js_string!("plain"), ctx)?.to_boolean();
            let text = data.get(js_string!("text"), ctx)?.to_string(ctx)?.to_std_string_escaped();
            *drag = Some(Drag { data: clone::write(&left, ctx)?, effect: "none".into(), text });
            Ok(!plain)
        }
        (None, Some(drag)) => {
            drag.effect = left.to_string(ctx)?.to_std_string_escaped();
            Ok(false)
        }
        _ => Ok(false),
    }
}

impl ScriptSession {
    /// E179-M1: an event of a drag, `dragstart` first, at `target` in the frame at `path`,
    /// `related` being the other element of a move from one to the other. Also returns
    /// whether a drop would be taken there now, or for `dragstart` whether the page leaves
    /// it to the shell to show what is dragged.
    ///
    /// E181: `text` is for a `dragstart` the selected text that is dragged ("": none is),
    /// and whether it can be moved; else whether `target` takes text.
    pub fn dispatch_drag_event_in_frame(
        &mut self,
        path: &[NodeId],
        target: NodeId,
        ty: &str,
        (client, page): ((f64, f64), (f64, f64)),
        related: Option<NodeId>,
        text: (&str, bool),
    ) -> (EventOutcome, bool) {
        let mut out = EventOutcome::default();
        if ty == "dragstart" {
            self.drag = None;
        } else if self.drag.is_none() {
            return (out, false);
        }
        let mut dt = None;
        let drag = self.drag.take();
        self.in_frame(path, &mut out, |ctx| dt = open(target, ty, drag.as_ref(), text, ctx).ok());
        self.drag = drag;
        let Some(dt) = dt else { return (out, false) };
        let down = f64::from(!matches!(ty, "drop" | "dragend"));
        let numbers = [
            ("clientX", client.0),
            ("clientY", client.1),
            ("pageX", page.0),
            ("pageY", page.1),
            ("screenX", client.0),
            ("screenY", client.1),
            ("x", client.0),
            ("y", client.1),
            ("buttons", down),
            ("which", 1.0),
        ];
        let numbers = numbers.map(|(k, v)| (k, v.floor()));
        self.related = related;
        let init = EventInit { numbers: &numbers, data: Some(&dt), uncancelable: matches!(ty, "dragleave" | "dragend"), ..Default::default() };
        out.and(self.dispatch_event_in_frame(path, target, ty, init));
        self.related = None;
        let (mut drag, mut shown, prevented) = (self.drag.take(), false, out.default_prevented);
        self.in_frame(path, &mut out, |ctx| {
            shown = close(target, ty, dt, (prevented, text.1), &mut drag, ctx).unwrap_or(false);
        });
        let takes = drag.as_ref().is_some_and(|d| d.effect != "none");
        self.drag = drag.filter(|_| ty != "dragend");
        (out, if ty == "dragstart" { shown } else { takes })
    }

    /// E181-M2: the text of the drag, and whether a drop moves it.
    pub fn dragged_text(&self) -> Option<(String, bool)> {
        self.drag.as_ref().map(|d| (d.text.clone(), d.effect == "move"))
    }

    /// The clipboard `navigator.clipboard.readText()` / `writeText()` use
    /// from now on (until then: a [`MemoryClipboard`] of the page's own).
    // shortcut: the page's own realm — the realms of its frames keep their
    // in-memory clipboards; share it when framed pages use the clipboard.
    pub fn set_clipboard(&mut self, clipboard: Rc<dyn Clipboard>) {
        let Some(ctx) = self.ctx.as_ref() else { return };
        if let Some(state) = ctx.realm().host_defined().get::<State>() {
            state.clipboard.replace(clipboard);
        }
    }

    /// Fire a trusted, bubbling, cancelable `copy` / `cut` / `paste` event
    /// (`ty`) at element `target`, like [`Self::dispatch_event`], with a
    /// `clipboardData` (`DataTransfer`) that holds `text` as `text/plain`
    /// for `paste`, and the other as `text/html`, and is empty otherwise. Also returns the
    /// data of both in it after the listeners ran (`None`: none) — what a `copy` /
    /// `cut` listener that called `preventDefault()` wants on the clipboard.
    pub fn dispatch_clipboard_event(
        &mut self,
        target: NodeId,
        ty: &str,
        data: (&str, &str),
    ) -> (EventOutcome, Option<(String, String)>) {
        let known = target.index() < self.shared.borrow().node_count();
        let Some(ctx) = self.ctx.as_mut().filter(|_| known) else {
            return (EventOutcome::default(), None);
        };
        let take = |ctx: &mut Context| match ctx.realm().host_defined().get::<DomState>() {
            Some(state) => state.event_errors.take(),
            None => Vec::new(),
        };
        take(ctx); // drop throws left over from an earlier dispatch
        let fired = fire(target, ty, data, ctx);
        let mut errors: Vec<ScriptError> = take(ctx)
            .into_iter()
            .chain(fired.as_ref().err().map(|e| format!("{e}")))
            .map(|message| ScriptError { message, src: None })
            .collect();
        let (default_prevented, left) = fired.unwrap_or_default();
        crate::run_microtasks(ctx, &mut errors);
        super::timer::reset_budget(ctx);
        crate::frames::reset_budget(ctx);
        crate::drain_timers(ctx, &mut errors);
        self.note_frames();
        let console = self.console.take();
        (EventOutcome { default_prevented, console, errors }, left)
    }
}
