//! E146: nodes that move between documents, and what the shortcuts of large
//! pages (the index of ids, the kept child lists, the styles after a change of
//! the focus) must still answer.

use std::rc::Rc;

use starfish_js::run_scripts;
use starfish_net::{RouterLoader, Url};

/// The console lines of `js` run after `body`.
fn run(body: &str, js: &str) -> Vec<String> {
    let html = format!("<!DOCTYPE html><body>{body}<script>{js}</script>");
    let mut doc = starfish_html::parse(&html);
    let base = Url::parse("http://page.test/index.html").unwrap();
    let css = starfish_css::parse_stylesheet("input:focus { color: red } .big { height: 90px }");
    let out = run_scripts(&mut doc, &base, &RouterLoader::new(), Rc::new(vec![css]), 800.0);
    assert!(out.errors.is_empty(), "{:?}", out.errors);
    out.console.into_iter().map(|m| m.text).collect()
}

const TRY: &str = "const t = (f) => { try { return String(f()); } catch (e) { return e.name; } };";

/// E146-M1: a parent and then its child into the document of a frame; then the
/// frame goes, and what is left of it is refused, not read in another document.
#[test]
fn nodes_of_a_frame_that_is_gone_are_refused() {
    let js = format!(
        "{TRY} onload = () => {{\
           const f = document.querySelector('iframe'), d = f.contentDocument, b = d.body;\
           for (let i = 0; i < 300; i++) b.append(d.createElement('i'));\
           const p = document.createElement('p'), c = p.appendChild(document.createElement('b'));\
           b.append(p); b.append(c);\
           console.log(p.isConnected, c.parentNode === b, p.childNodes.length);\
           const last = b.appendChild(d.createElement('u'));\
           const w = d.createNodeIterator(b);\
           const it = document.createNodeIterator(b);\
           console.log(it.nextNode() === b, it.nextNode().localName, last.isEqualNode(c));\
           console.log(document.createElement('u').isEqualNode(last));\
           f.remove(); setTimeout(() => {{\
           const m = document.body, r = m.firstChild;\
           console.log(t(() => m.append(last)), t(() => m.insertBefore(last, r)),\
             t(() => r.replaceWith(last)), t(() => m.replaceChild(last, r)), \
               t(() => document.adoptNode(last)));\
           console.log(m.firstChild === r, last.parentNode === b); }}, 9);\
         }};"
    );
    assert_eq!(
        run("<p>one</p><iframe></iframe>", &js),
        [
            "true true 0",
            "true i false",
            "true",
            "TypeError TypeError TypeError TypeError TypeError",
            "true true",
        ]
    );
}

/// E146-M1: an argument's `toString` moves the node given before it.
#[test]
fn strings_are_made_before_nodes_are_taken() {
    let js = "onload = () => {\
        const d = document.querySelector('iframe').contentDocument, \
          n = document.createElement('b');\
        const a = document.querySelector('p');\
        a.append(n, { toString() { d.body.append(n); return 'x'; } }, 'y');\
        console.log(a.innerHTML, d.body.childNodes.length); };";
    assert_eq!(run("<p></p><iframe></iframe>", js), ["<b></b>xy 0"]);
}

