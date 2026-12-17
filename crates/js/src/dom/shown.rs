//! E108-M4: the styles and boxes `getComputedStyle`, the geometry members and
//! the hit tests read, kept while the document is the same and brought up to
//! date where a mutation reaches (`docs/design/E108-M4.md`), as `Page` does
//! for its frames.
// shortcut: no animation or transition is sampled: scripts see the styles an
// element animates to; pass the clock down when a page measures one.

use std::cell::Ref;
use std::rc::Rc;

use starfish_dom::{Document, NodeId};
use starfish_layout::{relayout, LayoutBox, LayoutDamage};
use starfish_style::{restyle_mutation, style_tree_vp, RestyleDamage, StyledTree};

use super::DomState;

pub(crate) struct Shown {
    /// The document's mutation version `styled` stands for, and a copy of it.
    version: u64,
    pub doc: Document,
    sheets: Rc<Vec<starfish_css::Stylesheet>>,
    pub styled: StyledTree,
    pub root: Option<LayoutBox>,
    /// Since `root` was laid out: the nodes that changed and the damage of the
    /// styles that did; `None`: `root` is up to date.
    stale: Option<(Vec<NodeId>, Vec<(NodeId, RestyleDamage)>)>,
}

impl Shown {
    /// The scroll offsets changed, which neither styles nor boxes depend on.
    pub fn scrolled(&mut self, from: u64, to: u64) {
        if self.version == from {
            self.version = to;
        }
    }

    /// An image has another size, or text is measured otherwise (`fonts`).
    pub fn resized(&mut self, fonts: bool) {
        self.stale.get_or_insert_with(Default::default);
        if fonts {
            self.root = None;
        }
    }

    /// The styles of `doc` from those of its earlier state. False: it takes a
    /// full cascade.
    fn restyle(&mut self, doc: &Document, state: &DomState) -> bool {
        if doc.interaction() != self.doc.interaction() {
            return false;
        }
        let was: std::collections::HashMap<_, _> = self.doc.copy_from(doc).into_iter().collect();
        let vp = state.viewport.get();
        let Some((damage, _)) =
            restyle_mutation(doc, &self.sheets, vp, &mut self.styled, &was, None, None)
        else {
            return false;
        };
        if starfish_layout::check_incremental() {
            let full = style_tree_vp(doc, &self.sheets, vp);
            if let Some(d) = self.styled.first_difference(&full) {
                panic!("STARFISH_CHECK_INCREMENTAL: the styles scripts see: {d}");
            }
        }
        if self.root.is_some() {
            let (nodes, styles) = self.stale.get_or_insert_with(Default::default);
            nodes.extend(was.into_keys());
            nodes.sort_unstable_by_key(|n| n.index());
            nodes.dedup();
            styles.extend(damage);
            // The worst of each element still in the tree.
            styles.retain(|(n, _)| self.styled.get(*n).is_some());
            styles.sort_by_key(|&(n, d)| (n.index(), std::cmp::Reverse(d)));
            styles.dedup_by_key(|s| s.0);
        }
        self.version = doc.mutation_version();
        true
    }
}

impl DomState {
    /// The styles of the document as it is now.
    pub(crate) fn styled(&self) -> Ref<'_, StyledTree> {
        self.restyle();
        Ref::map(self.shown.borrow(), |s| &s.as_ref().expect("filled above").styled)
    }

    /// The boxes of the document as it is now, with their styles.
    pub(crate) fn laid_out(&self) -> Ref<'_, Shown> {
        self.restyle();
        if let Some(s) = self.shown.borrow_mut().as_mut() {
            if s.root.is_none() || s.stale.is_some() {
                let (nodes, styles) = s.stale.take().unwrap_or_default();
                s.root = Some(relayout(
                    s.root.take(),
                    Some(LayoutDamage { nodes: &nodes, styles: &styles }),
                    &self.doc.borrow(),
                    &s.styled,
                    self.viewport.get().width,
                    &**self.measurer.borrow(),
                    &super::resource::Images(self),
                ));
                #[cfg(test)]
                super::geometry::LAYOUT_REBUILDS.with(|c| c.set(c.get() + 1));
            }
        }
        Ref::map(self.shown.borrow(), |s| s.as_ref().expect("filled above"))
    }

    fn restyle(&self) {
        let version = self.doc.borrow().mutation_version();
        if self.shown.borrow().as_ref().is_some_and(|s| s.version == version) {
            return;
        }
        let sheets = self.sheets();
        let doc = self.doc.borrow();
        let mut shown = self.shown.borrow_mut();
        let kept = shown.as_mut().filter(|s| Rc::ptr_eq(&s.sheets, &sheets));
        if !kept.is_some_and(|s| s.restyle(&doc, self)) {
            *shown = Some(Shown {
                version,
                doc: doc.clone(),
                styled: style_tree_vp(&doc, &sheets, self.viewport.get()),
                sheets,
                root: None,
                stale: None,
            });
        }
        #[cfg(test)]
        super::computed::STYLE_TREE_REBUILDS.with(|c| c.set(c.get() + 1));
    }
}
