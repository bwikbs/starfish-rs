//! E102-M4: the worker side — runs on the worker's own thread. Builds a
//! context with the window globals over an empty document (so `fetch`, XHR,
//! `TextEncoder`, `atob`, `Blob`, `URL`, timers, … are the page's own
//! installers), turns its global into a `DedicatedWorkerGlobalScope`
//! (`scope.js`), runs the script, then loops: microtasks, due timers,
//! nested sources, then the next message from the page.

use std::cell::{Cell, RefCell};
use std::path::Path;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender};
use std::sync::Arc;
use std::time::Duration;

use boa_engine::builtins::promise::PromiseState;
use boa_engine::object::ObjectInitializer;
use boa_engine::{
    Context, Finalize, JsData, JsError, JsObject, JsResult, JsString, JsValue, Module,
    NativeFunction, Script, Source, Trace,
};
use starfish_dom::Document;
use starfish_net::{ResourceLoader, RouterLoader, Url};

use super::{clone, FromWorker, ToWorker};
use crate::dom::interfaces::dom_err;
use crate::dom::{self, type_err, DomState, NativeFn};

const SHIM: &str = include_str!("scope.js");

/// Width the worker's (unused) layout queries assume.
const VIEWPORT_WIDTH: f32 = 800.0;
/// How long the loop waits for a message while a nested source is live.
const POLL_MS: u64 = 2;

/// What a worker thread starts from.
pub(super) struct Job {
    pub url: Url,
    pub name: String,
    pub module: bool,
    pub rx: Receiver<ToWorker>,
    pub tx: Sender<FromWorker>,
    /// `terminate()` on the page side.
    pub stop: Arc<AtomicBool>,
}

/// Worker-side host-defined state for the natives.
#[derive(Trace, Finalize, JsData)]
struct Scope {
    #[unsafe_ignore_trace]
    tx: Sender<FromWorker>,
    #[unsafe_ignore_trace]
    url: Url,
    /// `close()` was called: finish this task, then stop.
    #[unsafe_ignore_trace]
    closing: Cell<bool>,
    /// An error is being fired at the global (no nested error events).
    #[unsafe_ignore_trace]
    reporting: Cell<bool>,
    /// `scope.js`'s hooks (`message`, `messageerror`, `error`).
    hooks: boa_gc::GcRefCell<Option<JsObject>>,
}

/// The worker thread's body. Never panics on script errors; returns when the
/// worker closes, is terminated, or the page drops its side.
pub(super) fn run(job: Job) {
    let Job {
        url,
        name,
        module,
        rx,
        tx,
        stop,
    } = job;
    // The page's loader is borrowed and not `Send`: the worker has its own.
    // shortcut: a fresh `RouterLoader` (own cookie jar, 30 s timeout; WPT
    // `.test` hosts resolve to loopback), share the page's jar and timeout
    // once loaders can be handed to threads.
    let loader = RouterLoader::for_wpt(Duration::from_secs(30));
    let code = match loader.fetch(&url) {
        Ok(res) => decode(&res.bytes),
        Err(_) => {
            let _ = tx.send(FromWorker::LoadFailed);
            return;
        }
    };
    // Declared after `loader`, so dropped first (`DomState` points at it).
    let mut ctx = Context::default();
    let sink = crate::console::install(&mut ctx);
    let doc = Rc::new(RefCell::new(Document::new()));
    crate::globals::install(&mut ctx, &doc, &url, &loader, Rc::default(), VIEWPORT_WIDTH);
    if let Err(e) = install_scope(&mut ctx, &url, &name, &tx) {
        debug_assert!(false, "worker scope shim failed: {e}");
        return;
    }
    let ctx = &mut ctx;
    let _ = tx.send(FromWorker::Alive);
    match parse(ctx, &code, &url, module) {
        Ok(script) => {
            if let Err(e) = evaluate(ctx, script) {
                report(ctx, e);
            }
        }
        // A script that does not parse fires a plain `error` at the Worker.
        Err(_) => {
            let _ = tx.send(FromWorker::LoadFailed);
            dom::clear_loader(ctx);
            return;
        }
    }
    loop {
        let nested = settle(ctx);
        for m in sink.take() {
            let _ = tx.send(FromWorker::Console(m));
        }
        if closing(ctx) || stop.load(Ordering::Relaxed) {
            break;
        }
        let next = if nested {
            match rx.recv_timeout(Duration::from_millis(POLL_MS)) {
                Ok(m) => Some(m),
                Err(RecvTimeoutError::Timeout) => None,
                Err(RecvTimeoutError::Disconnected) => break,
            }
        } else {
            match rx.recv() {
                Ok(m) => Some(m),
                Err(_) => break,
            }
        };
        if let Some(ToWorker::Message(c)) = next {
            dom::timer::reset_budget(ctx);
            match clone::read(&c, ctx) {
                Ok(v) => hook(ctx, "message", &[v]),
                Err(_) => hook(ctx, "messageerror", &[]),
            };
        }
    }
    for m in sink.take() {
        let _ = tx.send(FromWorker::Console(m));
    }
    dom::clear_loader(ctx);
}

/// Script bytes as text: always UTF-8 (HTML §10.2.4), BOM dropped.
fn decode(bytes: &[u8]) -> String {
    let bytes = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(bytes);
    String::from_utf8_lossy(bytes).into_owned()
}

/// The worker's script, parsed.
enum Parsed {
    Classic(Script),
    Module(Module),
}

/// Parse the worker's script, classic or (`type: 'module'`) module.
fn parse(ctx: &mut Context, code: &str, url: &Url, module: bool) -> JsResult<Parsed> {
    let src = Source::from_bytes(code).with_path(Path::new(url.as_str()));
    Ok(match module {
        true => Parsed::Module(Module::parse(src, None, ctx)?),
        false => Parsed::Classic(Script::parse(src, None, ctx)?),
    })
}

fn evaluate(ctx: &mut Context, script: Parsed) -> JsResult<()> {
    let m = match script {
        Parsed::Classic(s) => return s.evaluate(ctx).map(|_| ()),
        Parsed::Module(m) => m,
    };
    // shortcut: a module worker runs one module; `import` of another fails
    // (no module loader), add one over the worker's loader when needed.
    let done = m.load_link_evaluate(ctx);
    ctx.run_jobs()?;
    match done.state() {
        PromiseState::Rejected(e) => Err(JsError::from_opaque(e)),
        _ => Ok(()),
    }
}

/// Add the worker globals (`scope.js`) and the host state its natives use.
fn install_scope(
    ctx: &mut Context,
    url: &Url,
    name: &str,
    tx: &Sender<FromWorker>,
) -> JsResult<()> {
    ctx.realm().host_defined_mut().insert(Scope {
        tx: tx.clone(),
        url: url.clone(),
        closing: Cell::new(false),
        reporting: Cell::new(false),
        hooks: boa_gc::GcRefCell::new(None),
    });
    let natives: [(&str, NativeFn, usize); 4] = [
        ("postMessage", post_message, 1),
        ("close", close, 0),
        ("importScripts", import_scripts, 0),
        ("report", report_value, 1),
    ];
    let mut init = ObjectInitializer::new(ctx);
    for (n, f, len) in natives {
        init.function(NativeFunction::from_fn_ptr(f), JsString::from(n), len);
    }
    init.property(
        JsString::from("href"),
        JsString::from(url.as_str()),
        boa_engine::property::Attribute::all(),
    );
    init.property(
        JsString::from("name"),
        JsString::from(name),
        boa_engine::property::Attribute::all(),
    );
    let native: JsValue = init.build().into();
    let shim = ctx.eval(Source::from_bytes(SHIM))?;
    let shim = shim
        .as_callable()
        .ok_or_else(|| type_err("worker scope shim is not a function"))?;
    let hooks = shim
        .call(&JsValue::undefined(), &[native], ctx)?
        .as_object()
        .ok_or_else(|| type_err("worker scope shim returned no hooks"))?;
    if let Some(scope) = ctx.realm().host_defined().get::<Scope>() {
        *scope.hooks.borrow_mut() = Some(hooks);
    }
    Ok(())
}

fn closing(ctx: &Context) -> bool {
    ctx.realm()
        .host_defined()
        .get::<Scope>()
        .is_some_and(|s| s.closing.get())
}

/// Run what is ready now: microtasks, the listener throws they left, due
/// (virtual-time) timers and nested sources' tasks, until nothing is left
/// or the worker is closing. Whether a nested source is still live.
fn settle(ctx: &mut Context) -> bool {
    loop {
        if let Err(e) = ctx.run_jobs() {
            report(ctx, e);
        }
        let thrown = match ctx.realm().host_defined().get::<DomState>() {
            Some(state) => state.event_errors.take(),
            None => Vec::new(),
        };
        for t in thrown {
            let url = scope_url(ctx);
            report_parts(
                ctx,
                format!("Uncaught {t}"),
                url,
                0,
                0,
                JsValue::undefined(),
            );
        }
        if closing(ctx) {
            return false;
        }
        // Bounded like the page's timers (`dom::timer` budgets).
        if let Some(step) = dom::timer::next_due_timer(ctx) {
            let args = step.timestamp.map(|ts| vec![ts.into()]).unwrap_or_default();
            if let Err(e) = step.callback.call(&JsValue::undefined(), &args, ctx) {
                report(ctx, e);
            }
            continue;
        }
        let (ready, live) = crate::tasks::poll_all(ctx);
        if ready.is_empty() {
            return live;
        }
        for task in ready {
            task(ctx);
        }
    }
}

/// Call `scope.js`'s hook `name` with `args`.
fn hook(ctx: &mut Context, name: &str, args: &[JsValue]) -> JsValue {
    let hooks = ctx
        .realm()
        .host_defined()
        .get::<Scope>()
        .and_then(|s| s.hooks.borrow().clone());
    let Some(hooks) = hooks else {
        return JsValue::undefined();
    };
    let f = hooks
        .get(JsString::from(name), ctx)
        .ok()
        .and_then(|f| f.as_callable());
    match f {
        Some(f) => f.call(&hooks.into(), args, ctx).unwrap_or_default(),
        None => JsValue::undefined(),
    }
}

fn scope_url(ctx: &Context) -> String {
    ctx.realm()
        .host_defined()
        .get::<Scope>()
        .map(|s| s.url.to_string())
        .unwrap_or_default()
}

/// Report an uncaught exception (HTML §8.1.4.6 "report the exception").
fn report(ctx: &mut Context, err: JsError) {
    let (message, filename, lineno, colno) = describe(&err, ctx);
    let value = err.to_opaque(ctx);
    report_parts(ctx, message, filename, lineno, colno, value);
}

/// Fire an `ErrorEvent` at the worker's global; unless it was canceled, send
/// the error to the page (`worker.onerror`).
fn report_parts(
    ctx: &mut Context,
    message: String,
    filename: String,
    lineno: u32,
    colno: u32,
    error: JsValue,
) {
    let reentrant = ctx
        .realm()
        .host_defined()
        .get::<Scope>()
        .is_some_and(|s| s.reporting.replace(true));
    let mut canceled = false;
    if !reentrant {
        let args = [
            JsString::from(message.as_str()).into(),
            JsString::from(filename.as_str()).into(),
            lineno.into(),
            colno.into(),
            error,
        ];
        canceled = hook(ctx, "error", &args).to_boolean();
        let host = ctx.realm().host_defined();
        if let Some(s) = host.get::<Scope>() {
            s.reporting.set(false);
        }
        // What error listeners threw is not reported again (no loop).
        if let Some(state) = host.get::<DomState>() {
            state.event_errors.take();
        }
    }
    if canceled {
        return;
    }
    let tx = ctx
        .realm()
        .host_defined()
        .get::<Scope>()
        .map(|s| s.tx.clone());
    if let Some(tx) = tx {
        let _ = tx.send(FromWorker::Error {
            message,
            filename,
            lineno,
            colno,
        });
    }
}

/// `(message, filename, lineno, colno)` of an uncaught exception: an
/// `Error`'s kind, message and the position Boa recorded where it was made.
fn describe(err: &JsError, ctx: &mut Context) -> (String, String, u32, u32) {
    let url = scope_url(ctx);
    let Ok(native) = err.try_native(ctx) else {
        let shown = err.to_opaque(ctx).display().to_string();
        return (format!("Uncaught {shown}"), url, 0, 0);
    };
    let head = match native.message() {
        "" => native.kind.to_string(),
        m => format!("{}: {m}", native.kind),
    };
    let full = native.to_string();
    let at = full.strip_prefix(head.as_str()).and_then(position);
    // Code run by `eval` (an imported script) has no URL of its own.
    let at = at.filter(|(file, _, _)| file.contains(':'));
    let (file, line, col) = at.unwrap_or((url, 0, 0));
    (format!("Uncaught {head}"), file, line, col)
}

/// Boa's ` (file:line:col)` position suffix, split.
fn position(s: &str) -> Option<(String, u32, u32)> {
    let inner = s.trim().strip_prefix('(')?.strip_suffix(')')?;
    let mut parts = inner.rsplitn(3, ':');
    let col = parts.next()?.parse().ok()?;
    let line = parts.next()?.parse().ok()?;
    Some((parts.next()?.to_string(), line, col))
}

// --- natives ---

/// `postMessage(message)`: clone here, send to the page.
fn post_message(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let message = clone::write(&args.first().cloned().unwrap_or_default(), ctx)?;
    if let Some(s) = ctx.realm().host_defined().get::<Scope>() {
        let _ = s.tx.send(FromWorker::Message(message));
    }
    Ok(JsValue::undefined())
}

/// `close()`: the loop stops after the current task.
fn close(_t: &JsValue, _a: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    if let Some(s) = ctx.realm().host_defined().get::<Scope>() {
        s.closing.set(true);
    }
    Ok(JsValue::undefined())
}

/// `report(e)`: an exception `scope.js` caught from an event handler.
fn report_value(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let e = args.first().cloned().unwrap_or_default();
    report(ctx, JsError::from_opaque(e));
    Ok(JsValue::undefined())
}

/// `importScripts(...urls)`: resolve every URL first (`SyntaxError`), then
/// fetch and run each in order, synchronously; a failed fetch throws a
/// `NetworkError`, a script's own exception propagates.
fn import_scripts(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let Some((loader, base)) = dom::loader_and_base(ctx) else {
        return Err(type_err("no loader"));
    };
    let mut urls = Vec::with_capacity(args.len());
    for a in args {
        let s = a.to_string(ctx)?.to_std_string_escaped();
        match base.join(&s) {
            Ok(u) => urls.push(u),
            Err(_) => {
                let msg = format!("Failed to execute 'importScripts': The URL '{s}' is invalid.");
                return Err(dom_err(ctx, "SyntaxError", &msg));
            }
        }
    }
    for url in urls {
        let code = match fetch_script(loader, &url) {
            Some(code) => code,
            None => {
                let msg = format!(
                    "Failed to execute 'importScripts': The script at '{url}' failed to load."
                );
                return Err(dom_err(ctx, "NetworkError", &msg));
            }
        };
        // An indirect `eval`: `Context::eval` from inside a call would run
        // the script in the caller's environments (Boa 0.21), not the
        // global one.
        // shortcut: errors in an imported script carry no file name (Boa's
        // eval has no source path), pass one if Boa's eval takes it.
        let eval = ctx.intrinsics().objects().eval();
        eval.call(&JsValue::undefined(), &[JsString::from(code).into()], ctx)?;
    }
    Ok(JsValue::undefined())
}

fn fetch_script(loader: &dyn ResourceLoader, url: &Url) -> Option<String> {
    loader.fetch(url).ok().map(|res| decode(&res.bytes))
}
