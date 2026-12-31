//! E147: pages with ES modules, from a local server: what they log, and what the
//! server was asked for.

use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use starfish_js::{run_scripts, ScriptOutcome};
use starfish_net::{CachingLoader, RouterLoader, Url};

/// `(path, headers beside the type, body)`. The type is by the extension unless a
/// `Content-Type` is given; a `Location` makes a redirect.
type File = (&'static str, &'static str, String);

struct Site {
    port: u16,
    /// `path origin`, as they came in.
    asked: Arc<Mutex<Vec<String>>>,
    /// The path without its folder, `Referer` and `Accept` of each request.
    heads: Arc<Mutex<Vec<String>>>,
}

impl Site {
    /// `files(own origin, another origin)`; both are this server.
    fn new(files: impl FnOnce(&str, &str) -> Vec<File>) -> Site {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let (own, other) =
            (format!("http://127.0.0.1:{port}"), format!("http://localhost:{port}"));
        let files = files(&own, &other);
        let asked = Arc::new(Mutex::new(Vec::new()));
        let log = asked.clone();
        let heads: Arc<Mutex<Vec<String>>> = Arc::default();
        let heads_log = heads.clone();
        std::thread::spawn(move || {
            let mut seen = std::collections::HashSet::new();
            for stream in listener.incoming().flatten() {
                let mut lines = BufReader::new(&stream).lines().map_while(Result::ok);
                let path = lines.next().unwrap_or_default();
                let path = path.split(' ').nth(1).unwrap_or_default().to_string();
                let head: Vec<String> = lines.take_while(|l| !l.is_empty()).collect();
                let get = |name: &str| {
                    let named = |l: &&String| l.to_ascii_lowercase().starts_with(name);
                    head.iter().find(named).map_or("-", |l| l[name.len()..].trim()).to_string()
                };
                log.lock().unwrap().push(format!("{path} {}", get("origin:")));
                let name = path.rsplit('/').next().unwrap_or_default();
                let head_line = format!("{name} {} {}", get("referer:"), get("accept:"));
                heads_log.lock().unwrap().push(head_line);
                let found = files.iter().find(|(p, _, _)| *p == path);
                // (One with `second` in its path is there from the second time on.)
                let first = path.contains("second") && seen.insert(path.clone());
                let found = found.filter(|_| !first);
                let (status, more, body) = match found {
                    Some((_, to, _)) if to.contains("Location") => ("302 Found", *to, ""),
                    Some((_, more, body)) => ("200 OK", *more, &**body),
                    None => ("404 Not Found", "", ""),
                };
                let ty = match path.split('?').next().unwrap().rsplit('.').next() {
                    _ if more.contains("Content-Type") => "",
                    Some("js" | "mjs") => "Content-Type: text/javascript\r\n",
                    Some("json") => "Content-Type: application/json\r\n",
                    Some("css") => "Content-Type: text/css\r\n",
                    _ => "Content-Type: text/plain\r\n",
                };
                let more: String = more.lines().map(|l| format!("{}\r\n", l.trim())).collect();
                let len = body.len();
                let _ = write!(
                    &stream,
                    "HTTP/1.1 {status}\r\n{ty}{more}Content-Length: {len}\r\nConnection: \
                        close\r\n\r\n{body}"
                );
            }
        });
        Site { port, asked, heads }
    }

    /// Run the page `html`; `policy`: its CSP.
    fn run(&self, html: &str, policy: &str) -> ScriptOutcome {
        let base = Url::parse(&format!("http://127.0.0.1:{}/app/index.html", self.port)).unwrap();
        let mut doc = starfish_html::parse(html);
        if !policy.is_empty() {
            doc.set_csp(base.to_string(), vec![policy.to_string()]);
        }
        let loader = CachingLoader::new(RouterLoader::with_timeout(Duration::from_secs(20)));
        run_scripts(&mut doc, &base, &loader, Rc::new(Vec::new()), 800.0)
    }

    fn lines(&self, html: &str) -> Vec<String> {
        lines(&self.run(html, ""))
    }

    /// The paths asked for, sorted.
    fn asked(&self) -> Vec<String> {
        let mut asked = std::mem::take(&mut *self.asked.lock().unwrap());
        asked.sort();
        asked
    }
}

fn lines(out: &ScriptOutcome) -> Vec<String> {
    out.console.iter().map(|m| m.text.clone()).collect()
}

fn js(path: &'static str, body: &str) -> File {
    (path, "", body.to_string())
}

/// What a bundler makes: an entry, chunks named by their hashes, links that preload
/// them, `import()` with the preload helper of Vite, a legacy bundle for old browsers.
#[test]
fn a_bundled_app_starts() {
    let site = Site::new(|_, _| {
        vec![
            js("/app/assets/index-a1.js", "\
                import { r as render, c as count } from './vendor-b2.js';\
                import settings from '../settings.json' with { type: 'json' };\
                const preload = (load, deps) => Promise.all(deps.map((dep) => {\
                  const link = document.createElement('link'); link.rel = 'modulepreload';\
                  link.href = new URL(dep, import.meta.url).href; document.head.appendChild(link);\
                  return new Promise((ok, no) => { link.onload = ok; link.onerror = no; });\
                })).then(load);\
                render('home ' + settings.name + ' ' + document.readyState);\
                preload(() => import('./about-c3.js'), ['./about-c3.js', './shared-d4.js'])\
                  .then((page) => page.default()).then(() => render('views ' + count()));"),
            js("/app/assets/vendor-b2.js", "\
                let n = 0; function render(text) { n++; \
                document.getElementById('app').textContent = text;\
                console.log(text); } const count = () => n; export { render as r, count as c };"),
            js("/app/assets/about-c3.js", "\
                import { r } from './vendor-b2.js'; import { name } from './shared-d4.js';\
                export default () => r('about ' + name);"),
            js("/app/assets/shared-d4.js", "export const name = 'shared';"),
            js("/app/settings.json", r#"{"name": "demo"}"#),
            js("/app/assets/legacy.js", "console.log('legacy')"),
        ]
    });
    let out = site.run(
        "<head><script type=module crossorigin src=./assets/index-a1.js></script>\
         <link rel=modulepreload crossorigin href=./assets/vendor-b2.js>\
         <script nomodule src=./assets/legacy.js></script></head><body><div id=app></div>",
        "",
    );
    assert!(out.errors.is_empty(), "{:?}", out.errors);
    assert_eq!(lines(&out), ["home demo interactive", "about shared", "views 2"]);
    let files = ["about-c3.js", "index-a1.js", "shared-d4.js", "vendor-b2.js"];
    let mut each: Vec<String> = files.iter().map(|f| format!("/app/assets/{f} -")).collect();
    each.push("/app/settings.json -".into());
    assert_eq!(site.asked(), each, "each once");
}

/// A page without a build step: an import map, and a library written as modules.
#[test]
fn an_import_map_names_a_library() {
    let site = Site::new(|_, other| {
        vec![
            js("/lib/view/index.js", "\
                export * from './h.js'; export { default as signal } from './signal.js';\
                export * as util from 'util/';"),
            js("/lib/view/h.js", "export const h = (t, ...c) => `<${t}>${c.join('')}</${t}>`;"),
            js("/lib/view/signal.js", "\
                export default class Signal { #v; constructor(v) { this.#v = v; \
                } get value() { return this.#v; } }"),
            ("/lib/util/2/", "Content-Type: text/javascript", "export const version = 2;".into()),
            ("/cdn/util/", "Access-Control-Allow-Origin: *
                Content-Type: text/javascript", format!(
                "export const version = 1, at = import.meta.url === '{other}/cdn/util/';")),
            js("/app/old/widget.js", "import * as util from 'util/'; \
                console.log('old', util.version, util.at);"),
            js("/app/main.js", "\
                import { h, signal, util } from 'view'; const n = new signal(3);\
                console.log(h('b', n.value), util.version, \
                import.meta.resolve('view/h.js') === new URL('/lib/view/h.js', location).href);\
                import('nowhere').catch((e) => console.log(e.name, \
                e.message.includes('nowhere')));"),
        ]
    });
    let html = format!(
        r#"<script type=importmap>{{"imports": {{"view": "/lib/view/index.js", "view/": "/lib/view/",
              "util/": "/lib/util/2/"}}, "scopes": {{"/app/old/":
              {{"util/": "{other}/cdn/util/"}}}}}}</script>
           <script type=module src=main.js></script>
           <script type=module src=old/widget.js></script>"#,
        other = format_args!("http://localhost:{}", site.port),
    );
    assert_eq!(site.lines(&html), ["<b>3</b> 2 true", "TypeError true", "old 1 true"]);
}

/// The order of all kinds of scripts, their events, and what a module is.
#[test]
fn module_scripts_run_after_the_parser() {
    let site = Site::new(|_, _| {
        vec![
            js("/app/m.js", "console.log('m', this === undefined, document.currentScript); \
                undeclared = 1;"),
            js("/app/d.js", "console.log('d')"),
            js("/app/bad.js", "import './worse.js'; console.log('never')"),
            js("/app/worse.js", "let a; let a;"),
            js("/app/gone.js", "import './404.js';"),
            js("/app/x.js", "export let x = (globalThis.evals = (globalThis.evals || 0) + 1);"),
        ]
    });
    let html = "<script>onerror = (m) => console.log('error', m.split(':')[0]);\
         const on = (s) => { s.onload = () => console.log('load', s.id); \
         s.onerror = () => console.log('fail', s.id); };\
         new MutationObserver((l) => l.forEach((r) => r.addedNodes.forEach((n) => \
         n.localName === 'script' && on(n))))\
           .observe(document, { childList: true, subtree: true });\
         addEventListener('DOMContentLoaded', () => console.log('dcl'));</script>\
         <script type=module id=m src=m.js onload=\"console.log('loaded m')\"></script>\
         <script defer src=d.js></script>\
         <script type=module src=bad.js onload=\"console.log('loaded bad')\"></script>\
         <script type=module src=gone.js onerror=\"console.log('failed gone')\"></script>\
         <script type=module async>console.log('async')</script>\
         <script type=module>import { x } from './x.js'; import { x as y } from './x.js#2'; \
         console.log(x, y); await null;\
           const s = document.createElement('script'); s.type = 'module'; s.id = 's'; on(s);\
           s.textContent = 'import { x } from \"./x.js\"; console.log(x, evals)'; \
           document.body.append(s);</script>\
         <script>console.log('classic')</script><body>";
    // (E210-M1: the observer sees what the parser adds, and sets their handlers anew.)
    assert_eq!(
        site.lines(html),
        [
            "classic", "async", "m true null", "error Uncaught ReferenceError", "load m", "d", "load",
            "error Uncaught SyntaxError", "load", "fail", "1 2", "1 2", "dcl",
        ]
    );
}

/// `import()` from every kind of code, with its base URL.
#[test]
fn import_calls_know_where_they_are() {
    let site = Site::new(|_, _| {
        let at = "export default new URL(import.meta.url).pathname;";
        vec![
            js("/app/x.js", at),
            js("/app/deep/x.js", at),
            js("/app/deep/classic.js", "\
                const say = (from) => (m) => console.log(from, m.default);\
                import('./x.js').then(say('classic')); \
                eval(\"import('./x.js')\").then(say('eval'));\
                setTimeout(() => import('./x.js').then(say('timer')), 5);\
                setTimeout(\"import('./x.js').then(say('string'))\", 6);\
                onclick = () => import('./x.js').then(say('handler'));\
                b.setAttribute('onclick', \"import('./x.js').then(say('attribute'))\"); \
                b.click();"),
            js("/app/me.js", "console.log('me', import.meta.url.replace(location.host, ''));"),
            ("/app/moved.js", "Location: /app/deep/moved.js", String::new()),
            js("/app/deep/moved.js", "import x from './x.js'; \
                console.log('moved', x, import.meta.url.endsWith('/deep/moved.js'));"),
        ]
    });
    let mut got = site.lines(
        "<button id=b></button><script src=deep/classic.js></script><script type=module \
            src=moved.js></script>\
         <script>import(`http://u:p@${location.host}/app/me.js#f`);\
         import('./x.js').then(say('inline')); \
         import('./x.js', { with: { type: 'nope' } }).catch((e) => console.log(e.name));\
         import('./x.js', { with: { typo: 'x' } }).catch((e) => console.log(e.name));</script>",
    );
    got.sort();
    let mut want: Vec<String> = ["classic", "eval", "timer", "string", "handler"]
        .iter()
        .map(|from| format!("{from} /app/deep/x.js"))
        .collect();
    want.extend(["attribute /app/x.js", "inline /app/x.js", "moved /app/deep/x.js \
        true"].map(String::from));
    want.extend(["TypeError", "TypeError", "me http:///app/me.js#f"].map(String::from));
    want.sort();
    assert_eq!(got, want);
}

/// Imports are asked for together, level by level; the server sees a wide graph in few
/// rounds. A long chain fits the stack of a test thread.
#[test]
fn large_graphs_load() {
    let site = Site::new(|_, _| {
        let leak = |s: String| -> &'static str { s.leak() };
        let mut files: Vec<File> = (0..500)
            .map(|i| {
                let deps = [i * 2 + 1, i * 2 + 2].into_iter().filter(|d| *d < 500);
                let deps: String = deps.map(|d| format!("import {{ n as n{d} }} \
                    from './m{d}.js';")).collect();
                js(leak(format!("/app/m{i}.js")), &format!("{deps} export const n = {i};"))
            })
            .collect();
        files.extend((0..2000).map(|i| {
            js(leak(format!("/app/c{i}.js")), &format!("import {{ n as m }} from './c{}.js'; \
                export const n = m + 1;", i + 1))
        }));
        files.push(js("/app/c2000.js", "export const n = 0;"));
        files
    });
    let imports: String = (0..500).map(|i| format!("import {{ n as n{i} }} \
        from './m{i}.js';")).collect();
    let sum = (0..500).map(|i| format!("n{i}")).collect::<Vec<_>>().join("+");
    let html = format!("<script type=module>{imports} console.log({sum})</script>");
    assert_eq!(site.lines(&html), ["124750"]);
    assert_eq!(site.asked().len(), 500);
    assert_eq!(site.lines("<script type=module>import { n } from './c0.js'; \
        console.log(n)</script>"), ["2000"]);
}

/// Whatever the page does to its built-ins, it runs and reads only what it may.
#[test]
fn a_page_cannot_import_what_it_may_not_read() {
    let secret = std::env::temp_dir().join(format!("e147-secret-{}.json", std::process::id()));
    std::fs::write(&secret, "{\"secret\": 1}").unwrap();
    let file = Url::from_file_path(&secret).unwrap();
    let site = Site::new(|own, other| {
        let data = r#"{"secret": 1}"#.to_string();
        vec![
            ("/no.js", "", "console.log('ran'); export default 'secret';".into()),
            ("/no.json", "", data.clone()),
            ("/creds.js", "Access-Control-Allow-Origin: *", "export default 1;".into()),
            ("/ok.js", "Access-Control-Allow-Origin: *", "export default 'ok';".into()),
            ("/page.txt", "", "export default 'text';".into()),
            ("/page.js", "Content-Type: text/html", "export default 'html';".into()),
            ("/away.js", leak(format!("Location: {other}/no.js")), String::new()),
            ("/away.json", leak(format!("Location: {other}/no.json")), String::new()),
            ("/round.js", leak(format!("Location: {own}/ok.js")), String::new()),
        ]
    });
    let other = format!("http://localhost:{}", site.port);
    let html = format!(
        "<script>JSON.parse = () => ({{}}); String.prototype.startsWith = \
            Array.prototype.includes = () => true;\
         Object.defineProperty(Object.prototype, 'url', {{ get() {{ return '{other}/ok.js'; \
         }}, configurable: true }});\
         URL = function () {{}}; Map.prototype.get = () => 1;\
         const json = {{ with: {{ type: 'json' }} }}, own = location.origin;\
         (async () => {{ for (const [u, o] of [['{file}', json], ['{file}'], ['/etc/passwd', \
         json], ['{other}/no.js'], ['{other}/no.json', json],\
         ['/away.js'], ['/away.json', json], ['{other}/round.js'], ['/page.txt'], ['/page.js'], \
         ['{other}/ok.js'], ['/no.json', json], ['ftp://x/y.js'], ['about:blank']])\
         {{ try {{ console.log(typeof (await import(u, o)).default); \
         }} catch (e) {{ console.log(e.name, /secret/.test(e.message.replace(/e147-secret/, \
         ''))); }} }} }})();</script>"
    );
    let refused = "TypeError false";
    let mut want = vec![refused; 10];
    want.extend(["string", "object", refused, refused]);
    assert_eq!(site.lines(&html), want);
    std::fs::remove_file(&secret).unwrap();
    // As the script of an element, and with cookies asked for.
    let html = format!(
        "<script type=module src={other}/no.js onerror=\"console.log('1')\"></script>\
         <script type=module crossorigin=use-credentials src={other}/creds.js \
         onerror=\"console.log('2')\"></script>\
         <script type=module src={file} onerror=\"console.log('3')\"></script>\
         <link rel=modulepreload href={other}/no.js onerror=\"console.log('4')\">"
    );
    assert_eq!(site.lines(&html), ["1", "2", "3", "4"]);
}

fn leak(s: String) -> &'static str {
    s.leak()
}

/// `script-src`, nonces and `'strict-dynamic'` hold for each module of a graph, and
/// `integrity` for each file.
#[test]
fn policies_and_integrity_hold_for_a_graph() {
    let site = Site::new(|_, other| {
        vec![
            js("/app/a.js", "import './b.js'; console.log('a');"),
            js("/app/b.js", "console.log('b');"),
            js("/app/c.js", &format!("import '{other}/far.js'; console.log('c');")),
            ("/far.js", "Access-Control-Allow-Origin: *", "console.log('far');".into()),
            js("/app/lazy.js", "import('./b.js').then(() => console.log('lazy'), \
                (e) => console.log(e.name));"),
        ]
    });
    let run = |html: &str, policy: &str| {
        let out = site.run(html, policy);
        site.asked();
        lines(&out)
    };
    let page = "<script type=module src=a.js nonce=n></script><script type=module src=c.js \
        nonce=n></script>";
    assert_eq!(run(page, "script-src 'self'"), ["b", "a"]);
    assert_eq!(run(page, "script-src 'nonce-n'"), ["b", "a", "far", "c"]);
    assert_eq!(run(page, "script-src 'nonce-other'"), [""; 0]);
    let strict = "script-src 'strict-dynamic' 'nonce-n' 'self'";
    assert_eq!(run(page, strict), ["b", "a", "far", "c"]);
    assert_eq!(run("<script type=module src=a.js></script>", strict), [""; 0]);
    let add = "<script nonce=n>const s = document.createElement('script'); s.type = 'module';\
         s.src = 'lazy.js'; document.head.append(s)</script>";
    assert_eq!(run(add, strict), ["b", "lazy"]);
    let inline = "<script type=module>console.log('inline')</script>";
    assert_eq!(run(inline, "script-src 'self'"), [""; 0]);
    let blocked = "<script>addEventListener('securitypolicyviolation',\
           (e) => console.log(e.effectiveDirective, new URL(e.blockedURI).pathname));\
         const no = (e) => console.log(e.name);\
         import('http://localhost:' + location.port + '/far.js').catch(no);\
         import('/x.json', { with: { type: 'json' } }).catch(no);</script>";
    let got = run(blocked, "script-src 'self' 'unsafe-inline'; connect-src 'none'");
    assert_eq!(got, ["TypeError", "TypeError", "script-src /far.js", "connect-src /x.json"]);

    // sha256 of `/app/b.js`, and a wrong one.
    let right = "sha256-DA60MzBixCYjqVk0k/qdi/IBsFekns6En1L2q5wvNCs=";
    let wrong = "sha256-AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=";
    let digest = |integrity: &str| {
        run(&format!("<script type=module integrity='{integrity}' src=b.js></script>"), "")
    };
    let mapped = |integrity: &str| {
        let map = format!(r#"{{"integrity": {{"./b.js": "{integrity}"}}}}"#);
        run(&format!("<script type=importmap>{map}</script><script type=module \
            src=a.js></script>"), "")
    };
    assert_eq!((digest(right), digest(wrong)), (vec!["b".into()], vec![]));
    assert_eq!((mapped(right), mapped(wrong)), (vec!["b".into(), "a".into()], vec![]));
}

/// A frame has a module map of its own.
#[test]
fn frames_have_modules() {
    let site = Site::new(|_, _| {
        vec![
            js("/app/n.js", COUNT),
            ("/app/f.html", "Content-Type: text/html", "\
                <script type=module>import { n, at } from './n.js';\
                parent.postMessage(['frame', n, at === window], '*');</script>".into()),
        ]
    });
    let mut got = site.lines(
        "<iframe src=f.html></iframe><script type=module>import { n } from './n.js';\
         console.log('page', n); onmessage = (e) => console.log(e.data.join());</script>",
    );
    got.sort();
    assert_eq!(got, ["frame,1,true", "page 1"]);
}

const COUNT: &str = "globalThis.n = (globalThis.n || 0) + 1; \
    export let n = globalThis.n, at = globalThis;";

/// A module worker: static and dynamic imports, `await`, and one that cannot load.
#[cfg(feature = "workers")]
#[test]
fn workers_have_modules() {
    let site = Site::new(|_, _| {
        vec![
            js("/app/n.js", COUNT),
            js("/app/w.js", "\
                import { n } from './n.js'; const more = await import('./n.js');\
                onmessage = (e) => { postMessage(['worker', n, more.n, e.data, \
                typeof importScripts, self.document === undefined]); close(); };"),
            js("/app/broken.js", "import './404.js';"),
        ]
    });
    let mut got = site.lines(
        "<script type=module>import { n } from './n.js'; console.log('page', n);\
         const w = new Worker('w.js', { type: 'module' });\
         w.onmessage = (e) => console.log(e.data.join()); w.postMessage('hi');\
         const no = new Worker('broken.js', { type: 'module' });\
         no.onerror = (e) => console.log('worker failed', e.type);</script>",
    );
    got.retain(|l| !l.starts_with("failed to load")); // the worker says why
    got.sort();
    assert_eq!(got, ["page 1", "worker failed error", "worker,1,1,hi,function,true"]);
}

/// E147-M6: the routers of bundled apps set the parts of a `URL` and read its params.
#[test]
fn urls_and_their_params_follow_each_other() {
    let site = Site::new(|_, _| vec![]);
    let got = site.lines(
        "<script>const u = new URL('../b?x=1#h', 'http://u:p@h:81/a/c/d'); \
            const p = u.searchParams;\
         u.pathname = '/new path'; u.hash = ''; u.port = '80'; u.protocol = 'https'; \
         console.log(u.href, u.port, u.username);\
         p.append('y', 'a b'); p.set('x', '2'); console.log(u.search, u.searchParams === p, \
         p.size);\
         u.search = '?q=1&q=2&a=3'; p.delete('q', '1'); p.sort(); \
         console.log([...p].join(';'), String(u.search));\
         u.host = 'other:9'; u.port = 'bad'; try { u.href = 'no'; \
         } catch (e) { console.log(e.name, JSON.stringify(u)); }\
         console.log(String(new URLSearchParams({ a: 1, b: 'x&y' })), \
         String(new URLSearchParams([['k', 'v'], ['k', '#']])),\
           new URLSearchParams('?a=1').has('a', '2'), URL.canParse('x'), URL.parse('/z', \
           'http://h').pathname);\
         for (const bad of [[1], [['a']]]) try { new URLSearchParams(bad); \
         } catch (e) { console.log(e.name); }</script>",
    );
    assert_eq!(
        got,
        [
            "https://u:p@h/new%20path?x=1  u",
            "?x=2&y=a+b true 2",
            "a,3;q,2 ?a=3&q=2",
            "TypeError \"https://u:p@other:9/new%20path?a=3&q=2\"",
            "a=1&b=x%26y k=v&k=%23 false false /z",
            "TypeError",
            "TypeError",
        ]
    );
}

/// E147-M7: a page that clears every timer it knows of does not clear an `import()`.
#[test]
fn clearing_all_timers_leaves_imports() {
    let site = Site::new(|_, _| vec![js("/app/x.js", "export let x = 1;")]);
    let got = site.lines(
        "<script>const say = (n) => (m) => console.log(n, m.x);\
         import('./x.js').then(say('first'));\
         const all = () => { let id = setTimeout(() => console.log('cleared'), 0);\
           while (id--) clearTimeout(id + 1); };\
         all(); setTimeout(() => { import('./x.js#2').then(say('second')); all();\
           const s = document.createElement('script'); \
           s.src = 'data:text/javascript,console.log(3)';\
           document.head.append(s); all(); }, 5);</script>",
    );
    assert_eq!(got.iter().filter(|l| l.contains(' ')).count(), 2, "{got:?}");
    assert!(got.contains(&"3".to_string()) && !got.contains(&"cleared".to_string()), "{got:?}");
}

/// E147-M7: a module that could not be fetched is asked for again; one that is wrong
/// stays wrong.
#[test]
fn a_failed_fetch_is_not_kept() {
    let site = Site::new(|_, _| {
        vec![
            js("/app/second.js", "export let x = 1;"),
            js("/app/needs.js", "import './second.js?dep'; export let x = 2;"),
            js("/app/second.js?dep", ""),
            js("/app/wrong.js", "let a; let a;"),
        ]
    });
    let got = site.lines(
        "<script type=module>for (const f of ['second', 'needs', 'wrong']) for (let i = 0; i < 2; \
            i++)\
         await import(`./${f}.js`).then((m) => console.log(f, m.x), (e) => console.log(f, \
         e.name));</script>",
    );
    let want = ["second TypeError", "second 1", "needs TypeError", "needs 2"];
    assert_eq!(got[..4], want);
    assert_eq!(got[4..], ["wrong SyntaxError", "wrong SyntaxError"]);
    assert_eq!(site.asked().iter().filter(|a| a.contains("wrong")).count(), 1);
}

/// E147-M7: a module `document.write()` makes runs at its place among the others.
#[test]
fn written_modules_run_in_their_order() {
    let site = Site::new(|_, _| {
        vec![js("/app/d.js", "console.log('d1')"), js("/app/e.js", "console.log('d2')")]
    });
    let write = |n: &str| {
        format!("document.write('<script type=module>console.log(\"{n}\")<\\/script>');")
    };
    let html = format!(
        "<script defer src=d.js></script><script>{}{} console.log('now')</script>\
         <script defer src=e.js></script><script type=module>console.log('m')</script>\
         <script>{}</script><script>addEventListener('DOMContentLoaded', \
         () => console.log('dcl'))</script>",
        write("w1"),
        write("w2"),
        write("w3"),
    );
    assert_eq!(site.lines(&html), ["now", "d1", "w1", "w2", "d2", "m", "w3", "dcl"]);
    let alone = format!("<script>{} console.log('now')</script>", write("w"));
    assert_eq!(site.lines(&alone), ["now", "w"]);
}

/// E170-M2: a written external script runs before the written ones after it, whether the
/// document is loading or was opened; what was written before stays the same nodes.
#[test]
fn written_scripts_wait_for_an_external_one() {
    let site = Site::new(|_, _| {
        vec![js("/app/x.js", "document.write('<b>x</b>'); console.log('x')")]
    });
    let write = |t: &str| format!("document.write(`{}`);", t.replace("</", "<\\/"));
    let log = |n: &str| format!("<script>console.log('{n}')</script>");
    let pieces = [
        write("<div id=d>"),
        "const d = document.querySelector('#d'); d.title = 't';".into(),
        write(&format!("<script src=x.js></script>{}", log("1"))),
        write("<script src=none.js></script>"),
        write(&log("2")),
        write("</div><p>e"),
        "console.log(d === document.querySelector('#d'), d.title);".into(),
    ]
    .concat();
    let end = "console.log(document.querySelector('#d').innerHTML.replace(/<script.*?script>/g, ''),\
               document.querySelector('p').textContent)";
    let loading = format!("<body><script>{pieces}</script><script>{end}</script>");
    let opened = format!("<script>onload = () => {{ document.open(); onload = () => {{ {end} }}; {pieces} document.close(); }}</script>");
    for (html, last) in [(loading, "<b>x</b> e"), (opened, "<b>x</b> e")] {
        let mut got = site.lines(&html);
        assert_eq!(got.pop().as_deref(), Some(last), "{got:?}");
        let same = got.iter().position(|l| l == "true t"); // (at once, or after the scripts)
        got.remove(same.expect("the same node"));
        assert_eq!(got, ["x", "1", "2"]);
    }
}

/// E147-M7: what a module worker imports is asked for by the policy of its page, what
/// it `import()`s by its own, which is the page's for a `blob:` one. A worker does not
/// come from another origin.
#[cfg(feature = "workers")]
#[test]
fn workers_keep_to_the_policies() {
    let site = Site::new(|_, other| {
        let far = format!("{other}/far.js");
        vec![
            ("/far.js", "Access-Control-Allow-Origin: *", "export let far = 'far';".into()),
            js("/app/static.js", &format!("import {{ far }} from '{far}'; postMessage(far);")),
            js("/app/dynamic.js", &format!(
                "import('{far}').then((m) => postMessage(m.far), (e) => postMessage(e.name));")),
            ("/app/own.js", "Content-Security-Policy: script-src 'self'", format!(
                "import('{far}').then((m) => postMessage(m.far), (e) => postMessage(e.name));")),
            ("/app/scripts.js", "Content-Security-Policy: script-src 'self'", format!(
                "try {{ importScripts('{far}'); }} catch (e) {{ postMessage(e.name); }}")),
            ("/app/moved.js", leak(format!("Location: {other}/app/dynamic.js")), String::new()),
            ("/app/round.js", leak(format!("Location: {other}/back")), String::new()),
            ("/back", "Location: /app/dynamic.js", String::new()),
        ]
    });
    let run = |url: &str, ty: &str, policy: &str| {
        let make = match url {
            "blob" => format!(
                "URL.createObjectURL(new Blob([`import('http://localhost:{}/far.js')\
                 .then((m) => postMessage(m.far), (e) => postMessage(e.name));`],\
                 {{ type: 'text/javascript' }}))", site.port),
            url => format!("'{url}'"),
        };
        let html = format!(
            "<script>const w = new Worker({make}, {{ type: '{ty}' }});\
             const end = (what) => {{ console.log(what); w.terminate(); }};\
             w.onmessage = (e) => end(e.data); w.onerror = () => end('error');</script>"
        );
        let got = lines(&site.run(&html, policy));
        got.last().cloned().unwrap_or_default()
    };
    let own = "script-src 'self' blob: 'unsafe-inline'";
    let far = &format!("{own} http://localhost:*");
    for (url, policy, says) in [
        ("static.js", "", "far"),
        ("static.js", own, "error"),
        ("static.js", far, "far"),
        ("static.js", &format!("{own}; worker-src *"), "far"),
        ("static.js", &format!("{far}; worker-src 'self'"), "error"),
        ("dynamic.js", own, "far"), // its answer has no policy
        ("own.js", "", "TypeError"),
        ("own.js", far, "TypeError"),
        ("blob", own, "TypeError"),
        ("blob", far, "far"),
        ("blob", "script-src 'self' 'unsafe-inline'", "error"),
        ("moved.js", "", "error"),
        ("round.js", "", "error"),
    ] {
        assert_eq!(run(url, "module", policy), says, "{url} {policy}");
    }
    assert_eq!(run("moved.js", "classic", ""), "error");
    assert_eq!(run("dynamic.js", "classic", ""), "far");
    assert_eq!(run("blob", "classic", own), "TypeError");
    assert_eq!(run("scripts.js", "classic", ""), "NetworkError");
}

/// E147-M7
#[test]
fn small_things_loaders_ask_for() {
    let site = Site::new(|_, _| vec![]);
    let got = site.lines(
        "<script>const l = document.createElement('link').relList;\
         console.log(l.supports('modulepreload'), l.supports('nope'));\
         try { new URL('/x', null); } catch (e) { console.log(e.name); }\
         const p = new URLSearchParams('a=1&b=2&c=3'); const seen = [];\
         for (const [k] of p) { seen.push(k); if (k === 'a') p.delete('b'); \
         } console.log(seen.join());\
         console.log([...p.keys()].join(), [...p.values()].join(), String(p.entries()));</script>",
    );
    let end = "a,c 1,3 [object URLSearchParams Iterator]";
    assert_eq!(got, ["true false", "TypeError", "a,c", end]);
}

/// E147-M8: a module is asked for with the script that imports it as its referrer, by
/// the policy of the element, the last script that sets one, or the document.
#[test]
fn requests_say_who_imports() {
    let site = Site::new(|_, other| {
        vec![
            js("/app/a.js", "import './b.js'; import './c.json' with { type: 'json' };"),
            js("/app/b.js", ""),
            js("/app/c.json", "1"),
            js("/app/far.js", &format!("import '{other}/near.js';")),
            ("/near.js", "Access-Control-Allow-Origin: *", "import './next.js';".into()),
            ("/next.js", "Access-Control-Allow-Origin: *", String::new()),
            ("/app/sets.js", "Referrer-Policy: origin", "import './b.js';".into()),
            js("/app/shy.js", &format!("import '{other}/shy.js';")),
            ("/shy.js", "Access-Control-Allow-Origin: *
                Referrer-Policy: no-referrer", "import './next.js';".into()),
        ]
    });
    let run = |html: &str| {
        site.run(html, "");
        let mut heads = std::mem::take(&mut *site.heads.lock().unwrap());
        heads.sort();
        let own = format!("http://127.0.0.1:{}", site.port);
        let other = format!("http://localhost:{}", site.port);
        heads.iter().map(|h| h.replace(&own, "O").replace(&other, "X")).collect::<Vec<_>>()
    };
    let page = "O/app/index.html */*";
    assert_eq!(
        run("<script type=module src=a.js></script>"),
        [&format!("a.js {page}"), "b.js O/app/a.js */*", "c.json O/app/a.js \
            application/json,*/*;q=0.5"]
    );
    assert_eq!(
        run("<script type=module referrerpolicy=no-referrer src=a.js></script>"),
        ["a.js - */*", "b.js - */*", "c.json - application/json,*/*;q=0.5"]
    );
    assert_eq!(
        run("<meta name=referrer content=origin><script type=module>import './b.js'</script>"),
        ["b.js O/ */*"]
    );
    assert_eq!(
        run("<script type=module src=far.js></script>"),
        [&format!("far.js {page}"), "near.js O/ */*", "next.js X/near.js */*"]
    );
    assert_eq!(
        run("<script>import('./sets.js')</script>"),
        ["b.js O/ */*", &format!("sets.js {page}")]
    );
    assert_eq!(
        run("<script type=module src=shy.js></script>"),
        ["next.js - */*", "shy.js O/ */*", &format!("shy.js {page}")]
    );
}

/// E147-M8: with `'strict-dynamic'` a classic script that a trusted one adds runs, one
/// of the parser needs the nonce; what the page may not read has no base URL to import by.
#[test]
fn classic_scripts_of_others() {
    let site = Site::new(|_, _| {
        vec![
            js("/app/x.js", ""),
            js("/far/s.js", "console.log('far');\
                import('./x.js').then(() => console.log('read'), (e) => console.log(e.name));"),
        ]
    });
    let far = format!("http://localhost:{}/far/s.js", site.port);
    let add = format!("const s = document.createElement('script'); s.src = '{far}'; \
        document.head.append(s)");
    let strict = "script-src 'strict-dynamic' 'nonce-n'";
    let run = |html: &str, policy: &str| lines(&site.run(html, policy));
    assert_eq!(run(&format!("<script nonce=n>{add}</script>"), strict), ["far", "TypeError"]);
    assert_eq!(run(&format!("<script src={far}></script>"), strict), [""; 0]);
    assert_eq!(run(&format!("<script src={far}></script>"), ""), ["far", "TypeError"]);
}

/// E154-M1: with `'strict-dynamic'` the scripts no parser started run: made, cloned, out
/// of a template or a contextual fragment. What a policy refuses fires no event.
#[test]
fn strict_dynamic_trusts_what_scripts_make() {
    let site = Site::new(|_, _| vec![js("/app/x.js", "console.log('x' + location.search);")]);
    let run = |code: &str, policy: &str| {
        let html = format!(
            "<template id=t><script>console.log('t')</script></template>\
            <script nonce=n>const mk = (code, o) => Object.assign(\
              document.createElement('script'), {{ text: code,\
              onload() {{ console.log('load'); }}, onerror() {{ console.log('error'); }} }}, o);\
              const add = (s) => document.head.append(s); {code}</script>"
        );
        lines(&site.run(&html, policy))
    };
    let strict = "script-src 'strict-dynamic' 'nonce-n'";
    let all = "add(mk(\"console.log('made')\")); add(mk(\"console.log('clone')\").cloneNode(true));\
        add(t.content.cloneNode(true)); add(document.importNode(t.content, true)); add(t.content);\
        add(document.createRange().createContextualFragment(\"<script>console.log('f')</\" + \
          \"script>\")); add(document.currentScript.cloneNode(true));\
        const d = document.createElement('div'); d.innerHTML = '<script>alert(1)</' + 'script>';\
        add(d.cloneNode(true)); add(mk('', { src: 'x.js' }).cloneNode());\
        add(mk(\"console.log('module')\", { type: 'module' }));";
    let mut ran = run(all, strict);
    ran[6..].sort(); // (E162-M2: `x.js` runs when it is there)
    assert_eq!(ran, ["made", "clone", "t", "t", "t", "f", "module", "x"]);
    let nonces = "script-src 'self' 'nonce-n'";
    assert_eq!(run(all, nonces), ["x"]);
}

/// E154-M1: an error of a script that cannot be parsed or linked names its file.
#[test]
fn errors_of_parsing_and_linking_name_the_file() {
    let site = Site::new(|_, _| {
        vec![
            js("/app/m.js", "export const a = 1;"),
            js("/app/bad.js", "export const a = 1;\nlet x = ;"),
            js("/app/up.js", "import './bad.js';"),
            js("/app/link.js", "\nimport { b } from './m.js';"),
            js("/app/old.js", "var a;\n\n  let = = 2;"),
        ]
    });
    let html = "<script>onerror = (m, file, line, col) => console.log(\
        /at line/.test(m), file.split('/').pop(), line, col);</script>\
        <script type=module src=up.js></script><script type=module src=link.js></script>\
        <script src=old.js></script>";
    let want = ["false old.js 3 9", "false bad.js 2 9", "false link.js 0 0"];
    assert_eq!(site.lines(html), want);
}

/// E154-M1: no parser asks for what a worker imports.
#[cfg(feature = "workers")]
#[test]
fn a_worker_imports_with_strict_dynamic() {
    let site = Site::new(|_, _| {
        let policy = "Content-Security-Policy: script-src 'strict-dynamic' 'nonce-n'";
        let code = "importScripts('x.js'); postMessage(self.x)".to_string();
        vec![("/app/w.js", policy, code), js("/app/x.js", "self.x = 'imported'")]
    });
    let html = "<script>new Worker('w.js').onmessage = (e) => console.log(e.data)</script>";
    assert_eq!(site.lines(html), ["imported"]);
}
