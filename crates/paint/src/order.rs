//! E108-M7: the order the boxes of a page are painted in (CSS 2.1 Appendix E), and
//! which `overflow` clips and scroll offsets are around each: those of the boxes
//! its containing block is in. The painter and the hit list both follow it.

use std::collections::HashMap;

use starfish_dom::Document;
use starfish_layout::{has_plane, in_inline, lens, preserves_3d};
use starfish_layout::{BoxKind, BoxStyleRef, LayoutBox, Map};
use starfish_style::{Display, Position, StyledTree};

use crate::{display, scene, Space};

/// What is done with each box, in order.
pub(crate) trait Visit<'a> {
    /// `b` with all that is in its stacking context goes through its transform `m`
    /// (E148-M2: with what the space around it adds), filter, opacity, … until
    /// `close`.
    fn open(&mut self, b: &'a LayoutBox, m: Option<Map>);
    fn close(&mut self);
    /// What follows goes through the `overflow` clip and the scroll offset of `b`,
    /// until `leave`.
    fn enter(&mut self, b: &'a LayoutBox);
    fn leave(&mut self);
    /// `b` itself.
    fn paint(&mut self, b: &'a LayoutBox);
    /// The collapsed borders in `b`.
    fn lines(&mut self, _b: &'a LayoutBox) {}
    /// The scrollbars of `b`.
    fn bars(&mut self, _b: &'a LayoutBox) {}
}

/// Something that goes from a box to what is in it, as the `position` of that asks.
#[derive(Clone, Copy, Default)]
pub(crate) struct ByPosition<T> {
    flow: T,
    absolute: T,
    fixed: T,
}

impl<T: Copy> ByPosition<T> {
    fn of(&self, b: &LayoutBox, styled: &StyledTree) -> T {
        match b.own_style(styled).map(|s| s.position) {
            Some(Position::Absolute) => self.absolute,
            Some(Position::Fixed) => self.fixed,
            _ => self.flow,
        }
    }

    /// In `b`, which adds to its own to make it `inner`.
    fn inside(self, b: &LayoutBox, styled: &StyledTree, inner: T) -> ByPosition<T> {
        let (absolute, fixed) = b.holds(styled);
        ByPosition {
            flow: inner,
            absolute: if absolute { inner } else { self.absolute },
            fixed: if fixed { inner } else { self.fixed },
        }
    }
}

enum Class {
    /// A stacking context, or what is painted as one, at this z-index.
    Context(i32),
    /// Positioned, with what is positioned in it among the rest of the context.
    Positioned,
    Float,
    /// An inline-block or the like: all of it where the text is.
    Atomic,
    Block,
    Inline,
    /// E234-M4: in a picture of the view transition.
    Elsewhere,
}

/// A box painted on its own in a stacking context.
enum Entry<'a> {
    /// E148-M2: and whether the element of the context is its parent.
    Context(&'a LayoutBox, bool),
    Positioned(&'a LayoutBox, ByPosition<Clip>),
    Bars(&'a LayoutBox),
    /// E148-M2: the box of the context, and what is in it but in no other entry.
    Own,
    Flow,
}

/// What is in a stacking context, back to front: `(z-index, clips, …)`.
type Entries<'a> = Vec<(i32, Clip, Entry<'a>)>;

/// E148-M2: what is drawn on one plane of a 3D rendering context.
struct Plane<'a> {
    b: &'a LayoutBox,
    m: Option<Map>,
    /// The part of `b` it has, when others are in one space with it.
    part: Option<(ByPosition<Clip>, Entries<'a>)>,
}

/// The innermost of the clips around something, an index in `Walk::clips`.
type Clip = Option<usize>;

#[derive(Clone, Copy, PartialEq)]
enum Phase {
    Blocks,
    Inlines,
}

struct Walk<'a, 'v, V> {
    styled: &'a StyledTree,
    doc: &'a Document,
    v: &'v mut V,
    /// The boxes that clip, each with the clip around it; a box has one index.
    clips: Vec<(Clip, &'a LayoutBox)>,
    known: HashMap<*const LayoutBox, usize>,
    /// The clips entered in this stacking context, outermost first.
    entered: Vec<usize>,
}

/// Have `v` go over `root` and all that is in it.
pub(crate) fn walk<'a, V: Visit<'a>>(
    root: &'a LayoutBox,
    styled: &'a StyledTree,
    doc: &'a Document,
    v: &mut V,
) {
    // E234-M4: a view transition is over all of it.
    if !crate::transition::elsewhere(root, doc) {
        walk_one(root, styled, doc, v);
    }
    if let Some(b) = crate::transition::root_box(root, doc) {
        walk_one(b, styled, doc, v);
    }
}

/// The same for the stacking context of `root` alone.
pub(crate) fn walk_one<'a, V: Visit<'a>>(
    root: &'a LayoutBox,
    styled: &'a StyledTree,
    doc: &'a Document,
    v: &mut V,
) {
    let (clips, known, entered) = (Vec::new(), HashMap::new(), Vec::new());
    Walk { styled, doc, v, clips, known, entered }.context(root, None);
}

/// E156-M2: the boxes in `root` in the order they are painted in.
#[cfg(feature = "js")]
pub(crate) fn of(root: &LayoutBox, styled: &StyledTree, doc: &Document) -> Vec<*const LayoutBox> {
    struct Painted(Vec<*const LayoutBox>);
    impl<'a> Visit<'a> for Painted {
        fn open(&mut self, _: &'a LayoutBox, _: Option<Map>) {}
        fn close(&mut self) {}
        fn enter(&mut self, _: &'a LayoutBox) {}
        fn leave(&mut self) {}
        fn paint(&mut self, b: &'a LayoutBox) {
            self.0.push(b);
        }
    }
    let mut out = Painted(Vec::new());
    walk(root, styled, doc, &mut out);
    out.0
}

/// E148-M2: a box of its own element, which an anonymous box around it is not.
fn is_element(b: &LayoutBox) -> bool {
    !matches!(b.style, BoxStyleRef::Anonymous(_))
        && !matches!(b.kind(), BoxKind::LineBox | BoxKind::AnonymousBlock | BoxKind::TextRun)
}

/// E148-M2: what hides its back in a space is turned there on its own, so it is
/// painted on its own.
fn turns(b: &LayoutBox, parent: &LayoutBox, styled: &StyledTree) -> bool {
    b.own_style(styled).is_some_and(|s| s.backface_visibility_hidden)
        && !matches!(b.kind(), BoxKind::InlineBox | BoxKind::Marker)
        && parent.style(styled).is_some_and(|s| s.preserves_3d())
}

impl<'a, V: Visit<'a>> Walk<'a, '_, V> {
    fn class(&self, b: &LayoutBox, parent: &LayoutBox) -> Class {
        let own = !matches!(b.kind(), BoxKind::LineBox | BoxKind::AnonymousBlock | BoxKind::TextRun);
        if own && crate::transition::elsewhere(b, self.doc) && display::owns_effects(b, parent) {
            return Class::Elsewhere;
        }
        let item = |b: &LayoutBox| {
            let display = b.own_style(self.styled).map(|s| s.display);
            matches!(display, Some(Display::Flex | Display::InlineFlex | Display::Grid | Display::InlineGrid))
        };
        let style = b.own_style(self.styled).filter(|_| display::owns_effects(b, parent));
        if let Some(s) = style.filter(|_| !matches!(b.kind(), BoxKind::LineBox | BoxKind::AnonymousBlock)) {
            let role = display::role(b, self.styled);
            let leveled = s.z_index.filter(|_| role == display::Role::Positioned || item(parent));
            let pinned = matches!(s.position, Position::Fixed | Position::Sticky); // E108-M8
            let apart = display::has_effects(b, self.styled) || turns(b, parent, self.styled);
            if leveled.is_some() || pinned || apart {
                return Class::Context(leveled.unwrap_or(0));
            }
            match role {
                display::Role::Positioned => return Class::Positioned,
                display::Role::Float => return Class::Float,
                display::Role::InFlow => {}
            }
        }
        match b.kind() {
            BoxKind::BlockContainer if item(parent) => Class::Atomic,
            BoxKind::BlockContainer | BoxKind::AnonymousBlock => Class::Block,
            BoxKind::LineBox | BoxKind::InlineBox | BoxKind::TextRun | BoxKind::Marker => Class::Inline,
            _ => Class::Atomic,
        }
    }

    /// The clips around what is in `b`, which has those of `at` around it.
    fn inside(&mut self, b: &'a LayoutBox, at: ByPosition<Clip>) -> ByPosition<Clip> {
        let own = at.of(b, self.styled);
        let mut inner = own;
        let inline = matches!(b.kind(), BoxKind::LineBox | BoxKind::TextRun | BoxKind::InlineBox);
        if !inline && display::clip_of(b, self.styled).is_some() {
            let clips = &mut self.clips;
            inner = Some(*self.known.entry(b).or_insert_with(|| {
                clips.push((own, b));
                clips.len() - 1
            }));
        }
        at.inside(b, self.styled, inner)
    }

    /// Leave and enter clips until just `to` and those around it are entered.
    fn clip(&mut self, to: Clip) {
        let mut path: Vec<usize> = std::iter::successors(to, |&c| self.clips[c].0).collect();
        path.reverse();
        let same = self.entered.iter().zip(&path).take_while(|(a, b)| a == b).count();
        for _ in self.entered.drain(same..) {
            self.v.leave();
        }
        for &c in &path[same..] {
            self.v.enter(self.clips[c].1);
            self.entered.push(c);
        }
    }

    /// A stacking context. The clips around it are entered.
    // shortcut: they apply to all that is in it, also to an absolutely positioned
    // box whose containing block is outside of them; paint that one through its
    // own when a page has such a one in, say, a translucent box.
    /// E148-M2: `lens`: the perspective it is seen in.
    fn context(&mut self, b: &'a LayoutBox, lens: Option<Map>) {
        let own = display::layer_transform(b, self.styled);
        let m = match (lens, own) {
            (Some(lens), Some(own)) => Some(lens.then(&own)),
            // What is in one space with it is seen in it, too.
            (Some(lens), None) if preserves_3d(b, self.styled) => Some(lens),
            (_, own) => own, // in the plane nothing is nearer or farther
        };
        if !preserves_3d(b, self.styled) {
            return self.plane(Plane { b, m, part: None });
        }
        let mut planes = Vec::new();
        self.gather(b, m, &mut planes);
        let seen: Vec<_> = planes.iter().map(|p| (p.b.dimensions().border_box(), p.m)).collect();
        let mut planes: Vec<_> = planes.into_iter().map(Some).collect();
        for i in scene::back_to_front(&seen) {
            if let Some(p) = planes[i].take() {
                self.plane(p);
            }
        }
    }

    /// E148-M2: the planes of `b`, which is at `m`, and of what is in one space with
    /// it, in the order they are painted in where none is nearer than another.
    fn gather(&mut self, b: &'a LayoutBox, m: Option<Map>, out: &mut Vec<Plane<'a>>) {
        let at = self.inside(b, ByPosition::default());
        let entries = self.entries(b, at);
        let to = lens(b, self.styled, (0.0, 0.0));
        let to = match (m, to) {
            (Some(m), Some(l)) => Some(m.then(&l)),
            (m, l) => m.or(l),
        };
        let mut part = Vec::new();
        for e in entries {
            let child = match e {
                (_, _, Entry::Context(c, true)) => Some(c).filter(|c| {
                    let moved = display::layer_transform(c, self.styled).is_some();
                    let will = c.own_style(self.styled).is_some_and(|s| s.will_change_cb);
                    (moved || will || turns(c, b, self.styled) || preserves_3d(c, self.styled))
                        && !in_inline(c, self.styled, self.doc)
                }),
                _ => None,
            };
            let Some(c) = child else {
                part.push(e);
                continue;
            };
            if !part.is_empty() {
                out.push(Plane { b, m, part: Some((at, std::mem::take(&mut part))) });
            }
            let m = match (to, display::layer_transform(c, self.styled)) {
                (Some(m), Some(t)) => Some(m.then(&t)),
                (m, t) => t.or(m),
            };
            if preserves_3d(c, self.styled) {
                self.gather(c, m, out);
            } else {
                out.push(Plane { b: c, m, part: None });
            }
        }
        out.push(Plane { b, m, part: Some((at, part)) });
    }

    fn plane(&mut self, p: Plane<'a>) {
        let hides = p.b.own_style(self.styled).is_some_and(|s| s.backface_visibility_hidden);
        if hides && p.m.is_some_and(|m| m.faces_away()) {
            return;
        }
        let b = p.b;
        let around = std::mem::take(&mut self.entered);
        self.v.open(b, p.m.map(|m| m.flattened()));
        let (at, entries) = p.part.unwrap_or_else(|| {
            let at = self.inside(b, ByPosition::default());
            let entries = self.entries(b, at);
            (at, entries)
        });
        let lens = b.own_style(self.styled).and_then(|s| s.perspective()).and_then(|_| {
            // It is entered with its scroll offset.
            let scrolled = display::scroll_offset_of(b, self.styled, self.doc);
            lens(b, self.styled, scrolled.unwrap_or_default())
        });
        for (_, clip, e) in &entries {
            if !matches!(e, Entry::Flow) {
                self.clip(*clip);
            }
            match *e {
                Entry::Own => self.v.paint(b),
                Entry::Flow => self.flow(b, at),
                Entry::Context(c, inner) => {
                    let own = |_: &Map| inner && !in_inline(c, self.styled, self.doc);
                    self.context(c, lens.filter(own));
                }
                Entry::Positioned(b, at) => {
                    self.v.paint(b);
                    self.flow(b, at);
                }
                Entry::Bars(b) => self.v.bars(b),
            }
        }
        self.clip(None);
        self.v.close();
        self.entered = around;
    }

    /// What in the context `b` is painted on its own.
    fn entries(&mut self, b: &'a LayoutBox, at: ByPosition<Clip>) -> Entries<'a> {
        let mut entries = Vec::new();
        self.collect(b, at, true, &mut entries);
        // E209-M10: an inline box is one thing on all of its lines, and what is positioned
        // in it is over all of them.
        let mut first = HashMap::new();
        let mut order = 0..;
        entries.sort_by_cached_key(|(z, _, e)| {
            let i = order.next().unwrap_or(0);
            match e {
                Entry::Positioned(b, _) if b.kind() == BoxKind::InlineBox => match b.style {
                    BoxStyleRef::Node(n) => (*z, *first.entry(n).or_insert(i)),
                    _ => (*z, i),
                },
                _ => (*z, i),
            }
        });
        let front = entries.partition_point(|e| e.0 < 0);
        entries.insert(front, (0, None, Entry::Flow));
        entries.insert(0, (0, None, Entry::Own));
        entries.push((0, None, Entry::Bars(b)));
        entries
    }

    /// What in `b` is painted on its own, in tree order; `inner`: the element of the
    /// context is the parent.
    fn collect(
        &mut self,
        b: &'a LayoutBox,
        at: ByPosition<Clip>,
        inner: bool,
        out: &mut Entries<'a>,
    ) {
        for c in b.children() {
            let class = self.class(c, b);
            if let Class::Elsewhere = class {
                continue;
            }
            let clip = at.of(c, self.styled);
            if let Class::Context(z) = class {
                out.push((z, clip, Entry::Context(c, inner)));
                continue;
            }
            let within = self.inside(c, at);
            if let Class::Positioned = class {
                out.push((0, clip, Entry::Positioned(c, within)));
            }
            self.collect(c, within, inner && !is_element(c), out);
            if within.flow != clip {
                out.push((0, clip, Entry::Bars(c)));
            }
        }
    }

    /// What is in `b` and in no entry: the blocks, the floats, then the text.
    fn flow(&mut self, b: &'a LayoutBox, at: ByPosition<Clip>) {
        let mut floats = Vec::new();
        self.pass(b, at, Phase::Blocks, &mut floats);
        for (f, at) in floats {
            self.atomic(f, at);
        }
        self.pass(b, at, Phase::Inlines, &mut Vec::new());
    }

    fn atomic(&mut self, b: &'a LayoutBox, at: ByPosition<Clip>) {
        self.clip(at.flow);
        self.v.paint(b);
        let inner = self.inside(b, at);
        self.flow(b, inner);
    }

    fn pass(
        &mut self,
        b: &'a LayoutBox,
        at: ByPosition<Clip>,
        phase: Phase,
        floats: &mut Vec<(&'a LayoutBox, ByPosition<Clip>)>,
    ) {
        for c in b.children() {
            let now = match self.class(c, b) {
                Class::Context(_) | Class::Positioned | Class::Elsewhere => continue,
                Class::Float => {
                    floats.push((c, at));
                    continue;
                }
                Class::Atomic => {
                    if phase == Phase::Inlines {
                        self.atomic(c, at);
                    }
                    continue;
                }
                Class::Block => phase == Phase::Blocks,
                Class::Inline => phase == Phase::Inlines,
            };
            if now {
                self.clip(at.flow);
                self.v.paint(c);
            }
            let inner = self.inside(c, at);
            self.pass(c, inner, phase, floats);
        }
        if phase == Phase::Blocks && b.border_lines.is_some() {
            self.clip(at.flow);
            self.v.lines(b);
        }
    }
}

/// Call `f` with every box in `b` and the space it is painted in, in tree order;
/// it says whether to go on inside the box.
pub(crate) fn each<'a>(
    b: &'a LayoutBox,
    styled: &StyledTree,
    doc: &Document,
    f: &mut dyn FnMut(&'a LayoutBox, Space) -> bool,
) {
    fn go<'a>(
        (b, own, hidden): (&'a LayoutBox, bool, bool), // `hidden`: its parent's side
        at: ByPosition<Space>,
        styled: &StyledTree,
        doc: &Document,
        f: &mut dyn FnMut(&'a LayoutBox, Space) -> bool,
    ) {
        if hidden && own && !has_plane(b, styled) {
            return;
        }
        let sp = at.of(b, styled);
        let sp = if own { sp.of(b, styled, doc) } else { sp };
        // E148-M2: what is in one space with it can face the other way.
        let away = own && sp.at.hides(b, styled);
        let away = away || hidden && !own;
        if away && own && !preserves_3d(b, styled) || !away && !f(b, sp) {
            return;
        }
        let inner = if own { sp.entered(b, styled) } else { sp };
        let mut into = at.inside(b, styled, inner);
        if own {
            // E148-M2: as `elementsFromPoint` has it.
            let around = [at.flow.at, at.absolute.at, at.fixed.at];
            let by = display::scroll_offset_of(b, styled, doc).unwrap_or_default();
            [into.flow.at, into.absolute.at, into.fixed.at] = sp.at.within(around, b, styled, by);
        }
        let at = into;
        for c in b.children() {
            go((c, display::owns_effects(c, b), away), at, styled, doc, f);
        }
    }
    go((b, true, false), ByPosition::default(), styled, doc, f);
}

#[cfg(test)]
mod tests {
    use starfish_net::{LocalLoader, Url};

    /// The colour at each of `at` of a page with `body`, and the id hit there.
    fn look(body: &str, at: &[(u32, u32)]) -> Vec<([u8; 3], String)> {
        let html = format!("<body style='margin:0;height:100px;font:20px/20px sans-serif'>{body}");
        let base = Url::parse("http://example.com/").unwrap();
        let page = crate::Page::load(&html, &base, 100.0, &LocalLoader, Default::default());
        let (pixels, info) = page.render(100.0, 0.0);
        let look = |&(x, y): &(u32, u32)| {
            let p = pixels.pixel(x, y).unwrap().demultiply();
            let (x, y) = (x as f32 + 0.5, y as f32 + 0.5);
            let inside = |r: &starfish_layout::Rect| x >= r.x && x < r.x + r.width && y >= r.y && y < r.y + r.height;
            let hit = info.hit.iter().rev().find(|h| inside(&h.0)).unwrap().1;
            let id = page.document().get_attribute(hit, "id").unwrap_or("").to_owned();
            ([p.red(), p.green(), p.blue()], id)
        };
        at.iter().map(look).collect()
    }

    #[test]
    fn a_clip_is_around_what_its_box_contains() {
        let (red, white) = ([255, 0, 0], [255, 255, 255]);
        for (style, clipped) in [
            ("", true),
            ("float:left", true),
            ("position:relative", true),
            ("position:relative;z-index:3", true),
            ("opacity:.999", true),
            ("position:absolute", false),
            ("position:fixed", false),
        ] {
            let body = format!(
                "<div style='overflow:hidden;height:20px;width:20px'>\
                 <div id=i style='{style};width:40px;height:40px;background:#f00'></div></div>"
            );
            let got = look(&body, &[(10, 10), (30, 30)]);
            assert_eq!((got[0].0, got[0].1.as_str()), (red, "i"), "{style}");
            assert_eq!(got[1].0 == white, clipped, "{style}");
            assert_eq!(got[1].1 != "i", clipped, "{style}");
        }
        // Its own containing block clips an absolutely positioned one.
        let body = "<div style='overflow:hidden;height:20px;position:relative'>\
            <div style='position:absolute;width:40px;height:40px;background:#f00'></div></div>";
        assert_eq!(look(body, &[(30, 30)])[0].0, white);
    }

    // E148-M2
    #[test]
    fn a_card_shows_the_side_that_is_in_front() {
        let (red, blue) = ([255, 0, 0], [0, 0, 255]);
        let side = "position:absolute;width:100px;height:100px;backface-visibility:hidden";
        let (front, back) = ((blue, "f"), (red, "b"));
        for (turn, seen) in [(0, front), (40, front), (140, back), (180, back)] {
            let body = format!(
                "<div style='perspective:400px'><div style='height:100px;\
                 transform-style:preserve-3d;transform:rotateY({turn}deg)'>\
                 <div id=f style='{side};background:#00f'></div>\
                 <div id=b style='{side};background:#f00;transform:rotateY(180deg)'></div>\
                 </div></div>"
            );
            assert_eq!(look(&body, &[(50, 50)])[0], (seen.0, seen.1.to_owned()), "{turn}");
        }
        // A mirror image is not a back.
        let body = format!("<div id=f style='{side};background:#00f;transform:scaleX(-1)'></div>");
        assert_eq!(look(&body, &[(50, 50)])[0].0, blue);
    }

    #[test]
    fn the_nearest_is_in_front_in_one_space() {
        let (red, blue) = ([255, 0, 0], [0, 0, 255]);
        let body = |style: &str| {
            format!(
                "<div style='height:100px;{style}'>\
                 <div id=r style='position:absolute;width:50px;height:50px;background:#f00;\
                 transform:translateZ(9px)'></div>\
                 <div id=b style='position:absolute;width:50px;height:50px;background:#00f;\
                 transform:translateZ(5px)'></div></div>"
            )
        };
        let at = [(25, 25)];
        assert_eq!(look(&body("transform-style:preserve-3d"), &at)[0], (red, "r".to_owned()));
        // What is drawn as one picture is one space no more.
        assert_eq!(look(&body("transform-style:preserve-3d;opacity:.999"), &at)[0].1, "b");
        assert_eq!(look(&body(""), &at)[0], (blue, "b".to_owned()));
    }

    #[test]
    fn what_is_farther_is_smaller() {
        let (green, white) = ([0, 255, 0], [255, 255, 255]);
        // Half as large at twice the distance, about the middle.
        let body = "<div style='width:80px;height:80px;perspective:100px'>\
            <div id=g style='width:80px;height:80px;background:#0f0;\
            transform:translateZ(-100px)'></div></div>";
        let got = look(body, &[(22, 22), (58, 58), (18, 40), (62, 40)]);
        assert_eq!(got.iter().map(|g| g.0).collect::<Vec<_>>(), [green, green, white, white]);
        // The top of a sheet that leans back is narrower than its foot.
        let body = "<div style='width:80px;height:80px;perspective:100px'>\
            <div style='width:80px;height:80px;background:#0f0;\
            transform:rotateX(45deg)'></div></div>";
        let got = look(body, &[(40, 25), (3, 25), (3, 78), (76, 78)]);
        assert_eq!(got.iter().map(|g| g.0).collect::<Vec<_>>(), [green, white, green, green]);
    }

    #[test]
    fn blocks_then_floats_then_text() {
        let body = "<div id=f style='float:left;width:40px;height:40px;background:#0f0'></div>\
            <div id=b style='background:#f00;height:60px'>\
            <span id=s style='display:inline-block;margin-left:-20px;width:40px;height:20px;background:#00f'></span></div>";
        let got = look(body, &[(10, 10), (30, 10), (10, 50)]);
        let want = [([0, 255, 0], "f"), ([0, 0, 255], "s"), ([255, 0, 0], "b")];
        assert_eq!(got, want.map(|(c, id)| (c, id.to_owned())));
    }

    #[test]
    fn what_is_absolute_in_an_inline_box_is_over_all_its_lines() {
        let body = "<div style='line-height:30px'><span style='position:relative'>\
            <b id=a style='position:absolute;top:0;left:0;width:40px;height:60px;background:#0f0'></b>\
            <br><i style='display:inline-block;width:40px;height:20px;background:#f00'></i></span></div>";
        assert_eq!(look(body, &[(10, 45)]), [([0, 255, 0], "a".to_owned())]);
    }
}
