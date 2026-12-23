//! E153: what applications made with frameworks ask of the DOM.

use std::rc::Rc;

use starfish_js::run_scripts;
use starfish_net::{RouterLoader, Url};

/// The console lines of `js` run after `body`.
fn run(body: &str, js: &str) -> Vec<String> {
    run_with("", body, js)
}

fn run_with(css: &str, body: &str, js: &str) -> Vec<String> {
    let html = format!("<!DOCTYPE html><body>{body}<script>{js}</script>");
    let base = Url::parse("http://page.test/index.html").unwrap();
    let mut doc = starfish_html::parse(&html);
    let sheets = Rc::new(vec![starfish_css::parse_stylesheet(css)]);
    let out = run_scripts(&mut doc, &base, &RouterLoader::new(), sheets, 800.0);
    assert!(out.errors.is_empty(), "{:?}", out.errors);
    out.console.into_iter().map(|m| m.text).collect()
}

/// E153-M2: React puts a `value` and a `checked` on each control to know what a script set:
/// what the browser does itself does not go through them, nor through functions a page put
/// in the place of those of the DOM.
#[test]
fn the_browser_does_not_use_what_a_page_redefined() {
    let js = "const log = [], $ = (s) => document.querySelector(s);\
        const own = (e, k) => { const P = Object.getOwnPropertyDescriptor(\
            HTMLInputElement.prototype, k);\
          Object.defineProperty(e, k, { configurable: true, get() { return P.get.call(this); },\
            set(v) { log.push(k + v); P.set.call(this, v); } }); };\
        for (const e of document.querySelectorAll('input')) { own(e, 'checked'); own(e, 'value'); }\
        const events = []; for (const t of ['input', 'change', 'submit', 'reset'])\
          addEventListener(t, (e) => { events.push(t + (e.target.id || e.target.localName));\
            if (t === 'submit') e.preventDefault(); });\
        for (const P of [EventTarget.prototype, HTMLElement.prototype, HTMLFormElement.prototype])\
          for (const k of ['dispatchEvent', 'click', 'requestSubmit', 'reset', 'focus'])\
            if (Object.hasOwn(P, k)) { const f = P[k];\
              P[k] = function (...a) { log.push('own ' + k); return f.apply(this, a); }; }\
        const click = (s) => $(s).dispatchEvent(new MouseEvent('click', { bubbles: true,\
          cancelable: true }));\
        click('#c'); click('#r2'); click('label'); click('#s'); click('#z');\
        console.log(log.filter((l) => l !== 'own dispatchEvent').join(), events.join());\
        console.log($('#c').checked, $('#r1').checked, $('#r2').checked);\
        log.length = 0; $('#n').stepUp(); $('#n').valueAsNumber += 2; $('#n').valueAsNumber;\
        console.log(log.join(), $('#n').value);\
        $('#c').addEventListener('click', (e) => e.preventDefault());\
        click('#c'); console.log($('#c').checked, log.join());";
    let body = "<form><input type=checkbox id=c><input type=radio name=r id=r1 checked>\
        <input type=radio name=r id=r2><label for=c>l</label><input type=number id=n value=3>\
        <button id=s>s</button><button type=reset id=z>z</button></form>";
    assert_eq!(
        run(body, js),
        [
            "inputc,changec,inputr2,changer2,inputc,changec,submitform,resetform",
            "false true false",
            "6",
            "false own dispatchEvent",
        ]
    );
}

/// E153-M7: what follows `:checked` is restyled when only the state of the control changed.
#[test]
fn rules_after_checked_follow_the_state() {
    let js = "const s = getComputedStyle(p), out = [s.color]; c.checked = true; out.push(s.color);\
        c.click(); out.push(s.color); console.log(out.join(' '));";
    let css = "p { color: red } :checked + p { color: blue }";
    let (red, blue) = ("rgb(255, 0, 0)", "rgb(0, 0, 255)");
    assert_eq!(
        run_with(css, "<input type=checkbox id=c><p id=p>x</p>", js),
        [format!("{red} {blue} {red}")]
    );
}

/// E153-M8: a value that is there already is not written again.
#[test]
fn the_same_style_is_no_change() {
    let js = "const m = new MutationObserver(() => {}); m.observe(d, { attributes: true });\
        d.style.display = 'none'; d.style.setProperty('color', 'red');\
        console.log(m.takeRecords().length, d.getAttribute('style'));\
        d.style.setProperty('display', 'none', 'important'); d.style.margin = '1px';\
        d.style.margin = '1px'; console.log(m.takeRecords().length, d.getAttribute('style'));";
    assert_eq!(
        run("<div id=d style='display:none;color:red'></div>", js),
        [
            "0 display:none;color:red",
            "2 display: none !important; color: red; margin: 1px;",
        ]
    );
}

/// E153-M8: `autofocus` in a shadow tree that was made while the document was parsed.
#[test]
fn autofocus_in_a_shadow_tree() {
    let js = "const r = d.attachShadow({ mode: 'open' }); r.innerHTML = '<input autofocus>';\
        setTimeout(() => console.log(document.activeElement.id,\
            r.activeElement === r.firstChild), 50);";
    assert_eq!(run("<div id=d></div>", js), ["d true"]);
}

/// E153-M8: `closest` and the form of a control do not look out of a shadow tree.
#[test]
fn closest_stays_in_its_tree() {
    let js = "const r = d.attachShadow({ mode: 'open' }); r.innerHTML = '<p><input></p>';\
        const i = r.querySelector('input');\
        console.log(i.closest('form'), i.form, i.closest('p') === r.firstChild);";
    assert_eq!(run("<form><div id=d></div></form>", js), ["null null true"]);
}

/// E153-M9: SVG's names keep their case in `innerHTML` and in clones.
#[test]
fn svg_names_keep_their_case() {
    let js = "const svg = '<svg viewBox=\"0 0 1 1\"><linearGradient></linearGradient></svg>';\
        d.innerHTML = svg; const c = d.firstChild.cloneNode(true);\
        console.log(d.innerHTML === svg, c.outerHTML === svg, c.getAttribute('viewBox'));\
        d.innerHTML = '<P CLASS=a>'; console.log(d.innerHTML);";
    assert_eq!(run("<div id=d></div>", js), ["true true 0 0 1 1", "<p class=\"a\"></p>"]);
}

/// E153-M9: a matrix of a CSS transform.
#[cfg(feature = "canvas")]
#[test]
fn matrices_of_transforms() {
    let js = "const m = (t) => { try { return String(new DOMMatrix(t)); } catch (e) { return e.name; } };\
        console.log(['none', 'translate(10px, 20px) scale(2)', 'matrix(1,0,0,1,5,6)', 'rotate(1turn', 'x']\
        .map(m).join(' | '));";
    let want = "matrix(1, 0, 0, 1, 0, 0) | matrix(2, 0, 0, 2, 10, 20) | matrix(1, 0, 0, 1, 5, 6) | \
        SyntaxError | SyntaxError";
    assert_eq!(run("", js), [want]);
}
