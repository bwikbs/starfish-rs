//! E231: the rules, declarations and computed styles scripts read, and the order of what is
//! in a rule.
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
fn what_is_in_a_rule_counts_in_its_order() {
    let css = "p { --a: 1; & { --a: 2 } --a: 3; @media all { --b: 1 } --b: 2 }
        #no, .q { --c: 1; :is(&, b.no) { --c: 2 } --c: 3 } & { --d: 1 } :where(&) { --d: 2 }
        @media all { p { @supports (top: 0) { --e: 1 } --e: 2 } p { --f: 1 } }
        p::after { --g: 1; @media all { --g: 2 } }";
    let js = "const s = getComputedStyle(x), v = (n) => s.getPropertyValue(n);
        console.log(v('--a') + v('--b') + v('--c') + v('--d') + v('--e') + v('--f'), getComputedStyle(x, '::after').getPropertyValue('--g'));";
    assert_eq!(run(&format!("<!doctype html><style>{css}</style><p id=x class=q><script>{js}</script>")), ["322221 2"]);
}

#[test]
fn nested_rules_through_scripts() {
    let css = ".a { color: red; .b { color: green } > .c, &.d { top: 1px } left: 2px }";
    let js = "const r = s.sheet.cssRules[0], tried = (f) => { try { f(); } catch (e) { console.log(e.name); } };
        console.log(r.cssText); r.insertRule('z-index: 3; zz: 1'); r.deleteRule(1); r.style = 'color: lime; &.e { color: red }';
        console.log(r.cssText.replace(/\\s+/g, ' '), r.cssRules[0].constructor.name);
        tried(() => r.insertRule('@font-face {}')); tried(() => r.insertRule('zz: 1')); tried(() => s.sheet.insertRule());";
    let want = ".a {\n  color: red;\n  & .b { color: green; }\n  & > .c, &.d { top: 1px; }\n  left: 2px;\n}";
    let after = ".a { color: lime; z-index: 3; & > .c, &.d { top: 1px; } left: 2px; } CSSNestedDeclarations";
    assert_eq!(run(&format!("<style id=s>{css}</style><script>{js}</script>")), [want, after, "HierarchyRequestError", "SyntaxError", "TypeError"]);
}

#[test]
fn a_changed_style_element_is_read_again() {
    let js = "const at = () => getComputedStyle(d).top, add = () => s.sheet.insertRule('#d { top: 1px }'), out = [];
        add(); s.textContent = ''; out.push(at()); s.textContent = ' '; out.push(at()); add(); out.push(at());
        s.append(''); out.push(at()); add(); out.push(at()); s.textContent = ''; out.push(at()); console.log(out.join());";
    let page = format!("<style id=s></style><p id=d style='position:absolute'><script>{js}</script>");
    assert_eq!(run(&page.replace("getComputedStyle(d).top", "getComputedStyle(d).top === '1px'")), ["true,false,true,false,true,false"]);
}

#[test]
fn declarations_keep_their_order_and_shorthands() {
    let js = "const s = document.createElement('p').style, w = (t) => { s.cssText = t; return s.cssText; };
        w('padding-top: 1px; padding-block-start: 2px'); s.paddingTop = '1px'; console.log(s.cssText);
        console.log(w('color: red !important; color: blue'), w('margin: 1px; margin-inline: 1px; margin-block: 1px; margin-inline-end: 1px'));
        console.log(w('list-style: none inside'), w('list-style: circle inside'), w('all: unset; color: unset; top: 0'));
        try { s.setProperty('top'); } catch (e) { console.log(e.name); }";
    let sides = "margin: 1px; margin-inline-start: 1px; margin-block: 1px; margin-inline-end: 1px;";
    assert_eq!(run(&format!("<script>{js}</script>")), [
        "padding-block-start: 2px; padding-top: 1px;",
        &format!("color: red !important; {sides}"),
        "list-style: inside none; list-style: inside circle; all: unset; top: 0px;",
        "TypeError",
    ]);
}

#[test]
fn computed_insets_and_boxless_pseudo_elements() {
    let html = "<!doctype html><style>p::before { width: 5px; color: lime } p::after { display: contents; content: 'x' }</style>\
        <div style='width:200px;height:100px'><p id=p style='position:relative;top:10%;left:25%'>";
    let js = "const s = getComputedStyle(p), b = getComputedStyle(p, '::\\\\62 efore'), a = getComputedStyle(p, '::after');
        console.log(s.top, s.bottom, s.right, b.width, b.color, b.content, a.width, getComputedStyle(p, '::zz').length, s.item === b.item);";
    assert_eq!(run(&format!("{html}<script>{js}</script>")), ["10px -10px -50px 5px rgb(0, 255, 0) normal auto 0 true"]);
}

#[test]
fn style_elements_say_when_they_are_there() {
    let on = "onload=\"console.log('load', id)\" onerror=\"console.log('error', id)\"";
    let page = format!(
        "<!doctype html><style id=a {on}></style><style id=b {on}>@import 'zz:x'</style><link id=c rel=stylesheet href='data:text/plain,p{{}}' {on}>\
         <script>const l = document.createElement('style'); l.onload = () => console.log('no'); document.head.append(l); l.remove()</script>"
    );
    let mut got = run(&page);
    got.sort();
    assert_eq!(got, ["error b", "error c", "load a"]);
}

#[test]
fn the_caret_at_a_point() {
    let js = "const r = new Range(); r.setStart(t.firstChild, 2); r.setEnd(t.firstChild, 3); const c = r.getBoundingClientRect();
        const at = (x) => document.caretPositionFromPoint(x, c.y + c.height / 2), l = at(c.x + 1), e = at(c.right - 1);
        console.log(l.offsetNode === t.firstChild, l.offset, e.offset, l.getClientRect().x === c.x, document.caretPositionFromPoint(-1, 0));
        console.log(document.caretRangeFromPoint(i.offsetLeft + 1, i.offsetTop + 1).startContainer.nodeName);";
    let html = "<body style='margin:0'><p id=t style='margin:0'>abcdef</p><canvas id=i width=9 height=9></canvas>";
    assert_eq!(run(&format!("{html}<script>{js}</script>")), ["true 2 3 true null", "BODY"]);
}
