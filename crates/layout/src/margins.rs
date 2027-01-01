//! E108-M7: collapsing vertical margins (CSS 2.1 §8.3.1). A block's top edge
//! can only be placed knowing the margins inside it that meet it, so those are
//! read from the box tree before it is laid out ([`leading`]); what is left
//! open below it comes out of its layout ([`Collapse::bottom`]).

use starfish_dom::Document;
use starfish_style::{Clear, ComputedStyle, ContainerType, ContentVisibility, Display, Float};
use starfish_style::{Length, Position, StyledTree};

use crate::block::{content_from_specified, resolve, resolve_or_zero};
use crate::boxtree::{is_out_of_flow, style_of, BoxKind, BoxStyleRef, LayoutBox};

/// Margins that meet: they count as the largest one plus the most negative.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(crate) struct Strut {
    positive: f32,
    negative: f32,
}

impl Strut {
    pub(crate) fn of(margin: f32) -> Strut {
        Strut { positive: margin.max(0.0), negative: margin.min(0.0) }
    }

    pub(crate) fn join(self, o: Strut) -> Strut {
        Strut {
            positive: self.positive.max(o.positive),
            negative: self.negative.min(o.negative),
        }
    }

    pub(crate) fn sum(self) -> f32 {
        self.positive + self.negative
    }
}

/// On a block whose margins collapse with those of its children.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(crate) struct Collapse {
    /// All margins that meet at the block's top edge.
    pub(crate) top: Strut,
    /// Those that meet at its bottom edge, set by its layout.
    pub(crate) bottom: Strut,
    /// [`Leading::through`], which decides where the next block goes.
    pub(crate) through: bool,
}

/// The margins that meet at the top edge of a block.
pub(crate) struct Leading {
    pub(crate) top: Strut,
    /// For an empty block its bottom margin too, else `top`.
    pub(crate) all: Strut,
    /// Nothing separates the block's top and bottom margins.
    pub(crate) through: bool,
    /// E108-M6: the widest float met on the way (its margin box, when its
    /// width is given).
    pub(crate) float_w: f32,
}

/// Whether the in-flow block `b` lays out its content on its own: no margin
/// of a child collapses with its own, and no float outside reaches in.
// shortcut: `align-content` on a block is not looked at.
pub(crate) fn independent(b: &LayoutBox, s: &ComputedStyle, styled: &StyledTree, doc: &Document) -> bool {
    b.replaced_block
        || b.kind != BoxKind::AnonymousBlock
            && (!matches!(s.display, Display::Block | Display::Inline)
                || b.overflow(styled).scrolls()
                || is_out_of_flow(s)
                || matches!(doc.tag_name(b.style.node()), Some("button" | "fieldset"))
                || s.is_multicol()
                || s.align_content != starfish_style::JustifyContent::Normal // E203-M3
                || s.clamps().is_some() // E218-M2
                || s.contain_layout
                || s.contain_paint
                || s.container_type != ContainerType::Normal
                || s.content_visibility != ContentVisibility::Visible)
        || s.writing_mode.is_vertical()
        || matches!(s.writing_mode, starfish_style::WritingMode::Parallel(_))
}

/// The margins of `b` and what is in it that meet at its top edge, in a
/// containing block `cbw` wide. `cleared`: a box with this `clear` at the top
/// edge would move below a float.
pub(crate) fn leading(
    b: &LayoutBox,
    s: &ComputedStyle,
    cbw: f32,
    styled: &StyledTree,
    doc: &Document,
    cleared: &dyn Fn(Clear) -> bool,
) -> Leading {
    leading_at(b, s, cbw, styled, doc, cleared, b.cb_height.is_some(), 0)
}

/// E108-M6: `leading` of a box `depth` boxes in; E221-M3: its containing block has a height
/// (`definite`), which the box itself may still have to be told.
// shortcut: margins collapse through at most 64 boxes, so that a page nesting
// boxes a thousand deep does not run out of stack; walk them in a loop if a
// page needs more.
#[allow(clippy::too_many_arguments)]
fn leading_at(
    b: &LayoutBox,
    s: &ComputedStyle,
    cbw: f32,
    styled: &StyledTree,
    doc: &Document,
    cleared: &dyn Fn(Clear) -> bool,
    definite: bool,
    depth: u32,
) -> Leading {
    let mut top = Strut::of(resolve_or_zero(&s.margin_top, cbw));
    let mut float_w = 0.0f32;
    let stop = |top, float_w| Leading { top, all: top, through: false, float_w };
    let pad = |l: &Length| resolve_or_zero(l, cbw);
    let deep = depth >= 64;
    if deep || independent(b, s, styled, doc) || s.border_top_width > 0.0 || pad(&s.padding_top) > 0.0 {
        return stop(top, 0.0);
    }
    let edges = s.border_left_width + s.border_right_width + pad(&s.padding_left) + pad(&s.padding_right);
    let inner = match resolve(&s.width, cbw) {
        Some(w) => content_from_specified(w, s.box_sizing, edges),
        None => cbw - edges - pad(&s.margin_left) - pad(&s.margin_right),
    };
    let high = match &s.height {
        Length::Px(_) => true,
        Length::Auto | Length::Content(_) => definite && matches!(b.style, BoxStyleRef::Anonymous(_)),
        _ => definite,
    };
    let mut floated = false;
    for c in b.source.as_ref().unwrap_or(&b.children) {
        if c.is_inline_level() {
            if takes_a_line(c, styled) {
                return stop(top, float_w);
            }
            continue;
        }
        let cs = style_of(styled, c);
        if is_out_of_flow(&cs) {
            let float = cs.float != Float::None && !matches!(cs.position, Position::Absolute | Position::Fixed);
            floated |= float;
            if let Some(w) = resolve(&cs.width, inner).filter(|_| float) {
                let edges = cs.border_left_width + cs.border_right_width + pad(&cs.padding_left) + pad(&cs.padding_right);
                let w = content_from_specified(w, cs.box_sizing, edges) + edges;
                float_w = float_w.max(w + pad(&cs.margin_left) + pad(&cs.margin_right));
            }
            continue;
        }
        if cs.clear != Clear::None && (floated || cleared(cs.clear)) {
            return stop(top, float_w);
        }
        // E108-M6: a box with its own flow that does not fit beside a float
        // goes below it, which parts its margin from those above, as
        // clearance does (Chrome).
        // shortcut: only a float and a box whose widths are given count.
        let fits = |w| w + float_w <= inner + 0.01;
        if float_w > 0.0 && independent(c, &cs, styled, doc) && resolve(&cs.width, inner).is_some_and(|w| !fits(w)) {
            return stop(top, float_w);
        }
        let inside = leading_at(c, &cs, inner, styled, doc, cleared, high, depth + 1);
        top = top.join(inside.all);
        float_w = float_w.max(inside.float_w);
        if !inside.through {
            return stop(top, float_w);
        }
    }
    let zero = |l: &Length| match l {
        Length::Px(v) => *v == 0.0,
        Length::Percent(p) => *p == 0.0 || !definite,
        Length::Calc { .. } => !definite,
        Length::Auto | Length::Content(_) => true,
        _ => false,
    };
    let empty = zero(&s.height)
        && match &s.min_height {
            Length::Calc { px, .. } if !definite => *px <= 0.0,
            l => zero(l),
        }
        && s.aspect_ratio.is_none()
        && s.border_bottom_width == 0.0
        && pad(&s.padding_bottom) == 0.0;
    if !empty {
        return stop(top, float_w);
    }
    Leading { top, all: top.join(Strut::of(pad(&s.margin_bottom))), through: true, float_w }
}

/// E220-M2: say which margins of the blocks in `b` the `margin-trim` of the block containers
/// among them takes off (CSS Box 4 §4.3.1); flex and grid containers do so themselves.
pub(crate) fn trim(b: &mut LayoutBox, styled: &StyledTree, doc: &Document) {
    fn clear(b: &mut LayoutBox) {
        for c in &mut b.children {
            c.margins_off = [false; 4];
            clear(c);
        }
    }
    fn mark(b: &mut LayoutBox, styled: &StyledTree, doc: &Document) {
        use Display::{Flex, Grid, Inline, InlineFlex, InlineGrid, InlineTable, Table};
        // (A text has the style of its element.)
        if matches!(b.kind, BoxKind::BlockContainer | BoxKind::InlineBlock) {
            let (on, blocks) = b.own_style(styled).map_or_else(Default::default, |s| {
                (s.margin_trim, !matches!(s.display, Flex | Grid | Inline | InlineFlex | InlineGrid | InlineTable | Table))
            });
            for end in [false, true] {
                if blocks && if end { on.block_end } else { on.block_start } {
                    trim_side(b, end, styled, doc, 0);
                }
            }
        }
        b.children.iter_mut().for_each(|c| mark(c, styled, doc));
    }
    clear(b);
    mark(b, styled, doc);
}

/// The margins that meet at the top (or at its `end`) inside the block `b`.
// shortcut: `clear` does not part them; it does when a page trims beside floats.
fn trim_side(b: &mut LayoutBox, end: bool, styled: &StyledTree, doc: &Document, depth: u32) {
    let n = b.children.len();
    for i in 0..n {
        let c = &mut b.children[if end { n - 1 - i } else { i }];
        if c.is_inline_level() {
            if takes_a_line(c, styled) {
                return;
            }
            continue;
        }
        let s = style_of(styled, c);
        if is_out_of_flow(&s) {
            continue;
        }
        let through = depth < 64 && passes(c, &s, styled, doc, depth);
        let edge = |border: f32, padding: &Length| border == 0.0 && resolve_or_zero(padding, 1.0) == 0.0;
        let open = match end {
            false => edge(s.border_top_width, &s.padding_top),
            true => edge(s.border_bottom_width, &s.padding_bottom) && no_height(&s),
        };
        let inside = depth < 64 && open && !independent(c, &s, styled, doc);
        drop(s);
        c.margins_off[0] |= through || !end;
        c.margins_off[2] |= through || end;
        if inside {
            trim_side(c, end, styled, doc, depth + 1);
        }
        if !through {
            return;
        }
    }
}

/// Whether nothing parts the top and the bottom margin of `b`, before its width is known.
fn passes(b: &LayoutBox, s: &ComputedStyle, styled: &StyledTree, doc: &Document, depth: u32) -> bool {
    let edges = s.border_top_width + s.border_bottom_width
        + resolve_or_zero(&s.padding_top, 1.0) + resolve_or_zero(&s.padding_bottom, 1.0);
    depth < 64 && edges == 0.0 && no_height(s) && !independent(b, s, styled, doc)
        && b.children.iter().all(|c| {
            if c.is_inline_level() {
                return !takes_a_line(c, styled);
            }
            let s = style_of(styled, c);
            is_out_of_flow(&s) || passes(c, &s, styled, doc, depth + 1)
        })
}

fn no_height(s: &ComputedStyle) -> bool {
    let none = |l: &Length| matches!(l, Length::Auto | Length::Content(_) | Length::Px(0.0));
    none(&s.height) && none(&s.min_height) && s.aspect_ratio.is_none()
}

/// E220-M3: the sides (top, right, bottom, left) whose margins the container styled `s` takes
/// off its items.
pub(crate) fn trimmed_sides(s: &ComputedStyle) -> [bool; 4] {
    let (axes, t) = (crate::grid::Axes::of(s), s.margin_trim);
    let of = |i: usize| {
        let (start, end) = if (i == 0) != axes.vertical { (t.inline_start, t.inline_end) } else { (t.block_start, t.block_end) };
        if axes.far[i] { (end, start) } else { (start, end) }
    };
    let ((left, right), (top, bottom)) = (of(0), of(1));
    [top, right, bottom, left]
}

/// Whether the inline-level box `c` makes a line box with a height.
pub(crate) fn takes_a_line(c: &LayoutBox, styled: &StyledTree) -> bool {
    match c.kind {
        _ if c.oof_on_line => false,
        BoxKind::TextRun => {
            let text = c.text.as_deref().unwrap_or_default();
            !(text.is_empty() || text == " " && style_of(styled, c).white_space.collapses())
        }
        BoxKind::InlineBox => {
            let s = style_of(styled, c);
            let edge = |l: &Length| !matches!(l, Length::Auto) && *l != Length::Px(0.0);
            let left = edge(&s.margin_left) || edge(&s.padding_left) || s.border_left_width > 0.0;
            let right = edge(&s.margin_right) || edge(&s.padding_right) || s.border_right_width > 0.0;
            left && !c.split_edges.0
                || right && !c.split_edges.1
                || c.children.iter().any(|c| {
                    (c.is_inline_level() || !is_out_of_flow(&style_of(styled, c)))
                        && takes_a_line(c, styled)
                })
        }
        _ => true,
    }
}

#[cfg(test)]
mod tests {
    use starfish_css::parse_stylesheet;
    use starfish_html::parse;
    use starfish_style::{style_tree, Viewport};

    use super::*;

    /// The top and height of the border boxes of `#a`, `#b`, … in `html`, in a
    /// window 800 px wide with 10 px lines.
    fn tops(html: &str) -> Vec<(f32, f32)> {
        let doc = parse(&format!("<!DOCTYPE html><body>{html}"));
        let css = "html,body,div,p{display:block} body{margin:8px;font-size:10px;line-height:10px}
            p{margin:16px 0} .f{float:left;width:50px;height:60px} .h{overflow:hidden}";
        let styled = style_tree(&doc, &[parse_stylesheet(css)]);
        let root = crate::layout(
            &doc, &styled, Viewport::from_width(800.0).width, &crate::DefaultMeasurer, &crate::NoImages,
        );
        let mut found = Vec::new();
        fn walk(b: &LayoutBox, doc: &Document, out: &mut Vec<(String, (f32, f32))>) {
            let id = doc.get_attribute(b.style.node(), "id");
            if let (Some(id), BoxKind::BlockContainer) = (id, b.kind) {
                let r = b.dimensions.border_box();
                out.push((id.to_string(), (r.y, r.height)));
            }
            b.children.iter().for_each(|c| walk(c, doc, out));
        }
        walk(&root, &doc, &mut found);
        found.sort_by(|a, b| a.0.cmp(&b.0));
        found.into_iter().map(|f| f.1).collect()
    }

    /// The numbers are those of Chrome.
    #[test]
    fn margins_meet() {
        // Siblings, and the first and last child with the parents.
        assert_eq!(
            tops("<div id=a><div id=b><p id=c>x</p></div></div><p id=d>x</p>"),
            [(16.0, 10.0), (16.0, 10.0), (16.0, 10.0), (42.0, 10.0)]
        );
        // Padding, a height and `overflow` keep them apart.
        assert_eq!(
            tops("<div id=a style='padding:1px 0'><p>x</p></div><div id=b style='height:20px'><p>x</p></div>\
                  <div id=c class=h><p>x</p></div><p id=d>x</p>"),
            [(8.0, 44.0), (68.0, 20.0), (88.0, 42.0), (146.0, 10.0)]
        );
        // Negative ones add to the largest; an empty block lets them through.
        assert_eq!(
            tops("<div id=a style='margin:20px 0 -10px'>x</div><div id=b style='margin:-5px 0 30px'>x</div>\
                  <div id=c style='margin:40px 0 50px'></div><p id=d>x</p>"),
            [(20.0, 10.0), (20.0, 10.0), (70.0, 0.0), (80.0, 10.0)]
        );
    }

    #[test]
    fn floats_and_clearance() {
        // `clear` parts the margins; a box with its own flow stays beside.
        assert_eq!(
            tops("<div class=f></div><p id=a>x</p><div id=b class=h><p>x</p></div>\
                  <div id=c style='clear:left;margin-top:30px'><p>x</p></div><p id=d>x</p>"),
            [(16.0, 10.0), (42.0, 42.0), (114.0, 10.0), (140.0, 10.0)]
        );
        // A float makes the box around it higher only when that has its own flow.
        assert_eq!(
            tops("<div id=a><div class=f></div></div><div id=b class=h><div class=f></div></div>"),
            [(8.0, 0.0), (8.0, 60.0)]
        );
        // E108-M6: a box with its own flow too wide to be beside a float goes
        // right below it (Chrome's numbers).
        assert_eq!(
            tops("<div id=a><div><div class=f style='width:792px'></div></div>\
                  <div id=b class=h style='margin-top:100px;width:792px;height:1px'></div></div>"),
            [(8.0, 61.0), (68.0, 1.0)]
        );
    }

    /// The way down past a float ends, however its edge is rounded.
    #[test]
    fn a_wide_box_goes_below_a_float() {
        for i in 0..200 {
            let (pad, h) = (i as f32 * 0.1, 200.0 + i as f32 * 0.3);
            let t = tops(&format!(
                "<div class=f style='height:{h}px'></div><div style='padding-top:{pad}px'>\
                 <div id=a class=h style='width:780px'>x</div></div>"
            ));
            assert!((t[0].0 - (8.0 + h)).abs() < 0.01, "{i}: {t:?}");
        }
    }
}
