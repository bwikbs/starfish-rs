//! E143: HTML elements and their DOM interfaces, through the public API.

use std::rc::Rc;

use starfish_js::{run_scripts, HostRequest, ScriptSession};
use starfish_net::{LoadError, Resource, ResourceLoader, Url};

/// `/no*` does not exist, `/moved.png` ends at another origin, `*.js` logs its
/// name, the rest is empty.
struct Files;

impl ResourceLoader for Files {
    fn fetch(&self, url: &Url) -> Result<Resource, LoadError> {
        let path = url.path();
        if path.starts_with("/no") {
            return Err(LoadError::NotFound(url.clone()));
        }
        let code = path.strip_suffix(".js").map(|n| format!("console.log('{n}')"));
        let moved = Url::parse("http://other/x.png").unwrap();
        Ok(Resource {
            bytes: code.unwrap_or_default().into_bytes(),
            content_type: path.ends_with(".png").then(|| "image/png".to_string()),
            final_url: (path == "/moved.png").then_some(moved),
            headers: Vec::new(),
        })
    }
}

fn base() -> Url {
    Url::parse("http://h/d/index.html").unwrap()
}

/// The console lines; script errors are left in when `errors` says so.
fn run(html: &str, errors: usize) -> Vec<String> {
    let mut doc = starfish_html::parse(html);
    let out = run_scripts(&mut doc, &base(), &Files, Rc::new(Vec::new()), 800.0);
    assert_eq!(out.errors.len(), errors, "{:?}", out.errors);
    out.console.into_iter().map(|m| m.text).collect()
}

fn lines(html: &str) -> Vec<String> {
    run(html, 0)
}

// --- M1 ---

#[test]
fn dataset_is_live_both_ways() {
    let html = "<p id=p data-a-b=1></p><script>const d = p.dataset;\
        d.newKey = 2; delete d.aB; console.log(p.outerHTML, Object.keys(d).join(), 'newKey' in d);\
        console.log(d instanceof DOMStringMap, d === p.dataset, d.none);\
        try { d['a-b'] = 1; } catch (e) { console.log(e.name); }</script>";
    assert_eq!(
        lines(html),
        ["<p id=\"p\" data-new-key=\"2\"></p> newKey true", "true true undefined", "SyntaxError"]
    );
}

#[test]
fn forms_and_selects_have_named_and_indexed_members() {
    let html = "<form id=f action=/x><input name=mail value=m><input type=radio name=r value=1>\
        <input type=radio name=r value=2 checked><select name=s><option>a<option>b</select></form>\
        <script>const s = f.s; console.log(f[0].value, f.mail.value, f.r.length, f.r.value, \
          f.action, f.none);\
        f.r.value = '1'; s[2] = new Option('c'); s[0] = null;\
        console.log(f[1].checked, [...s].map((o) => o.text).join(), [...f].length);\
        f.own = 5; console.log(f.own, 'mail' in {}, f.mail.labels instanceof NodeList);</script>";
    assert_eq!(
        lines(html),
        ["m m 2 2 http://h/x undefined", "true b,c 4", "5 false true"]
    );
}

/// What has the prototype of a form is no form before its constructor has run.
#[test]
fn a_custom_form_or_select_can_be_made() {
    let html = "<form id=f><input name=a></form><script>\
        class F extends HTMLFormElement {\
          constructor() { super(); this.x = this.foo; } n() { return this.elements.length; } }\
        customElements.define('my-f', F, { extends: 'form' });\
        class S extends HTMLSelectElement { constructor() { super(); this.x = this[0]; } }\
        customElements.define('my-s', S, { extends: 'select' });\
        const e = new F(), c = document.createElement('form', { is: 'my-f' }), s = new S();\
        console.log(e.localName, e.n(), c instanceof F, s.localName, s.length);\
        const o = Object.create(HTMLFormElement.prototype); o[0] = 1;\
        console.log(o.foo, o[0], f.a === f[0]);</script>";
    assert_eq!(lines(html), ["form 0 true select 0", "undefined 1 true"]);
}

#[test]
fn details_with_a_name_open_one_at_a_time() {
    let html = "<details id=a name=g open></details><details id=b name=g></details><script>\
        for (const d of [a, b]) d.ontoggle = (e) => console.log(d.id, e.newState, e.isTrusted);\
        b.open = true; console.log(a.open);\
        const c = document.createElement('details'); c.name = 'g'; c.open = true;\
        document.body.append(c); console.log(b.open, c.open);</script>";
    assert_eq!(lines(html), ["false", "true false", "b open true", "a closed true"]);
}

#[test]
fn tables_count_html_rows_only() {
    let html = "<table id=t><tr><td></table><script>\
        const x = document.createElementNS('urn:x', 'caption'); t.append(x); t.deleteCaption();\
        console.log(x.parentNode === t, t.caption);\
        try { t.caption = document.createElement('div'); } catch (e) { console.log(e.name); }\
        const r = document.createElement('tr'); \
          t.appendChild(document.createElement('div')).append(r);\
        console.log(r.rowIndex, t.rows[0].rowIndex);</script>";
    assert_eq!(lines(html), ["true null", "TypeError", "-1 0"]);
}

// --- M3 ---

#[test]
fn a_form_submits_into_the_frame_it_names() {
    let html = "<form id=f action=/r target=in><input name=q value='a b' dirname=q.dir dir=rtl>\
        <fieldset disabled><input name=off></fieldset></form>\
        <iframe name=in></iframe><script>const i = document.querySelector('iframe');\
        i.onload = () => { const l = i.contentWindow.location; \
          if (l.href !== 'about:blank') console.log(l.href); };\
        console.log([...new FormData(f)].join(';')); f.submit();</script>";
    assert_eq!(lines(html), ["q,a b;q.dir,rtl", "http://h/r?q=a+b&q.dir=rtl"]);
}

#[test]
fn without_a_target_the_embedder_navigates() {
    let doc = starfish_html::parse("<form id=f target=_self></form><script>f.submit()</script>");
    let loader: Rc<dyn ResourceLoader> = Rc::new(Files);
    let (mut s, _) = ScriptSession::start_realtime(doc, &base(), loader, Rc::default(), 800.0);
    assert!(matches!(s.take_requests()[..], [HostRequest::Submit(_)]));
}

#[test]
fn an_option_follows_its_attribute_until_a_script_picks() {
    let html = "<select id=s></select><script>const b = new Option('b');\
        s.append(new Option('a'), b); b.setAttribute('selected', ''); console.log(s.selectedIndex);\
        s.disabled = true; console.log(b.matches(':disabled'), s.selectedIndex);</script>";
    assert_eq!(lines(html), ["1", "true 1"]);
}

// --- M4 ---

#[cfg(feature = "canvas")]
#[test]
fn a_canvas_with_foreign_pixels_is_not_readable() {
    let html = "<canvas id=c></canvas><script>const x = c.getContext('2d');\
        const t = () => { try { x.getImageData(0, 0, 1, 1); } catch (e) { \
          return e.name === 'SecurityError'; } return false; };\
        const go = (src) => { const i = new Image(); i.src = src; i.onload = () => {\
          c.width = 9; x.drawImage(i, 0, 0); const d = t(); c.width = 9;\
          x.fillStyle = x.createPattern(i, 'repeat'); console.log(src, d, t()); }; };\
        for (const s of ['/own.png', 'http://other/a.png', '/moved.png']) go(s);</script>";
    starfish_js::set_image_sizer(|_, _| Some(starfish_layout::NaturalSize::of(6.0, 2.0)));
    assert_eq!(
        lines(html),
        ["/own.png false false", "http://other/a.png true true", "/moved.png true true"]
    );
}

// --- M5 ---

#[test]
fn async_and_defer_scripts_run_after_the_parser() {
    let html = "<script defer src=/defer.js></script><script async src=/async.js></script>\
        <script src=/first.js onload=\"console.log('load', event.isTrusted)\"></script>\
        <script src=/no.js onerror=\"console.log('error')\"></script>\
        <script>Promise.resolve().then(() => console.log('micro'));\
        document.addEventListener('DOMContentLoaded', () => console.log('dcl'));</script>\
        <script>console.log('last')</script>";
    let order = ["/first", "load true", "error", "micro", "last", "/async", "/defer", "dcl"];
    assert_eq!(run(html, 1), order);
}

#[test]
fn a_script_starts_when_it_gets_its_type() {
    let html = "<script id=s type=text/plain>console.log('ran')</script><script>\
        s.removeAttribute('type'); s.append(''); console.log('then');</script>\
        <svg><script href=/svg.js>console.log('not this')</script></svg>";
    assert_eq!(lines(html), ["ran", "then", "/svg"]);
}

// --- M6 ---

#[test]
fn a_frame_runs_a_javascript_url() {
    let html = "<iframe id=i src=\"javascript:'<b>made</b>'\"></iframe><script>let n = 0;\
        i.onload = () => { n++; console.log(n, i.contentDocument.body.innerHTML, \
          i.contentDocument.URL);\
          if (n === 1) i.src = 'javascript:void%20(parent.ran%20=%201)'; };\
        setTimeout(() => console.log(n, window.ran), 50);</script>";
    assert_eq!(lines(html), ["1 <b>made</b> about:blank", "1 1"]);
}

#[test]
fn srcdoc_resolves_against_the_page() {
    let html = "<iframe id=i srcdoc=\"<a href=x>x</a><script src=in.js></script>\"></iframe>\
        <script>onload = () => { const d = i.contentDocument;\
        console.log(d.baseURI, d.querySelector('a').href); };</script>";
    assert_eq!(lines(html), ["/d/in", "http://h/d/index.html http://h/d/x"]);
}

#[test]
fn a_moved_frame_loads_again() {
    let html = "<iframe id=i></iframe><div id=d></div><script>onload = () => {\
        i.contentDocument.body.textContent = 'old';\
        i.onload = () => console.log(i.contentDocument.body.textContent === ''); d.append(i); \
          };</script>";
    assert_eq!(lines(html), ["true"]);
}
