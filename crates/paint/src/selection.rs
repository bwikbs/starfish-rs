//! E101-M2: the document selection (`Document::selection`) on the page — the
//! highlight of the selected text, the caret of a collapsed selection in
//! editable content, and the text geometry behind `Page::position_at` /
//! `Page::position_rect`.
//!
//! Layout keeps no link from a text fragment back to the DOM, so `frags`
//! rebuilds it: the fragments of an element's own text come out of the box
//! tree in the order of its Text children, and each fragment is matched
//! against the next unread characters of those nodes (whitespace layout
//! collapsed or dropped is skipped). Nothing here runs for a page without a
//! selection, except that the last layout is kept instead of dropped.
// shortcut: the matching assumes layout shows a Text node's characters one to
// one — a `text-transform` that changes the character count (ß → SS), a
// `::first-letter` split or hyphenation shift the offsets of that element's
// text; record (node, offset) on the fragments in layout when it matters.
// shortcut: horizontal text only (a vertical run is neither hit nor
// highlighted) and the top document only (not the text in an `<iframe>`).

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use starfish_css::Stylesheet;
use starfish_dom::{DocSelection, Document, NodeId, NodeKind, Position};
use starfish_layout::{BoxKind, BoxStyleRef, LayoutBox, Rect, TextCursor};
use starfish_style::{BlendMode, ComputedStyle, Display, Highlights, PseudoElement, Rgba, StyledTree, Viewport, WhiteSpace};

use crate::decoration::{self, Run};
use crate::display::{self, PaintCmd};
use crate::{caret_font, order, FontDb, Page, Space};

/// The highlight behind selected text when no `::selection` rule gives one: light
/// text of a dark scheme (E149-M5) is to be read on it.
pub(crate) fn highlight(style: &ComputedStyle) -> Rgba {
    match style.dark {
        true => Rgba { r: 0x1f, g: 0x43, b: 0x78, a: 0xff },
        false => Rgba { r: 0xb4, g: 0xd5, b: 0xfe, a: 0xff },
    }
}

/// A laid-out piece of a Text node: one `TextRun` box of a line.
pub(crate) struct Frag {
    /// The address of its box, for the painter (`paint`).
    key: usize,
    node: NodeId,
    /// The element the text is styled by (its parent).
    elem: NodeId,
    /// The UTF-16 offset in the node's data at each character boundary of
    /// `text` (one more than its characters).
    bounds: Vec<u32>,
    text: String,
    /// The content rect in layout space, and the space it is painted in.
    rect: Rect,
    sp: Space,
    style: Rc<ComputedStyle>,
}

impl Frag {
    /// The advance of the first `chars` characters.
    fn x_at(&self, chars: usize, fonts: &FontDb) -> f32 {
        let before: String = self.text.chars().take(chars).collect();
        // E140-M2: at most the fragment: one mark can be half width.
        fonts.advance_width(&before, &caret_font(&self.style)).min(self.rect.width)
    }

    /// The character boundary at (or the last one before) a node offset.
    fn boundary(&self, offset: u32) -> usize {
        self.bounds.iter().rposition(|&b| b <= offset).unwrap_or(0)
    }

    /// How far a node offset is from the offsets this fragment shows.
    fn distance(&self, offset: u32) -> u32 {
        let (first, last) = (self.bounds[0], self.bounds[self.bounds.len() - 1]);
        first.saturating_sub(offset).max(offset.saturating_sub(last))
    }
}

/// The selectable text fragments of a layout, in tree order;
/// with `all`, those that cannot be selected, too.
pub(crate) fn frags(root: &LayoutBox, styled: &StyledTree, doc: &Document, all: bool) -> Vec<Frag> {
    let mut out = Vec::new();
    let mut cursors: HashMap<NodeId, TextCursor> = HashMap::new();
    // Per element (and E115-M5 on its first line or not): its style, `None`
    // when its text is not selectable.
    let mut styles: HashMap<(NodeId, bool), Option<Rc<ComputedStyle>>> = HashMap::new();
    // `user-select: none` on the nearest ancestor that sets it (index 2 of
    // `USER_SELECT_KEYWORDS`; 0 is `auto`).
    let selectable = |elem: NodeId| all || selectable(styled, doc, elem);
    order::each(root, styled, doc, &mut |b, sp| {
        // E115-M5: text on a first line is the element's text in its
        // first-line style.
        let (elem, first_line) = match &b.style {
            BoxStyleRef::Node(elem) => (elem, false),
            BoxStyleRef::Generated {
                origin,
                side: PseudoElement::FirstLine,
            } => (origin, true),
            _ => return true,
        };
        let (BoxKind::TextRun, Some(text)) = (b.kind(), b.text()) else {
            return true;
        };
        let style = match first_line {
            true => styled.pseudo_style(*elem, PseudoElement::FirstLine),
            false => styled.get(*elem),
        };
        let Some(style) = style else {
            return true;
        };
        let preserve = matches!(
            style.white_space,
            WhiteSpace::Pre | WhiteSpace::PreWrap | WhiteSpace::BreakSpaces
        );
        let cursor = cursors.entry(*elem).or_insert_with(|| TextCursor::new(doc, *elem));
        let Some((node, bounds)) = cursor.read(doc, text, preserve) else {
            return true;
        };
        let shown = !display::hidden(b, styled) && !style.writing_mode.is_vertical();
        let style = styles
            .entry((*elem, first_line))
            .or_insert_with(|| selectable(*elem).then(|| Rc::new(style.clone())));
        if let Some(style) = style.clone().filter(|_| shown) {
            let key = b as *const LayoutBox as usize;
            let (text, rect) = (text.to_string(), b.dimensions().content);
            out.push(Frag { key, node, elem: *elem, bounds, text, rect, sp, style });
        }
        true
    });
    out
}

/// The Text position a boundary point stands for: itself in a Text node;
/// for (element, child index) the start of the first text at or after that
/// child, else the end of the last text before it.
fn text_point(doc: &Document, p: Position) -> Option<Position> {
    if matches!(doc.kind(p.node), NodeKind::Text(_)) {
        return Some(p);
    }
    let texts = |n: NodeId| {
        let all = crate::subtree(doc, n).into_iter();
        all.filter(|&t| matches!(doc.kind(t), NodeKind::Text(_)))
    };
    let kids = doc.children(p.node);
    let split = (p.offset as usize).min(kids.len());
    let after = kids[split..].iter().flat_map(|&k| texts(k)).next();
    let before = || kids[..split].iter().flat_map(|&k| texts(k)).last();
    match after {
        Some(node) => Some(Position { node, offset: 0 }),
        None => before().map(|node| Position { node, offset: u32::MAX }),
    }
}

/// `Page::position_rect` over `frags`.
fn rect_of(frags: &[Frag], fonts: &FontDb, doc: &Document, position: Position) -> Option<Rect> {
    let p = text_point(doc, position)?;
    let of_node = frags.iter().filter(|f| f.node == p.node);
    let f = of_node.min_by_key(|f| f.distance(p.offset))?;
    let x = f.rect.x + f.x_at(f.boundary(p.offset), fonts);
    f.sp.rect(Rect { x, y: f.rect.y, width: 1.0, height: f.rect.height })
}

/// `Page::position_at` over `frags`: the fragment nearest the point — on its
/// line first, then along it — and the character boundary nearest in it.
fn point_at(frags: &[Frag], fonts: &FontDb, (x, y): (f32, f32)) -> Option<Position> {
    let gap = |from: f32, len: f32, at: f32| (from - at).max(at - (from + len)).max(0.0);
    let near = frags.iter().filter_map(|f| {
        let r = f.sp.rect(f.rect)?;
        Some(((gap(r.y, r.height, y), gap(r.x, r.width, x)), f))
    });
    let (_, f) = near.min_by(|a, b| a.0 .0.total_cmp(&b.0 .0).then(a.0 .1.total_cmp(&b.0 .1)))?;
    // Page space → the fragment's layout space.
    let lx = f.sp.back((x, y)).map_or(x, |p| p.0);
    // shortcut: O(n²) in the fragment's length — every prefix is measured
    // from scratch; measure incrementally when drags over long lines lag.
    let off = |k: usize| (f.rect.x + f.x_at(k, fonts) - lx).abs();
    let k = (0..f.bounds.len()).min_by(|&a, &b| off(a).total_cmp(&off(b)))?;
    Some(Position { node: f.node, offset: f.bounds[k] })
}

/// The editing host `n` is in: the nearest ancestor (or itself) with a
/// `contenteditable` attribute, unless it says `false`.
fn editing_host(doc: &Document, n: NodeId) -> Option<NodeId> {
    let mut up = std::iter::successors(Some(n), |&n| doc.parent(n));
    let host = up.find(|&n| doc.get_attribute(n, "contenteditable").is_some())?;
    let value = doc.get_attribute(host, "contenteditable")?.trim().to_ascii_lowercase();
    matches!(value.as_str(), "" | "true" | "plaintext-only").then_some(host)
}

/// A highlight on a part of a text run.
struct Layer {
    /// Its characters.
    from: usize,
    to: usize,
    /// How far it reaches over the space after the run.
    gap: f32,
    /// How far it goes on in the runs of the line before and after this one.
    span: (f32, f32),
    /// `None`: the text keeps its color.
    color: Option<Rgba>,
    background: Rgba,
    /// The text's, with the lines and the shadows of the highlight.
    style: Rc<ComputedStyle>,
}

thread_local! {
    /// The highlights of the display list being built, the lowest first, by `Frag::key` —
    /// empty outside `Painted::paint` (and for a page without any).
    static HIGHLIGHTS: RefCell<HashMap<usize, Vec<Layer>>> = RefCell::default();
}

/// What a render shows of the selection.
#[derive(Default)]
pub(crate) struct Painted {
    /// `PageInfo::caret`: a collapsed selection in editable content.
    pub caret: Option<Rect>,
    highlights: HashMap<usize, Vec<Layer>>,
    frags: Option<Vec<Frag>>,
}

impl Painted {
    /// The selection of `doc` on the layout `root`; nothing without one.
    pub(crate) fn of(
        doc: &Document,
        root: &LayoutBox,
        styled: &StyledTree,
        author: &[Stylesheet],
        vp: Viewport,
        fonts: &FontDb,
    ) -> Painted {
        let mut painted = Painted::default();
        let mut layers: Vec<(PseudoElement, Vec<Vec<(NodeId, u32, u32)>>)> = Vec::new();
        for (name, ranges) in doc.highlighted_ranges() {
            layers.push((PseudoElement::Highlight(name.to_string()), ranges));
        }
        // A caret outside editable content shows nothing (every click sets one).
        let sel = doc.selection().filter(|s| s.anchor != s.focus || editing_host(doc, s.focus.node).is_some());
        if let Some(sel) = sel {
            let frags = frags(root, styled, doc, false);
            if sel.anchor == sel.focus {
                painted.caret = rect_of(&frags, fonts, doc, sel.focus)
                    .or_else(|| empty_caret(root, styled, doc, sel.focus.node));
            }
            layers.push((PseudoElement::Selection, vec![doc.selected_ranges()]));
            painted.frags = Some(frags);
        }
        if layers.iter().flat_map(|l| &l.1).any(|r| !r.is_empty()) {
            // (A highlight is also on text that cannot be selected.)
            let all = (layers[0].0 != PseudoElement::Selection).then(|| frags(root, styled, doc, true));
            let frags = all.as_ref().or(painted.frags.as_ref()).map_or(&[][..], |f| f);
            painted.highlights = starfish_style::with_highlights(doc, author, vp, styled, |of| layers_of(frags, &layers, styled, doc, fonts, of));
        }
        painted
    }

    /// Run `build` (the display list) with the highlights for `paint`.
    pub(crate) fn paint<R>(&mut self, build: impl FnOnce() -> R) -> R {
        if self.highlights.is_empty() {
            return build();
        }
        HIGHLIGHTS.set(std::mem::take(&mut self.highlights));
        let out = build();
        HIGHLIGHTS.take();
        out
    }

    /// The layout to keep for `Page::position_at` / `position_rect`.
    pub(crate) fn keep(self, root: LayoutBox) -> Geometry {
        Geometry { root, frags: self.frags }
    }
}

/// The caret in an element that shows no text (an empty editing host): at
/// the start of its box's content.
fn empty_caret(
    root: &LayoutBox,
    styled: &StyledTree,
    doc: &Document,
    node: NodeId,
) -> Option<Rect> {
    let height = styled.get(node)?.font_size * 1.2;
    let mut found = None;
    order::each(root, styled, doc, &mut |b, sp| {
        if found.is_none() && b.style == BoxStyleRef::Node(node) && b.kind() != BoxKind::TextRun {
            let c = b.dimensions().content;
            found = sp.rect(Rect { x: c.x, y: c.y, width: 1.0, height });
        }
        found.is_none()
    });
    found
}

/// The highlights of each fragment.
fn layers_of(
    frags: &[Frag],
    layers: &[(PseudoElement, Vec<Vec<(NodeId, u32, u32)>>)],
    styled: &StyledTree,
    doc: &Document,
    fonts: &FontDb,
    style: &mut Highlights,
) -> HashMap<usize, Vec<Layer>> {
    let inline = |n: NodeId| styled.get(n).is_some_and(|s| matches!(s.display, Display::Inline | Display::Contents));
    let block = |f: &Frag| std::iter::successors(Some(f.elem), |&n| doc.parent(n)).find(|&n| !inline(n));
    // The space between two words of a line is no fragment: how wide it is after each.
    let gaps: Vec<f32> = frags.iter().enumerate().map(|(i, f)| {
        let next = frags.get(i + 1).filter(|g| g.rect.y == f.rect.y && block(f) == block(g));
        next.map_or(0.0, |g| (g.rect.x - f.rect.x - f.rect.width).max(0.0))
    }).collect();
    let mut by_node: HashMap<NodeId, Vec<usize>> = HashMap::new();
    for (i, f) in frags.iter().enumerate() {
        by_node.entry(f.node).or_default().push(i);
    }
    let mut out: HashMap<usize, Vec<Layer>> = HashMap::new();
    for (pe, ranges) in layers {
        // By fragment: the characters, and whether the space after it has the highlight.
        let mut parts: Vec<(usize, usize, usize, bool)> = Vec::new();
        for range in ranges {
            // The fragment before, which is in the range up to its end.
            let mut whole = None;
            for &(node, from, to) in range {
                for &i in by_node.get(&node).into_iter().flatten() {
                    let bounds = &frags[i].bounds;
                    let (start, end) = (bounds[0], bounds[bounds.len() - 1]);
                    // The space before it is the one after the last.
                    let joined = whole.take().is_some_and(|w| w + 1 == i) && from == start;
                    if i > 0 && gaps[i - 1] > 0.0 && to >= start && (joined || from < start) {
                        let n = frags[i - 1].bounds.len() - 1;
                        parts.push((i - 1, n, n, true));
                    }
                    let first = bounds.iter().position(|&b| b >= from);
                    let last = bounds.iter().rposition(|&b| b <= to);
                    let (Some(first), Some(last)) = (first, last) else { continue };
                    if first < last || (from <= end && to > end) {
                        parts.push((i, first.min(last), last, to > end));
                        whole = (to >= end).then_some(i);
                    }
                }
            }
        }
        parts.sort_unstable();
        // What overlaps is highlighted once.
        parts.dedup_by(|b, a| {
            let joined = a.0 == b.0 && b.1 <= a.2;
            if joined {
                (a.2, a.3) = (a.2.max(b.2), a.3 || b.3);
            }
            joined
        });
        // From where to where each is, and the first and the last of those without a break.
        let ends: Vec<(f32, f32)> = parts.iter().map(|&(i, from, to, space)| {
            let f = &frags[i];
            let end = f.rect.x + f.x_at(to, fonts) + if space { gaps[i] } else { 0.0 };
            (f.rect.x + f.x_at(from, fonts), end)
        }).collect();
        let on = |k: usize| k > 0 && k < ends.len() && {
            let (f, g) = (&frags[parts[k - 1].0], &frags[parts[k].0]);
            f.rect.y == g.rect.y && (ends[k - 1].1 - ends[k].0).abs() < 0.1
        };
        let mut spans = vec![(0.0, 0.0); ends.len()];
        for k in (1..ends.len()).filter(|&k| on(k)) {
            spans[k].0 = spans[k - 1].0 + ends[k].0 - ends[k - 1].0;
        }
        for k in (1..ends.len()).rev().filter(|&k| on(k)) {
            spans[k - 1].1 = spans[k].1 + ends[k].1 - ends[k - 1].1;
        }
        for ((i, from, to, space), span) in parts.into_iter().zip(spans) {
            let f = &frags[i];
            let h = style(f.elem, pe);
            let on = out.entry(f.key).or_default();
            let below = on.iter().rev().filter(|l| l.from <= from && from < l.to).find_map(|l| l.color);
            let color = h.as_ref().and_then(|h| h.color);
            let mut s = (*f.style).clone();
            let own = h.as_ref().map_or_else(ComputedStyle::initial, |h| h.style(below.unwrap_or(s.color)));
            s.color = color.or(below).unwrap_or(s.color);
            s.text_decoration_propagated = starfish_style::DecorationBoxes::NONE;
            s.text_decoration_line = own.text_decoration_line;
            s.text_decoration_color = own.text_decoration_color;
            s.text_decoration_style = own.text_decoration_style;
            s.text_decoration_thickness = own.text_decoration_thickness;
            s.text_underline_offset = own.text_underline_offset;
            s.text_shadow = own.text_shadow;
            let background = match *pe == PseudoElement::Selection && !h.is_some_and(|h| h.colored) {
                true => highlight(&f.style),
                false => own.background_color,
            };
            on.push(Layer { from, to, gap: if space { gaps[i] } else { 0.0 }, span, color, background, style: Rc::new(s) });
        }
    }
    out
}

/// The backgrounds of the highlights on the text of `run`; whether it has any.
pub(crate) fn backgrounds(run: &Run, out: &mut Vec<PaintCmd>) -> bool {
    HIGHLIGHTS.with_borrow(|highlights| {
        let layers = highlights.get(&(run.b as *const LayoutBox as usize));
        for l in layers.into_iter().flatten().filter(|l| l.background.a != 0) {
            let c = run.b.dimensions().content;
            // E108-M7: on whole pixels: two runs side by side leave no seam.
            let (left, right) = (run.x_of(l.from).round(), (run.x_of(l.to) + l.gap).round());
            out.push(PaintCmd::FillRect {
                rect: Rect { x: left, y: c.y, width: right - left, height: c.height },
                color: l.background,
                radius: [0.0; 4].into(),
                blend: BlendMode::Normal,
            });
        }
        layers.is_some()
    })
}

/// The text of `run`, which has highlights, in their colors, with their shadows and lines;
/// the lines of the text itself are in those colors, too.
pub(crate) fn text(run: &Run, lined: bool, out: &mut Vec<PaintCmd>) {
    HIGHLIGHTS.with_borrow(|highlights| {
        let Some(layers) = highlights.get(&(run.b as *const LayoutBox as usize)) else { return };
        let count = run.text.chars().count();
        let mut cuts: Vec<usize> = layers.iter().flat_map(|l| [l.from, l.to]).chain([0, count]).collect();
        cuts.sort_unstable();
        cuts.dedup();
        let color = |at| layers.iter().rev().filter(|l| l.from <= at && at < l.to).find_map(|l| l.color);
        // What has one color is drawn as one.
        cuts.dedup_by(|at, last| *at != count && color(*at) == color(*last));
        let lines = |of: &[_], out: &mut Vec<PaintCmd>| {
            // (From before its start and past its end, where the line is that long.)
            let after = layers.iter().rev().filter(|l| l.to == count && l.gap > 0.0).find_map(|l| l.color);
            let mut parts: Vec<(f32, Option<Rgba>)> = cuts[..cuts.len() - 1].iter().map(|&at| (run.x_of(at).round(), color(at))).collect();
            parts.push(((run.x + run.len).round(), after));
            parts[0].0 = run.x - 1e4;
            parts.dedup_by_key(|p| p.1);
            for (i, &(left, color)) in parts.iter().enumerate().filter(|_| lined) {
                let right = parts.get(i + 1).map_or(run.x + run.len + 1e4, |p| p.0);
                let rect = Rect { x: left, y: run.y - 1e4, width: right - left, height: 2e4 };
                if parts.len() > 1 {
                    out.push(PaintCmd::PushClip { rect, radius: [0.0; 4].into() });
                }
                run.draw(of, color, out);
                if parts.len() > 1 {
                    out.push(PaintCmd::PopClip);
                }
            }
            for l in layers.iter().filter(|l| l.style.text_decoration_line != starfish_style::TextDecorationLine::NONE) {
                let (x, part) = (run.x_of(l.from), run.part(l.from, l.to));
                let len = run.x_of(l.to) + l.gap - x;
                Run { style: &l.style, text: &part, x, len, own: Some(l.span), ..*run }.draw(of, None, out);
            }
        };
        for l in layers {
            for s in l.style.text_shadow.iter().rev().filter(|s| s.color.a != 0) {
                let origin = (run.x_of(l.from) + s.offset_x, run.y + s.offset_y);
                out.push(run.shadow(run.part(l.from, l.to), origin, s.color, s.blur.max(0.0)));
            }
        }
        lines(&decoration::UNDER_TEXT, out);
        for w in cuts.windows(2) {
            out.push(run.glyphs(run.part(w[0], w[1]), run.x_of(w[0]), color(w[0]).unwrap_or(run.style.color)));
        }
        lines(&decoration::OVER_TEXT, out);
    });
}

/// The last render's layout (`Page::geometry`), with its text fragments once
/// something asked for them.
pub(crate) struct Geometry {
    root: LayoutBox,
    frags: Option<Vec<Frag>>,
}

impl Geometry {
    pub(crate) fn root(&self) -> &LayoutBox {
        &self.root
    }

    /// E103-M1: the layout, for the next frame to start from.
    pub(crate) fn into_root(self) -> LayoutBox {
        self.root
    }

    /// E104-M2: the layout, and the bytes of the text fragments made from it
    /// (each fragment, its text and its character offsets).
    pub(crate) fn memory(&self) -> (&LayoutBox, usize) {
        let frag = |f: &Frag| std::mem::size_of::<Frag>() + f.bounds.capacity() * 4 + f.text.capacity();
        (&self.root, self.frags.as_ref().map_or(0, |v| v.iter().map(frag).sum()))
    }
}

/// Whether the text of `elem` can be selected.
pub(crate) fn selectable(styled: &StyledTree, doc: &Document, elem: NodeId) -> bool {
    // E108-M6: editable text is always selectable (used value `contain`).
    if starfish_dom::editing::editing_host(doc, elem).is_some() {
        return true;
    }
    let set = std::iter::successors(Some(elem), |&n| doc.parent(n))
        .filter_map(|n| styled.get(n))
        .find(|s| s.user_select != 0);
    set.is_none_or(|s| s.user_select != 2)
}

/// `f` over the text fragments of the page's last render. They are built on
/// the first call after a render, from that render's styles — `None` when
/// the document changed since, before anything asked.
fn with_frags<R>(page: &Page, f: impl FnOnce(&[Frag]) -> Option<R>) -> Option<R> {
    let mut geometry = page.geometry.borrow_mut();
    let geometry = geometry.as_mut()?;
    if geometry.frags.is_none() {
        let frame = page.frame.borrow();
        geometry.frags = Some(frags(&geometry.root, &frame.as_ref()?.styled, &page.doc, false));
    }
    f(geometry.frags.as_deref()?)
}

pub(crate) fn position_at(page: &Page, at: (f32, f32)) -> Option<Position> {
    with_frags(page, |frags| point_at(frags, &page.fonts, at))
}

/// E181-M1: whether the point is on selected text.
pub(crate) fn selected_at(page: &Page, at: (f32, f32)) -> bool {
    let ranges = page.doc.selected_ranges();
    let on = |f: &Frag| {
        let Some((x, y)) = f.sp.back(at) else { return false };
        let within = |&&(n, from, to): &&(NodeId, u32, u32)| {
            let edge = |offset| f.rect.x + f.x_at(f.boundary(offset), &page.fonts);
            n == f.node && x >= edge(from) && x < edge(to)
        };
        y >= f.rect.y && y < f.rect.y + f.rect.height && ranges.iter().any(|r| within(&r))
    };
    !ranges.is_empty() && with_frags(page, |frags| frags.iter().any(on).then_some(())).is_some()
}

pub(crate) fn position_rect(page: &Page, position: Position) -> Option<Rect> {
    with_frags(page, |frags| rect_of(frags, &page.fonts, &page.doc, position))
}

impl Page<'_> {
    /// The word around a text position, as a selection (a double click):
    /// the run of letters / digits there — the one ending there if none
    /// starts — else the run of spaces, else the one other character.
    // shortcut: inside one Text node (a word split by an inline element
    // gives its part) and by character class, not UAX #29 word boundaries.
    pub fn word_at(&self, at: Position) -> Option<DocSelection> {
        let NodeKind::Text(data) = self.doc.kind(at.node) else {
            return None;
        };
        // (UTF-16 offset, class) per character, and the end offset.
        let mut unit = 0;
        let mut chars: Vec<(u32, u8)> = Vec::new();
        for c in data.chars() {
            chars.push((unit, starfish_dom::editing::word_class(c)));
            unit += c.len_utf16() as u32;
        }
        let mut i = chars.iter().rposition(|c| c.0 <= at.offset)?;
        if chars[i].1 != 0 && i > 0 && chars[i].0 == at.offset && chars[i - 1].1 == 0 {
            i -= 1;
        }
        let same = |j: usize| chars[j].1 == chars[i].1 && chars[i].1 != 2;
        let first = (0..i).rev().take_while(|&j| same(j)).last().unwrap_or(i);
        let last = (i + 1..chars.len()).take_while(|&j| same(j)).last().unwrap_or(i);
        let end = chars.get(last + 1).map_or(unit, |c| c.0);
        let point = |offset| Position { node: at.node, offset };
        Some(DocSelection { anchor: point(chars[first].0), focus: point(end) })
    }

    /// The contents of the block a position is in, as a selection (a triple
    /// click): its nearest ancestor that is not an inline box in the last
    /// render (its parent, when the document changed since).
    pub fn block_at(&self, at: Position) -> Option<DocSelection> {
        let frame = self.frame.borrow();
        let inline = |n: &NodeId| {
            let style = frame.as_ref().and_then(|f| f.styled.get(*n));
            style.is_some_and(|s| matches!(s.display, Display::Inline | Display::Contents))
        };
        let mut up = std::iter::successors(self.doc.parent(at.node), |&n| self.doc.parent(n));
        let node = up.find(|n| !inline(n))?;
        let end = self.doc.children(node).len() as u32;
        Some(DocSelection {
            anchor: Position { node, offset: 0 },
            focus: Position { node, offset: end },
        })
    }
}
