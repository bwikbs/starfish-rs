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
use starfish_layout::{BoxKind, BoxStyleRef, LayoutBox, Rect};
use starfish_style::{BlendMode, ComputedStyle, Display, PseudoElement, Rgba, StyledTree, WhiteSpace};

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

/// Where the fragments of one element's text are in its Text children.
struct Cursor {
    texts: Vec<NodeId>,
    /// The current node (an index into `texts`), its characters, and the next
    /// unread one: its index, its UTF-16 offset, the non-whitespace left.
    at: usize,
    chars: Vec<char>,
    pos: usize,
    unit: u32,
    left: usize,
}

impl Cursor {
    fn new(doc: &Document, elem: NodeId) -> Cursor {
        let is_text = |n: &NodeId| matches!(doc.kind(*n), NodeKind::Text(_));
        let texts = doc.children(elem).into_iter().filter(is_text).collect();
        let mut cursor = Cursor { texts, at: 0, chars: Vec::new(), pos: 0, unit: 0, left: 0 };
        cursor.load(doc);
        cursor
    }

    fn load(&mut self, doc: &Document) {
        self.chars = match self.texts.get(self.at).map(|&n| doc.kind(n)) {
            Some(NodeKind::Text(t)) => t.chars().collect(),
            _ => Vec::new(),
        };
        (self.pos, self.unit) = (0, 0);
        self.left = self.chars.iter().filter(|c| !c.is_whitespace()).count();
    }

    fn step(&mut self) {
        let c = self.chars[self.pos];
        self.unit += c.len_utf16() as u32;
        self.pos += 1;
        self.left -= usize::from(!c.is_whitespace());
    }

    fn peek(&self) -> Option<char> {
        self.chars.get(self.pos).copied()
    }

    /// Skip the source whitespace layout dropped before `c` (collapsed at a
    /// line edge, or a preserved newline that broke the line).
    fn skip(&mut self, c: char) {
        while self.peek().is_some_and(|r| r.is_whitespace() && r != c) {
            self.step();
        }
    }

    /// Read the fragment `text`: its node and character boundaries (see
    /// `Frag::bounds`). `preserve`: `white-space` keeps spaces as they are.
    // shortcut: a whitespace-only fragment is read from the current node
    // while it has characters left, though it may show the next node's
    // leading space; harmless but for the highlight of that one space.
    fn read(&mut self, doc: &Document, text: &str, preserve: bool) -> Option<(NodeId, Vec<u32>)> {
        let collapsed = |c: char| c.is_whitespace() && !preserve;
        let need = text.chars().filter(|c| !c.is_whitespace()).count();
        // The node holding it: the first with that much text left.
        while self.left < need || self.pos == self.chars.len() {
            self.at += 1;
            if self.at >= self.texts.len() {
                return None;
            }
            self.load(doc);
        }
        let first = text.chars().next()?;
        if !collapsed(first) {
            self.skip(first);
        }
        let mut bounds = vec![self.unit];
        for c in text.chars() {
            if collapsed(c) {
                // One space stands for the whole run.
                while self.peek().is_some_and(char::is_whitespace) {
                    self.step();
                }
            } else {
                self.skip(c);
                if self.pos < self.chars.len() {
                    self.step();
                }
            }
            bounds.push(self.unit);
        }
        Some((self.texts[self.at], bounds))
    }
}

/// The selectable text fragments of a layout, in tree order.
pub(crate) fn frags(root: &LayoutBox, styled: &StyledTree, doc: &Document) -> Vec<Frag> {
    let mut out = Vec::new();
    let mut cursors: HashMap<NodeId, Cursor> = HashMap::new();
    // Per element (and E115-M5 on its first line or not): its style, `None`
    // when its text is not selectable.
    let mut styles: HashMap<(NodeId, bool), Option<Rc<ComputedStyle>>> = HashMap::new();
    // `user-select: none` on the nearest ancestor that sets it (index 2 of
    // `USER_SELECT_KEYWORDS`; 0 is `auto`).
    let selectable = |elem: NodeId| {
        // E108-M6: editable text is always selectable (used value `contain`).
        if starfish_dom::editing::editing_host(doc, elem).is_some() {
            return true;
        }
        let set = std::iter::successors(Some(elem), |&n| doc.parent(n))
            .filter_map(|n| styled.get(n))
            .find(|s| s.user_select != 0);
        set.is_none_or(|s| s.user_select != 2)
    };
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
        let cursor = cursors.entry(*elem).or_insert_with(|| Cursor::new(doc, *elem));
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

/// The selected part of a text run, for `paint`.
struct Highlight {
    /// From the run's content left edge.
    x: f32,
    width: f32,
    text: String,
    /// `None`: the text keeps its colour.
    color: Option<Rgba>,
    background: Rgba,
}

thread_local! {
    /// The highlights of the display list being built, by `Frag::key` —
    /// empty outside `Painted::paint` (and for a page without a selection).
    static HIGHLIGHTS: RefCell<HashMap<usize, Highlight>> = RefCell::default();
}

/// What a render shows of the selection.
#[derive(Default)]
pub(crate) struct Painted {
    /// `PageInfo::caret`: a collapsed selection in editable content.
    pub caret: Option<Rect>,
    highlights: HashMap<usize, Highlight>,
    frags: Option<Vec<Frag>>,
}

impl Painted {
    /// The selection of `doc` on the layout `root`; nothing without one.
    pub(crate) fn of(
        doc: &Document,
        root: &LayoutBox,
        styled: &StyledTree,
        author: &[Stylesheet],
        fonts: &FontDb,
    ) -> Painted {
        let Some(sel) = doc.selection() else {
            return Painted::default();
        };
        // A caret outside editable content shows nothing (every click sets one).
        let collapsed = sel.anchor == sel.focus;
        if collapsed && editing_host(doc, sel.focus.node).is_none() {
            return Painted::default();
        }
        let frags = frags(root, styled, doc);
        let mut caret = None;
        if collapsed {
            caret = rect_of(&frags, fonts, doc, sel.focus)
                .or_else(|| empty_caret(root, styled, doc, sel.focus.node));
        }
        let ranges: HashMap<_, _> =
            doc.selected_ranges().into_iter().map(|(n, from, to)| (n, (from, to))).collect();
        let mut colors = HashMap::new();
        let mut highlights: HashMap<usize, Highlight> = HashMap::new();
        let mut joint: Option<(usize, f32, f32)> = None; // E101-M6
        for f in frags.iter().filter(|_| !ranges.is_empty()) {
            let Some(&(from, to)) = ranges.get(&f.node) else {
                continue;
            };
            let first = f.bounds.iter().position(|&b| b >= from);
            let last = f.bounds.iter().rposition(|&b| b <= to);
            let (Some(first), Some(last)) = (first, last) else {
                continue;
            };
            if first >= last {
                continue;
            }
            let (color, background) = *colors.entry(f.elem).or_insert_with(|| {
                let author = starfish_style::selection_colors(doc, author, f.elem);
                let (color, background) = author.unwrap_or_default();
                (color, background.unwrap_or_else(|| highlight(&f.style)))
            });
            let x = f.x_at(first, fonts);
            let width = f.x_at(last, fonts) - x;
            let text = f.text.chars().skip(first).take(last - first).collect();
            // E101-M6: the space between two words of a line is no fragment:
            // the earlier word's highlight runs up to the later one.
            if let Some((key, left, y)) = joint.filter(|_| first == 0) {
                let gap = f.rect.x - left;
                if let Some(h) = highlights.get_mut(&key).filter(|_| y == f.rect.y && gap > 0.0) {
                    h.width = h.width.max(gap);
                }
            }
            // Selected to its end: (its box, where its highlight starts, its line).
            joint = (last + 1 == f.bounds.len()).then_some((f.key, f.rect.x + x, f.rect.y));
            highlights.insert(f.key, Highlight { x, width, text, color, background });
        }
        Painted { caret, highlights, frags: Some(frags) }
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

/// Called by `display::emit_text` after it drew the run of `b`: the
/// highlight over its selected part, and that part's text again on top.
pub(crate) fn paint(b: &LayoutBox, style: &ComputedStyle, ascent: f32, out: &mut Vec<PaintCmd>) {
    HIGHLIGHTS.with_borrow(|highlights| {
        let Some(h) = highlights.get(&(b as *const LayoutBox as usize)) else {
            return;
        };
        let c = b.dimensions().content;
        if h.background.a != 0 {
            // E108-M7: on whole pixels: two runs side by side leave no seam.
            let (left, right) = ((c.x + h.x).round(), (c.x + h.x + h.width).round());
            out.push(PaintCmd::FillRect {
                rect: Rect { x: left, y: c.y, width: right - left, height: c.height },
                color: h.background,
                radius: [0.0; 4].into(),
                blend: BlendMode::Normal,
            });
        }
        out.push(PaintCmd::GlyphRun {
            origin: (c.x + h.x, c.y),
            text: h.text.clone(),
            font_size: style.font_size,
            weight: style.font_weight,
            style: style.font_style,
            family: style.font_family.clone(),
            color: h.color.unwrap_or(style.color),
            ascent,
            letter_spacing: style.letter_spacing,
            word_spacing: style.word_spacing,
            features: style.run_features(b.half),
            kerning: style.font_kerning,
            variations: style.font_variations().to_vec(),
        });
    });
}

/// The last render's layout (`Page::geometry`), with its text fragments once
/// something asked for them.
pub(crate) struct Geometry {
    root: LayoutBox,
    frags: Option<Vec<Frag>>,
}

impl Geometry {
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

/// `f` over the text fragments of the page's last render. They are built on
/// the first call after a render, from that render's styles — `None` when
/// the document changed since, before anything asked.
fn with_frags<R>(page: &Page, f: impl FnOnce(&[Frag]) -> Option<R>) -> Option<R> {
    let mut geometry = page.geometry.borrow_mut();
    let geometry = geometry.as_mut()?;
    if geometry.frags.is_none() {
        let frame = page.frame.borrow();
        geometry.frags = Some(frags(&geometry.root, &frame.as_ref()?.styled, &page.doc));
    }
    f(geometry.frags.as_deref()?)
}

pub(crate) fn position_at(page: &Page, at: (f32, f32)) -> Option<Position> {
    with_frags(page, |frags| point_at(frags, &page.fonts, at))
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
        let class = |c: char| match c {
            c if c.is_alphanumeric() || c == '_' => 0,
            c if c.is_whitespace() => 1,
            _ => 2,
        };
        // (UTF-16 offset, class) per character, and the end offset.
        let mut unit = 0;
        let mut chars: Vec<(u32, u8)> = Vec::new();
        for c in data.chars() {
            chars.push((unit, class(c)));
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
