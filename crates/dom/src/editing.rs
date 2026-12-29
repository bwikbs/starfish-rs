//! E101-M4: the DOM edits of `contenteditable`: what typing, Backspace /
//! Delete, Enter, the arrow keys and `document.execCommand` do to the tree
//! and to the document selection. Pure functions on a `Document`; the window
//! side (`starfish_paint::Page`) and the script side call the same ones and
//! fire the `beforeinput` / `input` events around them.
//!
//! Positions are `Position`s (UTF-16 offset in a `Text` node, child index
//! elsewhere). Every edit leaves a collapsed selection (the caret) where a
//! browser would; `Format` keeps the range.
// shortcut: blocks and atomic content are told by tag name, not by computed
// `display`, and white space is inserted as typed (a trailing space collapses
// until the next character); go through style when pages restyle their
// editable markup.

use crate::{DocSelection, Document, NodeId, NodeKind, Position};

/// One edit at the selection of an editing host.
#[derive(Clone, Copy)]
pub enum Edit<'a> {
    InsertText(&'a str),
    /// Backspace: the selected range, else the character before the caret.
    DeleteBackward,
    /// Delete: the selected range, else the character after the caret.
    DeleteForward,
    /// E193-M1: Ctrl+Backspace, Ctrl+Delete: the same, but to the end of a word.
    DeleteWordBackward,
    DeleteWordForward,
    /// Enter: split the caret's block (a bare line becomes a `<div>` first).
    InsertParagraph,
    /// Shift+Enter: a `<br>`.
    InsertLineBreak,
    /// Toggle an inline element (`"b"`, `"i"`, `"u"`, `"s"`, `"sub"`,
    /// `"sup"`) around the range.
    Format(&'static str),
    /// E110-M3: a link (`<a href>`) around the range.
    Link(&'a str),
    /// E110-M3: no link around the range.
    Unlink,
    /// E110-M3: an element in place of the range: `<hr>`, or `<img src>`.
    InsertElement(&'static str, &'a str),
    /// E192-M1: copies of these nodes of another document in place of the range.
    InsertNodes(&'a Document, &'a [NodeId]),
}

impl<'a> Edit<'a> {
    /// The `inputType` and `data` of the edit's `beforeinput` / `input`.
    pub fn input_type(&self) -> (&'static str, Option<&'a str>) {
        match *self {
            Edit::InsertText(t) => ("insertText", Some(t)),
            Edit::DeleteBackward => ("deleteContentBackward", None),
            Edit::DeleteForward => ("deleteContentForward", None),
            Edit::DeleteWordBackward => ("deleteWordBackward", None),
            Edit::DeleteWordForward => ("deleteWordForward", None),
            Edit::InsertParagraph => ("insertParagraph", None),
            Edit::InsertLineBreak => ("insertLineBreak", None),
            Edit::Format("b") => ("formatBold", None),
            Edit::Format("i") => ("formatItalic", None),
            Edit::Format("s") => ("formatStrikeThrough", None),
            Edit::Format("sub") => ("formatSubscript", None),
            Edit::Format("sup") => ("formatSuperscript", None),
            Edit::Format(_) => ("formatUnderline", None),
            Edit::Link(_) => ("insertLink", None),
            Edit::Unlink => ("", None),
            Edit::InsertElement("hr", _) => ("insertHorizontalRule", None),
            Edit::InsertElement(..) => ("insertImage", None),
            Edit::InsertNodes(..) => ("", None),
        }
    }
}

/// `host` takes text only.
pub fn plain_text(doc: &Document, host: NodeId) -> bool {
    doc.get_attribute(host, "contenteditable").is_some_and(|v| v.eq_ignore_ascii_case("plaintext-only"))
}

impl Document {
    /// `document.designMode` is "on": the whole document is editable.
    pub fn design_mode(&self) -> bool {
        self.design_mode
    }

    pub fn set_design_mode(&mut self, on: bool) {
        self.design_mode = on;
    }
}

/// What the element's own `contenteditable` attribute says: editable, not
/// editable, or `None` (absent / invalid: inherit).
fn own_state(doc: &Document, n: NodeId) -> Option<bool> {
    let v = doc
        .get_attribute(n, "contenteditable")?
        .to_ascii_lowercase();
    match v.as_str() {
        "" | "true" | "plaintext-only" => Some(true),
        "false" => Some(false),
        _ => None,
    }
}

/// The editing host `node` is editable in: the outermost element of the
/// unbroken editable chain around it (the root element in design mode).
/// `None`: `node` is not editable (e.g. inside a `contenteditable="false"`
/// island).
pub fn editing_host(doc: &Document, node: NodeId) -> Option<NodeId> {
    if doc.is_inert(node) {
        return None; // E108-M5: inert content is not editable
    }
    if doc.design_mode() {
        return doc
            .children(doc.root())
            .into_iter()
            .find(|&c| doc.tag_name(c).is_some());
    }
    let mut host = None;
    for n in std::iter::successors(Some(node), |&n| doc.parent(n)) {
        match own_state(doc, n) {
            Some(true) => host = Some(n),
            Some(false) => break,
            None => {}
        }
    }
    host
}

fn pos(node: NodeId, offset: usize) -> Position {
    Position {
        node,
        offset: offset as u32,
    }
}

fn text(doc: &Document, n: NodeId) -> Option<&str> {
    match doc.kind(n) {
        NodeKind::Text(t) => Some(t),
        _ => None,
    }
}

fn units(doc: &Document, n: NodeId) -> Vec<u16> {
    text(doc, n).map_or(Vec::new(), |t| t.encode_utf16().collect())
}

fn tag_is(doc: &Document, n: NodeId, tag: &str) -> bool {
    doc.tag_name(n) == Some(tag)
}

/// Replace the UTF-16 units `from..to` of a text node.
fn splice(doc: &mut Document, n: NodeId, from: usize, to: usize, with: &str) {
    let mut u = units(doc, n);
    let to = to.min(u.len());
    u.splice(from.min(to)..to, with.encode_utf16());
    doc.set_character_data(n, &String::from_utf16_lossy(&u));
}

fn index_of(doc: &Document, n: NodeId) -> usize {
    let siblings = doc.parent(n).map_or(Vec::new(), |p| doc.children(p));
    siblings.iter().position(|&c| c == n).unwrap_or(0)
}

/// `n` is `ancestor` or inside it.
fn inside(doc: &Document, n: NodeId, ancestor: NodeId) -> bool {
    std::iter::successors(Some(n), |&n| doc.parent(n)).any(|a| a == ancestor)
}

pub(crate) fn is_block(doc: &Document, n: NodeId) -> bool {
    let blocks = [
        "address",
        "article",
        "aside",
        "blockquote",
        "dd",
        "div",
        "dl",
        "dt",
        "figure",
        "footer",
        "h1",
        "h2",
        "h3",
        "h4",
        "h5",
        "h6",
        "header",
        "li",
        "main",
        "nav",
        "ol",
        "p",
        "pre",
        "section",
        "table",
        "td",
        "th",
        "tr",
        "ul",
    ];
    doc.tag_name(n).is_some_and(|t| blocks.contains(&t))
}

/// An element the caret steps over (and a deletion removes) as one unit.
fn is_atomic(doc: &Document, n: NodeId) -> bool {
    let atoms = [
        "br", "img", "hr", "input", "textarea", "select", "button", "iframe", "canvas", "video",
        "audio", "svg", "object", "embed",
    ];
    own_state(doc, n) == Some(false) || doc.tag_name(n).is_some_and(|t| atoms.contains(&t))
}

/// A place the caret stops at: a non-empty text node or an atomic element.
fn is_leaf(doc: &Document, n: NodeId) -> bool {
    is_atomic(doc, n) || text(doc, n).is_some_and(|t| !t.is_empty())
}

/// The block `n` is in: its nearest block ancestor inside `host` (itself,
/// unless atomic), else `host`.
fn block_of(doc: &Document, host: NodeId, n: NodeId) -> NodeId {
    let start = if is_atomic(doc, n) {
        doc.parent(n)
    } else {
        Some(n)
    };
    std::iter::successors(start, |&n| doc.parent(n))
        .take_while(|&a| a != host)
        .find(|&a| is_block(doc, a))
        .unwrap_or(host)
}

/// The subtree of `root` in tree order; atomic elements are not entered
/// unless `all`.
fn preorder(doc: &Document, root: NodeId, all: bool) -> Vec<NodeId> {
    let (mut order, mut stack) = (Vec::new(), vec![root]);
    while let Some(n) = stack.pop() {
        order.push(n);
        if all || n == root || !is_atomic(doc, n) {
            stack.extend(doc.children(n).into_iter().rev());
        }
    }
    order
}

/// Where a boundary point is in `order`: the index of the node it is in (a
/// text node) or before.
fn key(doc: &Document, order: &[NodeId], p: Position) -> Option<usize> {
    let at = |n: NodeId| order.iter().position(|&o| o == n);
    if text(doc, p.node).is_some() {
        return at(p.node);
    }
    match doc.children(p.node).get(p.offset as usize) {
        Some(&child) => at(child),
        None => {
            // After the last child: before whatever follows the subtree.
            let i = at(p.node)? + 1;
            let after = order[i..].iter().position(|&n| !inside(doc, n, p.node));
            Some(after.map_or(order.len(), |k| i + k))
        }
    }
}

/// The selection an edit acts on: (editing host, start, end) in tree order.
/// It is the document selection when both its ends are in one editing host
/// (the one of `hint`, the focused element, when given); else a caret at the
/// start of `hint`'s host. `None`: nothing editable is selected or focused.
// shortcut: O(nodes of the host) per edit (tree order is recomputed); keep
// an order index when typing in huge editable documents lags.
pub fn target(doc: &Document, hint: Option<NodeId>) -> Option<(NodeId, Position, Position)> {
    let hinted = hint.and_then(|h| editing_host(doc, h));
    let clamp = |p: Position| {
        let max = match text(doc, p.node) {
            Some(_) => units(doc, p.node).len(),
            None => doc.children(p.node).len(),
        };
        pos(p.node, (p.offset as usize).min(max))
    };
    if let Some(sel) = doc.selection() {
        let host = editing_host(doc, sel.focus.node);
        let same = host.is_some() && host == editing_host(doc, sel.anchor.node);
        if let Some(host) = host.filter(|_| same && (hinted.is_none() || hinted == host)) {
            let order = preorder(doc, host, false);
            let at = |p: Position| {
                let offset = if text(doc, p.node).is_some() {
                    p.offset
                } else {
                    0
                };
                key(doc, &order, p).map(|k| (k, offset))
            };
            let (a, f) = (clamp(sel.anchor), clamp(sel.focus));
            if let (Some(ka), Some(kf)) = (at(a), at(f)) {
                return Some(if ka <= kf { (host, a, f) } else { (host, f, a) });
            }
        }
    }
    // In design mode nothing needs the focus: the root element is the host.
    let caret = pos(hinted.or_else(|| editing_host(doc, doc.root()))?, 0);
    Some((caret.node, caret, caret))
}

/// The length of the character (one unit, or a surrogate pair) after
/// (`forward`) or before the unit offset `at`.
fn char_len(u: &[u16], at: usize, forward: bool) -> usize {
    let high = |i: usize| u.get(i).is_some_and(|c| (0xD800..0xDC00).contains(c));
    let low = |i: usize| u.get(i).is_some_and(|c| (0xDC00..0xE000).contains(c));
    let pair = if forward {
        high(at) && low(at + 1)
    } else {
        at >= 2 && low(at - 1) && high(at - 2)
    };
    1 + pair as usize
}

/// The caret position one character from `p`: inside a text node, else at
/// the next leaf in that direction — past its first character (or past the
/// atomic element), or just at its edge when a block boundary lies between
/// (so deleting up to there joins the blocks).
fn step(doc: &Document, host: NodeId, p: Position, forward: bool) -> Option<Position> {
    let (u, at) = (units(doc, p.node), p.offset as usize);
    let in_text = text(doc, p.node).is_some();
    if in_text && forward && at < u.len() {
        return Some(pos(p.node, at + char_len(&u, at, true)));
    }
    if in_text && !forward && at > 0 {
        return Some(pos(p.node, at - char_len(&u, at, false)));
    }
    let order = preorder(doc, host, false);
    let k = key(doc, &order, p)?;
    let leaf = |n: &&NodeId| **n != host && is_leaf(doc, **n) && !between_blocks(doc, **n);
    let found = *if forward {
        order.get(k + in_text as usize..)?.iter().find(leaf)?
    } else {
        order[..k].iter().rev().find(leaf)?
    };
    let crossing = block_of(doc, host, p.node) != block_of(doc, host, found);
    if text(doc, found).is_none() {
        let i = index_of(doc, found);
        // E188-M2: the `<br>` that ends a line before a block goes with the join.
        let after = forward != crossing && !(crossing && tag_is(doc, found, "br"));
        return Some(pos(doc.parent(found)?, i + after as usize));
    }
    let u = units(doc, found);
    Some(match (forward, crossing) {
        (true, true) => pos(found, 0),
        (true, false) => pos(found, char_len(&u, 0, true)),
        (false, true) => pos(found, u.len()),
        (false, false) => pos(found, u.len() - char_len(&u, u.len(), false)),
    })
}

/// E193-M1: what is a word with its neighbours: letters and digits, white space, the rest.
pub fn word_class(c: char) -> u8 {
    match c {
        c if c.is_alphanumeric() || c == '_' => 0,
        c if c.is_whitespace() => 1,
        _ => 2,
    }
}

/// The end of the word from `p` on, or its start before `p`; the white space on the way is
/// passed. No further than the next block or element without text.
// shortcut: by character class: a Chinese or a Japanese sentence is one word, and a
// character of two UTF-16 units is of no class; ask `unicode-segmentation` when one is.
fn step_word(doc: &Document, host: NodeId, p: Position, forward: bool) -> Option<Position> {
    let (mut at, mut class) = (p, 1);
    while let Some(to) = step(doc, host, at, forward) {
        let i = if forward { (to.offset as usize).checked_sub(1) } else { Some(to.offset as usize) };
        let c = i.and_then(|i| units(doc, to.node).get(i).copied());
        let same_block = block_of(doc, host, at.node) == block_of(doc, host, to.node);
        let Some(c) = c.filter(|_| same_block) else {
            return Some(if at == p { to } else { at });
        };
        let next = word_class(char::from_u32(c.into()).unwrap_or('.'));
        if class != 1 && next != class {
            break;
        }
        (at, class) = (to, next);
    }
    (at != p).then_some(at)
}

/// E189-M2: where Delete at `p` deletes to. The `<br>` (or newline) that ends a
/// line before a block shows nothing: with it go the edges of the block.
fn step_forward(doc: &Document, host: NodeId, p: Position) -> Option<Position> {
    let to = step(doc, host, p, true)?;
    let i = (to.offset as usize).checked_sub(1);
    let line_end = i.is_some_and(|i| match text(doc, to.node) {
        Some(_) => units(doc, to.node)[i..] == [10],
        None => doc.children(to.node).get(i).is_some_and(|&n| tag_is(doc, n, "br")),
    });
    let block = |p: Position| block_of(doc, host, p.node);
    let next = step(doc, host, to, true).filter(|&n| line_end && block(to) == block(p) && block(n) != block(p));
    Some(next.unwrap_or(to))
}

/// E109-M5: a white-space-only text node next to a block (source
/// indentation between paragraphs): it shows nothing, so the caret skips it.
fn between_blocks(doc: &Document, n: NodeId) -> bool {
    text(doc, n).is_some_and(|t| t.chars().all(|c| matches!(c, ' ' | '\t' | '\n' | '\r')))
        && [doc.prev_sibling(n), doc.next_sibling(n)].into_iter().flatten().any(|s| is_block(doc, s))
}

/// The computed `white-space` of the start's and the end's block of a deletion
/// and of the elements the end and the start are in, as the embedder knows it
/// (E109-M5, E188-M1, E189-M1).
pub type WhiteSpace = Option<[String; 4]>;

fn collapses(ws: &str) -> bool {
    matches!(ws, "normal" | "nowrap" | "pre-line")
}

fn keeps_newlines(ws: &str) -> bool {
    matches!(ws, "pre" | "pre-wrap" | "pre-line" | "break-spaces")
}

/// Remove the content between two points (`s` before `e`) of `host`, joining
/// the blocks they were in. Returns where the caret is left.
fn delete_range(doc: &mut Document, host: NodeId, s: Position, e: Position) -> Position {
    let p = delete_joining(doc, host, s, e, &None);
    let block = block_of(doc, host, p.node);
    keep_open(doc, host, block);
    p
}

const NBSP: u16 = 0xA0;

/// A space that is one with those next to it, where white space collapses.
fn is_blank(c: u16) -> bool {
    matches!(c, 9 | 10 | 13 | 32)
}

/// E189-M1: the white space of a text node just before (or after) an offset:
/// how many units it has, and how many spaces of it show.
fn blanks(doc: &Document, host: NodeId, p: Position, ws: &str, before: bool) -> (usize, usize) {
    let u = units(doc, p.node);
    let (left, right) = u.split_at((p.offset as usize).min(u.len()));
    let space = |c: &&u16| **c == NBSP || is_blank(**c) && !(ws == "pre-line" && **c == 10);
    let (start, end) = line_edges(doc, host, p.node);
    let run: Vec<u16> = match before {
        true => left.iter().rev().take_while(space).copied().collect(),
        false => right.iter().take_while(space).copied().collect(),
    };
    let raw = run.len();
    // Those at the start or the end of a line show nothing.
    let count = |run: &mut dyn Iterator<Item = &u16>, hidden: bool| {
        run.fold((0, hidden), |(n, blank), &c| (n + (c == NBSP || !blank) as usize, is_blank(c))).0
    };
    let line = |rest: &[u16], c: Option<&u16>, edge: bool| rest.len() == raw && edge || c == Some(&10);
    let shown = if before {
        let c = left.len().checked_sub(raw + 1).map(|i| &left[i]);
        count(&mut run.iter().rev(), line(left, c, start))
    } else {
        let n = count(&mut run.iter().rev(), line(right, right.get(raw), end));
        let hidden = left.is_empty() && start && run.first().is_some_and(|&c| is_blank(c));
        n.saturating_sub(hidden as usize)
    };
    (raw, shown)
}

/// Whether a collapsible space at the start, and at the end, of the text node
/// `n` would not show: a line starts (ends) there, or a space is next to it.
fn line_edges(doc: &Document, host: NodeId, n: NodeId) -> (bool, bool) {
    let block = block_of(doc, host, n);
    let order = preorder(doc, block, false);
    let k = order.iter().position(|&o| o == n).unwrap_or(0);
    let edge = |l: Option<&NodeId>, last: bool| {
        l.is_none_or(|&l| {
            let u = units(doc, l);
            let c = if last { u.last() } else { u.first() };
            tag_is(doc, l, "br") || block_of(doc, host, l) != block || c.is_some_and(|&c| is_blank(c))
        })
    };
    let leaf = |n: &&NodeId| is_leaf(doc, **n);
    (edge(order[..k].iter().rev().find(leaf), true), edge(order[k..].iter().skip(1).find(leaf), false))
}

/// E189-M1: put `t` at `p` in a text node, in place of the `raw` units of white
/// space before and after it, of which `shown` spaces keep showing: as no-break
/// spaces where a plain one would collapse. Returns the caret after `t`.
fn put_text(doc: &mut Document, host: NodeId, p: Position, t: &str, (raw_l, shown_l): (usize, usize), (raw_r, shown_r): (usize, usize)) -> Position {
    let (u, at) = (units(doc, p.node), p.offset as usize);
    let (start, end) = line_edges(doc, host, p.node);
    let (mut a, mut b) = (at - raw_l, at + raw_r);
    let start = a == 0 && start || a > 0 && u[a - 1] == 10;
    let end = b == u.len() && end || u.get(b) == Some(&10);
    // What did not show and still does not stays as it is.
    if shown_l == 0 && start {
        a = at;
    }
    if shown_r == 0 && end {
        b = at;
    }
    let mut new = vec![32; shown_l];
    new.extend(t.encode_utf16());
    let caret = a + new.len();
    new.resize(new.len() + shown_r, 32);
    let mut last = end; // whether the space before `i` has to be a no-break one
    for i in (0..new.len()).rev() {
        if new[i] == 32 {
            last |= i == 0 && start;
            if last {
                new[i] = NBSP;
            }
            last = !last;
        } else {
            last = false;
        }
    }
    if new != u[a..b] {
        splice(doc, p.node, a, b, &String::from_utf16_lossy(&new));
    }
    pos(p.node, caret)
}

/// E189: [`delete_joining`], after which the spaces next to the caret still
/// show, and its line is there when nothing is left on it.
fn delete_shown(doc: &mut Document, host: NodeId, s: Position, e: Position, ws: &WhiteSpace) -> Position {
    let ws_of = |i: usize| ws.as_ref().map(|w| w[i].as_str()).filter(|w| collapses(w));
    let around = |doc: &Document, p: Position, i: usize| {
        let ws = ws_of(i).filter(|_| text(doc, p.node).is_some())?;
        Some(blanks(doc, host, p, ws, i == 3))
    };
    let (left, right) = (around(doc, s, 3), around(doc, e, 2));
    let one_block = block_of(doc, host, s.node) == block_of(doc, host, e.node);
    let mut p = delete_joining(doc, host, s, e, ws);
    let same = s.node == e.node;
    let emptied = |doc: &Document| text(doc, e.node) == Some("") && inside(doc, e.node, host);
    // E193-M1: the text went from between two spaces in other nodes: both still show.
    if same && ws_of(3).is_some() && emptied(doc) {
        let block = block_of(doc, host, e.node);
        let order = preorder(doc, block, false);
        let k = order.iter().position(|&n| n == e.node).unwrap_or(0);
        let leaf = |n: &&NodeId| is_leaf(doc, **n);
        let (before, after) = (order[..k].iter().rev().find(leaf).copied(), order[k..].iter().find(leaf).copied());
        if let (Some(b), Some(a)) = (before, after) {
            let u = units(doc, b);
            let one_line = block_of(doc, host, b) == block && block_of(doc, host, a) == block;
            if one_line && u.last().is_some_and(|&c| is_blank(c)) && units(doc, a).first().is_some_and(|&c| is_blank(c)) {
                splice(doc, b, u.len() - 1, u.len(), "\u{a0}");
            }
        }
    }
    if let Some(left) = left.filter(|_| inside(doc, s.node, host)) {
        let q = put_text(doc, host, s, "", left, right.filter(|_| same).unwrap_or_default());
        if units(doc, q.node).last() == Some(&NBSP) {
            drop_line_end(doc, q.node);
        }
        p = if p.node == q.node { q } else { p };
    }
    if let Some(right) = right.filter(|_| !same && inside(doc, e.node, host)) {
        put_text(doc, host, pos(e.node, 0), "", (0, 0), right);
    }
    if !same && one_block && emptied(doc) {
        drop_empty(doc, e.node, p.node);
    }
    let blank = ws.is_none() || ws_of(3).is_some();
    open_line(doc, host, p, blank, ws.as_ref().is_some_and(|w| keeps_newlines(&w[3])))
}

/// E189-M2: a `<br>` at `p` when nothing shows on its line (`blank`: white space
/// does not). An editing host with nothing at all in it has only that; an
/// inline one stays without, as in browsers.
fn open_line(doc: &mut Document, host: NodeId, p: Position, blank: bool, newlines: bool) -> Position {
    let block = block_of(doc, host, p.node);
    let order = preorder(doc, block, false);
    let Some(k) = key(doc, &order, p) else { return p };
    let shows = |u: &[u16]| u.iter().any(|&c| !(blank && is_blank(c)));
    let own = units(doc, p.node);
    let (left, right) = own.split_at((p.offset as usize).min(own.len()));
    // Whether something shows from `p` to the end (the start) of the line.
    let side = |own: &[u16], leaves: &mut dyn Iterator<Item = &NodeId>, forward: bool| {
        let ends = |u: &[u16]| newlines && u.contains(&10);
        if shows(own) || ends(own) {
            let rest = own.rsplit(|&c| c == 10).next().unwrap_or(own);
            return forward || !ends(own) || shows(rest);
        }
        for &n in leaves.filter(|&&n| is_leaf(doc, n)) {
            let u = units(doc, n);
            if block_of(doc, host, n) != block {
                return false;
            } else if tag_is(doc, n, "br") || ends(&u) {
                return forward || u.last().is_some_and(|&c| c != 10);
            } else if text(doc, n).is_none() || shows(&u) {
                return true;
            }
        }
        false
    };
    let in_text = text(doc, p.node).is_some();
    if side(left, &mut order[..k].iter().rev(), false) || side(right, &mut order[k + in_text as usize..].iter(), true) {
        return p;
    }
    if block == host && !is_block(doc, host) && !matches!(doc.tag_name(host), Some("body" | "html")) {
        return p;
    }
    let br = doc.create_element("br");
    let empty = !order[1..].iter().any(|&n| is_block(doc, n) || is_atomic(doc, n) || shows(&units(doc, n)));
    if block == host && empty && !matches!(doc.tag_name(host), Some("html")) {
        for c in doc.children(host) {
            doc.detach(c);
        }
        doc.append_child(host, br);
        return pos(host, 0);
    }
    let (parent, i) = match doc.parent(p.node).filter(|_| in_text) {
        Some(parent) => (parent, index_of(doc, p.node)),
        None => (p.node, p.offset as usize),
    };
    if in_text && own.is_empty() {
        doc.detach(p.node);
    }
    let next = doc.children(parent).get(i + (in_text && !own.is_empty()) as usize).copied();
    let _ = doc.insert_before(parent, br, next);
    if in_text && !own.is_empty() { p } else { pos(parent, i) }
}

/// E188-M2: whether `p` is at the start of a line of the block `block`.
fn at_line_start(doc: &Document, block: NodeId, p: Position, newlines: bool) -> bool {
    let ends_line = |u: &[u16]| newlines && u.last() == Some(&10);
    if text(doc, p.node).is_some() && p.offset > 0 {
        return ends_line(&units(doc, p.node)[..p.offset as usize]);
    }
    let order = preorder(doc, block, false);
    let before = &order[..key(doc, &order, p).unwrap_or(0)];
    before.iter().rev().find(|&&n| n != block && is_leaf(doc, n)).is_none_or(|&n| {
        tag_is(doc, n, "br") || block_of(doc, block, n) != block || ends_line(&units(doc, n))
    })
}

/// E109-M5: the end of the line of `block` that starts at its child `from` (a
/// `<br>`, a preserved newline, which go, or a nested block), as a child index.
fn line_end(doc: &mut Document, block: NodeId, from: usize, newlines: bool) -> usize {
    let mut end = None;
    let rest: Vec<_> = doc.children(block)[from..].iter().flat_map(|&c| preorder(doc, c, false)).collect();
    for n in rest {
        let parent = doc.parent(n).unwrap_or(block);
        if is_block(doc, n) {
            end = Some(((parent, index_of(doc, n)), None));
        } else if tag_is(doc, n, "br") {
            end = Some(((parent, index_of(doc, n)), Some(n)));
        } else if let Some(at) = text(doc, n).filter(|_| newlines).and_then(|t| t.encode_utf16().position(|u| u == 10)) {
            let (p, i) = split_text(doc, pos(n, at));
            end = Some(((p, i), doc.children(p).get(i).copied()));
        } else {
            continue;
        }
        break;
    }
    let Some((at, gone)) = end else {
        return doc.children(block).len();
    };
    let k = split_up(doc, at, block);
    match gone {
        Some(n) if text(doc, n).is_some() => splice(doc, n, 0, 1, ""),
        Some(n) => doc.detach(n),
        None => {}
    }
    // An inline element the line end left empty goes too.
    let next = doc.children(block).get(k).copied();
    let first = std::iter::successors(next, |&n| doc.first_child(n).filter(|_| !is_atomic(doc, n))).last();
    if let Some(n) = first.filter(|&n| !is_block(doc, n)) {
        drop_empty(doc, n, block);
    }
    k
}

fn delete_joining(doc: &mut Document, host: NodeId, s: Position, e: Position, ws: &WhiteSpace) -> Position {
    if s == e {
        return s;
    }
    let (s_text, e_text) = (text(doc, s.node).is_some(), text(doc, e.node).is_some());
    let (sb, eb) = (block_of(doc, host, s.node), block_of(doc, host, e.node));
    if s.node == e.node && s_text {
        splice(doc, s.node, s.offset as usize, e.offset as usize, "");
        return s;
    }
    let order = preorder(doc, host, true);
    let (Some(from), Some(to)) = (key(doc, &order, s), key(doc, &order, e)) else {
        return s;
    };
    let first = match e_text {
        true => Some(e.node),
        false => doc.children(e.node).get(e.offset as usize).copied(),
    };
    // E188-M2: whole lines before a nested block go without taking its first one.
    let nested = sb != eb && inside(doc, eb, sb);
    let newlines = |i: usize| ws.as_ref().is_some_and(|w| keeps_newlines(&w[i]));
    let whole = nested && at_line_start(doc, sb, s, newlines(0));
    if s_text {
        splice(doc, s.node, s.offset as usize, usize::MAX, "");
    }
    if e_text {
        splice(doc, e.node, 0, e.offset as usize, "");
    }
    for &n in order.get(from + s_text as usize..to).unwrap_or(&[]) {
        if !inside(doc, e.node, n) {
            doc.detach(n);
        }
    }
    if sb == eb {
        return s;
    }
    let start = match first {
        Some(n) => (doc.parent(n).unwrap_or(eb), index_of(doc, n)),
        None => (e.node, doc.children(e.node).len()),
    };
    if whole {
        drop_empty(doc, s.node, e.node);
        return if e_text { pos(e.node, 0) } else { pos(start.0, start.1) };
    }
    // A trailing `<br>` only kept the start's block open.
    let last = doc.last_child(sb).filter(|&b| !nested && tag_is(doc, b, "br"));
    if let Some(br) = last.filter(|&b| s.node != sb || index_of(doc, b) >= s.offset as usize) {
        doc.detach(br);
    }
    // E109-M5: the end's line (E188-M1: which may start in the middle of a
    // block that the start's is in), in a `<span>` keeping its own
    // `white-space` when that differs from the start's.
    let from = split_up(doc, start, eb);
    let to = line_end(doc, eb, from, newlines(1) || newlines(2));
    let mut line = doc.children(eb)[from..to].to_vec();
    // A `<pre>` paragraph's own white space is not kept (as browsers).
    let pre = tag_is(doc, sb, "pre") || tag_is(doc, eb, "pre");
    if let Some([left, right, inline, _]) = ws.as_ref().filter(|_| !line.is_empty() && !pre) {
        match line[..] {
            [one] if doc.tag_name(one).is_some() && !is_atomic(doc, one) => {
                let own = doc.get_attribute(one, "style").unwrap_or("").to_string();
                if inline != left && !own.contains("white-space") {
                    let sep = if own.is_empty() || own.trim_end().ends_with(';') { "" } else { ";" };
                    doc.set_attribute(one, "style", &format!("{own}{sep}white-space:{inline}"));
                }
            }
            _ if right != left => {
                let span = doc.create_element("span");
                doc.set_attribute(span, "style", &format!("white-space:{right}"));
                for &c in &line {
                    doc.append_child(span, c);
                }
                line = vec![span];
            }
            _ => {}
        }
    }
    // It goes to the end of the start's block, or before what holds the end's
    // block in it.
    let up = |n: NodeId| std::iter::successors(Some(n), |&n| doc.parent(n));
    let holder = up(eb).find(|&n| doc.parent(n).is_none_or(|p| inside(doc, s.node, p))).filter(|_| nested);
    let into = holder.and_then(|h| doc.parent(h)).unwrap_or(sb);
    for c in line {
        let _ = doc.insert_before(into, c, holder);
    }
    // What the line leaves empty goes too.
    drop_empty(doc, eb, s.node);
    s
}

/// Remove `n` and the ancestors it leaves empty, up to one that holds `keep`.
fn drop_empty(doc: &mut Document, n: NodeId, keep: NodeId) {
    let mut next = Some(n);
    while let Some(n) = next.filter(|&n| !inside(doc, keep, n)) {
        if preorder(doc, n, false).iter().any(|&c| is_leaf(doc, c) || (c != n && is_block(doc, c))) {
            break;
        }
        next = doc.parent(n);
        doc.detach(n);
    }
}

/// Give an emptied block a `<br>` so that it keeps its line.
fn keep_open(doc: &mut Document, host: NodeId, block: NodeId) {
    if block != host
        && !preorder(doc, block, false)[1..]
            .iter()
            .any(|&n| is_leaf(doc, n))
    {
        let br = doc.create_element("br");
        let into = std::iter::successors(Some(block), |&n| doc.last_child(n).filter(|&c| doc.tag_name(c).is_some())).last();
        doc.append_child(into.unwrap_or(block), br);
    }
}

/// Remove the `<br>` after `n` when it only ends the last line before a block's
/// end or another block.
fn drop_line_end(doc: &mut Document, n: NodeId) {
    let next = doc.next_sibling(n).filter(|&b| tag_is(doc, b, "br"));
    if let Some(br) = next.filter(|&b| doc.next_sibling(b).is_none_or(|n| is_block(doc, n))) {
        doc.detach(br);
    }
}

/// Insert `t` at `p`. Returns the caret after it.
fn insert_text(doc: &mut Document, host: NodeId, p: Position, t: &str, ws: Option<&str>) -> Position {
    let (node, at) = if text(doc, p.node).is_some() {
        (p.node, p.offset as usize)
    } else {
        // Into the text node next to the point, else a new one.
        let (kids, i) = (doc.children(p.node), p.offset as usize);
        let is_text = |n: &NodeId| text(doc, *n).is_some();
        let before = i
            .checked_sub(1)
            .and_then(|i| kids.get(i))
            .copied()
            .filter(is_text);
        match (before, kids.get(i).copied().filter(is_text)) {
            (Some(n), _) => (n, units(doc, n).len()),
            (None, Some(n)) => (n, 0),
            (None, None) => {
                let n = doc.create_text("");
                let _ = doc.insert_before(p.node, n, kids.get(i).copied());
                (n, 0)
            }
        }
    };
    // A block's trailing `<br>` only kept the (so far empty) line open. It goes
    // first: pages look at the last mutation for the text (E189-M2).
    drop_line_end(doc, node);
    // So does a newline that is all there is.
    if at == 0 && ws.is_some_and(keeps_newlines) && units(doc, node) == [10] && line_edges(doc, host, node) == (true, true) {
        splice(doc, node, 0, 1, "");
    }
    let p = pos(node, at);
    let Some(ws) = ws.filter(|w| collapses(w)) else {
        splice(doc, node, at, at, t);
        return pos(node, at + t.encode_utf16().count());
    };
    let (left, mut right) = (blanks(doc, host, p, ws, true), blanks(doc, host, p, ws, false));
    let u = units(doc, node);
    let one = at > 0 && is_blank(u[at - 1]) && u.get(at).is_some_and(|&c| is_blank(c));
    if one && (left.1 == 0 || t.chars().all(|c| c == ' ')) {
        right.1 = right.1.saturating_sub(1); // the caret is in the middle of one space
    }
    put_text(doc, host, p, t, left, right)
}

/// Nothing shows in `n`, except for a `<br>` that keeps its line.
fn is_blank_line(doc: &Document, n: NodeId) -> bool {
    let shown = |n: &NodeId| is_leaf(doc, *n) && !units(doc, *n).iter().all(|&c| is_blank(c)) || is_atomic(doc, *n);
    match preorder(doc, n, false).into_iter().filter(shown).collect::<Vec<_>>()[..] {
        [] => true,
        [one] => tag_is(doc, one, "br"),
        _ => false,
    }
}

/// A paragraph, a heading or an item with only one line's content in it.
fn is_line(doc: &Document, n: NodeId) -> bool {
    matches!(doc.tag_name(n), Some("p" | "div" | "li" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6"))
        && !preorder(doc, n, true)[1..].iter().any(|&c| is_block(doc, c))
}

/// The caret at the end of what is in `n`.
fn end_of(doc: &Document, n: NodeId) -> Position {
    let blank = |n: NodeId| units(doc, n).iter().all(|&c| is_blank(c)) && text(doc, n).is_some();
    let leaf = preorder(doc, n, false).into_iter().rfind(|&l| is_leaf(doc, l) && (l == n || !blank(l)));
    let leaf = leaf.unwrap_or(n);
    if text(doc, leaf).is_some() {
        return pos(leaf, units(doc, leaf).len());
    }
    let keeps_line = leaf != n && tag_is(doc, leaf, "br") && doc.next_sibling(leaf).is_none();
    pos(doc.parent(leaf).unwrap_or(leaf), index_of(doc, leaf) + !keeps_line as usize)
}

/// E192-M1: copies of `roots`, nodes of `src`, at `p`. Of several blocks the first goes on
/// the caret's line and the rest of that line on the last. Returns the caret after them.
// shortcut: a link may end up in a link and a `<td>` outside of a table; split what they
// are in, as the `insertHTML` of the editing draft, when a page is hurt by it.
fn insert_nodes(doc: &mut Document, host: NodeId, p: Position, src: &Document, roots: &[NodeId]) -> Position {
    let mut nodes: Vec<NodeId> = roots.iter().map(|&n| doc.import_subtree(src, n)).collect();
    let block = block_of(doc, host, p.node);
    let holds_block = |doc: &Document, n: NodeId| preorder(doc, n, true).iter().any(|&c| is_block(doc, c));
    if nodes.iter().any(|&n| holds_block(doc, n)) {
        // The white space between blocks is none of the content; text next to them is a line.
        nodes.retain(|&n| doc.tag_name(n).is_some() || text(doc, n).is_some_and(|t| !t.trim().is_empty()));
        let mut run = None;
        let mut lines = Vec::new();
        for n in std::mem::take(&mut nodes) {
            if holds_block(doc, n) || tag_is(doc, n, "hr") {
                run = None;
                lines.push(n);
                continue;
            }
            let line = run.unwrap_or_else(|| {
                let line = doc.create_element("div");
                lines.push(line);
                line
            });
            doc.append_child(line, n);
            run = Some(line);
        }
        nodes = lines;
        // The items of a list go into the list the caret is in.
        if let ([list], true) = (&nodes[..], block != host && tag_is(doc, block, "li")) {
            let items: Vec<NodeId> = doc.children(*list).into_iter().filter(|&c| doc.tag_name(c).is_some()).collect();
            if matches!(doc.tag_name(*list), Some("ul" | "ol")) && !items.is_empty() && items.iter().all(|&c| tag_is(doc, c, "li")) {
                nodes = items;
            }
        }
        if let [one] = nodes[..] {
            if is_line(doc, one) && !is_blank_line(doc, block) {
                nodes = doc.children(one);
            }
        }
    }
    let (Some(&first), Some(&last)) = (nodes.first(), nodes.last()) else { return p };
    let at = split_text(doc, p);
    if !nodes.iter().any(|&n| holds_block(doc, n)) {
        let next = doc.children(at.0).get(at.1).copied();
        for &n in &nodes {
            let _ = doc.insert_before(at.0, n, next);
        }
        if !tag_is(doc, last, "br") {
            drop_line_end(doc, last);
        }
        return end_of(doc, last);
    }
    // No block may be in a paragraph or a heading, and no item in an item.
    let tag = doc.tag_name(block).unwrap_or_default().to_string();
    let splits = block != host && (tag == "p" || tag == "li" && tag_is(doc, first, "li") || matches!(tag.as_bytes(), [b'h', b'1'..=b'6']));
    let stop = doc.parent(block).filter(|_| splits).unwrap_or(block);
    let i = split_up_with(doc, at, stop, if splits { std::slice::from_ref(&tag) } else { &[] });
    let kids = doc.children(stop);
    for &n in &nodes {
        let _ = doc.insert_before(stop, n, kids.get(i).copied());
    }
    let left = i.checked_sub(1).map(|i| kids[i]);
    let joins = first != last && is_line(doc, first);
    match left {
        Some(l) if splits && is_blank_line(doc, l) => doc.detach(l),
        Some(l) if joins && (splits || !is_block(doc, l)) => {
            for c in doc.children(first) {
                match splits {
                    true => doc.append_child(l, c),
                    false => drop(doc.insert_before(stop, c, Some(first))),
                }
            }
            doc.detach(first);
        }
        _ => {}
    }
    let caret = end_of(doc, last);
    // What was after the caret: the other half of the block, or the rest of the bare line.
    let mut rest: Vec<NodeId> = Vec::new();
    for &n in &kids[i..] {
        if !splits && is_block(doc, n) {
            break;
        }
        rest.push(n);
        if splits || tag_is(doc, n, "br") {
            break;
        }
    }
    let blank = rest.iter().all(|&n| is_blank_line(doc, n));
    for n in rest {
        if blank {
            doc.detach(n);
        } else if is_line(doc, last) {
            let moved = if splits { doc.children(n) } else { vec![n] };
            moved.into_iter().for_each(|c| doc.append_child(last, c));
            if splits {
                doc.detach(n);
            }
        }
    }
    caret
}

/// The point `p` as (parent, child index), splitting a text node around it.
fn split_text(doc: &mut Document, p: Position) -> (NodeId, usize) {
    let (Some(parent), true) = (doc.parent(p.node), text(doc, p.node).is_some()) else {
        return (p.node, p.offset as usize);
    };
    let (u, at, i) = (units(doc, p.node), p.offset as usize, index_of(doc, p.node));
    if at > 0 && at < u.len() {
        let tail = doc.create_text(&String::from_utf16_lossy(&u[at..]));
        splice(doc, p.node, at, u.len(), "");
        let _ = doc.insert_before(parent, tail, doc.next_sibling(p.node));
    }
    (parent, i + (at > 0) as usize)
}

/// Split the ancestors of the boundary (`parent`, `i`) below `stop` in two
/// around it (an element is not split at its own edge). Returns the
/// boundary's child index in `stop`.
fn split_up(doc: &mut Document, at: (NodeId, usize), stop: NodeId) -> usize {
    split_up_with(doc, at, stop, &[] as &[&str])
}

/// The same; the elements of a tag in `both` are split at their edge too.
fn split_up_with(doc: &mut Document, (mut parent, mut i): (NodeId, usize), stop: NodeId, both: &[impl AsRef<str>]) -> usize {
    while parent != stop {
        let Some(up) = doc.parent(parent) else { break };
        let (kids, at) = (doc.children(parent), index_of(doc, parent));
        let split = i > 0 && i < kids.len() || doc.tag_name(parent).is_some_and(|t| both.iter().any(|b| b.as_ref() == t));
        if split {
            let right = doc.clone_node_shallow(parent);
            doc.remove_attribute(right, "id");
            for &c in &kids[i..] {
                doc.append_child(right, c);
            }
            let _ = doc.insert_before(up, right, doc.next_sibling(parent));
        }
        (parent, i) = (up, at + (split || i > 0) as usize);
    }
    i
}

/// A `<br>` at `p` (and a second one when nothing follows, so that the new
/// line shows). Returns the caret after it.
fn line_break(doc: &mut Document, p: Position) -> Position {
    let (parent, i) = split_text(doc, p);
    let next = doc.children(parent).get(i).copied();
    for _ in 0..1 + next.is_none() as usize {
        let br = doc.create_element("br");
        let _ = doc.insert_before(parent, br, next);
    }
    pos(parent, i + 1)
}

/// Split the block of `p` in two at `p`. Returns the caret at the start of
/// the new block.
fn paragraph(doc: &mut Document, host: NodeId, p: Position) -> Position {
    let mut block = block_of(doc, host, p.node);
    if matches!(doc.tag_name(block), Some("td" | "th" | "pre")) {
        return line_break(doc, p);
    }
    let at = split_text(doc, p);
    // E189-M3: a format goes on in the new paragraph.
    let mut i = split_up_with(doc, at, block, &["b", "i", "u", "s", "strong", "em", "sub", "sup", "span", "font"]);
    if block == host {
        // A bare line of the host becomes a `<div>` first, as in Chrome.
        let kids = doc.children(host);
        let from = kids[..i]
            .iter()
            .rposition(|&n| is_block(doc, n))
            .map_or(0, |k| k + 1);
        let to = kids[i..]
            .iter()
            .position(|&n| is_block(doc, n))
            .map_or(kids.len(), |k| i + k);
        block = doc.create_element("div");
        let _ = doc.insert_before(host, block, kids.get(from).copied());
        for &c in &kids[from..to] {
            doc.append_child(block, c);
        }
        i -= from;
    }
    // shortcut: the new block is a copy of the old one (Enter at the end of
    // a heading gives another heading); give a `<div>` / `<p>` when needed.
    let new = doc.clone_node_shallow(block);
    doc.remove_attribute(new, "id");
    for &c in doc.children(block).get(i..).unwrap_or(&[]) {
        doc.append_child(new, c);
    }
    if let Some(parent) = doc.parent(block) {
        let _ = doc.insert_before(parent, new, doc.next_sibling(block));
    }
    keep_open(doc, host, block);
    keep_open(doc, host, new);
    let mut n = new;
    while let Some(c) = doc.first_child(n) {
        if text(doc, c).is_some() {
            return pos(c, 0);
        }
        if is_atomic(doc, c) {
            break;
        }
        n = c;
    }
    pos(n, 0)
}

/// The nearest ancestor of `n` inside `host` that gives the format `tag`.
fn wrapper(doc: &Document, host: NodeId, n: NodeId, tag: &str) -> Option<NodeId> {
    let same = |a: &NodeId| match (tag, doc.tag_name(*a)) {
        ("b", Some("b" | "strong")) | ("i", Some("i" | "em")) => true,
        (t, Some(name)) => t == name,
        _ => false,
    };
    std::iter::successors(doc.parent(n), |&n| doc.parent(n))
        .take_while(|&a| a != host)
        .find(same)
}

/// Toggle `tag` around the text between `s` and `e`: on unless all of it has
/// it already. The selection becomes that text. False when nothing changed.
// shortcut: a collapsed caret gets no pending style, and the new elements
// are not merged with equal neighbours; do both when rich editors need it.
fn format(doc: &mut Document, host: NodeId, s: Position, e: Position, tag: &str) -> bool {
    format_with(doc, host, s, e, tag, None)
}

/// [`format`]; with `href`, links the text (always on; the links in it get
/// that `href`); `href` "" unlinks it (always off).
fn format_with(doc: &mut Document, host: NodeId, s: Position, e: Position, tag: &str, href: Option<&str>) -> bool {
    let (sp, si) = split_text(doc, s);
    let mut e = e;
    if e.node == s.node && text(doc, s.node).is_some() {
        // The text from `s` on is the node at the boundary now.
        let Some(&rest) = doc.children(sp).get(si) else {
            return false;
        };
        e = pos(rest, (e.offset - s.offset) as usize);
    }
    let (ep, ei) = split_text(doc, e);
    let order = preorder(doc, host, false);
    let (from, to) = (key(doc, &order, pos(sp, si)), key(doc, &order, pos(ep, ei)));
    let (Some(from), Some(to)) = (from, to) else {
        return false;
    };
    let is_piece = |n: &&NodeId| text(doc, **n).is_some_and(|t| !t.is_empty());
    let pieces: Vec<NodeId> = order
        .get(from..to)
        .unwrap_or(&[])
        .iter()
        .filter(is_piece)
        .copied()
        .collect();
    let (Some(&first), Some(&last)) = (pieces.first(), pieces.last()) else {
        return false;
    };
    let on = match href {
        Some(h) => !h.is_empty(),
        None => !pieces.iter().all(|&t| wrapper(doc, host, t, tag).is_some()),
    };
    for &t in &pieces {
        let (Some(parent), found) = (doc.parent(t), wrapper(doc, host, t, tag)) else {
            continue;
        };
        match found {
            Some(a) if on && href.is_some() => doc.set_attribute(a, "href", href.unwrap_or_default()),
            None if on => {
                let w = doc.create_element(tag);
                if let Some(h) = href {
                    doc.set_attribute(w, "href", h);
                }
                let _ = doc.insert_before(parent, w, Some(t));
                doc.append_child(w, t);
            }
            Some(w) if !on => {
                // Leave `t` alone in its own copy of the wrapper, then
                // replace that copy by its content.
                let Some(up) = doc.parent(w) else { continue };
                split_up(doc, (parent, index_of(doc, t)), up);
                if let (Some(parent), Some(w)) = (doc.parent(t), wrapper(doc, host, t, tag)) {
                    split_up(doc, (parent, index_of(doc, t) + 1), up);
                    for c in doc.children(w) {
                        let _ = doc.insert_before(up, c, Some(w));
                    }
                    doc.detach(w);
                }
            }
            _ => {}
        }
    }
    let focus = pos(last, units(doc, last).len());
    doc.set_selection(Some(DocSelection {
        anchor: pos(first, 0),
        focus,
    }));
    true
}

/// Apply `edit` at the selection [`target`] gives. Returns whether there was
/// something to do (then the tree and / or the selection changed).
pub fn apply(doc: &mut Document, hint: Option<NodeId>, edit: Edit<'_>) -> bool {
    apply_with(doc, hint, edit, &None)
}

/// E157-M4: the range an edit of `input_type` is about to change (Input Events
/// "getTargetRanges").
pub fn target_range(doc: &Document, hint: Option<NodeId>, input_type: &str) -> Option<(Position, Position)> {
    let (host, s, e) = target(doc, hint)?;
    if s != e || !input_type.starts_with("delete") {
        return Some((s, e));
    }
    if input_type.starts_with("deleteWord") {
        let to = step_word(doc, host, s, input_type.ends_with("Forward")).unwrap_or(s);
        return Some(if input_type.ends_with("Forward") { (s, to) } else { (to, s) });
    }
    Some(match input_type.ends_with("Forward") {
        true => (s, step(doc, host, s, true).unwrap_or(s)),
        false => (step(doc, host, s, false).unwrap_or(s), s),
    })
}

/// The nodes of [`WhiteSpace`] for `edit`, for the embedder to look them up
/// before [`apply_with`]. `None`: the edit joins no blocks (E109-M5) and has no
/// white space next to it (E189-M1).
pub fn white_space_of(doc: &Document, hint: Option<NodeId>, edit: Edit<'_>) -> Option<[NodeId; 4]> {
    let line = matches!(edit, Edit::InsertLineBreak | Edit::InsertParagraph);
    if !line && !matches!(edit, Edit::DeleteBackward | Edit::DeleteForward | Edit::DeleteWordBackward | Edit::DeleteWordForward | Edit::InsertText(_) | Edit::InsertNodes(..)) {
        return None;
    }
    let host = target(doc, hint)?.0;
    let (s, mut e) = target_range(doc, hint, edit.input_type().0)?;
    if matches!(edit, Edit::DeleteForward) && target(doc, hint).is_some_and(|t| t.1 == t.2) {
        e = step_forward(doc, host, s).unwrap_or(e);
    }
    let (sb, eb) = (block_of(doc, host, s.node), block_of(doc, host, e.node));
    let of = |n: NodeId| if text(doc, n).is_some() { doc.parent(n) } else { Some(n) };
    let space = |c: Option<&u16>| c.is_some_and(|&c| c == NBSP || is_blank(c));
    let near = space(units(doc, s.node).get(..s.offset as usize).and_then(|u| u.last())) || space(units(doc, e.node).get(e.offset as usize));
    let typed = matches!(edit, Edit::InsertText(t) if t.contains([' ', '\n']));
    let emptied = s.node == e.node && s.offset == 0 && e.offset > 0 && e.offset as usize == units(doc, e.node).len();
    (sb != eb || near || typed || line || emptied).then_some([sb, eb, of(e.node)?, of(s.node)?])
}

/// [`apply`], with the `white-space` of [`white_space_of`].
pub fn apply_with(doc: &mut Document, hint: Option<NodeId>, edit: Edit<'_>, ws: &WhiteSpace) -> bool {
    // E191-M3: a newline that would not show is a `<br>`.
    let shows = |ws: &WhiteSpace| ws.as_ref().is_none_or(|w| keeps_newlines(&w[0]));
    doc.journaled(|doc| match edit {
        Edit::InsertText(t) if t.contains('\n') && !shows(ws) => {
            let mut changed = false;
            for (i, line) in t.split('\n').enumerate() {
                changed |= i > 0 && apply_noted(doc, hint, Edit::InsertLineBreak, ws);
                changed |= apply_noted(doc, hint, Edit::InsertText(line.trim_end_matches('\r')), ws);
            }
            changed
        }
        _ => apply_noted(doc, hint, edit, ws), // E153-M9
    })
}

/// E189-M1: whether the deleted unit is part of a run that shows as one space.
fn one_space(ws: &WhiteSpace, c: Option<&u16>) -> bool {
    ws.as_ref().is_some_and(|w| matches!(w[3].as_str(), "normal" | "nowrap")) && c.is_some_and(|&c| is_blank(c))
}

fn apply_noted(doc: &mut Document, hint: Option<NodeId>, edit: Edit<'_>, ws: &WhiteSpace) -> bool {
    let Some((host, start, end)) = target(doc, hint) else {
        return false;
    };
    let caret = match edit {
        Edit::DeleteWordBackward | Edit::DeleteWordForward => match target_range(doc, hint, edit.input_type().0) {
            Some((s, e)) if s != e => delete_shown(doc, host, s, e, ws),
            _ => return false,
        },
        Edit::InsertText(t) if t.is_empty() && start == end => return false,
        Edit::InsertText(t) => {
            let p = if start == end { start } else { delete_shown(doc, host, start, end, ws) };
            let i = if p.node == end.node { 2 } else { 3 };
            if t.is_empty() { p } else { insert_text(doc, host, p, t, ws.as_ref().map(|w| w[i].as_str())) }
        }
        Edit::InsertNodes(src, roots) => {
            let p = if start == end { start } else { delete_shown(doc, host, start, end, ws) };
            if roots.is_empty() { p } else { insert_nodes(doc, host, p, src, roots) }
        }
        Edit::DeleteBackward | Edit::DeleteForward if start != end => {
            delete_shown(doc, host, start, end, ws)
        }
        Edit::DeleteBackward => match step(doc, host, start, false) {
            Some(mut before) => {
                // E188-M2: as the `<br>` that ends a line before a block.
                let newline = ws.as_ref().is_some_and(|w| keeps_newlines(&w[0])) && units(doc, before.node).get(..before.offset as usize).is_some_and(|u| u.ends_with(&[10]));
                before.offset -= newline as u32;
                let u = units(doc, before.node);
                if before.node == start.node && one_space(ws, u.get(before.offset as usize)) {
                    let more = u[..before.offset as usize].iter().rev().take_while(|&&c| is_blank(c));
                    before.offset -= more.count() as u32;
                }
                delete_shown(doc, host, before, start, ws)
            }
            None => return false,
        },
        Edit::DeleteForward => match step_forward(doc, host, start) {
            Some(mut after) => {
                let u = units(doc, after.node);
                if after.node == start.node && one_space(ws, u.get(start.offset as usize)) {
                    after.offset += u[after.offset as usize..].iter().take_while(|&&c| is_blank(c)).count() as u32;
                }
                delete_shown(doc, host, start, after, ws)
            }
            None => return false,
        },
        Edit::InsertLineBreak | Edit::InsertParagraph => {
            let p = delete_range(doc, host, start, end);
            if matches!(edit, Edit::InsertLineBreak) {
                if ws.as_ref().is_some_and(|w| keeps_newlines(&w[3])) {
                    // E189-M3: a newline is a line break there.
                    let p = insert_text(doc, host, p, "\n", None);
                    open_line(doc, host, p, false, true)
                } else {
                    line_break(doc, p)
                }
            } else {
                paragraph(doc, host, p)
            }
        }
        Edit::Format(tag) => return start != end && format(doc, host, start, end, tag),
        Edit::Link(href) => return start != end && !href.is_empty() && format_with(doc, host, start, end, "a", Some(href)),
        Edit::Unlink => return start != end && format_with(doc, host, start, end, "a", Some("")),
        Edit::InsertElement(tag, src) => {
            if tag == "img" && src.is_empty() {
                return false;
            }
            let p = delete_range(doc, host, start, end);
            let (parent, i) = split_text(doc, p);
            let el = doc.create_element(tag);
            if tag == "img" {
                doc.set_attribute(el, "src", src);
            }
            let _ = doc.insert_before(parent, el, doc.children(parent).get(i).copied());
            pos(parent, i + 1)
        }
    };
    doc.set_selection(Some(DocSelection {
        anchor: caret,
        focus: caret,
    }));
    true
}

/// E153-M9: the place one character on from `p` in its editing host.
pub fn next_position(doc: &Document, p: Position, forward: bool) -> Option<Position> {
    step(doc, editing_host(doc, p.node)?, p, forward)
}

/// Move the caret one character, or with `word` (E193-M2) to the end of one (a selected range collapses to that end, or with
/// `extend` (E157-M5) its focus moves). Returns whether the selection changed.
pub fn move_caret(doc: &mut Document, hint: Option<NodeId>, forward: bool, extend: bool, word: bool) -> bool {
    let Some((host, start, end)) = target(doc, hint) else {
        return false;
    };
    let back = doc.selection().is_some_and(|s| s.focus == start);
    let (anchor, focus) = if back { (end, start) } else { (start, end) };
    let to = match (extend || start == end, forward) {
        _ if word => step_word(doc, host, focus, forward).unwrap_or(focus),
        (true, _) => step(doc, host, focus, forward).unwrap_or(focus),
        (false, true) => end,
        (false, false) => start,
    };
    let new = Some(DocSelection {
        anchor: if extend { anchor } else { to },
        focus: to,
    });
    let changed = doc.selection() != new;
    doc.set_selection(new);
    changed
}

/// Select everything in the editing host of the selection / of `hint`; in
/// the root element when there is none.
pub fn select_all(doc: &mut Document, hint: Option<NodeId>) -> bool {
    let root = doc
        .children(doc.root())
        .into_iter()
        .find(|&c| doc.tag_name(c).is_some());
    let host = target(doc, hint).map(|t| t.0);
    let Some((anchor, focus)) = host.map(|h| contents(doc, h)).or_else(|| Some(whole(doc, root?))) else {
        return false;
    };
    doc.set_selection(Some(DocSelection { anchor, focus }));
    true
}

fn whole(doc: &Document, n: NodeId) -> (Position, Position) {
    (pos(n, 0), pos(n, doc.children(n).len()))
}

/// E157-M7: the first and the last place of the caret in `host`.
pub fn contents(doc: &Document, host: NodeId) -> (Position, Position) {
    let order = preorder(doc, host, false);
    let mut leaves = order.into_iter().filter(|&n| n != host && is_leaf(doc, n) && !between_blocks(doc, n));
    let Some(first) = leaves.next() else {
        return whole(doc, host);
    };
    let last = leaves.last().unwrap_or(first);
    // Something that is no text is a block of the host's own: with that, all of it.
    if [first, last].iter().any(|&n| doc.parent(n) == Some(host) && text(doc, n).is_none() && !tag_is(doc, n, "br")) {
        return whole(doc, host);
    }
    let at = |n: NodeId, end: bool| match (text(doc, n), doc.parent(n)) {
        (None, Some(p)) => pos(p, index_of(doc, n) + (end && !tag_is(doc, n, "br")) as usize),
        _ => pos(n, if end { units(doc, n).len() } else { 0 }),
    };
    (at(first, false), at(last, true))
}

/// Whether the selection has the format `tag` (`queryCommandState`): all of
/// its text, or the caret's place.
pub fn format_state(doc: &Document, hint: Option<NodeId>, tag: &str) -> bool {
    let Some((host, start, end)) = target(doc, hint) else {
        return false;
    };
    if start == end {
        // `wrapper` looks at ancestors: start below an element point.
        let at = doc
            .children(start.node)
            .first()
            .copied()
            .unwrap_or(start.node);
        return wrapper(doc, host, at, tag).is_some();
    }
    let parts = doc.selected_ranges();
    !parts.is_empty()
        && parts
            .iter()
            .all(|&(n, ..)| wrapper(doc, host, n, tag).is_some())
}

#[cfg(test)]
mod e101_tests {
    use super::*;

    /// A document `<html><body><div contenteditable>` + `html` (tags without
    /// attributes, text; `[ce=false]` after a tag name sets `contenteditable`).
    fn host(html: &str) -> (Document, NodeId) {
        let mut doc = Document::new();
        let mut at = doc.root();
        for tag in ["html", "body", "div"] {
            let e = doc.create_element(tag);
            doc.append_child(at, e);
            at = e;
        }
        doc.set_attribute(at, "contenteditable", "");
        let host = at;
        let mut rest = html;
        while !rest.is_empty() {
            if let Some(tag) = rest.strip_prefix("</") {
                let end = tag.find('>').unwrap();
                at = doc.parent(at).unwrap();
                rest = &tag[end + 1..];
            } else if let Some(tag) = rest.strip_prefix('<') {
                let end = tag.find('>').unwrap();
                let (name, ce) = tag[..end].split_once("[ce=").unwrap_or((&tag[..end], ""));
                let e = doc.create_element(name);
                if !ce.is_empty() {
                    doc.set_attribute(e, "contenteditable", ce.trim_end_matches(']'));
                }
                doc.append_child(at, e);
                if name != "br" {
                    at = e;
                }
                rest = &tag[end + 1..];
            } else {
                let end = rest.find('<').unwrap_or(rest.len());
                let t = doc.create_text(&rest[..end]);
                doc.append_child(at, t);
                rest = &rest[end..];
            }
        }
        (doc, host)
    }

    /// The `n`th text node of the document.
    fn nth_text(doc: &Document, n: usize) -> NodeId {
        let texts = preorder(doc, doc.root(), true);
        *texts
            .iter()
            .filter(|&&t| text(doc, t).is_some())
            .nth(n)
            .unwrap()
    }

    fn caret(doc: &mut Document, n: usize, offset: usize) {
        let p = pos(nth_text(doc, n), offset);
        doc.set_selection(Some(DocSelection {
            anchor: p,
            focus: p,
        }));
    }

    fn range(doc: &mut Document, from: (usize, usize), to: (usize, usize)) {
        let (anchor, focus) = (
            pos(nth_text(doc, from.0), from.1),
            pos(nth_text(doc, to.0), to.1),
        );
        doc.set_selection(Some(DocSelection { anchor, focus }));
    }

    /// The host's markup with `|` at the caret.
    fn show(doc: &Document, host: NodeId) -> String {
        let sel = doc.selection().expect("a selection");
        assert_eq!(sel.anchor, sel.focus, "a caret");
        let (mut doc, p) = (doc.clone(), sel.focus);
        if text(&doc, p.node).is_some() {
            splice(&mut doc, p.node, p.offset as usize, p.offset as usize, "|");
        } else {
            let (mark, next) = (
                doc.create_text("|"),
                doc.children(p.node).get(p.offset as usize).copied(),
            );
            doc.insert_before(p.node, mark, next).unwrap();
        }
        doc.inner_html(host)
    }

    #[test]
    fn typing_inserts_at_the_caret_and_moves_it() {
        let (mut doc, h) = host("ab<b>cd</b>");
        caret(&mut doc, 0, 1);
        assert!(apply(&mut doc, None, Edit::InsertText("xy")));
        assert_eq!(show(&doc, h), "axy|b<b>cd</b>");
        // An empty host: the caret defaults to its start (focused, no selection).
        let (mut doc, h) = host("");
        assert!(
            !apply(&mut doc, None, Edit::InsertText("a")),
            "nothing selected or focused"
        );
        assert!(apply(&mut doc, Some(h), Edit::InsertText("a")));
        assert!(apply(&mut doc, Some(h), Edit::InsertText("b")));
        assert_eq!(show(&doc, h), "ab|");
        // Typing over a range replaces it (backward selection too).
        let (mut doc, h) = host("ab<b>cd</b>ef");
        range(&mut doc, (2, 1), (0, 1));
        assert!(apply(&mut doc, None, Edit::InsertText("X")));
        assert_eq!(show(&doc, h), "aX|f");
    }

    #[test]
    fn delete_takes_a_character_a_surrogate_pair_or_the_range() {
        let (mut doc, h) = host("a\u{1F600}b<i>cd</i>");
        caret(&mut doc, 0, 3);
        assert!(apply(&mut doc, None, Edit::DeleteBackward));
        assert_eq!(show(&doc, h), "a|b<i>cd</i>");
        assert!(apply(&mut doc, None, Edit::DeleteForward));
        assert_eq!(show(&doc, h), "a|<i>cd</i>");
        // Across an inline boundary: the next character, not the boundary.
        assert!(apply(&mut doc, None, Edit::DeleteForward));
        assert_eq!(show(&doc, h), "a|<i>d</i>");
        assert!(apply(&mut doc, None, Edit::DeleteBackward));
        assert!(
            !apply(&mut doc, None, Edit::DeleteBackward),
            "nothing before the caret"
        );
        assert_eq!(show(&doc, h), "|<i>d</i>");
        // A range over two blocks: deleted, and the blocks are joined.
        let (mut doc, h) = host("<p>one</p><p>two</p><p>three</p>");
        range(&mut doc, (0, 1), (2, 2));
        assert!(apply(&mut doc, None, Edit::DeleteBackward));
        assert_eq!(show(&doc, h), "<p>o|ree</p>");
    }

    #[test]
    fn delete_at_a_block_edge_joins_the_blocks_and_removes_breaks() {
        let (mut doc, h) = host("<p>ab</p><p>cd</p>");
        caret(&mut doc, 1, 0);
        assert!(apply(&mut doc, None, Edit::DeleteBackward));
        assert_eq!(show(&doc, h), "<p>ab|cd</p>");
        let (mut doc, h) = host("ab<div>cd</div>ef");
        caret(&mut doc, 0, 2);
        assert!(apply(&mut doc, None, Edit::DeleteForward));
        assert_eq!(show(&doc, h), "ab|cdef");
        let (mut doc, h) = host("<div>ab</div>cd<br>ef");
        caret(&mut doc, 1, 0);
        assert!(apply(&mut doc, None, Edit::DeleteBackward));
        assert_eq!(show(&doc, h), "<div>ab|cd</div>ef");
        let (mut doc, h) = host("ab<br>cd");
        caret(&mut doc, 1, 0);
        assert!(apply(&mut doc, None, Edit::DeleteBackward));
        assert_eq!(show(&doc, h), "ab|cd");
        // An emptied block keeps its line; an island goes as one unit.
        let (mut doc, h) = host("<p>a</p>");
        caret(&mut doc, 0, 1);
        assert!(apply(&mut doc, None, Edit::DeleteBackward));
        assert_eq!(show(&doc, h), "<p>|<br></p>");
        let (mut doc, h) = host("ab<span[ce=false]>isle</span>cd");
        caret(&mut doc, 2, 0);
        assert!(apply(&mut doc, None, Edit::DeleteBackward));
        assert_eq!(show(&doc, h), "ab|cd");
    }

    #[test]
    fn a_join_takes_the_first_line_and_keeps_its_white_space() {
        let ws = Some(["normal", "pre", "pre", "normal"].map(String::from));
        let (mut doc, h) = host("<div>ab</div>\n<div><b>cd\nef</b></div>");
        caret(&mut doc, 2, 0);
        assert!(apply_with(&mut doc, None, Edit::DeleteBackward, &ws));
        assert_eq!(show(&doc, h), "<div>ab|<b style=\"white-space:pre\">cd</b></div><div><b>ef</b></div>");
        let (mut doc, h) = host("<div>ab</div><div>cd<br>ef</div>");
        caret(&mut doc, 1, 0);
        assert!(apply(&mut doc, None, Edit::DeleteBackward));
        assert_eq!(show(&doc, h), "<div>ab|cd</div><div>ef</div>");
    }

    /// E189: what is typed shows, and what showed still does.
    #[test]
    fn spaces_next_to_the_caret_show() {
        let run = |html: &str, (n, at): (usize, usize), ws: &str, edits: &[Edit]| {
            let (mut doc, h) = host(html);
            caret(&mut doc, n, at);
            for &e in edits {
                assert!(apply_with(&mut doc, None, e, &Some([ws; 4].map(String::from))));
            }
            show(&doc, h).replace('\u{a0}', "_").replace("&nbsp;", "_")
        };
        let (space, x, back) = (Edit::InsertText(" "), Edit::InsertText("x"), Edit::DeleteBackward);
        assert_eq!(run("a", (0, 1), "normal", &[space]), "a_|");
        assert_eq!(run("a", (0, 1), "normal", &[space, x]), "a x|");
        assert_eq!(run("a", (0, 1), "normal", &[space, space, space]), "a_ _|");
        assert_eq!(run("ab", (0, 1), "normal", &[space, space]), "a_ |b");
        assert_eq!(run("ab", (0, 1), "normal", &[Edit::InsertText("c  d")]), "ac_ d|b");
        assert_eq!(run("a", (0, 1), "pre", &[space, space]), "a  |");
        assert_eq!(run("a b", (0, 3), "normal", &[back]), "a_|");
        assert_eq!(run("a b<p>c</p>", (0, 3), "normal", &[back, x]), "a x|<p>c</p>");
        // Source spaces that show as one, or not at all.
        assert_eq!(run("a \n b", (0, 4), "normal", &[back]), "a|b");
        assert_eq!(run("<p>\n a\n</p>", (0, 3), "normal", &[x]), "<p>\n ax|\n</p>");
        // A line with nothing left on it stays; so does an inline element in a block.
        assert_eq!(run("<p> a</p>", (0, 2), "normal", &[back]), "<p> |<br></p>");
        assert_eq!(run("<p><b>a</b></p>", (0, 1), "normal", &[back]), "<p><b>|<br></b></p>");
        assert_eq!(run("<p><b>a</b></p>", (0, 1), "normal", &[back, x]), "<p><b>x|</b></p>");
        assert_eq!(run("a<p>b</p>", (0, 1), "normal", &[back]), "|<br><p>b</p>");
        assert_eq!(run("a<br>b", (1, 1), "normal", &[back]), "a<br>|<br>");
        assert_eq!(run("<i>a</i>", (0, 1), "normal", &[back]), "|<br>");
        assert_eq!(run("<p>a b<br></p>", (0, 3), "normal", &[back]), "<p>a_|</p>");
        assert_eq!(run("\n", (0, 0), "pre", &[x]), "x|");
        // Delete on an empty line, or at the end of one, before a block.
        let del = Edit::DeleteForward;
        assert_eq!(run("a\n\n<div>b</div>", (0, 2), "pre", &[del]), "a\n<div>|b</div>");
        assert_eq!(run("a<br><div>b</div>", (0, 1), "normal", &[del]), "a|b");
        assert_eq!(run("<p>a</p><p>b</p>", (0, 1), "normal", &[back, del]), "<p>|b</p>");
        assert_eq!(run("a<br>b<div>c</div>", (1, 1), "normal", &[back, del]), "a<br><div>|c</div>");
        // Enter, in a format.
        let enter = Edit::InsertParagraph;
        assert_eq!(run("<p><b>a</b></p>", (0, 1), "normal", &[enter, x]), "<p><b>a</b></p><p><b>x|</b></p>");
        assert_eq!(run("<p><b>a</b></p>", (0, 0), "normal", &[enter]), "<p><b><br></b></p><p><b>|a</b></p>");
        // Shift+Enter where newlines are kept.
        assert_eq!(run("ab", (0, 1), "pre", &[Edit::InsertLineBreak]), "a\n|b");
        assert_eq!(run("a", (0, 1), "pre", &[Edit::InsertLineBreak]), "a\n|<br>");
        assert_eq!(run("a", (0, 1), "pre", &[Edit::InsertLineBreak, x]), "a\nx|");
    }

    /// E188: one side of the join is a bare line of the block the other is in.
    #[test]
    fn a_bare_line_and_a_paragraph_join() {
        let join = |html: &str, n: usize, [a, b, c]: [&str; 3]| {
            let (mut doc, h) = host(html);
            caret(&mut doc, n, 0);
            assert!(apply_with(&mut doc, None, Edit::DeleteBackward, &Some([a, b, c, a].map(String::from))));
            show(&doc, h)
        };
        let normal = ["normal"; 3];
        assert_eq!(join("<div>a</div><b>b<br>c</b>", 1, normal), "<div>a|<b>b</b></div><b>c</b>");
        assert_eq!(join("a<div><div>b</div>c</div>", 1, normal), "a|b<div>c</div>");
        assert_eq!(join("a<div><div>b</div></div>", 1, normal), "a|b");
        assert_eq!(join("a<br><div>b</div>", 1, normal), "a|b");
        // An empty line before a block goes alone.
        assert_eq!(join("a<br><br><div>b<br>c</div>", 1, normal), "a<br><div>|b<br>c</div>");
        assert_eq!(join("<div>a</div><i><b>b<br></b>c</i>", 1, normal), "<div>a|<i><b>b</b></i></div><i>c</i>");
        let pre = ["pre", "normal", "normal"];
        assert_eq!(join("a\n\n<div>b</div>", 1, pre), "a\n<div>|b</div>");
        assert_eq!(join("<b><br></b><div>b</div>", 0, normal), "<div>|b</div>");
        assert_eq!(join("<div>a</div>b", 1, pre), "<div>a|<span style=\"white-space:normal\">b</span></div>");
        let inline = ["normal", "normal", "pre"];
        let want = "<div>a|<i style=\"white-space:pre\">b</i></div><i>c</i>";
        assert_eq!(join("<div>a</div><i>b\nc</i>", 1, inline), want);
    }

    #[test]
    fn enter_splits_the_block_and_shift_enter_breaks_the_line() {
        let (mut doc, h) = host("<p>a<b>bc</b></p>");
        caret(&mut doc, 1, 1);
        assert!(apply(&mut doc, None, Edit::InsertParagraph));
        assert_eq!(show(&doc, h), "<p>a<b>b</b></p><p><b>|c</b></p>");
        // A bare line becomes a <div>; empty halves keep their line.
        let (mut doc, h) = host("ab");
        caret(&mut doc, 0, 2);
        assert!(apply(&mut doc, None, Edit::InsertParagraph));
        assert_eq!(show(&doc, h), "<div>ab</div><div>|<br></div>");
        assert!(apply(&mut doc, None, Edit::InsertText("c")));
        assert_eq!(show(&doc, h), "<div>ab</div><div>c|</div>");
        let (mut doc, h) = host("<ul><li>ab</li></ul>");
        caret(&mut doc, 0, 1);
        assert!(apply(&mut doc, None, Edit::InsertParagraph));
        assert_eq!(show(&doc, h), "<ul><li>a</li><li>|b</li></ul>");
        let (mut doc, h) = host("ab");
        caret(&mut doc, 0, 1);
        assert!(apply(&mut doc, None, Edit::InsertLineBreak));
        assert_eq!(show(&doc, h), "a<br>|b");
        caret(&mut doc, 1, 1);
        assert!(apply(&mut doc, None, Edit::InsertLineBreak));
        assert_eq!(doc.inner_html(h), "a<br>b<br><br>");
        assert!(apply(&mut doc, None, Edit::InsertText("c")));
        assert_eq!(show(&doc, h), "a<br>b<br>c|");
    }

    #[test]
    fn the_caret_moves_by_character_over_inline_and_block_boundaries() {
        let (mut doc, h) = host("a<b>\u{1F600}</b><p>c</p>");
        caret(&mut doc, 0, 0);
        let mut seen = Vec::new();
        while move_caret(&mut doc, None, true, false, false) {
            seen.push(show(&doc, h));
        }
        let all = [
            "a|<b>😀</b><p>c</p>",
            "a<b>😀|</b><p>c</p>",
            "a<b>😀</b><p>|c</p>",
            "a<b>😀</b><p>c|</p>",
        ];
        assert_eq!(seen, all);
        while move_caret(&mut doc, None, false, false, false) {
            seen.pop();
            seen.push(show(&doc, h));
        }
        assert_eq!(seen.last().unwrap(), "|a<b>😀</b><p>c</p>");
        // A range collapses to the end the arrow points at.
        range(&mut doc, (0, 0), (2, 1));
        assert!(move_caret(&mut doc, None, true, false, false));
        assert_eq!(show(&doc, h), "a<b>😀</b><p>c|</p>");
        // E157-M5: with Shift the focus moves.
        let anchor = doc.selection().unwrap().anchor;
        assert!(move_caret(&mut doc, None, false, true, false) && move_caret(&mut doc, None, false, true, false));
        let sel = doc.selection().unwrap();
        assert!(sel.anchor == anchor && sel.focus.offset == 2 && sel.focus.node != anchor.node);
    }

    #[test]
    fn format_toggles_an_inline_element_around_the_range() {
        let (mut doc, h) = host("abcdef");
        range(&mut doc, (0, 2), (0, 4));
        assert!(!format_state(&doc, None, "b"));
        assert!(apply(&mut doc, None, Edit::Format("b")));
        assert_eq!(doc.inner_html(h), "ab<b>cd</b>ef");
        assert_eq!(doc.selected_text(), "cd");
        assert!(format_state(&doc, None, "b"));
        assert!(apply(&mut doc, None, Edit::Format("i")));
        assert_eq!(doc.inner_html(h), "ab<b><i>cd</i></b>ef");
        // Off again, for a part of it: the wrapper is split around the part.
        range(&mut doc, (1, 1), (1, 2));
        assert!(apply(&mut doc, None, Edit::Format("b")));
        assert_eq!(doc.inner_html(h), "ab<b><i>c</i></b><i>d</i>ef");
        assert_eq!(doc.selected_text(), "d");
        // A caret has nothing to format.
        caret(&mut doc, 0, 1);
        assert!(!apply(&mut doc, None, Edit::Format("b")));
    }

    #[test]
    fn links_and_inserted_elements() {
        let (mut doc, h) = host("ab<a>cd</a>");
        range(&mut doc, (0, 1), (1, 1));
        assert!(apply(&mut doc, None, Edit::Link("u")));
        assert!(!apply(&mut doc, None, Edit::Link("")));
        let (mut doc2, h2) = host("ab");
        caret(&mut doc2, 0, 1);
        assert!(apply(&mut doc2, None, Edit::InsertElement("img", "x.png")));
        assert!(!apply(&mut doc2, None, Edit::InsertElement("img", "")));
        assert_eq!(show(&doc2, h2), "a<img src=\"x.png\">|b");
        doc.set_selection(None);
        // A link the range reaches takes the new `href`; unlinking unwraps.
        assert_eq!(doc.inner_html(h), "a<a href=\"u\">b</a><a href=\"u\">cd</a>");
        let (mut doc, h) = host("a<a>bc</a>");
        range(&mut doc, (0, 0), (1, 2));
        assert!(apply(&mut doc, None, Edit::Unlink));
        doc.set_selection(None);
        assert_eq!(doc.inner_html(h), "abc");
    }

    #[test]
    fn islands_and_other_hosts_are_not_edited() {
        let (mut doc, h) = host("ab<span[ce=false]>isle<b[ce=true]>in</b></span>");
        let isle = nth_text(&doc, 1);
        assert_eq!(editing_host(&doc, nth_text(&doc, 0)), Some(h));
        assert_eq!(editing_host(&doc, isle), None);
        caret(&mut doc, 1, 2);
        assert!(!apply(&mut doc, None, Edit::InsertText("x")));
        // A selection from the host into the island's own host: two hosts.
        range(&mut doc, (0, 1), (1, 1));
        assert!(!apply(&mut doc, None, Edit::DeleteBackward));
        assert_eq!(doc.inner_html(h).matches("isle").count(), 1);
        // Select all stays inside the host; design mode makes all editable.
        caret(&mut doc, 0, 1);
        assert!(select_all(&mut doc, None));
        let sel = doc.selection().unwrap();
        assert_eq!((sel.anchor, sel.focus), (pos(h, 0), pos(h, 2)));
        doc.set_design_mode(true);
        assert!(editing_host(&doc, isle).is_some_and(|r| doc.tag_name(r) == Some("html")));
        doc.set_selection(None);
        assert!(target(&doc, None).is_some(), "design mode needs no focus");
    }
}
