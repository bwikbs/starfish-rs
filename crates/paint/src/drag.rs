//! E179-M1: what a page has to do with a drag of the user's. The shell says where the
//! pointer is; the data is the script session's.

use starfish_dom::editing::Edit;

use crate::{frames, sel_at, selection, text_value, DocSelection, NodeId, NodeKind, Page, Position};

impl Page<'_> {
    /// What a press on `node` may drag, and how far the pointer goes first (CSS px, as
    /// Chrome): the element around it that is `draggable`, else the selected text at the
    /// page-space point `at` (E181-M1; the last value says so).
    // shortcut: not selected text in a frame, nor in or out of a frame with a script context
    // of its own; add them when a page is seen to need that.
    pub fn drag_source(&mut self, node: NodeId, at: (f32, f32)) -> Option<(NodeId, f32, bool)> {
        self.dragged = None;
        self.session.as_ref()?;
        let framed = frames::node_of(self, node).is_some();
        if framed {
            frames::realm(self, node, Default::default())?;
        }
        if let Some((source, slop)) = self.draggable(node) {
            return Some((source, slop, false));
        }
        if framed {
            return None;
        }
        let selected = match text_value(&self.doc, node) {
            Some(_) => self.offset_at(node, at).is_some_and(|o| o.2),
            None => !self.keeps_selection(node) && selection::selected_at(self, at),
        };
        self.dragged = Some(node).filter(|_| selected);
        Some((self.dragged?, 3.0, true))
    }

    /// Whether the text dragged from `source` can be taken out of there.
    fn movable(&self, source: NodeId) -> bool {
        if text_value(&self.doc, source).is_some() {
            return true;
        }
        let host = |p: Position| self.host_of(p.node);
        self.doc.selection().is_some_and(|s| host(s.anchor).is_some() && host(s.anchor) == host(s.focus))
    }

    /// E181-M2: whether a drop of text on `node` puts it there.
    pub fn takes_text(&self, node: NodeId) -> bool {
        frames::node_of(self, node).is_none() && (text_value(&self.doc, node).is_some() || self.host_of(node).is_some())
    }

    /// E181-M2: the default action of a `drop` on `node`, which `takes_text`: the text goes
    /// to the page-space point `at` and is selected there, and is taken out of where it was
    /// if it moves. Before the `dragend`; the page is rendered with `node` focused. Returns
    /// whether the document changed.
    pub fn drop_text(&mut self, node: NodeId, at: (f32, f32)) -> bool {
        let Some((text, moves)) = self.session.as_ref().and_then(|s| s.dragged_text()) else { return false };
        if text.is_empty() || !self.is_connected(node) || !self.takes_text(node) {
            return false;
        }
        let source = self.dragged.filter(|&s| moves && self.is_connected(s) && self.movable(s));
        let field = text_value(&self.doc, node).is_some();
        // Where to, in a text control as a position in the control.
        let to = match field {
            true => self.offset_at(node, at).map(|o| Position { node, offset: o.1 as u32 }),
            false => self.caret_place(node, self.position_at(at)).filter(|p| self.host_of(p.node) == self.host_of(node)),
        };
        let Some(mut to) = to else { return false };
        let mut changed = false;
        if let Some(source) = source {
            let size = |p: &Self| match (text_value(&p.doc, to.node), p.doc.kind(to.node)) {
                (Some(value), _) => value.chars().count(),
                (None, NodeKind::Text(data)) => data.encode_utf16().count(),
                _ => 0,
            };
            let from = match text_value(&self.doc, source) {
                Some(value) => {
                    let (start, end, _) = sel_at(&self.doc, source, &value);
                    vec![(source, start as u32, end as u32)]
                }
                None => self.doc.selected_ranges(),
            };
            let there = from.iter().find(|r| r.0 == to.node);
            if there.is_some_and(|r| (r.1..=r.2).contains(&to.offset)) {
                return false; // onto itself
            }
            let before = size(self);
            changed |= self.take_out(source, "deleteByDrag");
            if there.is_some_and(|r| r.2 < to.offset) {
                to.offset -= before.saturating_sub(size(self)) as u32;
            }
        }
        if !self.is_connected(node) {
            return changed;
        }
        if !field {
            // Where it was going to may be gone with what was taken out: then to there.
            if self.is_connected(to.node) {
                self.select(Some(DocSelection { anchor: to, focus: to }));
            }
            let init = [("inputType", "insertFromDrop"), ("text/plain", text.as_str())];
            changed |= self.edit_host_as(node, Edit::InsertText(&text), &init).unwrap_or(false);
            let caret = self.doc.selection().map(|s| s.focus);
            let len = text.encode_utf16().count() as u32;
            if let Some(focus) = caret.filter(|p| matches!(self.doc.kind(p.node), NodeKind::Text(_)) && p.offset >= len) {
                self.select(Some(DocSelection { anchor: Position { offset: focus.offset - len, ..focus }, focus }));
            }
            return changed;
        }
        self.select(None);
        let init = [("inputType", "insertFromDrop"), ("data", text.as_str())];
        let (prevented, touched) = self.dispatch_event_with(node, "beforeinput", &init);
        changed |= touched;
        let at = to.offset as usize;
        if let Some(value) = text_value(&self.doc, node).filter(|_| !prevented) {
            self.put_sel(node, &value, at, at);
            if self.insert_text(node, &text) {
                changed = true;
                if let Some(value) = text_value(&self.doc, node) {
                    let end = sel_at(&self.doc, node, &value).2;
                    self.put_sel(node, &value, at, end);
                }
                self.dispatch_event_with(node, "input", &init);
            }
        }
        changed
    }

    /// The selected text goes from `source`, as its scripts are told: the `inputType` is `ty`.
    pub(crate) fn take_out(&mut self, source: NodeId, ty: &str) -> bool {
        let init = [("inputType", ty)];
        if text_value(&self.doc, source).is_none() {
            let start = self.doc.selection().map_or(source, |s| s.anchor.node);
            return self.edit_host_as(start, Edit::DeleteBackward, &init).unwrap_or(false);
        }
        let (prevented, changed) = self.dispatch_event_with(source, "beforeinput", &init);
        if prevented || !self.delete_backward(source) {
            return changed;
        }
        self.dispatch_event_with(source, "input", &init);
        true
    }

    fn draggable(&self, node: NodeId) -> Option<(NodeId, f32)> {
        if frames::node_of(self, node).is_some() {
            let mut far = 0.0;
            let found = frames::peek_node(self, node, |p, n| {
                let (source, slop) = p.draggable(n)?;
                far = slop;
                Some(source)
            });
            return Some((found??, far));
        }
        for n in std::iter::successors(Some(node), |&n| self.doc.composed_parent(n)) {
            // The user selects or moves something else there.
            let kind = self.doc.input_kind(n);
            let button = matches!(kind, Some("button" | "submit" | "reset" | "image" | "checkbox" | "radio" | "file" | "color"));
            let tag = self.doc.tag_name(n);
            if matches!(tag, Some("textarea" | "select")) || tag == Some("input") && !button || self.editing_host(n) {
                return None;
            }
            match self.doc.get_attribute(n, "draggable") {
                Some(v) if v.eq_ignore_ascii_case("true") => return Some((n, 3.0)),
                Some(v) if v.eq_ignore_ascii_case("false") => {}
                _ if tag == Some("img") => return Some((n, 5.0)),
                _ if tag == Some("a") && self.doc.get_attribute(n, "href").is_some() => return Some((n, 40.0)),
                _ => {}
            }
        }
        None
    }

    /// An event of a drag at `node`; `other`: where the pointer came from or goes to.
    /// Returns (default prevented, document changed, what
    /// `ScriptSession::dispatch_drag_event_in_frame` says).
    pub fn drag_event(
        &mut self,
        node: NodeId,
        ty: &str,
        other: Option<NodeId>,
        client: (f32, f32),
        scroll_y: f32,
    ) -> (bool, bool, bool) {
        let framed = frames::realm(self, node, (self.on_page(client), scroll_y));
        if framed.is_none() && frames::node_of(self, node).is_some() {
            return Default::default();
        }
        let (path, node, ((x, y), scroll_y)) = framed.unwrap_or((Vec::new(), node, (client, scroll_y)));
        // Only an element of the same document is told of.
        let other = other.and_then(|o| match frames::realm(self, o, Default::default()) {
            Some((there, o, _)) => (there == path).then_some(o),
            None => (path.is_empty() && frames::node_of(self, o).is_none()).then_some(o),
        });
        let left = if path.is_empty() { self.left.get() } else { 0.0 };
        let at = ((x as f64, y as f64), ((x + left) as f64, (y + scroll_y) as f64));
        // E181: the text that is dragged, or whether the element takes some.
        let own = self.dragged.filter(|_| ty == "dragstart");
        let (text, says_text) = match own {
            Some(source) => (self.copy_text(Some(source)), self.movable(source)),
            None => (String::new(), ty != "dragstart" && path.is_empty() && self.takes_text(node)),
        };
        if own.is_some() && text.is_empty() {
            return (true, false, false); // nothing is selected any more
        }
        let mut says = false;
        let (prevented, changed) = self.dispatch(|s| {
            let (out, said) = s.dispatch_drag_event_in_frame(&path, node, ty, at, other, (&text, says_text));
            says = said;
            out
        });
        (prevented, changed, says)
    }
}
