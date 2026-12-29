//! E101-M4: the editing-host branch of `Page`'s caret functions: keys typed
//! at an element of a `contenteditable` host edit the document at its
//! selection (`starfish_dom::editing`), between a cancelable `beforeinput`
//! and an `input` event fired at the host.

use starfish_dom::editing::{self, Edit};

use crate::{frames, CaretMove, NodeId, Page};

impl<'a> Page<'a> {
    /// Whether keys typed at the focused `node` edit a `contenteditable`
    /// host (or a design-mode document) — not a form control's value.
    pub fn editing_host(&self, node: NodeId) -> bool {
        if let Some(inner) = frames::peek(self, node, |p, n| p.editing_host(n)) {
            return inner;
        }
        self.host_of(node).is_some()
    }

    pub(crate) fn host_of(&self, node: NodeId) -> Option<NodeId> {
        let control = ["input", "textarea", "select", "button"];
        let control = self
            .doc
            .tag_name(node)
            .is_some_and(|t| control.contains(&t));
        editing::editing_host(&self.doc, node).filter(|_| !control)
    }

    /// `edit` at the selection of the editing host `node` is in: `beforeinput`
    /// (cancelable), the edit, `input`. `None`: `node` is in no editing host;
    /// else whether the document changed.
    pub(crate) fn edit_host(&mut self, node: NodeId, edit: Edit<'_>) -> Option<bool> {
        let (ty, data) = edit.input_type();
        let mut init = vec![("inputType", ty)];
        init.extend(data.map(|d| ("data", d)));
        self.edit_host_as(node, edit, &init)
    }

    /// The same, the events having these fields; `text/plain` and `text/html` are what
    /// is in their `dataTransfer`.
    pub(crate) fn edit_host_as(&mut self, node: NodeId, edit: Edit<'_>, init: &[(&str, &str)]) -> Option<bool> {
        let host = self.host_of(node)?;
        let (prevented, mut changed) = self.dispatch_event_with(host, "beforeinput", init);
        // E109-M5: what the edit has to know of `white-space`, from before it.
        let ws = editing::white_space_of(&self.doc, Some(node), edit).map(|nodes| {
            let of = |tree: &starfish_style::StyledTree| {
                nodes.map(|n| starfish_style::serialize::value(tree.computed(n), None, "white-space").unwrap_or_default())
            };
            let frame = self.frame.borrow();
            match frame.as_ref().filter(|f| f.version == self.doc.mutation_version()) {
                Some(f) => of(&f.styled), // E189-M1: a style pass for each space typed is slow
                None => of(&starfish_style::style_tree(&self.doc, &self.author)),
            }
        });
        let apply = |doc: &mut starfish_dom::Document| {
            editing::apply_with(doc, Some(node), edit, &ws);
        };
        if !prevented && self.mutate(apply) {
            changed = true;
            self.dispatch_event_with(host, "input", init);
        }
        Some(changed)
    }

    /// The Left and Right keys in an editing host: the caret (the end of the document
    /// selection) moves by a character; `extend` leaves the other end where it is.
    /// `None`: `node` is in no editing host.
    // (Home, End, Up and Down are `html.js`'s.)
    pub(crate) fn move_host_caret(&mut self, node: NodeId, to: CaretMove, extend: bool) -> Option<bool> {
        self.host_of(node)?;
        let forward = match to {
            CaretMove::Left | CaretMove::WordLeft => false,
            CaretMove::Right | CaretMove::WordRight => true,
            _ => return Some(false),
        };
        Some(self.mutate(|doc| {
            editing::move_caret(doc, Some(node), forward, extend, matches!(to, CaretMove::WordLeft | CaretMove::WordRight));
        }))
    }

    /// Enter (or Shift+Enter: `line_break`) at `node` in an editing host: a
    /// new block, or a `<br>`. False when `node` is in none or the page
    /// cancelled it; else whether the document changed.
    pub fn insert_paragraph(&mut self, node: NodeId, line_break: bool) -> bool {
        if let Some(out) = frames::with(self, node, |p, n| p.insert_paragraph(n, line_break)) {
            return out;
        }
        // E189-M3: there are no blocks to make in plain text.
        let edit = if line_break || self.host_of(node).is_some_and(|h| editing::plain_text(&self.doc, h)) {
            Edit::InsertLineBreak
        } else {
            Edit::InsertParagraph
        };
        self.edit_host(node, edit).unwrap_or(false)
    }
}

#[cfg(test)]
#[cfg_attr(not(feature = "js"), allow(dead_code, unused_imports))] // E104-M5: helpers of the gated tests
mod e101_tests {
    use crate::{CaretMove, DocSelection, LocalLoader, MediaPrefs, NodeId, Page, Position, Url};

    /// A live page whose host `#h` logs `beforeinput` / `input` in its
    /// `data-log` and cancels the `beforeinput` of the text "!".
    fn live(content: &str) -> (Page<'static>, NodeId) {
        let html = format!(
            "<html><body><div id='h' contenteditable>{content}</div><input id='i' value='v'>\
             <script>var h = document.getElementById('h');\
             function log(e) {{ h.setAttribute('data-log', (h.getAttribute('data-log') || '') +\
               e.type + ':' + e.inputType + ':' + e.data + ' ') }}\
             h.addEventListener('beforeinput', function (e) {{ log(e);\
               if (e.data === '!') e.preventDefault() }});\
             h.addEventListener('input', log)</script></body></html>"
        );
        let base = Url::parse("http://example.com/").unwrap();
        let loader = std::rc::Rc::new(LocalLoader);
        let page = Page::load_live(&html, &base, 200.0, loader, MediaPrefs::default());
        let h = page.fragment_target("h").unwrap();
        (page, h)
    }

    fn html(page: &Page, h: NodeId) -> String {
        page.doc.inner_html(h)
    }

    /// The events logged since the last call.
    fn log(page: &mut Page, h: NodeId) -> String {
        let log = page
            .doc
            .get_attribute(h, "data-log")
            .unwrap_or("")
            .trim()
            .to_string();
        page.mutate(|d| {
            d.remove_attribute(h, "data-log");
        });
        log
    }

    /// Select from offset `from` to `to` of the host's first text node.
    fn select(page: &mut Page, h: NodeId, from: u32, to: u32) {
        let node = page.doc.first_child(h).unwrap();
        let (anchor, focus) = (
            Position { node, offset: from },
            Position { node, offset: to },
        );
        page.select(Some(DocSelection { anchor, focus }));
    }

    #[cfg(feature = "js")] // E104-M5
    #[test]
    fn typing_in_a_host_edits_the_dom_between_beforeinput_and_input() {
        let (mut page, h) = live("ab");
        assert!(page.editing_host(h) && page.text_control(h).is_none());
        assert_eq!(
            page.focusable_ancestor(page.doc.first_child(h).unwrap()),
            Some(h)
        );
        select(&mut page, h, 1, 1);
        assert!(page.insert_text(h, "x"));
        assert_eq!(html(&page, h), "axb");
        assert_eq!(
            log(&mut page, h),
            "beforeinput:insertText:x input:insertText:x"
        );
        let caret = page.selection().unwrap();
        assert_eq!((caret.anchor, caret.focus.offset), (caret.focus, 2));
        assert!(page.delete_backward(h));
        assert!(page.delete_forward(h));
        assert_eq!(html(&page, h), "a");
        let events = "beforeinput:deleteContentBackward:null input:deleteContentBackward:null \
                      beforeinput:deleteContentForward:null input:deleteContentForward:null";
        assert_eq!(log(&mut page, h), events);
        // The text control next to it is still a text control.
        let i = page.fragment_target("i").unwrap();
        assert!(!page.editing_host(i));
        assert!(page.insert_text(i, "w"));
        assert_eq!(page.doc.control_value(i), "wv"); // E114-M1
        assert_eq!(html(&page, h), "a");
    }

    /// E157-M4: what an edit is about to change, for as long as its event is on its way.
    #[cfg(feature = "js")]
    #[test]
    fn a_beforeinput_tells_its_range() {
        let (mut page, h) = live(
            "<p>ab</p><p>cd</p><script>addEventListener('beforeinput', function (e) { window.last = e;\
             var r = e.getTargetRanges()[0]; document.title = [r.startContainer.data, r.startOffset, r.endContainer.data, r.endOffset]; });\
             addEventListener('input', function (e) { document.title += '/' + e.getTargetRanges().length + last.getTargetRanges().length })</script>",
        );
        let title = |p: &Page| crate::document_title(&p.doc).unwrap_or_default();
        let two = page.doc.first_child(page.doc.children(h)[1]).unwrap();
        let caret = Position { node: two, offset: 0 };
        page.select(Some(DocSelection { anchor: caret, focus: caret }));
        assert!(page.insert_text(h, "x"));
        assert_eq!(title(&page), "cd,0,cd,0/00");
        page.select(Some(DocSelection { anchor: caret, focus: caret }));
        assert!(page.delete_backward(h));
        assert_eq!(title(&page), "ab,2,xcd,0/00");
    }

    #[cfg(feature = "js")] // E104-M5
    #[test]
    fn a_cancelled_beforeinput_leaves_the_dom_alone() {
        let (mut page, h) = live("ab");
        select(&mut page, h, 2, 2);
        page.insert_text(h, "!");
        assert_eq!(html(&page, h), "ab");
        assert_eq!(log(&mut page, h), "beforeinput:insertText:!");
        assert_eq!(page.selection().unwrap().focus.offset, 2);
    }

    #[cfg(feature = "js")] // E104-M5
    #[test]
    fn delete_over_a_range_enter_and_arrows() {
        let (mut page, h) = live("abcdef");
        select(&mut page, h, 4, 1);
        assert!(page.delete_backward(h));
        assert_eq!(html(&page, h), "aef");
        assert_eq!(page.selection().unwrap().focus.offset, 1);
        assert!(page.move_caret(h, CaretMove::Right));
        assert!(!page.move_caret(h, CaretMove::End), "Home / End: not yet");
        assert!(page.insert_paragraph(h, false));
        assert_eq!(html(&page, h), "<div>ae</div><div>f</div>");
        assert!(page.insert_paragraph(h, true));
        assert_eq!(html(&page, h), "<div>ae</div><div><br>f</div>");
        let events = "beforeinput:deleteContentBackward:null input:deleteContentBackward:null \
                      beforeinput:insertParagraph:null input:insertParagraph:null \
                      beforeinput:insertLineBreak:null input:insertLineBreak:null";
        assert_eq!(log(&mut page, h), events);
        // A page without scripts is edited the same way.
        let base = Url::parse("http://example.com/").unwrap();
        let src = "<html><body><p contenteditable id='h'>ab</p><p id='n'>no</p></body></html>";
        let mut page = Page::load(src, &base, 200.0, &LocalLoader, MediaPrefs::default());
        let (h, n) = (
            page.fragment_target("h").unwrap(),
            page.fragment_target("n").unwrap(),
        );
        assert!(
            page.insert_text(h, "x"),
            "no selection: the caret is at the host's start"
        );
        assert_eq!(html(&page, h), "xab");
        assert!(!page.insert_text(n, "x") && !page.insert_paragraph(n, false));
        assert_eq!(page.next_focusable(None, false), Some(h));
    }
}
