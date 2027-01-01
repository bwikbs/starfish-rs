//! E227: what scripts see of boxes that are placed by their anchor.

use starfish_net::{LocalLoader, Url};

/// The console lines of `js` in a page of `html`, where `at(id)` is the rect of an element.
fn run(html: &str, js: &str) -> Vec<String> {
    let at = "const at = (id) => { const r = document.getElementById(id).getBoundingClientRect(); return [r.x, r.y, r.width, r.height].join(' '); };";
    let style = "<style>body{margin:0}#cb{position:relative;width:200px;height:200px}#a{position:absolute;left:50px;top:60px;width:20px;height:30px;anchor-name:--a}#b{position:absolute;position-anchor:--a;width:10px;height:10px}</style>";
    let page = format!("{style}{html}");
    // (Scripts get the sheets from who loads the page.)
    let css: String = page.split("<style>").skip(1).filter_map(|s| s.split("</style>").next()).collect();
    let sheets = std::rc::Rc::new(vec![starfish_css::parse_stylesheet(&css)]);
    let mut doc = starfish_html::parse(&format!("<!DOCTYPE html>{page}<script>{at}{js}</script>"));
    let base = Url::parse("file:///x/").unwrap();
    let out = starfish_js::run_scripts(&mut doc, &base, &LocalLoader, sheets, 800.0);
    assert!(out.errors.is_empty(), "{:?}", out.errors);
    out.console.iter().map(|m| m.text.clone()).collect()
}

const TWO: &str = "<div id=cb><div id=a></div><div id=b></div></div>";

/// `TWO` with more style for the anchored box.
fn placed(css: &str, more: &str) -> Vec<String> {
    run(&format!("<style>{more}#b{{{css}}}</style>{TWO}"), "console.log(at('b'))")
}

#[test]
fn functions_areas_and_fallbacks() {
    assert_eq!(placed("left:anchor(right);top:anchor(bottom)", ""), ["70 90 10 10"]);
    assert_eq!(placed("left:calc(anchor(50%) + 1px);top:anchor(--none top, 7px);width:anchor-size(height)", ""), ["61 7 30 10"]);
    assert_eq!(placed("position-area:bottom right", ""), ["70 90 10 10"]);
    assert_eq!(placed("align-self:safe anchor-center;left:0", ""), ["0 70 10 10"]);
    // It is 200px wide to the left of the anchor, where there is 50px.
    let wide = "position-area:left;width:100px;position-try-fallbacks:flip-inline";
    assert_eq!(placed(wide, ""), ["70 70 100 10"]);
    let rule = "@position-try --t{left:0;top:0;width:9px}";
    assert_eq!(placed("left:0;width:300px;position-try-fallbacks:--t", rule), ["0 0 9 10"]);
    // An `!important` declaration wins over the rule.
    assert_eq!(placed("left:5px!important;width:300px;position-try-fallbacks:--t", rule), ["5 0 9 10"]);
}

#[test]
fn computed_insets_are_those_used() {
    let js = "const s = getComputedStyle(b); console.log(s.left, s.top, s.right, s.width);";
    assert_eq!(run(&format!("<style>#b{{left:anchor(right);top:10%}}</style>{TWO}"), js), ["70px 20px 120px 10px"]);
}

#[test]
fn a_box_goes_where_its_anchor_does() {
    let html = "<style>#s{width:100px;height:100px;overflow:auto}#in{height:900px;padding-top:50px}#c{width:20px;height:20px;anchor-name:--c}#b{position-anchor:--c;left:anchor(left);top:anchor(bottom)}</style>\
        <div id=cb><div id=s><div id=in><div id=c></div></div></div><div id=b></div></div>";
    let js = "console.log(at('b')); s.scrollTop = 30; requestAnimationFrame(() => requestAnimationFrame(() => {\
        console.log(at('b')); c.style.transform = 'translate(5px, 0)'; console.log(at('b')); }));";
    assert_eq!(run(html, js), ["0 70 10 10", "0 40 10 10", "5 40 10 10"]);
}

#[test]
fn a_popover_in_another_one() {
    let html = "<style>[popover]{position:absolute;inset:auto;margin:0;border:0;padding:0}#p{left:30px;top:30px;width:100px;height:100px}#b{position-area:bottom right}</style>\
        <div id=p popover><div id=a><div id=b popover></div></div></div>";
    let js = "p.showPopover(); b.showPopover(); console.log(at('b'), b.offsetLeft, b.offsetParent);";
    assert_eq!(run(html, js), ["100 120 10 10 100 null"]);
}

#[test]
fn a_container_query_for_the_fallback() {
    let html = "<style>#b{container-type:anchored;position-area:left;width:100px;position-try-fallbacks:flip-inline}\
        @container anchored(fallback:flip-inline){#in{width:33px}}</style>\
        <div id=cb><div id=a></div><div id=b><div id=in></div></div></div>";
    assert_eq!(run(html, "console.log(at('in').split(' ')[2])"), ["33"]);
}

#[test]
fn names_are_of_their_tree() {
    let js = "const r = h.attachShadow({ mode: 'open' });\
        r.innerHTML = '<style>:host{position:absolute;left:anchor(--a right, 1px)}</style>';\
        console.log(at('h').split(' ')[0]);\
        r.innerHTML = '<style>:host{position:absolute;left:0}</style>'; h.style.left = 'anchor(--a right, 1px)';\
        console.log(at('h').split(' ')[0]);";
    assert_eq!(run("<div id=cb><div id=a></div><div id=h></div></div>", js), ["1", "70"]);
}

#[test]
fn a_handler_attribute_named_as_a_function() {
    // (`onload` in there is the function, not the handler.)
    assert_eq!(run("<body onload='onload()'><script>function onload() { console.log('once'); }</script>", ""), ["once"]);
}

#[test]
fn a_rule_goes_back_to_what_was_there() {
    let rule = "@position-try --t{left:revert-layer;width:9px}";
    assert_eq!(placed("left:20px;top:0;width:300px;position-try-fallbacks:--t", rule), ["20 0 9 10"]);
}
