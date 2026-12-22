//! E104-M2: what a box tree holds (`MemoryReport`).

use std::mem::size_of;

use starfish_dom::MemoryReport;

use crate::LayoutBox;

/// (boxes — the box itself plus the unused capacity of child vectors —,
/// text, per-box extras) below and including `b`, in bytes.
fn tree(b: &LayoutBox, top: bool) -> (usize, usize, usize) {
    let own = if top { size_of::<LayoutBox>() } else { 0 }; // a child lives in its parent's vector
    let mut sum = (
        own + b.children.capacity() * size_of::<LayoutBox>(),
        b.text.as_ref().map_or(0, String::capacity),
        [&b.subgrid_cols, &b.subgrid_rows]
            .map(|s| s.as_ref().map_or(0, |v| v.0.capacity() * size_of::<f32>()))
            .iter()
            .sum::<usize>()
            + b.flow.as_ref().map_or(0, |f| f.len() * size_of::<crate::float::PlacedFloat>()),
    );
    for child in &b.children {
        let (boxes, text, extra) = tree(child, false);
        sum = (sum.0 + boxes, sum.1 + text, sum.2 + extra);
    }
    sum
}

/// The tree below a root box, and the tree from before layout that
/// `relayout` keeps in the root to start the next frame from (E103-M3).
// Leaves out: the image sizes the kept tree was built with
// (`Unlaid::images`) and a float's `shape-outside` polygon.
impl MemoryReport for LayoutBox {
    fn bytes(&self) -> Vec<(&'static str, usize)> {
        let (boxes, text, extra) = tree(self, true);
        let unlaid = self.unlaid.as_ref().map_or(0, |u| {
            let (boxes, text, extra) = tree(&u.root, true);
            let measures = u.measures.capacity() * size_of::<(crate::cache::MeasureKey, f32)>();
            size_of::<crate::cache::Unlaid>() + boxes + text + extra + measures
        });
        vec![
            ("boxes", boxes),
            ("box text", text),
            ("floats and tracks", extra),
            ("tree before layout", unlaid),
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{BoxKind, BoxStyleRef};
    use starfish_dom::NodeId;

    #[test]
    fn a_box_tree_reports_its_boxes_and_text() {
        let style = || BoxStyleRef::Node(NodeId::from_index(0));
        let mut root = LayoutBox::new(BoxKind::BlockContainer, style());
        let of = |b: &LayoutBox, name: &str| b.bytes().iter().find(|e| e.0 == name).unwrap().1;
        assert_eq!(of(&root, "boxes"), size_of::<LayoutBox>());
        let mut text = LayoutBox::new(BoxKind::TextRun, style());
        text.text = Some("hello".into());
        root.children.push(text);
        assert!(of(&root, "boxes") >= 2 * size_of::<LayoutBox>());
        assert!(of(&root, "box text") >= 5);
        assert_eq!(of(&root, "tree before layout"), 0);
    }
}
