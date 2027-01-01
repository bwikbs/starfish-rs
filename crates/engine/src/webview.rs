//! E105-M1: one browser tab without a window.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use starfish_net::{base_url_from_input, LoadError, RouterLoader};
use starfish_paint::{
    capture_console, ConsoleLevel, MediaPrefs, NodeId, Page, PageInfo, PageMessage, Pixmap, Rect,
    Url,
};
#[cfg(feature = "js")]
use starfish_paint::{with_setup, EvalOptions, Evaluated, Json, Setup};

use starfish_paint::PointerKind;

use crate::a11y::Accessibility;
use crate::clipboard::{Clipboard, MemoryClipboard};
use crate::doc::{self, PageDoc};
use crate::shell::{Input, Key, Output, Post, Shell, Touch, TouchPhase, Zoom};

/// How a [`WebView`] is made.
#[derive(Clone)]
pub struct Settings {
    /// The size of the view in pixels; a zero counts as 1.
    pub width: u32,
    pub height: u32,
    /// What `@media` is told about the user and the device.
    pub prefs: MediaPrefs,
    /// What fetches. Clones share their cookies and connections, so give the
    /// views of one user the same one. `RouterLoader::with_timeout` limits how
    /// long one request may take.
    pub loader: RouterLoader,
    /// What Ctrl+C / X / V and `navigator.clipboard` use. The default is in
    /// memory and the view's own; [`crate::clipboard::system`] is the desktop's.
    pub clipboard: Rc<dyn Clipboard>,
}

impl Default for Settings {
    fn default() -> Settings {
        Settings {
            width: 800,
            height: 600,
            prefs: MediaPrefs::default(),
            loader: RouterLoader::new(),
            clipboard: Rc::new(MemoryClipboard::default()),
        }
    }
}

/// Something that happened in a view, in order; see [`WebView::take_events`].
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum Event {
    /// A document was loaded (its scripts ran and `load` fired), whoever
    /// asked for it: the embedder, a link, a script.
    Loaded(Url),
    /// Scripts wrote a new document in place of the one shown
    /// (`document.open()` … `close()`) and its `load` fired.
    Written,
    /// The URL changed inside the document: a fragment, `history.pushState`.
    UrlChanged(Url),
    /// The window title changed.
    Title(String),
    /// A link, form or script asked for a document that could not be loaded:
    /// its URL and why. The page shown stays.
    LoadFailed(Url, String),
    /// A script called `console.log` or a friend of it.
    Console(ConsoleLevel, String),
    /// A script threw this and nothing caught it.
    ScriptError(String),
    /// A script called the binding of this name (`Setup::bindings`) with
    /// this text.
    Message(String, String),
}

/// What the load function of the view's shell needs, shared with the view.
struct Loading {
    router: RouterLoader,
    width: Cell<f32>,
    prefs: Cell<MediaPrefs>,
    clipboard: Rc<dyn Clipboard>,
    /// `load_html`: the document to take instead of fetching the next URL.
    html: RefCell<Option<String>>,
    /// What a document's scripts find in place.
    #[cfg(feature = "js")]
    setup: RefCell<Setup>,
    /// Why the last load failed.
    failed: RefCell<Option<(Url, LoadError)>>,
    /// What the scripts of the last document said while it loaded.
    said: RefCell<Vec<PageMessage>>,
    /// `WebView::headers`.
    headers: RefCell<Vec<(String, String)>>,
}

impl Loading {
    fn load(&self, url: &Url, post: Option<&Post>) -> Result<PageDoc, String> {
        #[cfg(feature = "js")]
        let load = || with_setup(&self.setup.borrow(), || self.load_page(url, post));
        #[cfg(not(feature = "js"))]
        let load = || self.load_page(url, post);
        let (page, said) = capture_console(load);
        if page.is_ok() {
            *self.said.borrow_mut() = said;
        }
        page
    }

    fn load_page(&self, url: &Url, post: Option<&Post>) -> Result<PageDoc, String> {
        let (width, prefs) = (self.width.get(), self.prefs.get());
        let live = |html: &str| {
            self.headers.take();
            Page::load_live(html, url, width, Rc::new(self.router.clone()), prefs)
        };
        let mut page = match self.html.take() {
            Some(html) => live(&html),
            None if url.as_str() == "about:blank" => live(""),
            None => match doc::fetch(&self.router, url, post) {
                Ok(fetched) => {
                    *self.headers.borrow_mut() = fetched.headers().to_vec();
                    fetched.into_page(true, width, prefs)
                }
                Err(e) => {
                    let text = e.to_string();
                    *self.failed.borrow_mut() = Some((url.clone(), e));
                    return Err(text);
                }
            },
        };
        page.set_clipboard(self.clipboard.clone());
        Ok(PageDoc { page, at_seconds: 0.0 })
    }
}

type Load = Box<dyn FnMut(&Url, Option<&Post>) -> Result<PageDoc, String>>;

/// One browser tab without a window.
///
/// Every method that gives the page input or time runs one or more *frames*:
/// the input is handled as in a window, the page's scripts run, and the page is
/// laid out and painted again if it changed.
pub struct WebView {
    shell: Shell<PageDoc, Load>,
    loading: Rc<Loading>,
    /// The size, the pointer and the buttons and modifiers held.
    input: Input,
    events: Vec<Event>,
    /// `Shell::loads`, the URL and `Shell::written` `events` has told about.
    told: (u32, Url, u32),
}

impl WebView {
    /// A view showing an empty page.
    pub fn new(settings: Settings) -> WebView {
        let Settings { width, height, prefs, loader: router, clipboard } = settings;
        let loading = Rc::new(Loading {
            router,
            width: Cell::new(width.max(1) as f32),
            prefs: Cell::new(MediaPrefs { height: Some(height.max(1) as f32), ..prefs }),
            clipboard: clipboard.clone(),
            html: RefCell::default(),
            #[cfg(feature = "js")]
            setup: RefCell::default(),
            failed: RefCell::default(),
            said: RefCell::default(),
            headers: RefCell::default(),
        });
        let shared = loading.clone();
        let load: Load = Box::new(move |url, post| shared.load(url, post));
        let blank = Url::parse("about:blank").expect("a valid URL");
        let mut shell = Shell::new(blank.clone(), load).expect("the empty page loads");
        shell.clipboard = clipboard;
        let size = (width.max(1) as usize, height.max(1) as usize);
        let input = Input { size, ..Input::default() };
        let mut view = WebView { shell, loading, input, events: Vec::new(), told: (0, blank, 0) };
        view.step(0.0);
        view.events.clear();
        view
    }

    // --- Navigation ---

    /// Load a URL or the path of a file. When that fails the page shown stays.
    pub fn load_url(&mut self, url: &str) -> Result<(), LoadError> {
        let url = match Url::parse(url) {
            Ok(url) if !url.cannot_be_a_base() || matches!(url.scheme(), "data" | "about") => url,
            _ => base_url_from_input(url)?,
        };
        self.go(url)
    }

    /// Show `html` as the document of `base` (`None`: `about:blank`), which
    /// relative URLs in it resolve against.
    pub fn load_html(&mut self, html: &str, base: Option<&Url>) {
        let url = base.unwrap_or(&Url::parse("about:blank").expect("a valid URL")).clone();
        *self.loading.html.borrow_mut() = Some(html.to_string());
        // The same URL again is a new document all the same.
        if *self.shell.url() == url {
            self.told(|shell| shell.reload());
        } else {
            let mut plain = url.clone();
            plain.set_fragment(None);
            self.told(|shell| shell.go(plain));
        }
        self.loading.html.take();
        self.step(0.0);
    }

    fn go(&mut self, url: Url) -> Result<(), LoadError> {
        self.loading.failed.take();
        self.told(|shell| shell.go(url));
        self.loaded()
    }

    /// After a navigation: the error, or the first frame of the document.
    fn loaded(&mut self) -> Result<(), LoadError> {
        if let Some((_, e)) = self.loading.failed.take() {
            return Err(e);
        }
        self.step(0.0);
        Ok(())
    }

    /// Fetch the current document again.
    pub fn reload(&mut self) -> Result<(), LoadError> {
        self.loading.failed.take();
        self.told(|shell| shell.reload());
        self.loaded()
    }

    /// Go `delta` entries through the session history (-1: back). `Ok(false)`
    /// when there is no such entry.
    pub fn go_by(&mut self, delta: isize) -> Result<bool, LoadError> {
        self.loading.failed.take();
        let moved = self.told(|shell| shell.go_by(delta));
        self.loaded().map(|()| moved)
    }

    pub fn url(&self) -> &Url {
        self.shell.url()
    }

    /// The headers the document came with, names in lower case; none for a
    /// file or HTML of the embedder's.
    pub fn headers(&self) -> Vec<(String, String)> {
        self.loading.headers.borrow().clone()
    }

    /// The URLs of the session history and the index of the current one.
    pub fn history(&self) -> (Vec<&Url>, usize) {
        self.shell.history()
    }

    /// The document's `<title>`.
    pub fn title(&self) -> Option<&str> {
        self.info().title.as_deref()
    }

    // --- Time and events ---

    /// Let `time` pass for the page in frames of at most 1/60 s: timers,
    /// animation frames and animations run. Nothing waits: an embedder that
    /// follows the clock passes the time since its last call.
    pub fn advance(&mut self, time: Duration) {
        let mut left = time.as_secs_f32();
        loop {
            let dt = left.min(1.0 / 60.0);
            self.step(dt);
            left -= dt;
            if left <= 0.0 {
                return;
            }
        }
    }

    /// What happened since the last call.
    pub fn take_events(&mut self) -> Vec<Event> {
        std::mem::take(&mut self.events)
    }

    /// Run one frame with this input, as a window does; its `size` becomes the
    /// view's. The other input methods are short for this one.
    pub fn frame(&mut self, input: &Input) -> Output<'_> {
        self.loading.width.set(input.size.0 as f32);
        let height = Some(input.size.1 as f32);
        self.loading.prefs.set(MediaPrefs { height, ..self.loading.prefs.get() });
        self.input.size = input.size;
        let (title, hand_cursor) = self.told(|shell| {
            let out = shell.frame(input);
            (out.title, out.hand_cursor)
        });
        if let Some(title) = &title {
            let title = title.strip_suffix(" — starfish").unwrap_or(title);
            self.events.push(Event::Title(title.to_string()));
        }
        if let Some((url, e)) = self.loading.failed.take() {
            self.events.push(Event::LoadFailed(url, e.to_string()));
        }
        Output { frame: self.shell.pixels(), title, hand_cursor }
    }

    /// Do something with the shell and note what that did: what the page's
    /// scripts said, then a navigation, then what the new document said.
    fn told<R>(&mut self, f: impl FnOnce(&mut Shell<PageDoc, Load>) -> R) -> R {
        let (out, said) = capture_console(|| f(&mut self.shell));
        let event = |m| match m {
            PageMessage::Console(level, text) => Event::Console(level, text),
            PageMessage::Error(text) => Event::ScriptError(text),
        };
        self.events.extend(said.into_iter().map(event));
        let (loads, url) = (self.shell.loads(), self.shell.url());
        if loads != self.told.0 {
            self.events.push(Event::Loaded(url.clone()));
            self.events.extend(self.loading.said.take().into_iter().map(event));
        } else if *url != self.told.1 {
            self.events.push(Event::UrlChanged(url.clone()));
        }
        if self.shell.written() != self.told.2 {
            self.events.push(Event::Written);
        }
        self.told = (loads, url.clone(), self.shell.written());
        #[cfg(feature = "js")]
        if let Some(session) = self.shell.doc_unchanged().page.script_session() {
            let sent = session.take_messages();
            self.events.extend(sent.into_iter().map(|(name, text)| Event::Message(name, text)));
        }
        out
    }

    /// One frame with the buttons and modifiers as they are.
    fn step(&mut self, dt: f32) {
        let input = Input { dt, ..self.input.clone() };
        self.frame(&input);
    }

    // --- Scripts ---

    /// What the scripts of the documents loaded from now on find in place.
    #[cfg(feature = "js")]
    pub fn set_setup(&mut self, setup: Setup) {
        *self.loading.setup.borrow_mut() = setup;
    }

    /// Evaluate `code` in the page as a script of its own. The value comes as
    /// JSON (`None`: `undefined`, a function, …); `Err` says what it threw. The
    /// next frame shows what it changed.
    #[cfg(feature = "js")]
    pub fn evaluate(&mut self, code: &str) -> Result<Option<Json>, String> {
        let how = EvalOptions { by_value: true, await_promise: false };
        match self.with_script(|s| s.evaluate(code, how)) {
            Evaluated::Value(v) => Ok(v.value),
            Evaluated::Thrown(v) => {
                Err(v.description.or(v.value.map(|v| v.to_string())).unwrap_or(v.kind))
            }
            Evaluated::Pending(_) => unreachable!("not asked to wait"),
        }
    }

    /// Use the page's script context (`ScriptSession::evaluate`,
    /// `call_function`…).
    #[cfg(feature = "js")]
    pub fn with_script<R>(
        &mut self,
        f: impl FnOnce(&mut starfish_paint::ScriptSession) -> (R, starfish_paint::EventOutcome),
    ) -> R {
        self.told(|shell| shell.doc_mut().page.with_script(f))
            .expect("a view's pages are live")
    }

    /// The page's script context, for what changes nothing in the page:
    /// releasing handles, asking for settled promises.
    #[cfg(feature = "js")]
    pub fn script_session(&mut self) -> &mut starfish_paint::ScriptSession {
        self.shell.doc_unchanged().page.script_session().expect("a view's pages are live")
    }

    // --- Input ---

    /// Change the size of the view.
    pub fn resize(&mut self, width: u32, height: u32) {
        self.input.size = (width.max(1) as usize, height.max(1) as usize);
        self.step(0.0);
    }

    /// Change what `@media` is told, for this document and the next ones.
    pub fn set_prefs(&mut self, prefs: MediaPrefs) {
        let prefs = MediaPrefs { height: self.prefs().height, ..prefs };
        self.loading.prefs.set(prefs);
        self.page_mut().set_prefs(prefs);
        self.step(0.0);
    }

    pub fn prefs(&self) -> MediaPrefs {
        self.loading.prefs.get()
    }

    pub fn size(&self) -> (u32, u32) {
        (self.input.size.0 as u32, self.input.size.1 as u32)
    }

    /// Move the pointer to a point of the view; `None`: out of it.
    pub fn mouse_move(&mut self, to: Option<(f32, f32)>) {
        self.input.mouse = to;
        self.input.mouse_clamped = to.or(self.input.mouse_clamped);
        self.step(0.0);
    }

    /// Press (`true`) or release the main button where the pointer is.
    pub fn mouse_button(&mut self, down: bool) {
        self.input.left_down = down;
        self.step(0.0);
    }

    /// E177-M4: press or release another button: 2 is the right one, 1 the middle one
    /// (`MouseEvent.button`).
    pub fn other_button(&mut self, button: u8, down: bool) {
        let bit = match button {
            1 => 4,
            2 => 2,
            _ => return,
        };
        self.input.other_buttons = self.input.other_buttons & !bit | if down { bit } else { 0 };
        self.step(0.0);
    }

    /// E177-M4: whether `mouse_move` and `mouse_button` are those of a pen from now on.
    pub fn pen(&mut self, pen: bool) {
        self.input.pen = pen;
    }

    /// E177-M3: tell the pages that the user points with fingers: `@media (pointer: coarse)`,
    /// `(hover: none)`, and in the documents loaded from now on `ontouchstart` and
    /// `maxTouchPoints`. `touch` works without it.
    pub fn set_touch_screen(&mut self, on: bool) {
        let pointer = if on { PointerKind::Coarse } else { PointerKind::Fine };
        self.set_prefs(MediaPrefs { pointer, hover: !on, ..self.prefs() });
    }

    /// E177-M2: a finger went down at a point of the view, moved there or left it.
    /// `id` tells the fingers apart until they are up. See `set_touch_screen`.
    pub fn touch(&mut self, id: u32, phase: TouchPhase, x: f32, y: f32) {
        let touches = vec![Touch { id, phase, at: (x, y) }];
        let input = Input { touches, ..self.input.clone() };
        self.frame(&input);
    }

    /// Move the pointer to `(x, y)`, press and release the main button.
    pub fn click(&mut self, x: f32, y: f32) {
        self.mouse_move(Some((x, y)));
        self.mouse_button(true);
        self.mouse_button(false);
    }

    /// Turn the wheel by `dx` and `dy` pixels (positive: towards the page's right and
    /// end) at the pointer.
    pub fn wheel(&mut self, dx: f32, dy: f32) {
        // The shell scrolls 40 px per notch of 10.
        let input = Input { wheel_x: -dx / 4.0, wheel_y: -dy / 4.0, ..self.input.clone() };
        self.frame(&input);
    }

    /// Hold (or let go of) Alt, Ctrl and Shift for the input that follows.
    pub fn modifiers(&mut self, alt: bool, ctrl: bool, shift: bool) {
        (self.input.alt, self.input.ctrl, self.input.shift) = (alt, ctrl, shift);
    }

    /// Press and release a key that types nothing.
    pub fn key(&mut self, key: Key) {
        let input = Input { keys: vec![key], ..self.input.clone() };
        self.frame(&input);
    }

    /// Press a key, or none, that types `text`, in one frame.
    pub fn key_with_text(&mut self, key: Option<Key>, text: &str) {
        let keys = key.into_iter().collect();
        let input = Input { keys, text: text.to_string(), ..self.input.clone() };
        self.frame(&input);
    }

    /// Type `text` into the focused element.
    pub fn type_text(&mut self, text: &str) {
        let input = Input { text: text.to_string(), ..self.input.clone() };
        self.frame(&input);
    }

    /// Scroll the page so that its row `y` is at the top of the view, as far
    /// as the page goes.
    pub fn scroll_to(&mut self, y: f32) {
        self.shell.scroll_to(y);
        self.step(0.0);
    }

    /// The row of the page at the top of the view.
    pub fn scroll(&self) -> f32 {
        self.shell.rendered().2
    }

    /// E197-M1: the column of the page at the left of the view.
    pub fn scroll_left(&self) -> f32 {
        self.shell.left()
    }

    /// E185: which part of the view two fingers made how large; see `touch`.
    pub fn zoom(&self) -> Zoom {
        self.shell.zoom()
    }

    // --- What it shows ---

    /// The page's title, links, hit boxes… as last rendered, in page
    /// coordinates, but for `scroll_left` further to the left.
    pub fn info(&self) -> &PageInfo {
        self.shell.rendered().1
    }

    /// The size of the whole page as last rendered, at least the view.
    // shortcut: it is as wide as the view, as `screenshot_page` is; use `PageInfo::width`
    // for both when a client wants what is to the right.
    pub fn page_size(&self) -> (u32, u32) {
        let page = self.shell.rendered().0;
        (page.width(), page.height())
    }

    /// Where the boxes of `node` are, as last rendered (placed as in `info`): its border
    /// boxes, or those of its descendants when it has none (an inline element
    /// around a block). Parts an ancestor clips are missing; empty for a
    /// node that is not rendered.
    pub fn rects_of(&self, node: NodeId) -> Vec<Rect> {
        let hit = &self.info().hit;
        let of = |wanted: &dyn Fn(NodeId) -> bool| -> Vec<Rect> {
            hit.iter().filter(|(_, n)| wanted(*n)).map(|(r, _)| *r).collect()
        };
        let own = of(&|n| n == node);
        if !own.is_empty() {
            return own;
        }
        let doc = self.page().document();
        of(&|n| std::iter::successors(Some(n), |&n| doc.parent(n)).any(|n| n == node))
    }

    /// Ask about the roles and names in the document, or for the whole
    /// accessibility tree (E105-M5).
    pub fn accessibility<R>(&self, f: impl FnOnce(&Accessibility) -> R) -> R {
        let width = self.size().0 as f32;
        self.page().with_styles(width, |doc, styled| f(&Accessibility::new(doc, styled)))
    }

    /// The loaded document.
    pub fn page(&self) -> &Page<'static> {
        &self.shell.doc().page
    }

    /// The loaded document, to change it; the next frame shows the change.
    pub fn page_mut(&mut self) -> &mut Page<'static> {
        &mut self.shell.doc_mut().page
    }

    /// The page as the view shows it, without the scrollbar, focus ring and
    /// caret a window draws over it.
    pub fn screenshot(&self) -> Pixmap {
        let (page, _, scroll) = self.shell.rendered();
        let (w, h) = self.size();
        let mut out = Pixmap::new(w, h).expect("a view is at least 1×1");
        out.data_mut().fill(255);
        let (from, row) = (page.width() as usize * 4, w as usize * 4);
        let rows = page.data().chunks_exact(from).skip(scroll as usize);
        for (to, line) in out.data_mut().chunks_exact_mut(row).zip(rows) {
            let n = row.min(from);
            to[..n].copy_from_slice(&line[..n]);
        }
        let zoom = self.shell.zoom();
        if zoom != Zoom::NONE {
            let whole = |p: &[u8]| u32::from_ne_bytes([p[0], p[1], p[2], p[3]]);
            let (from, mut shown): (Vec<u32>, _) = (out.data().chunks_exact(4).map(whole).collect(), Vec::new());
            zoom.show(&from, w as usize, &mut shown);
            for (to, p) in out.data_mut().chunks_exact_mut(4).zip(shown) {
                to.copy_from_slice(&p.to_ne_bytes());
            }
        }
        out
    }

    /// The whole page, at the view's width.
    pub fn screenshot_page(&self) -> Pixmap {
        let (w, _) = self.size();
        self.page().scroll_x(0.0); // E197-M1
        let page = self.page().render(w as f32, self.shell.elapsed()).0;
        self.page().scroll_x(self.shell.left());
        page
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn view(html: &str) -> WebView {
        let mut view = WebView::new(Settings { width: 200, height: 100, ..Default::default() });
        view.load_html(html, None);
        view
    }

    fn pixel(p: &Pixmap, x: u32, y: u32) -> [u8; 3] {
        let c = p.pixel(x, y).unwrap();
        [c.red(), c.green(), c.blue()]
    }

    /// E197: a page wider than the view scrolls sideways, and what is in it is where it is
    /// seen.
    #[cfg(feature = "js")]
    #[test]
    fn a_wide_page_scrolls_sideways() {
        let html = |css: &str| format!(
            "<style>body{{margin:0;background:lime}}#w{{width:500px;height:20px}}\
             #b{{position:absolute;left:300px;top:20px;width:50px;height:50px;background:red}}\
             #f{{position:fixed;left:0;top:80px;width:10px;height:10px;background:blue}}{css}</style>\
             <div id=w></div><div id=b></div><div id=f></div><script>\
             b.onclick = (e) => document.title = [e.clientX, e.pageX, scrollX, b.getBoundingClientRect().x];\
             </script>"
        );
        let mut v = view(&html(""));
        v.mouse_move(Some((100.0, 50.0)));
        v.wheel(250.0, 0.0);
        let shot = v.screenshot();
        assert_eq!([(60, 40), (110, 40), (5, 85), (190, 5)].map(|(x, y)| pixel(&shot, x, y)),
            [[255, 0, 0], [0, 255, 0], [0, 0, 255], [0, 255, 0]]);
        let title = |v: &mut WebView| {
            v.advance(std::time::Duration::from_millis(50));
            v.title().unwrap_or_default().to_string()
        };
        v.click(60.0, 40.0);
        assert_eq!(title(&mut v), "60,310,250,50");
        assert_eq!(pixel(&v.screenshot_page(), 5, 85), [0, 0, 255]);
        assert_eq!(pixel(&v.screenshot(), 60, 40), [255, 0, 0], "it stays scrolled");
        v.wheel(1e6, 0.0);
        v.click(10.0, 40.0);
        assert_eq!(title(&mut v), "10,310,300,0", "as far as the page goes");
        v.key(Key::Left);
        v.click(50.0, 40.0);
        assert_eq!(title(&mut v), "50,310,260,40");
        v.load_html(&(html("") + "<script>scrollTo(280, 0)</script>"), None);
        v.click(30.0, 40.0);
        assert_eq!(title(&mut v), "30,310,280,20");
        // What is cut off is not scrolled to.
        v.load_html(&(html("body{overflow-x:hidden}") + "<script>scrollTo(280, 0)</script>"), None);
        v.wheel(250.0, 0.0);
        assert_eq!(pixel(&v.screenshot(), 30, 40), [0, 255, 0]);
    }

    /// E197-M2: the wheel over what only covers a scroller is the page's, and that over a
    /// frame in one goes to the frame first, then to it.
    #[test]
    fn the_wheel_scrolls_what_the_element_is_in() {
        let mut v = view(
            "<style>body{margin:0;height:900px}#s{overflow:auto;height:60px}#c{position:absolute;top:0;\
             width:50px;height:60px}iframe{border:0;height:40px;margin-left:100px}</style>\
             <div id=s><iframe srcdoc='<body style=height:60px;margin:0>'></iframe><p style='height:500px'></div><div id=c></div>",
        );
        let top = |v: &mut WebView| {
            let doc = v.page().document();
            let at = v.info().scrollers[0].1;
            (doc.scroll_offset(at).1, v.scroll())
        };
        v.mouse_move(Some((150.0, 20.0)));
        v.wheel(0.0, 20.0);
        assert_eq!(top(&mut v), (0.0, 0.0), "the frame");
        v.wheel(0.0, 20.0);
        assert_eq!(top(&mut v), (20.0, 0.0), "what the frame is in");
        v.mouse_move(Some((20.0, 20.0)));
        v.wheel(0.0, 30.0);
        assert_eq!(top(&mut v), (20.0, 30.0), "the page");
    }

    #[test]
    fn a_new_view_is_an_empty_white_page() {
        let mut view = WebView::new(Settings::default());
        assert_eq!(view.url().as_str(), "about:blank");
        assert_eq!((view.size(), view.title()), ((800, 600), None));
        assert!(view.screenshot().data().iter().all(|&b| b == 255));
        assert_eq!(view.take_events(), []);
    }

    #[test]
    fn it_shows_scrolls_and_resizes_a_page() {
        let mut view = view(
            "<title>T</title><body style='margin:0'><div style='height:100px;background:#f00'></div>\
             <div style='height:100px;width:50vw;background:#00f'></div>",
        );
        assert_eq!(view.title(), Some("T"));
        let blank = Url::parse("about:blank").unwrap();
        assert_eq!(view.take_events(), [Event::Loaded(blank), Event::Title("T".into())]);
        let shot = view.screenshot();
        assert_eq!((shot.width(), shot.height()), (200, 100));
        assert_eq!(pixel(&shot, 10, 99), [255, 0, 0]);
        view.scroll_to(1e9); // as far as it goes
        assert_eq!(view.scroll(), 100.0);
        assert_eq!(pixel(&view.screenshot(), 99, 0), [0, 0, 255]);
        assert_eq!(pixel(&view.screenshot(), 101, 0), [255, 255, 255]);
        view.resize(100, 300);
        let (shot, page) = (view.screenshot(), view.screenshot_page());
        assert_eq!((shot.width(), shot.height(), page.height()), (100, 300, 300)); // E108-M4: the window
        assert_eq!(pixel(&shot, 49, 150), [0, 0, 255]);
        assert_eq!(pixel(&shot, 51, 150), [255, 255, 255]);
        assert_eq!(pixel(&shot, 10, 250), [255, 255, 255], "below the page");
    }

    // E105-M3b
    #[cfg(feature = "js")]
    #[test]
    fn scripts_and_the_host_share_the_window() {
        let lines = |v: &mut WebView| -> Vec<String> {
            let said = v.take_events().into_iter();
            said.filter_map(|e| match e {
                Event::Console(_, line) => Some(line),
                Event::Written => Some("written".into()),
                _ => None,
            })
            .collect()
        };
        let mut v = view(
            "<body style='margin:0'><div style='height:100vh;background:red'></div>\
             <div style='height:500px'></div><script>\
             const log = (e) => console.log(e, innerWidth + 'x' + innerHeight, scrollY);\
             log('load'); onresize = onscroll = (e) => log(e.type);</script>",
        );
        assert_eq!(lines(&mut v), ["load 200x100 0"]);
        assert_eq!((pixel(&v.screenshot_page(), 1, 99), pixel(&v.screenshot_page(), 1, 100)), ([255, 0, 0], [255; 3]));
        v.scroll_to(30.0);
        v.advance(Duration::from_millis(17));
        assert_eq!(lines(&mut v), ["scroll 200x100 30"]);
        v.resize(200, 150);
        v.advance(Duration::from_millis(17));
        assert_eq!(lines(&mut v), ["resize 200x150 30"]);
        assert_eq!(pixel(&v.screenshot_page(), 1, 149), [255, 0, 0], "vh follows");
        v.evaluate("scrollTo(0, 1e9)").unwrap();
        v.advance(Duration::from_millis(17));
        assert_eq!((v.scroll(), lines(&mut v)), (500.0, vec!["scroll 200x150 500".into()]));
        v.evaluate("document.write('<title>t</title>'), document.close()").unwrap();
        v.advance(Duration::from_millis(17));
        // The new document is shorter than the window. (E162-M3: `onscroll` went with the old.)
        assert_eq!((v.scroll(), lines(&mut v)), (0.0, vec!["written".into()]));
        assert_eq!(v.title(), Some("t"));
    }

    // E105-M3c
    #[cfg(feature = "js")]
    #[test]
    fn scripts_measure_text_with_the_fonts_it_is_drawn_with() {
        let mut v = view(
            "<body style='margin:0'><span id='i' style='font:20px DejaVu Sans'>iiiiiiiiii</span>\
             <div></div><span id='w' style='font:20px DejaVu Sans;visibility:hidden'>WWWWWWWWWW</span>",
        );
        let mut width = |id: &str| {
            let code = format!("{id}.getBoundingClientRect().width");
            v.evaluate(&code).unwrap().and_then(|w| w.as_f64()).unwrap()
        };
        let (i, w) = (width("i"), width("w"));
        assert!(i < 60.0 && w > 180.0, "{i} {w}: not 100 each");
        let seen = v.evaluate("getComputedStyle(w).visibility").unwrap();
        assert_eq!(seen, Some("hidden".into()));
        #[cfg(feature = "canvas")]
        {
            let code = "(() => { const c = document.createElement('canvas').getContext('2d');\
                        c.font = '20px DejaVu Sans'; return c.measureText('WWWWWWWWWW').width })()";
            let canvas = v.evaluate(code).unwrap().and_then(|w| w.as_f64()).unwrap();
            assert!((canvas - w).abs() < 0.01, "{canvas} {w}");
        }
    }

    #[test]
    fn going_back_goes_to_where_the_page_was() {
        let mut view = WebView::new(Settings { width: 200, height: 100, ..Default::default() });
        view.load_url("data:text/html,<body style='height:2000px'>one").unwrap();
        view.scroll_to(700.0);
        view.load_url("data:text/html,<body style='height:2000px'>two").unwrap();
        assert_eq!(view.scroll(), 0.0);
        view.scroll_to(300.0);
        view.go_by(-1).unwrap();
        assert_eq!(view.scroll(), 700.0);
        view.reload().unwrap();
        assert_eq!(view.scroll(), 700.0);
        view.go_by(1).unwrap();
        assert_eq!(view.scroll(), 300.0);
    }

    #[cfg(feature = "js")]
    #[test]
    fn the_entries_of_a_page_keep_their_places() {
        let page = |more: &str| format!(
            "data:text/html,<body style='height:2000px'><p id=x style='position:absolute;top:900px'>x</p><script>{more}</script>"
        );
        let mut view = WebView::new(Settings { width: 200, height: 100, ..Default::default() });
        view.load_url(&page("")).unwrap();
        view.scroll_to(700.0);
        // `pushState` itself scrolls nothing, whatever the URL.
        view.evaluate("history.pushState(1, '', '#x')").unwrap();
        view.advance(Duration::ZERO);
        assert_eq!(view.scroll(), 700.0);
        view.evaluate("scrollTo(0, 50)").unwrap();
        view.advance(Duration::ZERO);
        view.go_by(-1).unwrap();
        assert_eq!(view.scroll(), 700.0);
        view.evaluate("history.scrollRestoration = 'manual'").unwrap();
        view.advance(Duration::ZERO);
        view.go_by(1).unwrap();
        assert_eq!(view.scroll(), 50.0);
        view.go_by(-1).unwrap();
        assert_eq!(view.scroll(), 50.0);
        // The page gets long only after a while, and the user may scroll before that.
        for (wheel, end) in [(0.0, 700.0), (-40.0, 876.0)] {
            let mut view = WebView::new(Settings { width: 200, height: 100, ..Default::default() });
            let grows = "document.body.style.height = '1000px'; setTimeout(() => document.body.style.height = '2000px', 500)";
            view.load_url(&page(grows)).unwrap();
            view.advance(Duration::from_millis(600));
            view.scroll_to(1500.0);
            view.load_url("data:text/html,two").unwrap();
            view.go_by(-1).unwrap();
            assert_eq!(view.scroll(), 916.0);
            view.wheel(0.0, wheel);
            view.advance(Duration::from_millis(600));
            view.advance(Duration::from_millis(16));
            assert_eq!(view.scroll(), if wheel == 0.0 { 1500.0 } else { end });
        }
    }

    // E182
    #[cfg(feature = "js")]
    #[test]
    fn a_style_is_that_of_the_page_the_element_is_in() {
        let mut view = WebView::new(Settings { width: 200, height: 100, ..Default::default() });
        view.load_html(
            "<style>p { color: red; width: 50% }</style><p id=p>x</p>\
             <iframe id=f width=100 srcdoc='<style>body { margin: 0 } p { color: blue; width: 50% }</style><p id=q>y</p>'></iframe>\
             <div id=host><i></i></div>\
             <script>const of = (e, w = window) => { const c = w.getComputedStyle(e); return [c.color, c.width, c.length > 9].join(' ') }</script>",
            None,
        );
        let mut is = |script: &str, want: &str| assert_eq!(view.evaluate(script), Ok(Some(want.into())), "{script}");
        is("var q = f.contentDocument.getElementById('q'), p = document.getElementById('p'); of(q)", "rgb(0, 0, 255) 50px true");
        is("String(of(p, f.contentWindow) == of(p))", "true");
        is("f.contentDocument.body.append(p); of(p)", "rgb(0, 0, 255) 50px true");
        // Outside every page there is none, until it gets there.
        is("var n = document.createElement('p'), c = getComputedStyle(n); c.color + c.length + c[0] + ('color' in c)", "0undefinedtrue");
        is("document.body.append(n); c.color + (c.length > 9)", "rgb(255, 0, 0)true");
        is("of(new DOMParser().parseFromString('<p>', 'text/html').body)", "  false");
        is("host.attachShadow({ mode: 'open' }); of(host.firstChild)", "  false");
        is("try { getComputedStyle(document) } catch (e) { e.name }", "TypeError");
    }

    #[test]
    fn it_navigates_and_keeps_the_page_when_a_load_fails() {
        let mut view = WebView::new(Settings::default());
        view.load_url("data:text/html,<title>one</title><p id=x>1").unwrap();
        view.load_url("data:text/html,<title>two</title><a href='nope:x'>go").unwrap();
        assert_eq!(view.title(), Some("two"));
        let (entries, at) = view.history();
        assert_eq!((entries.len(), at), (3, 2));
        assert!(view.go_by(-1).unwrap() && !view.go_by(-5).unwrap());
        assert_eq!(view.title(), Some("one"));
        assert!(view.go_by(1).unwrap());
        let dark = MediaPrefs { color_scheme: starfish_paint::ColorScheme::Dark, ..view.prefs() };
        view.load_html("<style>@media (prefers-color-scheme: dark) { p { background: #0f0 } }</style><p style='margin:0'>x", None);
        assert_eq!(pixel(&view.screenshot(), 50, 12), [255, 255, 255]);
        view.set_prefs(dark);
        assert_eq!(pixel(&view.screenshot(), 50, 12), [0, 255, 0]);
        view.go_by(-1).unwrap();
        assert!(view.load_url("/nonexistent/page.html").is_err());
        assert_eq!(view.title(), Some("two"));
        view.take_events();
        view.click(12.0, 16.0);
        let failed = view.take_events();
        assert!(matches!(&failed[..], [Event::LoadFailed(u, _)] if u.as_str() == "nope:x"), "{failed:?}");
    }

    #[cfg(feature = "js")]
    #[test]
    fn input_and_time_reach_the_scripts() {
        let mut view = view(
            "<body style='margin:0'><input id=i style='display:block;height:20px'>\
             <button style='height:30px' onclick='document.title = i.value'>b</button>\
             <script>setTimeout(() => { document.title = 'later' }, 500)</script>",
        );
        view.click(20.0, 10.0);
        view.type_text("한a");
        view.key(Key::Backspace);
        view.click(5.0, 35.0);
        assert_eq!(view.title(), Some("한"));
        view.advance(Duration::from_millis(400));
        assert_eq!(view.title(), Some("한"));
        view.advance(Duration::from_millis(200));
        assert_eq!(view.title(), Some("later"));
    }

    #[cfg(feature = "js")]
    #[test]
    fn the_host_and_the_page_talk() {
        let mut view = view("<body style='margin:0'><div style='height:9px'></div><iframe srcdoc=f></iframe>");
        assert_eq!(view.evaluate("document.querySelector('div').offsetHeight"), Ok(Some(9.into())));
        assert!(view.evaluate("nope()").unwrap_err().starts_with("ReferenceError"));
        // A change from outside shows in the next frame.
        view.evaluate("document.body.style.background = '#00f'; document.title = 'set'").unwrap();
        view.advance(Duration::ZERO);
        assert_eq!((pixel(&view.screenshot(), 5, 5), view.title()), ([0, 0, 255], Some("set")));

        view.take_events();
        view.set_setup(Setup { bindings: vec!["host".into()], preludes: vec!["host('early')".into()], ..Setup::default() });
        view.load_html("<script>host(1); console.warn('w', 2); throw new Error('x')</script>", None);
        let events = view.take_events();
        let (message, warn) = (|t: &str| Event::Message("host".into(), t.into()), ConsoleLevel::Warn);
        for e in [message("early"), message("1"), Event::Console(warn, "w 2".into())] {
            assert!(events.contains(&e), "{e:?} in {events:?}");
        }
        assert!(events.iter().any(|e| matches!(e, Event::ScriptError(t) if t.contains("x"))));
    }
}

/// E177: fingers, a pen and the other buttons.
#[cfg(all(test, feature = "js"))]
mod touch_tests {
    use super::*;

    /// A page that logs the pointer, mouse and touch events at `#t`; `extra` is script.
    fn touched(css: &str, extra: &str) -> WebView {
        let mut view = WebView::new(Settings { width: 200, height: 100, ..Default::default() });
        view.set_touch_screen(true);
        view.load_html(&format!(
            "<style>body {{ margin: 0 }} #t {{ height: 80px; {css} }} #long {{ height: 900px }}</style>\
             <div id=t></div><div id=long></div><script>\
             const t = document.getElementById('t'); let said = [];\
             for (const y of ['pointerdown', 'pointermove', 'pointerup', 'pointercancel', 'pointerout', \
                              'gotpointercapture', 'lostpointercapture', 'mousedown', 'mouseup', 'click', \
                              'auxclick', 'contextmenu', 'touchstart', 'touchmove', 'touchend', 'touchcancel'])\
               t.addEventListener(y, (e) => said.push(y + (e.touches ? e.touches.length : '')));\
             {extra}</script>"
        ), None);
        view
    }

    fn shown(view: &mut WebView, what: &str) -> String {
        view.evaluate(&format!("String({what})")).unwrap().unwrap().as_str().unwrap().to_owned()
    }

    fn said(view: &mut WebView) -> String {
        shown(view, "[said.join(' '), said = []][0]")
    }

    // E183
    #[test]
    fn a_flick_goes_on_scrolling() {
        let mut view = touched("", "addEventListener('click', () => said.push('any'))");
        let flick = |view: &mut WebView, rest: u64| {
            view.touch(1, TouchPhase::Down, 20.0, 90.0);
            for y in [70.0, 50.0, 30.0] {
                view.advance(Duration::from_millis(16));
                view.touch(1, TouchPhase::Move, 20.0, y);
            }
            view.advance(Duration::from_millis(rest));
            view.touch(1, TouchPhase::Up, 20.0, 30.0);
            view.scroll()
        };
        // 60 px, and as many as 1250 px/s go in the time it takes to stop.
        assert_eq!(flick(&mut view, 0), 60.0);
        view.advance(Duration::from_millis(100));
        let soon = view.scroll();
        assert!((120.0..200.0).contains(&soon), "{soon}");
        view.advance(Duration::from_secs(3));
        assert!((430.0..470.0).contains(&view.scroll()), "{}", view.scroll());
        // A finger that rested leaves it there.
        view.scroll_to(0.0);
        assert_eq!(flick(&mut view, 100), 60.0);
        view.advance(Duration::from_secs(1));
        assert_eq!(view.scroll(), 60.0);
        // A touch stops it, and is no tap; so do scripts and the wheel.
        flick(&mut view, 0);
        said(&mut view);
        view.touch(2, TouchPhase::Down, 20.0, 50.0);
        view.touch(2, TouchPhase::Up, 20.0, 50.0);
        let at = view.scroll();
        view.advance(Duration::from_secs(1));
        assert_eq!((view.scroll(), said(&mut view).contains("any")), (at, false));
        flick(&mut view, 0);
        view.evaluate("scrollTo(0, 7)").unwrap();
        view.advance(Duration::from_secs(1));
        assert_eq!(view.scroll(), 7.0);
        // The end of the page ends it.
        view.scroll_to(850.0);
        flick(&mut view, 0);
        view.advance(Duration::from_secs(1));
        assert_eq!(view.scroll(), 880.0);
    }

    #[test]
    fn a_flick_goes_on_in_a_scroller() {
        let mut view = touched("overflow: auto", "t.innerHTML = '<p style=height:900px>'; t.addEventListener('scrollend', () => said.push('still'))");
        view.advance(Duration::from_millis(16));
        view.touch(1, TouchPhase::Down, 20.0, 70.0);
        for y in [50.0, 30.0] {
            view.advance(Duration::from_millis(16));
            view.touch(1, TouchPhase::Move, 20.0, y);
        }
        view.touch(1, TouchPhase::Up, 20.0, 30.0);
        assert!(!said(&mut view).contains("still"));
        view.advance(Duration::from_secs(3));
        assert_eq!(said(&mut view), "still");
        assert_eq!(shown(&mut view, "t.scrollTop > 300 && scrollY == 0"), "true");
    }

    // E226-M3
    #[test]
    fn what_the_user_scrolls_snaps() {
        let log = "document.documentElement.style.scrollSnapType = 'y mandatory'; t.style.scrollSnapAlign = long.style.scrollSnapAlign = 'start';\
                   for (const y of ['scrollsnapchanging', 'scrollsnapchange', 'scrollend'])\
                     document.addEventListener(y, (e) => said.push(y + (e.snapTargetBlock ? '-' + e.snapTargetBlock.id : '')))";
        let mut view = touched("", log);
        view.advance(Duration::from_millis(50));
        assert_eq!(said(&mut view), "scrollsnapchange-t");
        // A finger that rests holds it.
        view.touch(1, TouchPhase::Down, 20.0, 90.0);
        view.touch(1, TouchPhase::Move, 20.0, 40.0);
        view.advance(Duration::from_millis(400));
        assert_eq!(view.scroll(), 50.0);
        assert!(said(&mut view).ends_with("scrollsnapchanging-long"));
        view.touch(1, TouchPhase::Move, 20.0, 60.0);
        view.advance(Duration::from_millis(400));
        assert_eq!(said(&mut view), "scrollsnapchanging-t");
        view.touch(1, TouchPhase::Move, 20.0, 40.0);
        view.touch(1, TouchPhase::Up, 20.0, 40.0);
        view.advance(Duration::from_secs(1));
        assert_eq!(view.scroll(), 80.0);
        assert!(said(&mut view).ends_with("scrollsnapchanging-long scrollsnapchange-long scrollend"));
        // The wheel; and where it goes back to there is no event.
        view.wheel(0.0, -10.0);
        view.advance(Duration::from_secs(1));
        assert_eq!((view.scroll(), said(&mut view).as_str()), (80.0, "scrollend"));
        // A key does not go back there.
        view.key(Key::Up);
        view.advance(Duration::from_secs(1));
        assert_eq!((view.scroll(), said(&mut view).as_str()), (0.0, "scrollsnapchanging-t scrollsnapchange-t scrollend"));
    }

    // E226-M6
    #[test]
    fn keys_scroll_what_has_the_focus() {
        let mut view = touched("overflow: auto", "t.innerHTML = '<p style=height:200px;margin:0 tabindex=0>'");
        view.advance(Duration::from_millis(16));
        view.key(Key::Down);
        assert_eq!((view.scroll(), shown(&mut view, "t.scrollTop").as_str()), (40.0, "0"));
        view.scroll_to(0.0);
        view.evaluate("t.firstChild.focus()").unwrap();
        view.key(Key::PageDown);
        assert_eq!(shown(&mut view, "[t.scrollTop, scrollY]"), "72,0");
        view.key(Key::End);
        assert_eq!(shown(&mut view, "[t.scrollTop, scrollY]"), "120,0");
        view.key(Key::Down);
        assert_eq!((shown(&mut view, "t.scrollTop").as_str(), view.scroll()), ("120", 40.0));
    }

    #[test]
    fn two_fingers_zoom() {
        let log = "visualViewport.addEventListener('resize', () => said.push('resized'));\
                   t.addEventListener('click', (e) => said.push(e.clientX, e.clientY))";
        let pinch = |view: &mut WebView| {
            view.touch(1, TouchPhase::Down, 80.0, 40.0);
            view.touch(2, TouchPhase::Down, 120.0, 40.0);
            view.touch(1, TouchPhase::Move, 60.0, 40.0);
            view.touch(2, TouchPhase::Move, 140.0, 40.0);
        };
        let mut view = touched("background: linear-gradient(90deg, red 50%, blue 50%)", log);
        pinch(&mut view);
        assert_eq!(view.zoom(), Zoom { scale: 2.0, at: (50.0, 20.0) });
        assert!(said(&mut view).contains("resized"));
        let seen = "[visualViewport.scale, visualViewport.width, visualViewport.offsetLeft, visualViewport.pageTop, innerWidth]";
        assert_eq!(shown(&mut view, seen), "2,100,50,20,200");
        // What is between them stayed there; the pixels are larger.
        let edge = |view: &WebView, x| view.screenshot().pixel(x, 40).unwrap().red();
        assert_eq!((edge(&view, 95), edge(&view, 105)), (255, 0));
        assert_eq!(view.shell.pixels()[40 * 200 + 95], 0x00FF_0000);
        // The one that stays moves it, first in the window; then the page scrolls.
        view.touch(2, TouchPhase::Up, 140.0, 40.0);
        view.touch(1, TouchPhase::Move, 80.0, 20.0);
        assert_eq!((view.zoom().at, view.scroll()), ((40.0, 30.0), 0.0));
        view.touch(1, TouchPhase::Move, 80.0, -80.0);
        assert_eq!((view.zoom().at, view.scroll()), ((40.0, 50.0), 30.0));
        view.touch(1, TouchPhase::Move, 80.0, 180.0);
        assert_eq!((view.zoom().at, view.scroll()), ((40.0, 0.0), 0.0));
        view.advance(Duration::from_millis(100));
        view.touch(1, TouchPhase::Up, 80.0, 180.0);
        // Taps and the wheel are where they look to be.
        said(&mut view);
        view.touch(3, TouchPhase::Down, 20.0, 60.0);
        view.touch(3, TouchPhase::Up, 20.0, 60.0);
        assert!(said(&mut view).ends_with("50 30"));
        view.wheel(0.0, 100.0);
        assert!(view.zoom().at.1 == 50.0 && view.scroll() > 0.0);
        // Another document is not zoomed, and one may forbid it.
        for (css, extra) in [("touch-action: pan-y", ""), ("", "t.addEventListener('touchstart', (e) => e.preventDefault())")] {
            view = touched(css, extra);
            pinch(&mut view);
            assert_eq!(view.zoom(), Zoom::NONE);
        }
    }

    #[test]
    fn a_tap_is_a_click() {
        let mut view = touched("", "t.addEventListener('click', (e) => said.push(e.pointerType, e.pointerId))");
        view.touch(7, TouchPhase::Down, 20.0, 20.0);
        let down = "pointerdown gotpointercapture touchstart1";
        assert!(said(&mut view).contains(down.split(' ').next().unwrap()));
        view.touch(7, TouchPhase::Up, 20.0, 20.0);
        let up = said(&mut view);
        for part in ["pointerup lostpointercapture pointerout touchend0", "mousedown mouseup click touch 2"] {
            assert!(up.contains(part), "{up}");
        }
    }

    #[test]
    fn a_prevented_touch_is_no_click_and_does_not_scroll() {
        let mut view = touched("", "t.addEventListener('touchstart', (e) => e.preventDefault(), { passive: false })");
        view.touch(1, TouchPhase::Down, 20.0, 60.0);
        view.touch(1, TouchPhase::Up, 20.0, 60.0);
        assert!(!said(&mut view).contains("click"));
        view.touch(1, TouchPhase::Down, 20.0, 60.0);
        view.touch(1, TouchPhase::Move, 20.0, 20.0);
        assert_eq!(shown(&mut view, "scrollY"), "0");
        assert!(!said(&mut view).contains("pointercancel"));
    }

    #[test]
    fn handlers_and_listeners_outside_of_a_shadow_tree_can_cancel() {
        let shadow = "t.attachShadow({ mode: 'open' }).innerHTML = '<p style=\"margin: 0; height: 80px\">x';\
                      t.addEventListener('touchstart', (e) => e.preventDefault())";
        for how in ["t.ontouchstart = (e) => e.preventDefault()", "t.setAttribute('ontouchstart', 'return false')", shadow] {
            let mut view = touched("", how);
            view.touch(1, TouchPhase::Down, 20.0, 10.0);
            view.touch(1, TouchPhase::Up, 20.0, 10.0);
            assert!(!said(&mut view).contains("click"), "{how}");
        }
    }

    #[test]
    fn a_finger_scrolls_as_touch_action_says() {
        for (css, scrolls) in [("", true), ("touch-action: pan-x", false), ("touch-action: pan-down", true)] {
            let mut view = touched(css, "");
            view.touch(1, TouchPhase::Down, 20.0, 70.0);
            view.touch(1, TouchPhase::Move, 20.0, 40.0);
            view.touch(1, TouchPhase::Move, 20.0, 30.0);
            view.touch(1, TouchPhase::Up, 20.0, 30.0);
            assert_eq!(shown(&mut view, "scrollY > 0"), scrolls.to_string(), "{css}");
            let said = said(&mut view);
            assert_eq!(said.contains("pointercancel"), scrolls, "{css}: {said}");
            assert_eq!(said.contains("pointerup"), !scrolls, "{css}: {said}");
            assert!(said.contains("touchend0") && !said.contains("click"), "{css}: {said}");
        }
    }

    #[test]
    fn two_fingers_and_a_long_press() {
        let mut view = touched("touch-action: none", "");
        view.touch(1, TouchPhase::Down, 20.0, 20.0);
        view.touch(2, TouchPhase::Down, 60.0, 20.0);
        assert!(said(&mut view).ends_with("touchstart2"));
        view.touch(1, TouchPhase::Up, 20.0, 20.0);
        view.touch(2, TouchPhase::Cancel, 60.0, 20.0);
        let two = said(&mut view);
        assert!(two.contains("touchend1") && two.contains("pointercancel") && !two.contains("click"), "{two}");
        view.touch(3, TouchPhase::Down, 20.0, 20.0);
        view.advance(Duration::from_millis(600));
        view.touch(3, TouchPhase::Up, 20.0, 20.0);
        let long = said(&mut view);
        assert!(long.contains("contextmenu") && !long.contains("click"), "{long}");
    }

    #[test]
    fn a_pen_and_the_other_buttons() {
        let mut view = touched("", "t.addEventListener('pointerdown', (e) => said.push(e.pointerType, e.button, e.buttons))");
        view.mouse_move(Some((20.0, 20.0)));
        said(&mut view);
        view.other_button(2, true);
        view.other_button(2, false);
        assert_eq!(said(&mut view), "pointerdown mouse 2 2 mousedown contextmenu pointerup mouseup auxclick");
        view.pen(true);
        view.mouse_move(Some((21.0, 20.0)));
        view.mouse_button(true);
        assert!(said(&mut view).contains("pointerdown pen 0 1 mousedown"));
    }

    #[test]
    fn a_page_that_draws_gets_every_move() {
        let html = "<style>body { margin: 0 } div { height: 50px }</style><div id=a></div><div id=b></div><script>\
             let said = []; const id = (n) => n.id || n.localName || 'window';\
             for (const y of ['pointerover', 'pointerrawupdate', 'pointermove', 'pointerdown', 'mousemove'])\
               document.addEventListener(y, (e) => { const all = e.getCoalescedEvents ? e.getCoalescedEvents() : [];\
                 said.push([y, id(e.target), ...all.map((c) => [c.type === y, c.isTrusted, c.bubbles, c.cancelable, c.clientX,\
                   c.target === e.target, c.getCoalescedEvents().length].join())].join(' ')) });</script>";
        let url = Url::parse("https://example.com/").unwrap();
        let mut view = WebView::new(Settings { width: 200, height: 100, ..Default::default() });
        view.load_html(html, Some(&url));
        let said = |view: &mut WebView| shown(view, "[said.join('; '), said = []][0]");
        view.mouse_move(Some((20.0, 20.0)));
        let one = "true,true,false,false,20,true,0";
        assert_eq!(said(&mut view), format!("pointerover a; pointerrawupdate a {one}; pointermove a {one}; mousemove a"));
        // A second button is a move of the pointer; the first is not.
        view.mouse_button(true);
        assert_eq!(said(&mut view), "pointerdown a");
        view.other_button(2, true);
        assert_eq!(said(&mut view), format!("pointerrawupdate a {one}; pointermove a {one}"));
        view.other_button(2, false);
        view.mouse_button(false);
        said(&mut view);
        // What the listener does counts for the move that comes next.
        view.evaluate("document.addEventListener('pointerrawupdate', () => b.remove(), { once: true })").unwrap();
        view.mouse_move(Some((20.0, 70.0)));
        let went: Vec<_> = said(&mut view).split("; ").map(|s| s.split(' ').take(2).collect::<Vec<_>>().join(" ")).collect();
        assert_eq!(went, ["pointerover b", "pointerrawupdate b", "pointerover body", "pointermove body", "mousemove body"]);
    }

    #[test]
    fn a_captured_pointer_stays() {
        let mut view = touched("", "t.addEventListener('pointerdown', (e) => t.setPointerCapture(e.pointerId))");
        view.mouse_move(Some((20.0, 20.0)));
        view.mouse_button(true);
        said(&mut view);
        view.mouse_move(Some((20.0, 95.0)));
        view.mouse_button(false);
        assert_eq!(said(&mut view), "gotpointercapture pointermove pointerup mouseup lostpointercapture click");
        view.advance(Duration::from_millis(16));
        assert_eq!(said(&mut view), "pointerout");
    }

    // --- E178: sliders and image maps ---

    fn controls(html: &str) -> WebView {
        let mut view = WebView::new(Settings { width: 200, height: 100, ..Default::default() });
        view.load_html(&format!(
            "<style>body, input {{ margin: 0 }} input {{ width: 116px }}</style>{html}<div style='height:900px'></div>\
             <script>let said = []; for (const y of ['input', 'change', 'click']) \
             addEventListener(y, (e) => said.push(y + ':' + (e.target.value ?? e.target.id)), true)</script>"
        ), None);
        view
    }

    fn dragged(html: &str, more: &str) -> WebView {
        let mut view = WebView::new(Settings { width: 200, height: 100, ..Default::default() });
        view.load_html(&format!(
            "<style>body {{ margin: 0 }} div, a, iframe {{ position: absolute; width: 40px; height: 40px; border: 0; background: #00f }}\
             #b {{ left: 60px }} #c {{ left: 120px }}</style>{html}<script>let said = []; {more}; \
             for (const y of ['dragstart', 'dragenter', 'dragleave', 'dragover', 'drop', 'dragend', 'pointercancel', 'mousemove', 'mouseup', 'click']) \
             addEventListener(y, (e) => {{ const t = e.dataTransfer; const r = e.relatedTarget; said.push(y + '@' + e.target.id \
             + (r && r.id && t ? '<' + r.id : '') + (t ? ':' + t.dropEffect + ':' + t.getData('text') + ':' + t.types : '')); }})</script>"
        ), None);
        view.mouse_move(Some((20.0, 20.0)));
        said(&mut view);
        view.mouse_button(true);
        view
    }

    #[test]
    fn an_element_is_dragged_and_dropped() {
        let html = "<div id=a draggable=true></div><div id=b></div><div id=c></div>";
        let on = "a.ondragstart = (e) => { e.dataTransfer.setData('Text', 'x'); e.dataTransfer.effectAllowed = 'copyMove'; };\
                  c.ondragover = (e) => { e.preventDefault(); e.dataTransfer.dropEffect = 'move'; }; c.ondrop = (e) => e.preventDefault()";
        let mut view = dragged(html, on);
        view.mouse_move(Some((22.0, 20.0)));
        assert_eq!(said(&mut view), "mousemove@a");
        view.mouse_move(Some((80.0, 20.0)));
        assert_eq!(
            said(&mut view),
            "mousemove@b dragstart@a:none:x:text/plain pointercancel@b dragenter@b:copy::text/plain dragover@b:copy::text/plain"
        );
        // Half of it is over what is there.
        let shot = view.screenshot();
        assert!(shot.pixel(50, 20).is_some_and(|c| c.blue() == 255 || c.blue() == 254), "{:?}", shot.pixel(50, 20));
        view.mouse_move(Some((140.0, 20.0)));
        assert_eq!(
            said(&mut view),
            "dragenter@c<b:copy::text/plain dragleave@b<c:none::text/plain dragover@c:move::text/plain"
        );
        view.advance(Duration::from_millis(60));
        assert_eq!(said(&mut view), "dragover@c:move::text/plain");
        view.mouse_button(false);
        assert_eq!(said(&mut view), "drop@c:move:x:text/plain dragend@a:move::text/plain");
        // The mouse is the page's again.
        view.click(80.0, 20.0);
        assert_eq!(said(&mut view), "mousemove@b mouseup@b click@b");
    }

    #[test]
    fn a_drag_is_given_up_or_never_starts() {
        let html = "<div id=a draggable=true><div id=in contenteditable></div></div><div id=b ondragover='event.preventDefault()'></div>";
        let mut view = dragged(html, "document.getElementById('in').remove()");
        view.mouse_move(Some((80.0, 20.0)));
        said(&mut view);
        view.key(Key::Escape);
        assert_eq!(said(&mut view), "dragleave@b:none:: dragend@a:none::");
        view.mouse_button(false);
        assert_eq!(said(&mut view), "mousemove@b mouseup@b");
        let mut view = dragged(html, "a.ondragstart = (e) => e.preventDefault()");
        view.mouse_move(Some((80.0, 20.0)));
        assert_eq!(said(&mut view), "mousemove@b"); // pressed in what is edited
        let mut view = dragged("<div id=a draggable=true></div>", "a.ondragstart = (e) => e.preventDefault()");
        view.mouse_move(Some((30.0, 20.0)));
        view.mouse_move(Some((40.0, 20.0)));
        view.mouse_button(false);
        assert_eq!(said(&mut view), "mousemove@a dragstart@a:none:: mousemove@ mouseup@ click@");
    }

    #[test]
    fn a_link_is_dragged_into_a_frame() {
        let html = "<a id=a href='http://x.test/y'>link</a><iframe id=b srcdoc='<body style=margin:0;height:40px>\
                    <script>const say = (t) => parent.say(t);\
                    document.ondragover = (e) => { e.preventDefault(); say(e.dataTransfer.dropEffect + e.dataTransfer.getData(\"url\")) };\
                    document.ondrop = (e) => say(e.dataTransfer.getData(\"url\") + (e.dataTransfer instanceof DataTransfer) + e.clientX)</script>'></iframe>";
        let mut view = dragged(html, "window.say = (t) => said.push(t)");
        view.mouse_move(Some((55.0, 20.0)));
        assert_eq!(said(&mut view), "mousemove@"); // a link takes a longer way
        view.mouse_move(Some((80.0, 20.0)));
        view.mouse_button(false);
        let all = said(&mut view);
        assert!(all.contains("dragstart@a:none:http://x.test/y:text/uri-list,text/plain"), "{all}");
        assert!(all.ends_with("link http://x.test/ytrue20 dragend@a:link::text/uri-list,text/plain"), "{all}");
    }

    /// Drags from one point to another, and gives what the page heard.
    fn moved(view: &mut WebView, from: (f32, f32), to: (f32, f32)) -> String {
        view.advance(Duration::from_secs(1)); // no double click
        view.mouse_move(Some(from));
        view.mouse_button(true);
        view.mouse_move(Some(to));
        view.mouse_button(false);
        view.advance(Duration::from_millis(16));
        said(view)
    }

    fn texts(html: &str) -> WebView {
        let mut view = WebView::new(Settings { width: 300, height: 100, ..Default::default() });
        view.load_html(&format!(
            "<style>body, p {{ margin: 0 }} body > * {{ position: absolute; left: 0; font: 16px monospace; padding: 0; border: 0; height: 20px; width: 200px }}\
             #b {{ top: 40px }}</style>{html}<script>let said = []; \
             for (const y of ['dragstart', 'drop', 'beforeinput', 'input', 'dragend']) addEventListener(y, (e) => said.push(\
             (e.target.id || e.target.nodeName) + ':' + y + ':' + (e.inputType ? e.inputType + ':' + e.data : e.dataTransfer.dropEffect + ':' + e.dataTransfer.getData('text'))))</script>"
        ), None);
        view
    }

    #[test]
    fn a_copy_and_its_paste() {
        let mut view = WebView::new(Settings { width: 300, height: 300, ..Default::default() });
        view.load_html(
            "<div id=a>\n <p>x <b>one</b></p>\n <p>two</p>\n<ul><li>three<li>four</ul></div>\
             <div id=h contenteditable></div><textarea id=t>ab</textarea><script>let said = [];\
             for (const y of ['cut', 'paste', 'beforeinput', 'input']) addEventListener(y, (e) => {\
               const d = e.dataTransfer || e.clipboardData;\
               said.push([y, e.inputType, e.data, d && d.getData('text/html')].join('|')) })</script>",
            None,
        );
        let press = |view: &mut WebView, key: Key| {
            view.advance(Duration::from_millis(16)); // the focus moves
            view.modifiers(false, true, false);
            view.key(key);
            view.modifiers(false, false, false);
        };
        // The text reads as on the page; the HTML has the format, or the list, it is in.
        for (from, text, html) in [
            ("a, 0, a, 4", "x one\\n\\ntwo", "\\n <p>x <b>one</b></p>\\n <p>two</p>"),
            ("a.querySelector('b').firstChild, 1, a.querySelector('b').firstChild, 3", "ne", "<b>ne</b>"),
            ("a.querySelector('li').firstChild, 2, a.querySelectorAll('li')[1].firstChild, 2", "ree\\nfo", "<ul><li>ree</li><li>fo</li></ul>"),
        ] {
            view.evaluate(&format!("document.activeElement.blur(); getSelection().setBaseAndExtent({from})")).unwrap();
            press(&mut view, Key::C);
            view.evaluate("h.innerHTML = ''; h.focus(); getSelection().collapse(h, 0); said = []").unwrap();
            press(&mut view, Key::V);
            let events = format!("paste|||{html} beforeinput|insertFromPaste||{html} input|insertFromPaste||{html}");
            assert_eq!(shown(&mut view, "said.join(' ').replaceAll('\\n', '\\\\n')"), events);
            view.evaluate("t.value = ''; t.focus()").unwrap();
            press(&mut view, Key::V);
            assert_eq!(shown(&mut view, "t.value.replaceAll('\\n', '\\\\n')"), text);
        }
        // Lines stay lines, also with the focus elsewhere.
        view.evaluate("document.activeElement.blur(); getSelection().setBaseAndExtent(a, 0, a, 4)").unwrap();
        press(&mut view, Key::C);
        view.evaluate("h.textContent = 'AB'; getSelection().collapse(h.firstChild, 1)").unwrap();
        press(&mut view, Key::V);
        assert_eq!(shown(&mut view, "h.innerHTML"), "Ax <b>one</b><p>twoB</p>");
        view.evaluate("a.querySelectorAll('li').forEach((l) => l.append('')); getSelection().selectAllChildren(a.querySelector('ul'))").unwrap();
        press(&mut view, Key::C);
        view.evaluate("h.textContent = 'AB'; getSelection().collapse(h.firstChild, 1)").unwrap();
        press(&mut view, Key::V);
        assert_eq!(shown(&mut view, "h.innerHTML"), "A<ul><li>three</li><li>four</li></ul>B");
        // A field: the text is the event's `data`, and a listener may refuse any edit.
        view.evaluate("t.focus(); t.value = 'ab'; t.select(); said = []").unwrap();
        press(&mut view, Key::X);
        press(&mut view, Key::V);
        assert_eq!(
            said(&mut view),
            "cut||| beforeinput|deleteByCut|| input|deleteByCut|| paste||| beforeinput|insertFromPaste|ab| input|insertFromPaste|ab|"
        );
        view.type_text("c");
        assert_eq!(said(&mut view), "beforeinput|insertText|c| input|insertText|c|");
        view.evaluate("t.onbeforeinput = (e) => e.preventDefault(); t.select()").unwrap();
        press(&mut view, Key::X);
        press(&mut view, Key::V);
        view.type_text("d");
        view.key(Key::Backspace);
        assert_eq!(shown(&mut view, "t.value"), "abc");
        assert!(!said(&mut view).contains(" input|"));
    }

    /// E192-M4: an empty editing host that gets the focus has the caret, too.
    #[test]
    fn a_paste_goes_where_the_focus_went() {
        let mut view = texts("<div contenteditable id=a><b>x</b></div><div contenteditable id=h></div>");
        for tab in [false, true] {
            view.evaluate("h.innerHTML = ''; a.focus(); getSelection().selectAllChildren(a)").unwrap();
            for key in [Some(Key::C), None, Some(Key::V)] {
                view.advance(Duration::from_millis(16));
                match key {
                    Some(key) => {
                        view.modifiers(false, true, false);
                        view.key(key);
                        view.modifiers(false, false, false);
                    }
                    None if tab => view.key(Key::Tab),
                    None => drop(view.evaluate("h.focus()").unwrap()),
                }
            }
            assert_eq!(shown(&mut view, "a.innerHTML + h.innerHTML"), "<b>x</b><b>x</b>", "tab: {tab}");
        }
    }

    /// E193: with Ctrl the caret goes, and Backspace and Delete take, a word.
    #[test]
    fn ctrl_edits_by_word() {
        let mut view = texts(
            "<div id=h contenteditable></div><input id=i><input id=n type=number value=5><script>let said = [];\
             for (const y of ['beforeinput', 'input']) addEventListener(y, (e) => said.push(y + ':' + e.inputType))</script>",
        );
        let press = |view: &mut WebView, key: Key, ctrl: bool| {
            view.advance(Duration::from_millis(16));
            view.modifiers(false, ctrl, false);
            view.key(key);
            view.modifiers(false, false, false);
        };
        for (key, before, after) in [
            (Key::Backspace, "one two, |x", "one two|x"),
            (Key::Backspace, "one two |x", "one |x"),
            (Key::Backspace, "one|", "|"),
            (Key::Delete, "a| two, x", "a|, x"),
            (Key::Delete, "|한글 b", "| b"),
        ] {
            let at = before.find('|').map(|i| before[..i].encode_utf16().count()).unwrap();
            let text = before.replace('|', "");
            view.evaluate(&format!("i.value = {text:?}; i.focus(); i.setSelectionRange({at}, {at})")).unwrap();
            press(&mut view, key, true);
            assert_eq!(shown(&mut view, "i.value.slice(0, i.selectionStart) + '|' + i.value.slice(i.selectionStart)"), after);
            view.evaluate(&format!("h.innerHTML = '<p>z</p><p></p>'; h.lastChild.append(new Text({text:?})); h.focus(); getSelection().collapse(h.lastChild.firstChild, {at})")).unwrap();
            press(&mut view, key, true);
            assert_eq!(shown(&mut view, "h.lastChild.textContent.replaceAll('\\xa0', ' ')"), after.replace('|', ""));
        }
        // Across elements, not across blocks; a selection goes as ever.
        view.evaluate("h.innerHTML = '<p>z</p><p>a w<b>or</b>d</p>'; getSelection().collapse(h.lastChild, 3); said = []").unwrap();
        press(&mut view, Key::Backspace, true);
        assert_eq!(shown(&mut view, "h.lastChild.textContent + said"), "a\u{a0}beforeinput:deleteWordBackward,input:deleteWordBackward");
        view.evaluate("getSelection().setBaseAndExtent(h.lastChild.firstChild, 0, h.lastChild.firstChild, 1); said = []").unwrap();
        press(&mut view, Key::Backspace, true);
        assert_eq!(shown(&mut view, "said"), "beforeinput:deleteContentBackward,input:deleteContentBackward");
        view.evaluate("h.innerHTML = '<p>ab cd</p>'; getSelection().collapse(h.firstChild.firstChild, 5)").unwrap();
        press(&mut view, Key::Left, true);
        assert_eq!(shown(&mut view, "getSelection().focusOffset"), "3");
        view.evaluate("i.value = 'ab cd'; i.focus(); i.setSelectionRange(0, 0)").unwrap();
        press(&mut view, Key::Right, true);
        assert_eq!(shown(&mut view, "i.selectionStart"), "2");
        // The spaces around a word of its own element both stay.
        view.evaluate("h.innerHTML = '<p>ab <b>cd</b> ef</p>'; h.focus(); getSelection().collapse(h.querySelector('b').firstChild, 2)").unwrap();
        press(&mut view, Key::Backspace, true);
        assert_eq!(shown(&mut view, "h.innerText"), "ab\u{a0} ef");
        // A selection without text to copy is one, too.
        view.evaluate("h.innerHTML = '<p>ab <img></p>'; h.focus(); getSelection().setBaseAndExtent(h.firstChild, 1, h.firstChild, 2)").unwrap();
        press(&mut view, Key::Backspace, true);
        assert_eq!(shown(&mut view, "h.textContent.length + ' ' + !h.querySelector('img')"), "3 true");
        view.evaluate("i.type = 'password'; i.value = 'ab cd'; i.focus(); i.setSelectionRange(1, 5)").unwrap();
        press(&mut view, Key::Backspace, true);
        assert_eq!(shown(&mut view, "i.value"), "a");
        // The arrows of a number ask, too.
        view.evaluate("n.focus(); said = []").unwrap();
        press(&mut view, Key::Up, false);
        view.evaluate("n.onbeforeinput = (e) => e.preventDefault()").unwrap();
        press(&mut view, Key::Up, false);
        assert_eq!(shown(&mut view, "n.value + said.map((s) => s.split(':')[0])"), "6beforeinput,input,beforeinput");
    }

    /// E192: what `insertHTML` and a paste put where the caret (`|`) or the range (`[`, `]`) is.
    #[test]
    fn markup_is_inserted_at_the_caret() {
        let mut view = texts(
            "<div id=h contenteditable></div><script>window.ran = 0;\
             function put(html) { h.innerHTML = html; h.focus();\
               const w = document.createTreeWalker(h, 4), at = []; let n;\
               while (n = w.nextNode()) for (let i; (i = n.data.search(/[[\\]|]/)) >= 0;) { n.deleteData(i, 1); at.push([n, i]) }\
               const [a, b = a] = at; getSelection().setBaseAndExtent(...a, ...b) }</script>",
        );
        for (before, html, after) in [
            ("a|b", "x<b>y</b>", "ax<b>y|</b>b"),
            ("a[c]b", "<p>x</p>", "ax|b"),
            ("<p>a|b</p>", "<p>x</p><p>y</p>", "<p>ax</p><p>y|b</p>"),
            ("<p>a|b</p>", "<p>x</p>\n<ul><li>y</li></ul>\n", "<p>ax</p><ul><li>y|</li></ul><p>b</p>"),
            ("<p>a|</p><p>b</p>", "<h2>x</h2><p>y</p>", "<p>ax</p><p>y|</p><p>b</p>"),
            ("<p>|<br></p>", "<h2>x</h2>", "<h2>x|</h2>"),
            ("<p><b>a|b</b></p>", "<p>x</p><p>y</p>", "<p><b>a</b>x</p><p>y|<b>b</b></p>"),
            ("<ul><li>a|b</li></ul>", "<ul><li>x</li><li>y</li></ul>", "<ul><li>ax</li><li>y|b</li></ul>"),
            ("<ul><li>|<br></li></ul>", "<ol><li>x</li><li>y</li></ol>", "<ul><li>x</li><li>y|</li></ul>"),
            ("a|b", "x<p>y</p>z", "ax<p>y</p><div>z|b</div>"),
            ("a|b", "<table><tr><td>x</td></tr></table>", "a<table><tbody><tr><td>x|</td></tr></tbody></table>b"),
            ("a|", "<p>x</p><hr>", "ax<hr>|"),
            ("a[c]b", "", "a|b"),
        ] {
            view.evaluate(&format!("put({before:?}); document.execCommand('insertHTML', false, {html:?}); getSelection().getRangeAt(0).insertNode(new Text('|'))")).unwrap();
            assert_eq!(shown(&mut view, "h.innerHTML"), after, "{before} + {html}");
        }
        // No script in it runs, pasted or not, and a paste has no handlers either.
        let bad = "<p>x<img src=data:, onerror=ran++><script>ran++</script></p><a href=javascript:ran++>y</a>";
        view.evaluate("put('|'); document.execCommand('insertHTML', false, 'x<script>ran++<\\/script>')").unwrap();
        view.evaluate(&format!("put('|'); addEventListener('copy', (e) => {{ e.preventDefault(); e.clipboardData.setData('text/plain', 'xy'); e.clipboardData.setData('text/html', {bad:?}) }})")).unwrap();
        for key in [Key::C, Key::V] {
            view.advance(Duration::from_millis(16));
            view.modifiers(false, true, false);
            view.key(key);
            view.modifiers(false, false, false);
        }
        view.advance(Duration::from_millis(100));
        assert_eq!(shown(&mut view, "h.innerHTML + ran"), "<p>x<img src=\"data:,\"></p><div><a>y</a></div>0");
        // Where only text goes, only the text does.
        view.evaluate("h.contentEditable = 'plaintext-only'; put('|')").unwrap();
        view.advance(Duration::from_millis(16));
        view.modifiers(false, true, false);
        view.key(Key::V);
        view.modifiers(false, false, false);
        assert_eq!(shown(&mut view, "h.innerHTML"), "xy");
        view.evaluate("put('a|b'); document.execCommand('insertHTML', false, '<p>x <b>y</b></p><p>z</p>')").unwrap();
        assert_eq!(shown(&mut view, "h.innerHTML"), "ax y<br><br>zb");
    }

    #[test]
    fn selected_text_is_dragged_into_a_field() {
        let mut view = texts("<p id=a>one two</p><input id=b value=xy>");
        view.evaluate("getSelection().setBaseAndExtent(a.firstChild, 0, a.firstChild, 3)").unwrap();
        assert_eq!(
            moved(&mut view, (10.0, 10.0), (150.0, 50.0)),
            "a:dragstart:none:one b:drop:copy:one b:beforeinput:insertFromDrop:one b:input:insertFromDrop:one a:dragend:copy:"
        );
        let state = "[b.value, b.selectionStart, b.selectionEnd, document.activeElement.id, a.textContent].join()";
        assert_eq!(shown(&mut view, state), "xyone,2,5,b,one two");
        // In the field it moves, but not onto itself.
        assert_eq!(moved(&mut view, (30.0, 50.0), (35.0, 50.0)), "b:dragstart:none:one b:drop:move:one b:dragend:move:");
        assert_eq!(
            moved(&mut view, (30.0, 50.0), (1.0, 50.0)),
            "b:dragstart:none:one b:drop:move:one b:beforeinput:deleteByDrag:null b:input:deleteByDrag:null \
             b:beforeinput:insertFromDrop:one b:input:insertFromDrop:one b:dragend:move:"
        );
        assert_eq!(shown(&mut view, state), "onexy,0,3,b,one two");
        // A press that is no drag puts the caret there.
        assert_eq!(moved(&mut view, (10.0, 50.0), (10.0, 50.0)), "");
        assert_eq!(shown(&mut view, "b.selectionStart + ',' + b.selectionEnd"), "1,1");
        // The page may take the drop, or not have it.
        view.evaluate("b.setSelectionRange(0, 3); b.ondrop = (e) => e.preventDefault()").unwrap();
        moved(&mut view, (10.0, 50.0), (150.0, 50.0));
        assert_eq!(shown(&mut view, "b.value"), "onexy");
        view.evaluate("b.ondrop = null; b.readOnly = true").unwrap();
        moved(&mut view, (10.0, 50.0), (150.0, 50.0));
        assert_eq!(shown(&mut view, "b.value"), "onexy");
    }

    #[test]
    fn edited_text_is_dragged_about() {
        let mut view = texts("<div id=a contenteditable>one two</div><textarea id=b></textarea>");
        view.evaluate("a.focus(); getSelection().setBaseAndExtent(a.firstChild, 0, a.firstChild, 4)").unwrap();
        assert_eq!(
            moved(&mut view, (10.0, 10.0), (150.0, 10.0)),
            "a:dragstart:none:one  a:drop:move:one  a:beforeinput:deleteByDrag:null a:input:deleteByDrag:null \
             a:beforeinput:insertFromDrop:null a:input:insertFromDrop:null a:dragend:move:"
        );
        assert_eq!(shown(&mut view, "a.textContent.replace(/\\xa0/g, ' ') + '|' + getSelection()").replace('\u{a0}', " "), "twoone |one ");
        moved(&mut view, (40.0, 10.0), (50.0, 50.0));
        assert_eq!(shown(&mut view, "a.textContent + '|' + b.value").replace('\u{a0}', " "), "two|one ");
        // A press beside the text, or with Shift, selects anew.
        view.evaluate("a.focus(); getSelection().selectAllChildren(a)").unwrap();
        assert_eq!(moved(&mut view, (150.0, 10.0), (50.0, 50.0)), "");
        // Nothing goes in or out of a frame.
        let mut view = texts("<p id=a>one two</p><iframe id=b srcdoc='<body style=margin:0><input value=frame style=border:0>'></iframe>");
        view.evaluate("getSelection().selectAllChildren(a)").unwrap();
        assert_eq!(moved(&mut view, (10.0, 10.0), (20.0, 50.0)), "a:dragstart:none:one two a:dragend:none:");
        assert_eq!(moved(&mut view, (10.0, 50.0), (20.0, 10.0)), "");
        // A link gives its address.
        let mut view = texts("<a id=a href='http://x.test/'>link</a><input id=b>");
        moved(&mut view, (10.0, 10.0), (100.0, 50.0));
        assert_eq!(shown(&mut view, "b.value"), "http://x.test/");
    }

    #[test]
    fn a_slider_follows_the_mouse_and_the_keys() {
        let mut view = controls("<input type=range id=r step=10>");
        // The thumb is in the middle, at 58; a press on it moves nothing.
        view.mouse_move(Some((55.0, 8.0)));
        view.mouse_button(true);
        assert_eq!(said(&mut view), "");
        view.mouse_move(Some((88.0, 8.0)));
        view.mouse_move(Some((300.0, 90.0)));
        view.mouse_button(false);
        assert_eq!(said(&mut view), "input:80 input:100 change:100 click:");
        // One beside it does.
        view.click(28.0, 8.0);
        assert_eq!(said(&mut view), "input:20 change:20 click:20");
        for key in [Key::Right, Key::Down, Key::PageUp, Key::Home, Key::End] {
            view.key(key);
        }
        let keys = [30, 20, 30, 0, 100].map(|v| format!("input:{v} change:{v}")).join(" ");
        assert_eq!(said(&mut view), keys);
        assert_eq!(shown(&mut view, "scrollY"), "0");
        view.evaluate("r.disabled = true").unwrap();
        view.click(28.0, 8.0);
        assert_eq!(shown(&mut view, "r.value"), "100");
    }

    #[test]
    fn sliders_go_the_way_of_the_text() {
        let mut view = controls(
            "<input type=range id=r dir=rtl><input type=range id=v style='position:absolute; left:150px; top:0; \
             width:16px; height:66px; writing-mode:vertical-lr; direction:rtl'>",
        );
        view.click(28.0, 8.0);
        assert_eq!(said(&mut view), "input:80 change:80 click:80");
        view.key(Key::Left);
        assert_eq!(said(&mut view), "input:81 change:81");
        view.mouse_move(Some((158.0, 33.0)));
        view.mouse_button(true);
        view.mouse_move(Some((190.0, 33.0)));
        assert_eq!(said(&mut view), "");
        view.mouse_move(Some((158.0, 8.0)));
        view.mouse_button(false);
        assert_eq!(said(&mut view), "input:100 change:100 click:100");
        let shot = view.screenshot();
        let blue = |x, y| shot.pixel(x, y).is_some_and(|c| c.blue() > 200 && c.red() < 100);
        // The filled part is where the text begins.
        assert!(blue(110, 8) && !blue(10, 8) && blue(158, 55));
    }

    #[test]
    fn a_finger_moves_a_slider_and_scrolls_past_it() {
        let mut view = controls("<input type=range id=r>");
        for ((x, y), scrolls) in [((108.0, 8.0), "false"), ((58.0, -40.0), "true")] {
            view.touch(1, TouchPhase::Down, 58.0, 8.0);
            view.touch(1, TouchPhase::Move, x, y);
            view.touch(1, TouchPhase::Up, x, y);
            assert_eq!(shown(&mut view, "r.value"), "100");
            assert_eq!(shown(&mut view, "scrollY > 0"), scrolls);
        }
        view.evaluate("scrollTo(0, 0); r.value = 50; said = []").unwrap();
        view.advance(Duration::from_millis(16));
        view.touch(1, TouchPhase::Down, 58.0, 8.0);
        view.touch(1, TouchPhase::Move, 108.0, 8.0);
        view.touch(1, TouchPhase::Cancel, 108.0, 8.0);
        assert_eq!(said(&mut view), "input:100 change:100");
    }

    #[test]
    fn the_areas_of_an_image_are_links() {
        let mut view = controls(
            "<img usemap='#m' width=100 height=50 style='display:block' src=x.png><map name=m>\
             <area id=c shape=circle coords='20,20,10' href='#c'><area id=p shape=poly coords='50,0,100,0,100,50' href='#p'></map>",
        );
        for (x, y, id, hash) in [(20.0, 25.0, "c", "#c"), (90.0, 20.0, "p", "#p"), (55.0, 40.0, "", "#p")] {
            assert_eq!(shown(&mut view, &format!("document.elementFromPoint({x}, {y}).id")), id);
            view.click(x, y);
            assert_eq!(said(&mut view), format!("click:{id}"));
            assert_eq!(shown(&mut view, "location.hash"), hash);
        }
    }
}
