//! E216-M3: `text-decoration-inset`: where the lines of each decorating box start and end,
//! which only the whole page tells (CSS Text Decoration 4 §2.8).

use std::collections::HashMap;

use starfish_dom::{Document, NodeId};
use starfish_style::{Direction, StyledTree, WritingMode};

use crate::boxtree::{style_of, BoxKind, LayoutBox};
use crate::inline::decorating_boxes;

/// Of a decorating box, for one run of text: where on the line, from the start of the run,
/// its decoration starts and ends, and if the run is the first and the last one there.
pub type DecoEnds = Box<[(f32, f32, bool, bool)]>;

/// From where to where `run` is on its line, left to right as its text is seen upright.
fn along(run: &LayoutBox, styled: &StyledTree) -> (f32, f32) {
    let r = run.dimensions.content;
    match style_of(styled, run).writing_mode {
        WritingMode::SidewaysLr => (-(r.y + r.height), -r.y),
        w if w.is_vertical() => (r.y, r.y + r.height),
        _ => (r.x, r.x + r.width),
    }
}

/// Every decorated run of text in `b`, with the numbers of the block its line is in (each
/// is decorated on its own, §2.1) and of the line.
fn each(
    b: &mut LayoutBox,
    mut at: (usize, usize),
    count: &mut usize,
    styled: &StyledTree,
    f: &mut dyn FnMut(&mut LayoutBox, (usize, usize)),
) {
    if b.kind == BoxKind::LineBox {
        *count += 1;
        at.1 = *count;
    }
    if b.kind == BoxKind::TextRun && !style_of(styled, b).decoration_boxes().as_slice().is_empty() {
        f(b, at);
    }
    if b.children.iter().any(|c| c.kind == BoxKind::LineBox) {
        *count += 1;
        at.0 = *count;
    }
    b.children.iter_mut().for_each(|c| each(c, at, count, styled, f));
}

/// Set `LayoutBox::deco_ends` of all text in the laid out `root`.
pub(crate) fn insets(root: &mut LayoutBox, styled: &StyledTree, doc: &Document) {
    // The lines each box decorates, and how far.
    let mut lines: HashMap<(NodeId, usize), Vec<(usize, f32, f32)>> = HashMap::new();
    each(root, (0, 0), &mut 0, styled, &mut |run, (block, line)| {
        let (a, b) = along(run, styled);
        for id in decorating_boxes(&run.style, styled, doc) {
            let of = lines.entry((id, block)).or_default();
            match of.last_mut().filter(|l| l.0 == line) {
                Some(l) => (l.1, l.2) = (l.1.min(a), l.2.max(b)),
                None => of.push((line, a, b)),
            }
        }
    });
    each(root, (0, 0), &mut 0, styled, &mut |run, (block, line)| {
        let (a, b) = along(run, styled);
        let ends = decorating_boxes(&run.style, styled, doc).into_iter().map(|id| {
            let of = &lines[&(id, block)];
            let i = of.partition_point(|l| l.0 < line);
            let (_, left, right) = of[i];
            let Some(s) = styled.get(id) else { return (0.0, 0.0, false, false) };
            let [start, end] = s.decoration_inset();
            let start = if i == 0 || s.cloned_edges() { start } else { 0.0 };
            let end = if i + 1 == of.len() || s.cloned_edges() { end } else { 0.0 };
            let (l, r) = if s.direction == Direction::Rtl { (end, start) } else { (start, end) };
            (left + l - a, right - r - a, a == left, b == right)
        });
        run.deco_ends = Some(ends.collect());
    });
}
