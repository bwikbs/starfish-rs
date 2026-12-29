//! E179-M1: what a page has to do with a drag of the user's. The shell says where the
//! pointer is; the data is the script session's.

use crate::{frames, NodeId, Page};

impl Page<'_> {
    /// What a press on `node` may drag, and how far the pointer goes first (CSS px, as
    /// Chrome): the element around it that is `draggable`.
    // shortcut: not selected text, nor in or out of a frame with a script context of its
    // own; add them when a page is seen to need that.
    pub fn drag_source(&self, node: NodeId) -> Option<(NodeId, f32)> {
        self.session.as_ref()?;
        if frames::node_of(self, node).is_some() {
            frames::realm(self, node, Default::default())?;
        }
        self.draggable(node)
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
        let framed = frames::realm(self, node, (client, scroll_y));
        if framed.is_none() && frames::node_of(self, node).is_some() {
            return Default::default();
        }
        let (path, node, ((x, y), scroll_y)) = framed.unwrap_or((Vec::new(), node, (client, scroll_y)));
        // Only an element of the same document is told of.
        let other = other.and_then(|o| match frames::realm(self, o, Default::default()) {
            Some((there, o, _)) => (there == path).then_some(o),
            None => (path.is_empty() && frames::node_of(self, o).is_none()).then_some(o),
        });
        let at = ((x as f64, y as f64), (x as f64, (y + scroll_y) as f64));
        let mut says = false;
        let (prevented, changed) = self.dispatch(|s| {
            let (out, said) = s.dispatch_drag_event_in_frame(&path, node, ty, at, other);
            says = said;
            out
        });
        (prevented, changed, says)
    }
}
