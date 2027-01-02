//! E236: counter styles and counters as scripts see them.
#![cfg(feature = "js")]

use starfish_paint::{DataLoader, PageMessage, Url};

fn run(html: &str) -> Vec<String> {
    let base = Url::parse("file:///x/").unwrap();
    let load = || drop(starfish_paint::Page::load(html, &base, 800.0, DataLoader, Default::default()));
    let text = |m| match m {
        PageMessage::Console(_, text) | PageMessage::Error(text) => text,
    };
    starfish_paint::capture_console(load).1.into_iter().map(text).collect()
}

#[test]
fn a_counter_style_rule_is_read_and_changed() {
    let css = "@counter-style a { system: cyclic; symbols: x y; suffix: ' ' } @counter-style none { symbols: z }";
    let js = "const rules = s.sheet.cssRules, r = rules[0];
        console.log(rules.length, r.constructor.name, r.name, r.system, r.symbols, r.pad === '');
        r.system = 'fixed 3'; console.log(r.system);  // another algorithm: not taken
        r.symbols = 'p q r'; r.suffix = 'inherit'; r.name = 'decimal'; console.log(r.symbols, r.suffix, r.name);
        r.name = 'b'; console.log(r.cssText);";
    assert_eq!(run(&format!("<!doctype html><style id=s>{css}</style><script>{js}</script>")), [
        "1 CSSCounterStyleRule a cyclic x y true",
        "cyclic",
        "p q r \" \" a",
        "@counter-style b { system: cyclic; symbols: p q r; suffix: \" \"; }",
    ]);
}

#[test]
fn what_a_marker_computes_to() {
    let html = "<!doctype html><style>li { text-transform: uppercase } #b::marker { float: left; color: lime }</style><li id=a>x<li id=b>y";
    let js = "for (const e of [a, b]) { const s = getComputedStyle(e, '::marker');
        console.log(s.textTransform, s.unicodeBidi, s.fontVariantNumeric, s.float, s.color, s.display, s.width === 'auto'); }";
    assert_eq!(run(&format!("{html}<script>{js}</script>")), [
        "none isolate tabular-nums none rgb(0, 0, 0) block false",
        "none isolate tabular-nums none rgb(0, 255, 0) block false",
    ]);
}

/// CSS Lists 3 §4.4.1: a counter goes on beside the element that made it, but a list in a list
/// does not change the numbers after it.
#[test]
fn a_counter_goes_on_to_the_siblings() {
    let html = "<!doctype html><style>#t { counter-reset: c 1 } i { counter-increment: c } i::before { content: counter(c) }
        li { list-style-position: inside }</style>
        <div id=t><i></i><i style='counter-reset: c 98'></i><i></i></div><ol><li><ol start=99><li></ol><li id=l></ol>";
    let js = "const w = e => e.getBoundingClientRect().width, [a, b, c] = t.children;
        console.log(w(b) > w(a), w(c) > w(b), getComputedStyle(l, '::marker').width === getComputedStyle(l.parentNode.firstChild, '::marker').width);";
    assert_eq!(run(&format!("{html}<script>{js}</script>")), ["true true true"]);
}
