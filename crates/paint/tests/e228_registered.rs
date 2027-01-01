//! E228: custom properties with a type, as scripts see them.
#![cfg(feature = "js")]

use starfish_paint::{LocalLoader, PageMessage, Url};

/// The console lines of `js` in a page with an element `p` in `o`; `v(el, name)` is a computed value.
fn run(css: &str, js: &str) -> Vec<String> {
    let html = format!(
        "<!DOCTYPE html><style>{css}</style><div id=o><div id=p></div></div><script>const v = (e, n) => getComputedStyle(e).getPropertyValue(n);{js}</script>"
    );
    let base = Url::parse("file:///x/").unwrap();
    let load = || drop(starfish_paint::Page::load(&html, &base, 800.0, LocalLoader, Default::default()));
    let text = |m| match m {
        PageMessage::Console(_, text) | PageMessage::Error(text) => text,
    };
    starfish_paint::capture_console(load).1.into_iter().map(text).collect()
}

#[test]
fn values_are_computed() {
    let css = "@property --l { syntax: '<length>'; inherits: false; initial-value: 1in }
        @property --c { syntax: '<color>'; inherits: true; initial-value: red }
        #o { --l: 9px; --c: blue } #p { font-size: 10px; --l: calc(2em + 1px); --u: var(--l); --w: Red; --c: 5px }";
    assert_eq!(run(css, "console.log(v(p, '--l'), v(p, '--u'), v(p, '--w'), v(p, '--c'), v(document.body, '--l'))"), ["21px 21px Red rgb(0, 0, 255) 96px"]);
    // The font cannot be in terms of what is in units of it, nor is there a fallback.
    let css = "@property --l { syntax: '<length>'; inherits: false; initial-value: 1px } #o { font-size: 20px } #p { --l: 2em; font-size: var(--l, 5px) }";
    assert_eq!(run(css, "console.log(v(p, 'font-size'), v(p, '--l'))"), ["20px 1px"]);
}

#[test]
fn scripts_register() {
    let js = "const r = (name, syntax, initialValue) => { try { CSS.registerProperty({ name, syntax, initialValue, inherits: false }); return 'ok'; } catch (e) { return e.name; } };
        p.style = '--a: 2cm; color: var(--b)';
        console.log(v(p, '--a'));
        console.log(r('--a', '<angle>', '1turn'), r('--a', '*'), r('b', '*'), r('--d', '<length>'), r('--b', '<color>', 'lime'));
        console.log(v(p, '--a'), v(p, 'color'));";
    assert_eq!(run("@property --a { syntax: '<length>'; inherits: false; initial-value: 1px }", js), ["75.5906px", "ok InvalidModificationError SyntaxError SyntaxError ok", "360deg rgb(0, 255, 0)"]);
}

#[test]
fn types_turn_into_each_other() {
    let css = "@property --l { syntax: '<length>'; inherits: false; initial-value: 0px } #p { width: var(--l) }";
    let js = "const a = p.animate({ '--l': ['10px', '30px'] }, 100); a.pause(); a.currentTime = 50;
        console.log(v(p, '--l'), v(p, 'width'));
        const b = p.animate({ '--n': ['10px', '30px'] }, 100); b.pause(); b.currentTime = 50;
        console.log(v(p, '--n'));";
    assert_eq!(run(css, js), ["20px 20px", "30px"]);
    // A shorter list goes on with functions that do nothing.
    let css = "@property --t { syntax: '<transform-list>'; inherits: false; initial-value: translateX(2px) }";
    let js = "const a = p.animate({ '--t': ['rotate(10deg)', 'rotate(20deg) scale(3)'] }, 100); a.pause(); a.currentTime = 50; console.log(v(p, '--t'));";
    assert_eq!(run(css, js), ["rotate(15deg) scale(2)"]);
}
