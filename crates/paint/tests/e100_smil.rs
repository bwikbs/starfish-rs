//! E100-M3: SMIL animations render at the `--at` clock — the same page at
//! t=0 and t=1s gives different, correct pixels.

use starfish_paint::{render_document_at, MediaPrefs, Page, Pixmap, RouterLoader, Url};

fn render(svg: &str, at: f32) -> Pixmap {
    let html = format!("<body style=margin:0><svg width=200 height=100>{svg}</svg>");
    let base = Url::parse("about:blank").unwrap();
    render_document_at(&html, &base, 300.0, &RouterLoader::new(), at)
}

fn rgb(p: &Pixmap, x: u32, y: u32) -> (u8, u8, u8) {
    let c = p.pixel(x, y).unwrap();
    (c.red(), c.green(), c.blue())
}

const RED: (u8, u8, u8) = (255, 0, 0);
const BLUE: (u8, u8, u8) = (0, 0, 255);
const WHITE: (u8, u8, u8) = (255, 255, 255);

#[test]
fn animate_x_moves_the_rect() {
    let svg = r#"<rect x="0" width="20" height="20" fill="red">
        <animate attributeName="x" from="0" to="100" dur="1s" fill="freeze"/></rect>"#;
    let (t0, t1) = (render(svg, 0.0), render(svg, 1.0));
    assert_eq!((rgb(&t0, 10, 10), rgb(&t0, 110, 10)), (RED, WHITE));
    assert_eq!((rgb(&t1, 10, 10), rgb(&t1, 110, 10)), (WHITE, RED));
    // Half way, between the two.
    let half = render(svg, 0.5);
    assert_eq!((rgb(&half, 60, 10), rgb(&half, 10, 10)), (RED, WHITE));
}

#[test]
fn animate_transform_translates() {
    let svg = r#"<rect width="20" height="20" fill="red" transform="translate(0 50)">
        <animateTransform attributeName="transform" type="translate" from="0 0" to="100 0"
            dur="2s" additive="sum" fill="freeze"/></rect>"#;
    let (t0, t1) = (render(svg, 0.0), render(svg, 1.0));
    assert_eq!((rgb(&t0, 10, 60), rgb(&t0, 60, 60)), (RED, WHITE));
    assert_eq!((rgb(&t1, 10, 60), rgb(&t1, 60, 60)), (WHITE, RED));
}

#[test]
fn animate_fill_changes_the_color() {
    let svg = r#"<rect width="20" height="20" fill="red" style="fill:red">
        <animate attributeName="fill" from="red" to="blue" dur="1s" fill="freeze"/></rect>"#;
    assert_eq!(rgb(&render(svg, 0.0), 10, 10), RED);
    assert_eq!(rgb(&render(svg, 1.0), 10, 10), BLUE);
    let (r, _, b) = rgb(&render(svg, 0.5), 10, 10);
    assert!(
        (120..=135).contains(&r) && (120..=135).contains(&b),
        "{r} {b}"
    );
}

#[test]
fn set_and_animate_motion() {
    let svg = r#"<rect width="20" height="20" fill="red" visibility="visible">
        <set attributeName="width" to="200" begin="1s"/>
        <animateMotion path="M0 0 H 100" dur="1s" begin="2s"/></rect>"#;
    assert_eq!(rgb(&render(svg, 0.0), 100, 10), WHITE);
    assert_eq!(rgb(&render(svg, 1.0), 100, 10), RED);
    let t = render(svg, 2.5); // moved 50 right
    assert_eq!((rgb(&t, 45, 10), rgb(&t, 55, 10)), (WHITE, RED));
}

#[test]
fn smil_pages_repaint_over_time() {
    let html = r#"<svg><rect width="20" height="20" fill="red">
        <animate attributeName="x" from="0" to="100" dur="1s" fill="freeze"/></rect></svg>"#;
    let base = Url::parse("about:blank").unwrap();
    let page = Page::load(
        html,
        &base,
        300.0,
        RouterLoader::new(),
        MediaPrefs::default(),
    );
    let (_, info) = page.render(300.0, 0.0);
    assert!(info.animated);
    assert!(page.render_changed(300.0, 0.5).is_some());
    assert!(page.render_changed(300.0, 0.5).is_none());
    assert!(page.render_changed(300.0, 1.0).is_some());
    // Frozen: the same pixels.
    assert!(page.render_changed(300.0, 2.0).is_none());
    // A page without SMIL is not animated.
    let page = Page::load(
        "<svg><rect/></svg>",
        &base,
        300.0,
        RouterLoader::new(),
        MediaPrefs::default(),
    );
    assert!(!page.render(300.0, 0.0).1.animated);
}
