//! E103-M5: paint-only frames and dirty rows — what `Page::render_styled`
//! keeps of the frame before and when it may use it.
//!
//! * **Paint-only frame**: no node changed in more than its `style` /
//!   `class` attribute (`style_only`) and no changed style is worse than
//!   `RestyleDamage::Repaint` (`Damage`): the frame's layout is kept (no
//!   image decoding unless an image-bearing property changed, no layout).
//! * **Lists**: `PageInfo::hit` / `scrollers` / `links` / `anchors` (and
//!   `Page::scroll_range`, `caret_box`) are read off the boxes with their
//!   transforms, clips, `visibility`, `pointer-events`, `z-index`…, so they
//!   are kept only when every changed style differs in nothing but the
//!   properties of `LISTS_IGNORE` (colours, backgrounds, shadows, outlines,
//!   text decorations), and the focus, the scroll offsets and the frames are
//!   the same; otherwise they are built again from the kept layout.
//! * **Dirty rows**: the new display list is compared with the frame's
//!   (`raster::changed_rows`); a caller that still holds the frame's pixmap
//!   (`Page::render_changed_into`) gets only those rows rastered into it.
//!
//! With `STARFISH_CHECK_INCREMENTAL` set every such frame is rendered again
//! in full and compared (`check`).

use std::collections::HashMap;
use std::ops::Range;

use starfish_dom::{Document, NodeId, NodeKind};
use starfish_style::{ComputedStyle, PseudoElement, RestyleDamage, StyledTree};

use crate::display::PaintCmd;
use crate::{PageInfo, Pixmap};

/// What `Page` keeps of the frame it rendered last, besides its styles
/// (`Page::frame` / `stale`), layout (`geometry`) and display list (`list`).
#[derive(Default)]
pub(crate) struct Kept {
    /// The frame's `PageInfo`.
    pub info: Option<PageInfo>,
    /// What its lists were built with: the focus, the scroll offsets,
    /// whether it has `<iframe>` boxes.
    pub focus: Option<NodeId>,
    pub scrolls: HashMap<NodeId, (f32, f32)>,
    pub framed: bool,
    /// E108-M8: how far the window had scrolled, and whether it has boxes that
    /// stay in the window.
    pub scroll: f32,
    pub left: f32, // E197-M1
    pub follows: bool,
    /// E225-M1: whether its styles may depend on the scrolling.
    pub asks_scroll: bool,
    /// E227-M5: whether where a box is does.
    pub anchors: bool,
    /// The canvas colour under it.
    pub canvas: Option<tiny_skia::Color>,
    /// The rows that are right in the pixmap handed out last (by a render
    /// or by `raster_rows`).
    pub band: Range<u32>,
    /// Since the frame, a node changed in more than its `style` / `class`
    /// attribute (`Page::note_changes`).
    pub boxes: bool,
    /// What the last render reused.
    #[cfg(test)]
    pub reused: Reused,
}

/// What a render took from the frame before.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Reused {
    /// Its layout (a paint-only frame).
    pub layout: bool,
    /// Its hit / scroller / link / anchor lists.
    pub lists: bool,
    /// Its pixels but for these rows.
    pub rows: Option<Range<u32>>,
}

/// What a render may reuse (`Page::render_styled`).
#[derive(Default)]
pub(crate) struct Reuse<'p> {
    /// The style changes since the frame before, when the caller knows them
    /// and that frame's layout is the layout of its styles.
    pub damage: Option<Damage>,
    /// The pixmap the page handed out last, untouched, to patch.
    pub have: Option<&'p mut Pixmap>,
}

/// The style changes between two frames, as far as a paint-only frame asks.
pub(crate) struct Damage {
    /// The worst damage of a changed element.
    pub worst: RestyleDamage,
    /// Every change is one the hit / link lists do not read (`LISTS_IGNORE`).
    pub lists: bool,
    /// A changed style may name an image that is not decoded yet.
    pub images: bool,
    count: usize,
}

/// The pseudo-element entries of a `StyledTree`.
const PSEUDOS: [PseudoElement; 6] = [
    PseudoElement::Before,
    PseudoElement::After,
    PseudoElement::Marker,
    PseudoElement::Placeholder,
    PseudoElement::FirstLetter,
    PseudoElement::FirstLine, // E115-M3: the derived first-line styles
];

impl Damage {
    /// No style changed.
    pub(crate) fn none() -> Damage {
        Damage { worst: RestyleDamage::None, lists: true, images: false, count: 0 }
    }

    /// One changed style, of an element or of a pseudo-element: before and
    /// now (`None`: there is none — its boxes come or go).
    pub(crate) fn add(&mut self, old: Option<&ComputedStyle>, new: Option<&ComputedStyle>) {
        let (Some(old), Some(new)) = (old, new) else {
            self.worst = RestyleDamage::Rebuild;
            return;
        };
        let damage = new.damage(old);
        self.worst = self.worst.max(damage);
        self.count += 1;
        // shortcut: each element costs a style clone, so a change of many
        // (an inherited colour on `<body>`) builds the lists again; compare
        // each pair of shared allocations once if such frames matter.
        self.lists = self.lists && self.count <= 64 && same_but(old, new, &[LISTS_IGNORE]);
        self.images |= old.background_layers != new.background_layers
            || old.mask != new.mask
            || old.list_style_image != new.list_style_image
            || old.border_image != new.border_image;
    }

    /// E139-M10: from `changes` to `now`.
    pub(crate) fn from(changes: &starfish_style::Changes, now: &StyledTree) -> Damage {
        let mut damage = Damage::none();
        for was in changes.iter().filter(|r| now.get(r.node).is_some()) {
            damage.add(Some(&was.style), now.get(was.node));
            for (side, old) in &was.pseudos {
                damage.add_pseudo(old.as_deref(), now.pseudo(was.node, side.clone()));
            }
        }
        damage
    }

    /// One changed pseudo-element entry (style, content text): another
    /// text is other boxes.
    pub(crate) fn add_pseudo(
        &mut self,
        old: Option<&(ComputedStyle, String)>,
        new: Option<&(ComputedStyle, String)>,
    ) {
        let same_text = old.map(|e| &e.1) == new.map(|e| &e.1);
        self.add(old.map(|e| &e.0).filter(|_| same_text), new.map(|e| &e.0));
    }

    /// The changes of the elements `nodes` (and of their pseudo-elements)
    /// from the styles `old` to `new`.
    // E103-M2: the nodes of `restyle_mutation`'s damage list go here (the
    // damage is worked out again from the two styles of each: one
    // comparison per changed element).
    pub(crate) fn of(
        new: &StyledTree,
        old: &StyledTree,
        nodes: impl IntoIterator<Item = NodeId>,
    ) -> Damage {
        let mut out = Damage::none();
        for node in nodes {
            out.add(old.get(node), new.get(node));
            for side in PSEUDOS {
                let (was, now) = (old.pseudo(node, side.clone()), new.pseudo(node, side));
                if was != now {
                    out.add_pseudo(was, now);
                }
            }
            if out.worst > RestyleDamage::Repaint {
                break;
            }
        }
        out
    }
}

type Copy = fn(&mut ComputedStyle, &ComputedStyle);

/// The properties `HitWalk`, `collect_links` and `collect_anchors` never
/// read: a change of these alone keeps the frame's lists.
const LISTS_IGNORE: Copy = |to, from| {
    to.color = from.color;
    to.background_color = from.background_color;
    to.border_color = from.border_color;
    to.border_current = from.border_current; // E139-M8
    to.background_layers.clone_from(&from.background_layers);
    to.background_lists.clone_from(&from.background_lists);
    to.box_shadow.clone_from(&from.box_shadow);
    to.text_shadow.clone_from(&from.text_shadow);
    to.outline = from.outline;
    to.text_decoration_line = from.text_decoration_line;
    to.text_decoration_propagated = from.text_decoration_propagated;
    to.text_decoration_color = from.text_decoration_color;
    to.text_decoration_style = from.text_decoration_style;
    to.text_decoration_thickness = from.text_decoration_thickness;
    to.text_underline_offset = from.text_underline_offset;
    to.text_underline_position = from.text_underline_position;
    to.text_decoration_skip_ink = from.text_decoration_skip_ink;
    to.caret_color = from.caret_color;
    to.accent_color = from.accent_color;
};

/// Whether `old` and `new` differ in nothing but what `ignore` copies.
fn same_but(old: &ComputedStyle, new: &ComputedStyle, ignore: &[Copy]) -> bool {
    let mut old = old.clone();
    for copy in ignore {
        copy(&mut old, new);
    }
    old == *new
}

/// Whether node `n` of `doc` differs from what it was in `old` in nothing
/// but its `style` / `class` attribute — which layout and paint read only
/// through the cascade (SVG reads `style` when the display list is built).
pub(crate) fn style_only(doc: &Document, old: &Document, n: NodeId) -> bool {
    n.index() < old.node_count() && style_only_node(doc.node(n), Some(old.node(n)))
}

/// E103-M6: `style_only` for a node and what it was (`None`: it is new).
pub(crate) fn style_only_node(now: &starfish_dom::Node, was: Option<&starfish_dom::Node>) -> bool {
    // The node without those two attributes: its kind and its tree links.
    let rest = |n: &starfish_dom::Node| {
        let mut n = n.clone();
        match &mut n.kind {
            NodeKind::Element(e) => {
                e.attrs.retain(|a| !matches!(a.name.as_str(), "style" | "class"));
                Some(n)
            }
            _ => None,
        }
    };
    was.and_then(rest).is_some_and(|was| Some(was) == rest(now))
}

/// Whether `STARFISH_CHECK_INCREMENTAL` is set (read once).
pub(crate) fn checking() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("STARFISH_CHECK_INCREMENTAL").is_some())
}

/// `STARFISH_CHECK_INCREMENTAL`: a frame that reused `what` against the same
/// frame rendered in full — display list, pixels, `PageInfo`. Panics naming
/// the first difference.
pub(crate) fn check(
    what: &Reused,
    band: std::ops::Range<u32>,
    got: (&[PaintCmd], &Pixmap, &PageInfo),
    full: (&[PaintCmd], &Pixmap, &PageInfo),
) {
    let fail = |e: String| panic!("STARFISH_CHECK_INCREMENTAL: a frame reusing {what:?}: {e}");
    if let Some(i) = got.0.iter().zip(full.0).position(|(a, b)| a != b) {
        fail(format!("display command {i}: {:?} != {:?}", got.0[i], full.0[i]));
    }
    if got.0.len() != full.0.len() {
        fail(format!("{} display commands != {}", got.0.len(), full.0.len()));
    }
    // E116-M4: only the frame's band: a command crossing its edge spills
    // past it in a full raster, not where only dirty rows are patched.
    if let Err(e) = crate::incremental::same_pixels_in(got.1, full.1, band) {
        fail(e);
    }
    if let Err(e) = crate::incremental::same_info(got.2, full.2) {
        fail(e);
    }
}

#[cfg(test)]
mod e103_tests {
    use super::*;
    use crate::incremental::{same_info, same_pixels};
    use crate::{assert_incremental_eq, Interaction, MediaPrefs, Mutation, Page, Url};
    use starfish_dom::{DocSelection, Position};
    use starfish_net::LocalLoader;

    const W: f32 = 300.0;

    /// Two pages of `html` — one rendered as a window does, the other from
    /// scratch — and the pixmap / info the window holds.
    struct Pair {
        inc: Page<'static>,
        full: Page<'static>,
        shown: (Pixmap, PageInfo),
    }

    impl Pair {
        fn new(html: &str) -> Pair {
            let base = Url::parse("http://example.com/").unwrap();
            let load = || Page::load(html, &base, W, LocalLoader, MediaPrefs::default());
            let (inc, full) = (load(), load());
            let shown = inc.render(W, 0.0);
            same_pixels(&shown.0, &full.render(W, 0.0).0).unwrap();
            Pair { inc, full, shown }
        }

        fn id(&self, id: &str) -> NodeId {
            self.inc.fragment_target(id).unwrap()
        }

        /// Apply `change` to both pages and render: the window's frame must
        /// equal the full render. Returns what the window's frame reused.
        fn step(&mut self, change: impl Fn(&mut Page<'static>)) -> Reused {
            change(&mut self.inc);
            change(&mut self.full);
            let frame = self.inc.render_changed_into(W, 0.0, None, &mut self.shown.0);
            let reused = match frame {
                Some(info) => {
                    self.shown.1 = info;
                    self.inc.kept.borrow().reused.clone()
                }
                None => Reused::default(),
            };
            let full = self.full.render(W, 0.0);
            same_pixels(&self.shown.0, &full.0).unwrap();
            same_info(&self.shown.1, &full.1).unwrap();
            reused
        }

        fn style(&mut self, id: &str, style: &str) -> Reused {
            let m = Mutation::SetAttribute(self.id(id), "style".into(), Some(style.into()));
            self.step(|p| {
                p.apply(&m);
            })
        }

        fn hover(&mut self, node: Option<NodeId>) -> Reused {
            self.step(|p| {
                p.set_interaction(Interaction { hover: node, ..Default::default() });
            })
        }
    }

    const TEXT: &str = "<style>body { margin: 0 } p { margin: 0; height: 20px }
        a:hover { color: red; text-decoration: underline } a::after { content: '>' }
        #p3:hover::before { content: 'x' } </style>
        <p id=p0>zero</p><p id=p1>one <a id=a href='x'>link</a></p><p id=p2>two</p>
        <p id=p3>three</p><div id=d style='height: 40px; background: teal'></div>";

    #[test]
    fn a_hover_colour_frame_keeps_layout_and_lists_and_patches_its_rows() {
        let mut pair = Pair::new(TEXT);
        let a = pair.id("a");
        pair.hover(None);
        // The link's `::after` inherits the colour: a repaint too.
        let reused = pair.hover(Some(a));
        assert!(reused.layout && reused.lists, "{reused:?}");
        // The link's line is rows 20..40; glyphs are trusted within 2em.
        let rows = reused.rows.expect("patched");
        assert!(rows.start <= 20 && rows.end >= 40 && rows.end < 100, "{rows:?}");
        assert!(rows.start > 0 || rows.end < pair.shown.0.height());
        let back = pair.hover(None);
        assert!(back.layout && back.lists && back.rows.is_some(), "{back:?}");
        // A pseudo-element that comes with the hover is other boxes.
        let p3 = pair.id("p3");
        let reused = pair.hover(Some(p3));
        assert!(!reused.layout, "{reused:?}");
    }

    #[test]
    fn a_selection_frame_is_paint_only() {
        let mut pair = Pair::new(TEXT);
        let text = pair.inc.doc.children(pair.id("p2"))[0];
        let at = |offset| Position { node: text, offset };
        let reused = pair.step(|p| {
            p.select(Some(DocSelection { anchor: at(0), focus: at(2) }));
        });
        assert!(reused.layout && reused.lists && reused.rows.is_some(), "{reused:?}");
        let reused = pair.step(|p| {
            p.select(Some(DocSelection { anchor: at(1), focus: at(3) }));
        });
        assert!(reused.layout && reused.lists, "{reused:?}");
        let reused = pair.step(|p| {
            p.select(None);
        });
        assert!(reused.layout, "{reused:?}");
    }

    #[test]
    fn a_paint_only_change_next_to_a_layout_change() {
        let mut pair = Pair::new(TEXT);
        let reused = pair.style("p1", "color: green");
        assert!(reused.layout && reused.lists, "{reused:?}");
        let reused = pair.style("p2", "padding-left: 7px");
        assert!(!reused.layout && !reused.lists, "{reused:?}");
        // Both in one frame: laid out again.
        let (p1, p3) = (pair.id("p1"), pair.id("p3"));
        let reused = pair.step(|p| {
            let style = |n, v: &str| Mutation::SetAttribute(n, "style".into(), Some(v.into()));
            p.apply(&style(p1, "color: blue"));
            p.apply(&style(p3, "height: 33px"));
        });
        assert!(!reused.layout, "{reused:?}");
        // A node that changed in more than its style is no paint-only frame.
        let text = pair.inc.doc.children(pair.id("p0"))[0];
        let reused = pair.step(|p| {
            p.apply(&Mutation::SetText(text, "nil".into()));
        });
        assert!(!reused.layout, "{reused:?}");
        let reused = pair.style("d", "height: 40px; background: navy");
        assert!(reused.layout && reused.lists, "{reused:?}");
        assert_eq!(reused.rows.map(|r| r.end <= 150), Some(true));
    }

    #[test]
    fn a_transform_frame_keeps_the_layout_and_moves_the_hit_rects() {
        let mut pair = Pair::new(TEXT);
        let d = pair.id("d");
        let rect = |pair: &Pair| pair.shown.1.hit.iter().find(|h| h.1 == d).unwrap().0;
        let before = rect(&pair);
        // E108-M7: the first one lays out again: the box now holds fixed ones.
        let reused = pair.style("d", "height: 40px; background: teal; transform: translateX(20px)");
        assert!(!reused.layout, "{reused:?}");
        let reused = pair.style("d", "height: 40px; background: teal; transform: translateX(25px)");
        assert!(reused.layout && !reused.lists, "{reused:?}");
        assert_eq!(rect(&pair).x, before.x + 25.0);
        // E108-M4: a translation is drawn in place: its own rows are rastered.
        let rows = reused.rows.expect("rows");
        assert!(rows.len() < 50, "{rows:?}");
    }

    // E108-M7: `Pair` compares each frame with a full render.
    #[test]
    fn a_first_transform_moves_the_fixed_box_in_it() {
        let mut pair = Pair::new(
            "<div id='d' style='margin:30px'><p id='f' style='position:fixed;left:0;top:0'>f</p></div>",
        );
        let f = pair.id("f");
        let x = |pair: &Pair| pair.shown.1.hit.iter().find(|h| h.1 == f).unwrap().0.x;
        assert_eq!(x(&pair), 0.0);
        let reused = pair.style("d", "margin:30px; transform: scale(1)");
        assert!(!reused.layout, "{reused:?}");
        assert!(x(&pair) >= 30.0);
        pair.style("d", "margin:40px; transform: scale(1)");
        assert!(x(&pair) >= 40.0);
        pair.style("d", "margin:40px");
        assert_eq!(x(&pair), 0.0);
    }

    #[test]
    fn opacity_and_visibility_frames_keep_the_layout_only() {
        let mut pair = Pair::new(TEXT);
        let reused = pair.style("d", "height: 40px; background: teal; opacity: 0.5");
        assert!(reused.layout && !reused.lists, "{reused:?}");
        let p1 = pair.id("p1");
        assert!(pair.shown.1.hit.iter().any(|h| h.1 == p1));
        // E103-M6: a hidden link's `::after` loses the link's underline (one
        // decoration trail fewer): a reflow.
        let reused = pair.style("p1", "visibility: hidden");
        assert!(!reused.lists, "{reused:?}");
        let reused = pair.style("p0", "visibility: hidden");
        assert!(reused.layout && !reused.lists, "{reused:?}");
        assert!(!pair.shown.1.hit.iter().any(|h| h.1 == p1));
        assert!(pair.shown.1.links.is_empty());
        pair.style("p1", "");
        assert_eq!(pair.shown.1.links.len(), 1);
    }

    #[test]
    fn changes_inside_a_scrolled_box() {
        let mut pair = Pair::new(
            "<style>body { margin: 0 } p { margin: 0; height: 30px; background: white }
             a:hover { color: red }</style>
             <div id=s style='overflow: auto; height: 50px'><p id=a>one</p><p id=b>two
             <a id=l href='x'>link</a></p><p>three</p><p>four</p></div><p id=out>out</p>",
        );
        let (s, b, l) = (pair.id("s"), pair.id("b"), pair.id("l"));
        let y = |pair: &Pair| pair.shown.1.hit.iter().find(|h| h.1 == b).unwrap().0.y;
        let before = y(&pair);
        // Scrolling changes no node and no style: the layout is kept, the
        // lists are not.
        let reused = pair.step(|p| assert!(p.scroll_by(s, 0.0, 25.0)));
        assert!(reused.layout && !reused.lists, "{reused:?}");
        assert_eq!(y(&pair), before - 25.0);
        let reused = pair.hover(Some(l));
        assert!(reused.layout && reused.lists, "{reused:?}");
        let reused = pair.style("b", "background: yellow");
        assert!(reused.layout && reused.lists, "{reused:?}");
        let reused = pair.style("out", "color: red");
        assert!(reused.layout && reused.rows.is_some(), "{reused:?}");
    }

    #[test]
    fn a_hover_inside_an_iframe_page() {
        let mut pair = Pair::new(
            "<body style='margin: 0'><p id=top>top</p><iframe style='border: 0; width: 200px; \
             height: 60px' srcdoc=\"<style>p:hover { color: red }</style><p>inside</p>\"></iframe>",
        );
        // The frame's nodes follow the page's in the hit list.
        let inner = pair.shown.1.hit.last().unwrap().1;
        assert!(inner.index() >= 1 << 31, "a node of the frame");
        let before = pair.shown.0.clone();
        pair.hover(Some(inner));
        assert_ne!(before.data(), pair.shown.0.data(), "the frame's text is red");
        let children = pair.inc.children.borrow();
        let child = &children.values().next().unwrap().page;
        assert!(child.kept.borrow().reused.layout, "the frame's page kept its layout");
        drop(children);
        // The page itself, with a frame in it: its own paint-only frame.
        let reused = pair.style("top", "color: green");
        assert!(reused.layout && !reused.lists && reused.rows.is_none(), "{reused:?}");
        pair.hover(None);
    }

    #[test]
    fn mutations_through_the_shared_harness() {
        let html = "<style>.red { color: red } .big { font-size: 30px }</style>
            <p id=a>one <b id=b>two</b></p><p id=c style='opacity: 1'>three</p>";
        let base = Url::parse("about:blank").unwrap();
        let load = || Page::load(html, &base, W, LocalLoader, MediaPrefs::default());
        let (mut inc, mut full) = (load(), load());
        let id = |s| inc.fragment_target(s).unwrap();
        let (a, b, c) = (id("a"), id("b"), id("c"));
        let set = |n, name: &str, v: &str| Mutation::SetAttribute(n, name.into(), Some(v.into()));
        let mutations = [
            set(b, "class", "red"),
            set(c, "style", "opacity: 0.4"),
            set(a, "class", "big"),
            set(c, "style", "opacity: 0.4; transform: rotate(10deg)"),
            set(b, "class", ""),
            set(c, "title", "a tooltip"),
            set(a, "class", "red"),
        ];
        assert_incremental_eq(&mut inc, &mut full, W, &mutations);
    }

    #[test]
    fn rows_between_two_lists() {
        use crate::raster::changed_rows;
        use starfish_layout::Rect;
        let fill = |y: f32, c: u8| PaintCmd::FillRect {
            rect: Rect { x: 0.0, y, width: 10.0, height: 10.0 },
            color: starfish_style::Rgba { r: c, g: 0, b: 0, a: 255 },
            radius: [0.0; 4].into(),
            blend: starfish_style::BlendMode::Normal,
        };
        let layer = |opacity| PaintCmd::PushLayer {
            opacity,
            filter: Vec::new(),
            blend: starfish_style::BlendMode::Normal,
            mask: None,
        };
        let old = [fill(0.0, 1), fill(50.0, 1), fill(100.0, 1)];
        assert_eq!(changed_rows(&old, &old, 200), Some(0..0));
        let new = [fill(0.0, 1), fill(50.0, 2), fill(100.0, 1)];
        assert_eq!(changed_rows(&old, &new, 200), Some(48..62));
        // A command taken out, one moved.
        assert_eq!(changed_rows(&old, &old[..2], 200), Some(98..112));
        let moved = [fill(0.0, 1), fill(70.0, 1), fill(100.0, 1)];
        assert_eq!(changed_rows(&old, &moved, 200), Some(48..82));
        // Inside a transform, or a group that differs: anywhere.
        let t = PaintCmd::PushTransform { matrix: [1.0, 0.0, 0.0, 1.0, 0.0, 30.0] };
        let inside = |c: u8| [t.clone(), fill(50.0, c), PaintCmd::PopTransform];
        assert_eq!(changed_rows(&inside(1), &inside(2), 200), None);
        let group = |o| [layer(o), fill(50.0, 1), PaintCmd::PopLayer];
        assert_eq!(changed_rows(&group(0.5), &group(0.6), 200), None);
        // Inside an opacity layer the rows are the command's.
        let inside = |c: u8| [layer(0.5), fill(50.0, c), PaintCmd::PopLayer, fill(150.0, 1)];
        assert_eq!(changed_rows(&inside(1), &inside(2), 200), Some(48..62));
    }

    #[test]
    #[should_panic(expected = "STARFISH_CHECK_INCREMENTAL: a frame reusing")]
    fn the_check_names_a_difference() {
        let base = Url::parse("about:blank").unwrap();
        let load = |html| Page::load(html, &base, W, LocalLoader, MediaPrefs::default());
        let frame = |html| load(html).render(W, 0.0);
        let (one, two) = (frame("<p>one</p>"), frame("<p><span>one</span></p>"));
        let band = 0..one.0.height();
        check(
            &Reused::default(),
            band,
            (&[], &one.0, &one.1),
            (&[], &two.0, &two.1),
        );
    }
}
