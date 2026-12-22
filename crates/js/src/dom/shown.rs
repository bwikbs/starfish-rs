//! E108-M4: the styles and boxes `getComputedStyle`, the geometry members and
//! the hit tests read, kept while the document is the same and brought up to
//! date where a mutation reaches (`docs/design/E108-M4.md`), as `Page` does
//! for its frames.
// E139-M1: `sampled` has the animated styles over them.
// shortcut: an animated page a script measures is laid out again for each
// time of the clock, where the change of a style is not a paint-only one.

use std::cell::Ref;
use std::rc::Rc;

use starfish_dom::{Document, NodeId};
use starfish_layout::{relayout, LayoutBox, LayoutDamage, Rect};
use starfish_style::restyle_interaction; // E139-M2
use starfish_style::{restyle_mutation, style_tree_vp, RestyleDamage, StyledTree};

use super::DomState;

pub(crate) struct Shown {
    /// The document's mutation version `styled` stands for, and a copy of it.
    version: u64,
    pub doc: Document,
    sheets: Rc<Vec<starfish_css::Stylesheet>>,
    pub styled: StyledTree,
    /// E139-M1: what the animations put on it.
    overrides: starfish_style::AnimationOverrides,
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
        let old = self.doc.interaction();
        let was: std::collections::HashMap<_, _> = self.doc.copy_from(doc).into_iter().collect();
        let vp = state.viewport.get();
        // E139-M2: a page with transitions follows the pointer.
        if doc.interaction() != old {
            let styled = &mut self.styled;
            let same = was.is_empty()
                && restyle_interaction(doc, &self.sheets, vp, styled, old, None, None).is_some();
            (self.root, self.stale, self.version) = (None, None, doc.mutation_version());
            return same;
        }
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

    /// E139-M1: the same as they are shown, animated.
    pub(crate) fn animated(&self) -> Ref<'_, StyledTree> {
        match self.sampled.borrow().is_some() {
            true => Ref::map(self.sampled.borrow(), |s| &s.as_ref().expect("checked").styled),
            false => self.styled(),
        }
    }

    /// E139-M1: `sampled` from the styles and `overrides`.
    pub(crate) fn sample(&self, overrides: starfish_style::AnimationOverrides) {
        self.restyle();
        let shown = self.shown.borrow();
        let base = shown.as_ref().expect("filled above");
        let mut styled = base.styled.clone();
        let was = self.sampled.take();
        starfish_style::apply_overrides(
            &self.doc.borrow(),
            &base.sheets,
            &mut styled,
            &overrides,
            was.as_ref().map(|s| (&s.overrides, &s.styled)),
            self.viewport.get(),
        );
        let was = was.filter(|s| s.version == base.version);
        let (root, stale) = match was {
            Some(s) if s.root.is_some() => {
                let (_, mut damage) = s.stale.unwrap_or_default();
                damage.extend(styled.damage_since(&s.styled));
                damage.sort_by_key(|&(n, d)| (n.index(), std::cmp::Reverse(d)));
                damage.dedup_by_key(|d| d.0);
                (s.root, Some((Vec::new(), damage)))
            }
            _ => (None, None),
        };
        self.sampled.replace(Some(Shown {
            version: base.version,
            doc: Document::default(),
            sheets: base.sheets.clone(),
            overrides,
            styled,
            root,
            stale,
            pinned: None,
        }));
    }

    /// The boxes of the document as it is now, with their styles.
    pub(crate) fn laid_out(&self) -> Ref<'_, Shown> {
        self.restyle();
        let cell = if self.sampled.borrow().is_some() { &self.sampled } else { &self.shown };
        if let Some(s) = cell.borrow_mut().as_mut() {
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
        if let Some(s) = cell.borrow_mut().as_mut().filter(|s| s.pinned != now) {
            let (vp, (x, y), doc) = (self.viewport.get(), self.view.scroll.get(), self.doc.borrow());
            let window = Rect { x, y, width: vp.width, height: vp.height };
            let root = s.root.as_mut().expect("laid out above");
            starfish_layout::pin(root, &s.styled, window, &|b| doc.scroll_offset(b.style.node()));
            s.pinned = now;
        }
        Ref::map(cell.borrow(), |s| s.as_ref().expect("filled above"))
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
                overrides: Default::default(),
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
