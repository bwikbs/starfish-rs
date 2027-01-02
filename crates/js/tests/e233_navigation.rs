//! E233: frames go through the joint session history, and say so to their scripts.

use std::rc::Rc;

use starfish_js::{run_scripts, HostRequest, ScriptSession};
use starfish_net::{LoadError, Resource, ResourceLoader, Url};

/// Every page is the same one; `/none` is a 204.
struct Pages;

impl ResourceLoader for Pages {
    fn fetch(&self, url: &Url) -> Result<Resource, LoadError> {
        if url.path() == "/none" {
            return Err(LoadError::Http { status: 204, url: url.clone() });
        }
        let page = "<body><a name=mark>x</a><script>
            const say = (e) => parent.log.push(e.type + location.search + location.hash);
            for (const t of ['pageshow', 'beforeunload', 'pagehide', 'unload', 'popstate', 'hashchange']) addEventListener(t, say);
            </script>";
        Ok(Resource { bytes: page.into(), content_type: Some("text/html".into()), final_url: None, headers: Vec::new() })
    }
}

fn run(script: &str) -> String {
    let html = format!("<body><iframe id=f src='/p?1'></iframe><script>var log = [], f = document.getElementById('f'), w = () => f.contentWindow;{script}</script>");
    let mut doc = starfish_html::parse(&html);
    let base = Url::parse("http://h/index.html").unwrap();
    let out = run_scripts(&mut doc, &base, &Pages, Rc::new(Vec::new()), 800.0);
    assert!(out.errors.is_empty(), "{:?}", out.errors);
    out.console.iter().map(|m| m.text.as_str()).collect::<Vec<_>>().join("|")
}

#[test]
fn a_frame_goes_back_and_forward() {
    let out = run("
        const steps = [
          () => { w().location.search = '?2' },
          () => { w().history.pushState('s', '', '#a'); w().location.hash = 'b'; history.back(); setTimeout(next, 20) },
          () => { log.push(history.length, w().history.state); history.go(-2) },
          () => { log.push(w().location.search); history.forward() },
          () => { log.push(w().location.search); w().location.replace('?3') },
          () => { log.push(history.length, w().location.search); console.log(log.join(' ')) },
        ];
        const next = () => setTimeout(steps.shift());
        f.onload = next;");
    let left = |q: &str| format!("beforeunload?{q} pagehide?{q} unload?{q}");
    assert_eq!(
        out,
        format!(
            "pageshow?1 {} pageshow?2 popstate?2#b hashchange?2#b popstate?2#a hashchange?2#a 4 s {} pageshow?1 ?1 {} pageshow?2 ?2 {} pageshow?3 4 ?3",
            left("1"),
            left("2#a"),
            left("1"),
            left("2"),
        )
    );
}

#[test]
fn no_document_no_navigation() {
    let out = run("
        f.onload = () => {
          f.onload = null;
          w().name = 'n';
          const before = w().document;
          w().location = '/none';
          setTimeout(() => {
            console.log(w().document === before, w().location.search, history.length, w().name);
            f.remove();
          }, 20);
        };");
    assert_eq!(out, "true ?1 1 n");
}

#[test]
fn names_of_a_frame() {
    let out = run("
        f.onload = () => {
          f.onload = null;
          f.name = 'a';
          console.log(JSON.stringify(w().name), window.a === w());
          w().name = 'b';
          console.log(w().name, window.a, window.b === w());
          f.remove();
        };");
    assert_eq!(out, "\"\" true|b undefined true");
}

#[test]
fn a_frame_that_moves_as_it_loads_comes_to_an_end() {
    let out = run("
        let n = 0;
        window.moved = () => { n++; document.body.append(f) };
        f.srcdoc = '<script>addEventListener(\"load\", () => parent.moved())<\\/script>';
        setTimeout(() => console.log(n > 1, n < 100), 50);");
    assert_eq!(out, "true true");
}

#[test]
fn parts_of_the_location() {
    let doc = starfish_html::parse("<body><script>
        const bad = (f) => { try { f(); return 'ok' } catch (e) { return e.name } };
        console.log(bad(() => { location.protocol = '1' }), bad(() => { location.protocol = 'data' }), bad(() => { location.href = 'http://[' }));
        addEventListener('beforeunload', (e) => { console.log(e.returnValue === '', e instanceof BeforeUnloadEvent, e.isTrusted) });
        addEventListener('unload', (e) => { console.log(e.target === document); location = '/no' });
        addEventListener('load', () => setTimeout(() => { location.pathname = 'q'; location.port = '99' }));
        </script>");
    let base = Url::parse("http://h/index.html?a").unwrap();
    let (mut session, out) = ScriptSession::start(doc, &base, Rc::new(Pages), Rc::new(Vec::new()), 800.0);
    let said = |out: &[starfish_js::ConsoleMessage]| out.iter().map(|m| m.text.clone()).collect::<Vec<_>>();
    assert_eq!(said(&out.console), ["SyntaxError ok SyntaxError", "true true true", "true true true"]);
    let urls: Vec<String> = session.take_requests().iter().filter_map(|r| match r {
        HostRequest::Navigate(url, _, replace) => Some(format!("{url} {replace}")),
        _ => None,
    }).collect();
    assert_eq!(urls, ["http://h/q?a false", "http://h:99/index.html?a false"]);
    assert_eq!(said(&session.leave().console), ["true"], "`beforeunload` came before");
    assert!(session.take_requests().is_empty(), "nowhere else from `unload`");
}
