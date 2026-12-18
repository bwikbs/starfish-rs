//! E103-M2: what `Page` keeps over a DOM mutation — the author sheets while
//! no sheet's source changed, and the styles of the frame before, restyled
//! by `starfish_style::restyle_mutation` where the changed nodes reach.

use starfish_dom::{Attr, Document, NodeId, NodeKind};
use starfish_style::{StyledTree, Viewport};

use crate::{frame_clock, lap, rel_is_stylesheet, Page};

pub(crate) use starfish_layout::check_incremental as check;

/// What `collect_author_sheets` reads of the document: each `<style>` /
/// `<link rel=stylesheet>` in tree order with its attributes and text. While
/// it is the same, the sheets are (wherever in the tree a node moved, was
/// inserted or removed).
// shortcut: a linked or imported sheet is taken to be what it was when it
// was fetched; fetch again when a page swaps a sheet behind the same URL.
pub(crate) type SheetSources = Vec<(NodeId, Vec<Attr>, String)>;

pub(crate) fn sheet_sources(doc: &Document) -> SheetSources {
    let mut out = Vec::new();
    let mut stack = vec![doc.root()];
    while let Some(id) = stack.pop() {
        if let NodeKind::Element(e) = doc.kind(id) {
            let link = e.name == "link" && rel_is_stylesheet(doc.get_attribute(id, "rel"));
            if e.name == "style" || link {
                let mut text = String::new();
                for c in doc.children(id) {
                    if let NodeKind::Text(t) = doc.kind(c) {
                        text.push_str(t);
                        text.push('\n');
                    }
                }
                // E108-M3: and what scripts made of it.
                if let Some((_, css)) = doc.cssom().rewritten.get(&id) {
                    text = format!("{text}\0{css}");
                }
                if doc.cssom().disabled.contains(&id) {
                    text.push_str("\0disabled");
                }
                out.push((id, e.attrs.clone(), text));
            }
        }
        // Reversed, so the nodes pop in document order.
        stack.extend(std::iter::successors(doc.last_child(id), |&c| doc.prev_sibling(c)));
    }
    if let Some(adopted) = doc.cssom().adopted.get(&doc.root()) {
        out.push((doc.root(), Vec::new(), adopted.join("\0")));
    }
    out
}

impl Page<'_> {
    /// The styles of this render from those of the frame `sync` retired,
    /// when only nodes changed since: same sheets, width, interaction state
    /// and clock (unless nothing animates), no SMIL, script animation or
    /// container-query restyle. `None`: style in full (`styles`). The damage
    /// goes to `Stale::damage` for `render_styled`'s `relayout`.
    pub(crate) fn restyle_stale(
        &self,
        width: f32,
        at_seconds: f32,
        vp: Viewport,
    ) -> Option<StyledTree> {
        let mut clock = frame_clock();
        let mut kept = self.stale.borrow_mut();
        let s = kept.as_mut()?;
        let f = &s.frame;
        let smil = self.smil(at_seconds).is_some() || f.smil.is_some();
        // shortcut: a page with a script (Web Animations) or SMIL effect, or
        // an animated one at another clock, styles in full; sample the
        // animated elements again when such pages show up in profiles.
        let scripted = match &self.session {
            Some(session) => session.animation_overrides(at_seconds),
            None => self.animations.overrides(at_seconds),
        };
        let animated = smil || self.overridden.get() || !scripted.effects.is_empty();
        let clock_same = f.is_static || f.at_seconds == at_seconds;
        let same = f.width == width && f.interaction == self.doc.interaction();
        if s.sheets || f.containers || animated || !clock_same || !same || s.damage.is_some() {
            return None;
        }
        let from = self.from_styles.borrow().clone().filter(|(w, _)| *w == width);
        let from = from.as_ref().map(|(_, t)| &**t);
        let (doc, author) = (&self.doc, &self.author);
        let tree = &mut s.frame.styled;
        let (damage, restyled) =
            starfish_style::restyle_mutation(doc, author, vp, tree, &s.was, Some(at_seconds), from)?;
        // E103-M6: what a paint-only frame asks of the changes. An element
        // with no style before (a new one) is in `damage` alone.
        let mut paint = crate::paint_only::Damage::none();
        for was in &restyled {
            paint.add(Some(&was.style), tree.get(was.node));
            for (side, old) in &was.pseudos {
                paint.add_pseudo(old.as_deref(), tree.pseudo(was.node, side.clone()));
            }
        }
        let listed = damage.iter().map(|d| d.1).max().unwrap_or_default();
        paint.worst = paint.worst.max(listed);
        s.paint = Some(paint);
        lap(&mut clock, "style (mutation)");
        if check() {
            let full = self.styles(width, at_seconds).0;
            if let Some(d) = tree.first_difference(&full) {
                panic!("STARFISH_CHECK_INCREMENTAL: restyle_mutation != the full cascade: {d}");
            }
        }
        s.damage = Some(damage);
        // The frame's tree moves on: `damage` stands for the comparison.
        Some(std::mem::take(tree))
    }
}

#[cfg(test)]
mod e103_tests {
    use crate::{assert_incremental_eq, MediaPrefs, Mutation, NodeId, Page, Url};
    use starfish_net::LocalLoader;

    fn load(html: &str) -> Page<'static> {
        let base = Url::parse("about:blank").unwrap();
        Page::load(html, &base, 300.0, LocalLoader, MediaPrefs::default())
    }

    fn by_id(page: &Page, id: &str) -> NodeId {
        page.fragment_target(id).unwrap()
    }

    fn attr(n: NodeId, name: &str, v: &str) -> Mutation {
        Mutation::SetAttribute(n, name.into(), Some(v.into()))
    }

    const HTML: &str = "<style id=s>.a .b { color: red } .a + p { margin-left: 20px }
        li:nth-child(2) { background: silver } .big { font-size: 30px } p:empty { height: 9px }
        .gone { display: none } [title] > b { text-decoration: underline }</style>
        <div id=d><p id=p class=b>one <b id=b>two</b></p><p id=q>three</p></div>
        <ul id=u><li id=l1>1</li><li id=l2>2</li><li id=l3>3</li></ul><p id=e></p>";

    /// Mutations that reach descendants, siblings and structural matches:
    /// every frame equals a full render, and the styles came from the
    /// frame before (`full_renders` counts both, so the sheets are the tell).
    #[test]
    fn restyled_frames_equal_full_renders() {
        let (mut inc, mut full) = (load(HTML), load(HTML));
        let id = |s| by_id(&inc, s);
        let (d, p, b, q, l1, e) = (id("d"), id("p"), id("b"), id("q"), id("l1"), id("e"));
        let mutations = [
            attr(d, "class", "a"),
            attr(b, "style", "color: blue"),
            attr(p, "title", "t"),
            attr(d, "class", "a big"),
            Mutation::Remove(l1),
            Mutation::AppendText(e, "now with text".into()),
            attr(q, "class", "gone"),
            Mutation::SetText(inc.doc.children(q)[0], "3".into()),
            Mutation::SetAttribute(d, "class".into(), None),
            Mutation::Remove(p),
        ];
        let sheets = inc.author.as_ptr();
        assert_incremental_eq(&mut inc, &mut full, 300.0, &mutations);
        // The sheets were kept (not parsed again) …
        assert_eq!(inc.author.as_ptr(), sheets);
        assert!(inc.stale.borrow().is_none());
    }

    /// A sheet's source changes: its text, its node leaving the tree (with
    /// an ancestor), a new `<style>`. The sheets are collected again.
    #[test]
    fn a_changed_sheet_is_collected_again() {
        let html = "<div id=w><style id=s>p { color: red }</style></div><p id=p>text</p>";
        let (mut inc, mut full) = (load(html), load(html));
        let (w, s, p) = (by_id(&inc, "w"), by_id(&inc, "s"), by_id(&inc, "p"));
        let text = inc.doc.children(s)[0];
        let mutations = [
            Mutation::SetText(text, "p { color: green; padding: 9px }".into()),
            attr(p, "class", "x"),
            attr(s, "media", "print"),
            Mutation::SetAttribute(s, "media".into(), None),
            Mutation::Remove(w), // the `<style>` goes with its parent
            attr(p, "style", "margin: 3px"),
        ];
        assert_incremental_eq(&mut inc, &mut full, 300.0, &mutations);
        assert!(inc.author.is_empty());
    }

    /// The restyle answers for an attribute change and hands the damage on.
    #[test]
    fn restyle_stale_answers_with_the_damage() {
        let mut page = load(HTML);
        page.render(300.0, 0.0);
        let b = by_id(&page, "b");
        page.apply(&attr(b, "style", "color: blue"));
        let vp = starfish_style::Viewport { prefs: page.prefs, ..starfish_style::Viewport::from_width(300.0) };
        let styled = page.restyle_stale(300.0, 0.0, vp).expect("an attribute change is restyled");
        assert_eq!(styled.computed(b).color.b, 255);
        let stale = page.stale.borrow();
        let damage = stale.as_ref().unwrap().damage.as_ref().unwrap();
        assert_eq!(damage[..], [(b, starfish_style::RestyleDamage::Repaint)]);
    }
}
