//! E99-M4: web messaging (HTML §9.3 – §9.6). `message.js` builds
//! `window.postMessage`, `MessageChannel` / `MessagePort`, `BroadcastChannel`
//! and the rest of `MessageEvent`; the natives here are the structured clone
//! (`worker/clone.rs`, rebuilt in the realm of the receiving shim) and the
//! sender of a `postMessage`.
//!
//! # Who sends, who receives (one `Context`, a realm per frame)
//!
//! `otherWindow.postMessage(…)` finds the *other* realm's function, and Boa
//! runs a function in the realm it was made in — a native one too
//! (`native_function_call` swaps `Context::realm()` to the function's realm).
//! So the receiver needs no lookup: it is the realm the shim runs in. The
//! caller's realm (the incumbent), on the other hand, is not readable: the
//! call frames carry it, but `CallFrame::realm` is private and
//! `Context::stack_trace()` only gives code blocks. The host has to say whose
//! script runs: [`enter_window`] is called by whoever enters a frame's realm
//! to run its scripts, timers and listeners (E99-M3), and a page with one
//! window never calls it — the sender is then the receiving window itself.
//!
//! E145-M10: a job, a timer and a listener keep the window that made them
//! ([`job_callback`], `frames::registrant`) and run as that, whichever window
//! the event loop is in by then. And an entered window counts only for realms
//! of its own origin (`frames::entered`): a message never has another's.
// shortcut: a function of another frame of this origin, called as such, still
// sends as the running window, and so does an `on<type>` handler; track the
// incumbent if a page depends on it.

use std::cell::RefCell;

use boa_engine::job::JobCallback;
use boa_engine::object::builtins::JsFunction;
use boa_engine::object::ObjectInitializer;
use boa_engine::{
    js_string, Context, Finalize, JsData, JsObject, JsResult, JsValue, NativeFunction, Source,
    Trace,
};

use super::{port, type_err};
use crate::worker::clone;

const SHIM: &str = include_str!("message.js");

thread_local! {
    /// The window whose script is running, when the page has more than one.
    static ENTRY: RefCell<Option<JsObject>> = const { RefCell::new(None) };
}

/// Say whose script runs from now on (the window object of the realm being
/// entered, `None` on the way out); returns the previous one to restore,
/// like `Context::enter_realm`.
// E99-M4: the seam for E99-M3's realm entry (`frames::enter`).
pub(crate) fn enter_window(window: Option<JsObject>) -> Option<JsObject> {
    ENTRY.with(|e| e.replace(window))
}

thread_local! {
    /// E145-M10: whose the callback of a job was that threw last.
    static THREW: RefCell<Option<JsObject>> = const { RefCell::new(None) };
}

/// Whose job it was that `Context::run_jobs` gave the error of.
pub(crate) fn threw() -> Option<JsObject> {
    THREW.take()
}

/// E145-M10: what a job keeps of the window that made it.
#[derive(Trace, Finalize, JsData)]
struct Maker(JsObject);

/// A callback that a job will run (HTML HostMakeJobCallback): of the window whose
/// script runs now.
pub(crate) fn job_callback(callback: JsFunction, ctx: &Context) -> JobCallback {
    match crate::frames::registrant(ctx) {
        Some(window) => JobCallback::new(callback, Maker(window)),
        None => JobCallback::new(callback, ()),
    }
}

/// The job runs, whenever that is, as the window that made it (HostCallJobCallback).
pub(crate) fn call_job(
    job: &JobCallback,
    this: &JsValue,
    args: &[JsValue],
    ctx: &mut Context,
) -> JsResult<JsValue> {
    let maker = job.host_defined().downcast_ref::<Maker>().map(|m| m.0.clone());
    // Made when the page had no frames yet: its own.
    let maker = maker.or_else(|| crate::frames::any().then(|| ctx.global_object()));
    let call = |ctx: &mut Context| job.callback().call(this, args, ctx);
    let result = crate::frames::run_as(maker.as_ref(), ctx, call);
    if result.is_err() {
        THREW.set(maker);
    }
    result
}

/// The window [`enter_window`] told last.
pub(crate) fn entry_window() -> Option<JsObject> {
    ENTRY.with(|e| e.borrow().clone())
}

/// Evaluate `message.js` with its natives. Runs after the interface objects,
/// the timers and `structuredClone` exist.
pub(crate) fn install(ctx: &mut Context) {
    if let Err(e) = try_install(ctx) {
        debug_assert!(false, "message shim failed: {e}");
    }
}

fn try_install(ctx: &mut Context) -> JsResult<()> {
    let shim = ctx.eval(Source::from_bytes(SHIM))?;
    let shim = shim
        .as_callable()
        .ok_or_else(|| type_err("message shim is not a function"))?;
    let private = super::private(ctx)?;
    let native = ObjectInitializer::new(ctx)
        .function(
            NativeFunction::from_fn_ptr(clone_value),
            js_string!("clone"),
            1,
        )
        .function(NativeFunction::from_fn_ptr(write), js_string!("write"), 2)
        .function(NativeFunction::from_fn_ptr(read), js_string!("read"), 2)
        .function(NativeFunction::from_fn_ptr(sender), js_string!("sender"), 0)
        .function(NativeFunction::from_fn_ptr(crate::frames::origin_of_window),
            js_string!("originOf"), 1)
        .function(NativeFunction::from_fn_ptr(task), js_string!("task"), 1)
        .function(NativeFunction::from_fn_ptr(detach), js_string!("detach"), 1)
        .function(NativeFunction::from_fn_ptr(detached), js_string!("detached"), 1)
        .function(NativeFunction::from_fn_ptr(super::fetch::streams), js_string!("streams"), 0)
        // E161: ports and channels of other threads.
        .function(NativeFunction::from_fn_ptr(port::pipe), js_string!("pipe"), 0)
        .function(NativeFunction::from_fn_ptr(port::seal), js_string!("seal"), 3)
        .function(NativeFunction::from_fn_ptr(port::unseal), js_string!("unseal"), 1)
        .function(NativeFunction::from_fn_ptr(port::put), js_string!("put"), 2)
        .function(NativeFunction::from_fn_ptr(port::entangled), js_string!("entangled"), 2)
        .function(NativeFunction::from_fn_ptr(port::listen), js_string!("listen"), 2)
        .function(NativeFunction::from_fn_ptr(port::unlisten), js_string!("unlisten"), 3)
        .function(NativeFunction::from_fn_ptr(port::join), js_string!("join"), 2)
        .function(NativeFunction::from_fn_ptr(port::broadcast), js_string!("broadcast"), 3)
        .function(NativeFunction::from_fn_ptr(port::active), js_string!("active"), 0)
        .function(NativeFunction::from_fn_ptr(port::origin_key), js_string!("originKey"), 0)
        .property(js_string!("private"), private, Default::default())
        .build();
    let arrive = shim.call(&JsValue::undefined(), &[native.into()], ctx)?;
    port::install(ctx, arrive.as_object().ok_or_else(|| type_err("no function"))?);
    Ok(())
}

/// `clone(value)`: StructuredSerialize + StructuredDeserialize into the realm
/// of this function (the receiver's). Throws `DataCloneError`.
pub(crate) fn clone_value(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let cloned = clone::write(&args.first().cloned().unwrap_or_default(), ctx)?;
    clone::read(&cloned, ctx)
}

/// A serialized message between [`write`] and [`read`].
#[derive(Trace, Finalize, JsData)]
pub(crate) struct Packed(#[unsafe_ignore_trace] pub(crate) clone::Cloned);

pub(crate) fn objects(list: Option<&JsValue>, ctx: &mut Context) -> JsResult<Vec<JsObject>> {
    let Some(list) = list.and_then(JsValue::as_object) else { return Ok(Vec::new()) };
    let len = list.get(js_string!("length"), ctx)?.to_length(ctx)?;
    let mut out = Vec::new();
    for i in 0..len {
        out.extend(list.get(i, ctx)?.as_object());
    }
    Ok(out)
}

/// E144-M10: `write(message, transferred)`: StructuredSerialize in the realm of
/// this function (the sender's), whose errors it throws. The result is for
/// [`read`] alone.
fn write(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let transferred = objects(args.get(1), ctx)?;
    let message = args.first().cloned().unwrap_or_default();
    let packed = Packed(clone::write_with(&message, transferred, ctx)?);
    Ok(JsObject::from_proto_and_data(None, packed).into())
}

/// E144-M10: `read(packed, objects)`: StructuredDeserialize in the realm of this
/// function (the receiver's), with its new objects for the transferred ones.
fn read(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let transferred = objects(args.get(1), ctx)?;
    let packed = args.first().and_then(JsValue::as_object);
    let packed = packed.ok_or_else(|| type_err("no message"))?;
    let packed = packed.downcast_ref::<Packed>().ok_or_else(|| type_err("no message"))?;
    clone::read_with(&packed.0, transferred, ctx)
}

fn array_buffer(args: &[JsValue]) -> Option<boa_engine::object::builtins::JsArrayBuffer> {
    let o = args.first().and_then(JsValue::as_object)?;
    boa_engine::object::builtins::JsArrayBuffer::from_object(o.clone()).ok()
}

/// E110-M4: `detach(object)`: detach a transferred `ArrayBuffer`; E149-M6: or close an
/// `ImageBitmap`.
fn detach(_t: &JsValue, args: &[JsValue], _ctx: &mut Context) -> JsResult<JsValue> {
    #[cfg(feature = "canvas")]
    args.first().map(super::canvas::close);
    if let Some(buf) = array_buffer(args).filter(|b| b.data().is_some()) {
        buf.detach(&JsValue::undefined())?;
    }
    Ok(JsValue::undefined())
}

/// E110-M4: `detached(object)`: whether a buffer, or (E149-M6) an `ImageBitmap`, is
/// detached; `undefined` for anything else.
fn detached(_t: &JsValue, args: &[JsValue], _ctx: &mut Context) -> JsResult<JsValue> {
    #[cfg(feature = "canvas")]
    if let Some(closed) = args.first().and_then(super::canvas::closed) {
        return Ok(closed.into());
    }
    Ok(array_buffer(args).map_or(JsValue::undefined(), |b| b.data().is_none().into()))
}

/// `task(f)`: `f` runs next, in this window and as it.
fn task(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    if let Some(f) = args.first().and_then(JsValue::as_object) {
        super::timer::task(ctx, f);
    }
    Ok(JsValue::undefined())
}

/// `sender()`: the window whose script is running — the entered frame's,
/// else the page's top one (E99-M6: the receiving realm may be a frame's).
fn sender(_t: &JsValue, _a: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    Ok(crate::frames::window_of(&crate::frames::entered(ctx)))
}

#[cfg(test)]
mod e99_tests {
    use std::rc::Rc;

    use boa_engine::object::ObjectInitializer;
    use boa_engine::Context;
    use starfish_net::{RouterLoader, Url};

    /// Console lines of `js` run as the page `http://page.test/index.html`.
    fn run(js: &str) -> Vec<String> {
        let mut doc = starfish_html::parse(&format!("<body><script>{js}</script>"));
        let base = Url::parse("http://page.test/index.html").unwrap();
        let loader = RouterLoader::new();
        let out = crate::run_scripts(&mut doc, &base, &loader, Rc::new(Vec::new()), 800.0);
        assert!(out.errors.is_empty(), "script errors: {:?}", out.errors);
        out.console.iter().map(|m| m.text.clone()).collect()
    }

    #[test]
    fn window_round_trip_is_async_and_clones() {
        let js = "const o = { a: { b: 1 } };\
            onmessage = (e) => console.log([e.data.a.b, e.data === o, e.origin, e.source === window,\
              JSON.stringify(e.lastEventId), e.ports.length, e.ports === e.ports, Object.isFrozen(e.ports),\
              e.isTrusted, e instanceof MessageEvent, e.type, e.bubbles, e.cancelable, e.target === window].join(' '));\
            postMessage(o, '*'); o.a.b = 2; console.log('after');";
        assert_eq!(
            run(js),
            [
                "after",
                "1 false http://page.test true \"\" 0 true true true true message false false true"
            ]
        );
    }

    #[test]
    fn target_origin_is_checked() {
        let js = "addEventListener('message', (e) => console.log(e.data));\
            postMessage('wrong', 'http://other.test');\
            postMessage('wrong port', 'http://page.test:81/');\
            postMessage('own', 'http://page.test/some/path');\
            postMessage('slash', '/');\
            postMessage('options', { targetOrigin: 'http://page.test' });\
            postMessage('one argument');\
            postMessage(undefined, '*', undefined);";
        assert_eq!(
            run(js),
            ["own", "slash", "options", "one argument", "undefined"]
        );
    }

    #[test]
    fn bad_arguments_throw() {
        let js = "onmessage = () => console.log('delivered');\
            const t = (f) => { try { f(); console.log('no throw'); } catch (e) { console.log(e.name + ' ' + (e instanceof DOMException)); } };\
            t(() => postMessage('x', 'example.org'));\
            t(() => postMessage('x', { targetOrigin: 'http://a b' }));\
            t(() => postMessage(() => 1, '*'));\
            t(() => postMessage({ s: Symbol() }, '*'));\
            t(() => postMessage(document.body, '*'));\
            t(() => postMessage('x', '*', null));\
            t(() => postMessage('x', '*', [{}]));\
            t(() => postMessage());\
            t(() => new MessageChannel().port1.postMessage(() => 1));\
            t(() => new MessagePort());";
        assert_eq!(
            run(js),
            [
                "SyntaxError true",
                "SyntaxError true",
                "DataCloneError true",
                "DataCloneError true",
                "DataCloneError true",
                "TypeError false",
                "DataCloneError true",
                "TypeError false",
                "DataCloneError true",
                "TypeError false",
            ]
        );
    }

    #[test]
    fn channel_queues_until_started() {
        let js = "const c = new MessageChannel();\
            c.port2.addEventListener('message', (e) => console.log(['2', e.data, e.target === c.port2,\
              JSON.stringify(e.origin), e.source, e.ports.length, e.isTrusted].join(' ')));\
            c.port1.postMessage('a'); c.port1.postMessage('b');\
            setTimeout(() => {\
              console.log('start'); c.port2.start();\
              c.port1.onmessage = (e) => console.log('1 ' + e.data.x);\
              c.port2.postMessage({ x: 5 }); console.log('posted');\
            }, 10);";
        assert_eq!(
            run(js),
            [
                "start",
                "posted",
                "2 a true \"\"  0 true",
                "2 b true \"\"  0 true",
                "1 5"
            ]
        );
    }

    #[test]
    fn ports_transfer_through_the_window_and_a_port() {
        let js = "const c = new MessageChannel(); const d = new MessageChannel();\
            const name = (f) => { try { f(); return 'ok'; } catch (e) { return e.name; } };\
            c.port1.onmessage = (e) => console.log('port1 ' + e.data);\
            onmessage = (e) => {\
              const p = e.ports[0];\
              console.log([p instanceof MessagePort, p !== c.port2, e.data.p === p, e.ports.length].join(' '));\
              p.postMessage('from the window');\
              console.log('again ' + name(() => postMessage(1, '*', [c.port2])));\
            };\
            postMessage({ p: c.port2 }, '*', [c.port2]);\
            console.log('itself ' + name(() => c.port1.postMessage(1, [c.port1])));\
            console.log('twice ' + name(() => postMessage(1, '*', [d.port1, d.port1])));\
            console.log('not transferred ' + name(() => postMessage({ p: c.port1 }, '*')));\
            const [x, y] = structuredClone([1, d.port1], { transfer: [d.port1] });\
            console.log('structuredClone ' + x + ' ' + (y instanceof MessagePort) + ' '\
              + name(() => structuredClone(d.port1, { transfer: [d.port1] })));";
        assert_eq!(
            run(js),
            [
                "itself DataCloneError",
                "twice DataCloneError",
                "not transferred DataCloneError",
                "structuredClone 1 true DataCloneError",
                "true true true 1",
                "again DataCloneError",
                "port1 from the window",
            ]
        );
        // A port carried by a port, with the `{ transfer }` form.
        let js = "const c = new MessageChannel(); const d = new MessageChannel();\
            c.port1.onmessage = (e) => console.log('port1 ' + e.data);\
            d.port1.onmessage = (e) => { e.ports[0].postMessage('from a port'); };\
            d.port2.postMessage(null, { transfer: [c.port2] });";
        assert_eq!(run(js), ["port1 from a port"]);
    }

    #[test]
    fn close_stops_delivery() {
        let js = "const c = new MessageChannel();\
            c.port1.onmessage = () => console.log('to a closed port');\
            c.port1.close(); c.port2.postMessage(1);\
            const d = new MessageChannel();\
            d.port1.onmessage = (e) => console.log('in flight ' + e.data);\
            d.port2.postMessage(2); d.port2.close(); d.port2.postMessage(3);\
            try { postMessage(1, '*', [c.port1]); } catch (e) { console.log(e.name); }\
            setTimeout(() => console.log('end'), 50);";
        assert_eq!(run(js), ["DataCloneError", "in flight 2", "end"]);
    }

    #[test]
    fn message_event_constructor() {
        let js = "const c = new MessageChannel();\
            const ports = [c.port1];\
            const e = new MessageEvent('x', { data: 1, origin: 'o', lastEventId: 'id', source: window, ports, bubbles: true });\
            console.log([e.type, e.data, e.origin, e.lastEventId, e.source === window, e.ports !== ports,\
              e.ports[0] === c.port1, e.ports === e.ports, Object.isFrozen(e.ports), e.bubbles, e.isTrusted].join(' '));\
            const d = new MessageEvent('y');\
            console.log([d.data, JSON.stringify(d.origin), d.source, d.ports.length].join(' '));\
            d.initMessageEvent('z', false, true, 'data', 'origin', '7', null, [c.port2]);\
            console.log([d.type, d.cancelable, d.data, d.origin, d.lastEventId, d.ports[0] === c.port2].join(' '));\
            try { d.initMessageEvent(); } catch (err) { console.log(err.name); }\
            console.log(['onmessage' in window, window.onmessage, 'onmessageerror' in window].join(' '));";
        assert_eq!(
            run(js),
            [
                "x 1 o id true true true true true true false",
                " \"\"  0",
                "z true data origin 7 true",
                "TypeError",
                "true  true"
            ]
        );
    }

    #[test]
    fn broadcast_channel_reaches_the_others() {
        let js = "const a = new BroadcastChannel('n'); const b = new BroadcastChannel('n');\
            const other = new BroadcastChannel('m'); const closed = new BroadcastChannel('n');\
            a.onmessage = () => console.log('to the sender');\
            other.onmessage = () => console.log('to another name');\
            closed.onmessage = () => console.log('to a closed one');\
            b.onmessage = (e) => console.log([e.data.x, e.origin, b.name, e.target === b].join(' '));\
            a.postMessage({ x: 1 }); closed.close();\
            try { closed.postMessage(1); } catch (e) { console.log(e.name); }";
        assert_eq!(run(js), ["InvalidStateError", "1 http://page.test n true"]);
    }

    /// A window that is entered sends for documents of its own origin only.
    #[test]
    fn an_entered_window_without_the_origin_is_no_sender() {
        let frame = ObjectInitializer::new(&mut Context::default()).build();
        assert!(super::enter_window(Some(frame)).is_none());
        let js = "onmessage = (e) => console.log(e.data, e.origin, e.source === window);\
            postMessage('slash', '/'); postMessage('star', '*');";
        let lines = run(js);
        assert!(super::enter_window(None).is_some());
        assert_eq!(lines, ["slash http://page.test true", "star http://page.test true"]);
    }
}
