//! E151-M3: which characters of the document a text fragment shows (E101-M2, moved
//! here from the selection of `starfish-paint`), and where the content of a
//! `Range` is in the window (CSSOM View, "Extensions to the Range interface").

use std::collections::{HashMap, HashSet};

use starfish_dom::{Document, NodeId, NodeKind};
use starfish_style::{ComputedStyle, Display, Position, PseudoElement, StyledTree, WhiteSpace};

use crate::boxtree::{BoxKind, BoxStyleRef, LayoutBox};
use crate::dimensions::Rect;
use crate::inline::font_query;
use crate::measure::TextMeasurer;
use crate::rects::Rects;
use crate::space::Place;

/// Where the fragments of one element's text are in its Text children.
pub struct TextCursor {
    texts: Vec<NodeId>,
    /// The current node (an index into `texts`), its characters, and the next
    /// unread one: its index, its UTF-16 offset, the non-whitespace left.
    at: usize,
    chars: Vec<char>,
    pos: usize,
    unit: u32,
    left: usize,
}

impl TextCursor {
    pub fn new(doc: &Document, elem: NodeId) -> TextCursor {
        let is_text = |n: &NodeId| matches!(doc.kind(*n), NodeKind::Text(_));
        let texts = doc.children(elem).into_iter().filter(is_text).collect();
        let mut cursor = TextCursor { texts, at: 0, chars: Vec::new(), pos: 0, unit: 0, left: 0 };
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
    /// line edge, or a preserved newline that broke the line), and the zero width space
    /// `word-space-transform` made one of (E237-M5).
    fn skip(&mut self, c: char) {
        while self.peek().is_some_and(|r| (r.is_whitespace() || r == '\u{200B}' && c != '\u{3000}') && r != c) {
            self.step();
        }
    }

    /// E156-M5: the preserved spaces before the next fragment, and the tab it is
    /// (`tab`): each node of them, the offset there and how many. `fresh`: it is the
    /// first on its line. `alone`: it has no text, so an element ends them (E157-M8). And
    /// whether the line before it broke at them.
    fn spaces(&mut self, doc: &Document, fresh: bool, tab: bool, alone: bool) -> (Vec<(NodeId, u32, u32)>, bool) {
        let mut out = Vec::new();
        let mut wrapped = fresh && (self.at, self.pos) != (0, 0);
        loop {
            while fresh && out.is_empty() && self.peek() == Some('\n') {
                wrapped = false;
                self.step();
            }
            let from = self.unit;
            while self.peek() == Some(' ') {
                self.step();
            }
            if self.unit > from {
                out.push((self.texts[self.at], from, self.unit - from));
            }
            if self.peek().is_some() || self.at + 1 >= self.texts.len() {
                break;
            }
            let mut to_next = std::iter::successors(doc.next_sibling(self.texts[self.at]), |&n| doc.next_sibling(n))
                .take_while(|&n| n != self.texts[self.at + 1]);
            if alone && !out.is_empty() && to_next.any(|n| doc.tag_name(n).is_some()) {
                break;
            }
            self.at += 1;
            self.load(doc);
        }
        if tab && self.peek() == Some('\t') {
            out.push((self.texts[self.at], self.unit, 0));
            self.step();
        }
        (out, wrapped)
    }

    /// Read the fragment `text`: its node and the UTF-16 offset there at each of
    /// its character boundaries. `preserve`: `white-space` keeps spaces as they are.
    // shortcut: a whitespace-only fragment is read from the current node
    // while it has characters left, though it may show the next node's
    // leading space; harmless but for the highlight of that one space.
    pub fn read(
        &mut self,
        doc: &Document,
        text: &str,
        preserve: bool,
    ) -> Option<(NodeId, Vec<u32>)> {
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
        // (None: a fragment before this one was not found, and all nodes were tried.)
        Some((*self.texts.get(self.at)?, bounds))
    }
}

/// What to find in one walk over the boxes: the elements of `elements` and, of each
/// Text node of `texts`, the characters between two UTF-16 offsets.
pub struct Contents<'a> {
    pub doc: &'a Document,
    pub styled: &'a StyledTree,
    pub measurer: &'a dyn TextMeasurer,
    pub elements: HashSet<NodeId>,
    /// The elements with only a part of that in them: all else is left out.
    pub around: HashSet<NodeId>,
    pub texts: HashMap<NodeId, (u32, u32)>,
}

/// What the walk has: the rectangles of each node, in the order of the lines.
#[derive(Default)]
struct Found {
    rects: HashMap<NodeId, Vec<Rect>>,
    cursors: HashMap<NodeId, TextCursor>,
    /// The last part of a text on the line: its node and where it was laid out.
    last: Option<(NodeId, Rect)>,
    /// The fragment before on the line: its node, the offset it ends at, its box.
    before: Option<(NodeId, u32, Rect)>,
    /// The last fragment of the line before.
    ended: Option<Rect>,
    /// How far the caret is from the characters it was put at.
    caret: Option<u32>,
}

impl Contents<'_> {
    /// The rectangles of each of them, as scrolled and transformed on the page.
    // shortcut: a fragment is taken for text from left to right.
    pub fn rects(&self, root: &LayoutBox) -> HashMap<NodeId, Vec<Rect>> {
        // Only the text of these elements is read.
        let parents: HashSet<_> = self.texts.keys().filter_map(|&n| self.doc.parent(n)).collect();
        let mut found = Found::default();
        self.walk(root, [Place::default(); 3], &parents, &mut found);
        found.rects
    }

    /// Whether nothing asked for is in the element `n`.
    fn outside(&self, n: NodeId) -> bool {
        let up = std::iter::successors(Some(n), |&n| self.doc.composed_parent(n));
        let near = up.take_while(|p| !self.around.contains(p));
        !self.around.contains(&n)
            && !near.into_iter().any(|p| self.elements.contains(&p))
    }

    /// `at`: the places of boxes in the flow, absolute and fixed ones.
    fn walk(&self, b: &LayoutBox, at: [Place; 3], parents: &HashSet<NodeId>, out: &mut Found) {
        let (doc, styled) = (self.doc, self.styled);
        let element = matches!(b.style, BoxStyleRef::Node(_))
            && !matches!(b.kind, BoxKind::LineBox | BoxKind::TextRun | BoxKind::InlineBox);
        if element && self.outside(b.style.node()) {
            return;
        }
        let own = match b.own_style(styled).map(|s| s.position) {
            Some(Position::Absolute) => at[1],
            Some(Position::Fixed) => at[2],
            _ => at[0],
        };
        let own = own.of(b, styled, Some(doc));
        let seen = |r: Rect| own.map().map_or(r, |m| m.flattened().rect(r));
        let id = b.style.node();
        if element {
            let inline = |n: &NodeId| styled.get(*n).is_some_and(|s| s.display == Display::Inline);
            // A block in inline elements is a part of them, too.
            let block = b.kind == BoxKind::BlockContainer || b.replaced_block;
            let parent = doc.parent(id).filter(|_| block);
            let around = std::iter::successors(parent, |&n| doc.parent(n));
            for n in std::iter::once(id).chain(around.take_while(inline)) {
                if self.elements.contains(&n) {
                    out.rects.entry(n).or_default().push(seen(b.dimensions.border_box()));
                }
            }
        }
        if element || b.kind == BoxKind::LineBox {
            out.ended = out.before.take().map(|b| b.2);
        }
        if b.kind == BoxKind::LineBox {
            out.last = None;
            if !self.elements.is_empty() {
                let lines = Rects {
                    doc,
                    styled,
                    measurer: self.measurer,
                    area: crate::Dimensions::border_box,
                    seen: false,
                };
                for (n, r) in lines.on_line(b, &self.elements) {
                    out.rects.entry(n).or_default().push(seen(r));
                }
            }
        }
        if let (BoxKind::TextRun, Some(text)) = (b.kind, &b.text) {
            self.text(b, text, parents, &seen, out);
        }
        let mut by = (0.0, 0.0);
        if !b.overflow(styled).visible() && b.kind != BoxKind::LineBox {
            by = doc.scroll_offset(id);
        }
        let at = own.within(at, b, styled, by);
        b.children.iter().for_each(|c| self.walk(c, at, parents, out));
    }

    /// The part of the fragment `b` that is asked for.
    fn text(
        &self,
        b: &LayoutBox,
        text: &str,
        parents: &HashSet<NodeId>,
        seen: &dyn Fn(Rect) -> Rect,
        out: &mut Found,
    ) {
        let (elem, style) = match &b.style {
            BoxStyleRef::Node(n) => (*n, self.styled.get(*n)),
            BoxStyleRef::Generated { origin, side: side @ PseudoElement::FirstLine } => {
                (*origin, self.styled.pseudo_style(*origin, side.clone()))
            }
            _ => return,
        };
        let Some(style) = style.filter(|_| parents.contains(&elem)) else { return };
        let preserve = matches!(
            style.white_space,
            WhiteSpace::Pre | WhiteSpace::PreWrap | WhiteSpace::BreakSpaces
        );
        let (r, feats) = (b.dimensions.content, style.run_features(b.form));
        let cursor = out.cursors.entry(elem).or_insert_with(|| TextCursor::new(self.doc, elem));
        let tab = text.is_empty() && r.width > 0.0;
        let spaces = if preserve { cursor.spaces(self.doc, out.before.is_none(), tab, text.is_empty() && !tab) } else { Default::default() };
        let read = cursor.read(self.doc, text, preserve);
        let spaced = !spaces.0.is_empty();
        if spaced {
            self.spaces(b, style, spaces, seen, out);
        }
        // (Spaces alone are a fragment without text, after them.)
        let Some((node, bounds)) = read else { return };
        let (first, last) = (bounds[0], bounds[bounds.len() - 1]);
        let width = |t: &str| self.measurer.measure(t, &font_query(style, &feats));
        // The space before it on the line, which is in no fragment: of the text before
        // when that ends in one.
        if let Some((n, end, p)) = out.before.replace((node, last, r)).filter(|_| !spaced) {
            let (left, gap) = (p.x + p.width, r.x - p.x - p.width);
            let rest = if n == node { first } else { self.length(n) };
            if gap > 0.0 && n == node {
                self.part(n, (end, rest), &|_| gap, Rect { x: left, width: gap, ..r }, seen, out);
            } else if gap > 0.0 && end < rest {
                let space = width(" ").min(gap);
                let at = Rect { x: left, width: space, ..p };
                self.part(n, (end, rest), &|_| space, at, seen, out);
            } else if gap > 0.0 && first > 0 {
                let space = width(" ").min(gap);
                let at = Rect { x: r.x - space, width: space, ..r };
                self.part(node, (0, first), &|_| space, at, seen, out);
            }
        }
        let x = |offset: u32| {
            let chars = bounds.iter().rposition(|&b| b <= offset).unwrap_or(0);
            width(text.char_indices().nth(chars).map_or(text, |(i, _)| &text[..i])).min(r.width)
        };
        self.part(node, (first, last), &x, r, seen, out);
    }

    /// E156-M5: the preserved spaces before the fragment `b`, or at the end of the line
    /// before when it broke there (`wrapped`), and `b` if it is a tab.
    fn spaces(
        &self,
        b: &LayoutBox,
        style: &ComputedStyle,
        (spaces, wrapped): (Vec<(NodeId, u32, u32)>, bool),
        seen: &dyn Fn(Rect) -> Rect,
        out: &mut Found,
    ) {
        let (r, feats) = (b.dimensions.content, style.run_features(b.form));
        let space = self.measurer.measure(" ", &font_query(style, &feats));
        let count = spaces.iter().map(|s| s.2).sum::<u32>() as f32;
        let line = out.ended.filter(|_| wrapped);
        let mut x = line.map_or(r.x - count * space, |l| l.x + l.width);
        for (node, from, count) in spaces {
            if count == 0 {
                let at = |offset: u32| if offset > from { r.width } else { 0.0 };
                self.part(node, (from, from + 1), &at, r, seen, out);
                out.before = Some((node, from + 1, r));
                continue;
            }
            let at = |offset: u32| offset.saturating_sub(from).min(count) as f32 * space;
            let part = Rect { x, width: count as f32 * space, ..line.unwrap_or(r) };
            self.part(node, (from, from + count), &at, part, seen, out);
            if line.is_none() {
                out.before = Some((node, from + count, part));
            }
            x += part.width;
        }
    }

    fn length(&self, n: NodeId) -> u32 {
        match self.doc.kind(n) {
            NodeKind::Text(t) => t.encode_utf16().count() as u32,
            _ => 0,
        }
    }

    /// What of the characters `first..last` of `node`, laid out in `r`, is asked for.
    /// `x`: how far from the left of `r` an offset is.
    fn part(
        &self,
        node: NodeId,
        (first, last): (u32, u32),
        x: &dyn Fn(u32) -> f32,
        r: Rect,
        seen: &dyn Fn(Rect) -> Rect,
        out: &mut Found,
    ) {
        let Some(&(from, to)) = self.texts.get(&node) else { return };
        let rects = out.rects.entry(node).or_default();
        if from == to {
            // A caret: at the nearest character, the start of a line rather than the
            // end of the one before.
            let off = first.saturating_sub(from).max(from.saturating_sub(last));
            if out.caret.is_none_or(|c| off <= c) {
                out.caret = Some(off);
                *rects = vec![seen(Rect { x: r.x + x(from), width: 0.0, ..r })];
            }
            return;
        }
        if from >= last || to <= first {
            return;
        }
        let left = r.x + if from <= first { 0.0 } else { x(from) };
        let right = r.x + if to >= last { r.width } else { x(to) };
        let mut part = Rect { x: left, width: (right - left).max(0.0), ..r };
        if let Some((n, l)) = out.last {
            // One text on a line has one rectangle.
            let beside = part.y == l.y && part.height == l.height;
            if n == node && beside && part.x >= l.x + l.width - 0.1 {
                part = Rect { x: l.x, width: part.x + part.width - l.x, ..part };
                rects.pop();
            }
        }
        out.last = Some((node, part));
        rects.push(seen(part));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{layout, DefaultMeasurer, NoImages};

    #[test]
    fn text_that_is_not_there_is_not_found() {
        let doc = starfish_html::parse("<p>ab");
        let p = doc.children(doc.children(doc.children(doc.root())[0])[1])[0];
        let mut cursor = TextCursor::new(&doc, p);
        assert!(cursor.read(&doc, "abc", false).is_none());
        assert!(cursor.read(&doc, "ab", false).is_none());
    }

    #[test]
    fn a_range_in_text_and_the_elements_in_it() {
        let html = "<div id=d><b>one two</b> three<p id=p>x</p></div>";
        let doc = starfish_html::parse(html);
        let mut all = vec![doc.root()];
        let mut i = 0;
        while let Some(&n) = all.get(i) {
            all.extend(doc.children(n));
            i += 1;
        }
        let css = "body,p{margin:0} div{width:60px} b{font-weight:400}";
        let styled = starfish_style::style_tree(&doc, &[starfish_css::parse_stylesheet(css)]);
        let root = layout(&doc, &styled, 300.0, &DefaultMeasurer, &NoImages);
        let text = |t: &str| {
            let is = |n: &&NodeId| matches!(doc.kind(**n), NodeKind::Text(s) if s == t);
            *all.iter().find(is).unwrap()
        };
        let (one, p) = (text("one two"), doc.parent(text("x")).unwrap());
        let up = |n| std::iter::successors(doc.parent(n), |&n| doc.parent(n));
        let found = |texts: &[(NodeId, (u32, u32))]| {
            let texts = texts.iter().copied().collect();
            let c = Contents {
                doc: &doc,
                styled: &styled,
                measurer: &DefaultMeasurer,
                elements: HashSet::from([p]),
                around: up(p).chain(doc.parent(one)).collect(),
                texts,
            };
            c.rects(&root)
        };
        let whole = &found(&[(one, (0, 7))])[&one];
        let part = &found(&[(one, (4, 7))])[&one];
        let caret = &found(&[(one, (4, 4))])[&one];
        assert_eq!((whole.len(), part.len(), caret.len()), (1, 1, 1));
        assert!(part[0].x > whole[0].x && part[0].width < whole[0].width);
        assert_eq!((caret[0].x, caret[0].width), (part[0].x, 0.0));
        assert_eq!(found(&[])[&p][0].width, 60.0);
    }
}
