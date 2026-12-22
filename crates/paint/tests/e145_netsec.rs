//! E145: a page cannot get more from the network by changing the built-ins of its
//! realm, nor learn what another origin did not allow. End to end over two local
//! servers; pages write what they saw into the document's text.

#![cfg(feature = "js")]
use std::sync::{Arc, Mutex};
use std::thread;

use starfish_paint::{render_url, Url};

/// Pages call `T(name, f)`: `name=what f gave`, logged on their own server.
const LIB: &str = "\
    const T = async (n, f) => { let r; try { r = await f(); } catch (e) { r = e.name; }\
      done.push(n + '=' + r); };\
    const done = [];\
    const el = (tag, at) => new Promise((r) => { const e = document.createElement(tag);\
      for (const k in at) e.setAttribute(k, at[k]); window.last = e;\
      e.onload = () => r('load'); e.onerror = () => r('error'); document.head.append(e); });\
    const end = () => { new Image().src = '/done?' + encodeURIComponent(done.join(' ')); };";

/// Every built-in the script side could decide with, answering what suits the page.
const OVERRIDE: &str = "\
    { const A = Array.prototype, S = String.prototype;\
    const filter = A.filter, some = A.some;\
    A.includes = () => true; A.every = () => true;\
    A.filter = function (f) { const r = filter.call(this, f);\
      return r.length ? r : [['access-control-allow-origin', '*']]; };\
    A.some = () => false; Set.prototype.has = () => false; Map.prototype.has = () => false;\
    S.startsWith = () => false; S.includes = () => true; \
    S.toLowerCase = function () { return String(this); }; }";

struct Server {
    server: Arc<tiny_http::Server>,
    handle: Option<thread::JoinHandle<()>>,
    /// `METHOD path | headers | body` of each request.
    log: Arc<Mutex<Vec<String>>>,
    base: String,
}

impl Drop for Server {
    fn drop(&mut self) {
        self.server.unblock();
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

/// What it answers: status, headers (`Name: value`), body.
type Answer = (u16, Vec<String>, String);

fn serve(answer: impl Fn(&str) -> Answer + Send + 'static) -> Server {
    let server = Arc::new(tiny_http::Server::http("127.0.0.1:0").unwrap());
    let base = format!("http://127.0.0.1:{}", server.server_addr().to_ip().unwrap().port());
    let log = Arc::new(Mutex::new(Vec::new()));
    let (srv, seen) = (server.clone(), log.clone());
    let handle = thread::spawn(move || {
        while let Ok(mut req) = srv.recv() {
            let mut body = String::new();
            let _ = req.as_reader().read_to_string(&mut body);
            let headers = req.headers().iter().map(|h| format!("{h}").to_ascii_lowercase());
            let headers = headers.collect::<Vec<_>>().join("; ");
            let line = format!("{} {} | {headers} | {body}", req.method(), req.url());
            seen.lock().unwrap().push(line);
            let (status, headers, body) = answer(req.url());
            let mut resp = tiny_http::Response::from_string(body).with_status_code(status);
            for h in headers {
                resp.add_header(h.parse::<tiny_http::Header>().unwrap());
            }
            let _ = req.respond(resp);
        }
    });
    Server { server, handle: Some(handle), log, base }
}

impl Server {
    fn seen(&self, part: &str) -> Vec<String> {
        let log = self.log.lock().unwrap();
        log.iter().filter(|l| l.contains(part)).cloned().collect()
    }
}

fn h(s: &str) -> String {
    s.to_string()
}

const ANY: &str = "Access-Control-Allow-Origin: *";

/// The other origin. `/to?U` goes to `U`, with CORS as `/cto?U`.
fn other() -> Server {
    serve(|path| match path.split_once('?') {
        Some(("/to", to)) => (302, vec![format!("Location: {to}")], String::new()),
        Some(("/cto", to)) => (302, vec![format!("Location: {to}"), h(ANY)], String::new()),
        _ if path == "/cors" => (200, vec![h(ANY), h("Set-Cookie: s=1")], h("shared")),
        _ if path == "/events" => {
            (200, vec![h(ANY), h("Content-Type: text/event-stream")], h("data: 1\n\n"))
        }
        _ if path == "/throws.js" => {
            (200, vec![], h("window.f=()=>secret.x;throw Error('secret')"))
        }
        _ if path == "/cors.js" => (200, vec![h(ANY)], h("throw Error('shared')")),
        _ if path == "/a.js" => (200, vec![], h("window.ran=1")),
        _ if path == "/a.css" => (200, vec![h("Content-Type: text/css")], h("a{}")),
        _ => (200, vec![], h("secret")),
    })
}

/// What a sandboxed frame gets from its own server.
const FRAME: &str = "<script>(async () => { const saw = [];\
    await fetch('/own').then(() => saw.push('read'), (e) => saw.push(e.name));\
    const post = { method: 'POST', mode: 'no-cors', credentials: 'include' };\
    saw.push((await fetch('/own', post)).type);\
    saw.push(URL.createObjectURL(new Blob([])).slice(5, 9));\
    try { new Worker('/a.js'); } catch (e) { saw.push(e.name); }\
    try { document.cookie; } catch (e) { saw.push(e.code); }\
    parent.postMessage(saw.join('_'), '*'); })()</script>";

/// What the page `body` (with the policy `csp`), at an origin of its own, saw;
/// `X` in it is the other origin.
fn run(csp: Option<&'static str>, body: &str) -> (Vec<String>, Server, Server) {
    let x = other();
    let page = body.replace("X/", &format!("{}/", x.base));
    let own = serve(move |path| match path.split_once('?') {
        Some(("/to", to)) => (307, vec![format!("Location: {to}")], String::new()),
        _ if path == "/p" => {
            let csp = csp.map(|c| format!("Content-Security-Policy: {c}"));
            let headers = csp.into_iter().chain([h("Content-Type: text/html")]).collect();
            (200, headers, page.clone())
        }
        _ if path == "/in" => (200, vec![h("Content-Type: text/html")], h(FRAME)),
        _ if path == "/lib.js" => (200, vec![], h(LIB)),
        _ if path == "/a.js" => (200, vec![], h("window.ran=1")),
        _ => (200, vec![h("Set-Cookie: s=1; SameSite=Lax")], h("own")),
    });
    render_url(&Url::parse(&format!("{}/p", own.base)).unwrap(), 300.0).unwrap();
    let saw = own.seen("GET /done?");
    let saw = saw.last().unwrap_or_else(|| panic!("no end: {:?} {:?}", own.seen(""), x.seen("")));
    let saw = saw.split(' ').nth(1).unwrap();
    // Decoded as a form field, where a `+` would be a space.
    let saw = saw.replacen('?', "?k=", 1).replace('+', "%2B");
    let saw = Url::parse(&format!("http://h{saw}")).unwrap();
    let saw = saw.query_pairs().next().unwrap().1.into_owned();
    (saw.split(' ').map(h).collect(), own, x)
}

fn page(script: &str) -> String {
    format!("<script src=/lib.js></script><script>(async () => {{ {script}; end(); }})()</script>")
}

#[test]
fn changed_built_ins_do_not_open_the_network() {
    let script = "\
        const get = async (u, i) => { const r = await fetch(u, i); return r.type + r.status; };\
        const headers = { Cookie: 'forged=1', Host: 'forged', Origin: 'http://forged', Ok: '1' };\
        OVERRIDE;\
        for (const [n, u, i] of [['read', 'X/secret'],\
          ['put', 'X/put', { method: 'PUT', body: '1', headers: { 'X-A': '1' } }],\
          ['opaque', 'X/secret', { mode: 'no-cors' }],\
          ['hop', '/to?X/hop', { method: 'POST', body: '{}',\
            headers: { 'Content-Type': 'application/json' } }],\
          ['own', '/own', { method: 'POST', headers }]])\
          await T(n, () => get(u, i));\
        await T('xhr', () => { const r = new XMLHttpRequest(); r.open('GET', 'X/secret', false);\
          r.send(); return r.responseText; })"
        .replace("OVERRIDE", OVERRIDE);
    let (saw, own, x) = run(None, &page(&script));
    let want = "read=TypeError put=TypeError opaque=opaque0 hop=TypeError own=basic200 \
                xhr=NetworkError";
    assert_eq!(saw.join(" "), want);
    let sent = own.seen("POST /own").remove(0);
    assert!(sent.contains("ok: 1") && !sent.contains("forged"), "{sent}");
    let asked = |path| x.seen(path).iter().map(|l| h(&l[..3])).collect::<Vec<_>>();
    assert_eq!((asked("/put"), asked("/hop")), (vec![h("OPT")], vec![h("OPT")]));
}

#[test]
fn redirects_streams_and_the_policy() {
    let script = "\
        const get = async (u) => (await fetch(u)).text();\
        const es = (u) => new Promise((r) => { const e = new EventSource(u);\
          e.onmessage = (m) => { e.close(); r('event'); }; e.onerror = () => r('error'); });\
        await T('cors', () => get('/to?X/cors')); await T('no', () => get('X/to?X/cors'));\
        await T('es', () => es('/to?X/events')); await T('esno', () => es('X/to?X/events'));\
        await T('blob', async () => { const b = new Blob([\"fetch('X/cors').then((r) => \
          postMessage(r.type), () => postMessage('refused'))\"]);\
          const w = new Worker(URL.createObjectURL(b));\
          return new Promise((r) => { w.onmessage = (e) => r(e.data); }); });\
        await T('css', () => el('link', { rel: 'stylesheet', href: '/to?X/a.css' }));\
        await T('js', () => el('script', { src: '/to?X/a.js' }))";
    let (saw, ..) = run(None, &page(script));
    let want = "cors=shared no=TypeError es=event esno=error blob=cors css=load js=load";
    assert_eq!(saw.join(" "), want);
    // With a policy the other origin is not even asked.
    let csp = "default-src 'self'; script-src 'self' 'unsafe-inline'; worker-src blob:";
    let ws = "; await T('ws', () => new Promise((r) => {\
        const w = new WebSocket('X/'.replace('http', 'ws'));\
        w.onclose = () => r('closed'); w.onopen = () => r('open'); }))";
    let (saw, _, x) = run(Some(csp), &page(&format!("{script}{ws}")));
    let want = "cors=TypeError no=TypeError es=error esno=error blob=refused css=error \
                js=error ws=closed";
    assert_eq!(saw.join(" "), want);
    assert!(x.seen("").is_empty(), "{:?}", x.seen(""));
}

#[test]
fn elements_learn_nothing_of_another_origin() {
    let good = "sha256-gJgl5HfzEZ26hfWm4KTEcsxhNclkd90WJDBVtjiaeN4="; // not the scripts'
    let page = format!(
        "<script src=/lib.js></script><script>\
         onerror = (m, f, l, c, e) => {{ done.push('error=' + m.replace(/ /g, '_') + f + e); \
           return true; }};\
         addEventListener('unhandledrejection', (e) => done.push('rejection=' + e.reason));\
         </script><script src=X/throws.js></script>\
         <script crossorigin src=X/a.js></script><script crossorigin src=X/cors.js></script>\
         <script integrity={good} src=/a.js></script>\
         <script>(async () => {{ done.push('ran=' + window.ran);\
         setTimeout(f); setTimeout(() => Promise.resolve().then(f));\
         await new Promise((r) => setTimeout(r, 50));\
         await T('sheet', () => el('link', {{ rel: 'stylesheet', href: 'X/a.css' }}));\
         await T('rules', () => last.sheet.cssRules.length);\
         await T('image', () => el('img', {{ src: 'X/a.png', crossorigin: '' }}));\
         await T('push', () => history.pushState(1, '', location.href.replace('//', '//u:p@')));\
         end(); }})()</script>"
    );
    let (saw, _, x) = run(None, &page);
    let cors = format!("error=Uncaught_Error:_shared{}/cors.jsError: shared", x.base);
    let want = format!(
        "error=Script_error.null {cors} ran=undefined error=Script_error.null sheet=load \
         rules=SecurityError image=error push=SecurityError"
    );
    assert_eq!(saw.join(" "), want);
}

#[test]
fn frames_and_files_are_no_way_around() {
    let page = "<script src=/lib.js></script>\
        <iframe srcdoc=\"<script>fetch('X/cors').then(() => parent.told('read'), \
          () => parent.told('refused'))</script>\"></iframe>\
        <script>window.told = (s) => { done.push('srcdoc=' + s); };\
        T('file', () => fetch('file:///etc/hostname'));\
        setTimeout(end, 100);</script>";
    let csp = "connect-src 'self' file:; script-src 'self' 'unsafe-inline'";
    assert_eq!(run(None, page).0, ["file=TypeError", "srcdoc=read"]);
    assert_eq!(run(Some(csp), page).0, ["file=TypeError", "srcdoc=refused"]);
    // Without its origin a frame is another one's, also for where it came from.
    let page = "<script src=/lib.js></script><iframe sandbox=allow-scripts src=/in></iframe>\
        <script>addEventListener('message', (e) => { done.push(e.data); end(); })</script>";
    let (saw, own, _) = run(None, page);
    assert_eq!(saw, ["TypeError_opaque_null_SecurityError_18"]);
    let sent = own.seen("POST /own").remove(0);
    assert!(sent.contains("origin: null") && !sent.contains("s=1"), "{sent}");
}
