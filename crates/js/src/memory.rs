//! E104-M2: what a script session holds outside the engine's heap
//! (`MemoryReport`).

use starfish_dom::MemoryReport;

use crate::{dom::DomState, ScriptSession};

fn total(entries: Vec<(&'static str, usize)>) -> usize {
    entries.iter().map(|e| e.1).sum()
}

/// The session's document (the page renders a copy of it), the sheets it
/// cascades `getComputedStyle` with, and the style / layout memos of
/// `getComputedStyle` and the geometry getters (`getBoundingClientRect`,
/// `offsetWidth`…), which stay until the next call after a mutation.
// shortcut: the engine's heap is not here — objects, strings, compiled
// code, the node wrappers of `DomState::cache`, listeners, timers:
// `boa_gc` 0.21 keeps its `bytes_allocated` private. Read it there when a
// release exposes it; `docs/design/E104-M2.md` has it measured with a
// counting allocator. Also left out: the documents of the frames the
// session loaded and the console messages.
impl MemoryReport for ScriptSession {
    fn bytes(&self) -> Vec<(&'static str, usize)> {
        let mut out = vec![("document", total(self.shared.borrow().bytes()))];
        let host = self.ctx.as_ref().map(|ctx| ctx.realm().host_defined());
        if let Some(state) = host.as_ref().and_then(|h| h.get::<DomState>()) {
            let styled = state.styled_cache.borrow();
            let layout = state.layout_cache.borrow();
            out.extend([
                ("sheets", total(starfish_style::sheets_memory(&state.author_sheets))),
                ("getComputedStyle memo", styled.as_ref().map_or(0, |c| total(c.1.bytes()))),
                ("geometry memo styles", layout.as_ref().map_or(0, |c| total(c.1.bytes()))),
                ("geometry memo boxes", layout.as_ref().map_or(0, |c| total(c.2.bytes()))),
            ]);
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use starfish_net::Url;

    struct Nothing;
    impl starfish_net::ResourceLoader for Nothing {
        fn fetch(&self, url: &Url) -> Result<starfish_net::Resource, starfish_net::LoadError> {
            Err(starfish_net::LoadError::NotFound(url.clone()))
        }
    }

    fn session(html: &str) -> ScriptSession {
        let doc = starfish_html::parse(html);
        let base = Url::parse("about:blank").unwrap();
        ScriptSession::start(doc, &base, std::rc::Rc::new(Nothing), Default::default(), 800.0).0
    }

    #[test]
    fn a_session_reports_its_document_and_the_memos_scripts_filled() {
        let of = |s: &ScriptSession, name: &str| s.bytes().iter().find(|e| e.0 == name).map(|e| e.1);
        let plain = session("<p>x</p>");
        assert!(of(&plain, "document").unwrap() > 0);
        assert_eq!(of(&plain, "geometry memo boxes"), None); // no script: no context
        let html = "<p id=p onclick='this.offsetWidth'>x</p>\
                    <script>p.offsetWidth; getComputedStyle(p).color</script>";
        let mut asked = session(html);
        // E104-M4: what the load's calls filled is dropped when it has ended.
        for name in ["geometry memo boxes", "geometry memo styles", "getComputedStyle memo"] {
            assert_eq!(of(&asked, name), Some(0), "{name}");
        }
        let p = (0..asked.document().node_count())
            .map(starfish_dom::NodeId::from_index)
            .find(|&n| asked.document().tag_name(n) == Some("p"))
            .unwrap();
        asked.dispatch_event(p, "click");
        assert!(of(&asked, "geometry memo boxes").unwrap() > 0);
        assert!(of(&asked, "geometry memo styles").unwrap() > 0);
        assert_eq!(of(&asked, "getComputedStyle memo"), Some(0));
    }
}
