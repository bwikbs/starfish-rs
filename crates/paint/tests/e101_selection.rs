//! E101-M2: the document selection on the page — `Page::position_at` /
//! `position_rect`, the highlight (`::selection`, `user-select: none`), the
//! caret of a collapsed selection in editable content, `selectionchange`.

use starfish_paint::{
    DocSelection, MediaPrefs, NodeId, Page, PageInfo, Pixmap, Position, Rect, RouterLoader, Url,
};

const WIDTH: f32 = 300.0;
const STYLE: &str = "body { margin: 0; font: 16px/20px sans-serif } p, div { margin: 0 }";

fn load(css: &str, body: &str) -> Page<'static> {
    let html = format!("<!doctype html><style>{STYLE}{css}</style><body>{body}");
    let base = Url::parse("about:blank").unwrap();
    let loader = std::rc::Rc::new(RouterLoader::new());
    Page::load_live(&html, &base, WIDTH, loader, MediaPrefs::default())
}

fn render(page: &Page) -> (Pixmap, PageInfo) {
    page.render(WIDTH, 0.0)
}

fn rgb(p: &Pixmap, x: u32, y: u32) -> (u8, u8, u8) {
    let c = p.pixel(x, y).unwrap();
    (c.red(), c.green(), c.blue())
}

/// The pixels of `rect` for which `f` holds.
fn count(p: &Pixmap, rect: Rect, f: impl Fn((u8, u8, u8)) -> bool) -> usize {
    let (x0, y0) = (rect.x as u32, rect.y as u32);
    let (x1, y1) = ((rect.x + rect.width) as u32, (rect.y + rect.height) as u32);
    let inside = (y0..y1.min(p.height())).flat_map(|y| (x0..x1.min(p.width())).map(move |x| (x, y)));
    inside.filter(|&(x, y)| f(rgb(p, x, y))).count()
}

fn hit(info: &PageInfo, n: NodeId) -> Rect {
    info.hit.iter().rfind(|h| h.1 == n).unwrap().0
}

fn select(page: &mut Page, anchor: Position, focus: Position) -> String {
    page.select(Some(DocSelection { anchor, focus }));
    page.selected_text()
}

const HIGHLIGHT: (u8, u8, u8) = (0xb4, 0xd5, 0xfe);
const LINES: &str = "<p id=p>hello <b id=b>big</b> world</p><p id=q>second line</p>";

#[test]
fn positions_follow_the_laid_out_text() {
    let mut page = load("", LINES);
    assert_eq!(page.position_at((5.0, 5.0)), None, "nothing rendered yet");
    let (_, info) = render(&page);
    let b = hit(&info, page.fragment_target("b").unwrap());
    // The ends of the first line, and a point in the bold word.
    let start = page.position_at((0.0, 5.0)).unwrap();
    let end = page.position_at((299.0, 5.0)).unwrap();
    let mid = page.position_at((b.x + 1.0, 5.0)).unwrap();
    assert_eq!(start.offset, 0);
    assert_ne!(start.node, mid.node);
    assert_eq!(select(&mut page, start, end), "hello big world");
    // The geometry of the render holds after the selection changed.
    assert_eq!(page.position_at((0.0, 5.0)), Some(start));
    assert_eq!(select(&mut page, mid, end), "big world");
    assert_eq!(select(&mut page, end, mid), "big world", "backwards");
    // A point right of the bold word's last letter is its end; one past the
    // lines is on the nearest line.
    let after = page.position_at((b.x + b.width - 1.0, 5.0)).unwrap();
    assert_eq!(select(&mut page, mid, after), "big");
    let below = page.position_at((299.0, 500.0)).unwrap();
    assert_eq!(select(&mut page, start, below), "hello big worldsecond line");
    let second = page.position_at((0.0, 25.0)).unwrap();
    assert_eq!(select(&mut page, second, below), "second line");
}

#[test]
fn position_rects_step_along_the_line_and_round_trip() {
    let page = load("", LINES);
    render(&page);
    let start = page.position_at((0.0, 25.0)).unwrap();
    let rects: Vec<Rect> = (0..=11)
        .map(|offset| page.position_rect(Position { offset, ..start }).unwrap())
        .collect();
    for (i, pair) in rects.windows(2).enumerate() {
        assert!(pair[1].x > pair[0].x, "offset {i}: {pair:?}");
    }
    assert_eq!((rects[0].x, rects[0].y, rects[0].width, rects[0].height), (0.0, 21.0, 1.0, 17.0));
    for (offset, r) in rects.iter().enumerate() {
        let at = page.position_at((r.x + 0.1, r.y + 1.0)).unwrap();
        assert_eq!(at, Position { offset: offset as u32, ..start });
    }
    // An element boundary point: before / after the paragraph's children.
    let q = page.fragment_target("q").unwrap();
    assert_eq!(page.position_rect(Position { node: q, offset: 0 }), Some(rects[0]));
    assert_eq!(page.position_rect(Position { node: q, offset: 1 }), Some(rects[11]));
}

#[test]
fn collapsed_whitespace_and_wrapped_lines_map_to_dom_offsets() {
    // Source whitespace runs collapse; the text wraps in a narrow block.
    let mut page = load(
        "#w { width: 60px }",
        "<p id=w>  alpha \n  beta   gamma delta</p>",
    );
    let (_, info) = render(&page);
    let last_line = hit(&info, page.fragment_target("w").unwrap());
    assert!(last_line.y >= 40.0, "wraps: {last_line:?}");
    let first = page.position_at((0.0, 5.0)).unwrap();
    let last = page.position_at((299.0, last_line.y + 5.0)).unwrap();
    assert_eq!(select(&mut page, first, last), "alpha \n  beta   gamma delta");
    // The start of the second line is the start of its word in the DOM.
    let line2 = page.position_at((0.0, 25.0)).unwrap();
    assert_eq!(select(&mut page, line2, last), "beta   gamma delta");
}

/// E149-M5: the white text of a dark page is to be read on the highlight.
#[test]
fn the_highlight_of_a_dark_page_is_dark() {
    let mut page = load(":root { color-scheme: dark }", LINES);
    let (_, info) = render(&page);
    let b = hit(&info, page.fragment_target("b").unwrap());
    let from = page.position_at((b.x + 1.0, 5.0)).unwrap();
    let to = page.position_at((b.x + b.width - 1.0, 5.0)).unwrap();
    assert_eq!(select(&mut page, from, to), "big");
    let (selected, _) = render(&page);
    assert_eq!(count(&selected, b, |c| c == HIGHLIGHT), 0);
    let filled = count(&selected, b, |c| c == (0x1f, 0x43, 0x78));
    assert!(filled > (b.width * b.height) as usize * 2 / 5, "{filled}");
    assert!(count(&selected, b, |c| c == (255, 255, 255)) > 0);
}

#[test]
fn the_selected_text_is_highlighted() {
    let mut page = load("", LINES);
    let (plain, info) = render(&page);
    let b = hit(&info, page.fragment_target("b").unwrap());
    assert_eq!(count(&plain, b, |c| c == HIGHLIGHT), 0);
    let from = page.position_at((b.x + 1.0, 5.0)).unwrap();
    let to = page.position_at((b.x + b.width - 1.0, 5.0)).unwrap();
    assert_eq!(select(&mut page, from, to), "big");
    let (selected, _) = render(&page);
    // (The highlight is on whole pixels.)
    let left = b.x.round();
    let b = Rect { x: left, width: (b.x + b.width).round() - left, ..b };
    // The word's box is filled with the highlight, its glyphs on top…
    let filled = count(&selected, b, |c| c == HIGHLIGHT);
    let inked = count(&plain, b, |c| c != (255, 255, 255));
    let area = (b.width as usize) * (b.height as usize);
    assert!(filled > area * 2 / 5 && filled < area, "{filled} of {area}");
    assert_eq!(inked, count(&selected, b, |c| c != HIGHLIGHT), "the same glyph pixels");
    // …and nothing else changed.
    let whole = Rect { x: 0.0, y: 0.0, width: WIDTH, height: 40.0 };
    assert_eq!(count(&selected, whole, |c| c == HIGHLIGHT), filled);
    // Without a selection the page is what it was, byte for byte.
    page.select(None);
    assert_eq!(render(&page).0.data(), plain.data());
}

#[test]
fn selection_pseudo_colours_and_user_select_none() {
    let css = "p::selection { background-color: #f00; color: #0f0 } #n { user-select: none }";
    let body = "<p id=p>styled</p><div id=n>never</div><div id=d>default</div>";
    let mut page = load(css, body);
    let (plain, info) = render(&page);
    let rect = |id| hit(&info, page.fragment_target(id).unwrap());
    let (p, n, d) = (rect("p"), rect("n"), rect("d"));
    // `user-select: none` text is not a position…
    let over_n = page.position_at((5.0, n.y + 5.0)).unwrap();
    let first = page.position_at((0.0, 5.0)).unwrap();
    let last = page.position_at((299.0, d.y + 5.0)).unwrap();
    assert!(over_n.node == first.node || over_n.node == last.node, "{over_n:?}");
    // …and is not highlighted inside a selection around it.
    page.select(Some(DocSelection { anchor: first, focus: last }));
    let (selected, _) = render(&page);
    let row = |r: Rect| Rect { x: 0.0, width: WIDTH, ..r };
    let same = |r: Rect| {
        let all = (r.width as usize) * (r.height as usize);
        count(&selected, r, |_| true) == all
            && (r.y as u32..(r.y + r.height) as u32)
                .all(|y| (0..WIDTH as u32).all(|x| rgb(&selected, x, y) == rgb(&plain, x, y)))
    };
    assert!(same(row(n)), "the unselectable row is untouched");
    // The author's `::selection` colours on the first row, the default on the last.
    assert!(count(&selected, row(p), |c| c == (255, 0, 0)) > 100);
    assert!(count(&selected, row(p), |c| c.1 > 200 && c.2 < 50) > 0, "green glyphs");
    assert_eq!(count(&selected, row(p), |c| c == HIGHLIGHT), 0);
    assert!(count(&selected, row(d), |c| c == HIGHLIGHT) > 100);
    assert_eq!(count(&selected, row(d), |c| c == (255, 0, 0)), 0);
}

#[test]
fn a_collapsed_selection_in_an_editing_host_is_the_caret() {
    let body = "<div id=e contenteditable>abc def</div><div id=n>xyz</div>\
                <div id=h contenteditable=true style='height: 30px'></div>\
                <div contenteditable=false><span id=f>no</span></div>";
    let mut page = load("", body);
    let (_, info) = render(&page);
    assert_eq!(info.caret, None);
    let start = page.position_at((0.0, 5.0)).unwrap();
    let caret_at = |page: &mut Page, at: Position| {
        page.select(Some(DocSelection { anchor: at, focus: at }));
        render(page).1.caret
    };
    // In the host's text: where `position_rect` puts that position.
    let at = Position { offset: 3, ..start };
    let caret = caret_at(&mut page, at).unwrap();
    assert_eq!(Some(caret), page.position_rect(at));
    assert!(caret.x > 10.0 && caret.x < 40.0 && caret.y == 1.0 && caret.width == 1.0, "{caret:?}");
    assert!(caret_at(&mut page, Position { offset: 4, ..start }).unwrap().x > caret.x);
    // A range is not a caret; text outside a host has none.
    page.select(Some(DocSelection { anchor: start, focus: at }));
    assert_eq!(render(&page).1.caret, None);
    let outside = page.position_at((0.0, 25.0)).unwrap();
    assert_eq!(caret_at(&mut page, outside), None);
    let f = page.fragment_target("f").unwrap();
    assert_eq!(caret_at(&mut page, Position { node: f, offset: 0 }), None);
    // An empty host: at the start of its box.
    let h = page.fragment_target("h").unwrap();
    let empty = caret_at(&mut page, Position { node: h, offset: 0 }).unwrap();
    assert_eq!((empty.x, empty.y, empty.width), (0.0, 40.0, 1.0));
}

#[cfg(feature = "js")] // E104-M5
#[test]
fn scripts_hear_the_hosts_selection_and_the_host_sees_theirs() {
    let script = "<script>document.addEventListener('selectionchange', function () {\
        document.title = getSelection().type + ':' + getSelection() });\
        document.getElementById('q').onclick = function () {\
          getSelection().selectAllChildren(document.getElementById('b')) }</script>";
    let mut page = load("", &format!("{LINES}{script}"));
    render(&page);
    let start = page.position_at((0.0, 25.0)).unwrap();
    let end = page.position_at((299.0, 25.0)).unwrap();
    assert!(page.select(Some(DocSelection { anchor: start, focus: end })));
    assert_eq!(render(&page).1.title.as_deref(), Some("Range:second line"));
    assert!(!page.select(Some(DocSelection { anchor: start, focus: end })), "unchanged");
    // A script's selection is the page's.
    page.dispatch_event(page.fragment_target("q").unwrap(), "click");
    assert_eq!(page.selected_text(), "big");
    let (pixels, info) = render(&page);
    let b = hit(&info, page.fragment_target("b").unwrap());
    assert!(count(&pixels, b, |c| c == HIGHLIGHT) > 100);
}

// E101-M6
#[test]
fn the_space_between_selected_words_is_highlighted() {
    let mut page = load("", LINES);
    let (_, info) = render(&page);
    let q = hit(&info, page.fragment_target("q").unwrap());
    let from = page.position_at((0.0, q.y + 5.0)).unwrap();
    let to = page.position_at((299.0, q.y + 5.0)).unwrap();
    assert_eq!(select(&mut page, from, to), "second line");
    let (selected, _) = render(&page);
    // Every pixel column from the first glyph to the last has highlight.
    let col = |x: u32| Rect { x: x as f32, y: q.y, width: 1.0, height: q.height };
    let lit: Vec<bool> = (0..WIDTH as u32).map(|x| count(&selected, col(x), |c| c == HIGHLIGHT) > 0).collect();
    let (first, last) = (lit.iter().position(|&l| l).unwrap(), lit.iter().rposition(|&l| l).unwrap());
    assert!(last - first > 40 && lit[first..=last].iter().all(|&l| l), "{lit:?}");
}

/// E222-M3: custom highlights: the order, a part without a color, a range that moved, the
/// space between words, and text that cannot be selected.
#[cfg(feature = "js")]
#[test]
fn custom_highlights_are_painted() {
    let css = "body { user-select: none } ::highlight(a) { background: lime; color: red } \
        ::highlight(b) { background: blue } #q::highlight(c) { text-decoration: underline 2px #f0f }";
    let page = load(
        css,
        "<p id=p>one two three</p><p id=q>lines</p><script>
        const r = (n, a, b) => { const r = new Range(); r.setStart(n, a); r.setEnd(n, b); return r; };
        const t = p.firstChild, moved = r(t, 0, 0), b = new Highlight(r(t, 4, 7));
        CSS.highlights.set('b', b).set('a', new Highlight(moved)).set('c', new Highlight(r(q, 0, 1), r(p, 0, 1)));
        b.priority = 1;
        moved.setEnd(t, 7);
        </script>",
    );
    let (shown, info) = render(&page);
    let at = |id| hit(&info, page.fragment_target(id).unwrap());
    let all = Rect { width: WIDTH, ..at("p") };
    let (lime, blue) = ((0, 255, 0), (0, 0, 255));
    let first = |c| (0..WIDTH as u32).find(|&x| rgb(&shown, x, 2) == c).unwrap();
    let (from, to) = (first(blue), (0..WIDTH as u32).rfind(|&x| rgb(&shown, x, 2) == blue).unwrap());
    assert_eq!(first(lime), 0);
    // No seam between the words, and the higher one covers the lower.
    assert!((0..from).all(|x| rgb(&shown, x, 2) == lime), "{from}");
    assert!((from..=to).all(|x| rgb(&shown, x, 2) == blue));
    // The text keeps the color of the highlight below.
    let over = Rect { x: from as f32, width: (to - from) as f32, ..all };
    assert!(count(&shown, over, |c| c.0 > 200) > 3);
    assert_eq!(rgb(&shown, to + 2, 2), (255, 255, 255));
    // Lines only where a rule has them.
    let pink = |c: (u8, u8, u8)| c == (255, 0, 255);
    assert!(count(&shown, at("q"), pink) > 20);
    assert_eq!(count(&shown, all, pink), 0);
}
