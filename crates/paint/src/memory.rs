//! E104-M2: `Page::memory` — what a page keeps between frames, by subsystem,
//! for `starfish bench --memory`. Each entry is `"<subsystem>: <part>"` with
//! its estimated heap bytes; every crate's report says in its own comment
//! what it leaves out.
//!
//! Left out here: the JS engine's heap (Boa 0.21 keeps its GC byte counter
//! private — the session's document copy is named instead), pixmaps (a
//! `Page` keeps none: the caller owns what `render` returns), the
//! process-wide caches outside the page (cascade / UA / table thread-locals,
//! the `blob:` store) and allocator overhead. `bench --memory` prints peak
//! and current RSS next to the table, so what is not named shows up as the
//! difference.

use std::mem::size_of;

use starfish_dom::memory::{map_bytes, vec_bytes};
use starfish_dom::MemoryReport;

use crate::display::PaintCmd;
use crate::Page;

/// `report`'s entries, each named `"<prefix>: <entry>"`.
fn prefixed(prefix: &str, report: Vec<(&'static str, usize)>) -> Vec<(String, usize)> {
    report
        .into_iter()
        .map(|(name, bytes)| (format!("{prefix}: {name}"), bytes))
        .collect()
}

/// A display list's heap: its buffer, plus the text and family lists of its
/// glyph runs and the nested commands of its SVG masks. Other commands'
/// vectors (filters, clip glyphs, SVG geometry, canvas ops) are left out.
fn list_bytes(list: &Vec<PaintCmd>) -> usize {
    vec_bytes(list)
        + list
            .iter()
            .map(|cmd| match cmd {
                PaintCmd::GlyphRun { text, family, .. }
                | PaintCmd::GlyphShadow { text, family, .. } => {
                    text.capacity()
                        + vec_bytes(family)
                        + family.iter().map(String::capacity).sum::<usize>()
                }
                PaintCmd::PushSvgMask { mask_cmds } => list_bytes(mask_cmds),
                _ => 0,
            })
            .sum::<usize>()
}

impl Page<'_> {
    /// E104-M2: named byte counts of what this page holds now (see the
    /// module comment for what is left out). Child frames are summed into
    /// one `"frames"` entry.
    pub fn memory(&self) -> Vec<(String, usize)> {
        let mut out = prefixed("dom", self.doc.bytes());
        let pre: usize = self.pre_doc.bytes().iter().map(|e| e.1).sum();
        out.push(("dom: pre-script copy".into(), pre));

        let (mut selectors, mut declarations, mut at) = (vec_bytes(&self.author), 0, 0);
        for sheet in &self.author {
            let (s, d, a) = sheet.heap_bytes();
            selectors += s;
            declarations += d;
            at += a;
        }
        out.push(("sheets: rules and selectors".into(), selectors));
        out.push(("sheets: declarations".into(), declarations));
        out.push(("sheets: at-rules".into(), at));

        if let Some(frame) = self.frame.borrow().as_ref() {
            out.extend(prefixed("styles", frame.styled.bytes()));
        }
        if let Some((_, from)) = self.from_styles.borrow().as_ref() {
            let total = from.bytes().iter().map(|e| e.1).sum();
            out.push(("styles: transition start".into(), total));
        }
        if let Some(stale) = self.stale.borrow().as_ref() {
            let styles: usize = stale.frame.styled.bytes().iter().map(|e| e.1).sum();
            let nodes = vec_bytes(&stale.nodes)
                + map_bytes(&stale.was)
                + stale
                    .was
                    .values()
                    .flatten()
                    .map(|_| size_of::<starfish_dom::Node>())
                    .sum::<usize>();
            out.push(("styles: stale frame".into(), styles + nodes));
        }

        if let Some(geometry) = self.geometry.borrow().as_ref() {
            out.extend(prefixed("layout", geometry.root().bytes()));
        }

        let list = self.list.borrow();
        out.push((
            "display list".into(),
            list.as_ref().map_or(0, |l| list_bytes(&l.0)),
        ));
        let kept = self.kept.borrow();
        if let Some(info) = &kept.info {
            out.push((
                "hit lists".into(),
                vec_bytes(&info.hit) + vec_bytes(&info.scrollers) + vec_bytes(&info.links),
            ));
        }

        let (raster, svgs) = self.images.borrow().memory();
        out.push(("images: decoded".into(), raster));
        out.push(("images: SVG documents".into(), svgs));
        out.extend(prefixed("fonts", self.fonts.memory()));

        if let Some(session) = &self.session {
            let total = session.document().bytes().iter().map(|e| e.1).sum();
            out.push(("js: session document".into(), total));
        }
        if let Some((_, _, Some(smil))) = self.smil.borrow().as_ref() {
            let total = smil
                .doc
                .as_ref()
                .map_or(0, |d| d.bytes().iter().map(|e| e.1).sum());
            out.push(("smil: sampled document".into(), total));
        }
        let children = self.children.borrow();
        if !children.is_empty() {
            let total = children
                .values()
                .map(|c| c.page.memory().iter().map(|e| e.1).sum::<usize>())
                .sum();
            out.push(("frames".into(), total));
        }
        out
    }
}

#[cfg(test)]
mod e104_tests {
    use std::collections::HashMap;

    use starfish_net::Url;

    use crate::{MediaPrefs, Page};

    #[test]
    fn names_what_a_rendered_page_keeps() {
        let html = format!(
            "<style>p {{ color: red }} .a > b {{ margin: 1px }}</style><body>{}</body>",
            "<p>Hello <b>world</b></p>".repeat(100)
        );
        let base = Url::parse("file:///memory.html").unwrap();
        let page = Page::load(
            &html,
            &base,
            400.0,
            starfish_net::LocalLoader,
            MediaPrefs::default(),
        );
        let before: HashMap<_, _> = page.memory().into_iter().collect();
        assert!(before["dom: nodes"] > 0);
        assert!(before["sheets: declarations"] > 0);
        assert!(!before.contains_key("layout: boxes"));
        drop(page.render(400.0, 0.0));
        let after: HashMap<_, _> = page.memory().into_iter().collect();
        assert!(after["styles: computed styles"] > 0);
        assert!(after["layout: boxes"] > 0);
        assert!(after["display list"] > 0);
        assert!(after["fonts: glyph cache"] > 0);
        assert!(after["hit lists"] > 0);
    }
}
