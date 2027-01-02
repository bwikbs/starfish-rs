//! A loaded [`Page`] as the [`Shell`](crate::shell::Shell) sees it (E105-M1: was in
//! the `starfish` program), and how one is fetched.

use std::ops::Range;

use starfish_net::csp::Asker; // E143-M9
use starfish_net::watch::{load_as, MAIN}; // E184-M1
use starfish_net::{CachingLoader, LoadError, ResourceLoader, RouterLoader};
use starfish_paint::{Pointer, TouchAction, TouchPoint}; // E177
use starfish_paint::{
    CaretMove, HostRequest, Interaction, MediaPrefs, NodeId, Page, PageInfo, Pixmap, SelectOption,
    Submission, Url,
};

use crate::shell::{Doc, Post, Zoom};

/// A fetched document, not parsed yet.
pub struct Fetched {
    loader: CachingLoader<RouterLoader>,
    url: Url,
    resource: starfish_net::Resource,
}

/// Fetch a document. One `router` serves a whole session, so its HTTP agent
/// (and the cookies it keeps) survives navigation; each document gets its own
/// cache, which dedupes fetches by URL across re-renders, and a reload really
/// re-fetches.
pub fn fetch(router: &RouterLoader, url: &Url, post: Option<&Post>) -> Result<Fetched, LoadError> {
    let loader = CachingLoader::new(router.clone());
    let resource = load_as(MAIN, || match post {
        Some((content_type, body)) => loader.post(url, content_type, body),
        None => loader.document(url, &|_| true),
    })?;
    Ok(Fetched { loader, url: url.clone(), resource })
}

impl Fetched {
    /// The response's headers, names in lower case; none for a file.
    pub fn headers(&self) -> &[(String, String)] {
        &self.resource.headers
    }

    /// Parse the document, load what it refers to and run its scripts. `live`
    /// keeps the script context for events; without it the scripts run once,
    /// to the end.
    pub fn into_page(self, live: bool, width: f32, prefs: MediaPrefs) -> Page<'static> {
        let Fetched { loader, url, resource } = self;
        // Resolve relative sub-resources against the final (post-redirect)
        // URL so a 302 doesn't drop the page's relative CSS/images.
        let base = resource.final_url.as_ref().unwrap_or(&url);
        // E98-M2: BOM / Content-Type charset / `<meta charset>` sniffing.
        let (html, enc) =
            starfish_net::decode_html(&resource.bytes, resource.content_type.as_deref());
        let headers = &resource.headers;
        if live {
            let loader = std::rc::Rc::new(loader);
            Page::load_live_encoded(&html, enc, headers, base, width, loader, prefs)
        } else {
            Page::load_encoded(&html, enc, headers, base, width, loader, prefs)
        }
    }
}

/// The page a view shows for `url` when it failed to load: the URL and
/// the `reason`, an untrusted certificate called out as such.
pub fn error_page(url: &Url, reason: &str) -> String {
    let esc = |s: &str| {
        s.replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;")
    };
    let host = esc(url.host_str().unwrap_or(url.as_str()));
    // rustls words every certificate it refuses this way.
    let cert = if reason.contains("invalid peer certificate") {
        "<p><b>The site's certificate is not trusted.</b>"
    } else {
        ""
    };
    format!(
        "<!DOCTYPE html><title>Can't open {host}</title><h1>Can't open {host}</h1>{cert}\
         <p>{}<p>{}",
        esc(url.as_str()),
        esc(reason)
    )
}

/// A loaded page as the window shell sees it; `at_seconds` (`--at`) offsets
/// its animation clock.
pub struct PageDoc {
    pub page: Page<'static>,
    pub at_seconds: f32,
}

impl Doc for PageDoc {
    // E96-M3: the window rasterises only the rows it shows (and a margin).
    fn render(&self, width: f32, seconds: f32, rows: Range<u32>) -> (Pixmap, PageInfo) {
        self.page
            .render_rows(width, self.at_seconds + seconds, Some(rows))
    }
    fn render_changed(
        &self,
        width: f32,
        seconds: f32,
        rows: Range<u32>,
    ) -> Option<(Pixmap, PageInfo)> {
        let at = self.at_seconds + seconds;
        self.page.render_changed_rows(width, at, Some(rows))
    }
    // E103-M5
    fn render_changed_into(
        &self,
        width: f32,
        seconds: f32,
        rows: Range<u32>,
        have: &mut Pixmap,
    ) -> Option<PageInfo> {
        let at = self.at_seconds + seconds;
        self.page.render_changed_into(width, at, Some(rows), have)
    }
    fn animating(&self, seconds: f32) -> bool {
        self.page.animating(self.at_seconds + seconds) // E139-M16
    }
    fn raster(&self, rows: Range<u32>) -> Option<Pixmap> {
        self.page.raster_rows(rows)
    }
    fn set_interaction(&mut self, i: Interaction) -> bool {
        self.page.set_interaction(i)
    }
    fn shape_at(&self, svg: NodeId, page: (f32, f32)) -> Option<NodeId> {
        self.page.shape_at(svg, self.page.on_page(page))
    }
    fn focusable_ancestor(&self, node: NodeId) -> Option<NodeId> {
        self.page.focusable_ancestor(node)
    }
    fn fragment_target(&self, fragment: &str) -> Option<NodeId> {
        self.page.fragment_target(fragment)
    }
    fn next_focusable(&self, current: Option<NodeId>, reverse: bool) -> Option<NodeId> {
        self.page.next_focusable(current, reverse)
    }
    fn event_with(&mut self, node: NodeId, ty: &str, init: &[(&str, &str)]) -> (bool, bool) {
        self.page.dispatch_event_with(node, ty, init)
    }
    fn activation_target(&self, node: NodeId) -> Option<NodeId> {
        self.page.activation_target(node)
    }
    fn text_control(&self, node: NodeId) -> Option<bool> {
        self.page.text_control(node)
    }
    fn activate(&mut self, node: NodeId) -> bool {
        self.page.activate(node)
    }
    fn labeled(&self, node: NodeId) -> Option<NodeId> {
        self.page.labeled(node)
    }
    fn shows(&self, node: NodeId) -> bool {
        self.page.shows(node)
    }
    fn loses_focus(&self, node: NodeId) -> bool {
        self.page.loses_focus(node)
    }
    fn body(&self) -> Option<NodeId> {
        let doc = self.page.document(); // E108-M5
        let html = doc.children(doc.root()).into_iter().find(|&c| doc.tag_name(c).is_some())?;
        doc.children(html).into_iter().find(|&c| doc.tag_name(c) == Some("body"))
    }
    fn pre_activate(&mut self, node: NodeId) -> Option<Vec<(NodeId, bool)>> {
        self.page.pre_activate(node) // E108-M5
    }
    fn undo_activation(&mut self, node: NodeId, before: &[(NodeId, bool)]) {
        self.page.undo_activation(node, before)
    }
    fn insert_text(&mut self, node: NodeId, text: &str) -> bool {
        self.page.insert_text(node, text)
    }
    fn delete_backward(&mut self, node: NodeId) -> bool {
        self.page.delete_backward(node)
    }
    fn has_selection(&self, node: NodeId) -> bool {
        self.page.has_selection(node)
    }
    fn delete_word(&mut self, node: NodeId, forward: bool) -> bool {
        self.page.delete_word(node, forward)
    }
    fn delete_forward(&mut self, node: NodeId) -> bool {
        self.page.delete_forward(node)
    }
    fn move_caret(&mut self, node: NodeId, to: CaretMove) -> bool {
        self.page.move_caret(node, to)
    }
    // E101-M4
    fn editing_host(&self, node: NodeId) -> bool {
        self.page.editing_host(node)
    }
    fn insert_paragraph(&mut self, node: NodeId, line_break: bool) -> bool {
        self.page.insert_paragraph(node, line_break)
    }
    fn place_caret(&mut self, node: NodeId, page: (f32, f32)) -> bool {
        self.page.place_caret(node, self.page.on_page(page))
    }
    fn set_modifiers(&mut self, held: [bool; 3]) {
        self.page.set_modifiers(held) // E105-M4
    }
    fn set_view(&mut self, size: (f32, f32), scroll_y: f32, page_height: Option<f32>) -> bool {
        self.page.set_view(size, scroll_y, page_height) // E105-M3b
    }
    fn set_zoom(&mut self, zoom: Zoom) -> bool {
        self.page.set_zoom(zoom.scale, zoom.at) // E185
    }
    fn scroll_to(&mut self, y: f32) -> bool {
        self.page.scroll_to(y) // E108-M8
    }
    fn scroll_x(&mut self, x: f32) -> bool {
        self.page.scroll_x(x) // E197-M1
    }
    fn advance(&mut self, seconds: f32) -> bool {
        self.page.advance(seconds)
    }
    fn take_requests(&mut self) -> Vec<HostRequest> {
        self.page.take_requests()
    }
    fn form_request(&self, node: NodeId) -> Option<Submission> {
        self.page.form_request(node)
    }
    fn submits(&self, node: NodeId, enter: bool) -> bool {
        self.page.submits(node, enter)
    }
    fn caret_place(&self, over: NodeId, at: Option<starfish_paint::Position>) -> Option<starfish_paint::Position> {
        self.page.caret_place(over, at)
    }
    fn leave(&mut self) {
        self.page.leave();
    }
    fn traverse(&mut self, url: &Url, id: Option<u32>, new: bool) -> (bool, bool) {
        self.page.traverse(url, id, new)
    }
    fn drag_source(&mut self, node: NodeId, page: (f32, f32)) -> Option<(NodeId, f32, bool)> {
        self.page.drag_source(node, self.page.on_page(page))
    }
    fn takes_text(&self, node: NodeId) -> bool {
        self.page.takes_text(node)
    }
    fn drop_text(&mut self, node: NodeId, page: (f32, f32)) -> bool {
        self.page.drop_text(node, self.page.on_page(page))
    }
    fn drag_event(&mut self, node: NodeId, ty: &str, other: Option<NodeId>, client: (f32, f32), scroll_y: f32) -> (bool, bool, bool) {
        self.page.drag_event(node, ty, other, client, scroll_y)
    }
    fn takes_space(&self, node: NodeId) -> bool {
        self.page.takes_space(node) // E153-M3
    }
    fn mouse(&mut self, node: NodeId, ty: &str, client: (f32, f32), scroll_y: f32) -> (bool, bool) {
        self.page.dispatch_mouse(node, ty, client, scroll_y)
    }
    fn raw_update(&mut self, node: NodeId, client: (f32, f32), scroll_y: f32) -> (bool, bool) {
        self.page.dispatch_mouse(node, "mouserawupdate", client, scroll_y)
    }
    fn mouse_button(&mut self, node: NodeId, ty: &str, button: i16, client: (f32, f32), scroll_y: f32) -> (bool, bool) {
        self.page.dispatch_button(node, ty, button, client, scroll_y)
    }
    fn pointer_moved(&mut self, left: &[NodeId], entered: &[NodeId], client: (f32, f32), scroll_y: f32) -> bool {
        self.page.pointer_moved(left, entered, client, scroll_y)
    }
    fn chain(&self, node: NodeId) -> Vec<NodeId> {
        self.page.chain(node)
    }
    fn within(&self, node: NodeId, scroller: NodeId) -> bool {
        self.page.within(node, scroller) // E197-M2
    }
    fn area_at(&self, img: NodeId, page: (f32, f32)) -> Option<NodeId> {
        self.page.area_at(img, self.page.on_page(page))
    }
    fn area_link(&self, node: NodeId) -> Option<(Url, Option<Asker>)> {
        self.page.area_link(node)
    }
    fn slider(&self, node: NodeId) -> Option<String> {
        self.page.slider(node)
    }
    fn slide(&mut self, node: NodeId, page: (f32, f32), press: bool) -> bool {
        self.page.slide(node, self.page.on_page(page), press)
    }
    fn slide_by_key(&mut self, node: NodeId, key: &str) -> Option<bool> {
        self.page.slide_by_key(node, key)
    }
    fn scroll_ended(&mut self, node: Option<NodeId>, onward: bool) {
        self.page.scroll_ended(node, onward)
    }
    fn hold_page(&mut self) {
        self.page.hold_page()
    }
    fn set_pointer(&mut self, pointer: Pointer, pointer_only: bool) {
        self.page.set_pointer(pointer, pointer_only)
    }
    fn captor(&mut self, node: NodeId, settle: bool) -> Option<NodeId> {
        self.page.captor(node, settle)
    }
    fn drop_pointer(&mut self, node: NodeId) {
        self.page.drop_pointer(node)
    }
    fn touch_action(&self, node: NodeId) -> TouchAction {
        self.page.touch_action(node)
    }
    fn touch(&mut self, target: NodeId, ty: &str, touches: &[TouchPoint], scroll_y: f32, cancelable: bool) -> (bool, bool) {
        self.page.dispatch_touch(target, ty, touches, scroll_y, cancelable)
    }
    fn focus_moved(&mut self, old: Option<NodeId>, new: Option<NodeId>) -> bool {
        self.page.focus_moved(old, new)
    }
    fn connected(&self, node: NodeId) -> bool {
        self.page.is_connected(node)
    }
    fn wheel(&mut self, node: NodeId, client: (f32, f32), scroll_y: f32, by: (f32, f32)) -> (bool, bool) {
        self.page.dispatch_wheel(node, client, scroll_y, by)
    }
    fn scroll_by(&mut self, node: NodeId, dx: f32, dy: f32) -> bool {
        self.page.scroll_by(node, dx, dy)
    }
    fn run_url(&mut self, url: &Url, asker: Option<&Asker>) -> bool {
        self.page.run_url(url, asker) // E143-M6
    }
    fn navigate_frame(&mut self, node: NodeId, to: &Submission) -> bool {
        self.page.navigate_frame(node, to) // E99-M5
    }
    // E101-M5
    fn select_options(&self, node: NodeId) -> Option<Vec<SelectOption>> {
        self.page.select_options(node)
    }
    fn choose_option(&mut self, node: NodeId, row: usize) -> bool {
        self.page.choose_option(node, row)
    }
    fn option_list(&self, rows: &[SelectOption], width: f32) -> Option<Pixmap> {
        Some(crate::shell::popup::render_list(rows, width))
    }
    // E101-M3
    fn extend_caret(&mut self, node: NodeId, to: CaretMove) -> bool {
        self.page.extend_caret(node, to)
    }
    fn select_all(&mut self, focus: Option<NodeId>) -> bool {
        self.page.select_all(focus)
    }
    fn copy_text(&self, focus: Option<NodeId>) -> String {
        self.page.copy_text(focus)
    }
    fn clipboard_event(
        &mut self,
        node: Option<NodeId>,
        ty: &str,
        data: (&str, &str),
    ) -> (bool, Option<(String, String)>, bool) {
        self.page.clipboard_event(node, ty, data)
    }
    fn copy_html(&self, focus: Option<NodeId>) -> String {
        self.page.copy_html(focus)
    }
    fn cut(&mut self, node: NodeId) -> bool {
        self.page.cut(node)
    }
    fn paste(&mut self, node: NodeId, text: &str, html: &str) -> bool {
        self.page.paste(node, text, html)
    }
    // E101-M2: the document selection.
    fn position_at(&self, page: (f32, f32)) -> Option<starfish_paint::Position> {
        self.page.position_at(self.page.on_page(page))
    }
    fn common(&self, a: NodeId, b: NodeId) -> Option<NodeId> {
        self.page.common(a, b)
    }
    fn keeps_selection(&self, node: NodeId) -> bool {
        self.page.keeps_selection(node)
    }
    fn selection(&self) -> Option<starfish_paint::DocSelection> {
        self.page.selection()
    }
    fn select(&mut self, selection: Option<starfish_paint::DocSelection>) -> bool {
        self.page.select(selection)
    }
    fn word_at(&self, at: starfish_paint::Position) -> Option<starfish_paint::DocSelection> {
        self.page.word_at(at)
    }
    fn block_at(&self, at: starfish_paint::Position) -> Option<starfish_paint::DocSelection> {
        self.page.block_at(at)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn error_page_names_the_url_and_reason_escaped() {
        let url = Url::parse("https://a.test/x?q=1&r=<b>").unwrap();
        let html = error_page(&url, "HTTP 404 for <x> & y");
        assert!(html.contains("<title>Can't open a.test</title>"));
        assert!(html.contains("<p>https://a.test/x?q=1&amp;r=%3Cb%3E<p>"));
        assert!(html.contains("HTTP 404 for &lt;x&gt; &amp; y"));
        assert!(!html.contains("certificate"));
        // A file has no host: its URL is the title.
        let file = Url::parse("file:///tmp/a&b.html").unwrap();
        assert!(
            error_page(&file, "x").contains("<title>Can't open file:///tmp/a&amp;b.html</title>")
        );
        let reason = "network error: io: invalid peer certificate: certificate expired";
        let html = error_page(&url, reason);
        assert!(html.contains("certificate is not trusted"));
        assert!(html.contains(reason));
    }
}
