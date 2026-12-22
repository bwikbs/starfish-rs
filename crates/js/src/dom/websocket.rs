//! E102-M2: `WebSocket`. `websocket.js` builds the interface (constructor
//! checks, `readyState`, `send` / `close` validation, events, `on*`) over the
//! natives here; the connection itself is `starfish_net::websocket` (one
//! thread per socket). Each socket registers a [`Socket`] task source: what
//! the thread reports becomes a task that calls the shim's `deliver`
//! callback, which fires the DOM events on the script thread.

use std::sync::mpsc::{Receiver, Sender, TryRecvError};

use boa_engine::object::ObjectInitializer;
use boa_engine::{
    js_string, Context, Finalize, JsData, JsObject, JsResult, JsString, JsValue, NativeFunction,
    Source, Trace,
};
use starfish_net::fetch::{Credentials, Flow, Mode};
use starfish_net::websocket::{connect as ws_connect, refused, WsCommand, WsEvent};
use starfish_net::Url;

use super::blob::{array_buffer, bytes_of};
use super::{loader_and_base, type_err, DomState};
use crate::tasks::{self, Task, TaskSource};

const SHIM: &str = include_str!("websocket.js");

/// Install `WebSocket` (after the interfaces, `Blob` and `TextEncoder`). A
/// shim failure must not take the page's other globals down.
pub(crate) fn install(ctx: &mut Context) {
    if let Err(e) = try_install(ctx) {
        debug_assert!(false, "websocket shim failed: {e}");
    }
}

fn try_install(ctx: &mut Context) -> JsResult<()> {
    let natives: [(&str, super::NativeFn, usize); 4] = [
        ("parse", parse, 1),
        ("connect", connect, 3),
        ("send", send, 2),
        ("close", close, 3),
    ];
    let mut init = ObjectInitializer::new(ctx);
    for (name, f, len) in natives {
        init.function(NativeFunction::from_fn_ptr(f), JsString::from(name), len);
    }
    let native: JsValue = init.build().into();
    let shim = ctx.eval(Source::from_bytes(SHIM))?;
    let shim = shim
        .as_callable()
        .ok_or_else(|| type_err("websocket shim is not a function"))?;
    shim.call(&JsValue::undefined(), &[native], ctx)?;
    Ok(())
}

/// The script's end of one connection, carried by the handle object.
#[derive(Trace, Finalize, JsData)]
struct Handle(#[unsafe_ignore_trace] Sender<WsCommand>);

/// E102-M2: one socket's [`TaskSource`]: its events, in order, as calls of
/// the shim's `deliver(kind, a, b, c)`. Live until the thread hangs up.
struct Socket {
    events: Receiver<WsEvent>,
    deliver: JsObject,
    live: bool,
}

impl TaskSource for Socket {
    fn poll(&mut self) -> Vec<Task> {
        let mut out: Vec<Task> = Vec::new();
        loop {
            match self.events.try_recv() {
                Ok(ev) => {
                    let f = self.deliver.clone();
                    out.push(Box::new(move |ctx: &mut Context| deliver(&f, ev, ctx)));
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    self.live = false;
                    break;
                }
            }
        }
        out
    }
    fn is_live(&self) -> bool {
        self.live
    }
}

fn deliver(f: &JsObject, ev: WsEvent, ctx: &mut Context) {
    let s = |s: &str| JsValue::from(JsString::from(s));
    let args = match ev {
        WsEvent::Open {
            protocol,
            extensions,
        } => vec![s("open"), s(&protocol), s(&extensions)],
        WsEvent::Text(t) => vec![s("message"), s(&t)],
        WsEvent::Binary(b) => match array_buffer(&b, ctx) {
            Ok(buf) => vec![s("message"), buf.into()],
            Err(_) => return,
        },
        WsEvent::Sent(n) => vec![s("sent"), JsValue::from(n as f64)],
        WsEvent::Closed {
            code,
            reason,
            clean,
        } => vec![s("close"), code.into(), s(&reason), clean.into()],
    };
    // Listener throws are reported by the dispatch; the shim itself doesn't throw.
    let _ = f.call(&JsValue::undefined(), &args, ctx);
}

fn arg(args: &[JsValue], i: usize) -> JsValue {
    args.get(i).cloned().unwrap_or_default()
}

/// `parse(url)`: `url` resolved against the document base with `http:` /
/// `https:` mapped to `ws:` / `wss:`; null for a parse failure, another
/// scheme or a fragment (the constructor's `SyntaxError` cases).
fn parse(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let input = arg(args, 0).to_string(ctx)?.to_std_string_lossy();
    let base = match ctx.realm().host_defined().get::<DomState>() {
        Some(state) => state.document_base(),
        None => return Err(type_err("no document")),
    };
    let Ok(mut url) = base.join(&input) else {
        return Ok(JsValue::null());
    };
    let scheme = match url.scheme() {
        "http" | "ws" => "ws",
        "https" | "wss" => "wss",
        _ => return Ok(JsValue::null()),
    };
    if url.set_scheme(scheme).is_err() || url.fragment().is_some() {
        return Ok(JsValue::null());
    }
    Ok(JsString::from(url.as_str()).into())
}

/// `connect(url, protocols, deliver)`: open the connection (with the page's
/// origin and cookies) and register its task source; the handle.
fn connect(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let url = Url::parse(&arg(args, 0).to_string(ctx)?.to_std_string_lossy())
        .map_err(|e| type_err(&e.to_string()))?;
    let mut protocols = Vec::new();
    if let Some(list) = arg(args, 1).as_object() {
        let len = list.get(js_string!("length"), ctx)?.to_length(ctx)?;
        for i in 0..len {
            protocols.push(list.get(i, ctx)?.to_string(ctx)?.to_std_string_lossy());
        }
    }
    let deliver = arg(args, 2)
        .as_object()
        .filter(JsObject::is_callable)
        .ok_or_else(|| type_err("deliver is not a function"))?;
    // E145-M2: CSP, mixed content and ports, as for a fetch.
    let client = crate::frames::client(ctx);
    let mut flow = Flow::new(&client, Mode::NoCors, Credentials::Include, &url);
    let mut may = |to: &Url, r| super::csp::allows_request(ctx, "connect-src", &url, (to, r));
    let allowed = flow.enter(&mut may).is_ok();
    // The jar keys cookies by the http(s) URL of the same host and path.
    let mut http = url.clone();
    let _ = http.set_scheme(if url.scheme() == "wss" {
        "https"
    } else {
        "http"
    });
    let cookies = loader_and_base(ctx)
        .map(|(loader, _)| loader.cookies_from(&http, &client.origin))
        .unwrap_or_default();
    let conn = match allowed {
        true => ws_connect(&url, &protocols, &client.serialized(), &cookies),
        false => refused(),
    };
    tasks::register(
        ctx,
        Box::new(Socket {
            events: conn.events,
            deliver,
            live: true,
        }),
    );
    Ok(JsObject::from_proto_and_data(None, Handle(conn.commands)).into())
}

/// The command sender of the handle in `args[0]` (none for null).
fn handle(args: &[JsValue]) -> Option<Sender<WsCommand>> {
    let o = args.first()?.as_object()?;
    let h = o.downcast_ref::<Handle>()?;
    Some(h.0.clone())
}

/// `send(handle, data)`: queue a string (as UTF-8 text, lone surrogates as
/// U+FFFD) or a buffer source / `Blob` (binary); the byte count. A null
/// handle only measures.
fn send(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let data = arg(args, 1);
    let cmd = match bytes_of(&data, ctx)? {
        Some(b) => WsCommand::Binary(b),
        None => WsCommand::Text(data.to_string(ctx)?.to_std_string_lossy()),
    };
    let n = match &cmd {
        WsCommand::Text(s) => s.len(),
        WsCommand::Binary(b) => b.len(),
        WsCommand::Close(..) => 0,
    };
    // A closed connection's thread is gone; the data is dropped like after close().
    let _ = handle(args).map(|h| h.send(cmd));
    Ok(JsValue::from(n as f64))
}

/// `close(handle, code, reason)`: start the closing handshake (`code`
/// undefined: a close frame without a body). Validated by the shim.
fn close(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let code = match arg(args, 1) {
        c if c.is_undefined() => None,
        c => Some(c.to_u32(ctx)? as u16),
    };
    let reason = arg(args, 2).to_string(ctx)?.to_std_string_lossy();
    let _ = handle(args).map(|h| h.send(WsCommand::Close(code, reason)));
    Ok(JsValue::undefined())
}

#[cfg(test)]
mod e102_tests {
    use std::net::TcpListener;
    use std::rc::Rc;

    use starfish_net::{RouterLoader, Url};

    /// Console output of `js` run at `http://127.0.0.1/x/index.html`
    /// (asserting no script errors), lines joined with `|`.
    fn run(js: &str) -> String {
        let mut doc = starfish_html::parse(&format!("<script>{js}</script>"));
        let base = Url::parse("http://127.0.0.1/x/index.html").unwrap();
        let loader = RouterLoader::new();
        let out = crate::run_scripts(&mut doc, &base, &loader, Rc::new(Vec::new()), 800.0);
        assert!(out.errors.is_empty(), "script errors: {:?}", out.errors);
        let lines: Vec<String> = out.console.iter().map(|m| m.text.clone()).collect();
        lines.join("|")
    }

    /// An echo server for one connection; its port.
    fn echo_server() -> u16 {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            let (s, _) = listener.accept().unwrap();
            let mut ws = tungstenite::accept(s).unwrap();
            while let Ok(m) = ws.read() {
                if m.is_text() || m.is_binary() {
                    ws.send(m).unwrap();
                }
            }
        });
        port
    }

    #[test]
    /// Open → send text and binary → echoes → close; the 5 s timer waits for
    /// the live socket (it would run first in pure virtual time).
    fn echo_round_trip_event_order_and_close() {
        let port = echo_server();
        let js = format!(
            "const ws = new WebSocket('ws://127.0.0.1:{port}/echo'); let n = 0;\
             setTimeout(() => console.log('timer'), 5000);\
             console.log('ctor', ws.readyState, ws.url, ws.binaryType, ws.bufferedAmount);\
             ws.onopen = (e) => {{ console.log('open', e.constructor.name, ws.readyState, JSON.stringify(ws.protocol));\
               ws.send('hi'); ws.send(new Uint8Array([1, 2, 3]).subarray(1)); console.log('buffered', ws.bufferedAmount); }};\
             ws.addEventListener('message', (e) => {{\
               const d = typeof e.data === 'string' ? e.data : e.data.constructor.name + e.data.size;\
               console.log('message', e.constructor.name, d, e.origin);\
               if (++n === 2) {{ ws.binaryType = 'arraybuffer'; ws.close(3001, 'done'); console.log('closing', ws.readyState); }} }});\
             ws.onerror = () => console.log('error');\
             ws.onclose = (e) => console.log('close', e.constructor.name, e.code, e.reason, e.wasClean, ws.readyState, ws.bufferedAmount);"
        );
        assert_eq!(
            run(&js),
            format!(
                "ctor 0 ws://127.0.0.1:{port}/echo blob 0\
                 |open Event 1 \"\"\
                 |buffered 4\
                 |message MessageEvent hi ws://127.0.0.1:{port}\
                 |message MessageEvent Blob2 ws://127.0.0.1:{port}\
                 |closing 2\
                 |close CloseEvent 3001 done true 3 0\
                 |timer"
            )
        );
    }

    /// A socket a timer opens is waited for too; `close()` without a code
    /// comes back as 1005.
    #[test]
    fn socket_opened_by_a_timer() {
        let port = echo_server();
        let js = format!(
            "setTimeout(() => {{ const ws = new WebSocket('ws://127.0.0.1:{port}/');\
               ws.onopen = () => {{ console.log('open'); ws.close(); }};\
               ws.onclose = (e) => console.log('close', e.code, e.wasClean); }}, 100);"
        );
        assert_eq!(run(&js), "open|close 1005 true");
    }

    #[test]
    fn constructor_and_close_validation() {
        let js = "const err = (f) => { try { f(); return 'ok'; } catch (e) { return e.name; } };\
                  console.log(['ftp://x/', 'ws://a b/', 'ws://x/#f', 'about:blank'].map((u) => err(() => new WebSocket(u))).join());\
                  console.log(new WebSocket('//127.0.0.1:1/p?q').url, new WebSocket('https://127.0.0.1:1/').url);\
                  console.log([[''], ['a', 'A'], ['a b'], ['\\u00e9']].map((p) => err(() => new WebSocket('ws://x/', p))).join());\
                  const ws = new WebSocket('ws://127.0.0.1:1/', ['a', 'b']);\
                  console.log(err(() => ws.send('x')), ws.protocol, ws.extensions);\
                  console.log([0, 999, 1001, 2999, 5000, NaN, 'x', 65536 + 1000].map((c) => err(() => ws.close(c))).join());\
                  console.log(err(() => ws.close(1000, 'x'.repeat(124))), err(() => ws.close(4999, '\\u00e9'.repeat(62))));\
                  ws.binaryType = 'nope'; console.log(ws.binaryType, WebSocket.CLOSING, ws.OPEN);\
                  console.log(err(() => ws.close(3000, '\\u00e9'.repeat(61))), ws.readyState);\
                  ws.onclose = (e) => console.log('close', e.code, e.wasClean);\
                  ws.onerror = (e) => console.log('error', e.type);";
        assert_eq!(
            run(js),
            "SyntaxError,SyntaxError,SyntaxError,SyntaxError\
             |ws://127.0.0.1:1/p?q wss://127.0.0.1:1/\
             |SyntaxError,SyntaxError,SyntaxError,SyntaxError\
             |InvalidStateError  \
             |InvalidAccessError,InvalidAccessError,InvalidAccessError,InvalidAccessError,InvalidAccessError,InvalidAccessError,InvalidAccessError,InvalidAccessError\
             |SyntaxError SyntaxError\
             |blob 2 1\
             |ok 2\
             |error error|close 1006 false"
        );
    }
}
