//! E103-M2: what `Page` keeps over a DOM mutation — the author sheets while
//! no sheet's source changed, and the styles of the frame before, restyled
//! by `starfish_style::restyle_mutation` where the changed nodes reach.

use starfish_dom::{Attr, Document, NodeId, NodeKind};
use starfish_style::{StyledTree, Viewport};

use crate::{frame_clock, lap, links_sheet, Page};

pub(crate) use starfish_layout::check_incremental as check;

/// What `collect_author_sheets` reads of the document: each `<style>` /
/// `<link rel=stylesheet>` in tree order with its attributes and text. While
/// it is the same, the sheets are (wherever in the tree a node moved, was
/// inserted or removed).
// shortcut: a linked or imported sheet is taken to be what it was when it
// was fetched; fetch again when a page swaps a sheet behind the same URL.
pub(crate) type SheetSources = Vec<(NodeId, Vec<Attr>, String)>;

/// Whether the sheet `css` may have an `@import`.
pub(crate) fn imports(css: &str) -> bool {
    css.as_bytes().windows(7).any(|w| w.eq_ignore_ascii_case(b"@import"))
}

/// E230-M2: the sheets in the shadow trees of the document that are more than the text of a
/// `<style>` there: those of files, and what a policy may refuse.
pub(crate) fn shadow_sheet_nodes(doc: &Document) -> Vec<NodeId> {
    let mut hosts = if doc.has_shadow_trees() { doc.shadow_hosts() } else { Vec::new() };
    hosts.retain(|&h| doc.is_connected(h));
    hosts.sort_by_key(|h| h.index());
    let all = hosts.into_iter().filter_map(|h| doc.shadow_root(h)).flat_map(|r| crate::subtree(doc, r));
    all.filter(|&n| match doc.tag_name(n) {
        Some("link") => links_sheet(doc, n),
        Some("style") => doc.csp().is_some() || doc.children(n).into_iter().any(|c| matches!(doc.kind(c), NodeKind::Text(t) if imports(t))),
        _ => false,
    })
    .collect()
}

pub(crate) fn sheet_sources(doc: &Document) -> SheetSources {
    let mut out = Vec::new();
    let mut stack = vec![doc.root()];
    let mut shadow = shadow_sheet_nodes(doc); // E230-M2
    while let Some((id, below)) = stack.pop().map(|n| (n, true)).or_else(|| Some((shadow.pop()?, false))) {
        if let NodeKind::Element(e) = doc.kind(id) {
            let link = e.name == "link" && links_sheet(doc, id);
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
                    text = format!("{text}\0{}", &**css);
                }
                if doc.cssom().disabled.contains(&id) {
                    text.push_str("\0disabled");
                }
                if doc.cssom().enabled.contains(&id) {
                    text.push_str("\0enabled");
                }
                out.push((id, e.attrs.clone(), text));
            }
        }
        // Reversed, so the nodes pop in document order.
        if below {
            stack.extend(std::iter::successors(doc.last_child(id), |&c| doc.prev_sibling(c)));
        }
    }
    if let Some(adopted) = doc.cssom().adopted.get(&doc.root()) {
        out.push((doc.root(), Vec::new(), adopted.join("\0")));
    }
    // E234-M4
    if let Some(t) = doc.transition() {
        out.push((doc.root(), Vec::new(), t.css.clone()));
    }
    // E228-M2
    if !doc.cssom().registered.is_empty() {
        out.push((doc.root(), Vec::new(), format!("{:?}", doc.cssom().registered)));
    }
    out
}

impl Page<'_> {
    /// The styles of this render from those of the frame `sync` retired,
    /// when only nodes and the interaction state (E153-M6) changed since: same
    /// sheets, width and clock (unless nothing animates), no SMIL, script
    /// animation or container-query restyle. `None`: style in full (`styles`). The damage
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
        // shortcut: a page with a SMIL effect, or an animated one without
        // scripts at another clock, styles in full; sample the animated
        // elements again when such pages show up in profiles.
        // E139-M10: scripts' effects are, on what they animate.
        let effects = self.scripted().then(|| self.script_effects(at_seconds));
        let animated = smil || effects.is_none() && self.overridden.get() || f.styled.fixed();
        let clock_same = effects.is_some() || f.is_static || f.at_seconds == at_seconds;
        let same = f.width == width;
        if s.sheets || f.containers || animated || !clock_same || !same || s.damage.is_some() {
            return None;
        }
        // E153-M6: the nodes first, then the state: a click changes both.
        let state = (f.interaction != self.doc.interaction()).then_some(f.interaction);
        let from = self.from_styles.borrow().clone().filter(|(w, _)| *w == width);
        let from = from.as_ref().map(|(_, t)| &**t);
        let (doc, author) = (&self.doc, &self.author);
        let tree = &mut s.frame.styled;
        let at = (!self.scripted()).then_some(at_seconds); // E139-M1
        let mut changes = starfish_style::Changes::default();
        changes.extend(tree.take_off().unwrap_or_default());
        let before = state.map(|state| {
            let mut doc = doc.clone();
            doc.set_interaction(state);
            doc
        });
        let then = before.as_ref().unwrap_or(doc);
        let run = starfish_style::restyle_mutation(then, author, vp, tree, &s.was, at, from);
        let run = run.and_then(|(damage, restyled)| {
            let Some(old) = state else { return Some((damage, restyled, None)) };
            let more = starfish_style::restyle_interaction(doc, author, vp, tree, old, at, from);
            s.sheets |= more.is_none();
            Some((damage, restyled, Some(more?)))
        });
        let Some((mut damage, restyled, more)) = run else {
            s.sheets |= effects.is_some(); // these are not the frame's styles any more
            return None;
        };
        if effects.is_some() || more.is_some() {
            let known: std::collections::HashSet<_> = restyled.iter().map(|r| r.node).collect();
            damage.retain(|d| !known.contains(&d.0));
            changes.extend(restyled);
            changes.extend(more.unwrap_or_default());
            if let Some(e) = &effects {
                let was = starfish_style::apply_overrides(doc, author, tree, e, vp);
                changes.extend(was.unwrap_or_default());
                self.overridden.set(!e.effects.is_empty());
            }
            damage.extend(changes.damage(tree));
            damage.sort_by_key(|&(n, d)| (n.index(), std::cmp::Reverse(d)));
            damage.dedup_by_key(|d| d.0);
        } else {
            changes.extend(restyled);
        }
        // E103-M6: what a paint-only frame asks of the changes. An element
        // with no style before (a new one) is in `damage` alone.
        let mut paint = crate::paint_only::Damage::from(&changes, tree);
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

    /// E153-M6: a click changes nodes and what is pressed and has the focus.
    #[test]
    fn restyle_stale_answers_for_a_click() {
        let html = "<style>.on + p { color: red } p:active, p:active b { color: lime }
            p:focus { width: 90px }</style><div id=d>d</div><p id=p>x <b id=b>y</b></p>";
        let mut page = load(html);
        page.render(300.0, 0.0);
        let (d, p, b) = (by_id(&page, "d"), by_id(&page, "p"), by_id(&page, "b"));
        page.apply(&attr(d, "class", "on"));
        page.apply(&attr(b, "title", "t"));
        page.set_interaction(starfish_dom::Interaction {
            active: Some(b),
            focus: Some(p),
            ..Default::default()
        });
        let vp = starfish_style::Viewport { prefs: page.prefs, ..starfish_style::Viewport::from_width(300.0) };
        let styled = page.restyle_stale(300.0, 0.0, vp).expect("both are restyled");
        assert_eq!(styled.first_difference(&page.styles(300.0, 0.0).0), None);
        let stale = page.stale.borrow();
        let damage: Vec<_> = stale.as_ref().unwrap().damage.iter().flatten().map(|d| d.0).collect();
        assert_eq!(damage, [p, b]);
    }
}

#[cfg(all(test, feature = "js"))]
mod e139_tests {
    use crate::incremental::{same_info, same_pixels};
    use crate::{Interaction, MediaPrefs, NodeId, Page, Url};
    use starfish_net::LocalLoader;

    const HTML: &str = "<!doctype html><style>
        @keyframes turn { to { rotate: 360deg } }
        @keyframes grow { from { width: 20px; color: red; --w: 3px }
            to { width: 90px; color: blue; --w: 9px } }
        @keyframes side { to { margin-left: 40px } }
        body { margin: 0 } p { transition: all .3s; background: silver }
        p:hover { background: lime; padding: 4px } .on { opacity: .3; color: green }
        #a { width: 20px; height: 20px; background: red; animation: turn 1s linear infinite }
        #b { animation: grow 2s ease infinite alternate } #b i { border-left: var(--w) solid }
        #b::before { content: 'x'; animation: side 1s infinite }
        #c { display: list-item; margin-left: 30px }</style>
        <div id=a></div><div id=b>one <i>two</i></div><p id=c>three <b>four</b></p><p id=d>five</p>
        <p id=e onclick=\"d.className = d.className ? '' : 'on'; b.lastChild.append('!')\">six</p>
        <p id=f onclick=\"c.textContent += 'y'; b.classList.toggle('x')\">seven</p>
        <script>0</script>";

    fn live(html: &str) -> Page<'static> {
        let base = Url::parse("http://example.com/").unwrap();
        let loader = std::rc::Rc::new(LocalLoader);
        Page::load_live(html, &base, 300.0, loader, MediaPrefs::default())
    }

    /// E139-M10: frames of a page with animations, each made from the one
    /// before, are the frames made from nothing.
    #[test]
    fn animated_frames_equal_full_renders() {
        let (mut inc, mut full) = (live(HTML), live(HTML));
        let by = |s: &str| inc.fragment_target(s).unwrap();
        let [d, e, f] = ["d", "e", "f"].map(by);
        let mut shown = inc.render(300.0, 0.0);
        let mut at = 0.0;
        let steps: [(f32, Option<NodeId>, Option<NodeId>); 12] = [
            (0.1, None, None),
            (0.1, Some(d), None),
            (0.1, Some(d), Some(e)),
            (0.0, Some(d), Some(f)),
            (0.2, None, None),
            (0.1, Some(e), Some(e)),
            (0.0, None, None),
            (0.1, None, Some(f)),
            (0.5, Some(d), Some(e)),
            (0.0, Some(f), None),
            (1.0, Some(f), Some(e)),
            (0.7, None, None),
        ];
        for (i, (time, hover, click)) in steps.into_iter().enumerate() {
            at += time;
            for page in [&mut inc, &mut full] {
                page.set_interaction(Interaction { hover, ..Default::default() });
                if let Some(n) = click {
                    page.dispatch_event(n, "click");
                }
                page.advance(time);
            }
            if let Some(info) = inc.render_changed_into(300.0, at, None, &mut shown.0) {
                shown.1 = info;
            }
            let whole = full.render(300.0, at);
            let same = same_pixels(&shown.0, &whole.0).and(same_info(&shown.1, &whole.1));
            assert_eq!(same, Ok(()), "step {i}");
        }
    }

    /// E139-M10: of a page with a spinner, a frame samples the spinner, and a
    /// change restyles what it reaches.
    #[test]
    fn a_spinner_leaves_the_rest_alone() {
        let rows = "<p>row</p>".repeat(500);
        let mut page = live(&format!("{HTML}{rows}"));
        page.render(300.0, 0.0);
        let vp = starfish_style::Viewport::new(300.0, page.prefs);
        let frame = |page: &Page, at: f32| {
            let (styled, damage) = page.restyle_frame(300.0, at, vp)??;
            let found = (styled.sampled(), damage.is_some());
            page.render(300.0, at); // the next one starts from it
            Some(found)
        };
        page.advance(0.25);
        assert_eq!(frame(&page, 0.25), Some((2, true)));
        let hover = page.fragment_target("d");
        page.set_interaction(Interaction { hover, ..Default::default() });
        page.advance(0.25);
        assert_eq!(frame(&page, 0.5), Some((3, true)));
        let f = page.fragment_target("f").unwrap();
        page.dispatch_event(f, "click");
        page.advance(0.125);
        assert!(page.restyle_stale(300.0, 0.625, vp).is_some());
        let damage = page.stale.borrow().as_ref().unwrap().damage.as_ref().unwrap().len();
        assert!(damage < 10, "{damage}");
    }

    /// E139-M24: what nobody sees move does not keep the window painting.
    #[test]
    fn a_page_at_rest_is_not_painted_again() {
        const ENDLESS: &str = "{ duration: 100, iterations: Infinity }";
        let page = |body: &str, js: &str| {
            let css = "@keyframes k { from { opacity: 0 } } .f { animation: k .2s both }";
            let mut page = live(&format!("<style>{css}</style>{body}<script>{js}</script>"));
            page.render(300.0, 0.0);
            page.advance(0.5);
            page.render_changed(300.0, 0.5);
            page
        };
        let turn = format!("i.animate({{ width: '9px' }}, {ENDLESS})");
        let hidden = "<p style='display:none'><b id=i>x</b></p>";
        for (body, js) in [
            (hidden, &turn[..]),
            ("<p class=f>x</p>", "0"),
            ("<b id=i>x</b>", "i.animate({ opacity: 0 }, { duration: 9, fill: 'forwards' })"),
            ("<b id=i>x</b>", "i.animate({ opacity: 0 }, 900).pause()"),
        ] {
            let mut page = page(body, js);
            page.advance(0.1);
            assert!(!page.animating(0.6), "{body} {js}");
            assert!(!page.render(300.0, 0.6).1.animated, "{body} {js}");
        }
        let mut moves = page("<b id=i style='display:inline-block'>x</b>", &turn);
        moves.advance(0.1);
        assert!(moves.animating(0.6) && moves.render(300.0, 0.6).1.animated);
        // A delay is over, and what was hidden is shown.
        let wait = "i.animate({ opacity: 0 }, { duration: 100, delay: 800 })";
        let page = page("<b id=i>x</b>", wait);
        assert!(!page.animating(0.7) && page.animating(0.85));
    }
}
