//! E108-M7: the order the boxes of a page are painted in (CSS 2.1 Appendix E), and
//! which `overflow` clips and scroll offsets are around each: those of the boxes
//! its containing block is in. The painter and the hit list both follow it.

use std::collections::HashMap;

use starfish_dom::Document;
use starfish_layout::{BoxKind, LayoutBox};
use starfish_style::{ComputedStyle, Display, Position, StyledTree};

use crate::{display, Space};

/// What is done with each box, in order.
pub(crate) trait Visit<'a> {
    /// `b` with all that is in its stacking context goes through its transform,
    /// filter, opacity, … until `close`.
    fn open(&mut self, b: &'a LayoutBox);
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
        let style = b.own_style(styled).filter(|_| !matches!(b.kind(), BoxKind::LineBox | BoxKind::TextRun));
        let (absolute, fixed) = style.map_or((false, false), |s| (holds_absolute(s), holds_fixed(s)));
        ByPosition {
            flow: inner,
            absolute: if absolute { inner } else { self.absolute },
            fixed: if fixed { inner } else { self.fixed },
        }
    }
}

/// A containing block of its `position: fixed` descendants.
fn holds_fixed(s: &ComputedStyle) -> bool {
    let moved = !s.transform.is_empty() || s.individual_transform.is_some() || s.offset.is_some();
    moved || !s.filter.is_empty() || !s.backdrop_filter.is_empty()
}

fn holds_absolute(s: &ComputedStyle) -> bool {
    s.position != Position::Static || holds_fixed(s)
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
}

/// A box painted on its own in a stacking context.
enum Entry<'a> {
    Context(&'a LayoutBox),
    Positioned(&'a LayoutBox, ByPosition<Clip>),
    Bars(&'a LayoutBox),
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
    v: &'v mut V,
    /// The boxes that clip, each with the clip around it; a box has one index.
    clips: Vec<(Clip, &'a LayoutBox)>,
    known: HashMap<*const LayoutBox, usize>,
    /// The clips entered in this stacking context, outermost first.
    entered: Vec<usize>,
}

/// Have `v` go over `root` and all that is in it.
pub(crate) fn walk<'a, V: Visit<'a>>(root: &'a LayoutBox, styled: &'a StyledTree, v: &mut V) {
    let (clips, known, entered) = (Vec::new(), HashMap::new(), Vec::new());
    Walk { styled, v, clips, known, entered }.context(root);
}

impl<'a, V: Visit<'a>> Walk<'a, '_, V> {
    fn class(&self, b: &LayoutBox, parent: &LayoutBox) -> Class {
        let item = |b: &LayoutBox| {
            let display = b.own_style(self.styled).map(|s| s.display);
            matches!(display, Some(Display::Flex | Display::InlineFlex | Display::Grid | Display::InlineGrid))
        };
        let style = b.own_style(self.styled).filter(|_| display::owns_effects(b, parent));
        if let Some(s) = style.filter(|_| !matches!(b.kind(), BoxKind::LineBox | BoxKind::AnonymousBlock)) {
            let role = display::role(b, self.styled);
            let leveled = s.z_index.filter(|_| role == display::Role::Positioned || item(parent));
            if leveled.is_some() || display::has_effects(b, self.styled) {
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
    fn context(&mut self, b: &'a LayoutBox) {
        if display::backface_culled(b, self.styled) {
            return;
        }
        let around = std::mem::take(&mut self.entered);
        self.v.open(b);
        let at = self.inside(b, ByPosition::default());
        let mut entries = Vec::new();
        self.collect(b, at, &mut entries);
        entries.sort_by_key(|e| e.0);
        let front = entries.partition_point(|e| e.0 < 0);
        self.v.paint(b);
        for (n, (_, clip, e)) in entries.iter().enumerate() {
            if n == front {
                self.flow(b, at);
            }
            self.clip(*clip);
            match *e {
                Entry::Context(b) => self.context(b),
                Entry::Positioned(b, at) => {
                    self.v.paint(b);
                    self.flow(b, at);
                }
                Entry::Bars(b) => self.v.bars(b),
            }
        }
        if front == entries.len() {
            self.flow(b, at);
        }
        self.clip(None);
        self.v.bars(b);
        self.v.close();
        self.entered = around;
    }

    /// What in `b` is painted on its own, in tree order: `(z-index, clips, …)`.
    fn collect(&mut self, b: &'a LayoutBox, at: ByPosition<Clip>, out: &mut Vec<(i32, Clip, Entry<'a>)>) {
        for c in b.children() {
            let class = self.class(c, b);
            let clip = at.of(c, self.styled);
            if let Class::Context(z) = class {
                out.push((z, clip, Entry::Context(c)));
                continue;
            }
            let inner = self.inside(c, at);
            if let Class::Positioned = class {
                out.push((0, clip, Entry::Positioned(c, inner)));
            }
            self.collect(c, inner, out);
            if inner.flow != clip {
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
                Class::Context(_) | Class::Positioned => continue,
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
        (b, own): (&'a LayoutBox, bool),
        at: ByPosition<Space>,
        styled: &StyledTree,
        doc: &Document,
        f: &mut dyn FnMut(&'a LayoutBox, Space) -> bool,
    ) {
        if own && display::backface_culled(b, styled) {
            return;
        }
        let sp = at.of(b, styled);
        let sp = if own { sp.of(b, styled) } else { sp };
        if !f(b, sp) {
            return;
        }
        let inner = if own { sp.inside(b, styled, doc) } else { sp };
        let at = at.inside(b, styled, inner);
        for c in b.children() {
            go((c, display::owns_effects(c, b)), at, styled, doc, f);
        }
    }
    go((b, true), ByPosition::default(), styled, doc, f);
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

    #[test]
    fn blocks_then_floats_then_text() {
        let body = "<div id=f style='float:left;width:40px;height:40px;background:#0f0'></div>\
            <div id=b style='background:#f00;height:60px'>\
            <span id=s style='display:inline-block;margin-left:-20px;width:40px;height:20px;background:#00f'></span></div>";
        let got = look(body, &[(10, 10), (30, 10), (10, 50)]);
        let want = [([0, 255, 0], "f"), ([0, 0, 255], "s"), ([255, 0, 0], "b")];
        assert_eq!(got, want.map(|(c, id)| (c, id.to_owned())));
    }
}
