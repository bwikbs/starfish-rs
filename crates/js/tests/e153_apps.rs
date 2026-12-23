//! E153: what applications made with frameworks ask of the DOM.

use std::rc::Rc;

use starfish_js::run_scripts;
use starfish_net::{RouterLoader, Url};

/// The console lines of `js` run after `body`.
fn run(body: &str, js: &str) -> Vec<String> {
    let html = format!("<!DOCTYPE html><body>{body}<script>{js}</script>");
    let base = Url::parse("http://page.test/index.html").unwrap();
    let mut doc = starfish_html::parse(&html);
    let out = run_scripts(&mut doc, &base, &RouterLoader::new(), Rc::new(vec![]), 800.0);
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
            " inputc,changec,inputr2,changer2,inputc,changec,submitform,resetform",
            "false true false",
            " 6",
            "false own dispatchEvent",
        ]
    );
}
