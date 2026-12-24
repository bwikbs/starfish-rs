//! E162: loads go on beside each other and beside the scripts.

use std::io::{Read, Write};
use std::net::TcpListener;
use std::rc::Rc;
use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};
use std::sync::Arc;
use std::time::Duration;

use starfish_net::{CachingLoader, RouterLoader, Url};

/// Serves `/MS/code`: `code` after `MS` milliseconds. And how many it served at once.
fn server() -> (Url, Arc<AtomicUsize>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let (now, most) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)));
    let peak = most.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { return };
            let (now, most) = (now.clone(), most.clone());
            std::thread::spawn(move || {
                let mut seen = Vec::new();
                let mut buf = [0; 4096];
                while !seen.windows(4).any(|w| w == b"\r\n\r\n") {
                    match stream.read(&mut buf) {
                        Ok(n) if n > 0 => seen.extend(&buf[..n]),
                        _ => return,
                    }
                }
                let seen = String::from_utf8_lossy(&seen).into_owned();
                let path = seen.split(' ').nth(1).unwrap_or_default().to_string();
                let mut parts = path.splitn(3, '/').skip(1);
                let ms = parts.next().and_then(|n| n.parse().ok()).unwrap_or(0);
                let body = starfish_net::percent_decode(parts.next().unwrap_or_default());
                most.fetch_max(now.fetch_add(1, SeqCst) + 1, SeqCst);
                std::thread::sleep(Duration::from_millis(ms));
                now.fetch_sub(1, SeqCst);
                let ty = if body.starts_with('<') { "text/html" } else { "text/javascript" };
                let _ = write!(
                    stream,
                    "HTTP/1.1 200 OK\r\nContent-Type: {ty}\r\nContent-Length: {}\r\n\
                     Connection: close\r\n\r\n{body}",
                    body.len()
                );
            });
        }
    });
    (Url::parse(&format!("http://127.0.0.1:{port}/index.html")).unwrap(), peak)
}

/// What a page says on its console, and how many requests it had at once.
fn run(html: &str) -> (Vec<String>, usize) {
    let (base, peak) = server();
    let mut doc = starfish_html::parse(html);
    let loader = CachingLoader::new(RouterLoader::new());
    let out = starfish_js::run_scripts(&mut doc, &base, &loader, Rc::new(Vec::new()), 800.0);
    assert!(out.errors.is_empty(), "{:?}", out.errors);
    (out.console.into_iter().map(|m| m.text).collect(), peak.load(SeqCst))
}

const ADD: &str = "const L = (x) => console.log(x);\
    const add = (src, o) => { const s = Object.assign(document.createElement('script'), o);\
    s.src = src; document.head.append(s); };";

#[test]
fn a_script_runs_when_it_is_there() {
    let (said, _) = run(&format!(
        "<script>{ADD} onload = () => L('load');\
         addEventListener('DOMContentLoaded', () => L('ready'));\
         add('/300/L(1)'); add('/70/L(2)');\
         add('/150/L(3)', {{ async: false }}); add('/1/L(4)', {{ async: false }})</script>"
    ));
    assert_eq!(said, ["ready", "2", "3", "4", "1", "load"]);
}

#[test]
fn requests_overlap() {
    let (said, peak) = run(
        "<script>const L = (x) => console.log(x); const t = [];\
         for (let i = 0; i < 6; i++) fetch('/500/' + i).then((r) => r.text()).then((x) => {\
           t.push(x); if (t.length === 6) L(t.sort().join('')) });\
         const x = new XMLHttpRequest(); x.open('GET', '/4000/x'); x.timeout = 100;\
         x.ontimeout = () => L('timeout'); x.onload = () => L('no'); x.send();\
         const c = new AbortController();\
         fetch('/4000/y', { signal: c.signal }).catch((e) => L(e.name)); c.abort();\
         L('sent')</script>",
    );
    assert_eq!(said, ["sent", "AbortError", "timeout", "012345"]);
    assert!(peak >= 4, "{peak}");
}

/// A frame waits for its own scripts, the page for the frame, and no frame for another.
#[test]
fn frames_load_beside_each_other() {
    let frame = |ms: u32, name: &str| {
        format!(
            "<iframe onload=\"L('{name}')\" src=\"/{ms}/<script>onload=()=>parent.L('in {name}');\
             document.head.append(Object.assign(document.createElement('script'),\
             {{src:'/{ms}/parent.L(`script {name}`)'}}))</script>\"></iframe>"
        )
    };
    let (said, peak) = run(&format!(
        "<script>var L = (x) => console.log(x); onload = () => L('load')</script>{}{}{}",
        frame(600, "a"),
        frame(1, "b"),
        frame(590, "c")
    ));
    let at = |what: &str| said.iter().position(|s| s == what).unwrap_or_else(|| panic!("{said:?}"));
    for name in ["a", "b", "c"] {
        let [script, inside, frame] = [format!("script {name}"), format!("in {name}"), name.into()];
        assert!(at(&script) < at(&inside) && at(&inside) < at(&frame), "{said:?}");
    }
    assert_eq!(said.last().unwrap(), "load");
    assert!(peak >= 2, "{peak}");
}

/// `document.open()` drops the listeners of the document and its window.
#[test]
fn an_opened_document_hears_nothing_of_its_past() {
    let (said, _) = run(
        "<body><script>const L = (x) => console.log(x); addEventListener('load', () => {\
           L('load'); document.open(); document.write('<p>new'); document.close();\
           setTimeout(() => L(document.body.textContent), 0) }); onload = () => L('never');\
         addEventListener('ping', () => L('never')); setTimeout(() => dispatchEvent(new Event('ping')), 50)</script>",
    );
    assert_eq!(said, ["load", "new"]);
}

/// An abort after an answer that was there at once is nobody's rejection.
#[test]
fn a_late_abort_is_no_error() {
    let (said, _) = run(
        "<script>onunhandledrejection = () => console.log('unhandled'); const c = new AbortController();\
         fetch('data:,x', { signal: c.signal }).then((r) => r.text()).then((t) => { console.log(t); c.abort() });\
         setTimeout(() => console.log('end'), 50)</script>",
    );
    assert_eq!(said, ["x", "end"]);
}

/// Frames that take longer than they last are dropped while a request is on its way.
#[test]
fn slow_frames_do_not_pile_up() {
    let (said, _) = run(
        "<script>let n = 0, on = true; const frame = () => { n++; const t = Date.now();\
         while (Date.now() - t < 100); if (on) requestAnimationFrame(frame) }; frame();\
         fetch('/1500/x').then(() => { on = false; console.log(n < 26 ? 'few' : n) })</script>",
    );
    assert_eq!(said, ["few"]);
}

/// One that is there at once runs, whatever else has come before its turn.
#[test]
fn no_load_is_left_behind() {
    let (mut said, _) = run(
        "<script>const L = (x) => console.log(x), start = Date.now(); const add = (tag, src) => {\
           const e = document.createElement(tag); e.onload = e.onerror = () => L(tag + src.slice(0, 3));\
           e.src = src; document.head.append(e); return e };\
         const busy = () => { const t = Date.now(); while (Date.now() - t < 150); };\
         for (const tag of ['script', 'img']) add(tag, '/1/0').addEventListener('load', next, { once: true }),\
           add(tag, '/2/0').addEventListener('error', next, { once: true });\
         function next() { const tag = this.localName; if (next[tag]) return; next[tag] = 1;\
           add(tag, '/30/0'); busy(); add(tag, this.getAttribute('src')) }\
         onload = () => L(Date.now() - start < 8000 ? 'load' : 'late')</script>",
    );
    assert_eq!(said.pop().unwrap(), "load");
    assert_eq!(said.len(), 8, "{said:?}");
}
