//! E102-M3: `EventSource` (HTML §9.2). `eventsource.js` builds the
//! interface; its natives here start the connection thread
//! (`starfish_net::sse`) and register a [`TaskSource`] that turns what the
//! thread reports into tasks calling the shim's callback on the script
//! thread.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, TryRecvError};
use std::sync::Arc;

use boa_engine::object::ObjectInitializer;
use boa_engine::{
    js_string, Context, Finalize, JsData, JsObject, JsResult, JsString, JsValue, NativeFunction,
    Source, Trace,
};
use starfish_net::fetch::Credentials;
use starfish_net::sse::{self, Msg};
use starfish_net::Url;

use super::{loader_and_base, type_err, DomState};
use crate::tasks::{self, Task, TaskSource};

const SHIM: &str = include_str!("eventsource.js");

/// Evaluate `eventsource.js` with its natives. Runs after the interface
/// objects exist (it extends `EventTarget`, fires `MessageEvent`s).
pub(crate) fn install(ctx: &mut Context) {
    if let Err(e) = try_install(ctx) {
        debug_assert!(false, "eventsource shim failed: {e}");
    }
}

fn try_install(ctx: &mut Context) -> JsResult<()> {
    let shim = ctx.eval(Source::from_bytes(SHIM))?;
    let shim = shim
        .as_callable()
        .ok_or_else(|| type_err("eventsource shim is not a function"))?;
    let native = ObjectInitializer::new(ctx)
        .function(
            NativeFunction::from_fn_ptr(resolve),
            js_string!("resolve"),
            1,
        )
        .function(NativeFunction::from_fn_ptr(open), js_string!("open"), 3)
        .function(NativeFunction::from_fn_ptr(close), js_string!("close"), 1)
        .build();
    shim.call(&JsValue::undefined(), &[native.into()], ctx)?;
    Ok(())
}

/// The `close()` flag shared with the connection thread and the source.
#[derive(Trace, Finalize, JsData)]
struct Handle(#[unsafe_ignore_trace] Arc<AtomicBool>);

fn str_arg(args: &[JsValue], i: usize, ctx: &mut Context) -> JsResult<String> {
    let v = args.get(i).cloned().unwrap_or_default();
    Ok(v.to_string(ctx)?.to_std_string_escaped())
}

/// `resolve(url)`: `url` against the document base, or null.
fn resolve(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let url = str_arg(args, 0, ctx)?;
    let base = ctx
        .realm()
        .host_defined()
        .get::<DomState>()
        .map(|s| s.document_base());
    let resolved = base.and_then(|b| b.join(&url).ok());
    Ok(resolved.map_or(JsValue::null(), |u| JsString::from(u.as_str()).into()))
}

/// `open(url, withCredentials, onTask)`: start the connection; the handle
/// `close` takes.
fn open(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let url = Url::parse(&str_arg(args, 0, ctx)?).map_err(|e| type_err(&e.to_string()))?;
    let with_credentials = args.get(1).is_some_and(JsValue::to_boolean);
    let callback = args
        .get(2)
        .and_then(JsValue::as_callable)
        .ok_or_else(|| type_err("not a function"))?;
    // E145-M2: the thread follows the rules of `starfish_net::fetch::Flow`.
    let client = crate::frames::client(ctx);
    let cookies = match loader_and_base(ctx) {
        Some((loader, _)) => loader.cookies_from(&url, &client.origin),
        _ => String::new(),
    };
    let closed = Arc::new(AtomicBool::new(false));
    let (tx, rx) = std::sync::mpsc::channel();
    // Asked here too, for the page to be told of it.
    if super::csp::allows_request(ctx, "connect-src", &url, (&url, false)) {
        let credentials = match with_credentials {
            true => Credentials::Include,
            false => Credentials::SameOrigin,
        };
        let csp = super::csp::policies(ctx);
        sse::spawn(sse::Request { url, client, csp, credentials, cookies }, closed.clone(), tx);
    } else {
        let _ = tx.send(Msg::Fail);
    }
    let source = Stream {
        rx,
        callback,
        closed: closed.clone(),
        live: true,
    };
    tasks::register(ctx, Box::new(source));
    let handle = JsObject::from_proto_and_data(None, Handle(closed));
    Ok(handle.into())
}

/// `close(handle)`: stop the connection; no more tasks come.
fn close(_t: &JsValue, args: &[JsValue], _ctx: &mut Context) -> JsResult<JsValue> {
    let handle = args.first().and_then(JsValue::as_object);
    if let Some(h) = handle.as_ref().and_then(|o| o.downcast_ref::<Handle>()) {
        h.0.store(true, Ordering::Relaxed);
    }
    Ok(JsValue::undefined())
}

/// One `EventSource`'s task source: what its thread sent, as calls of the
/// shim's callback.
struct Stream {
    rx: Receiver<Msg>,
    callback: JsObject,
    closed: Arc<AtomicBool>,
    live: bool,
}

impl TaskSource for Stream {
    fn poll(&mut self) -> Vec<Task> {
        let mut out: Vec<Task> = Vec::new();
        while !self.closed.load(Ordering::Relaxed) {
            let msg = match self.rx.try_recv() {
                Ok(m) => m,
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    self.live = false;
                    break;
                }
            };
            let s = |v: &str| JsValue::from(JsString::from(v));
            let args = match msg {
                Msg::Open(origin) => vec![s("open"), s(&origin)],
                Msg::Event(e) => vec![s("message"), s(&e.kind), s(&e.data), s(&e.id)],
                Msg::Lost => vec![s("error")],
                Msg::Fail => vec![s("fail")],
            };
            let callback = self.callback.clone();
            out.push(Box::new(move |ctx: &mut Context| {
                let _ = callback.call(&JsValue::undefined(), &args, ctx);
            }));
        }
        out
    }

    fn is_live(&self) -> bool {
        self.live && !self.closed.load(Ordering::Relaxed)
    }
}

#[cfg(test)]
mod e102_tests {
    use std::io::{BufRead, BufReader, Write};
    use std::net::{TcpListener, TcpStream};
    use std::rc::Rc;
    use std::time::Duration;

    use starfish_net::{RouterLoader, Url};

    /// The request head's lines, lower-cased.
    fn head(s: &TcpStream) -> Vec<String> {
        let mut r = BufReader::new(s);
        let mut lines = Vec::new();
        loop {
            let mut line = String::new();
            if r.read_line(&mut line).unwrap_or(0) == 0 || line.trim().is_empty() {
                return lines;
            }
            lines.push(line.trim().to_ascii_lowercase());
        }
    }

    /// Console lines of `js` run at `base`.
    fn run(js: &str, base: &str) -> Vec<String> {
        let mut doc = starfish_html::parse(&format!("<script>{js}</script>"));
        let base = Url::parse(base).unwrap();
        let loader = RouterLoader::new();
        let out = crate::run_scripts(&mut doc, &base, &loader, Rc::new(Vec::new()), 800.0);
        assert!(out.errors.is_empty(), "script errors: {:?}", out.errors);
        out.console.iter().map(|m| m.text.clone()).collect()
    }

    #[test]
    fn stream_reaches_listeners_and_reconnects_with_last_event_id() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = std::thread::spawn(move || {
            let mut heads = Vec::new();
            for (i, conn) in listener.incoming().take(2).enumerate() {
                let mut s = conn.unwrap();
                heads.push(head(&s));
                let ok = "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n\
                          Connection: close\r\n\r\n";
                s.write_all(ok.as_bytes()).unwrap();
                let chunks: &[&[u8]] = if i == 0 {
                    &[
                        b"retry: 20\nid: 1\ndata: a\n\n",
                        b"event: ping\ndata: b\r\ndata: c\r\n\r\n",
                        b": note\nid: 2\ndata: d\n\ndata: dropped",
                    ]
                } else {
                    &[b"data: again\n\n"]
                };
                for c in chunks {
                    s.write_all(c).unwrap();
                    s.flush().unwrap();
                    std::thread::sleep(Duration::from_millis(30));
                }
            }
            heads
        });
        let js = "const es = new EventSource('/s'); const log = (m) => console.log(m);\
            es.onopen = () => log('open ' + es.readyState);\
            es.onmessage = (e) => {\
              log(e.data + ' ' + e.lastEventId + ' ' + e.origin + ' ' + e.isTrusted);\
              if (e.data === 'again') { es.close(); log('closed ' + es.readyState); } };\
            es.addEventListener('ping', (e) => log('ping ' + JSON.stringify(e.data) + ' ' + e.lastEventId));\
            es.onerror = () => log('error ' + es.readyState);\
            log(es.url + ' ' + es.readyState + ' ' + es.withCredentials);";
        let origin = format!("http://127.0.0.1:{port}");
        let lines = run(js, &format!("{origin}/index.html"));
        let want = [
            format!("{origin}/s 0 false"),
            "open 1".into(),
            format!("a 1 {origin} true"),
            r#"ping "b\nc" 1"#.into(),
            format!("d 2 {origin} true"),
            "error 0".into(),
            "open 1".into(),
            format!("again 2 {origin} true"),
            "closed 2".into(),
        ];
        assert_eq!(lines, want);
        let heads = server.join().unwrap();
        for h in &heads {
            assert!(h.iter().any(|l| l == "accept: text/event-stream"), "{h:?}");
            assert!(h.iter().any(|l| l == "cache-control: no-cache"), "{h:?}");
        }
        assert!(!heads[0].iter().any(|l| l.starts_with("last-event-id")));
        assert!(
            heads[1].iter().any(|l| l == "last-event-id: 2"),
            "{:?}",
            heads[1]
        );
    }

    #[test]
    fn bad_url_throws_and_wrong_type_fails() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            let mut s = listener.incoming().next().unwrap().unwrap();
            head(&s);
            let res = "HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\n\
                       Content-Length: 9\r\n\r\ndata: x\n\n";
            s.write_all(res.as_bytes()).unwrap();
        });
        let js = "try { new EventSource('http://a b/'); } catch (e) { console.log(e.name); }\
            const es = new EventSource('/p');\
            es.onmessage = () => console.log('message');\
            es.onerror = () => console.log('error ' + es.readyState);";
        let lines = run(js, &format!("http://127.0.0.1:{port}/"));
        assert_eq!(lines, ["SyntaxError", "error 2"]);
    }
}
