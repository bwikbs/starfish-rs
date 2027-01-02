//! E104-M5: what `starfish_js` is to this crate in a build without the `js`
//! feature — the embedder-facing types (the same shapes as in
//! `crates/js/src/lib.rs`) and a script session that cannot exist. Each
//! module that names `starfish_js::…` aliases this one under that name, so
//! the code that talks to a session compiles unchanged: `Page::session` is
//! always `None`, no `<script>` and no handler runs, every dispatch reports
//! "nothing prevented, nothing changed".
#![allow(dead_code)] // fields a session would fill or read
// shortcut: the types are written twice (here and in `starfish_js`) and the
// CI minimal-build job is what keeps them in step; move them to a crate both
// sides depend on when a third user appears.

use std::cell::{Ref, RefCell, RefMut};
use std::rc::Rc;

use starfish_dom::{Document, NodeId};
use starfish_net::Url;

#[derive(Debug, Clone)]
pub struct ConsoleMessage {
    pub level: ConsoleLevel,
    pub text: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConsoleLevel {
    Log,
    Info,
    Warn,
    Error,
    Debug,
}

#[derive(Debug, Clone)]
pub struct ScriptError {
    pub message: String,
    pub src: Option<String>,
}

/// Never made in this build (only a script asks the embedder for something);
/// a window shell still matches on it.
#[derive(Debug, Clone, PartialEq)]
pub enum HostRequest {
    Navigate(Url, Option<starfish_net::csp::Asker>, bool),
    Reload,
    HistoryGo(i32),
    Submit(NodeId),
    Focus(Option<NodeId>),
    Focused(Option<NodeId>), // E108-M5
    Picker(NodeId), // E195-M2
    PushState { url: Url, replace: bool, id: u32, jump: bool },
    ManualScroll(bool),
    Scroll(f32, f32),
    Written,
}

/// No script loads a frame in this build: a page's list of these is empty
/// and every `<iframe>` is loaded by the render side.
#[derive(Clone)]
pub struct FrameSnapshot {
    pub element: NodeId,
    pub url: Url,
    pub doc: Document,
    pub frames: Vec<FrameSnapshot>,
    pub asker: Option<starfish_net::csp::Asker>,
    pub live: Option<Rc<RefCell<Document>>>,
    pub fonts: Option<Rc<dyn starfish_layout::TextMeasurer>>,
}

#[derive(Debug, Default)]
pub struct EventOutcome {
    pub default_prevented: bool,
    pub console: Vec<ConsoleMessage>,
    pub errors: Vec<ScriptError>,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct EventInit<'a> {
    pub strings: &'a [(&'a str, &'a str)],
    pub numbers: &'a [(&'a str, f64)],
    pub no_bubble: bool,
}

/// What loading produces: nothing ran.
#[derive(Default)]
pub struct ScriptOutcome {
    pub console: Vec<ConsoleMessage>,
    pub errors: Vec<ScriptError>,
    pub animations: ScriptAnimations,
    pub frames: Vec<FrameSnapshot>,
    pub scroll: (f32, f32), // E108-M6
}

/// `element.animate()` needs a script: always empty.
#[derive(Default)]
pub struct ScriptAnimations;

impl ScriptAnimations {
    pub fn overrides(&self, _at_seconds: f32) -> starfish_style::AnimationOverrides {
        Default::default()
    }

    pub fn shown_at(&self) -> f32 {
        0.0
    }

    pub fn css(&self) -> bool {
        false
    }
}

/// The clipboard a window shell hands the page (text selection copies to it
/// without a script).
pub trait Clipboard {
    fn get(&self) -> String;
    fn set(&self, text: &str);
    /// E191-M2: the `text/html` that was set with `text`, which the clipboard has ("": none).
    fn html(&self, _text: &str) -> String {
        String::new()
    }
    fn set_html(&self, text: &str, _html: &str) {
        self.set(text);
    }
}

#[derive(Default)]
pub struct MemoryClipboard(RefCell<(String, String)>);

impl Clipboard for MemoryClipboard {
    fn get(&self) -> String {
        self.0.borrow().0.clone()
    }

    fn set(&self, text: &str) {
        self.set_html(text, "");
    }

    fn html(&self, _text: &str) -> String {
        self.0.borrow().1.clone()
    }

    fn set_html(&self, text: &str, html: &str) {
        *self.0.borrow_mut() = (text.to_string(), html.to_string());
    }
}

/// Uninhabited: there is no script context, so `Option<ScriptSession>` is
/// `None` and the methods below are never entered.
pub enum ScriptSession {}

type Xy = (f64, f64);

impl ScriptSession {
    pub fn document(&self) -> Ref<'_, Document> {
        match *self {}
    }

    pub fn document_mut(&self) -> RefMut<'_, Document> {
        match *self {}
    }

    pub fn frames(&self) -> Vec<FrameSnapshot> {
        match *self {}
    }

    pub fn frames_since(&self, _seen: u64) -> Option<(u64, Vec<FrameSnapshot>)> {
        match *self {}
    }

    pub fn animation_overrides(&self, _at: f32) -> starfish_style::AnimationOverrides {
        match *self {}
    }

    pub fn animation_changes(&self) -> u64 {
        match *self {}
    }

    pub fn animations_moving(&self, _: f32, _: f32) -> Vec<(starfish_dom::NodeId, bool)> {
        match *self {}
    }

    pub fn has_animations(&self) -> bool {
        match *self {}
    }

    pub fn style_change(&mut self) {
        match *self {}
    }

    pub fn set_clipboard(&mut self, _clipboard: Rc<dyn Clipboard>) {
        match *self {}
    }

    pub fn take_requests(&mut self) -> Vec<HostRequest> {
        match *self {}
    }

    pub fn set_view(&mut self, _: starfish_style::Viewport, _: (f32, f32), _: Option<f32>) -> EventOutcome {
        match *self {}
    }

    pub fn set_zoom(&mut self, _: f32, _: (f32, f32)) -> EventOutcome {
        match *self {}
    }

    pub fn scroll_ended(&mut self, _: &[NodeId], _: Option<NodeId>, _: bool) -> EventOutcome {
        match *self {}
    }

    pub fn hold_page(&mut self) -> EventOutcome {
        match *self {}
    }

    pub fn window_scroll(&self) -> Option<(f32, f32)> {
        match *self {}
    }

    pub fn move_focus(&mut self, _: Option<NodeId>, _: Option<NodeId>) -> EventOutcome {
        match *self {}
    }

    pub fn set_pointer(&mut self, _: starfish_dom::Pointer, _: bool) {
        match *self {}
    }

    pub fn captor(&mut self, _: &[NodeId], _: bool) -> (Option<NodeId>, EventOutcome) {
        match *self {}
    }

    pub fn drop_pointer(&mut self, _: &[NodeId]) {
        match *self {}
    }

    pub fn dispatch_touch_event_in_frame(
        &mut self,
        _: &[NodeId],
        _: NodeId,
        _: &str,
        _: &[starfish_dom::TouchPoint],
        _: bool,
    ) -> EventOutcome {
        match *self {}
    }

    pub fn set_related(&mut self, _: Option<NodeId>) {
        match *self {}
    }

    pub fn set_modifiers(&mut self, _: [bool; 3]) {
        match *self {}
    }

    pub fn dispatch_event_init(&mut self, _: NodeId, _: &str, _: EventInit<'_>) -> EventOutcome {
        match *self {}
    }

    pub fn advance(&mut self, _ms: f64) -> EventOutcome {
        match *self {}
    }

    pub fn leave(&mut self) -> EventOutcome {
        match *self {}
    }

    pub fn traverse(&mut self, _url: &Url, _id: Option<u32>, _new: bool) -> EventOutcome {
        match *self {}
    }

    pub fn dispatch_event_with(&mut self, _: NodeId, _: &str, _: &[(&str, &str)]) -> EventOutcome {
        match *self {}
    }

    pub fn dispatch_event_in_frame(
        &mut self,
        _path: &[NodeId],
        _target: NodeId,
        _event_type: &str,
        _init: EventInit<'_>,
    ) -> EventOutcome {
        match *self {}
    }

    #[allow(clippy::too_many_arguments)]
    pub fn dispatch_mouse_event_in_frame(
        &mut self,
        _path: &[NodeId],
        _target: NodeId,
        _event_type: &str,
        _at: (Xy, Xy),
        _button: i16,
        _buttons: u16,
        _detail: i32,
    ) -> EventOutcome {
        match *self {}
    }

    pub fn dispatch_wheel_event_in_frame(&mut self, _path: &[NodeId], _target: NodeId, _at: (Xy, Xy), _delta: Xy) -> EventOutcome {
        match *self {}
    }

    pub fn dispatch_drag_event_in_frame(
        &mut self,
        _path: &[NodeId],
        _target: NodeId,
        _ty: &str,
        _at: (Xy, Xy),
        _related: Option<NodeId>,
        _text: (&str, bool),
    ) -> (EventOutcome, bool) {
        match *self {}
    }

    pub fn dragged_text(&self) -> Option<(String, bool)> {
        match *self {}
    }

    pub fn dispatch_clipboard_event(
        &mut self,
        _target: NodeId,
        _ty: &str,
        _data: (&str, &str),
    ) -> (EventOutcome, Option<(String, String)>) {
        match *self {}
    }

    pub fn asker(&self) -> Option<starfish_net::csp::Asker> {
        match *self {}
    }

    pub fn run_url(
        &mut self,
        _url: &Url,
        _asker: Option<&starfish_net::csp::Asker>,
    ) -> EventOutcome {
        match *self {}
    }

    pub fn navigate_frame(
        &mut self,
        _path: &[NodeId],
        _url: &Url,
        _post: Option<(String, Vec<u8>)>,
        _asker: Option<&starfish_net::csp::Asker>,
    ) -> EventOutcome {
        match *self {}
    }
}

// E104-M2's report of what a session holds.
impl starfish_dom::MemoryReport for ScriptSession {
    fn bytes(&self) -> Vec<(&'static str, usize)> {
        match *self {}
    }
}

#[cfg(test)]
mod tests {
    use crate::{LocalLoader, MediaPrefs, Page};

    #[test]
    fn no_script_runs_and_noscript_shows() {
        let base = starfish_net::Url::parse("http://example.com/").unwrap();
        let render = |html: &str| {
            let loader = std::rc::Rc::new(LocalLoader);
            let mut page = Page::load_live(html, &base, 100.0, loader, MediaPrefs::default());
            let target = page.doc.root();
            assert_eq!(page.dispatch_event(target, "click"), (false, false));
            page.render(100.0, 0.0).0
        };
        let css = "<style>body { margin: 0 } div { height: 20px; background: lime }</style>";
        let shown = render(&format!("{css}<noscript><div></div></noscript>"));
        let plain = render(&format!("{css}<div></div>"));
        assert!(shown.data() == plain.data());
        let script = "<script>document.querySelector('div').remove()</script>";
        assert!(render(&format!("{css}<div></div>{script}")).data() == plain.data());
        let hidden = render(&format!("{css}<style>noscript {{ display: none }}</style><noscript><div></div></noscript>"));
        assert!(hidden.data() != plain.data());
    }
}
