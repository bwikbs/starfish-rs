//! E108-M7: where an element is on the page (CSSOM View §7): a rectangle for
//! its box, or for each line an inline element is on, as scrolled and
//! transformed. And the matrices of `transform`.

use std::collections::HashSet;

use starfish_dom::{Document, NodeId};
use starfish_style::{ComputedStyle, Direction, Display, Float, Position, StyledTree, TransformFn};

use crate::boxtree::{is_out_of_flow, style_of, BoxKind, BoxStyleRef, LayoutBox};
use crate::dimensions::{Dimensions, Rect};
use crate::inline::style_line_metrics;
use crate::measure::TextMeasurer;
use crate::space::{in_inline, in_space, lens, preserves_3d, Map}; // E148-M1

/// `[a, b, c, d, e, f]`: the point (x, y) goes to (ax + cy + e, bx + dy + f).
pub(crate) type Matrix = [f32; 6];

const IDENTITY: Matrix = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];

/// First `n`, then `m`.
pub(crate) fn concat(m: Matrix, n: Matrix) -> Matrix {
    let dot = |a: f32, b: f32, c: f32, d: f32| a as f64 * b as f64 + c as f64 * d as f64;
    [
        dot(m[0], n[0], m[2], n[1]) as f32,
        dot(m[1], n[0], m[3], n[1]) as f32,
        dot(m[0], n[2], m[2], n[3]) as f32,
        dot(m[1], n[2], m[3], n[3]) as f32,
        (dot(m[0], n[4], m[2], n[5]) + m[4] as f64) as f32,
        (dot(m[1], n[4], m[3], n[5]) + m[5] as f64) as f32,
    ]
}

/// One `TransformFn` (E5-M3 §2.2).
fn fn_matrix(f: &TransformFn, bb: &Rect) -> Matrix {
    match *f {
        TransformFn::Translate(x, y) => [1.0, 0.0, 0.0, 1.0, x.resolve(bb.width), y.resolve(bb.height)],
        TransformFn::Scale(sx, sy) => [sx, 0.0, 0.0, sy, 0.0, 0.0],
        TransformFn::Rotate(t) => {
            let (s, c) = starfish_style::sin_cos(t); // E148-M5
            [c, s, -s, c, 0.0, 0.0]
        }
        TransformFn::Skew(ax, ay) => [1.0, ay.tan(), ax.tan(), 1.0, 0.0, 0.0],
        TransformFn::Matrix(m) => m,
        TransformFn::Space(_) => IDENTITY, // not here: `in_space`
    }
}

/// Compose the function list left-to-right about the resolved origin (E5-M3 §2.3):
/// `M = Translate(o) · f1·f2·…·fn · Translate(-o)`. `bb`: the border box.
pub fn transform_matrix(style: &ComputedStyle, bb: &Rect) -> Map {
    let ox = bb.x + style.transform_origin.0.resolve(bb.width);
    let oy = bb.y + style.transform_origin.1.resolve(bb.height);
    transform_about(style, (ox, oy), bb)
}

/// E148-M4: the same about the point (ox, oy).
pub fn transform_about(style: &ComputedStyle, (ox, oy): (f32, f32), bb: &Rect) -> Map {
    if let Some(m) = in_space(style, (ox, oy), bb) {
        return m; // E148-M1
    }
    // E45-M1: the effective list is the individual props (translate, rotate,
    // scale — in that spec order) followed by the `transform` functions.
    let own = style.individual_transform.as_ref();
    let own = own.map(|it| {
        let translate = it.translate.map(|(x, y)| TransformFn::Translate(x, y));
        let scale = it.scale.map(|(x, y)| TransformFn::Scale(x, y));
        [translate, it.rotate.map(TransformFn::Rotate), scale]
    });
    let own = own.into_iter().flatten().flatten();
    let m = own.chain(style.transform.iter().cloned()).fold(IDENTITY, |m, f| concat(m, fn_matrix(&f, bb)));
    let origin = |x, y| [1.0, 0.0, 0.0, 1.0, x, y];
    Map::Flat(concat(concat(origin(ox, oy), m), origin(-ox, -oy)))
}

/// The transform of a box, if it has one.
// shortcut: without `offset-path`, which only paint knows; move its path code
// here when a script measures an element on one.
pub fn transform_of(b: &LayoutBox, styled: &StyledTree) -> Option<Map> {
    let BoxStyleRef::Node(n) = b.style else { return None };
    if matches!(b.kind, BoxKind::LineBox | BoxKind::TextRun | BoxKind::InlineBox) {
        return None;
    }
    let s = styled.get(n)?;
    let any = !s.transform.is_empty() || s.individual_transform.is_some();
    any.then(|| transform_matrix(s, &b.dimensions.border_box()))
}

/// The point that `m` takes to `at`; none for a matrix that flattens all.
pub fn untransform(m: Matrix, at: (f32, f32)) -> Option<(f32, f32)> {
    let det = m[0] * m[3] - m[1] * m[2];
    let (x, y) = (at.0 - m[4], at.1 - m[5]);
    (det != 0.0).then(|| ((m[3] * x - m[2] * y) / det, (m[0] * y - m[1] * x) / det))
}

/// The box around `r` transformed.
pub(crate) fn transformed(m: Matrix, r: Rect) -> Rect {
    let corners = [(r.x, r.y), (r.x + r.width, r.y), (r.x, r.y + r.height), (r.x + r.width, r.y + r.height)]
        .map(|(x, y)| (m[0] * x + m[2] * y + m[4], m[1] * x + m[3] * y + m[5]));
    let (xs, ys) = (corners.map(|c| c.0), corners.map(|c| c.1));
    let least = |v: [f32; 4]| v.into_iter().fold(f32::INFINITY, f32::min);
    let most = |v: [f32; 4]| v.into_iter().fold(f32::NEG_INFINITY, f32::max);
    let (x, y) = (least(xs), least(ys));
    Rect { x, y, width: most(xs) - x, height: most(ys) - y }
}

/// E146-M4: an element and all it is in, to look for its boxes along that line and
/// not through the whole page.
pub struct Line(Option<Vec<NodeId>>);

impl Line {
    pub fn of(doc: &Document, id: NodeId) -> Line {
        // The boxes of what a slot shows are in that of the slot.
        Line(Some(std::iter::successors(Some(id), |&n| doc.composed_parent(n)).collect()))
    }

    /// Any box may hold it (to check the others with).
    pub fn any() -> Line {
        Line(None)
    }

    /// Whether a box of the element can be in `b`.
    pub fn may_hold(&self, b: &LayoutBox) -> bool {
        self.0.as_ref().is_none_or(|up| up.contains(&b.style.node()))
    }
}

/// What of an element is looked for.
#[derive(Clone, Copy, PartialEq)]
enum Seek {
    Box,
    /// Its parts on the lines.
    Inline,
    /// E207-M4: nothing of it is there: where that is in the box of this block.
    Empty(NodeId),
}

/// Finds the boxes of an element.
pub struct Rects<'a> {
    pub doc: &'a Document,
    pub styled: &'a StyledTree,
    pub measurer: &'a dyn TextMeasurer,
    /// What of a box counts: its border box, padding box or content box.
    pub area: fn(&Dimensions) -> Rect,
    /// Where it is seen: after the scrolling and transforms in the page.
    pub seen: bool,
}

impl Rects<'_> {
    /// The rectangles of the element `id`, in the order of the lines.
    pub fn of(&self, root: &LayoutBox, id: NodeId) -> Vec<Rect> {
        let inline = self.styled.get(id).is_some_and(|s| s.display == Display::Inline);
        let along = |line: &Line| {
            let mut out = Vec::new();
            let seek = if inline { Seek::Inline } else { Seek::Box };
            self.walk(root, (id, line), seek, (&mut out, &mut Position::Static));
            if let Some(block) = self.block_of(id).filter(|_| inline && out.is_empty()) {
                self.walk(root, (id, line), Seek::Empty(block), (&mut out, &mut Position::Static));
            }
            out
        };
        let out = along(&Line::of(self.doc, id));
        if crate::check_incremental() {
            let all = along(&Line::any());
            let same = out.iter().map(|r| r.0).eq(all.iter().map(|r| r.0));
            assert!(same, "STARFISH_CHECK_INCREMENTAL: a box off the line");
        }
        // E148-M3: at once through all that is around it.
        let seen = |(r, m): (Rect, Option<Map>)| {
            let r = m.map_or(r, |m| m.flattened().rect(r));
            // (As Chrome: one that goes on for ever is none.)
            if (r.x + r.y + r.width + r.height).is_finite() { r } else { Rect::default() }
        };
        out.into_iter().map(seen).collect()
    }

    /// E234-M4: the first rectangle of `id`, and the matrix that all around it, and its own
    /// transform, put it on the page with.
    pub fn placed(&self, root: &LayoutBox, id: NodeId) -> Option<(Rect, Map)> {
        let inline = self.styled.get(id).is_some_and(|s| s.display == Display::Inline);
        let mut out = Vec::new();
        let seek = if inline { Seek::Inline } else { Seek::Box };
        self.walk(root, (id, &Line::of(self.doc, id)), seek, (&mut out, &mut Position::Static));
        out.into_iter().next().map(|(r, m)| (r, m.map_or(Map::Flat(IDENTITY), |m| m.flattened())))
    }

    /// Add the rectangles of `id` in `b`. True: there are no others. `position`:
    /// of the last box on the way up whose containing block is further up.
    fn walk(
        &self,
        b: &LayoutBox,
        (id, up): (NodeId, &Line),
        seek: Seek,
        (out, position): (&mut Vec<(Rect, Option<Map>)>, &mut Position),
    ) -> bool {
        let (from, inline) = (out.len(), seek == Seek::Inline);
        let element = matches!(b.style, BoxStyleRef::Node(_))
            && !matches!(b.kind, BoxKind::LineBox | BoxKind::TextRun | BoxKind::InlineBox)
            && self.doc.tag_name(b.style.node()) != Some("br"); // (The box that clears for it.)
        if element && b.style.node() == id {
            out.push(((self.area)(&b.dimensions), None));
        } else if element && seek == Seek::Empty(b.style.node()) {
            out.push((self.nothing(b, id), None));
        } else if inline && b.kind == BoxKind::LineBox {
            self.line(b, (id, up), out);
        } else {
            // E209-M1: a column of a table is no box in it.
            let at = b.painted_dimensions().content;
            let of = |c: &&crate::ColumnBox| c.node == id;
            out.extend(b.columns.iter().find(of).map(|c| (Rect { x: at.x + c.rect.x, y: at.y + c.rect.y, ..c.rect }, None)));
            // E142-M3: a box can go on in the next column.
            let columns = b.own_style(self.styled).is_some_and(ComputedStyle::is_multicol);
            for c in &b.children {
                // (E151-M3: also an image that is a block, in a link.)
                let block = (c.kind == BoxKind::BlockContainer || c.replaced_block)
                    && matches!(c.style, BoxStyleRef::Node(_));
                if inline && block && self.is_in(c, id) && c.style.node() != id {
                    // A block in an inline element has the width of the line (E159-M2).
                    // E146-M4: one out of the flow is not part of it, nor are the lines
                    // in that.
                    let style = style_of(self.styled, c);
                    if !is_out_of_flow(&style) && style.float == Float::None {
                        let (r, line) = (c.dimensions.border_box(), b.dimensions.content);
                        out.push((Rect { x: line.x, width: line.width, ..r }, None));
                    }
                } else if up.may_hold(c)
                    && self.walk(c, (id, up), seek, (&mut *out, &mut *position))
                    && !columns
                {
                    break;
                }
            }
            // E108-M8: a box scrolls with what its containing block is in.
            let (absolute, fixed) = b.holds(self.styled);
            if *position == Position::Absolute && absolute || *position == Position::Fixed && fixed {
                *position = Position::Static;
            }
            if self.seen && element && out.len() > from && *position == Position::Static {
                let (x, y) = self.doc.scroll_offset(b.style.node());
                for (r, m) in &mut out[from..] {
                    match m {
                        None => (r.x, r.y) = (r.x - x, r.y - y),
                        Some(m) => *m = Map::Flat([1.0, 0.0, 0.0, 1.0, -x, -y]).then(m),
                    }
                }
            }
            // E148-M3: they are in space with it, or seen on its plane.
            if self.seen && element && out[from..].iter().any(|r| r.1.is_some()) {
                let lens = lens(b, self.styled, (0.0, 0.0));
                let flat = !preserves_3d(b, self.styled);
                for m in out[from..].iter_mut().filter_map(|r| r.1.as_mut()) {
                    *m = lens.map_or(*m, |l| l.then(m));
                    *m = if flat { m.flattened() } else { *m };
                }
            }
        }
        if let Some(m) = transform_of(b, self.styled).filter(|_| self.seen && out.len() > from) {
            out[from..].iter_mut().for_each(|r| r.1 = Some(r.1.map_or(m, |n| m.then(&n))));
        }
        if out[from..].iter().any(|r| matches!(r.1, Some(Map::Deep(_))))
            && in_inline(b, self.styled, self.doc)
        {
            out[from..].iter_mut().for_each(|r| r.1 = r.1.map(|m| m.flattened()));
        }
        if let Some(s) = b.own_style(self.styled).filter(|_| element && out.len() > from) {
            if *position == Position::Static && matches!(s.position, Position::Absolute | Position::Fixed) {
                *position = s.position;
            }
        }
        element && out.len() > from
    }

    /// E151-M3: the part on `line` of each inline element of `ids`.
    pub(crate) fn on_line(&self, line: &LayoutBox, ids: &HashSet<NodeId>) -> Vec<(NodeId, Rect)> {
        let mut found: Vec<NodeId> = Vec::new();
        let mut stack: Vec<&LayoutBox> = line.children.iter().rev().collect();
        while let Some(b) = stack.pop() {
            if b.kind == BoxKind::InlineBox {
                stack.extend(b.children.iter().rev());
            }
            let own = b.style.node();
            let up = std::iter::successors(Some(own), |&n| self.doc.parent(n));
            let display = |n: NodeId| self.styled.get(n).map(|s| s.display);
            let inline = |n: &NodeId| display(*n) == Some(Display::Inline);
            // (An atomic inline is a box of its own.)
            let from = !matches!(b.kind, BoxKind::TextRun | BoxKind::InlineBox);
            let up = up.skip(from as usize).take_while(inline).filter(|n| ids.contains(n));
            let space = std::iter::successors(b.space.map(|s| s.0), |&n| self.doc.parent(n));
            for n in up.chain(space.take_while(inline).filter(|n| ids.contains(n))) {
                if !found.contains(&n) {
                    found.push(n);
                }
            }
        }
        let mut out = Vec::new();
        for n in found {
            let mut rects = Vec::new();
            self.line(line, (n, &Line::any()), &mut rects);
            out.extend(rects.into_iter().map(|r| (n, r.0)));
        }
        out
    }

    /// E156-M2: the inline elements on `line` with more in them than a run of text,
    /// outermost first, and where: they are hit between what is in them, too. Not
    /// those with a box of their own there.
    pub fn inlines(&self, line: &LayoutBox) -> Vec<(NodeId, Rect)> {
        let mut parts: Vec<(NodeId, u32)> = Vec::new();
        let mut boxed = Vec::new();
        let mut stack: Vec<&LayoutBox> = line.children.iter().collect();
        while let Some(b) = stack.pop() {
            if b.kind == BoxKind::InlineBox {
                boxed.push(b.style.node());
                stack.extend(&b.children);
                continue;
            }
            let text = b.kind == BoxKind::TextRun;
            let up = std::iter::successors(Some(b.style.node()), |&n| self.doc.parent(n));
            let inline = |n: &NodeId| {
                *n != line.style.node() && self.styled.get(*n).is_some_and(|s| s.display == Display::Inline)
            };
            for n in up.skip(!text as usize).take_while(inline) {
                let more = if text { 1 } else { 2 };
                match parts.iter_mut().find(|p| p.0 == n) {
                    Some(p) => p.1 += more,
                    None => parts.push((n, more)),
                }
            }
        }
        let ids: HashSet<NodeId> =
            parts.into_iter().filter(|p| p.1 > 1 && !boxed.contains(&p.0)).map(|p| p.0).collect();
        if ids.is_empty() {
            return Vec::new();
        }
        let mut out = self.on_line(line, &ids);
        out.sort_by_key(|(n, _)| std::iter::successors(Some(*n), |&n| self.doc.parent(n)).count());
        out
    }

    /// Whether `b` is of the element `id` or something in it.
    fn is_in(&self, b: &LayoutBox, id: NodeId) -> bool {
        self.holds(id, b.style.node())
    }

    fn holds(&self, id: NodeId, n: NodeId) -> bool {
        std::iter::successors(Some(n), |&n| self.doc.parent(n)).any(|n| n == id)
    }

    /// E207-M4: the block that the inline element `id` is in; none if it has no box.
    fn block_of(&self, id: NodeId) -> Option<NodeId> {
        const REPLACED: [&str; 7] = ["svg", "math", "canvas", "video", "audio", "object", "select"];
        for n in std::iter::successors(self.doc.composed_parent(id), |&n| self.doc.composed_parent(n)) {
            if self.doc.tag_name(n).is_some_and(|t| REPLACED.contains(&t)) {
                return None;
            }
            match self.styled.get(n)?.display {
                Display::None => return None,
                Display::Inline | Display::Contents => {}
                _ => return Some(n),
            }
        }
        None
    }

    /// E207-M4: where the inline element `id`, of which nothing is on a line (it is empty,
    /// or a `<br>`), is in its block `b`: before what comes next on its line, or else after
    /// what comes before it.
    // shortcut: looks through the whole block, and takes no notice of `::after` or of
    // preserved line feeds; let the layout keep the place when a page asks for many.
    fn nothing(&self, b: &LayoutBox, id: NodeId) -> Rect {
        /// A thing in the block: a part of a line, or a block.
        struct Thing<'a> {
            at: usize,
            line: Option<usize>,
            b: &'a LayoutBox,
        }
        let (doc, block) = (self.doc, b.style.node());
        let after = |n: NodeId| {
            let mut up = std::iter::successors(Some(n), |&n| doc.parent(n)).take_while(|&n| n != block);
            up.find_map(|n| doc.next_sibling(n))
        };
        let next = |&n: &NodeId| doc.first_child(n).or_else(|| after(n));
        let order: Vec<NodeId> = std::iter::successors(doc.first_child(block), next).collect();
        let places: std::collections::HashMap<NodeId, usize> = order.iter().copied().zip(0..).collect();
        let (mut lines, mut things): (Vec<&LayoutBox>, Vec<Thing>) = (Vec::new(), Vec::new());
        let mut stack: Vec<(&LayoutBox, bool)> = b.children.iter().rev().map(|c| (c, false)).collect();
        // The texts of each element with how much there is up to the end of each, and how much
        // was seen: which of them a run is of.
        type Texts = (usize, Vec<(usize, NodeId)>);
        let mut read: std::collections::HashMap<NodeId, Texts> = Default::default();
        let len = |t: &str| t.chars().filter(|c| !c.is_whitespace()).count();
        let texts = |n: NodeId| {
            let mut to = 0;
            let text = |n: NodeId| {
                let starfish_dom::NodeKind::Text(t) = doc.kind(n) else { return None };
                to += len(t);
                Some((to, n))
            };
            (0, doc.children(n).into_iter().filter_map(text).collect())
        };
        while let Some((c, on_line)) = stack.pop() {
            let on_line = match c.kind {
                BoxKind::LineBox => {
                    lines.push(c);
                    true
                }
                BoxKind::AnonymousBlock => false,
                BoxKind::InlineBox if !c.children.is_empty() => on_line,
                _ => {
                    let style = style_of(self.styled, c);
                    let flows = c.kind == BoxKind::TextRun || !is_out_of_flow(&style) && style.float == Float::None;
                    let mut node = c.style.node();
                    if c.kind == BoxKind::TextRun && !matches!(c.style, BoxStyleRef::Generated { .. }) {
                        let (seen, texts) = read.entry(node).or_insert_with(|| texts(node));
                        let of = texts.get(texts.partition_point(|t| t.0 <= *seen));
                        *seen += c.text.as_deref().map_or(0, len);
                        node = of.map_or(node, |t| t.1);
                    }
                    if let Some(&at) = places.get(&node).filter(|_| flows) {
                        things.push(Thing { at, line: on_line.then(|| lines.len() - 1), b: c });
                    }
                    continue;
                }
            };
            stack.extend(c.children.iter().rev().map(|c| (c, on_line)));
        }
        let content = b.dimensions.content;
        let (Some(&at), Some(style)) = (places.get(&id), self.styled.get(id)) else {
            return Rect { width: 0.0, height: 0.0, ..content };
        };
        let before = things.iter().filter(|t| t.at < at).max_by_key(|t| t.at);
        let then = things.iter().filter(|t| t.at > at).min_by_key(|t| t.at);
        let breaks = |from: usize, to: usize| {
            order[from.min(to)..to].iter().filter(|&&n| doc.tag_name(n) == Some("br")).count()
        };
        let (vertical, rtl) = (style.writing_mode.is_vertical(), style.starts_far());
        // At the start (or the end) of `r` on `line`, whose baseline is there.
        let on = |line: &LayoutBox, r: Rect, end: bool, baseline: f32| {
            if vertical {
                let y = if end { r.y + r.height } else { r.y };
                return Rect { y, height: 0.0, ..r };
            }
            let lm = style_line_metrics(style, self.measurer);
            let x = if end { r.x + r.width } else { r.x };
            let height = if line.children.is_empty() && r.height == 0.0 { 0.0 } else { lm.ascent + lm.descent };
            Rect { x, y: baseline - lm.ascent, width: 0.0, height }
        };
        let beside = |t: &Thing, line: usize, end: bool| {
            let (line, r) = (lines[line], t.b.dimensions.margin_box());
            let mut baseline = line.dimensions.content.y + line.baseline;
            let mut back = rtl;
            if t.b.kind == BoxKind::TextRun {
                let own = style_of(self.styled, t.b);
                baseline = t.b.dimensions.content.y + style_line_metrics(&own, self.measurer).ascent;
                // Text goes its own way on the line.
                back = t.b.text.as_deref().is_some_and(|t| crate::bidi::plaintext(t) == Direction::Rtl);
            }
            on(line, r, end != back, baseline)
        };
        let next_on_line = then.and_then(|t| Some((t, t.line?))).filter(|(t, _)| breaks(at, t.at) == 0);
        if let Some((t, line)) = next_on_line {
            return beside(t, line, false);
        }
        let gone = breaks(before.map_or(0, |t| t.at), at);
        match before {
            Some(t) if gone == 0 => match t.line {
                Some(line) => beside(t, line, true),
                None => {
                    let r = t.b.dimensions.border_box();
                    Rect { x: content.x, y: r.y + r.height, width: 0.0, height: 0.0 }
                }
            },
            _ => {
                let first = before.and_then(|t| t.line).unwrap_or(0);
                match lines.get(first + gone) {
                    Some(line) => {
                        let r = line.dimensions.content;
                        on(line, r, rtl, r.y + line.baseline)
                    }
                    None => Rect { width: 0.0, height: 0.0, ..content },
                }
            }
        }
    }

    /// The part of the inline element `id` on a line.
    fn line(
        &self,
        line: &LayoutBox,
        (id, up): (NodeId, &Line),
        out: &mut Vec<(Rect, Option<Map>)>,
    ) {
        let mut extent: Option<(f32, f32)> = None;
        let mut height: Option<(f32, f32)> = None;
        let mut baseline = line.dimensions.content.y + line.baseline;
        // E208-M3: along a vertical line, `x` is what goes down.
        let vertical = self.styled.get(id).is_some_and(|s| s.writing_mode.is_vertical());
        let along = |r: Rect| match vertical {
            true => Rect { x: r.y, y: r.x, width: r.height, height: r.width },
            false => r,
        };
        let up_line = vertical && self.styled.get(id).is_some_and(|s| s.starts_far());
        let mut stack: Vec<&LayoutBox> = line.children.iter().rev().collect();
        while let Some(b) = stack.pop() {
            // E159-M2: the space before it, when that is in the element.
            if let Some((_, w)) = b.space.filter(|s| self.holds(id, s.0)) {
                let m = along(b.dimensions.margin_box());
                let right = if up_line { m.x + m.width + w } else { m.x };
                let (lo, hi) = extent.unwrap_or((right - w, right));
                extent = Some((lo.min(right - w), hi.max(right)));
            }
            let style = style_of(self.styled, b);
            let flows = b.kind == BoxKind::TextRun || !is_out_of_flow(&style) && style.float == Float::None;
            if !flows || !self.is_in(b, id) {
                match b.kind {
                    BoxKind::InlineBox => stack.extend(b.children.iter().rev()),
                    BoxKind::TextRun => {}
                    _ if b.style.node() != id && self.is_in(b, id) => {} // E146-M4: as in `walk`
                    _ => {
                        self.walk(b, (id, up), Seek::Inline, (out, &mut Position::Static));
                    }
                }
                continue;
            }
            let own = matches!(b.style, BoxStyleRef::Node(n) if n == id);
            let r = along(b.dimensions.border_box());
            // E117-M4: and an atomic inline (an `<svg>`, a `<canvas>`) is its box.
            if own && b.kind != BoxKind::TextRun {
                out.push(((self.area)(&b.dimensions), None));
                continue;
            }
            if own {
                height = Some((r.y, r.height));
            } else if b.kind == BoxKind::TextRun {
                baseline = r.y + style_line_metrics(&style, self.measurer).ascent;
                if vertical {
                    height = Some((r.y, r.height));
                }
            }
            let m = along(b.dimensions.margin_box());
            let (lo, hi) = extent.unwrap_or((m.x, m.x + m.width));
            extent = Some((lo.min(m.x), hi.max(m.x + m.width)));
        }
        let (Some((x, right)), Some(style)) = (extent, self.styled.get(id)) else { return };
        let lm = style_line_metrics(style, self.measurer);
        let (y, height) = height.unwrap_or((baseline - lm.ascent, lm.ascent + lm.descent));
        out.push((along(Rect { x, y, width: right - x, height }), None));
    }
}
