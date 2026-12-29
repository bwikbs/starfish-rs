//! The text of a document as it reads on the page: `innerText` (E109-M1) and what a
//! copy takes (E191-M3).
// shortcut: a line ends only at a block boundary, a `<br>` or a preserved
// newline (no wrapping), an inline-block is inline, and `capitalize` sees
// one text node at a time; lay the text out when a page needs the lines as
// drawn.

use std::collections::HashMap;

use starfish_dom::{Document, NodeId, NodeKind};
use starfish_style::{Display, StyledTree, Visibility};

/// The text of what is in `id`.
pub fn rendered_text(doc: &Document, tree: &StyledTree, id: NodeId) -> String {
    let mut found = Found::default();
    collect(doc, tree, id, None, &mut found);
    join(&found.pieces, false).0
}

/// The text of the document's selection.
pub fn selected_text(doc: &Document, tree: &StyledTree) -> String {
    let ranges = doc.selected_ranges();
    let Some(&(_, first, _)) = ranges.first() else { return String::new() };
    let taken: HashMap<_, _> = ranges.iter().map(|&(n, from, to)| (n, (from as usize, to as usize))).collect();
    let mut found = Found::default();
    collect(doc, tree, doc.root(), Some(&taken), &mut found);
    let Some((from, to)) = found.text else { return String::new() };
    // A space at either end is a selected one, unless its line starts there.
    let (mut text, space) = join(&found.pieces[from..to], first > 0);
    if space {
        text.push(' ');
    }
    text
}

/// A piece of rendered text: a character (and whether CSS may collapse it),
/// or a number of required line breaks.
enum Piece {
    Char(char, bool),
    Breaks(u8),
}

#[derive(Default)]
struct Found {
    pieces: Vec<Piece>,
    /// Those from the first piece of a text to its last.
    text: Option<(usize, usize)>,
}

/// `taken`: only these texts (UTF-16 from, to), and what is between them.
fn collect(doc: &Document, tree: &StyledTree, id: NodeId, taken: Option<&HashMap<NodeId, (usize, usize)>>, out: &mut Found) {
    for c in doc.children(id) {
        match doc.kind(c) {
            NodeKind::Text(t) => {
                let Some(s) = tree.get(id).filter(|s| s.visibility == Visibility::Visible) else { continue };
                let part = match taken.map(|taken| taken.get(&c)) {
                    Some(None) => continue,
                    Some(Some(&(from, to))) => {
                        let units: Vec<u16> = t.encode_utf16().collect();
                        Some(String::from_utf16_lossy(units.get(from..to).unwrap_or_default()))
                    }
                    None => None,
                };
                let (spaces, newlines) = (s.white_space.collapses(), !s.white_space.preserves_newlines());
                let from = out.pieces.len();
                for ch in crate::transform_node_text(doc, tree, c, part.as_deref().unwrap_or(t)).chars() {
                    out.pieces.push(match ch {
                        '\r' | '\n' if !newlines => Piece::Char('\n', false),
                        '\r' | '\n' => Piece::Char(' ', true),
                        ' ' | '\t' | '\x0c' if spaces => Piece::Char(' ', true),
                        ch => Piece::Char(ch, false),
                    });
                }
                out.text = Some((out.text.map_or(from, |t| t.0), out.pieces.len()));
            }
            NodeKind::Element(e) => {
                let Some(s) = tree.get(c).filter(|s| s.display != Display::None) else { continue };
                let tag = e.name.as_str();
                if tag == "br" {
                    out.pieces.push(Piece::Char('\n', false));
                    continue;
                }
                if matches!(tag, "select" | "textarea" | "input" | "img" | "video" | "audio" | "canvas" | "iframe") {
                    continue;
                }
                let block = matches!(
                    s.display,
                    Display::Block | Display::Flex | Display::Grid | Display::Table | Display::TableCaption | Display::FlowRoot
                );
                let breaks = if tag == "p" { 2 } else { u8::from(block) };
                if breaks > 0 {
                    out.pieces.push(Piece::Breaks(breaks));
                }
                collect(doc, tree, c, taken, out);
                if breaks > 0 {
                    out.pieces.push(Piece::Breaks(breaks));
                }
                let next = std::iter::successors(doc.next_sibling(c), |&n| doc.next_sibling(n));
                let followed = |d: Display| next.clone().any(|n| tree.get(n).is_some_and(|s| s.display == d));
                if s.display == Display::TableCell && followed(Display::TableCell) {
                    out.pieces.push(Piece::Char('\t', false));
                } else if s.display == Display::TableRow && followed(Display::TableRow) {
                    out.pieces.push(Piece::Char('\n', false));
                }
            }
            _ => {}
        }
    }
}

/// The pieces as a string: collapsible spaces go after another one, at a
/// line's start and at its end; runs of required line breaks become the most
/// of them, and none at either end. `within`: the first piece is not at the
/// start of a line. Also whether a space is left at the end.
fn join(pieces: &[Piece], within: bool) -> (String, bool) {
    let mut out = String::new();
    let mut breaks = 0u8; // pending required line breaks
    let mut line_start = !within;
    let mut space = false; // a collapsible space is pending
    for p in pieces {
        match *p {
            Piece::Breaks(n) => {
                space = false;
                line_start = true;
                breaks = breaks.max(n);
            }
            Piece::Char(' ', true) => space |= !line_start,
            Piece::Char(ch, _) => {
                if breaks > 0 {
                    if !out.is_empty() {
                        out.extend(std::iter::repeat_n('\n', usize::from(breaks)));
                    }
                    breaks = 0;
                }
                if space && ch != '\n' {
                    out.push(' ');
                }
                space = false;
                out.push(ch);
                line_start = ch == '\n';
            }
        }
    }
    (out, space)
}
