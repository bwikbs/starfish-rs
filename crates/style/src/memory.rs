//! E104-M2: what the styles and the author sheets hold (`MemoryReport`).

use std::collections::HashSet;
use std::mem::size_of;
use std::rc::Rc;

use starfish_css::{Component, Declaration, Rule, Selector, SelectorPart, Stylesheet};
use starfish_dom::{MemoryReport, NodeId};

use crate::{ComputedStyle, StyledTree};

fn vec<T>(v: &Vec<T>) -> usize {
    v.capacity() * size_of::<T>()
}

fn boxed<T>(b: &Option<Box<T>>) -> usize {
    b.as_ref().map_or(0, |_| size_of::<T>())
}

/// The heap one level below a `ComputedStyle`: its vectors, its boxed
/// values and the font family names.
// Leaves out: what those vectors' elements own (a background layer's image
// URL and gradient stops, a transition's property name, grid area names…)
// and the custom-property map, which is shared along the tree
// (`custom_props`, counted once per map in `StyledTree::bytes`).
fn heap(s: &ComputedStyle) -> usize {
    vec(&s.background_layers)
        + boxed(&s.background_lists)
        + boxed(&s.mask_lists)
        + boxed(&s.border_radius_v)
        + vec(&s.box_shadow)
        + vec(&s.text_shadow)
        + vec(&s.transform)
        + boxed(&s.individual_transform)
        + boxed(&s.space)
        + vec(&s.filter)
        + vec(&s.background_blend_mode)
        + vec(&s.mask)
        + vec(&s.backdrop_filter)
        + vec(&s.font_family)
        + s.font_family.iter().map(String::capacity).sum::<usize>()
        + boxed(&s.font_feature_settings)
        + boxed(&s.font_variation_settings)
        + s.container_name.as_ref().map_or(0, String::capacity)
        + boxed(&s.shape_outside)
        + boxed(&s.border_image)
        + boxed(&s.offset)
        + boxed(&s.anchor)
        + boxed(&s.text_emphasis)
        + boxed(&s.scroll_snap)
        + boxed(&s.scroll_inset)
        + vec(&s.grid_template_columns)
        + vec(&s.grid_template_rows)
        + vec(&s.grid_column_names)
        + vec(&s.grid_row_names)
        + vec(&s.grid_auto_columns)
        + vec(&s.grid_auto_rows)
        + vec(&s.grid_template_areas)
        + vec(&s.animation)
        + vec(&s.transitions)
        + vec(&s.counter_reset)
        + vec(&s.counter_increment)
        + vec(&s.counter_set)
        + boxed(&s.list_style_custom)
        + s.list_style_image.as_ref().map_or(0, |u| u.len())
        + boxed(&s.quotes)
}

/// The styles of a tree: each shared allocation once (E96-M4 shares one
/// between the elements whose cascade read the same inputs).
// Leaves out: the hash tables' control bytes; an allocation two trees share
// (a frame and the one a mutation made from it) is counted in each.
impl MemoryReport for StyledTree {
    fn bytes(&self) -> Vec<(&'static str, usize)> {
        let mut seen = HashSet::new();
        let mut props = HashSet::new();
        let (mut structs, mut heaps, mut custom) = (0, 0, 0);
        let mut style = |s: &ComputedStyle, heaps: &mut usize| {
            *heaps += heap(s);
            if props.insert(Rc::as_ptr(&s.custom_props)) {
                custom += s.custom_props.capacity() * size_of::<(String, Vec<Component>)>();
                custom += s.custom_props.iter().map(|(k, v)| k.capacity() + vec(v)).sum::<usize>();
            }
        };
        for rc in self.styles.values().chain(self.unsampled.values()) {
            if seen.insert(Rc::as_ptr(rc)) {
                structs += size_of::<ComputedStyle>() + 2 * size_of::<usize>(); // the Rc counts
                style(rc, &mut heaps);
            }
        }
        let mut pseudo = 0;
        let maps = [
            &self.before,
            &self.after,
            &self.marker,
            &self.placeholder,
            &self.first_letter,
            &self.first_line, // E115-M3
            &self.first_line_of,
        ];
        for b in maps.iter().flat_map(|m| m.values()) {
            pseudo += size_of::<(ComputedStyle, String)>() + b.1.capacity();
            style(&b.0, &mut pseudo);
        }
        let slot = size_of::<(NodeId, usize)>();
        let tables = (self.styles.capacity() + self.unsampled.capacity()) * slot
            + maps.iter().map(|m| m.capacity() * slot).sum::<usize>()
            + self.counted.capacity() * size_of::<NodeId>();
        vec![
            ("computed styles", structs),
            ("style vectors", heaps),
            ("custom properties", custom),
            ("pseudo-element styles", pseudo),
            ("node tables", tables),
        ]
    }
}

fn selectors(list: &Vec<Selector>) -> usize {
    let part = |p: &SelectorPart| match p {
        SelectorPart::Compound(c) => {
            c.tag.as_ref().map_or(0, String::capacity)
                + vec(&c.ids)
                + vec(&c.classes)
                + c.ids.iter().chain(&c.classes).map(String::capacity).sum::<usize>()
                + vec(&c.attrs)
                + vec(&c.pseudos)
        }
        SelectorPart::Combinator(_) => 0,
    };
    vec(list) + list.iter().map(|s| vec(&s.parts) + s.parts.iter().map(part).sum::<usize>()).sum::<usize>()
}

fn declarations(list: &Vec<Declaration>) -> usize {
    let text = |c: &Component| match c {
        Component::Keyword(s) | Component::Str(s) | Component::Raw(s) => s.capacity(),
        Component::Dimension { unit, .. } => unit.capacity(),
        Component::Function { name, raw_args } => name.capacity() + raw_args.capacity(),
        Component::Number(_) | Component::Color(_) | Component::Comma => 0,
    };
    let one = |d: &Declaration| {
        d.name.capacity()
            + d.value.raw.capacity()
            + vec(&d.value.components)
            + d.value.components.iter().map(text).sum::<usize>()
    };
    vec(list) + list.iter().map(one).sum::<usize>()
}

/// What parsed sheets hold: their rules at the top level and in `@media`,
/// `@supports`, `@layer`, `@container` and `@scope` blocks, and their
/// `@keyframes`. A free function: `starfish_css` does not know
/// `MemoryReport` (it does not depend on `starfish_dom`).
// Leaves out: the arguments of attribute selectors and of functional
// pseudo-classes (`:is()`, `:not()`, `:has()`…), the blocks' conditions,
// `@font-face` / `@property` / `@counter-style` rules and `@import` URLs.
pub fn sheets_memory(sheets: &[Stylesheet]) -> Vec<(&'static str, usize)> {
    let (mut rule_bytes, mut selector_bytes, mut declaration_bytes) = (0, 0, 0);
    let mut rules = |list: &Vec<Rule>| {
        rule_bytes += vec(list);
        for rule in list {
            selector_bytes += selectors(&rule.selectors);
            declaration_bytes += declarations(&rule.declarations);
        }
    };
    let mut keyframes = 0;
    for sheet in sheets {
        rules(&sheet.rules);
        sheet.media_blocks.iter().for_each(|b| rules(&b.rules));
        sheet.supports_blocks.iter().for_each(|b| rules(&b.rules));
        sheet.layer_blocks.iter().for_each(|b| rules(&b.rules));
        sheet.container_blocks.iter().for_each(|b| rules(&b.rules));
        sheet.scope_blocks.iter().for_each(|b| rules(&b.rules));
        for k in &sheet.keyframes {
            keyframes += vec(&k.keyframes);
            keyframes += k.keyframes.iter().map(|f| declarations(&f.declarations)).sum::<usize>();
        }
    }
    vec![
        ("rules", rule_bytes),
        ("selectors", selector_bytes),
        ("declarations", declaration_bytes + keyframes),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn of(entries: &[(&'static str, usize)], name: &str) -> usize {
        entries.iter().find(|e| e.0 == name).unwrap().1
    }

    #[test]
    fn sheets_report_rules_selectors_and_declarations() {
        let small = [starfish_css::parse_stylesheet("p { color: red }")];
        let big = [starfish_css::parse_stylesheet(
            "p.a, div#b > span { color: red; margin: 1px 2px } @media print { i { top: 0 } }",
        )];
        for name in ["rules", "selectors", "declarations"] {
            assert!(of(&sheets_memory(&small), name) > 0, "{name}");
            assert!(of(&sheets_memory(&big), name) > of(&sheets_memory(&small), name), "{name}");
        }
    }

    #[test]
    fn a_styled_tree_counts_a_shared_style_once() {
        let doc = starfish_html::parse("<p>a</p><p>b</p><p>c</p><p style='color:red'>d</p>");
        let styled = crate::style_tree(&doc, &[]);
        let elements = styled.styles.len();
        let unique = styled.styles.values().map(Rc::as_ptr).collect::<HashSet<_>>().len();
        assert!(unique < elements, "{unique} of {elements}");
        let structs = of(&styled.bytes(), "computed styles");
        assert_eq!(structs, unique * (size_of::<ComputedStyle>() + 16));
    }
}
