//! E100-M4: `element.animate()` effects sampled at the render clock — the
//! `--at` clock of a loaded page and the window clock of a live one.

#![cfg(feature = "js")] // E104-M5: every test here runs a script
use std::rc::Rc;

use starfish_paint::{render_document_at, LocalLoader, MediaPrefs, Page, Pixmap, Url};

/// A 100×100 blue box over white, then a 100×20 red bar at y 100.
const PAGE: &str = "<!doctype html><body style='margin:0;background:#fff'>\
    <div id=b style='width:100px;height:100px;background:rgb(0,0,255)'></div>\
    <div id=d style='width:100px;height:20px;background:rgb(255,0,0)'></div><script>\
    const b = document.getElementById('b');";

fn base() -> Url {
    Url::parse("http://example.com/").unwrap()
}

fn render(script: &str, at: f32) -> Pixmap {
    let html = format!("{PAGE}{script}</script>");
    render_document_at(&html, &base(), 200.0, &LocalLoader, at)
}

fn px(pm: &Pixmap, x: u32, y: u32) -> (u8, u8, u8) {
    let p = pm.pixel(x, y).expect("in bounds");
    (p.red(), p.green(), p.blue())
}

/// The box's red channel (white over blue: 255 × (1 − opacity)) is `red`.
#[track_caller]
fn assert_red(pm: &Pixmap, red: u8) {
    let (r, _, b) = px(pm, 50, 50);
    assert!(
        r.abs_diff(red) <= 1 && b == 255,
        "box ({r}, _, {b}), want red {red}"
    );
}

#[test]
fn animate_opacity_samples_at_the_render_clock() {
    let s = "b.animate([{opacity: 0}, {opacity: 1}], 1000);";
    assert_red(&render(s, 0.0), 255);
    assert_red(&render(s, 0.5), 128); // half transparent
    assert_red(&render(s, 1.5), 0); // no fill: back to the base value
}

#[test]
fn fill_forwards_holds_the_last_keyframe() {
    let s = |fill| {
        format!(
            "b.animate([{{opacity: 1}}, {{opacity: 0.5}}], {{duration: 1000, fill: '{fill}'}});"
        )
    };
    assert_red(&render(&s("forwards"), 0.5), 64);
    assert_red(&render(&s("forwards"), 3.0), 128);
    assert_red(&render(&s("none"), 3.0), 0);
}

#[test]
fn pause_freezes_and_finished_resolves() {
    // Paused at 250 ms; the clock before the pause still runs.
    let s = "const a = b.animate([{opacity: 0}, {opacity: 1}], 1000);\
             setTimeout(() => a.pause(), 250);";
    assert_red(&render(s, 0.1), 230);
    assert_red(&render(s, 0.5), 191);
    assert_red(&render(s, 5.0), 191);
    // `finished` resolves at the end (the load drains the timeline to it).
    let s = "const a = b.animate({opacity: [0, 1]}, 500);\
             a.finished.then(() => document.getElementById('d').style.background = 'rgb(0,255,0)');";
    assert_eq!(px(&render(s, 0.0), 50, 110), (0, 255, 0));
}

#[test]
fn per_keyframe_easing_is_exact() {
    // `steps(1)` from the first keyframe holds it for the whole segment.
    let s = "b.animate([{opacity: 0, easing: 'steps(1)'}, {opacity: 0.5}, {opacity: 1}], 1000);";
    assert_red(&render(s, 0.4), 255);
    assert_red(&render(s, 0.75), 64); // linear second half: 0.75
}

#[test]
fn live_page_repaints_a_running_animation() {
    let html = format!("{PAGE}b.animate([{{opacity: 0}}, {{opacity: 1}}], 1000);</script>");
    let loader = Rc::new(LocalLoader);
    let mut page = Page::load_live(&html, &base(), 200.0, loader, MediaPrefs::default());
    let (first, info) = page.render(200.0, 0.0);
    assert!(info.animated);
    assert_red(&first, 255);
    page.advance(0.25);
    let (frame, _) = page
        .render_changed(200.0, 0.25)
        .expect("the animation repaints");
    assert_red(&frame, 191);
    page.advance(1.0);
    let (end, _) = page
        .render_changed(200.0, 1.25)
        .expect("back to the base value");
    assert_red(&end, 0);
    // Finished, no fill: nothing changes any more.
    assert!(page.render_changed(200.0, 2.0).is_none());
}

const CSS_PAGE: &str = "<!doctype html><html class=reftest-wait><style>\
    @keyframes k { from { opacity: 0 } to { opacity: 1 } }\
    #b { width: 100px; height: 100px; background: rgb(0,0,255) }\
    .k { animation: k 1s linear }\
    .t { transition: opacity 1s linear } .t:hover { opacity: 0.5 }\
    </style><body style='margin:0;background:#fff'>";

/// E139-M1: the picture of a test page is of the moment it asks for it, with
/// the CSS animation as the script left it.
#[test]
fn a_test_page_is_shown_when_it_stops_to_wait() {
    starfish_paint::set_test_rendered(true);
    let shot = |script: &str| {
        let html = format!("{CSS_PAGE}<div id=b class=k></div><script>\
            const [a] = b.getAnimations(), done = () => document.documentElement.className = '';\
            {script}</script>");
        let page = Page::load(&html, &base(), 200.0, LocalLoader, MediaPrefs::default());
        page.render(200.0, page.shown_at()).0
    };
    assert_red(&shot("setTimeout(done, 250)"), 191);
    assert_red(&shot("a.ready.then(() => { a.cancel(); requestAnimationFrame(done) })"), 0);
    assert_red(&shot("a.pause(); a.currentTime = 500; setTimeout(done, 100)"), 128);
    starfish_paint::set_test_rendered(false);
}

/// E139-M2: in a window, a transition starts when the style changes, and the
/// page is still once it is over.
#[test]
fn hovering_transitions_from_the_moment_it_starts() {
    let html = format!("{CSS_PAGE}<div id=b class=t></div><script>0</script>");
    let prefs = MediaPrefs::default();
    let mut page = Page::load_live(&html, &base(), 200.0, Rc::new(LocalLoader), prefs);
    let (first, info) = page.render(200.0, 0.0);
    assert_red(&first, 0);
    assert!(!info.animated);
    page.advance(5.0);
    let hover = page.fragment_target("b");
    page.set_interaction(starfish_paint::Interaction { hover, ..Default::default() });
    page.advance(0.0);
    let shown = |page: &Page, at: f32| page.render(200.0, at).0;
    assert_red(&shown(&page, 5.0), 0);
    page.advance(0.5);
    assert_red(&shown(&page, 5.5), 64);
    page.advance(1.0);
    let (end, info) = page.render(200.0, 6.5);
    assert_red(&end, 128);
    assert!(!info.animated);
}

/// E139-M12: the picture is of one moment: a loader a script took away is not
/// in it, nor is a page shown before a script heard of an animation's end.
#[test]
fn the_picture_is_of_the_moment_of_the_document() {
    let shot = |script: &str, at: f32| {
        let html = format!("{CSS_PAGE}<div id=b class=k></div><script>{script}</script>");
        let page = Page::load(&html, &base(), 200.0, LocalLoader, MediaPrefs::default());
        page.render(200.0, at).0
    };
    assert_red(&shot("setTimeout(() => b.className = '', 500)", 0.0), 0);
    assert_red(&shot("b.onanimationend = () => b.className = ''", 0.0), 0);
    assert_red(&shot("setTimeout(() => document.title = 'x', 500)", 0.0), 128);
    assert_red(&shot("0", 0.25), 191);
    assert_red(&shot("b.className = 't'; b.offsetTop; b.style.opacity = 0", 0.75), 191);
}
