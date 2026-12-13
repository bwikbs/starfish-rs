//! E104-M2: what a [`StyledTree`] holds, for `starfish bench --memory`.
//!
//! Estimates: a hash table counts its capacity times (key + value + one
//! control byte); a shared `Rc<ComputedStyle>` counts once per allocation
//! (E96-M4: elements with the same cascade inputs share one), as
//! `size_of::<ComputedStyle>()` plus the two reference counts. Left out: the
//! heaps a computed style owns one level down (its font family list,
//! shadow / transform / gradient vectors, `content` strings…) — most styles
//! own none, and following every field would duplicate `ComputedStyle`'s
//! definition here.

use std::collections::HashSet;
use std::mem::size_of;
use std::rc::Rc;

use starfish_dom::memory::{map_bytes, set_bytes};
use starfish_dom::MemoryReport;

use crate::{ComputedStyle, StyledTree};

const RC_HEADER: usize = 2 * size_of::<usize>();

impl MemoryReport for StyledTree {
    fn bytes(&self) -> Vec<(&'static str, usize)> {
        let mut seen: HashSet<*const ComputedStyle> = HashSet::new();
        let mut shared = 0;
        for style in self.styles.values().chain(self.unsampled.values()) {
            if seen.insert(Rc::as_ptr(style)) {
                shared += size_of::<ComputedStyle>() + RC_HEADER;
            }
        }
        let pseudos = [
            &self.before,
            &self.after,
            &self.marker,
            &self.placeholder,
            &self.first_letter,
        ];
        let pseudo = pseudos
            .iter()
            .map(|m| {
                map_bytes(m)
                    + m.values()
                        .map(|b| size_of::<(ComputedStyle, String)>() + b.1.capacity())
                        .sum::<usize>()
            })
            .sum();
        vec![
            (
                "element map",
                map_bytes(&self.styles) + map_bytes(&self.unsampled),
            ),
            ("computed styles", shared),
            ("pseudo-element styles", pseudo),
            ("counted", set_bytes(&self.counted)),
        ]
    }
}

#[cfg(test)]
mod e104_tests {
    use std::collections::HashMap;

    use super::*;

    #[test]
    fn shared_styles_count_once() {
        let html = format!("<body>{}</body>", "<p>a</p>".repeat(200));
        let doc = starfish_html::parse(&html);
        let tree = crate::style_tree(&doc, &[]);
        let named: HashMap<_, _> = tree.bytes().into_iter().collect();
        // 200 identical paragraphs share one allocation: far less than one each.
        assert!(named["computed styles"] < 50 * size_of::<ComputedStyle>());
        assert!(named["computed styles"] >= size_of::<ComputedStyle>());
        assert!(named["element map"] >= 200 * size_of::<usize>());
    }
}
