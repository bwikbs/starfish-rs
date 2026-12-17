//! E108-M1: element interfaces (`html.js`) and what images and links load
//! (`resource.rs`), through the public API.

use std::rc::Rc;

use starfish_js::{run_scripts, HostRequest, ScriptSession};
use starfish_net::{LoadError, Resource, ResourceLoader, Url};

/// `/*.png` and `/*.css` exist unless the name starts with `no`.
struct Files;

impl ResourceLoader for Files {
    fn fetch(&self, url: &Url) -> Result<Resource, LoadError> {
        if url.path().starts_with("/no") {
            return Err(LoadError::NotFound(url.clone()));
        }
        Ok(Resource { bytes: Vec::new(), content_type: None, final_url: None, headers: Vec::new() })
    }
}

fn base() -> Url {
    Url::parse("http://h/index.html").unwrap()
}

fn lines(html: &str) -> Vec<String> {
    starfish_js::set_image_sizer(|url, loader| loader.fetch(url).ok().map(|_| starfish_layout::NaturalSize::of(60.0, 20.0)));
    let mut doc = starfish_html::parse(html);
    let out = run_scripts(&mut doc, &base(), &Files, Rc::new(Vec::new()), 800.0);
    assert!(out.errors.is_empty(), "{:?}", out.errors);
    out.console.into_iter().map(|m| m.text).collect()
}

#[test]
fn images_and_links_fire_load_or_error() {
    let html = "<img id=p src=/p.png onload=\"console.log('p', p.naturalWidth, p.offsetWidth)\">\
        <link rel=stylesheet href=/no.css onerror=\"console.log('no css')\">\
        <script>const L = console.log; L(p.complete, p.offsetWidth);\
        const i = new Image(); i.onload = () => L('new', i.complete, i.naturalHeight, i.width, i.currentSrc);\
        i.src = '/a.png'; L(i.complete);\
        const n = new Image(); n.onerror = () => L('broken', n.complete, n.naturalWidth); n.src = '/no.png';\
        const l = document.createElement('link'); l.onload = () => L('css'); l.rel = 'stylesheet';\
        l.href = '/a.css'; document.head.append(l);\
        const old = new Image(); old.onload = () => L('once', old.src); old.src = '/1.png'; old.src = '/2.png';\
        addEventListener('load', () => L('window', p.complete));</script>";
    assert_eq!(
        lines(html),
        [
            "false 0",
            "false",
            "new true 20 60 http://h/a.png",
            "broken true 0",
            "css",
            "once http://h/2.png",
            "p 60 60",
            "no css",
            "window true",
        ]
    );
}

#[test]
fn an_image_that_loads_the_same_url_again_fires_again() {
    let html = "<script>const i = new Image(); let n = 0;\
        i.onload = () => { console.log(++n); if (n < 3) i.src = '/a.png'; }; i.src = '/a.png';\
        new Image().decode().catch((e) => console.log(e.name));</script>";
    assert_eq!(lines(html), ["EncodingError", "1", "2", "3"]);
}

#[test]
fn attributes_are_reflected() {
    let html = "<a id=a rel=next></a><img id=i loading=LAZY><script>\
        a.target = '_top'; i.alt = 'x'; i.isMap = true; i.crossOrigin = 'bad'; a.ariaLabel = 'l';\
        const d = document.createElement('td'); d.colSpan = 3; d.rowSpan = -1;\
        console.log(a.rel, a.getAttribute('target'), i.loading, i.decoding, i.hasAttribute('ismap'),\
        i.crossOrigin, a.getAttribute('aria-label'), a.ariaHidden, d.colSpan, d.rowSpan,\
        new Option('t', 'v', true).outerHTML, new Audio() instanceof HTMLAudioElement);</script>";
    assert_eq!(
        lines(html),
        ["next _top lazy auto true anonymous l null 3 1 <option value=\"v\" selected=\"\">t</option> true"]
    );
}

#[test]
fn forms_and_their_controls() {
    let html = "<form id=f><input name=a id=a><label id=l for=a></label><select id=s><option>x</select>\
        <button id=b value=v></button></form><input form=f id=o><script>const L = console.log;\
        L(f.length, f.elements.a === a, f.elements[3] === o, 'zz' in f.elements, o.form === f, l.control === a, a.labels.length);\
        f.addEventListener('submit', (e) => { L('submit', e.submitter && e.submitter.id); e.preventDefault(); });\
        f.requestSubmit(b); f.requestSubmit();\
        s.add(new Option('y'), 0); s.remove(1); L(s.options.length, s.value, f.method, a.maxLength, a.size);</script>";
    assert_eq!(
        lines(html),
        ["4 true true false true true 1", "submit b", "submit null", "1 y get -1 20"]
    );
}

#[test]
fn inputs_as_numbers_and_dates() {
    let html = "<input type=number id=n min=1 max=10 step=3 value=4><script>const L = console.log, r = [];\
        for (const f of ['stepUp', 'stepUp', 'stepUp', 'stepDown']) { n[f](); r.push(n.value); }\
        const w = document.createElement('input'), round = (t, v) => { w.type = t; w.value = v;\
        const x = w.valueAsNumber; w.valueAsNumber = x; r.push(x + '=' + w.value); };\
        round('date', '2024-02-29'); round('date', '2023-02-29'); round('month', '2024-03');\
        round('week', '2020-W53'); round('time', '12:30'); L(r.join());</script>";
    assert_eq!(
        lines(html),
        ["7,10,10,7,1709164800000=2024-02-29,NaN=,650=2024-03,1609113600000=2020-W53,45000000=12:30"]
    );
}

#[test]
fn tables_and_dialogs() {
    let html = "<table id=t><tbody><tr><td>1</table><dialog id=d></dialog><script>const L = console.log;\
        const rows = t.rows, r = t.insertRow(); r.insertCell(); t.createTHead().insertRow(0); t.createCaption();\
        L(rows.length, r.rowIndex, r.sectionRowIndex, t.tBodies.length, t.firstChild === t.caption);\
        t.deleteRow(0); L(rows.length); try { t.deleteRow(9); } catch (e) { L(e.name); }\
        d.onclose = 0; d.addEventListener('close', () => L('closed', d.returnValue));\
        d.showModal(); try { d.show(); } catch (e) { L(e.name); } d.close('v'); L(d.open);</script>";
    assert_eq!(
        lines(html),
        ["3 2 1 1 true", "2", "IndexSizeError", "InvalidStateError", "false", "closed v"]
    );
}

#[test]
fn submit_asks_the_embedder() {
    let html = "<form id=f></form><script>f.submit();</script>";
    let loader: Rc<dyn ResourceLoader> = Rc::new(Files);
    let doc = starfish_html::parse(html);
    let (mut s, _) =
        ScriptSession::start_realtime(doc, &base(), loader, Rc::new(Vec::new()), 800.0);
    assert!(matches!(s.take_requests()[..], [HostRequest::Submit(_)]));
}
