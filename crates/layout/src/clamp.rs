//! E218-M2: `line-clamp` (CSS Overflow 4 §4): a box is laid out as if the content after its
//! clamp point were not there. That point is found in a layout of all of it; what comes after
//! it keeps the place it has in that one, and is not seen.

use std::rc::Rc;

use starfish_dom::Document;
use starfish_style::{ComputedStyle, Float, Position, StyledTree};

use crate::block::{clamp_height, pb_v, specified_height};
use crate::boxtree::{is_out_of_flow, rides_line, style_of, BoxKind, LayoutBox};
use crate::margins::{independent, Strut};

/// On a box with lines: how many it keeps.
#[derive(Debug, Clone)]
pub(crate) struct Clamp {
    pub(crate) lines: usize,
    /// Content that is not on its lines is cut off after them.
    pub(crate) more: bool,
    /// What the last line ends with then (`block-ellipsis`).
    pub(crate) ending: Rc<str>,
    /// It is from `-webkit-line-clamp`: a box that starts that line stays, as in browsers.
    pub(crate) legacy: bool,
    /// The box itself clamps, not one around it.
    pub(crate) own: bool,
    /// Set by its layout: something is cut off.
    pub(crate) cut: bool,
}

/// Where the content ends: after `lines` lines of the box that `path` leads to through the
/// children of each, or before a child of it.
#[derive(Debug, Clone, PartialEq)]
struct Point {
    path: Vec<usize>,
    end: End,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum End {
    Lines(usize),
    Child(usize),
}

/// Whether the children of `b` are on lines.
pub(crate) fn has_lines(b: &LayoutBox, styled: &StyledTree) -> bool {
    b.children.iter().any(LayoutBox::is_inline_level)
        && b.children.iter().all(|c| c.is_inline_level() || rides_line(c, styled))
}

/// Lay out the children of `b`, which clamps, with `lay`. `limit`: how high its content may be.
// shortcut: a box in more than four others that clamp does not, as each lays out what is in it
// up to four times; upgrade when a page nests them.
pub(crate) fn lay(
    b: &mut LayoutBox,
    style: &ComputedStyle,
    limit: Option<f32>,
    (styled, doc, cache): (&StyledTree, &Document, &crate::cache::LayoutCache),
    lay: &mut dyn FnMut(&mut LayoutBox),
) {
    if b.clamp.as_ref().is_some_and(|c| c.own) {
        b.clamp = None;
    }
    let depth = cache.clamps.get();
    let Some(clamp) = style.clamps().filter(|_| depth < 4) else { return lay(b) };
    let limit = limit.filter(|_| clamp.by_height);
    let most = clamp.lines.map_or(usize::MAX, |n| n as usize);
    if limit.is_none() && most == usize::MAX || b.children.is_empty() {
        return lay(b);
    }
    let ending: Rc<str> = clamp.ending().into();
    let legacy = clamp.how == starfish_style::clamp::Continue::Legacy;
    let on = |lines, more, own| Some(Box::new(Clamp { lines, more, ending: ending.clone(), legacy, own, cut: false }));
    cache.clamps.set(depth + 1);
    if limit.is_none() && has_lines(b, styled) {
        b.clamp = on(most, false, true);
        lay(b);
        cache.clamps.set(depth);
        if b.clamp.as_ref().is_some_and(|c| c.cut) {
            let bottom = b.dimensions.content.y + b.dimensions.content.height;
            cut_floats(&mut b.children, bottom, styled);
        }
        return;
    }
    let built: Vec<LayoutBox> = b.children.iter().map(LayoutBox::fresh).collect();
    // Which lines there are is not known before they are balanced, and how these are balanced
    // not before.
    let greedy = cache.greedy.replace(limit.is_some());
    let others = cache.balances.replace(false);
    lay(b);
    cache.greedy.set(greedy);
    let mut all = None;
    let mut last = None;
    for _ in 0..3 {
        let found = find(b, most, limit, styled, doc);
        let balance = last.is_none() && all.is_none() && limit.is_some() && cache.balances.get();
        if found.is_none() && !balance || found.is_some() && found == last {
            break;
        }
        let laid = std::mem::replace(&mut b.children, built.iter().map(LayoutBox::fresh).collect());
        all.get_or_insert(laid);
        b.clamp = None;
        if let Some(p) = &found {
            cut(b, &p.path, p.end, &on, (styled, doc));
            // (Of its floats it is only as high as its lines.)
            let own = b.clamp.get_or_insert_with(|| on(usize::MAX, false, true).unwrap());
            (own.own, own.cut) = (true, true);
        }
        last = found;
        lay(b);
        if last.is_none() {
            all = None;
        }
    }
    cache.clamps.set(depth);
    cache.balances.set(others || cache.balances.get());
    if let (Some(p), Some(laid)) = (last, all) {
        let bottom = b.dimensions.content.y + b.dimensions.content.height;
        cut_floats(&mut b.children, bottom, styled);
        put_back(b, laid, &p.path, p.end, styled);
        b.source = Some(built);
    }
}

/// A box around what is looked at: how high it is depends on that.
struct Around<'a> {
    b: &'a LayoutBox,
    style: ComputedStyle,
}

struct Search<'a> {
    left: usize,
    limit: Option<f32>,
    styled: &'a StyledTree,
    doc: &'a Document,
    container: &'a LayoutBox,
    /// E219-M2: `text-box-trim` is for the line before the point.
    trims: bool,
    around: Vec<Around<'a>>,
    path: Vec<usize>,
    /// The last point up to which all fits.
    best: Option<Point>,
    /// No more lines after `best`, if there is more.
    full: bool,
}

fn find(b: &LayoutBox, most: usize, limit: Option<f32>, styled: &StyledTree, doc: &Document) -> Option<Point> {
    let trims = crate::block::join_trim(b.trim, &style_of(styled, b)).end;
    let mut s = Search { left: most, limit, styled, doc, container: b, trims, around: Vec::new(), path: Vec::new(), best: None, full: most == 0 };
    let none = || Point {
        path: Vec::new(),
        end: if b.children.iter().any(|c| c.kind == BoxKind::LineBox) { End::Lines(0) } else { End::Child(0) },
    };
    s.visit(b).then(|| s.best.unwrap_or_else(none))
}

impl<'a> Search<'a> {
    /// Look at the content of `b`; whether it does not fit.
    fn visit(&mut self, b: &'a LayoutBox) -> bool {
        let (mut y, mut margins) = (b.dimensions.content.y, Strut::default());
        let mut lines = 0;
        for (i, c) in b.children.iter().enumerate() {
            let style = style_of(self.styled, c);
            if c.ellipsis_hidden || c.kind != BoxKind::LineBox && c.kind != BoxKind::AnonymousBlock && is_out_of_flow(&style) {
                continue;
            }
            let size = c.dimensions.border_box();
            let line = c.kind == BoxKind::LineBox;
            if self.full && (line || size.height > 0.0 || !c.children.is_empty()) {
                return true;
            }
            if line {
                lines += 1;
                // (Not one that has only floats.)
                if size.height == 0.0 && !c.children.is_empty() && c.children.iter().all(|k| k.oof_on_line) {
                    continue;
                }
                (y, margins) = (size.y + size.height, Strut::default());
                let open = |a: &Around| a.b.dimensions.border.bottom == 0.0 && a.b.dimensions.padding.bottom == 0.0;
                let spare = if self.trims && self.around.iter().all(open) { c.spare.1 } else { 0.0 };
                if !self.fits(y - spare, margins) {
                    return true;
                }
                self.left = self.left.saturating_sub(1);
                self.full = self.left == 0;
                self.best = Some(Point { path: self.path.clone(), end: End::Lines(lines) });
                continue;
            }
            if opens(c, &style, self.styled, self.doc) {
                self.around.push(Around { b: c, style: style.into_owned() });
                self.path.push(i);
                let over = self.visit(c);
                self.around.pop();
                self.path.pop();
                if over {
                    return true;
                }
            }
            let own = Strut::of(c.dimensions.margin.bottom);
            match c.collapse {
                Some(m) if m.through && size.height == 0.0 => margins = margins.join(m.top).join(m.bottom),
                m => (y, margins) = (size.y + size.height, m.map_or(own, |m| m.bottom)),
            }
            if !self.fits(y, margins) {
                return true;
            }
            if !self.full {
                self.best = Some(Point { path: self.path.clone(), end: End::Child(i + 1) });
            }
        }
        false
    }

    /// Whether the container is as high as it may be, or less, when the content of the last
    /// box in `around` ends at `y` and `margins` come after that.
    // shortcut: a box that `position: relative` moved is taken where it is, and floats do not
    // count; upgrade when a page clamps around those.
    fn fits(&self, mut y: f32, mut margins: Strut) -> bool {
        let Some(limit) = self.limit else { return true };
        for a in self.around.iter().rev() {
            let (d, pb) = (&a.b.dimensions, pb_v(a.b));
            let open = d.border.bottom == 0.0 && d.padding.bottom == 0.0;
            let own = Strut::of(d.margin.bottom);
            let auto = specified_height(&a.style, a.b.cb_height).is_none();
            let natural = y - d.content.y + if open && auto { 0.0 } else { margins.sum() };
            let h = match auto {
                true => clamp_height(natural, &a.style, a.b.cb_height, pb),
                false => d.content.height,
            };
            margins = if open && auto && h == natural { margins.join(own) } else { own };
            y = d.content.y + h + d.padding.bottom + d.border.bottom;
        }
        y + margins.sum() - self.container.dimensions.content.y <= limit + 0.01
    }
}

/// Whether the lines in the block `b` are some of those of the box around it.
fn opens(b: &LayoutBox, style: &ComputedStyle, styled: &StyledTree, doc: &Document) -> bool {
    matches!(b.kind, BoxKind::BlockContainer | BoxKind::AnonymousBlock)
        && !independent(b, style, styled, doc)
        && style.size_contained().1.is_none()
}

/// Whether a box after the clamp point stays.
fn stays(c: &LayoutBox, styled: &StyledTree) -> bool {
    let positioned = || matches!(style_of(styled, c).position, Position::Absolute | Position::Fixed);
    c.kind != BoxKind::AnonymousBlock && c.kind != BoxKind::LineBox && !c.is_inline_level() && positioned()
}

type On<'a> = &'a dyn Fn(usize, bool, bool) -> Option<Box<Clamp>>;

/// Take out of `b`, not laid out yet, what comes after the point.
fn cut(b: &mut LayoutBox, path: &[usize], end: End, on: On, of: (&StyledTree, &Document)) {
    let at = match (path.split_first(), end) {
        (Some((&i, rest)), _) => {
            cut(&mut b.children[i], rest, end, on, of);
            i + 1
        }
        (None, End::Lines(n)) => {
            b.clamp = on(n, n > 0, false);
            return;
        }
        (None, End::Child(i)) => {
            // The line right before it ends in the ellipsis.
            let flows = |c: &&mut LayoutBox| !is_out_of_flow(&style_of(of.0, c)) || c.kind == BoxKind::AnonymousBlock;
            let mut before = b.children[..i].iter_mut().rev().find(flows);
            while let Some(c) = before {
                if !opens(c, &style_of(of.0, c), of.0, of.1) {
                    break;
                }
                if has_lines(c, of.0) {
                    c.clamp = on(usize::MAX, true, false);
                    break;
                }
                before = c.children.iter_mut().rev().find(flows);
            }
            i
        }
    };
    let rest = b.children.split_off(at);
    b.children.extend(rest.into_iter().filter(|c| stays(c, of.0)));
}

/// Put what `cut` took out of `b` back, as it is in `laid`, out of sight.
fn put_back(b: &mut LayoutBox, laid: Vec<LayoutBox>, path: &[usize], end: End, styled: &StyledTree) {
    let mut laid = laid;
    let at = match (path.split_first(), end) {
        (Some((&i, rest)), _) => {
            let inside = std::mem::take(&mut laid[i].children);
            put_back(&mut b.children[i], inside, rest, end, styled);
            i + 1
        }
        // (The lines are gone, as where no other box is clamped.)
        (None, End::Lines(_)) => return,
        (None, End::Child(i)) => i,
    };
    let rest = laid.split_off(at.min(laid.len()));
    for mut c in rest.into_iter().filter(|c| !stays(c, styled)) {
        hide(&mut c, (false, false), styled);
        b.children.push(c);
    }
}

/// Hide `b` and what is in it, but for positioned boxes whose containing block is not hidden.
/// `holds`: one that is, for those with `absolute` and for the `fixed` ones.
pub(crate) fn hide(b: &mut LayoutBox, holds: (bool, bool), styled: &StyledTree) {
    let position = match b.kind {
        BoxKind::LineBox | BoxKind::AnonymousBlock | BoxKind::TextRun => Position::Static,
        _ => style_of(styled, b).position,
    };
    if position == Position::Absolute && !holds.0 || position == Position::Fixed && !holds.1 {
        return;
    }
    let own = b.holds(styled);
    b.ellipsis_hidden = true;
    b.seen_to = Some(f32::NEG_INFINITY);
    b.children.iter_mut().for_each(|c| hide(c, (holds.0 || own.0, holds.1 || own.1), styled));
}

/// The floats in `boxes` are seen down to `bottom`.
fn cut_floats(boxes: &mut [LayoutBox], bottom: f32, styled: &StyledTree) {
    for c in boxes {
        let own = !matches!(c.kind, BoxKind::LineBox | BoxKind::AnonymousBlock | BoxKind::TextRun);
        let style = style_of(styled, c);
        if c.seen_to.is_some() {
            continue;
        }
        if own && style.float != Float::None {
            let d = c.dimensions.margin_box();
            c.seen_to = (d.y + d.height > bottom + 0.01).then_some(bottom);
        } else if !own || !is_out_of_flow(&style) {
            drop(style);
            cut_floats(&mut c.children, bottom, styled);
        }
    }
}
