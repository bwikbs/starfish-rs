//! starfish-layout (M4) — block + inline flow layout over a styled DOM.
//!
//! Given a [`Document`], a [`StyledTree`] and a viewport width, [`layout`]
//! builds a box tree and computes absolute geometry for every box. The result
//! is a walkable [`LayoutBox`] consumed by M5 (paint). See
//! `docs/design/M4-layout.md`.

pub mod anchor; // E227
mod autospace; // E237-M3
mod block;
mod breaks;
mod boxtree;
mod clamp; // E218-M2
mod cache;
mod deco; // E216-M3
mod dimensions;
#[cfg(test)]
mod e103_tests; // E103-M3
mod flex;
mod float;
mod form;
mod fragments; // E151-M3
mod gaps; // E214-M2
mod grid;
mod bidi;
mod inline;
mod margins;
mod intrinsic;
mod measure;
mod memory; // E104-M2
mod multicol;
mod pin;
mod rendered; // E191-M3
mod responsive;
mod rects;
mod ruby; // E216-M1
pub mod shape; // E212-M1
mod space; // E148-M1
pub mod svg_path;
mod table;
pub use pin::{pin, unpin}; // E108-M8
pub use space::{moves_svg, svg_transform}; // E148-M4
pub use space::{has_plane, in_inline, invert3, lens, preserves_3d, Map, Place}; // E148-M1
pub use rects::{transform_matrix, transform_of, untransform, Line, Rects}; // E108-M7
pub use gaps::GapLine; // E214-M2
pub use deco::DecoEnds;
pub use table::{BorderLine, ColumnBox}; // E108-M7
mod tracks;
mod transform; // E237-M2

use starfish_dom::{Document, NodeKind};
use starfish_style::{BgGeometryBox, ContentVisibility, Display, Length, Overflow, Overflows, StyledTree};
#[cfg(test)]
use starfish_style::Viewport;

pub use boxtree::{takes_emphasis_mark, transform_node_text, transform_text}; // E105-M5
pub use boxtree::{parse_view_box, BoxKind, BoxStyleRef, LayoutBox, ViewBox};
mod containers;
pub mod snap; // E226-M1
mod turn;
pub use containers::{containers, MOST_CONTAINER_PASSES}; // E204-M1
pub use dimensions::{Dimensions, EdgeSizes, Rect};
pub use fragments::{Contents, TextCursor}; // E151-M3
pub use form::{
    collect_select_options, entries_by_control, form_entries, form_request, submits, FormRequest, // E143-M3
    control_label, file_input_label, form_control_kind, input_display,
    meter_region, option_is_selected, range_fraction, range_values, select_listbox_rows,
    select_listbox_rows_list, select_option_label, selected_option_text, textarea_lines, textarea_value,
    FormControl, MeterRegion, SelectRow, TextFlavor, FILE_BUTTON_LABEL, FILE_BUTTON_PAD_H, FILE_BUTTON_PAD_V,
};
pub use inline::{clusters, marker_symbol, used_line_height, view_box};
pub use measure::{
    around, canvas_words, extra_spacing, set_font_units, DefaultMeasurer, FontQuery, ImageSource, LineMetrics, NaturalSize, NoImages,
    font_of, want_fonts, FaceState, TextMeasurer, WebFace, WebFonts,
};
pub use rendered::{rendered_text, selected_text}; // E191-M3
pub use responsive::{at_density, embedded_image, image_file, image_key, shape_image, resolve_img_src, DEVICE_PIXEL_RATIO};
pub use starfish_dom::{Document as DomDocument, NodeId};
pub use starfish_style::{ComputedStyle, FontKerning, FontStyle, FontWeight};
// E149
pub use starfish_style::{FONT_SLANT, FONT_STRETCH, NO_BOLD, NO_OBLIQUE, NO_OPTICAL_SIZE};
pub use starfish_style::{SIZE_ADJUST, SMALL_CAPS};

use boxtree::build_box_tree;
use cache::LayoutCache;
use float::FloatContext;

impl LayoutBox {
    pub fn kind(&self) -> BoxKind {
        self.kind
    }

    pub fn children(&self) -> &[LayoutBox] {
        &self.children
    }

    pub fn dimensions(&self) -> &Dimensions {
        &self.dimensions
    }

    /// `Some(&str)` iff this box is a `TextRun`.
    pub fn text(&self) -> Option<&str> {
        self.text.as_deref()
    }

    /// Resolve this box's `ComputedStyle` via the styled tree (None when the
    /// ref node isn't styled — shouldn't happen for real elements).
    pub fn style<'a>(&self, styled: &'a StyledTree) -> Option<&'a ComputedStyle> {
        match &self.style {
            // E7-M2: generated boxes resolve via the pseudo side table.
            BoxStyleRef::Generated { origin, side } => {
                styled.pseudo_style(*origin, side.clone())
            }
            _ => styled.get(self.style.node()),
        }
    }

    /// E108-M7: [`style`](Self::style) for what is not inherited (a transform, an
    /// opacity, …), which an anonymous box does not have.
    pub fn own_style<'a>(&self, styled: &'a StyledTree) -> Option<&'a ComputedStyle> {
        self.style(styled).filter(|_| !matches!(self.style, BoxStyleRef::Anonymous(_)))
    }

    /// E220-M2: which of its margins (top, right, bottom, left) a `margin-trim` took off.
    pub fn margins_off(&self) -> [bool; 4] {
        self.margins_off
    }

    /// The `overflow` in effect on the box: the root's, or the `<body>`'s when
    /// the root has none, is the window's instead.
    pub fn overflow(&self, styled: &StyledTree) -> Overflows {
        let of = |s: Option<&ComputedStyle>| s.map_or(Overflows::VISIBLE, |s| s.overflow);
        match self.window {
            Some(root) if root == self.style.node() => Overflows::VISIBLE,
            _ if self.cut || self.missing.is_some_and(|m| m.sized) => Overflows { x: starfish_style::Overflow::Clip, y: starfish_style::Overflow::Clip },
            Some(root) if of(styled.get(root)).visible() => Overflows::VISIBLE,
            _ => match of(self.own_style(styled)) {
                // E142-M1: paint containment clips what `overflow` does not
                // (CSS Contain 2 §3.4).
                o if !o.scrolls() && self.contained(styled).1 => {
                    Overflows { x: Overflow::Clip, y: Overflow::Clip }
                }
                o => o,
            },
        }
    }

    /// E142-M1: whether the box has layout and paint containment, of `contain` or
    /// of `content-visibility`; a box they have no effect on has none.
    pub fn contained(&self, styled: &StyledTree) -> (bool, bool) {
        let boxed = !matches!(self.kind, BoxKind::InlineBox | BoxKind::TextRun | BoxKind::LineBox);
        self.own_style(styled).filter(|_| boxed).map_or((false, false), |s| {
            let part = s.display.is_row_group() || s.display == Display::TableRow;
            let both = s.content_visibility != ContentVisibility::Visible;
            (!part && (both || s.contain_layout), !part && (both || s.contain_paint))
        })
    }

    /// E142-M1: what `overflow` cuts at (CSS Overflow 3 §3.2): the padding box, or
    /// what `overflow-clip-margin` makes of it. It makes no scroll container larger.
    pub fn clip_edge(&self, styled: &StyledTree) -> Rect {
        let (d, own) = (&self.dimensions, self.overflow(styled));
        let pad = d.padding_box();
        let style = self.own_style(styled).filter(|_| !own.visible());
        let margin = style.map(|s| s.overflow_clip_margin);
        let Some((edge, by)) = margin.filter(|&m| m != (BgGeometryBox::PaddingBox, 0.0)) else {
            return pad;
        };
        let edge = match edge {
            BgGeometryBox::BorderBox if own.scrolls() => return pad,
            BgGeometryBox::BorderBox => d.border_box(),
            BgGeometryBox::ContentBox => d.content,
            _ => pad,
        };
        let edge = edge.expanded_by(&EdgeSizes { top: by, right: by, bottom: by, left: by });
        if !own.scrolls() {
            return edge;
        }
        let (x, y) = (edge.x.max(pad.x), edge.y.max(pad.y));
        let width = (edge.x + edge.width).min(pad.x + pad.width) - x;
        let height = (edge.y + edge.height).min(pad.y + pad.height) - y;
        Rect { x, y, width: width.max(0.0), height: height.max(0.0) }
    }

    /// The `scrollWidth` and `scrollHeight` of the box: how far what is in it
    /// reaches right and down from its padding box, at least that box. E207-M1: or left and
    /// up, where its content starts at the other side.
    pub fn scroll_extent(&self, styled: &StyledTree) -> (f32, f32) {
        self.extent(styled, false)
    }

    /// E227-M5: `flat`: as if nothing in it were transformed or moved by `position: relative`.
    fn extent(&self, styled: &StyledTree, flat: bool) -> (f32, f32) {
        let pad = self.dimensions.padding_box();
        let far = self.scrolls_back(styled);
        let mut to = ends(pad, far);
        // What is before the start of a scroll container is not scrolled to.
        let never = f32::NEG_INFINITY;
        let from = if !self.overflow(styled).scrolls() { (never, never) } else { (if far[0] { -pad.x - pad.width } else { pad.x }, if far[1] { -pad.y - pad.height } else { pad.y }) };
        let toward = Toward { far, from, flat, off: (0.0, 0.0) };
        let at = Place { space: lens(self, styled, (0.0, 0.0)), plane: None }; // E148-M3
        let holds = self.holds(styled);
        self.reach(styled, [true, holds.0, holds.1], at, toward, &mut to);
        // The end padding comes after what flows in it (E207-M4: also in a box that does
        // not scroll).
        if !matches!(self.kind, BoxKind::InlineBox | BoxKind::TextRun | BoxKind::LineBox) {
            for c in &self.children {
                self.flows_to(c, styled, far, &mut to);
                if c.kind == BoxKind::LineBox {
                    let boxes = c.children.iter().filter(|c| c.kind == BoxKind::InlineBlock);
                    boxes.for_each(|c| self.flows_to(c, styled, far, &mut to));
                }
            }
        }
        let over = ends(pad, far);
        (to.0 - over.0 + pad.width, to.1 - over.1 + pad.height)
    }

    /// Grow `to` to the end of `c`, which flows in the box, with its margin and the padding
    /// of the box after that; from where it was before `position: relative` (E207-M4).
    fn flows_to(&self, c: &LayoutBox, styled: &StyledTree, far: [bool; 2], to: &mut (f32, f32)) {
        let Some(s) = c.style(styled).filter(|_| c.seen_to.is_none()) else { return };
        let float = s.float != starfish_style::Float::None;
        if matches!(s.position, starfish_style::Position::Absolute | starfish_style::Position::Fixed) {
            return;
        }
        let (mut m, p) = (c.dimensions.margin_box(), self.dimensions.padding);
        let content = self.dimensions.content;
        if let Some(s) = c.own_style(styled).filter(|_| c.kind != BoxKind::LineBox) {
            // A block that is too wide has the margin it asks for there.
            let margin = c.dimensions.margin;
            // (E208-M2: at the end of its lines, which go down in a vertical box.)
            let down = self.own_style(styled).is_some_and(|s| s.writing_mode.is_vertical());
            let (end, used) = match (down, far[usize::from(down)]) {
                (false, false) => (&s.margin_right, margin.right),
                (false, true) => (&s.margin_left, margin.left),
                (true, false) => (&s.margin_bottom, margin.bottom),
                (true, true) => (&s.margin_top, margin.top),
            };
            let asked = block::resolve_or_zero(end, if down { content.height } else { content.width }) - used;
            if c.kind == BoxKind::BlockContainer && asked > 0.0 {
                let (size, at) = if down { (&mut m.height, &mut m.y) } else { (&mut m.width, &mut m.x) };
                *size += asked;
                *at -= if far[usize::from(down)] { asked } else { 0.0 };
            }
            // Only a scroll container scrolls to margins, though negative ones count.
            if !self.overflow(styled).scrolls() {
                let (b, x, y) = (c.dimensions.border_box(), m.x, m.y);
                let right = (b.x + b.width).min(x + m.width);
                let bottom = (b.y + b.height).min(y + m.height);
                (m.x, m.y) = (b.x.max(x), b.y.max(y));
                (m.width, m.height) = ((right - m.x).max(0.0), (bottom - m.y).max(0.0));
            }
            let (x, y) = block::relative_offset(s, content.width, c.cb_height, c.cb_rtl);
            (m.x, m.y) = (m.x - c.stuck.0 - x, m.y - c.stuck.1 - y);
        }
        if m.width > 0.0 || m.height > 0.0 {
            let end = ends(m, far);
            let after = |i: usize| match [far[i], i == 0] {
                _ if float => 0.0,
                [false, true] => p.right,
                [false, false] => p.bottom,
                [true, true] => p.left,
                [true, false] => p.top,
            };
            to.0 = to.0.max(end.0 + after(0));
            to.1 = to.1.max(end.1 + after(1));
        }
    }

    /// E207-M3: whether `position: sticky` moved it.
    pub fn is_stuck(&self) -> bool {
        self.stuck != (0.0, 0.0)
    }

    /// E207-M4: whether it is the box of a table.
    pub fn is_table(&self, styled: &StyledTree) -> bool {
        self.own_style(styled).is_some_and(|s| matches!(s.display, Display::Table | Display::InlineTable))
    }

    /// E207-M1: whether what is in the box starts at the right, and at the bottom, so that
    /// it scrolls from 0 to the left, and up.
    fn scrolls_back(&self, styled: &StyledTree) -> [bool; 2] {
        self.own_style(styled).map_or([false; 2], |s| grid::Axes::of_content(s).far)
    }

    /// E207-M1: the least and the greatest scroll offset on each axis.
    pub fn scroll_range(&self, styled: &StyledTree) -> [(f32, f32); 2] {
        self.range(styled, false)
    }

    /// See `extent`.
    pub(crate) fn range(&self, styled: &StyledTree, flat: bool) -> [(f32, f32); 2] {
        let (pad, (w, h)) = (self.dimensions.padding_box(), self.extent(styled, flat));
        let far = self.scrolls_back(styled);
        let open = self.overflow(styled).axes();
        let axis = |over: f32, far: bool| if far { (0.0 - over.max(0.0), 0.0) } else { (0.0, over.max(0.0)) };
        let over = [w - pad.width, h - pad.height];
        std::array::from_fn(|i| axis(if open[i] { over[i] } else { 0.0 }, far[i]))
    }

    /// E108-M4: the size of the page this root box lays out, at least the
    /// window `min`: what the window scrolls over.
    pub fn page_extent(&self, styled: &StyledTree, min: (f32, f32)) -> (f32, f32) {
        let margin = self.dimensions.margin_box();
        let mut to = (min.0, min.1.max(margin.y + margin.height));
        // The root's own `overflow` is the window's.
        self.reach(styled, [true, true, false], Place::default(), Toward::default(), &mut to);
        to
    }

    /// E108-M7: whether the box is the containing block of the absolutely
    /// positioned ones in it, and of the fixed ones.
    pub fn holds(&self, styled: &StyledTree) -> (bool, bool) {
        if matches!(self.kind, BoxKind::LineBox | BoxKind::AnonymousBlock | BoxKind::TextRun) {
            return (false, false);
        }
        self.own_style(styled).map_or((false, false), |s| {
            let fixed = self.kind != BoxKind::InlineBox && s.holds_fixed();
            (fixed || s.position != starfish_style::Position::Static, fixed)
        })
    }

    /// Grow `to` to the `ends` of everything in the box that it
    /// would scroll to; `moves`: whether it scrolls what is in the flow here, the absolutely
    /// positioned and the fixed boxes (E226-M2: those leave a scroll container that is not
    /// their containing block). E142-M2: `at`: the
    /// place of what is in the box, seen from the scroll container.
    fn reach(
        &self,
        styled: &StyledTree,
        moves: [bool; 3],
        at: Place,
        toward: Toward,
        to: &mut (f32, f32),
    ) {
        let Toward { far, from, flat, .. } = toward;
        for c in &self.children {
            let mut toward = toward;
            // A line, a text or an anonymous box borrows its element's style.
            let own = !matches!(c.kind, BoxKind::LineBox | BoxKind::AnonymousBlock | BoxKind::TextRun);
            let style = c.style(styled).filter(|_| own);
            let mine = match style.map(|s| s.position) {
                Some(starfish_style::Position::Fixed) => moves[2],
                Some(starfish_style::Position::Absolute) => moves[1],
                _ => moves[0],
            };
            // E108-M6: a stuck box overflows from where it was (Chrome).
            let (sx, sy) = (if far[0] { -c.stuck.0 } else { c.stuck.0 }, if far[1] { -c.stuck.1 } else { c.stuck.1 });
            let at = if flat { at } else { at.of(c, styled, None) };
            let m = at.map();
            if let Some(s) = style.filter(|s| flat && s.position == starfish_style::Position::Relative) {
                let (x, y) = block::relative_offset(s, self.dimensions.content.width, c.cb_height, c.cb_rtl);
                toward.off = (toward.off.0 + x, toward.off.1 + y);
            }
            let seen_at = |r: Rect| m.map_or(Rect { x: r.x - toward.off.0, y: r.y - toward.off.1, ..r }, |m| m.rect(r));
            let mut b = seen_at(c.dimensions.border_box());
            if let Some(y) = c.seen_to {
                b.height = b.height.min(y - b.y);
                if b.height < 0.0 { (b.width, b.height) = (0.0, 0.0); } // E218-M2
            }
            // An empty box overflows nothing, nor does one that cannot be scrolled to
            // (E207-M4: on either axis).
            let end = ends(b, far);
            let past = |size: f32, end: f32, from: f32| end > from || size <= 0.0 && end == from;
            if mine && (b.width > 0.0 || b.height > 0.0) && past(b.width, end.0, from.0) && past(b.height, end.1, from.1) {
                *to = (to.0.max(end.0 - sx), to.1.max(end.1 - sy));
            }
            let overflow = if own { c.overflow(styled) } else { Overflows::VISIBLE };
            // E142-M1: what overflows a box with layout containment is only seen.
            let whole = c.seen_to.is_none_or(|y| y == f32::NEG_INFINITY);
            let (holds, inner) = (c.holds(styled), mine && !overflow.scrolls());
            let moves = [inner, if holds.0 { inner } else { moves[1] }, if holds.1 { inner } else { moves[2] }];
            if moves != [false; 3] && !c.contained(styled).0 && whole {
                let mut inner = (to.0 + sx, to.1 + sy);
                c.reach(styled, moves, if flat { at } else { at.inside(c, styled) }, toward, &mut inner);
                let edge = ends(seen_at(c.clip_edge(styled)), far);
                // E142-M1: what is clipped is scrolled to as far as it is seen.
                let seen = |o, inner: f32, to: f32, edge: f32| match o {
                    Overflow::Clip => to.max(inner.min(edge)),
                    _ => inner,
                };
                to.0 = seen(overflow.x, inner.0, to.0 + sx, edge.0) - sx;
                to.1 = seen(overflow.y, inner.1, to.1 + sy, edge.1) - sy;
            }
        }
    }

    /// Pre-order walk over this box and its descendants.
    pub fn walk(&self, f: &mut dyn FnMut(&LayoutBox)) {
        f(self);
        for child in &self.children {
            child.walk(f);
        }
    }
}

/// E207-M4: where a box scrolls to: whether to the left and up, and from where, as `ends`
/// has it.
#[derive(Clone, Copy, Default)]
struct Toward {
    far: [bool; 2],
    from: (f32, f32),
    /// See `LayoutBox::extent`; how far what is there was moved.
    flat: bool,
    off: (f32, f32),
}

/// E207-M1: the right and the bottom of `r`; the left and the top, counted that way, on an
/// axis that is `far`.
fn ends(r: Rect, far: [bool; 2]) -> (f32, f32) {
    (if far[0] { -r.x } else { r.x + r.width }, if far[1] { -r.y } else { r.y + r.height })
}

/// First element child of the document root (typically `<html>`).
fn root_element(doc: &Document) -> Option<NodeId> {
    let mut cur = doc.first_child(doc.root());
    while let Some(id) = cur {
        if matches!(doc.kind(id), NodeKind::Element(_)) {
            return Some(id);
        }
        cur = doc.next_sibling(id);
    }
    None
}

/// Build the box tree and lay it out against a viewport of the given width. The
/// viewport is the initial containing block: content origin `(0, 0)`, content
/// width `viewport_width`, height growing with content. Returns the root
/// `LayoutBox` (a `BlockContainer` for the root element).
pub fn layout(
    doc: &Document,
    styled: &StyledTree,
    viewport_width: f32,
    measurer: &dyn TextMeasurer,
    images: &dyn ImageSource,
) -> LayoutBox {
    let Some(root_el) = root_element(doc) else {
        return LayoutBox::new(BoxKind::BlockContainer, BoxStyleRef::Anonymous(doc.root()));
    };

    let principal = principal_styles(doc, styled, root_el);
    let styled = principal.as_ref().unwrap_or(styled);
    // E15-M2: thread the render viewport so responsive `<img>` source selection
    // (srcset/sizes/`<picture>`) resolves against it inside `build_box_tree`.
    let vp = styled.viewport(viewport_width);
    let root = build_box_tree(doc, styled, root_el, vp, images);
    lay_out(root, doc, styled, viewport_width, measurer, images, None, Default::default()).0
}

/// The `<body>` of the root element `html`, if neither is contained: what it has for the
/// page is the window's.
fn window_body(doc: &Document, styled: &StyledTree, html: NodeId) -> Option<NodeId> {
    let contained = |n| {
        styled.get(n).is_none_or(|s: &ComputedStyle| {
            s.contains() || s.display == starfish_style::Display::None
        })
    };
    let body = doc.children(html).into_iter().find(|&n| doc.tag_name(n) == Some("body"));
    body.filter(|&n| !contained(html) && !contained(n))
}

/// E208-M2: the principal writing mode is the `<body>`'s (CSS Writing Modes 4 §8).
fn principal_styles(doc: &Document, styled: &StyledTree, html: NodeId) -> Option<StyledTree> {
    let lines = window_body(doc, styled, html).and_then(|body| styled.with_lines_of(html, body));
    // E221-M2
    lines.as_ref().unwrap_or(styled).with_stretched(doc).or(lines)
}

/// E103-M3: the layout of `root`, a tree `build_box_tree` made (the part of
/// [`layout`] after box building). E103-M4: `prev` is the layout of the frame
/// before and the elements whose boxes must be laid out again; the boxes no
/// damage reaches are taken from it (`block::layout_block_children`).
#[allow(clippy::too_many_arguments)]
fn lay_out(
    mut root: LayoutBox,
    doc: &Document,
    styled: &StyledTree,
    viewport_width: f32,
    measurer: &dyn TextMeasurer,
    images: &dyn ImageSource,
    prev: Option<(LayoutBox, std::collections::HashSet<NodeId>, &[NodeId])>,
    measures: cache::Measures,
) -> (LayoutBox, cache::Measures) {
    let vp = styled.viewport(viewport_width);
    // E92-M2: the initial containing block is as high as the viewport `vh`
    // resolves against, so `html { height: 100% }` is `100vh`.
    boxtree::missing_images(&mut root, doc, styled, images); // E160-M1
    root.cb_height = Some(vp.height);
    // Whose `overflow` is the window's (CSS Overflow 3 §3.3): that box
    // does not scroll, and its margins meet those in it (E212-M4).
    let html = root.style.node();
    root.window = Some(html);
    if let Some(n) = window_body(doc, styled, html) {
        let body = root.children.iter_mut().find(|c| c.style == BoxStyleRef::Node(n));
        body.into_iter().for_each(|c| c.window = Some(html));
    }

    let initial_cb = Dimensions {
        content: Rect {
            x: 0.0,
            y: 0.0,
            width: viewport_width,
            height: 0.0,
        },
        ..Dimensions::default()
    };

    // E12-M1: one cache shared across this whole layout() pass (stack-local).
    let mut cache = LayoutCache {
        viewport: (viewport_width, vp.height),
        page: Some(styled),
        vertical: styled.has(|s| s.writing_mode.is_vertical()),
        measures: measures.into(),
        trims: styled.has(|s| s.margin_trim != Default::default()), // E220-M2
        ..Default::default()
    };
    if cache.trims {
        margins::trim(&mut root, styled, doc);
    }
    if let Some((prev, damaged, nodes)) = prev {
        // E103-M4
        let mut dirty = std::collections::HashSet::new();
        // E146-M7: and to every changed node: layout reads the document for what no box
        // says, the options of a select or a `colspan`.
        for &n in damaged.iter().chain(nodes) {
            let mut cur = Some(n);
            while let Some(c) = cur.filter(|&c| dirty.insert(c)) {
                cur = doc.composed_parent(c);
            }
        }
        cache.reuse = Some(cache::Reuse {
            damaged,
            dirty,
            sync: std::cell::Cell::new(true),
            pending: std::cell::RefCell::new(Some((&root as *const LayoutBox, prev))),
        });
    }
    let mut floats = FloatContext::default();
    // E208-M2: lines down the page are as long as the window is high, and the first of
    // `vertical-rl` is at its right.
    // shortcut: a page wider than that starts at its left end; upgrade when the window
    // can be scrolled to the left of where it starts.
    let (def_h, right) = {
        let s = boxtree::style_of(styled, &root);
        let edge = |l: &Length| block::resolve_or_zero(l, viewport_width);
        let edges = edge(&s.margin_top) + edge(&s.margin_bottom) + edge(&s.padding_top)
            + edge(&s.padding_bottom) + s.border_top_width + s.border_bottom_width;
        let fills = s.writing_mode.is_vertical() && s.height == Length::Auto;
        let right = viewport_width - edge(&s.margin_right);
        (fills.then(|| (vp.height - edges).max(0.0)), s.writing_mode.from_right().then_some(right))
    };
    block::layout_block_sized(
        &mut root,
        initial_cb,
        None,
        None,
        def_h,
        styled,
        doc,
        measurer,
        images,
        &mut floats,
        &cache,
    );
    if let Some(right) = right {
        let at = root.dimensions.border_box();
        inline::translate_box(&mut root, (right - at.x - at.width).max(0.0), 0.0);
    }
    let anchors = anchor::Anchors::new(&root, styled, doc); // E227-M2

    // Phase 2 (§4.2): position abs/fixed boxes against their containing block.
    // E94-M6: a fixed box's containing block is the viewport (`vh` high), not
    // the document, so its percentage height / top / bottom resolve against it.
    // E95-M4: so is an abs box's with no positioned ancestor (the initial
    // containing block, CSS 2.1 §10.1).
    let icb = Rect {
        x: 0.0,
        y: 0.0,
        width: viewport_width,
        height: vp.height,
    };
    let axes = grid::Axes::of(&boxtree::style_of(styled, &root));
    let absolutes = block::Absolutes { viewport: icb, styled, doc, m: measurer, images, cache: &cache, anchors };
    absolutes.run(&mut root, (icb, axes));
    root.anchors = absolutes.anchors.state();
    fn drop_sources(b: &mut LayoutBox) {
        b.source = None;
        b.children.iter_mut().for_each(drop_sources);
    }
    drop_sources(&mut root); // E108-M4
    if styled.has(|s| s.decoration_inset() != [0.0; 2]) {
        deco::insets(&mut root, styled, doc);
    }
    (root, cache.measures.into_inner())
}

/// Convenience wrapper using [`DefaultMeasurer`] and no images.
/// E103-M1: what changed since a layout was made, for [`relayout`].
#[derive(Clone, Copy, Debug)]
pub struct LayoutDamage<'a> {
    /// The DOM nodes that changed (`Document::changed_since`): their boxes,
    /// and their parents' child lists, are stale.
    pub nodes: &'a [NodeId],
    /// The elements whose computed style changed, with how (never `None`);
    /// a changed `::before` / `::after` / `::marker` style is a `Rebuild` of
    /// its element.
    pub styles: &'a [(NodeId, starfish_style::RestyleDamage)],
}

/// E108-M4: the size of the page `root` lays out, at least the window `min`.
/// `overflow: hidden` on the root, or on the body when the root has none, is
/// the window's: what is outside the root box is not scrolled to.
pub fn page_extent(root: &LayoutBox, styled: &StyledTree, doc: &Document, min: (f32, f32)) -> (f32, f32) {
    let html = root.style.node();
    let body = doc.children(html).into_iter().find(|&n| doc.tag_name(n) == Some("body"));
    let overflow = [Some(html), body].into_iter().flatten().filter_map(|n| styled.get(n));
    // E142-M5: not the body's when there is containment.
    let kept = |n: NodeId| styled.get(n).is_some_and(|s| s.contains());
    let kept = kept(html) || body.is_some_and(kept);
    let overflow = overflow.take(if kept { 1 } else { 2 });
    let overflow = overflow.map(|s| s.overflow).find(|o| !o.visible());
    let cut = |o| matches!(o, starfish_style::Overflow::Hidden | starfish_style::Overflow::Clip);
    let to = root.page_extent(styled, min);
    (
        if overflow.is_some_and(|o| cut(o.x)) { min.0 } else { to.0 },
        if overflow.is_some_and(|o| cut(o.y)) { min.1.max(root.dimensions().margin_box().height) } else { to.1 },
    )
}

/// E146-M3: what to list in [`LayoutDamage::nodes`] for `n`, which was `old`
/// (`None`: created since). A new `class` or `style` is in the damage of the
/// styles alone, and where only the child list changed a child stands for it, so
/// the boxes beside it stay.
pub fn damaged_node(doc: &Document, n: NodeId, old: Option<&starfish_dom::Node>) -> Option<NodeId> {
    let Some(old) = old else { return Some(n) };
    let now = doc.node(n);
    let ([parent, first, last, prev, next], links) = (old.links(), now.links());
    let same = match (&old.kind, &now.kind) {
        (NodeKind::Element(a), NodeKind::Element(b)) => {
            let read = |a: &&starfish_dom::Attr| {
                !matches!(&*a.name, "class" | "id" | "style" | "title")
                    && !a.name.starts_with("data-")
                    && !a.name.starts_with("aria-")
            };
            a.name == b.name
                && a.state == b.state
                && a.attrs.iter().filter(read).eq(b.attrs.iter().filter(read))
        }
        (a, b) => a == b,
    };
    if !same || (parent, prev, next) != (links[0], links[3], links[4]) {
        return Some(n);
    }
    ((first, last) != (links[1], links[2])).then(|| links[1].unwrap_or(n))
}

/// E103-M1: whether [`relayout`] makes use of `prev` / `damage`. While
/// false a caller need not work the damage out (a style comparison of the
/// whole tree). E103-M3: `relayout` uses them, but saves 0.3 ms on the
/// Wikipedia copy where `StyledTree::damage_since` costs 6 ms, so this stays
/// false until E103-M2 hands the damage over for free
/// (`docs/design/E103-M3.md`). E103-M4: partial layout saves about 4 ms
/// there (5.9 → 1.6 ms) and nothing on a page that is one table or one flex
/// container — still less than the 6 ms (`docs/design/E103-M4.md`).
/// E103-M6: on — `restyle_mutation` hands the damage over.
pub const INCREMENTAL: bool = true;

/// E103-M1: [`layout`], given the tree an earlier call returned for the same
/// viewport width and what changed since. The result must equal what
/// `layout` returns for the current document and styles — `prev` only makes
/// it cheaper. With no `damage` (the change is not known) it is `layout`.
/// E103-M3: otherwise the root it returns keeps its box tree as it was
/// before layout, and the next call builds again only the blocks holding
/// the damage (`boxtree::patch_box_tree`). E103-M4: layout then runs on the
/// boxes that hold damage and on those it moves; the others are taken from
/// `prev` (`docs/design/E103-M4.md`). The caller passes a `prev` only when
/// `measurer` answers as it did for it (the same fonts).
pub fn relayout(
    prev: Option<LayoutBox>,
    damage: Option<LayoutDamage<'_>>,
    doc: &Document,
    styled: &StyledTree,
    viewport_width: f32,
    measurer: &dyn TextMeasurer,
    images: &dyn ImageSource,
) -> LayoutBox {
    let (Some(damage), Some(root_el)) = (damage, root_element(doc)) else {
        return layout(doc, styled, viewport_width, measurer, images);
    };
    let principal = principal_styles(doc, styled, root_el);
    let styled = principal.as_ref().unwrap_or(styled);
    let vp = styled.viewport(viewport_width);
    let asked = cache::AskedImages { inner: images, asked: Default::default() };
    let mut prev = prev;
    prev.iter_mut().for_each(unpin); // E108-M8
    let kept = prev
        .as_mut()
        .and_then(|p| p.unlaid.take())
        .filter(|k| k.width == viewport_width && !k.asked_images)
        .and_then(|mut k| {
            let built =
                boxtree::patch_box_tree(&mut k.root, damage, doc, styled, root_el, vp, &asked)?;
            Some((k, built))
        });
    // E103-M4: the frame before is laid out again only where the damage is
    // (and where that moves things), while the images are what they were.
    let reflow = |d: &&(NodeId, starfish_style::RestyleDamage)| {
        d.1 >= starfish_style::RestyleDamage::Reflow
    };
    let seen = cache::SeenImages { inner: images, seen: Default::default() };
    let mut measures = cache::Measures::default();
    let (tree, from) = match kept {
        Some((k, (mut damaged, reshaped))) => {
            // E108-M4: an image with another size now damages the elements
            // that show it.
            let resized = |(src, was): (&String, &cache::Answer)| {
                (cache::answer(images, src) != *was).then(|| src.clone())
            };
            let resized: std::collections::HashSet<String> = k.images.iter().filter_map(resized).collect();
            damaged.extend(damage.styles.iter().filter(reflow).map(|d| d.0));
            if !resized.is_empty() {
                k.root.walk(&mut |b| {
                    if b.text.as_ref().is_some_and(|src| resized.contains(src)) {
                        damaged.insert(b.style.node());
                    }
                });
            }
            let mut known = k.images;
            known.retain(|src, _| !resized.contains(src));
            seen.seen.replace(known);
            // What was measured stands for an element with no change inside.
            let mut touched = std::collections::HashSet::new();
            for &n in damaged.iter().chain(damage.nodes) {
                let mut cur = Some(n);
                while let Some(c) = cur.filter(|&c| touched.insert(c)) {
                    cur = doc.composed_parent(c);
                }
            }
            touched.extend(reshaped);
            // A list marker and the triangle of a `<details>` have its style
            // and are in a box further in.
            let styles = damage.styles.iter().map(|d| d.0);
            let mut marked: Vec<_> = styles
                .filter(|&n| boxtree::is_list_item(styled, n) || doc.tag_name(n) == Some("details"))
                .collect();
            while let Some(n) = marked.pop() {
                touched.insert(n);
                marked.extend(doc.composed_children(n));
            }
            measures = k.measures;
            measures.retain(|key, _| !key.subgrid && !touched.contains(&key.node));
            // shortcut: widths no longer in use stay (a box animating its
            // width adds some each frame) until there are far too many; note
            // which were used if such a page measures everything again often.
            if measures.len() > 1000 + 8 * doc.node_count() as usize {
                measures.clear();
            }
            (k.root, prev.map(|p| (p, damaged)))
        }
        None => (build_box_tree(doc, styled, root_el, vp, &asked), None),
    };
    let (mut root, measures) = match from {
        // Nothing to lay out again. (E227-M5: a box may go with what is scrolled.)
        Some((prev, damaged)) if damaged.is_empty() && damage.nodes.is_empty() && !prev.follows_scroll() => (prev, measures),
        // shortcut: the whole kept tree is cloned and the clones of the
        // boxes taken from `prev` are dropped (the clone alone is 0.3 ms of
        // a 1.6 ms partial layout on the Wikipedia copy); upgrade by cloning
        // a block when it is laid out.
        from => {
            let from = from.map(|(prev, damaged)| (prev, damaged, damage.nodes));
            lay_out(tree.clone(), doc, styled, viewport_width, measurer, &seen, from, measures)
        }
    };
    if check_incremental() {
        let full = layout(doc, styled, viewport_width, measurer, images);
        if let Some(d) = first_difference(&root, &full) {
            panic!("STARFISH_CHECK_INCREMENTAL: relayout != layout: {d}");
        }
    }
    root.unlaid = Some(Box::new(cache::Unlaid {
        root: tree,
        width: viewport_width,
        asked_images: asked.asked.get(),
        images: seen.seen.into_inner(), // E103-M4
        measures,
    }));
    root
}

/// Whether `STARFISH_CHECK_INCREMENTAL` is set: every incremental step also
/// computes the full result and panics when they differ.
pub fn check_incremental() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("STARFISH_CHECK_INCREMENTAL").is_some())
}

/// E103-M3: the first box (pre-order) in which two layouts differ — kind,
/// style ref, text, dimensions, the other layout results, child count — as
/// `path: a != b`; `None` when they are equal.
pub fn first_difference(a: &LayoutBox, b: &LayoutBox) -> Option<String> {
    fn own(b: &LayoutBox) -> String {
        format!(
            "{:?} {:?} {:?} {:?} {:?} {:?} {:?} {:?} {:?} {:?} {:?} {:?} {} children",
            b.kind,
            b.style,
            b.text,
            b.dimensions,
            (&b.subgrid_cols, &b.subgrid_rows, &b.grid_tracks),
            b.initial_letter_scale,
            b.replaced_block,
            b.first_line,
            b.split_edges,
            b.oof_on_line,
            b.cb_height,
            (b.deco_trail, b.deco_trail_boxes, b.deco_lead, b.deco_span, b.deco_start, b.space, b.mark_gap, b.deco_blank),
            b.children.len(),
        )
    }
    fn walk(a: &LayoutBox, b: &LayoutBox, path: &mut Vec<usize>) -> Option<String> {
        let (x, y) = (own(a), own(b));
        if x != y {
            return Some(format!("box {path:?}: {x} != {y}"));
        }
        a.children.iter().zip(&b.children).enumerate().find_map(|(i, (ca, cb))| {
            path.push(i);
            let d = walk(ca, cb, path);
            path.pop();
            d
        })
    }
    walk(a, b, &mut Vec::new())
}

pub fn layout_default(doc: &Document, styled: &StyledTree, viewport_width: f32) -> LayoutBox {
    layout(doc, styled, viewport_width, &DefaultMeasurer, &NoImages)
}

#[cfg(test)]
mod tests {
    use super::*;
    use starfish_css::parse_stylesheet;
    use starfish_html::parse;
    use starfish_style::style_tree;

    /// Fixed-width measurer: each char advances `per` px regardless of font.
    /// Makes wrap assertions exact.
    pub(crate) struct FixedMeasurer {
        pub(crate) per: f32,
    }
    impl TextMeasurer for FixedMeasurer {
        fn measure(&self, text: &str, _font: &FontQuery) -> f32 {
            text.chars().count() as f32 * self.per
        }
    }

    pub(crate) fn build(html: &str, css: &str) -> (Document, StyledTree) {
        let doc = parse(html);
        let sheet = parse_stylesheet(css);
        let tree = style_tree(&doc, &[sheet]);
        (doc, tree)
    }

    fn find(doc: &Document, tag: &str) -> NodeId {
        let mut stack = vec![doc.root()];
        while let Some(n) = stack.pop() {
            if doc.tag_name(n) == Some(tag) {
                return n;
            }
            for c in doc.children(n) {
                stack.push(c);
            }
        }
        panic!("no <{tag}>");
    }

    /// Find the first layout box whose style ref is `id` (pre-order, excluding
    /// LineBox wrappers which borrow the container's style ref).
    pub(crate) fn box_for(b: &LayoutBox, id: NodeId) -> Option<&LayoutBox> {
        if b.style.node() == id && b.kind != BoxKind::LineBox {
            return Some(b);
        }
        for c in &b.children {
            if let Some(found) = box_for(c, id) {
                return Some(found);
            }
        }
        None
    }

    /// E138-M8: scrollbars are overlays, so `scrollbar-gutter` reserves nothing.
    #[test]
    fn scrollbar_gutter_reserves_nothing() {
        for gutter in ["auto", "stable", "stable both-edges"] {
            let css =
                format!(".c {{ overflow: scroll; width: 200px; scrollbar-gutter: {gutter} }}");
            let (doc, t) = build("<div class=c><p>x</p></div>", &css);
            let root = layout(&doc, &t, 800.0, &DefaultMeasurer, &NoImages);
            let child = box_for(&root, find(&doc, "p")).unwrap();
            assert_eq!(child.dimensions.content.width, 200.0, "{gutter}");
        }
    }

    // --- E31-M3: subgrid ---

    #[test]
    fn subgrid_adopts_parent_columns() {
        // Parent: three 100px columns. The subgrid child spans columns 1-2 and
        // lays its own items on those two 100px tracks (not its own auto cols).
        let (doc, t) = build(
            "<div class=p><div class=s><div>a</div><div>b</div></div></div>",
            ".p { display: grid; grid-template-columns: 100px 100px 100px; width: 300px } \
             .s { display: grid; grid-template-columns: subgrid; grid-column: 1 / 3 }",
        );
        let root = layout(&doc, &t, 300.0, &DefaultMeasurer, &NoImages);
        let parent = box_for(&root, find(&doc, "div")).unwrap();
        let sub = &parent.children[0];
        let xs: Vec<f32> = sub.children.iter().map(|c| c.dimensions.content.x).collect();
        assert_eq!(xs.len(), 2);
        // the two items sit on adjacent 100px parent tracks.
        assert_eq!(xs[1] - xs[0], 100.0);
    }

    // --- E31-M1: containment ---

    #[test]
    fn content_visibility_hidden_collapses_height() {
        let (doc, t) = build(
            "<div><p>line one</p><p>line two</p></div>",
            "div { content-visibility: hidden }",
        );
        let root = layout(&doc, &t, 200.0, &DefaultMeasurer, &NoImages);
        let div = box_for(&root, find(&doc, "div")).unwrap();
        assert_eq!(div.dimensions.content.height, 0.0);
        assert!(div.children.is_empty());
    }

    #[test]
    fn contain_size_collapses_auto_height() {
        let (doc, t) = build("<div><p>tall content here</p></div>", "div { contain: size }");
        let root = layout(&doc, &t, 200.0, &DefaultMeasurer, &NoImages);
        let div = box_for(&root, find(&doc, "div")).unwrap();
        assert_eq!(div.dimensions.content.height, 0.0);
    }

    // --- §9.1 block stacking ---

    #[test]
    fn two_divs_stack_y() {
        // No margins to keep arithmetic clean.
        let (doc, t) = build(
            "<html><body><div id='a'>x</div><div id='b'>y</div></body></html>",
            "body{margin:0} div{margin:0}",
        );
        let root = layout(&doc, &t, 800.0, &DefaultMeasurer, &NoImages);
        let a = box_for(&root, find_id(&doc, "a")).unwrap();
        let b = box_for(&root, find_id(&doc, "b")).unwrap();
        assert_eq!(
            b.dimensions.content.y,
            a.dimensions.margin_box().y + a.dimensions.margin_box().height
        );
    }

    #[test]
    fn stacking_collapses_margins() {
        let (doc, t) = build(
            "<html><body><div id='a'>x</div><div id='b'>y</div></body></html>",
            "body{margin:0} div{margin:10px 0}",
        );
        let root = layout(&doc, &t, 800.0, &DefaultMeasurer, &NoImages);
        let a = box_for(&root, find_id(&doc, "a")).unwrap();
        let b = box_for(&root, find_id(&doc, "b")).unwrap();
        let expected = a.dimensions.margin_box().y + a.dimensions.margin_box().height;
        assert_eq!(b.dimensions.content.y, expected);
    }

    #[test]
    fn nested_child_offset_by_parent_padding() {
        let (doc, t) = build(
            "<html><body><div id='outer'><div id='inner'>x</div></div></body></html>",
            "body{margin:0} #outer{margin:0;padding:20px;border:0} #inner{margin:0}",
        );
        let root = layout(&doc, &t, 800.0, &DefaultMeasurer, &NoImages);
        let outer = box_for(&root, find_id(&doc, "outer")).unwrap();
        let inner = box_for(&root, find_id(&doc, "inner")).unwrap();
        // outer's own content origin is pushed in by its padding (body x=0).
        assert_eq!(outer.dimensions.content.x, 20.0);
        assert_eq!(outer.dimensions.content.y, 20.0);
        // inner (no margin/border/padding) sits at outer's content origin,
        // i.e. offset from outer's border-box by outer's padding-left/top.
        assert_eq!(inner.dimensions.content.x, outer.dimensions.content.x);
        assert_eq!(inner.dimensions.content.y, outer.dimensions.content.y);
        assert_eq!(
            inner.dimensions.content.x,
            outer.dimensions.border_box().x + outer.dimensions.padding.left
        );
    }

    // --- §9.2 width ---

    #[test]
    fn auto_width_fills_minus_body_margin() {
        let (doc, t) = build(
            "<html><body><div id='a'>x</div></body></html>",
            "div{margin:0}",
        );
        let root = layout(&doc, &t, 800.0, &DefaultMeasurer, &NoImages);
        // body has UA margin 8px each side.
        let body = box_for(&root, find(&doc, "body")).unwrap();
        assert_eq!(body.dimensions.content.width, 800.0 - 16.0);
        let a = box_for(&root, find_id(&doc, "a")).unwrap();
        assert_eq!(a.dimensions.content.width, 800.0 - 16.0);
    }

    #[test]
    fn percent_width() {
        let (doc, t) = build(
            "<html><body><div id='a'>x</div></body></html>",
            "body{margin:0} #a{width:50%;margin:0}",
        );
        let root = layout(&doc, &t, 800.0, &DefaultMeasurer, &NoImages);
        let a = box_for(&root, find_id(&doc, "a")).unwrap();
        assert_eq!(a.dimensions.content.width, 400.0);
    }

    #[test]
    fn calc_width_resolves_against_cb() {
        // body content width = 200 (viewport 200, no margin). #a width
        // calc(100% - 20px) → 200 - 20 = 180 (E13-M2).
        let (doc, t) = build(
            "<html><body><div id='a'>x</div></body></html>",
            "body{margin:0} #a{width:calc(100% - 20px);margin:0}",
        );
        let root = layout(&doc, &t, 200.0, &DefaultMeasurer, &NoImages);
        let a = box_for(&root, find_id(&doc, "a")).unwrap();
        assert_eq!(a.dimensions.content.width, 180.0);
    }

    #[test]
    fn clamp_width_resolves_against_cb() {
        // #a width clamp(200px, 50%, 600px) against the body content width
        // (= viewport, no margin): 300 → 200 (min), 1000 → 500 (50%),
        // 2000 → 600 (max) (E24-M1).
        for (vw, expected) in [(300.0, 200.0), (1000.0, 500.0), (2000.0, 600.0)] {
            let (doc, t) = build(
                "<html><body><div id='a'>x</div></body></html>",
                "body{margin:0} #a{width:clamp(200px, 50%, 600px);margin:0}",
            );
            let root = layout(&doc, &t, vw, &DefaultMeasurer, &NoImages);
            let a = box_for(&root, find_id(&doc, "a")).unwrap();
            assert_eq!(a.dimensions.content.width, expected, "viewport {vw}");
        }
    }

    #[test]
    fn fixed_width_padding_border_right_margin_absorbs() {
        let (doc, t) = build(
            "<html><body><div id='a'>x</div></body></html>",
            "body{margin:0} #a{width:200px;padding:10px;border:5px solid black;margin:0}",
        );
        let root = layout(&doc, &t, 800.0, &DefaultMeasurer, &NoImages);
        let a = box_for(&root, find_id(&doc, "a")).unwrap();
        assert_eq!(a.dimensions.content.width, 200.0);
        assert_eq!(a.dimensions.padding.left, 10.0);
        assert_eq!(a.dimensions.border.left, 5.0);
        // right margin absorbs underflow = 800 - (200+20+10) = 570
        assert_eq!(a.dimensions.margin.right, 570.0);
        assert_eq!(a.dimensions.margin.left, 0.0);
    }

    #[test]
    fn auto_margin_centers() {
        let (doc, t) = build(
            "<html><body><div id='a'>x</div></body></html>",
            "body{margin:0;width:300px} #a{width:100px;margin:0 auto}",
        );
        let root = layout(&doc, &t, 300.0, &DefaultMeasurer, &NoImages);
        let a = box_for(&root, find_id(&doc, "a")).unwrap();
        assert_eq!(a.dimensions.content.width, 100.0);
        assert_eq!(a.dimensions.margin.left, 100.0);
        assert_eq!(a.dimensions.margin.right, 100.0);
    }

    // --- §9.3 height ---

    #[test]
    fn auto_height_sums_children() {
        let (doc, t) = build(
            "<html><body id='bd'><div id='a'>x</div><div id='b'>y</div></body></html>",
            "body{margin:0} div{margin:0;height:50px}",
        );
        let root = layout(&doc, &t, 800.0, &DefaultMeasurer, &NoImages);
        let bd = box_for(&root, find_id(&doc, "bd")).unwrap();
        assert_eq!(bd.dimensions.content.height, 100.0);
    }

    #[test]
    fn explicit_height_overrides() {
        let (doc, t) = build(
            "<html><body><div id='a'>x</div></body></html>",
            "body{margin:0} #a{height:120px;margin:0}",
        );
        let root = layout(&doc, &t, 800.0, &DefaultMeasurer, &NoImages);
        let a = box_for(&root, find_id(&doc, "a")).unwrap();
        assert_eq!(a.dimensions.content.height, 120.0);
    }

    // --- §9.4 box generation / anonymous block ---

    #[test]
    fn mixed_children_wrap_anonymous() {
        let (doc, t) = build(
            "<html><body><div id='d'><p>a</p>text<p>b</p></div></body></html>",
            "",
        );
        let root = layout(&doc, &t, 800.0, &DefaultMeasurer, &NoImages);
        let d = box_for(&root, find_id(&doc, "d")).unwrap();
        let kinds: Vec<BoxKind> = d.children.iter().map(|c| c.kind).collect();
        assert_eq!(
            kinds,
            vec![
                BoxKind::BlockContainer,
                BoxKind::AnonymousBlock,
                BoxKind::BlockContainer
            ]
        );
        // anonymous block wraps a TextRun (flowed into a LineBox after layout)
        let anon = &d.children[1];
        assert_eq!(anon.children[0].kind, BoxKind::LineBox);
    }

    #[test]
    fn all_inline_no_anonymous() {
        let (doc, t) = build(
            "<html><body><div id='d'><span>a</span> <span>b</span></div></body></html>",
            "",
        );
        let root = layout(&doc, &t, 800.0, &DefaultMeasurer, &NoImages);
        let d = box_for(&root, find_id(&doc, "d")).unwrap();
        // div ran inline layout → its children are LineBoxes, no AnonymousBlock.
        assert!(d.children.iter().all(|c| c.kind == BoxKind::LineBox));
        assert!(!d.children.is_empty());
    }

    #[test]
    fn display_none_removed() {
        let (doc, t) = build(
            "<html><body><div id='d'><p class='hidden'>x</p><p id='y'>y</p></div></body></html>",
            ".hidden{display:none}",
        );
        let root = layout(&doc, &t, 800.0, &DefaultMeasurer, &NoImages);
        let d = box_for(&root, find_id(&doc, "d")).unwrap();
        // only one block child (the visible <p>)
        let blocks: Vec<&LayoutBox> = d
            .children
            .iter()
            .filter(|c| c.kind == BoxKind::BlockContainer)
            .collect();
        assert_eq!(blocks.len(), 1);
        assert_eq!(blocks[0].style.node(), find_id(&doc, "y"));
    }

    // E63-M1: <template> content is inert (UA display:none) → neither the
    // template nor its <p> produce a box; only the following <p> renders.
    #[test]
    fn template_content_not_rendered() {
        let (doc, t) = build(
            "<html><body><template><p id='x'>x</p></template><p id='y'>y</p></body></html>",
            "",
        );
        let root = layout(&doc, &t, 800.0, &DefaultMeasurer, &NoImages);
        assert!(box_for(&root, find(&doc, "template")).is_none());
        // E112-M3: the template's content is out of the tree.
        assert!(doc.children(find(&doc, "template")).is_empty());
        assert!(box_for(&root, find_id(&doc, "y")).is_some());
    }

    #[test]
    fn whitespace_only_between_blocks_dropped() {
        let (doc, t) = build(
            "<html><body><div id='d'><p>a</p>   <p>b</p></div></body></html>",
            "",
        );
        let root = layout(&doc, &t, 800.0, &DefaultMeasurer, &NoImages);
        let d = box_for(&root, find_id(&doc, "d")).unwrap();
        // no anonymous block: only the two <p> blocks.
        let kinds: Vec<BoxKind> = d.children.iter().map(|c| c.kind).collect();
        assert_eq!(
            kinds,
            vec![BoxKind::BlockContainer, BoxKind::BlockContainer]
        );
    }

    // --- §9.5 inline wrapping ---

    #[test]
    fn wraps_into_three_lines() {
        // 7 words, each 3 chars; per-char 10px → word=30, space=10.
        // avail width chosen so 3 words fit: 30+10+30+10+30 = 110, +10+30 = 150 > 120.
        let (doc, t) = build(
            "<html><body><p id='p'>aaa bbb ccc ddd eee fff ggg</p></body></html>",
            "body{margin:0} p{margin:0;font-size:10px}",
        );
        let m = FixedMeasurer { per: 10.0 };
        let root = layout(&doc, &t, 120.0, &m, &NoImages);
        let p = box_for(&root, find_id(&doc, "p")).unwrap();
        let lines: Vec<&LayoutBox> = p
            .children
            .iter()
            .filter(|c| c.kind == BoxKind::LineBox)
            .collect();
        assert_eq!(lines.len(), 3);
        assert_eq!(lines[0].children.len(), 3);
        assert_eq!(lines[1].children.len(), 3);
        assert_eq!(lines[2].children.len(), 1);
        // fragment x positions on the first line: 0, 40, 80 (relative to p.x=0)
        assert_eq!(lines[0].children[0].dimensions.content.x, 0.0);
        assert_eq!(lines[0].children[1].dimensions.content.x, 40.0);
        assert_eq!(lines[0].children[2].dimensions.content.x, 80.0);
    }

    #[test]
    fn text_wrap_mode_nowrap_suppresses_wrapping() {
        // Same content as wraps_into_three_lines, but text-wrap-mode:nowrap keeps
        // it on a single (overflowing) line (E67-M3).
        let html = "<html><body><p id='p'>aaa bbb ccc ddd eee fff ggg</p></body></html>";
        let m = FixedMeasurer { per: 10.0 };
        let (doc, t) = build(
            html,
            "body{margin:0} p{margin:0;font-size:10px;text-wrap-mode:nowrap}",
        );
        let root = layout(&doc, &t, 120.0, &m, &NoImages);
        let p = box_for(&root, find_id(&doc, "p")).unwrap();
        let lines: Vec<&LayoutBox> = p
            .children
            .iter()
            .filter(|c| c.kind == BoxKind::LineBox)
            .collect();
        assert_eq!(lines.len(), 1, "nowrap keeps a single line");
        assert_eq!(lines[0].children.len(), 7, "all 7 words on one line");
    }

    // --- E88-M3: inline box decorations ---

    /// The x of the first `TextRun` fragment with text `t` (at any depth).
    fn run_x(b: &LayoutBox, t: &str) -> f32 {
        let mut x = None;
        b.walk(&mut |k| {
            if x.is_none() && k.kind == BoxKind::TextRun && k.text.as_deref() == Some(t) {
                x = Some(k.dimensions.content.x);
            }
        });
        x.unwrap_or_else(|| panic!("no run {t:?}"))
    }

    #[test]
    fn inline_box_fragment_per_line_and_padding_takes_space() {
        // per-char 10px, space 10, font 10px (content area 8+2 = 10, line 12).
        // Line 1: aa 0..20, start edge 20..25 (4px padding + 1px border), bb at
        // 35, cc at 65..85; dd overflows 100 → line 2: dd 0..20, end edge
        // 20..25, ee at 35 (30 without the span's right padding + border).
        let (doc, t) = build(
            "<html><body><p id='p'>aa <span id='s'>bb cc dd</span> ee</p></body></html>",
            "body{margin:0} p{margin:0;font-size:10px} \
             #s{padding:0 4px;border:1px solid red;background:#ff0}",
        );
        let root = layout(&doc, &t, 100.0, &FixedMeasurer { per: 10.0 }, &NoImages);
        let p = box_for(&root, find_id(&doc, "p")).unwrap();
        assert_eq!(p.children.len(), 2);
        let s = find_id(&doc, "s");
        let frag = |line: &LayoutBox| -> LayoutBox {
            let f = line.children.iter().find(|c| c.kind == BoxKind::InlineBox);
            let f = f.expect("inline box fragment").clone();
            assert_eq!(f.style.node(), s);
            f
        };
        let words = |f: &LayoutBox| -> Vec<String> {
            f.children.iter().filter_map(|c| c.text.clone()).collect()
        };
        let rect = |x: f32, y: f32, width: f32, height: f32| Rect {
            x,
            y,
            width,
            height,
        };
        // First fragment: left padding + border only (slice), around bb cc.
        let f1 = frag(&p.children[0]);
        assert_eq!(words(&f1), ["bb", "cc"]);
        assert_eq!(f1.dimensions.border_box(), rect(30.0, 0.0, 55.0, 12.0));
        // Last fragment: right padding + border only, around dd.
        let f2 = frag(&p.children[1]);
        assert_eq!(words(&f2), ["dd"]);
        assert_eq!(f2.dimensions.border_box(), rect(0.0, 12.0, 25.0, 12.0));
        // The right padding + border shift the next word; line height unchanged.
        assert_eq!(run_x(p, "ee"), 35.0);
        assert_eq!(p.children[1].dimensions.content.y, 12.0);
    }

    #[test]
    fn inline_box_edges_survive_relayout_in_table_cell() {
        // A table cell is laid out twice (measure, then final): the second pass
        // re-collects the first pass's lines. Edges keep their 4px, a missing
        // space stays missing, and the end edge counts in the cell's width (no
        // wrap of `#t`'s end edge onto a second line).
        let (doc, t) = build(
            "<html><body><table><tr><td id='c'>(<span id='s'>bb</span>) cc \
             <span id='t'>dd</span></td></tr></table></body></html>",
            "body{margin:0} table{border-spacing:0} td{padding:0;font-size:10px} \
             span{padding:0 4px;background:#ff0}",
        );
        let root = layout(&doc, &t, 400.0, &FixedMeasurer { per: 10.0 }, &NoImages);
        let c = box_for(&root, find_id(&doc, "c")).unwrap();
        assert_eq!(c.children.len(), 1, "one line");
        let x0 = run_x(c, "(");
        assert_eq!(run_x(c, "bb") - x0, 14.0);
        assert_eq!(run_x(c, ")") - x0, 38.0);
        assert_eq!(run_x(c, "cc") - x0, 58.0);
        assert_eq!(run_x(c, "dd") - x0, 92.0);
        let last = c.children[0].children.last().unwrap();
        assert_eq!(last.kind, BoxKind::InlineBox);
        let bb = last.dimensions.border_box();
        assert_eq!(bb.x + bb.width - x0, 116.0);
    }

    #[test]
    fn inline_box_fragment_keeps_text_overflow_ellipsis() {
        // The ellipsis cuts the flat line first; the <mark> fragment then wraps
        // the cut run "bb" (limit 60 - 10 for "…", the run starts at 30).
        // E116-M3: the run keeps its width (so does <mark>); the ellipsis is
        // the paragraph's text after it.
        let (doc, t) = build(
            "<html><body><p id='p'>aa <mark>bbbbbbbbbb</mark></p></body></html>",
            "body{margin:0} p{margin:0;width:60px;white-space:nowrap;overflow:hidden;\
             text-overflow:ellipsis}",
        );
        let root = layout(&doc, &t, 400.0, &FixedMeasurer { per: 10.0 }, &NoImages);
        let p = box_for(&root, find_id(&doc, "p")).unwrap();
        let mark = p.children[0].children.iter().find(|k| k.kind == BoxKind::InlineBox).unwrap();
        assert_eq!(mark.children[0].text.as_deref(), Some("bb"));
        assert_eq!(mark.dimensions.content.x, 30.0);
        assert_eq!(mark.dimensions.content.width, 100.0);
        let line = &p.children[0].children;
        let ell = line.iter().find(|k| k.text.as_deref() == Some("\u{2026}")).unwrap();
        assert_eq!((ell.style.node(), ell.dimensions.content.x), (find_id(&doc, "p"), 50.0));
    }

    // --- E67-M1: text-wrap: balance ---

    /// Count the LineBox children directly under `p`, and the number of fragment
    /// children on the first line.
    fn balance_lines(p: &LayoutBox) -> Vec<usize> {
        p.children
            .iter()
            .filter(|c| c.kind == BoxKind::LineBox)
            .map(|lb| lb.children.len())
            .collect()
    }

    #[test]
    fn text_wrap_balance_evens_lines() {
        // per=10: "aa"=20, "ggggg"=50, space=10. Container width 110.
        // Greedy: line0 = the four "aa" (20+10+20+10+20+10+20 = 110, exact fit),
        // then "ggggg" wraps → [4 words][1 word] = 2 lines, first line 110px wide.
        let html = "<html><body><p id='p'>aa aa aa aa ggggg</p></body></html>";
        let m = FixedMeasurer { per: 10.0 };

        let (doc_g, t_g) = build(html, "body{margin:0} p{margin:0;font-size:10px}");
        let root_g = layout(&doc_g, &t_g, 110.0, &m, &NoImages);
        let p_g = box_for(&root_g, find_id(&doc_g, "p")).unwrap();
        let greedy = balance_lines(p_g);
        assert_eq!(greedy, vec![4, 1], "greedy packs the first line full");

        let (doc_b, t_b) = build(
            html,
            "body{margin:0} p{margin:0;font-size:10px;text-wrap:balance}",
        );
        let root_b = layout(&doc_b, &t_b, 110.0, &m, &NoImages);
        let p_b = box_for(&root_b, find_id(&doc_b, "p")).unwrap();
        let balanced = balance_lines(p_b);
        // Same line count, but the first line is shorter (3 words, not 4) → the
        // two lines are more even (80px + 80px instead of 110px + 50px).
        assert_eq!(balanced.len(), greedy.len(), "balance keeps the line count");
        assert!(
            balanced[0] < greedy[0],
            "balanced first line has fewer words than greedy ({balanced:?} vs {greedy:?})"
        );
        assert_eq!(balanced, vec![3, 2]);
    }

    #[test]
    fn text_wrap_balance_aligns_in_the_whole_width() {
        // E134-M6: both lines are 80 wide, in 110.
        let (doc, t) = build(
            "<html><body><p id='p'>aa aa aa aa ggggg</p></body></html>",
            "body{margin:0} p{margin:0;font-size:10px;text-wrap:balance;text-align:right}",
        );
        let root = layout(&doc, &t, 110.0, &FixedMeasurer { per: 10.0 }, &NoImages);
        let p = box_for(&root, find_id(&doc, "p")).unwrap();
        let starts: Vec<f32> =
            p.children.iter().map(|l| l.children[0].dimensions.content.x).collect();
        assert_eq!(starts, [30.0, 30.0]);
    }

    #[test]
    fn text_wrap_wrap_is_unchanged_default() {
        // The same content+width with the default `text-wrap: wrap` must produce
        // the exact greedy break — balance never leaks into the default path.
        let html = "<html><body><p id='p'>aa aa aa aa ggggg</p></body></html>";
        let m = FixedMeasurer { per: 10.0 };
        let (doc, t) = build(
            html,
            "body{margin:0} p{margin:0;font-size:10px;text-wrap:wrap}",
        );
        let root = layout(&doc, &t, 110.0, &m, &NoImages);
        let p = box_for(&root, find_id(&doc, "p")).unwrap();
        assert_eq!(balance_lines(p), vec![4, 1]);
    }

    #[test]
    fn text_wrap_balance_single_line_unchanged() {
        // A block that fits on one line (L == 1) is not balanced — no re-break,
        // the single greedy line is kept verbatim.
        let html = "<html><body><p id='p'>aa bb cc</p></body></html>";
        let m = FixedMeasurer { per: 10.0 };
        let (doc, t) = build(
            html,
            "body{margin:0} p{margin:0;font-size:10px;text-wrap:balance}",
        );
        // width 200 easily fits "aa bb cc" (20+10+20+10+20 = 80) on one line.
        let root = layout(&doc, &t, 200.0, &m, &NoImages);
        let p = box_for(&root, find_id(&doc, "p")).unwrap();
        let lines = balance_lines(p);
        assert_eq!(lines, vec![3]);
        // first fragment still starts at x=0 (no width-shrink applied).
        let lb = p
            .children
            .iter()
            .find(|c| c.kind == BoxKind::LineBox)
            .unwrap();
        assert_eq!(lb.children[0].dimensions.content.x, 0.0);
    }

    // --- E67-M2: text-wrap: pretty ---

    #[test]
    fn text_wrap_pretty_fixes_orphan() {
        // per=10. Words: six "aa" (20px each) + a short "x" (10px). At width 90
        // greedy fills two complete lines of three "aa" (30*3-10 = 80 each), leaving
        // "x" alone on a third line. Pretty must pull a word down so the last line
        // carries >= 2 words, keeping the same total line count (3).
        let html = "<html><body><p id='p'>aa aa aa aa aa aa x</p></body></html>";
        let m = FixedMeasurer { per: 10.0 };

        let (doc_g, t_g) = build(html, "body{margin:0} p{margin:0;font-size:10px}");
        let root_g = layout(&doc_g, &t_g, 90.0, &m, &NoImages);
        let p_g = box_for(&root_g, find_id(&doc_g, "p")).unwrap();
        let greedy = balance_lines(p_g);
        assert_eq!(
            *greedy.last().unwrap(),
            1,
            "greedy leaves a lone word on the last line ({greedy:?})"
        );

        let (doc_p, t_p) = build(
            html,
            "body{margin:0} p{margin:0;font-size:10px;text-wrap:pretty}",
        );
        let root_p = layout(&doc_p, &t_p, 90.0, &m, &NoImages);
        let p_p = box_for(&root_p, find_id(&doc_p, "p")).unwrap();
        let pretty = balance_lines(p_p);
        assert_eq!(pretty.len(), greedy.len(), "pretty keeps the line count");
        assert!(
            *pretty.last().unwrap() >= 2,
            "pretty's last line carries >= 2 words ({pretty:?})"
        );
    }

    #[test]
    fn text_wrap_pretty_no_orphan_is_identical_to_wrap() {
        // The same content+width where greedy's last line already has >= 2 words →
        // pretty is a no-op and produces the exact same per-line content as wrap.
        let html = "<html><body><p id='p'>aa aa aa aa ggggg hh</p></body></html>";
        let m = FixedMeasurer { per: 10.0 };

        let (doc_w, t_w) = build(
            html,
            "body{margin:0} p{margin:0;font-size:10px;text-wrap:wrap}",
        );
        let root_w = layout(&doc_w, &t_w, 110.0, &m, &NoImages);
        let p_w = box_for(&root_w, find_id(&doc_w, "p")).unwrap();
        let wrap = balance_lines(p_w);
        assert!(*wrap.last().unwrap() >= 2, "precondition: no orphan ({wrap:?})");

        let (doc_p, t_p) = build(
            html,
            "body{margin:0} p{margin:0;font-size:10px;text-wrap:pretty}",
        );
        let root_p = layout(&doc_p, &t_p, 110.0, &m, &NoImages);
        let p_p = box_for(&root_p, find_id(&doc_p, "p")).unwrap();
        let pretty = balance_lines(p_p);
        assert_eq!(pretty, wrap, "pretty without an orphan == wrap");
    }

    #[test]
    fn line_height_normal_and_px() {
        let (doc, t) = build(
            "<html><body><p id='p'>hi</p></body></html>",
            "body{margin:0} p{margin:0;font-size:20px}",
        );
        let root = layout(&doc, &t, 800.0, &DefaultMeasurer, &NoImages);
        let p = box_for(&root, find_id(&doc, "p")).unwrap();
        let line = p
            .children
            .iter()
            .find(|c| c.kind == BoxKind::LineBox)
            .unwrap();
        assert_eq!(line.dimensions.content.height, 24.0); // 1.2 * 20

        let (doc2, t2) = build(
            "<html><body><p id='p'>hi</p></body></html>",
            "body{margin:0} p{margin:0;font-size:20px;line-height:30px}",
        );
        let root2 = layout(&doc2, &t2, 800.0, &DefaultMeasurer, &NoImages);
        let p2 = box_for(&root2, find_id(&doc2, "p")).unwrap();
        let line2 = p2
            .children
            .iter()
            .find(|c| c.kind == BoxKind::LineBox)
            .unwrap();
        assert_eq!(line2.dimensions.content.height, 30.0);
    }

    #[test]
    fn overlong_word_on_own_line() {
        let (doc, t) = build(
            "<html><body><p id='p'>aaaaaaaaaa bbb</p></body></html>",
            "body{margin:0} p{margin:0;font-size:10px}",
        );
        // 10-char word = 100px > avail 50; goes alone, overflowing.
        let m = FixedMeasurer { per: 10.0 };
        let root = layout(&doc, &t, 50.0, &m, &NoImages);
        let p = box_for(&root, find_id(&doc, "p")).unwrap();
        let lines: Vec<&LayoutBox> = p
            .children
            .iter()
            .filter(|c| c.kind == BoxKind::LineBox)
            .collect();
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0].children[0].dimensions.content.width, 100.0);
    }

    #[test]
    fn word_break_break_all_splits_word() {
        // 10-char word, avail 50, font 10px → each line holds 5 chars max.
        let (doc, t) = build(
            "<html><body><p id='p'>aaaaaaaaaa</p></body></html>",
            "body{margin:0} p{margin:0;font-size:10px;word-break:break-all}",
        );
        let m = FixedMeasurer { per: 10.0 };
        let root = layout(&doc, &t, 50.0, &m, &NoImages);
        let p = box_for(&root, find_id(&doc, "p")).unwrap();
        let lines: Vec<&LayoutBox> = p
            .children
            .iter()
            .filter(|c| c.kind == BoxKind::LineBox)
            .collect();
        assert_eq!(lines.len(), 2);
        for line in &lines {
            for frag in &line.children {
                assert!(frag.dimensions.content.width <= 50.0);
            }
        }
    }

    #[test]
    fn overflow_wrap_break_word_breaks_overlong() {
        // 10-char word alone = 100px > avail 50 → emergency break across lines.
        let (doc, t) = build(
            "<html><body><p id='p'>aaaaaaaaaa</p></body></html>",
            "body{margin:0} p{margin:0;font-size:10px;overflow-wrap:break-word}",
        );
        let m = FixedMeasurer { per: 10.0 };
        let root = layout(&doc, &t, 50.0, &m, &NoImages);
        let p = box_for(&root, find_id(&doc, "p")).unwrap();
        let lines: Vec<&LayoutBox> = p
            .children
            .iter()
            .filter(|c| c.kind == BoxKind::LineBox)
            .collect();
        assert!(lines.len() >= 2);
        for line in &lines {
            for frag in &line.children {
                assert!(frag.dimensions.content.width <= 50.0);
            }
        }
    }

    #[test]
    fn overflow_wrap_anywhere_span_breaks_where_it_starts() {
        // E108-M6: "1234" cannot break, but the line may break before the span.
        let (doc, t) = build(
            "<html><body><p id='p'>1234<span>56</span></p></body></html>",
            "body{margin:0} p{margin:0;width:30px} span{overflow-wrap:anywhere}",
        );
        let root = layout(&doc, &t, 400.0, &FixedMeasurer { per: 10.0 }, &NoImages);
        let p = box_for(&root, find_id(&doc, "p")).unwrap();
        assert_eq!(p.children.iter().filter(|c| c.kind == BoxKind::LineBox).count(), 2);
    }

    /// E118-M2: preserved spaces hang at the end of a line and end a line of
    /// their own at its start when the word after them does not fit.
    #[test]
    fn pre_wrap_spaces_hang() {
        let lines = |text: &str| {
            let (doc, t) = build(
                &format!("<html><body><p id='p'>{text}</p></body></html>"),
                "body{margin:0} p{margin:0;width:20px;white-space:pre-wrap}",
            );
            let root = layout(&doc, &t, 400.0, &FixedMeasurer { per: 10.0 }, &NoImages);
            let p = box_for(&root, find_id(&doc, "p")).unwrap();
            p.children.iter().filter(|c| c.kind == BoxKind::LineBox).count()
        };
        assert_eq!(lines(" XX"), 2);
        assert_eq!(lines("   X"), 2);
        assert_eq!(lines("XX   "), 1);
        assert_eq!(lines("XX   XX"), 2);
    }

    // --- E88-M2: CJK line breaking ---

    /// Lay out `<p id='p'>text</p>` in a `width`-px viewport and return each
    /// line's fragments as `(text, x, width)`.
    fn cjk_lines(
        text: &str,
        css: &str,
        width: f32,
        m: &dyn TextMeasurer,
    ) -> Vec<Vec<(String, f32, f32)>> {
        let (doc, t) = build(
            &format!("<html><body><p id='p'>{text}</p></body></html>"),
            css,
        );
        let root = layout(&doc, &t, width, m, &NoImages);
        let p = box_for(&root, find_id(&doc, "p")).unwrap();
        p.children
            .iter()
            .filter(|c| c.kind == BoxKind::LineBox)
            .map(|l| {
                l.children
                    .iter()
                    .map(|f| {
                        (
                            f.text.clone().unwrap_or_default(),
                            f.dimensions.content.x,
                            f.dimensions.content.width,
                        )
                    })
                    .collect()
            })
            .collect()
    }

    fn line_text(line: &[(String, f32, f32)]) -> String {
        line.iter().map(|f| f.0.as_str()).collect()
    }

    #[test]
    fn spaces_that_a_line_gets() {
        // E237: each fragment with where it starts, letters 10 wide, the font 16.
        let m = FixedMeasurer { per: 10.0 };
        let at = |text: &str, css: &str, w: f32| -> Vec<(String, f32)> {
            let css = format!("body{{margin:0}} p{{margin:0;{css}}}");
            cjk_lines(text, &css, w, &m).into_iter().flatten().map(|f| (f.0, f.1)).collect()
        };
        let s = |l: &[(&str, f32)]| l.iter().map(|f| (f.0.to_string(), f.1)).collect::<Vec<_>>();
        assert_eq!(at("\u{56FD}ab", "text-autospace:normal", 99.0), s(&[("\u{56FD}", 0.0), ("ab", 12.0)]));
        assert_eq!(at("\u{56FD}ab", "text-autospace:normal", 20.0), s(&[("\u{56FD}", 0.0), ("ab", 0.0)]));
        assert_eq!(at("a<wbr>b<wbr>", "word-space-transform:space", 99.0)[..2], s(&[("a", 0.0), ("b", 20.0)]));
        assert_eq!(at("(a", "hanging-punctuation:first", 99.0), s(&[("(a", -10.0)]));
        assert_eq!(at("aa bb, cc", "hanging-punctuation:allow-end", 50.0), s(&[("aa", 0.0), ("bb,", 30.0), ("cc", 0.0)]));
        let wide = "text-align-last:justify;text-justify:";
        assert_eq!(at("abc", &format!("{wide}inter-character"), 50.0), s(&[("a", 0.0), ("b", 20.0), ("c", 40.0)]));
        assert_eq!(at("\u{56FD}\u{56FD}", &format!("{wide}auto"), 50.0), s(&[("\u{56FD}", 0.0), ("\u{56FD}", 40.0)]));
        assert_eq!(at("a b", &format!("{wide}none"), 50.0), s(&[("a", 10.0), ("b", 30.0)]));
        assert_eq!(at("aaa<br>a", "text-group-align:end", 50.0), s(&[("aaa", 20.0), ("a", 20.0)]));
    }

    /// E118-M3: the ideographic space breaks after only; `line-break:
    /// anywhere` breaks between any two letters.
    #[test]
    fn ideographic_space_and_line_break_anywhere() {
        let m = FixedMeasurer { per: 10.0 };
        let texts = |text: &str, css: &str, w: f32| -> Vec<String> {
            let css = format!("body{{margin:0}} p{{margin:0;{css}}}");
            cjk_lines(text, &css, w, &m).iter().map(|l| line_text(l)).collect()
        };
        assert_eq!(texts("X\u{3000}XX\u{3000}X", "", 40.0), ["X\u{3000}XX\u{3000}", "X"]);
        assert_eq!(texts("abcde", "line-break:anywhere", 20.0), ["ab", "cd", "e"]);
    }

    #[test]
    fn e212_lines_beside_shapes() {
        fn lines(b: &LayoutBox, out: &mut Vec<Rect>) {
            if b.kind == BoxKind::TextRun && !b.children.iter().any(|c| c.kind == BoxKind::TextRun) {
                out.push(b.dimensions.content);
            }
            b.children.iter().for_each(|c| lines(c, out));
        }
        let text = |shape: &str, text: &str, css: &str| -> Vec<Rect> {
            let float = format!("<i style='float:left;width:100px;height:100px;shape-outside:{shape}'></i>");
            let (doc, t) = build(
                &format!("<html><body><p>{float}{text}</p></body></html>"),
                &format!("body{{margin:0}} p{{margin:0;font-size:10px;line-height:20px;{css}}}"),
            );
            let mut out = Vec::new();
            lines(&layout(&doc, &t, 160.0, &FixedMeasurer { per: 10.0 }, &NoImages), &mut out);
            out
        };
        let tri = "polygon(0 0, 100% 0, 0 100%)";
        let xs: Vec<f32> = text(tri, "xxxxxx xxxxxxx xxxxxxxx xxxxxxxxxx", "").iter().map(|r| r.x.round()).collect();
        assert_eq!(xs, [100.0, 80.0, 60.0, 40.0]);
        // One that does not fit beside it goes down as far as it has to, not below the float.
        assert_eq!(text(tri, "xxxxxxxxxxxx", "")[0].y.floor(), 60.0 + 5.0);
        // Shapes stay as they are on the page when the lines go down it.
        assert_eq!(text("inset(0 0 60px 0)", "xx", "writing-mode:vertical-lr;height:120px")[0].y, 40.0);
        // M4: the window scrolls instead of the body, whose margin meets that of `p`.
        let (doc, t) = build("<html><body><p id='p'>x</p></body></html>", "body{margin:8px;overflow:hidden} p{margin:16px 0}");
        let root = layout(&doc, &t, 160.0, &FixedMeasurer { per: 10.0 }, &NoImages);
        assert_eq!(box_for(&root, find_id(&doc, "p")).unwrap().dimensions.content.y, 16.0);
    }

    /// E211: where lines end, by `white-space`, `overflow-wrap` and what is written.
    #[test]
    fn e211_lines() {
        let m = FixedMeasurer { per: 10.0 };
        let lines = |text: &str, css: &str, w: f32| {
            cjk_lines(text, &format!("body{{margin:0}} p{{margin:0;{css}}}"), w, &m)
        };
        let texts = |text: &str, css: &str, w: f32| -> Vec<String> {
            lines(text, css, w).iter().map(|l| line_text(l)).collect()
        };
        // M3: a zero width space and `<wbr>` part a word; a word joiner holds an image.
        assert_eq!(texts("XX<wbr>XX", "", 20.0), ["XX\u{200B}", "XX"]);
        // M4: the spaces of `break-spaces` take room, each may end a line, none is parted
        // from the word before it.
        assert_eq!(texts("XX   XX", "white-space:break-spaces", 40.0), ["XX  ", " XX"]);
        assert_eq!(texts("X XX X", "white-space:break-spaces;overflow-wrap:anywhere", 40.0), ["X ", "XX X"]);
        // M5: other spaces hang, so they move nothing.
        let right = lines("XX\u{2003}XX", "text-align:right", 40.0);
        assert_eq!((right.len(), right[0][0].1), (2, 20.0));
        // M8: a word breaks only when it fits on no line, over all it is stuck to.
        assert_eq!(texts("a XX<b>XX</b>", "overflow-wrap:anywhere", 50.0), ["a", "XXXX"]);
        assert_eq!(texts("a XX<b>XXXX</b>", "overflow-wrap:anywhere", 50.0), ["a", "XXXXX", "X"]);
        assert_eq!(texts("12345<b>67890</b>", "", 80.0), ["1234567890"]);
        // ... not inside of what is one letter.
        assert_eq!(texts("e\u{301}e\u{301}", "overflow-wrap:anywhere", 20.0), ["e\u{301}", "e\u{301}"]);
        // M9: no space between two wide characters.
        assert_eq!(texts("文\n文 a\nb", "", 400.0)[0], "文文ab");
        assert_eq!(lines("文\n文", "", 400.0)[0][1].1, 10.0);
        // M2, M8: the last line, and the lines that are indented.
        let xs = |css: &str| lines("aa bb<br>cc dd", css, 100.0).iter().map(|l| l[1].1).collect::<Vec<_>>();
        assert_eq!(xs("text-align:justify"), [30.0, 30.0]);
        assert_eq!(xs("text-align:justify;text-align-last:justify"), [80.0, 80.0]);
        assert_eq!(xs("text-align-last:right"), [80.0, 80.0]);
        assert_eq!(xs("text-indent:10px"), [40.0, 30.0]);
        assert_eq!(xs("text-indent:10px each-line"), [40.0, 40.0]);
        assert_eq!(xs("text-indent:10px hanging"), [30.0, 40.0]);
    }

    /// E118-M4: `break-all` of an inline box splits its words, not before
    /// `.` nor around a no-break space; a space alone in a span separates words.
    #[test]
    fn break_all_rules_and_a_space_in_a_span() {
        let m = FixedMeasurer { per: 10.0 };
        let lines = |text: &str, css: &str, w: f32| {
            let css = format!("body{{margin:0}} p{{margin:0;{css}}}");
            cjk_lines(text, &css, w, &m)
        };
        let texts = |text: &str, css: &str, w: f32| -> Vec<String> {
            lines(text, css, w).iter().map(|l| line_text(l)).collect()
        };
        let all = "<span style='word-break:break-all'>bbbbbb</span>";
        assert_eq!(texts(&format!("aaaa{all}"), "", 60.0), ["aaaabb", "bbbb"]);
        assert_eq!(texts("XXX...", "word-break:break-all", 40.0), ["XX", "X..."]);
        assert_eq!(texts("XXXX\u{A0}XXXX", "word-break:break-all", 40.0)[..2], ["XXX", "X\u{A0}XX"]);
        let spaced = lines("XXX<span> </span>X", "", 60.0);
        assert_eq!(spaced.len(), 1);
        assert_eq!(spaced[0].last().unwrap().1, 40.0);
    }

    /// E118-M5: an inline box's own `line-break: loose` lets `％` start a
    /// line; otherwise it stays with what it follows.
    #[test]
    fn line_break_strictness_per_box() {
        let m = FixedMeasurer { per: 10.0 };
        let texts = |text: &str, w: f32| -> Vec<String> {
            let css = "body{margin:0} p{margin:0} .l{line-break:loose}";
            cjk_lines(text, css, w, &m).iter().map(|l| line_text(l)).collect()
        };
        // (E224-M2: in Chinese and Japanese only.)
        assert_eq!(texts("文文<span class=l lang=ja>％</span>", 20.0), ["文文", "％"]);
        assert_eq!(texts("文文<span class=l>％</span>", 20.0), ["文", "文％"]);
        assert_eq!(texts("文文％", 20.0), ["文", "文％"]);
    }

    /// E224: the classes of UAX #14, and what `line-break` and the language make of them.
    #[test]
    fn lines_break_by_the_unicode_classes() {
        let m = FixedMeasurer { per: 10.0 };
        let texts = |text: &str, css: &str| -> Vec<String> {
            let css = format!("body{{margin:0}} p{{margin:0;{css}}}");
            cjk_lines(text, &css, 30.0, &m).iter().map(|l| line_text(l)).collect()
        };
        // After a word divider, but not in a URL or a number.
        assert_eq!(texts("aa\u{5BE}bb", ""), ["aa\u{5BE}", "bb"]);
        assert_eq!(texts("aa\u{103D0}bb", ""), ["aa\u{103D0}", "bb"]);
        assert_eq!(texts("a/b?c=5%", ""), ["a/b?c=5%"]);
        // No bracket ends or starts a line.
        assert_eq!(texts("中中(文", ""), ["中中", "(文"]);
        assert_eq!(texts("中中\u{2774}文", ""), ["中中", "\u{2774}文"]);
        assert_eq!(texts("中中文}文", ""), ["中中", "文}文"]);
        // `strict`, `loose` and the language.
        assert_eq!(texts("文文文\u{FF67}", ""), ["文文文", "\u{FF67}"]);
        assert_eq!(texts("文文文\u{FF67}", "line-break:strict"), ["文文", "文\u{FF67}"]);
        assert_eq!(texts("文文文\u{2024}", "line-break:loose"), ["文文文", "\u{2024}"]);
        assert_eq!(texts("文文文〜", ""), ["文文", "文〜"]);
        assert_eq!(texts("<span lang=ja>文文文〜</span>", ""), ["文文文", "〜"]);
        assert_eq!(texts("<span lang=en-Hrkt>文文文〜</span>", ""), ["文文文", "〜"]);
        assert_eq!(texts("<span lang=ja-Latn>文文文〜</span>", ""), ["文文", "文〜"]);
        assert_eq!(texts("xx\\\\", "word-break:break-all"), ["xx", "\\\\"]);
    }

    #[test]
    fn cjk_sentence_wraps_without_spaces() {
        // 20px font → 10px per char + 2px letter-spacing = 12px; 120px box → 10
        // chars per line. The sentence has no spaces, yet wraps.
        let s = "该域名仅用于文档示例，无需获得许可。这并非一项服务，请勿将其用于测试和监控目的。";
        let lines = cjk_lines(
            s,
            "body{margin:0} p{margin:0;font-size:20px;letter-spacing:2px}",
            120.0,
            &DefaultMeasurer,
        );
        assert!(lines.len() >= 4, "{lines:?}");
        // Nothing inserted or lost; no line wider than the box; fragments abut
        // (zero-width break) and each line's width is the sum of its advances.
        assert_eq!(lines.iter().map(|l| line_text(l)).collect::<String>(), s);
        for l in &lines {
            let (first, last) = (&l[0], l.last().unwrap());
            assert!(last.1 + last.2 <= 120.0, "{l:?}");
            for w in l.windows(2) {
                assert_eq!(w[0].1 + w[0].2, w[1].1);
            }
            assert_eq!(
                last.1 + last.2 - first.1,
                line_text(l).chars().count() as f32 * 12.0
            );
            assert!(!line_text(l).starts_with(['。', '，']), "{l:?}");
        }
    }

    #[test]
    fn cjk_kinsoku_closing_and_opening_punctuation() {
        let m = FixedMeasurer { per: 10.0 };
        let css = "body{margin:0} p{margin:0;font-size:10px}";
        // 5 chars fit; `。` would start line 2 → `五` moves down with it.
        let lines = cjk_lines("一二三四五。六", css, 50.0, &m);
        let texts: Vec<String> = lines.iter().map(|l| line_text(l)).collect();
        assert_eq!(texts, ["一二三四", "五。六"]);
        // `「` would end line 1 → it moves down with `五`.
        let lines = cjk_lines("一二三四「五」", css, 50.0, &m);
        let texts: Vec<String> = lines.iter().map(|l| line_text(l)).collect();
        assert_eq!(texts, ["一二三四", "「五」"]);
        // E118-M5: small kana and the prolonged sound mark start no line
        // with `line-break: strict` only.
        let strict = "body{margin:0} p{margin:0;font-size:10px;line-break:strict}";
        let lines = cjk_lines("あいうえおっかきくーけ", strict, 50.0, &m);
        let texts: Vec<String> = lines.iter().map(|l| line_text(l)).collect();
        assert_eq!(texts, ["あいうえ", "おっかき", "くーけ"]);
        let lines = cjk_lines("あいうえおっかきくーけ", css, 50.0, &m);
        let texts: Vec<String> = lines.iter().map(|l| line_text(l)).collect();
        assert_eq!(texts, ["あいうえお", "っかきくー", "け"]);
        // E109-M4: `line-break: loose` lets them (and `々`, `・`) start one.
        let css = "body{margin:0} p{margin:0;font-size:10px;line-break:loose}";
        let lines = cjk_lines("あいうえおっかきくーけ々・", css, 50.0, &m);
        let texts: Vec<String> = lines.iter().map(|l| line_text(l)).collect();
        assert_eq!(texts, ["あいうえお", "っかきくー", "け々・"]);
    }

    #[test]
    fn cjk_mixed_scripts_break_between_scripts() {
        let m = FixedMeasurer { per: 10.0 };
        let css = "body{margin:0} p{margin:0;font-size:10px}";
        let lines = cjk_lines("abc中文def", css, 40.0, &m);
        let texts: Vec<String> = lines.iter().map(|l| line_text(l)).collect();
        assert_eq!(texts, ["abc中", "文def"]);
        // Latin-only text is untouched: one overflowing word on one line.
        let lines = cjk_lines("abcdefgh", css, 40.0, &m);
        assert_eq!(lines.len(), 1);
        assert_eq!(lines[0].len(), 1);
    }

    #[test]
    fn cjk_keep_all_wraps_korean_only_at_spaces() {
        let m = FixedMeasurer { per: 10.0 };
        let s = "안녕하세요 반갑습니다 세계";
        let lines = cjk_lines(
            s,
            "body{margin:0} p{margin:0;font-size:10px;word-break:keep-all}",
            80.0,
            &m,
        );
        let texts: Vec<String> = lines.iter().map(|l| line_text(l)).collect();
        assert_eq!(texts, ["안녕하세요", "반갑습니다세계"]);
        assert!(lines
            .iter()
            .flatten()
            .all(|f| ["안녕하세요", "반갑습니다", "세계"].contains(&f.0.as_str())));
        // E151-M11: and after U+3000 and closing punctuation. (E211-M8: where a word fits on
        // no line, elsewhere too.)
        let css = "body{margin:0} p{margin:0;font-size:10px;word-break:keep-all}";
        let lines = cjk_lines("審判　国会側が、証人「申請」する", css, 40.0, &m);
        let texts: Vec<String> = lines.iter().map(|l| line_text(l)).collect();
        assert_eq!(texts, ["審判　", "国会側", "が、証人", "「申請」", "する"]);
        // `normal` breaks Korean between syllables: line 1 fills to 80px.
        let lines = cjk_lines(s, "body{margin:0} p{margin:0;font-size:10px}", 80.0, &m);
        assert_eq!(line_text(&lines[0]), "안녕하세요반갑");
    }

    #[test]
    fn cjk_lines_right_aligned() {
        let m = FixedMeasurer { per: 10.0 };
        let lines = cjk_lines(
            "一二三四五六七八九十一二三",
            "body{margin:0} p{margin:0;font-size:10px;text-align:right}",
            45.0,
            &m,
        );
        assert_eq!(lines.len(), 4);
        for l in &lines {
            let last = l.last().unwrap();
            assert_eq!(last.1 + last.2, 45.0);
        }
    }

    #[test]
    fn tab_advances_to_tab_stop_in_pre() {
        // `a\tb` in `pre` with tab-size:4 → tab stop at 4*10 = 40px; `b` starts
        // at x=40. `a` occupies 0..10, then a filler 10..40, then `b` at 40.
        let (doc, t) = build(
            "<html><body><pre id='p'>a\tb</pre></body></html>",
            "body{margin:0} pre{margin:0;font-size:10px;tab-size:4;white-space:pre}",
        );
        let m = FixedMeasurer { per: 10.0 };
        let root = layout(&doc, &t, 500.0, &m, &NoImages);
        let p = box_for(&root, find_id(&doc, "p")).unwrap();
        let line = p
            .children
            .iter()
            .find(|c| c.kind == BoxKind::LineBox)
            .unwrap();
        // last fragment is `b`, placed at the tab stop x=40.
        let b = line
            .children
            .iter()
            .find(|f| f.text.as_deref() == Some("b"))
            .unwrap();
        assert_eq!(b.dimensions.content.x, 40.0);
    }

    #[test]
    fn second_line_y_below_first() {
        let (doc, t) = build(
            "<html><body><p id='p'>aaa bbb ccc</p></body></html>",
            "body{margin:0} p{margin:0;font-size:10px}",
        );
        let m = FixedMeasurer { per: 10.0 };
        // avail 40 → only 1 word per line (30 + 10 + 30 = 70 > 40)
        let root = layout(&doc, &t, 40.0, &m, &NoImages);
        let p = box_for(&root, find_id(&doc, "p")).unwrap();
        let lines: Vec<&LayoutBox> = p
            .children
            .iter()
            .filter(|c| c.kind == BoxKind::LineBox)
            .collect();
        assert_eq!(lines.len(), 3);
        let h0 = lines[0].dimensions.content.height;
        assert_eq!(
            lines[1].dimensions.content.y,
            lines[0].dimensions.content.y + h0
        );
    }

    #[test]
    fn text_align_center_offsets() {
        let (doc, t) = build(
            "<html><body><p id='p'>aaa</p></body></html>",
            "body{margin:0} p{margin:0;font-size:10px;text-align:center}",
        );
        let m = FixedMeasurer { per: 10.0 };
        // word width 30 in avail 100 → slack 70 → offset 35.
        let root = layout(&doc, &t, 100.0, &m, &NoImages);
        let p = box_for(&root, find_id(&doc, "p")).unwrap();
        let line = p
            .children
            .iter()
            .find(|c| c.kind == BoxKind::LineBox)
            .unwrap();
        assert_eq!(line.children[0].dimensions.content.x, 35.0);
    }

    #[test]
    fn justify_widens_gaps_on_non_last_line() {
        // 3-word wrap (same geometry as wraps_into_three_lines): word=30, space=10.
        // Line 0 = "aaa bbb ccc": natural x = 0, 40, 80 (right edge 110), l_avail=120
        // → slack 10 over 2 gaps → +5 / +10. Last fragment reaches 120 = l_avail.
        let (doc, t) = build(
            "<html><body><p id='p'>aaa bbb ccc ddd eee fff ggg</p></body></html>",
            "body{margin:0} p{margin:0;font-size:10px;text-align:justify}",
        );
        let m = FixedMeasurer { per: 10.0 };
        let root = layout(&doc, &t, 120.0, &m, &NoImages);
        let p = box_for(&root, find_id(&doc, "p")).unwrap();
        let lines: Vec<&LayoutBox> = p
            .children
            .iter()
            .filter(|c| c.kind == BoxKind::LineBox)
            .collect();
        assert_eq!(lines.len(), 3);
        // Non-last line: gaps widened, last fragment right edge == l_avail (120).
        assert_eq!(lines[0].children[0].dimensions.content.x, 0.0);
        assert_eq!(lines[0].children[1].dimensions.content.x, 45.0);
        assert_eq!(lines[0].children[2].dimensions.content.x, 90.0);
        let last0 = &lines[0].children[2].dimensions.content;
        assert_eq!(last0.x + last0.width, 120.0);
        // Last line keeps natural spacing (left, x = 0).
        assert_eq!(lines[2].children[0].dimensions.content.x, 0.0);
    }

    #[test]
    fn text_indent_shifts_first_line_only() {
        // text-indent:20px → first line's first fragment at x=20; line 2 at x=0.
        let (doc, t) = build(
            "<html><body><p id='p'>aaa bbb ccc ddd eee fff ggg</p></body></html>",
            "body{margin:0} p{margin:0;font-size:10px;text-indent:20px}",
        );
        let m = FixedMeasurer { per: 10.0 };
        let root = layout(&doc, &t, 120.0, &m, &NoImages);
        let p = box_for(&root, find_id(&doc, "p")).unwrap();
        let lines: Vec<&LayoutBox> = p
            .children
            .iter()
            .filter(|c| c.kind == BoxKind::LineBox)
            .collect();
        // First line indented by 20; second line back to 0.
        assert_eq!(lines[0].children[0].dimensions.content.x, 20.0);
        assert_eq!(lines[1].children[0].dimensions.content.x, 0.0);
    }

    #[test]
    fn text_indent_is_at_the_right_in_rtl() {
        // E134-M5: 120 wide, "aaa bbb" 70 + indent 20 from the right.
        let (doc, t) = build(
            "<html><body><p id='p'>aaa bbb ccc</p></body></html>",
            "body{margin:0} p{margin:0;font-size:10px;text-indent:20px;direction:rtl}",
        );
        let m = FixedMeasurer { per: 10.0 };
        let root = layout(&doc, &t, 120.0, &m, &NoImages);
        let p = box_for(&root, find_id(&doc, "p")).unwrap();
        let right = |i: usize| {
            let runs = p.children[i].children.iter().map(|k| k.dimensions.content);
            runs.map(|c| c.x + c.width).fold(0.0f32, f32::max)
        };
        assert_eq!((right(0), right(1)), (100.0, 120.0));
    }

    #[test]
    fn adjacent_inline_runs_no_whitespace() {
        // <p>a<span>b</span>c</p> — no source whitespace between pieces, so the
        // three single-char runs must abut: x = 0, N, 2N (N = 10).
        let (doc, t) = build(
            "<html><body><p id='p'>a<span>b</span>c</p></body></html>",
            "body{margin:0} p{margin:0;font-size:10px}",
        );
        let m = FixedMeasurer { per: 10.0 };
        let root = layout(&doc, &t, 800.0, &m, &NoImages);
        let p = box_for(&root, find_id(&doc, "p")).unwrap();
        let line = p
            .children
            .iter()
            .find(|c| c.kind == BoxKind::LineBox)
            .unwrap();
        let xs: Vec<f32> = line
            .children
            .iter()
            .map(|c| c.dimensions.content.x)
            .collect();
        assert_eq!(xs, vec![0.0, 10.0, 20.0]);
        let texts: Vec<Option<&str>> = line.children.iter().map(|c| c.text()).collect();
        assert_eq!(texts, vec![Some("a"), Some("b"), Some("c")]);
    }

    #[test]
    fn adjacent_inline_runs_with_whitespace() {
        // <p>a <span>b</span> c</p> — a space exists on each side of <span>, so
        // each word advances by an extra space (10px): x = 0, 20, 40.
        let (doc, t) = build(
            "<html><body><p id='p'>a <span>b</span> c</p></body></html>",
            "body{margin:0} p{margin:0;font-size:10px}",
        );
        let m = FixedMeasurer { per: 10.0 };
        let root = layout(&doc, &t, 800.0, &m, &NoImages);
        let p = box_for(&root, find_id(&doc, "p")).unwrap();
        let line = p
            .children
            .iter()
            .find(|c| c.kind == BoxKind::LineBox)
            .unwrap();
        let xs: Vec<f32> = line
            .children
            .iter()
            .map(|c| c.dimensions.content.x)
            .collect();
        assert_eq!(xs, vec![0.0, 20.0, 40.0]);
    }

    /// (text, x) of every text fragment, in tree order.
    fn text_xs(b: &LayoutBox) -> Vec<(String, f32)> {
        let mut out = Vec::new();
        b.walk(&mut |c: &LayoutBox| {
            if c.kind == BoxKind::TextRun {
                out.push((c.text().unwrap_or("").to_string(), c.dimensions.content.x));
            }
        });
        out
    }

    #[test]
    fn anonymous_block_inherits_text_align() {
        // E88-M6: the inline text after a block child sits in an anonymous
        // block, which inherits `text-align: center` from the div.
        let css = "body{margin:0} p,div{margin:0;font-size:10px}";
        let m = FixedMeasurer { per: 10.0 };
        let (doc, t) = build(
            "<html><body><div id='d' style='text-align:center;width:100px'>\
             <p>p</p>ab</div></body></html>",
            css,
        );
        let root = layout(&doc, &t, 800.0, &m, &NoImages);
        let d = box_for(&root, find_id(&doc, "d")).unwrap();
        assert_eq!(text_xs(d), vec![("p".into(), 45.0), ("ab".into(), 40.0)]);
    }

    /// E120-M3: a `nowrap` inline in a wrapping block keeps its spaces from
    /// breaking; the space after it still breaks.
    #[test]
    fn nowrap_inline_does_not_wrap() {
        let css = "body{margin:0} p{margin:0;font-size:10px;width:30px}";
        let m = FixedMeasurer { per: 10.0 };
        let (doc, t) = build(
            "<html><body><p id='p'><span style='white-space:nowrap'>a b c</span> d</p></body></html>",
            css,
        );
        let root = layout(&doc, &t, 800.0, &m, &NoImages);
        let p = box_for(&root, find_id(&doc, "p")).unwrap();
        let mut runs = Vec::new();
        p.walk(&mut |c: &LayoutBox| {
            if c.kind == BoxKind::TextRun {
                runs.push((c.text().unwrap_or("").to_string(), c.dimensions.content.y));
            }
        });
        assert_eq!(runs[0].1, runs[2].1, "a, b, c on one line: {runs:?}");
        assert!(runs[3].1 > runs[0].1, "d on the next: {runs:?}");
    }

    #[test]
    fn whitespace_between_inline_elements_is_a_space() {
        // E87-M4: a whitespace-only text node between two inline elements is
        // one collapsible space: "b" sits one space (10px) after "a".
        let css = "body{margin:0} p,div{margin:0;font-size:10px}";
        let m = FixedMeasurer { per: 10.0 };
        let (doc, t) = build(
            "<html><body><p id='p'><span>a</span>\n  <span>b</span></p></body></html>",
            css,
        );
        let root = layout(&doc, &t, 800.0, &m, &NoImages);
        let p = box_for(&root, find_id(&doc, "p")).unwrap();
        assert_eq!(text_xs(p), vec![("a".into(), 0.0), ("b".into(), 20.0)]);

        // At the start of a line (after an empty inline) the space is removed.
        let (doc, t) = build(
            "<html><body><p id='p'><a></a> <span>b</span></p></body></html>",
            css,
        );
        let root = layout(&doc, &t, 800.0, &m, &NoImages);
        let p = box_for(&root, find_id(&doc, "p")).unwrap();
        assert_eq!(text_xs(p), vec![("b".into(), 0.0)]);

        // At the end of a line it is removed: right-aligned "a" ends at the edge.
        let (doc, t) = build(
            "<html><body><p id='p' style='text-align:right;width:100px'>\
             <span>a</span> </p></body></html>",
            css,
        );
        let root = layout(&doc, &t, 800.0, &m, &NoImages);
        let p = box_for(&root, find_id(&doc, "p")).unwrap();
        assert_eq!(text_xs(p), vec![("a".into(), 90.0)]);

        // Next to a block it vanishes: nothing indents "c" after the block.
        let (doc, t) = build(
            "<html><body><div id='d'><span>a</span> <div>b</div> <span>c</span></div></body></html>",
            css,
        );
        let root = layout(&doc, &t, 800.0, &m, &NoImages);
        let d = box_for(&root, find_id(&doc, "d")).unwrap();
        assert_eq!(
            text_xs(d),
            vec![("a".into(), 0.0), ("b".into(), 0.0), ("c".into(), 0.0)]
        );

        // In a flex container a whitespace-only run is not rendered.
        let (doc, t) = build(
            "<html><body><div id='f' style='display:flex'>\
             <span>a</span> <span>b</span></div></body></html>",
            css,
        );
        let root = layout(&doc, &t, 800.0, &m, &NoImages);
        let f = box_for(&root, find_id(&doc, "f")).unwrap();
        assert!(text_xs(f).iter().all(|(s, _)| !s.trim().is_empty()));
        assert_eq!(text_xs(f), vec![("a".into(), 0.0), ("b".into(), 10.0)]);
    }

    #[test]
    fn nested_percent_width() {
        // outer width:400, inner width:50% → 200 (resolved against outer's 400).
        let (doc, t) = build(
            "<html><body><div id='outer'><div id='inner'>x</div></div></body></html>",
            "body{margin:0} #outer{margin:0;width:400px} #inner{margin:0;width:50%}",
        );
        let root = layout(&doc, &t, 800.0, &DefaultMeasurer, &NoImages);
        let outer = box_for(&root, find_id(&doc, "outer")).unwrap();
        let inner = box_for(&root, find_id(&doc, "inner")).unwrap();
        assert_eq!(outer.dimensions.content.width, 400.0);
        assert_eq!(inner.dimensions.content.width, 200.0);
    }

    #[test]
    fn over_constrained_auto_margins_no_panic() {
        // Explicit width that exactly fills the CB leaves zero slack; both auto
        // margins resolve to 0 (and one-auto likewise). No panic, sane values.
        let (doc, t) = build(
            "<html><body><div id='a'>x</div></body></html>",
            "body{margin:0;width:200px} #a{width:200px;margin:0 auto}",
        );
        let root = layout(&doc, &t, 200.0, &DefaultMeasurer, &NoImages);
        let a = box_for(&root, find_id(&doc, "a")).unwrap();
        assert_eq!(a.dimensions.content.width, 200.0);
        assert_eq!(a.dimensions.margin.left, 0.0);
        assert_eq!(a.dimensions.margin.right, 0.0);

        // One auto margin with no slack → that margin is 0.
        let (doc2, t2) = build(
            "<html><body><div id='a'>x</div></body></html>",
            "body{margin:0;width:200px} #a{width:200px;margin-left:auto;margin-right:0}",
        );
        let root2 = layout(&doc2, &t2, 200.0, &DefaultMeasurer, &NoImages);
        let a2 = box_for(&root2, find_id(&doc2, "a")).unwrap();
        assert_eq!(a2.dimensions.content.width, 200.0);
        assert_eq!(a2.dimensions.margin.left, 0.0);
        assert_eq!(a2.dimensions.margin.right, 0.0);
    }

    #[test]
    fn exact_fit_wrap_boundary_stays_on_line() {
        // Two 3-char words (30px each) + one space (10px) = 70 == avail 70.
        // The `<=` boundary keeps the second word on the same line.
        let (doc, t) = build(
            "<html><body><p id='p'>aaa bbb</p></body></html>",
            "body{margin:0} p{margin:0;font-size:10px}",
        );
        let m = FixedMeasurer { per: 10.0 };
        let root = layout(&doc, &t, 70.0, &m, &NoImages);
        let p = box_for(&root, find_id(&doc, "p")).unwrap();
        let lines: Vec<&LayoutBox> = p
            .children
            .iter()
            .filter(|c| c.kind == BoxKind::LineBox)
            .collect();
        assert_eq!(lines.len(), 1);
        assert_eq!(lines[0].children.len(), 2);
        assert_eq!(lines[0].children[1].dimensions.content.x, 40.0);
    }

    #[test]
    fn multibyte_text_places_without_panic() {
        // "héllo wörld" — multibyte chars; FixedMeasurer counts by char, so each
        // word is 5 chars = 50px, space 10px → second word at x = 60.
        let (doc, t) = build(
            "<html><body><p id='p'>héllo wörld</p></body></html>",
            "body{margin:0} p{margin:0;font-size:10px}",
        );
        let m = FixedMeasurer { per: 10.0 };
        let root = layout(&doc, &t, 800.0, &m, &NoImages);
        let p = box_for(&root, find_id(&doc, "p")).unwrap();
        let line = p
            .children
            .iter()
            .find(|c| c.kind == BoxKind::LineBox)
            .unwrap();
        assert_eq!(line.children.len(), 2);
        assert_eq!(line.children[0].text(), Some("héllo"));
        assert_eq!(line.children[1].text(), Some("wörld"));
        assert_eq!(line.children[0].dimensions.content.x, 0.0);
        assert_eq!(line.children[1].dimensions.content.x, 60.0);
    }

    // --- whitespace collapse in text ---

    #[test]
    fn text_run_collapses_whitespace() {
        let (doc, t) = build(
            "<html><body><p id='p'>a    b</p></body></html>",
            "body{margin:0} p{margin:0;font-size:10px}",
        );
        let m = FixedMeasurer { per: 10.0 };
        let root = layout(&doc, &t, 800.0, &m, &NoImages);
        let p = box_for(&root, find_id(&doc, "p")).unwrap();
        let line = p
            .children
            .iter()
            .find(|c| c.kind == BoxKind::LineBox)
            .unwrap();
        // two words "a" and "b", collapsed single space between.
        assert_eq!(line.children.len(), 2);
        assert_eq!(line.children[0].text(), Some("a"));
        assert_eq!(line.children[1].text(), Some("b"));
    }

    // --- §9.6 end-to-end smoke ---

    #[test]
    fn smoke_page_has_height_and_ordering() {
        let html = "<html><body>\
            <h1 id='h'>Hello</h1>\
            <p id='p'>some words here that may wrap onto lines</p>\
            <div><p>nested</p></div>\
            </body></html>";
        let (doc, t) = build(html, "body{margin:0}");
        let root = layout(&doc, &t, 800.0, &DefaultMeasurer, &NoImages);
        assert!(root.dimensions.border_box().height > 0.0);
        let h = box_for(&root, find_id(&doc, "h")).unwrap();
        let p = box_for(&root, find_id(&doc, "p")).unwrap();
        // heading sits above paragraph.
        assert!(h.dimensions.content.y < p.dimensions.content.y);
        // page height equals root border-box height.
        assert_eq!(
            root.dimensions.border_box().height,
            root.dimensions.content.height
        );
    }

    #[test]
    fn empty_document_returns_zero_box() {
        let doc = parse("");
        let t = style_tree(&doc, &[]);
        let root = layout(&doc, &t, 800.0, &DefaultMeasurer, &NoImages);
        // parse("") still yields an html skeleton; ensure no panic and a block.
        assert_eq!(root.kind, BoxKind::BlockContainer);
    }

    pub(crate) fn find_id(doc: &Document, id: &str) -> NodeId {
        let mut stack = vec![doc.root()];
        while let Some(n) = stack.pop() {
            if doc.get_attribute(n, "id") == Some(id) {
                return n;
            }
            for c in doc.children(n) {
                stack.push(c);
            }
        }
        panic!("no #{id}");
    }

    // --- E2-M1: inline-block, list markers ---

    /// Collect every fragment of a given kind inside a box subtree (pre-order).
    fn collect_kind<'a>(b: &'a LayoutBox, kind: BoxKind, out: &mut Vec<&'a LayoutBox>) {
        if b.kind == kind {
            out.push(b);
        }
        for c in &b.children {
            collect_kind(c, kind, out);
        }
    }

    #[test]
    fn inline_block_occupies_its_size_on_a_line() {
        // 100x50 inline-block in a wide container → margin-box 100x50, line ≥ 50.
        let (doc, t) = build(
            "<html><body><div id='d'><span id='s'>x</span></div></body></html>",
            "body{margin:0} div{margin:0} #s{display:inline-block;width:100px;height:50px}",
        );
        let root = layout(&doc, &t, 800.0, &DefaultMeasurer, &NoImages);
        let s = box_for(&root, find_id(&doc, "s")).unwrap();
        assert_eq!(s.dimensions.margin_box().width, 100.0);
        assert_eq!(s.dimensions.margin_box().height, 50.0);
        // its enclosing LineBox is at least 50 tall.
        let d = box_for(&root, find_id(&doc, "d")).unwrap();
        let line = d
            .children
            .iter()
            .find(|c| c.kind == BoxKind::LineBox)
            .unwrap();
        assert!(line.dimensions.content.height >= 50.0);
    }

    #[test]
    fn two_inline_blocks_side_by_side_then_wrap() {
        // Three 100px inline-blocks in a 250px container: two fit on line 0,
        // the third wraps to line 1.
        let (doc, t) = build(
            "<html><body><div id='d'>\
             <span class='ib'>a</span><span class='ib'>b</span><span class='ib'>c</span>\
             </div></body></html>",
            "body{margin:0} div{margin:0} .ib{display:inline-block;width:100px;height:20px}",
        );
        let root = layout(&doc, &t, 250.0, &DefaultMeasurer, &NoImages);
        let d = box_for(&root, find_id(&doc, "d")).unwrap();
        let lines: Vec<&LayoutBox> = d
            .children
            .iter()
            .filter(|c| c.kind == BoxKind::LineBox)
            .collect();
        assert_eq!(lines.len(), 2);
        // line 0 has two inline-blocks; line 1 has one.
        let mut l0 = Vec::new();
        collect_kind(lines[0], BoxKind::InlineBlock, &mut l0);
        let mut l1 = Vec::new();
        collect_kind(lines[1], BoxKind::InlineBlock, &mut l1);
        assert_eq!(l0.len(), 2);
        assert_eq!(l1.len(), 1);
        // side-by-side: second atom starts ~100 right of the first.
        assert_eq!(l0[0].dimensions.margin_box().x, 0.0);
        assert_eq!(l0[1].dimensions.margin_box().x, 100.0);
    }

    #[test]
    fn inline_block_wraps_when_exceeding_container() {
        // 100px inline-block in an 80px container → on its own line, overflowing.
        let (doc, t) = build(
            "<html><body><div id='d'><span id='s'>x</span></div></body></html>",
            "body{margin:0} div{margin:0} #s{display:inline-block;width:100px;height:20px}",
        );
        let root = layout(&doc, &t, 80.0, &DefaultMeasurer, &NoImages);
        let s = box_for(&root, find_id(&doc, "s")).unwrap();
        assert_eq!(s.dimensions.margin_box().width, 100.0);
        let d = box_for(&root, find_id(&doc, "d")).unwrap();
        let lines: Vec<&LayoutBox> = d
            .children
            .iter()
            .filter(|c| c.kind == BoxKind::LineBox)
            .collect();
        assert_eq!(lines.len(), 1);
    }

    #[test]
    fn ul_li_produces_disc_markers() {
        let (doc, t) = build(
            "<html><body><ul><li>a</li><li>b</li></ul></body></html>",
            "body{margin:0}",
        );
        let m = FixedMeasurer { per: 10.0 };
        let root = layout(&doc, &t, 400.0, &m, &NoImages);
        let mut markers = Vec::new();
        collect_kind(&root, BoxKind::Marker, &mut markers);
        assert_eq!(markers.len(), 2);
        for mk in &markers {
            assert_eq!(mk.text(), Some("\u{2022}"));
        }
    }

    #[test]
    fn marker_positioned_left_of_content() {
        let (doc, t) = build(
            "<html><body><ul id='u'><li id='l'>a</li></ul></body></html>",
            "body{margin:0}",
        );
        let m = FixedMeasurer { per: 10.0 };
        let root = layout(&doc, &t, 400.0, &m, &NoImages);
        let li = box_for(&root, find_id(&doc, "l")).unwrap();
        let line = li
            .children
            .iter()
            .find(|c| c.kind == BoxKind::LineBox)
            .unwrap();
        let marker = &line.children[0];
        assert_eq!(marker.kind, BoxKind::Marker);
        // marker x is left of the line content origin (in the gutter).
        assert!(marker.dimensions.content.x < line.dimensions.content.x);
    }

    // E53-M1: `list-style-image: url(img)` with a decodable image → the marker
    // is an Image box (kind Image, text = url), sized to the image, in the gutter.
    #[test]
    fn list_style_image_marker_is_image() {
        let (doc, t) = build(
            "<html><body><ul id='u'><li id='l'>a</li></ul></body></html>",
            "ul { list-style-image: url(img) } body{margin:0}",
        );
        let m = FixedMeasurer { per: 10.0 };
        let root = layout(&doc, &t, 400.0, &m, &StubImages);
        let li = box_for(&root, find_id(&doc, "l")).unwrap();
        let line = li
            .children
            .iter()
            .find(|c| c.kind == BoxKind::LineBox)
            .unwrap();
        let marker = &line.children[0].children[0];
        assert_eq!(marker.kind, BoxKind::Image);
        assert_eq!(marker.text(), Some("img"));
        // Sized to the 40×20 stub image, hung in the gutter.
        assert_eq!(marker.dimensions.content.width, 40.0);
        assert_eq!(marker.dimensions.content.height, 20.0);
        assert!(marker.dimensions.content.x < line.dimensions.content.x);
        // No text Marker fragment remains.
        let mut text_markers = Vec::new();
        collect_kind(&root, BoxKind::Marker, &mut text_markers);
        assert!(text_markers.iter().all(|m| m.text() == Some("img")));
    }

    // E53-M1: `list-style-image` whose image is absent/undecodable falls back to
    // the normal text marker (the bullet).
    #[test]
    fn a_marker_beside_any_first_box_and_of_a_pseudo_element() {
        // E236-M6
        let (doc, t) = build(
            "<body><ol><li id=a><div class=f>x</div></li><li id=b>y</li><li id=c dir=rtl>z</li></ol></body>",
            "body, ol { margin: 0 } ol { padding-left: 50px } .f { display: flex; padding-top: 30px }
             #b::before { content: 'p'; display: list-item }",
        );
        let root = layout(&doc, &t, 400.0, &FixedMeasurer { per: 10.0 }, &NoImages);
        let markers = |id: &str| {
            let mut all = Vec::new();
            collect_kind(box_for(&root, find_id(&doc, id)).unwrap(), BoxKind::Marker, &mut all);
            all.iter().map(|m| (m.text().unwrap_or_default().to_string(), m.dimensions.content)).collect::<Vec<_>>()
        };
        let a = markers("a");
        assert_eq!((a[0].0.as_str(), a[0].1.x), ("1. ", 20.0));
        assert!(a[0].1.y >= 30.0, "on the line of the text");
        // The pseudo-element is an item, too: its number is between those of the others.
        let texts: Vec<_> = markers("b").into_iter().map(|m| m.0).collect();
        assert_eq!(texts, ["3. ", "2. "]);
        // From right to left: at the right, the parts turned.
        let c = markers("c");
        assert_eq!(c[0].0, "4. ");
        assert_eq!(c[0].1.x, 400.0);
        assert!(c.len() > 2, "{c:?}");
    }

    #[test]
    fn list_style_image_falls_back_to_text_marker() {
        let (doc, t) = build(
            "<html><body><ul><li>a</li></ul></body></html>",
            "ul { list-style-image: url(missing) } body{margin:0}",
        );
        let m = FixedMeasurer { per: 10.0 };
        let root = layout(&doc, &t, 400.0, &m, &StubImages);
        let mut markers = Vec::new();
        collect_kind(&root, BoxKind::Marker, &mut markers);
        assert_eq!(markers.len(), 1);
        assert_eq!(markers[0].text(), Some("\u{2022}")); // bullet fallback
    }

    // E42-M3: a custom @counter-style names the marker symbols.
    #[test]
    fn custom_counter_style_cyclic_marker() {
        let (doc, t) = build(
            "<html><body><ul><li>a</li><li>b</li></ul></body></html>",
            "@counter-style box { system: cyclic; symbols: \"\u{25AA}\"; suffix: \"\" } \
             ul { list-style-type: box } body{margin:0}",
        );
        let m = FixedMeasurer { per: 10.0 };
        let root = layout(&doc, &t, 400.0, &m, &NoImages);
        let mut markers = Vec::new();
        collect_kind(&root, BoxKind::Marker, &mut markers);
        assert_eq!(markers.len(), 2);
        for mk in &markers {
            assert_eq!(mk.text(), Some("\u{25AA}"));
        }
    }

    #[test]
    fn custom_counter_style_numeric_marker() {
        let (doc, t) = build(
            "<html><body><ul><li>a</li><li>b</li><li>c</li></ul></body></html>",
            "@counter-style g { system: numeric; symbols: \"0\" \"1\" \"2\"; suffix: \".\" } \
             ul { list-style-type: g } body{margin:0}",
        );
        let m = FixedMeasurer { per: 10.0 };
        let root = layout(&doc, &t, 400.0, &m, &NoImages);
        let mut markers = Vec::new();
        collect_kind(&root, BoxKind::Marker, &mut markers);
        let texts: Vec<Option<&str>> = markers.iter().map(|mk| mk.text()).collect();
        // base-3 over 0,1,2 → items 1,2,3 = "1.","2.","10."
        assert_eq!(texts, vec![Some("1."), Some("2."), Some("10.")]);
    }

    #[test]
    fn ol_produces_decimal_markers() {
        let (doc, t) = build(
            "<html><body><ol><li>x</li><li>y</li><li>z</li></ol></body></html>",
            "body{margin:0}",
        );
        let m = FixedMeasurer { per: 10.0 };
        let root = layout(&doc, &t, 400.0, &m, &NoImages);
        let mut markers = Vec::new();
        collect_kind(&root, BoxKind::Marker, &mut markers);
        let texts: Vec<Option<&str>> = markers.iter().map(|mk| mk.text()).collect();
        assert_eq!(texts, vec![Some("1. "), Some("2. "), Some("3. ")]);
    }

    #[test]
    fn list_style_none_hides_marker() {
        let (doc, t) = build(
            "<html><body><ul><li>a</li></ul></body></html>",
            "body{margin:0} ul{list-style-type:none}",
        );
        let m = FixedMeasurer { per: 10.0 };
        let root = layout(&doc, &t, 400.0, &m, &NoImages);
        let mut markers = Vec::new();
        collect_kind(&root, BoxKind::Marker, &mut markers);
        assert!(markers.is_empty());
    }

    #[test]
    fn nested_ol_numbers_restart_per_list() {
        // Ordinals count only the same-parent <li> siblings and restart per
        // direct parent list. The HTML parser now nests the inner <ol> inside
        // the first <li> correctly (see starfish-html nested_list test).
        //
        // <li id='a'> has mixed content (text + a nested <ol>), so it runs the
        // BLOCK path; its marker (E93-M4) sits in the anonymous block around
        // `a`, not on an own line of the li. The inner items x/y are pure-inline
        // → markers restart 1./2., and the outer <li id='b'> is "2.".
        let (doc, t) = build(
            "<html><body><ol id='o'><li id='a'>a<ol id='inner'><li id='x'>x</li>\
             <li id='y'>y</li></ol></li><li id='b'>b</li></ol></body></html>",
            "body{margin:0}",
        );
        let m = FixedMeasurer { per: 10.0 };
        let root = layout(&doc, &t, 400.0, &m, &NoImages);
        // Pull the marker text out of one li's own first LineBox (not its
        // descendants') so nesting doesn't confuse the lookup.
        let marker_of = |id: &str| -> Option<String> {
            let li = box_for(&root, find_id(&doc, id)).unwrap();
            let line = li.children.iter().find(|c| c.kind == BoxKind::LineBox)?;
            line.children
                .iter()
                .find(|c| c.kind == BoxKind::Marker)
                .and_then(|m| m.text())
                .map(str::to_string)
        };
        // Mixed-content outer item: no marker generated (block path).
        assert_eq!(marker_of("a"), None);
        // Outer ordinal still counts `a` as #1, so `b` is #2.
        assert_eq!(marker_of("b").as_deref(), Some("2. "));
        // Inner list restarts: x=1., y=2.
        assert_eq!(marker_of("x").as_deref(), Some("1. "));
        assert_eq!(marker_of("y").as_deref(), Some("2. "));
    }

    // E143-M7
    #[test]
    fn an_item_counts_in_its_nearest_list() {
        // (A `<summary>` is an item, too, but has no number.)
        let html = "<ol reversed><li>a</li><div><li hidden>h</li><li>b</li>\
            <ul><li>x</li></ul><details><summary>s</summary></details><li>c</li></div></ol>";
        let doc = parse(html);
        let t = style_tree(&doc, &[]);
        let root = layout(&doc, &t, 400.0, &FixedMeasurer { per: 10.0 }, &NoImages);
        fn markers(b: &LayoutBox, out: &mut Vec<String>) {
            if b.kind == BoxKind::Marker {
                out.extend(b.text().map(str::to_string));
            }
            b.children.iter().for_each(|c| markers(c, out));
        }
        let mut found = Vec::new();
        markers(&root, &mut found);
        found.retain(|m| m.ends_with(". "));
        assert_eq!(found, ["3. ", "2. ", "1. "]);
    }

    #[test]
    fn li_with_block_child_has_marker_on_its_line() {
        // E93-M4: <li><p>x</p></li> puts its Marker on the <p>'s first line, so
        // the <p> isn't pushed down by a phantom marker line.
        let (doc, t) = build(
            "<html><body><ul><li id='l'><p id='p'>x</p></li></ul></body></html>",
            "body{margin:0} ul{margin:0;padding:0} li{margin:0} p{margin:0}",
        );
        let m = FixedMeasurer { per: 10.0 };
        let root = layout(&doc, &t, 400.0, &m, &NoImages);
        let mut markers = Vec::new();
        collect_kind(&root, BoxKind::Marker, &mut markers);
        assert_eq!(markers.len(), 1, "block-content li gets one marker");
        // The <p> sits at the top of the <li>'s content (no phantom marker line).
        let li = box_for(&root, find_id(&doc, "l")).unwrap();
        let p = box_for(&root, find_id(&doc, "p")).unwrap();
        assert_eq!(p.dimensions.content.y, li.dimensions.content.y);
    }

    #[test]
    fn text_align_center_shifts_text_and_inline_block_equally() {
        // A centered line with a word + an inline-block: both shift by the same
        // text-align offset (used width includes the atomic's extent).
        let (doc, t) = build(
            "<html><body><div id='d'>aa<span id='s'>b</span></div></body></html>",
            "body{margin:0} div{margin:0;font-size:10px;text-align:center}\
             #s{display:inline-block;width:40px;height:20px}",
        );
        let m = FixedMeasurer { per: 10.0 };
        // word "aa" = 20px, atomic = 40px, no space between → used width 60.
        // avail 200 → slack 140 → center offset 70.
        let root = layout(&doc, &t, 200.0, &m, &NoImages);
        let d = box_for(&root, find_id(&doc, "d")).unwrap();
        let line = d
            .children
            .iter()
            .find(|c| c.kind == BoxKind::LineBox)
            .unwrap();
        let word = line
            .children
            .iter()
            .find(|c| c.kind == BoxKind::TextRun)
            .unwrap();
        let atom = box_for(&root, find_id(&doc, "s")).unwrap();
        // word starts at offset 70; atom margin-box left at offset+20 = 90.
        assert_eq!(word.dimensions.content.x, 70.0);
        assert_eq!(atom.dimensions.margin_box().x, 90.0);
    }

    // --- E2-M2: float / clear ---

    /// LineBoxes inside a box subtree, in document order.
    fn line_boxes(b: &LayoutBox) -> Vec<&LayoutBox> {
        let mut out = Vec::new();
        collect_kind(b, BoxKind::LineBox, &mut out);
        out
    }

    #[test]
    fn left_float_shortens_following_lines() {
        // A 100px-wide, 40px-tall left float, then a <p> of words. Lines whose
        // band overlaps [0,40) start shifted right by 100 and are narrower; a
        // line at y>=40 returns to full width.
        // Float 100px wide, 40px tall (= 2 line bands of 20px). Paragraph of
        // many words so it wraps to 3+ lines; the 3rd line (y=40) is below the
        // float and must return to full width.
        let (doc, t) = build(
            "<html><body><div id='d'>\
             <div id='f'>x</div>\
             <p id='p'>aa aa aa aa aa aa aa aa aa aa aa aa aa aa aa aa aa aa aa aa</p>\
             </div></body></html>",
            "body{margin:0} #d{margin:0} \
             #f{float:left;width:100px;height:40px;margin:0} \
             p{margin:0;font-size:10px;line-height:20px}",
        );
        let m = FixedMeasurer { per: 10.0 };
        let root = layout(&doc, &t, 300.0, &m, &NoImages);
        let p = box_for(&root, find_id(&doc, "p")).unwrap();
        let lines = line_boxes(p);
        assert!(lines.len() >= 3, "got {} lines", lines.len());
        // First line overlaps the float band → starts at p.x + 100, narrower.
        assert_eq!(
            lines[0].dimensions.content.x,
            p.dimensions.content.x + 100.0
        );
        assert_eq!(lines[0].dimensions.content.width, 200.0);
        // A line whose y >= 40 returns to full width at p.x.
        let below = lines
            .iter()
            .find(|l| l.dimensions.content.y >= 40.0)
            .expect("a line below the float");
        assert_eq!(below.dimensions.content.x, p.dimensions.content.x);
        assert_eq!(below.dimensions.content.width, 300.0);
    }

    #[test]
    fn right_float_reduces_line_end() {
        let (doc, t) = build(
            "<html><body><div id='d'>\
             <div id='f'>x</div>\
             <p id='p'>aa aa aa aa aa aa</p>\
             </div></body></html>",
            "body{margin:0} #d{margin:0} \
             #f{float:right;width:80px;height:40px;margin:0} \
             p{margin:0;font-size:10px;line-height:20px}",
        );
        let m = FixedMeasurer { per: 10.0 };
        let root = layout(&doc, &t, 300.0, &m, &NoImages);
        let f = box_for(&root, find_id(&doc, "f")).unwrap();
        // float's margin-box right edge sits at the CB content right edge (300).
        assert_eq!(
            f.dimensions.margin_box().x + f.dimensions.margin_box().width,
            300.0
        );
        let p = box_for(&root, find_id(&doc, "p")).unwrap();
        let lines = line_boxes(p);
        // First line: full left start, reduced width (avail - 80).
        assert_eq!(lines[0].dimensions.content.x, p.dimensions.content.x);
        assert_eq!(lines[0].dimensions.content.width, 220.0);
    }

    #[test]
    fn two_left_floats_second_drops_down() {
        // Two left floats each 200px wide in a 300px CB → second can't fit beside
        // the first and drops below it.
        let (doc, t) = build(
            "<html><body><div id='d'>\
             <div id='f1'>x</div><div id='f2'>y</div>\
             </div></body></html>",
            "body{margin:0} #d{margin:0} \
             #f1{float:left;width:200px;height:30px;margin:0} \
             #f2{float:left;width:200px;height:30px;margin:0}",
        );
        let root = layout(&doc, &t, 300.0, &DefaultMeasurer, &NoImages);
        let f1 = box_for(&root, find_id(&doc, "f1")).unwrap();
        let f2 = box_for(&root, find_id(&doc, "f2")).unwrap();
        assert_eq!(f1.dimensions.content.y, 0.0);
        assert!(
            f2.dimensions.content.y
                >= f1.dimensions.margin_box().y + f1.dimensions.margin_box().height,
            "f2.y {} should be below f1 bottom {}",
            f2.dimensions.content.y,
            f1.dimensions.margin_box().y + f1.dimensions.margin_box().height
        );
    }

    /// E108-M4: a float fills the next row, and goes below the nearest float
    /// that is in the way, not below all of them.
    #[test]
    fn floats_wrap_in_rows() {
        let (doc, t) = build(
            "<html><body><i id='a'></i><i id='b'></i><i id='c'></i><i id='d'></i><i id='e'></i></body></html>",
            "body{margin:0} i{float:left;width:100px;height:30px} #a{height:80px}",
        );
        let root = layout(&doc, &t, 250.0, &DefaultMeasurer, &NoImages);
        let at = |id| {
            let c = box_for(&root, find_id(&doc, id)).unwrap().dimensions.content;
            (c.x, c.y)
        };
        assert_eq!(["a", "b", "c", "d", "e"].map(at), [(0.0, 0.0), (100.0, 0.0), (100.0, 30.0), (100.0, 60.0), (0.0, 90.0)]);
    }

    #[test]
    fn two_wide_left_floats_second_drops_below() {
        // Two left floats each 400px wide in a 300px CB → neither fits beside the
        // other (remaining space goes NEGATIVE), so the second must drop below the
        // first at the CB's left edge rather than overlapping it at (400, 0).
        let (doc, t) = build(
            "<html><body><div id='d'>\
             <div id='f1'>x</div><div id='f2'>y</div>\
             </div></body></html>",
            "body{margin:0} #d{margin:0} \
             #f1{float:left;width:400px;height:30px;margin:0} \
             #f2{float:left;width:400px;height:30px;margin:0}",
        );
        let root = layout(&doc, &t, 300.0, &DefaultMeasurer, &NoImages);
        let f1 = box_for(&root, find_id(&doc, "f1")).unwrap();
        let f2 = box_for(&root, find_id(&doc, "f2")).unwrap();
        // First float placed at the band start.
        assert_eq!(f1.dimensions.content.y, 0.0);
        assert_eq!(f1.dimensions.content.x, 0.0);
        // Second drops to the first float's bottom, back at the left edge.
        assert_eq!(
            f2.dimensions.content.y,
            f1.dimensions.margin_box().y + f1.dimensions.margin_box().height,
            "f2.y {} should equal f1 bottom {}",
            f2.dimensions.content.y,
            f1.dimensions.margin_box().y + f1.dimensions.margin_box().height
        );
        assert_eq!(f2.dimensions.content.x, 0.0);
    }

    #[test]
    fn single_float_wider_than_cb_places_at_left() {
        // A single float wider than the empty CB has nothing below to drop past;
        // it must still be placed at the band's left edge (overflowing) without
        // panicking or hanging.
        let (doc, t) = build(
            "<html><body><div id='d'>\
             <div id='f'>x</div>\
             </div></body></html>",
            "body{margin:0} #d{margin:0} \
             #f{float:left;width:400px;height:30px;margin:0}",
        );
        let root = layout(&doc, &t, 300.0, &DefaultMeasurer, &NoImages);
        let f = box_for(&root, find_id(&doc, "f")).unwrap();
        assert_eq!(f.dimensions.content.y, 0.0);
        assert_eq!(f.dimensions.content.x, 0.0);
    }

    #[test]
    fn clear_both_drops_below_float() {
        // A left float (height 50) then a clear:both div → the cleared div drops
        // below the float's margin-box bottom.
        let (doc, t) = build(
            "<html><body><div id='d'>\
             <div id='f'>x</div>\
             <div id='c'>y</div>\
             </div></body></html>",
            "body{margin:0} #d{margin:0} \
             #f{float:left;width:80px;height:50px;margin:0} \
             #c{clear:both;height:10px;margin:0}",
        );
        let root = layout(&doc, &t, 300.0, &DefaultMeasurer, &NoImages);
        let f = box_for(&root, find_id(&doc, "f")).unwrap();
        let c = box_for(&root, find_id(&doc, "c")).unwrap();
        assert!(
            c.dimensions.content.y
                >= f.dimensions.margin_box().y + f.dimensions.margin_box().height,
            "cleared div y {} below float bottom {}",
            c.dimensions.content.y,
            f.dimensions.margin_box().y + f.dimensions.margin_box().height
        );
    }

    #[test]
    fn non_cleared_sibling_overlaps_float_band() {
        // Control: a NON-cleared block sibling after a float starts at the float's
        // top y (block boxes span full width, only their lines wrap).
        let (doc, t) = build(
            "<html><body><div id='d'>\
             <div id='f'>x</div>\
             <div id='n'>y</div>\
             </div></body></html>",
            "body{margin:0} #d{margin:0} \
             #f{float:left;width:80px;height:50px;margin:0} \
             #n{height:10px;margin:0}",
        );
        let root = layout(&doc, &t, 300.0, &DefaultMeasurer, &NoImages);
        let n = box_for(&root, find_id(&doc, "n")).unwrap();
        assert_eq!(n.dimensions.content.y, 0.0);
    }

    // --- E34-M2: display: flow-root ---

    #[test]
    fn flow_root_encloses_float() {
        // A `display:flow-root` box whose ONLY content is a 60px-tall left float
        // grows its (auto) content height to enclose the float (it establishes a
        // BFC and contains its floats).
        let (doc, t) = build(
            "<html><body><div id='r'>\
             <div id='f'>x</div>\
             </div></body></html>",
            "body{margin:0} \
             #r{display:flow-root;margin:0} \
             #f{float:left;width:80px;height:60px;margin:0}",
        );
        let root = layout(&doc, &t, 300.0, &DefaultMeasurer, &NoImages);
        let r = box_for(&root, find_id(&doc, "r")).unwrap();
        assert!(
            r.dimensions.content.height >= 60.0,
            "flow-root content height {} should enclose the 60px float",
            r.dimensions.content.height
        );
        assert!(
            r.dimensions.border_box().height >= 60.0,
            "flow-root border-box height {} should enclose the 60px float",
            r.dimensions.border_box().height
        );
    }

    #[test]
    fn plain_block_does_not_enclose_float() {
        // Control: an identical box with `display:block` does NOT grow to enclose
        // its float (the float overflows; the block's auto height stays ~0).
        let (doc, t) = build(
            "<html><body><div id='r'>\
             <div id='f'>x</div>\
             </div></body></html>",
            "body{margin:0} \
             #r{display:block;margin:0} \
             #f{float:left;width:80px;height:60px;margin:0}",
        );
        let root = layout(&doc, &t, 300.0, &DefaultMeasurer, &NoImages);
        let r = box_for(&root, find_id(&doc, "r")).unwrap();
        assert_eq!(
            r.dimensions.content.height, 0.0,
            "plain block should NOT enclose its float (got {})",
            r.dimensions.content.height
        );
    }

    #[test]
    fn flow_root_isolates_float_context() {
        // A float inside a flow-root must not leak into the surrounding BFC: a
        // plain block sibling placed AFTER the flow-root is unaffected by the
        // flow-root's inner float (it starts at the flow-root's bottom, full
        // width — the float doesn't shift its lines).
        let (doc, t) = build(
            "<html><body>\
             <div id='r'><div id='f'>x</div></div>\
             <p id='s'>aa aa aa aa aa</p>\
             </body></html>",
            "body{margin:0} \
             #r{display:flow-root;margin:0} \
             #f{float:left;width:100px;height:60px;margin:0} \
             p{margin:0;font-size:10px;line-height:20px}",
        );
        let m = FixedMeasurer { per: 10.0 };
        let root = layout(&doc, &t, 300.0, &m, &NoImages);
        let s = box_for(&root, find_id(&doc, "s")).unwrap();
        let lines = line_boxes(s);
        // The sibling's first line is at full width starting at x=0 — the
        // flow-root's float did NOT reduce it.
        assert_eq!(lines[0].dimensions.content.x, s.dimensions.content.x);
        assert_eq!(lines[0].dimensions.content.width, 300.0);
    }

    // --- E2-M2: position relative / absolute / fixed ---

    #[test]
    fn relative_shifts_paint_only_sibling_reserved() {
        // #a is relative left:20 top:10; #b follows. #a paints offset; #b's y is
        // the same as if #a had no offset (space reserved).
        let css_rel = "body{margin:0} #a{position:relative;left:20px;top:10px;height:30px;margin:0} #b{height:10px;margin:0}";
        let css_base = "body{margin:0} #a{height:30px;margin:0} #b{height:10px;margin:0}";
        let html = "<html><body><div id='a'>x</div><div id='b'>y</div></body></html>";

        let (doc, t) = build(html, css_rel);
        let root = layout(&doc, &t, 300.0, &DefaultMeasurer, &NoImages);
        let a = box_for(&root, find_id(&doc, "a")).unwrap();
        let b = box_for(&root, find_id(&doc, "b")).unwrap();

        let (doc0, t0) = build(html, css_base);
        let root0 = layout(&doc0, &t0, 300.0, &DefaultMeasurer, &NoImages);
        let a0 = box_for(&root0, find_id(&doc0, "a")).unwrap();
        let b0 = box_for(&root0, find_id(&doc0, "b")).unwrap();

        // a shifted by (20,10) vs the baseline position.
        assert_eq!(a.dimensions.content.x, a0.dimensions.content.x + 20.0);
        assert_eq!(a.dimensions.content.y, a0.dimensions.content.y + 10.0);
        // b unmoved (space reserved by a's pre-translation slot).
        assert_eq!(b.dimensions.content.y, b0.dimensions.content.y);
    }

    #[test]
    fn absolute_within_relative_parent() {
        // #c{absolute;top:10;left:15;w30;h20} inside #p{relative;padding:5}.
        // c.margin_box top-left == p.padding_box origin + (15,10). c does not
        // advance p's in-flow height: a static sibling sits at top of p.
        let (doc, t) = build(
            "<html><body><div id='p'>\
             <div id='s'>s</div>\
             <div id='c'>c</div>\
             </div></body></html>",
            "body{margin:0} #p{position:relative;padding:5px;margin:0} \
             #s{height:8px;margin:0} \
             #c{position:absolute;top:10px;left:15px;width:30px;height:20px;margin:0}",
        );
        let root = layout(&doc, &t, 300.0, &DefaultMeasurer, &NoImages);
        let p = box_for(&root, find_id(&doc, "p")).unwrap();
        let c = box_for(&root, find_id(&doc, "c")).unwrap();
        let s = box_for(&root, find_id(&doc, "s")).unwrap();
        let pad = p.dimensions.padding_box();
        assert_eq!(c.dimensions.margin_box().x, pad.x + 15.0);
        assert_eq!(c.dimensions.margin_box().y, pad.y + 10.0);
        assert_eq!(c.dimensions.content.width, 30.0);
        // static sibling sits at the top of p's content (abs c did not advance).
        assert_eq!(s.dimensions.content.y, p.dimensions.content.y);
    }

    // --- E71-M1: CSS Anchor Positioning ---

    #[test]
    fn anchor_positions_tooltip_at_bottom_left() {
        // #a is an anchor (anchor-name:--a) placed at a known offset. #t is an
        // abspos box anchored to it: top=anchor bottom, left=anchor left.
        let (doc, t) = build(
            "<html><body>\
             <div id='a'>a</div>\
             <div id='t'>t</div>\
             </body></html>",
            "body{margin:0} \
             #a{position:relative;left:40px;top:30px;width:80px;height:40px;margin:0;anchor-name:--a} \
             #t{position:absolute;width:60px;height:10px;margin:0;\
                position-anchor:--a;top:anchor(--a bottom);left:anchor(--a left)}",
        );
        let root = layout(&doc, &t, 320.0, &DefaultMeasurer, &NoImages);
        let a = box_for(&root, find_id(&doc, "a")).unwrap();
        let tip = box_for(&root, find_id(&doc, "t")).unwrap();
        let ab = a.dimensions.border_box();
        let tb = tip.dimensions.border_box();
        assert_eq!(tb.y, ab.y + ab.height); // tooltip top == anchor bottom
        assert_eq!(tb.x, ab.x); // tooltip left == anchor left
    }

    #[test]
    fn anchor_right_aligns_box_right_edge() {
        let (doc, t) = build(
            "<html><body>\
             <div id='a'>a</div>\
             <div id='t'>t</div>\
             </body></html>",
            "body{margin:0} \
             #a{position:relative;left:40px;top:30px;width:80px;height:40px;margin:0;anchor-name:--a} \
             #t{position:absolute;width:30px;height:10px;margin:0;\
                position-anchor:--a;top:anchor(--a top);right:anchor(--a right)}",
        );
        let root = layout(&doc, &t, 320.0, &DefaultMeasurer, &NoImages);
        let a = box_for(&root, find_id(&doc, "a")).unwrap();
        let tip = box_for(&root, find_id(&doc, "t")).unwrap();
        let ab = a.dimensions.border_box();
        let tb = tip.dimensions.border_box();
        // tooltip right edge aligns to anchor right edge.
        assert_eq!(tb.x + tb.width, ab.x + ab.width);
        assert_eq!(tb.y, ab.y); // top:anchor top
    }

    #[test]
    fn anchor_absent_regression_plain_insets() {
        // No anchoring: plain top/left position exactly as before.
        let (doc, t) = build(
            "<html><body><div id='c'>c</div></body></html>",
            "body{margin:0} #c{position:absolute;top:10px;left:20px;width:20px;height:20px;margin:0}",
        );
        let root = layout(&doc, &t, 300.0, &DefaultMeasurer, &NoImages);
        let c = box_for(&root, find_id(&doc, "c")).unwrap();
        assert_eq!(c.dimensions.margin_box().x, 20.0);
        assert_eq!(c.dimensions.margin_box().y, 10.0);
    }

    // --- E71-M2: position-area ---

    #[test]
    fn position_area_bottom_right() {
        // box placed in the lower-right region: top == anchor bottom, left == anchor right.
        let (doc, t) = build(
            "<html><body>\
             <div id='a'>a</div>\
             <div id='t'>t</div>\
             </body></html>",
            "body{margin:0} \
             #a{position:relative;left:40px;top:30px;width:80px;height:40px;margin:0;anchor-name:--a} \
             #t{position:absolute;width:20px;height:10px;margin:0;\
                position-anchor:--a;position-area:bottom right}",
        );
        let root = layout(&doc, &t, 320.0, &DefaultMeasurer, &NoImages);
        let a = box_for(&root, find_id(&doc, "a")).unwrap();
        let tip = box_for(&root, find_id(&doc, "t")).unwrap();
        let ab = a.dimensions.border_box();
        let tb = tip.dimensions.border_box();
        assert_eq!(tb.y, ab.y + ab.height); // box top == anchor bottom
        assert_eq!(tb.x, ab.x + ab.width); // box left == anchor right
    }

    #[test]
    fn position_area_top_center() {
        // above the anchor, in the middle of it.
        let (doc, t) = build(
            "<html><body>\
             <div id='a'>a</div>\
             <div id='t'>t</div>\
             </body></html>",
            "body{margin:0} \
             #a{position:relative;left:40px;top:30px;width:80px;height:40px;margin:0;anchor-name:--a} \
             #t{position:absolute;width:20px;height:10px;margin:0;\
                position-anchor:--a;position-area:top center}",
        );
        let root = layout(&doc, &t, 320.0, &DefaultMeasurer, &NoImages);
        let a = box_for(&root, find_id(&doc, "a")).unwrap();
        let tip = box_for(&root, find_id(&doc, "t")).unwrap();
        let ab = a.dimensions.border_box();
        let tb = tip.dimensions.border_box();
        assert_eq!(tb.y + tb.height, ab.y); // box bottom == anchor top (above)
        assert_eq!(tb.x + tb.width / 2.0, ab.x + ab.width / 2.0);
    }

    #[test]
    fn position_area_left_single() {
        // single keyword `left`: box to the left (right edge at anchor left),
        // the other axis is `span-all`: around the middle of the anchor.
        let (doc, t) = build(
            "<html><body>\
             <div id='a'>a</div>\
             <div id='t'>t</div>\
             </body></html>",
            "body{margin:0} \
             #a{position:relative;left:40px;top:30px;width:80px;height:40px;margin:0;anchor-name:--a} \
             #t{position:absolute;width:20px;height:10px;margin:0;\
                position-anchor:--a;position-area:left}",
        );
        let root = layout(&doc, &t, 320.0, &DefaultMeasurer, &NoImages);
        let a = box_for(&root, find_id(&doc, "a")).unwrap();
        let tip = box_for(&root, find_id(&doc, "t")).unwrap();
        let ab = a.dimensions.border_box();
        let tb = tip.dimensions.border_box();
        assert_eq!(tb.x + tb.width, ab.x); // box right edge == anchor left
        assert_eq!(tb.y + tb.height / 2.0, ab.y + ab.height / 2.0);
    }

    // --- E71-M3: anchor-size() / position-try flip ---

    #[test]
    fn anchor_size_width_matches_anchor_width() {
        // #t width:anchor-size(--a width) → used width == anchor's width (80).
        let (doc, t) = build(
            "<html><body>\
             <div id='a'>a</div>\
             <div id='t'>t</div>\
             </body></html>",
            "body{margin:0} \
             #a{position:relative;left:40px;top:30px;width:80px;height:40px;margin:0;anchor-name:--a} \
             #t{position:absolute;height:10px;margin:0;\
                position-anchor:--a;width:anchor-size(--a width);top:anchor(--a top);left:anchor(--a left)}",
        );
        let root = layout(&doc, &t, 320.0, &DefaultMeasurer, &NoImages);
        let tip = box_for(&root, find_id(&doc, "t")).unwrap();
        assert_eq!(tip.dimensions.content.width, 80.0);
    }

    #[test]
    fn anchor_size_height_matches_anchor_height() {
        let (doc, t) = build(
            "<html><body>\
             <div id='a'>a</div>\
             <div id='t'>t</div>\
             </body></html>",
            "body{margin:0} \
             #a{position:relative;left:40px;top:30px;width:80px;height:40px;margin:0;anchor-name:--a} \
             #t{position:absolute;width:20px;margin:0;\
                position-anchor:--a;height:anchor-size(--a height);top:anchor(--a top);left:anchor(--a left)}",
        );
        let root = layout(&doc, &t, 320.0, &DefaultMeasurer, &NoImages);
        let tip = box_for(&root, find_id(&doc, "t")).unwrap();
        assert_eq!(tip.dimensions.content.height, 40.0);
    }

    #[test]
    fn position_try_flip_block_below_on_top_overflow() {
        // Anchor at the very top of the CB. position-area:top center would place
        // the box ABOVE the anchor → its top < cb.y (overflows). With
        // position-try:flip-block the box flips BELOW (top == anchor bottom).
        let css_flip = "body{margin:0} \
             #a{position:relative;left:40px;top:0px;width:80px;height:40px;margin:0;anchor-name:--a} \
             #t{position:absolute;width:20px;height:30px;margin:0;\
                position-anchor:--a;position-area:top center;position-try:flip-block}";
        let css_noflip = "body{margin:0} \
             #a{position:relative;left:40px;top:0px;width:80px;height:40px;margin:0;anchor-name:--a} \
             #t{position:absolute;width:20px;height:30px;margin:0;\
                position-anchor:--a;position-area:top center}";
        let html = "<html><body>\
             <div id='a'>a</div>\
             <div id='t'>t</div>\
             </body></html>";

        let (doc, t) = build(html, css_flip);
        let root = layout(&doc, &t, 320.0, &DefaultMeasurer, &NoImages);
        let a = box_for(&root, find_id(&doc, "a")).unwrap();
        let tip = box_for(&root, find_id(&doc, "t")).unwrap();
        let ab = a.dimensions.border_box();
        let tb = tip.dimensions.border_box();
        // flipped BELOW: box top == anchor bottom, and no longer overflows top.
        assert_eq!(tb.y, ab.y + ab.height);
        assert!(tb.y >= 0.0);

        // Without position-try, it stays in the containing block and covers the anchor
        // (CSS Align 3 §4.4.1).
        let (doc0, t0) = build(html, css_noflip);
        let root0 = layout(&doc0, &t0, 320.0, &DefaultMeasurer, &NoImages);
        let a0 = box_for(&root0, find_id(&doc0, "a")).unwrap();
        let tip0 = box_for(&root0, find_id(&doc0, "t")).unwrap();
        let ab0 = a0.dimensions.border_box();
        let tb0 = tip0.dimensions.border_box();
        assert_eq!(tb0.y, 0.0);
        assert!(tb0.y + tb0.height > ab0.y);
    }

    #[test]
    fn absolute_no_positioned_ancestor_uses_viewport() {
        let (doc, t) = build(
            "<html><body><div id='c'>c</div></body></html>",
            "body{margin:0} #c{position:absolute;top:0;left:0;width:20px;height:20px;margin:0}",
        );
        let root = layout(&doc, &t, 300.0, &DefaultMeasurer, &NoImages);
        let c = box_for(&root, find_id(&doc, "c")).unwrap();
        assert_eq!(c.dimensions.margin_box().x, 0.0);
        assert_eq!(c.dimensions.margin_box().y, 0.0);
    }

    #[test]
    fn fixed_positioned_against_viewport() {
        // #f{fixed;top:5;right:5;width:20} inside a relative parent → still uses
        // the viewport, so its margin-box right edge == viewport_width - 5.
        let (doc, t) = build(
            "<html><body><div id='p'>\
             <div id='f'>f</div>\
             </div></body></html>",
            "body{margin:0} #p{position:relative;margin:20px;padding:10px} \
             #f{position:fixed;top:5px;right:5px;width:20px;height:20px;margin:0}",
        );
        let root = layout(&doc, &t, 300.0, &DefaultMeasurer, &NoImages);
        let f = box_for(&root, find_id(&doc, "f")).unwrap();
        assert_eq!(
            f.dimensions.margin_box().x + f.dimensions.margin_box().width,
            300.0 - 5.0
        );
        assert_eq!(f.dimensions.margin_box().y, 5.0);
    }

    #[test]
    fn float_does_not_advance_parent_height_no_regression_inflow() {
        // Sanity: an in-flow-only doc lays out identically whether or not the M2
        // float machinery is present (regression guard within layout).
        let html = "<html><body><div id='a'>x</div><div id='b'>y</div></body></html>";
        let (doc, t) = build(html, "body{margin:0} div{margin:0;height:20px}");
        let root = layout(&doc, &t, 300.0, &DefaultMeasurer, &NoImages);
        let a = box_for(&root, find_id(&doc, "a")).unwrap();
        let b = box_for(&root, find_id(&doc, "b")).unwrap();
        assert_eq!(a.dimensions.content.y, 0.0);
        assert_eq!(b.dimensions.content.y, 20.0);
    }

    // --- E2-M3: flexbox ---

    /// Three children of a 300-wide flex container with the given per-child CSS.
    fn flex3(container_css: &str, item_css: &str) -> (Document, StyledTree) {
        build(
            "<html><body><div id='f'>\
             <div id='a'>a</div><div id='b'>b</div><div id='c'>c</div>\
             </div></body></html>",
            &format!(
                "body{{margin:0}} #f{{margin:0;display:flex;width:300px;height:100px;{container_css}}} \
                 #a,#b,#c{{margin:0;{item_css}}}"
            ),
        )
    }

    fn flex_xs(root: &LayoutBox, doc: &Document) -> Vec<f32> {
        ["a", "b", "c"]
            .iter()
            .map(|id| {
                box_for(root, find_id(doc, id))
                    .unwrap()
                    .dimensions
                    .content
                    .x
            })
            .collect()
    }
    fn flex_ws(root: &LayoutBox, doc: &Document) -> Vec<f32> {
        ["a", "b", "c"]
            .iter()
            .map(|id| {
                box_for(root, find_id(doc, id))
                    .unwrap()
                    .dimensions
                    .content
                    .width
            })
            .collect()
    }

    #[test]
    fn flex_three_items_split_equally() {
        let (doc, t) = flex3("", "flex:1 1 0");
        let root = layout(&doc, &t, 300.0, &DefaultMeasurer, &NoImages);
        assert_eq!(flex_ws(&root, &doc), vec![100.0, 100.0, 100.0]);
        assert_eq!(flex_xs(&root, &doc), vec![0.0, 100.0, 200.0]);
    }

    #[test]
    fn flex_three_items_split_with_gap() {
        // gap:30 → (300 - 60)/3 = 80; x = 0, 110, 220.
        let (doc, t) = flex3("gap:30px", "flex:1 1 0");
        let root = layout(&doc, &t, 300.0, &DefaultMeasurer, &NoImages);
        assert_eq!(flex_ws(&root, &doc), vec![80.0, 80.0, 80.0]);
        assert_eq!(flex_xs(&root, &doc), vec![0.0, 110.0, 220.0]);
    }

    #[test]
    fn flex_grow_1_vs_2() {
        // Container 300, two items basis 0, grow 1 and 2 → 100 and 200.
        let (doc, t) = build(
            "<html><body><div id='f'>\
             <div id='a'>a</div><div id='b'>b</div></div></body></html>",
            "body{margin:0} #f{margin:0;display:flex;width:300px;height:50px} \
             #a{margin:0;flex:1 1 0} #b{margin:0;flex:2 1 0}",
        );
        let root = layout(&doc, &t, 300.0, &DefaultMeasurer, &NoImages);
        let a = box_for(&root, find_id(&doc, "a")).unwrap();
        let b = box_for(&root, find_id(&doc, "b")).unwrap();
        assert_eq!(a.dimensions.content.width, 100.0);
        assert_eq!(b.dimensions.content.width, 200.0);
        assert_eq!(b.dimensions.content.x, 100.0);
    }

    #[test]
    fn flex_shrink_proportional() {
        // Container 100, two items width 80, shrink 1 → each shrinks 30 → 50, 50.
        let (doc, t) = build(
            "<html><body><div id='f'>\
             <div id='a'>a</div><div id='b'>b</div></div></body></html>",
            "body{margin:0} #f{margin:0;display:flex;width:100px;height:50px} \
             #a{margin:0;width:80px} #b{margin:0;width:80px}",
        );
        let root = layout(&doc, &t, 300.0, &DefaultMeasurer, &NoImages);
        let a = box_for(&root, find_id(&doc, "a")).unwrap();
        let b = box_for(&root, find_id(&doc, "b")).unwrap();
        assert_eq!(a.dimensions.content.width, 50.0);
        assert_eq!(b.dimensions.content.width, 50.0);
    }

    #[test]
    fn flex_shrink_zero_keeps_size() {
        // Container 100, A width 80 shrink 0, B width 80 shrink 1 → A 80, B 20.
        let (doc, t) = build(
            "<html><body><div id='f'>\
             <div id='a'>a</div><div id='b'>b</div></div></body></html>",
            "body{margin:0} #f{margin:0;display:flex;width:100px;height:50px} \
             #a{margin:0;width:80px;flex-shrink:0} #b{margin:0;width:80px;flex-shrink:1}",
        );
        let root = layout(&doc, &t, 300.0, &DefaultMeasurer, &NoImages);
        let a = box_for(&root, find_id(&doc, "a")).unwrap();
        let b = box_for(&root, find_id(&doc, "b")).unwrap();
        assert_eq!(a.dimensions.content.width, 80.0);
        assert_eq!(b.dimensions.content.width, 20.0);
    }

    #[test]
    fn justify_content_center() {
        // Container 300, two items width 50, no grow → lead 100 → x 100, 150.
        let (doc, t) = build(
            "<html><body><div id='f'>\
             <div id='a'>a</div><div id='b'>b</div></div></body></html>",
            "body{margin:0} #f{margin:0;display:flex;width:300px;height:50px;justify-content:center} \
             #a{margin:0;width:50px} #b{margin:0;width:50px}",
        );
        let root = layout(&doc, &t, 300.0, &DefaultMeasurer, &NoImages);
        let a = box_for(&root, find_id(&doc, "a")).unwrap();
        let b = box_for(&root, find_id(&doc, "b")).unwrap();
        assert_eq!(a.dimensions.content.x, 100.0);
        assert_eq!(b.dimensions.content.x, 150.0);
    }

    #[test]
    fn justify_content_space_between() {
        // Container 300, three items width 50 → between 75 → x 0, 125, 250.
        let (doc, t) = flex3("justify-content:space-between", "width:50px");
        let root = layout(&doc, &t, 300.0, &DefaultMeasurer, &NoImages);
        assert_eq!(flex_xs(&root, &doc), vec![0.0, 125.0, 250.0]);
    }

    #[test]
    fn justify_content_space_around() {
        // Container 300, two items width 50 → leftover 200, between 100, lead 50.
        let (doc, t) = build(
            "<html><body><div id='f'>\
             <div id='a'>a</div><div id='b'>b</div></div></body></html>",
            "body{margin:0} #f{margin:0;display:flex;width:300px;height:50px;justify-content:space-around} \
             #a{margin:0;width:50px} #b{margin:0;width:50px}",
        );
        let root = layout(&doc, &t, 300.0, &DefaultMeasurer, &NoImages);
        let a = box_for(&root, find_id(&doc, "a")).unwrap();
        let b = box_for(&root, find_id(&doc, "b")).unwrap();
        assert_eq!(a.dimensions.content.x, 50.0);
        assert_eq!(b.dimensions.content.x, 200.0);
    }

    #[test]
    fn justify_content_space_evenly() {
        // Container 300, two items width 50 → between 200/3, lead 200/3.
        let (doc, t) = build(
            "<html><body><div id='f'>\
             <div id='a'>a</div><div id='b'>b</div></div></body></html>",
            "body{margin:0} #f{margin:0;display:flex;width:300px;height:50px;justify-content:space-evenly} \
             #a{margin:0;width:50px} #b{margin:0;width:50px}",
        );
        let root = layout(&doc, &t, 300.0, &DefaultMeasurer, &NoImages);
        let a = box_for(&root, find_id(&doc, "a")).unwrap();
        let b = box_for(&root, find_id(&doc, "b")).unwrap();
        assert!((a.dimensions.content.x - 200.0 / 3.0).abs() < 0.01);
        assert!((b.dimensions.content.x - (200.0 / 3.0 + 50.0 + 200.0 / 3.0)).abs() < 0.01);
    }

    #[test]
    fn align_items_center_cross() {
        // Row container height 100, item height 40 → content.y = 30 (centered).
        let (doc, t) = build(
            "<html><body><div id='f'>\
             <div id='a'>a</div></div></body></html>",
            "body{margin:0} #f{margin:0;display:flex;width:200px;height:100px;align-items:center} \
             #a{margin:0;width:50px;height:40px}",
        );
        let root = layout(&doc, &t, 300.0, &DefaultMeasurer, &NoImages);
        let a = box_for(&root, find_id(&doc, "a")).unwrap();
        assert_eq!(a.dimensions.content.y, 30.0);
    }

    #[test]
    fn align_items_stretch_default() {
        // Row container height 100. Item A auto height → fills 100; B height 40.
        let (doc, t) = build(
            "<html><body><div id='f'>\
             <div id='a'>a</div><div id='b'>b</div></div></body></html>",
            "body{margin:0} #f{margin:0;display:flex;width:200px;height:100px} \
             #a{margin:0;width:50px} #b{margin:0;width:50px;height:40px}",
        );
        let root = layout(&doc, &t, 300.0, &DefaultMeasurer, &NoImages);
        let a = box_for(&root, find_id(&doc, "a")).unwrap();
        let b = box_for(&root, find_id(&doc, "b")).unwrap();
        assert_eq!(a.dimensions.content.height, 100.0);
        assert_eq!(b.dimensions.content.height, 40.0);
    }

    #[test]
    fn align_self_override() {
        // Container align-items flex-start; A overrides to flex-end → A at bottom.
        let (doc, t) = build(
            "<html><body><div id='f'>\
             <div id='a'>a</div><div id='b'>b</div></div></body></html>",
            "body{margin:0} #f{margin:0;display:flex;width:200px;height:100px;align-items:flex-start} \
             #a{margin:0;width:50px;height:40px;align-self:flex-end} \
             #b{margin:0;width:50px;height:40px}",
        );
        let root = layout(&doc, &t, 300.0, &DefaultMeasurer, &NoImages);
        let a = box_for(&root, find_id(&doc, "a")).unwrap();
        let b = box_for(&root, find_id(&doc, "b")).unwrap();
        // A flex-end: y = 100 - 40 = 60. B flex-start: y = 0.
        assert_eq!(a.dimensions.content.y, 60.0);
        assert_eq!(b.dimensions.content.y, 0.0);
    }

    #[test]
    fn flex_direction_column_stacks() {
        // Column, three items height 30, gap 0 → y = 0, 30, 60; container h 90.
        let (doc, t) = build(
            "<html><body><div id='f'>\
             <div id='a'>a</div><div id='b'>b</div><div id='c'>c</div></div></body></html>",
            "body{margin:0} #f{margin:0;display:flex;flex-direction:column;width:200px} \
             #a,#b,#c{margin:0;height:30px}",
        );
        let root = layout(&doc, &t, 300.0, &DefaultMeasurer, &NoImages);
        let ys: Vec<f32> = ["a", "b", "c"]
            .iter()
            .map(|id| {
                box_for(&root, find_id(&doc, id))
                    .unwrap()
                    .dimensions
                    .content
                    .y
            })
            .collect();
        assert_eq!(ys, vec![0.0, 30.0, 60.0]);
        let f = box_for(&root, find_id(&doc, "f")).unwrap();
        assert_eq!(f.dimensions.content.height, 90.0);
    }

    #[test]
    fn flex_direction_row_reverse() {
        // Two items width 50 in container 300 → first DOM child sits at the right.
        let (doc, t) = build(
            "<html><body><div id='f'>\
             <div id='a'>a</div><div id='b'>b</div></div></body></html>",
            "body{margin:0} #f{margin:0;display:flex;flex-direction:row-reverse;width:300px;height:50px} \
             #a{margin:0;width:50px} #b{margin:0;width:50px}",
        );
        let root = layout(&doc, &t, 300.0, &DefaultMeasurer, &NoImages);
        let a = box_for(&root, find_id(&doc, "a")).unwrap();
        let b = box_for(&root, find_id(&doc, "b")).unwrap();
        // row-reverse: first DOM child (a) at the main-start = right end.
        assert!(a.dimensions.content.x > b.dimensions.content.x);
        assert_eq!(a.dimensions.content.x, 250.0);
        assert_eq!(b.dimensions.content.x, 200.0);
    }

    #[test]
    fn flex_direction_column_reverse_auto_height() {
        // column-reverse, auto height, two items height 30 → first DOM child (a) at
        // the bottom, b above it; container content height 60; both Ys non-negative.
        let (doc, t) = build(
            "<html><body><div id='f'>\
             <div id='a'>a</div><div id='b'>b</div></div></body></html>",
            "body{margin:0} #f{margin:0;display:flex;flex-direction:column-reverse;width:200px} \
             #a{margin:0;height:30px} #b{margin:0;height:30px}",
        );
        let root = layout(&doc, &t, 300.0, &DefaultMeasurer, &NoImages);
        let a = box_for(&root, find_id(&doc, "a")).unwrap();
        let b = box_for(&root, find_id(&doc, "b")).unwrap();
        // Reversed: a (first DOM child) sits at the bottom, b above.
        assert_eq!(a.dimensions.content.y, 30.0);
        assert_eq!(b.dimensions.content.y, 0.0);
        assert!(a.dimensions.content.y >= 0.0);
        assert!(b.dimensions.content.y >= 0.0);
        let f = box_for(&root, find_id(&doc, "f")).unwrap();
        assert_eq!(f.dimensions.content.height, 60.0);
    }

    #[test]
    fn flex_direction_column_reverse_explicit_height() {
        // column-reverse with explicit height: items still mirror against the
        // container main size, anchored to the bottom (regression guard).
        let (doc, t) = build(
            "<html><body><div id='f'>\
             <div id='a'>a</div><div id='b'>b</div></div></body></html>",
            "body{margin:0} #f{margin:0;display:flex;flex-direction:column-reverse;width:200px;height:100px} \
             #a{margin:0;height:30px} #b{margin:0;height:30px}",
        );
        let root = layout(&doc, &t, 300.0, &DefaultMeasurer, &NoImages);
        let a = box_for(&root, find_id(&doc, "a")).unwrap();
        let b = box_for(&root, find_id(&doc, "b")).unwrap();
        // Mirrored against 100px: a at bottom (70), b above it (40).
        assert_eq!(a.dimensions.content.y, 70.0);
        assert_eq!(b.dimensions.content.y, 40.0);
        let f = box_for(&root, find_id(&doc, "f")).unwrap();
        assert_eq!(f.dimensions.content.height, 100.0);
    }

    #[test]
    fn flex_direction_row_reverse_unaffected() {
        // Sanity: row-reverse main axis is the definite content width; positions
        // unchanged by the column-reverse fix.
        let (doc, t) = build(
            "<html><body><div id='f'>\
             <div id='a'>a</div><div id='b'>b</div></div></body></html>",
            "body{margin:0} #f{margin:0;display:flex;flex-direction:row-reverse;width:300px;height:50px} \
             #a{margin:0;width:50px} #b{margin:0;width:50px}",
        );
        let root = layout(&doc, &t, 300.0, &DefaultMeasurer, &NoImages);
        let a = box_for(&root, find_id(&doc, "a")).unwrap();
        let b = box_for(&root, find_id(&doc, "b")).unwrap();
        assert_eq!(a.dimensions.content.x, 250.0);
        assert_eq!(b.dimensions.content.x, 200.0);
    }

    #[test]
    fn flex_wrap_second_line() {
        // Container 250, three items width 100, wrap → two on line 0, third wraps.
        let (doc, t) = build(
            "<html><body><div id='f'>\
             <div id='a'>a</div><div id='b'>b</div><div id='c'>c</div></div></body></html>",
            "body{margin:0} #f{margin:0;display:flex;flex-wrap:wrap;width:250px} \
             #a,#b,#c{margin:0;width:100px;height:20px}",
        );
        let root = layout(&doc, &t, 300.0, &DefaultMeasurer, &NoImages);
        let a = box_for(&root, find_id(&doc, "a")).unwrap();
        let b = box_for(&root, find_id(&doc, "b")).unwrap();
        let c = box_for(&root, find_id(&doc, "c")).unwrap();
        assert_eq!(a.dimensions.content.x, 0.0);
        assert_eq!(b.dimensions.content.x, 100.0);
        assert_eq!(a.dimensions.content.y, 0.0);
        assert_eq!(b.dimensions.content.y, 0.0);
        // Third wraps to line 1.
        assert_eq!(c.dimensions.content.x, 0.0);
        assert_eq!(c.dimensions.content.y, 20.0);
        let f = box_for(&root, find_id(&doc, "f")).unwrap();
        assert_eq!(f.dimensions.content.height, 40.0);
    }

    #[test]
    fn flex_wrap_row_gap_between_lines() {
        // Cross-axis regression: row-gap inserts space between wrapped lines.
        // Same as flex_wrap_second_line but with row-gap:15 → line 1 at y=35,
        // container height = 20 + 15 + 20 = 55.
        let (doc, t) = build(
            "<html><body><div id='f'>\
             <div id='a'>a</div><div id='b'>b</div><div id='c'>c</div></div></body></html>",
            "body{margin:0} #f{margin:0;display:flex;flex-wrap:wrap;width:250px;row-gap:15px} \
             #a,#b,#c{margin:0;width:100px;height:20px}",
        );
        let root = layout(&doc, &t, 300.0, &DefaultMeasurer, &NoImages);
        let c = box_for(&root, find_id(&doc, "c")).unwrap();
        assert_eq!(c.dimensions.content.y, 35.0);
        let f = box_for(&root, find_id(&doc, "f")).unwrap();
        assert_eq!(f.dimensions.content.height, 55.0);
    }

    // --- E18-M1: aspect-ratio ---

    #[test]
    fn aspect_ratio_16_9_from_width() {
        // width:320 + aspect-ratio:16/9 → height = 320 / (16/9) = 180.
        let (doc, t) = build(
            "<html><body><div id='a'></div></body></html>",
            "body{margin:0} #a{margin:0;width:320px;aspect-ratio:16/9}",
        );
        let root = layout(&doc, &t, 800.0, &DefaultMeasurer, &NoImages);
        let a = box_for(&root, find_id(&doc, "a")).unwrap();
        assert_eq!(a.dimensions.content.height, 180.0);
    }

    #[test]
    fn aspect_ratio_square_from_width() {
        // width:200 + aspect-ratio:1 → height 200.
        let (doc, t) = build(
            "<html><body><div id='a'></div></body></html>",
            "body{margin:0} #a{margin:0;width:200px;aspect-ratio:1}",
        );
        let root = layout(&doc, &t, 800.0, &DefaultMeasurer, &NoImages);
        let a = box_for(&root, find_id(&doc, "a")).unwrap();
        assert_eq!(a.dimensions.content.height, 200.0);
    }

    #[test]
    fn aspect_ratio_reverse_from_height() {
        // height:100 + width:auto + aspect-ratio:2 → width = 100 * 2 = 200.
        let (doc, t) = build(
            "<html><body><div id='a'></div></body></html>",
            "body{margin:0} #a{margin:0;height:100px;width:auto;aspect-ratio:2}",
        );
        let root = layout(&doc, &t, 800.0, &DefaultMeasurer, &NoImages);
        let a = box_for(&root, find_id(&doc, "a")).unwrap();
        assert_eq!(a.dimensions.content.width, 200.0);
    }

    #[test]
    fn aspect_ratio_reverse_border_box_uses_content_height() {
        // E119-M1: border-box height:100 with 10px padding each side → the
        // border box 200 wide (the ratio sizes the box `box-sizing` names),
        // content 180.
        let (doc, t) = build(
            "<html><body><div id='a'></div></body></html>",
            "body{margin:0} #a{margin:0;box-sizing:border-box;height:100px;\
             padding:10px;width:auto;aspect-ratio:2}",
        );
        let root = layout(&doc, &t, 800.0, &DefaultMeasurer, &NoImages);
        let a = box_for(&root, find_id(&doc, "a")).unwrap();
        assert_eq!(a.dimensions.content.width, 180.0);
    }

    #[test]
    fn aspect_ratio_derived_height_clamped_by_max() {
        // width:300 + aspect-ratio:1 → derived height 300, clamped by max-height:100.
        let (doc, t) = build(
            "<html><body><div id='a'></div></body></html>",
            "body{margin:0} #a{margin:0;width:300px;aspect-ratio:1;max-height:100px}",
        );
        let root = layout(&doc, &t, 800.0, &DefaultMeasurer, &NoImages);
        let a = box_for(&root, find_id(&doc, "a")).unwrap();
        assert_eq!(a.dimensions.content.height, 100.0);
    }

    /// E119-M1 / M2: an `auto` width gets a height from the ratio; content
    /// taller grows it; a max-height transfers to the width; a min-content
    /// container holds a ratio box of a definite height.
    #[test]
    fn aspect_ratio_auto_width_transfers_and_contributes() {
        let (doc, t) = build(
            "<html><body><div id='a'></div><div id='b'><div style='height:150px'></div></div>\
             <div id='c'></div><div id='d'><div id='e'></div></div></body></html>",
            "body{margin:0;width:200px} div{margin:0} #a,#b{aspect-ratio:2} \
             #c{aspect-ratio:1;max-height:50px} #d{width:min-content} \
             #e{height:30px;aspect-ratio:3}",
        );
        let root = layout(&doc, &t, 800.0, &DefaultMeasurer, &NoImages);
        let size = |id| {
            let c = box_for(&root, find_id(&doc, id)).unwrap().dimensions.content;
            (c.width, c.height)
        };
        assert_eq!(size("a"), (200.0, 100.0));
        assert_eq!(size("b"), (200.0, 150.0));
        assert_eq!(size("c"), (50.0, 50.0));
        assert_eq!(size("d").0, 90.0);
    }

    /// E119-M3: an absolutely positioned box between four insets takes its
    /// width from them and its height from the ratio; `auto` margins centre
    /// a width the ratio gives.
    #[test]
    fn aspect_ratio_abspos_and_auto_margins() {
        let (doc, t) = build(
            "<html><body><div id='p'><div id='a'></div></div><div id='b'></div></body></html>",
            "body{margin:0;width:200px} #p{position:relative;width:100px;height:500px} \
             #a{position:absolute;inset:0;aspect-ratio:2} \
             #b{height:50px;aspect-ratio:1;margin:0 auto}",
        );
        let root = layout(&doc, &t, 800.0, &DefaultMeasurer, &NoImages);
        let a = box_for(&root, find_id(&doc, "a")).unwrap().dimensions;
        assert_eq!((a.content.width, a.content.height), (100.0, 50.0));
        let b = box_for(&root, find_id(&doc, "b")).unwrap().dimensions;
        assert_eq!((b.content.x, b.content.width), (75.0, 50.0));
    }

    /// E119-M4: a row flex item's own height gives its base size through the
    /// ratio; a column item's width follows its flexed height.
    #[test]
    fn aspect_ratio_flex_items() {
        let (doc, t) = build(
            "<html><body><div id='r'><div id='a'></div></div>\
             <div id='c'><div id='b'></div><div id='f'></div></div></body></html>",
            "body{margin:0} #r{display:flex} #a{height:40px;aspect-ratio:2;min-width:0} \
             #c{display:flex;flex-direction:column;align-items:start;height:100px} \
             #b{aspect-ratio:1;flex:1 0 0} #f{flex:1 0 0}",
        );
        let root = layout(&doc, &t, 800.0, &DefaultMeasurer, &NoImages);
        let size = |id| {
            let c = box_for(&root, find_id(&doc, id)).unwrap().dimensions.content;
            (c.width, c.height)
        };
        assert_eq!(size("a"), (80.0, 40.0));
        assert_eq!(size("b"), (50.0, 50.0));
    }

    /// E119-M5: a grid item with a ratio and a height takes its width from
    /// them; an inline-flex container holds a stretched ratio item.
    #[test]
    fn aspect_ratio_grid_item_and_inline_flex() {
        let (doc, t) = build(
            "<html><body><div id='g'><div id='a'></div></div>\
             <div id='f'><div id='b'></div></div></body></html>",
            "body{margin:0} #g{display:grid} #a{height:30px;aspect-ratio:2} \
             #f{display:inline-flex;height:40px} #b{aspect-ratio:1}",
        );
        let root = layout(&doc, &t, 800.0, &DefaultMeasurer, &NoImages);
        let width = |id| box_for(&root, find_id(&doc, id)).unwrap().dimensions.content.width;
        assert_eq!(width("a"), 60.0);
        assert_eq!((width("b"), width("f")), (40.0, 40.0));
    }

    #[test]
    fn aspect_ratio_ignored_when_height_explicit() {
        // Explicit height wins over the ratio (height auto is required to derive).
        let (doc, t) = build(
            "<html><body><div id='a'></div></body></html>",
            "body{margin:0} #a{margin:0;width:320px;height:50px;aspect-ratio:16/9}",
        );
        let root = layout(&doc, &t, 800.0, &DefaultMeasurer, &NoImages);
        let a = box_for(&root, find_id(&doc, "a")).unwrap();
        assert_eq!(a.dimensions.content.height, 50.0);
    }

    #[test]
    fn nested_flex() {
        // Outer row 300 with one flex:1 item that is itself display:flex with two
        // flex:1 children → outer item 300; inner children each 150.
        let (doc, t) = build(
            "<html><body><div id='outer'>\
             <div id='item'><div id='x'>x</div><div id='y'>y</div></div>\
             </div></body></html>",
            "body{margin:0} #outer{margin:0;display:flex;width:300px;height:50px} \
             #item{margin:0;flex:1 1 0;display:flex;height:50px} \
             #x{margin:0;flex:1 1 0} #y{margin:0;flex:1 1 0}",
        );
        let root = layout(&doc, &t, 300.0, &DefaultMeasurer, &NoImages);
        let item = box_for(&root, find_id(&doc, "item")).unwrap();
        let x = box_for(&root, find_id(&doc, "x")).unwrap();
        let y = box_for(&root, find_id(&doc, "y")).unwrap();
        assert_eq!(item.dimensions.content.width, 300.0);
        assert_eq!(x.dimensions.content.width, 150.0);
        assert_eq!(y.dimensions.content.width, 150.0);
        assert_eq!(x.dimensions.content.x, 0.0);
        assert_eq!(y.dimensions.content.x, 150.0);
    }

    #[test]
    fn flex_basis_explicit_vs_auto() {
        // A flex-basis:120px (no grow/shrink) keeps 120; B width:60 keeps 60.
        let (doc, t) = build(
            "<html><body><div id='f'>\
             <div id='a'>a</div><div id='b'>b</div></div></body></html>",
            "body{margin:0} #f{margin:0;display:flex;width:300px;height:50px} \
             #a{margin:0;flex:0 0 120px} #b{margin:0;width:60px;flex-shrink:0}",
        );
        let root = layout(&doc, &t, 300.0, &DefaultMeasurer, &NoImages);
        let a = box_for(&root, find_id(&doc, "a")).unwrap();
        let b = box_for(&root, find_id(&doc, "b")).unwrap();
        assert_eq!(a.dimensions.content.width, 120.0);
        assert_eq!(b.dimensions.content.width, 60.0);
        assert_eq!(b.dimensions.content.x, 120.0);
    }

    #[test]
    fn inline_flex_lays_out_children() {
        // An inline-flex container is an atomic inline; its two flex:1 children
        // still split its width.
        let (doc, t) = build(
            "<html><body><div id='wrap'><span id='f'>\
             <div id='a'>a</div><div id='b'>b</div></span></div></body></html>",
            "body{margin:0} #wrap{margin:0} \
             #f{margin:0;display:inline-flex;width:200px;height:30px} \
             #a{margin:0;flex:1 1 0} #b{margin:0;flex:1 1 0}",
        );
        let root = layout(&doc, &t, 300.0, &DefaultMeasurer, &NoImages);
        let a = box_for(&root, find_id(&doc, "a")).unwrap();
        let b = box_for(&root, find_id(&doc, "b")).unwrap();
        assert_eq!(a.dimensions.content.width, 100.0);
        assert_eq!(b.dimensions.content.width, 100.0);
    }

    #[test]
    fn flex_no_regression_normal_block() {
        // A normal block/inline doc lays out identically regardless of the flex
        // machinery (regression guard).
        let html = "<html><body><div id='a'>x</div><div id='b'>y</div></body></html>";
        let (doc, t) = build(html, "body{margin:0} div{margin:0;height:20px}");
        let root = layout(&doc, &t, 300.0, &DefaultMeasurer, &NoImages);
        let a = box_for(&root, find_id(&doc, "a")).unwrap();
        let b = box_for(&root, find_id(&doc, "b")).unwrap();
        assert_eq!(a.dimensions.content.y, 0.0);
        assert_eq!(b.dimensions.content.y, 20.0);
        assert_eq!(a.dimensions.content.width, 300.0);
    }

    // --- E2-M4: <img> replaced elements ---

    /// Stub image source: `"img"` is a 40×20 image; everything else is broken.
    struct StubImages;
    impl ImageSource for StubImages {
        fn intrinsic_size(&self, src: &str) -> Option<(f32, f32)> {
            if src == "img" {
                Some((40.0, 20.0))
            } else {
                None
            }
        }
    }

    /// The single `Image` box in a tree.
    fn image_box(b: &LayoutBox) -> &LayoutBox {
        let mut v = Vec::new();
        collect_kind(b, BoxKind::Image, &mut v);
        assert_eq!(v.len(), 1, "expected exactly one Image box");
        v[0]
    }

    #[test]
    fn img_aspect_ratio_of_its_border_box() {
        // E108-M6: 40 wide + 60 of padding = 100, so the border box is 100 high.
        let (doc, t) = build(
            "<html><body><img src='img'></body></html>",
            "body{margin:0} img{aspect-ratio:1;box-sizing:border-box;padding-right:60px;padding-bottom:50px}",
        );
        let root = layout(&doc, &t, 800.0, &DefaultMeasurer, &StubImages);
        let d = image_box(&root).dimensions.content;
        assert_eq!((d.width, d.height), (40.0, 50.0));
    }

    #[test]
    fn img_intrinsic_size_no_attrs() {
        let (doc, t) = build(
            "<html><body><p id='p'><img src='img'></p></body></html>",
            "body{margin:0} p{margin:0}",
        );
        let root = layout(&doc, &t, 800.0, &DefaultMeasurer, &StubImages);
        let img = image_box(&root);
        assert_eq!(img.dimensions.content.width, 40.0);
        assert_eq!(img.dimensions.content.height, 20.0);
        // its enclosing LineBox is at least the image height tall.
        let p = box_for(&root, find_id(&doc, "p")).unwrap();
        let line = p
            .children
            .iter()
            .find(|c| c.kind == BoxKind::LineBox)
            .unwrap();
        assert!(line.dimensions.content.height >= 20.0);
    }

    #[test]
    fn img_both_attrs_used_verbatim() {
        let (doc, t) = build(
            "<html><body><p><img src='img' width='100' height='50'></p></body></html>",
            "body{margin:0} p{margin:0}",
        );
        let root = layout(&doc, &t, 800.0, &DefaultMeasurer, &StubImages);
        let img = image_box(&root);
        assert_eq!(img.dimensions.content.width, 100.0);
        assert_eq!(img.dimensions.content.height, 50.0);
    }

    #[test]
    fn img_one_attr_scales_preserving_aspect() {
        // width=80 with intrinsic 40×20 (aspect 2:1) → height 40.
        let (doc, t) = build(
            "<html><body><p><img src='img' width='80'></p></body></html>",
            "body{margin:0} p{margin:0}",
        );
        let root = layout(&doc, &t, 800.0, &DefaultMeasurer, &StubImages);
        let img = image_box(&root);
        assert_eq!(img.dimensions.content.width, 80.0);
        assert_eq!(img.dimensions.content.height, 40.0);
    }

    #[test]
    fn img_height_attr_scales_width() {
        // height=10 with intrinsic 40×20 → width 20.
        let (doc, t) = build(
            "<html><body><p><img src='img' height='10'></p></body></html>",
            "body{margin:0} p{margin:0}",
        );
        let root = layout(&doc, &t, 800.0, &DefaultMeasurer, &StubImages);
        let img = image_box(&root);
        assert_eq!(img.dimensions.content.width, 20.0);
        assert_eq!(img.dimensions.content.height, 10.0);
    }

    /// E160-M1: an image without its picture is its text with an icon, or empty with
    /// both sizes; one that is on its way is nothing yet.
    #[test]
    fn a_missing_image_is_its_text() {
        struct Late;
        impl ImageSource for Late {
            fn intrinsic_size(&self, _: &str) -> Option<(f32, f32)> {
                None
            }
            fn missing(&self, src: &str) -> bool {
                src != "late"
            }
        }
        // E215-M3: an `<object>` has the size of its image, once that is there.
        for (src, width) in [("late", 0.0), ("gone", 300.0)] {
            let (doc, t) = build(&format!("<object type=image/png data={src}></object>"), "");
            let root = layout(&doc, &t, 400.0, &FixedMeasurer { per: 10.0 }, &Late);
            let object = box_for(&root, find(&doc, "object")).unwrap();
            assert_eq!(object.dimensions.content.width, width, "{src}");
        }
        let size = |img: &str, css: &str| {
            let (doc, t) = build(&format!("<p id=p><img {img}></p>"), &format!("body,p{{margin:0}} img{{{css}}}"));
            let root = layout(&doc, &t, 400.0, &FixedMeasurer { per: 10.0 }, &Late);
            let mut at = None;
            root.walk(&mut |b| {
                let img = matches!(b.style, BoxStyleRef::Node(n) if doc.tag_name(n) == Some("img"));
                if img && at.is_none() {
                    at = Some((b.dimensions.border_box().width, b.children.iter().filter(|c| c.kind == BoxKind::LineBox).count()));
                }
            });
            at.unwrap()
        };
        assert_eq!(size("src=no", ""), (16.0, 0));
        assert_eq!(size("src=no alt=''", ""), (0.0, 0));
        assert_eq!(size("src=no alt=abc", ""), (46.0, 1));
        assert_eq!(size("src=late alt=abc", ""), (0.0, 0));
        // Its size counts without a text, and in a block.
        assert_eq!(size("src=no width=90 height=20", ""), (90.0, 0));
        assert_eq!(size("src=no width=90", ""), (16.0, 0));
        assert_eq!(size("src=no width=90 height=20 alt=abc", ""), (46.0, 1));
        assert_eq!(size("src=no width=90 alt=abc", "display:block"), (90.0, 1));
        assert_eq!(size("src=no width=90 alt=abc", "display:inline-block"), (90.0, 1));
        assert_eq!(size("src=no width=90 alt=abc", "display:inline-flex"), (90.0, 1));
        assert_eq!(size("src=no alt='ab cd'", "display:block;width:40px"), (40.0, 2));
    }

    #[test]
    fn img_broken_no_attrs_is_an_icon() {
        let (doc, t) = build(
            "<html><body><p><img src='missing'></p></body></html>",
            "body{margin:0} p{margin:0}",
        );
        let root = layout(&doc, &t, 800.0, &DefaultMeasurer, &StubImages);
        let mut icon = None;
        root.walk(&mut |b| icon = icon.or(b.missing.map(|_| b.dimensions.content)));
        let icon = icon.unwrap();
        assert_eq!((icon.width, icon.height), (16.0, 16.0));
    }

    #[test]
    fn img_css_width_overrides_attr() {
        // CSS width 64px wins over the HTML width=10 attr; aspect → height 32.
        let (doc, t) = build(
            "<html><body><p><img id='i' src='img' width='10'></p></body></html>",
            "body{margin:0} p{margin:0} #i{width:64px}",
        );
        let root = layout(&doc, &t, 800.0, &DefaultMeasurer, &StubImages);
        let img = image_box(&root);
        assert_eq!(img.dimensions.content.width, 64.0);
        assert_eq!(img.dimensions.content.height, 32.0);
    }

    #[test]
    fn img_inline_flows_in_line_with_text() {
        // <p>hi <img w20 h20> there</p> — the image is an atom between the words.
        let (doc, t) = build(
            "<html><body><p id='p'>hi <img src='img' width='20' height='20'> there</p></body></html>",
            "body{margin:0} p{margin:0;font-size:10px}",
        );
        let m = FixedMeasurer { per: 10.0 };
        let root = layout(&doc, &t, 800.0, &m, &StubImages);
        let p = box_for(&root, find_id(&doc, "p")).unwrap();
        let line = p
            .children
            .iter()
            .find(|c| c.kind == BoxKind::LineBox)
            .unwrap();
        // line has: "hi" TextRun, Image atom, "there" TextRun (3 fragments).
        let img = line
            .children
            .iter()
            .find(|c| c.kind == BoxKind::Image)
            .unwrap();
        assert_eq!(img.dimensions.content.width, 20.0);
        // image sits to the right of "hi" (which is 2 chars * 10 = 20 wide).
        let hi = line
            .children
            .iter()
            .find(|c| c.text() == Some("hi"))
            .unwrap();
        assert!(img.dimensions.content.x >= hi.dimensions.content.x + hi.dimensions.content.width);
    }

    #[test]
    fn img_display_block_on_own_line() {
        // A display:block img between two paragraphs lands alone on its line.
        let (doc, t) = build(
            "<html><body><div id='d'><p>a</p><img src='img'><p>b</p></div></body></html>",
            "body{margin:0} div{margin:0} p{margin:0} img{display:block}",
        );
        let root = layout(&doc, &t, 800.0, &DefaultMeasurer, &StubImages);
        let img = image_box(&root);
        // it has its intrinsic size and didn't panic.
        assert_eq!(img.dimensions.content.width, 40.0);
        assert_eq!(img.dimensions.content.height, 20.0);
    }

    #[test]
    fn img_without_src_is_an_empty_box() {
        let (doc, t) = build(
            "<html><body><p><img></p></body></html>",
            "body{margin:0} p{margin:0}",
        );
        let root = layout(&doc, &t, 800.0, &DefaultMeasurer, &StubImages);
        let size = image_box(&root).dimensions.content;
        assert_eq!((size.width, size.height), (0.0, 0.0));
    }

    // --- E61-M3: <video> intrinsic aspect-ratio + <track> ---

    /// The single `Media` box in a tree.
    fn media_box(b: &LayoutBox) -> &LayoutBox {
        let mut v = Vec::new();
        collect_kind(b, BoxKind::Media, &mut v);
        assert_eq!(v.len(), 1, "expected exactly one Media box");
        v[0]
    }

    #[test]
    fn video_both_attrs_size_box() {
        // <video width=320 height=180> → box 320×180 (intrinsic ratio 16:9).
        let (doc, t) = build(
            "<html><body><p><video width='320' height='180'></video></p></body></html>",
            "body{margin:0} p{margin:0}",
        );
        let root = layout(&doc, &t, 800.0, &DefaultMeasurer, &NoImages);
        let v = media_box(&root);
        assert_eq!(v.dimensions.content.width, 320.0);
        assert_eq!(v.dimensions.content.height, 180.0);
    }

    #[test]
    fn video_css_width_derives_height_from_attr_ratio() {
        // <video width=320 height=180> (16:9 intrinsic ratio) + CSS width:320,
        // height auto → derived height 180 from the attr ratio.
        let (doc, t) = build(
            "<html><body><p><video id='v' width='320' height='180'></video></p></body></html>",
            "body{margin:0} p{margin:0} #v{width:320px;height:auto}",
        );
        let root = layout(&doc, &t, 800.0, &DefaultMeasurer, &NoImages);
        let v = media_box(&root);
        assert_eq!(v.dimensions.content.width, 320.0);
        assert_eq!(v.dimensions.content.height, 180.0);
    }

    #[test]
    fn video_css_aspect_ratio_derives_height() {
        // CSS aspect-ratio:2 + CSS width:200, height auto → height 100. The CSS
        // aspect-ratio wins over (here, absent) attrs.
        let (doc, t) = build(
            "<html><body><p><video id='v'></video></p></body></html>",
            "body{margin:0} p{margin:0} #v{width:200px;height:auto;aspect-ratio:2}",
        );
        let root = layout(&doc, &t, 800.0, &DefaultMeasurer, &NoImages);
        let v = media_box(&root);
        assert_eq!(v.dimensions.content.width, 200.0);
        assert_eq!(v.dimensions.content.height, 100.0);
    }

    #[test]
    fn track_inside_video_produces_no_box() {
        // <track> is metadata (UA display:none) and Media builds no children, so
        // it never becomes a box and must not panic.
        let (doc, t) = build(
            "<html><body><video width='100' height='50'><track kind='subtitles'></video></body></html>",
            "body{margin:0}",
        );
        let root = layout(&doc, &t, 800.0, &DefaultMeasurer, &NoImages);
        let v = media_box(&root);
        assert_eq!(v.dimensions.content.width, 100.0);
        assert_eq!(v.dimensions.content.height, 50.0);
    }

    // --- E5-M1: grid layout ---

    /// x/y of a grid item by id.
    fn item_xy(root: &LayoutBox, doc: &Document, id: &str) -> (f32, f32) {
        let b = box_for(root, find_id(doc, id)).unwrap();
        (b.dimensions.content.x, b.dimensions.content.y)
    }
    fn item_wh(root: &LayoutBox, doc: &Document, id: &str) -> (f32, f32) {
        let b = box_for(root, find_id(doc, id)).unwrap();
        (b.dimensions.content.width, b.dimensions.content.height)
    }

    #[test]
    fn grid_fixed_2x2() {
        // 100px 100px cols, 50px 50px rows, 4 items, row-major auto-placement.
        let (doc, t) = build(
            "<html><body><div id='g'>\
             <div id='a'>a</div><div id='b'>b</div>\
             <div id='c'>c</div><div id='d'>d</div></div></body></html>",
            "body{margin:0} #g{margin:0;display:grid;width:200px;\
             grid-template-columns:100px 100px;grid-template-rows:50px 50px;gap:0} \
             #a,#b,#c,#d{margin:0}",
        );
        let root = layout(&doc, &t, 800.0, &DefaultMeasurer, &NoImages);
        assert_eq!(item_xy(&root, &doc, "a"), (0.0, 0.0));
        assert_eq!(item_xy(&root, &doc, "b"), (100.0, 0.0));
        assert_eq!(item_xy(&root, &doc, "c"), (0.0, 50.0));
        assert_eq!(item_xy(&root, &doc, "d"), (100.0, 50.0));
        assert_eq!(item_wh(&root, &doc, "a"), (100.0, 50.0));
    }

    #[test]
    fn grid_fr_thirds() {
        let (doc, t) = build(
            "<html><body><div id='g'>\
             <div id='a'>a</div><div id='b'>b</div><div id='c'>c</div></div></body></html>",
            "body{margin:0} #g{margin:0;display:grid;width:300px;\
             grid-template-columns:1fr 1fr 1fr;gap:0} #a,#b,#c{margin:0}",
        );
        let root = layout(&doc, &t, 800.0, &DefaultMeasurer, &NoImages);
        assert_eq!(item_xy(&root, &doc, "a").0, 0.0);
        assert_eq!(item_xy(&root, &doc, "b").0, 100.0);
        assert_eq!(item_xy(&root, &doc, "c").0, 200.0);
        assert_eq!(item_wh(&root, &doc, "a").0, 100.0);
    }

    #[test]
    fn grid_fr_thirds_with_column_gap() {
        // (300 - 2*30)/3 = 80; x = 0, 110, 220.
        let (doc, t) = build(
            "<html><body><div id='g'>\
             <div id='a'>a</div><div id='b'>b</div><div id='c'>c</div></div></body></html>",
            "body{margin:0} #g{margin:0;display:grid;width:300px;\
             grid-template-columns:1fr 1fr 1fr;column-gap:30px;row-gap:0} #a,#b,#c{margin:0}",
        );
        let root = layout(&doc, &t, 800.0, &DefaultMeasurer, &NoImages);
        assert_eq!(item_xy(&root, &doc, "a").0, 0.0);
        assert_eq!(item_xy(&root, &doc, "b").0, 110.0);
        assert_eq!(item_xy(&root, &doc, "c").0, 220.0);
        assert_eq!(item_wh(&root, &doc, "a").0, 80.0);
    }

    /// E108-M6: a subgrid's columns are apart by its grid's gap, or by its own
    /// with the difference given to the tracks on each side (Chrome).
    #[test]
    fn subgrid_gaps() {
        for (own, want) in [("", [(0.0, 100.0), (200.0, 50.0)]), ("gap:20px", [(0.0, 140.0), (160.0, 90.0)])] {
            let (doc, t) = build(
                "<div><div id=s><p id=a>a</p><p id=b>b</p></div></div>",
                &format!("body,p{{margin:0}} div{{display:grid;grid:100px/100px 50px;gap:100px}} \
                 #s{{grid:100px/subgrid;grid-column:span 2;{own}}}"),
            );
            let root = layout(&doc, &t, 800.0, &DefaultMeasurer, &NoImages);
            let got = ["a", "b"].map(|n| (item_xy(&root, &doc, n).0, item_wh(&root, &doc, n).0));
            assert_eq!(got, want, "{own}");
        }
        // And the names of its grid's lines.
        let (doc, t) = build(
            "<div><div id=s><p id=a>a</p></div></div>",
            "body,p{margin:0} div{display:grid;grid:auto/50px [x] 50px} #s{grid:auto/subgrid;grid-column:span 2} \
             #a{grid-column:x}",
        );
        let root = layout(&doc, &t, 800.0, &DefaultMeasurer, &NoImages);
        assert_eq!(item_xy(&root, &doc, "a").0, 50.0);
    }

    #[test]
    fn grid_repeat_equals_fr() {
        let (doc, t) = build(
            "<html><body><div id='g'>\
             <div id='a'>a</div><div id='b'>b</div><div id='c'>c</div></div></body></html>",
            "body{margin:0} #g{margin:0;display:grid;width:300px;\
             grid-template-columns:repeat(3, 1fr);gap:0} #a,#b,#c{margin:0}",
        );
        let root = layout(&doc, &t, 800.0, &DefaultMeasurer, &NoImages);
        assert_eq!(item_xy(&root, &doc, "b").0, 100.0);
        assert_eq!(item_xy(&root, &doc, "c").0, 200.0);
    }

    // E50-M3: `repeat(auto-fill, 100px)` in a 350px grid → 3 columns (the 50px
    // remainder is unused). Items land at x = 0, 100, 200.
    #[test]
    fn grid_auto_fill_count() {
        let (doc, t) = build(
            "<html><body><div id='g'>\
             <div id='a'>a</div><div id='b'>b</div><div id='c'>c</div></div></body></html>",
            "body{margin:0} #g{margin:0;display:grid;width:350px;\
             grid-template-columns:repeat(auto-fill, 100px);gap:0} #a,#b,#c{margin:0}",
        );
        let root = layout(&doc, &t, 800.0, &DefaultMeasurer, &NoImages);
        assert_eq!(item_xy(&root, &doc, "a").0, 0.0);
        assert_eq!(item_xy(&root, &doc, "b").0, 100.0);
        assert_eq!(item_xy(&root, &doc, "c").0, 200.0);
        assert_eq!(item_wh(&root, &doc, "a").0, 100.0);
    }

    // E50-M3: with gap:0 width:300 → exactly 3 columns; a 4th item wraps to row 2.
    #[test]
    fn grid_auto_fill_exact() {
        let (doc, t) = build(
            "<html><body><div id='g'>\
             <div id='a'>a</div><div id='b'>b</div><div id='c'>c</div>\
             <div id='d'>d</div></div></body></html>",
            "body{margin:0} #g{margin:0;display:grid;width:300px;\
             grid-template-columns:repeat(auto-fill, 100px);gap:0} #a,#b,#c,#d{margin:0}",
        );
        let root = layout(&doc, &t, 800.0, &DefaultMeasurer, &NoImages);
        assert_eq!(item_xy(&root, &doc, "c").0, 200.0);
        assert_eq!(item_xy(&root, &doc, "d").0, 0.0); // wrapped to col 0, row 2
        assert!(item_xy(&root, &doc, "d").1 > 0.0);
    }

    // E50-M3: `auto-fit` sizes like `auto-fill` but collapses trailing empty
    // tracks. 350px / 100px → 3 tracks; only 1 item, so cols 1 & 2 collapse to 0.
    #[test]
    fn grid_auto_fit_collapse() {
        let (doc, t) = build(
            "<html><body><div id='g'>\
             <div id='a'>a</div></div></body></html>",
            "body{margin:0} #g{margin:0;display:grid;width:350px;\
             grid-template-columns:repeat(auto-fit, 100px);gap:0} #a{margin:0}",
        );
        let root = layout(&doc, &t, 800.0, &DefaultMeasurer, &NoImages);
        // The single item keeps its 100px track at x=0.
        assert_eq!(item_xy(&root, &doc, "a").0, 0.0);
        assert_eq!(item_wh(&root, &doc, "a").0, 100.0);
    }

    // E50-M3: `grid-auto-flow: dense` backfills an earlier hole. With 3 100px
    // columns: a spans 2 (cols 0-1, row 0); b spans 2 (no room in row 0 → row 1
    // cols 0-1); c spans 1 → dense packs it into the row-0 col-2 hole.
    #[test]
    fn grid_dense_backfill() {
        let (doc, t) = build(
            "<html><body><div id='g'>\
             <div id='a'>a</div><div id='b'>b</div><div id='c'>c</div></div></body></html>",
            "body{margin:0} #g{margin:0;display:grid;width:300px;\
             grid-template-columns:repeat(3,100px);grid-auto-flow:dense;gap:0} \
             #a{margin:0;grid-column:span 2} #b{margin:0;grid-column:span 2} #c{margin:0}",
        );
        let root = layout(&doc, &t, 800.0, &DefaultMeasurer, &NoImages);
        assert_eq!(item_xy(&root, &doc, "c"), (200.0, 0.0)); // earlier hole
    }

    // E50-M3: without `dense`, the same layout leaves c after b (row 1, col 2).
    #[test]
    fn grid_sparse_no_backfill() {
        let (doc, t) = build(
            "<html><body><div id='g'>\
             <div id='a'>a</div><div id='b'>b</div><div id='c'>c</div></div></body></html>",
            "body{margin:0} #g{margin:0;display:grid;width:300px;\
             grid-template-columns:repeat(3,100px);gap:0} \
             #a{margin:0;grid-column:span 2} #b{margin:0;grid-column:span 2} #c{margin:0}",
        );
        let root = layout(&doc, &t, 800.0, &DefaultMeasurer, &NoImages);
        assert_eq!(item_xy(&root, &doc, "c").0, 200.0);
        assert!(item_xy(&root, &doc, "c").1 > 0.0); // pushed to row 1, not backfilled
    }

    #[test]
    fn grid_px_then_fr_fills() {
        // 100px 1fr in a 300 container → col0 100, col1 200.
        let (doc, t) = build(
            "<html><body><div id='g'>\
             <div id='a'>a</div><div id='b'>b</div></div></body></html>",
            "body{margin:0} #g{margin:0;display:grid;width:300px;\
             grid-template-columns:100px 1fr;gap:0} #a,#b{margin:0}",
        );
        let root = layout(&doc, &t, 800.0, &DefaultMeasurer, &NoImages);
        assert_eq!(item_xy(&root, &doc, "b").0, 100.0);
        assert_eq!(item_wh(&root, &doc, "b").0, 200.0);
    }

    #[test]
    fn grid_explicit_column_span() {
        // grid-column: 1/3 spans two 100px tracks + one 10px interior gap = 210.
        let (doc, t) = build(
            "<html><body><div id='g'>\
             <div id='a'>a</div></div></body></html>",
            "body{margin:0} #g{margin:0;display:grid;width:320px;\
             grid-template-columns:100px 100px 100px;column-gap:10px;row-gap:0} \
             #a{margin:0;grid-column:1 / 3}",
        );
        let root = layout(&doc, &t, 800.0, &DefaultMeasurer, &NoImages);
        assert_eq!(item_xy(&root, &doc, "a").0, 0.0);
        assert_eq!(item_wh(&root, &doc, "a").0, 210.0);
    }

    #[test]
    fn grid_row_placement_explicit() {
        // item explicitly placed in row 2 → y = row0 height + row_gap.
        let (doc, t) = build(
            "<html><body><div id='g'>\
             <div id='a'>a</div></div></body></html>",
            "body{margin:0} #g{margin:0;display:grid;width:100px;\
             grid-template-columns:100px;grid-template-rows:40px 40px;row-gap:10px;column-gap:0} \
             #a{margin:0;grid-row:2}",
        );
        let root = layout(&doc, &t, 800.0, &DefaultMeasurer, &NoImages);
        // a in row 2 (col 0): y = 40 + 10 = 50.
        assert_eq!(item_xy(&root, &doc, "a").1, 50.0);
    }

    #[test]
    fn grid_row_span_two() {
        // single item spanning two explicit rows → height = 40+40+gap = 90.
        let (doc, t) = build(
            "<html><body><div id='g'>\
             <div id='s'>s</div></div></body></html>",
            "body{margin:0} #g{margin:0;display:grid;width:100px;\
             grid-template-columns:100px;grid-template-rows:40px 40px;row-gap:10px;column-gap:0} \
             #s{margin:0;grid-row:span 2}",
        );
        let root = layout(&doc, &t, 800.0, &DefaultMeasurer, &NoImages);
        // s spans rows 1-2: height = 40+40+10 = 90.
        assert_eq!(item_wh(&root, &doc, "s").1, 90.0);
    }

    #[test]
    fn grid_auto_placement_wraps_implicit_row() {
        // 2 cols, 3 items, none placed → item2 wraps to a new implicit row.
        let (doc, t) = build(
            "<html><body><div id='g'>\
             <div id='a'>a</div><div id='b'>b</div><div id='c'>c</div></div></body></html>",
            "body{margin:0} #g{margin:0;display:grid;width:200px;\
             grid-template-columns:repeat(2, 100px);grid-template-rows:30px;gap:0} \
             #a,#b,#c{margin:0}",
        );
        let root = layout(&doc, &t, 800.0, &DefaultMeasurer, &NoImages);
        assert_eq!(item_xy(&root, &doc, "a"), (0.0, 0.0));
        assert_eq!(item_xy(&root, &doc, "b"), (100.0, 0.0));
        // c wraps to the implicit second row at x=0.
        assert_eq!(item_xy(&root, &doc, "c").0, 0.0);
        assert!(item_xy(&root, &doc, "c").1 >= 30.0);
    }

    #[test]
    fn grid_auto_skips_explicitly_placed_cell() {
        // A is explicitly at col 2 row 1; B,C auto → B at (col0,row0), C wraps.
        let (doc, t) = build(
            "<html><body><div id='g'>\
             <div id='b'>b</div><div id='a'>a</div><div id='c'>c</div></div></body></html>",
            "body{margin:0} #g{margin:0;display:grid;width:200px;\
             grid-template-columns:100px 100px;grid-template-rows:30px;gap:0} \
             #a{margin:0;grid-column:2;grid-row:1} #b,#c{margin:0}",
        );
        let root = layout(&doc, &t, 800.0, &DefaultMeasurer, &NoImages);
        // A explicit at col1 row0.
        assert_eq!(item_xy(&root, &doc, "a"), (100.0, 0.0));
        // B fills (col0,row0) skipping A's cell.
        assert_eq!(item_xy(&root, &doc, "b"), (0.0, 0.0));
        // C wraps to implicit row.
        assert!(item_xy(&root, &doc, "c").1 >= 30.0);
    }

    #[test]
    fn grid_gap_adds_spacing() {
        // 100px 100px cols, column-gap 20, row-gap 10, 50px rows.
        let (doc, t) = build(
            "<html><body><div id='g'>\
             <div id='a'>a</div><div id='b'>b</div>\
             <div id='c'>c</div><div id='d'>d</div></div></body></html>",
            "body{margin:0} #g{margin:0;display:grid;width:220px;\
             grid-template-columns:100px 100px;grid-template-rows:50px 50px;\
             column-gap:20px;row-gap:10px} #a,#b,#c,#d{margin:0}",
        );
        let root = layout(&doc, &t, 800.0, &DefaultMeasurer, &NoImages);
        assert_eq!(item_xy(&root, &doc, "b").0, 120.0);
        assert_eq!(item_xy(&root, &doc, "c").1, 60.0);
        assert_eq!(item_xy(&root, &doc, "d"), (120.0, 60.0));
    }

    #[test]
    fn grid_container_auto_height() {
        // No explicit container height → height = sum rows + gaps.
        let (doc, t) = build(
            "<html><body><div id='g'>\
             <div id='a'>a</div><div id='b'>b</div></div></body></html>",
            "body{margin:0} #g{margin:0;display:grid;width:100px;\
             grid-template-columns:100px;grid-template-rows:30px 30px;row-gap:10px;column-gap:0} \
             #a,#b{margin:0}",
        );
        let root = layout(&doc, &t, 800.0, &DefaultMeasurer, &NoImages);
        let g = box_for(&root, find_id(&doc, "g")).unwrap();
        assert_eq!(g.dimensions.content.height, 70.0);
    }

    #[test]
    fn grid_implicit_row_auto_height() {
        // 1 col, 2 items each content height 25 (1 line at fs 25) → rows 25 each.
        let m = FixedMeasurer { per: 10.0 };
        let (doc, t) = build(
            "<html><body><div id='g'>\
             <div id='a'>a</div><div id='b'>b</div></div></body></html>",
            "body{margin:0} #g{margin:0;display:grid;width:100px;\
             grid-template-columns:100px;gap:0} \
             #a,#b{margin:0;font-size:25px;line-height:25px}",
        );
        let root = layout(&doc, &t, 800.0, &m, &NoImages);
        let g = box_for(&root, find_id(&doc, "g")).unwrap();
        // two implicit auto rows of 25 each → container height 50.
        assert_eq!(g.dimensions.content.height, 50.0);
        assert_eq!(item_xy(&root, &doc, "b").1, 25.0);
    }

    #[test]
    fn grid_auto_column_max_content() {
        // auto 1fr, container 300, item in col0 with text "abcdef" at per=10 → 60.
        let m = FixedMeasurer { per: 10.0 };
        let (doc, t) = build(
            "<html><body><div id='g'>\
             <div id='a'>abcdef</div><div id='b'>b</div></div></body></html>",
            "body{margin:0} #g{margin:0;display:grid;width:300px;\
             grid-template-columns:auto 1fr;gap:0} \
             #a,#b{margin:0;font-size:10px;line-height:10px}",
        );
        let root = layout(&doc, &t, 800.0, &m, &NoImages);
        assert_eq!(item_wh(&root, &doc, "a").0, 60.0);
        assert_eq!(item_xy(&root, &doc, "b").0, 60.0);
        assert_eq!(item_wh(&root, &doc, "b").0, 240.0);
    }

    // E50-M1
    #[test]
    fn grid_minmax_fr_unbound() {
        // minmax(100px,1fr) 1fr in 300 → 150/150 (the 100px floor doesn't bind).
        let (doc, t) = build(
            "<html><body><div id='g'>\
             <div id='a'>a</div><div id='b'>b</div></div></body></html>",
            "body{margin:0} #g{margin:0;display:grid;width:300px;\
             grid-template-columns:minmax(100px,1fr) 1fr;gap:0} #a,#b{margin:0}",
        );
        let root = layout(&doc, &t, 800.0, &DefaultMeasurer, &NoImages);
        assert_eq!(item_wh(&root, &doc, "a").0, 150.0);
        assert_eq!(item_xy(&root, &doc, "b").0, 150.0);
        assert_eq!(item_wh(&root, &doc, "b").0, 150.0);
    }

    // E50-M1
    #[test]
    fn grid_minmax_min_floor_binds() {
        // minmax(200px,1fr) 1fr in 300 → col0 floored at 200, col1 gets the rest.
        let (doc, t) = build(
            "<html><body><div id='g'>\
             <div id='a'>a</div><div id='b'>b</div></div></body></html>",
            "body{margin:0} #g{margin:0;display:grid;width:300px;\
             grid-template-columns:minmax(200px,1fr) 1fr;gap:0} #a,#b{margin:0}",
        );
        let root = layout(&doc, &t, 800.0, &DefaultMeasurer, &NoImages);
        assert_eq!(item_wh(&root, &doc, "a").0, 200.0);
        assert_eq!(item_xy(&root, &doc, "b").0, 200.0);
        assert_eq!(item_wh(&root, &doc, "b").0, 100.0);
    }

    // E50-M1
    #[test]
    fn grid_minmax_fixed_max_clamps() {
        // minmax(50px,80px) auto in 300 → col0 clamped to its fixed max 80;
        // E108-M4: col1 auto is stretched to the rest, starting at x=80.
        let m = FixedMeasurer { per: 10.0 };
        let (doc, t) = build(
            "<html><body><div id='g'>\
             <div id='a'>abc</div><div id='b'>b</div></div></body></html>",
            "body{margin:0} #g{margin:0;display:grid;width:300px;\
             grid-template-columns:minmax(50px,80px) auto;gap:0} \
             #a,#b{margin:0;font-size:10px;line-height:10px}",
        );
        let root = layout(&doc, &t, 800.0, &m, &NoImages);
        assert_eq!(item_wh(&root, &doc, "a").0, 80.0);
        assert_eq!(item_xy(&root, &doc, "b").0, 80.0);
        assert_eq!(item_wh(&root, &doc, "b").0, 220.0);
    }

    // E50-M2
    #[test]
    fn grid_max_content_column_sized_to_item() {
        // max-content 1fr in 300: col0 = its single-column item's max-content
        // (an explicit 120px item → 120, deterministic); col1 gets 180.
        let (doc, t) = build(
            "<html><body><div id='g'>\
             <div id='a'>a</div><div id='b'>b</div></div></body></html>",
            "body{margin:0} #g{margin:0;display:grid;width:300px;\
             grid-template-columns:max-content 1fr;gap:0} #a{margin:0;width:120px} \
             #b{margin:0}",
        );
        let root = layout(&doc, &t, 800.0, &DefaultMeasurer, &NoImages);
        assert_eq!(item_xy(&root, &doc, "b").0, 120.0);
        assert_eq!(item_wh(&root, &doc, "b").0, 180.0);
    }

    // E50-M2
    #[test]
    fn grid_fit_content_caps_column() {
        // fit-content(40px) 1fr in 300 with wrappable text "aa bb cc cc" at
        // per=10: min-content = widest word (2ch → 20), max-content = full line
        // (11ch → 110). fit-content = max(20, min(110, 40)) = 40, so col0 = 40
        // and col1 gets the rest (260).
        let m = FixedMeasurer { per: 10.0 };
        let (doc, t) = build(
            "<html><body><div id='g'>\
             <div id='a'>aa bb cc cc</div><div id='b'>b</div></div></body></html>",
            "body{margin:0} #g{margin:0;display:grid;width:300px;\
             grid-template-columns:fit-content(40px) 1fr;gap:0} \
             #a,#b{margin:0;font-size:10px;line-height:10px}",
        );
        let root = layout(&doc, &t, 800.0, &m, &NoImages);
        assert_eq!(item_xy(&root, &doc, "b").0, 40.0);
        assert_eq!(item_wh(&root, &doc, "b").0, 260.0);
    }

    #[test]
    fn grid_percent_track() {
        // 50% 50% in a 300 container → 150 each.
        let (doc, t) = build(
            "<html><body><div id='g'>\
             <div id='a'>a</div><div id='b'>b</div></div></body></html>",
            "body{margin:0} #g{margin:0;display:grid;width:300px;\
             grid-template-columns:50% 50%;gap:0} #a,#b{margin:0}",
        );
        let root = layout(&doc, &t, 800.0, &DefaultMeasurer, &NoImages);
        assert_eq!(item_wh(&root, &doc, "a").0, 150.0);
        assert_eq!(item_xy(&root, &doc, "b").0, 150.0);
    }

    #[test]
    fn grid_nested() {
        // Outer 1 col of 200px; the single item is itself a grid of 1fr 1fr →
        // inner items each 100 wide.
        let (doc, t) = build(
            "<html><body><div id='g'>\
             <div id='inner'><div id='x'>x</div><div id='y'>y</div></div>\
             </div></body></html>",
            "body{margin:0} #g{margin:0;display:grid;width:200px;\
             grid-template-columns:200px;gap:0} \
             #inner{margin:0;display:grid;grid-template-columns:1fr 1fr;gap:0} \
             #x,#y{margin:0}",
        );
        let root = layout(&doc, &t, 800.0, &DefaultMeasurer, &NoImages);
        assert_eq!(item_wh(&root, &doc, "x").0, 100.0);
        assert_eq!(item_xy(&root, &doc, "y").0, 100.0);
        assert_eq!(item_wh(&root, &doc, "y").0, 100.0);
    }

    #[test]
    fn grid_no_regression_non_grid_page() {
        // A non-grid page must lay out identically (regression guard).
        let html = "<html><body><div id='a'>x</div><div id='b'>y</div></body></html>";
        let (doc, t) = build(html, "body{margin:0} div{margin:0;height:20px}");
        let root = layout(&doc, &t, 300.0, &DefaultMeasurer, &NoImages);
        let a = box_for(&root, find_id(&doc, "a")).unwrap();
        let b = box_for(&root, find_id(&doc, "b")).unwrap();
        assert_eq!(a.dimensions.content.y, 0.0);
        assert_eq!(b.dimensions.content.y, 20.0);
    }

    // --- E5-M2: grid alignment + named areas ---

    #[test]
    fn grid_justify_align_items_center() {
        // 100x50 single cell, item 40x20, centered both axes.
        let (doc, t) = build(
            "<html><body><div id='g'>\
             <div id='a'>a</div></div></body></html>",
            "body{margin:0} #g{margin:0;display:grid;width:100px;\
             grid-template-columns:100px;grid-template-rows:50px;gap:0;\
             justify-items:center;align-items:center} \
             #a{margin:0;width:40px;height:20px}",
        );
        let root = layout(&doc, &t, 800.0, &DefaultMeasurer, &NoImages);
        assert_eq!(item_xy(&root, &doc, "a"), (30.0, 15.0));
        assert_eq!(item_wh(&root, &doc, "a"), (40.0, 20.0));
    }

    #[test]
    fn grid_align_self_overrides_container() {
        // container align-items:start; item a overrides to end (height 20) → y=30;
        // sibling b without align-self sits at y=0.
        let (doc, t) = build(
            "<html><body><div id='g'>\
             <div id='a'>a</div><div id='b'>b</div></div></body></html>",
            "body{margin:0} #g{margin:0;display:grid;width:200px;\
             grid-template-columns:100px 100px;grid-template-rows:50px;gap:0;\
             align-items:start} \
             #a{margin:0;height:20px;align-self:end} \
             #b{margin:0;height:20px}",
        );
        let root = layout(&doc, &t, 800.0, &DefaultMeasurer, &NoImages);
        assert_eq!(item_xy(&root, &doc, "a").1, 30.0);
        assert_eq!(item_xy(&root, &doc, "b").1, 0.0);
    }

    #[test]
    fn grid_justify_self_start_vs_stretch_default() {
        // item a justify-self:start width:30 → width 30 at x=0; item b default
        // (justify-items initial stretch) → fills its cell (100).
        let (doc, t) = build(
            "<html><body><div id='g'>\
             <div id='a'>a</div><div id='b'>b</div></div></body></html>",
            "body{margin:0} #g{margin:0;display:grid;width:200px;\
             grid-template-columns:100px 100px;grid-template-rows:50px;gap:0} \
             #a{margin:0;width:30px;justify-self:start} #b{margin:0}",
        );
        let root = layout(&doc, &t, 800.0, &DefaultMeasurer, &NoImages);
        assert_eq!(item_xy(&root, &doc, "a").0, 0.0);
        assert_eq!(item_wh(&root, &doc, "a").0, 30.0);
        assert_eq!(item_wh(&root, &doc, "b").0, 100.0);
    }

    #[test]
    fn grid_justify_self_end() {
        // item end-aligned in a 100px cell, width 40 → x = 60.
        let (doc, t) = build(
            "<html><body><div id='g'>\
             <div id='a'>a</div></div></body></html>",
            "body{margin:0} #g{margin:0;display:grid;width:100px;\
             grid-template-columns:100px;grid-template-rows:50px;gap:0} \
             #a{margin:0;width:40px;justify-self:end}",
        );
        let root = layout(&doc, &t, 800.0, &DefaultMeasurer, &NoImages);
        assert_eq!(item_xy(&root, &doc, "a").0, 60.0);
        assert_eq!(item_wh(&root, &doc, "a").0, 40.0);
    }

    #[test]
    fn grid_auto_width_non_stretch_both_axes() {
        // Auto-width item (no explicit width) with padding, non-stretch on BOTH
        // the inline (justify-self:start) and block (align-self:start) axes, in a
        // cell larger than its content. The block-axis path runs
        // `measure_item_height`, whose internal `layout_block` re-resolves the
        // auto width and clobbers `content.width`; it must be re-pinned to the
        // justify-resolved intrinsic width.
        //
        // text "a" at per=10 → intrinsic content width 10 (padding sits outside
        // the content box). Without the re-pin the block-axis measurement
        // clobbers it down to 5 (cb 15 − padding 10). The default-stretch sibling
        // must still fill its cell.
        let m = FixedMeasurer { per: 10.0 };
        let (doc, t) = build(
            "<html><body><div id='g'>\
             <div id='a'>a</div><div id='b'>b</div></div></body></html>",
            "body{margin:0} #g{margin:0;display:grid;width:200px;\
             grid-template-columns:100px 100px;grid-template-rows:50px;gap:0} \
             #a{margin:0;padding:5px;font-size:10px;line-height:10px;\
             justify-self:start;align-self:start} #b{margin:0}",
        );
        let root = layout(&doc, &t, 800.0, &m, &NoImages);
        let (aw, ah) = item_wh(&root, &doc, "a");
        // content.width is the justify-resolved intrinsic width (10, the text's
        // own extent) — not the cell width (100) and not the clobbered
        // auto-layout width (5).
        assert_eq!(aw, 10.0);
        // content.height is the natural content height, not the stretched cell
        // height (50): align-self:start was honored.
        assert!(
            ah > 0.0 && ah < 50.0,
            "non-stretch height should be intrinsic, got {ah}"
        );
        // No regression: the default (stretch/stretch) sibling still fills its cell.
        assert_eq!(item_wh(&root, &doc, "b"), (100.0, 50.0));
    }

    #[test]
    fn grid_stretch_default_no_regression() {
        // No alignment props → E5-M1 stretch behavior (items fill 100x50).
        let (doc, t) = build(
            "<html><body><div id='g'>\
             <div id='a'>a</div><div id='b'>b</div>\
             <div id='c'>c</div><div id='d'>d</div></div></body></html>",
            "body{margin:0} #g{margin:0;display:grid;width:200px;\
             grid-template-columns:100px 100px;grid-template-rows:50px 50px;gap:0} \
             #a,#b,#c,#d{margin:0}",
        );
        let root = layout(&doc, &t, 800.0, &DefaultMeasurer, &NoImages);
        assert_eq!(item_wh(&root, &doc, "a"), (100.0, 50.0));
        assert_eq!(item_wh(&root, &doc, "d"), (100.0, 50.0));
    }

    #[test]
    fn grid_justify_content_space_between() {
        // 3 tracks of 50 in a 300 container, gap 0, space-between → extra 150,
        // between = 75 → x = 0, 125, 250.
        let (doc, t) = build(
            "<html><body><div id='g'>\
             <div id='a'>a</div><div id='b'>b</div><div id='c'>c</div></div></body></html>",
            "body{margin:0} #g{margin:0;display:grid;width:300px;\
             grid-template-columns:50px 50px 50px;gap:0;justify-content:space-between} \
             #a,#b,#c{margin:0}",
        );
        let root = layout(&doc, &t, 800.0, &DefaultMeasurer, &NoImages);
        assert_eq!(item_xy(&root, &doc, "a").0, 0.0);
        assert_eq!(item_xy(&root, &doc, "b").0, 125.0);
        assert_eq!(item_xy(&root, &doc, "c").0, 250.0);
        assert_eq!(item_wh(&root, &doc, "a").0, 50.0);
    }

    #[test]
    fn grid_justify_content_center() {
        // 3x50 tracks, 300 container, center → lead 75 → x = 75, 125, 175.
        let (doc, t) = build(
            "<html><body><div id='g'>\
             <div id='a'>a</div><div id='b'>b</div><div id='c'>c</div></div></body></html>",
            "body{margin:0} #g{margin:0;display:grid;width:300px;\
             grid-template-columns:50px 50px 50px;gap:0;justify-content:center} \
             #a,#b,#c{margin:0}",
        );
        let root = layout(&doc, &t, 800.0, &DefaultMeasurer, &NoImages);
        assert_eq!(item_xy(&root, &doc, "a").0, 75.0);
        assert_eq!(item_xy(&root, &doc, "b").0, 125.0);
        assert_eq!(item_xy(&root, &doc, "c").0, 175.0);
    }

    #[test]
    fn grid_justify_content_end() {
        // 3x50 tracks, 300 container, end → lead 150 → x = 150, 200, 250.
        let (doc, t) = build(
            "<html><body><div id='g'>\
             <div id='a'>a</div><div id='b'>b</div><div id='c'>c</div></div></body></html>",
            "body{margin:0} #g{margin:0;display:grid;width:300px;\
             grid-template-columns:50px 50px 50px;gap:0;justify-content:end} \
             #a,#b,#c{margin:0}",
        );
        let root = layout(&doc, &t, 800.0, &DefaultMeasurer, &NoImages);
        assert_eq!(item_xy(&root, &doc, "a").0, 150.0);
        assert_eq!(item_xy(&root, &doc, "c").0, 250.0);
    }

    #[test]
    fn grid_align_content_center_definite_height() {
        // 200px tall container, 2x50 rows, row-gap 0, align-content:center →
        // extra 100, lead 50 → row0 y = 50, row1 y = 100.
        let (doc, t) = build(
            "<html><body><div id='g'>\
             <div id='a'>a</div><div id='b'>b</div></div></body></html>",
            "body{margin:0} #g{margin:0;display:grid;width:100px;height:200px;\
             grid-template-columns:100px;grid-template-rows:50px 50px;gap:0;\
             align-content:center} #a,#b{margin:0}",
        );
        let root = layout(&doc, &t, 800.0, &DefaultMeasurer, &NoImages);
        assert_eq!(item_xy(&root, &doc, "a").1, 50.0);
        assert_eq!(item_xy(&root, &doc, "b").1, 100.0);
    }

    #[test]
    fn grid_justify_content_fr_no_distribution() {
        // fr tracks already fill → extra ≈ 0, space-between is a no-op.
        let (doc, t) = build(
            "<html><body><div id='g'>\
             <div id='a'>a</div><div id='b'>b</div></div></body></html>",
            "body{margin:0} #g{margin:0;display:grid;width:300px;\
             grid-template-columns:1fr 1fr;gap:0;justify-content:space-between} \
             #a,#b{margin:0}",
        );
        let root = layout(&doc, &t, 800.0, &DefaultMeasurer, &NoImages);
        assert_eq!(item_xy(&root, &doc, "a").0, 0.0);
        assert_eq!(item_xy(&root, &doc, "b").0, 150.0);
    }

    #[test]
    fn grid_named_area_placement() {
        // areas "a b" / "a c" → a spans rows 0..2 col0; b at (100,0); c at (100,30).
        let (doc, t) = build(
            "<html><body><div id='g'>\
             <div id='a'>a</div><div id='b'>b</div><div id='c'>c</div></div></body></html>",
            "body{margin:0} #g{margin:0;display:grid;width:200px;\
             grid-template-columns:100px 100px;grid-template-rows:30px 30px;gap:0;\
             grid-template-areas:\"a b\" \"a c\"} \
             #a{margin:0;grid-area:a} #b{margin:0;grid-area:b} #c{margin:0;grid-area:c}",
        );
        let root = layout(&doc, &t, 800.0, &DefaultMeasurer, &NoImages);
        assert_eq!(item_xy(&root, &doc, "a"), (0.0, 0.0));
        assert_eq!(item_wh(&root, &doc, "a"), (100.0, 60.0));
        assert_eq!(item_xy(&root, &doc, "b"), (100.0, 0.0));
        assert_eq!(item_wh(&root, &doc, "b"), (100.0, 30.0));
        assert_eq!(item_xy(&root, &doc, "c"), (100.0, 30.0));
    }

    #[test]
    fn grid_named_area_multi_column() {
        // header spans both columns of the top row → width 200.
        let (doc, t) = build(
            "<html><body><div id='g'>\
             <div id='hd'>h</div><div id='main'>m</div><div id='side'>s</div></div></body></html>",
            "body{margin:0} #g{margin:0;display:grid;width:200px;\
             grid-template-columns:100px 100px;grid-template-rows:30px 30px;gap:0;\
             grid-template-areas:\"hd hd\" \"main side\"} \
             #hd{margin:0;grid-area:hd} #main{margin:0;grid-area:main} \
             #side{margin:0;grid-area:side}",
        );
        let root = layout(&doc, &t, 800.0, &DefaultMeasurer, &NoImages);
        assert_eq!(item_xy(&root, &doc, "hd"), (0.0, 0.0));
        assert_eq!(item_wh(&root, &doc, "hd").0, 200.0);
        assert_eq!(item_xy(&root, &doc, "main"), (0.0, 30.0));
        assert_eq!(item_xy(&root, &doc, "side"), (100.0, 30.0));
    }

    #[test]
    fn grid_named_area_missing_takes_the_first_implicit_lines() {
        // grid-area:nope is unknown.
        let (doc, t) = build(
            "<html><body><div id='g'>\
             <div id='a'>a</div></div></body></html>",
            "body{margin:0} #g{margin:0;display:grid;width:200px;\
             grid-template-columns:100px 100px;grid-template-rows:30px;gap:0;\
             grid-template-areas:\"x y\"} \
             #a{margin:0;grid-area:nope}",
        );
        let root = layout(&doc, &t, 800.0, &DefaultMeasurer, &NoImages);
        // Every implicit line has the name: the first one (E108-M7).
        assert_eq!(item_xy(&root, &doc, "a"), (200.0, 30.0));
    }

    #[test]
    fn grid_fixed_row_no_room_adds_a_column() {
        // a occupies whole row 0 (cols 0..2); b is locked to row 1 (grid-row:1)
        // with auto column → an implicit column (Grid §8.5 step 2, E108-M4).
        let (doc, t) = build(
            "<html><body><div id='g'>\
             <div id='a'>a</div><div id='b'>b</div></div></body></html>",
            "body{margin:0} #g{margin:0;display:grid;width:200px;\
             grid-template-columns:100px 100px;grid-template-rows:30px;gap:0} \
             #a{margin:0;grid-row:1;grid-column:1 / 3} #b{margin:0;grid-row:1}",
        );
        let root = layout(&doc, &t, 800.0, &DefaultMeasurer, &NoImages);
        assert_eq!(item_xy(&root, &doc, "a"), (0.0, 0.0));
        assert_eq!(item_xy(&root, &doc, "b"), (200.0, 0.0));
    }

    // --- E6-M3: white-space wrapping + bidi + spacing ---

    /// The LineBoxes of element `id`'s inline content.
    fn lines_of<'a>(root: &'a LayoutBox, doc: &Document, id: &str) -> Vec<&'a LayoutBox> {
        let p = box_for(root, find_id(doc, id)).unwrap();
        p.children
            .iter()
            .filter(|c| c.kind == BoxKind::LineBox)
            .collect()
    }

    #[test]
    fn nowrap_does_not_wrap() {
        // Same long string that wraps under normal → one line under nowrap.
        let (doc, t) = build(
            "<html><body><p id='p'>aaa bbb ccc ddd eee fff ggg</p></body></html>",
            "body{margin:0} p{margin:0;font-size:10px;white-space:nowrap}",
        );
        let m = FixedMeasurer { per: 10.0 };
        let root = layout(&doc, &t, 120.0, &m, &NoImages);
        let lines = lines_of(&root, &doc, "p");
        assert_eq!(lines.len(), 1, "nowrap must not wrap");
    }

    #[test]
    fn pre_preserves_newline_two_lines() {
        let (doc, t) = build(
            "<html><body><p id='p'>a\nb</p></body></html>",
            "body{margin:0} p{margin:0;font-size:10px;white-space:pre}",
        );
        let m = FixedMeasurer { per: 10.0 };
        let root = layout(&doc, &t, 800.0, &m, &NoImages);
        let lines = lines_of(&root, &doc, "p");
        assert_eq!(lines.len(), 2, "pre \\n → two lines");
        assert_eq!(lines[0].children[0].text(), Some("a"));
        assert_eq!(lines[1].children[0].text(), Some("b"));
    }

    #[test]
    fn pre_no_soft_wrap_even_when_long() {
        // A long line under pre stays on one line (no soft wrap).
        let (doc, t) = build(
            "<html><body><p id='p'>aaa bbb ccc ddd eee</p></body></html>",
            "body{margin:0} p{margin:0;font-size:10px;white-space:pre}",
        );
        let m = FixedMeasurer { per: 10.0 };
        let root = layout(&doc, &t, 50.0, &m, &NoImages);
        let lines = lines_of(&root, &doc, "p");
        assert_eq!(lines.len(), 1, "pre overflows, no soft wrap");
    }

    #[test]
    fn pre_preserves_leading_spaces() {
        // "  ab" under pre: the first fragment's x reflects the 2 leading spaces.
        let (doc, t) = build(
            "<html><body><p id='p'>  ab</p></body></html>",
            "body{margin:0} p{margin:0;font-size:10px;white-space:pre}",
        );
        let m = FixedMeasurer { per: 10.0 };
        let root = layout(&doc, &t, 800.0, &m, &NoImages);
        let lines = lines_of(&root, &doc, "p");
        let frag = &lines[0].children[0];
        assert_eq!(frag.text(), Some("ab"));
        // 2 leading spaces * 10px = 20px indent.
        assert_eq!(frag.dimensions.content.x, 20.0);
    }

    #[test]
    fn pre_wrap_preserves_and_wraps() {
        // pre-wrap: preserved \n splits, and long content still soft-wraps.
        let (doc, t) = build(
            "<html><body><p id='p'>aa bb cc dd\nee</p></body></html>",
            "body{margin:0} p{margin:0;font-size:10px;white-space:pre-wrap}",
        );
        let m = FixedMeasurer { per: 10.0 };
        // band fits ~2 words/line.
        let root = layout(&doc, &t, 60.0, &m, &NoImages);
        let lines = lines_of(&root, &doc, "p");
        // first segment soft-wraps to >1 line; the \n forces another line for "ee".
        assert!(
            lines.len() >= 3,
            "pre-wrap wraps + preserves \\n: {}",
            lines.len()
        );
        assert_eq!(lines.last().unwrap().children[0].text(), Some("ee"));
    }

    #[test]
    fn pre_line_collapses_spaces_keeps_newline() {
        let (doc, t) = build(
            "<html><body><p id='p'>a   b\nc</p></body></html>",
            "body{margin:0} p{margin:0;font-size:10px;white-space:pre-line}",
        );
        let m = FixedMeasurer { per: 10.0 };
        let root = layout(&doc, &t, 800.0, &m, &NoImages);
        let lines = lines_of(&root, &doc, "p");
        assert_eq!(lines.len(), 2, "pre-line keeps \\n");
        // spaces collapsed: line 0 is "a" + "b" (2 frags), the gap = 1 space.
        assert_eq!(lines[0].children.len(), 2);
        assert_eq!(lines[0].children[1].dimensions.content.x, 20.0); // "a"(10) + space(10)
    }

    #[test]
    fn text_transform_uppercase_in_box() {
        let (doc, t) = build(
            "<html><body><p id='p'>hi</p></body></html>",
            "body{margin:0} p{margin:0;font-size:10px;text-transform:uppercase}",
        );
        let m = FixedMeasurer { per: 10.0 };
        let root = layout(&doc, &t, 800.0, &m, &NoImages);
        let lines = lines_of(&root, &doc, "p");
        assert_eq!(lines[0].children[0].text(), Some("HI"));
    }

    #[test]
    fn letter_spacing_widens_word_width() {
        let (doc, t) = build(
            "<html><body><p id='p'>abc</p></body></html>",
            "body{margin:0} p{margin:0;font-size:10px;letter-spacing:5px}",
        );
        let m = FixedMeasurer { per: 10.0 };
        let root = layout(&doc, &t, 800.0, &m, &NoImages);
        let lines = lines_of(&root, &doc, "p");
        // FixedMeasurer ignores spacing, but DefaultMeasurer/real ones add it.
        // Use the default measurer path to assert the additive width.
        let root2 = layout(&doc, &t, 800.0, &DefaultMeasurer, &NoImages);
        let lines2 = lines_of(&root2, &doc, "p");
        let w_spaced = lines2[0].children[0].dimensions.content.width;
        // base "abc" via DefaultMeasurer = 3*0.5*10 = 15; + 3*5 = 30.
        assert_eq!(w_spaced, 30.0);
        // and the FixedMeasurer line exists (smoke).
        assert_eq!(lines[0].children[0].text(), Some("abc"));
    }

    #[test]
    fn hebrew_line_reverses_to_visual_order() {
        // A pure-Hebrew word in an LTR block. Post E10-M2 the fragment text is
        // kept in LOGICAL order (real shaping infers RTL + emits glyphs visually
        // itself); a single word has no neighbours to reorder, so its placement
        // is unchanged (left edge of the line, x == l_start).
        let hebrew = "\u{05D0}\u{05D1}\u{05D2}"; // אבג
        let html = format!("<html><body><p id='p'>{hebrew}</p></body></html>");
        let (doc, t) = build(&html, "body{margin:0} p{margin:0;font-size:10px}");
        let m = FixedMeasurer { per: 10.0 };
        let root = layout(&doc, &t, 800.0, &m, &NoImages);
        let lines = lines_of(&root, &doc, "p");
        let frag = &lines[0].children[0];
        assert_eq!(frag.text(), Some(hebrew), "RTL word text stays logical");
        assert_eq!(frag.dimensions.content.x, lines[0].dimensions.content.x);
    }

    #[test]
    fn rtl_base_right_aligns_ltr_word() {
        // direction:rtl on an LTR word → the word sits at the right edge.
        let (doc, t) = build(
            "<html><body><p id='p'>abc</p></body></html>",
            "body{margin:0} p{margin:0;font-size:10px;direction:rtl}",
        );
        let m = FixedMeasurer { per: 10.0 };
        let root = layout(&doc, &t, 200.0, &m, &NoImages);
        let lines = lines_of(&root, &doc, "p");
        let frag = &lines[0].children[0];
        // width 30; container content width ~ 200 → x near right edge.
        let line_right = lines[0].dimensions.content.x + lines[0].dimensions.content.width;
        let frag_right = frag.dimensions.content.x + frag.dimensions.content.width;
        assert!(
            (frag_right - line_right).abs() < 1.0,
            "RTL base puts the word at the right: frag_right={frag_right} line_right={line_right}"
        );
    }

    #[test]
    fn mixed_bidi_visual_order() {
        // "abc אבג 123" base LTR. Per the bidi algorithm the visual order is
        // abc (left), 123, then the Hebrew run (right) — the trailing number
        // stays an LTR run between the latin and the Hebrew. Post E10-M2 the
        // fragment TEXT is logical (shaping handles glyph visual order), so we
        // assert the fragment x order + logical text per slot.
        let hebrew = "\u{05D0}\u{05D1}\u{05D2}";
        let html = format!("<html><body><p id='p'>abc {hebrew} 123</p></body></html>");
        let (doc, t) = build(&html, "body{margin:0} p{margin:0;font-size:10px}");
        let m = FixedMeasurer { per: 10.0 };
        let root = layout(&doc, &t, 800.0, &m, &NoImages);
        let lines = lines_of(&root, &doc, "p");
        let frags = &lines[0].children;
        assert_eq!(frags.len(), 3);
        let mut by_x: Vec<&LayoutBox> = frags.iter().collect();
        by_x.sort_by(|a, b| {
            a.dimensions
                .content
                .x
                .partial_cmp(&b.dimensions.content.x)
                .unwrap()
        });
        // abc is leftmost; the Hebrew run is rightmost (text stays logical).
        assert_eq!(by_x[0].text(), Some("abc"));
        assert_eq!(by_x[2].text(), Some(hebrew));
        // the middle fragment is the LTR number run.
        assert_eq!(by_x[1].text(), Some("123"));
    }

    /// E159-M2: an inline box has the spaces that are in it, also where the line has
    /// just one for two.
    #[test]
    fn spaces_are_in_the_box_their_text_is_in() {
        let html = "<p id=p>a<i id=x> b</i> c<i id=y> d </i>e<i id=z style='background:red'> f </i>g</p>";
        let (doc, t) = build(html, "body,p{margin:0}");
        let m = FixedMeasurer { per: 10.0 };
        let root = layout(&doc, &t, 400.0, &m, &NoImages);
        let rect = |id| {
            let area = Dimensions::border_box;
            let r = rects::Rects { doc: &doc, styled: &t, measurer: &m, area, seen: false }.of(&root, find_id(&doc, id));
            (r.len(), r[0].x, r[0].width)
        };
        assert_eq!((rect("x"), rect("y"), rect("z")), ((1, 10.0, 20.0), (1, 50.0, 30.0), (1, 90.0, 30.0)));
    }

    /// E159-M3: the text of the fragments of `#p` from left to right, `[` and `]` for the
    /// edges of inline boxes that have some and `*` for an atomic inline.
    fn seen(html: &str) -> String {
        fn walk(b: &LayoutBox, out: &mut Vec<(f32, String)>) {
            let d = b.dimensions.margin_box();
            match b.kind {
                BoxKind::TextRun => out.push((d.x, b.text.clone().unwrap_or_default())),
                BoxKind::InlineBlock => out.push((d.x, "*".into())),
                _ => {
                    let edge = b.dimensions.padding;
                    if edge.left > 0.0 { out.push((d.x, "[".into())) }
                    b.children.iter().for_each(|c| walk(c, out));
                    if edge.right > 0.0 { out.push((d.x + d.width - 0.1, "]".into())) }
                }
            }
        }
        let css = "body,p{margin:0} b{padding:0 5px 0 5px} s{display:inline-block;width:10px;height:5px}
            u::before{content:attr(title);direction:ltr;unicode-bidi:isolate}";
        let (doc, t) = build(html, css);
        let root = layout(&doc, &t, 900.0, &FixedMeasurer { per: 10.0 }, &NoImages);
        let mut out = Vec::new();
        lines_of(&root, &doc, "p").iter().for_each(|l| walk(l, &mut out));
        out.sort_by(|a, b| a.0.total_cmp(&b.0));
        out.into_iter().map(|p| p.1).collect::<Vec<_>>().join(" ")
    }

    #[test]
    fn boxes_on_a_line_from_right_to_left() {
        let rtl = |s: &str| seen(&format!("<p id=p dir=rtl>{s}</p>"));
        assert_eq!(rtl("\u{5D0} <s></s> \u{5D1}"), "\u{5D1} * \u{5D0}");
        assert_eq!(rtl("\u{5D0} <b>\u{5D1} \u{5D2}</b> \u{5D3}"), "\u{5D3} [ \u{5D2} \u{5D1} ] \u{5D0}");
        assert_eq!(rtl("one <b>two three</b> \u{5D0}"), "\u{5D0} one [ two three ]");
        // A box without anything in it, at a space that takes no room.
        assert_eq!(rtl("one <b> </b>"), "[ ] one");
        assert_eq!(rtl(" <i> </i> <b></b>"), "[ ]");
        // What has no direction goes with the line's; brackets are turned.
        assert_eq!(rtl("hi!"), "! hi");
        assert_eq!(rtl("(hi"), "hi )");
        // `dir` isolates: the number is not a part of the text before it.
        assert_eq!(seen("<p id=p>\u{5D0} <span dir=ltr>1</span> 2</p>"), "2 1 \u{5D0}");
        assert_eq!(seen("<p id=p>\u{5D0} <span dir=ltr>\u{5D1}</span> c</p>"), "\u{5D0} \u{5D1} c");
        assert_eq!(seen("<p id=p style='unicode-bidi:plaintext'>\u{5D0} b</p>"), "b \u{5D0}");
        // E236-M5: two apart from each other are not turned together.
        assert_eq!(rtl("<span dir=ltr>a</span><span dir=ltr>b</span>"), "b a");
        let before = |t: &str| rtl(&format!("<u title='{t}'>c</u>"));
        assert_eq!((before("a"), before("a b")), ("c a".into(), "c a b".into()));
    }

    #[test]
    fn bidi_override_reverses_whole_line() {
        // direction:rtl + unicode-bidi:bidi-override: from right to left (E159-M3: the
        // letters of a word too), at the right.
        let (doc, t) = build(
            "<html><body><p id='p'>abc</p></body></html>",
            "body{margin:0} p{margin:0;font-size:10px;direction:rtl;unicode-bidi:bidi-override}",
        );
        let m = FixedMeasurer { per: 10.0 };
        let root = layout(&doc, &t, 200.0, &m, &NoImages);
        let lines = lines_of(&root, &doc, "p");
        let frag = &lines[0].children[0];
        assert_eq!(
            frag.text(),
            Some("cba"),
            "the word is turned"
        );
        // RTL base right-aligns the single word.
        let line_right = lines[0].dimensions.content.x + lines[0].dimensions.content.width;
        let frag_right = frag.dimensions.content.x + frag.dimensions.content.width;
        assert!((frag_right - line_right).abs() < 1.0);
    }

    #[test]
    fn rtl_two_words_preserve_interword_space() {
        // direction:rtl with two Hebrew words: the inter-word space must survive
        // the bidi reversal (regression for the dropped-gap bug). Visual order is
        // [second word | space | first word]; the two fragments must not touch.
        let aa = "\u{05D0}\u{05D0}"; // אא (2 chars → 20px)
        let bb = "\u{05D1}\u{05D1}"; // בב (2 chars → 20px)
        let html = format!("<html><body><p id='p'>{aa} {bb}</p></body></html>");
        let (doc, t) = build(
            &html,
            "body{margin:0} p{margin:0;font-size:10px;direction:rtl}",
        );
        let m = FixedMeasurer { per: 10.0 };
        let root = layout(&doc, &t, 200.0, &m, &NoImages);
        let lines = lines_of(&root, &doc, "p");
        let frags = &lines[0].children;
        assert_eq!(frags.len(), 2);
        // Sort by x: left fragment then right fragment in visual order.
        let mut by_x: Vec<&LayoutBox> = frags.iter().collect();
        by_x.sort_by(|a, b| {
            a.dimensions
                .content
                .x
                .partial_cmp(&b.dimensions.content.x)
                .unwrap()
        });
        let left = &by_x[0].dimensions.content;
        let right = &by_x[1].dimensions.content;
        let gap = right.x - (left.x + left.width);
        // One LTR space width (10px) preserved between the two words.
        assert_eq!(
            gap, 10.0,
            "RTL inter-word space must be preserved, got gap={gap}"
        );
    }

    #[test]
    fn rtl_three_words_preserve_both_gaps() {
        // A three-word RTL run must keep BOTH inter-word spaces (10px each).
        let w0 = "\u{05D0}\u{05D0}"; // אא
        let w1 = "\u{05D1}\u{05D1}"; // בב
        let w2 = "\u{05D2}\u{05D2}"; // גג
        let html = format!("<html><body><p id='p'>{w0} {w1} {w2}</p></body></html>");
        let (doc, t) = build(
            &html,
            "body{margin:0} p{margin:0;font-size:10px;direction:rtl}",
        );
        let m = FixedMeasurer { per: 10.0 };
        let root = layout(&doc, &t, 200.0, &m, &NoImages);
        let lines = lines_of(&root, &doc, "p");
        let frags = &lines[0].children;
        assert_eq!(frags.len(), 3);
        let mut by_x: Vec<&LayoutBox> = frags.iter().collect();
        by_x.sort_by(|a, b| {
            a.dimensions
                .content
                .x
                .partial_cmp(&b.dimensions.content.x)
                .unwrap()
        });
        // Both boundaries between visually-adjacent fragments hold a 10px space.
        for pair in by_x.windows(2) {
            let l = &pair[0].dimensions.content;
            let r = &pair[1].dimensions.content;
            let gap = r.x - (l.x + l.width);
            assert_eq!(gap, 10.0, "each RTL inter-word gap is one space, got {gap}");
        }
    }

    #[test]
    fn ltr_two_words_unchanged() {
        // NO-REGRESSION: plain LTR "aa bb" → x=0 and x=30 (20px word + 10px space).
        let (doc, t) = build(
            "<html><body><p id='p'>aa bb</p></body></html>",
            "body{margin:0} p{margin:0;font-size:10px}",
        );
        let m = FixedMeasurer { per: 10.0 };
        let root = layout(&doc, &t, 800.0, &m, &NoImages);
        let lines = lines_of(&root, &doc, "p");
        assert_eq!(lines[0].children[0].dimensions.content.x, 0.0);
        assert_eq!(lines[0].children[1].dimensions.content.x, 30.0);
    }

    #[test]
    fn rtl_single_word_unchanged() {
        // NO-REGRESSION: a single RTL word right-aligns; no spurious gap.
        let aa = "\u{05D0}\u{05D0}";
        let html = format!("<html><body><p id='p'>{aa}</p></body></html>");
        let (doc, t) = build(
            &html,
            "body{margin:0} p{margin:0;font-size:10px;direction:rtl}",
        );
        let m = FixedMeasurer { per: 10.0 };
        let root = layout(&doc, &t, 200.0, &m, &NoImages);
        let lines = lines_of(&root, &doc, "p");
        assert_eq!(lines[0].children.len(), 1);
        let frag = &lines[0].children[0].dimensions.content;
        let line_right = lines[0].dimensions.content.x + lines[0].dimensions.content.width;
        assert!((frag.x + frag.width - line_right).abs() < 1.0);
    }

    #[test]
    fn bidi_override_multiword_spacing_preserved() {
        // direction:rtl + bidi-override on two LTR words: whole line reverses to
        // visual "bb aa" but the inter-word space must remain (10px gap).
        let (doc, t) = build(
            "<html><body><p id='p'>aa bb</p></body></html>",
            "body{margin:0} p{margin:0;font-size:10px;direction:rtl;unicode-bidi:bidi-override}",
        );
        let m = FixedMeasurer { per: 10.0 };
        let root = layout(&doc, &t, 200.0, &m, &NoImages);
        let lines = lines_of(&root, &doc, "p");
        let frags = &lines[0].children;
        assert_eq!(frags.len(), 2);
        let mut by_x: Vec<&LayoutBox> = frags.iter().collect();
        by_x.sort_by(|a, b| {
            a.dimensions
                .content
                .x
                .partial_cmp(&b.dimensions.content.x)
                .unwrap()
        });
        let l = &by_x[0].dimensions.content;
        let r = &by_x[1].dimensions.content;
        let gap = r.x - (l.x + l.width);
        assert_eq!(
            gap, 10.0,
            "bidi-override multiword spacing must be preserved, got {gap}"
        );
    }

    #[test]
    fn isolate_makes_inner_phrase_neutral_to_parent() {
        // E64-M2: base LTR paragraph `HEB cc dd HEB2`, where HEB/HEB2 are Hebrew
        // (strong RTL) and `cc dd` is a latin phrase.
        //
        // CONTROL (no isolate): the whole line is one logical string, so the
        // parent bidi resolves the Hebrew neighbours relative to the embedded
        // latin run individually → visual L→R `[HEB, cc, dd, HEB2]` (first Hebrew
        // word stays leftmost).
        //
        // ISOLATE (`<bdi dir=ltr>cc dd</bdi>`): the latin phrase becomes ONE
        // neutral object to the parent, so the two surrounding Hebrew words form a
        // contiguous RTL pair around it and SWAP → visual L→R `[HEB2, cc, dd, HEB]`
        // (the Hebrew neighbours reorder across the now-neutral isolate boundary).
        // The inner latin `cc dd` stays `cc dd` in both (its own LTR order).
        let h = "\u{05D0}\u{05D0}"; // אא
        let h2 = "\u{05D1}\u{05D1}"; // בב
        let order = |html: &str| -> Vec<String> {
            let (doc, t) = build(html, "body{margin:0} p{margin:0;font-size:10px}");
            let m = FixedMeasurer { per: 10.0 };
            let root = layout(&doc, &t, 800.0, &m, &NoImages);
            let lines = lines_of(&root, &doc, "p");
            let mut v: Vec<(f32, String)> = lines[0]
                .children
                .iter()
                .filter_map(|c| c.text().map(|tx| (c.dimensions.content.x, tx.to_string())))
                .collect();
            v.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap());
            v.into_iter().map(|(_, s)| s).collect()
        };

        let control = order(&format!(
            "<html><body><p id='p'>{h} cc dd {h2}</p></body></html>"
        ));
        let isolate = order(&format!(
            "<html><body><p id='p'>{h} <bdi dir='ltr'>cc dd</bdi> {h2}</p></body></html>"
        ));

        // Control: first Hebrew word is leftmost, second is rightmost.
        assert_eq!(
            control,
            vec![h.to_string(), "cc".into(), "dd".into(), h2.to_string()],
            "control (merged) visual order"
        );
        // Isolate: the latin phrase is neutral, so the Hebrew neighbours swap.
        assert_eq!(
            isolate,
            vec![h2.to_string(), "cc".into(), "dd".into(), h.to_string()],
            "isolate (bdi neutral object) visual order — Hebrew neighbours swapped"
        );
        // The two must differ — proving the isolate boundary changed parent bidi.
        assert_ne!(control, isolate);
    }

    #[test]
    fn ltr_no_special_props_unchanged() {
        // NO-REGRESSION: a plain LTR line lays out identically (frag text + x).
        let (doc, t) = build(
            "<html><body><p id='p'>aaa bbb ccc</p></body></html>",
            "body{margin:0} p{margin:0;font-size:10px}",
        );
        let m = FixedMeasurer { per: 10.0 };
        let root = layout(&doc, &t, 800.0, &m, &NoImages);
        let lines = lines_of(&root, &doc, "p");
        assert_eq!(lines.len(), 1);
        assert_eq!(lines[0].children[0].dimensions.content.x, 0.0);
        assert_eq!(lines[0].children[1].dimensions.content.x, 40.0);
        assert_eq!(lines[0].children[2].dimensions.content.x, 80.0);
        assert_eq!(lines[0].children[0].text(), Some("aaa"));
    }

    // --- E7-M2: ::before / ::after generated boxes ---

    use boxtree::build_box_tree;
    use starfish_style::{PseudoElement, Rgba};

    /// First text in a box subtree, pre-order.
    fn first_text(b: &LayoutBox) -> Option<&str> {
        if let Some(t) = b.text() {
            return Some(t);
        }
        b.children.iter().find_map(first_text)
    }

    #[test]
    fn before_prepends_generated_box() {
        let (doc, t) = build(
            "<body><div>hi</div></body>",
            "div::before { content: \"\u{2192} \" }",
        );
        let root = build_box_tree(&doc, &t, find(&doc, "body"), Viewport::from_width(800.0), &NoImages);
        let div = box_for(&root, find(&doc, "div")).unwrap();
        let first = &div.children[0];
        assert_eq!(first.kind, BoxKind::InlineBox);
        assert!(matches!(
            first.style,
            BoxStyleRef::Generated {
                side: PseudoElement::Before,
                ..
            }
        ));
        assert_eq!(first.children[0].kind, BoxKind::TextRun);
        assert_eq!(first.children[0].text(), Some("\u{2192} "));
        // the div's own text follows.
        assert!(div.children[1..]
            .iter()
            .any(|c| first_text(c) == Some("hi")));
    }

    #[test]
    fn after_appends_generated_box() {
        let (doc, t) = build(
            "<body><a>link</a></body>",
            "a::after { content: \" \u{2197}\" }",
        );
        let root = build_box_tree(&doc, &t, find(&doc, "body"), Viewport::from_width(800.0), &NoImages);
        let a = box_for(&root, find(&doc, "a")).unwrap();
        let last = a.children.last().unwrap();
        assert_eq!(last.kind, BoxKind::InlineBox);
        assert!(matches!(
            last.style,
            BoxStyleRef::Generated {
                side: PseudoElement::After,
                ..
            }
        ));
        assert_eq!(last.children[0].text(), Some(" \u{2197}"));
    }

    // E53-M3: a `<q>` auto-quotes via the UA `q::before{open-quote}` /
    // `q::after{close-quote}` rules; with `q{quotes:'«' '»'}` the generated boxes
    // carry the open mark before and the close mark after as text runs.
    #[test]
    fn q_open_close_quote_boxes() {
        let (doc, t) = build(
            "<body><q>hi</q></body>",
            "q { quotes: \"\u{ab}\" \"\u{bb}\" }",
        );
        let root = build_box_tree(&doc, &t, find(&doc, "body"), Viewport::from_width(800.0), &NoImages);
        let q = box_for(&root, find(&doc, "q")).unwrap();
        let first = &q.children[0];
        let last = q.children.last().unwrap();
        assert!(matches!(
            first.style,
            BoxStyleRef::Generated { side: PseudoElement::Before, .. }
        ));
        assert_eq!(first.children[0].text(), Some("\u{ab}"));
        assert!(matches!(
            last.style,
            BoxStyleRef::Generated { side: PseudoElement::After, .. }
        ));
        assert_eq!(last.children[0].text(), Some("\u{bb}"));
    }

    #[test]
    fn content_none_no_generated_box() {
        // No ::before rule at all → no extra child (no-regression).
        let (doc, t) = build("<body><div>hi</div></body>", "div { color: red }");
        let root = build_box_tree(&doc, &t, find(&doc, "body"), Viewport::from_width(800.0), &NoImages);
        let div = box_for(&root, find(&doc, "div")).unwrap();
        assert!(div
            .children
            .iter()
            .all(|c| !matches!(c.style, BoxStyleRef::Generated { .. })));
    }

    #[test]
    fn empty_content_box_without_textrun() {
        let (doc, t) = build(
            "<body><div>hi</div></body>",
            "div::before { content: \"\" }",
        );
        let root = build_box_tree(&doc, &t, find(&doc, "body"), Viewport::from_width(800.0), &NoImages);
        let div = box_for(&root, find(&doc, "div")).unwrap();
        let first = &div.children[0];
        assert!(matches!(first.style, BoxStyleRef::Generated { .. }));
        assert_eq!(first.kind, BoxKind::InlineBox);
        assert!(
            first.children.is_empty(),
            "empty content → no TextRun child"
        );
    }

    #[test]
    fn generated_box_resolves_pseudo_style() {
        let (doc, t) = build(
            "<body><div>hi</div></body>",
            "div::before { content: \"x\"; color: #ff0000 }",
        );
        let root = build_box_tree(&doc, &t, find(&doc, "body"), Viewport::from_width(800.0), &NoImages);
        let div = box_for(&root, find(&doc, "div")).unwrap();
        let gen = &div.children[0];
        let s = gen.style(&t).expect("generated box style resolves");
        assert_eq!(
            s.color,
            Rgba {
                r: 255,
                g: 0,
                b: 0,
                a: 255
            }
        );
    }

    // --- E35-M3: ::first-letter box-tree split ---

    /// Flatten a box subtree's `TextRun`s in document order: (text, is first-letter).
    fn text_runs(b: &LayoutBox) -> Vec<(String, bool)> {
        let mut out = Vec::new();
        fn walk(b: &LayoutBox, out: &mut Vec<(String, bool)>) {
            if b.kind == BoxKind::TextRun {
                let fl = matches!(
                    b.style,
                    BoxStyleRef::Generated {
                        side: PseudoElement::FirstLetter,
                        ..
                    }
                );
                out.push((b.text().unwrap_or("").to_string(), fl));
            }
            for c in &b.children {
                walk(c, out);
            }
        }
        walk(b, &mut out);
        out
    }

    #[test]
    fn first_letter_splits_first_run() {
        // `p::first-letter` → "H" (Generated{FirstLetter}) then "ello" (Node).
        let (doc, t) = build("<body><p>Hello</p></body>", "p::first-letter { color: #c00 }");
        let root = build_box_tree(&doc, &t, find(&doc, "body"), Viewport::from_width(800.0), &NoImages);
        let p = box_for(&root, find(&doc, "p")).unwrap();
        let runs = text_runs(p);
        assert_eq!(
            runs,
            vec![("H".to_string(), true), ("ello".to_string(), false)],
        );
    }

    #[test]
    fn first_letter_no_rule_single_run() {
        // No rule → one "Hello" run, no FirstLetter split (byte-identical).
        let (doc, t) = build("<body><p>Hello</p></body>", "p { color: blue }");
        let root = build_box_tree(&doc, &t, find(&doc, "body"), Viewport::from_width(800.0), &NoImages);
        let p = box_for(&root, find(&doc, "p")).unwrap();
        let runs = text_runs(p);
        assert_eq!(runs, vec![("Hello".to_string(), false)]);
    }

    #[test]
    fn first_letter_resolves_pseudo_style() {
        // The "H" run resolves to the enlarged red ::first-letter style.
        let (doc, t) = build(
            "<body><p>Hi</p></body>",
            "p::first-letter { font-size: 2em; color: #c00 }",
        );
        let root = build_box_tree(&doc, &t, find(&doc, "body"), Viewport::from_width(800.0), &NoImages);
        let p = box_for(&root, find(&doc, "p")).unwrap();
        let fl = p
            .children
            .iter()
            .find(|c| {
                matches!(
                    c.style,
                    BoxStyleRef::Generated {
                        side: PseudoElement::FirstLetter,
                        ..
                    }
                )
            })
            .expect("first-letter run");
        let s = fl.style(&t).expect("first-letter style resolves");
        assert_eq!(
            s.color,
            Rgba {
                r: 0xcc,
                g: 0,
                b: 0,
                a: 255
            }
        );
        // 2em over the default 16px → 32px.
        assert_eq!(s.font_size, 32.0);
    }

    #[test]
    fn first_letter_empty_block_no_panic() {
        // Empty block / no text → no-op, no panic, no FirstLetter run.
        let (doc, t) = build("<body><p></p></body>", "p::first-letter { color: #c00 }");
        let root = build_box_tree(&doc, &t, find(&doc, "body"), Viewport::from_width(800.0), &NoImages);
        let p = box_for(&root, find(&doc, "p")).unwrap();
        assert!(text_runs(p).iter().all(|(_, fl)| !fl));
    }

    // --- E56-M2: initial-letter (drop cap) ---

    #[test]
    fn initial_letter_marks_run_scale() {
        // `initial-letter: 3` on ::first-letter → the "H" run carries scale 3.0;
        // a plain ::first-letter (no initial-letter) leaves the scale None.
        let (doc, t) = build(
            "<body><p>Hello</p></body>",
            "p::first-letter { initial-letter: 3 }",
        );
        let root = build_box_tree(&doc, &t, find(&doc, "body"), Viewport::from_width(800.0), &NoImages);
        let p = box_for(&root, find(&doc, "p")).unwrap();
        let fl = p
            .children
            .iter()
            .find(|c| {
                matches!(
                    c.style,
                    BoxStyleRef::Generated {
                        side: PseudoElement::FirstLetter,
                        ..
                    }
                )
            })
            .expect("first-letter run");
        assert_eq!(fl.children[0].initial_letter_scale, Some(3.0)); // E115-M2: the run inside

        let (doc2, t2) = build("<body><p>Hello</p></body>", "p::first-letter { color: #c00 }");
        let root2 = build_box_tree(&doc2, &t2, find(&doc2, "body"), Viewport::from_width(800.0), &NoImages);
        let p2 = box_for(&root2, find(&doc2, "p")).unwrap();
        let fl2 = p2
            .children
            .iter()
            .find(|c| {
                matches!(
                    c.style,
                    BoxStyleRef::Generated {
                        side: PseudoElement::FirstLetter,
                        ..
                    }
                )
            })
            .expect("first-letter run");
        assert_eq!(fl2.children[0].initial_letter_scale, None); // plain ::first-letter unchanged
    }

    #[test]
    fn initial_letter_enlarges_first_line() {
        // The drop-cap "H" is laid out at 3× font-size, so the first line box
        // (which contains it) is ~3× as tall (1.2 * 20 * 3 = 72) vs the 24px
        // plain-first-letter baseline.
        let (doc, t) = build(
            "<html><body><p id='p'>Hello world this is a paragraph of text</p></body></html>",
            "body{margin:0} p{margin:0;font-size:20px} p::first-letter{initial-letter:3}",
        );
        let root = layout(&doc, &t, 800.0, &DefaultMeasurer, &NoImages);
        let p = box_for(&root, find_id(&doc, "p")).unwrap();
        let first_line = p
            .children
            .iter()
            .find(|c| c.kind == BoxKind::LineBox)
            .unwrap();
        // 1.2 * (20 * 3) = 72.
        assert_eq!(first_line.dimensions.content.height, 72.0);
    }

    #[test]
    fn first_line_is_laid_out_in_its_styles() {
        // E115-M3: the words on the first line take the `::first-line` style
        // (and its font size), the ones after keep the block's. At 20px only
        // "aaaa" fits (40 + 10 + 40 > 75); the line ends there though "bbbb"
        // at 10px would fit after it.
        let (doc, t) = build(
            "<html><body><p id='p'>aaaa bbbb cccc dddd</p></body></html>",
            "body{margin:0} p{margin:0;width:75px;font-size:10px} p::first-line{font-size:20px}",
        );
        let root = layout(&doc, &t, 800.0, &DefaultMeasurer, &NoImages);
        let p = box_for(&root, find_id(&doc, "p")).unwrap();
        let lines: Vec<Vec<(String, bool)>> = p
            .children
            .iter()
            .filter(|c| c.kind == BoxKind::LineBox)
            .map(|l| {
                let first = |c: &LayoutBox| matches!(c.style, BoxStyleRef::Generated { side: PseudoElement::FirstLine, .. });
                l.children.iter().map(|c| (c.text.clone().unwrap_or_default(), first(c))).collect()
            })
            .collect();
        assert!(lines[0].iter().all(|w| w.1) && lines[1..].iter().flatten().all(|w| !w.1), "{lines:?}");
        let on_first: String = lines[0].iter().map(|w| w.0.as_str()).collect();
        assert_eq!(on_first.trim(), "aaaa", "{lines:?}");
        assert!(!lines[1][0].0.starts_with(' '), "{lines:?}");
    }

    // --- E56-M3: hanging-punctuation: first ---

    #[test]
    fn hanging_punctuation_first_hangs_leading_quote() {
        // `hanging-punctuation: first` on a <p> whose first line starts with a
        // leading opening quote shifts the first TextRun fragment LEFT by the
        // quote's advance (one char = 10px with FixedMeasurer), so the quote
        // hangs into the start margin (negative x).
        let m = FixedMeasurer { per: 10.0 };
        let (doc, t) = build(
            "<html><body><p id='p'>\u{201C}Quoted text here</p></body></html>",
            "body{margin:0} p{margin:0;padding:0;hanging-punctuation:first}",
        );
        let root = layout(&doc, &t, 800.0, &m, &NoImages);
        let p = box_for(&root, find_id(&doc, "p")).unwrap();
        let frags = text_frags(p);
        // First fragment begins with the opening quote and sits at x = -10.
        assert!(frags[0].0.starts_with('\u{201C}'), "frags: {frags:?}");
        assert!(
            (frags[0].1 - (-10.0)).abs() < 0.01,
            "expected first fragment at x=-10, got {} ({frags:?})",
            frags[0].1
        );
    }

    #[test]
    fn hanging_punctuation_off_keeps_quote_at_origin() {
        // Without the property the leading quote sits at x=0 (byte-identity).
        let m = FixedMeasurer { per: 10.0 };
        let (doc, t) = build(
            "<html><body><p id='p'>\u{201C}Quoted text here</p></body></html>",
            "body{margin:0} p{margin:0;padding:0}",
        );
        let root = layout(&doc, &t, 800.0, &m, &NoImages);
        let p = box_for(&root, find_id(&doc, "p")).unwrap();
        let frags = text_frags(p);
        assert!(
            (frags[0].1 - 0.0).abs() < 0.01,
            "expected first fragment at x=0, got {} ({frags:?})",
            frags[0].1
        );
    }

    #[test]
    fn hanging_punctuation_first_ignores_non_opener() {
        // Leading char is a letter, not an opener → no shift (x=0) even with prop.
        let m = FixedMeasurer { per: 10.0 };
        let (doc, t) = build(
            "<html><body><p id='p'>Plain text here</p></body></html>",
            "body{margin:0} p{margin:0;padding:0;hanging-punctuation:first}",
        );
        let root = layout(&doc, &t, 800.0, &m, &NoImages);
        let p = box_for(&root, find_id(&doc, "p")).unwrap();
        let frags = text_frags(p);
        assert!(
            (frags[0].1 - 0.0).abs() < 0.01,
            "expected first fragment at x=0, got {} ({frags:?})",
            frags[0].1
        );
    }

    #[test]
    fn attr_content_in_box() {
        let (doc, t) = build(
            "<body><div data-x='NEW'>hi</div></body>",
            "[data-x]::before { content: attr(data-x) }",
        );
        let root = build_box_tree(&doc, &t, find(&doc, "body"), Viewport::from_width(800.0), &NoImages);
        let div = box_for(&root, find(&doc, "div")).unwrap();
        assert_eq!(div.children[0].children[0].text(), Some("NEW"));
    }

    // E53-M2: `p::before{content:url(img)}` → the ::before pseudo wraps an
    // Image replaced box whose src (text) is the url.
    #[test]
    fn content_url_makes_image_pseudo() {
        let (doc, t) = build(
            "<body><p>hi</p></body>",
            "p::before { content: url(img) }",
        );
        let root = build_box_tree(&doc, &t, find(&doc, "body"), Viewport::from_width(800.0), &StubImages);
        let p = box_for(&root, find(&doc, "p")).unwrap();
        // First child of <p> is the ::before pseudo (InlineBox) wrapping an Image.
        let gen = &p.children[0];
        assert_eq!(gen.children.len(), 1);
        let img = &gen.children[0];
        assert_eq!(img.kind, BoxKind::Image);
        assert_eq!(img.text(), Some("img"));
        // It resolves the ::before pseudo style (Generated ref).
        assert!(matches!(
            img.style,
            BoxStyleRef::Generated { side: PseudoElement::Before, .. }
        ));
    }

    // E53-M2: a sized image pseudo lays out at the image's intrinsic size.
    #[test]
    fn content_url_image_intrinsic_size() {
        let (doc, t) = build(
            "<html><body><p>hi</p></body></html>",
            "body{margin:0} p::before{content:url(img)}",
        );
        let root = layout(&doc, &t, 800.0, &DefaultMeasurer, &StubImages);
        let img = image_box(&root);
        assert_eq!(img.dimensions.content.width, 40.0);
        assert_eq!(img.dimensions.content.height, 20.0);
    }

    // E53-M2: `content: none` → no ::before pseudo box at all.
    #[test]
    fn content_none_no_pseudo() {
        let (doc, t) = build(
            "<body><p>hi</p></body>",
            "p::before { content: none }",
        );
        let root = build_box_tree(&doc, &t, find(&doc, "body"), Viewport::from_width(800.0), &StubImages);
        let p = box_for(&root, find(&doc, "p")).unwrap();
        // Only the text run, no generated pseudo.
        assert!(p
            .children
            .iter()
            .all(|c| !matches!(c.style, BoxStyleRef::Generated { side: PseudoElement::Before, .. })));
    }

    #[test]
    fn img_has_no_pseudo_box() {
        // <img> is a replaced element → no generated content child.
        let (doc, t) = build(
            "<div><img src='a.png'></div>",
            "img::before { content: \"x\" }",
        );
        let root = build_box_tree(&doc, &t, find(&doc, "div"), Viewport::from_width(800.0), &NoImages);
        let img = box_for(&root, find(&doc, "img")).unwrap();
        assert_eq!(img.kind, BoxKind::Image);
        assert!(img.children.is_empty());
    }

    // --- E15-M2: responsive image source selection ---

    /// Build the box tree for `html` at viewport width `w` and return the chosen
    /// `<img>` box text (the resolved url).
    fn img_url_at(html: &str, w: f32) -> String {
        let (doc, t) = build(html, "");
        let root = build_box_tree(&doc, &t, find(&doc, "body"), Viewport::from_width(w), &NoImages);
        box_for(&root, find(&doc, "img"))
            .unwrap()
            .text()
            .unwrap()
            .split(starfish_style::DENSITY)
            .next()
            .unwrap()
            .to_string()
    }

    #[test]
    fn plain_img_src_byte_identical() {
        // No srcset, not under <picture> → box.text == raw src, exactly as before.
        assert_eq!(img_url_at("<body><img src='p.png'></body>", 800.0), "p.png");
    }

    #[test]
    fn img_srcset_width_sizes_selects_per_viewport() {
        let html = "<body><img srcset=\"s.png 320w, l.png 640w\" \
                    sizes=\"(max-width:600px) 100vw, 50vw\" src=\"f.png\"></body>";
        // vp 500: media matches → 100vw = 500; 640 >= 500 (smallest) → l.png.
        assert_eq!(img_url_at(html, 500.0), "l.png");
        // vp 800: media fails → 50vw = 400; 640 >= 400 (smallest >= target) → l.png.
        assert_eq!(img_url_at(html, 800.0), "l.png");

        // Add a 300w candidate to force s-vs-l divergence at the two viewports.
        let html3 = "<body><img srcset=\"s.png 300w, l.png 640w\" \
                     sizes=\"(max-width:600px) 50vw, 25vw\" src=\"f.png\"></body>";
        // vp 500: 50vw = 250; 300 >= 250 (smallest) → s.png.
        assert_eq!(img_url_at(html3, 500.0), "s.png");
        // vp 800: 25vw = 200; 300 >= 200 → s.png (still smallest above).
        assert_eq!(img_url_at(html3, 800.0), "s.png");
    }

    #[test]
    fn picture_source_media_selects() {
        let html = "<body><picture>\
                    <source media=\"(min-width:700px)\" srcset=\"big.png\">\
                    <img src=\"small.png\"></picture></body>";
        // vp 800: source media matches → big.png.
        assert_eq!(img_url_at(html, 800.0), "big.png");
        // vp 500: source media fails → fall back to <img src> = small.png.
        assert_eq!(img_url_at(html, 500.0), "small.png");
    }

    #[test]
    fn picture_source_type_skips_unsupported() {
        // image/avif unsupported → skipped; image/webp supported → y.webp.
        let html = "<body><picture>\
                    <source type=\"image/avif\" srcset=\"x.avif\">\
                    <source type=\"image/webp\" srcset=\"y.webp\">\
                    <img src=\"z.png\"></picture></body>";
        assert_eq!(img_url_at(html, 800.0), "y.webp");
    }

    // --- E7-M3: table layout ---

    /// Lay out `html`+`css` against a fixed measurer (per=10) and a wide
    /// viewport; return the root box. `body`/`table`/cells get zero margins so
    /// table geometry is clean.
    fn table_layout(html: &str, css: &str) -> (Document, LayoutBox) {
        let m = FixedMeasurer { per: 10.0 };
        let (doc, t) = build(html, css);
        let root = layout(&doc, &t, 1000.0, &m, &NoImages);
        (doc, root)
    }

    fn cell_box<'a>(root: &'a LayoutBox, doc: &Document, id: &str) -> &'a LayoutBox {
        box_for(root, find_id(doc, id)).unwrap()
    }

    #[test]
    fn table_2x2_no_spacing() {
        // Each cell content "abcde" = 50 wide, height 20 (one line).
        let html = "<html><body><table>\
            <tr><td id='a'>abcde</td><td id='b'>abcde</td></tr>\
            <tr><td id='c'>abcde</td><td id='d'>abcde</td></tr>\
            </table></body></html>";
        let css = "body{margin:0} table{margin:0;border-spacing:0} \
                   td{padding:0;border:0;line-height:20px}";
        let (doc, root) = table_layout(html, css);
        let a = cell_box(&root, &doc, "a").dimensions.border_box();
        let b = cell_box(&root, &doc, "b").dimensions.border_box();
        let c = cell_box(&root, &doc, "c").dimensions.border_box();
        let d = cell_box(&root, &doc, "d").dimensions.border_box();
        assert_eq!((a.x, a.y, a.width), (0.0, 0.0, 50.0));
        assert_eq!((b.x, b.y, b.width), (50.0, 0.0, 50.0));
        assert_eq!((c.x, c.y), (0.0, 20.0));
        assert_eq!((d.x, d.y), (50.0, 20.0));
        // Table content height = 40.
        let table = box_for(&root, find(&doc, "table")).unwrap();
        assert_eq!(table.dimensions.content.height, 40.0);
    }

    #[test]
    fn table_column_sizes_to_widest_cell() {
        // col 0: "ab"(20) and "abcdef"(60) → col 0 = 60.
        let html = "<html><body><table>\
            <tr><td id='a'>ab</td></tr>\
            <tr><td id='b'>abcdef</td></tr>\
            </table></body></html>";
        let css = "body{margin:0} table{margin:0;border-spacing:0} td{padding:0;border:0}";
        let (doc, root) = table_layout(html, css);
        let a = cell_box(&root, &doc, "a").dimensions.border_box();
        let b = cell_box(&root, &doc, "b").dimensions.border_box();
        assert_eq!(a.width, 60.0); // narrow cell stretched to column width
        assert_eq!(b.width, 60.0);
    }

    #[test]
    fn table_border_spacing_gaps() {
        // 2×2, content 50 wide / 20 tall, border-spacing 10.
        let html = "<html><body><table>\
            <tr><td id='a'>abcde</td><td id='b'>abcde</td></tr>\
            <tr><td id='c'>abcde</td><td id='d'>abcde</td></tr>\
            </table></body></html>";
        let css = "body{margin:0} table{margin:0;border-spacing:10px} \
                   td{padding:0;border:0;line-height:20px}";
        let (doc, root) = table_layout(html, css);
        let a = cell_box(&root, &doc, "a").dimensions.border_box();
        let b = cell_box(&root, &doc, "b").dimensions.border_box();
        let c = cell_box(&root, &doc, "c").dimensions.border_box();
        assert_eq!((a.x, a.y), (10.0, 10.0));
        assert_eq!(b.x, 10.0 + 50.0 + 10.0); // 70
        assert_eq!(c.y, 10.0 + 20.0 + 10.0); // 40
        let table = box_for(&root, find(&doc, "table")).unwrap();
        // height = 20+20 + 10*3 = 70; width = 50+50 + 10*3 = 130.
        assert_eq!(table.dimensions.content.height, 70.0);
        assert_eq!(table.dimensions.content.width, 130.0);
    }

    #[test]
    fn table_border_spacing_two_lengths() {
        let html = "<html><body><table>\
            <tr><td id='a'>abcde</td><td id='b'>abcde</td></tr>\
            <tr><td id='c'>abcde</td></tr>\
            </table></body></html>";
        let css = "body{margin:0} table{margin:0;border-spacing:4px 12px} \
                   td{padding:0;border:0;line-height:20px}";
        let (doc, root) = table_layout(html, css);
        let b = cell_box(&root, &doc, "b").dimensions.border_box();
        let c = cell_box(&root, &doc, "c").dimensions.border_box();
        assert_eq!(b.x, 4.0 + 50.0 + 4.0); // horizontal uses 4
        assert_eq!(c.y, 12.0 + 20.0 + 12.0); // vertical uses 12
    }

    #[test]
    fn table_border_collapse_ignores_spacing() {
        // E40-M1: a 2×2 table with border-spacing:10px set, once collapsed and
        // once separate. Collapse must ignore the spacing (cells abut, table
        // width = 100); separate must keep the 10px gaps (table width = 130).
        let html = "<html><body><table>\
            <tr><td id='a'>abcde</td><td id='b'>abcde</td></tr>\
            <tr><td id='c'>abcde</td><td id='d'>abcde</td></tr>\
            </table></body></html>";

        // Collapsed: spacing ignored → second column at x=50, table width=100.
        let css_collapse = "body{margin:0} \
            table{margin:0;border-spacing:10px;border-collapse:collapse} \
            td{padding:0;border:0;line-height:20px}";
        let (doc, root) = table_layout(html, css_collapse);
        let b = cell_box(&root, &doc, "b").dimensions.border_box();
        let c = cell_box(&root, &doc, "c").dimensions.border_box();
        assert_eq!((b.x, b.y), (50.0, 0.0)); // cells abut, no gap
        assert_eq!((c.x, c.y), (0.0, 20.0));
        let table = box_for(&root, find(&doc, "table")).unwrap();
        assert_eq!(table.dimensions.content.width, 100.0);
        assert_eq!(table.dimensions.content.height, 40.0);

        // Separate (explicit): the 10px gaps are kept → second column at x=70,
        // table width=130. Asserts the two modes diverge.
        let css_sep = "body{margin:0} \
            table{margin:0;border-spacing:10px;border-collapse:separate} \
            td{padding:0;border:0;line-height:20px}";
        let (doc2, root2) = table_layout(html, css_sep);
        let b2 = cell_box(&root2, &doc2, "b").dimensions.border_box();
        let c2 = cell_box(&root2, &doc2, "c").dimensions.border_box();
        assert_eq!(b2.x, 70.0); // 10 + 50 + 10
        assert_eq!(c2.y, 40.0); // 10 + 20 + 10
        let table2 = box_for(&root2, find(&doc2, "table")).unwrap();
        assert_eq!(table2.dimensions.content.width, 130.0);
        assert_eq!(table2.dimensions.content.height, 70.0);
        // The two modes must produce different geometry.
        assert_ne!(
            table.dimensions.content.width,
            table2.dimensions.content.width
        );
    }

    #[test]
    fn table_colspan_two() {
        // Row 0: one colspan=2 cell. Row 1: two cells each 40 wide.
        let html = "<html><body><table>\
            <tr><td id='span' colspan='2'>x</td></tr>\
            <tr><td id='l'>abcd</td><td id='r'>abcd</td></tr>\
            </table></body></html>";
        let css = "body{margin:0} table{margin:0;border-spacing:6px} \
                   td{padding:0;border:0;line-height:20px}";
        let (doc, root) = table_layout(html, css);
        let s = cell_box(&root, &doc, "span").dimensions.border_box();
        let l = cell_box(&root, &doc, "l").dimensions.border_box();
        let r = cell_box(&root, &doc, "r").dimensions.border_box();
        // cols 40,40; spanning cell width = 40+40+6 = 86, at x=6.
        assert_eq!(s.x, 6.0);
        assert_eq!(s.width, 86.0);
        assert_eq!(l.x, 6.0);
        assert_eq!(r.x, 6.0 + 40.0 + 6.0); // 52
    }

    #[test]
    fn table_rowspan_two() {
        // Col 0 cell rowspan=2 (height 60). Col 1 two cells each height 25.
        let html = "<html><body><table>\
            <tr><td id='span' rowspan='2'>x</td><td id='t'>top</td></tr>\
            <tr><td id='b'>bot</td></tr>\
            </table></body></html>";
        let css = "body{margin:0} table{margin:0;border-spacing:0} \
                   td{padding:0;border:0;line-height:25px} \
                   #span{line-height:60px}";
        let (doc, root) = table_layout(html, css);
        let s = cell_box(&root, &doc, "span").dimensions.border_box();
        let t = cell_box(&root, &doc, "t").dimensions.border_box();
        let b = cell_box(&root, &doc, "b").dimensions.border_box();
        // The rowspan cell spans both rows → its height covers both row heights.
        assert!(s.height >= 60.0, "rowspan height {}", s.height);
        // Row 1 cell sits below row 0 cell; col 0 slot in row 1 is occupied.
        assert!(b.y >= t.y + t.height, "b.y {} t {}", b.y, t.y + t.height);
        // col-1 cells are in column 1 (right of the rowspan cell).
        assert!(t.x > s.x);
        assert_eq!(b.x, t.x);
    }

    #[test]
    fn table_rowspan_overhang_single_row_no_panic() {
        // A rowspan=2 cell in a 1-row table overhangs the bottom. The span must
        // clamp to the single existing row — no index-out-of-bounds panic.
        let html = "<html><body><table>\
            <tr><td id='x' rowspan='2'>x</td></tr>\
            </table></body></html>";
        let css = "body{margin:0} table{margin:0;border-spacing:0} \
                   td{padding:0;border:0;line-height:20px}";
        let (doc, root) = table_layout(html, css);
        let x = cell_box(&root, &doc, "x").dimensions.border_box();
        // Renders into the single row (height 20), not 0, no panic.
        assert_eq!(x.y, 0.0);
        assert!(x.height >= 20.0, "height {}", x.height);
    }

    #[test]
    fn table_rowspan_overhang_last_row_no_panic() {
        // A rowspan=3 cell starting in the last row of a 2-row table overhangs.
        // The span clamps to the last existing row — no panic.
        let html = "<html><body><table>\
            <tr><td id='a'>a</td></tr>\
            <tr><td id='b' rowspan='3'>b</td></tr>\
            </table></body></html>";
        let css = "body{margin:0} table{margin:0;border-spacing:0} \
                   td{padding:0;border:0;line-height:20px}";
        let (doc, root) = table_layout(html, css);
        let a = cell_box(&root, &doc, "a").dimensions.border_box();
        let b = cell_box(&root, &doc, "b").dimensions.border_box();
        // b is in row 1, below a; clamped to the single last row.
        assert!(b.y >= a.y + a.height, "b.y {} a {}", b.y, a.y + a.height);
        assert!(b.height >= 20.0, "height {}", b.height);
    }

    #[test]
    fn table_rowspan_two_in_range_spans_both_rows() {
        // Regression: an in-range rowspan=2 (2-row table, cell in row 0 spanning
        // both rows) still covers both row heights + interior spacing.
        let html = "<html><body><table>\
            <tr><td id='span' rowspan='2'>x</td><td id='t'>top</td></tr>\
            <tr><td id='b'>bot</td></tr>\
            </table></body></html>";
        let css = "body{margin:0} table{margin:0;border-spacing:8px} \
                   td{padding:0;border:0;line-height:25px}";
        let (doc, root) = table_layout(html, css);
        let s = cell_box(&root, &doc, "span").dimensions.border_box();
        // Two rows of 25 each + one interior v-spacing of 8 = 58.
        assert_eq!(s.height, 25.0 + 8.0 + 25.0);
        assert_eq!(s.y, 8.0); // outer top spacing
    }

    #[test]
    fn table_deeply_nested_no_stack_overflow() {
        // 25 levels of table-in-cell-in-table-... (100 boxes) must not overflow the stack;
        // beyond MAX_TABLE_NESTING it degrades to plain block layout.
        let mut html = String::from("<html><body>");
        for _ in 0..25 {
            html.push_str("<table><tr><td>");
        }
        html.push('x');
        for _ in 0..25 {
            html.push_str("</td></tr></table>");
        }
        html.push_str("</body></html>");
        let css = "body{margin:0} table{margin:0;border-spacing:0} td{padding:0;border:0}";
        // Must complete without panicking / overflowing.
        let (_doc, root) = table_layout(&html, css);
        assert!(root.dimensions.content.height >= 0.0);
    }

    #[test]
    fn table_ragged_rows_no_panic() {
        // Row 0 has 3 cells, row 1 has 2 → column count 3, no panic.
        let html = "<html><body><table>\
            <tr><td>a</td><td>b</td><td id='c'>c</td></tr>\
            <tr><td>d</td><td>e</td></tr>\
            </table></body></html>";
        let css = "body{margin:0} table{margin:0;border-spacing:0} td{padding:0;border:0}";
        let (doc, root) = table_layout(html, css);
        // Column 2 exists from row 0's third cell.
        let c = cell_box(&root, &doc, "c").dimensions.border_box();
        assert!(c.x > 0.0);
    }

    #[test]
    fn table_set_width_distributes() {
        // width:300; two columns preferred 50 each → each grows to 150.
        let html = "<html><body><table>\
            <tr><td id='a'>abcde</td><td id='b'>abcde</td></tr>\
            </table></body></html>";
        let css = "body{margin:0} table{margin:0;width:300px;border-spacing:0} \
                   td{padding:0;border:0}";
        let (doc, root) = table_layout(html, css);
        let a = cell_box(&root, &doc, "a").dimensions.border_box();
        let b = cell_box(&root, &doc, "b").dimensions.border_box();
        assert_eq!(a.width, 150.0);
        assert_eq!(b.width, 150.0);
        assert_eq!(a.x, 0.0);
        assert_eq!(b.x, 150.0);
    }

    // E40-M2: `table-layout:fixed` — column widths come from the first row's
    // explicit cell widths; the remainder splits among auto columns; later-row
    // content does NOT widen columns.
    #[test]
    fn table_fixed_first_row_widths_ignore_content() {
        // width:300; first row: col0 width:200px, col1 auto → 200 / 100.
        // Second row's long text must NOT change the columns (still 200/100).
        let html = "<html><body><table id='t'>\
            <tr><td id='a' style='width:200px'>x</td><td id='b'>x</td></tr>\
            <tr><td id='c'>abcdefghijklmnop</td><td id='d'>abcdefghijklmnop</td></tr>\
            </table></body></html>";
        let css = "body{margin:0} table{margin:0;width:300px;border-spacing:0;table-layout:fixed} \
                   td{padding:0;border:0}";
        let (doc, root) = table_layout(html, css);
        let a = cell_box(&root, &doc, "a").dimensions.border_box();
        let b = cell_box(&root, &doc, "b").dimensions.border_box();
        let c = cell_box(&root, &doc, "c").dimensions.border_box();
        let d = cell_box(&root, &doc, "d").dimensions.border_box();
        assert_eq!(a.width, 200.0);
        assert_eq!(b.width, 100.0);
        // Content length is irrelevant under fixed layout.
        assert_eq!(c.width, 200.0);
        assert_eq!(d.width, 100.0);
        assert_eq!(b.x, 200.0);
    }

    #[test]
    fn table_auto_vs_fixed_differ_by_content() {
        // Same markup, table-layout:auto sizes col0 by its (long) content, so
        // the columns differ from the fixed case above.
        let html = "<html><body><table id='t'>\
            <tr><td id='a' style='width:200px'>x</td><td id='b'>x</td></tr>\
            <tr><td id='c'>abcdefghijklmnop</td><td id='d'>abcdefghijklmnop</td></tr>\
            </table></body></html>";
        let css = "body{margin:0} table{margin:0;width:300px;border-spacing:0;table-layout:auto} \
                   td{padding:0;border:0}";
        let (doc, root) = table_layout(html, css);
        let a = cell_box(&root, &doc, "a").dimensions.border_box();
        let b = cell_box(&root, &doc, "b").dimensions.border_box();
        // Auto: content participates and the table width is redistributed, so the
        // columns are NOT the fixed-layout 200/100.
        assert_ne!(a.width, 200.0);
        assert_ne!(b.width, 100.0);
        // col1's long second-row content widens it well past the fixed-mode 100.
        assert!(b.width > 100.0);
    }

    #[test]
    fn table_auto_shrink_to_fit() {
        // Two columns pref 50 and 80, border-spacing 0 → table width = 130.
        let html = "<html><body><table>\
            <tr><td id='a'>abcde</td><td id='b'>abcdefgh</td></tr>\
            </table></body></html>";
        let css = "body{margin:0} table{margin:0;border-spacing:0} td{padding:0;border:0}";
        let (doc, root) = table_layout(html, css);
        let table = box_for(&root, find(&doc, "table")).unwrap();
        assert_eq!(table.dimensions.content.width, 130.0);
        let a = cell_box(&root, &doc, "a").dimensions.border_box();
        let b = cell_box(&root, &doc, "b").dimensions.border_box();
        assert_eq!(a.width, 50.0);
        assert_eq!(b.width, 80.0);
    }

    #[test]
    fn table_height_with_vertical_spacing() {
        // Single row, cell height 30, border-spacing 0 5 → height = 30 + 5*2 = 40.
        let html = "<html><body><table>\
            <tr><td id='a'>x</td></tr>\
            </table></body></html>";
        let css = "body{margin:0} table{margin:0;border-spacing:0 5px} \
                   td{padding:0;border:0;line-height:30px}";
        let (doc, root) = table_layout(html, css);
        let table = box_for(&root, find(&doc, "table")).unwrap();
        assert_eq!(table.dimensions.content.height, 40.0);
    }

    #[test]
    fn table_thead_tbody_row_groups() {
        // thead/tbody wrap rows; cells still collected and placed.
        let html = "<html><body><table>\
            <thead><tr><th id='h'>abcde</th></tr></thead>\
            <tbody><tr><td id='d'>abcde</td></tr></tbody>\
            </table></body></html>";
        let css = "body{margin:0} table{margin:0;border-spacing:0} \
                   th,td{padding:0;border:0;line-height:20px}";
        let (doc, root) = table_layout(html, css);
        let h = cell_box(&root, &doc, "h").dimensions.border_box();
        let d = cell_box(&root, &doc, "d").dimensions.border_box();
        assert_eq!((h.x, h.y), (0.0, 0.0));
        assert_eq!(d.x, 0.0);
        assert_eq!(d.y, 20.0); // second row, below header
    }

    #[test]
    fn table_anonymous_cell_fixup() {
        // <table> with <td> directly (no <tr>) → one synthetic row, no panic.
        let html = "<html><body>\
            <div id='t' style='display:table'>\
              <div id='c' style='display:table-cell'>abcde</div>\
            </div></body></html>";
        let css = "body{margin:0} #t{margin:0;border-spacing:0} #c{padding:0;border:0}";
        let (doc, root) = table_layout(html, css);
        let c = cell_box(&root, &doc, "c").dimensions.border_box();
        assert_eq!((c.x, c.y), (0.0, 0.0));
        assert_eq!(c.width, 50.0);
    }

    #[test]
    fn table_row_box_sized_for_background() {
        // A <tr> box gets a non-zero content rect (so its background paints).
        let html = "<html><body><table>\
            <tr id='row'><td>abcde</td><td>abcde</td></tr>\
            </table></body></html>";
        let css = "body{margin:0} table{margin:0;border-spacing:0} \
                   td{padding:0;border:0;line-height:20px}";
        let (doc, root) = table_layout(html, css);
        let row = box_for(&root, find_id(&doc, "row")).unwrap();
        assert_eq!(row.dimensions.content.height, 20.0);
        // two columns of 50 = 100 (interior spacing 0).
        assert_eq!(row.dimensions.content.width, 100.0);
    }

    #[test]
    fn table_cell_border_padding_in_geometry() {
        // A cell with border+padding: its border box fills the slot, content box
        // is inset by border+padding.
        let html = "<html><body><table>\
            <tr><td id='a'>abcde</td></tr>\
            </table></body></html>";
        let css = "body{margin:0} table{margin:0;border-spacing:0} \
                   td{padding:6px;border:2px solid black;line-height:20px}";
        let (doc, root) = table_layout(html, css);
        let cell = cell_box(&root, &doc, "a");
        assert_eq!(cell.dimensions.border.left, 2.0);
        assert_eq!(cell.dimensions.padding.left, 6.0);
        // content width 50 + padding 12 + border 4 = 66 border box.
        let bb = cell.dimensions.border_box();
        assert_eq!(bb.width, 66.0);
        assert_eq!((bb.x, bb.y), (0.0, 0.0));
    }

    #[test]
    fn nested_table_in_cell() {
        // Outer 1×1 table whose cell contains an inner display:table.
        let html = "<html><body><table>\
            <tr><td id='outer'>\
              <table><tr><td id='in1'>abcde</td><td id='in2'>abcde</td></tr></table>\
            </td></tr></table></body></html>";
        let css = "body{margin:0} table{margin:0;border-spacing:0} td{padding:0;border:0;line-height:20px}";
        let (doc, root) = table_layout(html, css);
        let in1 = cell_box(&root, &doc, "in1").dimensions.border_box();
        let in2 = cell_box(&root, &doc, "in2").dimensions.border_box();
        // Inner cells laid out via recursive dispatch.
        assert_eq!(in1.width, 50.0);
        assert_eq!(in2.x, 50.0);
        // Outer cell is at least as tall as the inner table (one row of 20).
        let outer = cell_box(&root, &doc, "outer");
        assert!(outer.dimensions.content.height >= 20.0);
    }

    // --- E7-M3 regression: inline layout idempotence (inter-word space) ---
    //
    // A table cell / flex|grid item is laid out by `layout_block` MULTIPLE times
    // (its container measures column width, row height, then finally positions
    // it). The first pass replaces the box's `TextRun` child with `LineBox`
    // word-fragments whose inter-word space lives only as the positional x-gap
    // between fragments. A naive second pass would collapse that gap, rendering
    // "Red apples" as "Redapples". These guard that re-layout is idempotent.

    /// Ordered (text, content.x, content.width) of every `TextRun` under `b`.
    fn text_frags(b: &LayoutBox) -> Vec<(String, f32, f32)> {
        let mut runs: Vec<&LayoutBox> = Vec::new();
        collect_kind(b, BoxKind::TextRun, &mut runs);
        runs.iter()
            .map(|r| {
                (
                    r.text().unwrap_or("").to_string(),
                    r.dimensions.content.x,
                    r.dimensions.content.width,
                )
            })
            .collect()
    }

    /// Assert two consecutive words keep a one-space gap (per=10 → space = 10).
    fn assert_one_space_gap(frags: &[(String, f32, f32)], first: &str, second: &str) {
        let i = frags
            .iter()
            .position(|(t, ..)| t == first)
            .unwrap_or_else(|| {
                panic!("word {first:?} not found in {frags:?}");
            });
        let j = frags
            .iter()
            .position(|(t, ..)| t == second)
            .unwrap_or_else(|| {
                panic!("word {second:?} not found in {frags:?}");
            });
        let (_, fx, fw) = frags[i];
        let (_, sx, _) = frags[j];
        let gap = sx - (fx + fw);
        assert!(
            (gap - 10.0).abs() < 0.01,
            "expected one-space (10px) gap between {first:?} and {second:?}, got {gap} ({frags:?})",
        );
    }

    #[test]
    fn table_cell_keeps_inter_word_space() {
        // `<td>Red apples</td>` must keep the space → "Red" and "apples" stay a
        // full space apart, not abutting (the E7-M3 non-idempotence bug).
        let html = "<html><body><table>\
            <tr><td id='c'>Red apples</td></tr></table></body></html>";
        let css = "body{margin:0} table{margin:0;border-spacing:0} \
                   td{padding:0;border:0;line-height:20px}";
        let (doc, root) = table_layout(html, css);
        let cell = cell_box(&root, &doc, "c");
        let frags = text_frags(cell);
        assert_eq!(
            frags.iter().map(|(t, ..)| t.as_str()).collect::<Vec<_>>(),
            vec!["Red", "apples"],
        );
        assert_one_space_gap(&frags, "Red", "apples");
        // Cell content spans both words + the space: 30 + 10 + 60 = 100 wide.
        assert_eq!(cell.dimensions.content.width, 100.0);
    }

    #[test]
    fn table_multi_column_cells_keep_spaces() {
        // Two multi-word cells in one row; both keep their inter-word space.
        let html = "<html><body><table>\
            <tr><td id='a'>Red apples</td><td id='b'>Ripe bananas</td></tr>\
            </table></body></html>";
        let css = "body{margin:0} table{margin:0;border-spacing:0} \
                   td{padding:0;border:0;line-height:20px}";
        let (doc, root) = table_layout(html, css);
        assert_one_space_gap(&text_frags(cell_box(&root, &doc, "a")), "Red", "apples");
        assert_one_space_gap(&text_frags(cell_box(&root, &doc, "b")), "Ripe", "bananas");
    }

    #[test]
    fn table_colspan_cell_keeps_spaces() {
        // A multi-word cell that spans two columns still keeps its space.
        let html = "<html><body><table>\
            <tr><td id='span' colspan='2'>Red apples</td></tr>\
            <tr><td>abcd</td><td>abcd</td></tr>\
            </table></body></html>";
        let css = "body{margin:0} table{margin:0;border-spacing:6px} \
                   td{padding:0;border:0;line-height:20px}";
        let (doc, root) = table_layout(html, css);
        assert_one_space_gap(&text_frags(cell_box(&root, &doc, "span")), "Red", "apples");
    }

    // E40-M3: a <caption> stacks above (or below) the grid; <col>/<colgroup>
    // widths set the columns.
    #[test]
    fn table_caption_above_grid() {
        // Caption (one line, height 20) sits above the first row; table height
        // includes it.
        let html = "<html><body><table>\
            <caption>Cap</caption>\
            <tr><td id='a'>abcde</td></tr>\
            </table></body></html>";
        let css = "body{margin:0} table{margin:0;border-spacing:0} \
                   caption{margin:0;padding:0;line-height:20px} \
                   td{padding:0;border:0;line-height:20px}";
        let (doc, root) = table_layout(html, css);
        let cap = box_for(&root, find(&doc, "caption")).unwrap().dimensions.border_box();
        let a = cell_box(&root, &doc, "a").dimensions.border_box();
        // Caption above the first row.
        assert!(cap.y < a.y, "caption.y {} should be < row.y {}", cap.y, a.y);
        assert_eq!(cap.y, 0.0);
        assert_eq!(a.y, 20.0); // row pushed down by the caption height
        // Table height = caption (20) + grid (20) = 40.
        let table = box_for(&root, find(&doc, "table")).unwrap();
        assert_eq!(table.dimensions.content.height, 40.0);
    }

    #[test]
    fn table_caption_side_bottom() {
        // caption-side:bottom → caption below the rows.
        let html = "<html><body><table>\
            <caption>Cap</caption>\
            <tr><td id='a'>abcde</td></tr>\
            </table></body></html>";
        let css = "body{margin:0} table{margin:0;border-spacing:0} \
                   caption{margin:0;padding:0;line-height:20px;caption-side:bottom} \
                   td{padding:0;border:0;line-height:20px}";
        let (doc, root) = table_layout(html, css);
        let cap = box_for(&root, find(&doc, "caption")).unwrap().dimensions.border_box();
        let a = cell_box(&root, &doc, "a").dimensions.border_box();
        // Row first (y=0), caption after it (y=20).
        assert_eq!(a.y, 0.0);
        assert!(cap.y > a.y, "caption.y {} should be > row.y {}", cap.y, a.y);
        assert_eq!(cap.y, 20.0);
        let table = box_for(&root, find(&doc, "table")).unwrap();
        assert_eq!(table.dimensions.content.height, 40.0);
    }

    #[test]
    fn table_col_width_sets_column() {
        // <col width=120><col> → col0 = 120; col1 hugs its own content (auto).
        let html = "<html><body><table>\
            <col width='120'><col>\
            <tr><td id='a'>x</td><td id='b'>ab</td></tr>\
            </table></body></html>";
        let css = "body{margin:0} table{margin:0;border-spacing:0} td{padding:0;border:0}";
        let (doc, root) = table_layout(html, css);
        let a = cell_box(&root, &doc, "a").dimensions.border_box();
        let b = cell_box(&root, &doc, "b").dimensions.border_box();
        assert_eq!(a.width, 120.0);
        assert_eq!(b.x, 120.0);
        // col1 has no explicit width → its own content "ab" = 20.
        assert_eq!(b.width, 20.0);
    }

    #[test]
    fn table_col_span_two_widths() {
        // <col span=2 width=80> → both columns 80.
        let html = "<html><body><table>\
            <col span='2' width='80'>\
            <tr><td id='a'>x</td><td id='b'>x</td></tr>\
            </table></body></html>";
        let css = "body{margin:0} table{margin:0;border-spacing:0} td{padding:0;border:0}";
        let (doc, root) = table_layout(html, css);
        let a = cell_box(&root, &doc, "a").dimensions.border_box();
        let b = cell_box(&root, &doc, "b").dimensions.border_box();
        assert_eq!(a.width, 80.0);
        assert_eq!(b.width, 80.0);
        assert_eq!(b.x, 80.0);
    }

    #[test]
    fn table_col_width_fixed_layout() {
        // Fixed layout: <col width=200> pins col0 to 200 regardless of content;
        // the remainder of width:300 goes to the auto col1 → 100.
        let html = "<html><body><table>\
            <col width='200'><col>\
            <tr><td id='a'>abcdefghij</td><td id='b'>x</td></tr>\
            </table></body></html>";
        let css = "body{margin:0} table{margin:0;width:300px;border-spacing:0;table-layout:fixed} \
                   td{padding:0;border:0}";
        let (doc, root) = table_layout(html, css);
        let a = cell_box(&root, &doc, "a").dimensions.border_box();
        let b = cell_box(&root, &doc, "b").dimensions.border_box();
        assert_eq!(a.width, 200.0);
        assert_eq!(b.width, 100.0);
    }

    #[test]
    fn div_multi_word_space_unaffected() {
        // Regression: a plain block (single layout pass) is unchanged.
        let (doc, t) = build(
            "<html><body><div id='c'>Red apples</div></body></html>",
            "body{margin:0} div{margin:0;line-height:20px}",
        );
        let m = FixedMeasurer { per: 10.0 };
        let root = layout(&doc, &t, 1000.0, &m, &NoImages);
        assert_one_space_gap(
            &text_frags(box_for(&root, find_id(&doc, "c")).unwrap()),
            "Red",
            "apples",
        );
    }

    #[test]
    fn flex_item_keeps_inter_word_space() {
        // Flex items are also re-laid-out by the flex algorithm (measure + place)
        // → guard the same idempotence bug.
        let (doc, t) = build(
            "<html><body><div id='f'><div id='c'>Red apples</div></div></body></html>",
            "body{margin:0} #f{display:flex} div{margin:0;line-height:20px}",
        );
        let m = FixedMeasurer { per: 10.0 };
        let root = layout(&doc, &t, 1000.0, &m, &NoImages);
        assert_one_space_gap(
            &text_frags(box_for(&root, find_id(&doc, "c")).unwrap()),
            "Red",
            "apples",
        );
    }

    #[test]
    fn grid_item_keeps_inter_word_space() {
        // Grid items are re-laid-out (place + measure_item_width/height) → guard.
        let (doc, t) = build(
            "<html><body><div id='g'><div id='c'>Red apples</div></div></body></html>",
            "body{margin:0} #g{display:grid;grid-template-columns:200px} \
             div{margin:0;line-height:20px}",
        );
        let m = FixedMeasurer { per: 10.0 };
        let root = layout(&doc, &t, 1000.0, &m, &NoImages);
        assert_one_space_gap(
            &text_frags(box_for(&root, find_id(&doc, "c")).unwrap()),
            "Red",
            "apples",
        );
    }

    // --- E9-M1: <svg> replaced box sizing ---

    #[test]
    fn svg_box_sized_from_attrs_inline_replaced() {
        let (doc, t) = build(
            "<html><body><svg width='100' height='100'><rect/></svg></body></html>",
            "body{margin:0}",
        );
        let root = layout(&doc, &t, 800.0, &DefaultMeasurer, &NoImages);
        let svg = box_for(&root, find(&doc, "svg")).unwrap();
        assert_eq!(svg.kind, BoxKind::Svg);
        assert!(svg.is_inline_level());
        assert!(svg.children.is_empty(), "no child boxes for svg subtree");
        assert_eq!(svg.dimensions.content.width, 100.0);
        assert_eq!(svg.dimensions.content.height, 100.0);
    }

    #[test]
    fn svg_attrs_are_its_natural_size_under_css() {
        // E108-M6: `height: max-content` drops the attribute's height, not the
        // natural size; both attributes give the ratio before the `viewBox`.
        let (doc, t) = build(
            "<html><body><svg id='a' height='40' viewBox='0 0 4 1'></svg>\
             <svg id='b' width='40' height='40' viewBox='0 0 4 1'></svg></body></html>",
            "body{margin:0} svg{display:block;height:max-content}",
        );
        let root = layout(&doc, &t, 800.0, &DefaultMeasurer, &NoImages);
        let size = |id| {
            let d = box_for(&root, find_id(&doc, id)).unwrap().dimensions.content;
            (d.width, d.height)
        };
        assert_eq!(size("a"), (160.0, 40.0));
        assert_eq!(size("b"), (40.0, 40.0));
    }

    #[test]
    fn svg_box_default_300x150() {
        let (doc, t) = build(
            "<html><body><svg><rect/></svg></body></html>",
            "body{margin:0}",
        );
        let root = layout(&doc, &t, 800.0, &DefaultMeasurer, &NoImages);
        let svg = box_for(&root, find(&doc, "svg")).unwrap();
        assert_eq!(svg.dimensions.content.width, 300.0);
        assert_eq!(svg.dimensions.content.height, 150.0);
    }

    // --- E20-M1: <canvas> replaced box sizing ---

    #[test]
    fn canvas_box_sized_from_attrs() {
        let (doc, t) = build(
            "<html><body><canvas width='200' height='100'></canvas></body></html>",
            "body{margin:0}",
        );
        let root = layout(&doc, &t, 800.0, &DefaultMeasurer, &NoImages);
        let cv = box_for(&root, find(&doc, "canvas")).unwrap();
        assert_eq!(cv.kind, BoxKind::Canvas);
        assert!(cv.is_inline_level());
        assert!(cv.children.is_empty());
        assert_eq!(cv.dimensions.content.width, 200.0);
        assert_eq!(cv.dimensions.content.height, 100.0);
    }

    #[test]
    fn canvas_box_default_300x150() {
        let (doc, t) = build(
            "<html><body><canvas></canvas></body></html>",
            "body{margin:0}",
        );
        let root = layout(&doc, &t, 800.0, &DefaultMeasurer, &NoImages);
        let cv = box_for(&root, find(&doc, "canvas")).unwrap();
        assert_eq!(cv.dimensions.content.width, 300.0);
        assert_eq!(cv.dimensions.content.height, 150.0);
    }

    #[test]
    fn canvas_css_width_overrides_attr() {
        let (doc, t) = build(
            "<html><body><canvas width='200' height='100'></canvas></body></html>",
            "body{margin:0} canvas{width:50px;height:40px}",
        );
        let root = layout(&doc, &t, 800.0, &DefaultMeasurer, &NoImages);
        let cv = box_for(&root, find(&doc, "canvas")).unwrap();
        assert_eq!(cv.dimensions.content.width, 50.0);
        assert_eq!(cv.dimensions.content.height, 40.0);
    }

    // --- E61-M2: <iframe>/<embed>/<object> replaced placeholder box ---

    #[test]
    fn iframe_box_sized_from_attrs() {
        let (doc, t) = build(
            "<html><body><iframe src='x' width='200' height='100'></iframe></body></html>",
            "body{margin:0}",
        );
        let root = layout(&doc, &t, 800.0, &DefaultMeasurer, &NoImages);
        let f = box_for(&root, find(&doc, "iframe")).unwrap();
        assert_eq!(f.kind, BoxKind::Embed);
        assert!(f.is_inline_level());
        assert!(f.children.is_empty());
        assert_eq!(f.text.as_deref(), Some("x"));
        assert_eq!(f.dimensions.content.width, 200.0);
        assert_eq!(f.dimensions.content.height, 100.0);
    }

    #[test]
    fn iframe_box_default_300x150() {
        let (doc, t) = build(
            "<html><body><iframe src='x'></iframe></body></html>",
            "body{margin:0}",
        );
        let root = layout(&doc, &t, 800.0, &DefaultMeasurer, &NoImages);
        let f = box_for(&root, find(&doc, "iframe")).unwrap();
        assert_eq!(f.kind, BoxKind::Embed);
        assert_eq!(f.dimensions.content.width, 300.0);
        assert_eq!(f.dimensions.content.height, 150.0);
    }

    #[test]
    fn embed_box_carries_src_label() {
        let (doc, t) = build(
            "<html><body><embed src='movie.swf' width='64' height='48'></body></html>",
            "body{margin:0}",
        );
        let root = layout(&doc, &t, 800.0, &DefaultMeasurer, &NoImages);
        let e = box_for(&root, find(&doc, "embed")).unwrap();
        assert_eq!(e.kind, BoxKind::Embed);
        assert!(e.children.is_empty());
        assert_eq!(e.text.as_deref(), Some("movie.swf"));
        assert_eq!(e.dimensions.content.width, 64.0);
        assert_eq!(e.dimensions.content.height, 48.0);
    }

    #[test]
    fn object_box_carries_data_label() {
        let (doc, t) = build(
            "<html><body><object data='thing.pdf'></object></body></html>",
            "body{margin:0}",
        );
        let root = layout(&doc, &t, 800.0, &DefaultMeasurer, &NoImages);
        let o = box_for(&root, find(&doc, "object")).unwrap();
        assert_eq!(o.kind, BoxKind::Embed);
        assert!(o.children.is_empty());
        assert_eq!(o.text.as_deref(), Some("thing.pdf"));
        // Default replaced size (no width/height attrs).
        assert_eq!(o.dimensions.content.width, 300.0);
        assert_eq!(o.dimensions.content.height, 150.0);
    }

    #[test]
    fn svg_box_from_viewbox_only() {
        let (doc, t) = build(
            "<html><body><svg viewBox='0 0 40 20'><rect/></svg></body></html>",
            "body{margin:0}",
        );
        let root = layout(&doc, &t, 800.0, &DefaultMeasurer, &NoImages);
        let svg = box_for(&root, find(&doc, "svg")).unwrap();
        // E108-M7: as in browsers, a ratio alone fills the width.
        assert_eq!(svg.dimensions.content.width, 800.0);
        assert_eq!(svg.dimensions.content.height, 400.0);
    }

    // --- E12-M1: intrinsic-measurement memoization ---

    /// A uniform 3×3 table measures each of its 9 cells multiple times across the
    /// column / row / final passes. With the cache, each distinct
    /// `(cell node, MeasureKind, width)` is computed exactly once, so the count of
    /// *uncached* measure passes is far below the naive (per-call) total. The
    /// geometry must be byte-identical to the un-cached layout (a couple of cell
    /// boxes are checked here; the wider table suite is the full guard).
    #[test]
    fn measure_cache_dedupes_multipass() {
        use crate::cache::MEASURE_UNCACHED_CALLS;
        let html = "<html><body><table>\
            <tr><td id='a'>abcde</td><td>abcde</td><td>abcde</td></tr>\
            <tr><td>abcde</td><td id='e'>abcde</td><td>abcde</td></tr>\
            <tr><td>abcde</td><td>abcde</td><td id='i'>abcde</td></tr>\
            </table></body></html>";
        let css = "body{margin:0} table{margin:0;border-spacing:0} \
                   td{padding:0;border:0;line-height:20px}";
        let m = FixedMeasurer { per: 10.0 };
        let (doc, t) = build(html, css);

        MEASURE_UNCACHED_CALLS.with(|c| c.set(0));
        let root = layout(&doc, &t, 1000.0, &m, &NoImages);
        let uncached = MEASURE_UNCACHED_CALLS.with(|c| c.get());

        // 9 cells, each measured for intrinsic widths (MaxContent + MinContent,
        // E89-M4) and outer height (TableCellHeight @ cell_w) → 3 distinct memo
        // keys per cell, so exactly 27 uncached passes. Observed-and-locked: any
        // change here means the cache key or call pattern shifted.
        assert_eq!(
            uncached, 27,
            "expected max-content + min-content + height measure per cell"
        );
        // The naive count (without the cache) re-measures across column, row
        // and placement passes, so it is strictly higher.
        assert!(uncached < 9 * 4, "cache must skip repeated measures");

        // Geometry unchanged: each cell "abcde" = 50 wide, 20 tall.
        let a = cell_box(&root, &doc, "a").dimensions.border_box();
        let e = cell_box(&root, &doc, "e").dimensions.border_box();
        let i = cell_box(&root, &doc, "i").dimensions.border_box();
        assert_eq!((a.x, a.y, a.width, a.height), (0.0, 0.0, 50.0, 20.0));
        assert_eq!((e.x, e.y, e.width), (50.0, 20.0, 50.0));
        assert_eq!((i.x, i.y, i.width), (100.0, 40.0, 50.0));
    }

    /// Grid variant: a 2×2 auto-track grid measures each item's width (auto
    /// column sizing) and height (auto row sizing); the cache dedupes the repeats.
    #[test]
    fn measure_cache_dedupes_grid() {
        use crate::cache::MEASURE_UNCACHED_CALLS;
        let html = "<html><body><div id='g'>\
            <div id='a'>ab</div><div id='b'>ab</div>\
            <div id='c'>ab</div><div id='d'>ab</div>\
            </div></body></html>";
        let css = "body{margin:0} #g{margin:0;display:grid;\
                   grid-template-columns:auto auto;grid-template-rows:auto auto;gap:0} \
                   #g>div{margin:0;line-height:20px}";
        let m = FixedMeasurer { per: 10.0 };
        let (doc, t) = build(html, css);

        MEASURE_UNCACHED_CALLS.with(|c| c.set(0));
        let _root = layout(&doc, &t, 1000.0, &m, &NoImages);
        let uncached = MEASURE_UNCACHED_CALLS.with(|c| c.get());

        // Max-content, min-content and height once per cell (E108-M7).
        assert_eq!(uncached, 4 * 3);
    }

    // --- E13-M1: box-sizing + min/max sizing ---

    #[test]
    fn border_box_content_shrinks_by_padding_border() {
        // width:200 padding:10 border:5 border-box → content = 200 - (20+10) = 170;
        // border-box width back to 200.
        let (doc, t) = build(
            "<html><body><div id='a'>x</div></body></html>",
            "body{margin:0} #a{margin:0;box-sizing:border-box;\
             width:200px;padding:10px;border:5px solid black}",
        );
        let root = layout(&doc, &t, 800.0, &DefaultMeasurer, &NoImages);
        let a = box_for(&root, find_id(&doc, "a")).unwrap();
        assert_eq!(a.dimensions.content.width, 170.0);
        assert_eq!(a.dimensions.border_box().width, 200.0);
    }

    #[test]
    fn content_box_explicit_unchanged() {
        // content-box (default) keeps content = 200 with the same padding/border.
        let (doc, t) = build(
            "<html><body><div id='a'>x</div></body></html>",
            "body{margin:0} #a{margin:0;width:200px;padding:10px;border:5px solid black}",
        );
        let root = layout(&doc, &t, 800.0, &DefaultMeasurer, &NoImages);
        let a = box_for(&root, find_id(&doc, "a")).unwrap();
        assert_eq!(a.dimensions.content.width, 200.0);
    }

    #[test]
    fn min_width_raises_small_width() {
        let (doc, t) = build(
            "<html><body><div id='a'>x</div></body></html>",
            "body{margin:0} #a{margin:0;width:50px;min-width:120px}",
        );
        let root = layout(&doc, &t, 800.0, &DefaultMeasurer, &NoImages);
        let a = box_for(&root, find_id(&doc, "a")).unwrap();
        assert_eq!(a.dimensions.content.width, 120.0);
    }

    #[test]
    fn max_width_caps_large_width() {
        let (doc, t) = build(
            "<html><body><div id='a'>x</div></body></html>",
            "body{margin:0} #a{margin:0;width:600px;max-width:200px}",
        );
        let root = layout(&doc, &t, 800.0, &DefaultMeasurer, &NoImages);
        let a = box_for(&root, find_id(&doc, "a")).unwrap();
        assert_eq!(a.dimensions.content.width, 200.0);
    }

    #[test]
    fn max_width_caps_percentage_width() {
        // width:80% of 800 = 640, capped by max-width:300px.
        let (doc, t) = build(
            "<html><body><div id='a'>x</div></body></html>",
            "body{margin:0} #a{margin:0;width:80%;max-width:300px}",
        );
        let root = layout(&doc, &t, 800.0, &DefaultMeasurer, &NoImages);
        let a = box_for(&root, find_id(&doc, "a")).unwrap();
        assert_eq!(a.dimensions.content.width, 300.0);
    }

    #[test]
    fn max_width_reruns_auto_margins() {
        // E87-M4 (CSS 2.1 §10.4): the clamped width is re-run as a fixed width,
        // so auto margins centre / right-align it in the 800px body.
        for (css, ml, mr) in [
            ("#a{max-width:200px;margin:auto}", 300.0, 300.0),
            ("#a{max-width:200px;margin:0 auto}", 300.0, 300.0),
            ("#a{max-width:200px;margin:0 0 0 auto}", 600.0, 0.0),
            (
                "#a{width:900px;max-width:200px;margin:0 auto}",
                300.0,
                300.0,
            ),
        ] {
            let (doc, t) = build(
                "<html><body><div id='a'>x</div></body></html>",
                &format!("body{{margin:0}} {css}"),
            );
            let root = layout(&doc, &t, 800.0, &DefaultMeasurer, &NoImages);
            let a = box_for(&root, find_id(&doc, "a")).unwrap();
            let d = a.dimensions;
            assert_eq!(
                (d.content.width, d.margin.left, d.margin.right),
                (200.0, ml, mr),
                "{css}"
            );
            assert_eq!(d.content.x, ml, "{css}");
        }
    }

    #[test]
    fn min_max_height_clamp() {
        // height:20 raised to min-height:60.
        let (doc, t) = build(
            "<html><body><div id='a'>x</div></body></html>",
            "body{margin:0} #a{margin:0;height:20px;min-height:60px}",
        );
        let root = layout(&doc, &t, 800.0, &DefaultMeasurer, &NoImages);
        let a = box_for(&root, find_id(&doc, "a")).unwrap();
        assert_eq!(a.dimensions.content.height, 60.0);
        // height:300 capped to max-height:100.
        let (doc2, t2) = build(
            "<html><body><div id='a'>x</div></body></html>",
            "body{margin:0} #a{margin:0;height:300px;max-height:100px}",
        );
        let root2 = layout(&doc2, &t2, 800.0, &DefaultMeasurer, &NoImages);
        let a2 = box_for(&root2, find_id(&doc2, "a")).unwrap();
        assert_eq!(a2.dimensions.content.height, 100.0);
    }

    #[test]
    fn border_box_with_percentage() {
        // width:50% of 800 = 400 border-box; padding 10 border 5 → content 370.
        let (doc, t) = build(
            "<html><body><div id='a'>x</div></body></html>",
            "body{margin:0} #a{margin:0;box-sizing:border-box;\
             width:50%;padding:10px;border:5px solid black}",
        );
        let root = layout(&doc, &t, 800.0, &DefaultMeasurer, &NoImages);
        let a = box_for(&root, find_id(&doc, "a")).unwrap();
        assert_eq!(a.dimensions.content.width, 370.0);
        assert_eq!(a.dimensions.border_box().width, 400.0);
    }

    #[test]
    fn border_box_flex_item_basis() {
        // flex-basis:100 border-box, padding:10 → base content 80; the item's
        // margin-box main extent stays 100. No grow/shrink so it keeps that size.
        let (doc, t) = build(
            "<html><body><div id='f'><div id='a'>a</div></div></body></html>",
            "body{margin:0} #f{margin:0;display:flex;width:400px;height:100px} \
             #a{margin:0;box-sizing:border-box;flex:0 0 100px;padding:10px}",
        );
        let root = layout(&doc, &t, 400.0, &DefaultMeasurer, &NoImages);
        let a = box_for(&root, find_id(&doc, "a")).unwrap();
        assert_eq!(a.dimensions.content.width, 80.0);
        assert_eq!(a.dimensions.margin_box().width, 100.0);
    }

    #[test]
    fn min_width_on_flex_item() {
        // Two items width:80 in a 100px row shrink toward 50 each, but min-width:70
        // floors the first item at 70.
        let (doc, t) = build(
            "<html><body><div id='f'>\
             <div id='a'>a</div><div id='b'>b</div></div></body></html>",
            "body{margin:0} #f{margin:0;display:flex;width:100px;height:50px} \
             #a{margin:0;width:80px;min-width:70px} #b{margin:0;width:80px}",
        );
        let root = layout(&doc, &t, 300.0, &DefaultMeasurer, &NoImages);
        let a = box_for(&root, find_id(&doc, "a")).unwrap();
        assert_eq!(a.dimensions.content.width, 70.0);
    }

    #[test]
    fn img_max_width_clamp() {
        // intrinsic 40×20; css width:100 capped by max-width:30 → 30 (aspect not
        // preserved, height stays the scaled-from-100 value... here width is the
        // only css size so height follows intrinsic-scaling on the pre-clamp width).
        let (doc, t) = build(
            "<html><body><p><img id='im' src='img'></p></body></html>",
            "body{margin:0} p{margin:0} #im{width:100px;max-width:30px}",
        );
        let root = layout(&doc, &t, 800.0, &DefaultMeasurer, &StubImages);
        let img = image_box(&root);
        assert_eq!(img.dimensions.content.width, 30.0);
    }

    #[test]
    fn img_border_box_shrinks() {
        // border-box width:100 with padding... images carry no padding/border in
        // this engine unless set; set padding:10 → content 80.
        let (doc, t) = build(
            "<html><body><p><img id='im' src='img'></p></body></html>",
            "body{margin:0} p{margin:0} #im{box-sizing:border-box;width:100px;padding:10px}",
        );
        let root = layout(&doc, &t, 800.0, &DefaultMeasurer, &StubImages);
        let img = image_box(&root);
        assert_eq!(img.dimensions.content.width, 80.0);
    }

    // --- E14-M1: native text form controls ---

    /// First FormControl box in the tree.
    fn form_box(b: &LayoutBox) -> &LayoutBox {
        let mut v = Vec::new();
        collect_kind(b, BoxKind::FormControl, &mut v);
        v.first().expect("a FormControl box")
    }

    #[test]
    fn input_size_attr_widens_content() {
        let (d30, t30) = build("<html><body><input id='i' size='30'></body></html>", "");
        let r30 = layout(&d30, &t30, 800.0, &DefaultMeasurer, &NoImages);
        let w30 = form_box(&r30).dimensions.content.width;

        let (d10, t10) = build("<html><body><input id='i' size='10'></body></html>", "");
        let r10 = layout(&d10, &t10, 800.0, &DefaultMeasurer, &NoImages);
        let w10 = form_box(&r10).dimensions.content.width;

        // A character is 0.5 * 13.3333 wide; 30 cols vs 10 cols.
        // (In whole pixels.)
        assert!((w30 - 200.0).abs() <= 1.0);
        assert_eq!(w10, 67.0);
        assert!(w30 > w10);
    }

    #[test]
    fn input_default_20_cols() {
        let (doc, t) = build("<html><body><input id='i'></body></html>", "");
        let root = layout(&doc, &t, 800.0, &DefaultMeasurer, &NoImages);
        let fc = form_box(&root);
        assert_eq!(fc.dimensions.content.width, 134.0);
        // UA border 2px each side + padding 1px/2px are reflected in the dims.
        assert_eq!(fc.dimensions.border.left, 2.0);
        assert_eq!(fc.dimensions.padding.left, 2.0);
    }

    #[test]
    fn textarea_cols_rows_size() {
        let (doc, t) = build(
            "<html><body><textarea id='ta' cols='10' rows='4'>x</textarea></body></html>",
            "",
        );
        let root = layout(&doc, &t, 800.0, &DefaultMeasurer, &NoImages);
        let fc = form_box(&root);
        // 10 cols and a scroll bar wide, 4 rows * (13.3333 * 1.2) tall.
        assert_eq!(fc.dimensions.content.width, 67.0 + 15.0);
        assert!((fc.dimensions.content.height - 64.0).abs() < 0.01);
    }

    #[test]
    fn select_listbox_is_rows_tall() {
        // E72-M1: <select size=4> is a 4-row listbox, much taller than a plain
        // single-line <select>.
        let opts = "<option>A<option>B<option>C<option>D";
        let (dl, tl) = build(
            &format!("<html><body><select id='s' size='4'>{opts}</select></body></html>"),
            "",
        );
        let rl = layout(&dl, &tl, 800.0, &DefaultMeasurer, &NoImages);
        let lh = form_box(&rl).dimensions.content.height;
        // 4 rows * (13.3333 * 1.2 + 1).
        assert!((lh - 4.0 * 17.0).abs() < 0.01);

        let (ds, ts) = build(
            &format!("<html><body><select id='s'>{opts}</select></body></html>"),
            "",
        );
        let rs = layout(&ds, &ts, 800.0, &DefaultMeasurer, &NoImages);
        let sh = form_box(&rs).dimensions.content.height;
        // Plain select stays single-line (as high as its font).
        assert!((sh - 13.3333 - 2.0).abs() < 0.01);
        assert!(lh > sh);
    }

    #[test]
    fn button_lays_out_its_content() {
        // E108-M7: content in the middle, as wide as it (2px border, 6px padding).
        let html = "<html><body><button id='b'>Go <b id='c'>on</b></button>\
            <button id='t' style='display:block;height:60px'><div id='d'>x</div></button></body></html>";
        let (doc, t) = build(html, "body{margin:0} button{font:10px x}");
        let root = layout(&doc, &t, 800.0, &DefaultMeasurer, &NoImages);
        let rect = |id| box_for(&root, find_id(&doc, id)).unwrap().dimensions.border_box();
        assert_eq!(rect("b").width, 5.0 * 5.0 + 16.0);
        let (t, d) = (rect("t"), rect("d"));
        assert_eq!((t.width, t.height), (21.0, 60.0));
        assert_eq!((d.x - t.x, d.y - t.y), (8.0, 24.0));
    }

    #[test]
    fn css_width_overrides_form_control() {
        let (doc, t) = build(
            "<html><body><input id='i' size='10' style='width:200px'></body></html>",
            "",
        );
        let root = layout(&doc, &t, 800.0, &DefaultMeasurer, &NoImages);
        assert_eq!(form_box(&root).dimensions.content.width, 200.0);
    }

    #[test]
    fn select_checkbox_become_form_controls() {
        // E14-M2: select/checkbox/radio ARE recognized → FormControl boxes.
        let (doc, t) = build(
            "<html><body><select id='s'></select>\
             <input type='checkbox'><input type='radio'></body></html>",
            "",
        );
        let root = layout(&doc, &t, 800.0, &DefaultMeasurer, &NoImages);
        let mut v = Vec::new();
        collect_kind(&root, BoxKind::FormControl, &mut v);
        assert_eq!(
            v.len(),
            3,
            "select + checkbox + radio become FormControl boxes"
        );
    }

    #[test]
    fn checkbox_radio_are_13x13() {
        // E14-M2: fixed 13×13; the `size` attr is ignored, no UA border.
        for ty in ["checkbox", "radio"] {
            let (doc, t) = build(
                &format!("<html><body><input id='i' type='{ty}' size='40'></body></html>"),
                "",
            );
            let root = layout(&doc, &t, 800.0, &DefaultMeasurer, &NoImages);
            let fc = form_box(&root);
            assert_eq!(fc.dimensions.content.width, 13.0, "{ty} width");
            assert_eq!(fc.dimensions.content.height, 13.0, "{ty} height");
            assert_eq!(fc.dimensions.border.left, 0.0, "{ty} no UA border");
        }
    }

    #[test]
    fn checkbox_css_size_overrides() {
        let (doc, t) = build(
            "<html><body><input id='i' type='checkbox' style='width:30px'></body></html>",
            "",
        );
        let root = layout(&doc, &t, 800.0, &DefaultMeasurer, &NoImages);
        assert_eq!(form_box(&root).dimensions.content.width, 30.0);
    }

    // --- E16-M4: text-overflow:ellipsis + position:sticky ---

    /// First (only) line box of element `id`'s box.
    fn line_box_of<'a>(root: &'a LayoutBox, doc: &Document, id: &str) -> &'a LayoutBox {
        let p = box_for(root, find_id(doc, id)).unwrap();
        p.children
            .iter()
            .find(|c| c.kind == BoxKind::LineBox)
            .expect("a line box")
    }

    #[test]
    fn ellipsis_truncates_long_nowrap_line() {
        // 10 chars × 10px = 100px content; container content-box 50px. nowrap +
        // overflow:hidden + ellipsis. ellipsis is 1 char = 10px → limit_x = 40,
        // so 4 chars fit → "aaaa…" (5 chars = 50px), right edge = 50 ≤ 50.
        let (doc, t) = build(
            "<html><body><p id='p'>aaaaaaaaaa</p></body></html>",
            "body{margin:0} p{margin:0;padding:0;font-size:10px;width:50px;\
             white-space:nowrap;overflow:hidden;text-overflow:ellipsis}",
        );
        let m = FixedMeasurer { per: 10.0 };
        let root = layout(&doc, &t, 800.0, &m, &NoImages);
        let line = line_box_of(&root, &doc, "p");
        let last = line.children.last().unwrap();
        let text = last.text().unwrap();
        assert!(
            text.ends_with('\u{2026}'),
            "last fragment ends with ellipsis: {text:?}"
        );
        let right = last.dimensions.content.x + last.dimensions.content.width;
        assert!(
            right <= 50.0 + 0.01,
            "right edge {right} within content box 50"
        );
    }

    // --- E22-M3: -webkit-line-clamp + hyphens (soft hyphen) ---

    /// All line boxes of element `id`'s box, in order.
    fn line_boxes_of<'a>(root: &'a LayoutBox, doc: &Document, id: &str) -> Vec<&'a LayoutBox> {
        let p = box_for(root, find_id(doc, id)).unwrap();
        p.children
            .iter()
            .filter(|c| c.kind == BoxKind::LineBox)
            .collect()
    }

    #[test]
    fn line_clamp_truncates_to_n_lines_with_ellipsis() {
        // 4 words, each 3 chars = 30px ≤ 40px (fits alone); "aaa bbb" = 70px > 40
        // → wraps so every word lands on its own line (4 lines). line-clamp:2 →
        // exactly 2 line boxes, the 2nd ends with '…', block height = 2 lines.
        let (doc, t) = build(
            "<html><body><p id='p'>aaa bbb ccc ddd</p></body></html>",
            "body{margin:0} p{margin:0;padding:0;font-size:10px;line-height:20px;\
             width:40px;display:-webkit-box;-webkit-box-orient:vertical;-webkit-line-clamp:2}",
        );
        let m = FixedMeasurer { per: 10.0 };
        let root = layout(&doc, &t, 800.0, &m, &NoImages);
        let lines = line_boxes_of(&root, &doc, "p");
        assert_eq!(lines.len(), 2, "exactly 2 line boxes after clamp");
        let last_run = lines[1].children.last().unwrap();
        assert!(
            last_run.text().unwrap().ends_with('\u{2026}'),
            "2nd line ends with ellipsis: {:?}",
            last_run.text()
        );
        let p = box_for(&root, find_id(&doc, "p")).unwrap();
        assert_eq!(
            p.dimensions.content.height, 40.0,
            "block height is 2 lines (2 × 20px)"
        );
    }

    #[test]
    fn abs_children_of_flex_and_grid_sit_where_a_sole_item_would() {
        // E132-M1: aligned in the content box (border 1, padding 2), on both
        // axes, the container's defaults or the child's own.
        let (doc, t) = build(
            "<html><body><div id='g'><i id='a'></i></div>\
             <div id='f'><i id='b'></i></div></body></html>",
            "body{margin:0} div{border:1px solid;padding:2px;width:100px;height:100px}\
             i{position:absolute;width:20px;height:10px}\
             #g{display:grid;align-items:end} #a{justify-self:center}\
             #f{display:flex;flex-direction:column;justify-content:center} #b{align-self:flex-end}",
        );
        let root = layout(&doc, &t, 800.0, &FixedMeasurer { per: 10.0 }, &NoImages);
        let at = |id| {
            let c = box_for(&root, find_id(&doc, id)).unwrap().dimensions.content;
            (c.x, c.y)
        };
        assert_eq!(at("a"), (3.0 + 40.0, 3.0 + 90.0));
        assert_eq!(at("b"), (3.0 + 80.0, 106.0 + 3.0 + 45.0));
    }

    #[test]
    fn safe_alignment_starts_where_the_box_overflows() {
        // E132-M2: items and abs children wider than their container.
        let x = |css: &str| {
            let (doc, t) = build(
                "<html><body><div><i id='a'></i></div></body></html>",
                &format!(
                    "body{{margin:0}} div{{width:50px;grid-template-columns:50px}}\
                     i{{width:70px;height:10px}} {css}"
                ),
            );
            let root = layout(&doc, &t, 800.0, &FixedMeasurer { per: 10.0 }, &NoImages);
            box_for(&root, find_id(&doc, "a")).unwrap().dimensions.content.x
        };
        assert_eq!(x("div{display:grid;justify-items:end}"), -20.0);
        assert_eq!(x("div{display:grid;justify-items:safe end}"), 0.0);
        assert_eq!(x("div{display:grid} i{justify-self:safe center;width:30px}"), 10.0);
        assert_eq!(x("div{display:flex;justify-content:safe end} i{flex:none}"), 0.0);
        assert_eq!(x("div{display:flex;justify-content:unsafe center} i{flex:none}"), -10.0);
        assert_eq!(x("div{display:grid} i{position:absolute;justify-self:end}"), -20.0);
        assert_eq!(x("div{display:grid} i{position:absolute;justify-self:safe end}"), 0.0);
    }

    #[test]
    fn table_cells_in_an_inline_box_get_an_inline_table() {
        // E131-M1: one line, `a`, the cells, `d` (CSS 2.1 §17.2.1 rule 3).
        let (doc, t) = build(
            "<html><body><p><span>a <i id='b'>b</i><i id='c'>c</i> d</span></p></body></html>",
            "body,p{margin:0} p{font-size:10px;line-height:20px} i{display:table-cell}",
        );
        let root = layout(&doc, &t, 800.0, &FixedMeasurer { per: 10.0 }, &NoImages);
        let at = |id| box_for(&root, find_id(&doc, id)).unwrap().dimensions.content;
        let p = root.children[0].children[0].dimensions.content;
        assert_eq!(p.height, 20.0, "one line");
        assert_eq!(at("b").y, at("c").y);
        assert!(at("c").x > at("b").x);
        // E131-M2: with two rows the line keeps the first one's baseline.
        let (doc, t) = build(
            "<html><body><p><span>a <i><i id='b'>b</i></i><i><i>c</i></i></span></p></body></html>",
            "body,p{margin:0} p{font-size:10px;line-height:20px} i{display:table-row}\
             i i{display:table-cell}",
        );
        let root = layout(&doc, &t, 800.0, &FixedMeasurer { per: 10.0 }, &NoImages);
        let line = &root.children[0].children[0].children[0];
        assert_eq!(line.kind, BoxKind::LineBox);
        let b = box_for(&root, find_id(&doc, "b")).unwrap().dimensions.content;
        let baseline = line.dimensions.content.y + line.baseline;
        assert!(baseline < b.y + b.height, "the text is beside the first row");
    }

    #[test]
    fn line_clamp_counts_lines_of_block_descendants() {
        // E125-M2: the 3rd line is in the 2nd child block: it takes the `…`,
        // what follows is hidden but the abs box, and the box ends below it.
        // `-webkit-line-clamp` on a plain block clamps nothing.
        let (doc, t) = build(
            "<html><body><div id='c'><div>aaa<br>bbb</div><div>ccc<br>ddd</div>\
             <i id='a'></i></div><p id='p'>aaa<br>bbb</p></body></html>",
            "body{margin:0} div,p{margin:0;font-size:10px;line-height:20px} #a{position:absolute}\
             #c{position:relative;display:-webkit-box;-webkit-box-orient:vertical}\
             #c{-webkit-line-clamp:3}\
             p{-webkit-line-clamp:1}",
        );
        let root = layout(&doc, &t, 800.0, &FixedMeasurer { per: 10.0 }, &NoImages);
        fn runs(b: &LayoutBox, out: &mut Vec<(String, bool)>) {
            if let Some(t) = b.text().filter(|_| b.kind == BoxKind::TextRun) {
                out.push((t.to_string(), b.ellipsis_hidden));
            }
            b.children.iter().for_each(|c| runs(c, out));
        }
        let c = box_for(&root, find_id(&doc, "c")).unwrap();
        let mut out = Vec::new();
        runs(c, &mut out);
        let shown: Vec<&str> = out.iter().filter(|r| !r.1).map(|r| r.0.as_str()).collect();
        assert_eq!(shown, ["aaa", "bbb", "ccc", "\u{2026}"]);
        assert_eq!(c.dimensions.content.height, 60.0);
        assert!(!box_for(&root, find_id(&doc, "a")).unwrap().ellipsis_hidden);
        assert_eq!(line_boxes_of(&root, &doc, "p").len(), 2);
    }

    #[test]
    fn stretch_fills_the_containing_block() {
        // E221-M2: the border box of `#c` in a block of 200px by 100px.
        let size = |css: &str, around: &str| {
            let (doc, t) = build(
                "<html><body><div id='a'><div id='c'><p></p></div></div></body></html>",
                &format!("body{{margin:0}} p{{margin:0;height:10px;width:10px}} #a{{width:200px;height:100px;{around}}} #c{{{css}}}"),
            );
            let root = layout(&doc, &t, 800.0, &FixedMeasurer { per: 10.0 }, &NoImages);
            let r = box_for(&root, find_id(&doc, "c")).unwrap().dimensions.border_box();
            (r.width, r.height)
        };
        let edges = "margin:5px;border:2px solid;padding:3px";
        assert_eq!(size(&format!("width:stretch;height:stretch;float:left;{edges}"), ""), (190.0, 90.0));
        assert_eq!(size(&format!("min-width:stretch;max-height:stretch;height:300px;width:0;float:left;{edges}"), ""), (190.0, 90.0));
        // A margin that can meet that of the block around it is not counted.
        assert_eq!(size("height:stretch;margin:5px", ""), (190.0, 100.0));
        assert_eq!(size("height:stretch;margin:5px", "padding-top:1px"), (190.0, 95.0));
        // Without a height to fill it is `auto`, or no limit.
        assert_eq!(size("height:stretch;min-height:stretch;max-height:stretch", "height:auto").1, 10.0);
        // E221-M4: up to the insets, or from where it would be.
        assert_eq!(size("position:absolute;width:stretch;height:stretch;left:10px", "position:relative;padding:5px"), (200.0, 105.0));
        // Of a line in a flex container with many.
        assert_eq!(size("height:stretch;width:10px", "display:flex;flex-wrap:wrap").1, 100.0);
        assert_eq!(size("flex:0 1 stretch;margin:5px", "display:flex").0, 190.0);
    }

    #[test]
    fn margin_trim_takes_off_the_margins_at_the_edges() {
        // E220-M2: the size of a box with its own flow around `html`.
        let size = |css: &str, html: &str| {
            let (doc, t) = build(
                &format!("<html><body><div id='c'>{html}</div></body></html>"),
                &format!("body{{margin:0}} p{{margin:5px;width:20px;height:10px}} #c{{overflow:hidden;{css}}} .e{{height:0}} .b{{border:1px solid}}"),
            );
            let root = layout(&doc, &t, 800.0, &FixedMeasurer { per: 10.0 }, &NoImages);
            let r = box_for(&root, find_id(&doc, "c")).unwrap().dimensions.content;
            (r.width, r.height)
        };
        let two = "<p></p><p></p>";
        assert_eq!(size("", two).1, 35.0);
        assert_eq!(size("margin-trim:block-start", two).1, 30.0);
        assert_eq!(size("margin-trim:block", two).1, 25.0);
        // Through boxes without an edge and past empty ones, not inside a border.
        assert_eq!(size("margin-trim:block", "<p class='e'></p><div><p></p></div>").1, 10.0);
        assert_eq!(size("margin-trim:block", "<div class='b'><p></p></div>").1, 22.0);
        // Vertical lines: the blocks go from the right to the left.
        assert_eq!(size("margin-trim:block;writing-mode:vertical-rl;width:max-content", two).0, 45.0);
        // E220-M3: the items on each line of a flex container, two on one as their last
        // margin does not count.
        let flex = "display:flex;flex-wrap:wrap;width:50px;margin-trim:";
        assert_eq!(size(&format!("{flex}inline"), "<p></p><p></p><p></p>").1, 40.0);
        assert_eq!(size(&format!("{flex}block"), "<p></p><p></p>").1, 30.0);
        // E220-M4
        let grid = "display:inline-grid;grid-template-columns:auto auto;margin-trim:";
        assert_eq!(size(&format!("{grid}block inline"), "<p></p><p></p><p></p>"), (50.0, 30.0));
        assert_eq!(size(&format!("{grid}inline-end"), two), (55.0, 20.0));
    }

    #[test]
    fn text_box_trim_takes_off_the_first_and_the_last_line() {
        // E219-M2: a line of 20px around 8px over and 2px under the baseline.
        let height = |css: &str, html: &str| {
            let (doc, t) = build(
                &format!("<html><body><div id='c'>{html}</div></body></html>"),
                &format!("body{{margin:0}} div{{font-size:10px;line-height:20px}} #c{{{css}}} .p{{padding-top:5px}}"),
            );
            let root = layout(&doc, &t, 800.0, &FixedMeasurer { per: 10.0 }, &NoImages);
            box_for(&root, find_id(&doc, "c")).unwrap().dimensions.content.height
        };
        let two = "<div>a<br>b</div>";
        assert_eq!(height("text-box:trim-start", two), 35.0);
        assert_eq!(height("text-box:trim-both", two), 30.0);
        assert_eq!(height("text-box:ex alphabetic", "a<br>b"), 25.0);
        // Not past a padding, nor in the second box.
        assert_eq!(height("text-box:trim-both", "<div class='p'>a</div>"), 20.0);
        assert_eq!(height("text-box:trim-start", "<div></div><div>a</div>"), 20.0);
        // In each of the columns.
        assert_eq!(height("text-box:trim-both;columns:2", "a<br>b<br>c<br>d"), 30.0);
        assert_eq!(height("text-box:trim-both;line-clamp:auto;max-height:30px", "a<br>b<br>c"), 30.0);
    }

    #[test]
    fn line_clamp_cuts_where_the_height_ends() {
        // E218-M2: what fits with all that is below the line in the boxes around it.
        let clamped = |css: &str, html: &str| {
            let (doc, t) = build(
                &format!("<html><body><div id='c'>{html}</div></body></html>"),
                &format!("body{{margin:0}} div,p{{margin:0;font-size:10px;line-height:20px;white-space:pre}} #c{{{css}}} .p{{padding-bottom:5px}} .b{{height:30px}}"),
            );
            let root = layout(&doc, &t, 800.0, &FixedMeasurer { per: 10.0 }, &NoImages);
            let c = box_for(&root, find_id(&doc, "c")).unwrap();
            let mut text = String::new();
            c.walk(&mut |b| {
                if let Some(t) = b.text().filter(|_| !b.ellipsis_hidden) {
                    text.push_str(t);
                }
            });
            (c.dimensions.content.height, text, c.scroll_extent(&t).1)
        };
        let two = "<div>a\nb\nc</div>";
        assert_eq!(clamped("line-clamp:auto;max-height:60px", two), (60.0, "abc".into(), 60.0));
        assert_eq!(clamped("line-clamp:auto;max-height:59px", two), (40.0, "ab\u{2026}".into(), 40.0));
        assert_eq!(clamped("line-clamp:no-ellipsis;max-height:59px", two).1, "ab");
        assert_eq!(clamped("line-clamp:1 auto;max-height:59px", two), (20.0, "a\u{2026}".into(), 20.0));
        let padded = "<div class='p'>a\nb\nc</div>";
        assert_eq!(clamped("line-clamp:auto;max-height:64px", padded), (45.0, "ab\u{2026}".into(), 45.0));
        assert_eq!(clamped("line-clamp:auto;height:44px", padded), (44.0, "a\u{2026}".into(), 44.0));
        // Not after a box without a line.
        let boxes = "<div>a</div><div class='b'></div><div>b</div>";
        assert_eq!(clamped("line-clamp:auto;max-height:60px", boxes), (50.0, "a".into(), 50.0));
        // The ellipsis takes the place of words, not of parts of one.
        assert_eq!(clamped("line-clamp:1;width:60px", "<p style='white-space:normal'>aa bbb cc</p>").1, "aa\u{2026}");
        assert_eq!(clamped("line-clamp:1;width:60px;white-space:normal", "aaaaaa bb").1, "\u{2026}");
    }

    #[test]
    fn line_clamp_none_does_not_truncate() {
        // Same geometry, no line-clamp → all 4 lines kept, no ellipsis.
        let (doc, t) = build(
            "<html><body><p id='p'>aaa bbb ccc ddd</p></body></html>",
            "body{margin:0} p{margin:0;padding:0;font-size:10px;line-height:20px;\
             width:40px}",
        );
        let m = FixedMeasurer { per: 10.0 };
        let root = layout(&doc, &t, 800.0, &m, &NoImages);
        let lines = line_boxes_of(&root, &doc, "p");
        assert_eq!(lines.len(), 4, "all 4 lines kept");
        for lb in &lines {
            for run in &lb.children {
                if let Some(tx) = run.text() {
                    assert!(!tx.contains('\u{2026}'), "no ellipsis: {tx:?}");
                }
            }
        }
    }

    /// E140-M2: each character 10px, 5px with `halt`: the lines of `#p`, each run
    /// with its width.
    fn trimmed_lines(html: &str, css: &str) -> Vec<String> {
        struct Halt;
        impl TextMeasurer for Halt {
            fn measure(&self, text: &str, q: &FontQuery) -> f32 {
                let halt = q.features.contains(&(*b"halt", 1));
                text.chars().count() as f32 * if halt { 5.0 } else { 10.0 }
            }
        }
        let css = format!("body{{margin:0}} #p{{margin:0;font-size:10px;{css}}}");
        let (doc, t) = build(html, &css);
        let root = layout(&doc, &t, 800.0, &Halt, &NoImages);
        let run = |c: &LayoutBox| {
            format!("{}{}", c.text().unwrap_or(""), c.dimensions().content.width)
        };
        line_boxes_of(&root, &doc, "p")
            .iter()
            .map(|l| l.children.iter().map(run).collect::<Vec<_>>().join(" "))
            .collect()
    }

    #[test]
    fn text_spacing_trim_between_marks() {
        let lines = |text: &str, css| trimmed_lines(&format!("<div id=p>{text}</div>"), css);
        assert_eq!(lines("国（（国", ""), ["国10 （10 （5 国10"]);
        assert_eq!(lines("国））（国", ""), ["国10 ）5 ）10 （5 国10"]);
        assert_eq!(lines("国）<b>（国</b>", ""), ["国）20 （5 国10"]);
        assert_eq!(lines("国） （国", "").join(""), "国）20 （国20");
        for css in ["text-spacing-trim:space-all", "font-feature-settings:'palt'"] {
            assert_eq!(lines("国）（国", css), ["国）20 （国20"]);
        }
        assert_eq!(lines("国（国", "text-spacing-trim:trim-all"), ["国10 （5 国10"]);
        // By the language: a colon closes in Simplified Chinese alone.
        assert_eq!(lines("国：・", ""), ["国：・30"]);
        let zh = trimmed_lines("<div id=p lang=zh-Hans>国：・</div>", "");
        assert_eq!(zh, ["国10 ：5 ・10"]);
    }

    #[test]
    fn text_spacing_trim_at_line_ends() {
        let lines = |text: &str, css| trimmed_lines(&format!("<div id=p>{text}</div>"), css);
        // The closing mark that does not fit is half width, the one that does is not.
        assert_eq!(lines("国国）国", "width:25px"), ["国10 国10 ）5", "国10"]);
        assert_eq!(lines("国国）国", "width:30px"), ["国10 国）20", "国10"]);
        // An opening mark beside another one is full width again at the start of a line.
        assert_eq!(lines("国）（国", "width:20px"), ["国）20", "（10 国10"]);
        let first = "width:20px;text-spacing-trim:space-first";
        assert_eq!(lines("（国（国", first), ["（国20", "（5 国10"]);
        let start = "width:20px;text-spacing-trim:trim-start";
        assert_eq!(lines("（国（国", start), ["（5 国10", "（5 国10"]);
        assert_eq!(lines("国）", "text-spacing-trim:trim-both"), ["国10 ）5"]);
        // `break-word` does not part a mark set on its own from its text.
        let css = "width:30px;overflow-wrap:break-word";
        assert_eq!(lines("国（（国", css), ["国10", "（10 （5 国10"]);
    }

    /// E140-M5, E140-M6, E140-M7: breaks inside of words, justified tabs.
    #[test]
    fn breaks_inside_words() {
        let lines = |text: &str, css| trimmed_lines(&format!("<div id=p>{text}</div>"), css);
        // After a hyphen, not before a digit.
        assert_eq!(lines("ab-cd-ef", "width:60px"), ["ab-cd-60", "ef20"]);
        assert_eq!(lines("ab-<b>cd</b>", "width:30px"), ["ab-30", "cd20"]);
        assert_eq!(lines("ab-12", "width:30px"), ["ab-1250"]);
        // A soft hyphen also at the start of a line, and beside an inline box.
        assert_eq!(lines("abc&shy;def", "width:40px"), ["abc\u{2010}40", "def30"]);
        assert_eq!(lines("<b>abc&shy;</b>def", "width:40px"), ["abc\u{2010}40", "def30"]);
        assert_eq!(lines("abc&shy;def", "width:40px;hyphens:none"), ["abcdef60"]);
        // Thai: a vowel stays with its letter.
        assert_eq!(lines("กรุงเท", "width:30px"), ["กรุ30", "งเท30"]);
        // The min-content width counts `anywhere`, not `break-word`.
        assert_eq!(lines("abcd", "width:min-content;overflow-wrap:break-word"), ["abcd40"]);
        assert_eq!(lines("abcd", "width:min-content;overflow-wrap:anywhere").len(), 4);
    }

    /// E140-M6: what is measured for a min-content width is not taken for the real
    /// layout, where `break-word` breaks: a box is as high in a table as outside.
    #[test]
    fn min_content_measures_stay_apart() {
        let word = "<div class=w>abcdefghijklmnopqrstuvwxyz</div>";
        let inner = format!("<div class=r><div class=c>{word}</div></div>");
        let css = "body,td{margin:0;padding:0} .w{width:50px;overflow-wrap:break-word;\
                   font-size:10px;line-height:20px;flex:none} .g{display:grid} .r{display:flex}\
                   .c{display:flex;flex-direction:column}";
        let cases = [("g", word), ("r", word), ("c", word), ("r", &inner), ("g", &inner)];
        for (class, content) in cases {
            let one = |id| format!("<div id={id} class={class}>{content}</div>");
            let html = format!("<table><td>{}</table>{}", one("in"), one("out"));
            let (doc, t) = build(&html, css);
            let root = layout(&doc, &t, 800.0, &FixedMeasurer { per: 10.0 }, &NoImages);
            let height = |id| box_for(&root, find_id(&doc, id)).unwrap().dimensions.content.height;
            assert_eq!((height("in"), height("out")), (120.0, 120.0), "{class}: {content}");
        }
        // The state is put back after a probe in a probe (that of the inline-block).
        let text = "<i style='display:inline-block'>a b</i> <b>abcd</b>";
        let lines = trimmed_lines(
            &format!("<div id=p>{text}</div>"),
            "width:min-content;overflow-wrap:break-word",
        );
        assert_eq!(lines.last().unwrap(), "abcd40");
    }

    #[test]
    fn justify_leaves_what_is_before_a_tab() {
        let css = "body{margin:0} #p{font-size:10px;width:105px;white-space:pre-wrap;\
                   text-align:justify;tab-size:4}";
        let (doc, t) = build("<div id=p>a b\tc d eeeeee</div>", css);
        let root = layout(&doc, &t, 800.0, &FixedMeasurer { per: 10.0 }, &NoImages);
        let line = &line_boxes_of(&root, &doc, "p")[0];
        let xs: Vec<f32> = line.children.iter().map(|c| c.dimensions().content.x).collect();
        assert_eq!(xs, [0.0, 20.0, 30.0, 40.0, 95.0]);
    }

    /// E140-M4: a vertical block without a height is one column, down which an
    /// atomic inline takes its height.
    #[test]
    fn vertical_block_of_no_height_is_one_column() {
        let html = "<div id=p>aa <img style='width:9px;height:30px'> bb</div>";
        let (doc, t) = build(html, "body{margin:0} #p{writing-mode:vertical-lr;font-size:10px}");
        let root = layout(&doc, &t, 800.0, &FixedMeasurer { per: 10.0 }, &NoImages);
        let lines = line_boxes_of(&root, &doc, "p");
        assert_eq!(lines.len(), 1);
        let ys: Vec<f32> = lines[0].children.iter().map(|c| c.dimensions().content.y).collect();
        assert_eq!(ys, [0.0, 30.0, 70.0]);
    }

    #[test]
    fn soft_hyphen_breaks_under_manual() {
        // "aaa\u{ad}bbb" after a leading word "x" lands on a non-empty line where
        // the whole stripped word (6 chars = 60px) doesn't fit the remaining
        // 40px (60px width − 10px "x" − 10px space), but the prefix "aaa-"
        // (4 chars = 40px) does → break at the soft hyphen with a trailing
        // visible hyphen, tail "bbb" to the next line. font 10px.
        let (doc, t) = build(
            "<html><body><p id='p'>x aaa\u{ad}bbb</p></body></html>",
            "body{margin:0} p{margin:0;padding:0;font-size:10px;width:60px;\
             hyphens:manual}",
        );
        let m = FixedMeasurer { per: 10.0 };
        let root = layout(&doc, &t, 800.0, &m, &NoImages);
        let lines = line_boxes_of(&root, &doc, "p");
        // Collect all rendered text.
        let texts: Vec<String> = lines
            .iter()
            .flat_map(|lb| lb.children.iter())
            .filter_map(|c| c.text().map(|s| s.to_string()))
            .collect();
        assert!(
            texts.iter().any(|s| s == "aaa\u{2010}"),
            "a piece ends with a hyphen: {texts:?}"
        );
        // The soft hyphen is never rendered.
        for s in &texts {
            assert!(!s.contains('\u{ad}'), "no U+00AD in output: {s:?}");
        }
    }

    #[test]
    fn soft_hyphen_invisible_when_it_fits() {
        // The whole word fits on its line → no break; the soft hyphen is invisible
        // (rendered text has no U+00AD) and the width is the stripped width.
        let (doc, t) = build(
            "<html><body><p id='p'>aaa\u{ad}bbb</p></body></html>",
            "body{margin:0} p{margin:0;padding:0;font-size:10px;width:200px;\
             hyphens:manual}",
        );
        let m = FixedMeasurer { per: 10.0 };
        let root = layout(&doc, &t, 800.0, &m, &NoImages);
        let lines = line_boxes_of(&root, &doc, "p");
        assert_eq!(lines.len(), 1, "fits on one line");
        let run = lines[0].children.last().unwrap();
        assert_eq!(run.text(), Some("aaabbb"), "soft hyphen stripped, no break");
        assert_eq!(
            run.dimensions.content.width, 60.0,
            "width is the 6-char stripped width"
        );
    }

    #[test]
    fn soft_hyphen_none_does_not_break_but_strips() {
        // hyphens:none → no break at the soft hyphen even when it doesn't fit, but
        // U+00AD is still invisible (the whole stripped word wraps as a unit).
        let (doc, t) = build(
            "<html><body><p id='p'>x aaa\u{ad}bbb</p></body></html>",
            "body{margin:0} p{margin:0;padding:0;font-size:10px;width:50px;\
             hyphens:none}",
        );
        let m = FixedMeasurer { per: 10.0 };
        let root = layout(&doc, &t, 800.0, &m, &NoImages);
        let lines = line_boxes_of(&root, &doc, "p");
        let texts: Vec<String> = lines
            .iter()
            .flat_map(|lb| lb.children.iter())
            .filter_map(|c| c.text().map(|s| s.to_string()))
            .collect();
        assert!(
            !texts.iter().any(|s| s.ends_with('-')),
            "no hyphenated piece: {texts:?}"
        );
        assert!(
            texts.iter().any(|s| s == "aaabbb"),
            "whole stripped word present: {texts:?}"
        );
        for s in &texts {
            assert!(!s.contains('\u{ad}'), "no U+00AD in output: {s:?}");
        }
    }

    #[test]
    fn clip_default_does_not_truncate() {
        // Same geometry but text-overflow:clip (default) → no truncation: the
        // fragment text is untouched even though it overflows.
        let (doc, t) = build(
            "<html><body><p id='p'>aaaaaaaaaa</p></body></html>",
            "body{margin:0} p{margin:0;padding:0;font-size:10px;width:50px;\
             white-space:nowrap;overflow:hidden}",
        );
        let m = FixedMeasurer { per: 10.0 };
        let root = layout(&doc, &t, 800.0, &m, &NoImages);
        let line = line_box_of(&root, &doc, "p");
        let last = line.children.last().unwrap();
        assert_eq!(last.text(), Some("aaaaaaaaaa"));
    }

    #[test]
    fn sticky_box_lays_out_at_static_position() {
        // position:sticky;top:50px must NOT shift the box (no-scroll → static),
        // while position:relative;top:50px IS shifted by 50px. The static box is
        // the baseline.
        let css = "body{margin:0} div{margin:0;height:20px}";
        let (ds, ts) = build(
            "<html><body><div id='a'>x</div><div id='b'>y</div></body></html>",
            css,
        );
        let rs = layout(&ds, &ts, 800.0, &DefaultMeasurer, &NoImages);
        let static_y = box_for(&rs, find_id(&ds, "b"))
            .unwrap()
            .dimensions
            .content
            .y;

        let (dk, tk) = build(
            "<html><body><div id='a' style='position:sticky;top:50px'>x</div>\
             <div id='b'>y</div></body></html>",
            css,
        );
        let rk = layout(&dk, &tk, 800.0, &DefaultMeasurer, &NoImages);
        let sticky_y = box_for(&rk, find_id(&dk, "b"))
            .unwrap()
            .dimensions
            .content
            .y;
        // sticky does not consume/shift anything → following box at same y.
        assert_eq!(sticky_y, static_y, "sticky box stays in static flow");

        let (dr, tr) = build(
            "<html><body><div id='a' style='position:relative;top:50px'>x</div>\
             <div id='b'>y</div></body></html>",
            css,
        );
        let rr = layout(&dr, &tr, 800.0, &DefaultMeasurer, &NoImages);
        let rel_a_y = box_for(&rr, find_id(&dr, "a"))
            .unwrap()
            .dimensions
            .content
            .y;
        let static_a_y = box_for(&rs, find_id(&ds, "a"))
            .unwrap()
            .dimensions
            .content
            .y;
        // sentinel: relative DOES shift its own box down by 50px.
        assert_eq!(
            rel_a_y,
            static_a_y + 50.0,
            "relative still applies the offset"
        );
    }

    // --- E18-M2: multi-column layout ---

    #[test]
    fn multicol_resolve_columns() {
        use crate::multicol::resolve_columns;
        // count only: 2 columns of (220 - 20)/2 = 100.
        assert_eq!(resolve_columns(220.0, 20.0, Some(2), None), (2, 100.0));
        // width only: floor((220+20)/(100+20)) = 2 → col_w = 100.
        assert_eq!(resolve_columns(220.0, 20.0, None, Some(100.0)), (2, 100.0));
        // both: min(count=4, fit=2) = 2.
        assert_eq!(
            resolve_columns(220.0, 20.0, Some(4), Some(100.0)),
            (2, 100.0)
        );
        // width too wide for even one fit → still 1 column.
        assert_eq!(resolve_columns(220.0, 20.0, None, Some(500.0)).0, 1);
    }

    #[test]
    fn multicol_distributes_block_children_across_two_columns() {
        // column-count:2, gap:20, width:220 → col_w=100, col1 x = 0+100+20 = 120.
        // Four equal-height (30px) block children → greedy split 2|2:
        //   col0: {a,b} at y 0,30 ; col1: {c,d} at y 0,30. Height = 60.
        let (doc, t) = build(
            "<html><body><div id='mc'>\
             <div id='a'>a</div><div id='b'>b</div>\
             <div id='c'>c</div><div id='d'>d</div></div></body></html>",
            "body{margin:0} \
             #mc{margin:0;width:220px;column-count:2;column-gap:20px} \
             #mc>div{margin:0;height:30px}",
        );
        let root = layout(&doc, &t, 400.0, &DefaultMeasurer, &NoImages);
        let pos = |id: &str| {
            let bx = box_for(&root, find_id(&doc, id)).unwrap();
            (bx.dimensions.content.x, bx.dimensions.content.y)
        };
        assert_eq!(pos("a"), (0.0, 0.0));
        assert_eq!(pos("b"), (0.0, 30.0));
        assert_eq!(pos("c"), (120.0, 0.0));
        assert_eq!(pos("d"), (120.0, 30.0));
        // each column gets col_w = 100.
        let a = box_for(&root, find_id(&doc, "a")).unwrap();
        assert_eq!(a.dimensions.content.width, 100.0);
        // container height = tallest column = 60.
        let mc = box_for(&root, find_id(&doc, "mc")).unwrap();
        assert_eq!(mc.dimensions.content.height, 60.0);
    }

    // E66-M2: `column-span: all` makes a child span all columns. The container
    // splits into [p,p] | h2(spanner) | [p,p] vertically; the h2 spans the full
    // 220px content width and separates the two column groups.
    #[test]
    fn multicol_column_span_all_spans_full_width() {
        let (doc, t) = build(
            "<html><body><div id='mc'>\
             <div id='p1'>p</div><div id='p2'>p</div>\
             <h2 id='h'>H</h2>\
             <div id='p3'>p</div><div id='p4'>p</div></div></body></html>",
            "body{margin:0} \
             #mc{margin:0;width:220px;column-count:2;column-gap:20px} \
             #mc>div{margin:0;height:30px} \
             #h{margin:0;height:40px;column-span:all}",
        );
        let root = layout(&doc, &t, 400.0, &DefaultMeasurer, &NoImages);
        let bx = |id: &str| box_for(&root, find_id(&doc, id)).unwrap();
        // The spanner spans the full content width (220), not a 100px column.
        assert_eq!(bx("h").dimensions.content.width, 220.0);
        // Upper group {p1,p2}: both fit one column each (target 30) → side by side
        // at y=0. The spanner is below the upper group's bottom (30).
        let upper_bottom = bx("p1")
            .dimensions
            .margin_box()
            .height
            .max(bx("p2").dimensions.margin_box().height);
        let hy = bx("h").dimensions.content.y;
        assert!(hy >= upper_bottom, "h.y {} >= upper bottom {}", hy, upper_bottom);
        // Lower group's children start at or below the spanner's bottom.
        let h_bottom = hy + bx("h").dimensions.margin_box().height;
        assert!(
            bx("p3").dimensions.content.y >= h_bottom,
            "p3.y {} >= h bottom {}",
            bx("p3").dimensions.content.y,
            h_bottom
        );
    }

    // E66-M2 regression guard: a multicol container with NO spanner lays out
    // exactly as before the spanner refactor (same as
    // `multicol_distributes_block_children_across_two_columns`).
    #[test]
    fn multicol_no_spanner_regression() {
        let (doc, t) = build(
            "<html><body><div id='mc'>\
             <div id='a'>a</div><div id='b'>b</div>\
             <div id='c'>c</div><div id='d'>d</div></div></body></html>",
            "body{margin:0} \
             #mc{margin:0;width:220px;column-count:2;column-gap:20px} \
             #mc>div{margin:0;height:30px}",
        );
        let root = layout(&doc, &t, 400.0, &DefaultMeasurer, &NoImages);
        let pos = |id: &str| {
            let bx = box_for(&root, find_id(&doc, id)).unwrap();
            (bx.dimensions.content.x, bx.dimensions.content.y)
        };
        assert_eq!(pos("a"), (0.0, 0.0));
        assert_eq!(pos("b"), (0.0, 30.0));
        assert_eq!(pos("c"), (120.0, 0.0));
        assert_eq!(pos("d"), (120.0, 30.0));
        let mc = box_for(&root, find_id(&doc, "mc")).unwrap();
        assert_eq!(mc.dimensions.content.height, 60.0);
    }

    // E66-M3: `column-fill: auto` with a DEFINITE height fills column 0 to the
    // fill height before column 1 starts (sequential), so column 0 holds more
    // than under balance. Five 20px children, column-count:2, height:80px.
    #[test]
    fn multicol_column_fill_auto_fills_first_column() {
        let css = "body{margin:0} \
             #mc{margin:0;width:220px;column-count:2;column-gap:20px;height:80px} \
             #mc>div{margin:0;height:20px;line-height:20px}";
        let html = "<html><body><div id='mc'>\
             <div id='a'>a</div><div id='b'>b</div><div id='c'>c</div>\
             <div id='d'>d</div><div id='e'>e</div></div></body></html>";

        // column-fill: auto → sequential fill to 80px. col0={a,b,c,d}, col1={e}.
        let (doc, t) = build(html, &format!("{css} #mc{{column-fill:auto}}"));
        let root = layout(&doc, &t, 400.0, &DefaultMeasurer, &NoImages);
        let pos = |id: &str| {
            let bx = box_for(&root, find_id(&doc, id)).unwrap();
            (bx.dimensions.content.x, bx.dimensions.content.y)
        };
        assert_eq!(pos("a"), (0.0, 0.0));
        assert_eq!(pos("b"), (0.0, 20.0));
        assert_eq!(pos("c"), (0.0, 40.0));
        assert_eq!(pos("d"), (0.0, 60.0));
        assert_eq!(pos("e"), (120.0, 0.0));

        let (doc_b, t_b) = build(html, css);
        let root_b = layout(&doc_b, &t_b, 400.0, &DefaultMeasurer, &NoImages);
        let posb = |id: &str| {
            let bx = box_for(&root_b, find_id(&doc_b, id)).unwrap();
            (bx.dimensions.content.x, bx.dimensions.content.y)
        };
        // balance: col0={a,b,c}(60), col1={d,e}(40).
        assert_eq!(posb("d"), (120.0, 0.0));
    }

    // E142-M3: `column-fill: auto` with AUTO height: nothing ends the first column.
    #[test]
    fn multicol_column_fill_auto_auto_height_is_one_column() {
        let html = "<html><body><div id='mc'>\
             <div id='a'>a</div><div id='b'>b</div>\
             <div id='c'>c</div><div id='d'>d</div></div></body></html>";
        let base = "body{margin:0} \
             #mc{margin:0;width:220px;column-count:2;column-gap:20px} \
             #mc>div{margin:0;height:30px}";

        let (doc, t) = build(html, &format!("{base} #mc{{column-fill:auto}}"));
        let root = layout(&doc, &t, 400.0, &DefaultMeasurer, &NoImages);
        let pos = |id: &str| {
            let bx = box_for(&root, find_id(&doc, id)).unwrap();
            (bx.dimensions.content.x, bx.dimensions.content.y)
        };
        assert_eq!(pos("a"), (0.0, 0.0));
        assert_eq!(pos("b"), (0.0, 30.0));
        assert_eq!(pos("c"), (0.0, 60.0));
        assert_eq!(pos("d"), (0.0, 90.0));
    }

    /// E214: where the lines in the gaps of `#m` go: x, y, width, height.
    fn gap_lines_of(css: &str, items: usize) -> Vec<(f32, f32, f32, f32)> {
        let html = format!("<div id='m'>{}</div>", "<p></p>".repeat(items));
        let base = "body,p{margin:0} p{height:20px} #m{width:100px;gap:10px;rule:2px solid red}";
        let (doc, t) = build(&html, &format!("{base} {css}"));
        let root = layout(&doc, &t, 400.0, &DefaultMeasurer, &NoImages);
        let lines = &box_for(&root, find_id(&doc, "m")).unwrap().gap_lines;
        lines.iter().map(|l| (l.rect.x, l.rect.y, l.rect.width, l.rect.height)).collect()
    }

    #[test]
    fn lines_go_in_the_gaps_of_a_container() {
        let grid = "#m{display:grid;grid-template-columns:1fr 1fr}";
        assert_eq!(gap_lines_of(grid, 4), [(50.0, 0.0, 0.0, 50.0), (0.0, 25.0, 100.0, 0.0)]);
        // One across both columns: no line under it.
        let wide = format!("{grid} p:first-child{{grid-column:span 2}}");
        assert_eq!(gap_lines_of(&wide, 3), [(50.0, 30.0, 0.0, 20.0), (0.0, 25.0, 100.0, 0.0)]);
        let flex = "#m{display:flex;flex-wrap:wrap} p{width:45px}";
        assert_eq!(gap_lines_of(flex, 3), [(50.0, 0.0, 0.0, 20.0), (0.0, 25.0, 100.0, 0.0)]);
    }

    /// E214-M4: columns go on in a row below.
    #[test]
    fn columns_wrap_at_their_height() {
        let css = "#m{columns:2 / 20px}";
        // (`rule-break: normal` ends those between columns at each row.)
        let lines = [(50.0, 0.0, 0.0, 20.0), (50.0, 30.0, 0.0, 20.0), (0.0, 25.0, 100.0, 0.0)];
        assert_eq!(gap_lines_of(css, 4), lines);
        assert_eq!(gap_lines_of(&format!("{css} #m{{column-wrap:nowrap}}"), 4).len(), 3);
        // (Less than a pixel high: it ends.)
        gap_lines_of("#m{columns:2 / 0;gap:0}", 4);
    }

    // --- E18-M3: vertical writing modes ---

    #[test]
    fn vertical_lr_blocks_stack_left_to_right() {
        // vertical-lr container (definite height); two fixed-size empty children.
        // Block axis = X, left origin: a at x=0, b at x=30 (after a's width).
        let (doc, t) = build(
            "<html><body><div id='v'>\
             <div id='a'></div><div id='b'></div></div></body></html>",
            "body{margin:0} \
             #v{margin:0;height:100px;writing-mode:vertical-lr} \
             #v>div{margin:0;width:30px;height:40px}",
        );
        let root = layout(&doc, &t, 400.0, &DefaultMeasurer, &NoImages);
        let a = box_for(&root, find_id(&doc, "a")).unwrap();
        let b = box_for(&root, find_id(&doc, "b")).unwrap();
        assert_eq!(a.dimensions.content.x, 0.0);
        assert_eq!(b.dimensions.content.x, 30.0);
        // both at the inline (Y) start.
        assert_eq!(a.dimensions.content.y, 0.0);
        assert_eq!(b.dimensions.content.y, 0.0);
        // container width = accumulated block extent (30 + 30).
        let v = box_for(&root, find_id(&doc, "v")).unwrap();
        assert_eq!(v.dimensions.content.width, 60.0);
    }

    #[test]
    fn vertical_rl_blocks_stack_right_to_left() {
        // vertical-rl: same children, but the block axis grows leftward — the
        // FIRST child sits at the larger x (right edge).
        let (doc, t) = build(
            "<html><body><div id='v'>\
             <div id='a'></div><div id='b'></div></div></body></html>",
            "body{margin:0} \
             #v{margin:0;height:100px;writing-mode:vertical-rl} \
             #v>div{margin:0;width:30px;height:40px}",
        );
        let root = layout(&doc, &t, 400.0, &DefaultMeasurer, &NoImages);
        let a = box_for(&root, find_id(&doc, "a")).unwrap();
        let b = box_for(&root, find_id(&doc, "b")).unwrap();
        // a (first) is to the RIGHT of b (second).
        assert!(a.dimensions.content.x > b.dimensions.content.x);
        assert_eq!(a.dimensions.content.x, 30.0);
        assert_eq!(b.dimensions.content.x, 0.0);
    }

    #[test]
    fn vertical_text_words_advance_along_y() {
        // A vertical-lr container with inline text. Words flow down the Y (inline)
        // axis: a later word's fragment has a larger y than an earlier one. Fixed
        // measurer (10px/char) makes the advance exact.
        let (doc, t) = build(
            "<html><body><div id='v'>ab cd</div></body></html>",
            "body{margin:0} \
             #v{margin:0;height:200px;writing-mode:vertical-lr;font-size:10px}",
        );
        let m = FixedMeasurer { per: 10.0 };
        let root = layout(&doc, &t, 400.0, &m, &NoImages);
        // Collect the TextRun fragments under the container.
        fn runs<'a>(b: &'a LayoutBox, out: &mut Vec<&'a LayoutBox>) {
            if b.kind == BoxKind::TextRun {
                out.push(b);
            }
            for c in &b.children {
                runs(c, out);
            }
        }
        let v = box_for(&root, find_id(&doc, "v")).unwrap();
        let mut frags = Vec::new();
        runs(v, &mut frags);
        assert_eq!(frags.len(), 2, "two words: {frags:?}");
        let (w0, w1) = (&frags[0], &frags[1]);
        // Words advance down Y (inline axis): the second word sits below the first.
        assert!(
            w1.dimensions.content.y > w0.dimensions.content.y,
            "second word y {} should exceed first {}",
            w1.dimensions.content.y,
            w0.dimensions.content.y
        );
        // The fragment slot is tall+narrow: height (inline advance) = 2 chars*10.
        assert_eq!(w0.dimensions.content.height, 20.0);
    }

    // --- E33-M1: composed-tree render (shadow replaces light children) ---

    #[test]
    fn shadow_host_renders_shadow_tree_not_light_children() {
        // The host's box subtree must contain the shadow <p>'s text and NOT the
        // unslotted light <span>'s text (no slots yet → unslotted = hidden).
        let (doc, t) = build(
            "<body><div><template shadowrootmode=open><p>shadow</p></template>\
<span>light</span></div></body>",
            "",
        );
        let root = build_box_tree(&doc, &t, find(&doc, "body"), Viewport::from_width(800.0), &NoImages);
        let div = box_for(&root, find(&doc, "div")).unwrap();
        fn texts<'a>(b: &'a LayoutBox, out: &mut Vec<&'a str>) {
            if let Some(t) = b.text() {
                out.push(t);
            }
            for c in &b.children {
                texts(c, out);
            }
        }
        let mut found = Vec::new();
        texts(div, &mut found);
        assert!(found.contains(&"shadow"), "shadow text rendered: {found:?}");
        assert!(
            !found.contains(&"light"),
            "light children not rendered: {found:?}"
        );
    }

    // --- E33-M2: <slot> distribution (box-tree level) ---

    fn texts<'a>(b: &'a LayoutBox, out: &mut Vec<&'a str>) {
        if let Some(t) = b.text() {
            out.push(t);
        }
        for c in &b.children {
            texts(c, out);
        }
    }

    #[test]
    fn slot_distributes_light_children_into_named_and_default_slots() {
        // header/<slot name="t"> takes the slot="t" light child; main/<slot>
        // takes the default light child; an unmatched light child has no box.
        let (doc, t) = build(
            "<body><div><template shadowrootmode=open>\
<header><slot name=\"t\"></slot></header><main><slot></slot></main>\
</template><h1 slot=\"t\">Title</h1><p>Body</p><em slot=\"none\">Gone</em></div></body>",
            "",
        );
        let root = build_box_tree(&doc, &t, find(&doc, "body"), Viewport::from_width(800.0), &NoImages);

        // Locate the shadow <header>/<main> boxes by walking the shadow tree to
        // grab their NodeIds (find() can't descend into the shadow tree).
        let div = find(&doc, "div");
        let sr = doc.shadow_root(div).expect("shadow root");
        let mut header = None;
        let mut main = None;
        let mut stack: Vec<_> = doc.children(sr);
        while let Some(n) = stack.pop() {
            match doc.tag_name(n) {
                Some("header") => header = Some(n),
                Some("main") => main = Some(n),
                _ => {}
            }
            for c in doc.children(n) {
                stack.push(c);
            }
        }
        let header_box = box_for(&root, header.unwrap()).expect("header box");
        let main_box = box_for(&root, main.unwrap()).expect("main box");

        let mut h_texts = Vec::new();
        texts(header_box, &mut h_texts);
        let mut m_texts = Vec::new();
        texts(main_box, &mut m_texts);
        assert!(h_texts.contains(&"Title"), "Title in header: {h_texts:?}");
        assert!(!h_texts.contains(&"Body"), "Body not in header: {h_texts:?}");
        assert!(m_texts.contains(&"Body"), "Body in main: {m_texts:?}");
        assert!(!m_texts.contains(&"Title"), "Title not in main: {m_texts:?}");

        // the unmatched slot="none" light child renders nowhere.
        let div_box = box_for(&root, div).unwrap();
        let mut all = Vec::new();
        texts(div_box, &mut all);
        assert!(!all.contains(&"Gone"), "unmatched light child absent: {all:?}");
    }

    #[test]
    fn empty_slot_renders_fallback_content() {
        // a <slot> with no assigned light children renders its own child text.
        let (doc, t) = build(
            "<body><div><template shadowrootmode=open>\
<slot>fallback</slot></template></div></body>",
            "",
        );
        let root = build_box_tree(&doc, &t, find(&doc, "body"), Viewport::from_width(800.0), &NoImages);
        let div_box = box_for(&root, find(&doc, "div")).unwrap();
        let mut all = Vec::new();
        texts(div_box, &mut all);
        assert!(all.contains(&"fallback"), "fallback shown: {all:?}");
    }

    // --- E34-M1: display: contents ---

    #[test]
    fn contents_element_generates_no_box_children_splice_into_parent() {
        // The middle `display:contents` div generates NO box; its two <p>
        // children become direct siblings of the parent's first/last <p>.
        let (doc, t) = build(
            "<body><div id=p><p>first</p>\
<div id=c style=\"display:contents\"><p>a</p><p>b</p></div>\
<p>last</p></div></body>",
            "",
        );
        let root = build_box_tree(&doc, &t, find(&doc, "body"), Viewport::from_width(800.0), &NoImages);
        let parent = box_for(&root, find_id(&doc, "p")).unwrap();
        // No wrapper box for the contents div.
        assert!(
            box_for(parent, find_id(&doc, "c")).is_none(),
            "contents div produces no box"
        );
        // The parent's four block children are first, a, b, last in order.
        let texts_of: Vec<&str> = parent
            .children
            .iter()
            .filter_map(|c| {
                let mut v = Vec::new();
                texts(c, &mut v);
                v.into_iter().next()
            })
            .collect();
        assert_eq!(
            texts_of,
            vec!["first", "a", "b", "last"],
            "spliced as direct siblings"
        );
        assert_eq!(parent.children.len(), 4, "four block children, no wrapper");
    }

    // E136-M4
    #[test]
    fn contents_children_are_those_of_the_box_around() {
        let (doc, t) = build(
            "<body><div id=f><div class=c><span>S<div>0</div></span></div></div>\
<p id=p>a<i class=c> </i>b</p><p id=g>A</p><p id=u><img class=c src=x>A<br class=c>B</p></body>",
            "#f { display: flex } .c { display: contents } \
             #g::before { content: 'P'; display: contents; border: 9px solid }",
        );
        let vp = Viewport::from_width(800.0);
        let root = build_box_tree(&doc, &t, find(&doc, "body"), vp, &NoImages);
        let of = |id: &str| box_for(&root, find_id(&doc, id)).unwrap();
        // One flex item, not split around the block in it.
        assert_eq!(of("f").children.len(), 1);
        let text = |id: &str| {
            let mut all = Vec::new();
            texts(of(id), &mut all);
            all.concat()
        };
        assert_eq!(text("p"), "a b");
        // The pseudo-element's text without its box; no `<img>` or `<br>`.
        assert_eq!(text("g"), "PA");
        assert!(of("g").children.iter().all(|c| c.kind == BoxKind::TextRun));
        assert_eq!((text("u").as_str(), of("u").children.len()), ("AB", 2));
    }

    #[test]
    fn nested_contents_fully_flattens() {
        // A contents element nested inside a contents element flattens fully:
        // the deeply nested <p> ends up a direct child of the parent box.
        let (doc, t) = build(
            "<body><div id=p>\
<div style=\"display:contents\"><div style=\"display:contents\"><p>deep</p></div></div>\
</div></body>",
            "",
        );
        let root = build_box_tree(&doc, &t, find(&doc, "body"), Viewport::from_width(800.0), &NoImages);
        let parent = box_for(&root, find_id(&doc, "p")).unwrap();
        assert_eq!(parent.children.len(), 1, "single flattened child");
        let mut v = Vec::new();
        texts(&parent.children[0], &mut v);
        assert_eq!(v, vec!["deep"], "nested contents fully flattened");
    }

    #[test]
    fn slot_is_contents_so_slotted_block_lays_out() {
        // UA `slot { display: contents }`: a block <p> slotted into a shadow
        // `<div><slot></slot></div>` lays out as a real block (non-zero height),
        // not trapped in an inline slot box.
        let (doc, t) = build(
            "<body><div><template shadowrootmode=open>\
<div><slot></slot></div></template>\
<p style=\"height:50px\">slotted</p></div></body>",
            "",
        );
        let root = layout(&doc, &t, 800.0, &DefaultMeasurer, &NoImages);
        let p = box_for(&root, find(&doc, "p")).expect("slotted <p> box");
        assert_eq!(p.kind, BoxKind::BlockContainer, "slotted <p> is a block");
        assert!(
            p.dimensions.content.height >= 50.0,
            "slotted block has its height: {}",
            p.dimensions.content.height
        );
    }

    // --- E36-M1: <details>/<summary> ---

    /// Collect all text in a box subtree, pre-order.
    fn all_text(b: &LayoutBox) -> Vec<String> {
        let mut v = Vec::new();
        b.walk(&mut |x| {
            if let Some(t) = x.text() {
                v.push(t.to_string());
            }
        });
        v
    }

    #[test]
    fn details_closed_shows_summary_marker_not_content() {
        let (doc, t) = build(
            "<body><details><summary>S</summary><p>hidden</p></details></body>",
            "",
        );
        let root = build_box_tree(&doc, &t, find(&doc, "body"), Viewport::from_width(800.0), &NoImages);
        let details = box_for(&root, find(&doc, "details")).unwrap();
        assert_eq!(details.kind, BoxKind::BlockContainer);
        // First (and only) child of details is the summary.
        assert_eq!(details.children.len(), 1, "closed: summary only");
        let summary = &details.children[0];
        // Marker is the summary's first child, carrying the closed triangle.
        assert_eq!(summary.children[0].kind, BoxKind::Marker);
        assert_eq!(summary.children[0].text(), Some("\u{25B8} "));
        // The <p> content must NOT be present.
        let texts = all_text(details);
        assert!(texts.iter().any(|s| s == "S"), "summary text present");
        assert!(
            !texts.iter().any(|s| s.contains("hidden")),
            "closed details hides its content: {texts:?}"
        );
    }

    #[test]
    fn details_open_shows_summary_marker_and_content() {
        let (doc, t) = build(
            "<body><details open><summary>S</summary><p>shown</p></details></body>",
            "",
        );
        let root = build_box_tree(&doc, &t, find(&doc, "body"), Viewport::from_width(800.0), &NoImages);
        let details = box_for(&root, find(&doc, "details")).unwrap();
        let summary = &details.children[0];
        assert_eq!(summary.children[0].kind, BoxKind::Marker);
        assert_eq!(
            summary.children[0].text(),
            Some("\u{25BE} "),
            "open: ▼ marker"
        );
        // The <p> content is present.
        assert!(box_for(details, find(&doc, "p")).is_some(), "open shows <p>");
        let texts = all_text(details);
        assert!(
            texts.iter().any(|s| s.contains("shown")),
            "open details shows its content: {texts:?}"
        );
    }

    #[test]
    fn summary_marker_can_be_styled_away() {
        let html = "<body><details><summary>S</summary></details></body>";
        for css in ["summary { list-style: none }", "summary { display: flex }"] {
            let (doc, t) = build(html, css);
            let root = build_box_tree(&doc, &t, find(&doc, "body"), Viewport::from_width(800.0), &NoImages);
            assert_eq!(all_text(&root), ["S"], "{css}");
        }
    }

    #[test]
    fn details_without_summary_synthesizes_default() {
        let (doc, t) = build("<body><details><p>hidden</p></details></body>", "");
        let root = build_box_tree(&doc, &t, find(&doc, "body"), Viewport::from_width(800.0), &NoImages);
        let details = box_for(&root, find(&doc, "details")).unwrap();
        assert_eq!(details.children.len(), 1, "synthesized summary only");
        let summary = &details.children[0];
        assert_eq!(summary.children[0].kind, BoxKind::TextRun);
        assert_eq!(summary.children[0].text(), Some("\u{25B6} Details"));
        let texts = all_text(details);
        assert!(
            !texts.iter().any(|s| s.contains("hidden")),
            "closed synthesized details hides content"
        );
    }

    #[test]
    fn ruby_stacks_rt_above_base() {
        // E56-M1: <ruby>X<rt>ann</rt></ruby> → an inline-block whose rt annotation
        // row sits ABOVE the base "X" row, with rt present and rp absent.
        let (doc, t) = build("<body><ruby>X<rt>ann</rt><rp>(</rp></ruby></body>", "");
        let root = layout(&doc, &t, 800.0, &DefaultMeasurer, &NoImages);
        let ruby = box_for(&root, find(&doc, "ruby")).unwrap();
        assert_eq!(ruby.kind, BoxKind::InlineBlock);
        // The <rt> annotation box exists; the <rp> does not generate a box.
        let rt = box_for(ruby, find(&doc, "rt")).expect("rt box present");
        assert!(box_for(ruby, find(&doc, "rp")).is_none(), "rp dropped");
        // The base text "X" and annotation "ann" both render; "(" does not.
        let texts = all_text(ruby);
        assert!(texts.iter().any(|s| s == "X"), "base present: {texts:?}");
        assert!(texts.iter().any(|s| s == "ann"), "annotation present: {texts:?}");
        assert!(!texts.iter().any(|s| s.contains('(')), "rp text dropped: {texts:?}");
        // rt row is stacked above the base row (smaller y), after layout.
        let base_y = ruby
            .children
            .iter()
            .find(|c| c.kind == BoxKind::AnonymousBlock)
            .unwrap()
            .dimensions
            .content
            .y;
        assert!(
            rt.dimensions.content.y < base_y,
            "rt annotation above base: rt.y={} base.y={}",
            rt.dimensions.content.y,
            base_y
        );
    }

    #[test]
    fn ruby_shrink_wraps_and_centers_annotation() {
        // E56-M1: the ruby inline-block must shrink-to-fit its widest row (NOT
        // fill the 800px line), and the rt annotation must center over the base.
        let (doc, t) = build("<body><ruby>BASE<rt>note</rt></ruby></body>", "");
        let root = layout(&doc, &t, 800.0, &DefaultMeasurer, &NoImages);
        let ruby = box_for(&root, find(&doc, "ruby")).unwrap();
        // The ruby box shrink-wraps: its width is far below the 800px container.
        assert!(
            ruby.dimensions.content.width < 200.0,
            "ruby shrink-wrapped (not full line): width={}",
            ruby.dimensions.content.width
        );
        // The widest text-fragment span across the subtree ≈ the ruby box width,
        // i.e. the column is sized to its widest row's content (max(base, rt)).
        let widest = widest_text_span(ruby);
        assert!(
            (ruby.dimensions.content.width - widest).abs() < 1.0,
            "ruby width ≈ max row content span: width={} widest={}",
            ruby.dimensions.content.width,
            widest
        );
        // rt "note" is horizontally centered over base "BASE": fragment centers
        // line up within a small tolerance.
        let base_c = text_center(ruby, "BASE").expect("base fragment");
        let rt_c = text_center(ruby, "note").expect("rt fragment");
        assert!(
            (base_c - rt_c).abs() < 2.0,
            "rt centered over base: base_cx={base_c} rt_cx={rt_c}"
        );
    }

    /// The widest leaf text-fragment span (right − left) anywhere in `b`.
    fn widest_text_span(b: &LayoutBox) -> f32 {
        let mut w: f32 = 0.0;
        if b.kind == BoxKind::TextRun {
            w = b.dimensions.margin_box().width;
        }
        for c in &b.children {
            w = w.max(widest_text_span(c));
        }
        w
    }

    /// Center x of the first TextRun whose collapsed text equals `s`.
    fn text_center(b: &LayoutBox, s: &str) -> Option<f32> {
        if b.kind == BoxKind::TextRun && b.text.as_deref() == Some(s) {
            let mb = b.dimensions.margin_box();
            return Some(mb.x + mb.width / 2.0);
        }
        b.children.iter().find_map(|c| text_center(c, s))
    }

    // --- E88-M5: block-level replaced elements ---

    #[test]
    fn block_img_auto_margins_centre_without_line_gap() {
        let (doc, t) = build(
            "<html><body><div id='c'><p id='a'>x</p>\
             <img src='img' style='display:block;width:100px;height:50px;margin:auto'>\
             <p id='b'>y</p></div></body></html>",
            "body{margin:0} p{margin:0} #c{width:600px}",
        );
        let root = layout(&doc, &t, 800.0, &DefaultMeasurer, &StubImages);
        let c = box_for(&root, find_id(&doc, "c")).unwrap();
        // A direct block child of the div — no anonymous block / line box.
        let img = c
            .children
            .iter()
            .find(|b| b.kind == BoxKind::Image)
            .unwrap();
        assert!(!img.is_inline_level());
        assert_eq!(img.dimensions.content.width, 100.0);
        assert_eq!(img.dimensions.content.height, 50.0);
        assert_eq!(img.dimensions.content.x, 250.0);
        // No strut / line-height gap above or below it.
        let a = box_for(&root, find_id(&doc, "a"))
            .unwrap()
            .dimensions
            .margin_box();
        let b = box_for(&root, find_id(&doc, "b"))
            .unwrap()
            .dimensions
            .margin_box();
        assert_eq!(img.dimensions.content.y, a.y + a.height);
        assert_eq!(b.y, img.dimensions.content.y + 50.0);
    }

    #[test]
    fn block_img_margin_left_auto_right_aligns() {
        let (doc, t) = build(
            "<html><body><div id='c'>\
             <img src='img' style='display:block;width:100px;height:50px;margin-left:auto'>\
             </div></body></html>",
            "body{margin:0} #c{width:600px}",
        );
        let root = layout(&doc, &t, 800.0, &DefaultMeasurer, &StubImages);
        let img = image_box(&root);
        assert_eq!(img.dimensions.content.x, 500.0);
        let c = box_for(&root, find_id(&doc, "c")).unwrap();
        assert_eq!(c.dimensions.content.height, 50.0);
    }

    #[test]
    fn block_svg_negative_top_margin_centred() {
        let (doc, t) = build(
            "<html><body><div id='c'><p id='a'>x</p>\
             <svg width='44' height='44' style='display:block;margin:-10px auto 0'></svg>\
             <p id='b'>y</p></div></body></html>",
            "body{margin:0} p{margin:0} #c{width:600px}",
        );
        let root = layout(&doc, &t, 800.0, &DefaultMeasurer, &NoImages);
        let svg = box_for(&root, find(&doc, "svg")).unwrap();
        assert_eq!(svg.dimensions.content.width, 44.0);
        assert_eq!(svg.dimensions.content.height, 44.0);
        assert_eq!(svg.dimensions.content.x, 278.0);
        let a = box_for(&root, find_id(&doc, "a"))
            .unwrap()
            .dimensions
            .margin_box();
        let b = box_for(&root, find_id(&doc, "b"))
            .unwrap()
            .dimensions
            .margin_box();
        assert_eq!(svg.dimensions.content.y, a.y + a.height - 10.0);
        assert_eq!(b.y, svg.dimensions.content.y + 44.0);
    }

    #[test]
    fn inline_img_stays_on_a_line() {
        // Default `display: inline` (auto margins → 0) stays line content; a
        // block img inside an inline `<a>` is split out of it (E90-M3/M8).
        let (doc, t) = build(
            "<html><body><div id='c'><img src='img' style='margin:auto'></div>\
             <div id='d'><a><img src='img' style='display:block'></a></div></body></html>",
            "body{margin:0} #c,#d{width:600px}",
        );
        let root = layout(&doc, &t, 800.0, &DefaultMeasurer, &StubImages);
        for (id, inline) in [("c", true), ("d", false)] {
            let div = box_for(&root, find_id(&doc, id)).unwrap();
            assert_eq!(div.children[0].kind == BoxKind::LineBox, inline);
            let mut imgs = Vec::new();
            collect_kind(div, BoxKind::Image, &mut imgs);
            assert_eq!(imgs[0].is_inline_level(), inline);
            assert_eq!(imgs[0].dimensions.content.x, 0.0);
            assert_eq!(imgs[0].dimensions.content.width, 40.0);
        }
    }

    #[test]
    fn block_img_in_table_cell_measures_tight() {
        // The right margin does not absorb the underflow, so the cell's
        // max-content width is the image's, not the available width.
        let (doc, t) = build(
            "<html><body><table><tr><td id='t'><img src='img' style='display:block'></td>\
             </tr></table></body></html>",
            "body{margin:0} td{padding:0}",
        );
        let root = layout(&doc, &t, 800.0, &DefaultMeasurer, &StubImages);
        let td = box_for(&root, find_id(&doc, "t")).unwrap();
        assert_eq!(td.dimensions.content.width, 40.0);
    }

    /// E142-M1: what is scrolled to of a clipped box goes to its clip edge; of a
    /// box with layout containment, to its border.
    #[test]
    fn clip_margin_and_containment_in_the_scrollable_overflow() {
        let width = |css: &str| {
            let (doc, t) = build(
                "<div id='s'><div id='p'><div id='c'></div></div></div>",
                &format!(
                    "body{{margin:0}} #s{{width:100px;height:100px;overflow:hidden}} \
                     #p{{width:80px;height:80px;{css}}} #c{{width:300px;height:10px}}"
                ),
            );
            let root = layout(&doc, &t, 800.0, &DefaultMeasurer, &NoImages);
            box_for(&root, find_id(&doc, "s")).unwrap().scroll_extent(&t).0
        };
        assert_eq!(width(""), 300.0);
        assert_eq!(width("overflow:clip"), 100.0);
        assert_eq!(width("overflow:clip;overflow-clip-margin:50px"), 130.0);
        assert_eq!(width("contain:paint;overflow-clip-margin:border-box 30px"), 110.0);
        assert_eq!(width("contain:layout"), 100.0);
    }

    /// E142-M2: a box is scrolled to where its transform puts it, with what is
    /// in it; not to where it would be without.
    #[test]
    fn transforms_in_the_scrollable_overflow() {
        let extent = |css: &str| {
            let (doc, t) = build(
                "<div id='s'><div id='p'><div id='c'></div></div></div>",
                &format!(
                    "body{{margin:0}} #s{{width:100px;height:100px;overflow:hidden}} \
                     #p{{width:50px;height:50px;{css}}} #c{{width:60px;height:10px}}"
                ),
            );
            let root = layout(&doc, &t, 800.0, &DefaultMeasurer, &NoImages);
            box_for(&root, find_id(&doc, "s")).unwrap().scroll_extent(&t)
        };
        assert_eq!(extent("transform:translate(200px,300px)"), (260.0, 350.0));
        let back = "position:absolute;margin-left:80px;transform:translateX(-80px)";
        assert_eq!(extent(back), (100.0, 100.0));
        assert_eq!(extent("transform-origin:0 0;transform:scale(3)"), (180.0, 150.0));
    }

    /// E207-M1: content that starts at the right or the bottom scrolls from 0 to the left or
    /// up; an axis that is only clipped does not scroll.
    #[test]
    fn scroll_ranges_go_where_the_content_does() {
        let range = |css: &str| {
            let (doc, t) = build(
                "<div id='s'><div id='c'></div></div>",
                &format!(
                    "body{{margin:0}} #s{{width:100px;height:100px;overflow:hidden;{css}}} \
                     #c{{width:300px;height:250px;flex:none}}"
                ),
            );
            let root = layout(&doc, &t, 800.0, &DefaultMeasurer, &NoImages);
            box_for(&root, find_id(&doc, "s")).unwrap().scroll_range(&t)
        };
        assert_eq!(range(""), [(0.0, 200.0), (0.0, 150.0)]);
        assert_eq!(range("direction:rtl"), [(-200.0, 0.0), (0.0, 150.0)]);
        assert_eq!(range("writing-mode:vertical-rl"), [(-200.0, 0.0), (0.0, 150.0)]);
        assert_eq!(range("display:flex;flex-direction:column-reverse"), [(0.0, 200.0), (-150.0, 0.0)]);
        assert_eq!(range("overflow:clip scroll"), [(0.0, 0.0), (0.0, 150.0)]);
    }

    /// E207-M4: the end margin and padding count from where a box is without
    /// `position: relative`, and a box before the start is not scrolled to.
    #[test]
    fn end_margins_in_the_scrollable_overflow() {
        let extent = |css: &str| {
            let (doc, t) = build(
                "<div id='s'><div id='c'></div></div>",
                &format!(
                    "body{{margin:0}} #s{{width:100px;height:100px;padding:10px 5px;overflow:hidden}} #c{{{css}}}"
                ),
            );
            let root = layout(&doc, &t, 800.0, &DefaultMeasurer, &NoImages);
            box_for(&root, find_id(&doc, "s")).unwrap().scroll_extent(&t)
        };
        let up = "width:0;height:200px;margin-bottom:50px;position:relative;top:-1000px";
        assert_eq!(extent(up), (110.0, 270.0));
        assert_eq!(extent("width:300px;height:20px;transform:translate(0,-300px)").1, 120.0);
        let above = "position:absolute;top:-1000px;width:900px;height:20px";
        assert_eq!(extent(above), (110.0, 120.0));
    }

    /// E207-M5: the columns of a table go from the right to the left in rtl.
    #[test]
    fn rtl_tables_start_at_the_right() {
        let (doc, t) = build(
            "<table id='t'><tr><td id='a'></td><td id='b' colspan=2></td></tr></table>",
            "body{margin:0} table{direction:rtl;border-spacing:0} td{padding:0;height:10px} \
             #a{width:30px} #b{width:70px}",
        );
        let root = layout(&doc, &t, 100.0, &DefaultMeasurer, &NoImages);
        let x = |id| box_for(&root, find_id(&doc, id)).unwrap().dimensions.border_box().x;
        assert_eq!(x("a") - x("b"), 70.0);
    }

    /// E142-M3: the x, y, width and height of the border boxes of `#id`.
    fn parts_of(html: &str, css: &str, id: &str) -> Vec<(f32, f32, f32, f32)> {
        let css = format!("body{{margin:0}} #m{{width:220px;columns:2;column-gap:20px}} {css}");
        let (doc, t) = build(html, &css);
        let root = layout(&doc, &t, 800.0, &DefaultMeasurer, &NoImages);
        let node = find_id(&doc, id);
        let mut parts = Vec::new();
        root.walk(&mut |b| {
            if b.style == BoxStyleRef::Node(node) && b.kind == BoxKind::BlockContainer {
                let r = b.dimensions.border_box();
                parts.push((r.x, r.y, r.width, r.height));
            }
        });
        parts
    }

    #[test]
    fn a_cut_block_has_a_rectangle_in_each_column() {
        let (doc, t) = build(
            "<div id='m'><div><div id='a'></div></div></div>",
            "body{margin:0} #m{width:220px;columns:2;column-gap:20px} #a{height:90px}",
        );
        let root = layout(&doc, &t, 800.0, &DefaultMeasurer, &NoImages);
        let (measurer, area) = (&DefaultMeasurer, Dimensions::border_box);
        let rects = Rects { doc: &doc, styled: &t, measurer, area, seen: true };
        let rects = rects.of(&root, find_id(&doc, "a"));
        let rects: Vec<_> = rects.iter().map(|r| (r.x, r.height)).collect();
        assert_eq!(rects, [(0.0, 45.0), (120.0, 45.0)]);
    }

    /// E146-M9: each list is numbered once, whatever is in it.
    #[test]
    fn a_list_is_numbered_once() {
        let numbers = |html: &str, css: &str| {
            let (doc, t) = build(html, css);
            let root = layout(&doc, &t, 800.0, &DefaultMeasurer, &NoImages);
            let mut out = Vec::new();
            root.walk(&mut |b| {
                if b.kind == BoxKind::Marker {
                    out.push(b.text.clone().unwrap_or_default());
                }
            });
            out.concat()
        };
        let html = "<ol start=4><li>a<li value=9>b<div><li>c</div><li class=n>d<li>e<ol reversed>\
            <li>f<li>g</ol><li class=s>h<li class=i>i<ul class=d><li>j</ul></ol>";
        let css = ".n{display:none} .s{counter-set:list-item 20} .i{counter-increment:list-item 5} \
            .d{list-style-type:decimal;counter-reset:list-item 6}";
        assert_eq!(numbers(html, css), "4. 9. 10. 11. 2. 1. 20. 25. 7. ");
        let before = crate::boxtree::NUMBERED.get();
        let html = format!("<ol>{}</ol>", "<li>x</li>".repeat(300));
        assert!(numbers(&html, "").ends_with("299. 300. "));
        assert_eq!(crate::boxtree::NUMBERED.get() - before, 1);
    }

    /// E146-M4
    #[test]
    fn a_box_out_of_the_flow_is_no_rectangle_of_the_inline_around_it() {
        let (doc, t) = build(
            "<p>one <span id='s'>two<b id='b'>out</b></span></p>",
            "body, p {margin:0} b{display:block;position:absolute;top:90px}",
        );
        let root = layout(&doc, &t, 800.0, &DefaultMeasurer, &NoImages);
        let (measurer, area) = (&DefaultMeasurer, Dimensions::border_box);
        let rects = Rects { doc: &doc, styled: &t, measurer, area, seen: true };
        assert_eq!(rects.of(&root, find_id(&doc, "s")).len(), 1);
        assert_eq!(rects.of(&root, find_id(&doc, "b"))[0].y, 90.0);
        // E146-M7: its own box is one.
        for css in ["position:absolute", "position:fixed", "float:left"] {
            let (doc, t) = build("<p>one <span id='s'>two</span></p>", &format!("#s{{{css}}}"));
            let root = layout(&doc, &t, 800.0, &DefaultMeasurer, &NoImages);
            let rects = Rects { doc: &doc, styled: &t, measurer, area, seen: true };
            let found = rects.of(&root, find_id(&doc, "s"));
            assert!(found.len() == 1 && found[0].width > 0.0, "{css}: {found:?}");
        }
    }

    #[test]
    fn a_block_is_cut_between_columns() {
        let html = "<div id='m'><div id='a'></div><div id='b'></div></div>";
        let css = "#a{height:90px;border:5px solid} #b{height:50px;margin-top:10px}";
        // 100 + 10 + 50: two columns of 80; the border is only at the ends.
        assert_eq!(parts_of(html, css, "a"), [(0.0, 0.0, 100.0, 80.0), (120.0, 0.0, 100.0, 20.0)]);
        assert_eq!(parts_of(html, css, "b"), [(120.0, 30.0, 100.0, 50.0)]);
        // The margin at the top of a column is dropped.
        let css = "#a{height:60px} #b{height:60px;margin-top:30px}";
        assert_eq!(parts_of(html, css, "b"), [(120.0, 0.0, 100.0, 60.0)]);
        // `break-inside: avoid` and `break-before: column`.
        let css = "#a{height:20px} #b{height:80px;break-inside:avoid}";
        assert_eq!(parts_of(html, css, "b"), [(120.0, 0.0, 100.0, 80.0)]);
        let css = "#m{height:200px} #a{height:20px} #b{height:20px;break-before:column}";
        assert_eq!(parts_of(html, css, "b"), [(120.0, 0.0, 100.0, 20.0)]);
        // A gap of 0 is not the `normal` one.
        let css = "#m{column-gap:0} #a{height:20px} #b{height:20px}";
        assert_eq!(parts_of(html, css, "b"), [(110.0, 0.0, 110.0, 20.0)]);
    }

    #[test]
    fn lines_go_from_column_to_column() {
        let html = "<div id='m'>a<br>b<br>c<br>d<br>e</div>";
        let xs = |css: &str| {
            let css = format!("body{{margin:0}} #m{{width:220px;line-height:20px;{css}}}");
            let (doc, t) = build(html, &css);
            let root = layout(&doc, &t, 800.0, &DefaultMeasurer, &NoImages);
            let m = box_for(&root, find_id(&doc, "m")).unwrap();
            let at = |l: &LayoutBox| (l.dimensions.content.x, l.dimensions.content.y);
            let at: Vec<_> = m.children.iter().map(at).collect();
            (at, m.dimensions.content.height)
        };
        let (a, h) = xs("columns:2;column-gap:20px");
        assert_eq!((a[2], a[3], a[4], h), ((0.0, 40.0), (120.0, 0.0), (120.0, 20.0), 60.0));
        // Two lines at least on each side of a break, unless `widows` says one.
        let css = "columns:2;column-gap:20px;column-fill:auto;height:80px";
        assert_eq!(xs(css).0[3], (120.0, 0.0));
        assert_eq!(xs(&format!("{css};widows:1")).0[3], (0.0, 60.0));
    }

    #[test]
    fn a_spanner_in_a_block_divides_the_columns() {
        let html = "<div id='m'><p><i id='a'></i><i id='s'></i><i id='b'></i></p></div>";
        let css = "p{margin:0} i{display:block;height:40px} #s{height:30px;column-span:all}";
        assert_eq!(parts_of(html, css, "a"), [(0.0, 0.0, 100.0, 20.0), (120.0, 0.0, 100.0, 20.0)]);
        assert_eq!(parts_of(html, css, "s"), [(0.0, 20.0, 220.0, 30.0)]);
        let below = [(0.0, 50.0, 100.0, 20.0), (120.0, 50.0, 100.0, 20.0)];
        assert_eq!(parts_of(html, css, "b"), below);
        assert_eq!(parts_of(html, css, "m")[0].3, 70.0);
    }

    /// A box as wide as its word holds it, also where its padding makes the width
    /// round: `overflow-wrap: break-word` put the last letter on a line of its own.
    #[test]
    fn a_word_fits_in_a_box_of_its_width() {
        for wrap in ["overflow-wrap:break-word", "word-break:break-all"] {
            let link = |i: usize| {
                let pad = i as f32 * 0.137;
                format!("<p><a style='padding:0 {pad}px;margin-left:{pad}px'>Install</a></p>")
            };
            let html: String = (0..200).map(link).collect();
            let css = format!("a{{display:inline-block;letter-spacing:.2px;{wrap}}}");
            assert_eq!(text_lines(&html, &css).len(), 200, "{wrap}");
        }
    }

    /// E151-M1: thirds and columns of the whole width fit in it whatever it rounds to.
    #[test]
    fn parts_of_a_whole_fit_in_it() {
        let items = "<i></i><i></i><i></i>";
        let tops = |html: &str, css: &str| {
            let css = format!("body{{margin:0}} i{{display:block;height:9px}} {css}");
            let (doc, t) = build(html, &css);
            let root = layout(&doc, &t, 800.0, &DefaultMeasurer, &NoImages);
            let mut rows = std::collections::HashSet::new();
            root.walk(&mut |b| {
                if b.style(&t).is_some_and(|s| s.height == starfish_style::Length::Px(9.0)) {
                    rows.insert(b.dimensions.content.y.to_bits());
                }
            });
            rows.len()
        };
        let widths = (0..150).map(|i| 100.0 + i as f32 * 1.37);
        let html: String =
            widths.map(|w| format!("<div style='width:{w}px'>{items}</div>")).collect();
        for (gap, each) in [
            (10, "calc((100% - 20px) / 3)"),
            (10, "minmax(calc((100% - 20px) / 3), 1fr)"),
            (0, "calc(100% / 3)"),
        ] {
            let columns = format!("grid-template-columns:repeat(auto-fill,{each})");
            let css = format!("div{{display:grid;gap:{gap}px;{columns}}}");
            assert_eq!(tops(&html, &css), 150, "{each}");
        }
        for i in 0..150 {
            let w = 9.0 + i as f32 * 0.137;
            assert_eq!(crate::multicol::resolve_columns(3.0 * w, 0.0, None, Some(w)).0, 3);
        }
        let wide = format!("<div style='width:300001.37px'>{items}{items}<i></i></div>");
        for css in ["i{float:left}", "div{display:flex;flex-wrap:wrap}"] {
            assert_eq!(tops(&wide, &format!("i{{width:calc(100% / 7)}} {css}")), 1, "{css}");
        }
    }

    /// E151-M1: the pieces of a long word have the room of the lines they are on.
    #[test]
    fn a_long_word_fills_each_line() {
        let pieces = |css: &str, before: &str| {
            let html = format!("<div>{before}<b>aaaaaaaaaaaaaaaaaaaa</b></div>");
            let css = format!(
                "body{{margin:0}} u{{float:left;width:30px;height:10px}}\
                 div{{width:50px;font-size:10px;line-height:20px;{css}}}"
            );
            let (doc, t) = build(&html, &css);
            let root = layout(&doc, &t, 800.0, &DefaultMeasurer, &NoImages);
            let mut out = Vec::new();
            root.walk(&mut |b| {
                if b.kind == BoxKind::TextRun {
                    out.push(b.text().unwrap().len());
                }
            });
            out
        };
        for wrap in ["overflow-wrap:break-word;", "word-break:break-all;"] {
            assert_eq!(pieces(&format!("{wrap}text-indent:30px"), ""), [4, 10, 6], "{wrap}");
            assert_eq!(pieces(&format!("{wrap}text-indent:-30px"), ""), [16, 4], "{wrap}");
            assert_eq!(pieces(wrap, "<u></u>"), [4, 10, 6], "{wrap}");
        }
    }

    /// The width a float `#a` is shrunk to (a character is 5px).
    fn shrunk(html: &str, css: &str) -> f32 {
        let css = format!("div{{width:300000px;font-size:10px}} #a{{float:left}} {css}");
        let (doc, t) = build(&format!("<div>{html}</div>"), &css);
        let root = layout(&doc, &t, 800.0, &DefaultMeasurer, &NoImages);
        box_for(&root, find_id(&doc, "a")).unwrap().dimensions.content.width
    }

    /// E151-M1: margins and paddings past the width of the probe.
    #[test]
    fn a_shrunk_box_far_off_holds_its_line() {
        for css in ["", "a{margin-left:100000px}", "a{padding-left:150000px}"] {
            assert_eq!(shrunk("<a id=a>ab cd</a>", css), 25.0, "{css}");
        }
    }

    /// E151-M7: the first line with its `text-indent`.
    #[test]
    fn a_shrunk_box_holds_its_indent() {
        for (indent, width) in [("20px", 45.0), ("-10px", 15.0), ("-99px", 0.0), ("10%", 25.0)] {
            let css = format!("a{{text-indent:{indent}}}");
            assert_eq!(shrunk("<a id=a>ab cd</a>", &css), width, "{indent}");
        }
    }

    /// E151-M17: a block in it with its `min-width` and `max-width`.
    #[test]
    fn a_shrunk_box_holds_the_limits_of_a_block() {
        for (css, width) in [
            ("", 50.0),
            ("b{min-width:90px}", 100.0),
            ("b{min-width:90px;box-sizing:border-box}", 90.0),
            ("b{max-width:30px}", 40.0),
            ("b{max-width:30px;display:inline-block}", 40.0),
            ("b{max-width:30px} p{display:flex;flex-direction:column;align-items:center}", 40.0),
        ] {
            let css = format!("b{{display:block;padding:5px}} {css}");
            assert_eq!(shrunk("<p id=a><b>ab cd ef</b></p>", &css), width, "{css}");
        }
    }

    /// E151-M2: an item that starts with `<details>` has its number beside the
    /// triangle; a number of the `<summary>` is that of the item.
    #[test]
    fn an_item_that_starts_with_details_has_a_number() {
        let markers = |css: &str| {
            let html = "<ol><li><details><summary>a</summary></details>\
                        <li><details><summary>b</summary></details></ol>";
            let (doc, t) = build(html, css);
            let root = layout(&doc, &t, 400.0, &FixedMeasurer { per: 10.0 }, &NoImages);
            let mut found = Vec::new();
            root.walk(&mut |b| {
                if b.kind == BoxKind::Marker {
                    found.extend(b.text().map(str::to_string));
                }
            });
            found
        };
        assert_eq!(markers(""), ["1. ", "\u{25B8} ", "2. ", "\u{25B8} "]);
        let numbers = markers("summary{list-style:decimal inside}");
        assert_eq!(numbers, ["1. ", "1. ", "2. ", "2. "]);
        // A block without a line before it does not take the marker.
        let html = "<ul><li><div id=a><i></i><div></div></div><p id=b>x</p>\
                    <li id=c><div></div></ul>";
        let css = "p{margin:0;line-height:20px} div{line-height:20px}";
        assert_eq!(heights(html, css, ["a", "b", "c"]), [0.0, 20.0, 20.0]);
    }

    /// The heights of the elements `ids`.
    fn heights<const N: usize>(html: &str, css: &str, ids: [&str; N]) -> [f32; N] {
        let (doc, t) = build(html, css);
        let root = layout(&doc, &t, 400.0, &DefaultMeasurer, &NoImages);
        let of = |id| box_for(&root, find_id(&doc, id)).unwrap().dimensions.border_box();
        ids.map(|id| of(id).height)
    }

    /// E151-M8: a button with an icon alone stands on the line with its content's
    /// bottom, and an `<svg>` in a flex box shrinks.
    #[test]
    fn icons_in_buttons_and_flex_boxes() {
        let html = "<div id=d><button id=b><i></i></button></div>";
        let css = "div{font-size:10px;line-height:10px} button{border:0;padding:8px}\
                   i{display:block;height:32px} p{display:flex;width:12px} svg{overflow:clip}";
        assert_eq!(heights(html, css, ["d", "b"]), [48.0, 48.0]);
        let (doc, t) = build("<p><svg id=s width=16 height=16></svg></p>", css);
        let root = layout(&doc, &t, 400.0, &DefaultMeasurer, &NoImages);
        let svg = box_for(&root, find_id(&doc, "s")).unwrap();
        assert_eq!(svg.dimensions.content.width, 12.0);
        let html = "<b id=a><span><svg width=16 height=16></svg></span></b>";
        assert_eq!(shrunk(html, "span{display:flex} #a{width:min-content}"), 16.0);
    }

    /// E151-M14: a clearfix (`display: table`) is below floats that fill the row.
    #[test]
    fn a_table_that_clears_is_below_full_width_floats() {
        let html = "<div id=a><i></i><b></b><u></u></div>";
        let css = "div{width:150px} i,b{float:left} i{width:100px;height:200px}\
                   b{width:50px;height:100px} u{display:table;clear:both}";
        assert_eq!(heights(html, css, ["a"]), [200.0]);
    }

    /// E151-M15: without a doctype, boxes with no text of their own on a line take no
    /// room there: small text or an image alone is as high as it is.
    #[test]
    fn lines_without_a_doctype_hold_what_is_on_them() {
        let canvas = "<canvas width=9 height=9></canvas>";
        let html = format!(
            "<div id=a><b><small>x</small></b></div><div id=b>{canvas}</div>\
             <div id=c>x<br><small>x</small></div><div id=d><br></div><div id=e>{canvas}<br></div>\
             <div id=f>{canvas} {canvas}</div><div id=g>{canvas}<a> {canvas}</a></div>\
             <ul><li id=h>{canvas}</ul><div id=i>{canvas} </div>"
        );
        let css = "body{font-size:20px;line-height:30px} small{font-size:10px} b{font-weight:400}\
                   a{line-height:50px}";
        let ids = ["a", "b", "c", "d", "e"];
        assert_eq!(heights(&html, css, ids), [30.0, 9.0, 60.0, 30.0, 30.0]);
        // A space between them is text, of the box it is in; a list item has a strut.
        assert_eq!(heights(&html, css, ["f", "g", "h", "i"]), [30.0, 50.0, 30.0, 9.0]);
        let standard = heights(&format!("<!DOCTYPE html>{html}"), css, ids);
        assert!(standard[0] > 30.0 && standard[1] > 29.0 && standard[2] > 60.0, "{standard:?}");
    }

    /// E151-M18: a fieldset in a grid or flex container is as high as its legend and
    /// content, and so is the container.
    #[test]
    fn a_fieldset_in_a_container_has_room_for_its_legend() {
        let html = "<div id=a><fieldset id=f><legend>x</legend><p>y</p></fieldset></div>";
        for css in ["display:grid", "display:flex", "display:flex;flex-direction:column"] {
            let css = format!(
                "div{{{css};line-height:20px}} fieldset,legend,p{{margin:0;padding:0;border:0}}"
            );
            assert_eq!(heights(html, &css, ["a", "f"]), [40.0, 40.0], "{css}");
        }
    }

    /// E142-M3: the search for the height of the columns ends also where a step is
    /// less than such a number can show, and columns in columns in columns are not
    /// laid out many times for each level.
    #[test]
    fn huge_and_deep_columns_end() {
        let css = "#a{height:12345678901234px} #b{height:12345678901234px}";
        assert_eq!(parts_of("<div id='m'><p id='a'></p><p id='b'></p></div>", css, "b").len(), 1);
        let deep = format!("{}x{}", "<div class='c'>".repeat(40), "</div>".repeat(40));
        assert_eq!(text_lines(&deep, ".c{columns:2}").len(), 1);
        let ones = format!("{}{}", "<div class='o'>".repeat(40), "</div>".repeat(40));
        let ones = format!("<div class='c'>{}</div>", ones.replacen("</div>", "x</div>", 1));
        assert_eq!(text_lines(&ones, ".c{columns:2} .o{columns:1}").len(), 1);
        // A box of one column is no real level: the same with and without some.
        let lines = |around: usize| {
            let (open, close) = ("<div class='o'>".repeat(around), "</div>".repeat(around));
            let text = "a<br>b<br>c<br>d<br>e<br>f<br>g";
            let html = format!("<div class='h c'>{open}<div class='c'>{text}</div>{close}</div>");
            text_lines(&html, ".c{columns:2} .o{columns:1} .h{height:40px;column-fill:auto}")
        };
        assert_eq!(lines(0), lines(2));
    }

    /// E142-M5: what is contained counts for no size, `inline-size` for no width;
    /// a table keeps the size of its content.
    #[test]
    fn size_containment_of_width_and_height() {
        let size = |css: &str| {
            let (doc, t) = build(
                "<div id='p'><div id='c'></div></div>",
                &format!("body{{margin:0}} #p{{float:left;{css}}} #c{{width:70px;height:30px}}"),
            );
            let root = layout(&doc, &t, 800.0, &DefaultMeasurer, &NoImages);
            let c = box_for(&root, find_id(&doc, "p")).unwrap().dimensions.content;
            (c.width, c.height)
        };
        assert_eq!(size(""), (70.0, 30.0));
        assert_eq!(size("contain:size"), (0.0, 0.0));
        assert_eq!(size("contain:size;min-width:5px;min-height:20px"), (5.0, 20.0));
        // E215-M4
        assert_eq!(size("contain:size;contain-intrinsic-size:auto 9px 8px"), (9.0, 8.0));
        assert_eq!(size("contain:inline-size;contain-intrinsic-size:9px 8px"), (9.0, 30.0));
        assert_eq!(size("contain-intrinsic-size:9px"), (70.0, 30.0));
        assert_eq!(size("display:grid;contain:size;contain-intrinsic-height:9px;min-height:12px"), (0.0, 12.0));
        assert_eq!(size("contain:inline-size"), (0.0, 30.0));
        assert_eq!(size("container-type:inline-size"), (0.0, 30.0));
        assert_eq!(size("contain:size;display:table"), (70.0, 30.0));
        // The inline axis of a vertical writing mode is the height.
        assert_eq!(size("contain:inline-size;writing-mode:vertical-rl"), (70.0, 0.0));
    }

    /// E142-M3: where the lines with text of a page are.
    fn text_lines(html: &str, css: &str) -> Vec<(f32, f32)> {
        let css = format!("body,p{{margin:0}} *{{font-size:10px;line-height:20px}} {css}");
        let (doc, t) = build(html, &css);
        let root = layout(&doc, &t, 800.0, &DefaultMeasurer, &NoImages);
        let mut at = Vec::new();
        root.walk(&mut |b| {
            if b.kind == BoxKind::TextRun && b.text().is_some_and(|t| !t.trim().is_empty()) {
                at.push((b.dimensions.content.x, b.dimensions.content.y));
            }
        });
        at
    }

    /// A multi-column box in a column fills it row by row: no overflow column of
    /// one row is under what goes on in the next column around it.
    #[test]
    fn nested_columns_go_on_in_rows() {
        let distinct = |mut at: Vec<(f32, f32)>| {
            let n = at.len();
            at.sort_by(|a, b| a.partial_cmp(b).unwrap());
            at.dedup();
            (n, at.len())
        };
        // Fuzzer seed 758: the inner columns overflowed to where they went on.
        let nest = |s: &str| format!("<div id='o'><div id='m'><div id='i'>{s}</div></div></div>");
        let html = &nest("<p>a<br>b<br>c<br>d<br>e<br>f<br>g</p>");
        let css = "#o{width:500px;columns:2;column-gap:0;column-fill:auto;height:50px} \
                   #m{columns:2;column-gap:0} #i{columns:2;column-gap:0;height:64px} \
                   p{orphans:1;widows:1}";
        assert_eq!(distinct(text_lines(html, css)), (7, 7));
        // Seed 88, with columns that have a width (at 0px, two of them can meet).
        let html = &nest("<ul><li>a<br>b</li><li>c</li></ul>");
        let css = "#o{width:500px;columns:3;column-gap:20px;column-fill:auto;height:47px} \
                   #m,#i{columns:2;column-gap:4px} #i{height:39px}";
        let (n, places) = distinct(text_lines(html, css));
        assert_eq!(n, places);
        // The rows: two columns to the end of the outer one, then two in the next.
        let html = "<div id='o'><div id='i'>a<br>b<br>c<br>d<br>e<br>f</div></div>";
        let css = "#o{width:400px;columns:2;column-gap:0;column-fill:auto;height:40px} \
                   #i{columns:2;column-gap:0;orphans:1;widows:1}";
        let at = [(0.0, 0.0), (0.0, 20.0), (100.0, 0.0), (100.0, 20.0), (200.0, 0.0), (300.0, 0.0)];
        let found = text_lines(html, css);
        let found: Vec<_> = found.iter().map(|p| (p.0, (p.1 - found[0].1).round())).collect();
        assert_eq!(found, at);
    }

    /// The work to cut content into columns grows as the content does, not with its
    /// square: a column is looked for only near where it ends.
    #[test]
    fn cutting_columns_is_linear_work() {
        let looks = |item: &str, n: usize, outer: &str, css: &str| {
            let html = format!("<div id='o'>{outer}{}</div></div>", item.repeat(n));
            crate::cache::COLUMN_LOOKS.with(|c| c.set(0));
            text_lines(&html, css);
            crate::cache::COLUMN_LOOKS.with(|c| c.get())
        };
        let full = "#o{columns:3;column-fill:auto;height:100px}";
        let nest = "#o{columns:2;height:100px} #i{columns:2}";
        for (item, outer, css) in [
            ("a<br>", "<div>", full),
            ("<p>a</p>", "<div>", full),
            // Something above what comes before it, at the top.
            ("<p>a</p>", "<p>a</p><p style='margin-top:-15px'>b</p><div>", full),
            // No break is good, so each search goes back to the first.
            ("<p>a</p>", "<div>", "#o{columns:3} p{break-after:avoid}"),
            ("a<br>", "<p>b</p><div id='i'>", nest),
            ("<p>a</p>", "<p>b</p><div id='i'>", nest),
        ] {
            let (few, many) = (looks(item, 200, outer, css), looks(item, 800, outer, css));
            assert!(few > 0 && many < 6 * few, "{few} {many}: {item} {css}");
        }
    }

    /// A line that sticks out of a box is in one column also where a box around
    /// that hides what is outside.
    #[test]
    fn columns_hold_the_lines_in_a_box_that_clips() {
        let html = "<div id='m'><div id='c'><p>a<br>b<br>c<br>d<br>e</p></div>\
                    <div id='h'></div></div>";
        let css = "#m{columns:2} #c{padding:6px;overflow:clip} #h{height:69px} \
                   p{margin:0;height:99px;line-height:20px}";
        // (The search for the height stops just before the 106px of padding and lines.)
        let height = border_boxes(html, css, &["m"])[0].3;
        assert!((105.9..106.1).contains(&height), "{height}");
    }

    /// Fuzzer seed 251: a line that sticks out of a box with a height is as far
    /// from what comes after the box in columns as in one column of their width.
    #[test]
    fn overflowing_lines_meet_in_columns_as_in_one() {
        let html = "<div id='m'><div id='h'>a<br>b<br>c<br>d</div><p>e</p></div>";
        let css = "#h{height:20px;margin-bottom:40px;orphans:1;widows:1} #m{width:100px}";
        let one = text_lines(html, css);
        assert_eq!(one[3], one[4]);
        let columns = "width:200px;columns:2;column-gap:0;column-fill:auto;height:40px";
        let css = format!("{css} #m{{{columns}}}");
        let two = text_lines(html, &css);
        assert_eq!(two[3], two[4]);
        assert_eq!(two[3].0, 100.0);
    }

    /// E141: the border boxes of the elements `ids` in a page 200 wide.
    fn border_boxes(body: &str, css: &str, ids: &[&str]) -> Vec<(f32, f32, f32, f32)> {
        let css = format!("body{{margin:0}} {css}");
        let (doc, t) = build(&format!("<html><body>{body}</body></html>"), &css);
        let root = layout(&doc, &t, 200.0, &DefaultMeasurer, &StubImages);
        let rect = |id: &&str| {
            let r = box_for(&root, find_id(&doc, id)).unwrap().dimensions.border_box();
            (r.x, r.y, r.width, r.height)
        };
        ids.iter().map(rect).collect()
    }

    #[test]
    fn logical_floats_follow_the_containing_block() {
        // E141-M1: not the direction of the float itself.
        let html = "<div dir=x><div id=a></div><div id=b></div><div id=c></div></div>";
        let css = "[dir]{direction:rtl} #a,#b,#c{direction:ltr;width:20px;height:10px} \
                   #a{float:inline-start} #b{float:inline-end} #c{clear:inline-end}";
        let boxes = border_boxes(html, css, &["a", "b", "c"]);
        assert_eq!((boxes[0].0, boxes[1].0, boxes[2].1), (180.0, 0.0, 10.0));
    }

    #[test]
    fn relative_float_is_moved_after_it_is_placed() {
        // E141-M1: the next float is where it would be without the move.
        let html = "<div id=a></div><div id=b></div>";
        let css = "div{float:left;width:20px;height:10px} #a{position:relative;left:3px;top:-4px}";
        let boxes = border_boxes(html, css, &["a", "b"]);
        assert_eq!(boxes, [(3.0, -4.0, 20.0, 10.0), (20.0, 0.0, 20.0, 10.0)]);
    }

    #[test]
    fn flex_percentages_are_of_what_they_should_be() {
        // E141-M2: a gap, of the container's own width; an item's percentage
        // minimum in a probe, of nothing (a table here); `flex: 1` in a column
        // without a height, the content's height; what is in an item, of its
        // used height.
        let html = "<div class=f style='width:100px;column-gap:10%'><p id=a></p><p id=b></p></div>\
                    <div class=f style='width:100px'>\
                    <p id=t style='display:table;min-width:50%'></p></div>\
                    <div class='f c'><p id=c style='flex:1;min-height:0'><b></b></p></div>\
                    <div class='f c'><p style='flex-basis:30px;height:60px'><b id=d></b></p></div>\
                    <div class=f><p><i id=e></i></p><p style='height:40px'></p></div>";
        let css = ".f{display:flex} .c{flex-direction:column} p{margin:0;width:10px} \
                   b{display:block;height:100%} #c b{height:8px} \
                   i{display:block;position:relative;top:50%}";
        let boxes = border_boxes(html, css, &["a", "b", "t", "c", "d", "e"]);
        assert_eq!((boxes[0].0, boxes[1].0), (0.0, 20.0));
        assert_eq!((boxes[2].2, boxes[3].3, boxes[4].3), (50.0, 8.0, 30.0));
        assert_eq!(boxes[5].1, boxes[4].1 + 30.0 + 20.0);
    }

    #[test]
    fn form_control_with_a_percentage_width_shrinks() {
        // E141-M2: its automatic minimum is its content's size.
        let html = "<div><input type=checkbox id=a><p id=b></p></div>";
        let css = "div{display:flex;width:100px} input,p{margin:0;width:100%}";
        let boxes = border_boxes(html, css, &["a", "b"]);
        assert_eq!((boxes[0].2, boxes[1].2), (50.0, 50.0));
    }

    #[test]
    fn subgrid_items_size_the_tracks_of_the_grid() {
        // E141-M3: `a` the first column and the second row of the grid, with
        // the padding of the subgrid around it; `b` starts at the line `x`.
        let html = "<div id=g><div id=s><p id=a></p><p id=b></p></div><p id=c></p></div>";
        let css = "#g{display:inline-grid} p{margin:0} #c{grid-area:1/1;height:7px} \
                   #s{display:grid;grid:subgrid/subgrid [] repeat(auto-fill,[x]);padding:5px;\
                      grid-area:1/1/span 2/span 2;column-gap:10px} \
                   #a{width:30px;height:20px;grid-row:2} #b{width:15px;height:9px;grid-area:1/x}";
        let boxes = border_boxes(html, css, &["g", "s", "a", "b"]);
        assert_eq!(boxes[0], (0.0, 0.0, 65.0, 39.0));
        assert_eq!(boxes[1], boxes[0]);
        assert_eq!(boxes[2], (5.0, 14.0, 30.0, 20.0));
        assert_eq!(boxes[3], (45.0, 5.0, 15.0, 9.0));
    }

    #[test]
    fn grid_with_direction_rtl_starts_at_the_right() {
        // E141-M4: its columns, its items in them, and where an abs child is
        // that has no insets; one with lines is in the area they name.
        let html = "<div id=g><p id=a></p><p id=b></p><p id=c></p><p id=d></p></div>";
        let css = "#g{display:grid;direction:rtl;grid:30px/50px 20px;position:relative} \
                   p{margin:0;width:10px;height:10px} #c,#d{position:absolute} \
                   #d{grid-column:2/3;left:0;align-self:last baseline}";
        let boxes = border_boxes(html, css, &["a", "b", "c", "d"]);
        let at: Vec<_> = boxes.iter().map(|b| (b.0, b.1)).collect();
        assert_eq!(at, [(190.0, 0.0), (140.0, 0.0), (190.0, 0.0), (130.0, 20.0)]);
    }

    #[test]
    fn each_ruby_base_has_its_annotation() {
        // E141-M5: above it, by its place; a float in one is beside the ruby.
        let html = "<ruby>A<rt id=a>x</rt>B<rt id=b>y</rt></ruby> \
                    <ruby><rb>C</rb><rb>D</rb><rtc><rt id=c>u</rt><rt id=d>v</rt></rtc></ruby> \
                    <ruby>E<rtc><i id=f></i>w</rtc></ruby>";
        let css = "i{float:right;width:9px;height:9px}";
        let boxes = border_boxes(html, css, &["a", "b", "c", "d", "f"]);
        assert!(boxes[0].0 < boxes[1].0 && boxes[1].0 < boxes[2].0 && boxes[2].0 < boxes[3].0);
        assert!(boxes[..4].iter().all(|b| b.1 == boxes[0].1 && b.3 > 0.0));
        assert_eq!(boxes[4].0, 191.0);
    }

    #[test]
    fn a_vertical_box_is_as_high_as_its_lines() {
        // E141-M6: and its vertical children as high as it is; the first line of
        // `vertical-rl` is at the right of the box, not of the page.
        let html = "<div id=v><p id=a><img src=img><img src=img></p><p id=b></p></div>";
        let css = "#v{writing-mode:vertical-rl} p{margin:0;line-height:10px} #b{width:5px}";
        let boxes = border_boxes(html, css, &["v", "a", "b"]);
        assert_eq!(boxes[0], (0.0, 0.0, 45.0, 40.0)); // (an image is 40 × 20)
        assert_eq!(boxes[1], (5.0, 0.0, 40.0, 40.0));
        assert_eq!(boxes[2], (0.0, 0.0, 5.0, 40.0));
    }

    #[test]
    fn a_flex_row_runs_down_in_a_vertical_writing_mode() {
        // E141-M6: its lines from the right in `vertical-rl`; it is as wide as
        // they need.
        let html = "<div id=f><p id=a></p><p id=b></p><p id=c></p></div>";
        let css = "#f{writing-mode:vertical-rl;display:flex;flex-wrap:wrap;height:50px;\
                      row-gap:3px;column-gap:4px} \
                   p{margin:0;width:10px;height:20px} #b{flex-grow:1}";
        let boxes = border_boxes(html, css, &["f", "a", "b", "c"]);
        assert_eq!(boxes[0], (0.0, 0.0, 23.0, 50.0));
        assert_eq!(boxes[1], (13.0, 0.0, 10.0, 20.0));
        assert_eq!(boxes[2], (13.0, 24.0, 10.0, 26.0));
        assert_eq!(boxes[3], (0.0, 0.0, 10.0, 20.0));
    }

    #[test]
    fn containers_measure_their_items_as_they_are() {
        // E141-M7: an image stretched in a probe is not as wide as the probe; an
        // item over a flexible and a fixed column has no automatic minimum;
        // white space alone is no item, preserved or not.
        let html = "<div id=a><img src=img></div><div id=b><p></p></div>\
                    <pre id=c> \n<p></p>\t</pre>";
        let css = "#a{display:inline-flex;flex-direction:column} \
                   #b{display:grid;grid-template-columns:1fr 30px;width:min-content} \
                   #b p{grid-column:1/3} #c{display:grid} p{width:90px;height:5px;margin:0} \
                   pre{margin:0}";
        let boxes = border_boxes(html, css, &["a", "b", "c"]);
        assert_eq!((boxes[0].2, boxes[1].2, boxes[2].3), (40.0, 30.0, 5.0));
    }

    #[test]
    fn flex_items_go_to_the_sides_that_are_named() {
        // E206-M1: `start` and `left` are not turned by `row-reverse`, `flex-start` is;
        // `safe` shows the start of what does not fit.
        let at = |css: &str| {
            let css = format!("#f{{display:flex;width:100px;height:50px}} p{{margin:0;width:20px;height:10px;flex:none}} {css}");
            let b = border_boxes("<div id=f><p id=a></p></div>", &css, &["a"])[0];
            (b.0, b.1)
        };
        assert_eq!(at("#f{flex-direction:row-reverse}"), (80.0, 0.0));
        assert_eq!(at("#f{flex-direction:row-reverse;justify-content:start}"), (0.0, 0.0));
        assert_eq!(at("#f{direction:rtl;justify-content:left}"), (0.0, 0.0));
        assert_eq!(at("#f{direction:rtl;justify-content:start}"), (80.0, 0.0));
        assert_eq!(at("#f{flex-wrap:wrap-reverse;align-items:start;align-content:flex-end}"), (0.0, 0.0));
        assert_eq!(at("#f{justify-content:center} #a{width:140px}"), (-20.0, 0.0));
        assert_eq!(at("#f{justify-content:safe center} #a{width:140px}"), (0.0, 0.0));
        assert_eq!(at("#f{position:relative;flex-direction:row-reverse;justify-content:start} #a{position:absolute}"), (0.0, 0.0));
        assert_eq!(at("#f{position:relative;flex-direction:row-reverse} #a{position:absolute}"), (80.0, 0.0));
    }

    #[test]
    fn flex_items_share_their_last_baseline_or_that_of_a_column() {
        // E206-M2: images are 40 × 20, on a line each.
        let html = "<div id=f><p id=a><img src=img></p><p id=b><img src=img><br><img src=img></p></div>";
        let css = "#f{display:flex;height:200px;line-height:0} p{margin:0} ";
        let at = |more: &str| {
            let b = border_boxes(html, &format!("{css}{more}"), &["a", "b"]);
            ((b[0].0, b[0].1), (b[1].0, b[1].1))
        };
        assert_eq!(at("#f{align-items:baseline}"), ((0.0, 0.0), (40.0, 0.0)));
        assert_eq!(at("#f{align-items:last baseline}"), ((0.0, 180.0), (40.0, 160.0)));
        // Side by side in a column, by the left or by the lines that go down.
        let css = "#f{flex-direction:column;align-items:baseline} #b{margin-left:7px}";
        assert_eq!(at(css), ((7.0, 0.0), (7.0, 20.0)));
        // An `auto` margin comes first.
        assert_eq!(at("#f{align-items:last baseline} #a{margin-bottom:auto}").0, (0.0, 0.0));
    }

    #[test]
    fn a_collapsed_flex_item_leaves_its_cross_size() {
        // E206-M4: and the others flex as if it was not there.
        let html = "<div id=f><p id=a></p><p id=b></p></div>";
        let css = "#f{display:flex;width:100px} p{margin:0;flex:1} #a{height:40px;visibility:collapse}";
        let boxes = border_boxes(html, css, &["f", "a", "b"]);
        assert_eq!(boxes[0].3, 40.0);
        assert_eq!((boxes[1].2, boxes[1].3), (0.0, 0.0));
        assert_eq!(boxes[2], (0.0, 0.0, 100.0, 40.0));
        let css = "#f{display:flex;float:left} p{margin:0;width:20px} #a{height:40px;visibility:collapse}";
        let boxes = border_boxes(html, css, &["f"]);
        assert_eq!((boxes[0].2, boxes[0].3), (20.0, 40.0));
    }

    #[test]
    fn flex_items_are_as_wide_as_they_need() {
        // E206-M3: an image has its ratio at the height it was flexed to.
        let html = "<div id=f><img id=a src=img></div>";
        let css = "#f{display:flex;flex-direction:column;align-items:flex-start;height:100px} #a{flex-grow:1}";
        assert_eq!(border_boxes(html, css, &["a"])[0], (0.0, 0.0, 200.0, 100.0));
        // E206-M5: a field that asks for 100% makes room for what is beside it.
        let html = "<div id=f><p id=a></p><input id=b></div>";
        let css = "#f{display:flex;width:300px} p{margin:0;flex:0 0 250px} #b{width:100%;border:0;padding:0}";
        assert_eq!(border_boxes(html, css, &["b"])[0].2, 50.0);
        // A flex basis counts for the width of the container; so do the lines of a column.
        let html = "<div id=f><p id=a></p><p id=b></p></div>";
        let css = "#f{display:flex;float:left;column-gap:5px} p{margin:0;flex:0 0 30px;height:9px}";
        assert_eq!(border_boxes(html, css, &["f"])[0].2, 65.0);
        let css = "#f{display:flex;flex-flow:column wrap;float:left;height:20px} p{margin:0;width:30px;height:15px}";
        assert_eq!(border_boxes(html, css, &["f"])[0].2, 60.0);
    }

    #[test]
    fn an_override_turns_letters_with_their_marks() {
        // E208-M3: from left to right; what is shaped from right to left is turned before.
        let doc = parse("<p>ab\u{5d0}\u{5b0}\u{5d1}c</p>");
        let styled = style_tree(&doc, &[parse_stylesheet("p{unicode-bidi:bidi-override}")]);
        let root = layout_default(&doc, &styled, 200.0);
        let mut out = Vec::new();
        texts(&root, &mut out);
        assert_eq!(out, ["ab", "\u{5d1}\u{5d0}\u{5b0}", "c"]);
    }

    #[test]
    fn a_box_is_laid_out_the_way_its_lines_go() {
        // E208-M2: a float where the lines start, one block after it, margins between that
        // collapse; the box is 100 × 50 at the left of a page of 200.
        let html = "<div id=v><p id=a></p><i id=f></i><p id=b></p></div>";
        let at = |mode: &str, dir: &str| {
            let css = format!(
                "#v{{writing-mode:{mode};direction:{dir};width:100px;height:50px;display:flow-root}} \
                 p{{margin:0;margin-block:0 8px;block-size:10px}} #b{{margin-block-start:5px}} \
                 i{{float:inline-start;inline-size:12px;block-size:6px}}"
            );
            border_boxes(html, &css, &["a", "f", "b"])
        };
        let right = [(90.0, 0.0, 10.0, 50.0), (76.0, 0.0, 6.0, 12.0), (72.0, 0.0, 10.0, 50.0)];
        let left = [(0.0, 0.0, 10.0, 50.0), (18.0, 0.0, 6.0, 12.0), (18.0, 0.0, 10.0, 50.0)];
        let float = |mut boxes: [(f32, f32, f32, f32); 3], y: f32| {
            boxes[1].1 = y;
            boxes
        };
        assert_eq!(at("vertical-rl", "ltr"), right);
        assert_eq!(at("vertical-rl", "rtl"), float(right, 38.0));
        assert_eq!(at("vertical-lr", "ltr"), left);
        assert_eq!(at("sideways-rl", "ltr"), right);
        assert_eq!(at("sideways-lr", "ltr"), float(left, 38.0));
        assert_eq!(at("sideways-lr", "rtl"), left);
    }

    #[test]
    fn a_box_across_the_lines_around_it_fits_its_content() {
        // E208-M4: in a vertical block one with horizontal lines, and the other way round.
        let html = "<div id=v><div id=h><p></p></div></div><div id=w><p></p></div>";
        let css = "#v{writing-mode:vertical-rl;height:50px} #h{writing-mode:horizontal-tb} \
                   #w{writing-mode:vertical-lr} p{margin:0;width:30px;height:20px}";
        let boxes = border_boxes(html, css, &["v", "h", "w"]);
        assert_eq!(boxes[0], (0.0, 0.0, 30.0, 50.0));
        assert_eq!(boxes[1], (0.0, 0.0, 30.0, 20.0));
        assert_eq!(boxes[2], (0.0, 50.0, 30.0, 20.0));
    }

    #[test]
    fn a_subgrid_across_its_grid_takes_the_tracks_of_the_other_axis() {
        // E208-M2: its rows are the columns of the grid, from the right.
        let html = "<div id=g><div id=s><p id=a></p><p id=b></p></div></div>";
        let css = "#g{display:grid;grid-template-columns:30px 50px;width:80px} \
                   #s{display:grid;grid-column:1/3;grid-template-rows:subgrid;writing-mode:vertical-rl} \
                   p{margin:0;height:7px}";
        let boxes = border_boxes(html, css, &["a", "b"]);
        assert_eq!(boxes, [(30.0, 0.0, 50.0, 7.0), (0.0, 0.0, 30.0, 7.0)]);
    }
}
