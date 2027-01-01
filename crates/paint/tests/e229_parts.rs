//! E229: `::part()` and the names of a shadow tree, as scripts see them.
#![cfg(feature = "js")]

use starfish_paint::{LocalLoader, PageMessage, Url};

/// The console lines of `js` in a page with `css` and the custom elements `x-out`, which has an
/// `x-in` in its shadow tree, which has the part `a b`; `c(pseudo)` is the colour of that.
fn run(css: &str, outer: &str, inner: &str, js: &str) -> Vec<String> {
    let html = format!(
        "<!DOCTYPE html><style>{css}</style><x-out id=o><template shadowrootmode=open><style>{outer}</style>\
         <x-in exportparts='a: z, b'><template shadowrootmode=open><style>{inner}</style><p part='a b'>x</p></template></x-in></template></x-out>\
         <script>const i = o.shadowRoot.querySelector('x-in'), p = i.shadowRoot.querySelector('p');\
         const c = (e) => getComputedStyle(p, e).color; {js}</script>"
    );
    let base = Url::parse("file:///x/").unwrap();
    let load = || drop(starfish_paint::Page::load(&html, &base, 800.0, LocalLoader, Default::default()));
    let text = |m| match m {
        PageMessage::Console(_, text) | PageMessage::Error(text) => text,
    };
    starfish_paint::capture_console(load).1.into_iter().map(text).collect()
}

const LIME: &str = "rgb(0, 255, 0)";
const RED: &str = "rgb(255, 0, 0)";

#[test]
fn rules_reach_the_parts() {
    // The outer tree wins, but for what is important; a name is what the host gives out.
    assert_eq!(run("x-out::part(z) { color: lime }", "x-in::part(a) { color: red }", "p { color: blue }", "console.log(c())"), [LIME]);
    assert_eq!(run("x-out::part(z) { color: red }", "x-in::part(a b) { color: lime !important }", "", "console.log(c())"), [LIME]);
    assert_eq!(run("x-out::part(a), x-in::part(a), ::part(z):first-child { color: red }", "x-in::part(z) { color: red }", "p { color: lime }", "console.log(c())"), [LIME]);
    // `:host::part()` is among the rules of its own tree.
    assert_eq!(run("", "", "p[part] { color: red } :host::part(a) { color: lime } p { color: red }", "console.log(c())"), [LIME]);
    assert_eq!(run("", ":host::part(z) { color: lime }", "", "console.log(c())"), [LIME]);
    assert_eq!(run("x-out::part(b)::before { content: 'x'; color: lime }", "", "p { color: red }", "console.log(c(), c('::before'))"), [format!("{RED} {LIME}")]);
}

#[test]
fn changes_reach_the_parts() {
    let js = "c(); o.className = 'k'; console.log(c()); o.className = ''; console.log(c()); p.part.add('n'); i.setAttribute('exportparts', 'n'); console.log(c());";
    let css = ".k::part(z) { color: lime } x-out::part(n) { color: lime }";
    assert_eq!(run(css, "", "p { color: red }", js), [LIME, RED, LIME]);
}

#[test]
fn slots_and_hosts() {
    let css = ":host-context(x-out.k) p { color: lime } :has-slotted { color: lime }";
    let js = "const s = document.createElement('slot'); i.shadowRoot.append(s); const t = () => getComputedStyle(s).color + s.matches(':has-slotted');
        console.log(c()); o.className = 'k'; console.log(c()); console.log(t()); i.append('x'); console.log(t());";
    assert_eq!(run("", "x-in { color: red }", css, js), [RED.into(), LIME.into(), format!("{RED}false"), format!("{LIME}true")]);
}

#[test]
fn keyframes_are_of_their_tree() {
    let green = "@keyframes k { from, to { color: lime } }";
    let red = "@keyframes k { from, to { color: red } }";
    let by = "animation: k 9s";
    assert_eq!(run(red, &format!("{green} x-in::part(a) {{ {by} }}"), red, "console.log(c())"), [LIME]);
    // One without the name looks around it.
    assert_eq!(run(red, green, &format!("p {{ {by} }}"), "console.log(c(), p.getAnimations().length)"), [format!("{LIME} 1")]);
    assert_eq!(run(&format!("x-out::part(z) {{ {by} }}"), green, green, "console.log(p.getAnimations().length)"), ["0"]);
}
