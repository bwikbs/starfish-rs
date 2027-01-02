//! E234: a page shows what it was until the new state is there, and then both.
#![cfg(feature = "js")]

use std::path::Path;

/// The colours at the middle of the two halves of a box, where `script` ends the picture.
fn shown(css: &str, script: &str) -> Vec<[u8; 3]> {
    let html = format!(
        "<!DOCTYPE html><html class=reftest-wait><style>html {{ view-transition-name: none }}
        #a {{ position: absolute; left: 0; top: 0; width: 20px; height: 20px; background: red; view-transition-name: a }}
        #a.b {{ left: 40px; background: lime }} {css}</style><body><div id=a></div><script>
        const a = document.getElementById('a'), done = () => document.documentElement.classList.remove('reftest-wait');
        {script}</script>"
    );
    let p = starfish_paint::render_html(&html, 100.0, Path::new("."));
    let at = |x: u32| {
        let c = p.pixel(x, 10).expect("in the page").demultiply();
        [c.red(), c.green(), c.blue()]
    };
    vec![at(10), at(50)]
}

const RED: [u8; 3] = [255, 0, 0];
const LIME: [u8; 3] = [0, 255, 0];
const WHITE: [u8; 3] = [255; 3];

#[test]
fn the_pseudo_elements_show_the_pictures() {
    let change = "document.startViewTransition(() => a.className = 'b').ready.then(done);";
    // (Without any animation it would be over at once.)
    let still = "::view-transition-group(*), ::view-transition-old(*), ::view-transition-new(*) { animation: none }
        @keyframes stay { to { color: red } } ::view-transition { animation: stay 300s }";
    // The group is where the element is now.
    assert_eq!(shown(&format!("{still} ::view-transition-new(a) {{ opacity: 0 }}"), change), [WHITE, RED]);
    assert_eq!(shown(&format!("{still} ::view-transition-old(a) {{ opacity: 0 }}"), change), [WHITE, LIME]);
    // By its class, from the type of the transition.
    let css = format!("{still} #a {{ view-transition-class: k }} ::view-transition-new(a) {{ opacity: 0 }}
        :root:active-view-transition-type(t)::view-transition-group(.k) {{ transform: none }}
        :root:active-view-transition-type(u)::view-transition-group(.k) {{ display: none }}");
    let typed = "document.startViewTransition({ types: ['t'], update() { a.className = 'b' } }).ready.then(done);";
    assert_eq!(shown(&css, typed), [RED, WHITE]);
}

#[test]
fn it_is_over_or_skipped() {
    let skip = "const t = document.startViewTransition(() => a.className = 'b'); t.ready.catch(() => {}); t.skipTransition(); t.finished.then(done);";
    assert_eq!(shown("", skip), [WHITE, LIME]);
    let none = "::view-transition-group(*), ::view-transition-old(*), ::view-transition-new(*) { animation: none }";
    let over = "document.startViewTransition(() => a.className = 'b').finished.then(() => document.activeViewTransition === null && done());";
    assert_eq!(shown(none, over), [WHITE, LIME]);
}
