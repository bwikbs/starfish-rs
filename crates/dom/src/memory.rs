//! E104-M2: what a `Document` holds (`MemoryReport`).

use std::mem::size_of;

use crate::{Attr, CanvasOp, Document, MemoryReport, Node, NodeId, NodeKind};

/// The node arena, the heap of each node one level down (text, tag names,
/// attribute vectors and their strings) and the side tables.
// Leaves out: the bytes inside a canvas op (its text, gradient stops, image
// data, nested paths), the hash tables' control bytes and unused buckets,
// the doctype strings and the CSP policy strings.
impl MemoryReport for Document {
    fn bytes(&self) -> Vec<(&'static str, usize)> {
        let (mut text, mut names, mut attrs) = (0, 0, 0);
        for node in &self.nodes {
            match &node.kind {
                NodeKind::Text(s) | NodeKind::Comment(s) | NodeKind::ProcessingInstruction(_, s) => text += s.capacity(),
                NodeKind::Element(e) => {
                    names += e.name.capacity();
                    attrs += e.attrs.capacity() * size_of::<Attr>();
                    attrs += e.attrs.iter().map(|a| a.name.capacity() + a.value.capacity()).sum::<usize>();
                    // E114-M1: the control state counts with the attributes it shadows.
                    if let Some(st) = &e.state {
                        attrs += size_of::<crate::ControlState>()
                            + st.value.as_ref().map_or(0, String::capacity);
                    }
                }
                _ => {}
            }
        }
        let held = |v: &[CanvasOp]| v.iter().map(crate::canvas::weight).sum::<usize>();
        let ops = |v: &Vec<CanvasOp>| size_of::<(NodeId, Vec<CanvasOp>)>() + held(v);
        let side = self.canvas_ops.values().map(ops).sum::<usize>()
            + self.shadow_roots.capacity() * size_of::<(NodeId, NodeId)>()
            + self.popover_open.capacity() * size_of::<NodeId>()
            + self.top_layer.capacity() * size_of::<NodeId>()
            + (self.scroll_offsets.capacity() + self.scroll_directions.capacity()) * size_of::<(NodeId, (f32, f32))>()
            + self.text_selections.capacity() * size_of::<(NodeId, crate::TextSelection)>();
        vec![
            ("nodes", self.nodes.capacity() * size_of::<Node>()),
            ("text", text),
            ("tag names", names),
            ("attributes", attrs),
            ("side tables", side),
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_document_reports_its_nodes_text_and_attributes() {
        let mut doc = Document::new();
        let of = |doc: &Document, name: &str| doc.bytes().iter().find(|e| e.0 == name).unwrap().1;
        let nodes = of(&doc, "nodes");
        assert!(nodes >= size_of::<Node>());
        assert_eq!(of(&doc, "text") + of(&doc, "attributes"), 0);
        let div = doc.create_element("div");
        doc.set_attribute(div, "class", "note");
        let text = doc.create_text("hello");
        doc.append_child(div, text);
        doc.append_child(doc.root(), div);
        assert!(of(&doc, "nodes") > nodes);
        assert!(of(&doc, "text") >= 5);
        assert!(of(&doc, "tag names") >= 3);
        assert!(of(&doc, "attributes") >= size_of::<Attr>() + "classnote".len());
    }
}
