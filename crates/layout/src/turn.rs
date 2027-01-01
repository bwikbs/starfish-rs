//! E208-M2: vertical writing modes. Blocks, lines, floats and tables know one way to go:
//! lines from left to right, one below the other. A box with vertical lines is laid out in
//! a [`Frame`] of its own, in which the page is turned so that they go that way, with styles
//! turned like it; its boxes are turned back when it is done. Flex containers map their axes
//! themselves and replaced boxes have no lines: these are always laid out as they
//! are on the page.

use starfish_dom::Document;
use starfish_style::{AlignItems, ComputedStyle, Direction, Display, Length, StyledTree, WritingMode};

use crate::boxtree::{style_of, BoxKind, LayoutBox};
use crate::cache::LayoutCache;
use crate::dimensions::{EdgeSizes, Rect};
use crate::grid::Axes;

/// How the page lies while a box is laid out.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub(crate) enum Frame {
    #[default]
    Page,
    /// Turned to the left: the right of the page is the top (`vertical-rl`).
    Right,
    /// The same for `sideways-rl`, whose boxes do not share margins and floats with those.
    RightSideways,
    /// Mirrored as well: the left is the top, and the top is at the left (`vertical-lr`).
    Left,
    /// Turned to the right: the left is the top, and the bottom is at the left
    /// (`sideways-lr`).
    LeftUp,
}

impl Frame {
    fn of(w: WritingMode) -> Frame {
        match w {
            WritingMode::HorizontalTb | WritingMode::Turned | WritingMode::Parallel(_) => Frame::Page,
            WritingMode::VerticalRl => Frame::Right,
            WritingMode::SidewaysRl => Frame::RightSideways,
            WritingMode::VerticalLr => Frame::Left,
            WritingMode::SidewaysLr => Frame::LeftUp,
        }
    }

    /// The rect `r` of the page in this frame. (Both have the same origin.)
    pub(crate) fn rect(self, r: Rect) -> Rect {
        let (x, y) = match self {
            Frame::Page => return r,
            Frame::Right | Frame::RightSideways => (r.y, -(r.x + r.width)),
            Frame::Left => (r.y, r.x),
            Frame::LeftUp => (-(r.y + r.height), r.x),
        };
        Rect { x, y, width: r.height, height: r.width }
    }

    /// The rect `r` of this frame on the page.
    pub(crate) fn rect_back(self, r: Rect) -> Rect {
        let (x, y) = match self {
            Frame::Page => return r,
            Frame::Right | Frame::RightSideways => (-(r.y + r.height), r.x),
            Frame::Left => (r.y, r.x),
            Frame::LeftUp => (r.y, -(r.x + r.width)),
        };
        Rect { x, y, width: r.height, height: r.width }
    }

    /// Whether the left and the top of this frame are at the far end of their axis on the page.
    fn from_far(self) -> [bool; 2] {
        match self {
            Frame::Page | Frame::Left => [false, false],
            Frame::Right | Frame::RightSideways => [false, true],
            Frame::LeftUp => [true, false],
        }
    }

    /// Which side of the page (top, right, bottom, left) each side of this frame is.
    fn sides(self) -> [usize; 4] {
        match self {
            Frame::Page => [0, 1, 2, 3],
            Frame::Right | Frame::RightSideways => [1, 2, 3, 0],
            Frame::Left => [3, 2, 1, 0],
            Frame::LeftUp => [3, 0, 1, 2],
        }
    }
}

/// What turns boxes from one frame to another.
#[derive(Clone, Copy)]
struct Turn {
    from: Frame,
    to: Frame,
}

impl Turn {
    fn rect(self, r: Rect) -> Rect {
        self.to.rect(self.from.rect_back(r))
    }

    /// Whether what is across in one is down in the other.
    fn crosses(self) -> bool {
        (self.from == Frame::Page) != (self.to == Frame::Page)
    }

    fn edges(self, e: EdgeSizes) -> EdgeSizes {
        let e = [e.top, e.right, e.bottom, e.left];
        let mut page = [0.0; 4];
        for (i, side) in self.from.sides().into_iter().enumerate() {
            page[side] = e[i];
        }
        let [top, right, bottom, left] = self.to.sides().map(|side| page[side]);
        EdgeSizes { top, right, bottom, left }
    }

    /// The box alone.
    fn one(self, b: &mut LayoutBox) {
        // A box still to be placed where it would be on a line starts from another corner.
        let mb = b.dimensions.margin_box();
        if b.oof_on_line && b.static_align.is_none() && mb.width == 0.0 && mb.height == 0.0 {
            b.static_align = Some(Default::default());
        }
        // The size of the area its static position is in goes with that.
        let area = b.static_align.map_or((0.0, 0.0), |a| (a.0, a.1));
        // The tracks a subgrid across its grid takes are those of its other axis.
        if self.crosses() {
            std::mem::swap(&mut b.subgrid_cols, &mut b.subgrid_rows);
            b.fill = b.fill.map(|[w, h]| [h, w]); // E221-M4
        }
        let captions = b.captions;
        let old = b.dimensions.content;
        let d = &mut b.dimensions;
        match b.static_align {
            Some(_) => {
                let r = self.rect(Rect { width: area.0, height: area.1, ..d.content });
                (d.content.x, d.content.y) = (r.x, r.y);
                (d.content.width, d.content.height) = match self.crosses() {
                    true => (d.content.height, d.content.width),
                    false => (d.content.width, d.content.height),
                };
            }
            None => d.content = self.rect(d.content),
        }
        (d.margin, d.border, d.padding) = (self.edges(d.margin), self.edges(d.border), self.edges(d.padding));
        b.borders = b.borders.map(|e| self.edges(e));
        let mut off = [false; 4];
        self.from.sides().into_iter().zip(b.margins_off).for_each(|(side, o)| off[side] = o);
        b.margins_off = self.to.sides().map(|side| off[side]); // E220-M2
        b.captions = self.edges(b.captions);
        if let Some((w, h, ends)) = &mut b.static_align {
            // An end is the start of an axis that goes the other way.
            let point = |x: f32, y: f32| Rect { x, y, ..Rect::default() };
            let (at, zero) = (|p| self.rect(p), self.rect(point(0.0, 0.0)));
            let far = [at(point(1.0, 1.0)).x < zero.x, at(point(1.0, 1.0)).y < zero.y];
            if self.crosses() {
                (*w, *h) = (*h, *w);
                ends.swap(0, 1);
            }
            for (end, far) in ends.iter_mut().zip(far) {
                if far {
                    *end = (1.0 - end.0, end.1.map(|safe| 1.0 - safe));
                }
            }
        }
        // These are from the top left of the content, and that of a table without its captions.
        let new = b.dimensions.content;
        let inside = |r: Rect, (l, t): (f32, f32), (to_l, to_t): (f32, f32)| {
            let r = self.rect(Rect { x: old.x + l + r.x, y: old.y + t + r.y, ..r });
            Rect { x: r.x - new.x - to_l, y: r.y - new.y - to_t, ..r }
        };
        let grid = ((captions.left, captions.top), (b.captions.left, b.captions.top));
        for line in &mut b.gap_lines {
            line.rect = inside(line.rect, (0.0, 0.0), (0.0, 0.0));
            line.vertical ^= self.crosses();
        }
        for c in &mut b.columns {
            c.rect = inside(c.rect, grid.0, grid.1);
            c.cells.iter_mut().for_each(|r| *r = inside(*r, grid.0, grid.1));
        }
        for line in b.border_lines.iter_mut().flatten() {
            line.rect = inside(line.rect, grid.0, grid.1);
            line.vertical ^= self.crosses();
        }
    }

    fn all(self, b: &mut LayoutBox) {
        self.one(b);
        b.children.iter_mut().for_each(|c| self.all(c));
    }
}

/// Whether `b`, whose style on the page is `s`, has lines that follow a frame.
fn follows(b: &LayoutBox, s: &ComputedStyle) -> bool {
    let own_axes = matches!(s.display, Display::Flex | Display::InlineFlex);
    !b.replaced_block && !own_axes
}

/// The frame to lay `b` out in, where that is not the one there is; `s` is its style in this
/// one.
pub(crate) fn other_frame(b: &LayoutBox, s: &ComputedStyle, cache: &LayoutCache) -> Option<Frame> {
    let now = cache.frame.get();
    if now == Frame::Page {
        return (s.writing_mode.is_vertical() && follows(b, s)).then(|| Frame::of(s.writing_mode));
    }
    if s.writing_mode == WritingMode::Turned && !b.replaced_block {
        return None;
    }
    let page = style_of(cache.page?, b);
    let to = if follows(b, &page) { Frame::of(page.writing_mode) } else { Frame::Page };
    (to != now).then_some(to)
}

/// Whether the lines of `b` cross those around it.
pub(crate) fn orthogonal(b: &LayoutBox, s: &ComputedStyle, cache: &LayoutCache) -> bool {
    other_frame(b, s, cache).is_some_and(|to| Turn { from: cache.frame.get(), to }.crosses())
}

/// What `a` is on the axis `i` of the frame there is where it names a side of the page.
/// (Along the lines `left` is where they start, whatever is up.)
pub(crate) fn on_page(a: AlignItems, i: usize, cache: &LayoutCache) -> AlignItems {
    match a {
        AlignItems::Left if i == 1 && cache.frame.get().from_far()[1] => AlignItems::Right,
        AlignItems::Right if i == 1 && cache.frame.get().from_far()[1] => AlignItems::Left,
        _ => a,
    }
}

/// Runs `lay` on `b` in the frame `to`, with the styles for that; `b` is turned to it before,
/// and back after with all that is in it.
pub(crate) fn within<R>(
    b: &mut LayoutBox,
    to: Frame,
    doc: &Document,
    cache: &LayoutCache,
    lay: impl FnOnce(&mut LayoutBox, &StyledTree) -> R,
) -> R {
    let from = cache.frame.replace(to);
    // What it is cut into columns with around it is not for lines that go another way, and
    // nor is the frame before (`Reuse`), which was turned back.
    let columns = (cache.column_height.replace(None), cache.columns.replace((0, 0)));
    let room = cache.room.replace((None, None));
    if let Some(r) = &cache.reuse {
        r.pending.take();
    }
    Turn { from, to }.one(b);
    let page = cache.page.expect("layout sets it");
    let styled = match to {
        Frame::Page => page,
        _ => cache.turned[to as usize].get_or_init(|| turned_tree(page, doc, to)),
    };
    if cache.trims {
        crate::margins::trim(b, styled, doc); // E220-M2
    }
    let result = lay(b, styled);
    Turn { from: to, to: from }.all(b);
    cache.column_height.set(columns.0);
    cache.columns.set(columns.1);
    cache.room.set(room);
    cache.frame.set(from);
    result
}

/// The rect `r` of the page and its axes in the frame `to`.
pub(crate) fn from_page(to: Frame, r: Rect, axes: Axes) -> (Rect, Axes) {
    let far = match to {
        Frame::Page => return (r, axes),
        Frame::Right | Frame::RightSideways => [axes.far[1], !axes.far[0]],
        Frame::Left => [axes.far[1], axes.far[0]],
        Frame::LeftUp => [!axes.far[1], axes.far[0]],
    };
    (to.rect(r), Axes { far, vertical: !axes.vertical })
}

/// The styles of what is in vertical boxes in the frame `to`.
fn turned_tree(page: &StyledTree, doc: &Document, to: Frame) -> StyledTree {
    page.map_styles(doc, |s| s.writing_mode.is_vertical(), |s| turned_style(s, to))
}

pub(crate) fn turned_style(s: &ComputedStyle, to: Frame) -> ComputedStyle {
    let mut t = s.clone();
    let turn = |l: [&Length; 4]| to.sides().map(|i| l[i].clone());
    [t.margin_top, t.margin_right, t.margin_bottom, t.margin_left] =
        turn([&s.margin_top, &s.margin_right, &s.margin_bottom, &s.margin_left]);
    [t.padding_top, t.padding_right, t.padding_bottom, t.padding_left] =
        turn([&s.padding_top, &s.padding_right, &s.padding_bottom, &s.padding_left]);
    [t.top, t.right, t.bottom, t.left] = turn([&s.top, &s.right, &s.bottom, &s.left]);
    let widths = [s.border_top_width, s.border_right_width, s.border_bottom_width, s.border_left_width];
    [t.border_top_width, t.border_right_width, t.border_bottom_width, t.border_left_width] =
        to.sides().map(|i| widths[i]);
    t.border_style = to.sides().map(|i| s.border_style[i]);
    t.border_color = to.sides().map(|i| s.border_color[i]);
    t.border_current = to.sides().map(|i| s.border_current[i]);
    t.direction = s.lines_direction();
    t.text_emphasis_over = s.marks_above(); // E216-M1
    std::mem::swap(&mut t.width, &mut t.height);
    std::mem::swap(&mut t.min_width, &mut t.min_height);
    std::mem::swap(&mut t.max_width, &mut t.max_height);
    std::mem::swap(&mut t.overflow.x, &mut t.overflow.y);
    t.contain_intrinsic.reverse(); // E215-M4
    t.aspect_ratio = s.aspect_ratio.map(|r| 1.0 / r);
    let block = match s.display {
        Display::Flex => Some(Display::Block),
        Display::InlineFlex => Some(Display::InlineBlock),
        _ => None,
    };
    t.writing_mode = match block {
        None if Frame::of(s.writing_mode) == to => WritingMode::Turned,
        // One that is laid out in another frame: just where its lines start here is seen.
        _ => {
            let (on_page, far) = (Axes::of(s).far, to.from_far());
            let [lines, below] = [on_page[1] != far[0], on_page[0] != far[1]];
            let (mode, rtl) = match (s.writing_mode.is_vertical(), lines) {
                (true, _) => (WritingMode::Parallel(below), lines),
                (false, false) => (WritingMode::VerticalLr, below),
                (false, true) => (WritingMode::VerticalRl, below),
            };
            t.direction = if rtl { Direction::Rtl } else { Direction::Ltr };
            mode
        }
    };
    if let Some(block) = block.filter(|_| t.writing_mode.is_vertical()) {
        t.display = block;
    }
    if s.on_its_side() {
        t.text_orientation = starfish_style::TextOrientation::Sideways;
    }
    t
}

/// In a line of `vertical-lr` what is above the text is at the right, where the next line is:
/// the boxes on it are the other way round.
pub(crate) fn mirror_line(line: &mut LayoutBox) {
    let r = line.dimensions.content;
    line.baseline = r.height - line.baseline;
    for c in &mut line.children {
        mirror_in(c, r.y * 2.0 + r.height);
    }
}

fn mirror_in(b: &mut LayoutBox, ends: f32) {
    if b.oof_on_line {
        return; // (Its static position is where the line starts.)
    }
    let r = b.dimensions.margin_box();
    if b.kind == BoxKind::InlineBox {
        // (Its own children are placed on the line, too.)
        b.dimensions.content.y = ends - b.dimensions.content.y - b.dimensions.content.height;
        b.children.iter_mut().for_each(|c| mirror_in(c, ends));
    } else {
        crate::inline::translate_box(b, 0.0, ends - r.y * 2.0 - r.height);
    }
}
