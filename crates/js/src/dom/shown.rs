//! E108-M4: the styles and boxes `getComputedStyle`, the geometry members and
//! the hit tests read, kept while the document is the same and brought up to
//! date where a mutation reaches (`docs/design/E108-M4.md`), as `Page` does
//! for its frames.
// E139-M10: the styles are those with the animations on them while something
// reads them, and those without while they are restyled and compared.
// shortcut: an animated page a script measures is laid out again for each
// time of the clock, where the change of a style is not a paint-only one.

use std::cell::{Ref, RefCell};
use std::collections::HashSet;
use std::rc::Rc;

use starfish_dom::{Document, NodeId};
use starfish_layout::snap::Snapper;
use starfish_layout::{damaged_node, relayout, LayoutBox, LayoutDamage, Rect};
use starfish_style::container::Containers;
use starfish_css::PseudoElement;
use starfish_style::ComputedStyle;
use starfish_style::{apply_overrides, restyle_interaction, Changes, Restyled}; // E139-M2, M10
use starfish_style::{prepare_restyle, restyle_mutation, style_tree_containers, RestyleDamage, StyledTree};

use super::DomState;
use crate::HostRequest;

pub(crate) struct Shown {
    /// The document's mutation version `styled` stands for, and a copy of it.
    version: u64,
    pub doc: Document,
    sheets: Rc<Vec<starfish_css::Stylesheet>>,
    pub styled: StyledTree,
    pub root: Option<LayoutBox>,
    /// Since `root` was laid out: the nodes that changed and the damage of the
    /// styles that did (E139-M10: or what those were); `None`: `root` is up to
    /// date.
    stale: Option<(Vec<NodeId>, Vec<(NodeId, RestyleDamage)>, Changes)>,
    /// E139-M9: the nodes that may have other styles or another place than at
    /// the last style change event (`None`: any).
    pub dirty: Option<HashSet<NodeId>>,
    /// E108-M8: the version and the scroll position of the window `root` is
    /// pinned for; `None`: it is not yet.
    pinned: Option<(u64, (f32, f32))>,
    /// E226-M2: whether the boxes are others than when the scroll containers snapped.
    unsnapped: bool,
    /// E225-M1: how far the window was scrolled for the styles.
    scroll: (f32, f32),
    /// E231-M6: what `boxless` gave last.
    boxless: RefCell<Option<Boxless>>,
}

type Boxless = ((u64, NodeId, PseudoElement), Option<ComputedStyle>);

impl Shown {
    /// E231-M6: the style of a pseudo-element of `node` that has no box; `None`: no rule is for it.
    pub fn boxless(&self, state: &DomState, node: NodeId, pe: PseudoElement) -> Option<ComputedStyle> {
        let key = (self.version, node, pe);
        let mut kept = self.boxless.borrow_mut();
        if kept.as_ref().is_none_or(|k| k.0 != key) {
            let vp = state.viewport.get();
            let style = match &key.2 {
                PseudoElement::Transition(p) => super::view_transition::boxless(&self.doc, &self.sheets, vp, node, p), // E234-M6
                pe => starfish_style::boxless_pseudo(&self.doc, &self.sheets, vp, &self.styled, node, pe),
            };
            *kept = Some((key, style));
        }
        kept.as_ref().expect("filled above").1.clone()
    }

    /// The scroll offsets changed, which boxes do not depend on, nor mostly styles.
    pub fn scrolled(&mut self, from: u64, to: u64) {
        if self.version == from && !self.styled.asks_scroll() {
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
        // E146-M3: first the nodes, then the focus and the like. (E139-M2: a page
        // with transitions follows the pointer.)
        self.doc.set_interaction(before);
        let run = restyle_mutation(&self.doc, sheets, vp, styled, &was, None, None);
        let Some((mut damage, mut restyled)) = run else { return false };
        self.doc.set_interaction(now);
        if before != now {
            let run = restyle_interaction(&self.doc, sheets, vp, styled, before, None, None);
            let Some(more) = run else { return false };
            restyled.extend(more);
        }
        if starfish_layout::check_incremental() {
            let like = self.styled.containers().clone();
            let full = style_tree_containers(doc, &self.sheets, vp, like);
            if let Some(d) = self.styled.first_difference(&full) {
                panic!("STARFISH_CHECK_INCREMENTAL: the styles scripts see: {d}");
            }
        }
        if let Some(dirty) = &mut self.dirty {
            dirty.extend(was.keys());
            dirty.extend(damage.iter().map(|d| d.0));
            dirty.extend(restyled.iter().map(|r| r.node));
        }
        if self.root.is_some() {
            // Those that were not there: the others' is worked out in the end.
            let known: HashSet<_> = restyled.iter().map(|r| r.node).collect();
            damage.retain(|d| !known.contains(&d.0));
            self.changed(restyled);
            let (nodes, styles, _) = self.stale.get_or_insert_with(Default::default);
            let damaged = |(&n, old): (_, &Option<_>)| damaged_node(doc, n, old.as_ref());
            nodes.extend(was.iter().filter_map(damaged)); // E146-M3
            nodes.sort_unstable_by_key(|n| n.index());
            nodes.dedup();
            styles.extend(damage);
        }
        self.version = doc.mutation_version();
        true
    }

    /// E139-M10: styles are others now than `was`.
    fn changed(&mut self, was: Vec<Restyled>) {
        self.boxless.take();
        if self.root.is_some() && !was.is_empty() {
            self.stale.get_or_insert_with(Default::default).2.extend(was);
        }
    }
}

impl DomState {
    /// The styles of the document as it is now. E139-M10: without animations.
    pub(crate) fn styled(&self) -> Ref<'_, StyledTree> {
        self.restyle();
        if self.shown.borrow().as_ref().is_some_and(|s| s.styled.sampled() > 0) {
            let mut shown = self.shown.borrow_mut();
            let s = shown.as_mut().expect("filled above");
            match s.styled.take_off() {
                Some(was) => s.changed(was),
                None => {
                    drop(shown.take());
                    drop(shown);
                    self.restyle();
                }
            }
        }
        Ref::map(self.shown.borrow(), |s| &s.as_ref().expect("filled above").styled)
    }

    /// E139-M1: the same as they are shown, animated (`DomState::effects`).
    pub(crate) fn animated(&self) -> Ref<'_, StyledTree> {
        self.animate();
        Ref::map(self.shown.borrow(), |s| &s.as_ref().expect("filled above").styled)
    }

    /// E139-M10: put the effects of now on the styles, where they are not yet.
    fn animate(&self) {
        self.restyle();
        let effects = self.effects.borrow();
        let mut shown = self.shown.borrow_mut();
        let s = shown.as_mut().expect("filled above");
        if effects.effects.is_empty() && s.styled.sampled() == 0 {
            return;
        }
        let (doc, vp) = (self.doc.borrow(), self.viewport.get());
        match apply_overrides(&doc, &s.sheets, &mut s.styled, &effects, vp) {
            Some(was) => {
                #[cfg(test)]
                super::computed::SAMPLED.with(|c| c.set(c.get() + s.styled.sampled() as u32));
                s.changed(was);
            }
            None => {
                *shown = None;
                drop(shown);
                self.animate();
            }
        }
    }

    /// E152-M4: the fonts are others now: every length may be another one.
    pub(crate) fn fonts_changed(&self) {
        self.shown.replace(None);
        // The host has to paint the document again.
        let mut doc = self.doc.borrow_mut();
        let same = doc.interaction();
        doc.set_interaction(same);
    }

    /// The boxes of the document as it is now, with their styles.
    pub(crate) fn laid_out(&self) -> Ref<'_, Shown> {
        self.animate();
        // E152-M3
        if let Some(s) = self.shown.borrow().as_ref().filter(|s| s.root.is_none()) {
            starfish_layout::want_fonts(&self.doc.borrow(), &s.styled, &**self.measurer.borrow());
        }
        self.load_fonts();
        let now = Some((self.doc.borrow().mutation_version(), self.view.scroll.get()));
        if let Some(s) = self.shown.borrow_mut().as_mut() {
            // E227-M5
            if s.pinned.is_some() && s.pinned != now && s.root.as_ref().is_some_and(|r| r.follows_scroll()) {
                s.stale.get_or_insert_default();
            }
            self.lay_out(s);
        }
        // E152-M3: again with the fonts its text needs, and then what these do not have.
        if self.load_fonts() {
            self.shown.replace(None);
            return self.laid_out();
        }
        self.snap_again();
        // E108-M8
        let now = Some((self.doc.borrow().mutation_version(), self.view.scroll.get()));
        if let Some(s) = self.shown.borrow_mut().as_mut().filter(|s| s.pinned != now) {
            let (window, doc) = (self.window(), self.doc.borrow());
            let root = s.root.as_mut().expect("laid out above");
            starfish_layout::pin(root, &s.styled, window, &|b| doc.scroll_offset(b.style.node()));
            s.pinned = now;
        }
        Ref::map(self.shown.borrow(), |s| s.as_ref().expect("filled above"))
    }

    /// E227-M5: a frame ends.
    pub(crate) fn remember_anchors(&self) {
        if starfish_style::anchor::seen() {
            let shown = self.laid_out();
            starfish_layout::anchor::remember(shown.root.as_ref().expect("laid out"), &shown.styled, &self.doc.borrow());
        }
    }

    /// E226-M2: what snaps is where its snap targets are after a new layout.
    fn snap_again(&self) {
        let mut shown = self.shown.borrow_mut();
        let Some(s) = shown.as_mut().filter(|s| s.unsnapped) else { return };
        s.unsnapped = false;
        let ids = s.styled.snappers();
        if !ids.is_empty() {
            self.view.scroll_snaps.set(true);
        }
        // (A caller that reads the document meanwhile has it done the next time.)
        let Ok(mut doc) = self.doc.try_borrow_mut() else {
            s.unsnapped = !ids.is_empty();
            return;
        };
        for id in ids {
            let root = s.root.as_ref().expect("laid out");
            let window = id == root.style.node();
            let at = if window { self.view.scroll.get() } else { doc.scroll_offset(id) };
            if doc.snapped(id).is_some_and(|s| s.moving) {
                continue;
            }
            let Some(snapper) = self.snapper(root, &s.styled, &doc, id) else { continue };
            let now = snapper.stay(&doc, doc.snapped(id), at);
            let to = now.at;
            doc.set_snapped(id, Some(now));
            if to == at {
                continue;
            }
            self.view.resnapped.borrow_mut().push(id);
            if window {
                self.view.scroll.set(to);
                self.requests.borrow_mut().push(HostRequest::Scroll(to.0, to.1));
                continue;
            }
            let old = doc.mutation_version();
            doc.set_scroll_offset(id, to.0, to.1);
            s.scrolled(old, doc.mutation_version());
        }
    }

    /// E226-M1: what the scroll container `id` snaps to, if it does.
    pub(super) fn snapper(&self, root: &LayoutBox, styled: &StyledTree, doc: &Document, id: NodeId) -> Option<Snapper> {
        styled.get(id)?.scroll_snap.as_ref()?.snap_type.as_ref()?;
        if id == root.style.node() {
            let vp = self.viewport.get();
            return Snapper::of_window(root, styled, doc, (vp.width, vp.height));
        }
        Snapper::of(super::geometry::box_for(&super::geometry::Boxes { root, doc }, id)?, styled, None)
    }

    /// Bring the boxes up to date with the styles.
    fn lay_out(&self, s: &mut Shown) {
        if s.root.is_none() || s.stale.is_some() {
            s.unsnapped = true;
            self.doc.borrow().window_scroll.set(self.view.scroll.get());
            let (nodes, mut styles, was) = s.stale.take().unwrap_or_default();
            // The worst of each element still in the tree.
            styles.extend(was.damage(&s.styled));
            styles.retain(|(n, _)| s.styled.get(*n).is_some());
            styles.sort_by_key(|&(n, d)| (n.index(), std::cmp::Reverse(d)));
            styles.dedup_by_key(|s| s.0);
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

    /// What the window shows of the page.
    fn window(&self) -> Rect {
        let (vp, (x, y)) = (self.viewport.get(), self.view.scroll.get());
        Rect { x, y, width: vp.width, height: vp.height }
    }

    /// E204-M1: what the query containers are like now, if the styles are for another state.
    fn unsettled(&self, s: &mut Shown, doc: &Document, pass: usize) -> Option<Containers> {
        if !s.styled.has_containers() {
            return None;
        }
        self.lay_out(s);
        let root = s.root.as_mut().expect("laid out");
        s.pinned = None;
        let scrolled = |b: &LayoutBox| doc.scroll_offset(b.style.node());
        let now = starfish_layout::containers(root, &s.styled, doc, self.window(), &scrolled, pass);
        s.styled.asks_for(&now).then_some(now)
    }

    fn restyle(&self) {
        let version = self.doc.borrow().mutation_version();
        let scroll = self.view.scroll.get();
        let current = |s: &Shown| s.version == version && (s.scroll == scroll || !s.styled.asks_scroll());
        if self.shown.borrow().as_ref().is_some_and(current) {
            return;
        }
        let sheets = self.sheets();
        self.use_font_faces(&sheets); // E152-M3
        starfish_layout::set_font_units(self.measurer.borrow().clone()); // E108-M4
        let doc = self.doc.borrow();
        let mut shown = self.shown.borrow_mut();
        let kept = shown.as_mut().filter(|s| Rc::ptr_eq(&s.sheets, &sheets));
        // E139-M10: from the styles without the animations.
        let base = |s: &mut Shown| s.styled.take_off().map(|was| s.changed(was)).is_some();
        let kept = kept.is_some_and(|s| base(s) && s.restyle(&doc, self) && self.unsettled(s, &doc, 0).is_none());
        if !kept {
            let vp = self.viewport.get();
            // E204-M1: with the sizes of the query containers, as `Page::render` does.
            // Those of before are mostly right.
            // shortcut: they are those without the animations; lay the animated styles out
            // when a page animates the size of a container and asks a script about it.
            let mut like = shown.take().map(|s| s.styled.containers().clone()).unwrap_or_default();
            for pass in 0..starfish_layout::MOST_CONTAINER_PASSES {
                let mut s = Shown {
                    version,
                    doc: doc.clone(),
                    styled: style_tree_containers(&doc, &sheets, vp, like),
                    sheets: sheets.clone(),
                    root: None,
                    stale: None,
                    dirty: None,
                    pinned: None,
                    unsnapped: true,
                    scroll,
                    boxless: Default::default(),
                };
                if s.styled.has_containers() {
                    starfish_layout::want_fonts(&doc, &s.styled, &**self.measurer.borrow());
                }
                let now = self.unsettled(&mut s, &doc, pass);
                *shown = Some(s);
                let Some(now) = now else { break };
                like = now;
            }
            let s = shown.as_mut().expect("made above");
            prepare_restyle(&doc, &sheets, vp, &mut s.styled);
        }
        shown.as_mut().expect("made or kept above").scroll = scroll;
        #[cfg(test)]
        super::computed::STYLE_TREE_REBUILDS.with(|c| c.set(c.get() + 1));
        drop(shown);
        drop(doc);
        // E152-M3: `ch` is another length then.
        if self.load_fonts() {
            self.shown.replace(None);
            self.restyle();
        }
    }
}
