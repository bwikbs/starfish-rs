//! E221-M2: the size `stretch` (CSS Sizing 4 §6.1): the margin box fills the containing block.
//! To layout it is all of that less what is around the content, as a percentage is: without a
//! definite size to fill it is `auto`, and no limit. Where an absolute box starts, and how high
//! the line of a flex item is, is known to layout only: it fills these in ([`ComputedStyle::fill`]).

use std::rc::Rc;

use starfish_dom::Document;

use crate::computed::{BoxSizing, ComputedStyle, ContentSize, Display, Float, Length, Position};
use crate::{PseudoElement, StyledTree, PSEUDO_SIDES};

impl StyledTree {
    /// The styles to lay out with; `None`: these, as none has the value.
    pub fn with_stretched(&self, doc: &Document) -> Option<StyledTree> {
        let pseudo = |side: &PseudoElement| self.styles.keys().any(|&n| self.pseudo(n, side.clone()).is_some_and(|(s, _)| stretches(s)));
        let sides: Vec<_> = PSEUDO_SIDES.into_iter().filter(|s| *s != PseudoElement::FirstLine && pseudo(s)).collect();
        if sides.is_empty() && !self.has(stretches) {
            return None;
        }
        let mut tree = self.clone();
        for (&n, s) in self.styles.iter().filter(|(_, s)| stretches(s)) {
            let parent = doc.composed_parent(n).and_then(|p| self.get(p));
            tree.styles.insert(n, Rc::new(filled(s, parent, !plain(doc, n))));
        }
        for side in sides {
            for (&n, parent) in &self.styles {
                if let Some((s, text)) = self.pseudo(n, side.clone()).filter(|(s, _)| stretches(s)) {
                    tree.pseudo_map(&side).insert(n, Box::new((filled(s, Some(parent), true), text.clone())));
                }
            }
        }
        Some(tree)
    }
}

/// Whether an element as wide as `auto` is as wide as its block.
fn plain(doc: &Document, n: starfish_dom::NodeId) -> bool {
    !matches!(
        doc.tag_name(n),
        Some("img" | "svg" | "canvas" | "video" | "audio" | "iframe" | "object" | "embed" | "input" | "button" | "select" | "textarea" | "meter" | "progress" | "fieldset" | "legend" | "math") | None
    )
}

const STRETCH: Length = Length::Content(ContentSize::Stretch);

fn stretches(s: &ComputedStyle) -> bool {
    !absolute(s) && s.stretches()
}

fn absolute(s: &ComputedStyle) -> bool {
    matches!(s.position, Position::Absolute | Position::Fixed)
}

impl ComputedStyle {
    /// Whether a size of it is `stretch`.
    pub fn stretches(&self) -> bool {
        let s = self;
        [&s.width, &s.min_width, &s.max_width, &s.height, &s.min_height, &s.max_height].into_iter().any(|l| *l == STRETCH)
    }

    /// `stretch` is these sizes.
    pub fn fill(&mut self, width: &Length, height: &Length) {
        fill([&mut self.width, &mut self.min_width, &mut self.max_width], width);
        fill([&mut self.height, &mut self.min_height, &mut self.max_height], height);
    }
}

fn fill(sizes: [&mut Length; 3], with: &Length) {
    sizes.into_iter().filter(|l| **l == STRETCH).for_each(|l| *l = with.clone());
}

/// `s`, of a box in one styled `parent`, with lengths for `stretch`.
// shortcut: what a `min()` or `max()` of a percentage gives around the box does not count, and
// percentages over and under it are of the height; upgrade if a page has both.
fn filled(s: &ComputedStyle, parent: Option<&ComputedStyle>, replaced: bool) -> ComputedStyle {
    let less = |around: &[&Length], borders: f32| {
        let (px, percent) = around.iter().fold((borders, 0.0), |(px, percent), l| match l {
            Length::Px(v) => (px + v, percent),
            Length::Percent(p) => (px, percent + p),
            Length::Calc { px: v, percent: p } => (px + v, percent + p),
            _ => (px, percent),
        });
        match px {
            0.0 => Length::Percent(100.0 - percent),
            _ => Length::Calc { px: -px, percent: 100.0 - percent },
        }
    };
    // A margin that can meet that of the block around it takes none of its height.
    let flows = s.float == Float::None && !matches!(s.display, Display::Inline | Display::InlineBlock | Display::InlineFlex | Display::InlineGrid | Display::InlineTable);
    let open = parent.filter(|p| flows && shares_margins(p));
    let open_sides = open.map_or([false; 4], |p| {
        let edge = |border: f32, padding: &Length| border == 0.0 && matches!(padding, Length::Px(0.0) | Length::Percent(0.0));
        let [top, bottom] = [edge(p.border_top_width, &p.padding_top), edge(p.border_bottom_width, &p.padding_bottom)];
        let [left, right] = [edge(p.border_left_width, &p.padding_left), edge(p.border_right_width, &p.padding_right)];
        if p.writing_mode.is_vertical() { [left, right, false, false] } else { [false, false, top, bottom] }
    });
    let content = s.box_sizing == BoxSizing::ContentBox;
    let margins = [&s.margin_left, &s.margin_right, &s.margin_top, &s.margin_bottom];
    let around = |i: usize| (i..i + 2).filter(|&i| !open_sides[i]).map(|i| margins[i]).collect::<Vec<_>>();
    let (mut across, mut down) = (around(0), around(2));
    let mut borders = [0.0; 2];
    if content {
        across.extend([&s.padding_left, &s.padding_right]);
        down.extend([&s.padding_top, &s.padding_bottom]);
        borders = [s.border_left_width + s.border_right_width, s.border_top_width + s.border_bottom_width];
    }
    let (width, height) = (less(&across, borders[0]), less(&down, borders[1]));
    let mut to = s.clone();
    // (Not across the line of a flex item.)
    let flex = parent.filter(|p| matches!(p.display, Display::Flex | Display::InlineFlex));
    let across = flex.map(|p| p.flex_direction.is_row() == p.writing_mode.is_vertical());
    // In a block `auto` does that, and beside a float.
    let block = |p: &ComputedStyle| matches!(p.display, Display::Block | Display::FlowRoot | Display::InlineBlock);
    let across_page = !s.writing_mode.is_vertical() && parent.is_some_and(|p| !p.writing_mode.is_vertical());
    let auto = flows && across_page && s.aspect_ratio.is_none() && matches!(s.display, Display::Block | Display::FlowRoot | Display::Flex | Display::Grid) && parent.is_some_and(block);
    if auto && !replaced && s.width == STRETCH {
        to.width = Length::Auto;
    }
    if across != Some(true) {
        fill([&mut to.width, &mut to.min_width, &mut to.max_width], &width);
    }
    if across != Some(false) {
        fill([&mut to.height, &mut to.min_height, &mut to.max_height], &height);
    }
    to
}

/// Whether the margins of its children can meet those of a block styled `s`.
fn shares_margins(s: &ComputedStyle) -> bool {
    s.display == Display::Block
        && s.float == Float::None
        && !matches!(s.position, Position::Absolute | Position::Fixed)
        && !s.overflow.scrolls()
        && !s.is_multicol()
        && !s.contain_layout
        && !s.contain_paint
}
