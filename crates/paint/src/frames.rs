//! E99-M1: child frames — the documents `<iframe>` elements load. A [`Page`]
//! keeps one [`ChildFrame`] per iframe element of its document; each is a
//! whole page (its own DOM, sheets, images and nested frames) sharing the
//! parent's loader. E99-M2 loads and paints them.

use starfish_dom::{Document, NodeId};
use starfish_layout::{BoxKind, BoxStyleRef, LayoutBox, Rect};

use crate::Page;

/// One `<iframe>`'s nested document.
// E99-M1: nothing loads frames yet; drop the `allow` in E99-M2.
#[allow(dead_code)]
pub(crate) struct ChildFrame<'a> {
    /// The nested document as a page of its own.
    pub page: Page<'a>,
    /// The size it was loaded and laid out for: the iframe's content box
    /// (CSS px).
    pub viewport: (f32, f32),
    /// Its origin, serialized (`"null"` for an opaque one: `srcdoc`, `data:`,
    /// a sandboxed frame) — what cross-frame script access is checked against.
    pub origin: String,
}

/// The `<iframe>` boxes of a laid-out tree with their content boxes in the
/// tree's own coordinates (no scroll offset or transform applied): what the
/// parent tells each child frame its viewport is.
#[allow(dead_code)] // E99-M1: until E99-M2 calls it
pub(crate) fn iframe_boxes(root: &LayoutBox, doc: &Document, out: &mut Vec<(NodeId, Rect)>) {
    if root.kind == BoxKind::Embed {
        if let BoxStyleRef::Node(id) = root.style {
            if doc.tag_name(id) == Some("iframe") {
                out.push((id, root.dimensions().content));
            }
        }
    }
    for child in &root.children {
        iframe_boxes(child, doc, out);
    }
}

#[cfg(test)]
mod e99_tests {
    use super::*;

    #[test]
    fn iframe_boxes_are_content_boxes() {
        let html = "<body style='margin:0'><iframe width=200 height=100 \
                    style='border:2px solid;padding:3px;display:block'></iframe>\
                    <embed width=10 height=10>";
        let doc = starfish_html::parse(html);
        let styled = starfish_style::style_tree(&doc, &[]);
        let root = starfish_layout::layout_default(&doc, &styled, 800.0);
        let mut boxes = Vec::new();
        iframe_boxes(&root, &doc, &mut boxes);
        assert_eq!(boxes.len(), 1);
        let r = boxes[0].1;
        assert_eq!((r.x, r.y, r.width, r.height), (5.0, 5.0, 200.0, 100.0));
    }
}
