//! E104-M2: the heap a parsed [`Stylesheet`] holds, for `starfish bench
//! --memory`. This crate does not depend on `starfish-dom` (where the
//! `MemoryReport` trait lives), so the sheet answers with an inherent
//! method and the page names the entries.
//!
//! Estimates: a `Vec` / `String` counts its capacity times its element size.
//! Counted one level down: the rules' selectors (their part vectors, not the
//! compounds' own vectors) and declarations (name, raw text, components and
//! their strings). The at-rule blocks count their rules the same way; their
//! conditions, `@font-face` sources, keyframes and `@property` /
//! `@counter-style` registrations count their top-level vector only.

use std::mem::size_of;

use crate::model::{Component, Declaration, Rule, Stylesheet};

fn vec_bytes<T>(v: &Vec<T>) -> usize {
    v.capacity() * size_of::<T>()
}

fn declaration_bytes(d: &Declaration) -> usize {
    d.name.capacity()
        + d.value.raw.capacity()
        + vec_bytes(&d.value.components)
        + d.value
            .components
            .iter()
            .map(|c| match c {
                Component::Keyword(s) | Component::Str(s) | Component::Raw(s) => s.capacity(),
                Component::Dimension { unit, .. } => unit.capacity(),
                Component::Function { name, raw_args } => name.capacity() + raw_args.capacity(),
                _ => 0,
            })
            .sum::<usize>()
}

fn rules_bytes(rules: &Vec<Rule>) -> (usize, usize) {
    let (mut selectors, mut declarations) = (vec_bytes(rules), 0);
    for rule in rules {
        selectors += vec_bytes(&rule.selectors)
            + rule
                .selectors
                .iter()
                .map(|s| vec_bytes(&s.parts))
                .sum::<usize>();
        declarations += vec_bytes(&rule.declarations)
            + rule
                .declarations
                .iter()
                .map(declaration_bytes)
                .sum::<usize>();
    }
    (selectors, declarations)
}

impl Stylesheet {
    /// (rules and selectors, declarations, at-rules) heap bytes.
    pub fn heap_bytes(&self) -> (usize, usize, usize) {
        let (mut selectors, mut declarations) = rules_bytes(&self.rules);
        let mut at = vec_bytes(&self.imports)
            + vec_bytes(&self.font_faces)
            + vec_bytes(&self.media_blocks)
            + vec_bytes(&self.keyframes)
            + vec_bytes(&self.supports_blocks)
            + vec_bytes(&self.layer_blocks)
            + vec_bytes(&self.layer_order)
            + vec_bytes(&self.container_blocks)
            + vec_bytes(&self.scope_blocks)
            + vec_bytes(&self.property_rules)
            + vec_bytes(&self.counter_style_rules);
        let blocks = self
            .media_blocks
            .iter()
            .map(|b| &b.rules)
            .chain(self.supports_blocks.iter().map(|b| &b.rules))
            .chain(self.layer_blocks.iter().map(|b| &b.rules))
            .chain(self.container_blocks.iter().map(|b| &b.rules))
            .chain(self.scope_blocks.iter().map(|b| &b.rules));
        for rules in blocks {
            let (s, d) = rules_bytes(rules);
            selectors += s;
            declarations += d;
        }
        for k in &self.keyframes {
            at += vec_bytes(&k.keyframes);
            for frame in &k.keyframes {
                declarations += vec_bytes(&frame.declarations)
                    + frame
                        .declarations
                        .iter()
                        .map(declaration_bytes)
                        .sum::<usize>();
            }
        }
        (selectors, declarations, at)
    }
}

#[cfg(test)]
mod e104_tests {
    #[test]
    fn counts_rules_and_blocks() {
        let small = crate::parse_stylesheet("a { color: red }");
        let big = crate::parse_stylesheet(
            &"a.b > c { color: red; margin: 1px 2px }\n@media (min-width: 1px) { d { color: blue } }\n"
                .repeat(50),
        );
        let (s0, d0, _) = small.heap_bytes();
        let (s1, d1, a1) = big.heap_bytes();
        assert!(s1 > 10 * s0 && d1 > 10 * d0);
        assert!(a1 > 0);
    }
}
