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

/// E150-M8: throws wherever a script of another origin can be called.
const LATER: &str = "(() => {
    const p = document.getElementById('p'), t = (s) => () => { throw Error('secret ' + s); };
    p.addEventListener('x', t('listener')); p.dispatchEvent(new Event('x'));
    const a = new AbortController(); a.signal.onabort = t('onabort');
    a.signal.addEventListener('abort', t('abort')); a.abort();
    new MutationObserver(t('mutation')).observe(p, { attributes: true }); p.title = 1;
    new ResizeObserver(t('resize')).observe(p); new IntersectionObserver(t('seen')).observe(p);
    queueMicrotask(t('microtask')); setTimeout(t('timer')); requestAnimationFrame(t('frame'));
    try { t('own')(); } catch (e) { reportError(e); }
    customElements.define('x-x', class extends HTMLElement { connectedCallback() { t('ce')(); } });
    document.body.append(document.createElement('x-x')); })()";

const RED: &str = "<svg xmlns='http://www.w3.org/2000/svg' width='40' height='40'>\
    <rect width='40' height='40' fill='red'/></svg>";

/// Scripts that make code, and that throw and reject with what is no error.
const MAKES: &str = "setTimeout(new Function('secret.a')); setTimeout('secret.b');\
    setTimeout(() => (0, eval)('secret.c')); setTimeout(() => eval('secret.d'));\
    setTimeout(() => { const f = eval('() => new Function(\"secret.e\")')(); setTimeout(f); });";
const VALUES: &str = "Promise.resolve().then(() => { throw 'secret1'; });\
    (async () => { throw 'secret2'; })(); (async () => { await 0; throw 'secret3'; })();\
    Promise.reject('secret4'); new Promise((_, no) => setTimeout(() => no('secret5')));\
    Promise.resolve().then(() => { throw 'secret6'; }).then(() => 1);";

/// What the documents of both origins share (`/kept`). `read(window)`: is it open? If
/// not, that is an error of this origin, and its safe members are closed as well.
const KEPT: &str = "\
    var secret = 'S', kept = {}, waits = [], seen = [];\
    const own = (o) => o.constructor.constructor('return origin')() === origin;\
    const read = (...all) => all.map((w) => {\
      for (const k of ['secret', 'document', 'eval', 'Object', 'localStorage'])\
        try { w[k]; return 'open'; }\
        catch (e) { if (e.name !== 'SecurityError' || !own(e)) return e.name; }\
      for (const k of ['parent', 'top', 'self', 'opener']) {\
        const v = w[k]; if (!v) continue;\
        try { if (v.origin !== origin) return k; } catch (e) { if (!own(e)) return k; } }\
      return own(w.postMessage) ? 'closed' : 'postMessage'; }).join();\
    onmessage = async ({ data, source }) => {\
      if (data.code) source.postMessage({ id: data.id, r: await (0, eval)(data.code) }, '*');\
      else if (data.id >= 0) waits[data.id](data.r); else seen.push(source); };\
    const ask = (w, code) => new Promise((r) => setTimeout(() => {\
      w.postMessage({ id: waits.push(r) - 1, code }, '*'); }));\
    const loaded = (f) => new Promise((r) => { f.onload = r; });\
    const frame = async (src, d = document) => { const f = d.createElement('iframe');\
      f.src = src; const p = loaded(f), at = d.createElement('div');\
      d.body.append(at); at.append(f); await p; return f; };";

/// How the document of the frame `f` leaves its place.
const LEAVE: &str = "\
    const LEAVE = { stays: () => 1, removed: (f) => f.remove(),\
      gone: (f) => { f.parentNode.textContent = ''; },\
      own: (f) => { f.src = '/kept?1'; return loaded(f); },\
      other: (f) => { f.src = 'X/kept?1'; return loaded(f); },\
      srcdoc: (f) => { f.srcdoc = 'x'; return loaded(f); },\
      again: (f) => { f.parentNode.append(f); return loaded(f); },\
      moved: async (f) => { const to = await frame('/kept');\
        to.contentDocument.body.append(f); return loaded(f); } };";

/// Every kind of callback, each with what it leaves for later (`/jobs`). `start(to)`: all
/// say their names to the windows `to`. `heard(origin, window)`: the names that did not
/// come from there; those that did not come at all; the errors this window was told of.
const JOBS: &str = "\
    let names = [], told, all; const got = new Map(), errors = [];\
    const watch = () => { addEventListener('error', (e) => errors.push(e.message));\
      addEventListener('unhandledrejection', (e) => errors.push(e.reason)); };\
    onmessage = ({ data, origin, source }) => {\
      if (typeof data === 'string')\
        got.set(data, (got.get(data) || []).concat([[origin, source]]));\
      if (data.start) start([parent, parent.frames[0]], true);\
      if (data.watch) watch();\
      if (data.names) names = data.names;\
      if (data.tell) source.postMessage({ told: heard(origin, source) }, '*');\
      if (data.told) told(data.told);\
      if (all && names.length && names.every((n) => got.has(n))) all(); };\
    const heard = (origin, window) => {\
      const bad = [...got].filter(([, l]) => l.some(([o, w]) => o !== origin || w !== window));\
      return [bad.map(([n]) => n), names.filter((n) => !got.has(n)), errors].join(';'); };\
    const start = (to, framed) => {\
      const say = (n) => to.forEach((w) => w.postMessage(n, '*'));\
      const all = (n) => { say(n); Promise.resolve().then(() => say(n + '.then'));\
        (async () => { await 0; await 0; say(n + '.await'); })();\
        queueMicrotask(() => say(n + '.microtask')); };\
      const on = {\
        script: (f) => f(), timeout: (f) => setTimeout(f),\
        interval: (f) => { const i = setInterval(() => { clearInterval(i); f(); }, 1); },\
        frame: (f) => requestAnimationFrame(f), idle: (f) => requestIdleCallback(f),\
        size: (f) => new ResizeObserver(f).observe(d),\
        sight: (f) => new IntersectionObserver(f).observe(d),\
        mutation: (f) => { new MutationObserver(f).observe(d, { attributes: true });\
          setTimeout(() => { d.title = 'x'; }); },\
        listener: (f) => { d.addEventListener('q', f);\
          setTimeout(() => d.dispatchEvent(new Event('q'))); },\
        port: (f) => { const c = new MessageChannel(); c.port1.onmessage = f;\
          c.port2.postMessage(1); },\
        channel: (f) => { new BroadcastChannel('c').onmessage = f;\
          new BroadcastChannel('c').postMessage(1); },\
        element: (f) => { customElements.define('x-x', class extends HTMLElement {\
            connectedCallback() { f(); } });\
          setTimeout(() => d.append(document.createElement('x-x'))); },\
        iterator: async (f) => { const g = async function* () { await 0; yield 1; };\
          for await (const x of g()) f(); },\
        reader: (f) => { const r = new FileReader(); r.onload = f;\
          r.readAsText(new Blob(['x'])); },\
        fetch: (f) => fetch('/kept').then((r) => r.text()).then(f),\
        xhr: (f) => { const x = new XMLHttpRequest(); x.open('GET', '/kept');\
          x.onload = f; x.send(); },\
        image: (f) => { new Image().onerror = f; const i = new Image(); i.onerror = f;\
          i.src = '/kept'; d.append(i); },\
        finished: (f) => d.animate({ opacity: [0, 1] }, 20).finished.then(f),\
        finish: (f) => { d.animate({ opacity: [0, 1] }, 20).onfinish = f; },\
        fonts: (f) => document.fonts.ready.then(f),\
        module: async (f) => { window.ready = f; const type = 'text/javascript';\
          const url = URL.createObjectURL(new Blob(['await 0; ready(1)'], { type }));\
          await import(url); import(url).then(f); },\
        error: (f) => { addEventListener('error', f, { once: true });\
          setTimeout(() => queueMicrotask(() => { throw Error('text'); })); },\
        rejection: (f) => { addEventListener('unhandledrejection', f, { once: true });\
          setTimeout(() => Promise.reject('reason')); },\
      };\
      if (framed) {\
        on.resize = (f) => addEventListener('resize', f, { once: true });\
        on.other = (f) => { new Promise((r) => { window.settle = r; }).then(f); };\
        const by = parent.frames[2]; by.setTimeout(() => settle(), 5); }\
      for (const n in on) { const f = all.bind(null, n); on[n](f);\
        names.push(n, n + '.then', n + '.await', n + '.microtask'); }\
      to.forEach((w) => w.postMessage({ names }, '*')); };";

/// The other origin. `/to?U` goes to `U`, with CORS as `/cto?U`.
fn other() -> Server {
    serve(|path| match path.split_once('?') {
        Some(("/kept", _)) => kept_page(),
        Some(("/to", to)) => (302, vec![format!("Location: {to}")], String::new()),
        Some(("/cto", to)) => (302, vec![format!("Location: {to}"), h(ANY)], String::new()),
        _ if path == "/kept" => kept_page(),
        _ if path == "/jobs" => jobs_page(),
        _ if path == "/cors" => (200, vec![h(ANY), h("Set-Cookie: s=1")], h("shared")),
        _ if path == "/events" => {
            (200, vec![h(ANY), h("Content-Type: text/event-stream")], h("data: 1\n\n"))
        }
        _ if path == "/throws.js" => {
            (200, vec![], h("window.f=()=>secret.x;throw Error('secret')"))
        }
        _ if path == "/later.js" => (200, vec![], h(LATER)),
        _ if path == "/cors.js" => (200, vec![h(ANY)], h("throw Error('shared')")),
        _ if path == "/frame" => {
            let html = h("Content-Type: text/html");
            (200, vec![html], h("<script>parent.postMessage(1, '*')</script>"))
        }
        _ if path == "/makes.js" => (200, vec![], h(MAKES)),
        _ if path == "/values.js" => (200, vec![], h(VALUES)),
        _ if path == "/both.js" => (200, vec![h(ANY)], h("throw Error('shared')")),
        _ if path == "/a.js" => (200, vec![], h("window.ran=1")),
        _ if path == "/calls.js" => (200, vec![], h("own('data')")),
        _ if path == "/red.svg" || path == "/shared.svg" => {
            let cors = (path == "/shared.svg").then(|| h(ANY));
            let headers = cors.into_iter().chain([h("Content-Type: image/svg+xml")]).collect();
            (200, headers, h(RED))
        }
        _ if path == "/a.css" => (200, vec![h("Content-Type: text/css")], h("a{}")),
        _ => (200, vec![], h("secret")),
    })
}

fn kept_page() -> Answer {
    (200, vec![h("Content-Type: text/html")], format!("<body><script>{KEPT}</script>"))
}

fn jobs_page() -> Answer {
    let html = format!("<body><div id=d>d</div><script>{JOBS}</script>");
    (200, vec![h("Content-Type: text/html")], html)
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
        Some(("/kept", _)) => kept_page(),
        Some(("/to", to)) => (307, vec![format!("Location: {to}")], String::new()),
        _ if path == "/p" => {
            let csp = csp.map(|c| format!("Content-Security-Policy: {c}"));
            let headers = csp.into_iter().chain([h("Content-Type: text/html")]).collect();
            (200, headers, page.clone())
        }
        _ if path == "/kept" => kept_page(),
        _ if path == "/jobs" => jobs_page(),
        _ if path == "/in" => (200, vec![h("Content-Type: text/html")], h(FRAME)),
        _ if path == "/lib.js" => (200, vec![], h(LIB)),
        _ if path == "/a.js" => (200, vec![], h("window.ran=1")),
        _ => (200, vec![h("Set-Cookie: s=1; SameSite=Lax")], h("own")),
    });
    render_url(&Url::parse(&format!("{}/p", own.base)).unwrap(), 300.0).unwrap();
    (saw(&own, &x), own, x)
}

/// What a page told `own` in the end.
fn saw(own: &Server, x: &Server) -> Vec<String> {
    let saw = own.seen("GET /done?");
    let saw = saw.last().unwrap_or_else(|| panic!("no end: {:?} {:?}", own.seen(""), x.seen("")));
    let saw = saw.split(' ').nth(1).unwrap();
    // Decoded as a form field, where a `+` would be a space.
    let saw = saw.replacen('?', "?k=", 1).replace('+', "%2B");
    let saw = Url::parse(&format!("http://h{saw}")).unwrap();
    let saw = saw.query_pairs().next().unwrap().1.into_owned();
    saw.split(' ').map(h).collect()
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

/// E150-M8: what callbacks of a script of another origin throw says nothing, whoever
/// calls them.
#[test]
fn errors_of_callbacks_of_another_origin_are_muted() {
    let page = "<p id=p>text</p><script src=/lib.js></script><script>\
         addEventListener('error', (e) => done.push([e.message.replace(' ', '_'), \
           e.filename, e.lineno, e.error].join('|')));\
         </script><script src=X/later.js></script><script>setTimeout(end, 300)</script>";
    let (saw, _, _) = run(None, page);
    assert_eq!(saw, vec!["Script_error.||0|"; 11]);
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

/// A folder with the script `l.js`, which says `ran` to the page, and `p.html`.
fn folder(name: &str, page: &str) -> (std::path::PathBuf, String) {
    let dir = std::env::temp_dir().join(format!("starfish-e145-{name}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let says = "(self.top || self).postMessage('ran', self.top ? '*' : [])";
    std::fs::write(dir.join("l.js"), says).unwrap();
    std::fs::write(dir.join("f.html"), "<script src=l.js></script>").unwrap();
    std::fs::write(dir.join("red.svg"), RED).unwrap();
    std::fs::write(dir.join("p.html"), page).unwrap();
    let base = Url::from_directory_path(&dir).unwrap().to_string();
    (dir, base)
}

#[test]
fn only_what_is_a_file_or_made_by_one_loads_files() {
    let (_, dir) = folder("web", "");
    let script = "\
        let ran = []; onmessage = (e) => ran.push(e.data);\
        const frame = (at) => { const f = document.createElement('iframe');\
          for (const k in at) f.setAttribute(k, at[k]); document.body.append(f); };\
        const code = '<script src=DIRl.js><\\/script>';\
        frame({ src: 'data:text/html,' + code }); frame({ srcdoc: code });\
        frame({ srcdoc: code, sandbox: 'allow-scripts' });\
        frame({ src: URL.createObjectURL(new Blob([code], { type: 'text/html' })) });\
        const worker = new Worker('data:text/javascript,' + encodeURIComponent(\
          \"try { importScripts('DIRl.js'); } catch (e) { postMessage(e.name); }\"));\
        await new Promise((r) => { worker.onmessage = (e) => { ran.push(e.data); setTimeout(r, 200) } });\
        done.push('ran=' + ran)"
        .replace("DIR", &dir);
    let page = format!("<body>{}", page(&script));
    assert_eq!(run(None, &page).0, ["ran=NetworkError"]);
    // A page without scripts, whose frames resolve against a folder.
    let base = format!("<base href='{dir}'>");
    let shows = |frame: &str| {
        let own = serve({
            let page = format!("{base}<iframe srcdoc=\"{frame}\"></iframe>");
            move |_| (200, vec![h("Content-Type: text/html")], page.clone())
        });
        render_url(&Url::parse(&own.base).unwrap(), 300.0).unwrap()
    };
    assert_eq!(shows("<img src=red.svg>"), shows("<img src=missing.svg>"));
}

#[test]
fn a_page_that_is_a_file_loads_its_files() {
    let own = serve(|_| (200, vec![], String::new()));
    let x = other();
    let page = format!(
        "<body><script>let ran = 0; onmessage = () => {{ ran++; }};\
         const w = (u) => {{ new Worker(u).onmessage = () => {{ ran++; }}; }};\
         w('l.js'); w(URL.createObjectURL(new Blob([\
           'importScripts(\"' + new URL('l.js', location) + '\")'])));\
         const f = document.createElement('iframe'); f.src = URL.createObjectURL(\
           new Blob(['<script src=' + new URL('l.js', location) + '><\\/script>'],\
             {{ type: 'text/html' }})); document.body.append(f);\
         setTimeout(() => {{ new Image().src = '{}/done?' + ran; }}, 1000);</script>\
         <iframe src=f.html></iframe><iframe srcdoc='<script src=l.js></script>'></iframe>\
         <iframe src=f.html sandbox=allow-scripts></iframe><script src=l.js></script>",
        own.base
    );
    let (dir, _) = folder("local", &page);
    render_url(&Url::from_file_path(dir.join("p.html")).unwrap(), 300.0).unwrap();
    assert_eq!(saw(&own, &x), ["7"]);
    // Its frame too, when the page has no scripts.
    let draws = |img: &str| {
        let (dir, _) = folder("still", &format!("<iframe srcdoc=\"<img src={img}>\"></iframe>"));
        render_url(&Url::from_file_path(dir.join("p.html")).unwrap(), 300.0).unwrap()
    };
    assert_ne!(draws("red.svg"), draws("missing.svg"));
}

#[test]
fn an_error_is_of_the_script_that_threw_it() {
    let page = "<script src=/lib.js></script><script>\
        onerror = (m) => { done.push(m.replace(/ /g, '_')); return true; };\
        function own(data) { throw new Error('mine'); }</script>\
        <script src=X/calls.js></script><script>setTimeout(end)</script>";
    assert_eq!(run(None, page).0, ["Uncaught_Error:_mine"]);
}

/// Listeners that say what the page is told of errors, then `body`.
fn told(body: &str) -> Vec<String> {
    let page = format!(
        "<script src=/lib.js></script><script>\
         onerror = (m) => {{ done.push(m.replace(/ /g, '_')); return true; }};\
         onunhandledrejection = (e) => done.push('rejection=' + e.reason);</script>{body}\
         <script>setTimeout(end, 50)</script>"
    );
    run(None, &page).0
}

#[test]
fn an_error_in_code_a_script_made_is_the_script_s() {
    assert_eq!(told("<script src=X/makes.js></script>"), ["Script_error."; 5]);
    let own = told("<script>setTimeout(() => (0, eval)('throw Error(1)'))</script>");
    assert_eq!(own, ["Uncaught_Error:_1"]);
}

#[test]
fn each_load_of_a_script_says_if_it_is_readable() {
    let plain = "<script src=X/both.js></script>";
    let cors = "<script crossorigin src=X/both.js></script>";
    let shared = "Uncaught_Error:_shared";
    assert_eq!(told(&format!("{plain}{cors}{plain}")), ["Script_error.", shared, "Script_error."]);
}

#[test]
fn a_rejection_of_another_origin_s_script_is_not_told() {
    let body = "<script src=X/values.js></script><script>setTimeout(() => {\
        Promise.reject('own1'); Promise.resolve().then(() => { throw 'own2'; }); }, 20)</script>";
    assert_eq!(told(body), ["rejection=own1", "rejection=own2"]);
}

#[test]
fn a_worker_s_policy_covers_eval() {
    let page = page(
        "const url = (s) => URL.createObjectURL(new Blob([s]));\
         const lib = url('self.got = 1');\
         const w = new Worker(url(`let r; try { r = eval('1') } catch (e) { r = e.name }\
           importScripts('` + lib + `'); let n;\
           try { n = Function('return 1')() } catch (e) { n = e.name }\
           postMessage(r + '_' + got + '_' + n)`));\
         done.push(await new Promise((r) => { w.onmessage = (e) => r(e.data); w.onerror = r; }))",
    );
    let csp = "script-src 'self' 'unsafe-inline' blob:";
    assert_eq!(run(Some(csp), &page).0, ["EvalError_1_EvalError"]);
    assert_eq!(run(None, &page).0, ["1_1_1"]);
}

#[test]
fn a_message_says_who_sent_it_and_opens_no_window() {
    let page = "<script src=/lib.js></script><script>\
        Symbol.for = () => 'forged'; window.forged = undefined;\
        onmessage = (e) => { let to;\
          try { to = typeof e.source.document; } catch (e) { to = e.name; }\
          done.push(e.origin + '_' + to); if (done.length === 2) end(); };\
        postMessage(1, '*');</script><iframe src=X/frame></iframe>";
    let (saw, own, x) = run(None, page);
    assert_eq!(saw, [format!("{}_object", own.base), format!("{}_SecurityError", x.base)]);
}

/// `script` (it makes `f` and returns what to ask for after that) says the same for each
/// way the document of `f` leaves: `want`, `but` for some. (E167-M1: a window that was
/// kept shows the next document, which may be of the origin that asks.)
fn after_leaving(script: &str, want: &str, but: &[(&str, &str)]) {
    let page = format!(
        "<body><script src=/lib.js></script><script>{KEPT}{LEAVE}</script><script>\
         const run = async (leave) => {{ {script} }};\
         (async () => {{ for (const way in LEAVE) {{ document.body.textContent = '';\
           seen.length = 0; await T(way, () => run(LEAVE[way])); }} end(); }})()</script>"
    );
    let ways = ["stays", "removed", "gone", "own", "other", "srcdoc", "again", "moved"];
    let want = ways.map(|way| {
        let own = but.iter().find(|(name, _)| *name == way);
        format!("{way}={}", own.map_or(want, |(_, own)| own))
    });
    assert_eq!(run(None, &page).0, want);
}

#[test]
fn a_page_reads_no_window_of_another_origin_it_kept() {
    let script = "const f = await frame('X/kept'), w = f.contentWindow, i = frames[0];\
        const { location: l, parent: p } = w;\
        await ask(w, \"parent.postMessage(1, '*')\"); w.postMessage(1, '*');\
        w.postMessage({ code: \"for (const n of [2, 3]) parent.postMessage(n, '*')\" }, '*');\
        while (seen.length < 2) await new Promise((r) => setTimeout(r));\
        await leave(f); await new Promise((r) => setTimeout(r, 5));\
        let at; try { at = l.href; } catch (e) { at = e.name; }\
        return [read(w, i, seen[0], seen.at(-1)), at, p === self].join()";
    let next = "open,open,open,open,SecurityError,true";
    let but = [("own", next), ("srcdoc", next)];
    after_leaving(script, "closed,closed,closed,closed,SecurityError,true", &but);
}

#[test]
fn a_frame_reads_no_page_of_another_origin_it_kept() {
    // `by`: a frame of the same origin that stays, and has the window of `f`.
    let script = "const by = (await frame('X/kept')).contentWindow;\
        const f = await frame('/kept'), d = f.contentDocument;\
        await frame('X/kept', d);\
        await ask(by, `kept.f = parent.frames[1][0]; kept.p = kept.f.parent;\
          kept.look = kept.f.eval('() => read(parent, top, parent.parent)'); 1`);\
        await leave(f);\
        return ask(by, '[kept.look(), kept.f.eval(\"read(parent)\"), kept.f.secret].join()')";
    // The next document is of the frame's origin, not of the page's.
    let but = [("other", "open,closed,closed,open,S")];
    after_leaving(script, "closed,closed,closed,closed,S", &but);
}

#[test]
fn a_frame_reads_no_frame_of_another_origin_it_kept() {
    let script = "const by = (await frame('X/kept')).contentWindow;\
        const f = await frame('/kept'), y = f.contentWindow;\
        await ask(by, 'kept.y = parent.frames[1]; 1');\
        await ask(y, \"parent.frames[0].postMessage(1, '*')\");\
        await leave(f); y.eval(\"kept.by = parent.frames[0]\");\
        return [read(y.kept.by), y.secret,\
          await ask(by, '[seen.length, read(kept.y, seen[0], kept.y.parent)].join()')].join()";
    let but = [("other", "SecurityError"), ("srcdoc", "ReferenceError")];
    after_leaving(script, "closed,S,1,closed,closed,closed", &but);
}

#[test]
fn nested_frames_that_left_are_read_by_their_own_origin_only() {
    let script = "const f = await frame('/kept'), m = f.contentWindow;\
        const inner = await frame('X/kept', m.document), n = m.frames[0];\
        const old = m.document, opened = old.createElement('p'); if (n !== m[0]) return 'other';\
        await leave(f); old.body.append(opened);\
        const g = await frame('X/kept'), a = g.contentWindow;\
        await ask(a, \"frame('\" + origin + \"/kept?2').then(() => 1)\");\
        const b = a[0], up = b.eval('() => read(parent, parent.parent.frames[0])');\
        b.eval('kept.up = parent');  await leave(g);\
        old.open(); old.write('<p>'); old.close();\
        return [read(n, a, b.kept.up), b.eval('read(kept.up)'), b.secret, typeof b.document.body,\
          read(m), opened.isConnected].join()";
    let next = "closed,open,open,open,S,object,open,false";
    let but = [("own", next), ("srcdoc", next), ("other", "closed,closed,closed,closed,S,object,closed,false")];
    after_leaving(script, "closed,closed,closed,closed,S,object,open,false", &but);
}

/// What `script` saw in a page with a frame of its own origin and two of another.
fn jobs(script: &str) -> Vec<String> {
    let page = format!(
        "<body><script src=/lib.js></script><div id=d>d</div><script>{JOBS}\
         const wait = (ms) => new Promise((r) => setTimeout(r, ms));\
         </script><iframe src=/jobs></iframe><iframe id=x src=X/jobs></iframe>\
         <iframe src=X/jobs></iframe><script>onload = async () => {{ {script}; end(); }}</script>"
    );
    run(None, &page).0
}

#[test]
fn what_a_frame_does_later_is_the_frame_s() {
    let saw = jobs(
        "const v = frames[0], from = new URL(x.src).origin;\
         watch(); v.eval('watch()'); x.contentWindow.postMessage({ start: 1 }, '*');\
         await wait(60); x.style.width = '200px'; await new Promise((r) => { all = r; });\
         await wait(50); done.push(heard(from, x.contentWindow));\
         done.push(v.eval('heard')(from, v.eval('got.get(\"script\")[0][1]')))",
    );
    assert_eq!(saw, [";;", ";;"]);
}

#[test]
fn what_a_page_does_later_is_the_page_s() {
    let saw = jobs(
        "x.contentWindow.postMessage({ watch: 1 }, '*'); start([x.contentWindow]);\
         await wait(900); const said = new Promise((r) => { told = r; });\
         x.contentWindow.postMessage({ tell: 1 }, '*'); done.push(await said)",
    );
    assert_eq!(saw, [";;"]);
}

#[test]
fn an_image_that_was_refused_is_not_painted() {
    let x = other();
    let shows = |img: &str| {
        let page = img.replace("X/", &format!("{}/", x.base));
        let own = serve(move |_| (200, vec![h("Content-Type: text/html")], page.clone()));
        render_url(&Url::parse(&own.base).unwrap(), 300.0).unwrap()
    };
    let broken = shows("<img src=X/none>");
    let red = shows("<img src=X/red.svg>");
    assert_ne!(red, broken);
    assert_eq!(shows("<img crossorigin src=X/red.svg>"), broken);
    assert_eq!(shows("<img crossorigin src=X/shared.svg>"), red);
    // One of two elements.
    let both = |a: &str, b: &str| shows(&format!("<p><img src=X/{a}><p><img {b}>"));
    let refused = both("red.svg", "crossorigin src=X/red.svg");
    assert_eq!(refused, both("red.svg", "src=X/none"));
    // With scripts there, too.
    let page = "<script>1</script><img crossorigin src=X/red.svg>";
    assert_eq!(shows(page), broken);
}

#[test]
fn a_form_sent_to_a_frame_asks_the_policy_on_each_redirect() {
    let page = "<script src=/lib.js></script><iframe name=f></iframe>\
        <form method=post target=f action='/to?X/form'><input name=a value=1></form><script>\
        addEventListener('securitypolicyviolation', (e) => done.push(e.violatedDirective));\
        document.forms[0].submit(); setTimeout(end, 100);</script>";
    let (saw, _, x) = run(Some("frame-src 'self'"), page);
    assert_eq!(saw, ["frame-src"]);
    assert!(x.seen("").is_empty(), "{:?}", x.seen(""));
    assert_eq!(run(None, page).2.seen("POST /form").len(), 1);
}

/// E212-M3: lines go beside the pixels of an image only if its origin lets the page know them.
#[test]
fn shapes_are_of_images_the_page_may_read() {
    // Where the line after a float starts: beside its content, or its margin.
    let starts = |image: &str| {
        let x = other();
        let body = format!(
            "<style>*{{margin:0}} i{{float:left;width:60px;height:60px;margin-right:40px;shape-outside:{image}}}\
             b{{display:inline-block;width:20px;height:20px;background:#0f0}}</style><i></i><b></b>"
        );
        let page = body.replace("X/", &format!("{}/", x.base));
        let own = serve(move |path| match path {
            "/p" => (200, vec![h("Content-Type: text/html")], page.clone()),
            _ => (200, vec![h("Content-Type: image/svg+xml")], h(RED)),
        });
        let drawn = render_url(&Url::parse(&format!("{}/p", own.base)).unwrap(), 300.0).unwrap();
        (0..300).find(|&at| drawn.pixel(at, 5).is_some_and(|p| (p.red(), p.green()) == (0, 255))).unwrap()
    };
    assert_eq!(starts("linear-gradient(red, red)"), 60);
    assert_eq!(starts("url(/own.svg)"), 60);
    assert_eq!(starts("url(X/shared.svg)"), 60);
    assert_eq!(starts("url(X/red.svg)"), 100);
}
