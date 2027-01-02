//! End-to-end tests of `Shell` (E80-M3): real `Page`s from an in-memory site,
//! driven by synthetic `Input` frames. No window is opened.

#![cfg_attr(not(feature = "js"), allow(dead_code, unused_imports))] // E104-M5: helpers of the gated tests
use super::*;
use crate::doc::{error_page, PageDoc};
use starfish_net::{LoadError, Resource, ResourceLoader};
use starfish_paint::{MediaPrefs, Page};
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

const W: usize = 400;
const H: usize = 300;
/// The colour of the keyboard focus ring.
const RING: u32 = 0x0000_66CC;
const RED: u32 = 0x00FF_0000;

/// Pages by URL, recording every fetch.
struct Site {
    pages: HashMap<String, Vec<u8>>,
    fetched: RefCell<Vec<String>>,
    /// The `name=value` pairs scripts set, for every URL alike.
    cookies: RefCell<Vec<String>>,
}

impl ResourceLoader for Site {
    fn fetch(&self, url: &Url) -> Result<Resource, LoadError> {
        self.fetched.borrow_mut().push(url.to_string());
        let bytes = self.pages.get(url.as_str());
        let bytes = bytes.ok_or_else(|| LoadError::NotFound(url.clone()))?;
        Ok(Resource {
            bytes: bytes.clone(),
            content_type: None,
            final_url: Some(url.clone()),
            headers: Vec::new(),
        })
    }

    /// A POST is logged with its body and answered like a GET.
    fn post(&self, url: &Url, _: &str, body: &[u8]) -> Result<Resource, LoadError> {
        let log = format!("POST {url} {}", String::from_utf8_lossy(body));
        self.fetched.borrow_mut().push(log);
        self.fetch(url)
    }

    fn cookies(&self, _: &Url) -> String {
        self.cookies.borrow().join("; ")
    }

    fn set_cookie(&self, _: &Url, cookie: &str) {
        let pair = cookie.split(';').next().unwrap_or("").trim();
        self.cookies.borrow_mut().push(pair.to_string());
    }
}

type Load = Box<dyn FnMut(&Url, Option<&Post>) -> Result<PageDoc, String>>;
type TestShell = Shell<PageDoc, Load>;

/// `name` is on the site, or a whole URL.
fn url(name: &str) -> Url {
    if let Ok(url) = Url::parse(name) {
        return url;
    }
    Url::parse(&format!("http://site.test/{name}")).unwrap()
}

/// A shell on `start` of a site made of (file name, HTML) pages, after its
/// first frame.
fn open(pages: &[(&str, &str)], start: &str) -> (TestShell, Rc<Site>) {
    let pages = pages
        .iter()
        .map(|(n, html)| (url(n).into(), html.as_bytes().to_vec()));
    let site = Rc::new(Site {
        pages: pages.collect(),
        fetched: RefCell::default(),
        cookies: RefCell::default(),
    });
    let loader = site.clone();
    let load: Load = Box::new(move |u: &Url, post: Option<&Post>| {
        let mut doc_url = u.clone();
        doc_url.set_fragment(None);
        let res = match post {
            Some((content_type, body)) => loader.post(&doc_url, content_type, body),
            None => loader.fetch(&doc_url),
        }
        .map_err(|e| e.to_string())?;
        let html = String::from_utf8_lossy(&res.bytes);
        let shared: Rc<dyn ResourceLoader> = loader.clone();
        let page = Page::load_live(&html, u, W as f32, shared, MediaPrefs::default());
        Ok(PageDoc {
            page,
            at_seconds: 0.0,
        })
    });
    let mut shell = Shell::new(url(start), load).unwrap();
    idle(&mut shell);
    (shell, site)
}

/// An input frame in which nothing happens.
fn input() -> Input {
    Input {
        size: (W, H),
        ..Input::default()
    }
}

/// Run one frame and return its pixels.
fn step(shell: &mut TestShell, input: Input) -> Vec<u32> {
    shell.frame(&input).frame.to_vec()
}

fn idle(shell: &mut TestShell) -> Vec<u32> {
    step(shell, input())
}

/// A frame with the pointer at (`x`, `y`), the button `down` or not.
fn mouse(shell: &mut TestShell, x: f32, y: f32, down: bool) -> Vec<u32> {
    let at = Some((x, y));
    step(
        shell,
        Input {
            mouse: at,
            mouse_clamped: at,
            left_down: down,
            ..input()
        },
    )
}

/// Press and release at (`x`, `y`); the pointer stays there.
fn click(shell: &mut TestShell, (x, y): (f32, f32)) -> Vec<u32> {
    mouse(shell, x, y, true);
    mouse(shell, x, y, false)
}

fn key(shell: &mut TestShell, key: Key) -> Vec<u32> {
    step(
        shell,
        Input {
            keys: vec![key],
            ..input()
        },
    )
}

fn alt_key(shell: &mut TestShell, key: Key) -> Vec<u32> {
    step(
        shell,
        Input {
            keys: vec![key],
            alt: true,
            ..input()
        },
    )
}

/// Type `text`; a space is also the Space key, as on a real keyboard.
fn type_text(shell: &mut TestShell, text: &str) -> Vec<u32> {
    let keys = if text.contains(' ') {
        vec![Key::Space]
    } else {
        vec![]
    };
    step(
        shell,
        Input {
            keys,
            text: text.into(),
            ..input()
        },
    )
}

/// A frame `dt` seconds after the previous one.
fn wait(shell: &mut TestShell, dt: f32) -> Vec<u32> {
    step(shell, Input { dt, ..input() })
}

fn node(shell: &TestShell, id: &str) -> NodeId {
    shell.doc.page.fragment_target(id).expect("no such id")
}

/// The page-space box of the element with this `id`.
fn rect(shell: &TestShell, id: &str) -> Rect {
    box_of(&shell.info.hit, node(shell, id)).expect("not rendered")
}

/// The window-space centre of the element with this `id`.
fn center(shell: &TestShell, id: &str) -> (f32, f32) {
    let r = rect(shell, id);
    (r.x + r.width / 2.0, r.y + r.height / 2.0 - shell.scroll)
}

fn current(shell: &TestShell) -> &str {
    shell.history[shell.cur].url.as_str()
}

fn max_scroll(shell: &TestShell) -> f32 {
    shell.page.height() as f32 - H as f32
}

const TALL: &str = "<div style='height:1000px'></div>";

#[test]
fn link_click_back_forward_reload_and_broken_link() {
    let a = "<title>A</title><a id=l href=b.html>to b</a><p><a id=m href=missing.html>x</a>";
    let (mut shell, site) = open(&[("a.html", a), ("b.html", "<title>B</title>b")], "a.html");
    assert_eq!(shell.info.title.as_deref(), Some("A"));

    // The title is reported by the first frame after a load only.
    let at = center(&shell, "l");
    assert_eq!(shell.frame(&input()).title, None);
    let over = Input {
        mouse: Some(at),
        ..input()
    };
    assert!(shell.frame(&over).hand_cursor);
    assert!(!shell.frame(&input()).hand_cursor);
    let press = Input {
        left_down: true,
        ..over.clone()
    };
    // The click, and with it the navigation, happens on release.
    assert_eq!(shell.frame(&press).title, None);
    let title = shell.frame(&over).title;
    assert_eq!(title.as_deref(), Some("B — starfish"));
    assert_eq!(current(&shell), url("b.html").as_str());
    idle(&mut shell);

    // Alt+Right at the end of the history, and a plain Left, do nothing.
    alt_key(&mut shell, Key::Right);
    key(&mut shell, Key::Left);
    assert_eq!(current(&shell), url("b.html").as_str());
    alt_key(&mut shell, Key::Left);
    assert_eq!(current(&shell), url("a.html").as_str());
    assert_eq!(shell.info.title.as_deref(), Some("A"));
    alt_key(&mut shell, Key::Right);
    assert_eq!(current(&shell), url("b.html").as_str());
    assert_eq!(shell.info.title.as_deref(), Some("B"));
    alt_key(&mut shell, Key::Left);

    // A broken link keeps the page and the history (with its forward entry).
    let before = idle(&mut shell);
    let at = center(&shell, "m");
    click(&mut shell, at);
    assert_eq!(
        site.fetched.borrow().last(),
        Some(&url("missing.html").into())
    );
    assert_eq!(current(&shell), url("a.html").as_str());
    assert_eq!(shell.history, [url("a.html"), url("b.html")]);
    assert_eq!(idle(&mut shell), before);

    // F5 fetches the page again.
    let fetches = site.fetched.borrow().len();
    assert_eq!(key(&mut shell, Key::F5), before);
    assert_eq!(site.fetched.borrow().len(), fetches + 1);
    assert_eq!(shell.history, [url("a.html"), url("b.html")]);
}

#[test]
fn fragment_link_scrolls_without_loading() {
    let html = format!("<a id=l href='#sec'>jump</a>{TALL}<h2 id=sec>Section</h2>{TALL}");
    let (mut shell, site) = open(&[("a.html", &html)], "a.html");
    assert_eq!(shell.scroll, 0.0);
    let sec = rect(&shell, "sec").y;
    assert!(sec > 900.0);

    let at = center(&shell, "l");
    click(&mut shell, at);
    assert_eq!(shell.scroll, sec);
    assert_eq!(current(&shell), url("a.html#sec").as_str());
    assert_eq!(shell.state.target, Some(node(&shell, "sec")));
    // Back to the fragment-less entry: the top of the same document.
    alt_key(&mut shell, Key::Left);
    assert_eq!(shell.scroll, 0.0);
    assert_eq!(current(&shell), url("a.html").as_str());
    assert_eq!(shell.state.target, None);
    assert_eq!(site.fetched.borrow().len(), 1);

    // Starting on a fragment starts scrolled to it.
    let (shell, _) = open(&[("a.html", &html)], "a.html#sec");
    assert_eq!(shell.scroll, sec);
    assert_eq!(shell.state.target, Some(node(&shell, "sec")));
}

#[test]
fn wheel_and_keys_scroll_within_the_page() {
    let (mut shell, _) = open(&[("a.html", TALL)], "a.html");
    let max = max_scroll(&shell);
    assert!(max > 600.0);
    let wheel = |shell: &mut TestShell, wheel_y| {
        step(shell, Input { wheel_y, ..input() });
        shell.scroll
    };
    // One notch down, one up, and one more up against the top.
    assert_eq!(wheel(&mut shell, -10.0), LINE);
    assert_eq!(wheel(&mut shell, 10.0), 0.0);
    assert_eq!(wheel(&mut shell, 10.0), 0.0);

    let mut press = |k| {
        key(&mut shell, k);
        shell.scroll
    };
    assert_eq!(press(Key::Up), 0.0);
    assert_eq!(press(Key::Down), LINE);
    assert_eq!(press(Key::Up), 0.0);
    assert_eq!(press(Key::PageDown), H as f32 * 0.9);
    assert_eq!(press(Key::PageUp), 0.0);
    assert_eq!(press(Key::End), max);
    assert_eq!(press(Key::Down), max);
    assert_eq!(press(Key::PageDown), max);
    assert_eq!(press(Key::Home), 0.0);
}

#[test]
fn thumb_drag_scrolls_and_does_not_click() {
    let a = format!(
        "<body style='margin:0'><a id=l href=b.html style='display:block;height:200px'>b</a>{TALL}"
    );
    let (mut shell, site) = open(&[("a.html", &a), ("b.html", "b")], "a.html");
    let max = max_scroll(&shell);
    // The link lies under the thumb's grab point.
    let x = W as f32 - 4.0;
    assert!(link_at(&shell.info.links, x, 5.0).is_some());

    mouse(&mut shell, x, 5.0, true);
    assert_eq!(shell.scroll, 0.0);
    mouse(&mut shell, x, 55.0, true);
    let dragged = shell.scroll;
    assert!(dragged > 0.0 && dragged < max);
    // The drag goes on while the pointer is outside the window.
    let outside = Input {
        mouse_clamped: Some((W as f32 - 1.0, H as f32 - 1.0)),
        left_down: true,
        ..input()
    };
    step(&mut shell, outside);
    assert_eq!(shell.scroll, max);
    mouse(&mut shell, x, 55.0, true);
    assert_eq!(shell.scroll, dragged);
    mouse(&mut shell, x, 55.0, false);
    assert_eq!(shell.scroll, dragged);

    assert_eq!(current(&shell), url("a.html").as_str());
    assert_eq!(site.fetched.borrow().len(), 1);
    assert_eq!(shell.state.focus, None);
}

#[test]
fn tab_moves_focus_in_document_order_and_enter_follows_a_link() {
    let a = format!(
        "<a id=first href=b.html>b</a>{TALL}<input id=mid>{TALL}<a id=last href=c.html>c</a>"
    );
    let (mut shell, _) = open(&[("a.html", &a), ("c.html", "<title>C</title>c")], "a.html");
    let visible = |shell: &TestShell, id| {
        let r = rect(shell, id);
        r.y >= shell.scroll && r.y + r.height <= shell.scroll + H as f32
    };
    assert!(!idle(&mut shell).contains(&RING));

    let frame = key(&mut shell, Key::Tab);
    assert_eq!(shell.state.focus, Some(node(&shell, "first")));
    assert_eq!(shell.scroll, 0.0);
    assert!(frame.contains(&RING));

    assert!(!visible(&shell, "mid"));
    let frame = key(&mut shell, Key::Tab);
    assert_eq!(shell.state.focus, Some(node(&shell, "mid")));
    assert!(visible(&shell, "mid"));
    assert!(frame.contains(&RING));

    key(&mut shell, Key::Tab);
    assert_eq!(shell.state.focus, Some(node(&shell, "last")));
    assert!(visible(&shell, "last"));
    // Wraps around, and Shift+Tab goes backwards.
    key(&mut shell, Key::Tab);
    assert_eq!(shell.state.focus, Some(node(&shell, "first")));
    assert!(visible(&shell, "first"));
    let shift_tab = Input {
        keys: vec![Key::Tab],
        shift: true,
        ..input()
    };
    step(&mut shell, shift_tab);
    assert_eq!(shell.state.focus, Some(node(&shell, "last")));
    // Alt+Tab belongs to the window manager.
    alt_key(&mut shell, Key::Tab);
    assert_eq!(shell.state.focus, Some(node(&shell, "last")));

    key(&mut shell, Key::Enter);
    assert_eq!(current(&shell), url("c.html").as_str());
    assert_eq!(shell.info.title.as_deref(), Some("C"));
    assert_eq!(shell.state.focus, None);
}

/// A checkbox whose `change` listener paints `#out` red while it is checked.
const CHECKBOX: &str = "<style>#out { height: 20px } .on { background: #f00 }</style>
    <input type=checkbox id=c><div id=out></div>
    <script>
    var c = document.getElementById('c');
    c.addEventListener('change', function () {
        var on = c.checked; // E114-M1: the state, not the attribute
        document.getElementById('out').setAttribute('class', on ? 'on' : '');
    });
    </script>";

/// The pixels of `frame` inside the window-space rect `r`.
fn crop(frame: &[u32], r: Rect) -> Vec<u32> {
    let rows = r.y as usize..(r.y + r.height) as usize;
    rows.flat_map(|y| &frame[y * W + r.x as usize..][..r.width as usize])
        .copied()
        .collect()
}

#[cfg(feature = "js")] // E104-M5
#[test]
fn clicking_a_checkbox_toggles_it_and_fires_change() {
    let (mut shell, _) = open(&[("a.html", CHECKBOX)], "a.html");
    let before = idle(&mut shell);
    assert!(!before.contains(&RED));
    let (at, r) = (center(&shell, "c"), rect(&shell, "c"));

    let checked = click(&mut shell, at);
    assert_ne!(crop(&checked, r), crop(&before, r));
    assert!(checked.contains(&RED));
    assert_eq!(shell.state.focus, Some(node(&shell, "c")));

    assert_eq!(click(&mut shell, at), before);
}

#[cfg(feature = "js")] // E104-M5
#[test]
fn space_toggles_a_focused_checkbox_instead_of_scrolling() {
    let html = format!("{CHECKBOX}{TALL}");
    let (mut shell, _) = open(&[("a.html", &html)], "a.html");
    key(&mut shell, Key::Tab);
    assert_eq!(shell.state.focus, Some(node(&shell, "c")));
    assert!(type_text(&mut shell, " ").contains(&RED));
    assert_eq!(shell.scroll, 0.0);
}

#[cfg(feature = "js")] // E104-M5
#[test]
fn typing_edits_the_focused_text_input() {
    let html = format!(
        "<input id=i><p id=p>text</p><input id=locked>{TALL}
        <script>
        document.getElementById('locked').addEventListener('keydown', function (e) {{
            e.preventDefault();
        }});
        </script>"
    );
    let (mut shell, _) = open(&[("a.html", &html)], "a.html");
    // Nothing is focused: typed text goes nowhere.
    let empty = idle(&mut shell);
    assert_eq!(type_text(&mut shell, "abc"), empty);

    let at = center(&shell, "i");
    // The focused empty input shows only the caret.
    let focused = click(&mut shell, at);
    assert_ne!(focused, empty);
    assert_eq!(shell.state.focus, Some(node(&shell, "i")));
    let x0 = shell.info.caret.unwrap().x;
    let abc = type_text(&mut shell, "abc");
    assert_ne!(abc, focused);
    // The caret follows the end of the value.
    let x3 = shell.info.caret.unwrap().x;
    assert!(x3 > x0);
    let ab = key(&mut shell, Key::Backspace);
    assert_ne!(ab, abc);
    assert_ne!(ab, focused);
    assert!(shell.info.caret.unwrap().x < x3);
    // Alt+key is a shortcut, not text.
    let alt_c = Input {
        text: "c".into(),
        alt: true,
        ..input()
    };
    assert_eq!(step(&mut shell, alt_c), ab);
    key(&mut shell, Key::Backspace);
    assert_eq!(key(&mut shell, Key::Backspace), focused);
    // Nothing left to delete.
    assert_eq!(key(&mut shell, Key::Backspace), focused);

    // A space is text in the input (invisible on its own), not a page scroll.
    type_text(&mut shell, " ");
    assert_eq!(shell.scroll, 0.0);
    assert_ne!(type_text(&mut shell, "a"), abc);
    key(&mut shell, Key::Backspace);
    assert_eq!(key(&mut shell, Key::Backspace), focused);

    // A cancelled `keydown` cancels the edit.
    let at = center(&shell, "locked");
    let locked = click(&mut shell, at);
    assert_eq!(shell.state.focus, Some(node(&shell, "locked")));
    assert_eq!(type_text(&mut shell, "abc"), locked);

    // A click on plain text clears the focus; Space then scrolls.
    let at = center(&shell, "p");
    click(&mut shell, at);
    assert_eq!(shell.state.focus, None);
    type_text(&mut shell, " ");
    assert_eq!(shell.scroll, H as f32 * 0.9);
}

#[cfg(feature = "js")] // E104-M5
#[test]
fn prevented_click_does_not_follow_the_link() {
    let a = "<a id=l href=b.html>b</a>
        <script>
        document.getElementById('l').addEventListener('click', function (e) {
            e.preventDefault();
        });
        </script>";
    let (mut shell, site) = open(&[("a.html", a), ("b.html", "b")], "a.html");
    let at = center(&shell, "l");
    click(&mut shell, at);
    assert_eq!(current(&shell), url("a.html").as_str());
    // Enter on the (now focused) link is a click too.
    assert_eq!(shell.state.focus, Some(node(&shell, "l")));
    key(&mut shell, Key::Enter);
    assert_eq!(current(&shell), url("a.html").as_str());
    assert_eq!(shell.history.len(), 1);
    assert_eq!(site.fetched.borrow().len(), 1);
}

/// E139-M16: what moves without a change of the document is painted: a
/// transition the pointer starts, whose first frame is the one before, and an
/// animation a script starts.
#[cfg(feature = "js")]
#[test]
fn what_scripts_and_the_pointer_set_in_motion_is_painted() {
    let page = |rule: &str, js: &str| {
        format!(
            "<style>body {{ margin: 0 }} #b {{ width: 100px; height: 50px; background: #f00;
             {rule} }}</style><div id=b></div><script>{js}</script>"
        )
    };
    let to = "{ duration: 500, fill: 'forwards' }";
    let animate = format!("b.animate({{ width: ['100px', '300px'] }}, {to})");
    let hover = "transition: width .5s linear } #b:hover { width: 300px";
    for (rule, js) in [
        (hover, "0".to_string()),
        ("", format!("b.onclick = () => {animate}")),
        ("", format!("b.onclick = () => setTimeout(() => {animate}, 50)")),
    ] {
        // Frames as they come, and one that comes after it is over.
        for dt in [0.1, 1.0] {
            let (mut shell, _) = open(&[("a.html", &page(rule, &js))], "a.html");
            let wide = |frame: Vec<u32>| frame[..W].iter().filter(|&&p| p == RED).count();
            assert_eq!(wide(click(&mut shell, (10.0, 10.0))), 100);
            let mut last = 0;
            for i in 0..12 {
                let mouse = Some((10.0, 10.0));
                let frame = Input { mouse, mouse_clamped: mouse, dt, ..input() };
                last = wide(step(&mut shell, frame));
                assert!(dt > 0.5 || i != 2 || last > 100 && last < 300, "{js}: {last}");
            }
            assert_eq!(last, 300, "{js}, {dt}");
        }
    }
}

#[test]
fn hover_rule_follows_the_pointer() {
    let html = "<style>#h { width: 100px; height: 50px; background: #00f }
        #h:hover { background: #f00 }</style><div id=h></div>";
    let (mut shell, _) = open(&[("a.html", html)], "a.html");
    let away = idle(&mut shell);
    assert!(!away.contains(&RED));
    let (x, y) = center(&shell, "h");
    assert!(mouse(&mut shell, x, y, false).contains(&RED));
    assert_eq!(shell.state.hover, Some(node(&shell, "h")));
    // Beside the box, then out of the window.
    assert_eq!(mouse(&mut shell, x + 200.0, y, false), away);
    assert!(mouse(&mut shell, x, y, false).contains(&RED));
    assert_eq!(idle(&mut shell), away);
}

#[cfg(feature = "js")] // E104-M5
#[test]
fn timers_run_on_the_frame_clock() {
    let html = |ms| {
        format!(
            "<style>.on {{ background: #f00 }}</style><div id=d style='height:20px'></div>
            <script>
            setInterval(function () {{
                var d = document.getElementById('d');
                d.setAttribute('class', d.hasAttribute('class') ? '' : 'on');
            }}, {ms});
            </script>"
        )
    };
    let (mut shell, _) = open(&[("a.html", &html(500))], "a.html");
    assert!(!wait(&mut shell, 0.2).contains(&RED));
    assert!(!wait(&mut shell, 0.2).contains(&RED));
    assert!(wait(&mut shell, 0.2).contains(&RED));
    assert!(wait(&mut shell, 0.2).contains(&RED));

    // A stalled frame counts as one second of script time at most.
    let (mut shell, _) = open(&[("a.html", &html(2500))], "a.html");
    assert!(!wait(&mut shell, 60.0).contains(&RED));
    assert!(!wait(&mut shell, 1.0).contains(&RED));
    assert!(wait(&mut shell, 1.0).contains(&RED));
}

// --- E80-M4 ---

/// A marker box scripts turn red, plus a helper to do so.
const MARK: &str = "<div id='m' style='width:20px;height:20px'></div>\
    <script>function hit(){ document.getElementById('m').style.background = 'rgb(255,0,0)'; }</script>";

#[cfg(feature = "js")] // E104-M5
#[test]
fn keys_reach_scripts_with_their_key_and_the_control_value() {
    let html = format!(
        "{MARK}<input id='t'><script>var t = document.getElementById('t'), down = '';\
         t.addEventListener('keydown', function(e){{ down += e.key; }});\
         t.addEventListener('keyup', function(e){{\
           if (e.key === 'b' && down === 'ab' && t.value === 'ab') hit(); }});</script>"
    );
    let (mut shell, _) = open(&[("a.html", &html)], "a.html");
    let at = center(&shell, "t");
    click(&mut shell, at);
    assert!(!type_text(&mut shell, "a").contains(&RED));
    assert!(type_text(&mut shell, "b").contains(&RED));
}

#[cfg(feature = "js")] // E104-M5
#[test]
fn enter_inserts_a_newline_in_a_textarea() {
    let html = format!(
        "{MARK}<textarea id='t'></textarea><script>var t = document.getElementById('t');\
         t.addEventListener('input', function(){{ if (t.value === 'a\\nb') hit(); }});\
         t.addEventListener('click', function(){{ t.setAttribute('data-clicks',\
           (+t.getAttribute('data-clicks') || 0) + 1); if (t.getAttribute('data-clicks') > 1) hit(); }});\
         </script>"
    );
    let (mut shell, _) = open(&[("a.html", &html)], "a.html");
    let at = center(&shell, "t");
    click(&mut shell, at);
    type_text(&mut shell, "a");
    // Enter is a newline here, not a second click.
    assert!(!key(&mut shell, Key::Enter).contains(&RED));
    assert!(type_text(&mut shell, "b").contains(&RED));
}

#[test]
fn navigation_keys_do_not_scroll_while_a_text_control_is_focused() {
    let html = format!("<input id='t'><p id='p'>text</p>{TALL}");
    let (mut shell, _) = open(&[("a.html", &html)], "a.html");
    let (t, p) = (center(&shell, "t"), center(&shell, "p"));
    click(&mut shell, t);
    for k in [Key::Down, Key::PageDown, Key::End] {
        key(&mut shell, k);
        assert_eq!(shell.scroll, 0.0, "{k:?}");
    }
    // The wheel still scrolls; so do the keys once the focus is gone.
    click(&mut shell, p);
    key(&mut shell, Key::Down);
    assert!(shell.scroll > 0.0);
}

#[test]
fn a_mouse_click_hides_the_focus_ring() {
    let html = "<a id='x' href='#x'>link</a><p id='p'>text</p>";
    let (mut shell, _) = open(&[("a.html", html)], "a.html");
    let (x, p) = (center(&shell, "x"), center(&shell, "p"));
    key(&mut shell, Key::Tab);
    assert_eq!(shell.ring, Some(node(&shell, "x")));
    click(&mut shell, p);
    // Clicking the element Tab focused last must not bring the ring back.
    click(&mut shell, x);
    assert_eq!(shell.state.focus, Some(node(&shell, "x")));
    assert_eq!(shell.ring, None);
}

#[cfg(feature = "js")] // E104-M5
#[test]
fn focus_from_the_pointer_is_not_focus_visible() {
    let html = format!(
        "{MARK}<input type='checkbox' id='c'><label for='c' id='l'>label</label><input id='t'>\
         <a href='b.html' id='a' contenteditable>edited</a>\
         <script>onkeyup = onclick = (e) => {{ setTimeout(() => {{ \
           if (document.querySelector(':focus-visible')) hit(); }}); }};</script>"
    );
    let (mut shell, _) = open(&[("a.html", &html), ("b.html", B)], "a.html");
    let (l, t, a) = (center(&shell, "l"), center(&shell, "t"), center(&shell, "a"));
    click(&mut shell, l);
    assert_eq!(shell.state.focus, Some(node(&shell, "c")));
    assert!(shell.state.by_pointer);
    assert!(!idle(&mut shell).contains(&RED));
    // One types in a text field: it always shows.
    click(&mut shell, t);
    assert!(idle(&mut shell).contains(&RED));
    // A link in what is edited is not followed.
    click(&mut shell, a);
    idle(&mut shell);
    assert_eq!(current(&shell), url("a.html").as_str());
}

#[cfg(feature = "js")] // E104-M5
#[test]
fn a_press_beside_a_modal_dialog_leaves_the_popover_around_it() {
    let at = |gone: &str| {
        let html = format!(
            "{MARK}<p>beside</p><div id='p' popover style='top: 100px'>popover<dialog id='d'>dialog</dialog></div>\
             <script>p.showPopover(); d.showModal(); {gone}\
             p.ontoggle = (e) => {{ if (e.newState === 'closed') hit(); }};</script>"
        );
        let (mut shell, _) = open(&[("a.html", &html)], "a.html");
        idle(&mut shell);
        click(&mut shell, (15.0, 60.0)); // (inert: it has no box to look for)
        idle(&mut shell);
        idle(&mut shell).contains(&RED)
    };
    assert!(!at(""));
    // One that is not open any more has no backdrop.
    assert!(at("d.close();"));
    assert!(at("d.removeAttribute('open');"));
}

#[cfg(feature = "js")] // E104-M5
#[test]
fn a_label_click_fires_change_at_its_control() {
    let html = format!(
        "{MARK}<label><input type='checkbox' id='c'> <span id='s'>label text</span></label>\
         <script>document.getElementById('c').addEventListener('change', function(e){{\
           if (e.target.checked) hit(); }});</script>"
    );
    let (mut shell, _) = open(&[("a.html", &html)], "a.html");
    let at = center(&shell, "s");
    assert!(click(&mut shell, at).contains(&RED));
}

// --- E81-M5: script requests and form submission with a real Page ---

const B: &str = "<title>B</title><p>b</p>";

#[cfg(feature = "js")] // E104-M5
#[test]
fn a_script_navigates_reloads_and_goes_back() {
    let a = "<title>A</title><button id='go' onclick=\"location.href = 'b.html'\">go</button>";
    let b = "<title>B</title><button id='back' onclick='history.back()'>back</button>";
    let (mut shell, site) = open(&[("a.html", a), ("b.html", b)], "a.html");
    let at = center(&shell, "go");
    click(&mut shell, at);
    idle(&mut shell);
    assert_eq!(current(&shell), url("b.html").as_str());
    assert_eq!(shell.history.len(), 2);

    let at = center(&shell, "back");
    click(&mut shell, at);
    idle(&mut shell);
    assert_eq!(current(&shell), url("a.html").as_str());
    // a, b, and a again: history navigation reloads the document.
    assert_eq!(site.fetched.borrow().len(), 3);
}

/// E108-M1: `form.submit()` navigates with the form's data.
#[cfg(feature = "js")] // E104-M5
#[test]
fn a_script_submits_a_form() {
    let a = "<form id=f action='b.html'><input name='q' value='1'></form>\
             <button id='go' onclick=\"f.submit()\">go</button>";
    let (mut shell, _) = open(&[("a.html", a), ("b.html?q=1", "b")], "a.html");
    let at = center(&shell, "go");
    click(&mut shell, at);
    idle(&mut shell);
    assert_eq!(current(&shell), url("b.html?q=1").as_str());
}

/// E143-M6: a link to a `javascript:` URL runs it and the page stays.
#[cfg(feature = "js")] // E104-M5
#[test]
fn a_javascript_link_runs() {
    let a = "<title>A</title>\
             <a id='go' href=\"javascript:document.title%20=%20'B';void(0)\">go</a>";
    let (mut shell, _) = open(&[("a.html", a)], "a.html");
    let at = center(&shell, "go");
    click(&mut shell, at);
    idle(&mut shell);
    assert_eq!(current(&shell), url("a.html").as_str());
    assert_eq!(shell.info.title.as_deref(), Some("B"));
}

#[cfg(feature = "js")] // E104-M5
#[test]
fn a_script_moves_the_focus() {
    let html = format!(
        "{MARK}<button id='b' onclick=\"document.getElementById('t').focus()\">focus</button>\
         <input id='t'><script>var t = document.getElementById('t');\
         t.addEventListener('focus', function(){{\
           if (document.activeElement === t) hit(); }});</script>"
    );
    let (mut shell, _) = open(&[("a.html", &html)], "a.html");
    let at = center(&shell, "b");
    click(&mut shell, at);
    // The request is applied, then `focus` fires with activeElement updated.
    assert!(idle(&mut shell).contains(&RED));
    assert_eq!(shell.state.focus, Some(node(&shell, "t")));
    // And the control is now the typing target.
    let before = idle(&mut shell);
    assert_ne!(type_text(&mut shell, "x"), before);
}

#[test]
fn a_form_submits_by_button_and_by_enter() {
    let a = "<form action='b.html'><input id='q' name='q'>\
             <input type='checkbox' name='c' id='c'>\
             <button id='s' name='via' value='btn'>send</button></form>";
    let pages = [
        ("a.html", a),
        ("b.html?q=hi&c=on&via=btn", B),
        ("b.html?q=hi&c=on", B),
    ];
    let (mut shell, _) = open(&pages, "a.html");
    let (q, c, s) = (
        center(&shell, "q"),
        center(&shell, "c"),
        center(&shell, "s"),
    );
    click(&mut shell, c);
    click(&mut shell, q);
    type_text(&mut shell, "hi");
    click(&mut shell, s);
    assert_eq!(current(&shell), url("b.html?q=hi&c=on&via=btn").as_str());

    // Back (a fresh document), then submit with Enter in the text input.
    alt_key(&mut shell, Key::Left);
    idle(&mut shell);
    let (q, c) = (center(&shell, "q"), center(&shell, "c"));
    click(&mut shell, c);
    click(&mut shell, q);
    type_text(&mut shell, "hi");
    key(&mut shell, Key::Enter);
    assert_eq!(current(&shell), url("b.html?q=hi&c=on").as_str());
}

#[cfg(feature = "js")] // E104-M5
#[test]
fn a_prevented_submit_stays_on_the_page() {
    let a = "<form action='b.html' onsubmit='event.preventDefault()'>\
             <input name='q' value='x'><button id='s'>send</button></form>";
    let (mut shell, site) = open(&[("a.html", a), ("b.html?q=x", B)], "a.html");
    let at = center(&shell, "s");
    click(&mut shell, at);
    idle(&mut shell);
    assert_eq!(current(&shell), url("a.html").as_str());
    assert_eq!(site.fetched.borrow().len(), 1);
}

// --- E82-M5: the pointer path with a real Page ---

#[cfg(feature = "js")] // E104-M5
#[test]
fn mouse_events_reach_scripts_with_coordinates() {
    let html = format!(
        "{MARK}<div id='b' style='height:40px;background:#ccc'></div><script>\
         var b = document.getElementById('b'), seen = '';\
         ['mouseover','mousemove','mousedown','mouseup','click','dblclick'].forEach(function(t){{\
           b.addEventListener(t, function(e){{\
             if (seen.indexOf(t) < 0) seen += t + ' ';\
             if (t === 'dblclick' && e.clientX > 0 && e.detail === 2 &&\
                 seen === 'mouseover mousemove mousedown mouseup click dblclick ') hit();\
           }}); }});</script>"
    );
    let (mut shell, _) = open(&[("a.html", &html)], "a.html");
    let at = center(&shell, "b");
    assert!(!click(&mut shell, at).contains(&RED));
    assert!(click(&mut shell, at).contains(&RED));
}

#[test]
fn the_wheel_scrolls_the_scroller_under_the_pointer_first() {
    let html = format!(
        "<div id='s' style='height:100px;overflow:auto'>\
         <div style='height:50px;background:#00f'></div><div style='height:450px'></div></div>\
         <p id='p'>outside</p>{TALL}"
    );
    let (mut shell, _) = open(&[("a.html", &html)], "a.html");
    let (s, p) = (center(&shell, "s"), center(&shell, "p"));
    let wheel = |shell: &mut TestShell, at: (f32, f32)| {
        let down = Input {
            mouse: Some(at),
            mouse_clamped: Some(at),
            wheel_y: -10.0,
            ..input()
        };
        step(shell, down)
    };
    let before = idle(&mut shell);
    // Over the scroller: its content moves, the page does not.
    let after = wheel(&mut shell, s);
    assert_eq!(shell.scroll, 0.0);
    assert_ne!(after, before);
    // At its end the wheel falls through to the page.
    for _ in 0..20 {
        wheel(&mut shell, s);
    }
    assert!(shell.scroll > 0.0);
    // Outside any scroller the page scrolls directly.
    let (mut shell, _) = open(&[("a.html", &html)], "a.html");
    wheel(&mut shell, p);
    assert!(shell.scroll > 0.0);
}

// --- E83-M5: the caret with a real Page ---

#[test]
fn the_caret_blinks_in_the_focused_input_and_leaves_with_the_focus() {
    let html = "<input id='i'><p id='p'>text</p>";
    let (mut shell, _) = open(&[("a.html", html)], "a.html");
    let blank = idle(&mut shell);
    let at = center(&shell, "i");
    let on = click(&mut shell, at);
    assert_ne!(on, blank);
    // Half a second later it is off, and back on after another half.
    assert_eq!(wait(&mut shell, 0.5), blank);
    assert_eq!(wait(&mut shell, 0.5), on);
    // Focus leaves: no caret.
    let at = center(&shell, "p");
    assert_eq!(click(&mut shell, at), blank);
    assert_eq!(shell.info.caret, None);
}

// --- E84-M6: editing inside a value with a real Page ---

/// The value of the input with this `id`, as a handler sees it: the page
/// turns red when it equals `want`.
fn value_page(want: &str) -> String {
    format!(
        "{MARK}<input id='i'><p id='p' style='visibility:hidden'><a href='b.html'>x</a></p>\
         <script>var i = document.getElementById('i');\
         i.addEventListener('input', function(){{ if (i.value === '{want}') hit(); }});</script>"
    )
}

#[cfg(feature = "js")] // E104-M5
#[test]
fn caret_keys_edit_in_the_middle_of_a_value() {
    let html = value_page("aXc");
    let (mut shell, _) = open(&[("a.html", &html)], "a.html");
    let at = center(&shell, "i");
    click(&mut shell, at);
    type_text(&mut shell, "abc");
    let end = shell.info.caret.unwrap().x;
    key(&mut shell, Key::Left);
    assert!(shell.info.caret.unwrap().x < end);
    key(&mut shell, Key::Home);
    key(&mut shell, Key::Right);
    // a|bc: Delete removes b, then X goes in its place.
    assert!(!key(&mut shell, Key::Delete).contains(&RED));
    assert!(type_text(&mut shell, "X").contains(&RED));
    let mid = shell.info.caret.unwrap().x;
    key(&mut shell, Key::End);
    assert!(shell.info.caret.unwrap().x > mid);
}

#[cfg(feature = "js")] // E104-M5
#[test]
fn a_click_places_the_caret() {
    let html = value_page("Xabc");
    let (mut shell, _) = open(&[("a.html", &html)], "a.html");
    let at = center(&shell, "i");
    click(&mut shell, at);
    type_text(&mut shell, "abc");
    // Focus elsewhere, then click the input's left edge: the caret goes to
    // the start, in the same frame the focus arrives.
    key(&mut shell, Key::Tab);
    let r = rect(&shell, "i");
    click(&mut shell, (r.x + 3.0, at.1));
    assert!(type_text(&mut shell, "X").contains(&RED));
}

#[test]
fn tab_skips_invisible_elements() {
    let html = value_page("");
    let (mut shell, _) = open(&[("a.html", &html)], "a.html");
    key(&mut shell, Key::Tab);
    assert_eq!(shell.state.focus, Some(node(&shell, "i")));
    // The hidden link is not a stop: Tab wraps back to the input.
    key(&mut shell, Key::Tab);
    assert_eq!(shell.state.focus, Some(node(&shell, "i")));
}

// --- E85-M6: History API and POST with a real Page ---

#[cfg(feature = "js")] // E104-M5
#[test]
fn push_state_and_back_fire_popstate_without_loading() {
    let html = format!(
        "{MARK}<button id='b' onclick=\"history.pushState({{n: 1}}, '', 'b.html')\">push</button>\
         <script>window.addEventListener('popstate', function(e){{\
           if (e.state === null && location.pathname === '/a.html') hit(); }});</script>"
    );
    let (mut shell, site) = open(&[("a.html", &html)], "a.html");
    let at = center(&shell, "b");
    click(&mut shell, at);
    idle(&mut shell);
    // The URL changed, but nothing was fetched (b.html does not even exist).
    assert_eq!(current(&shell), url("b.html").as_str());
    assert_eq!(shell.history.len(), 2);
    assert_eq!(site.fetched.borrow().len(), 1);
    // Back: `popstate` with the first entry's (null) state, still no load.
    alt_key(&mut shell, Key::Left);
    assert!(idle(&mut shell).contains(&RED));
    assert_eq!(current(&shell), url("a.html").as_str());
    assert_eq!(site.fetched.borrow().len(), 1);
}

#[test]
fn a_post_form_sends_its_fields_in_the_body() {
    let a = "<form method='post' action='b.html'><input name='q' value='hi there'>\
             <button id='s' name='via' value='btn'>send</button></form>";
    let (mut shell, site) = open(&[("a.html", a), ("b.html", B)], "a.html");
    let at = center(&shell, "s");
    click(&mut shell, at);
    idle(&mut shell);
    assert_eq!(current(&shell), url("b.html").as_str());
    let post = format!("POST {} q=hi+there&via=btn", url("b.html"));
    assert!(
        site.fetched.borrow().contains(&post),
        "{:?}",
        site.fetched.borrow()
    );
}

#[test]
fn a_failed_load_shows_an_error_page_entry() {
    let a = "<title>A</title><a id=m href=missing.html>x</a>";
    let site = Rc::new(Site {
        pages: HashMap::from([(url("a.html").into(), a.as_bytes().to_vec())]),
        fetched: RefCell::default(),
        cookies: RefCell::default(),
    });
    let loader = site.clone();
    // As the window loads (main.rs): a failed load is the error page.
    let load: Load = Box::new(move |u: &Url, _: Option<&Post>| {
        let html = match loader.fetch(u) {
            Ok(res) => String::from_utf8_lossy(&res.bytes).into_owned(),
            Err(e) => error_page(u, &e.to_string()),
        };
        let shared: Rc<dyn ResourceLoader> = loader.clone();
        let page = Page::load_live(&html, u, W as f32, shared, MediaPrefs::default());
        Ok(PageDoc {
            page,
            at_seconds: 0.0,
        })
    });
    let mut shell = Shell::new(url("a.html"), load).unwrap();
    idle(&mut shell);

    // The broken link is an entry showing why.
    let at = center(&shell, "m");
    click(&mut shell, at);
    assert_eq!(current(&shell), url("missing.html").as_str());
    assert_eq!(shell.history, [url("a.html"), url("missing.html")]);
    assert_eq!(shell.info.title.as_deref(), Some("Can't open site.test"));

    // F5 tries again; Back returns.
    let fetches = site.fetched.borrow().len();
    key(&mut shell, Key::F5);
    assert_eq!(site.fetched.borrow().len(), fetches + 1);
    assert_eq!(
        site.fetched.borrow().last(),
        Some(&url("missing.html").into())
    );
    alt_key(&mut shell, Key::Left);
    assert_eq!(current(&shell), url("a.html").as_str());
    assert_eq!(shell.info.title.as_deref(), Some("A"));
}

#[cfg(feature = "js")] // E104-M5
#[test]
fn a_cookie_set_by_a_script_is_read_on_the_next_page() {
    let a = "<script>document.cookie = 'seen=1; path=/'</script><a id=go href=b.html>go</a>";
    let b = format!("{MARK}<script>if (document.cookie === 'seen=1') hit();</script>");
    let (mut shell, site) = open(&[("a.html", a), ("b.html", &b)], "a.html");
    let at = center(&shell, "go");
    click(&mut shell, at);
    assert!(idle(&mut shell).contains(&RED));
    assert_eq!(current(&shell), url("b.html").as_str());
    assert_eq!(*site.cookies.borrow(), ["seen=1"]);
}

#[test]
fn a_click_on_a_block_inside_a_link_follows_it() {
    // E90-M3: the block is split out of the inline `<a>` but is still its child.
    let a = "<a href=b.html><div id=d style='width:10px;height:10px'></div></a>";
    let (mut shell, _) = open(&[("a.html", a), ("b.html", "b")], "a.html");
    assert_eq!(rect(&shell, "d").width, 10.0);
    let at = center(&shell, "d");
    click(&mut shell, at);
    assert_eq!(current(&shell), url("b.html").as_str());
}

mod e96_tests {
    use super::*;

    /// The bytes of the window's rows of `p` at `scroll`.
    fn view(p: &Pixmap, scroll: f32) -> &[u8] {
        let (w, top) = (p.width() as usize * 4, scroll as usize);
        &p.data()[top * w..(top + H).min(p.height() as usize) * w]
    }

    /// Scrolling shows the rows of the whole-page render, though only the
    /// rows around the view are rasterised — again when it leaves them.
    #[test]
    fn scrolled_views_equal_the_whole_page_render() {
        let page = "<body style='margin:0'>\
            <div style='position:fixed;top:0;height:20px;width:100%;background:navy;\
                 box-shadow:0 5px 15px red'></div>\
            <div style='height:3000px;background:#cde'>\
            <p style='margin-top:500px;opacity:.5;text-shadow:2px 6px 6px blue'>text</p>\
            <div style='height:200px;margin:80px;box-shadow:0 0 30px 10px black;\
                 background:linear-gradient(white,teal)'></div>\
            </div></body>";
        let (mut shell, _) = open(&[("a.html", page)], "a.html");
        let (mut other, _) = open(&[("a.html", page)], "a.html");
        let mut full = |scroll: f32| {
            other.doc.page.scroll_to(scroll.floor()); // E108-M8: for the fixed box
            other.doc.page.render(W as f32, 0.0).0
        };
        assert_eq!(shell.page.height(), full(0.0).height());
        // Only the rows around the view were rasterised.
        assert_eq!(shell.band, 0..(H + H / 2) as u32);
        assert!(view(&shell.page, 2000.0).iter().all(|&b| b == 0));
        let mut bands = vec![shell.band.clone()];
        for k in [
            Key::Down,
            Key::PageDown,
            Key::PageDown,
            Key::End,
            Key::PageUp,
            Key::Home,
        ] {
            key(&mut shell, k);
            assert!(
                view(&shell.page, shell.scroll) == view(&full(shell.scroll), shell.scroll),
                "{k:?}"
            );
            bands.push(shell.band.clone());
        }
        for notches in [7.0, 3.0, -2.0, 30.0] {
            step(
                &mut shell,
                Input {
                    wheel_y: -10.0 * notches,
                    ..input()
                },
            );
            assert!(
                view(&shell.page, shell.scroll) == view(&full(shell.scroll), shell.scroll),
                "{notches}"
            );
        }
        // A short move keeps the band; the long ones rasterised new rows.
        assert_eq!(bands[0], bands[1]);
        assert!(bands.iter().any(|b| b.start > 2000));
    }
}

/// E99-M5: input to `<iframe>` documents. The frame is the window's top-left
/// 200×100; every case runs for a frame the render loads (a script-free
/// page) and for one that is a realm of the page's script context.
mod e99_tests {
    use super::*;

    const GREEN: u32 = 0x0000_FF00;
    const BLUE: u32 = 0x0000_00FF;
    const BOX: &str = "display:block;margin:0;width:100px;height:30px";

    /// `top.html`: `child.html` in an iframe (with `attrs`), then `rest`;
    /// without a script and with one.
    fn tops(attrs: &str, rest: &str) -> [String; 2] {
        let frame = format!(
            "<body style='margin:0'><iframe {attrs} src='child.html' \
             style='display:block;border:0;width:200px;height:100px'></iframe>{rest}"
        );
        let scripted = format!("{frame}<script>window.scripted = true</script>");
        [frame, scripted]
    }

    /// A shell on `top.html` for each kind of frame.
    fn each(attrs: &str, rest: &str, child: &str, mut f: impl FnMut(TestShell, Rc<Site>)) {
        let two = "<body style='margin:0;background:#f00'>";
        for top in tops(attrs, rest) {
            let pages = [
                ("top.html", &top[..]),
                ("child.html", child),
                ("two.html", two),
            ];
            let (shell, site) = open(&pages, "top.html");
            f(shell, site);
        }
    }

    fn px(frame: &[u32], x: usize, y: usize) -> u32 {
        frame[y * W + x]
    }

    fn fetched(site: &Site, name: &str) -> bool {
        let fetched = site.fetched.borrow();
        fetched.iter().any(|u| u.contains(name))
    }

    #[cfg(feature = "js")] // E104-M5
    #[test]
    fn a_click_in_a_frame_runs_its_handler_and_repaints() {
        let child = format!(
            "<body style='margin:0'><button style='{BOX}' \
             onclick=\"document.body.style.background = '#f00'\">b</button>"
        );
        each("", "", &child, |mut shell, _| {
            assert_ne!(px(&idle(&mut shell), 150, 80), RED);
            assert_eq!(px(&click(&mut shell, (50.0, 15.0)), 150, 80), RED);
            // Outside the frame nothing changed.
            assert_eq!(px(&idle(&mut shell), 300, 200), 0x00FF_FFFF);
        });
    }

    #[cfg(feature = "js")] // E104-M5
    #[test]
    fn a_frame_event_stays_in_the_frame_and_focus_goes_to_the_iframe() {
        let child = format!(
            "<body style='margin:0'><button style='{BOX}'>b</button><script>\
             document.querySelector('button').addEventListener('click', function (e) {{\
               if (e.clientX === 50 && e.clientY === 15) \
                 parent.document.getElementById('seen').style.background = '#0f0' }})</script>"
        );
        let rest = "<div id='seen' style='height:20px'></div><div id='probe' style='height:20px'>\
            </div><script>document.addEventListener('click', function () { \
              document.body.style.background = '#00f' });\
            setInterval(function () { var a = document.activeElement;\
              if (a && a.tagName === 'IFRAME') \
                document.getElementById('probe').style.background = '#f00' }, 10)</script>";
        let top = &tops("", rest)[0];
        let (mut shell, _) = open(&[("top.html", top), ("child.html", &child)], "top.html");
        mouse(&mut shell, 50.0, 15.0, false);
        click(&mut shell, (50.0, 15.0));
        let frame = wait(&mut shell, 0.05);
        // The frame's listener ran in its realm with the frame's coordinates…
        assert_eq!(px(&frame, 300, 110), GREEN);
        // …the page's own `click` listener did not, and it sees the focus.
        assert_ne!(px(&frame, 300, 250), BLUE);
        assert_eq!(px(&frame, 300, 130), RED);
    }

    #[test]
    fn a_link_in_a_frame_navigates_the_frame_only() {
        let child = format!("<body style='margin:0'><a href='two.html' style='{BOX}'>go</a>");
        // E233-M1: a step of the history of the window, which a page with scripts keeps.
        let mut steps = [1, if cfg!(feature = "js") { 2 } else { 1 }].into_iter();
        each("", "", &child, |mut shell, site| {
            let over = Some((50.0, 15.0));
            let hover = Input {
                mouse: over,
                mouse_clamped: over,
                ..input()
            };
            assert!(shell.frame(&hover).hand_cursor);
            click(&mut shell, (50.0, 15.0));
            let frame = idle(&mut shell);
            assert_eq!(px(&frame, 150, 80), RED);
            assert_ne!(px(&frame, 300, 200), RED);
            assert!(current(&shell).ends_with("top.html"));
            assert!(fetched(&site, "two.html"));
            let steps = steps.next().unwrap();
            assert_eq!(shell.history.len(), steps);
            if steps == 2 {
                alt_key(&mut shell, Key::Left);
                assert_ne!(px(&idle(&mut shell), 150, 80), RED);
                assert!(current(&shell).ends_with("top.html"));
            }
        });
        // `target=_top` navigates the window, `_blank` nothing.
        let top = child.replace("<a ", "<a target='_top' ");
        each("", "", &top, |mut shell, _| {
            click(&mut shell, (50.0, 15.0));
            assert!(current(&shell).ends_with("two.html"));
        });
        let blank = child.replace("<a ", "<a target='_blank' ");
        each("", "", &blank, |mut shell, site| {
            click(&mut shell, (50.0, 15.0));
            assert!(current(&shell).ends_with("top.html") && !fetched(&site, "two.html"));
        });
        // A sandbox without `allow-top-navigation` keeps the window.
        each("sandbox", "", &top, |mut shell, site| {
            click(&mut shell, (50.0, 15.0));
            assert!(current(&shell).ends_with("top.html") && !fetched(&site, "two.html"));
        });
    }

    #[cfg(feature = "js")] // E104-M5
    #[test]
    fn typing_goes_to_the_text_input_of_a_frame() {
        let child = "<body style='margin:0'>\
            <input id='i' style='display:block;margin:0;width:150px;height:30px'><script>\
            document.getElementById('i').addEventListener('input', function (e) {\
              if (e.target.value === 'ac') document.body.style.background = '#f00' })</script>";
        each("", "", child, |mut shell, _| {
            click(&mut shell, (50.0, 15.0));
            let caret = shell.info.caret.expect("the frame's caret");
            assert!(caret.x < 150.0 && caret.y < 30.0, "{caret:?}");
            type_text(&mut shell, "ab");
            assert!(shell.info.caret.unwrap().x > caret.x);
            key(&mut shell, Key::Backspace);
            assert_ne!(px(&idle(&mut shell), 150, 80), RED);
            assert_eq!(px(&type_text(&mut shell, "c"), 150, 80), RED);
        });
    }

    #[test]
    fn the_wheel_scrolls_the_frame_then_the_page() {
        let child = "<body style='margin:0'><div style='height:100px;background:#f00'></div>\
            <div style='height:300px;background:#00f'></div>";
        each("", TALL, child, |mut shell, _| {
            let wheel = |shell: &mut TestShell, wheel_y| {
                let at = Some((50.0, 50.0));
                step(
                    shell,
                    Input {
                        mouse: at,
                        mouse_clamped: at,
                        wheel_y,
                        ..input()
                    },
                )
            };
            assert_eq!(px(&idle(&mut shell), 50, 50), RED);
            assert_eq!(px(&wheel(&mut shell, -30.0), 50, 50), BLUE);
            assert_eq!(shell.scroll, 0.0);
            // To the frame's end (clamped), then the page takes the wheel.
            wheel(&mut shell, -100.0);
            assert_eq!(shell.scroll, 0.0);
            wheel(&mut shell, -10.0);
            assert!(shell.scroll > 0.0);
        });
    }

    #[test]
    fn hover_applies_inside_a_frame() {
        let child = "<style>#h { width: 100px; height: 50px; background: #00f }
            #h:hover { background: #f00 }</style><body style='margin:0'><div id=h></div>";
        each("", "", child, |mut shell, _| {
            assert_eq!(px(&idle(&mut shell), 50, 25), BLUE);
            assert_eq!(px(&mouse(&mut shell, 50.0, 25.0, false), 50, 25), RED);
            assert_eq!(px(&mouse(&mut shell, 300.0, 200.0, false), 50, 25), BLUE);
        });
    }

    #[cfg(feature = "js")] // E104-M5
    #[test]
    fn a_sandbox_runs_no_script_without_allow_scripts() {
        let child = format!(
            "<body style='margin:0'><button style='{BOX}' \
             onclick=\"document.body.style.background = '#f00'\">b</button>\
             <script>document.body.style.background = '#f00'</script>"
        );
        each("sandbox", "", &child, |mut shell, _| {
            assert_ne!(px(&idle(&mut shell), 150, 80), RED);
            assert_ne!(px(&click(&mut shell, (50.0, 15.0)), 150, 80), RED);
        });
        each("sandbox='allow-scripts'", "", &child, |mut shell, _| {
            assert_eq!(px(&idle(&mut shell), 150, 80), RED);
        });
    }

    #[test]
    fn a_sandbox_submits_no_form_without_allow_forms() {
        let child = format!(
            "<body style='margin:0'><form action='two.html'>\
             <input type='submit' name='s' value='go' style='{BOX}'></form>"
        );
        each("sandbox='allow-scripts'", "", &child, |mut shell, site| {
            assert_ne!(px(&click(&mut shell, (50.0, 15.0)), 150, 80), RED);
            assert!(!fetched(&site, "two.html"));
        });
        each("sandbox='allow-forms'", "", &child, |mut shell, site| {
            click(&mut shell, (50.0, 15.0));
            assert!(fetched(&site, "two.html?s=go"));
            assert!(current(&shell).ends_with("top.html"));
        });
    }
}

mod e101_m5_tests {
    use super::*;

    /// A drop-down at the top left; its `input` / `change` events and the
    /// clicks on `#d` are logged in the document title.
    // E114-M1: a pick is the option's selectedness (`selectedOptions`), not
    // its `selected` attribute.
    const PAGE: &str = "<title>log</title><body style='margin:0'>\
        <select id=s style='display:block;margin:0'><option>apple<option disabled>avocado\
        <option>banana<option>cherry</select>\
        <div id=d style='margin-top:150px;height:40px'></div><div style='height:1000px'></div>\
        <script>var s = document.getElementById('s');\
        function log(t) { document.title += ' ' + t; }\
        ['input', 'change'].forEach(function (t) {\
          s.addEventListener(t, function (e) {\
            log(e.type + ':' + s.selectedOptions[0].textContent); }); });\
        document.getElementById('d').onclick = function () { log('click'); };\
        </script>";

    fn log(shell: &TestShell) -> &str {
        shell.info.title.as_deref().unwrap_or("")
    }

    /// The index of the selected row of `#s`.
    fn selected(shell: &TestShell) -> usize {
        let rows = shell.doc.page.select_options(node(shell, "s")).unwrap();
        rows.iter().position(|o| o.selected).unwrap()
    }

    /// The window-space middle of popup row `i` (the popup is below `#s`).
    fn row(shell: &TestShell, i: usize) -> (f32, f32) {
        let r = rect(shell, "s");
        (r.x + r.width / 2.0, r.y + r.height + 11.0 + 20.0 * i as f32)
    }

    fn opened() -> TestShell {
        let (mut shell, _) = open(&[("a.html", PAGE)], "a.html");
        let at = center(&shell, "s");
        click(&mut shell, at);
        assert!(shell.popup_open());
        shell
    }

    #[cfg(feature = "js")] // E104-M5
    #[test]
    fn a_click_in_the_popup_picks_and_fires_input_then_change_once() {
        let mut shell = opened();
        assert_eq!(selected(&shell), 0);
        // A disabled option is not picked; the popup stays.
        let at = row(&shell, 1);
        click(&mut shell, at);
        assert!(shell.popup_open());
        // The pointer moves the highlight (not onto a disabled option).
        let (x, y) = row(&shell, 3);
        mouse(&mut shell, x, y, false);
        assert_eq!(shell.popup.as_ref().unwrap().at, 3);
        mouse(&mut shell, x, y - 40.0, false);
        assert_eq!(shell.popup.as_ref().unwrap().at, 3);
        let at = row(&shell, 2);
        click(&mut shell, at);
        assert!(!shell.popup_open());
        assert_eq!(selected(&shell), 2);
        assert_eq!(log(&shell), "log input:banana change:banana");
        // Picking the selected option again changes nothing.
        let at = center(&shell, "s");
        click(&mut shell, at);
        let at = row(&shell, 2);
        click(&mut shell, at);
        assert!(!shell.popup_open());
        assert_eq!(log(&shell), "log input:banana change:banana");
    }

    /// E195: only what the user does lets a script open it, once.
    #[cfg(feature = "js")]
    #[test]
    fn show_picker_opens_the_popup_for_a_press() {
        let page = "<style>body { margin: 0 }</style><select id=s><option>a<option>b</select><p id=d>press</p><script>\
            const active = () => +navigator.userActivation.hasBeenActive + '' + +navigator.userActivation.isActive;\
            const show = () => { try { s.showPicker(); return 'shown'; } catch (e) { return e.name; } };\
            document.title = active() + show();\
            d.onmousedown = () => { document.title = active() + show() + active() + show(); };</script>";
        let (mut shell, _) = open(&[("a.html", page)], "a.html");
        assert_eq!((log(&shell), shell.popup_open()), ("00NotAllowedError", false));
        let (x, y) = center(&shell, "d");
        mouse(&mut shell, x, y, true);
        assert_eq!((log(&shell), shell.popup_open()), ("11shown10NotAllowedError", true));
        // Neither the button held nor its release picks a row or closes it.
        mouse(&mut shell, x, y, true);
        mouse(&mut shell, x, y, false);
        assert_eq!((selected(&shell), shell.popup_open()), (0, true));
        let at = row(&shell, 1);
        click(&mut shell, at);
        assert_eq!((selected(&shell), shell.popup_open()), (1, false));
    }

    #[cfg(feature = "js")] // E104-M5
    #[test]
    fn escape_or_a_click_outside_closes_without_a_change() {
        let mut shell = opened();
        key(&mut shell, Key::Down);
        key(&mut shell, Key::Escape);
        assert!(!shell.popup_open());
        assert_eq!((selected(&shell), log(&shell)), (0, "log"));
        // The click that closes the popup is not the page's; the next is.
        let (s, d) = (center(&shell, "s"), center(&shell, "d"));
        click(&mut shell, s);
        assert!(shell.popup_open());
        click(&mut shell, d);
        assert!(!shell.popup_open());
        assert_eq!((selected(&shell), log(&shell)), (0, "log"));
        click(&mut shell, d);
        assert_eq!(log(&shell), "log click");
    }

    #[cfg(feature = "js")] // E104-M5
    #[test]
    fn keys_open_move_and_pick_and_the_page_gets_none() {
        let (mut shell, _) = open(&[("a.html", PAGE)], "a.html");
        key(&mut shell, Key::Tab);
        assert_eq!(shell.state.focus, Some(node(&shell, "s")));
        type_text(&mut shell, " ");
        assert!(shell.popup_open());
        let at = |shell: &TestShell| shell.popup.as_ref().unwrap().at;
        // Down skips the disabled option; End / Home; type-ahead.
        key(&mut shell, Key::Down);
        assert_eq!(at(&shell), 2);
        key(&mut shell, Key::End);
        assert_eq!(at(&shell), 3);
        key(&mut shell, Key::Home);
        assert_eq!(at(&shell), 0);
        key(&mut shell, Key::Up);
        assert_eq!(at(&shell), 0);
        type_text(&mut shell, "c");
        assert_eq!(at(&shell), 3);
        // A second letter in time narrows ("ch"); after a pause a letter
        // starts anew.
        type_text(&mut shell, "h");
        assert_eq!(at(&shell), 3);
        wait(&mut shell, 1.5);
        type_text(&mut shell, "b");
        assert_eq!(at(&shell), 2);
        // The wheel is the popup's too: the page did not scroll.
        let wheel = Input {
            wheel_y: -30.0,
            mouse: Some((300.0, 200.0)),
            ..input()
        };
        step(&mut shell, wheel);
        assert_eq!(shell.scroll, 0.0);
        key(&mut shell, Key::Enter);
        assert!(!shell.popup_open());
        assert_eq!(selected(&shell), 2);
        assert_eq!(log(&shell), "log input:banana change:banana");
        // Alt+Down and Enter open as well.
        alt_key(&mut shell, Key::Down);
        assert!(shell.popup_open());
        key(&mut shell, Key::Down);
        key(&mut shell, Key::Enter);
        assert_eq!(selected(&shell), 3);
        key(&mut shell, Key::Enter);
        assert!(shell.popup_open());
        assert_eq!(shell.scroll, 0.0);
    }

    #[test]
    fn the_popup_is_drawn_over_the_page_until_it_closes() {
        let mut shell = opened();
        let frame = idle(&mut shell);
        let r = rect(&shell, "s");
        let (x, y) = (r.x as usize, (r.y + r.height).ceil() as usize);
        let px = |frame: &[u32], x: usize, y: usize| frame[y * W + x];
        // Its border; the selected row is highlighted, the others are not.
        assert_eq!(px(&frame, x, y), 0x0076_7676);
        let right = x + r.width.ceil() as usize - 3;
        assert_eq!(px(&frame, right, y + 10), 0x0098_CBFE);
        assert_eq!(px(&frame, right, y + 30), 0x00FF_FFFF);
        // The labels are written in the rows.
        let inked = |row: usize| {
            let ys = y + 1 + 20 * row..y + 21 + 20 * row;
            let dark = |&(px_x, px_y): &(usize, usize)| px(&frame, px_x, px_y) >> 16 < 0x60;
            ys.flat_map(|py| (x + 1..x + 40).map(move |px| (px, py)))
                .filter(dark)
                .count()
        };
        assert!(inked(0) > 10 && inked(2) > 10, "{} {}", inked(0), inked(2));
        // Four rows, then the page again.
        assert_eq!(px(&frame, x, y + 81), 0x0076_7676);
        assert_eq!(px(&frame, x, y + 82), 0x00FF_FFFF);
        let frame = key(&mut shell, Key::Escape);
        assert_eq!(px(&frame, x, y), 0x00FF_FFFF);
    }

    #[test]
    fn a_long_list_scrolls_and_opens_above_when_there_is_more_room() {
        let options: String = (0..30).map(|i| format!("<option>o{i}")).collect();
        let page = format!(
            "<body style='margin:0'><select id=s style='display:block;margin-top:200px'>\
             {options}</select>"
        );
        let (mut shell, _) = open(&[("a.html", &page)], "a.html");
        let at = center(&shell, "s");
        click(&mut shell, at);
        // 200px above the control: 9 rows of the 30, ending at its top.
        let state = |shell: &TestShell| {
            let p = shell.popup.as_ref().unwrap();
            (p.at, p.top)
        };
        key(&mut shell, Key::End);
        assert_eq!(state(&shell), (29, 21));
        key(&mut shell, Key::Up);
        assert_eq!(state(&shell), (28, 21));
        key(&mut shell, Key::Home);
        assert_eq!(state(&shell), (0, 0));
        // Three wheel notches down, then a click on the last row shown.
        let wheel = Input {
            wheel_y: -30.0,
            ..input()
        };
        let frame = step(&mut shell, wheel);
        assert_eq!(state(&shell), (0, 3));
        assert_eq!(frame[18 * W], 0x0076_7676); // the popup's top border
        click(&mut shell, (20.0, 190.0));
        assert!(!shell.popup_open());
        let rows = shell.doc.page.select_options(node(&shell, "s")).unwrap();
        assert_eq!(rows.iter().position(|o| o.selected), Some(11));
    }

    #[cfg(feature = "js")] // E104-M5
    #[test]
    fn list_boxes_and_disabled_controls_open_nothing_and_a_removed_one_closes() {
        let page = "<body style='margin:0'><select id=l size=2 style='display:block'><option>a\
            <option>b</select><select id=o disabled style='display:block'><option>a</select>\
            <select id=s style='display:block'><option>a<option>b</select>\
            <script>var s = document.getElementById('s');\
            s.onchange = function () { setTimeout(function () { s.remove(); }, 500); };</script>";
        let (mut shell, _) = open(&[("a.html", page)], "a.html");
        for id in ["l", "o"] {
            let at = center(&shell, id);
            click(&mut shell, at);
            assert!(!shell.popup_open(), "{id}");
        }
        // Picking "b" starts the timer; the popup opened next loses its
        // control.
        let at = center(&shell, "s");
        click(&mut shell, at);
        key(&mut shell, Key::Down);
        key(&mut shell, Key::Enter);
        click(&mut shell, at);
        assert!(shell.popup_open());
        wait(&mut shell, 0.6);
        idle(&mut shell);
        assert!(!shell.popup_open());
    }

    #[cfg(feature = "js")] // E104-M5
    #[test]
    fn composition_events_come_in_order_around_the_pre_edit_text() {
        let page = "<title>log</title><body style='margin:0'>\
            <input id=i style='display:block'><script>var i = document.getElementById('i');\
            ['compositionstart', 'compositionupdate', 'compositionend'].forEach(function (t) {\
              i.addEventListener(t, function (e) {\
                document.title += ' ' + e.type.slice(11)\
                  + (e instanceof CompositionEvent ? ':' : '?') + e.data; }); });\
            ['beforeinput', 'input'].forEach(function (t) {\
              i.addEventListener(t, function (e) {\
                if (e.inputType != 'insertCompositionText') return;\
                document.title += ' ' + e.type + ':' + e.data\
                  + (e.isComposing === true ? '*' : '') + '=' + i.value; }); });</script>";
        let (mut shell, _) = open(&[("a.html", page)], "a.html");
        let mut seen = 3;
        // What a composition step adds to the log.
        let mut next = |shell: &mut TestShell, c: Composition| {
            let composition = Some(c);
            let step_in = Input {
                composition,
                ..input()
            };
            step(shell, step_in);
            let new = log(shell)[seen..].trim().to_string();
            seen = log(shell).len();
            new
        };
        // Nothing focused: nothing fires.
        assert_eq!(next(&mut shell, Composition::Start), "");
        let at = center(&shell, "i");
        click(&mut shell, at);
        type_text(&mut shell, "a");
        assert_eq!(next(&mut shell, Composition::Start), "start:");
        assert_eq!(
            next(&mut shell, Composition::Update("ㅎ".into())),
            "update:ㅎ beforeinput:ㅎ*=a input:ㅎ*=aㅎ"
        );
        assert_eq!(
            next(&mut shell, Composition::Update("하".into())),
            "update:하 beforeinput:하*=aㅎ input:하*=a하"
        );
        // Committing other text replaces the pre-edit text first.
        assert_eq!(
            next(&mut shell, Composition::End("한".into())),
            "update:한 beforeinput:한*=a하 input:한*=a한 end:한"
        );
        // A commit with no steps before it is a whole composition.
        assert_eq!(
            next(&mut shell, Composition::End("글".into())),
            "start: update:글 beforeinput:글*=a한 input:글*=a한글 end:글"
        );
        // Committing the pre-edit text as it stands inserts nothing more.
        next(&mut shell, Composition::Update("x".into()));
        assert_eq!(next(&mut shell, Composition::End("x".into())), "end:x");
    }
}

mod e101_m4_tests {
    use super::*;

    #[cfg(feature = "js")] // E104-M5
    #[test]
    fn keys_edit_a_focused_editing_host() {
        // The marker turns red when the host's markup and the `input` events
        // are the expected ones — and Enter was no click.
        let html = format!(
            "{MARK}<div id='h' contenteditable style='height:60px'>ab</div>\
             <script>var h = document.getElementById('h'), types = [], clicks = 0;\
             h.addEventListener('click', function () {{ clicks++ }});\
             h.addEventListener('input', function (e) {{ types.push(e.inputType);\
               if (h.innerHTML === '<div>x</div><div>a</div>' && clicks === 1 && types.join() ===\
                 'insertText,insertParagraph,insertText,deleteContentBackward,deleteContentForward')\
                 hit() }});</script>"
        );
        let (mut shell, _) = open(&[("a.html", &html)], "a.html");
        // E101-M6: a click puts the caret at the text under it (E101-M2):
        // before the "a".
        let r = rect(&shell, "h");
        click(&mut shell, (r.x + 1.0, r.y + 5.0));
        assert_eq!(shell.state.focus, Some(node(&shell, "h")));
        type_text(&mut shell, "x");
        key(&mut shell, Key::Enter);
        type_text(&mut shell, "y");
        key(&mut shell, Key::Backspace);
        assert!(!key(&mut shell, Key::Right).contains(&RED));
        assert!(key(&mut shell, Key::Delete).contains(&RED));
    }
}

/// E101-M3: Shift+arrows and Ctrl+A / C / X / V, on real pages. The page
/// logs its events (with the input's value at that time) in its title.
mod e101_m3_tests {
    use super::*;

    /// A page with an input and a paragraph; `handlers` is the body of the
    /// function every `copy` / `cut` / `paste` event `e` runs first.
    fn page(handlers: &str) -> String {
        format!(
            "<title>-</title><input id='i'><p>plain text</p><script>\
             var log = [], i = document.getElementById('i');\
             function note(s) {{ log.push(s); document.title = log.join(' '); }}\
             ['copy', 'cut', 'paste'].forEach(function (t) {{\
               document.addEventListener(t, function (e) {{ {handlers}\
                 note(t + '@' + (e.target.id || e.target.localName) + '['\
                   + e.clipboardData.getData('text/plain') + ']=' + i.value); }}); }});\
             ['input', 'select'].forEach(function (t) {{\
               i.addEventListener(t, function () {{ note(t + '=' + i.value); }}); }});\
             </script>"
        )
    }

    /// Open `page(handlers)` and type "hello" into its input.
    fn typed(handlers: &str) -> TestShell {
        let (mut shell, _) = open(&[("a.html", &page(handlers))], "a.html");
        let at = center(&shell, "i");
        click(&mut shell, at);
        type_text(&mut shell, "hello");
        shell
    }

    /// Press `key` with Ctrl held; the platform reports its letter as text.
    fn ctrl(shell: &mut TestShell, key: Key, letter: &str) {
        step(shell, Input { keys: vec![key], ctrl: true, text: letter.into(), ..input() });
    }

    fn shift(shell: &mut TestShell, key: Key) {
        step(shell, Input { keys: vec![key], shift: true, ..input() });
    }

    /// The events logged since the last call.
    fn log(shell: &mut TestShell, seen: &mut usize) -> String {
        idle(shell);
        let all = shell.info.title.clone().unwrap_or_default();
        let new = all[*seen..].trim().to_string();
        *seen = all.len();
        new
    }

    #[cfg(feature = "js")] // E104-M5
    #[test]
    fn copy_cut_and_paste_fire_their_events_in_order() {
        let mut shell = typed("");
        let seen = &mut 0;
        log(&mut shell, seen);
        // Shift+Left twice selects "lo".
        shift(&mut shell, Key::Left);
        shift(&mut shell, Key::Left);
        assert_eq!(log(&mut shell, seen), "select=hello select=hello");
        // Copy: the event, then the selection is on the clipboard. The "c"
        // typed with Ctrl is no text.
        ctrl(&mut shell, Key::C, "c");
        assert_eq!(log(&mut shell, seen), "copy@i[]=hello");
        assert_eq!(shell.clipboard.get(), "lo");
        // Cut: `cut` sees the old value, `input` the new one.
        shell.clipboard.set("");
        ctrl(&mut shell, Key::X, "x");
        assert_eq!(log(&mut shell, seen), "cut@i[]=hello input=hel");
        assert_eq!(shell.clipboard.get(), "lo");
        // Paste: `paste` carries the text before it is inserted at the caret.
        ctrl(&mut shell, Key::V, "v");
        ctrl(&mut shell, Key::V, "v");
        assert_eq!(log(&mut shell, seen), "paste@i[lo]=hel input=hello paste@i[lo]=hello input=hellolo");
        // Ctrl+A selects the whole value; a paste replaces it.
        shell.clipboard.set("new\nline");
        ctrl(&mut shell, Key::A, "a");
        ctrl(&mut shell, Key::V, "v");
        assert_eq!(log(&mut shell, seen), "select=hellolo paste@i[new\nline]=hellolo input=newline");
        // With nothing selected a copy fires but leaves the clipboard alone.
        ctrl(&mut shell, Key::C, "c");
        assert_eq!(log(&mut shell, seen), "copy@i[]=newline");
        assert_eq!(shell.clipboard.get(), "new\nline");
    }

    #[cfg(feature = "js")] // E104-M5
    #[test]
    fn prevent_default_replaces_the_copy_and_stops_cut_and_paste() {
        let mut shell = typed(
            "e.preventDefault(); if (t === 'copy') e.clipboardData.setData('text/plain', 'custom');",
        );
        let seen = &mut 0;
        ctrl(&mut shell, Key::A, "a");
        log(&mut shell, seen);
        // The listener's data goes to the clipboard instead of the selection.
        ctrl(&mut shell, Key::C, "c");
        assert_eq!(log(&mut shell, seen), "copy@i[custom]=hello");
        assert_eq!(shell.clipboard.get(), "custom");
        // A cancelled cut with no data: nothing is copied or deleted.
        ctrl(&mut shell, Key::X, "x");
        assert_eq!(log(&mut shell, seen), "cut@i[]=hello");
        assert_eq!(shell.clipboard.get(), "custom");
        // A cancelled paste inserts nothing.
        ctrl(&mut shell, Key::V, "v");
        assert_eq!(log(&mut shell, seen), "paste@i[custom]=hello");
    }

    #[cfg(feature = "js")] // E104-M5
    #[test]
    fn ctrl_a_and_c_copy_the_document_text() {
        let (mut shell, _) = open(&[("a.html", &page(""))], "a.html");
        let seen = &mut 0;
        ctrl(&mut shell, Key::C, "c");
        assert_eq!(log(&mut shell, seen), "copy@body[]=");
        assert_eq!(shell.clipboard.get(), "", "nothing selected");
        ctrl(&mut shell, Key::A, "a");
        ctrl(&mut shell, Key::C, "c");
        assert_eq!(log(&mut shell, seen), "copy@body[]=");
        assert!(shell.clipboard.get().contains("plain text"));
        // A paste with nothing editable focused only fires the event.
        shell.clipboard.set("x");
        ctrl(&mut shell, Key::V, "v");
        assert_eq!(log(&mut shell, seen), "paste@body[x]=");
    }
}

/// E101-M2: selecting document text with the pointer.
#[cfg(test)]
mod e101_m2_tests {
    use super::*;

    const HIGHLIGHT: u32 = 0x00B4_D5FE;
    const STYLE: &str = "<style>body { margin: 0; font: 16px/20px sans-serif } \
        p, div { margin: 0 }</style>";
    const LINES: &str = "<p id='p'>hello big world</p><p>second line</p>";

    fn page(body: &str) -> TestShell {
        let html = format!("<!doctype html>{STYLE}<body>{body}");
        open(&[("a.html", &html), ("b.html", "<p>b</p>")], "a.html").0
    }

    fn selected(shell: &TestShell) -> String {
        shell.doc.page.selected_text()
    }

    fn highlighted(frame: &[u32]) -> usize {
        frame.iter().filter(|&&p| p == HIGHLIGHT).count()
    }

    /// A press at `at` with Shift held or not, then the release.
    fn click_with(shell: &mut TestShell, at: (f32, f32), shift: bool) -> Vec<u32> {
        let mouse = Some(at);
        let frame = |left_down| Input {
            mouse,
            mouse_clamped: mouse,
            left_down,
            shift,
            ..input()
        };
        step(shell, frame(true));
        step(shell, frame(false))
    }

    #[test]
    fn a_drag_selects_the_text_it_passes_and_a_click_clears_it() {
        let mut shell = page(LINES);
        mouse(&mut shell, 0.0, 5.0, true);
        assert_eq!(selected(&shell), "");
        let first = mouse(&mut shell, 399.0, 5.0, true);
        assert_eq!(selected(&shell), "hello big world");
        assert!(highlighted(&first) > 1000, "{}", highlighted(&first));
        // On to the second line, with the pointer leaving the window.
        let outside = Input {
            mouse: None,
            mouse_clamped: Some((399.0, 25.0)),
            left_down: true,
            ..input()
        };
        let both = step(&mut shell, outside);
        assert_eq!(selected(&shell), "hello big worldsecond line");
        assert!(highlighted(&both) > highlighted(&first));
        // Releasing keeps it, and so does moving with the button up.
        let released = mouse(&mut shell, 399.0, 25.0, false);
        mouse(&mut shell, 10.0, 5.0, false);
        assert_eq!(selected(&shell), "hello big worldsecond line");
        assert_eq!(highlighted(&released), highlighted(&both));
        // A drag back over the start: a backward selection.
        mouse(&mut shell, 399.0, 25.0, true);
        mouse(&mut shell, 0.0, 5.0, true);
        mouse(&mut shell, 0.0, 5.0, false);
        assert_eq!(selected(&shell), "hello big worldsecond line");
        let sel = shell.doc.page.selection().unwrap();
        assert_eq!(sel.focus.offset, 0);
        // A click collapses it.
        let clicked = click(&mut shell, (10.0, 25.0));
        assert_eq!(selected(&shell), "");
        assert_eq!(highlighted(&clicked), 0);
        let caret = shell.doc.page.selection().unwrap();
        assert_eq!(caret.anchor, caret.focus);
    }

    #[test]
    fn a_double_click_on_a_first_line_selects_its_word() {
        // E115-M5: the text of a first line is in its own style, still the
        // element's text: the word under the pointer, then the next line's.
        let html = "<style>p { width: 120px } p::first-line { color: blue }</style>\
                    <p>hello big world second line</p>";
        let mut shell = page(html);
        click(&mut shell, (55.0, 5.0));
        click(&mut shell, (55.0, 5.0));
        assert_eq!(selected(&shell), "big");
        wait(&mut shell, 1.0);
        click(&mut shell, (10.0, 25.0));
        click(&mut shell, (10.0, 25.0));
        assert_eq!(selected(&shell), "second");
    }

    #[test]
    fn double_click_selects_a_word_triple_the_block_shift_click_extends() {
        let mut shell = page(LINES);
        click(&mut shell, (55.0, 5.0));
        assert_eq!(selected(&shell), "");
        click(&mut shell, (55.0, 5.0));
        assert_eq!(selected(&shell), "big");
        click(&mut shell, (55.0, 5.0));
        assert_eq!(selected(&shell), "hello big world");
        // A press later, or elsewhere, starts over.
        wait(&mut shell, 1.0);
        click(&mut shell, (55.0, 5.0));
        assert_eq!(selected(&shell), "");
        click(&mut shell, (0.0, 25.0));
        assert_eq!(selected(&shell), "");
        // Shift+click extends from the anchor, either way.
        wait(&mut shell, 1.0);
        click_with(&mut shell, (399.0, 25.0), true);
        assert_eq!(selected(&shell), "second line");
        wait(&mut shell, 1.0);
        click_with(&mut shell, (0.0, 5.0), true);
        assert_eq!(selected(&shell), "hello big world");
    }

    #[cfg(feature = "js")] // E104-M5
    #[test]
    fn scripts_can_stop_the_selection() {
        for ty in ["mousedown", "selectstart"] {
            let script = format!(
                "<script>document.getElementById('p').addEventListener('{ty}', \
                 function (e) {{ e.preventDefault() }})</script>"
            );
            let mut shell = page(&format!("{LINES}{script}"));
            mouse(&mut shell, 0.0, 5.0, true);
            mouse(&mut shell, 399.0, 25.0, true);
            mouse(&mut shell, 399.0, 25.0, false);
            assert_eq!(shell.doc.page.selection(), None, "{ty}");
            // Not from the other paragraph.
            mouse(&mut shell, 0.0, 25.0, true);
            mouse(&mut shell, 399.0, 25.0, true);
            assert_eq!(selected(&shell), "second line", "{ty}");
        }
    }

    #[test]
    fn links_text_controls_and_the_thumb_keep_working() {
        let body = "<p><a href='b.html'>link text</a> tail</p><input id='i' value='abcdef'>\
            <p style='height: 2000px'>tall</p>";
        // A press in a text control places its caret and selects nothing.
        let mut shell = page(body);
        // (E179-M2: a press on the link would drag that.)
        mouse(&mut shell, 300.0, 5.0, true);
        mouse(&mut shell, 0.0, 5.0, true);
        assert_eq!(selected(&shell), "link text tail");
        mouse(&mut shell, 0.0, 5.0, false);
        click(&mut shell, (20.0, 30.0));
        assert_eq!(shell.doc.page.selection(), None);
        assert!(shell.info.caret.is_some());
        // Dragging the scrollbar thumb scrolls and selects nothing.
        mouse(&mut shell, 397.0, 5.0, true);
        mouse(&mut shell, 397.0, 100.0, true);
        mouse(&mut shell, 397.0, 100.0, false);
        assert!(shell.scroll > 100.0);
        assert_eq!(shell.doc.page.selection(), None);
        // A click on a link still follows it.
        let mut shell = page(body);
        click(&mut shell, (10.0, 5.0));
        assert!(shell.history[shell.cur].url.as_str().ends_with("b.html"));
    }

    #[test]
    fn a_click_in_editable_content_shows_the_caret() {
        let mut shell = page("<div contenteditable>edit me</div><p>plain</p>");
        assert_eq!(shell.info.caret, None);
        click(&mut shell, (30.0, 5.0));
        let caret = shell.info.caret.expect("a caret in the editing host");
        assert!(caret.x > 15.0 && caret.x < 45.0 && caret.y == 1.0, "{caret:?}");
        click(&mut shell, (30.0, 25.0));
        assert_eq!(shell.info.caret, None);
    }
}

/// E101-M6: the milestones together — the pointer's caret (M2), the
/// clipboard keys (M3) and the editing host (M4).
mod e101_m6_tests {
    use super::*;

    #[cfg(feature = "js")] // E104-M5
    #[test]
    fn select_all_cut_and_paste_in_an_editing_host() {
        let html = "<title>-</title><p>outside</p><div id='h' contenteditable>ab</div>\
             <script>var h = document.getElementById('h');\
             h.addEventListener('input', function () { document.title = '[' + h.innerHTML + ']' });\
             </script>";
        let (mut shell, _) = open(&[("a.html", html)], "a.html");
        let ctrl = |shell: &mut TestShell, key, letter: &str| {
            step(shell, Input { keys: vec![key], ctrl: true, text: letter.into(), ..input() });
            idle(shell);
            shell.info.title.clone().unwrap_or_default()
        };
        let r = rect(&shell, "h");
        click(&mut shell, (r.x + 1.0, r.y + 5.0));
        // Ctrl+A selects the host's contents, not the document's.
        ctrl(&mut shell, Key::A, "a");
        assert_eq!(ctrl(&mut shell, Key::X, "x"), "[<br>]"); // E189-M2: its line stays
        assert_eq!(shell.clipboard.get(), "ab");
        ctrl(&mut shell, Key::V, "v");
        assert_eq!(ctrl(&mut shell, Key::V, "v"), "[abab]");
    }
}

/// E114-M4: the user's side of form controls.
mod e114_tests {
    use super::*;

    fn shift_tab(shell: &mut TestShell) {
        step(
            shell,
            Input {
                keys: vec![Key::Tab],
                shift: true,
                ..input()
            },
        );
    }

    #[cfg(feature = "js")]
    #[test]
    fn typing_then_leaving_fires_change_once() {
        let html = "<title>-</title><input id='i' value='a'><button id='b'>b</button><script>\
             var i = document.getElementById('i'), log = [];\
             var note = (s) => { log.push(s); document.title = log.join(' ') };\
             i.oninput = (e) => note('input:' + e.cancelable + ':' + e.inputType);\
             i.onchange = (e) => note('change:' + e.cancelable + ':' + e.composed);\
             i.onblur = () => note('blur');</script>";
        let (mut shell, _) = open(&[("a.html", html)], "a.html");
        let (i, b) = (center(&shell, "i"), center(&shell, "b"));
        click(&mut shell, i);
        type_text(&mut shell, "x");
        click(&mut shell, b);
        idle(&mut shell);
        let title = shell.info.title.clone().unwrap();
        assert_eq!(title, "input:false:insertText change:false:false blur");
        // Typed and deleted again: the value is the one at focus, no change.
        click(&mut shell, i);
        type_text(&mut shell, "y");
        key(&mut shell, Key::Backspace);
        click(&mut shell, b);
        idle(&mut shell);
        assert!(shell.info.title.clone().unwrap().ends_with(
            "change:false:false blur input:false:insertText input:false:deleteContentBackward blur"
        ));
    }

    #[cfg(feature = "js")]
    #[test]
    fn tab_enters_a_radio_group_once_and_arrows_move_and_check() {
        let html = format!(
            "<input id='t'><input type='radio' name='r' id='a'><input type='radio' name='r' id='b' checked>\
             <input type='radio' name='r' id='c' disabled><input type='radio' name='r' id='d'>\
             <button id='e'>e</button>{TALL}"
        );
        let (mut shell, _) = open(&[("a.html", &html)], "a.html");
        let id = |shell: &TestShell, s| Some(node(shell, s));
        key(&mut shell, Key::Tab);
        key(&mut shell, Key::Tab);
        assert_eq!(shell.focused(), id(&shell, "b"));
        key(&mut shell, Key::Tab);
        assert_eq!(shell.focused(), id(&shell, "e"));
        shift_tab(&mut shell);
        assert_eq!(shell.focused(), id(&shell, "b"));
        // Down skips the disabled radio, checks the one it reaches, keeps
        // the ring on it and does not scroll; it wraps around.
        key(&mut shell, Key::Down);
        let (b, d) = (node(&shell, "b"), node(&shell, "d"));
        assert_eq!(shell.focused(), Some(d));
        assert_eq!(shell.ring, Some(d));
        let doc = shell.doc.page.document();
        assert!(doc.checkedness(d) && !doc.checkedness(b));
        assert_eq!(shell.scroll, 0.0);
        key(&mut shell, Key::Right);
        assert_eq!(shell.focused(), id(&shell, "a"));
        key(&mut shell, Key::Up);
        assert_eq!(shell.focused(), Some(d));
        assert!(shell.doc.page.document().checkedness(d));
    }

    #[test]
    fn a_pressed_label_activates_its_checkbox_until_tab() {
        let html = "<label id='l'>label <input type='checkbox' id='c'></label><input id='t'>";
        let (mut shell, _) = open(&[("a.html", html)], "a.html");
        let r = rect(&shell, "l");
        let at = Some((r.x + 2.0, r.y + r.height / 2.0));
        let held = Input {
            mouse: at,
            mouse_clamped: at,
            left_down: true,
            ..input()
        };
        step(&mut shell, held.clone());
        assert_eq!(shell.state.active, Some(node(&shell, "c")));
        step(
            &mut shell,
            Input {
                keys: vec![Key::Tab],
                ..held.clone()
            },
        );
        assert_eq!(shell.state.active, None);
        step(&mut shell, held);
        assert_eq!(shell.state.active, None);
    }

    #[test]
    fn number_typing_rejects_a_second_sign() {
        let html = "<input type='number' maxlength='1' id='n'>";
        let (mut shell, _) = open(&[("a.html", html)], "a.html");
        let at = center(&shell, "n");
        click(&mut shell, at);
        for c in ["+", "1", "e", "+", "-", "2", "3"] {
            type_text(&mut shell, c);
        }
        let n = node(&shell, "n");
        assert_eq!(shell.doc.page.document().control_value(n), "1e+23");
    }
}

/// E143-M9: who asked for a navigation decides what it may do.
#[cfg(feature = "js")]
mod e143_m9_tests {
    use super::*;

    /// Says so in the window's title when it runs there or in a frame of it.
    const RUN: &str = "javascript:void(top.document.title='ran')";
    const EVIL: &str = "http://evil.test/x.html";
    const BOX: &str = "display:block;width:100px;height:30px;margin:0";

    /// The title and the URL of a window with a frame `src` (`<iframe {attrs}>`) of
    /// `html`, after a click into the frame.
    fn after(src: &str, attrs: &str, html: &str) -> (String, String) {
        let html = html.replace("RUN", RUN).replace("BOX", BOX);
        let top = format!(
            "<title>safe</title><body style='margin:0'><iframe {attrs} src='{src}' \
             style='display:block;border:0;width:200px;height:100px'></iframe>\
             <iframe name=safe src=safe.html></iframe><script>1</script>"
        );
        let body = format!("<body style='margin:0'>{html}");
        let mid = format!("<iframe style='display:block;border:0;margin:0' src='{EVIL}'></iframe>");
        let mid = format!("<body style='margin:0'>{mid}<script>1</script>");
        let pages = [
            ("top.html", &*top),
            (src, &body), // (`mid.html` below, if it is that)
            (EVIL, &body),
            ("mid.html", &mid),
            ("safe.html", "<p>safe"),
            ("two.html", "<title>two</title>"),
        ];
        let (mut shell, _) = open(&pages, "top.html");
        idle(&mut shell);
        click(&mut shell, (50.0, 15.0));
        idle(&mut shell);
        idle(&mut shell);
        let title = shell.info.title.clone().unwrap_or_default();
        (title, current(&shell).to_string())
    }

    /// Ways to have a `javascript:` URL run in the window: a click, a script.
    const WAYS: [&str; 6] = [
        "<a target=_top href=\"RUN\" style='BOX'>x</a>",
        "<form target=_top action=\"RUN\"><button style='BOX'>x</button></form>",
        "<form action=\"RUN\"><button formtarget=_top style='BOX'>x</button></form>",
        "<a id=a target=_top href=\"RUN\"></a><script>a.click()</script>",
        "<form id=f target=_top action=\"RUN\"></form><script>f.submit()</script>",
        "<script>top.location = \"RUN\"</script>",
    ];

    #[test]
    fn a_frame_runs_code_in_a_window_of_its_origin_only() {
        for html in WAYS {
            assert_eq!(after("own.html", "", html).0, "ran", "{html}");
            assert_eq!(after(EVIL, "", html).0, "safe", "{html}");
            // A frame of the page's own site, with an opaque origin.
            let sandbox = "sandbox='allow-scripts allow-forms allow-top-navigation'";
            assert_eq!(after("own.html", sandbox, html).0, "safe", "{html}");
        }
        // Through the frame between: `_parent` is `mid.html`.
        let html = "<a target=_parent href=\"RUN\" style='BOX'>x</a>";
        assert_eq!(after("mid.html", "", html).0, "safe");
    }

    /// Two origins without a name are not the same one, nor when the page has no
    /// script and its frame a context of its own.
    #[test]
    fn an_opaque_origin_is_only_its_own() {
        let sandbox = "sandbox allow-scripts allow-top-navigation";
        let csp = format!("<meta http-equiv=Content-Security-Policy content='{sandbox}'>");
        let link = WAYS[0].replace("RUN", RUN).replace("BOX", BOX);
        for script in ["", "<script>1</script>"] {
            let top = format!(
                "<head>{csp}<title>safe</title></head><body style='margin:0'>\
                 <iframe src={EVIL} {} style='display:block;border:0'></iframe>{link}{script}",
                sandbox.replacen(' ', "='", 1) + "'"
            );
            let frame = format!("<body style='margin:0'>{link}{script}");
            for (y, title) in [(15.0, "safe"), (165.0, "ran")] {
                let (mut shell, _) = open(&[("top.html", &top), (EVIL, &frame)], "top.html");
                click(&mut shell, (15.0, y));
                idle(&mut shell);
                assert_eq!(shell.info.title.as_deref(), Some(title), "{y} {script}");
            }
        }
    }

    /// The policy of the page with the link counts, not that of the window.
    #[test]
    fn the_policy_of_the_asking_page_counts() {
        let csp = "<meta http-equiv=Content-Security-Policy content=\"script-src 'none'\">";
        let html = format!("<head>{csp}</head>{}", WAYS[0]);
        let own = |html: &str| {
            let body = html.replace("RUN", RUN).replace("BOX", BOX);
            let top = "<title>safe</title><body style='margin:0'><iframe src=own.html \
                       style='display:block;border:0;width:200px;height:100px'></iframe>\
                       <script>1</script>";
            let (mut shell, _) = open(&[("top.html", top), ("own.html", &body)], "top.html");
            click(&mut shell, (15.0, 15.0));
            idle(&mut shell);
            shell.info.title.clone().unwrap_or_default()
        };
        assert_eq!(own(&html), "safe");
        assert_eq!(own(WAYS[0]), "ran");
    }

    /// A page that goes elsewhere on the way to the click does not make its old link
    /// the new page's.
    #[test]
    fn a_link_is_the_document_s_it_was_painted_for() {
        let html = "<a target=_top href=\"RUN\" style='BOX' \
                    onclick=\"location.href='http://site.test/own.html'\">x</a>";
        assert_eq!(after(EVIL, "", html).0, "safe");
    }

    #[test]
    fn a_sandboxed_frame_does_not_move_the_window() {
        let to = "http://site.test/two.html";
        for html in WAYS {
            let html = html.replace("RUN", to);
            let moved = |attrs| after(EVIL, attrs, &html).1.ends_with("two.html");
            assert!(!moved("sandbox='allow-scripts allow-forms'"), "{html}");
            assert!(moved("sandbox='allow-scripts allow-forms allow-top-navigation'"), "{html}");
            assert!(moved(""), "{html}");
        }
    }

    /// Nor does one of the window's own origin, whenever its script asks.
    #[test]
    fn a_sandboxed_frame_does_not_move_the_window_later() {
        const GO: &str = "top.location.href = 'http://site.test/two.html'";
        for way in [
            "GO",
            "setTimeout(() => { GO })",
            "setTimeout(\"GO\")",
            "requestAnimationFrame(() => { GO })",
            "setTimeout(() => Promise.resolve().then(() => { GO }))",
            "(async () => { await 0; GO })()",
            "fetch('two.html').finally(() => { GO })",
            "onmessage = () => { GO }; postMessage(1, '*')",
            "onmessage = async () => { await 0; GO }; postMessage(1, '*')",
            "onload = () => { GO }",
            "onclick = () => { GO }",
            "onclick = () => { queueMicrotask(() => { GO }) }",
            "onclick = async () => { await 0; GO }",
            "queueMicrotask(top.location.assign.bind(top.location, 'http://site.test/two.html'))",
            "new ResizeObserver(() => Promise.resolve().then(() => { GO })).observe(document.body)",
            "new IntersectionObserver(async () => { await 0; GO }).observe(document.body)",
            "onerror = () => { Promise.resolve().then(() => { GO }) }; \
             setTimeout(() => queueMicrotask(() => { throw 1 }))",
            "onunhandledrejection = async () => { await 0; GO }; Promise.reject(1)",
            "const c = new MessageChannel(); c.port1.onmessage = async () => { await 0; GO }; \
             c.port2.postMessage(1)",
            "document.fonts.ready.then(() => { GO })",
            "new MutationObserver(() => { GO }).observe(document.body, { attributes: true }); \
             document.body.title = 'x'",
            "import('./two.html').finally(() => { GO })",
            "top.setTimeout(() => { GO })",
            "top.queueMicrotask(() => { GO })",
            "top.Promise.resolve().then(async () => { await 0; GO })",
            "top.addEventListener('q', () => { GO }); top.dispatchEvent(new Event('q'))",
        ] {
            let html = format!("<p style='BOX'>x</p><script>{}</script>", way.replace("GO", GO));
            let moved = |more: &str| {
                let sandbox = format!("sandbox='allow-scripts allow-same-origin {more}'");
                after("own.html", &sandbox, &html).1.ends_with("two.html")
            };
            assert!(!moved(""), "{way}");
            assert!(moved("allow-top-navigation"), "{way}");
        }
    }

    /// A page goes to a file only if it is one; the user goes anywhere.
    #[test]
    fn a_page_does_not_move_the_window_to_a_file() {
        let file = "file:///d/two.html";
        for way in WAYS.into_iter().chain([
            "<a href=\"RUN\" style='BOX'>x</a>",
            "<a href=\"RUN\" target=_blank style='BOX'>x</a>",
            "<form method=post action=\"RUN\"><button style='BOX'>x</button></form>",
            "<script>location.replace(\"RUN\")</script>",
            "<script>window.open(\"RUN\", '_top')</script>",
        ]) {
            let html = way.replace("RUN", file).replace("BOX", BOX);
            let pages = [("http://site.test/top.html", false), ("file:///d/top.html", true)];
            for (page, may) in pages {
                let body = format!("<body style='margin:0'>{html}");
                let (mut shell, _) = open(&[(page, &body), (file, "<p>two")], page);
                idle(&mut shell);
                click(&mut shell, (50.0, 15.0));
                idle(&mut shell);
                assert_eq!(current(&shell) == file, may, "{page} {way}");
            }
        }
        let (mut shell, _) = open(&[("top.html", "<p>x"), (file, "<p>two")], "top.html");
        shell.navigate(Url::parse(file).unwrap(), None, (false, false), None, None, &mut false);
        assert_eq!(current(&shell), file);
    }

    /// Nor do the frames of another origin's page go where it says.
    #[test]
    fn a_frame_navigates_no_strangers() {
        let ways = [
            "<a target=safe href='http://site.test/two.html' style='BOX'>x</a><script>\
             document.querySelector('a').click()</script>",
            "<script>top.frames[1].location = 'http://site.test/two.html'</script>",
        ];
        for html in ways {
            for (src, goes) in [("own.html", true), (EVIL, false)] {
                let top = format!(
                    "<iframe src='{src}'></iframe><iframe name=safe src=safe.html></iframe>\
                     <script>1</script>"
                );
                let own = [("safe.html", "<p>safe"), ("two.html", "2")];
                let pages = [("top.html", &*top), (src, html), own[0], own[1]];
                let (mut shell, site) = open(&pages, "top.html");
                idle(&mut shell);
                let two = site.fetched.borrow().iter().any(|u| u.ends_with("two.html"));
                assert_eq!(two, goes, "{src} {html}");
            }
        }
    }

    /// What the user types is nobody's request.
    #[test]
    fn a_typed_javascript_url_does_not_run() {
        let top = "<title>safe</title><script>1</script>";
        let (mut shell, _) = open(&[("top.html", top)], "top.html");
        assert!(!shell.go(Url::parse(RUN).unwrap()));
        idle(&mut shell);
        assert_eq!(shell.info.title.as_deref(), Some("safe"));
    }
}

// --- E153: what pages of frameworks count on ---

/// Opens a page with the script `const log = …` whose title is what was logged.
#[cfg(feature = "js")]
fn logging(body: &str) -> TestShell {
    let html = format!(
        "<title>-</title><script>const log = (...a) => {{ document.title += ' ' + a.join(':'); }},
           $ = (i) => document.getElementById(i);
         const on = (types) => {{ for (const t of types.split(' ')) addEventListener(t, (e) =>
           log(t, e.target.id || 'body'), true); }};</script>{body}"
    );
    let sent = ("a.html?i=xx%21%21", "sent"); // for `forms_are_submitted_as_in_browsers`
    open(&[("a.html", &html), sent], "a.html").0
}

#[cfg(feature = "js")]
fn logged(shell: &mut TestShell) -> String {
    idle(shell);
    idle(shell);
    shell.info.title.clone().unwrap_or_default()
}

/// E153-M3: a click on a label is a click on its control too, which takes the focus if it
/// is shown (the box of many a switch is not).
#[cfg(feature = "js")]
#[test]
fn a_label_click_clicks_and_focuses_its_control() {
    let mut shell = logging(
        "<label id=l for=a>one</label><input id=a type=checkbox>
         <label id=m>two<input id=b type=checkbox style='display:none'></label>
         <script>on('click change focus')</script>",
    );
    for id in ["l", "m"] {
        let at = center(&shell, id);
        click(&mut shell, (at.0 - if id == "m" { 5.0 } else { 0.0 }, at.1));
    }
    let got = logged(&mut shell);
    for want in ["click:l click:a change:a", "focus:a", "click:m click:b change:b"] {
        assert!(got.contains(want), "{want} in {got}");
    }
    assert!(!got.contains("focus:b"), "{got}");
}

/// E153-M8: a label finds its control in the tree it is in.
#[cfg(feature = "js")]
#[test]
fn a_label_in_a_shadow_tree_has_its_control_there() {
    let mut shell = logging(
        "<input id=a type=checkbox><div id=h></div><script>
           const r = $('h').attachShadow({ mode: 'open' });
           r.innerHTML = '<label for=a>label</label><input id=a type=checkbox>';
           r.lastChild.onchange = () => log('changed', $('a').checked);</script>",
    );
    let at = center(&shell, "h");
    let left = rect(&shell, "h").x + 5.0;
    click(&mut shell, (left, at.1));
    assert_eq!(logged(&mut shell), "- changed:false");
}

/// E153-M3: what is no longer shown loses the focus; a listener of `blur` that moves the
/// focus has the last word.
#[cfg(feature = "js")]
#[test]
fn hidden_elements_lose_the_focus() {
    let mut shell = logging(
        "<input id=a><input id=b><input id=c><script>on('blur');
           $('a').oninput = () => { $('a').style.display = 'none'; };
           $('b').onblur = () => $('c').focus(); $('b').oninput = () => $('b').blur();</script>",
    );
    let at = center(&shell, "a");
    click(&mut shell, at);
    type_text(&mut shell, "x");
    assert_eq!(logged(&mut shell), "- blur:a");
    assert_eq!(shell.state.focus, None);
    let at = center(&shell, "b");
    click(&mut shell, at);
    type_text(&mut shell, "x");
    assert_eq!(logged(&mut shell), "- blur:a blur:b");
    assert_eq!(shell.state.focus, Some(node(&shell, "c")));
}

/// E153-M3: `keypress` for what types; `change` comes before the `submit` of Enter; Space
/// clicks a button; a key a page takes for itself scrolls nothing.
#[cfg(feature = "js")]
#[test]
fn keys_reach_the_page() {
    let mut shell = logging(
        "<form id=f onsubmit='return false'><input id=i></form><button id=b>b</button>
         <p style='height:9000px'><script>on('keypress change submit click');
           addEventListener('keydown', (e) => { if (e.key === 'ArrowDown') e.preventDefault(); });
         </script>",
    );
    let at = center(&shell, "i");
    click(&mut shell, at);
    type_text(&mut shell, "x");
    key(&mut shell, Key::Enter);
    let got = logged(&mut shell);
    assert!(got.contains("keypress:i keypress:i change:i submit:"), "{got}");
    key(&mut shell, Key::Tab);
    type_text(&mut shell, " ");
    assert!(logged(&mut shell).ends_with("keypress:b click:b"));
    key(&mut shell, Key::Down);
    assert_eq!(shell.scroll, 0.0);
}

/// E153-M3: a key held with Ctrl is told once, also when the platform gives its letter as text.
#[cfg(feature = "js")]
#[test]
fn a_ctrl_key_is_told_once() {
    let mut shell = logging("<script>addEventListener('keydown', (e) => log(e.key))</script>");
    for text in ["", "a"] {
        step(&mut shell, Input { keys: vec![Key::A], ctrl: true, text: text.into(), ..input() });
    }
    assert_eq!(logged(&mut shell), "- a a");
}

/// E153-M9: a form is submitted by its button and by Enter, at the form, when it is valid and
/// with what the page's listener made of it; not by a click on a text field.
#[cfg(feature = "js")]
#[test]
fn forms_are_submitted_as_in_browsers() {
    let mut shell = logging(
        "<form id=f action=a.html><input id=i name=i required><input id=n type=number value=1 step=2>
           <button id=b>b</button><button id=r type=reset>r</button></form>
         <dialog id=d open><form method=dialog><button id=c value=v>c</button></form></dialog>
         <script>on('invalid reset');
           f.onsubmit = (e) => { log('submit', e.target.id, e.submitter && e.submitter.id, i.value);
             i.value += '!'; if (i.value !== 'xx!!') e.preventDefault(); };
           n.onchange = () => log('n', n.value); d.onclose = () => log('close', d.returnValue);</script>",
    );
    let press = |shell: &mut TestShell, id: &str| {
        let at = center(shell, id);
        click(shell, at);
    };
    press(&mut shell, "b");
    press(&mut shell, "i");
    assert_eq!(logged(&mut shell), "- invalid:i");
    type_text(&mut shell, "x");
    key(&mut shell, Key::Enter);
    press(&mut shell, "n");
    key(&mut shell, Key::Up);
    press(&mut shell, "r");
    press(&mut shell, "c");
    let want = "- invalid:i submit:f:b:x n:3 reset:f close:v";
    assert_eq!(logged(&mut shell), want);
    press(&mut shell, "i");
    type_text(&mut shell, "xx!");
    press(&mut shell, "b");
    assert!(shell.history[shell.cur].url.as_str().ends_with("a.html?i=xx%21%21"), "{}", shell.history[shell.cur].url);
}

/// E153-M9: an editor hears of what is typed in it, and of the caret; the caret has a place in
/// an empty line, and Home, End and the arrows move it by lines.
#[cfg(feature = "js")]
#[test]
fn editors_hear_of_edits() {
    let mut shell = logging(
        "<div id=h contenteditable><p id=p>one<p id=q><br></div><script>
           new MutationObserver((r) => log(...r.map((x) => x.type + (x.oldValue || '')))).observe(h,
             { subtree: true, childList: true, characterData: true, characterDataOldValue: true });
           const s = getSelection(), at = () => log((s.focusNode.data || s.focusNode.id) + '@' + s.focusOffset);
           document.addEventListener('selectionchange', at);
           addEventListener('keypress', (e) => log(e.charCode));</script>",
    );
    let at = center(&shell, "q");
    click(&mut shell, at);
    assert!(logged(&mut shell).ends_with("q@0"), "{:?}", shell.info.title);
    key(&mut shell, Key::Up);
    key(&mut shell, Key::End);
    type_text(&mut shell, "a");
    let got = logged(&mut shell);
    assert!(got.ends_with("one@3 97 characterDataone onea@4"), "{got}");
    key(&mut shell, Key::Home);
    assert!(logged(&mut shell).ends_with("onea@0"));
}

/// E153-M4: a link to a fragment and `location.hash` make an entry and tell the page.
#[cfg(feature = "js")]
#[test]
fn fragments_tell_the_page() {
    let mut shell = logging(
        "<a id=x href='#/x'>x</a><button id=b>b</button><script>
           for (const t of ['popstate', 'hashchange']) addEventListener(t, () => log(t, location.hash));
           $('b').onclick = () => { location.hash = '/y'; log('now', location.hash); };</script>",
    );
    for id in ["x", "b"] {
        let at = center(&shell, id);
        click(&mut shell, at);
        idle(&mut shell);
    }
    let want = "- popstate:#/x hashchange:#/x now:#/y popstate:#/y hashchange:#/y";
    let got = logged(&mut shell);
    // (`popstate` may come before the script goes on, as in browsers.)
    let sorted = |s: &str| {
        let mut all: Vec<_> = s.split(' ').map(String::from).collect();
        all.sort();
        all
    };
    assert_eq!(sorted(&got), sorted(want), "{got}");
    assert_eq!(shell.history.len(), 3);
}

/// E156: where the pointer is, and what is there.
#[cfg(all(test, feature = "js"))]
mod e156_tests {
    use super::*;

    const STYLE: &str = "<style>body { margin: 0; font: 16px/20px sans-serif } p, div { margin: 0 }</style>";

    fn page(body: &str) -> TestShell {
        logging(&format!("{STYLE}{body}"))
    }

    /// What a page logs of `script`.
    fn says(body: &str, script: &str) -> String {
        let mut shell = page(&format!(
            "{body}<script>const at = (x, y) => document.elementsFromPoint(x, y).map((e) => e.id).filter(Boolean).join();
             requestAnimationFrame(() => log({script}))</script>"
        ));
        logged(&mut shell).trim_start_matches("- ").to_string()
    }

    #[test]
    fn an_offset_is_from_the_padding_edge_of_the_target() {
        let body = "<div id=a style='margin: 10px; border: 5px solid; width: 100px; height: 50px'><p id=b>x</p></div>\
            <svg id=s style='position: absolute; left: 200px; top: 20px' width=100 height=100>\
            <g transform='translate(10 10)'><rect id=r width=50 height=50 /></g></svg>";
        let script = "((o) => { onmousemove = (e) => o.push(e.offsetX, e.offsetY);\
            for (const id of ['a', 'b', 'r']) $(id).dispatchEvent(new MouseEvent('mousemove',\
            { clientX: 220, clientY: 40, bubbles: true })); return o.join() })([])";
        assert_eq!(says(body, script), "205,25,205,25,20,20");
    }

    #[test]
    fn a_point_is_in_what_is_painted_last_there() {
        let body = "<div id=top style='position: absolute; z-index: 2; width: 50px; height: 50px'></div>\
            <div id=ghost style='position: absolute; z-index: 3; width: 50px; height: 50px; pointer-events: none'></div>\
            <div id=low style='position: absolute; z-index: 1; width: 50px; height: 50px'></div>\
            <div id=inert inert style='position: absolute; z-index: 4; width: 50px; height: 50px'></div>";
        assert_eq!(says(body, "at(10, 10)"), "top,low");
    }

    #[test]
    fn the_gap_in_a_label_is_the_label() {
        let body = "<label id=l><input id=c type=checkbox style='margin: 0 20px 0 0'>text</label>";
        let script = "(() => { const c = $('c').getBoundingClientRect(); return at(c.right + 10, c.top + c.height / 2) })()";
        assert_eq!(says(body, script), "l");
    }

    #[test]
    fn a_shape_is_where_it_is_painted() {
        let body = "<svg id=s width=200 height=100 viewBox='0 0 100 50' style='position: absolute; left: 10px; top: 10px'>\
            <circle id=c cx=25 cy=25 r=20 /><path id=p d='M60 5h30v30' fill=none stroke=red stroke-width=4 />\
            <rect id=n x=60 y=20 width=10 height=10 pointer-events=none /></svg>";
        let script = "[at(60, 60), at(22, 22), at(150, 20), at(150, 40), at(140, 60),\
            (({ x, y, width, height }) => [x, y, width, height])($('c').getBoundingClientRect())].join('|')";
        assert_eq!(says(body, script), "c,s|s|p,s|s|s|20,20,80,80");
    }

    #[test]
    fn text_in_an_svg_has_a_length() {
        let body = "<svg id=s width=200 height=100><text id=t x=10 y=40>text</text></svg>";
        let script = "((n, b) => [n > 5, n === b.width, b.x, $('t').getNumberOfChars(), at(12, 38)])\
            ($('t').getComputedTextLength(), $('t').getBBox()).join()";
        assert_eq!(says(body, script), "true,true,10,4,t,s");
    }

    #[test]
    fn preserved_spaces_have_rectangles() {
        let body = "<p id=p style='white-space: pre; tab-size: 4'>ab  \n   \n\tc</p>";
        let script = "((r, t) => [[2, 4], [5, 8], [9, 10], [6, 6]].map(([a, b]) => { r.setStart(t, a); r.setEnd(t, b);\
            const q = [...r.getClientRects()]; return q.length + ':' + (q[0].width > 0) + ':' + Math.floor(q[0].top / 20) }))\
            (document.createRange(), $('p').firstChild).join()";
        assert_eq!(says(body, script), "1:true:0,1:true:1,1:true:2,1:false:1");
    }

    #[test]
    fn a_press_on_a_control_keeps_the_selection() {
        let mut shell = page(
            "<p id=h>hello</p><style>.k { position: absolute; left: 0; width: 50px; height: 20px; margin: 0 }</style>\
             <button class=k style='top: 40px'>b</button><img class=k style='top: 60px'>\
             <input type=range class=k style='top: 80px'><div class=k style='top: 100px; user-select: none'>n</div>\
             <div class=k style='top: 120px'>text</div>",
        );
        let hello = shell.doc.page.fragment_target("h").and_then(|p| shell.doc.page.document().first_child(p)).unwrap();
        for y in [50.0, 70.0, 90.0, 110.0, 130.0] {
            let [anchor, focus] = [0, 5].map(|offset| starfish_paint::Position { node: hello, offset });
            shell.doc.page.select(Some(starfish_paint::DocSelection { anchor, focus }));
            click(&mut shell, (10.0, y));
            let kept = shell.doc.page.selected_text();
            assert_eq!(kept, if y < 120.0 { "hello" } else { "" }, "{y}");
        }
    }

    #[test]
    fn a_click_is_on_what_the_press_and_the_release_are_in() {
        let mut shell = page(
            "<button id=b style='position: absolute; left: 0; top: 0; width: 100px; height: 50px; padding: 0; border: 0'>\
             <svg id=s width=100 height=50><rect id=r width=50 height=50 /><rect id=q x=50 width=50 height=50 /></svg></button>\
             <p id=p style='margin-top: 60px'>text</p><p><a id=a href='#x'>link</a></p>\
             <script>on('click')</script>",
        );
        let drag = |shell: &mut TestShell, from: (f32, f32), to: (f32, f32)| {
            mouse(shell, from.0, from.1, true);
            mouse(shell, to.0, to.1, true);
            mouse(shell, to.0, to.1, false);
        };
        drag(&mut shell, (40.0, 20.0), (60.0, 20.0));
        assert_eq!(logged(&mut shell), "- click:s");
        // A link that only the release is on is not followed.
        let [p, a] = ["p", "a"].map(|id| center(&shell, id));
        drag(&mut shell, (a.0, p.1), a);
        assert_eq!(logged(&mut shell), "- click:s click:body");
        assert_eq!(shell.history.len(), 1);
        click(&mut shell, a);
        assert_eq!(shell.history.len(), 2);
        // With all inert it is on the document.
        let mut shell = page(
            "<p>text</p><dialog id=d></dialog><style>::backdrop { display: none }</style>\
             <script>d.showModal(); document.onclick = (e) => log(e.target.nodeType)</script>",
        );
        click(&mut shell, (5.0, 5.0));
        assert_eq!(logged(&mut shell), "- 9");
    }

    #[test]
    fn a_pressed_summary_has_the_focus() {
        let mut shell = page("<details><summary id=s>s</summary><p>t</p></details>");
        let at = center(&shell, "s");
        click(&mut shell, at);
        assert_eq!(shell.state.focus, shell.doc.page.fragment_target("s"));
    }
}

/// E157-M6, E157-M7: who gets and loses the focus, and what the events of it and of the
/// pointer tell.
#[cfg(feature = "js")]
#[test]
fn moves_of_the_focus_and_the_pointer() {
    let page = "<style>div { transition: opacity 1s } div:focus-within { opacity: .5 }</style><div id=o><p id=p><input id=a></p><p id=q><button id=b>b</button></p></div><script>\
        const log = [], n = (x) => x ? x.id || x.nodeName : '-';\
        for (const t of ['blur', 'focus']) addEventListener(t, (e) => log.push([t, n(e.target), n(e.relatedTarget), n(document.activeElement), e.bubbles, e.cancelable].join(' ')), true);\
        for (const x of [o, p, q, a, b]) for (const t of ['mouseenter', 'mouseleave']) x.addEventListener(t, (e) => log.push([t, n(x), n(e.relatedTarget)].join(' ')));\
        addEventListener('transitionrun', (e) => log.push(e.type));\
        addEventListener('mousedown', (e) => log.push([e.which, e.view === window, e.clientX % 1].join(' ')));\
        addEventListener('keydown', (e) => { if (e.key === 'Escape') document.title = log.splice(0).join(); else b.disabled = true });\
        </script>";
    let (mut shell, _) = open(&[("a", page)], "a");
    let press = |shell: &mut TestShell, key, at| {
        step(shell, Input { mouse: Some(at), mouse_clamped: Some(at), keys: vec![key], ..input() });
        step(shell, Input { mouse: Some(at), mouse_clamped: Some(at), ..input() });
    };
    let said = |shell: &mut TestShell, at| {
        press(shell, Key::Escape, at);
        shell.info.title.clone().unwrap_or_default()
    };
    let (a, b) = (center(&shell, "a"), center(&shell, "b"));
    click(&mut shell, a);
    assert_eq!(said(&mut shell, a), "mouseenter o -,mouseenter p -,mouseenter a -,1 true 0,focus a - a false false,transitionrun");
    click(&mut shell, b);
    assert_eq!(
        said(&mut shell, b),
        "mouseleave a b,mouseleave p b,mouseenter q a,mouseenter b a,1 true 0,\
         blur a b BODY false false,focus b a b false false"
    );
    press(&mut shell, Key::End, b);
    assert_eq!((said(&mut shell, b).as_str(), shell.state.focus), ("blur b - BODY false false", None));
}
