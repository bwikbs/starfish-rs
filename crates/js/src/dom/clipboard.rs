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
    Source, Trace,
};
use starfish_dom::{NodeId, TextSelection};

use super::{type_err, wrap_node, DomState, NodeHandle};
use crate::{EventOutcome, ScriptError, ScriptSession};

/// The clipboard as scripts and a window shell use it: plain text in, plain
/// text out. `&self`: the shell and the page's script context share one.
pub trait Clipboard {
    /// The clipboard's text ("" when it has none).
    fn get(&self) -> String;
    fn set(&self, text: &str);
}

/// A clipboard that lives in this process only: what a page gets until the
/// embedder hands it another ([`ScriptSession::set_clipboard`]), and what
/// tests use.
#[derive(Default)]
pub struct MemoryClipboard(RefCell<String>);

impl Clipboard for MemoryClipboard {
    fn get(&self) -> String {
        self.0.borrow().clone()
    }

    fn set(&self, text: &str) {
        *self.0.borrow_mut() = text.to_string();
    }
}

/// Realm state: the clipboard `navigator.clipboard` talks to and the shim's
/// `fire(target, type, text)`.
#[derive(Trace, Finalize, JsData)]
struct State {
    #[unsafe_ignore_trace]
    clipboard: RefCell<Rc<dyn Clipboard>>,
    fire: JsObject,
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
    let shim = ctx.eval(Source::from_bytes(SHIM))?;
    let shim = shim.as_callable().ok_or_else(|| type_err("clipboard shim is not a function"))?;
    let native = ObjectInitializer::new(ctx)
        .function(NativeFunction::from_fn_ptr(sel), js_string!("sel"), 1)
        .function(NativeFunction::from_fn_ptr(set_sel), js_string!("setSel"), 4)
        .function(NativeFunction::from_fn_ptr(read), js_string!("read"), 0)
        .function(NativeFunction::from_fn_ptr(write), js_string!("write"), 1)
        .build();
    let fire = shim.call(&JsValue::undefined(), &[native.into()], ctx)?;
    let fire = fire.as_object().ok_or_else(|| type_err("clipboard shim returned no function"))?;
    let clipboard: Rc<dyn Clipboard> = Rc::new(MemoryClipboard::default());
    let state = State { clipboard: RefCell::new(clipboard), fire: fire.clone() };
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

/// Call the shim's `fire(target, type, text)`: (default prevented, the
/// `text/plain` data the listeners left).
fn fire(target: NodeId, ty: &str, text: &str, ctx: &mut Context) -> JsResult<(bool, Option<String>)> {
    let fire = ctx.realm().host_defined().get::<State>().map(|s| s.fire.clone());
    let Some(fire) = fire else {
        return Ok((false, None));
    };
    let node = wrap_node(target, ctx)?;
    let args = [node.into(), JsString::from(ty).into(), JsString::from(text).into()];
    let out = fire.call(&JsValue::undefined(), &args, ctx)?;
    let out = out.as_object().ok_or_else(|| type_err("no result"))?;
    let prevented = out.get(0, ctx)?.to_boolean();
    let left = out.get(1, ctx)?;
    let left = left.as_string().map(|s| s.to_std_string_escaped());
    Ok((prevented, left))
}

impl ScriptSession {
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
    /// for `paste` and is empty otherwise. Also returns the `text/plain`
    /// data in it after the listeners ran (`None`: none) — what a `copy` /
    /// `cut` listener that called `preventDefault()` wants on the clipboard.
    pub fn dispatch_clipboard_event(
        &mut self,
        target: NodeId,
        ty: &str,
        text: &str,
    ) -> (EventOutcome, Option<String>) {
        let known = target.index() < self.shared.borrow().node_count();
        let Some(ctx) = self.ctx.as_mut().filter(|_| known) else {
            return (EventOutcome::default(), None);
        };
        let take = |ctx: &mut Context| match ctx.realm().host_defined().get::<DomState>() {
            Some(state) => state.event_errors.take(),
            None => Vec::new(),
        };
        take(ctx); // drop throws left over from an earlier dispatch
        let fired = fire(target, ty, text, ctx);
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
