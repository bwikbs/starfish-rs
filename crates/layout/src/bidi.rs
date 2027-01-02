//! E159-M3: the visual order of what is on a line (UAX #9, CSS Writing Modes 4 §2.4):
//! text, the spaces between, atomic inlines and the edges of inline boxes.

use std::collections::{HashMap, HashSet};

use starfish_dom::{Document, NodeId};
use starfish_style::{ComputedStyle, Direction, Display, PseudoElement, StyledTree, UnicodeBidi};
use unicode_bidi::{bidi_class, BidiClass, Level, ParagraphBidiInfo};

use crate::boxtree::{BoxStyleRef, LayoutBox};
use crate::inline::{font_query, is_edge, is_left_edge, lookup_style, PlacedItem};
use crate::measure::TextMeasurer;

/// The block whose lines are put in order.
#[derive(Clone, Copy)]
pub(crate) struct Bidi<'a> {
    pub doc: &'a Document,
    pub styled: &'a StyledTree,
    pub m: &'a dyn TextMeasurer,
    pub container: NodeId,
    pub style: &'a ComputedStyle,
    pub dir: Direction,
    /// E236-M5: what the first item, a list marker, has as its `unicode-bidi` and direction.
    pub marker: Option<(UnicodeBidi, Direction)>,
}

/// What stands on the line, with the element it is in: an item, or a space so wide.
enum Token {
    Item(PlacedItem),
    Space(Option<NodeId>, f32),
}

/// The characters that start what `unicode-bidi` says, and those that end it.
fn controls(bidi: UnicodeBidi, dir: Direction) -> (&'static str, &'static str) {
    let rtl = dir == Direction::Rtl;
    let pick = |r, l| if rtl { r } else { l };
    match bidi {
        UnicodeBidi::Normal => ("", ""),
        UnicodeBidi::Embed => (pick("\u{202B}", "\u{202A}"), "\u{202C}"),
        UnicodeBidi::BidiOverride => (pick("\u{202E}", "\u{202D}"), "\u{202C}"),
        UnicodeBidi::Isolate => (pick("\u{2067}", "\u{2066}"), "\u{2069}"),
        UnicodeBidi::IsolateOverride => (
            pick("\u{2067}\u{202E}", "\u{2066}\u{202D}"),
            "\u{202C}\u{2069}",
        ),
        UnicodeBidi::Plaintext => ("\u{2068}", "\u{2069}"),
    }
}

/// The character that looks like `c` from the other side.
// shortcut: the usual brackets, not all of BidiMirroring.txt.
fn mirrored(c: char) -> char {
    const PAIRS: [(char, char); 14] = [
        ('(', ')'),
        ('[', ']'),
        ('{', '}'),
        ('<', '>'),
        ('«', '»'),
        ('‹', '›'),
        ('≤', '≥'),
        ('（', '）'),
        ('［', '］'),
        ('｛', '｝'),
        ('「', '」'),
        ('『', '』'),
        ('《', '》'),
        ('〈', '〉'),
    ];
    let other = |&(a, b): &(char, char)| {
        if a == c {
            Some(b)
        } else {
            (b == c).then_some(a)
        }
    };
    PAIRS.iter().find_map(other).unwrap_or(c)
}

/// The direction the first letter of `text` has.
pub(crate) fn plaintext(text: &str) -> Direction {
    match ParagraphBidiInfo::new(text, None).paragraph_level.is_rtl() {
        true => Direction::Rtl,
        false => Direction::Ltr,
    }
}

/// `text` from its end to its start; marks stay after the letter they are on.
fn turned(text: &str) -> String {
    let mut to = text.len();
    let mut out = String::with_capacity(to);
    for (at, c) in text.char_indices().rev() {
        if bidi_class(c) != BidiClass::NSM || at == 0 {
            out.push(mirrored(c));
            out.push_str(&text[at + c.len_utf8()..to]);
            to = at;
        }
    }
    out
}

impl Bidi<'_> {
    /// Whether text with this style can be out of its logical order whatever it is.
    pub fn turns(&self, r: &BoxStyleRef) -> bool {
        self.pseudo(r).is_some() || self.isolates(r.node()).next().is_some()
    }

    /// E236-M5: the style of the `::before` or `::after` that `r` is, if that has a
    /// `unicode-bidi`.
    fn pseudo(&self, r: &BoxStyleRef) -> Option<&ComputedStyle> {
        let BoxStyleRef::Generated { origin, side: side @ (PseudoElement::Before | PseudoElement::After) } = r else { return None };
        self.styled.pseudo_style(*origin, side.clone()).filter(|s| s.display == Display::Inline && s.unicode_bidi != UnicodeBidi::Normal)
    }

    /// `n` and the elements around it in the block with a `unicode-bidi`.
    fn isolates(&self, n: NodeId) -> impl Iterator<Item = (NodeId, &ComputedStyle)> {
        std::iter::successors(Some(n), |&n| self.doc.composed_parent(n))
            .take_while(|&n| n != self.container)
            .map_while(|n| Some((n, self.styled.get(n)?)))
            .take_while(|(_, s)| matches!(s.display, Display::Inline | Display::Contents))
            .filter(|(_, s)| s.display == Display::Inline && s.unicode_bidi != UnicodeBidi::Normal)
    }

    /// `n` and the elements around it, up to the block.
    fn around(&self, n: NodeId) -> impl Iterator<Item = NodeId> + '_ {
        std::iter::successors(Some(n), |&n| self.doc.composed_parent(n))
            .take_while(|&n| n != self.container)
    }

    /// E208-M3: the first or the `last` letter on a line that has a direction, for what is
    /// at the end of the line before it or at the start of the one after.
    // shortcut: `None` where that is in an element with a `unicode-bidi`; keep the levels of
    // the whole paragraph when text shows it.
    pub fn strong(&self, line: &[PlacedItem], last: bool) -> Option<char> {
        let letter = |item: &PlacedItem| match item {
            PlacedItem::Word { text, style_ref, .. } => {
                let strong = |c: &char| {
                    matches!(bidi_class(*c), BidiClass::L | BidiClass::R | BidiClass::AL)
                };
                let found = if last { text.chars().rev().find(strong) } else { text.chars().find(strong) };
                found.map(|c| (c, self.turns(style_ref)))
            }
            PlacedItem::Atomic { .. } => None,
        };
        let found = if last { line.iter().rev().find_map(letter) } else { line.iter().find_map(letter) };
        found.filter(|f| !f.1).map(|f| f.0)
    }

    /// The items of a line in visual order, placed from `start` on; `beside`: the letters
    /// before and after it in its paragraph ([`Bidi::strong`]).
    pub fn reorder(
        &self,
        line: Vec<PlacedItem>,
        atomics: &[LayoutBox],
        start: f32,
        beside: (Option<char>, Option<char>),
    ) -> Vec<PlacedItem> {
        let node = |i: &PlacedItem| match i {
            PlacedItem::Word { style_ref, .. } => style_ref.node(),
            PlacedItem::Atomic { atom, .. } => atomics[*atom].style.node(),
        };
        let edge = |i: &PlacedItem| matches!(i, PlacedItem::Atomic { atom, .. } if is_edge(&atomics[*atom]));
        // What there are pieces of, below: the items, and the spaces with a width.
        let mut full: HashSet<NodeId> = HashSet::new();
        let mut right = start;
        for i in &line {
            let (PlacedItem::Word { x, space_from, .. } | PlacedItem::Atomic { x, space_from, .. }) =
                i;
            let space = (x - right != 0.0).then(|| space_from.unwrap_or(node(i)));
            right = i.right_edge();
            for n in space.into_iter().chain((!edge(i)).then(|| node(i))) {
                self.around(n)
                    .take_while(|&n| full.insert(n))
                    .for_each(drop);
            }
        }
        // The edges of a box go around what is in it, wherever that is.
        let around: Vec<bool> = line
            .iter()
            .map(|i| edge(i) && full.contains(&node(i)))
            .collect();

        // The text of the line; for each token where it starts there.
        let mut text: String = beside.0.into_iter().collect();
        let from = text.len();
        let mut open: Vec<(BoxStyleRef, &str)> = Vec::new();
        if matches!(
            self.style.unicode_bidi,
            UnicodeBidi::BidiOverride | UnicodeBidi::IsolateOverride
        ) {
            text.push(if self.dir == Direction::Rtl {
                '\u{202E}'
            } else {
                '\u{202D}'
            });
        }
        let mut tokens: Vec<(NodeId, usize, Token)> = Vec::new();
        let mut edges: Vec<(NodeId, PlacedItem)> = Vec::new();
        let mut right = start;
        // Go into the elements around what has the style `r`, and out of the others.
        let enter = |text: &mut String, open: &mut Vec<(BoxStyleRef, &str)>, r: BoxStyleRef| {
            let n = r.node();
            let pseudo = self.pseudo(&r).map(|s| (r, s));
            let mut chain: Vec<_> = pseudo.into_iter().chain(self.isolates(n).map(|(n, s)| (BoxStyleRef::Node(n), s))).collect();
            chain.reverse();
            let same = open
                .iter()
                .zip(&chain)
                .take_while(|(a, b)| a.0 == b.0)
                .count();
            open.drain(same..).rev().for_each(|o| text.push_str(o.1));
            for (n, s) in &chain[same..] {
                let (from, to) = controls(s.unicode_bidi, s.direction);
                text.push_str(from);
                open.push((n.clone(), to));
            }
        };
        let mut marker = self.marker.map(|(bidi, dir)| controls(bidi, dir));
        for (item, around) in line.into_iter().zip(around) {
            let (PlacedItem::Word { x, space_from, .. } | PlacedItem::Atomic { x, space_from, .. }) =
                &item;
            let (n, from, gap) = (node(&item), *space_from, x - right);
            right = item.right_edge();
            if gap != 0.0 {
                let n = from.unwrap_or(n);
                // (One in a pseudo-element says only where that is.)
                let within = match &item {
                    PlacedItem::Word { style_ref, .. } if open.last().is_some_and(|o| o.0 == *style_ref) => style_ref.clone(),
                    _ => BoxStyleRef::Node(n),
                };
                enter(&mut text, &mut open, within);
                tokens.push((n, text.len(), Token::Space(from, gap)));
                text.push(' ');
            }
            if around {
                edges.push((n, item));
                continue;
            }
            // (An atomic inline is outside of what its own `unicode-bidi` is about.)
            let outer = match &item {
                PlacedItem::Word { style_ref, .. } => style_ref.clone(),
                PlacedItem::Atomic { .. } => BoxStyleRef::Node(self.doc.composed_parent(n).unwrap_or(n)),
            };
            enter(&mut text, &mut open, outer);
            let (from, to) = marker.take().unwrap_or_default();
            text.push_str(from);
            let at = text.len();
            match &item {
                PlacedItem::Word { text: t, .. } if !t.is_empty() => text.push_str(t),
                PlacedItem::Word { width, .. } if *width > 0.0 => text.push('\t'),
                PlacedItem::Atomic { atom, .. } if !atomics[*atom].oof_on_line => {
                    text.push('\u{FFFC}')
                }
                _ => text.push('\u{200B}'),
            }
            text.push_str(to);
            tokens.push((n, at, Token::Item(item)));
        }
        open.iter().rev().for_each(|o| text.push_str(o.1));
        let to = text.len();
        text.extend(beside.1);
        if from == to {
            return edges.into_iter().map(|e| e.1).collect();
        }

        let base = if self.dir == Direction::Rtl {
            Level::rtl()
        } else {
            Level::ltr()
        };
        let info = ParagraphBidiInfo::new(&text, Some(base));
        let by_byte = info.reordered_levels(from..to);
        let mut levels = Vec::new();
        let mut pieces: Vec<(NodeId, Option<Token>)> = Vec::new();
        let mut seen = from;
        for (n, at, token) in tokens {
            // E236-M5: where an isolate begins or ends stays there: without it, one goes
            // together with the text beside it.
            for (i, _) in text[seen..at].match_indices(['\u{2066}', '\u{2067}', '\u{2068}', '\u{2069}']) {
                levels.push(by_byte[seen + i]);
                pieces.push((self.container, None));
            }
            seen = at + match &token {
                Token::Item(PlacedItem::Word { text, .. }) => text.len(),
                _ => 0,
            };
            match token {
                Token::Item(PlacedItem::Word {
                    text,
                    style_ref,
                    y,
                    x,
                    width,
                    spaces_before,
                    space_w,
                    form,
                    space_from,
                }) if !text.is_empty() => {
                    let level = |i: usize| by_byte[at + i];
                    let mut cuts: Vec<usize> = text
                        .char_indices()
                        .map(|c| c.0)
                        .filter(|&i| i > 0)
                        .collect();
                    let strong = |c: char| matches!(bidi_class(c), BidiClass::R | BidiClass::AL);
                    // (E208-M3: also where letters that go another way have the same level: they
                    // are shaped apart.)
                    let is_letter = |c: &char| matches!(bidi_class(*c), BidiClass::L | BidiClass::R | BidiClass::AL);
                    let mut way = text.chars().next().filter(is_letter).map(strong);
                    cuts.retain(|&i| {
                        let c = text[i..].chars().next().expect("a letter starts there");
                        let turns = is_letter(&c) && way.replace(strong(c)).is_some_and(|w| w != strong(c));
                        turns || level(i) != level(text[..i].char_indices().next_back().map_or(0, |c| c.0))
                    });
                    cuts.push(text.len());
                    let (whole, mut from) = (cuts.len() == 1, 0);
                    for to in cuts {
                        let (piece, level) = (&text[from..to], level(from));
                        let form = form.cut(&text, from, to);
                        from = to;
                        let style = lookup_style(&style_ref, self.styled, self.style);
                        let feats = style.run_features(form);
                        // Shaping goes by the letters: without any from right to left, turn it here.
                        // (E208-M3: or with some, that `unicode-bidi` puts from left to right.)
                        let piece = match level.is_rtl() != piece.contains(strong) {
                            true => turned(piece),
                            false => piece.to_string(),
                        };
                        let width = if whole {
                            width
                        } else {
                            self.m.measure(&piece, &font_query(style, &feats))
                        };
                        let style_ref = style_ref.clone();
                        let word = PlacedItem::Word {
                            text: piece,
                            style_ref,
                            y,
                            x,
                            width,
                            spaces_before,
                            space_w,
                            form,
                            space_from,
                        };
                        levels.push(level);
                        pieces.push((n, Some(Token::Item(word))));
                    }
                }
                token => {
                    levels.push(by_byte[at]);
                    pieces.push((n, Some(token)));
                }
            }
        }
        let mut order = ParagraphBidiInfo::reorder_visual(&levels);
        // The edges go before the first and after the last piece in their box, those of
        // the inner boxes nearer to it.
        if !edges.is_empty() {
            let mut ends: HashMap<NodeId, (usize, usize)> = HashMap::new();
            for (at, &i) in order.iter().enumerate() {
                for n in self.around(pieces[i].0) {
                    ends.entry(n).or_insert((at, at)).1 = at;
                }
            }
            edges.sort_by_cached_key(|(n, _)| std::cmp::Reverse(self.around(*n).count()));
            let mut beside: Vec<(Vec<usize>, Vec<usize>)> = vec![Default::default(); order.len()];
            for (n, item) in edges {
                let left = matches!(&item, PlacedItem::Atomic { atom, .. } if is_left_edge(&atomics[*atom]));
                let (first, last) = ends[&n];
                match left {
                    true => beside[first].0.push(pieces.len()),
                    false => beside[last].1.push(pieces.len()),
                }
                pieces.push((n, Some(Token::Item(item))));
            }
            let all = order.into_iter().zip(beside);
            order = all
                .flat_map(|(i, (l, r))| l.into_iter().rev().chain([i]).chain(r))
                .collect();
        }

        let mut out: Vec<PlacedItem> = Vec::with_capacity(order.len());
        let (mut cursor, mut space) = (start, None);
        for i in order {
            match pieces[i].1.take() {
                // Those that hang at the end of a line from right to left take no room.
                Some(Token::Space(..)) if out.is_empty() && self.dir == Direction::Rtl => {}
                Some(Token::Space(from, w)) => {
                    cursor += w;
                    space = from.map(|n| (n, cursor));
                }
                Some(Token::Item(mut item)) => {
                    let (PlacedItem::Word { x, space_from, .. }
                    | PlacedItem::Atomic { x, space_from, .. }) = &mut item;
                    (*x, *space_from) = (cursor, space.take().map(|s| s.0));
                    cursor = item.right_edge();
                    out.push(item);
                }
                None => {}
            }
        }
        // Preserved spaces the line starts with, at its right.
        if let Some((n, x)) = space {
            out.push(PlacedItem::Word {
                text: String::new(),
                style_ref: BoxStyleRef::Node(n),
                y: 0.0,
                x,
                width: 0.0,
                spaces_before: 0,
                space_w: 0.0,
                form: Default::default(),
                space_from: Some(n),
            });
        }
        out
    }
}
