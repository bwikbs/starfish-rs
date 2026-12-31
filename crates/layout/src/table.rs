//! Table layout (E7-M3): a parallel layout mode dispatched from `layout_block`
//! when a box's `display` is `table` / `inline-table`. See `docs/design/E7-M3.md`.
//! E108-M7: the algorithms of CSS Tables 3 as browsers have them.
//!
//! The container's width/position is already resolved by `layout_block` before
//! `layout_table` is called. This module walks the table's box subtree to collect
//! rows×cells (with `colspan`/`rowspan`), places the cells into an occupancy grid
//! (mirroring `grid::place_items`), sizes the columns from what their cells ask
//! for and the rows from cell content, positions each cell absolutely via
//! `translate_box` honouring `border-spacing`, sizes the row and row group boxes
//! (for their backgrounds), and returns the table's content-box height.
//!
//! The box tree has only proper children here (`boxtree::fix_tables`): captions,
//! rows and row groups in a table, rows in a group, cells in a row.

use starfish_dom::{Document, NodeId};
use starfish_style::{
    BorderCollapse, BorderStyle, BoxSizing, CaptionSide, ComputedStyle, ContentSize, Direction, Display, Length, Overflow, Position,
    Rgba, StyledTree, TableLayout, VerticalAlign, Visibility,
};

use crate::block::{
    clamp_height, content_from_specified, definite_height, layout_block, layout_block_sized,
    relative_offset, resolve, resolve_or_zero,
};
use crate::boxtree::{is_normal_flow, style_of, BoxKind, BoxStyleRef, LayoutBox};
use crate::cache::{LayoutCache, MeasureKey, MeasureKind};
use crate::dimensions::{Dimensions, EdgeSizes, Rect};
use crate::float::FloatContext;
use crate::inline::{first_baseline, translate_box};
use crate::intrinsic::content_widths;
use crate::measure::{ImageSource, TextMeasurer};

/// Where a row's box is: in the row group `group` of the table or (None) the
/// table itself.
#[derive(Clone, Copy)]
struct RowPath {
    group: Option<usize>,
    row: usize,
}

/// One placed cell: its grid position (0-based, end-exclusive) + where its box
/// is and its resolved style.
struct Cell {
    row: RowPath,
    index: usize,
    col_start: usize,
    col_end: usize,
    row_start: usize,
    row_end: usize,
    /// E209-M1: it spans columns that do not count, and so gives the one it is in no width.
    wide: bool,
    style: ComputedStyle,
}

/// A collected row: where its box is, its `height` and its cells, in document
/// order, with their column and row spans.
struct Row {
    path: RowPath,
    height: Length,
    /// It or a cell of this row alone has a height, and a percentage as one.
    sized: bool,
    percent: f32,
    /// E209-M3: A cell starts in it that is in more rows.
    spans: bool,
    /// E209-M2: `visibility: collapse`.
    gone: bool,
    cells: Vec<(usize, ComputedStyle, usize, usize)>,
}

/// E209-M3: a row group, or rows with none: its `rows`.
struct Section {
    group: Option<usize>,
    rows: std::ops::Range<usize>,
    height: Length,
}

/// E209-M1: the `<colgroup>` and `<col>` (or boxes like them) a column is of.
type ColumnOf = Option<(NodeId, Option<NodeId>)>;

/// E209-M1: where a column or a group of them is (from the corner `BorderLine`s are from) and,
/// if it has a background, the cells that show it.
#[derive(Debug, Clone, PartialEq)]
pub struct ColumnBox {
    pub node: NodeId,
    pub rect: Rect,
    pub cells: Vec<Rect>,
}

/// What the cells of a column ask for (border-box widths).
#[derive(Debug, Clone, Copy, Default, PartialEq)]
struct Column {
    min: f32,
    max: f32,
    percent: Option<f32>,
    /// A cell or `<col>` gave it a width.
    fixed: bool,
}

/// Maximum nesting depth for the table algorithm. Each cell is laid out via
/// `layout_block` up to three times (column measure, row measure, final) and each
/// pass walks the cell's whole subtree, so a deeply nested table-in-table-in-...
/// stack-overflows much shallower than plain blocks. Beyond this depth we fall
/// back to plain block layout to degrade gracefully instead of aborting. The
/// bound is kept conservative so even a 2 MiB worker stack survives; shallow
/// (real-world) tables are unaffected.
const MAX_TABLE_NESTING: usize = 6;

thread_local! {
    static TABLE_DEPTH: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Lay out a table container's rows/cells. The container's width/position are
/// already resolved by `layout_block`; `def_h` is a height its own container has
/// given it. Returns the table's content-box height, captions included.
#[allow(clippy::too_many_arguments)]
pub(crate) fn layout_table(
    b: &mut LayoutBox,
    containing: Dimensions,
    self_style: &ComputedStyle,
    def_h: Option<f32>,
    styled: &StyledTree,
    doc: &Document,
    m: &dyn TextMeasurer,
    images: &dyn ImageSource,
    cache: &LayoutCache,
) -> f32 {
    let depth = TABLE_DEPTH.with(|d| d.get());
    if depth >= MAX_TABLE_NESTING {
        // Too deeply nested: skip the table algorithm and lay the box out as a
        // plain block so we degrade gracefully rather than overflow the stack.
        let mut floats = FloatContext::default();
        crate::block::layout_block_children(
            b,
            self_style,
            containing,
            styled,
            doc,
            m,
            images,
            &mut floats,
            cache,
        );
        return b.dimensions.content.height;
    }
    TABLE_DEPTH.with(|d| d.set(depth + 1));
    let cx = Cx { styled, doc, m, images, cache, sized: Default::default() };
    let result = cx.layout(b, containing.content.width, self_style, def_h);
    TABLE_DEPTH.with(|d| d.set(depth));
    result
}

/// What laying out a cell needs besides it.
struct Cx<'a> {
    styled: &'a StyledTree,
    doc: &'a Document,
    m: &'a dyn TextMeasurer,
    images: &'a dyn ImageSource,
    cache: &'a LayoutCache<'a>,
    /// E209-M3: the table has a height, or asks for one: those of its cells are known in the end.
    sized: std::cell::Cell<bool>,
}

impl Cx<'_> {
    fn layout(&self, b: &mut LayoutBox, cbw: f32, style: &ComputedStyle, def_h: Option<f32>) -> f32 {
        let Cx { styled, doc, m, images, cache, .. } = *self;
        // E40-M1: in the collapsed border model cells abut directly.
        let (h_space, v_space) = match style.border_collapse {
            BorderCollapse::Collapse => (0.0, 0.0),
            _ => style.border_spacing,
        };
        // E93-M2: a percentage height resolves against the definite containing
        // block height (`cb_height`), else acts as `auto`.
        let d = b.dimensions;
        let pb_v = d.padding.top + d.padding.bottom + d.border.top + d.border.bottom;
        let cb_height = b.cb_height;
        let height = def_h.or_else(|| definite_height(style, cb_height, pb_v));
        self.sized.set(height.is_some() || !matches!(style.height, Length::Auto));
        let mut children = std::mem::take(&mut b.children);
        let rows = collect_rows(&children, styled, doc);
        let rtl = style.direction == Direction::Rtl;
        let own = style_of(styled, b);
        let fixed = is_fixed(&own);
        let (mut cells, col_of) = place_cells(&rows, rtl, col_nodes(b.style.node(), styled, doc), fixed, styled);
        let cols = col_of.len();
        // E209-M2: nothing is left of a collapsed column or row but its effect on the others.
        let hidden = |n: NodeId| styled.get(n).is_some_and(|s| s.visibility == Visibility::Collapse);
        let gone_cols: Vec<bool> = col_of.iter().map(|c| c.is_some_and(|(g, c)| hidden(c.unwrap_or(g)))).collect();
        let gone_rows: Vec<bool> = rows.iter().map(|r| r.gone).collect();

        // --- Columns (CSS Tables 3 §4). ---
        let auto_width = matches!(style.width, Length::Auto);
        let room = d.content.width;
        let spacing = if cols > 0 { h_space * (cols as f32 + 1.0) } else { 0.0 };
        for c in &cells {
            if let Some(cell) = cell_mut(&mut children, c) {
                cell.edge_base = None;
            }
        }
        let columns = self.columns(&cells, &col_of, h_space, fixed, &mut children);
        let min = columns.iter().map(|c| c.min).sum::<f32>() + spacing;
        let pb_h = d.padding.left + d.padding.right + d.border.left + d.border.right;
        let is_caption = |c: &LayoutBox| caption_side(c, styled);
        let mut captions_min = 0.0_f32;
        for c in children.iter_mut().filter(|c| is_caption(c).is_some()) {
            let s = style_of(styled, c);
            let edges = h_edges(&s) + resolve_or_zero(&s.margin_left, 0.0) + resolve_or_zero(&s.margin_right, 0.0);
            let w = match s.width {
                Length::Px(w) => content_from_specified(w, s.box_sizing, h_edges(&s)), // E207-M4
                _ => content_widths(c, None, styled, doc, m, images, cache).min,
            };
            captions_min = captions_min.max(w + edges - pb_h);
        }
        let mut width = room;
        if auto_width {
            // E141-M2: a percentage counts for nothing in a probe.
            let by_probe = b.probe && !matches!(style.min_width, Length::Px(_));
            let least = resolve(&style.min_width, cbw)
                .filter(|_| !by_probe)
                .map_or(0.0, |w| content_from_specified(w, style.box_sizing, pb_h));
            let most = || columns.iter().map(|c| c.max).sum::<f32>();
            // E209-M4: `min-content` and `max-content`; what a cell of another table is to
            // have for this one is without what its percentages would make it.
            let wants = match (&own.width, self.in_item(b.style.node())) {
                (Length::Content(ContentSize::Min), _) => 0.0,
                (Length::Content(ContentSize::Max), _) => most(),
                (_, Some(Display::TableCell)) if b.probe || cache.at_max.get() => most(),
                (_, item) => preferred(&columns, item.is_some()),
            };
            width = room.min(wants + spacing).max(least);
        }
        let width = width.max(min).max(captions_min);
        let col_w = if fixed {
            fixed_widths(&columns, width - spacing)
        } else {
            distribute(&columns, width - spacing)
        };
        // A fixed layout does not shrink its columns.
        let full = width.max(col_w.iter().sum::<f32>() + spacing);
        b.dimensions.content.width = full - removed(&col_w, &gone_cols, h_space);
        // E209-M4: percentages of a cell's padding are of the width of the columns.
        for c in &mut cells {
            let s = &mut c.style;
            let edges = [&mut s.padding_top, &mut s.padding_right, &mut s.padding_bottom, &mut s.padding_left];
            if edges.iter().all(|l| matches!(l, Length::Px(_))) {
                continue;
            }
            let base = (full - 2.0 * h_space).max(0.0);
            edges.into_iter().for_each(|l| *l = Length::Px(resolve_or_zero(l, base).max(0.0)));
            if let Some(cell) = cell_mut(&mut children, c) {
                cell.edge_base = Some(base);
            }
        }
        if auto_width && is_normal_flow(style) {
            // `margin: auto` centres it now that its width is known (§10.3.3).
            let margin = |l: &Length| resolve(l, cbw);
            let (left, right) = (margin(&style.margin_left), margin(&style.margin_right));
            let used = b.dimensions.content.width + pb_h + left.unwrap_or(0.0) + right.unwrap_or(0.0);
            let free = (cbw - used).max(0.0);
            let lead = match (left, right) {
                (None, None) => free / 2.0,
                (None, Some(_)) => free,
                (Some(_), Some(_)) if b.cb_rtl => free, // E133-M2
                _ => 0.0,
            };
            b.dimensions.margin.left = left.unwrap_or(0.0) + lead;
            b.dimensions.margin.right = right.unwrap_or(0.0) + free - lead;
            b.dimensions.content.x += lead;
        }
        let content = b.dimensions.content;
        let x_off = offsets(&col_w, &gone_cols, h_space);

        // --- Captions: outside of the borders, as wide as the table. ---
        let border_box = b.dimensions.border_box();
        let mut caption_h = (0.0, 0.0);
        for c in &mut children {
            let Some(side) = is_caption(c) else { continue };
            let at = if side == CaptionSide::Bottom { &mut caption_h.1 } else { &mut caption_h.0 };
            let cb = Rect { x: border_box.x, y: border_box.y + *at, width: border_box.width, height: 0.0 };
            let cb = Dimensions { content: cb, ..Dimensions::default() };
            let mut floats = FloatContext::default();
            layout_block(c, cb, styled, doc, m, images, &mut floats, cache);
            *at += c.dimensions.margin_box().height;
        }
        b.captions = EdgeSizes { top: caption_h.0, bottom: caption_h.1, ..EdgeSizes::default() };
        let grid_y = content.y + caption_h.0;

        // --- Rows (§4.4). ---
        let (mut row_h, baselines) = self.rows(&cells, &rows, &col_w, h_space, v_space, &mut children);
        // E209-M3: the row groups are at least as high as they ask, and share what the table has
        // over them; so do their rows then.
        let sections = sections(&children, &rows, styled);
        let inner = |s: &Section| v_space * s.rows.len().saturating_sub(1) as f32;
        let mut heights = Vec::new();
        for s in &sections {
            let own = row_h[s.rows.clone()].iter().sum::<f32>() + inner(s);
            let asked = resolve(&s.height, 0.0).unwrap_or(0.0);
            grow_rows(&mut row_h[s.rows.clone()], &rows[s.rows.clone()], Some(asked - inner(s)), asked - own, false);
            heights.push(own.max(asked));
        }
        let bare = cols == 0 && height.is_none() && heights.iter().all(|h| *h == 0.0);
        let v_space = if bare { 0.0 } else { v_space };
        let around = if rows.is_empty() { 0.0 } else { v_space * (rows.len() as f32 + 1.0) };
        let v_spacing = around - sections.iter().map(inner).sum::<f32>();
        let natural = heights.iter().sum::<f32>() + v_spacing;
        // (A table without columns is as high as it says.)
        let least = if cols == 0 && height.is_some() { 0.0 } else { natural };
        let used_h = clamp_height(height.map_or(natural, |h| h.max(least)), style, cb_height, pb_v).max(least);
        let before = heights.clone();
        grow_sections(&mut heights, &sections, used_h - v_spacing, used_h - natural);
        for ((s, h), old) in sections.iter().zip(&heights).zip(before) {
            let range = s.rows.clone();
            grow_rows(&mut row_h[range.clone()], &rows[range], Some(used_h - around), h - old, false);
        }
        let used_h = used_h - removed(&row_h, &gone_rows, v_space);
        let (mut y_off, mut section_y) = (Vec::new(), Vec::new());
        let mut at = v_space;
        for (s, h) in sections.iter().zip(&heights) {
            section_y.push(at);
            for r in s.rows.clone() {
                y_off.push(at);
                at += if gone_rows[r] { 0.0 } else { row_h[r] + v_space };
            }
            at += if s.rows.is_empty() { *h } else { 0.0 };
        }

        // --- Place the cells. ---
        for c in &cells {
            let (c_cols, c_rows) = (c.col_start..c.col_end, c.row_start..c.row_end);
            let cell_w = span_extent(&col_w, c.col_start, c.col_end, h_space);
            let cell_h = span_extent(&row_h, c.row_start, c.row_end, v_space);
            // E93-M2: a cell with a specified height, or in a row with one, gives its
            // children its final (row-stretched) content height as a definite
            // containing block height, as browsers do (CSS 2.1 §17.5.3 leaves it
            // undefined); it is laid out at its slot's content size.
            let sized = height.is_some()
                || !matches!(c.style.height, Length::Auto)
                || rows[c.row_start..c.row_end].iter().any(|r| !matches!(r.height, Length::Auto));
            let Some(cell) = cell_mut(&mut children, c) else { continue };
            let (w, h) = ((cell_w - h_edges(&c.style)).max(0.0), (cell_h - v_edges(&c.style)).max(0.0));
            // (The lines of one across the table are as long as its rows are high.)
            let across = crate::turn::orthogonal(cell, &c.style, cache);
            self.layout_cell(cell, w, (sized || across).then_some(h));
            let natural = cell_content_height(cell, styled);
            cell.dimensions.content.height = natural;
            let slack = h - natural;
            let dy = match c.style.vertical_align {
                // (It aligns across its own lines: `block::layout_turned`.)
                _ if across => 0.0,
                VerticalAlign::Middle => slack / 2.0,
                VerticalAlign::Bottom => slack,
                VerticalAlign::Top => 0.0,
                _ => baselines[c.row_start] - first_baseline(cell, &c.style, doc, styled, m),
            };
            cell.dimensions.content.height = h;
            let cur = cell.dimensions.border_box();
            translate_box(cell, content.x + x_off[c.col_start] - cur.x, grid_y + y_off[c.row_start] - cur.y);
            for ch in cell.children.iter_mut().filter(|_| dy > 0.0) {
                if is_cell_flow_child(ch, styled) {
                    translate_box(ch, 0.0, dy);
                }
            }
            // E209-M2: what is left of it cuts what is in it.
            let less_w = removed_of(&col_w, &gone_cols, c_cols.clone(), h_space);
            let less_h = removed_of(&row_h, &gone_rows, c_rows, v_space);
            cell.cut = less_w > 0.0 || less_h > 0.0;
            if cell.cut {
                cell.dimensions.content.width = (w - less_w).max(0.0);
                cell.dimensions.content.height = (h - less_h).max(0.0);
                // What is in the first columns goes with them.
                let first = c_cols.clone().take_while(|i| gone_cols[*i]).count();
                let first = removed_of(&col_w, &gone_cols, c.col_start..c.col_start + first, h_space);
                let last = c_cols.clone().rev().take_while(|i| gone_cols[*i]).count();
                let last = removed_of(&col_w, &gone_cols, c.col_end - last..c.col_end, h_space);
                let dx = if rtl { less_w - last } else { first };
                cell.children.iter_mut().for_each(|ch| translate_box(ch, -dx, 0.0));
            }
            // A cell is no larger than its place, also when its edges are.
            let d = &mut cell.dimensions;
            let squeeze = |shown: f32, edges: [&mut f32; 4]| {
                let mut over = edges.iter().map(|e| **e).sum::<f32>() - shown;
                for e in edges {
                    let by = over.clamp(0.0, *e);
                    (*e, over) = (*e - by, over - by);
                }
            };
            squeeze(cell_w - less_w, [&mut d.padding.right, &mut d.padding.left, &mut d.border.right, &mut d.border.left]);
            squeeze(cell_h - less_h, [&mut d.padding.bottom, &mut d.padding.top, &mut d.border.bottom, &mut d.border.top]);
        }

        // The rows and groups, and an absolutely positioned box among them (its
        // static position), start at the table's corner.
        fn place_parts(children: &mut [LayoutBox], (x, y): (f32, f32), styled: &StyledTree) {
            for c in children {
                let s = style_of(styled, c);
                let out = matches!(s.position, Position::Absolute | Position::Fixed);
                let part = c.part.unwrap_or(s.display);
                let rows = part == Display::TableRow || part.is_row_group();
                if out || rows {
                    c.dimensions = Dimensions::default();
                    (c.dimensions.content.x, c.dimensions.content.y) = (x, y);
                }
                if out {
                    c.oof_on_line = true;
                } else if rows {
                    place_parts(&mut c.children, (x, y), styled);
                }
            }
        }
        place_parts(&mut children, (content.x, grid_y), styled);

        // --- The rows and row groups, for their backgrounds. ---
        let edge = if cols > 0 { h_space } else { 0.0 };
        let row_rect = |y: f32, height: f32| Rect {
            x: content.x + edge,
            y: grid_y + y,
            width: (content.width - 2.0 * edge).max(0.0),
            height,
        };
        let shown = |r: std::ops::Range<usize>| {
            span_extent(&row_h, r.start, r.end, v_space) - removed_of(&row_h, &gone_rows, r, v_space)
        };
        for ((s, y), h) in sections.iter().zip(&section_y).zip(&heights) {
            if let Some(g) = s.group {
                let h = if s.rows.is_empty() { *h } else { shown(s.rows.clone()) };
                let mut rect = row_rect(*y, h);
                if s.rows.is_empty() && h == 0.0 {
                    rect.width = 0.0;
                }
                children[g].dimensions = Dimensions { content: rect, ..Dimensions::default() };
            }
        }
        for (r, row) in rows.iter().enumerate() {
            if let Some(rb) = row_mut(&mut children, row.path) {
                rb.dimensions = Dimensions { content: row_rect(y_off[r], shown(r..r + 1)), ..Dimensions::default() };
            }
        }

        // --- E209-M1: the columns and column groups. ---
        b.columns.clear();
        for of in [|c: &ColumnOf| c.map(|c| c.0), |c: &ColumnOf| c.and_then(|c| c.1)] {
            let mut from = 0;
            for run in col_of.chunk_by(|a, b| of(a) == of(b)) {
                let to = from + run.len();
                if let Some(node) = of(&run[0]) {
                    let paints = styled.get(node).is_some_and(|s| s.background_color.a != 0 || !s.background_layers.is_empty());
                    let in_it = |c: &&Cell| (from..to).contains(&if rtl { c.col_end - 1 } else { c.col_start });
                    let mut rects = Vec::new();
                    for c in cells.iter().filter(|_| paints).filter(in_it) {
                        if let Some(cell) = cell_mut(&mut children, c) {
                            let r = cell.dimensions.border_box();
                            rects.push(Rect { x: r.x - content.x, y: r.y - grid_y, ..r });
                        }
                    }
                    let width = span_extent(&col_w, from, to, h_space) - removed_of(&col_w, &gone_cols, from..to, h_space);
                    let rect = Rect {
                        x: x_off[from],
                        y: v_space,
                        width,
                        height: rows.last().map_or(0.0, |_| y_off[rows.len() - 1] + shown(rows.len() - 1..rows.len()) - v_space),
                    };
                    b.columns.push(ColumnBox { node, rect, cells: rects });
                }
                from = to;
            }
        }

        // --- E209-M5: `position: relative` moves a part of the table with what is in it. ---
        // Percentages are of the height the part around it is given.
        fn move_parts(children: &mut [LayoutBox], (w, h): (f32, Option<f32>), rtl: bool, styled: &StyledTree) {
            for c in children {
                let s = style_of(styled, c);
                let part = c.part.unwrap_or(s.display);
                let holds = part == Display::TableRow || part.is_row_group();
                if !holds && part != Display::TableCell {
                    continue;
                }
                let (dx, dy) = match c.style {
                    BoxStyleRef::Node(_) => relative_offset(&s, w, h, rtl),
                    _ => (0.0, 0.0),
                };
                if holds {
                    let own = if let Length::Px(h) = s.height { Some(h) } else { None };
                    move_parts(&mut c.children, (w, own), rtl, styled);
                }
                if (dx, dy) != (0.0, 0.0) {
                    translate_box(c, dx, dy);
                }
            }
        }
        move_parts(&mut children, (content.width, height), rtl, styled);
        if let Some(lines) = &mut b.border_lines {
            place_lines(lines, &x_off, &y_off, &col_w, &row_h);
            give_lines(lines, (content.x, grid_y), &mut children, styled);
        }
        for c in &mut children {
            if is_caption(c) == Some(CaptionSide::Bottom) {
                translate_box(c, 0.0, caption_h.0 + used_h + pb_v);
            }
        }
        b.children = children;
        caption_h.0 + used_h + caption_h.1
    }

    /// Whether the width of a flex or grid item or a cell follows from that of the
    /// `table`: percentages of 100% in all do not make it endlessly wide then.
    fn in_item(&self, table: NodeId) -> Option<Display> {
        use Display::{Flex, Grid, InlineFlex, InlineGrid, TableCell};
        let style = |n: NodeId| self.styled.get(n).filter(|s| is_normal_flow(s) && s.width == Length::Auto);
        let ups = std::iter::successors(Some(table), |&n| style(n).and_then(|_| self.doc.parent(n)));
        let display = |n: NodeId| self.styled.get(n).map(|s| s.display);
        let item = |d: &Display| matches!(d, Flex | InlineFlex | Grid | InlineGrid | TableCell);
        ups.skip(1).filter_map(display).find(item)
    }

    /// Lay out `cell` at a content width `w` and a height `h` for what is in it.
    fn layout_cell(&self, cell: &mut LayoutBox, w: f32, h: Option<f32>) {
        let Cx { styled, doc, m, images, cache, .. } = *self;
        let mut floats = FloatContext::default();
        let cb = Dimensions::default();
        layout_block_sized(cell, cb, None, Some(w), h, styled, doc, m, images, &mut floats, cache);
        // Cells ignore margins.
        cell.dimensions.margin = EdgeSizes::default();
    }

    /// What each column's cells and `<col>` ask for. In a `fixed` layout (§3.4)
    /// only the first row counts, and no content.
    fn columns(
        &self,
        cells: &[Cell],
        col_of: &[ColumnOf],
        h_space: f32,
        fixed: bool,
        children: &mut [LayoutBox],
    ) -> Vec<Column> {
        let mut columns = vec![Column::default(); col_of.len()];
        for (column, of) in columns.iter_mut().zip(col_of) {
            let Some(of) = of else { continue };
            match col_width(*of, self.styled) {
                Length::Px(w) => (column.max, column.fixed) = (w, true),
                Length::Percent(p) if p > 0.0 => column.percent = Some(p),
                _ => {}
            }
        }
        if fixed {
            for c in cells.iter().filter(|c| c.row_start == 0) {
                let (asks, n) = (cell_width(&c.style), (c.col_end - c.col_start) as f32);
                for column in &mut columns[c.col_start..c.col_end] {
                    if column.fixed || column.percent.is_some() {
                        continue;
                    }
                    column.percent = asks.percent.map(|p| p / n);
                    if asks.percent.is_some() && c.style.box_sizing == BoxSizing::ContentBox {
                        column.max = h_edges(&c.style) / n; // as browsers do
                    }
                    if asks.fixed {
                        column.max = ((asks.max - h_space * (n - 1.0)) / n).max(0.0);
                        column.fixed = true;
                    }
                }
            }
            return columns;
        }
        // Narrower spans settle before wider ones.
        let mut by_span: Vec<&Cell> = cells.iter().collect();
        by_span.sort_by_key(|c| c.col_end - c.col_start);
        for c in by_span {
            let Some(cell) = cell_mut(children, c) else { continue };
            let own =
                content_widths(cell, None, self.styled, self.doc, self.m, self.images, self.cache);
            let asks = cell_width(&c.style);
            let (s, edges) = (&c.style, h_edges(&c.style));
            let px = |l: &Length| match l {
                Length::Px(v) => Some(content_from_specified(*v, s.box_sizing, edges) + edges),
                _ => None,
            };
            let mut min = own.min + edges;
            let mut max = if asks.fixed { asks.max } else { own.max + edges };
            if let Some(most) = px(&s.max_width) {
                (min, max) = (min.min(most), max.min(most));
            }
            min = min.max(px(&s.min_width).unwrap_or(0.0)); // (It wins over `max-width`.)
            let asks = Column { min, max: max.max(min), ..asks };
            let span = &mut columns[c.col_start..c.col_end];
            if let [column] = span {
                column.min = column.min.max(asks.min);
                // E209-M4: what cells without a width want does not count beside one.
                let fixed = asks.fixed && !c.wide;
                if fixed && !column.fixed {
                    column.max = 0.0;
                }
                if fixed || !column.fixed {
                    column.max = column.max.max(asks.max);
                }
                column.fixed |= fixed;
                column.percent = [column.percent, asks.percent].into_iter().flatten().reduce(f32::max);
                continue;
            }
            let inner = h_space * (span.len() - 1) as f32;
            let mins = distribute(span, asks.min - inner);
            let open = asks.fixed || span.iter().any(|c| !c.fixed); // E209-M4
            let maxes = distribute(span, if open { asks.max - inner } else { 0.0 });
            if let Some(p) = asks.percent {
                // What the columns do not ask for goes to those without one.
                let rest = p - span.iter().filter_map(|c| c.percent).sum::<f32>();
                let open = |c: &Column| c.percent.is_none();
                let (n, sum) = (
                    span.iter().filter(|c| open(c)).count() as f32,
                    span.iter().filter(|c| open(c)).map(|c| c.max).sum::<f32>(),
                );
                for c in span.iter_mut().filter(|c| open(c) && rest > 0.0) {
                    c.percent = Some(if sum > 0.0 { rest * c.max / sum } else { rest / n });
                }
            }
            for (column, (min, max)) in span.iter_mut().zip(mins.into_iter().zip(maxes)) {
                column.min = column.min.max(min);
                column.max = column.max.max(max).max(column.min);
            }
        }
        // Percentages over 100 in all do not count.
        let mut left = 100.0;
        for c in &mut columns {
            c.max = c.max.max(c.min);
            c.percent = c.percent.map(|p| p.min(left));
            left -= c.percent.unwrap_or(0.0);
        }
        columns
    }

    /// The rows' heights from their cells and their own `height`, and the
    /// baselines from their tops. `table_h`: the definite height of the table.
    #[allow(clippy::too_many_arguments)]
    fn rows(
        &self,
        cells: &[Cell],
        rows: &[Row],
        col_w: &[f32],
        h_space: f32,
        v_space: f32,
        children: &mut [LayoutBox],
    ) -> (Vec<f32>, Vec<f32>) {
        // E108-M7: a percentage sets no floor: `grow_percent_rows`.
        let floor = |l: &Length| resolve(l, 0.0).filter(|h| *h > 0.0);
        let mut row_h: Vec<f32> = rows.iter().map(|r| floor(&r.height).unwrap_or(0.0)).collect();
        let (mut ascent, mut descent) = (vec![0.0_f32; rows.len()], vec![0.0_f32; rows.len()]);
        let mut spanning = Vec::new();
        for c in cells {
            let Some(cell) = cell_mut(children, c) else { continue };
            let w = span_extent(col_w, c.col_start, c.col_end, h_space);
            let (w, edges) = ((w - h_edges(&c.style)).max(0.0), v_edges(&c.style));
            let own = floor(&c.style.height)
                .map_or(0.0, |h| match self.doc.mode() {
                    // (HTML §15.3.8, "the table cell height box sizing quirk")
                    starfish_dom::DocumentMode::Quirks => (h - edges).max(0.0),
                    _ => content_from_specified(h, c.style.box_sizing, edges),
                });
            let needs = self.cell_height(cell, w, false) + edges;
            let h = needs.max(own + edges);
            let r = c.row_start;
            let by_baseline =
                !matches!(c.style.vertical_align, VerticalAlign::Top | VerticalAlign::Middle | VerticalAlign::Bottom);
            if by_baseline {
                let above = self.cell_height(cell, w, true).min(h);
                // E209-M3: (its own height is from its top, not from the baseline)
                ascent[r] = ascent[r].max(above);
                if c.row_end == r + 1 {
                    descent[r] = descent[r].max(needs - above);
                }
            }
            if c.row_end == r + 1 {
                row_h[r] = row_h[r].max(h);
            } else {
                spanning.push((c, h));
            }
        }
        for r in 0..rows.len() {
            row_h[r] = row_h[r].max(ascent[r] + descent[r]);
        }
        // E209-M3: one inside another settles first, then the one that starts higher.
        spanning.sort_by(|(a, h), (b, g)| {
            (a.row_end, b.row_start).cmp(&(b.row_end, a.row_start)).then(g.total_cmp(h))
        });
        for (c, h) in spanning {
            let span = c.row_start..c.row_end;
            let extra = h - span_extent(&row_h, c.row_start, c.row_end, v_space);
            grow_rows(&mut row_h[span.clone()], &rows[span], None, extra, true);
        }
        (row_h, ascent)
    }

    /// The height of a cell's content at the content width `w`, or its first
    /// baseline from the top of its border box.
    fn cell_height(&self, cell: &LayoutBox, w: f32, baseline: bool) -> f32 {
        let known = self.sized.get() || !matches!(style_of(self.styled, cell).height, Length::Auto);
        let kind = match (baseline, known) {
            (true, _) => MeasureKind::TableCellBaseline,
            (_, true) => MeasureKind::TableCellHeightKnown,
            _ => MeasureKind::TableCellHeight,
        };
        self.cache.measure(MeasureKey::of(cell, kind, w), || {
            let mut probe = LayoutBox { auto_height: true, edge_base: cell.edge_base, ..cell.fresh() };
            self.layout_cell(&mut probe, w, None);
            if baseline {
                let style = style_of(self.styled, cell);
                first_baseline(&probe, &style, self.doc, self.styled, self.m)
            } else {
                // A scroll container as high as a part of the cell needs its `min-height`
                // alone, and a cell that is one itself nothing.
                let scrolls = |c: &LayoutBox| {
                    let y = c.overflow(self.styled).y;
                    let part = matches!(style_of(self.styled, c).height, Length::Percent(_));
                    known && part && matches!(y, Overflow::Auto | Overflow::Scroll)
                };
                if scrolls(cell) {
                    return 0.0;
                }
                let less = |c: &LayoutBox| {
                    let least = resolve_or_zero(&style_of(self.styled, c).min_height, 0.0);
                    (c.dimensions.margin_box().height - least).max(0.0)
                };
                let scrolled: f32 = probe.children.iter().filter(|c| scrolls(c)).map(less).sum();
                (probe.dimensions.content.height - scrolled).max(0.0)
            }
        })
    }
}

/// The height `h` its container gives `b`, which is laid out: a table stays as high
/// as its rows need.
pub(crate) fn at_least_rows(b: &LayoutBox, style: &ComputedStyle, h: f32) -> f32 {
    let h = h - b.legend_extra(); // E151-M18
    let rows = b.dimensions.content.height;
    // shortcut: rows that are as high as the table's own `height` count as
    // less than `h`; lay the table out without it when such a page matters.
    let own = match style.height {
        Length::Px(v) => content_from_specified(v, style.box_sizing, v_edges(style)),
        _ => 0.0,
    };
    let table = matches!(style.display, Display::Table | Display::InlineTable);
    if table && rows > own { h.max(rows) } else { h }
}

/// E40-M3: the side of a caption box, `None` for any other child of a table.
fn caption_side(b: &LayoutBox, styled: &StyledTree) -> Option<CaptionSide> {
    let s = style_of(styled, b);
    (b.part.is_none() && s.display == Display::TableCaption && is_normal_flow(&s)).then_some(s.caption_side)
}

/// Horizontal border and padding of a cell (a percentage padding counts as 0).
fn h_edges(s: &ComputedStyle) -> f32 {
    let px = |l: &Length| resolve_or_zero(l, 0.0).max(0.0);
    px(&s.padding_left) + px(&s.padding_right) + s.border_left_width + s.border_right_width
}

fn v_edges(s: &ComputedStyle) -> f32 {
    let px = |l: &Length| resolve_or_zero(l, 0.0).max(0.0);
    px(&s.padding_top) + px(&s.padding_bottom) + s.border_top_width + s.border_bottom_width
}

/// What a cell's `width` asks for.
fn cell_width(s: &ComputedStyle) -> Column {
    let edges = h_edges(s);
    match s.width {
        Length::Px(v) => Column {
            max: content_from_specified(v, s.box_sizing, edges) + edges,
            fixed: true,
            ..Column::default()
        },
        Length::Percent(p) if p > 0.0 => Column { percent: Some(p), ..Column::default() },
        _ => Column::default(),
    }
}

fn row_part(b: &LayoutBox, styled: &StyledTree) -> Option<Display> {
    let s = style_of(styled, b);
    is_normal_flow(&s).then_some(s.display)
}

/// The rows and row groups of a table in the order they are laid out: the first header
/// group before the others, the first footer group after them.
fn row_order(children: &[LayoutBox], styled: &StyledTree) -> Vec<usize> {
    let display = |b: &LayoutBox| row_part(b, styled);
    let first = |d| children.iter().position(|c| display(c) == Some(d));
    let (head, foot) = (first(Display::TableHeaderGroup), first(Display::TableFooterGroup));
    let between = (0..children.len()).filter(|i| Some(*i) != head && Some(*i) != foot);
    let part = |i: &usize| display(&children[*i]).is_some_and(|d| d == Display::TableRow || d.is_row_group());
    head.into_iter().chain(between).chain(foot).filter(part).collect()
}

fn collect_rows(children: &[LayoutBox], styled: &StyledTree, doc: &Document) -> Vec<Row> {
    let display = |b: &LayoutBox| row_part(b, styled);
    let mut rows = Vec::new();
    for i in row_order(children, styled) {
        match display(&children[i]) {
            Some(Display::TableRow) => rows.push(row_of(&children[i], RowPath { group: None, row: i }, styled, doc)),
            Some(d) if d.is_row_group() => {
                let gone = style_of(styled, &children[i]).visibility == Visibility::Collapse;
                for (row, rb) in children[i].children.iter().enumerate() {
                    if display(rb) == Some(Display::TableRow) {
                        let own = row_of(rb, RowPath { group: Some(i), row }, styled, doc);
                        rows.push(Row { gone: gone || own.gone, ..own });
                    }
                }
            }
            _ => {}
        }
    }
    rows
}

fn row_of(row: &LayoutBox, path: RowPath, styled: &StyledTree, doc: &Document) -> Row {
    let mut cells = Vec::new();
    for (i, cell) in row.children.iter().enumerate() {
        let mut s = style_of(styled, cell);
        if s.display != Display::TableCell || !is_normal_flow(&s) {
            continue;
        }
        if let Some(e) = cell.borders {
            set_borders(s.to_mut(), e);
        }
        let span = |name, or| match cell.style {
            BoxStyleRef::Node(n) => doc.get_attribute(n, name).and_then(|s| s.trim().parse().ok()).unwrap_or(or),
            _ => or,
        };
        // `rowspan=0` is all the rows left in the group.
        let rowspan = match span("rowspan", 1_usize) {
            0 => usize::MAX / 2,
            n => n,
        };
        cells.push((i, s.into_owned(), span("colspan", 1_usize).clamp(1, 1000), rowspan));
    }
    let s = style_of(styled, row);
    let height = s.height.clone();
    let has = |h: &Length| !matches!(h, Length::Auto | Length::Percent(_) | Length::Content(_));
    let heights = || cells.iter().filter(|c| c.3 == 1).map(|c| &c.1.height).chain([&height]);
    let (sized, percent) = (heights().any(has), heights().map(percent_of).fold(0.0, f32::max));
    let spans = cells.iter().any(|c| c.3 > 1);
    Row { path, sized, percent, spans, gone: s.visibility == Visibility::Collapse, height, cells }
}

/// E209-M3: the row groups in the order of their `rows`, those without any where they are.
fn sections(children: &[LayoutBox], rows: &[Row], styled: &StyledTree) -> Vec<Section> {
    let mut out: Vec<Section> = Vec::new();
    for i in row_order(children, styled) {
        let s = style_of(styled, &children[i]);
        let from = out.last().map_or(0, |s| s.rows.end);
        if !s.display.is_row_group() && children[i].part.is_none_or(|p| !p.is_row_group()) {
            match out.last_mut() {
                Some(last) if last.group.is_none() => last.rows.end += 1,
                _ => out.push(Section { group: None, rows: from..from + 1, height: Length::Auto }),
            }
            continue;
        }
        let to = from + rows[from..].iter().take_while(|r| r.path.group == Some(i)).count();
        out.push(Section { group: Some(i), rows: from..to, height: s.height.clone() });
    }
    out
}

/// Place cells into an occupancy grid, row by row left-to-right, honouring
/// colspan/rowspan (§3.2); a cell does not leave its row group. Returns the
/// cells and what the columns are of. E207-M5: `rtl`: the first column is the last one from
/// the left, as which all else counts them. E209-M1: one that no cell starts in does not
/// count, unless the layout is `fixed`, or `named` has it and it has a width or a cell.
fn place_cells(
    rows: &[Row],
    rtl: bool,
    mut named: Vec<(NodeId, Option<NodeId>)>,
    fixed: bool,
    styled: &StyledTree,
) -> (Vec<Cell>, Vec<ColumnOf>) {
    // For each column, the row up to which a cell from above reaches.
    let mut taken: Vec<usize> = Vec::new();
    let mut placed: Vec<Cell> = Vec::new();
    for (r, row) in rows.iter().enumerate() {
        let group_end = r + rows[r..].iter().take_while(|o| o.path.group == row.path.group).count();
        let mut col = 0;
        for (index, style, colspan, rowspan) in &row.cells {
            while taken.get(col).is_some_and(|&to| to > r) {
                col += 1;
            }
            let (col_end, row_end) = (col + colspan, (r + rowspan).min(group_end));
            taken.resize(taken.len().max(col_end), 0);
            // An overlapped cell from above keeps reaching as far as it did.
            taken[col..col_end].iter_mut().for_each(|t| *t = (*t).max(row_end));
            placed.push(Cell {
                row: row.path,
                index: *index,
                col_start: col,
                col_end,
                row_start: r,
                row_end,
                wide: false,
                style: style.clone(),
            });
            col = col_end;
        }
    }
    if rows.is_empty() {
        named.clear();
    }
    let mut keep = vec![fixed; taken.len().max(named.len())];
    placed.iter().for_each(|c| keep[c.col_start] = true);
    let mut left = 100.0; // (Percentages over that do not count.)
    for (i, of) in named.iter().enumerate() {
        let sized = match col_width(*of, styled) {
            Length::Px(w) => w > 0.0,
            Length::Percent(p) => {
                left -= p;
                p > 0.0 && left + p > 0.0
            }
            _ => false,
        };
        keep[i] |= i < taken.len() || sized;
    }
    // The index each column gets.
    let index: Vec<usize> = std::iter::once(0)
        .chain(keep.iter().scan(0, |n, k| {
            *n += usize::from(*k);
            Some(*n)
        }))
        .collect();
    let cols = index[keep.len()];
    for c in &mut placed {
        let span = c.col_end - c.col_start;
        (c.col_start, c.col_end) = (index[c.col_start], index[c.col_end]);
        c.wide = span > 1 && c.col_end == c.col_start + 1;
        if rtl {
            (c.col_start, c.col_end) = (cols - c.col_end, cols - c.col_start);
        }
    }
    let mut of: Vec<ColumnOf> = (0..keep.len()).filter(|i| keep[*i]).map(|i| named.get(i).copied()).collect();
    if rtl {
        of.reverse();
    }
    (placed, of)
}

/// E209-M4: whether the layout of a table is a fixed one (CSS Tables 3 §3.3).
fn is_fixed(s: &ComputedStyle) -> bool {
    let auto = matches!(s.width, Length::Auto | Length::Content(ContentSize::Max | ContentSize::Fit));
    s.table_layout == TableLayout::Fixed && !auto
}

/// Start of each track after the spacing before it.
fn offsets(sizes: &[f32], gone: &[bool], space: f32) -> Vec<f32> {
    let mut at = space;
    let start = |(size, gone): (&f32, &bool)| {
        let start = at;
        at += if *gone { 0.0 } else { size + space };
        start
    };
    sizes.iter().zip(gone).map(start).collect()
}

/// E209-M2: how much smaller the `gone` ones of all tracks make the table.
fn removed(sizes: &[f32], gone: &[bool], space: f32) -> f32 {
    let all = !gone.is_empty() && gone.iter().all(|g| *g);
    removed_of(sizes, gone, 0..sizes.len(), space) + if all { 2.0 * space } else { 0.0 }
}

/// As [`removed`], of what spans `range`.
fn removed_of(sizes: &[f32], gone: &[bool], range: std::ops::Range<usize>, space: f32) -> f32 {
    let (all, n) = (range.len(), range.clone().filter(|i| gone[*i]).count());
    let spaces = if n == all { n.saturating_sub(1) } else { n };
    range.filter(|i| gone[*i]).map(|i| sizes[i]).sum::<f32>() + space * spaces as f32
}

/// Sum of track sizes [start..end) + interior spacing (not the outer edges).
fn span_extent(sizes: &[f32], start: usize, end: usize, space: f32) -> f32 {
    sizes[start..end].iter().sum::<f32>() + space * (end - start).saturating_sub(1) as f32
}

/// The width the columns would take with all the room there is (§4.1).
fn preferred(columns: &[Column], item: bool) -> f32 {
    let sum = columns.iter().map(|c| c.max).sum::<f32>();
    let percents: f32 = columns.iter().filter_map(|c| c.percent).sum();
    let others: f32 = columns.iter().filter(|c| c.percent.is_none()).map(|c| c.max).sum();
    // So wide that each percentage is as much as its column wants.
    let by_percent = columns
        .iter()
        .filter_map(|c| c.percent.filter(|p| *p > 0.0).map(|p| c.max * 100.0 / p))
        .fold(sum, f32::max);
    match others > 0.0 && percents > 0.0 {
        true if percents >= 100.0 => if item { by_percent } else { f32::INFINITY },
        true => by_percent.max(others * 100.0 / (100.0 - percents)),
        false => by_percent,
    }
}

/// Share `width` out to the columns (§4.3): between the two of these widths it
/// is between — each column's minimum; percentages; fixed widths; all they
/// want — and what is over that to the columns that can grow best.
fn distribute(columns: &[Column], width: f32) -> Vec<f32> {
    let percent = |c: &Column| c.percent.map(|p| (p / 100.0 * width).max(c.min));
    let guesses: [&dyn Fn(&Column) -> f32; 4] = [
        &|c| c.min,
        &|c| percent(c).unwrap_or(c.min),
        &|c| percent(c).unwrap_or(if c.fixed { c.max } else { c.min }),
        &|c| percent(c).unwrap_or(c.max),
    ];
    let mut sizes: Vec<f32> = columns.iter().map(guesses[0]).collect();
    let mut sum: f32 = sizes.iter().sum();
    if width <= sum {
        return sizes;
    }
    for guess in &guesses[1..] {
        let next: Vec<f32> = columns.iter().map(guess).collect();
        let next_sum: f32 = next.iter().sum();
        if width <= next_sum {
            let part = (width - sum) / (next_sum - sum).max(f32::EPSILON);
            return sizes.iter().zip(next).map(|(a, b)| a + (b - a) * part).collect();
        }
        (sizes, sum) = (next, next_sum);
    }
    let wanted = columns.iter().any(|c| c.percent.is_none() && !c.fixed && c.max > 0.0);
    let weights: [&dyn Fn(&Column) -> f32; 4] = [
        // (E209-M4: also those that want nothing, if there are no others.)
        &|c| match c.percent.is_none() && !c.fixed {
            true if wanted => c.max,
            true => 1.0,
            false => 0.0,
        },
        &|c| if c.percent.is_none() { c.max } else { 0.0 },
        &|c| c.percent.unwrap_or(0.0),
        &|_| 1.0,
    ];
    for weight in weights {
        let all: f32 = columns.iter().map(weight).sum();
        if all > 0.0 {
            let grown = sizes.iter().zip(columns).map(|(s, c)| s + (width - sum) * weight(c) / all);
            return grown.collect();
        }
    }
    sizes
}

/// The columns of a fixed layout (CSS 2.1 §17.5.2.1): those without a width
/// share what the others leave of `width`. E209-M4: lengths come first, percentages have what
/// is left at most; without a column to take the rest they or else the lengths grow.
fn fixed_widths(columns: &[Column], width: f32) -> Vec<f32> {
    let percent = |c: &Column| c.percent.filter(|_| !c.fixed).map(|p| p / 100.0 * width + c.max);
    let open = columns.iter().filter(|c| !c.fixed && c.percent.is_none()).count() as f32;
    let px: f32 = columns.iter().filter(|c| c.fixed).map(|c| c.max).sum();
    let percents: f32 = columns.iter().filter_map(percent).sum();
    let room = (width - px).max(0.0);
    let grow = open == 0.0 && px == 0.0;
    let scale = if percents > 0.0 && (percents > room || grow) { room / percents } else { 1.0 };
    let rest = room - percents * scale;
    let size = |c: &Column| match percent(c) {
        Some(size) => size * scale,
        None if !c.fixed => rest / open,
        None if open == 0.0 && px > 0.0 => c.max + rest * c.max / px,
        None if open == 0.0 && percents == 0.0 => rest / columns.len() as f32,
        None => c.max,
    };
    columns.iter().map(size).collect()
}

fn percent_of(l: &Length) -> f32 {
    if let Length::Percent(p) = l { *p } else { 0.0 }
}

/// E108-M7: of `extra` height, give each what its percentage of `base` asks for; returns what
/// is left.
fn grow_percent(sizes: &mut [f32], percents: impl Iterator<Item = f32>, base: f32, extra: f32) -> f32 {
    let want: Vec<f32> = percents.zip(&*sizes).map(|(p, h)| (p / 100.0 * base - h).max(0.0)).collect();
    let sum: f32 = want.iter().sum();
    if sum <= 0.0 {
        return extra;
    }
    let given = extra.min(sum);
    sizes.iter_mut().zip(want).for_each(|(h, want)| *h += want * given / sum);
    extra - given
}

/// Share `extra` out to those `who` says, in proportion to what they have, or equally when
/// that is nothing or `even`; `false` if there are none.
fn share(sizes: &mut [f32], extra: f32, even: bool, who: impl Fn(usize) -> bool) -> bool {
    let of: Vec<usize> = (0..sizes.len()).filter(|i| who(*i)).collect();
    let sum: f32 = of.iter().map(|i| sizes[*i]).sum();
    for i in &of {
        sizes[*i] += if sum > 0.0 && !even { extra * sizes[*i] / sum } else { extra / of.len() as f32 };
    }
    !of.is_empty()
}

/// Give the rows `extra` height (CSS 2.1 §17.5.3): E209-M3: as browsers do, percentages first,
/// which are of `base`, then the rows without a height that are not empty, then the empty
/// ones, then the others. For a cell `spanned` over the rows those that others start in come
/// before all, and only the last one of rows that are all empty grows.
fn grow_rows(row_h: &mut [f32], rows: &[Row], base: Option<f32>, extra: f32, spanned: bool) {
    if extra <= 0.0 || rows.is_empty() {
        return;
    }
    let extra = match base {
        Some(base) => grow_percent(row_h, rows.iter().map(|r| r.percent), base, extra),
        None => extra,
    };
    let empty: Vec<bool> = row_h.iter().map(|h| *h <= 0.0).collect();
    let sized = |r: usize| rows[r].sized || base.is_some() && rows[r].percent > 0.0;
    if extra <= 0.0
        || spanned && share(row_h, extra, true, |r| r > 0 && rows[r].spans)
        || share(row_h, extra, false, |r| !sized(r) && !empty[r])
    {
        return;
    }
    if spanned && empty.iter().all(|e| *e) {
        row_h[rows.len() - 1] += extra;
    } else if spanned || !share(row_h, extra, true, |r| !sized(r)) {
        share(row_h, extra, false, |_| true);
    }
}

/// E209-M3: give the row groups `extra` height of a table with `base` for them: percentages
/// first, then the ones without a height if there are any.
fn grow_sections(sizes: &mut [f32], sections: &[Section], base: f32, extra: f32) {
    if extra <= 0.0 {
        return;
    }
    let extra = grow_percent(sizes, sections.iter().map(|s| percent_of(&s.height)), base, extra);
    if extra > 0.0 && !share(sizes, extra, false, |i| sections[i].height == Length::Auto) {
        share(sizes, extra, false, |_| true);
    }
}

/// E40-M3: the columns of the table in document order, a `span` repeated: the
/// child of the table and the column in it, if it is a group with columns.
fn col_nodes(table: NodeId, styled: &StyledTree, doc: &Document) -> Vec<(NodeId, Option<NodeId>)> {
    let span = |n: NodeId| {
        let span = doc.get_attribute(n, "span").and_then(|s| s.trim().parse().ok());
        span.unwrap_or(1_usize).clamp(1, 1000)
    };
    // (A float or an absolutely positioned one is a block.)
    let display = |n: NodeId| {
        let s = styled.get(n).filter(|s| is_normal_flow(s) && s.float == starfish_style::Float::None);
        s.map(|s| s.display)
    };
    let is_col = |n: &NodeId| display(*n) == Some(Display::TableColumn) && !crate::boxtree::is_unboxable(doc.tag_name(*n).unwrap_or(""));
    let mut out = Vec::new();
    for child in doc.children(table) {
        let cols: Vec<NodeId> = match display(child).filter(|_| !crate::boxtree::is_unboxable(doc.tag_name(child).unwrap_or(""))) {
            Some(Display::TableColumn) => Vec::new(),
            Some(Display::TableColumnGroup) => doc.children(child).into_iter().filter(is_col).collect(),
            _ => continue,
        };
        if cols.is_empty() {
            out.extend(std::iter::repeat_n((child, None), span(child)));
        }
        for col in cols {
            out.extend(std::iter::repeat_n((child, Some(col)), span(col)));
        }
    }
    out
}

/// The width of one of those; a column falls back to its group's. E209-M1: within its
/// `min-width` and `max-width`.
fn col_width((group, col): (NodeId, Option<NodeId>), styled: &StyledTree) -> Length {
    let width = |n: NodeId| {
        let s = styled.get(n)?;
        let width = match (&s.width, &s.min_width) {
            (Length::Auto, min) => min.clone(),
            (width, _) => width.clone(),
        };
        let limit = |l: &Length| if let Length::Px(v) = l { Some(*v) } else { None };
        let width = match width {
            Length::Px(w) => {
                let w = w.min(limit(&s.max_width).unwrap_or(f32::INFINITY));
                Length::Px(w.max(limit(&s.min_width).unwrap_or(0.0)))
            }
            w => w,
        };
        Some(width).filter(|w| *w != Length::Auto)
    };
    col.and_then(width).or_else(|| width(group)).unwrap_or(Length::Auto)
}

/// E89-M4: whether a child of a table cell participates in cell vertical
/// alignment (everything except absolutely/fixed positioned boxes).
fn is_cell_flow_child(b: &LayoutBox, styled: &StyledTree) -> bool {
    if b.kind == BoxKind::LineBox {
        return true;
    }
    !matches!(
        style_of(styled, b).position,
        Position::Absolute | Position::Fixed
    )
}

/// E89-M4: natural height of a laid-out cell's flow children, measured from
/// the cell's content top edge. Used instead of `cell.dimensions.content.height`
/// so an explicit cell `height` still vertically aligns shorter contents.
pub(crate) fn cell_content_height(cell: &LayoutBox, styled: &StyledTree) -> f32 {
    let origin_y = cell.dimensions.content.y;
    let mut bottom = origin_y;
    for ch in &cell.children {
        if !is_cell_flow_child(ch, styled) {
            continue;
        }
        let mb = ch.dimensions.margin_box();
        bottom = bottom.max(mb.y + mb.height);
    }
    (bottom - origin_y).max(0.0)
}

fn cell_mut<'a>(children: &'a mut [LayoutBox], cell: &Cell) -> Option<&'a mut LayoutBox> {
    row_mut(children, cell.row)?.children.get_mut(cell.index)
}

fn row_mut(children: &mut [LayoutBox], path: RowPath) -> Option<&mut LayoutBox> {
    match path.group {
        Some(g) => children.get_mut(g)?.children.get_mut(path.row),
        None => children.get_mut(path.row),
    }
}

/// E108-M7: a piece of the borders of a table with `border-collapse: collapse`.
#[derive(Debug, Clone, PartialEq)]
pub struct BorderLine {
    /// Relative to the table's grid box (its content box without captions).
    pub rect: Rect,
    pub vertical: bool,
    pub color: Rgba,
    pub style: BorderStyle,
    /// The grid line it is on, and the tracks along it.
    line: usize,
    from: usize,
    to: usize,
    width: f32,
}

/// The border that won at an edge of a cell slot (CSS 2.1 §17.6.2.1).
type Edge = Option<(f32, BorderStyle, Rgba)>;

/// How strong a border of a style is among those as wide.
fn rank(s: BorderStyle) -> u8 {
    match s {
        BorderStyle::None | BorderStyle::Hidden => 0,
        BorderStyle::Inset => 1,
        BorderStyle::Groove => 2,
        BorderStyle::Outset => 3,
        BorderStyle::Ridge => 4,
        BorderStyle::Dotted => 5,
        BorderStyle::Dashed => 6,
        BorderStyle::Solid => 7,
        BorderStyle::Double => 8,
    }
}

/// E108-M7: resolve the collapsed borders of the table `b` (§17.6.2): each of
/// its cells and the table itself get half of those at their edges
/// (`LayoutBox::borders`), and the table the lines to paint.
pub(crate) fn collapse_borders(b: &mut LayoutBox, style: &ComputedStyle, styled: &StyledTree, doc: &Document) -> EdgeSizes {
    let rows = collect_rows_uncollapsed(b, styled, doc);
    let rtl = style.direction == Direction::Rtl;
    let fixed = is_fixed(&style_of(styled, b));
    let (cells, col_of) = place_cells(&rows, rtl, col_nodes(b.style.node(), styled, doc), fixed, styled);
    let (cols, n) = (col_of.len(), rows.len());
    // The edges above row `r` (below the last one) and before column `c`.
    let mut above: Vec<Vec<Edge>> = vec![vec![None; cols]; n + 1];
    let mut before: Vec<Vec<Edge>> = vec![vec![None; cols + 1]; n];
    let offer = |edge: &mut Edge, s: &ComputedStyle, side: usize| {
        let seen = s.visibility == Visibility::Visible;
        let width = [s.border_top_width, s.border_right_width, s.border_bottom_width, s.border_left_width][side];
        let style = s.border_style[side];
        let better = match edge {
            Some((_, BorderStyle::Hidden, _)) => false,
            _ if style == BorderStyle::Hidden => true,
            // (One that is not seen gives way to one that is.)
            Some((w, b, c)) => width > *w || width == *w && (rank(style), seen) > (rank(*b), c.a > 0),
            None => width > 0.0 && !style.is_none(),
        };
        if better {
            let color = if seen { s.border_color[side] } else { Rgba { a: 0, ..s.border_color[side] } };
            *edge = Some((width, style, color));
        }
    };
    // In the order of precedence at equal borders: cells, rows, groups, columns,
    // their groups, table.
    let mut around = |s: &ComputedStyle, (top, bottom): (usize, usize), (left, right): (usize, usize)| {
        for c in left..right {
            offer(&mut above[top][c], s, 0);
            offer(&mut above[bottom][c], s, 2);
        }
        for row in &mut before[top..bottom] {
            offer(&mut row[left], s, 3);
            offer(&mut row[right], s, 1);
        }
    };
    for c in &cells {
        around(&c.style, (c.row_start, c.row_end), (c.col_start, c.col_end));
    }
    if n > 0 && cols > 0 {
        for (r, row) in rows.iter().enumerate() {
            let rb = match row.path.group {
                Some(g) => &b.children[g].children[row.path.row],
                None => &b.children[row.path.row],
            };
            around(&style_of(styled, rb), (r, r + 1), (0, cols));
        }
        for (r, row) in rows.iter().enumerate() {
            let Some(g) = row.path.group.filter(|g| r == 0 || rows[r - 1].path.group != Some(*g)) else { continue };
            let to = r + rows[r..].iter().take_while(|o| o.path.group == Some(g)).count();
            around(&style_of(styled, &b.children[g]), (r, to), (0, cols));
        }
        // E108-M9
        for of in [|c: &ColumnOf| c.and_then(|c| c.1), |c: &ColumnOf| c.map(|c| c.0)] {
            let mut from = 0;
            for span in col_of.chunk_by(|a, b| of(a) == of(b)) {
                let to = from + span.len();
                if let Some(s) = of(&span[0]).and_then(|n| styled.get(n)) {
                    around(s, (0, n), (from, to));
                }
                from = to;
            }
        }
        around(style, (0, n), (0, cols));
    }
    for e in above.iter_mut().chain(&mut before).flatten() {
        e.take_if(|e| e.1 == BorderStyle::Hidden);
    }
    // E209-M7: a row or column has no border inside of a cell.
    for c in &cells {
        above[c.row_start + 1..c.row_end].iter_mut().for_each(|r| r[c.col_start..c.col_end].fill(None));
        before[c.row_start..c.row_end].iter_mut().for_each(|r| r[c.col_start + 1..c.col_end].fill(None));
    }

    let width = |e: &Edge| e.map_or(0.0, |e| e.0);
    let widest = |edges: &mut dyn Iterator<Item = &Edge>| edges.map(width).fold(0.0, f32::max) / 2.0;
    for c in &cells {
        let (rows, cols) = (c.row_start..c.row_end, c.col_start..c.col_end);
        let halves = EdgeSizes {
            top: widest(&mut above[c.row_start][cols.clone()].iter()),
            bottom: widest(&mut above[c.row_end][cols].iter()),
            left: widest(&mut before[rows.clone()].iter().map(|r| &r[c.col_start])),
            right: widest(&mut before[rows].iter().map(|r| &r[c.col_end])),
        };
        if let Some(cell) = cell_mut(&mut b.children, c) {
            cell.borders = Some(halves);
            cell.border_lines = Some(Vec::new());
        }
    }
    let mut lines: Vec<BorderLine> = Vec::new();
    let mut add = |edge: &Edge, vertical: bool, line: usize, at: usize| {
        let Some((width, style, color)) = *edge else { return };
        if let Some(l) = lines.last_mut() {
            let same = (l.vertical, l.line, l.to, l.width, l.style, l.color);
            if same == (vertical, line, at, width, style, color) {
                l.to = at + 1;
                return;
            }
        }
        let rect = Rect { x: 0.0, y: 0.0, width: 0.0, height: 0.0 };
        lines.push(BorderLine { rect, vertical, color, style, line, from: at, to: at + 1, width });
    };
    for c in 0..=cols {
        before.iter().enumerate().for_each(|(r, row)| add(&row[c], true, c, r));
    }
    for (r, row) in above.iter().enumerate() {
        row.iter().enumerate().for_each(|(c, e)| add(e, false, r, c));
    }
    b.border_lines = Some(lines);
    EdgeSizes {
        top: widest(&mut above[0].iter()),
        bottom: widest(&mut above[n].iter()),
        left: widest(&mut before.iter().map(|r| &r[0])),
        right: widest(&mut before.iter().map(|r| &r[cols])),
    }
}

/// The rows of `b` with the borders its cells' styles give them.
fn collect_rows_uncollapsed(b: &mut LayoutBox, styled: &StyledTree, doc: &Document) -> Vec<Row> {
    let clear = |rows: &mut [LayoutBox]| rows.iter_mut().flat_map(|r| &mut r.children).for_each(|c| c.borders = None);
    clear(&mut b.children);
    b.children.iter_mut().for_each(|g| clear(&mut g.children));
    collect_rows(&b.children, styled, doc)
}

/// `s` with the border widths `e`.
pub(crate) fn set_borders(s: &mut ComputedStyle, e: EdgeSizes) {
    (s.border_top_width, s.border_right_width) = (e.top, e.right);
    (s.border_bottom_width, s.border_left_width) = (e.bottom, e.left);
}

/// Put the lines where the rows and columns came to be. The horizontal ones
/// also cover where they meet the vertical ones.
fn place_lines(lines: &mut [BorderLine], x_off: &[f32], y_off: &[f32], col_w: &[f32], row_h: &[f32]) {
    let at = |off: &[f32], sizes: &[f32], i: usize| match off.get(i) {
        Some(v) => *v,
        None => off.last().zip(sizes.last()).map_or(0.0, |(o, s)| o + s),
    };
    let (x, y) = (|i| at(x_off, col_w, i), |i| at(y_off, row_h, i));
    let verticals: Vec<(usize, usize, usize, f32)> =
        lines.iter().filter(|l| l.vertical).map(|l| (l.line, l.from, l.to, l.width)).collect();
    let crossing = |col: usize, row: usize| {
        let meets = |v: &&(usize, usize, usize, f32)| v.0 == col && v.1 <= row && row <= v.2;
        verticals.iter().filter(meets).map(|v| v.3).fold(0.0, f32::max) / 2.0
    };
    // E209-M7: where two horizontal ones meet, the stronger or else the first one goes on.
    let from_to = |l: &BorderLine| (l.vertical, l.line, l.from, l.to, l.width, rank(l.style));
    let ends: Vec<_> = lines.iter().map(from_to).collect();
    for (i, l) in lines.iter_mut().enumerate() {
        l.rect = if l.vertical {
            Rect { x: x(l.line) - l.width / 2.0, y: y(l.from), width: l.width, height: y(l.to) - y(l.from) }
        } else {
            let own = (l.width, rank(l.style));
            let before = i.checked_sub(1).map(|i| ends[i]).filter(|b| !b.0 && b.1 == l.line && b.3 == l.from);
            let after = ends.get(i + 1).filter(|a| !a.0 && a.1 == l.line && a.2 == l.to);
            let first = if before.is_some_and(|b| (b.4, b.5) >= own) { 1.0 } else { -1.0 };
            let last = if after.is_some_and(|a| (a.4, a.5) > own) { -1.0 } else { 1.0 };
            let from = x(l.from) + first * crossing(l.from, l.line);
            let to = x(l.to) + last * crossing(l.to, l.line);
            Rect { x: from, y: y(l.line) - l.width / 2.0, width: (to - from).max(0.0), height: l.width }
        };
    }
}

/// A positioned row or cell is painted after the table: it gets its share of the
/// `lines` (from `at`) to have them over its background.
fn give_lines(lines: &[BorderLine], at: (f32, f32), children: &mut [LayoutBox], styled: &StyledTree) {
    for c in children {
        let s = style_of(styled, c);
        let part = c.part.unwrap_or(s.display);
        if part != Display::TableCell && part != Display::TableRow && !part.is_row_group() {
            continue;
        }
        if matches!(s.position, Position::Relative | Position::Sticky) {
            let (area, from) = (c.painted_dimensions().border_box(), c.painted_dimensions().content);
            let share = |l: &BorderLine| {
                let half = l.width / 2.0;
                let (x, y) = (at.0 + l.rect.x, at.1 + l.rect.y);
                let left = x.max(area.x - half);
                let top = y.max(area.y - half);
                let width = (x + l.rect.width).min(area.x + area.width + half) - left;
                let height = (y + l.rect.height).min(area.y + area.height + half) - top;
                let rect = Rect { x: left - from.x, y: top - from.y, width, height };
                (width > 0.0 && height > 0.0).then(|| BorderLine { rect, ..l.clone() })
            };
            c.border_lines = Some(lines.iter().filter_map(share).collect());
        }
        if part != Display::TableCell {
            give_lines(lines, at, &mut c.children, styled);
        }
    }
}

#[cfg(test)]
mod e89_tests {
    use crate::boxtree::{BoxKind, BoxStyleRef, LayoutBox};
    use crate::layout;
    use crate::measure::{NoImages, TextMeasurer};
    use starfish_css::parse_stylesheet;
    use starfish_dom::{Document, NodeId};
    use starfish_html::parse;
    use starfish_style::style_tree;

    /// 10 px per character.
    struct Fixed;
    impl TextMeasurer for Fixed {
        fn measure(&self, text: &str, _font: &crate::FontQuery) -> f32 {
            text.chars().count() as f32 * 10.0
        }
    }

    fn find_id(doc: &Document, id: &str) -> NodeId {
        let mut stack = vec![doc.root()];
        while let Some(n) = stack.pop() {
            if doc.get_attribute(n, "id") == Some(id) {
                return n;
            }
            stack.extend(doc.children(n));
        }
        panic!("id={id} not found");
    }

    fn box_for<'a>(b: &'a LayoutBox, id: NodeId) -> Option<&'a LayoutBox> {
        if b.style == BoxStyleRef::Node(id) && b.kind != BoxKind::LineBox {
            return Some(b);
        }
        b.children.iter().find_map(|c| box_for(c, id))
    }

    fn run_layout(html: &str, css: &str, width: f32) -> (Document, LayoutBox) {
        let doc = parse(html);
        let styled = style_tree(&doc, &[parse_stylesheet(css)]);
        let root = layout(&doc, &styled, width, &Fixed, &NoImages);
        (doc, root)
    }

    #[test]
    fn hn_row_structure_places_title_column_at_right_x() {
        // Hacker News row structure: rank cell, vote cell holding a 10px div
        // inside <center><a>, title cell, and a following row with an empty
        // colspan=2 cell + subtext cell.
        let html = "<html><body><table>\
            <tr>\
              <td id='rank'>1.</td>\
              <td id='vote'><center><a href='#'><div style='width:10px;height:10px'></div></a></center></td>\
              <td id='title'>Story title here</td>\
            </tr>\
            <tr>\
              <td id='spacer' colspan='2'></td>\
              <td id='subtext'>53 points by someone</td>\
            </tr>\
            </table></body></html>";
        let css = "body{margin:0} table{margin:0;border-spacing:0} td{padding:0;border:0}";
        let (doc, root) = run_layout(html, css, 800.0);

        let rank = box_for(&root, find_id(&doc, "rank"))
            .unwrap()
            .dimensions
            .border_box();
        let vote = box_for(&root, find_id(&doc, "vote"))
            .unwrap()
            .dimensions
            .border_box();
        let title = box_for(&root, find_id(&doc, "title"))
            .unwrap()
            .dimensions
            .border_box();
        let spacer = box_for(&root, find_id(&doc, "spacer"))
            .unwrap()
            .dimensions
            .border_box();
        let subtext = box_for(&root, find_id(&doc, "subtext"))
            .unwrap()
            .dimensions
            .border_box();

        // "1." = 20px; the vote cell does not expand to the 800px available
        // width (block-inside-inline `<a><div>` is currently dropped by
        // inline.rs so vote.width is 0px, or 10px once supported), so the
        // title and subtext columns start right after rank + vote, not off-screen.
        assert_eq!(rank.width, 20.0);
        assert!(vote.width <= 10.0, "vote cell ate table: {}", vote.width);
        assert_eq!(title.x, rank.width + vote.width);
        assert_eq!(spacer.width, rank.width + vote.width);
        assert_eq!(subtext.x, rank.width + vote.width);
        // "53 points by someone" = 20 chars = 200px.
        assert_eq!(title.width, 200.0);
    }

    #[test]
    fn empty_and_block_only_cells_measure_tight() {
        let html = "<html><body><table>\
            <tr>\
              <td id='empty'></td>\
              <td id='blk'><div style='width:10px;height:10px'></div></td>\
              <td id='txt'>hi</td>\
            </tr>\
            </table></body></html>";
        let css = "body{margin:0} table{margin:0;border-spacing:0} \
                   #empty{padding:0;border:0} \
                   #blk{padding:4px;border:1px solid black} \
                   #txt{padding:0;border:0}";
        let (doc, root) = run_layout(html, css, 800.0);

        let empty = box_for(&root, find_id(&doc, "empty"))
            .unwrap()
            .dimensions
            .border_box();
        let blk = box_for(&root, find_id(&doc, "blk"))
            .unwrap()
            .dimensions
            .border_box();
        let txt = box_for(&root, find_id(&doc, "txt"))
            .unwrap()
            .dimensions
            .border_box();

        assert_eq!(empty.width, 0.0);
        // 10px block + 8px horizontal padding + 2px horizontal border = 20px.
        assert_eq!(blk.width, 20.0);
        assert_eq!(txt.x, 20.0);
        assert_eq!(txt.width, 20.0);
    }

    #[test]
    fn auto_table_distributes_between_min_and_max() {
        // Col 0: "1." (min=20, max=20). Col 1: "aa bb cc dd ee" (min=20, max=140).
        // Available width 100 sits between sum_min (40) and sum_max (160):
        // col 0 has no growth room and stays 20; col 1 absorbs the remaining 80.
        let html = "<html><body><table>\
            <tr><td id='a'>1.</td><td id='b'>aa bb cc dd ee</td></tr>\
            </table></body></html>";
        let css = "body{margin:0} table{margin:0;border-spacing:0} td{padding:0;border:0}";
        let (doc, root) = run_layout(html, css, 100.0);

        let a = box_for(&root, find_id(&doc, "a"))
            .unwrap()
            .dimensions
            .border_box();
        let b = box_for(&root, find_id(&doc, "b"))
            .unwrap()
            .dimensions
            .border_box();

        assert_eq!(a.width, 20.0);
        assert_eq!(b.x, 20.0);
        assert_eq!(b.width, 80.0);
    }

    #[test]
    fn cell_vertical_align_top_middle_bottom() {
        let html = "<html><body><table>\
            <tr>\
              <td id='tall'>tall</td>\
              <td id='def'>mid</td>\
              <td id='top'>top</td>\
              <td id='bot'>bot</td>\
              <td id='base'>base</td>\
            </tr>\
            </table></body></html>";
        let css = "body{margin:0} table{margin:0;border-spacing:0} \
                   td{padding:0;border:0;line-height:20px} \
                   #tall{line-height:100px} \
                   #top{vertical-align:top} \
                   #bot{vertical-align:bottom} \
                   #base{vertical-align:baseline}";
        let (doc, root) = run_layout(html, css, 800.0);

        let line_y = |id: &str| {
            let cell = box_for(&root, find_id(&doc, id)).unwrap();
            cell.children[0].dimensions.content.y
        };

        // Row height is 100px; each short cell's line is 20px tall.
        // UA default on tr/td is vertical-align: middle → (100 - 20) / 2 = 40.
        assert_eq!(line_y("def"), 40.0);
        assert_eq!(line_y("top"), 0.0);
        assert_eq!(line_y("bot"), 80.0);
        // Shortcut: baseline acts as top.
        assert_eq!(line_y("base"), 0.0);
    }

    #[test]
    fn cell_vertical_align_with_explicit_height_and_padding() {
        let html = "<!DOCTYPE html><html><body><table>\
            <tr><td id='c'>hi</td></tr>\
            </table></body></html>";
        let css = "body{margin:0} table{margin:0;border-spacing:0} \
                   td{padding:10px;border:0;height:100px;line-height:20px;vertical-align:middle}";
        let (doc, root) = run_layout(html, css, 800.0);

        let cell = box_for(&root, find_id(&doc, "c")).unwrap();
        // Content box starts at y=10 (padding-top), height=100; 20px line centered at 10 + 40 = 50.
        assert_eq!(cell.children[0].dimensions.content.y, 50.0);
    }
}

#[cfg(test)]
mod e93_tests {
    use crate::grid::e93_tests::content;

    #[test]
    fn cell_with_a_specified_height_is_definite_for_its_children() {
        let html = "<!DOCTYPE html><table><tr><td id=td style='height:120px'><div id=c style='height:100%'>\
                    </div></td></tr></table>";
        assert_eq!(content(html, "c").height, 120.0);
        assert_eq!(content(html, "td").height, 120.0);
        // A row height: the child fills the cell's content box (row minus padding).
        let html = "<!DOCTYPE html><table><tr style='height:120px'><td id=td style='padding:5px'>\
                    <div id=c style='height:100%'></div></td></tr></table>";
        assert_eq!(content(html, "c").height, 110.0);
        // An auto cell in an auto row: the percentage is auto.
        let html = "<!DOCTYPE html><table><tr><td id=td><div id=c style='height:100%'>x</div></td></tr></table>";
        assert_eq!(content(html, "c").height, content(html, "td").height);
    }

    // E108-M7
    #[test]
    fn a_cell_of_all_the_height_leaves_room_for_the_other_rows() {
        let html = "<!DOCTYPE html><table id=t style='height:100px;border-spacing:0'>\
                    <tr><td id=a style='height:20px;padding:1px'></td></tr>\
                    <tr><td id=b style='height:100%;padding:1px'><div id=c style='height:100%'></div></td></tr></table>";
        let heights = ["t", "a", "b", "c"].map(|id| content(html, id).height);
        assert_eq!(heights, [100.0, 20.0, 76.0, 76.0]);
    }

    #[test]
    fn table_and_row_percent_heights_resolve_against_a_definite_block() {
        let html = "<div style='height:400px'><table id=t style='height:50%;border-spacing:0'>\
                    <tr id=r style='height:50%'><td>x</td></tr><tr><td>y</td></tr></table></div>";
        assert_eq!(content(html, "t").height, 200.0);
        assert_eq!(content(html, "r").height, 100.0);
        // An auto-height parent: both percentages act as `auto`.
        let html = "<div><table id=t style='height:50%;border-spacing:0'>\
                    <tr id=r style='height:50%'><td>x</td></tr></table></div>";
        assert!(content(html, "t").height < 50.0);
    }
}

#[cfg(test)]
mod e209_tests {
    use crate::grid::e93_tests::content;

    fn widths<const N: usize>(html: &str, ids: [&str; N]) -> [f32; N] {
        let html = "<!DOCTYPE html>".to_owned() + &html.replace("<table", "<table cellspacing=0 cellpadding=0");
        ids.map(|id| content(&html, id).width)
    }

    #[test]
    fn a_width_on_a_cell_holds_for_its_column() {
        let html = "<table><tr><td id=a style='width:40px'></td></tr>\
                    <tr><td><div style='width:30px;display:inline-block'></div> <div style='width:30px;display:inline-block'></div></td></tr></table>";
        assert_eq!(widths(html, ["a"]), [40.0]);
    }

    #[test]
    fn a_collapsed_column_takes_no_room() {
        let html = "<table id=t><colgroup><col><col style='visibility:collapse'><col></colgroup>\
                    <tr><td id=a style='width:30px'></td><td style='width:50px'></td><td id=c style='width:20px'></td></tr></table>";
        assert_eq!(widths(html, ["t", "a", "c"]), [50.0, 30.0, 20.0]);
    }

    #[test]
    fn columns_no_cell_starts_in_do_not_count() {
        let html = "<table style='width:200px'><tr><td id=a colspan=9></td><td id=b></td></tr></table>";
        assert_eq!(widths(html, ["a", "b"]), [100.0, 100.0]);
    }

    #[test]
    fn the_height_left_goes_to_rows_without_one() {
        let html = "<!DOCTYPE html><table style='height:100px;border-spacing:0'>\
                    <tr><td id=a style='height:20px;padding:0'></td></tr><tr><td id=b style='padding:0'>x</td></tr></table>";
        assert_eq!(content(html, "a").height, 20.0);
        assert_eq!(content(html, "b").height, 80.0);
    }

    #[test]
    fn an_absolute_table_is_as_high_as_its_rows() {
        let html = "<!DOCTYPE html><div style='position:relative;width:100px;height:200px'>\
                    <div id=t style='display:table;position:absolute;top:0;bottom:0;margin:auto'>\
                    <div style='width:50px;height:100px'></div></div></div>";
        let t = content(html, "t");
        assert_eq!((t.y, t.width, t.height), (50.0, 50.0, 100.0));
    }

    #[test]
    fn a_cell_is_measured_anew_when_the_table_has_a_height() {
        // An item is measured without the height of its container first.
        let html = "<!DOCTYPE html><div style='display:flex;height:200px'>\
                    <div id=t style='display:table;height:100%'><div style='display:table-cell'>\
                    <div id=c style='height:100%;overflow:auto'><div style='width:50px;height:500px'></div></div>\
                    </div></div></div>";
        assert_eq!((content(html, "t").height, content(html, "c").height), (200.0, 200.0));
    }
}
