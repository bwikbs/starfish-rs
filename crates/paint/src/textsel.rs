//! E101-M3: what a window shell needs for selecting in a text control and
//! for the clipboard: Shift+arrows, select all, the text to copy, and the
//! `copy` / `cut` / `paste` events. The selection itself is the document's
//! (`Document::text_selection`); `sel_at` / `step_caret` in `lib.rs` read
//! and move it.

use std::rc::Rc;

use crate::{frames, sel_at, text_value, CaretMove, Clipboard, DocSelection, NodeId, Page};
use crate::{NodeKind, Position};
use starfish_dom::editing::{self, Edit};

impl<'a> Page<'a> {
    /// Move the caret of the text control `node` like [`Page::move_caret`],
    /// keeping the other end of its selection (Shift+arrow / Home / End).
    /// Returns whether the selection changed.
    pub fn extend_caret(&mut self, node: NodeId, to: CaretMove) -> bool {
        self.step_caret(node, to, true)
    }

    /// Ctrl+A: select the whole value of the focused text control `focus`,
    /// else the contents of the document's body. Returns whether the
    /// selection changed.
    pub fn select_all(&mut self, focus: Option<NodeId>) -> bool {
        if let Some(node) = focus {
            if let Some(out) = frames::with(self, node, |p, n| p.select_all(Some(n))) {
                return out;
            }
            if let Some(value) = text_value(&self.doc, node) {
                return self.put_sel(node, &value, 0, value.chars().count());
            }
        }
        // E101-M6: in an editing host (E101-M4), the host's contents.
        let host = focus.and_then(|f| self.host_of(f));
        if let Some(host) = host {
            let (anchor, focus) = starfish_dom::editing::contents(&self.doc, host);
            return self.select(Some(DocSelection { anchor, focus }));
        }
        let Some(body) = self.body() else {
            return false;
        };
        let end = self.doc.children(body).len() as u32;
        let at = |offset| Position { node: body, offset };
        self.select(Some(DocSelection { anchor: at(0), focus: at(end) }))
    }

    /// What Ctrl+C / Ctrl+X take: the selected part of the focused text
    /// control `focus` (nothing from a password field), else the document
    /// selection's text.
    pub fn copy_text(&self, focus: Option<NodeId>) -> String {
        let Some(node) = focus else {
            return self.rendered_selection();
        };
        if let Some(text) = frames::peek(self, node, |p, n| p.copy_text(Some(n))) {
            return text;
        }
        let Some(value) = text_value(&self.doc, node) else {
            return self.rendered_selection();
        };
        if self.doc.get_attribute(node, "type").is_some_and(|t| t.eq_ignore_ascii_case("password")) {
            return String::new();
        }
        let (start, end, _) = sel_at(&self.doc, node, &value);
        value.chars().skip(start).take(end - start).collect()
    }

    /// E193-M1: whether something is selected in the text control `node`, or in the document.
    pub fn has_selection(&self, node: NodeId) -> bool {
        if let Some(out) = frames::peek(self, node, |p, n| p.has_selection(n)) {
            return out;
        }
        match text_value(&self.doc, node) {
            Some(value) => {
                let (start, end, _) = sel_at(&self.doc, node, &value);
                start < end
            }
            None => self.doc.selection().is_some_and(|s| s.anchor != s.focus),
        }
    }

    /// E191-M3: the selected text as it reads on the page.
    fn rendered_selection(&self) -> String {
        let frame = self.frame.borrow();
        match frame.as_ref().filter(|f| f.version == self.doc.mutation_version()) {
            Some(f) => starfish_layout::selected_text(&self.doc, &f.styled),
            None => starfish_layout::selected_text(&self.doc, &starfish_style::style_tree(&self.doc, &self.author)),
        }
    }

    /// E191-M2: the same as [`Page::copy_text`], as HTML; "" from a text control.
    pub fn copy_html(&self, focus: Option<NodeId>) -> String {
        let framed = focus.and_then(|n| frames::peek(self, n, |p, n| p.copy_html(Some(n))));
        if let Some(html) = framed {
            return html;
        }
        let control = focus.is_some_and(|n| matches!(self.doc.tag_name(n), Some("input" | "textarea")));
        if control { String::new() } else { crate::pasted::absolute(&self.doc.selected_html(), &self.base) }
    }

    /// E191-M1: Ctrl+X: what is selected in the text control or editing host `node` goes,
    /// between its events. Returns whether the document changed.
    pub fn cut(&mut self, node: NodeId) -> bool {
        if let Some(out) = frames::with(self, node, |p, n| p.cut(n)) {
            return out;
        }
        self.take_out(node, "deleteByCut")
    }

    /// E191-M1: Ctrl+V: `text`, whose HTML is `html`, goes into `node`. Returns as `cut`.
    pub fn paste(&mut self, node: NodeId, text: &str, html: &str) -> bool {
        if let Some(out) = frames::with(self, node, |p, n| p.paste(n, text, html)) {
            return out;
        }
        if let Some(host) = self.host_of(node) {
            let init = [("inputType", "insertFromPaste"), ("text/plain", text), ("text/html", html)];
            // E192-M2
            let nodes = Some(html).filter(|_| !editing::plain_text(&self.doc, host)).and_then(crate::pasted::clean);
            let edit = nodes.as_ref().map_or(Edit::InsertText(text), |(doc, roots)| Edit::InsertNodes(doc, roots));
            return self.edit_host_as(node, edit, &init).unwrap_or(false);
        }
        if text_value(&self.doc, node).is_none() {
            return false;
        }
        let init = [("inputType", "insertFromPaste"), ("data", text)];
        let (prevented, changed) = self.dispatch_event_with(node, "beforeinput", &init);
        if prevented || !self.insert_text(node, text) {
            return changed;
        }
        self.dispatch_event_with(node, "input", &init);
        true
    }

    /// Fire a `copy` / `cut` / `paste` event (`ty`) at `node` — the body
    /// when `None` — with a `clipboardData` holding `data`, the clipboard's
    /// `text/plain` and `text/html`, for `paste` (pass "" for `copy` / `cut`).
    /// Returns (default prevented, the data of both a listener left in
    /// `clipboardData` — `None` when it holds none —, the document changed).
    // shortcut: fired in the top document's script context only — at an
    // element of an `<iframe>` no event is fired (the default action still
    // runs); route through `frames::realm` when framed pages listen to it.
    pub fn clipboard_event(
        &mut self,
        node: Option<NodeId>,
        ty: &str,
        data: (&str, &str),
    ) -> (bool, Option<(String, String)>, bool) {
        let target = node.filter(|&n| frames::node_of(self, n).is_none()).or(self.body());
        let (Some(target), None) = (target, node.and_then(|n| frames::node_of(self, n))) else {
            return (false, None, false);
        };
        let mut left = None;
        let (prevented, changed) = self.dispatch(|s| {
            let (out, data) = s.dispatch_clipboard_event(target, ty, data);
            left = data;
            out
        });
        (prevented, left, changed)
    }

    /// The clipboard `navigator.clipboard` reads and writes (a live page
    /// starts with an in-memory one of its own).
    // shortcut: the top document's script context only; hand it to the
    // frames' contexts when framed pages use `navigator.clipboard`.
    pub fn set_clipboard(&mut self, clipboard: Rc<dyn Clipboard>) {
        if let Some(session) = &mut self.session {
            session.set_clipboard(clipboard);
        }
    }

    fn body(&self) -> Option<NodeId> {
        let doc = &self.doc;
        let element = |n: &NodeId| matches!(doc.kind(*n), NodeKind::Element(_));
        let html = doc.children(doc.root()).into_iter().find(element)?;
        doc.children(html).into_iter().find(|&n| doc.tag_name(n) == Some("body"))
    }
}

/// The highlight behind the selected chars of text control `n`, when it is
/// focused: one rect per painted line, in the control's layout space. `text`
/// is the displayed value, painted from the x of each line (E134-M2) and `y` in
/// lines `line_h` apart (a `textarea` wraps at `width`); `height` is a rect's
/// height.
// shortcut: offsets are taken in the displayed text (a password's bullets),
// so a masked value with non-BMP chars is highlighted a little off; map
// through the real value if that ever shows.
#[allow(clippy::too_many_arguments)]
pub(crate) fn highlight(
    doc: &crate::Document,
    n: NodeId,
    text: &str,
    textarea: bool,
    (line_x, y): (&dyn Fn(&str) -> f32, f32),
    width: f32,
    (line_h, height): (f32, f32),
    measure: &dyn Fn(&str) -> f32,
) -> Vec<crate::Rect> {
    let (start, end, _) = sel_at(doc, n, text);
    if start == end || doc.interaction().focus != Some(n) {
        return Vec::new();
    }
    let chars: Vec<char> = text.chars().collect();
    let lines = match textarea {
        true => starfish_layout::textarea_lines(text, width, measure),
        false => std::iter::once(0..chars.len()).collect(),
    };
    let mut rects = Vec::new();
    for (row, line) in lines.into_iter().enumerate() {
        let (a, b) = (start.max(line.start), end.min(line.end));
        if a < b {
            let upto = |k: usize| measure(&chars[line.start..k].iter().collect::<String>());
            let x = line_x(&chars[line.clone()].iter().collect::<String>());
            let (x, end) = (x + upto(a), x + upto(b));
            let y = y + row as f32 * line_h;
            rects.push(crate::Rect { x, y, width: end - x, height });
        }
    }
    rects
}

#[cfg(test)]
mod e101_tests {
    use super::*;
    use crate::{Interaction, LocalLoader, MediaPrefs, Url};

    fn live(html: &str) -> Page<'static> {
        let base = Url::parse("http://example.com/").unwrap();
        Page::load_live(html, &base, 200.0, Rc::new(LocalLoader), MediaPrefs::default())
    }

    fn focus(page: &mut Page, id: &str) -> NodeId {
        let n = page.fragment_target(id).unwrap();
        page.set_interaction(Interaction { focus: Some(n), ..Default::default() });
        n
    }

    fn value(page: &Page, n: NodeId) -> String {
        text_value(&page.doc, n).unwrap()
    }

    /// (start, end, caret) of `n`, in chars.
    fn sel(page: &Page, n: NodeId) -> (usize, usize, usize) {
        sel_at(&page.doc, n, &value(page, n))
    }

    #[test]
    fn shift_arrows_select_and_typing_replaces() {
        let mut page = live("<html><body><input id='i' value='abcdef'></body></html>");
        let i = focus(&mut page, "i");
        assert_eq!(page.copy_text(Some(i)), "");
        page.move_caret(i, CaretMove::End);
        // From the end: Shift+Left twice selects "ef", backward.
        assert!(page.extend_caret(i, CaretMove::Left) && page.extend_caret(i, CaretMove::Left));
        assert_eq!((sel(&page, i), page.copy_text(Some(i)).as_str()), ((4, 6, 4), "ef"));
        // Shift+Right gives one char back; Shift+Home turns it around the anchor.
        assert!(page.extend_caret(i, CaretMove::Right));
        assert_eq!(sel(&page, i), (5, 6, 5));
        assert!(page.extend_caret(i, CaretMove::Home));
        assert_eq!((sel(&page, i), page.copy_text(Some(i)).as_str()), ((0, 6, 0), "abcdef"));
        assert!(!page.extend_caret(i, CaretMove::Home), "already there");
        // A plain arrow collapses to that edge without stepping further.
        assert!(page.move_caret(i, CaretMove::Right));
        assert_eq!(sel(&page, i), (6, 6, 6));
        // Typing replaces the selection; Backspace / Delete remove it whole.
        page.move_caret(i, CaretMove::Home);
        page.extend_caret(i, CaretMove::Right);
        page.extend_caret(i, CaretMove::Right);
        assert!(page.insert_text(i, "X"));
        assert_eq!((value(&page, i).as_str(), sel(&page, i)), ("Xcdef", (1, 1, 1)));
        page.extend_caret(i, CaretMove::End);
        assert!(page.delete_backward(i));
        assert_eq!((value(&page, i).as_str(), sel(&page, i)), ("X", (1, 1, 1)));
        assert!(page.select_all(Some(i)) && !page.select_all(Some(i)));
        assert!(page.delete_forward(i));
        assert_eq!(value(&page, i), "");
    }

    #[test]
    fn maxlength_counts_what_the_selection_frees() {
        let mut page = live("<html><body><input id='i' value='abcd' maxlength='4'></body></html>");
        let i = focus(&mut page, "i");
        page.move_caret(i, CaretMove::End);
        assert!(!page.insert_text(i, "X"), "full");
        page.extend_caret(i, CaretMove::Left);
        page.extend_caret(i, CaretMove::Left);
        assert!(page.insert_text(i, "XYZ"));
        assert_eq!(value(&page, i), "abXY");
    }

    #[cfg(feature = "js")] // E104-M5
    #[test]
    fn scripts_and_the_host_share_the_selection() {
        let mut page = live(
            "<html><body><input id='i' value='héllo wörld'><p id='o'></p><script>\
             var i = document.getElementById('i'), o = document.getElementById('o');\
             function show() { o.textContent = [i.selectionStart, i.selectionEnd,\
               i.selectionDirection].join(); }\
             i.addEventListener('keydown', show);\
             i.addEventListener('keyup', function () { i.setSelectionRange(0, 5); });\
             </script></body></html>",
        );
        let (i, o) = (focus(&mut page, "i"), page.fragment_target("o").unwrap());
        let shown = |page: &Page| page.doc.children(o).first().map(|&t| match page.doc.kind(t) {
            NodeKind::Text(s) => s.clone(),
            _ => String::new(),
        });
        // The host selects "wörld" backward; the script reads it.
        page.move_caret(i, CaretMove::End);
        for _ in 0..5 {
            page.extend_caret(i, CaretMove::Left);
        }
        page.dispatch_event(i, "keydown");
        assert_eq!(shown(&page).as_deref(), Some("6,11,backward"));
        // The script selects "héllo"; the host types over it.
        page.dispatch_event(i, "keyup");
        assert_eq!(page.copy_text(Some(i)), "héllo");
        assert!(page.insert_text(i, "bye"));
        assert_eq!(value(&page, i), "bye wörld");
        page.dispatch_event(i, "keydown");
        assert_eq!(shown(&page).as_deref(), Some("3,3,none"));
    }

    #[test]
    fn select_all_and_copy_text_without_a_text_control() {
        let html = "<html><body><p>one <b>two</b></p><input id='p' type='password' value='secret'>\
                    <a id='a' href='x'>three</a></body></html>";
        let mut page = live(html);
        let a = page.fragment_target("a").unwrap();
        assert_eq!(page.copy_text(None), "");
        assert!(page.select_all(Some(a)) && !page.select_all(None));
        let body = page.body().unwrap();
        assert_eq!(page.selection().map(|s| (s.anchor.node, s.focus.offset)), Some((body, 3)));
        assert!(page.copy_text(Some(a)).starts_with("one two"));
        assert!(page.copy_text(None).ends_with("three"));
        // A password field's selection is not copied.
        let p = focus(&mut page, "p");
        assert!(page.select_all(Some(p)));
        assert_eq!((sel(&page, p), page.copy_text(Some(p)).as_str()), ((0, 6, 6), ""));
    }

    /// Whether the render has a pixel of the selection highlight in `r`.
    fn highlighted(page: &Page, r: crate::Rect) -> bool {
        let (pixmap, _) = page.render(200.0, 0.0);
        let (x0, x1) = (r.x as u32, (r.x + r.width) as u32);
        let (y0, y1) = (r.y as u32, (r.y + r.height) as u32);
        let blue = |x, y| {
            let p = pixmap.pixel(x, y).unwrap();
            (p.red(), p.green(), p.blue()) == (0xB4, 0xD5, 0xFE)
        };
        (y0..y1).any(|y| (x0..x1).any(|x| blue(x, y)))
    }

    #[test]
    fn the_selected_part_is_painted() {
        let html = "<html><body style='margin:0'><input id='i' value='WWWWWW' \
                    style='width:150px'><br><textarea id='t' cols='20' rows='3'>ab\ncd</textarea>\
                    </body></html>";
        let mut page = live(html);
        let i = focus(&mut page, "i");
        page.move_caret(i, CaretMove::End);
        let (_, info) = page.render(200.0, 0.0);
        let hit = info.hit.iter().rfind(|h| h.1 == i).unwrap().0;
        let end = info.caret.unwrap();
        assert!(!highlighted(&page, hit), "a caret is no selection");
        // Select the last three W: the highlight is left of the old caret
        // and stops where the selection starts.
        for _ in 0..3 {
            page.extend_caret(i, CaretMove::Left);
        }
        let start = page.render(200.0, 0.0).1.caret.unwrap();
        let part = |x0: f32, x1: f32| crate::Rect { x: x0, width: x1 - x0, ..hit };
        assert!(highlighted(&page, part(start.x + 1.0, end.x - 1.0)));
        assert!(!highlighted(&page, part(hit.x, start.x - 1.0)));
        assert!(!highlighted(&page, part(end.x + 1.0, hit.x + hit.width)));
        // Only the focused control shows its selection.
        let t = focus(&mut page, "t");
        assert!(!highlighted(&page, hit));
        // A textarea highlights each selected line.
        assert!(page.select_all(Some(t)));
        let (_, info) = page.render(200.0, 0.0);
        let area = info.hit.iter().rfind(|h| h.1 == t).unwrap().0;
        let row = info.caret.unwrap();
        assert!(highlighted(&page, crate::Rect { height: row.y - area.y, ..area }), "line 1");
        assert!(highlighted(&page, crate::Rect { y: row.y, height: row.height, ..area }), "line 2");
        page.move_caret(t, CaretMove::Left);
        assert!(!highlighted(&page, area));
    }

    #[cfg(feature = "js")] // E104-M5
    #[test]
    fn clipboard_events_carry_data_and_can_be_cancelled() {
        let mut page = live(
            "<html><body><input id='i' value='abc'><script>var log = [];\
             function note(e) { log.push(e.type + ':' + e.target.id + ':' + e.isTrusted + ':'\
               + e.clipboardData.getData('text/plain') + ':' + e.clipboardData.types.join());\
               document.body.setAttribute('data-log', log.join(' ')); }\
             document.addEventListener('copy', note);\
             document.addEventListener('paste', note);\
             document.addEventListener('cut', function (e) {\
               e.clipboardData.setData('text', 'mine'); e.preventDefault(); note(e); });\
             </script></body></html>",
        );
        let i = page.fragment_target("i").unwrap();
        assert_eq!(page.clipboard_event(Some(i), "copy", ("", "")), (false, None, true));
        assert_eq!(page.clipboard_event(Some(i), "paste", ("p q", "")), (false, Some(("p q".into(), String::new())), true));
        // Nothing focused: at the body. The listener's data comes back.
        assert_eq!(page.clipboard_event(None, "cut", ("", "")), (true, Some(("mine".into(), String::new())), true));
        let body = page.body().unwrap();
        assert_eq!(
            page.doc.get_attribute(body, "data-log"),
            Some("copy:i:true:: paste:i:true:p q:text/plain cut::true:mine:text/plain")
        );
    }

    #[cfg(feature = "js")] // E104-M5
    #[test]
    fn navigator_clipboard_talks_to_the_host_clipboard() {
        let mut page = live(
            "<html><body id='b'><script>\
             document.body.addEventListener('click', function () {\
               navigator.clipboard.readText().then(function (t) {\
                 document.body.setAttribute('data-read', t);\
                 return navigator.clipboard.writeText(t + '!'); });\
             });</script></body></html>",
        );
        let clip = Rc::new(crate::MemoryClipboard::default());
        clip.set("from the host");
        page.set_clipboard(clip.clone());
        let b = page.fragment_target("b").unwrap();
        page.dispatch_event(b, "click");
        assert_eq!(page.doc.get_attribute(b, "data-read"), Some("from the host"));
        assert_eq!(clip.get(), "from the host!");
    }
}
