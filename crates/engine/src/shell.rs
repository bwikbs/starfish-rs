//! The window shell without the window (E80-M3): a state machine fed one
//! `Input` per frame, which returns the pixels to show.
//!
//! The page is rendered once per window width into a full-height `Pixmap`; the
//! window shows the slice at the current scroll offset. E96-M3: only the rows
//! around that slice are rasterised (`band_around`); scrolling past them
//! rasterises the rows around the new offset from the same render.

use std::ops::Range;

use starfish_net::csp::Asker; // E143-M9
use starfish_paint::{
    CaretMove, HostRequest, Interaction, NodeId, PageInfo, Pixmap, Pointer, PointerType, Rect, Submission,
    TouchAction, TouchPoint, Url,
};

// E101-M5: the `<select>` popup and the composition events.
#[path = "popup.rs"]
pub mod popup;
pub use popup::Composition;
#[path = "touch.rs"]
mod touch; // E177-M2
#[path = "drag.rs"]
mod drag; // E179-M2
#[path = "zoom.rs"]
mod zoom; // E185
pub use zoom::Zoom;
pub use touch::{Touch, TouchPhase};
use starfish_paint::SelectOption;

/// Pixels scrolled per arrow-key press / wheel notch.
const LINE: f32 = 40.0;

/// Documents scripts may load in a row without any user input in between.
// shortcut: a fixed budget, so a redirect loop stops but so does a page that
// legitimately chains more script navigations than this unattended; rate-limit
// by time instead when that matters.
const REDIRECTS: u32 = 20;

/// Clamp a scroll offset to `[0, page_h - win_h]`.
pub fn clamp_scroll(y: f32, page_h: u32, win_h: usize) -> f32 {
    y.clamp(0.0, (page_h as f32 - win_h as f32).max(0.0))
}

/// E96-M3: the page rows to rasterise for a `win_h`-row viewport at `scroll`:
/// it plus half a window above and below, so short scrolls need no raster.
pub fn band_around(scroll: f32, win_h: usize) -> Range<u32> {
    let (top, m) = (scroll.max(0.0) as u32, (win_h / 2) as u32);
    top.saturating_sub(m)..top.saturating_add(win_h as u32 + m)
}

/// E96-M3: whether the rasterised `band` holds every row `blit` shows for a
/// `win_h`-row viewport at `scroll` on a `page_h`-row page.
pub fn band_covers(band: &Range<u32>, scroll: f32, win_h: usize, page_h: u32) -> bool {
    let top = scroll as u32;
    band.start <= top && top.saturating_add(win_h as u32).min(page_h) <= band.end
}

/// Fill `buf` (0RGB, `w`×`h`) with the slice of `page` starting at row
/// `scroll_y`, composited over white. Area outside the page stays white.
pub fn blit(page: &Pixmap, scroll_y: usize, w: usize, h: usize, buf: &mut Vec<u32>) {
    buf.clear();
    buf.resize(w * h, 0x00FF_FFFF);
    let pw = page.width() as usize;
    let rows = h.min((page.height() as usize).saturating_sub(scroll_y));
    for row in 0..rows {
        let src = &page.pixels()[(scroll_y + row) * pw..][..pw];
        for (d, s) in buf[row * w..][..w.min(pw)].iter_mut().zip(src) {
            // Premultiplied source over white: c + (255 - a).
            let inv = 255 - s.alpha() as u32;
            *d = (s.red() as u32 + inv) << 16
                | (s.green() as u32 + inv) << 8
                | (s.blue() as u32 + inv);
        }
    }
}

/// Overlay scrollbar thumb `(x, y, w, h)` in window pixels; `None` when the
/// page fits the window.
pub fn thumb_rect(
    scroll: f32,
    page_h: u32,
    win_w: usize,
    win_h: usize,
) -> Option<(usize, usize, usize, usize)> {
    let page_h = page_h as usize;
    if page_h <= win_h {
        return None;
    }
    let w = win_w.min(8);
    let h = (win_h * win_h / page_h).max(24).min(win_h);
    let t = (scroll / (page_h - win_h) as f32).clamp(0.0, 1.0);
    let y = (t * (win_h - h) as f32).round() as usize;
    Some((win_w - w, y, w, h))
}

/// The link under page-space point (`x`, `y`), if any.
pub fn link_at(links: &[(Rect, Url)], x: f32, y: f32) -> Option<&Url> {
    links
        .iter()
        .find(|(r, _)| x >= r.x && x < r.x + r.width && y >= r.y && y < r.y + r.height)
        .map(|(_, u)| u)
}

/// The innermost element under page-space point (`x`, `y`), if any: `hit` is
/// in tree order, so the last containing box wins.
pub fn node_at(hit: &[(Rect, NodeId)], x: f32, y: f32) -> Option<NodeId> {
    hit.iter().rfind(|(r, _)| holds(r, x, y)).map(|&(_, n)| n)
}

fn holds(r: &Rect, x: f32, y: f32) -> bool {
    x >= r.x && x < r.x + r.width && y >= r.y && y < r.y + r.height
}

/// E156-M3: [`node_at`], or the shape of an SVG painted over that.
fn over<D: Doc>(doc: &D, info: &PageInfo, x: f32, y: f32) -> Option<NodeId> {
    let below = info.hit.iter().rposition(|(r, _)| holds(r, x, y));
    let from = below.map_or(0, |i| i + 1);
    let svgs = info.svgs.iter().rev().take_while(|s| s.0 >= from);
    let shape = svgs.filter(|s| holds(&s.1, x, y)).find_map(|s| doc.shape_at(s.2, (x, y)));
    shape.or_else(|| {
        let n = info.hit[below?].1;
        Some(doc.area_at(n, (x, y)).unwrap_or(n)) // E178-M2
    })
}

/// Page-space y of the fragment target: the first anchor named `fragment`,
/// else the top of the page for an empty fragment or `top`; `None` if unknown.
// shortcut: the fragment is matched as written (no percent-decoding); decode
// it when non-ASCII anchor links matter.
pub fn anchor_y(anchors: &[(String, f32)], fragment: &str) -> Option<f32> {
    anchors
        .iter()
        .find(|(name, _)| name == fragment)
        .map(|&(_, y)| y)
        .or((fragment.is_empty() || fragment == "top").then_some(0.0))
}

/// True when `a` and `b` differ at most by fragment.
pub fn same_document(a: &Url, b: &Url) -> bool {
    let (mut a, mut b) = (a.clone(), b.clone());
    a.set_fragment(None);
    b.set_fragment(None);
    a == b
}

/// Scroll offset that puts the thumb's top at `mouse_y - grab_offset` (the
/// inverse of `thumb_rect`'s mapping), clamped to the scroll range.
pub fn drag_scroll(mouse_y: f32, grab_offset: f32, page_h: u32, win_h: usize) -> f32 {
    let Some((_, _, _, th)) = thumb_rect(0.0, page_h, 0, win_h) else {
        return 0.0;
    };
    // max(1): a thumb filling the window has no track to divide by.
    let track = (win_h - th).max(1) as f32;
    (mouse_y - grab_offset).clamp(0.0, track) * (page_h as usize - win_h) as f32 / track
}

/// Scroll offset that brings a box at page-space `rect_y`, `rect_h` tall, into
/// the window: unchanged when it is fully visible, top-aligned when it starts
/// above (or is taller than the window), bottom-aligned when it ends below.
pub fn scroll_into_view(scroll: f32, rect_y: f32, rect_h: f32, win_h: usize) -> f32 {
    let bottom = rect_y + rect_h - win_h as f32;
    if rect_y < scroll {
        rect_y
    } else if bottom > scroll {
        bottom.min(rect_y)
    } else {
        scroll
    }
}

/// The first box of `node` in `hit`, if it was rendered.
/// Outline the window-space rect (which may be partly off-screen) with a 2px
/// ring just outside it.
pub fn draw_ring(buf: &mut [u32], w: usize, h: usize, r: Rect) {
    let (x0, y0) = (r.x.floor() as i64 - 2, r.y.floor() as i64 - 2);
    let (x1, y1) = (
        (r.x + r.width).ceil() as i64 + 2,
        (r.y + r.height).ceil() as i64 + 2,
    );
    for y in y0.max(0)..y1.min(h as i64) {
        for x in x0.max(0)..x1.min(w as i64) {
            if x < x0 + 2 || x >= x1 - 2 || y < y0 + 2 || y >= y1 - 2 {
                buf[y as usize * w + x as usize] = 0x0000_66CC;
            }
        }
    }
}

/// Whether the caret shows `t` seconds into its blink: 0.5s on, 0.5s off.
pub fn caret_on(t: f32) -> bool {
    t % 1.0 < 0.5
}

/// Draw the text caret: invert the pixels of the window-space rect (which may
/// be partly off-screen), at least 1px wide.
// shortcut: inverted, so it shows on light and dark pages but hardly on
// mid-grey; use the control's `caret-color` / text colour once `PageInfo`
// carries it.
pub fn draw_caret(buf: &mut [u32], w: usize, h: usize, r: Rect) {
    let x0 = r.x.floor() as i64;
    let x1 = ((r.x + r.width).ceil() as i64).max(x0 + 1);
    let (y0, y1) = (r.y.floor() as i64, (r.y + r.height).ceil() as i64);
    for y in y0.max(0)..y1.min(h as i64) {
        for x in x0.max(0)..x1.min(w as i64) {
            buf[y as usize * w + x as usize] ^= 0x00FF_FFFF;
        }
    }
}

fn box_of(hit: &[(Rect, NodeId)], node: NodeId) -> Option<Rect> {
    hit.iter().find(|(_, n)| *n == node).map(|&(r, _)| r)
}

/// The URL of the link element `node`, if it is one.
// shortcut: matched by geometry (the first link rect overlapping the node's
// first box), so a focusable non-link wrapping a link counts as that link;
// have `PageInfo::links` carry the element when that matters.
pub fn link_of(info: &PageInfo, node: NodeId) -> Option<&Url> {
    let b = box_of(&info.hit, node)?;
    info.links
        .iter()
        .find(|(r, _)| {
            r.x < b.x + b.width
                && b.x < r.x + r.width
                && r.y < b.y + b.height
                && b.y < r.y + r.height
        })
        .map(|(_, u)| u)
}

/// The request to make when `node` submits its form, of what it holds after its cancelable
/// `submit` event. `None` when nothing is submitted or the event was cancelled.
/// E153-M9: "submit" at a button has the page's scripts check, tell and submit (or reset) its form.
fn submit<D: Doc>(doc: &mut D, node: NodeId, enter: bool, mutated: &mut bool) -> Option<Submission> {
    if !doc.submits(node, enter) {
        return None;
    }
    let (prevented, changed) = doc.event(node, "submit");
    *mutated |= changed;
    (!prevented).then(|| doc.form_request(node)).flatten()
}

/// What the shell needs from a loaded document.
pub trait Doc {
    /// Paint for a viewport width at a number of seconds since the load.
    /// E96-M3: only the pixel `rows` need to be right (a page-sized pixmap).
    fn render(&self, width: f32, seconds: f32, rows: Range<u32>) -> (Pixmap, PageInfo);
    /// E92-M4: `render`, or `None` when it would give the frame the shell
    /// already has (keep that one).
    fn render_changed(
        &self,
        width: f32,
        seconds: f32,
        rows: Range<u32>,
    ) -> Option<(Pixmap, PageInfo)> {
        Some(self.render(width, seconds, rows))
    }
    /// E103-M5: `render_changed` onto `have`, the pixmap the document
    /// returned last (untouched): it may repaint only the rows that differ.
    fn render_changed_into(
        &self,
        width: f32,
        seconds: f32,
        rows: Range<u32>,
        have: &mut Pixmap,
    ) -> Option<PageInfo> {
        let (page, info) = self.render_changed(width, seconds, rows)?;
        *have = page;
        Some(info)
    }
    /// E139-M16: a script's animation or a transition moves the page without a
    /// change of the document, also when the last render showed none of it yet.
    fn animating(&self, _seconds: f32) -> bool {
        false
    }
    /// E96-M3: the last render with other `rows` right, without restyling;
    /// `None` when that render's pixmap has every row right already.
    fn raster(&self, _rows: Range<u32>) -> Option<Pixmap> {
        None
    }
    /// Returns whether a re-render can look different.
    fn set_interaction(&mut self, i: Interaction) -> bool;
    fn focusable_ancestor(&self, node: NodeId) -> Option<NodeId>;
    fn fragment_target(&self, fragment: &str) -> Option<NodeId>;
    /// The element Tab (Shift+Tab when `reverse`) moves focus to from `current`.
    fn next_focusable(&self, current: Option<NodeId>, reverse: bool) -> Option<NodeId>;
    /// Fire a `ty` event (e.g. `click`) at `node`'s script handlers. Returns
    /// (default prevented, the document changed).
    fn event(&mut self, node: NodeId, ty: &str) -> (bool, bool) {
        self.event_with(node, ty, &[])
    }
    /// `event` with extra string fields on the event object (`key`…).
    fn event_with(&mut self, node: NodeId, ty: &str, init: &[(&str, &str)]) -> (bool, bool);
    /// E153-M3: whether Space clicks `node`, as it does buttons and checkboxes.
    fn takes_space(&self, _node: NodeId) -> bool {
        false
    }
    /// E153-M3: the control a click on `node`, in its label, goes on to.
    fn labeled(&self, _node: NodeId) -> Option<NodeId> {
        None
    }
    /// E153-M3: whether the last render shows `node` (else it cannot have the focus).
    fn shows(&self, _node: NodeId) -> bool {
        true
    }
    /// E157-M7: whether `node` has the focus and cannot keep it.
    fn loses_focus(&self, _node: NodeId) -> bool {
        false
    }
    /// The checkbox / radio `activate(node)` acts on, if any.
    fn activation_target(&self, node: NodeId) -> Option<NodeId>;
    /// `Some(multi_line)` when `node` is an editable text control.
    fn text_control(&self, node: NodeId) -> Option<bool>;
    /// The default action of an uncancelled click on `node` (toggle a
    /// checkbox…). Returns whether the document changed.
    fn activate(&mut self, node: NodeId) -> bool;
    /// E108-M5: `activate` before the click event is fired; the checkedness
    /// it changed, `None` when nothing changed.
    fn pre_activate(&mut self, node: NodeId) -> Option<Vec<(NodeId, bool)>>;
    /// E108-M5: the `<body>`, which takes the keys when nothing has the focus.
    fn body(&self) -> Option<NodeId> {
        None
    }
    /// E108-M5: undo `pre_activate(node)` after a cancelled click.
    fn undo_activation(&mut self, node: NodeId, before: &[(NodeId, bool)]);
    /// Type `text` into `node`. False when it is not an editable text control.
    fn insert_text(&mut self, node: NodeId, text: &str) -> bool;
    /// Backspace in `node`. False when it is not an editable text control or
    /// has nothing to delete.
    fn delete_backward(&mut self, node: NodeId) -> bool;
    /// Delete in `node`: like `delete_backward`, after the caret.
    fn delete_forward(&mut self, node: NodeId) -> bool;
    /// E193: whether something is selected in `node` (else there is a caret).
    fn has_selection(&self, _node: NodeId) -> bool {
        false
    }
    /// E193: the same, to the start (`forward`: the end) of a word.
    fn delete_word(&mut self, _node: NodeId, _forward: bool) -> bool {
        false
    }
    /// Move the caret of the text control `node`. Returns whether it moved.
    /// E114-M4: at a radio, the arrow key (`Left` / `Right`) moves to the
    /// next radio of its group and clicks it; the radio asks for the focus
    /// through `take_requests` (`HostRequest::Focus`).
    fn move_caret(&mut self, node: NodeId, to: CaretMove) -> bool;
    /// Put the caret of the text control `node` at the character boundary
    /// nearest a page-space point. Only works for the control that was
    /// focused in the last render. Returns whether it moved.
    fn place_caret(&mut self, node: NodeId, page: (f32, f32)) -> bool;
    /// E105-M4: the Ctrl, Shift and Alt keys held during the events to come.
    fn set_modifiers(&mut self, _held: [bool; 3]) {}
    /// E197-M1: the same, from the column `x` on: the points and boxes of the document
    /// are those in the window from then on.
    fn scroll_x(&mut self, _x: f32) -> bool {
        false
    }
    /// E108-M8: the window shows the page from `y` on. Returns whether the page
    /// has to be rendered again for that.
    fn scroll_to(&mut self, _y: f32) -> bool {
        false
    }
    /// E105-M3b: the window is `size` big and scrolled by `scroll_y` over a
    /// page `page_height` high (`None`: not painted yet). Returns whether a
    /// re-render can look different.
    fn set_view(&mut self, _size: (f32, f32), _scroll_y: f32, _page_height: Option<f32>) -> bool {
        false
    }
    /// E185: tell the page of its visual viewport. Returns whether the document changed.
    fn set_zoom(&mut self, _zoom: Zoom) -> bool {
        false
    }
    /// Let `seconds` of real time pass for the page's scripts. Returns
    /// whether the document changed.
    fn advance(&mut self, seconds: f32) -> bool;
    /// What scripts asked the shell to do since the last call.
    fn take_requests(&mut self) -> Vec<HostRequest>;
    /// The request to make when `node` (a clicked submit button, or a text
    /// input in which Enter was pressed) submits its form.
    fn form_request(&self, node: NodeId) -> Option<Submission>;
    /// E153-M9: whether a click on `node` submits its form (to a dialog too) or resets it, or
    /// `enter` typed in it.
    fn submits(&self, node: NodeId, _enter: bool) -> bool {
        self.form_request(node).is_some()
    }
    /// The user went back / forward to the same-document history entry `url`
    /// whose state object is `id`: fires `popstate` (and `hashchange`).
    /// E153-M4: or, when `new`, followed a link to a fragment, which makes one.
    /// Returns (unused, the document changed).
    fn traverse(&mut self, url: &Url, id: Option<u32>, new: bool) -> (bool, bool);
    /// E233-M3: another document takes its place: tell its scripts.
    fn leave(&mut self) {}
    /// Fire a mouse event `ty` at `node` with the pointer's window position
    /// and the page scroll offset. Returns like `event`.
    fn mouse(&mut self, node: NodeId, ty: &str, client: (f32, f32), scroll_y: f32) -> (bool, bool);
    /// E190-M3: `pointerrawupdate` at `node`, before its `mousemove`. Returns (a
    /// listener heard it, the document changed).
    fn raw_update(&mut self, _node: NodeId, _client: (f32, f32), _scroll_y: f32) -> (bool, bool) {
        (false, false)
    }
    /// E177-M4: `mouse` with another button than the main one (`MouseEvent.button`).
    fn mouse_button(&mut self, node: NodeId, ty: &str, _button: i16, client: (f32, f32), scroll_y: f32) -> (bool, bool) {
        self.mouse(node, ty, client, scroll_y)
    }
    /// E157-M7: the events of the pointer going from one element to another, each
    /// with what it is in (`chain`). Returns whether the document changed.
    fn pointer_moved(&mut self, left: &[NodeId], entered: &[NodeId], client: (f32, f32), scroll_y: f32) -> bool;
    /// E177-M1: `node` and what it is in, from the inside out.
    fn chain(&self, node: NodeId) -> Vec<NodeId> {
        vec![node]
    }
    /// E197-M2: whether `node` is in `scroller`, and not just painted over it.
    fn within(&self, _node: NodeId, _scroller: NodeId) -> bool {
        true
    }
    /// E177-M1: the events from now on are those of `pointer`; `pointer_only`: the page
    /// cancelled its `pointerdown`.
    fn set_pointer(&mut self, _pointer: Pointer, _pointer_only: bool) {}
    /// E177-M1: the element of the document `node` is in that captured the pointer.
    /// `settle`: an event of it comes next, so captures begin and end now.
    fn captor(&mut self, _node: NodeId, _settle: bool) -> Option<NodeId> {
        None
    }
    /// E177-M1: the pointer is no more, for the document `node` is in.
    fn drop_pointer(&mut self, _node: NodeId) {}
    /// E177-M2: what a finger on `node` may do.
    fn touch_action(&self, _node: NodeId) -> TouchAction {
        TouchAction::AUTO
    }
    /// E177-M3: a touch event at `target` with the `touches`. Returns like `event`.
    fn touch(&mut self, _target: NodeId, _ty: &str, _touches: &[TouchPoint], _scroll_y: f32, _cancelable: bool) -> (bool, bool) {
        (false, false)
    }
    /// E157-M7: the events of the focus going from `old` to `new`, which has it.
    /// Returns as `pointer_moved`.
    fn focus_moved(&mut self, old: Option<NodeId>, new: Option<NodeId>) -> bool;
    /// E108-M5: whether `node` is in the document.
    fn connected(&self, _node: NodeId) -> bool {
        true
    }
    /// E108-M5: a `wheel` event at `node`, the wheel turned by `by` px.
    /// Returns like `event`.
    fn wheel(&mut self, _node: NodeId, _client: (f32, f32), _scroll_y: f32, _by: (f32, f32)) -> (bool, bool) {
        (false, false)
    }
    /// Scroll the scroll container `node`, clamped. Returns whether its
    /// offset changed.
    fn scroll_by(&mut self, node: NodeId, dx: f32, dy: f32) -> bool;
    /// E178-M2: the `<area>` of the image map of `img` at a point of the page.
    fn area_at(&self, _img: NodeId, _page: (f32, f32)) -> Option<NodeId> {
        None
    }
    /// E178-M2: where the `<area>` that `node` is leads, and the document that is in.
    fn area_link(&self, _node: NodeId) -> Option<(Url, Option<Asker>)> {
        None
    }
    /// E178-M1: the value of `node`, if that is a slider the user may move.
    fn slider(&self, _node: NodeId) -> Option<String> {
        None
    }
    /// E178-M1: move the thumb of the slider to a point of the page (`press`: there, if
    /// it is not under it already). Returns whether the value changed.
    fn slide(&mut self, _node: NodeId, _page: (f32, f32), _press: bool) -> bool {
        false
    }
    /// E178-M1: a key at a slider; `None`: it is none, or the key is not for it.
    fn slide_by_key(&mut self, _node: NodeId, _key: &str) -> Option<bool> {
        None
    }
    /// E177-M2: the user is done scrolling `node` (E226-M3: `None`: the window); `onward`: by
    /// keys, which do not snap back.
    fn scroll_ended(&mut self, _node: Option<NodeId>, _onward: bool) {}
    /// E226-M3: a finger scrolls the window, until `scroll_ended`.
    fn hold_page(&mut self) {}
    /// E179-M2: `Page::drag_source`.
    fn drag_source(&mut self, _node: NodeId, _page: (f32, f32)) -> Option<(NodeId, f32, bool)> {
        None
    }
    /// E181-M2: `Page::takes_text`.
    fn takes_text(&self, _node: NodeId) -> bool {
        false
    }
    /// E181-M2: `Page::drop_text`.
    fn drop_text(&mut self, _node: NodeId, _page: (f32, f32)) -> bool {
        false
    }
    /// E179-M2: `Page::drag_event`.
    fn drag_event(&mut self, _node: NodeId, _ty: &str, _other: Option<NodeId>, _client: (f32, f32), _scroll_y: f32) -> (bool, bool, bool) {
        (false, false, false)
    }
    /// E143-M6: run a `javascript:` URL that the document `asker` asked for
    /// (E143-M9: `None`, the user: it does not run). True when the document
    /// changed.
    fn run_url(&mut self, _url: &Url, _asker: Option<&Asker>) -> bool {
        false
    }
    /// E99-M5: a followed link / submitted form at `node` goes `to`. True
    /// when `node` is inside a frame and the document dealt with it (that
    /// frame navigated, or nothing may); false: the window navigates.
    fn navigate_frame(&mut self, _node: NodeId, _to: &Submission) -> bool {
        false
    }
    // E101-M5: the `<select>` popup.
    /// The rows of the popup of `node`; `None` unless it is an enabled
    /// drop-down `<select>`.
    fn select_options(&self, _node: NodeId) -> Option<Vec<SelectOption>> {
        None
    }
    /// The user picked row `row` of `select_options(node)`. Returns whether
    /// the selected option changed.
    fn choose_option(&mut self, _node: NodeId, _row: usize) -> bool {
        false
    }
    /// The popup `rows` painted `width` wide (`popup::render_list`); `None`:
    /// the popup shows them without text.
    fn option_list(&self, _rows: &[SelectOption], _width: f32) -> Option<Pixmap> {
        None
    }
    /// E101-M4: keys typed at the focused `node` edit a `contenteditable`
    /// host: `insert_text` / `delete_*` / `move_caret` act on the document
    /// selection there and fire `beforeinput` / `input` themselves.
    fn editing_host(&self, _node: NodeId) -> bool {
        false
    }
    /// E101-M4: Enter (Shift+Enter: `line_break`) in an editing host. Fires
    /// its own events; returns whether the document changed.
    fn insert_paragraph(&mut self, _node: NodeId, _line_break: bool) -> bool {
        false
    }

    // --- E101-M3: text-control selection and the clipboard ---
    /// `move_caret`, keeping the other end of the selection (Shift+arrow).
    /// Returns whether the selection changed.
    fn extend_caret(&mut self, _node: NodeId, _to: CaretMove) -> bool {
        false
    }
    /// Select the whole value of the text control `focus`, else the
    /// document body's contents. Returns whether the selection changed.
    fn select_all(&mut self, _focus: Option<NodeId>) -> bool {
        false
    }
    /// The text Ctrl+C takes: the selected part of the text control `focus`,
    /// else the document selection's.
    fn copy_text(&self, _focus: Option<NodeId>) -> String {
        String::new()
    }
    /// Fire `copy` / `cut` / `paste` (`ty`) at `node` (`None`: the body)
    /// with `data`, text and HTML, in its `clipboardData` (for `paste`). Returns
    /// (default prevented, those a listener left in `clipboardData`, the document
    /// changed).
    fn clipboard_event(
        &mut self,
        _node: Option<NodeId>,
        _ty: &str,
        _data: (&str, &str),
    ) -> (bool, Option<(String, String)>, bool) {
        (false, None, false)
    }
    /// E191: `copy_text` as HTML ("": none).
    fn copy_html(&self, _focus: Option<NodeId>) -> String {
        String::new()
    }
    /// E191: Ctrl+X / Ctrl+V in the focused `node`, with their `beforeinput` and `input`.
    /// Returns whether the document changed.
    fn cut(&mut self, _node: NodeId) -> bool {
        false
    }
    fn paste(&mut self, _node: NodeId, _text: &str, _html: &str) -> bool {
        false
    }

    /// E156-M3: the shape of the `<svg>` `svg` at a page-space point, in the last render.
    fn shape_at(&self, _svg: NodeId, _page: (f32, f32)) -> Option<NodeId> {
        None
    }

    // --- E101-M2: the document selection ---
    /// The text position nearest a page-space point, in the last render.
    fn position_at(&self, _page: (f32, f32)) -> Option<starfish_paint::Position> {
        None
    }
    /// E153-M9: the caret's place for a press on `over`, `at` being the text nearest to it.
    fn caret_place(&self, _over: NodeId, at: Option<starfish_paint::Position>) -> Option<starfish_paint::Position> {
        at
    }
    /// E156-M3: the innermost node both are in.
    fn common(&self, a: NodeId, b: NodeId) -> Option<NodeId> {
        (a == b).then_some(a)
    }
    /// E156-M4: whether a press on `node` leaves the selection as it is.
    fn keeps_selection(&self, _node: NodeId) -> bool {
        false
    }
    /// The document's selection.
    fn selection(&self) -> Option<starfish_paint::DocSelection> {
        None
    }
    /// Set the document's selection. Returns whether the document changed.
    fn select(&mut self, _selection: Option<starfish_paint::DocSelection>) -> bool {
        false
    }
    /// The word around a text position / the contents of its block, as a
    /// selection.
    fn word_at(&self, _at: starfish_paint::Position) -> Option<starfish_paint::DocSelection> {
        None
    }
    fn block_at(&self, _at: starfish_paint::Position) -> Option<starfish_paint::DocSelection> {
        None
    }
}

/// A key the shell reacts to. `Enter` is also the numpad Enter.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Key {
    Tab,
    Enter,
    Backspace,
    Delete,
    Space,
    Left,
    Right,
    Up,
    Down,
    PageUp,
    PageDown,
    Home,
    End,
    F5,
    /// E101-M5: closes an open popup (the platform closes the window
    /// otherwise, see `Shell::popup_open`).
    Escape,
    // E101-M3: with `Input::ctrl`, the clipboard shortcuts.
    A,
    C,
    X,
    V,
}

/// One frame of user input, as the platform reports it.
#[derive(Clone, Debug, Default)]
pub struct Input {
    /// Window size in pixels; both non-zero.
    pub size: (usize, usize),
    /// Pointer position inside the window; `None` when it is outside.
    pub mouse: Option<(f32, f32)>,
    /// Pointer position clamped to the window: a thumb drag continues while
    /// the pointer is outside.
    pub mouse_clamped: Option<(f32, f32)>,
    pub left_down: bool,
    /// E177-M4: the other buttons that are down, as in `MouseEvent.buttons`: 2 is the
    /// right one, 4 the middle one.
    pub other_buttons: u16,
    /// E177-M4: it is a pen that moves the pointer.
    pub pen: bool,
    /// E177-M2: what the fingers on the screen did this frame, in order.
    pub touches: Vec<Touch>,
    /// Wheel movement in platform units (X11: ±10 per notch, positive = up).
    pub wheel_y: f32,
    /// E197-M1: the same sideways, positive = left.
    pub wheel_x: f32,
    /// Keys that went down this frame. The platform decides which of them
    /// auto-repeat (Enter, F5 and Alt+Left / Alt+Right do not).
    pub keys: Vec<Key>,
    pub alt: bool,
    pub shift: bool,
    /// Characters typed this frame, without control characters.
    pub text: String,
    /// Seconds since the previous frame.
    pub dt: f32,
    /// E101-M5: what the input method did this frame, if anything.
    pub composition: Option<Composition>,
    /// E101-M3: a Ctrl key is held: `text` is not typed, and A / C / X / V
    /// select all, copy, cut and paste.
    pub ctrl: bool,
}

/// What the platform should show.
pub struct Output<'a> {
    /// 0RGB pixels, `Input::size` large.
    pub frame: &'a [u32],
    /// The window title, when it changed (the first render after a load).
    pub title: Option<String>,
    /// The pointer is over a link.
    pub hand_cursor: bool,
}

/// A request body: (content type, bytes). Loading with one is a POST.
pub type Post = (String, Vec<u8>);

/// A session-history entry.
#[derive(Debug)]
struct Entry {
    url: Url,
    /// The loaded document it belongs to: entries with the same one are
    /// travelled between without loading.
    doc: u32,
    /// The state object `history.pushState` gave it.
    state: Option<u32>,
    /// E180-M1: where the page was scrolled to when it was left, and whether the page
    /// scrolls there itself (`history.scrollRestoration`).
    scroll: f32,
    manual: bool,
}

/// E180-M1: how long a page has to become as long as it was (seconds).
const RESTORE: f32 = 3.0;

/// E180-M1: the way back to where a page was scrolled to.
struct Restore {
    to: f32,
    /// As far as that went, the page being shorter still: elsewhere, somebody scrolled.
    at: Option<f32>,
    left: f32,
}

#[cfg(test)]
impl PartialEq<Url> for Entry {
    fn eq(&self, url: &Url) -> bool {
        self.url == *url
    }
}

/// The browsing state behind a window: the document, history, scroll, focus…
/// `load` fetches a document. Clicking a link navigates (a fragment of the
/// current document just scrolls), F5 reloads, Alt+Left / Alt+Right go back /
/// forward, and the scrollbar thumb can be dragged. The document is told which
/// elements are hovered / pressed / focused / the fragment target (E77-M3).
/// Tab / Shift+Tab move the focus and Enter follows a focused link (E78-M2).
/// A click runs the element's default action, typed text and Backspace edit
/// the focused text control, and scripts get real time (E79-M4).
/// Scripts can navigate and move the focus, focus changes fire `blur` /
/// `focus`, and submit buttons / Enter in a text input submit forms (E81-M4).
/// Pointer motion and buttons fire mouse events, `click` fires on release, and
/// the wheel scrolls the innermost scroller under the pointer (E82-M4).
/// Left / Right / Home / End move the caret of the focused text control,
/// Delete deletes after it and a click in the control places it (E84-M5).
/// `history.pushState` adds entries without loading, going back / forward
/// inside a document tells it instead of loading, and forms can POST (E85-M5).
/// The elements of the document's frames come to the shell like its own
/// (`PageInfo` lists them, `Doc` routes each call to the frame), so pointer,
/// focus, keys and wheel reach a frame with no code here; only a navigation
/// is asked about (`Doc::navigate_frame`) (E99-M5).
/// E108-M3: what decides how the window looks besides the page's pixels.
#[derive(PartialEq)]
struct Composed {
    scroll: f32,
    size: (usize, usize),
    ring: Option<Rect>,
    caret: Option<Rect>,
    /// E179-M2: what is dragged.
    image: Option<(f32, f32)>,
}

pub struct Shell<D, L> {
    load: L,
    doc: D,
    /// What the input says.
    state: Interaction,
    /// What the document was told.
    applied: Interaction,
    /// The element focused by keyboard, which shows a focus ring.
    ring: Option<NodeId>,
    /// Fragment to scroll to once the page is rendered.
    jump: Option<String>,
    restore: Option<Restore>, // E180-M1
    history: Vec<Entry>,
    cur: usize,
    /// The number of documents loaded after the first: the current one's id.
    docs: u32,
    written: u32, // E105-M3b
    /// The URL changed without a load: an untitled page's title shows it.
    retitle: bool,
    /// 0 forces the next frame to render (and set the title).
    rendered_w: usize,
    /// Seconds since the document was loaded: its animation clock.
    elapsed: f32,
    page: Pixmap,
    /// E96-M3: the rows of `page` that were rasterised.
    band: Range<u32>,
    info: PageInfo,
    scroll: f32,
    /// E197-M1: how far the page is scrolled sideways.
    left: f32,
    was_down: bool,
    /// Whether the thumb that is dragged is the one at the bottom, and how far the grab
    /// point is from its start.
    drag: Option<(bool, f32)>,
    /// E108-M5: the wheel transaction: its target, when and where the wheel
    /// last turned.
    wheel_target: Option<(NodeId, f32, Option<(f32, f32)>)>,
    /// The element under the pointer, and the pointer, in the previous frame.
    /// E177-M1: with what it is in.
    last_over: Vec<NodeId>,
    last_mouse: Option<(f32, f32)>,
    /// The element the button went down on, until it is released.
    press: Option<NodeId>,
    /// E177-M4: the same for the right and the middle button.
    other_press: [Option<NodeId>; 2],
    was_other: u16,
    /// E177-M2: the fingers on the screen.
    contacts: Vec<touch::Contact>,
    fling: Option<touch::Fling>, // E183
    /// E185: the visual viewport, as it is and as the page was told, and what it shows of
    /// `buf`, with what that was made for.
    zoom: Zoom,
    told_zoom: Zoom,
    zoomed: (Vec<u32>, Zoom),
    size: (usize, usize),
    /// The device that the frame's mouse events are of, and the last `pointerId`.
    pointer: Pointer,
    last_pointer: u32,
    /// Where the last tap was: the pointer stays there until the mouse moves.
    tapped: Option<(f32, f32)>,
    given_mouse: Option<(f32, f32)>,
    /// What had captured the finger of the tap that is played.
    tap_captor: Option<NodeId>,
    /// E178-M1: the slider the mouse drags, and its value before.
    sliding: Option<(NodeId, String)>,
    dragging: Option<drag::Drag>, // E179-M2
    dropped: Option<(drag::Drag, NodeId)>, // E181-M2
    /// The element last clicked and the seconds since, for `dblclick`.
    last_click: Option<(NodeId, f32)>,
    /// Documents loaded by scripts since the last user input.
    redirects: u32,
    /// The caret rect last seen, and the seconds since it changed: its blink
    /// clock.
    caret: Option<Rect>,
    caret_time: f32,
    buf: Vec<u32>,
    /// E108-M3: what `buf` was composed of; `None`: `page` is new since.
    composed: Option<Composed>,
    /// E101-M5: the open `<select>` popup.
    popup: Option<popup::Popup>,
    /// E101-M5: the element being composed in and its pre-edit text.
    preedit: Option<(NodeId, String)>,
    /// E101-M3: what Ctrl+C / X / V copy to and paste from (in-memory until
    /// the platform sets the system's).
    pub clipboard: std::rc::Rc<dyn crate::clipboard::Clipboard>,
    /// E101-M2: the pointer's part of the document selection.
    select: crate::select::Select,
    /// E105-M1: the document was changed from outside (`doc_mut`): render it.
    dirty: bool,
}

impl<D: Doc, L: FnMut(&Url, Option<&Post>) -> Result<D, String>> Shell<D, L> {
    pub fn new(start: Url, mut load: L) -> Result<Self, String> {
        let doc = load(&start, None)?;
        let state = Interaction {
            target: doc.fragment_target(start.fragment().unwrap_or("")),
            ..Interaction::default()
        };
        Ok(Shell {
            load,
            doc,
            state,
            applied: Interaction::default(),
            ring: None,
            jump: Some(start.fragment().unwrap_or("").to_string()),
            restore: None,
            history: vec![Entry {
                url: start,
                doc: 0,
                state: None,
                scroll: 0.0,
                manual: false,
            }],
            cur: 0,
            docs: 0,
            written: 0,
            retitle: false,
            rendered_w: 0,
            elapsed: 0.0,
            page: Pixmap::new(1, 1).unwrap(),
            band: 0..0,
            info: PageInfo::default(),
            scroll: 0.0,
            left: 0.0,
            was_down: false,
            drag: None,
            wheel_target: None,
            last_over: Vec::new(),
            other_press: [None; 2],
            was_other: 0,
            contacts: Vec::new(),
            fling: None,
            zoom: Zoom::NONE,
            told_zoom: Zoom::NONE,
            zoomed: (Vec::new(), Zoom::NONE),
            size: (0, 0),
            pointer: Pointer::default(),
            last_pointer: 1,
            tapped: None,
            given_mouse: None,
            tap_captor: None,
            sliding: None,
            dragging: None,
            dropped: None,
            last_mouse: None,
            press: None,
            last_click: None,
            redirects: 0,
            caret: None,
            caret_time: 0.0,
            buf: Vec::new(),
            composed: None,
            popup: None,   // E101-M5
            preedit: None, // E101-M5
            clipboard: std::rc::Rc::new(crate::clipboard::MemoryClipboard::default()), // E101-M3
            select: Default::default(), // E101-M2
            dirty: false,               // E105-M1
        })
    }

    // E105-M1: what `WebView` does besides feeding input.

    /// Go to `url` as a clicked link does. Returns whether a document was
    /// loaded (`false`: the same document scrolled, or the load failed).
    pub fn go(&mut self, url: Url) -> bool {
        self.navigate_now(url, None, false)
    }

    /// Load the current entry again.
    pub fn reload(&mut self) -> bool {
        self.navigate_now(self.url().clone(), Some(self.cur), true)
    }

    /// Go `delta` entries through the history; `false` when there is no such
    /// entry.
    pub fn go_by(&mut self, delta: isize) -> bool {
        let to = self.cur.checked_add_signed(delta).filter(|&i| i < self.history.len());
        if let Some(i) = to.filter(|_| delta != 0) {
            self.navigate_now(self.history[i].url.clone(), Some(i), false);
        }
        to.is_some()
    }

    fn navigate_now(&mut self, url: Url, idx: Option<usize>, reload: bool) -> bool {
        let mut mutated = false;
        let loaded = self.navigate(url, idx, (reload, false), None, None, &mut mutated);
        self.dirty |= mutated;
        loaded
    }

    pub fn url(&self) -> &Url {
        &self.history[self.cur].url
    }

    /// The URLs of the session history and the index of the current one.
    pub fn history(&self) -> (Vec<&Url>, usize) {
        (self.history.iter().map(|e| &e.url).collect(), self.cur)
    }

    /// E105-M3b: how many documents scripts wrote (`document.close()`).
    pub fn written(&self) -> u32 {
        self.written
    }

    /// How many documents were loaded after the first.
    pub fn loads(&self) -> u32 {
        self.docs
    }

    pub fn doc(&self) -> &D {
        &self.doc
    }

    /// The document, for what does not change it.
    #[cfg(feature = "js")]
    pub(crate) fn doc_unchanged(&mut self) -> &mut D {
        &mut self.doc
    }

    /// The document, to change it: the next frame renders it.
    pub fn doc_mut(&mut self) -> &mut D {
        self.dirty = true;
        &mut self.doc
    }

    /// The last render: its pixels (only the rows around the view are drawn),
    /// what is where in it, and the view's top edge.
    pub fn rendered(&self) -> (&Pixmap, &PageInfo, f32) {
        (&self.page, &self.info, self.scroll)
    }

    /// E197-M1: the column of the page at the left of the view.
    pub fn left(&self) -> f32 {
        self.left.floor()
    }

    /// `Output::frame` of the last frame.
    pub fn pixels(&self) -> &[u32] {
        if self.zoom == Zoom::NONE { &self.buf } else { &self.zoomed.0 }
    }

    /// E185: which part of the window is shown how large.
    pub fn zoom(&self) -> Zoom {
        self.zoom
    }

    /// Scroll the page so that `y` is at the top of the view; the next frame
    /// shows it and keeps it inside the page.
    pub fn scroll_to(&mut self, y: f32) {
        self.scroll = y;
        (self.jump, self.restore) = (None, None);
        self.stop_fling();
    }

    /// Seconds since the document was loaded.
    pub fn elapsed(&self) -> f32 {
        self.elapsed
    }

    pub fn focused(&self) -> Option<NodeId> {
        self.state.focus
    }

    /// The focus a click gives. What had it keeps showing it as it did.
    fn pointer_focus(&mut self, to: Option<NodeId>) {
        self.state.by_pointer |= self.state.focus != to;
        self.state.focus = to;
    }

    /// The focus a script gave, as `move_focus` has it in the document.
    fn script_focus(&mut self, to: Option<NodeId>) {
        self.state.by_pointer &= self.state.focus.is_some() || to.is_none();
        self.state.focus = to;
    }

    /// Move the focus as a script's `element.focus()` does.
    pub fn focus(&mut self, node: Option<NodeId>) {
        self.state.focus = node;
    }

    /// Go to `url`, which lives at history index `idx` (`None` = a new
    /// entry), sending `post` if any, asked by the document `asker` (`None`: the
    /// user, E143-M9). Returns whether a document was loaded; `mutated` is set
    /// when the current one changed instead.
    fn navigate(
        &mut self,
        url: Url,
        idx: Option<usize>,
        (reload, replace): (bool, bool),
        post: Option<&Post>,
        asker: Option<&Asker>,
        mutated: &mut bool,
    ) -> bool {
        if url.scheme() == "javascript" {
            *mutated |= self.doc.run_url(&url, asker); // E143-M6: the page stays
            return false;
        }
        let cur = &self.history[self.cur];
        // Same document: scroll only. A clicked link needs a fragment for
        // that; without one it reloads, as in browsers.
        let same = !reload
            && match idx {
                Some(i) => self.history[i].doc == cur.doc,
                None => post.is_none() && url.fragment().is_some() && same_document(&url, &cur.url),
            };
        let (doc, manual) = (cur.doc, cur.manual && same);
        self.history[self.cur].scroll = self.scroll; // E180-M1
        if !same {
            match (self.load)(&url, post) {
                Ok(d) => {
                    self.doc.leave();
                    self.doc = d;
                }
                // A broken link keeps the current page. E105-M1: `load`
                // reports the error itself where somebody wants it.
                Err(_) => return false,
            }
            self.docs += 1;
            self.elapsed = 0.0;
            (self.left, self.scroll) = (0.0, 0.0);
            self.rendered_w = 0;
            // The old document's nodes mean nothing in the new one.
            self.info.hit.clear();
            self.info.svgs.clear();
            self.info.scrollers.clear();
            self.wheel_target = None;
            self.last_over = Vec::new();
            self.contacts = Vec::new(); // E177-M2
            self.fling = None;
            (self.zoom, self.told_zoom) = (Zoom::NONE, Zoom::NONE);
            self.sliding = None;
            (self.dragging, self.dropped) = (None, None);
            self.other_press = [None; 2];
            self.press = None;
            self.last_click = None;
            self.state = Interaction::default();
            self.applied = self.state;
            self.ring = None;
            (self.popup, self.preedit) = (None, None); // E101-M5
        }
        // E180-M1: back to where the entry was left, else to the fragment.
        // shortcut: the page only, not the scrollers in it; keep those too when a page
        // that scrolls inside is seen to need it.
        let entry = idx.map(|i| &self.history[i]);
        self.jump = entry.is_none().then(|| url.fragment().unwrap_or("").to_string());
        self.restore = entry.filter(|e| !e.manual).map(|e| Restore { to: e.scroll, at: None, left: RESTORE });
        let new = idx.is_none() && self.history[self.cur].url != url;
        if let Some(i) = idx {
            self.cur = i;
        } else if new && replace && !same {
            self.history[self.cur] = Entry { url, doc, state: None, scroll: 0.0, manual }; // E233-M1
        } else if new {
            self.history.truncate(self.cur + 1);
            // shortcut: only the URL is kept, so going back / forward to or
            // reloading the result of a POST fetches it with GET; keep the
            // body (and ask before resubmitting) when that matters.
            // E233-M1: in the document it is the next step.
            let state = same.then(|| self.history[self.cur].state.unwrap_or(0) + 1);
            self.history.push(Entry { url, doc, state, scroll: 0.0, manual });
            self.cur += 1;
        }
        let entry = &mut self.history[self.cur];
        if !same {
            // shortcut: only this entry belongs to the new document, so its
            // neighbours from the discarded one load when visited, and the
            // state objects of that document are lost; restore them (and
            // re-adopt the neighbours) when pushState pages must survive a
            // reload.
            entry.doc = self.docs;
            entry.state = None;
        } else {
            self.retitle = true;
            *mutated |= self.doc.traverse(&entry.url, entry.state, new).1;
        }
        let fragment = self.history[self.cur].url.fragment().unwrap_or("");
        self.state.target = self.doc.fragment_target(fragment);
        !same
    }

    /// May a page go to `url` on its own (a link, a form, a script)? To a file only
    /// from a document that is one; the user may go anywhere.
    fn may_go(&self, url: &Url, asker: Option<&Asker>) -> bool {
        let file = |a: &Asker| a.origin == "file://";
        url.scheme() != "file" || asker.map_or(self.url().scheme() == "file", file)
    }

    /// E99-M5: `Doc::navigate_frame`; a frame that navigated takes the
    /// focus and the press with its old document.
    // shortcut: the focus is dropped whichever frame it was in, and a frame
    // its own scripts navigate keeps it (on whatever node has that place in
    // the new document); ask the document when a page shows it.
    fn framed(&mut self, node: NodeId, to: &Submission, mutated: &mut bool) -> bool {
        let framed = self.doc.navigate_frame(node, to);
        if framed {
            *mutated = true;
            self.state.focus = None;
            self.ring = None;
            self.press = None;
            self.last_click = None;
        }
        framed
    }

    /// E153-M3: tell the page of a key: `keydown` and, for one that `types`, `keypress`,
    /// at what has the focus, else the body. Whether it took the key for itself.
    fn press_key(&mut self, name: &str, types: bool, mutated: &mut bool) -> bool {
        let Some(at) = self.state.focus.or_else(|| self.doc.body()) else { return false };
        let init = [("key", name)];
        for ty in ["keydown", "keypress"].into_iter().take(1 + usize::from(types)) {
            let (prevented, changed) = self.doc.event_with(at, ty, &init);
            *mutated |= changed;
            if prevented {
                return true;
            }
        }
        false
    }

    /// E178-M1: the thumb of the slider `n` goes to a point of the window (`Doc::slide`).
    fn slide(&mut self, n: NodeId, at: (f32, f32), press: bool) {
        if self.doc.slide(n, (at.0, at.1 + self.scroll), press) {
            self.doc.event(n, "input");
            self.dirty = true;
        }
    }

    /// The user let go of the slider, which had the value `before`.
    fn slid(&mut self, (n, before): (NodeId, String)) {
        if self.doc.slider(n).is_some_and(|now| now != before) {
            self.doc.event(n, "change");
            self.dirty = true;
        }
    }

    /// E177-M4: the events of the right and the middle button. Returns whether the
    /// document changed.
    // shortcut: they move no focus, and there is no menu to show; add those with a shell
    // that has one.
    fn other_buttons(
        &mut self,
        input: &Input,
        over: Option<NodeId>,
        captor: Option<NodeId>,
        client: (f32, f32),
    ) -> bool {
        let (now, was) = (input.other_buttons, std::mem::replace(&mut self.was_other, input.other_buttons));
        let mut mutated = false;
        for (i, (bit, button)) in [(2, 2), (4, 1)].into_iter().enumerate() {
            let mut fire = |n: NodeId, ty: &str| {
                mutated |= self.doc.mouse_button(n, ty, button, client, self.scroll).1;
            };
            match (was & bit != 0, now & bit != 0) {
                (false, true) => {
                    self.other_press[i] = over;
                    if let Some(n) = over {
                        fire(n, "mousedown");
                        if button == 2 {
                            fire(n, "contextmenu");
                        }
                    }
                }
                (true, false) => {
                    let press = self.other_press[i].take();
                    if let Some(n) = over {
                        fire(n, "mouseup");
                        let target = match captor {
                            Some(_) => press.and(Some(n)),
                            None => press.and_then(|p| self.doc.common(n, p)),
                        };
                        if let Some(n) = target {
                            mutated |= self.doc.mouse_button(n, "auxclick", button, client, self.scroll).1;
                        }
                    }
                }
                _ => {}
            }
        }
        mutated
    }

    /// Apply one frame of input and paint the window.
    pub fn frame(&mut self, input: &Input) -> Output<'_> {
        self.size = input.size;
        // E177-M2: a tap is a press and a release of the mouse there.
        let mut title = None;
        let taps = match input.touches.is_empty() && self.contacts.is_empty() && self.fling.is_none() {
            true => Vec::new(),
            false => self.touch_input(input),
        };
        // E185: from here on the pointer is where it is in the page's window.
        self.zoom.move_to(self.zoom.at, input.size);
        let given = input.mouse;
        let unzoomed = (self.zoom != Zoom::NONE).then(|| {
            let point = |p: Option<(f32, f32)>| p.map(|p| self.zoom.point(p));
            Input { mouse: point(input.mouse), mouse_clamped: point(input.mouse_clamped), ..input.clone() }
        });
        let input = unzoomed.as_ref().unwrap_or(input);
        for tap in taps {
            (self.pointer, self.tapped, self.tap_captor) = (tap.pointer, Some(tap.at), tap.captor);
            self.doc.set_pointer(tap.pointer, tap.pointer_only);
            let at = Some(tap.at);
            let (size, alt, ctrl, shift) = (input.size, input.alt, input.ctrl, input.shift);
            let held = Input { size, alt, ctrl, shift, other_buttons: self.was_other, ..Input::default() };
            for left_down in [true, false] {
                let press = Input { mouse: at, mouse_clamped: at, left_down, ..held.clone() };
                title = self.mouse_frame(&press).title.or(title);
            }
        }
        self.tap_captor = None;
        if given != self.given_mouse || input.left_down {
            (self.given_mouse, self.tapped) = (given, None);
        }
        let tapped = self.tapped.map(|at| Input { mouse: Some(at), mouse_clamped: Some(at), ..input.clone() });
        if self.tapped.is_none() && (self.pointer.kind == PointerType::Pen) != input.pen
            || self.tapped.is_none() && self.pointer.kind == PointerType::Touch
        {
            // Another device: the one before is gone.
            let left = std::mem::take(&mut self.last_over);
            let at = self.last_mouse.unwrap_or_default();
            self.dirty |= self.doc.pointer_moved(&left, &[], at, self.scroll);
            self.pointer = Pointer::default();
            if input.pen {
                self.pointer = Pointer { kind: PointerType::Pen, id: self.new_pointer(), ..self.pointer };
            }
        }
        let out = self.mouse_frame(tapped.as_ref().unwrap_or(input));
        Output { title: out.title.or(title), ..out }
    }

    /// A `pointerId` no pointer had.
    fn new_pointer(&mut self) -> u32 {
        self.last_pointer += 1;
        self.last_pointer
    }

    /// The part of `frame` without the fingers.
    fn mouse_frame(&mut self, input: &Input) -> Output<'_> {
        let (w, h) = input.size;
        // E101-M5: an open `<select>` popup takes the frame's input.
        let (masked, picked) = self.popup_input(input);
        let input = masked.as_ref().unwrap_or(input);
        let left = self.drag_input(input); // E179-M2
        let input = left.as_ref().unwrap_or(input);
        let pressed = |k| input.keys.contains(&k);
        self.doc.set_modifiers([input.ctrl, input.shift, input.alt]); // E105-M4
        self.doc.set_pointer(self.pointer, false); // E177-M1
        self.elapsed += input.dt;
        // shortcut: at most 1s of script time per frame, so a stalled or
        // suspended window does not replay minutes of timers at once; drop
        // the clamp if scripts need wall-clock accuracy across stalls.
        let mut tick = input.dt.min(1.0);

        let mouse = input.mouse;
        let top = self.scroll;
        let hand_cursor = mouse.is_some_and(|(x, y)| link_at(&self.info.links, x, y + top).is_some())
            || self.last_over.first().is_some_and(|&n| self.doc.area_link(n).is_some()); // E178-M2
        let down = input.left_down;
        let clicked = down && !self.was_down;
        let released = !down && self.was_down;
        self.was_down = down;
        if clicked || !input.keys.is_empty() || !input.text.is_empty() {
            self.redirects = 0;
        }
        // Releasing the thumb is not a `mouseup` for the page.
        let dragged = self.drag.is_some();
        if !down {
            self.drag = None;
        } else if clicked {
            if let (Some((mx, my)), Some((tx, ty, _, th))) =
                (mouse, thumb_rect(self.scroll, self.page.height(), w, h))
            {
                if mx >= tx as f32 && my >= ty as f32 && my < (ty + th) as f32 {
                    self.drag = Some((false, my - ty as f32));
                }
            }
            if let (Some((mx, my)), Some((ty, tx, _, tw))) = (mouse, thumb_rect(self.left, self.width(), h, w)) {
                if self.drag.is_none() && my >= ty as f32 && mx >= tx as f32 && mx < (tx + tw) as f32 {
                    self.drag = Some((true, mx - tx as f32));
                }
            }
        }
        // The hit boxes come from the previous render, so hover lags a frame.
        self.state.hover = match (self.drag, mouse) {
            (None, Some((x, y))) => over(&self.doc, &self.info, x, y + self.scroll),
            _ => None,
        };
        // E177-M1: an element that captured the pointer has it wherever that is. While a
        // button is down it may be one of the document it was over (a frame).
        let hit = self.state.hover;
        let presses = clicked || released || input.other_buttons != self.was_other;
        let known = match input.left_down || self.was_other != 0 || released {
            true => self.last_over.first().copied().or(hit),
            false => hit,
        };
        let captor = known
            .filter(|_| self.drag.is_none() && mouse.is_some())
            .and_then(|n| {
                let goes = hit != self.last_over.first().copied();
                self.doc.captor(n, presses || goes || mouse != self.last_mouse)
            });
        self.state.hover = captor.or(hit);
        let mut mutated = std::mem::take(&mut self.dirty); // E105-M1
        // E101-M5: a pick in the popup.
        mutated |= picked;
        // E101-M2: the text under the pointer, for the selection.
        let pointed = crate::select::pointed(&self.doc, input, self.scroll);
        // Pointer motion events, before the frame's button events (E82-M4).
        let mut over = self.state.hover;
        let pointed = match over.filter(|_| input.left_down) {
            Some(n) => self.doc.caret_place(n, pointed), // E153-M9
            None => pointed,
        };
        // Leaving the window is reported at the last position inside it.
        let client = mouse.or(self.last_mouse).unwrap_or_default();
        if over != self.last_over.first().copied() {
            let entered = over.map_or(Vec::new(), |n| self.doc.chain(n));
            mutated |= self.doc.pointer_moved(&self.last_over, &entered, client, self.scroll);
            self.last_over = entered;
        }
        if let Some(n) = over.filter(|_| mouse != self.last_mouse) {
            let (heard, changed) = self.doc.raw_update(n, client, self.scroll);
            mutated |= changed;
            // E190-M3: a listener may have captured the pointer, or removed what it is over.
            if heard {
                over = self.doc.captor(n, true).or(hit).filter(|&n| self.doc.connected(n));
                over = over.or_else(|| self.last_over.iter().copied().find(|&n| self.doc.connected(n)));
                if over != self.last_over.first().copied() {
                    let entered = over.map_or(Vec::new(), |n| self.doc.chain(n));
                    mutated |= self.doc.pointer_moved(&self.last_over, &entered, client, self.scroll);
                    self.last_over = entered;
                }
                self.state.hover = over;
            }
        }
        if let Some(n) = over.filter(|_| mouse != self.last_mouse) {
            mutated |= self.doc.mouse(n, "mousemove", client, self.scroll).1;
        }
        // E178-M1
        if let Some((n, _)) = self.sliding.as_ref().filter(|_| input.left_down && mouse != self.last_mouse) {
            self.slide(*n, client, false);
        }
        // E179-M2
        let mut unselect = false;
        if input.left_down && !clicked {
            if let Some(at) = mouse {
                self.drag_starts(at);
            }
        } else {
            let still = self.dragging.take().is_some_and(|d| d.text);
            unselect = still && released; // E181-M1
        }
        self.last_mouse = mouse;

        // The text control pressed on: the caret goes to the pointer (E84-M5).
        let mut place = None;
        if !down {
            self.state.active = None;
        } else if clicked && self.drag.is_none() {
            // E114-M4: a pressed label's checkbox / radio is `:active`.
            // shortcut: in place of the label, not as well; let `Interaction`
            // hold both when a page styles `label:active`.
            self.state.active = over.map(|n| self.doc.activation_target(n).unwrap_or(n));
            self.press = over;
            // Before the page moves things around.
            let at = (client.0, client.1 + self.scroll);
            let source = over.and_then(|n| self.doc.drag_source(n, at)); // E179-M2
            // E181-M1: not one to select more or less with.
            let source = source.filter(|s| !s.2 || !input.shift && self.select.first(client));
            let (prevented, changed) = over.map_or((false, false), |n| {
                self.doc.mouse(n, "mousedown", client, self.scroll)
            });
            mutated |= changed;
            // A cancelled `mousedown` does not move the focus.
            if !prevented {
                // Mouse focus shows no ring.
                self.ring = None;
                // A press on nothing focusable clears the focus.
                let to = over.and_then(|n| self.doc.focusable_ancestor(n));
                self.pointer_focus(to);
                let text = |f: &NodeId| self.doc.text_control(*f).is_some();
                // E181-M1: a press on selected text leaves it for a drag.
                if !source.is_some_and(|s| s.2) {
                    place = self.state.focus.filter(text);
                    // E101-M2: the press starts a selection in the document's text.
                    let at = pointed.filter(|_| place.is_none());
                    mutated |= self.select.press(&mut self.doc, over, at, input);
                }
                if let Some(source) = source {
                    self.select.stay();
                    self.dragging = Some(drag::Drag::new(source, client));
                }
                self.sliding = over.and_then(|n| Some((n, self.doc.slider(n)?)));
                if let Some((n, _)) = self.sliding {
                    self.slide(n, client, true);
                }
            }
        }
        // E181-M1: there was no drag, so the release does what the press does elsewhere.
        if unselect && mouse.is_some() {
            place = self.state.focus.filter(|&f| self.doc.text_control(f).is_some());
            let at = self.doc.position_at((client.0, client.1 + self.scroll)).filter(|_| place.is_none());
            let at = over.map_or(at, |n| self.doc.caret_place(n, at));
            mutated |= self.select.press(&mut self.doc, over, at, input);
        }
        mutated |= self.select.drag(&mut self.doc, pointed, input); // E101-M2
        let place = place.map(|n| (n, (client.0, client.1 + self.scroll)));
        let up = over.filter(|_| released && !dragged);
        if let Some(n) = up {
            mutated |= self.doc.mouse(n, "mouseup", client, self.scroll).1;
        }
        if !input.left_down {
            if let Some(slid) = self.sliding.take() {
                self.slid(slid);
            }
        }
        mutated |= std::mem::take(&mut self.dirty);
        let press = if down { None } else { self.press.take() };
        // A release is a click on what the press and it are both in (E156-M3: an icon
        // has many shapes).
        // E177-M1: or what had the pointer.
        let pointer_click = up.zip(press).and_then(|(n, press)| match self.tap_captor.or(captor) {
            Some(c) => Some(c),
            None => self.doc.common(n, press),
        });
        mutated |= self.other_buttons(input, over, captor, client); // E177-M4
        let alt = input.alt;
        // A key shows where the focus is.
        let typed = !(alt || input.ctrl || input.keys.is_empty() && input.text.is_empty());
        if typed && self.state.by_pointer {
            self.state.by_pointer = false;
            self.applied.by_pointer = false;
            mutated |= self.doc.set_interaction(self.applied);
        }
        // Not with Alt: Alt+Tab belongs to the window manager.
        let tab = !alt && pressed(Key::Tab);
        if tab && !self.press_key("Tab", false, &mut mutated) {
            let reverse = input.shift;
            // Candidates without a box in the last render are not rendered:
            // skip them, giving up once the order comes back around.
            let first = self.doc.next_focusable(self.state.focus, reverse);
            let mut next = first;
            while let Some(n) = next {
                if let Some(r) = box_of(&self.info.hit, n) {
                    self.state.focus = next;
                    self.state.by_pointer = false;
                    self.ring = next;
                    self.state.active = None; // E114-M4: the press is left with the focus
                    self.show(r, (w, h));
                    if self.doc.text_control(n) == Some(false) {
                        mutated |= self.doc.select_all(next); // E153-M3
                    }
                    break;
                }
                next = self
                    .doc
                    .next_focusable(next, reverse)
                    .filter(|&n| Some(n) != first);
            }
        }
        let text_kind = self.state.focus.and_then(|f| self.doc.text_control(f));
        // Enter in a `<textarea>` is a newline and in a text input submits
        // the form, not a click.
        let newline = pressed(Key::Enter) && text_kind == Some(true);
        // E101-M4: an editing host takes Enter and the caret keys as well.
        let host = self.state.focus.is_some_and(|f| self.doc.editing_host(f));
        // E153-M3: Enter and Space click what has the focus, if the page lets them.
        let space = !alt
            && !input.ctrl
            && input.text == " "
            && self.state.focus.is_some_and(|f| self.doc.takes_space(f));
        let by_key = match pressed(Key::Enter) && text_kind.is_none() && !host {
            true => Some("Enter"),
            false => space.then_some(" "),
        };
        let enter = by_key.is_some_and(|key| !self.press_key(key, true, &mut mutated));
        // (Enter does not check a checkbox.)
        let choice = |f| self.doc.activation_target(f) == Some(f);
        let enter = enter && (space || !self.state.focus.is_some_and(choice));
        let back = alt && pressed(Key::Left) && self.cur > 0;
        let forward = alt && pressed(Key::Right) && self.cur + 1 < self.history.len();
        // A click (or Enter on the focused element) goes to the page's script
        // handlers first; `preventDefault()` cancels following the link.
        let clicked_node = if pointer_click.is_some() {
            pointer_click
        } else if enter {
            self.state.focus
        } else {
            None
        };
        // E153-M3: a click on a label goes on to its control, which takes the focus.
        let mut clicked_node = clicked_node;
        if let Some(control) = pointer_click.and_then(|n| self.doc.labeled(n)) {
            let label = clicked_node.take();
            let (prevented, changed) =
                label.map_or((true, false), |n| self.doc.mouse(n, "click", client, self.scroll));
            mutated |= changed;
            if !prevented {
                clicked_node = Some(control);
                if self.doc.shows(control) {
                    self.pointer_focus(Some(control));
                }
            }
        }
        // E108-M5: a checkbox / radio changes before the click's listeners
        // run, and changes back when one cancels it.
        let pre = clicked_node.and_then(|n| self.doc.pre_activate(n));
        mutated |= pre.is_some();
        let (prevented, changed) = match (clicked_node, pointer_click) {
            (Some(n), Some(_)) => self.doc.mouse(n, "click", client, self.scroll),
            // A keyboard click has no pointer position.
            (Some(n), None) => self.doc.event(n, "click"),
            (None, _) => (false, false),
        };
        mutated |= changed;
        if let (Some(n), Some(before)) = (clicked_node, &pre) {
            if prevented {
                self.doc.undo_activation(n, before);
            } else {
                let control = self.doc.activation_target(n).unwrap_or(n);
                self.doc.event(control, "input");
                self.doc.event(control, "change");
            }
        }
        // A second click on the same element within 0.5s is a double click.
        if let Some((_, t)) = &mut self.last_click {
            *t += input.dt;
        }
        if let Some(n) = pointer_click {
            if self.last_click.is_some_and(|(m, t)| m == n && t <= 0.5) {
                mutated |= self.doc.mouse(n, "dblclick", client, self.scroll).1;
                self.last_click = None;
            } else {
                self.last_click = Some((n, 0.0));
            }
        }
        let mut reload = false;
        // The body of a form submitted with POST.
        let mut post = None;
        let mut asker = None; // E143-M9
        // (URL, the history index it lives at; `None` = a new entry).
        let target = if back {
            Some((self.history[self.cur - 1].url.clone(), Some(self.cur - 1)))
        } else if forward {
            Some((self.history[self.cur + 1].url.clone(), Some(self.cur + 1)))
        } else if pressed(Key::F5) {
            reload = true;
            Some((self.history[self.cur].url.clone(), Some(self.cur)))
        } else if prevented {
            None
        } else {
            let link = if pointer_click.is_some() {
                // One in what is edited is text there.
                let edited = pointer_click.is_some_and(|n| self.doc.editing_host(n));
                // The press was in the link, too.
                let whole = pointer_click == up || {
                    let holder = |n: Option<NodeId>| n.and_then(|n| self.doc.focusable_ancestor(n));
                    holder(pointer_click) == holder(up)
                };
                let within = captor.is_none_or(|c| hit.is_some_and(|n| self.doc.chain(n).contains(&c)));
                mouse.filter(|_| !edited && whole && within).and_then(|(x, y)| link_at(&self.info.links, x, y + top))
            } else if enter {
                // Enter on a focused link is a click on it.
                self.state.focus.and_then(|n| link_of(&self.info, n))
            } else {
                None
            };
            let area = clicked_node.filter(|_| pointer_click.is_some()).and_then(|n| self.doc.area_link(n));
            // A link wins over a form submission from the same element.
            match link {
                _ if area.is_some() => area.map(|(url, from)| {
                    asker = from; // E178-M2
                    url
                }),
                Some(u) => {
                    asker = self.info.asker_of(u);
                    Some(u.clone())
                }
                None => clicked_node
                    .and_then(|n| submit(&mut self.doc, n, false, &mut mutated))
                    .map(|s| {
                        (post, asker) = (s.post, s.asker);
                        s.url
                    }),
            }
            .map(|u| (u, None))
        };
        if let Some(n) = pointer_click.filter(|_| !prevented) {
            self.open_popup(n); // E101-M5
        }
        // E99-M5: a link or form inside a frame navigates that frame.
        let target = target.filter(|(url, idx)| {
            let to = Submission {
                url: url.clone(),
                post: post.clone(),
                asker: asker.clone(),
            };
            let node = clicked_node.filter(|_| idx.is_none());
            !node.is_some_and(|n| self.framed(n, &to, &mut mutated))
        });
        // Load time is not script time.
        let may = |(url, idx): &(Url, Option<usize>)| {
            idx.is_some() || self.may_go(url, asker.as_ref())
        };
        if target.filter(may).is_some_and(|(url, idx)| {
            self.navigate(url, idx, (reload, false), post.as_ref(), asker.as_ref(), &mut mutated)
        }) {
            tick = 0.0;
        }

        // Typed text goes to the focused element; Alt+key is a shortcut, not
        // text.
        // Each key gets `keydown` (cancelable) → `keypress` if it types (E153-M3)
        // → edit + `input` → `keyup`, with `event.key` set (E80-M4).
        // shortcut: Shift, Ctrl and Alt alone, the function keys, and all keys with
        // Alt are not reported to scripts; send them when a page needs those.
        let mut keys: Vec<String> = Vec::new();
        let mut named_keys: Vec<(Key, &str)> = Vec::new();
        // E153-M3: those the page took for itself scroll nothing.
        let mut taken_keys: Vec<Key> = Vec::new();
        // E114-M4: a focused checkbox / radio takes the arrow keys; one that
        // moved within its radio group scrolls no page.
        let checkable = self.state.focus.is_some_and(|f| {
            text_kind.is_none() && !host && self.doc.activation_target(f) == Some(f)
        });
        let mut arrow_used = false;
        // E101-M3: Ctrl+A / C / X / V; Ctrl+key is not text either.
        // E153-M3: if the page does not take the key.
        let mut held: Vec<String> = Vec::new();
        if input.ctrl && !alt {
            held.extend(input.text.chars().map(String::from));
            let letters = [(Key::A, "a"), (Key::C, "c"), (Key::X, "x"), (Key::V, "v")];
            // (A platform may report the letter as text, too.)
            let more = letters.iter().filter(|(k, name)| pressed(*k) && !input.text.eq_ignore_ascii_case(name));
            held.extend(more.map(|(_, name)| name.to_string()));
        }
        let mut taken = false;
        for k in &held {
            taken |= self.press_key(k, false, &mut mutated); // each is reported
        }
        if !taken {
            mutated |= crate::clipboard::shortcuts(&mut self.doc, &*self.clipboard, self.state.focus, input);
        }
        if !alt {
            let typed = input.text.chars().filter(|_| !input.ctrl && !space);
            keys.extend(typed.map(String::from));
            // E108-M5: and Escape, which asks a dialog to close.
            let named = [(Key::Backspace, "Backspace"), (Key::Delete, "Delete"), (Key::Escape, "Escape")];
            let pages = [(Key::PageUp, "PageUp"), (Key::PageDown, "PageDown")]; // E153-M3
            // Alt+Left / Alt+Right stay history navigation in a text control.
            let caret = [
                (Key::Left, "ArrowLeft"),
                (Key::Right, "ArrowRight"),
                (Key::Up, "ArrowUp"),
                (Key::Down, "ArrowDown"),
                (Key::Home, "Home"),
                (Key::End, "End"),
            ];
            let down = named.iter().chain(&pages).chain(&caret).filter(|(k, _)| pressed(*k));
            for (key, name) in down {
                named_keys.push((*key, *name));
                keys.push(name.to_string());
            }
        }
        if pressed(Key::Enter) && (text_kind.is_some() || host) {
            keys.push("Enter".into()); // E101-M4: or in an editing host
        }
        // The text input in which an uncancelled Enter was pressed.
        let mut entered = None;
        // The focused element took the Space key, so it must not scroll.
        let mut space_used = space;
        // E108-M5: with nothing focused, the body takes them.
        if let Some(f) = self.state.focus.or_else(|| self.doc.body()) {
            for key in &keys {
                let init = [("key", key.as_str())];
                let types = key == "Enter" || key.chars().count() == 1;
                if self.press_key(key, types, &mut mutated) {
                    space_used |= key == " ";
                    taken_keys.extend(named_keys.iter().filter(|(_, n)| n == key).map(|(k, _)| *k));
                } else if let Some(changed) = self.doc.slide_by_key(f, key) {
                    // E178-M1: the page does not scroll.
                    taken_keys.extend(named_keys.iter().filter(|(_, n)| n == key).map(|(k, _)| *k));
                    if changed {
                        self.doc.event(f, "input");
                        self.doc.event(f, "change");
                        mutated = true;
                    }
                } else {
                    // E193: Ctrl+Backspace / Delete, unless there is a selection to delete.
                    let word = input.ctrl && matches!(key.as_str(), "Backspace" | "Delete") && !self.doc.has_selection(f);
                    let what = match key.as_str() {
                        "Backspace" if word => [("inputType", "deleteWordBackward")].as_slice(),
                        "Delete" if word => &[("inputType", "deleteWordForward")],
                        "Backspace" => [("inputType", "deleteContentBackward")].as_slice(),
                        "Delete" => &[("inputType", "deleteContentForward")],
                        "Enter" if newline => &[("inputType", "insertLineBreak")],
                        name if name.len() > 1 && name.is_ascii() => &[],
                        text => &[("inputType", "insertText"), ("data", text)],
                    };
                    // E191-M4: a text control asks; an editing host does by itself.
                    let mut refused = false;
                    if text_kind.is_some() && !what.is_empty() {
                        let (prevented, changed) = self.doc.event_with(f, "beforeinput", what);
                        refused = prevented;
                        mutated |= changed;
                    }
                    let edited = match key.as_str() {
                        _ if refused => false,
                        // E114-M4: `move_caret` at a radio moves in its group.
                        "ArrowLeft" | "ArrowUp" | "ArrowRight" | "ArrowDown" if checkable => {
                            let to = match key.as_str() {
                                "ArrowLeft" | "ArrowUp" => CaretMove::Left,
                                _ => CaretMove::Right,
                            };
                            let moved = self.doc.move_caret(f, to);
                            arrow_used |= moved;
                            mutated |= moved;
                            false
                        }
                        "Backspace" | "Delete" if word => self.doc.delete_word(f, key == "Delete"),
                        "Backspace" => self.doc.delete_backward(f),
                        "Delete" => self.doc.delete_forward(f),
                        // A caret move is no edit (no `input`), but shows.
                        "ArrowUp" | "ArrowDown" if text_kind == Some(true) => {
                            let to = if key == "ArrowUp" { CaretMove::Up } else { CaretMove::Down };
                            mutated |= crate::clipboard::caret_key(&mut self.doc, f, to, input.shift);
                            false
                        }
                        "ArrowLeft" | "ArrowRight" | "Home" | "End" if text_kind.is_some() || host => {
                            let to = match key.as_str() {
                                "ArrowLeft" if input.ctrl => CaretMove::WordLeft,
                                "ArrowRight" if input.ctrl => CaretMove::WordRight,
                                "ArrowLeft" => CaretMove::Left,
                                "ArrowRight" => CaretMove::Right,
                                "Home" => CaretMove::Home,
                                _ => CaretMove::End,
                            };
                            // E101-M3: with Shift the selection extends.
                            mutated |= crate::clipboard::caret_key(&mut self.doc, f, to, input.shift);
                            false
                        }
                        "Enter" if newline => self.doc.insert_text(f, "\n"),
                        "Enter" if host => self.doc.insert_paragraph(f, input.shift), // E101-M4
                        "Enter" => {
                            entered = Some(f);
                            false
                        }
                        name if name.len() > 1 && name.is_ascii() => false, // no text
                        text => self.doc.insert_text(f, text),
                    };
                    // E101-M4: an editing host fired its own `input`.
                    if edited && !host {
                        self.doc.event_with(f, "input", what); // E108-M5
                    }
                    space_used |= edited && key == " ";
                    mutated |= edited;
                }
                mutated |= self.doc.event_with(f, "keyup", &init).1;
            }
        }
        // E153-M3: of those that were told above, at what has the focus now.
        let told = held.iter().map(String::as_str).chain(by_key).chain(tab.then_some("Tab"));
        for key in told.collect::<Vec<_>>() {
            if let Some(at) = self.state.focus.or_else(|| self.doc.body()) {
                mutated |= self.doc.event_with(at, "keyup", &[("key", key)]).1;
            }
        }
        mutated |= self.compose(input); // E101-M5
        let sub = entered.and_then(|f| submit(&mut self.doc, f, true, &mut mutated));
        // E99-M5: in a frame's text input, the frame's form.
        let sub = sub.filter(|s| !entered.is_some_and(|f| self.framed(f, s, &mut mutated)));
        let sub = sub.filter(|s| self.may_go(&s.url, s.asker.as_ref()));
        if sub.is_some_and(|s| {
            self.navigate(s.url, None, (false, false), s.post.as_ref(), s.asker.as_ref(), &mut mutated)
        }) {
            tick = 0.0;
        }
        // E105-M3b: `rendered_w` 0: a document not painted yet.
        let painted = (self.rendered_w != 0).then(|| self.page.height() as f32);
        mutated |= self.doc.set_view((w as f32, h as f32), self.scroll.floor(), painted);
        if self.zoom != self.told_zoom {
            self.told_zoom = self.zoom;
            mutated |= self.doc.set_zoom(self.zoom);
        }
        mutated |= self.doc.advance(tick);

        // What the scripts asked for, in order (E81-M4). The first navigation
        // wins; the others of this frame are dropped.
        let mut navigated = false;
        for request in self.doc.take_requests() {
            let (mut asker, mut replace) = (None, false); // E143-M9
            let (url, idx, reload) = match request {
                // E108-M5: the document has it and fired its events.
                HostRequest::Focused(f) => {
                    // E108-M6: painted again, so a click finds the caret's box.
                    mutated |= self.state.focus != f;
                    self.script_focus(f);
                    self.applied.focus = f;
                    if let Some(r) = f.and_then(|n| box_of(&self.info.hit, n)) {
                        self.show(r, (w, h));
                    }
                    continue;
                }
                HostRequest::Picker(n) => {
                    self.open_popup(n);
                    if let Some(p) = &mut self.popup {
                        p.was_down = input.left_down; // the press that asked for it
                    }
                    continue;
                }
                HostRequest::Focus(f) => {
                    // No ring: it is not keyboard focus (E114-M4: but for
                    // an arrow key's radio).
                    self.script_focus(f);
                    if arrow_used {
                        self.ring = f;
                    }
                    if let Some(r) = f.and_then(|n| box_of(&self.info.hit, n)) {
                        self.show(r, (w, h));
                    }
                    continue;
                }
                // E105-M3b: clamped below, once the page is painted.
                HostRequest::Scroll(x, y) => {
                    self.restore = None; // E180-M1
                    self.stop_fling();
                    (self.left, self.scroll) = (x, y);
                    continue;
                }
                HostRequest::Written => {
                    self.written += 1;
                    self.retitle = true;
                    continue;
                }
                // The script changed its own URL: an entry, but no load, no
                // scroll and no navigation (E85-M5).
                HostRequest::ManualScroll(manual) => {
                    self.history[self.cur].manual = manual;
                    continue;
                }
                HostRequest::PushState { url, replace, id, jump } => {
                    let old = &mut self.history[self.cur];
                    old.scroll = self.scroll; // E180-M1
                    let (doc, manual, scroll) = (old.doc, old.manual, self.scroll);
                    let state = Some(id);
                    if jump {
                        self.jump = Some(url.fragment().unwrap_or("").to_string());
                        self.restore = None;
                    }
                    if replace {
                        self.history[self.cur] = Entry { url, doc, state, scroll, manual };
                    } else {
                        self.history.truncate(self.cur + 1);
                        self.history.push(Entry { url, doc, state, scroll, manual });
                        self.cur += 1;
                    }
                    self.retitle = true;
                    continue;
                }
                _ if navigated || self.redirects >= REDIRECTS => continue,
                HostRequest::Navigate(url, from, _) if !self.may_go(&url, from.as_ref()) => continue,
                HostRequest::Navigate(url, from, instead) => {
                    (asker, replace) = (from, instead);
                    (url, None, false)
                }
                // E108-M1: a POST carries its data, so it navigates here.
                HostRequest::Submit(node) => {
                    let sub = self.doc.form_request(node);
                    let sub = sub.filter(|s| self.may_go(&s.url, s.asker.as_ref()));
                    let Some(sub) = sub else { continue };
                    navigated = true;
                    let (post, asker) = (sub.post.as_ref(), sub.asker.as_ref());
                    if self.navigate(sub.url, None, (false, false), post, asker, &mut mutated) {
                        self.redirects += 1;
                        break;
                    }
                    continue;
                }
                HostRequest::Reload => (self.history[self.cur].url.clone(), Some(self.cur), true),
                HostRequest::HistoryGo(n) => {
                    let i = self.cur.checked_add_signed(n as isize);
                    let Some(i) = i.filter(|&i| i < self.history.len()) else {
                        continue;
                    };
                    // `history.go(0)` reloads.
                    (self.history[i].url.clone(), Some(i), n == 0)
                }
            };
            navigated = true;
            if self.navigate(url, idx, (reload, replace), None, asker.as_ref(), &mut mutated) {
                self.redirects += 1;
                // The remaining requests are about the old document.
                break;
            }
        }

        // The wheel scrolls the innermost scroller under the pointer that can
        // still move, else the page (E82-M4).
        let mut wheel = (-input.wheel_x / 10.0 * LINE, -input.wheel_y / 10.0 * LINE);
        // E108-M5: a cancelled `wheel` event scrolls nothing. The events of
        // one turn (no pause of 500 ms, the pointer still) go to its first
        // target, and to none once that left the document (UI Events "wheel
        // event transactions").
        let latched = self.wheel_target.filter(|&(_, at, pos)| self.elapsed - at < 0.5 && pos == mouse);
        let target = latched.map_or(over, |(n, ..)| Some(n));
        if let Some(n) = target.filter(|_| wheel != (0.0, 0.0)) {
            self.wheel_target = Some((n, self.elapsed, mouse));
            let (prevented, changed) = match self.doc.connected(n) {
                true => self.doc.wheel(n, client, self.scroll, wheel),
                false => (false, false),
            };
            mutated |= changed;
            if prevented {
                wheel = (0.0, 0.0);
            }
        }
        if let Some((x, y)) = mouse.filter(|_| wheel != (0.0, 0.0)) {
            let y = y + self.scroll;
            let within = |s| over.is_some_and(|n| self.doc.within(n, s));
            let under = self.info.scrollers.iter().rev().filter(|(r, s)| holds(r, x, y) && within(*s));
            let under: Vec<NodeId> = under.map(|s| s.1).collect();
            if let Some(n) = under.into_iter().find(|&n| self.doc.scroll_by(n, wheel.0, wheel.1)) {
                self.doc.scroll_ended(Some(n), false);
                mutated = true;
                wheel = (0.0, 0.0);
            }
        }

        // shortcut: a width change or animation frame redoes style → layout →
        // paint for the whole page synchronously; upgrade to incremental
        // relayout/repaint (+ resize debounce) when it lags.
        // shortcut: on a page with state-dependent rules every hover/active/
        // focus/target change re-renders the whole page; upgrade to
        // incremental restyle when pointer movement lags.
        let mut restyle = mutated;
        // Dropped when the focus moved on since the press, or on a load.
        let place = place.filter(|&(n, _)| self.rendered_w != 0 && self.state.focus == Some(n));
        // `place_caret` needs a render in which the control is focused.
        restyle |= place.is_some_and(|(n, _)| self.applied.focus != Some(n));
        if self.state != self.applied {
            // A load resets both, so it fires no focus events.
            let (old, new) = (self.applied.focus, self.state.focus);
            restyle |= self.doc.set_interaction(self.state);
            self.applied = self.state;
            // The net focus change of the frame, after the document knows it.
            // shortcut: fired at the end of the frame, so after the `click` /
            // key events that moved the focus, and what the handlers request
            // is acted on a frame later; fire it where the focus moves when
            // the order matters to a page.
            if old != new {
                restyle |= self.doc.focus_moved(old, new);
            }
        }
        let mut title = None;
        let loaded = self.rendered_w == 0;
        let moves = self.info.animated || self.doc.animating(self.elapsed); // E139-M16
        if w != self.rendered_w || moves || restyle {
            let rows = band_around(self.scroll, h);
            // E103-M5: onto the pixmap shown (the document checks that it
            // is the frame before with these rows; else it replaces it).
            let (width, at, have) = (w as f32, self.elapsed, &mut self.page);
            if let Some(info) = self.doc.render_changed_into(width, at, rows.clone(), have) {
                self.info = info;
                self.band = rows;
                self.composed = None;
                // E153-M3: the events are fired a frame later, as Chrome does.
                if self.state.focus.is_some_and(|f| self.doc.loses_focus(f)) {
                    self.state.focus = None;
                }
            }
            self.rendered_w = w;
        }
        let retitle = std::mem::take(&mut self.retitle) && self.info.title.is_none();
        if loaded || retitle {
            let url = self.history[self.cur].url.as_str();
            title = Some(format!(
                "{} — starfish",
                self.info.title.as_deref().unwrap_or(url)
            ));
        }
        // In the same frame, so the caret never shows at the end of a control
        // the click just focused.
        if place.is_some_and(|(n, at)| self.doc.place_caret(n, at)) {
            self.band = band_around(self.scroll, h);
            (self.page, self.info) = self.doc.render(w as f32, self.elapsed, self.band.clone());
            self.composed = None;
        }
        self.drop_text(); // E181-M2
        // After the render: the anchors come from the page just rendered.
        if let Some(y) = self
            .jump
            .take()
            .and_then(|f| anchor_y(&self.info.anchors, &f))
        {
            self.scroll = y;
        }
        // E180-M1: as far as the page reaches by now, unless somebody scrolled.
        if let Some(r) = self.restore.take().filter(|r| r.at.is_none_or(|at| at == self.scroll)) {
            self.scroll = clamp_scroll(r.to, self.page.height(), h);
            if self.scroll != r.to && r.left > 0.0 {
                self.restore = Some(Restore { at: Some(self.scroll), left: r.left - input.dt, ..r });
            }
        }

        let before = self.scroll;
        self.scroll += wheel.1;
        let mut aside = wheel.0;
        // Navigation keys belong to a focused text control, not the page.
        // shortcut: PageUp / PageDown do nothing there; move the caret by pages when
        // a long text is edited so.
        let in_text = self.state.focus.and_then(|f| self.doc.text_control(f));
        let pressed = |k| {
            in_text.is_none()
                && !(arrow_used && matches!(k, Key::Up | Key::Down | Key::Left | Key::Right))
                && !taken_keys.contains(&k)
                && pressed(k)
        };
        let way = |on: bool, back: bool| f32::from(u8::from(on)) - f32::from(u8::from(back));
        // (With Alt they go through the history.)
        let x = way(!input.alt && pressed(Key::Right), !input.alt && pressed(Key::Left)) * LINE;
        let lines = way(pressed(Key::Down), pressed(Key::Up)) * LINE;
        let pages = way(pressed(Key::PageDown) || (!space_used && pressed(Key::Space)), pressed(Key::PageUp));
        let end = way(pressed(Key::End), pressed(Key::Home)) * f32::MAX;
        let by = |height: f32| lines + pages * height * 0.9 + end;
        if (x, by(1.0)) != (0.0, 0.0) {
            // E226-M6: what has the focus in it is scrolled, as far as that goes.
            // shortcut: not what was clicked last; as Chrome when a page shows it.
            let focus = self.state.focus;
            let within = |s| focus.is_some_and(|f| self.doc.within(f, s));
            let around: Vec<_> = self.info.scrollers.iter().rev().filter(|(_, s)| within(*s)).cloned().collect();
            let scrolled = around.into_iter().find(|(r, s)| self.doc.scroll_by(*s, x, by(r.height)));
            if let Some((_, s)) = scrolled {
                self.doc.scroll_ended(Some(s), true);
                self.dirty = true;
            } else {
                aside += x;
                self.scroll = (self.scroll + by(h as f32)).clamp(f32::MIN, f32::MAX);
                self.doc.scroll_ended(None, true);
            }
        }
        if self.zoom != Zoom::NONE && (aside != 0.0 || self.scroll != before) {
            let by = self.scroll - before;
            self.scroll = before;
            self.pan_page((aside, by));
        } else {
            self.left += aside;
        }
        match (self.drag, input.mouse_clamped) {
            (Some((false, grab)), Some((_, my))) => self.scroll = drag_scroll(my, grab, self.page.height(), h),
            (Some((true, grab)), Some((mx, _))) => self.left = drag_scroll(mx, grab, self.width(), w),
            _ => {}
        }
        self.left = clamp_scroll(self.left, self.width(), w);
        self.scroll = clamp_scroll(self.scroll, self.page.height(), h);
        // E96-M3: the view left the rasterised rows → rasterise around it.
        let covered = band_covers(&self.band, self.scroll, h, self.page.height());
        if !covered {
            self.band = band_around(self.scroll, h);
        }
        // E108-M8: and what stays in the window is painted where it is now.
        if self.doc.scroll_to(self.scroll.floor()) | self.doc.scroll_x(self.left.floor()) {
            let rows = self.band.clone();
            if let Some(info) = self.doc.render_changed_into(w as f32, self.elapsed, rows, &mut self.page) {
                self.info = info;
                self.composed = None;
            }
        } else if !covered {
            if let Some(page) = self.doc.raster(self.band.clone()) {
                self.page = page;
                self.composed = None;
            }
        }

        // Keyboard focus gets a ring from the shell (there is no UA focus
        // style); a click moves `state.focus` away from `ring` and hides it.
        let ring = self
            .ring
            .filter(|_| self.ring == self.state.focus)
            .and_then(|n| box_of(&self.info.hit, n));
        // The caret blinks on the frame clock and is solid right after it
        // moved (typing, deletion, focus entering a text control).
        if self.info.caret != self.caret {
            self.caret = self.info.caret;
            self.caret_time = 0.0;
        } else if self.caret.is_some() {
            self.caret_time = (self.caret_time + input.dt) % 1.0;
        }
        let caret = self.caret.filter(|_| caret_on(self.caret_time));
        // E108-M3: the same as the last frame → the buffer stays. An open
        // popup is drawn over it, so what is under it comes back afterwards.
        let now = Some(Composed { scroll: self.scroll.floor(), size: (w, h), ring, caret, image: self.image_place() });
        let again = self.composed != now || self.popup.is_some();
        if again {
            self.composed = now.filter(|_| self.popup.is_none());
            self.compose_window(w, h, ring, caret);
        }
        if self.zoom != Zoom::NONE && (again || self.zoomed.1 != self.zoom) {
            self.zoom.show(&self.buf, w, &mut self.zoomed.0);
        }
        self.zoomed.1 = self.zoom;
        Output {
            frame: self.pixels(),
            title,
            hand_cursor,
        }
    }

    /// E197-M1: how wide the page is, in whole pixels.
    fn width(&self) -> u32 {
        self.info.width as u32
    }

    /// Scroll the box `r`, as last painted, into the window.
    fn show(&mut self, r: Rect, (w, h): (usize, usize)) {
        self.scroll = scroll_into_view(self.scroll, r.y, r.height, h);
        self.left += scroll_into_view(0.0, r.x, r.width, w);
    }

    /// The window: the page with the overlays the shell draws itself.
    fn compose_window(&mut self, w: usize, h: usize, ring: Option<Rect>, caret: Option<Rect>) {
        blit(&self.page, self.scroll as usize, w, h, &mut self.buf);
        if let Some(mut r) = ring {
            r.y -= self.scroll.floor();
            draw_ring(&mut self.buf, w, h, r);
        }
        if let Some(mut r) = caret {
            r.y -= self.scroll.floor();
            draw_caret(&mut self.buf, w, h, r);
        }
        if let Some((tx, ty, tw, th)) = thumb_rect(self.scroll, self.page.height(), w, h) {
            for row in ty..ty + th {
                for p in &mut self.buf[row * w + tx..][..tw] {
                    // 50% of 0x404040 over the pixel.
                    *p = ((*p >> 1) & 0x007F_7F7F) + 0x0020_2020;
                }
            }
        }
        // E197-M1
        if let Some((ty, tx, th, tw)) = thumb_rect(self.left, self.width(), h, w) {
            for row in ty..ty + th {
                for p in &mut self.buf[row * w + tx..][..tw] {
                    *p = ((*p >> 1) & 0x007F_7F7F) + 0x0020_2020;
                }
            }
        }
        self.draw_popup(w, h); // E101-M5
        self.draw_image(w, h); // E179-M2
    }
}

#[cfg(test)]
#[path = "shell_tests.rs"]
mod e2e;

#[cfg(test)]
#[path = "shell_mock_tests.rs"]
mod mock;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scroll_clamps_to_page() {
        assert_eq!(clamp_scroll(-5.0, 1000, 600), 0.0);
        assert_eq!(clamp_scroll(250.0, 1000, 600), 250.0);
        assert_eq!(clamp_scroll(f32::MAX, 1000, 600), 400.0);
        // Page shorter than the window: nothing to scroll.
        assert_eq!(clamp_scroll(50.0, 300, 600), 0.0);
    }

    #[test]
    fn link_hit_test() {
        let url = |s| Url::parse(s).unwrap();
        let rect = |x, y| Rect {
            x,
            y,
            width: 50.0,
            height: 20.0,
        };
        let links = [
            (rect(10.0, 10.0), url("http://a.test/")),
            (rect(10.0, 900.0), url("http://b.test/")),
        ];
        assert_eq!(link_at(&links, 10.0, 10.0), Some(&links[0].1));
        // Right/bottom edges are exclusive.
        assert_eq!(link_at(&links, 60.0, 10.0), None);
        assert_eq!(link_at(&links, 5.0, 15.0), None);
        // Page-space y: a click at window y=5 scrolled by 900 hits the 2nd link.
        assert_eq!(link_at(&links, 20.0, 5.0 + 900.0), Some(&links[1].1));
    }

    #[test]
    fn node_hit_test() {
        let rect = |x, y, width, height| Rect {
            x,
            y,
            width,
            height,
        };
        let n = NodeId::from_index;
        // body ⊃ div ⊃ span, then a sibling box below.
        let hit = [
            (rect(0.0, 0.0, 100.0, 100.0), n(1)),
            (rect(10.0, 10.0, 50.0, 50.0), n(2)),
            (rect(20.0, 20.0, 10.0, 10.0), n(3)),
            (rect(0.0, 200.0, 100.0, 20.0), n(4)),
        ];
        // Innermost containing box wins.
        assert_eq!(node_at(&hit, 25.0, 25.0), Some(n(3)));
        assert_eq!(node_at(&hit, 15.0, 15.0), Some(n(2)));
        assert_eq!(node_at(&hit, 5.0, 5.0), Some(n(1)));
        assert_eq!(node_at(&hit, 50.0, 210.0), Some(n(4)));
        // Left/top edges are inclusive, right/bottom exclusive.
        assert_eq!(node_at(&hit, 20.0, 20.0), Some(n(3)));
        assert_eq!(node_at(&hit, 30.0, 25.0), Some(n(2)));
        assert_eq!(node_at(&hit, 25.0, 30.0), Some(n(2)));
        assert_eq!(node_at(&hit, 100.0, 50.0), None);
        // Outside every box.
        assert_eq!(node_at(&hit, 50.0, 150.0), None);
        assert_eq!(node_at(&[], 0.0, 0.0), None);
    }

    #[test]
    fn ring_is_outside_the_rect_and_clipped() {
        let (w, h) = (10, 10);
        let mut buf = vec![0u32; w * h];
        let r = Rect {
            x: 4.0,
            y: 4.0,
            width: 2.0,
            height: 2.0,
        };
        draw_ring(&mut buf, w, h, r);
        let ring = 0x0000_66CC;
        assert_eq!(buf[2 * w + 2], ring); // outer corner
        assert_eq!(buf[3 * w + 5], ring); // inner ring row
        assert_eq!(buf[4 * w + 4], 0); // the rect itself is untouched
        assert_eq!(buf[w + 1], 0); // outside the ring
                                   // Partly / fully off-screen rects must not panic.
        let off = |x, y| Rect {
            x,
            y,
            width: 5.0,
            height: 5.0,
        };
        draw_ring(&mut buf, w, h, off(-3.0, 8.0));
        draw_ring(&mut buf, w, h, off(50.0, -50.0));
    }

    #[test]
    fn caret_phase() {
        for (t, on) in [
            (0.0, true),
            (0.49, true),
            (0.5, false),
            (0.99, false),
            (1.0, true),
            (1.49, true),
            (1.5, false),
        ] {
            assert_eq!(caret_on(t), on, "{t}");
        }
    }

    #[test]
    fn caret_is_at_least_1px_and_clipped() {
        let (w, h) = (10, 10);
        let rect = |x, y, width, height| Rect {
            x,
            y,
            width,
            height,
        };
        let (white, black) = (0x00FF_FFFF, 0);
        let draw = |r| {
            let mut buf = vec![white; w * h];
            draw_caret(&mut buf, w, h, r);
            (0..w * h).filter(|&i| buf[i] == black).collect::<Vec<_>>()
        };
        // Sub-pixel width → one column, rows 2..5.
        assert_eq!(draw(rect(3.2, 2.0, 0.1, 3.0)), [23, 33, 43]);
        assert_eq!(draw(rect(3.0, 2.0, 0.0, 1.0)), [23]);
        // Negative coordinates and the window edges clip.
        assert_eq!(draw(rect(-1.0, -2.0, 2.0, 3.0)), [0]);
        assert_eq!(draw(rect(9.0, 8.0, 5.0, 5.0)), [89, 99]);
        // Fully off-screen: nothing, no panic.
        assert!(draw(rect(-5.0, 2.0, 1.0, 3.0)).is_empty());
        assert!(draw(rect(10.0, 2.0, 1.0, 3.0)).is_empty());
        assert!(draw(rect(3.0, 50.0, 1.0, 3.0)).is_empty());
        assert!(draw(rect(3.0, -50.0, 1.0, 3.0)).is_empty());
    }

    #[test]
    fn thumb_geometry() {
        // Page fits → no thumb.
        assert_eq!(thumb_rect(0.0, 600, 800, 600), None);
        // 8px wide at the right edge, proportional height, top at scroll 0.
        assert_eq!(thumb_rect(0.0, 1200, 800, 600), Some((792, 0, 8, 300)));
        // Max scroll → flush with the bottom.
        let (_, y, _, h) = thumb_rect(600.0, 1200, 800, 600).unwrap();
        assert_eq!(y + h, 600);
        // Huge page → minimum height.
        assert_eq!(thumb_rect(0.0, 1_000_000, 800, 600).unwrap().3, 24);
        // Tiny windows don't overflow.
        assert_eq!(thumb_rect(50.0, 100, 3, 10), Some((0, 0, 3, 10)));
        assert_eq!(thumb_rect(0.0, 100, 0, 0), Some((0, 0, 0, 0)));
    }

    #[test]
    fn anchor_lookup() {
        let anchors = [
            ("sec".to_string(), 300.0),
            ("sec".to_string(), 900.0),
            ("top".to_string(), 50.0),
        ];
        // First match wins.
        assert_eq!(anchor_y(&anchors, "sec"), Some(300.0));
        // A real `top` anchor beats the fallback.
        assert_eq!(anchor_y(&anchors, "top"), Some(50.0));
        assert_eq!(anchor_y(&anchors, ""), Some(0.0));
        assert_eq!(anchor_y(&anchors[..2], "top"), Some(0.0));
        assert_eq!(anchor_y(&anchors, "nope"), None);
    }

    #[test]
    fn scroll_into_view_cases() {
        // Fully visible (edges included) → unchanged.
        assert_eq!(scroll_into_view(100.0, 100.0, 20.0, 600), 100.0);
        assert_eq!(scroll_into_view(100.0, 680.0, 20.0, 600), 100.0);
        // Starts above → top-aligned.
        assert_eq!(scroll_into_view(100.0, 90.0, 20.0, 600), 90.0);
        // Ends below → bottom-aligned.
        assert_eq!(scroll_into_view(100.0, 690.0, 20.0, 600), 110.0);
        // Taller than the window → top-aligned, from either side.
        assert_eq!(scroll_into_view(0.0, 300.0, 900.0, 600), 300.0);
        assert_eq!(scroll_into_view(500.0, 300.0, 900.0, 600), 300.0);
    }

    #[test]
    fn focused_link_lookup() {
        let rect = |y| Rect {
            x: 10.0,
            y,
            width: 50.0,
            height: 20.0,
        };
        let n = NodeId::from_index;
        let info = PageInfo {
            links: vec![(rect(100.0), Url::parse("http://b.test/").unwrap())],
            hit: vec![(rect(10.0), n(1)), (rect(100.0), n(2))],
            ..PageInfo::default()
        };
        assert_eq!(link_of(&info, n(2)), Some(&info.links[0].1));
        // A focused non-link, and a node without a box.
        assert_eq!(link_of(&info, n(1)), None);
        assert_eq!(link_of(&info, n(3)), None);
    }

    #[test]
    fn same_document_ignores_fragment() {
        let same = |a, b| same_document(&Url::parse(a).unwrap(), &Url::parse(b).unwrap());
        assert!(same("http://a.test/p?q=1#x", "http://a.test/p?q=1"));
        assert!(same("http://a.test/p#x", "http://a.test/p#y"));
        assert!(!same("http://a.test/p#x", "http://a.test/q#x"));
        assert!(!same("http://a.test/p?q=1", "http://a.test/p?q=2"));
    }

    #[test]
    fn thumb_drag() {
        // 1200px page in a 600px window: 300px thumb, 300px track, max scroll 600.
        assert_eq!(drag_scroll(0.0, 0.0, 1200, 600), 0.0);
        assert_eq!(drag_scroll(300.0, 0.0, 1200, 600), 600.0);
        // The grab offset is subtracted; positions off the track clamp.
        assert_eq!(drag_scroll(170.0, 20.0, 1200, 600), 300.0);
        assert_eq!(drag_scroll(-50.0, 20.0, 1200, 600), 0.0);
        assert_eq!(drag_scroll(9999.0, 20.0, 1200, 600), 600.0);
        // Round trip with `thumb_rect`: holding the thumb still keeps the scroll.
        for scroll in [0.0, 100.0, 250.0, 600.0] {
            let (_, y, _, _) = thumb_rect(scroll, 1200, 800, 600).unwrap();
            assert_eq!(drag_scroll(y as f32 + 7.0, 7.0, 1200, 600), scroll);
        }
        // Page fits → nothing to scroll; a thumb filling the window doesn't
        // divide by zero.
        assert_eq!(drag_scroll(10.0, 0.0, 300, 600), 0.0);
        assert_eq!(drag_scroll(0.0, 0.0, 100, 10), 0.0);
    }

    #[test]
    fn blit_slices_composites_and_pads() {
        // 2×3 page: row 0 opaque red, row 1 opaque blue, row 2 transparent.
        let mut page = Pixmap::new(2, 3).unwrap();
        page.data_mut()[..16].copy_from_slice(&[
            255, 0, 0, 255, 255, 0, 0, 255, // red
            0, 0, 255, 255, 0, 0, 255, 255, // blue
        ]);
        let mut buf = Vec::new();
        // 3×3 window scrolled by one row: blue, transparent→white, past-end→white;
        // the third column is beyond the page → white.
        blit(&page, 1, 3, 3, &mut buf);
        let (b, w) = (0x0000_00FF, 0x00FF_FFFF);
        assert_eq!(buf, [b, b, w, w, w, w, w, w, w]);
    }
}

#[cfg(test)]
mod e96_tests {
    use super::*;

    #[test]
    fn band_is_the_view_and_half_a_window_each_side() {
        assert_eq!(band_around(0.0, 600), 0..900);
        assert_eq!(band_around(100.5, 600), 0..1000);
        assert_eq!(band_around(1000.0, 600), 700..1900);
        assert_eq!(band_around(-5.0, 10), 0..15);
    }

    #[test]
    fn band_covers_the_rows_blit_shows() {
        let band = 700..1900;
        assert!(band_covers(&band, 700.0, 600, 5000));
        assert!(band_covers(&band, 1300.0, 600, 5000));
        assert!(band_covers(&band, 1300.9, 600, 5000)); // blit starts at row 1300
        assert!(!band_covers(&band, 1301.0, 600, 5000));
        assert!(!band_covers(&band, 699.0, 600, 5000));
        // Rows past the page end are not shown.
        assert!(band_covers(&band, 1500.0, 600, 1900));
        assert!(band_covers(&(0..900), 0.0, 600, 300));
        // Before any render.
        assert!(!band_covers(&(0..0), 0.0, 600, 1));
    }
}
