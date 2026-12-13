//! E104-M2: what a box tree holds, for `starfish bench --memory`.
//!
//! Estimates: every box counts `size_of::<LayoutBox>()` (it lives in its
//! parent's `children` buffer, counted by capacity), plus its text, subgrid
//! tracks and placed floats. The tree E103-M3 keeps on the root for the next
//! `relayout` (`unlaid`) is a second tree, named on its own. Left out: the
//! image-size table's keys (`unlaid.images`, one URL per distinct image).

use std::mem::size_of;

use starfish_dom::memory::{map_bytes, vec_bytes};
use starfish_dom::MemoryReport;

use crate::LayoutBox;

/// (boxes, text and extras) of the tree under `b`, not counting `b` itself
/// (its slot is its parent's, or the owner's for a root).
fn walk(b: &LayoutBox, out: &mut (usize, usize, usize)) {
    out.0 += vec_bytes(&b.children);
    out.1 += b.text.as_ref().map_or(0, |t| t.capacity());
    out.1 += b.subgrid_cols.as_ref().map_or(0, vec_bytes);
    out.1 += b
        .flow
        .as_ref()
        .map_or(0, |f| f.len() * size_of::<crate::float::PlacedFloat>());
    out.2 += 1;
    for child in &b.children {
        walk(child, out);
    }
}

impl MemoryReport for LayoutBox {
    fn bytes(&self) -> Vec<(&'static str, usize)> {
        let mut laid = (size_of::<LayoutBox>(), 0, 0);
        walk(self, &mut laid);
        let mut kept = (0, 0, 0);
        if let Some(unlaid) = &self.unlaid {
            kept.0 = size_of::<crate::cache::Unlaid>() + size_of::<LayoutBox>();
            walk(&unlaid.root, &mut kept);
            kept.1 += map_bytes(&unlaid.images);
        }
        vec![
            ("boxes", laid.0),
            ("box text and extras", laid.1),
            ("tree kept for relayout", kept.0 + kept.1),
        ]
    }
}

impl LayoutBox {
    /// E104-M2: the number of boxes in this tree (this one included).
    pub fn box_count(&self) -> usize {
        let mut n = (0, 0, 0);
        walk(self, &mut n);
        n.2
    }
}

#[cfg(test)]
mod e104_tests {
    use std::collections::HashMap;

    use super::*;

    #[test]
    fn counts_every_box() {
        let html = format!("<body>{}</body>", "<p>some text</p>".repeat(100));
        let doc = starfish_html::parse(&html);
        let styled = starfish_style::style_tree(&doc, &[]);
        let root = crate::layout_default(&doc, &styled, 800.0);
        let named: HashMap<_, _> = root.bytes().into_iter().collect();
        assert!(root.box_count() >= 200);
        assert!(named["boxes"] >= root.box_count() * size_of::<LayoutBox>());
        // Each paragraph's runs hold its words (the collapsible space aside).
        assert!(named["box text and extras"] >= 100 * "sometext".len());
    }
}
