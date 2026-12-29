//! E102-M4: dedicated workers (HTML §10). `new Worker(url, options)` starts
//! one OS thread with its own Boa context (a `Context` is not `Send`, so it
//! is built inside the thread, see [`scope`]). Messages cross as
//! [`clone::Cloned`] trees over `std::sync::mpsc` channels; on the page side
//! a [`TaskSource`] per worker turns what the worker sent into `message` /
//! `error` events at the `Worker` object (`worker.js`).

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::sync::Arc;

use boa_engine::object::ObjectInitializer;
use boa_engine::{
    Context, Finalize, JsData, JsObject, JsResult, JsString, JsValue, NativeFunction, Trace,
};

use crate::dom::interfaces::dom_err;
use crate::dom::{type_err, DomState, NativeFn};
use crate::tasks::{self, Task, TaskSource};
use crate::{ConsoleLevel, ConsoleMessage};

pub(crate) mod clone; // E99-M4: also `dom/message.rs`
pub(crate) mod scope;

use crate::dom::port::{self, Bell, Sent};

const SHIM: &str = include_str!("worker.js");

/// A worker thread's stack: Boa's parser and VM recurse on it.
const STACK_BYTES: usize = 8 << 20;

/// Main thread → worker.
pub(crate) enum ToWorker {
    Message(Sent),
    /// E161-M1: one of its ports has a message.
    Wake,
    /// The page let go of it.
    End,
}

/// Worker → main thread.
enum FromWorker {
    Message(Sent),
    /// An uncaught exception the worker's global did not cancel.
    Error {
        message: String,
        filename: String,
        lineno: u32,
        colno: u32,
    },
    /// The script could not be fetched: a plain `error` event.
    LoadFailed,
    Console(ConsoleMessage),
    /// Start-up progress: a no-op task, so a render waiting for live
    /// sources doesn't count a worker that is still booting as idle.
    Alive,
}

/// The page side of one worker. Dropping it (with the page's context) ends
/// the worker's loop.
// shortcut: Boa frees a dropped context's host state at its next garbage
// collection, so an idle worker thread outlives its page until then; end
// workers explicitly from `ScriptSession` teardown if threads pile up.
struct Handle {
    tx: Bell,
    /// Set by `terminate()`: the thread stops and nothing more is delivered.
    stop: Arc<AtomicBool>,
}

impl Drop for Handle {
    fn drop(&mut self) {
        self.tx.send(ToWorker::End); // (its ports have senders, too)
    }
}

/// Realm host-defined state of the page side.
#[derive(Trace, Finalize, JsData)]
struct WorkerHost {
    /// `worker.js`'s `deliver(id, kind, …)`.
    deliver: JsObject,
    #[unsafe_ignore_trace]
    workers: RefCell<HashMap<u32, Handle>>,
    #[unsafe_ignore_trace]
    next_id: Cell<u32>,
}

/// Install `Worker`. A shim failure must not take the other globals down.
pub(crate) fn install(ctx: &mut Context) {
    if let Err(e) = try_install(ctx) {
        debug_assert!(false, "worker shim failed: {e}");
    }
}

fn try_install(ctx: &mut Context) -> JsResult<()> {
    let natives: [(&str, NativeFn, usize); 3] = [
        ("spawn", spawn, 3),
        ("post", post, 2),
        ("terminate", terminate, 1),
    ];
    let private = crate::dom::private(ctx)?;
    let mut init = ObjectInitializer::new(ctx);
    init.property(JsString::from("private"), private, Default::default());
    for (name, f, len) in natives {
        init.function(NativeFunction::from_fn_ptr(f), JsString::from(name), len);
    }
    let native: JsValue = init.build().into();
    let shim = ctx.eval_shared(SHIM)?;
    let shim = shim
        .as_callable()
        .ok_or_else(|| type_err("worker shim is not a function"))?;
    let deliver = shim
        .call(&JsValue::undefined(), &[native], ctx)?
        .as_callable()
        .ok_or_else(|| type_err("worker shim returned no function"))?;
    ctx.realm().host_defined_mut().insert(WorkerHost {
        deliver,
        workers: RefCell::new(HashMap::new()),
        next_id: Cell::new(1),
    });
    Ok(())
}

fn str_arg(args: &[JsValue], i: usize, ctx: &mut Context) -> JsResult<String> {
    let v = args.get(i).cloned().unwrap_or_default();
    Ok(v.to_string(ctx)?.to_std_string_escaped())
}

fn id_arg(args: &[JsValue], ctx: &mut Context) -> JsResult<u32> {
    let v = args.first().cloned().unwrap_or_default();
    Ok(v.to_number(ctx)? as u32)
}

/// `spawn(url, name, type, credentials)`: resolve and check the URL, start the thread,
/// register its task source; the worker's id.
fn spawn(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let input = str_arg(args, 0, ctx)?;
    let name = str_arg(args, 1, ctx)?;
    let module = str_arg(args, 2, ctx)? == "module";
    let credentials = str_arg(args, 3, ctx)?;
    let module = module.then(|| starfish_net::fetch::Credentials::of(&credentials)); // E147-M5
    let base = match ctx.realm().host_defined().get::<DomState>() {
        Some(state) => state.document_base(),
        None => return Err(type_err("no document")),
    };
    let Ok(url) = base.join(&input) else {
        let msg = format!("Failed to construct 'Worker': The URL '{input}' is invalid.");
        return Err(dom_err(ctx, "SyntaxError", &msg));
    };
    // E145-M2: same origin (`file:` pages count as one), or a `data:` URL.
    let client = crate::frames::client(ctx);
    if !client.same_origin(&url) {
        let msg = format!(
            "Failed to construct 'Worker': Script at '{url}' cannot be accessed from origin '{}'.",
            client.serialized()
        );
        return Err(dom_err(ctx, "SecurityError", &msg));
    }
    let (to_worker, from_main) = mpsc::channel();
    let to_worker = Bell::new(to_worker, port::busy());
    let (to_main, from_worker) = mpsc::channel();
    let stop = Arc::new(AtomicBool::new(false));
    let job = scope::Job {
        csp: super::dom::doc_state_shared(ctx)?.borrow().csp().cloned(),
        origin: crate::frames::asker(ctx.realm()).map_or("null".into(), |a| a.origin),
        secure: client.secure,
        url: url.clone(),
        name,
        module,
        rx: from_main,
        bell: to_worker.clone(),
        page: port::page(),
        tx: to_main,
        stop: stop.clone(),
    };
    // E145-M2: one the page's policy blocks fails as one that does not load.
    if super::dom::csp::allows_request(ctx, "worker-src", &url, (&url, false)) {
        let running = scope::Running::new(port::busy()); // E187-M2
        std::thread::Builder::new()
            .name("starfish-worker".into())
            .stack_size(STACK_BYTES)
            .spawn(move || scope::run(job, running))
            .map_err(|e| type_err(&format!("could not start a worker: {e}")))?;
    } else {
        let _ = job.tx.send(FromWorker::LoadFailed);
    }
    let id = {
        let host = ctx.realm().host_defined();
        let host = host
            .get::<WorkerHost>()
            .ok_or_else(|| type_err("workers not installed"))?;
        let id = host.next_id.get();
        host.next_id.set(id + 1);
        let handle = Handle {
            tx: to_worker,
            stop: stop.clone(),
        };
        host.workers.borrow_mut().insert(id, handle);
        id
    };
    let source = WorkerSource {
        id,
        rx: from_worker,
        stop,
        live: true,
        booting: Some(std::time::Instant::now()),
    };
    tasks::register(ctx, Box::new(source));
    Ok(id.into())
}

/// `post(id, sent)`: a terminated worker drops it.
fn post(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let id = id_arg(args, ctx)?;
    let message = port::sent_of(args.get(1))?;
    if let Some(host) = ctx.realm().host_defined().get::<WorkerHost>() {
        if let Some(h) = host.workers.borrow().get(&id) {
            h.tx.send(ToWorker::Message(message));
        }
    }
    Ok(JsValue::undefined())
}

/// `terminate(id)`: drop the channel (the worker's loop ends at its next
/// wait) and stop delivering.
// shortcut: a worker busy in a long synchronous script only notices at its
// next task (Boa cannot interrupt a running script), add an interrupt hook
// if Boa gets one.
fn terminate(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let id = id_arg(args, ctx)?;
    if let Some(host) = ctx.realm().host_defined().get::<WorkerHost>() {
        if let Some(h) = host.workers.borrow_mut().remove(&id) {
            h.stop.store(true, Ordering::Relaxed);
        }
    }
    Ok(JsValue::undefined())
}

/// What one worker sent, polled on the page's thread.
struct WorkerSource {
    id: u32,
    rx: Receiver<FromWorker>,
    stop: Arc<AtomicBool>,
    live: bool,
    /// `None`: the worker's context is built (a message came). `Some(t)`:
    /// still booting; `t` is when `poll` last said so.
    booting: Option<std::time::Instant>,
}

impl TaskSource for WorkerSource {
    fn poll(&mut self) -> Vec<Task> {
        let mut tasks: Vec<Task> = Vec::new();
        if self.stop.load(Ordering::Relaxed) {
            self.live = false;
            return tasks;
        }
        let id = self.id;
        loop {
            match self.rx.try_recv() {
                Ok(msg) => {
                    self.booting = None;
                    tasks.push(Box::new(move |ctx: &mut Context| deliver(ctx, id, msg)));
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    // The thread ended (`close()`, an error, or its end).
                    self.live = false;
                    tasks.push(Box::new(move |ctx: &mut Context| call(ctx, id, "end", &[])));
                    break;
                }
            }
        }
        // E100-M6: a worker still building its context is not idle — a
        // no-op task keeps render's idle limit from running out while it
        // boots (seconds in a debug build on a loaded machine).
        // (At most every 100 ms, so the loop's "poll until nothing is
        // ready" still ends.)
        if let Some(t) = self.booting.filter(|_| self.live && tasks.is_empty()) {
            if t.elapsed() >= std::time::Duration::from_millis(100) {
                self.booting = Some(std::time::Instant::now());
                tasks.push(Box::new(|_: &mut Context| {}));
            }
        }
        tasks
    }

    fn is_live(&self) -> bool {
        self.live
    }

    fn is_worker(&self) -> bool {
        true
    }
}

/// Fire what the worker sent at its `Worker` object.
fn deliver(ctx: &mut Context, id: u32, msg: FromWorker) {
    match msg {
        FromWorker::Message(sent) => call(ctx, id, "message", &[port::arrived(sent)]),
        // shortcut: an error the `Worker` does not cancel is not reported
        // again at the page's `window` (HTML §10.2.5 step 4), add it when
        // a page relies on `window.onerror` for worker errors.
        FromWorker::Error {
            message,
            filename,
            lineno,
            colno,
        } => {
            let args = [
                JsString::from(message).into(),
                JsString::from(filename).into(),
                lineno.into(),
                colno.into(),
            ];
            call(ctx, id, "error", &args);
        }
        FromWorker::LoadFailed => call(ctx, id, "loaderror", &[]),
        FromWorker::Console(m) => log(ctx, m),
        FromWorker::Alive => {}
    }
}

/// `deliver(id, kind, …extra)` of `worker.js`.
fn call(ctx: &mut Context, id: u32, kind: &str, extra: &[JsValue]) {
    let deliver = ctx
        .realm()
        .host_defined()
        .get::<WorkerHost>()
        .map(|h| h.deliver.clone());
    if let Some(f) = deliver {
        let mut args = vec![id.into(), JsString::from(kind).into()];
        args.extend_from_slice(extra);
        let _ = f.call(&JsValue::undefined(), &args, ctx);
    }
}

/// Forward a worker's console line to the page's `console`.
fn log(ctx: &mut Context, m: ConsoleMessage) {
    let method = match m.level {
        ConsoleLevel::Log => "log",
        ConsoleLevel::Info => "info",
        ConsoleLevel::Warn => "warn",
        ConsoleLevel::Error => "error",
        ConsoleLevel::Debug => "debug",
    };
    let global = ctx.global_object();
    let Some(console) = global
        .get(JsString::from("console"), ctx)
        .ok()
        .and_then(|c| c.as_object())
    else {
        return;
    };
    if let Some(f) = console
        .get(JsString::from(method), ctx)
        .ok()
        .and_then(|f| f.as_callable())
    {
        let _ = f.call(&console.into(), &[JsString::from(m.text).into()], ctx);
    }
}

#[cfg(test)]
mod e102_tests {
    use std::path::PathBuf;
    use std::rc::Rc;

    use starfish_net::{RouterLoader, Url};

    /// Write `files` into a fresh temp dir and render its `index.html`; the
    /// page's console lines.
    fn render(test: &str, files: &[(&str, &str)]) -> Vec<String> {
        let dir: PathBuf =
            std::env::temp_dir().join(format!("starfish-e102-{test}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        for (name, body) in files {
            std::fs::write(dir.join(name), body).unwrap();
        }
        let html = std::fs::read_to_string(dir.join("index.html")).unwrap();
        let mut doc = starfish_html::parse(&html);
        let base = Url::from_file_path(dir.join("index.html")).unwrap();
        let loader = RouterLoader::new();
        let out = crate::run_scripts(&mut doc, &base, &loader, Rc::default(), 800.0);
        assert!(out.errors.is_empty(), "{:?}", out.errors);
        out.console.into_iter().map(|m| m.text).collect()
    }

    #[test]
    fn round_trip_structured_value() {
        let page = r#"<script>
            const w = new Worker('w.js');
            const sent = { n: 3, s: 'hé', m: new Map([['k', 2]]), set: new Set([1]),
                d: new Date(5), re: /a+/gi, u8: new Uint8Array([1, 2, 3]).subarray(1),
                blob: new Blob(['xy'], { type: 'text/plain' }), list: [1, null, undefined] };
            sent.self = sent;
            w.onmessage = async (e) => {
                const r = e.data;
                const ok = r !== sent && r.n === 6 && r.s === 'HÉ' && r.m.get('k') === 4
                    && r.set.has(1) && r.d.getTime() === 5 && r.re.source === 'a+'
                    && r.re.flags === 'gi' && r.u8 instanceof Uint8Array && r.u8.join() === '2,3'
                    && r.u8.byteOffset === 1 && r.blob.type === 'text/plain'
                    && r.list.length === 3 && r.list[2] === undefined && r.self === r;
                console.log('reply ' + ok + ' ' + (await r.blob.text()));
            };
            w.postMessage(sent);
            // A fallback timer must not beat the worker's reply (9 s: timers
            // run by real time while the worker is live, and a loaded
            // machine needs seconds for a debug worker).
            setTimeout(() => console.log('fallback'), 9000);
        </script>"#;
        let worker = r#"
            onmessage = (e) => {
                const v = e.data;
                v.n *= 2;
                v.s = v.s.toUpperCase();
                v.m.set('k', v.m.get('k') * 2);
                postMessage(v);
            };"#;
        let console = render("roundtrip", &[("index.html", page), ("w.js", worker)]);
        assert_eq!(console, ["reply true xy", "fallback"]);
    }

    /// E187-M2: nobody waits for a worker that has nothing to do; for one that has, all do.
    #[test]
    fn a_worker_at_rest_is_not_waited_for() {
        let start = std::time::Instant::now();
        let page = "<script>
             const a = new Worker('a.js'), b = new Worker('b.js'), c = new MessageChannel();
             a.postMessage(c.port1, [c.port1]); b.postMessage(c.port2, [c.port2]);
             b.onmessage = (e) => { console.log(e.data); if (e.data < 9) a.postMessage(e.data) };
             setTimeout(() => a.postMessage(5), 9000);</script>";
        let out = render(
            "rest",
            &[
                ("index.html", page),
                ("a.js", "let p; onmessage = (e) => { if (e.data.postMessage) p = e.data; \
                          else setTimeout(() => p.postMessage(e.data), 300) }"),
                ("b.js", "onmessage = (e) => { e.data.onmessage = (e) => postMessage(e.data + 2) }"),
            ],
        );
        assert_eq!(out, ["7", "9"]);
        // (Else the page waits 4 s before its timer and 4 s after the last answer.)
        assert!(start.elapsed().as_secs_f32() < 8.0, "{:?}", start.elapsed());
    }

    #[test]
    fn uncaught_error_reaches_worker_onerror() {
        let page = r#"<script>
            const w = new Worker('w.js');
            w.onerror = (e) => console.log(e.constructor.name + '|' + e.message + '|'
                + e.filename.split('/').pop() + '|' + e.lineno);
            // The worker cancels this one with `onerror` returning true.
            const quiet = new Worker('quiet.js');
            quiet.onerror = () => console.log('quiet error');
            quiet.onmessage = (e) => console.log(e.data);
        </script>"#;
        let worker = "var a = 1;\nthrow new Error('boom');\n";
        let quiet = "onerror = (m) => { postMessage('caught ' + m); return true; };\nnull.x;\n";
        let console = render(
            "error",
            &[("index.html", page), ("w.js", worker), ("quiet.js", quiet)],
        );
        assert!(
            console.contains(&"ErrorEvent|Uncaught Error: boom|w.js|2".to_string()),
            "{console:?}"
        );
        assert!(
            console
                .iter()
                .any(|l| l.starts_with("caught Uncaught TypeError")),
            "{console:?}"
        );
        assert!(!console.contains(&"quiet error".to_string()), "{console:?}");
    }

    /// E150-M8: each error of a worker reaches the page, with its place, and the jobs
    /// behind one that throws run.
    #[test]
    fn all_errors_of_a_worker_are_told() {
        let page = r#"<script>
            const w = new Worker('w.js');
            w.onerror = (e) => console.log(e.message + '|' + e.lineno);
            w.onmessage = (e) => console.log(e.data);
        </script>"#;
        let worker = "const t = new EventTarget(), fail = () => { throw new Error('a') };\
             t.addEventListener('x', fail); t.dispatchEvent(new Event('x'));\n\
             queueMicrotask(() => { throw Error('b') });\n\
             queueMicrotask(() => { throw Error('c') }); \
             Promise.resolve().then(() => postMessage('on'));\n\
             throw Error('d');";
        let mut console = render("errors", &[("index.html", page), ("w.js", worker)]);
        console.sort();
        let want = "Uncaught Error: a|1, Uncaught Error: b|2, Uncaught Error: c|3, \
                    Uncaught Error: d|4, on";
        assert_eq!(console.join(", "), want);
    }

    /// `unhandledrejection` in a worker, and the console when nothing cancels it.
    #[test]
    fn rejections_in_a_worker_are_told() {
        let page = r#"<script>
            const w = new Worker('w.js');
            w.onmessage = (e) => console.log(e.data);
            w.onerror = (e) => console.log('onerror');
        </script>"#;
        let worker = "Promise.reject(1).catch(() => {}); Promise.reject('mine');\
             onunhandledrejection = (e) => { postMessage(e.type + ' ' + e.reason);\
               if (e.reason === 'mine') e.preventDefault(); };\
             setTimeout(() => { const late = Promise.reject('late'); setTimeout(() => {\
               addEventListener('rejectionhandled', (e) => postMessage(e.type + ' ' + e.reason));\
               late.catch(() => {}); }); });";
        let mut console = render("rejections", &[("index.html", page), ("w.js", worker)]);
        console.sort();
        let want = "Uncaught (in promise) \"late\", rejectionhandled late, \
                    unhandledrejection late, unhandledrejection mine";
        assert_eq!(console.join(", "), want);
    }

    #[test]
    fn terminate_stops_messages() {
        let page = r#"<script>
            const w = new Worker('w.js');
            w.onmessage = () => console.log('message');
            w.terminate();
            w.postMessage('dropped');
            console.log('terminated');
        </script>"#;
        let worker = "postMessage(1); onmessage = () => postMessage(2);";
        let console = render("terminate", &[("index.html", page), ("w.js", worker)]);
        assert_eq!(console, ["terminated"]);
    }

    #[test]
    fn import_scripts_in_order_and_network_error() {
        let page = r#"<script>
            new Worker('w.js', { name: 'nm' }).onmessage = (e) => console.log(e.data);
        </script>"#;
        let worker = r#"
            self.order = [];
            importScripts('a.js', 'b.js');
            let name1 = '';
            try { importScripts('missing.js'); } catch (e) { name1 = e.name; }
            postMessage(order.join() + '|' + name1 + '|' + name + '|' + location.pathname.split('/').pop()
                + '|' + (self instanceof DedicatedWorkerGlobalScope) + '|' + typeof document);
            close();
            postMessage('after close');
        "#;
        let console = render(
            "import",
            &[
                ("index.html", page),
                ("w.js", worker),
                ("a.js", "order.push('a');"),
                ("b.js", "order.push('b');"),
            ],
        );
        assert_eq!(
            console,
            ["a,b|NetworkError|nm|w.js|true|undefined", "after close"]
        );
    }

    #[test]
    fn data_clone_error_for_functions() {
        let page = r#"<script>
            const w = new Worker('w.js');
            try { w.postMessage(() => 1); } catch (e) { console.log('page ' + e.name); }
            w.onmessage = (e) => console.log('worker ' + e.data);
        </script>"#;
        let worker = "try { postMessage({ f: Symbol() }); } catch (e) { postMessage(e.name); }";
        let console = render("clone", &[("index.html", page), ("w.js", worker)]);
        assert_eq!(console, ["page DataCloneError", "worker DataCloneError"]);
    }
}
