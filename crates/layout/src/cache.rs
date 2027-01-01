//! Intrinsic-measurement memoization (E12-M1). During one `layout()` pass,
//! table/grid/flex re-lay-out the SAME cell/item subtree 2–3× to read intrinsic
//! scalars (preferred width, natural height, flex base). Each `measure_*` call
//! runs `layout_block` against a FRESH containing block + EMPTY float context, so
//! the returned scalar depends only on (the frozen styled subtree, the available
//! width). `NodeId` is a stable proxy for that frozen subtree and `width.to_bits()`
//! captures the one width-conditioned input, so we cache the scalar per
//! `(NodeId, MeasureKind, width)` and skip the re-layout on a repeat. E108-M4:
//! `relayout` hands the scalars of the elements the change did not touch on to
//! the next call; hence the percentage base for heights is in the key, too.

use std::cell::RefCell;
use std::collections::HashMap;

use starfish_dom::NodeId;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum MeasureKind {
    FlexContentHeight,
    FlexContentHeightAt, // E119-M4
    FlexRowHeight,
    GridHeight,
    /// E202-M1: the first baseline of a grid item from the top of its margin box.
    GridBaseline,
    GridLastBaseline, // E202-M3: the last one from its bottom
    TableCellHeight,
    TableCellHeightKnown, // E209-M3: where that of the cell is known in the end
    TableCellBaseline, // E108-M7
    MaxContent, // E89-M1
    MinContent, // E89-M1
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct MeasureKey {
    pub(crate) node: NodeId,
    kind: MeasureKind,
    width_bits: u32,
    cb_height: Option<u32>,
    /// E135-M4: the height the box is measured at.
    pub(crate) def_h: Option<u32>,
    /// The parent grid gave it the track sizes, which are not in the key:
    /// good for one layout only.
    pub(crate) subgrid: bool,
    /// E140-M6: `LayoutCache::at_min` where the box is measured, which changes how
    /// its text breaks. Set by `LayoutCache::keyed`.
    at_min: bool,
    /// E208-M2: `LayoutCache::frame` there. Set by the same.
    frame: crate::turn::Frame,
    /// E208-M4: what else a box across the lines around it is measured by: `edge_base` and,
    /// on a page with vertical lines, `LayoutCache::room` (set by the same).
    across: [Option<u32>; 3],
}

impl MeasureKey {
    /// `None`: not the only box of its `NodeId` (anonymous, a part of a split
    /// inline box, the triangle of a `<details>`).
    pub(crate) fn of(b: &crate::LayoutBox, kind: MeasureKind, width: f32) -> Option<MeasureKey> {
        let crate::BoxStyleRef::Node(node) = b.style else {
            return None;
        };
        if b.split_edges != (false, false) || b.kind == crate::BoxKind::TextRun {
            return None;
        }
        Some(MeasureKey {
            node,
            kind,
            width_bits: width.to_bits(),
            cb_height: b.cb_height.map(f32::to_bits),
            def_h: None,
            subgrid: b.subgrid_cols.is_some() || b.subgrid_rows.is_some(),
            at_min: false,
            frame: Default::default(),
            across: [b.edge_base.map(f32::to_bits), None, None],
        })
    }
}

pub(crate) type Measures = HashMap<MeasureKey, f32>;

#[derive(Default)]
pub(crate) struct LayoutCache<'a> {
    /// E141-M6: the size of the viewport, the most a line takes in a box across the others
    /// where nothing else gives its length.
    pub(crate) viewport: (f32, f32),
    /// E208-M2: how the page lies, its styles while it lies otherwise, and those for each
    /// way.
    pub(crate) frame: std::cell::Cell<crate::turn::Frame>,
    /// Whether anything on the page has vertical lines.
    pub(crate) vertical: bool,
    pub(crate) page: Option<&'a starfish_style::StyledTree>,
    pub(crate) turned: [std::cell::OnceCell<starfish_style::StyledTree>; 5],
    /// E208-M4: how high the block around the boxes being laid out may be, and the scroll
    /// container around them, where that is known.
    pub(crate) room: std::cell::Cell<(Option<f32>, Option<f32>)>,
    pub(crate) measures: RefCell<Measures>,
    /// E142-M3: of a multi-column box in a column: how far below the top of its
    /// content that column ends, and how high those after it are.
    pub(crate) rows: RefCell<HashMap<NodeId, (f32, f32)>>,
    /// How many multi-column boxes with others in them are being laid out: those
    /// of more than one column, and all.
    pub(crate) columns: std::cell::Cell<(u32, u32)>,
    /// E103-M4: the layout of the frame before, for `layout_block_children`
    /// to take the boxes no damage reaches from.
    pub(crate) reuse: Option<Reuse>,
    /// E203-M3: the height of the columns the boxes being laid out are cut into.
    pub(crate) column_height: std::cell::Cell<Option<f32>>,
    /// E140-M6: a min-content width is being measured.
    pub(crate) at_min: std::cell::Cell<bool>,
    /// E151-M17: the layout is one for a max-content width.
    pub(crate) at_max: std::cell::Cell<bool>,
    /// E218-M2: how many boxes that clamp are being laid out; whether their lines are not to
    /// be balanced yet, and whether some would be.
    pub(crate) clamps: std::cell::Cell<u32>,
    pub(crate) greedy: std::cell::Cell<bool>,
    pub(crate) balances: std::cell::Cell<bool>,
    /// E220-M2: some box has a `margin-trim`.
    pub(crate) trims: bool,
}

/// E103-M4: what partial layout knows about the frame before
/// (`docs/design/E103-M4.md`).
// shortcut: boxes are taken only along a chain of plain block-flow boxes
// from the root (a table, flex / grid container, multicol, float or abs box
// holding the damage is laid out whole) and only at the place they had (a
// box that would only move down is laid out again: positions are absolute
// page coordinates, and a translated box is not guaranteed bit-equal to one
// laid out there); upgrade when a page that is one table / flex container
// needs it, with positions relative to the parent.
pub(crate) struct Reuse {
    /// The elements whose boxes must be laid out again: their box was built
    /// again, or their style has `Reflow` damage.
    pub(crate) damaged: std::collections::HashSet<NodeId>,
    /// `damaged`, the changed nodes and the ancestors of both: a box of any other
    /// element holds no damage.
    pub(crate) dirty: std::collections::HashSet<NodeId>,
    /// Whether layout has been, so far, what it was in the frame before: the
    /// next box in the flow starts at the same place, beside the same floats.
    pub(crate) sync: std::cell::Cell<bool>,
    /// The box about to be laid out and its laid-out box of the frame before,
    /// for that box's children loop to hand out to its children.
    pub(crate) pending: RefCell<Option<(*const crate::LayoutBox, crate::LayoutBox)>>,
}

impl Reuse {
    /// The children `b` had in the frame before, as far as they pair up with its
    /// children now (E146-M3), when nothing moves `b`'s subtree after its layout.
    pub(crate) fn children_of(
        &self,
        b: &crate::LayoutBox,
        style: &starfish_style::ComputedStyle,
    ) -> Option<std::vec::IntoIter<crate::LayoutBox>> {
        use starfish_style::{Display, Length, Position};
        let (to, prev) = self.pending.take()?;
        let node = b.style.node();
        let auto = |l: &Length| matches!(l, Length::Auto);
        // Not a float / abs box (placed after its layout), not the table
        // fallback, no `position: relative` offset, not moved by `align-content` (E206-M6).
        let stays = !crate::boxtree::is_out_of_flow(style)
            && !matches!(style.display, Display::Table | Display::InlineTable)
            && style.align_content == starfish_style::JustifyContent::Normal
            && style.clamps().is_none() // E218-M2
            && (style.position != Position::Relative
                || [&style.top, &style.right, &style.bottom, &style.left].into_iter().all(auto));
        let same = |(a, p): &(&crate::LayoutBox, &crate::LayoutBox)| {
            a.kind == p.kind && a.style == p.style && a.replaced_block == p.replaced_block
        };
        let pairs = std::ptr::eq(to, b)
            && stays
            && self.dirty.contains(&node)
            && !self.damaged.contains(&node)
            && b.collapse.map(|c| c.top) == prev.collapse.map(|c| c.top) // E108-M7
            && b.trim == prev.trim; // E219-M2
        // The box itself starts where it did (its height is not known yet).
        let mut at = prev.dimensions;
        at.content.height = b.dimensions.content.height;
        if !pairs || !same_bits(&at, &b.dimensions) {
            return None;
        }
        let paired = b.children.iter().zip(&prev.children).take_while(same).count();
        let mut children = prev.children;
        children.truncate(paired);
        Some(children.into_iter())
    }
}

/// E103-M4: equal as `first_difference` compares them (`-0.0` is not `0.0`).
pub(crate) fn same_bits(a: &crate::Dimensions, b: &crate::Dimensions) -> bool {
    let bits = |d: &crate::Dimensions| {
        let crate::Dimensions { content: r, padding: p, border: o, margin: m } = d;
        let edges = [p, o, m].map(|e| [e.top, e.right, e.bottom, e.left].map(f32::to_bits));
        ([r.x, r.y, r.width, r.height].map(f32::to_bits), edges)
    };
    bits(a) == bits(b)
}

/// E103-M4: an `ImageSource` that keeps the answers layout got: a kept
/// layout is reused only while they stand (an image can load with no damage).
pub(crate) struct SeenImages<'a> {
    pub(crate) inner: &'a dyn crate::ImageSource,
    pub(crate) seen: RefCell<HashMap<String, Answer>>,
}

/// The size of an image, and whether it is missing.
pub(crate) type Answer = (Option<(f32, f32)>, bool);

pub(crate) fn answer(images: &dyn crate::ImageSource, src: &str) -> Answer {
    let size = images.intrinsic_size(src);
    (size, size.is_none() && images.missing(src))
}

impl SeenImages<'_> {
    fn look(&self, src: &str) -> Answer {
        let answer = answer(self.inner, src);
        if !self.seen.borrow().contains_key(src) {
            self.seen.borrow_mut().insert(src.to_string(), answer);
        }
        answer
    }
}

impl crate::ImageSource for SeenImages<'_> {
    fn intrinsic_size(&self, src: &str) -> Option<(f32, f32)> {
        self.look(src).0
    }

    fn missing(&self, src: &str) -> bool {
        self.look(src).1
    }

    fn natural_size(&self, src: &str) -> Option<crate::NaturalSize> {
        self.intrinsic_size(src)?;
        self.inner.natural_size(src)
    }

    fn filled_rows(
        &self,
        image: &starfish_style::BgImage,
        size: (f32, f32),
        threshold: f32,
        m: &dyn crate::TextMeasurer,
    ) -> Option<Vec<Option<(u32, u32)>>> {
        if let starfish_style::BgImage::Url(src) = image {
            self.look(src); // (Layout is not taken over when this changes.)
        }
        self.inner.filled_rows(image, size, threshold, m)
    }
}

impl LayoutCache<'_> {
    /// E140-M6: `key` as `measures` has it. (The content widths are measured in a
    /// state of their own: `intrinsic::content_widths`.)
    fn keyed(&self, key: MeasureKey) -> MeasureKey {
        let own = matches!(key.kind, MeasureKind::MaxContent | MeasureKind::MinContent);
        let (block, scroller) = if self.vertical { self.room.get() } else { (None, None) };
        let across = [key.across[0], block.map(f32::to_bits), scroller.map(f32::to_bits)];
        MeasureKey { at_min: self.at_min.get() && !own, frame: self.frame.get(), across, ..key }
    }

    /// The measurement of `key`, if there is one.
    pub(crate) fn known(&self, key: MeasureKey) -> Option<f32> {
        self.measures.borrow().get(&self.keyed(key)).copied()
    }

    /// Cached intrinsic measurement. On a hit returns the stored scalar; on a
    /// miss runs `compute` and stores it. The `RefCell` borrow is dropped BEFORE
    /// `compute` runs so a nested (recursive) measure can't double-borrow.
    pub(crate) fn measure(
        &self,
        key: Option<MeasureKey>,
        compute: impl FnOnce() -> f32,
    ) -> f32 {
        let Some(key) = key else {
            return compute();
        };
        // (No borrow is held here, so `compute()` below can measure, too.)
        if let Some(v) = self.known(key) {
            return v;
        }
        #[cfg(test)]
        MEASURE_UNCACHED_CALLS.with(|c| c.set(c.get() + 1));
        let v = compute();
        self.measures.borrow_mut().insert(self.keyed(key), v);
        v
    }
}

#[cfg(test)]
thread_local! {
    /// E103-M4: the children (subtree roots) partial layout took from the
    /// frame before.
    pub(crate) static REUSED_BOXES: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    /// The boxes looked at to cut columns.
    pub(crate) static COLUMN_LOOKS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    pub(crate) static MEASURE_UNCACHED_CALLS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// E103-M3: what [`crate::relayout`] keeps in the root it returns: the box
/// tree before layout (layout cannot start again from its own result: text
/// runs are cut into per-line fragments and inline boxes into line parts).
#[derive(Debug, Clone)]
pub(crate) struct Unlaid {
    pub(crate) root: crate::LayoutBox,
    /// The viewport width the tree was built for (`<img srcset>` reads it).
    pub(crate) width: f32,
    /// Whether building it asked whether an image is decoded
    /// (`list-style-image`): the answer can change with no damage, so such
    /// a tree is not patched.
    pub(crate) asked_images: bool,
    /// E103-M4: the image sizes layout was given.
    pub(crate) images: HashMap<String, Answer>,
    /// E108-M4: what layout measured.
    pub(crate) measures: Measures,
}

/// E103-M3: an `ImageSource` that notes whether box building asked it.
pub(crate) struct AskedImages<'a> {
    pub(crate) inner: &'a dyn crate::ImageSource,
    pub(crate) asked: std::cell::Cell<bool>,
}

impl crate::ImageSource for AskedImages<'_> {
    fn intrinsic_size(&self, src: &str) -> Option<(f32, f32)> {
        self.asked.set(true);
        self.inner.intrinsic_size(src)
    }

    fn missing(&self, src: &str) -> bool {
        self.asked.set(true);
        self.inner.missing(src)
    }

    fn natural_size(&self, src: &str) -> Option<crate::NaturalSize> {
        self.asked.set(true);
        self.inner.natural_size(src)
    }

    fn filled_rows(
        &self,
        image: &starfish_style::BgImage,
        size: (f32, f32),
        threshold: f32,
        m: &dyn crate::TextMeasurer,
    ) -> Option<Vec<Option<(u32, u32)>>> {
        self.inner.filled_rows(image, size, threshold, m)
    }
}
