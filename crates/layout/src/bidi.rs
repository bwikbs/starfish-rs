//! E159-M3: the visual order of what is on a line (UAX #9, CSS Writing Modes 4 §2.4):
//! text, the spaces between, atomic inlines and the edges of inline boxes.

use starfish_dom::{Document, NodeId};
use starfish_style::{ComputedStyle, Direction, Display, StyledTree, UnicodeBidi};
use unicode_bidi::{bidi_class, BidiClass, Level, ParagraphBidiInfo};

use crate::boxtree::{BoxStyleRef, LayoutBox};
use crate::inline::{font_query, is_edge, is_left_edge, lookup_style, PlacedItem};
use crate::measure::TextMeasurer;

/// The block whose lines are put in order.
pub(crate) struct Bidi<'a> {
    pub doc: &'a Document,
    pub styled: &'a StyledTree,
    pub m: &'a dyn TextMeasurer,
    pub container: NodeId,
    pub style: &'a ComputedStyle,
    pub dir: Direction,
}

/// What stands on the line, with the element it is in: an item, or a space so wide.
enum Token {
    Item(PlacedItem),
    Space(Option<NodeId>, f32),
}

/// The characters that start what `unicode-bidi` says, and those that end it.
fn controls(s: &ComputedStyle) -> (&'static str, &'static str) {
    let rtl = s.direction == Direction::Rtl;
    let pick = |r, l| if rtl { r } else { l };
    match s.unicode_bidi {
        UnicodeBidi::Normal => ("", ""),
        UnicodeBidi::Embed => (pick("\u{202B}", "\u{202A}"), "\u{202C}"),
        UnicodeBidi::BidiOverride => (pick("\u{202E}", "\u{202D}"), "\u{202C}"),
        UnicodeBidi::Isolate => (pick("\u{2067}", "\u{2066}"), "\u{2069}"),
        UnicodeBidi::IsolateOverride => (pick("\u{2067}\u{202E}", "\u{2066}\u{202D}"), "\u{202C}\u{2069}"),
        UnicodeBidi::Plaintext => ("\u{2068}", "\u{2069}"),
    }
}

/// The character that looks like `c` from the other side.
// shortcut: the usual brackets, not all of BidiMirroring.txt.
fn mirrored(c: char) -> char {
    const PAIRS: [(char, char); 14] = [
        ('(', ')'), ('[', ']'), ('{', '}'), ('<', '>'), ('«', '»'), ('‹', '›'), ('≤', '≥'),
        ('（', '）'), ('［', '］'), ('｛', '｝'), ('「', '」'), ('『', '』'), ('《', '》'), ('〈', '〉'),
    ];
    let other = |&(a, b): &(char, char)| if a == c { Some(b) } else { (b == c).then_some(a) };
    PAIRS.iter().find_map(other).unwrap_or(c)
}

/// The direction the first letter of `text` has.
pub(crate) fn plaintext(text: &str) -> Direction {
    match ParagraphBidiInfo::new(text, None).paragraph_level.is_rtl() {
        true => Direction::Rtl,
        false => Direction::Ltr,
    }
}

impl Bidi<'_> {
    /// Whether text in `n` can be out of its logical order whatever it is.
    pub fn turns(&self, n: NodeId) -> bool {
        self.isolates(n).next().is_some()
    }

    /// `n` and the elements around it in the block with a `unicode-bidi`.
    fn isolates(&self, n: NodeId) -> impl Iterator<Item = (NodeId, &ComputedStyle)> {
        std::iter::successors(Some(n), |&n| self.doc.parent(n))
            .take_while(|&n| n != self.container)
            .map_while(|n| Some((n, self.styled.get(n).filter(|s| s.display == Display::Inline)?)))
            .filter(|(_, s)| s.unicode_bidi != UnicodeBidi::Normal)
    }

    fn holds(&self, element: NodeId, n: NodeId) -> bool {
        std::iter::successors(Some(n), |&n| self.doc.parent(n)).any(|n| n == element)
    }

    /// The items of a line in visual order, placed from `start` on.
    pub fn reorder(&self, line: Vec<PlacedItem>, atomics: &[LayoutBox], start: f32) -> Vec<PlacedItem> {
        let node = |i: &PlacedItem| match i {
            PlacedItem::Word { style_ref, .. } => style_ref.node(),
            PlacedItem::Atomic { atom, .. } => atomics[*atom].style.node(),
        };
        let edge = |i: &PlacedItem| matches!(i, PlacedItem::Atomic { atom, .. } if is_edge(&atomics[*atom]));
        let empty = |i: &PlacedItem| {
            let own = node(i);
            !line.iter().any(|k| {
                !edge(k) && self.holds(own, node(k))
                    || matches!(k, PlacedItem::Word { space_from: Some(n), .. } | PlacedItem::Atomic { space_from: Some(n), .. } if self.holds(own, *n))
            })
        };
        // The edges of a box go around what is in it, wherever that is.
        let around: Vec<bool> = line.iter().map(|i| edge(i) && !empty(i)).collect();

        // The text of the line; for each token where it starts there.
        let mut text = String::new();
        let mut open: Vec<(NodeId, &str)> = Vec::new();
        if matches!(self.style.unicode_bidi, UnicodeBidi::BidiOverride | UnicodeBidi::IsolateOverride) {
            text.push(if self.dir == Direction::Rtl { '\u{202E}' } else { '\u{202D}' });
        }
        let mut tokens: Vec<(NodeId, usize, Token)> = Vec::new();
        let mut edges: Vec<(NodeId, PlacedItem)> = Vec::new();
        let mut right = start;
        // Go into the elements around `n`, and out of the others.
        let enter = |text: &mut String, open: &mut Vec<(NodeId, &str)>, n: NodeId| {
            let mut chain: Vec<_> = self.isolates(n).collect();
            chain.reverse();
            let same = open.iter().zip(&chain).take_while(|(a, b)| a.0 == b.0).count();
            open.drain(same..).rev().for_each(|o| text.push_str(o.1));
            for (n, s) in &chain[same..] {
                let (from, to) = controls(s);
                text.push_str(from);
                open.push((*n, to));
            }
        };
        for (item, around) in line.into_iter().zip(around) {
            let (PlacedItem::Word { x, space_from, .. } | PlacedItem::Atomic { x, space_from, .. }) = &item;
            let (n, from, gap) = (node(&item), *space_from, x - right);
            right = item.right_edge();
            if gap != 0.0 {
                let n = from.unwrap_or(n);
                enter(&mut text, &mut open, n);
                tokens.push((n, text.len(), Token::Space(from, gap)));
                text.push(' ');
            }
            if around {
                edges.push((n, item));
                continue;
            }
            // (An atomic inline is outside of what its own `unicode-bidi` is about.)
            let outer = match &item {
                PlacedItem::Word { .. } => n,
                PlacedItem::Atomic { .. } => self.doc.parent(n).unwrap_or(n),
            };
            enter(&mut text, &mut open, outer);
            let at = text.len();
            match &item {
                PlacedItem::Word { text: t, .. } if !t.is_empty() => text.push_str(t),
                PlacedItem::Word { width, .. } if *width > 0.0 => text.push('\t'),
                PlacedItem::Atomic { atom, .. } if !atomics[*atom].oof_on_line => text.push('\u{FFFC}'),
                _ => text.push('\u{200B}'),
            }
            tokens.push((n, at, Token::Item(item)));
        }
        open.iter().rev().for_each(|o| text.push_str(o.1));
        if text.is_empty() {
            return edges.into_iter().map(|e| e.1).collect();
        }

        let base = if self.dir == Direction::Rtl { Level::rtl() } else { Level::ltr() };
        let info = ParagraphBidiInfo::new(&text, Some(base));
        let by_byte = info.reordered_levels(0..text.len());
        let mut levels = Vec::new();
        let mut pieces: Vec<(NodeId, Option<Token>)> = Vec::new();
        for (n, at, token) in tokens {
            match token {
                Token::Item(PlacedItem::Word { text, style_ref, y, x, width, spaces_before, space_w, half, space_from })
                    if !text.is_empty() =>
                {
                    let level = |i: usize| by_byte[at + i];
                    let mut cuts: Vec<usize> = text.char_indices().map(|c| c.0).filter(|&i| i > 0).collect();
                    cuts.retain(|&i| level(i) != level(text[..i].char_indices().next_back().map_or(0, |c| c.0)));
                    cuts.push(text.len());
                    let (whole, mut from) = (cuts.len() == 1, 0);
                    for to in cuts {
                        let (piece, level) = (&text[from..to], level(from));
                        from = to;
                        let style = lookup_style(&style_ref, self.styled, self.style);
                        let feats = style.run_features(half);
                        let width = if whole { width } else { self.m.measure(piece, &font_query(style, &feats)) };
                        // Shaping goes by the letters: without any from right to left, turn it here.
                        let strong = |c: char| matches!(bidi_class(c), BidiClass::R | BidiClass::AL);
                        let piece = match level.is_rtl() && !piece.contains(strong) {
                            true => piece.chars().rev().map(mirrored).collect(),
                            false => piece.to_string(),
                        };
                        let style_ref = style_ref.clone();
                        let word = PlacedItem::Word { text: piece, style_ref, y, x, width, spaces_before, space_w, half, space_from };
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
        // The edges, those of the inner boxes first.
        edges.sort_by_key(|(n, _)| std::cmp::Reverse(std::iter::successors(Some(*n), |&n| self.doc.parent(n)).count()));
        for (n, item) in edges {
            let left = matches!(&item, PlacedItem::Atomic { atom, .. } if is_left_edge(&atomics[*atom]));
            let within = |&i: &usize| self.holds(n, pieces[i].0);
            let at = match left {
                true => order.iter().position(within).unwrap_or(0),
                false => order.iter().rposition(within).map_or(order.len(), |i| i + 1),
            };
            order.insert(at, pieces.len());
            pieces.push((n, Some(Token::Item(item))));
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
                    let (PlacedItem::Word { x, space_from, .. } | PlacedItem::Atomic { x, space_from, .. }) = &mut item;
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
                half: false,
                space_from: Some(n),
            });
        }
        out
    }
}
