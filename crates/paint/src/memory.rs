//! E104-M2: what a `Page` holds between renders, for `starfish bench
//! --memory`: the `MemoryReport` of each subsystem under its name.

use std::mem::size_of;

use starfish_dom::{MemoryReport, NodeId};
use starfish_net::Url;

use crate::display::PaintCmd;
use crate::{Page, PageInfo, Rect};

fn total(entries: Vec<(&'static str, usize)>) -> usize {
    entries.iter().map(|e| e.1).sum()
}

/// A display list: the commands, and the text and family names of its
/// glyph runs (and an SVG mask's own list).
// Leaves out: gradient stops, path points, image URLs, filter chains.
fn list(cmds: &[PaintCmd]) -> usize {
    let heap = |cmd: &PaintCmd| match cmd {
        PaintCmd::GlyphRun { text, family, .. } | PaintCmd::GlyphShadow { text, family, .. } => {
            text.capacity() + family.iter().map(|f| size_of::<String>() + f.capacity()).sum::<usize>()
        }
        PaintCmd::PushSvgMask { mask_cmds } => list(mask_cmds),
        _ => 0,
    };
    std::mem::size_of_val(cmds) + cmds.iter().map(heap).sum::<usize>()
}

/// The hit, scroller, link and anchor lists of a frame.
fn lists(info: &PageInfo) -> usize {
    (info.hit.capacity() + info.scrollers.capacity()) * size_of::<(Rect, NodeId)>()
        + info.svgs.capacity() * size_of::<(usize, Rect, NodeId)>()
        + info.links.capacity() * size_of::<(Rect, Url)>()
        + info.links.iter().map(|l| l.1.as_str().len()).sum::<usize>()
        + info.anchors.capacity() * size_of::<(String, f32)>()
        + info.anchors.iter().map(|a| a.0.capacity()).sum::<usize>()
}

impl Page<'_> {
    /// Named byte counts of what the page holds now, each name prefixed
    /// with its subsystem (`"dom: nodes"`). Estimates — see the
    /// `MemoryReport` of each part for what it leaves out. The page keeps no
    /// pixmap: a frame's pixels belong to the caller of `render`.
    // Leaves out: the resource loader and its cache, the script animations,
    // `scroll_range`, `caret_box`, the frame handles, and what a retired
    // frame (`stale`) holds besides its styles.
    pub fn memory(&self) -> Vec<(String, usize)> {
        let mut out = Vec::new();
        let mut add = |prefix: &str, entries: Vec<(&'static str, usize)>| {
            out.extend(entries.into_iter().map(|(name, bytes)| (format!("{prefix}: {name}"), bytes)));
        };
        let smil = self.smil.borrow();
        let animated = smil.as_ref().and_then(|s| s.2.as_ref()?.doc.as_ref());
        let snapshots = self.snapshots.iter().map(|s| total(s.doc.bytes())).sum();
        add("dom", self.doc.bytes());
        add(
            "dom",
            vec![
                ("pre-script copy", total(self.pre_doc.bytes())),
                ("animated copy", animated.map_or(0, |d| total(d.bytes()))),
                ("frame snapshots", snapshots),
            ],
        );
        add("sheets", starfish_style::sheets_memory(&self.author));

        // The styles of the last frame (or of the one `sync` retired: the
        // next render starts from it), and the transition `from` styles.
        let (frame, stale) = (self.frame.borrow(), self.stale.borrow());
        let styled = frame.as_ref().or(stale.as_ref().map(|s| &s.frame)).map(|f| f.styled.bytes());
        add("style", styled.unwrap_or_default());
        let from = self.from_styles.borrow().as_ref().map_or(0, |f| total(f.1.bytes()));
        add("style", vec![("transition from-styles", from)]);

        let geometry = self.geometry.borrow();
        let (boxes, frags) = geometry.as_ref().map(|g| g.memory()).unzip();
        add("layout", boxes.map(|b| b.bytes()).unwrap_or_default());
        add("layout", vec![("text fragments", frags.unwrap_or(0))]);

        let cmds = self.list.borrow().as_ref().map_or(0, |l| list(&l.0));
        let info = self.kept.borrow().info.as_ref().map_or(0, lists);
        add("paint", vec![("display list", cmds), ("hit and link lists", info)]);
        add("images", self.images.borrow().bytes());
        add("fonts", self.fonts.bytes());
        add("js", self.session.as_ref().map(|s| s.bytes()).unwrap_or_default());

        let children = self.children.borrow();
        let pages = children.values().flat_map(|c| c.page.memory()).map(|e| e.1).sum();
        add("frames", vec![("child pages", pages)]);
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{LocalLoader, MediaPrefs};

    fn memory(html: &str) -> Vec<(String, usize)> {
        let base = Url::parse("http://example.com/").unwrap();
        let page = Page::load_live(html, &base, 200.0, std::rc::Rc::new(LocalLoader), MediaPrefs::default());
        page.render(200.0, 0.0);
        page.memory()
    }

    fn of(entries: &[(String, usize)], name: &str) -> usize {
        entries.iter().find(|e| e.0 == name).unwrap_or_else(|| panic!("no entry {name}")).1
    }

    #[test]
    fn a_rendered_page_reports_every_subsystem_and_a_bigger_one_reports_more() {
        let small = memory("<style>p { color: red }</style><p class=a>one</p>");
        let item = "<p class=a title=t>some more text</p>";
        let big = memory(&format!("<style>p {{ color: red }} {}</style>{}", ".a { margin: 1px } ".repeat(8), item.repeat(50)));
        let grows = [
            "dom: nodes",
            "dom: text",
            "dom: attributes",
            "dom: pre-script copy",
            "sheets: rules",
            "sheets: declarations",
            "layout: boxes",
            "layout: box text",
            "paint: display list",
            "paint: hit and link lists",
            "fonts: shape cache",
            "js: document",
        ];
        // E104-M5: no session, no entry.
        for name in grows.into_iter().filter(|n| cfg!(feature = "js") || !n.starts_with("js")) {
            assert!(of(&small, name) > 0, "{name}");
            assert!(of(&big, name) > of(&small, name), "{name}");
        }
        for name in ["style: computed styles", "style: node tables", "fonts: glyph cache"] {
            assert!(of(&small, name) > 0, "{name}");
        }
        // Nothing here has an image, an animation or a frame.
        for name in ["fonts: web fonts", "images: decoded", "dom: animated copy", "frames: child pages"] {
            assert_eq!(of(&small, name), 0, "{name}");
        }
    }

    #[cfg(feature = "js")] // E104-M5
    #[test]
    fn a_page_reports_the_memos_its_scripts_filled() {
        let html = "<p id=p onclick='this.offsetWidth'>x</p><script>1</script>";
        let base = Url::parse("http://example.com/").unwrap();
        let loader = std::rc::Rc::new(LocalLoader);
        let mut page = Page::load_live(html, &base, 200.0, loader, MediaPrefs::default());
        assert_eq!(of(&page.memory(), "js: geometry memo boxes"), 0);
        let p = page.fragment_target("p").unwrap();
        page.dispatch_event(p, "click");
        assert!(of(&page.memory(), "js: geometry memo boxes") > 0);
    }
}
