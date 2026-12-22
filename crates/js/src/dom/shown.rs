//! E108-M4: the styles and boxes `getComputedStyle`, the geometry members and
//! the hit tests read, kept while the document is the same and brought up to
//! date where a mutation reaches (`docs/design/E108-M4.md`), as `Page` does
//! for its frames.
// shortcut: no animation or transition is sampled: scripts see the styles an
// element animates to; pass the clock down when a page measures one.

use std::cell::Ref;
use std::rc::Rc;

use starfish_dom::{Document, NodeId};
use starfish_layout::{damaged_node, relayout, LayoutBox, LayoutDamage, Rect};
use starfish_style::{
    restyle_interaction, restyle_mutation, style_tree_vp, RestyleDamage, StyledTree,
};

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
    /// E108-M8: the version and the scroll position of the window `root` is
    /// pinned for; `None`: it is not yet.
    pinned: Option<(u64, (f32, f32))>,
}

impl Shown {
    /// The scroll offsets changed, which neither styles nor boxes depend on.
    pub fn scrolled(&mut self, from: u64, to: u64) {
        if self.version == from {
            self.version = to;
        }
    }

    /// An image has another size.
    pub fn resized(&mut self) {
        self.stale.get_or_insert_with(Default::default);
    }

    /// The styles of `doc` from those of its earlier state. False: it takes a
    /// full cascade.
    fn restyle(&mut self, doc: &Document, state: &DomState) -> bool {
        let (before, now) = (self.doc.interaction(), doc.interaction());
        let was: std::collections::HashMap<_, _> = self.doc.copy_from(doc).into_iter().collect();
        let vp = state.viewport.get();
        let (sheets, styled) = (&self.sheets, &mut self.styled);
        // E146-M3: first the nodes, then the focus and the like.
        self.doc.set_interaction(before);
        let run = restyle_mutation(&self.doc, sheets, vp, styled, &was, None, None);
        let Some((mut damage, _)) = run else { return false };
        self.doc.set_interaction(now);
        if before != now {
            let run = restyle_interaction(&self.doc, sheets, vp, styled, before, None, None);
            let Some((more, _)) = run else { return false };
            damage.extend(more);
        }
        if starfish_layout::check_incremental() {
            let full = style_tree_vp(doc, &self.sheets, vp);
            if let Some(d) = self.styled.first_difference(&full) {
                panic!("STARFISH_CHECK_INCREMENTAL: the styles scripts see: {d}");
            }
        }
        if self.root.is_some() {
            let (nodes, styles) = self.stale.get_or_insert_with(Default::default);
            let damaged = |(&n, old): (_, &Option<_>)| damaged_node(doc, n, old.as_ref());
            nodes.extend(was.iter().filter_map(damaged)); // E146-M3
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
                s.pinned = None;
                #[cfg(test)]
                super::geometry::LAYOUT_REBUILDS.with(|c| c.set(c.get() + 1));
            }
        }
        // E108-M8
        let now = Some((self.doc.borrow().mutation_version(), self.view.scroll.get()));
        if let Some(s) = self.shown.borrow_mut().as_mut().filter(|s| s.pinned != now) {
            let (vp, (x, y), doc) = (self.viewport.get(), self.view.scroll.get(), self.doc.borrow());
            let window = Rect { x, y, width: vp.width, height: vp.height };
            let root = s.root.as_mut().expect("laid out above");
            starfish_layout::pin(root, &s.styled, window, &|b| doc.scroll_offset(b.style.node()));
            s.pinned = now;
        }
        Ref::map(self.shown.borrow(), |s| s.as_ref().expect("filled above"))
    }

    fn restyle(&self) {
        let version = self.doc.borrow().mutation_version();
        if self.shown.borrow().as_ref().is_some_and(|s| s.version == version) {
            return;
        }
        let sheets = self.sheets();
        starfish_layout::set_font_units(self.measurer.borrow().clone()); // E108-M4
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
                pinned: None,
            });
        }
        #[cfg(test)]
        super::computed::STYLE_TREE_REBUILDS.with(|c| c.set(c.get() + 1));
    }
}
