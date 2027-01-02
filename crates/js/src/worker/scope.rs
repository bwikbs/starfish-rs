//! E102-M4: the worker side — runs on the worker's own thread. Builds a
//! context with the window globals over an empty document (so `fetch`, XHR,
//! `TextEncoder`, `atob`, `Blob`, `URL`, timers, … are the page's own
//! installers), turns its global into a `DedicatedWorkerGlobalScope`
//! (`scope.js`), runs the script, then loops: microtasks, due timers,
//! nested sources, then the next message from the page. Its clock is the real one, in a
//! page that is rendered in virtual time, too (E161-M4): the page waits for it.

use std::cell::{Cell, RefCell};
use std::path::Path;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender};
use std::sync::Arc;
use std::time::Duration;

use boa_engine::object::builtins::JsPromise;
use boa_engine::object::ObjectInitializer;
use boa_engine::{
    Context, Finalize, JsData, JsError, JsObject, JsResult, JsString, JsValue,
    NativeFunction, Script, Source, Trace,
};
use starfish_dom::Document;
use starfish_net::csp::Csp;
use starfish_net::fetch::{Credentials, Load};
use starfish_net::{Resource, ResourceLoader, RouterLoader, Url};

use super::{FromWorker, ToWorker};
use crate::dom::interfaces::dom_err;
use crate::dom::{self, port, type_err, DomState, NativeFn};

const SHIM: &str = include_str!("scope.js");

/// Width the worker's (unused) layout queries assume.
const VIEWPORT_WIDTH: f32 = 800.0;
/// How long the loop waits for a message while a nested source is live.
const POLL_MS: u64 = 2;

/// What a worker thread starts from.
pub(super) struct Job {
    pub url: Url,
    /// E145-M2: the policies of the page (a `data:` / `blob:` worker has them too).
    pub csp: Option<(String, Vec<String>)>,
    /// E145-M7: the page's origin, which a `blob:` worker has, and whether it, or one
    /// around it, came over https.
    pub origin: String,
    pub secure: bool,
    pub name: String,
    /// E147-M5: a module, asked for with these.
    pub module: Option<Credentials>,
    pub rx: Receiver<ToWorker>,
    /// E161-M1: what wakes it, and the page it works for.
    pub bell: port::Bell,
    pub page: u64,
    pub tx: Sender<FromWorker>,
    /// `terminate()` on the page side.
    pub stop: Arc<AtomicBool>,
    /// E235-M1: what the page's thread draws canvases with.
    #[cfg(feature = "canvas")]
    pub tools: dom::canvas::Tools,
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
    /// `scope.js`'s hooks (`message`, `error`, `rejection`).
    hooks: boa_gc::GcRefCell<Option<JsObject>>,
}

/// E187-M2: what a worker has to do, as its page counts it (`port::Busy`).
pub(super) struct Running {
    busy: port::Busy,
    owed: usize,
}

impl Running {
    /// It starts.
    pub fn new(busy: port::Busy) -> Running {
        busy.add(1);
        Running { busy, owed: 1 }
    }

    /// It does nothing more until a message comes.
    fn rest(&mut self) {
        self.busy.done(std::mem::take(&mut self.owed));
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        self.rest();
    }
}

/// The worker thread's body. Never panics on script errors; returns when the
/// worker closes, is terminated, or the page drops its side.
pub(super) fn run(job: Job, mut running: Running) {
    let Job {
        url,
        csp,
        origin,
        secure,
        name,
        module,
        rx,
        bell,
        page,
        tx,
        stop,
        #[cfg(feature = "canvas")]
        tools,
    } = job;
    port::enter_worker(page, bell);
    #[cfg(feature = "canvas")]
    dom::canvas::use_tools(tools);
    // The page's loader is borrowed and not `Send`: the worker has its own.
    // shortcut: a fresh `RouterLoader` (own cookie jar, 30 s timeout; WPT
    // `.test` hosts resolve to loopback), share the page's jar and timeout
    // once loaders can be handed to threads.
    let loader = RouterLoader::for_wpt(Duration::from_secs(30));
    // E145-M2: a redirect may not leave the origin.
    let res = loader.fetch_if(&url, &|to| to.origin() == url.origin());
    let Some(res) = res.ok().filter(|r| !r.blocked_by_nosniff(true)) else {
        let _ = tx.send(FromWorker::LoadFailed);
        return;
    };
    let outside = Csp::of(csp.as_ref()); // E147-M7
    let own = || {
        let policies = res.header_values("content-security-policy");
        (url.to_string(), policies.map(str::to_string).collect())
    };
    let local = matches!(url.scheme(), "data" | "blob");
    let (self_url, policies) = if local { csp.unwrap_or_else(own) } else { own() };
    // Declared after `loader`, so dropped first (`DomState` points at it).
    let mut ctx = Context::builder()
        .host_hooks(Rc::new(dom::csp::Hooks))
        .module_loader(Rc::new(dom::module::Loader)) // E147-M2
        .build()
        .unwrap_or_default();
    let sink = crate::console::install(&mut ctx);
    let mut doc = Document::new();
    doc.set_csp(self_url, policies);
    doc.set_in_secure(secure);
    doc.set_referrer_policy(starfish_net::fetch::header_policy(&res.headers).unwrap_or_default()); // E198-M2
    if url.scheme() == "blob" {
        crate::frames::KNOWN_ORIGIN.set(Some(origin));
    }
    let doc = Rc::new(RefCell::new(doc));
    crate::globals::install(&mut ctx, &doc, &url, &loader, None, VIEWPORT_WIDTH.into());
    ctx.set_host_sources(true); // E168-M1
    let installed = install_scope(&mut ctx, &url, &name, &tx);
    ctx.set_host_sources(false);
    if let Err(e) = installed {
        debug_assert!(false, "worker scope shim failed: {e}");
        return;
    }
    let ctx = &mut ctx;
    dom::timer::start_clock(ctx);
    let _ = tx.send(FromWorker::Alive);
    let done = match module {
        Some(credentials) => match run_module(ctx, (&url, credentials), &res, outside) {
            Ok(done) => {
                watch(ctx, &done);
                Some(Ok(()))
            }
            Err(text) => {
                let level = crate::ConsoleLevel::Error;
                let _ = tx.send(FromWorker::Console(crate::ConsoleMessage { level, text }));
                None
            }
        },
        None => {
            let code = decode(&res.bytes);
            let src = Source::from_bytes(&code).with_path(Path::new(url.as_str()));
            let script = Script::parse(src, None, ctx).ok();
            script.map(|s| s.evaluate(ctx).map(|_| ()))
        }
    };
    match done {
        Some(Ok(())) => {}
        Some(Err(e)) => report(ctx, &e),
        // A script that does not parse fires a plain `error` at the Worker.
        None => {
            let _ = tx.send(FromWorker::LoadFailed);
            dom::clear_loader(ctx);
            return;
        }
    }
    loop {
        let wait = settle(ctx);
        for m in sink.take() {
            let _ = tx.send(FromWorker::Console(m));
        }
        if closing(ctx) || stop.load(Ordering::Relaxed) {
            break;
        }
        let next = if let Some(wait) = wait {
            match rx.recv_timeout(wait) {
                Ok(m) => Some(m),
                Err(RecvTimeoutError::Timeout) => None,
                Err(RecvTimeoutError::Disconnected) => break,
            }
        } else {
            running.rest();
            match rx.recv() {
                Ok(m) => Some(m),
                Err(_) => break,
            }
        };
        running.owed += next.is_some() as usize;
        dom::timer::reset_budget(ctx);
        match next {
            Some(ToWorker::Message(sent)) => {
                hook(ctx, "message", &[port::arrived(sent)]);
            }
            Some(ToWorker::Wake) | None => {}
            Some(ToWorker::End) => break,
        }
    }
    for m in sink.take() {
        let _ = tx.send(FromWorker::Console(m));
    }
    dom::clear_loader(ctx);
}

/// E147-M7: run the module script `url` of the worker, which came as `res`.
fn run_module(
    ctx: &mut Context,
    of: (&Url, Credentials),
    res: &Resource,
    outside: Csp,
) -> Result<JsPromise, String> {
    let answer = dom::module::Answer {
        bytes: res.bytes.clone(),
        content_type: res.content_type.clone(),
        url: res.final_url.clone().unwrap_or_else(|| of.0.clone()),
        policy: starfish_net::fetch::header_policy(&res.headers),
    };
    dom::module::run_worker(ctx, of, answer, outside)
}

/// Script bytes as text: always UTF-8 (HTML §10.2.4), BOM dropped.
fn decode(bytes: &[u8]) -> String {
    let bytes = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(bytes);
    String::from_utf8_lossy(bytes).into_owned()
}

/// E147-M5: report what the module whose end is `done` throws, now or later.
fn watch(ctx: &mut Context, done: &JsPromise) {
    let report = NativeFunction::from_fn_ptr(report_value).to_js_function(ctx.realm());
    let _ = done.then(None, Some(report), ctx);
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
    if let Some(state) = ctx.realm().host_defined().get::<DomState>() {
        state.window.set(false); // E108-M2
    }
    let private = dom::private(ctx)?;
    let mut init = ObjectInitializer::new(ctx);
    init.property(JsString::from("private"), private, Default::default());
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
    let shim = ctx.eval_shared(SHIM)?;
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

pub(crate) fn closing(ctx: &Context) -> bool {
    ctx.realm()
        .host_defined()
        .get::<Scope>()
        .is_some_and(|s| s.closing.get())
}

/// Run what is ready now: microtasks, due timers and nested sources' tasks, until
/// nothing is left or the worker is closing. How long to wait for a message then: until
/// the next timer, or a look at a live nested source; `None`: for ever.
fn settle(ctx: &mut Context) -> Option<Duration> {
    // (Timers without a delay, or two ports of this thread, can go on for ever.)
    for _ in 0..1000 {
        // Listeners for what nobody handled make more microtasks, as in the page.
        for _ in 0..10 {
            crate::run_jobs(ctx, report); // E150-M8
            if !rejections(ctx) {
                break;
            }
        }
        if closing(ctx) {
            return None;
        }
        // Bounded like the page's timers (`dom::timer` budgets).
        if let Some(step) = dom::timer::next_due_timer(ctx) {
            if let Err(e) = step.callback.call(&JsValue::undefined(), &step.args, ctx) {
                report(ctx, &e);
            }
            continue;
        }
        let (ready, live) = crate::tasks::poll_all(ctx);
        if ready.is_empty() {
            let poll = live.then_some(Duration::from_millis(POLL_MS));
            return poll.into_iter().chain(dom::timer::next_due_in(ctx)).min();
        }
        for task in ready {
            task(ctx);
        }
    }
    Some(Duration::ZERO)
}

/// Rejected promises nobody handles, after the microtasks: `unhandledrejection` at the
/// scope, else the console. Whether there were any (their listeners make microtasks).
fn rejections(ctx: &mut Context) -> bool {
    let left = dom::report::rejections_to(ctx, |ctx, ty, promise, reason| {
        let ty = JsString::from(ty).into();
        hook(ctx, "rejection", &[ty, promise.clone(), reason.clone()]).to_boolean()
    });
    let any = left.is_some();
    let tx = ctx.realm().host_defined().get::<Scope>().map(|s| s.tx.clone());
    for text in left.into_iter().flatten() {
        let level = crate::ConsoleLevel::Error;
        let said = FromWorker::Console(crate::ConsoleMessage { level, text });
        let _ = tx.as_ref().map(|tx| tx.send(said));
    }
    any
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

/// E150-M8: `err`, thrown by a listener, if this is a worker's scope: at once, with its
/// place, and muted where it came from a script the page may not read.
pub(crate) fn report_throw(ctx: &mut Context, err: &JsError) -> bool {
    let worker = ctx.realm().host_defined().get::<Scope>().is_some();
    if worker {
        report(ctx, err);
    }
    worker
}

/// Report an uncaught exception (HTML §8.1.4.6 "report the exception").
fn report(ctx: &mut Context, err: &JsError) {
    let url = scope_url(ctx);
    let (message, filename, lineno, colno, value) = dom::report::describe(err, url, ctx);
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

// --- natives ---

/// `postMessage(sent)`: send it to the page.
fn post_message(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let message = port::sent_of(args.first())?;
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
    report(ctx, &JsError::from_opaque(e));
    Ok(JsValue::undefined())
}

/// `importScripts(...urls)`: resolve every URL first (`SyntaxError`), then
/// fetch and run each in order, synchronously; a failed fetch throws a
/// `NetworkError`, a script's own exception propagates.
fn import_scripts(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let Some((loader, base)) = dom::loader_and_base(ctx) else {
        return Err(type_err("no loader"));
    };
    let (client, csp) = (crate::frames::client(ctx), dom::csp::policies(ctx));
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
        let msg = format!("Failed to execute 'importScripts': The script at '{url}' failed.");
        // E145-M2: CSP, `nosniff` and the like.
        // E154-M1: no parser asks for it.
        let ask = Load { parser: false, ..Load::plain(&client, &csp, "script-src", &url) };
        let res = starfish_net::fetch::load(loader, &ask).ok();
        let Some((res, readable)) = res.filter(|(r, _)| !r.blocked_by_nosniff(true)) else {
            if ask.was_blocked() {
                dom::csp::violation(ctx, None, "script-src", url.as_str());
            }
            return Err(dom_err(ctx, "NetworkError", &msg));
        };
        let code = decode(&res.bytes);
        // An indirect `eval`: `Context::eval` from inside a call would run
        // the script in the caller's environments (Boa 0.21), not the
        // global one.
        // shortcut: errors in an imported script carry no file name (Boa's
        // eval has no source path), pass one if Boa's eval takes it.
        let eval = ctx.intrinsics().objects().eval();
        dom::csp::LOADED.set(true);
        let ran = eval.call(&JsValue::undefined(), &[JsString::from(code).into()], ctx);
        if readable {
            ran?;
            continue;
        }
        // E145-M4: what went wrong in a script of another origin is not told, nor
        // what goes wrong in it later.
        // shortcut: nor in any other script `importScripts` or `eval` ran then: Boa
        // gives them all one name.
        if let Some(state) = ctx.realm().host_defined().get::<DomState>() {
            state.scripts.muted.borrow_mut().insert(dom::report::IMPORTED.into());
        }
        if ran.is_err() {
            return Err(dom_err(ctx, "NetworkError", &msg));
        }
    }
    Ok(JsValue::undefined())
}
