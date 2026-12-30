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
    BorderCollapse, BorderStyle, BoxSizing, CaptionSide, ComputedStyle, Direction, Display, Length, Position,
    Rgba, StyledTree, TableLayout, VerticalAlign, Visibility,
};

use crate::block::{
    clamp_height, content_from_specified, definite_height, layout_block, layout_block_sized,
    resolve, resolve_or_zero,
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
    style: ComputedStyle,
}

/// A collected row: where its box is, its `height` and its cells, in document
/// order, with their column and row spans.
struct Row {
    path: RowPath,
    height: Length,
    /// It or a cell of this row alone has a height.
    sized: bool,
    cells: Vec<(usize, ComputedStyle, usize, usize)>,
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
    let cx = Cx { styled, doc, m, images, cache };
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
}

impl Cx<'_> {
    fn layout(&self, b: &mut LayoutBox, cbw: f32, style: &ComputedStyle, def_h: Option<f32>) -> f32 {
        let Cx { styled, doc, m, images, cache } = *self;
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
        let mut children = std::mem::take(&mut b.children);
        let rows = collect_rows(&children, styled, doc);
        let rtl = style.direction == Direction::Rtl;
        let (cells, cols) = place_cells(&rows, rtl);

        // --- Columns (CSS Tables 3 §4). ---
        let auto_width = matches!(style.width, Length::Auto);
        let room = d.content.width;
        let spacing = if cols > 0 { h_space * (cols as f32 + 1.0) } else { 0.0 };
        let fixed = style.table_layout == TableLayout::Fixed && !auto_width;
        let mut columns = self.columns(&cells, cols, h_space, fixed, b.style.node(), &mut children);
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
            width = room.min(preferred(&columns, self.in_item(b.style.node())) + spacing).max(least);
        }
        let width = width.max(min).max(captions_min);
        let col_w = if fixed {
            fixed_widths(&mut columns, width - spacing)
        } else {
            distribute(&columns, width - spacing)
        };
        // A fixed layout does not shrink its columns.
        b.dimensions.content.width = width.max(col_w.iter().sum::<f32>() + spacing);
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
        let x_off = offsets(&col_w, h_space);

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
        let v_spacing = if rows.is_empty() { 0.0 } else { v_space * (rows.len() as f32 + 1.0) };
        let natural = row_h.iter().sum::<f32>() + v_spacing;
        let used_h = clamp_height(height.map_or(natural, |h| h.max(natural)), style, cb_height, pb_v).max(natural);
        let extra = used_h - natural;
        let left = grow_percent_rows(&mut row_h, &rows, &cells, used_h - v_spacing, extra);
        grow_rows(&mut row_h, &rows, left);
        let y_off = offsets(&row_h, v_space);

        // --- Place the cells. ---
        for c in &cells {
            let cell_w = span_extent(&col_w, c.col_start, c.col_end, h_space);
            let cell_h = span_extent(&row_h, c.row_start, c.row_end, v_space);
            // E93-M2: a cell with a specified height, or in a row with one, gives its
            // children its final (row-stretched) content height as a definite
            // containing block height, as browsers do (CSS 2.1 §17.5.3 leaves it
            // undefined); it is laid out at its slot's content size.
            let sized = !matches!(c.style.height, Length::Auto)
                || rows[c.row_start..c.row_end].iter().any(|r| !matches!(r.height, Length::Auto));
            let Some(cell) = cell_mut(&mut children, c) else { continue };
            let (w, h) = ((cell_w - h_edges(&c.style)).max(0.0), (cell_h - v_edges(&c.style)).max(0.0));
            // (The lines of one across the table are as long as its rows are high.)
            let across = crate::turn::orthogonal(cell, &c.style, cache);
            self.layout_cell(cell, w, (sized || across).then_some(h));
            let natural = cell_content_height(cell, styled);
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
        let row_rect = |from: usize, to: usize| Rect {
            x: content.x + if cols > 0 { h_space } else { 0.0 },
            y: grid_y + y_off[from],
            width: (content.width - 2.0 * if cols > 0 { h_space } else { 0.0 }).max(0.0),
            height: span_extent(&row_h, from, to, v_space),
        };
        for (r, row) in rows.iter().enumerate() {
            if let Some(g) = row.path.group {
                let to = r + rows[r..].iter().take_while(|o| o.path.group == Some(g)).count();
                if r == 0 || rows[r - 1].path.group != Some(g) {
                    children[g].dimensions = Dimensions { content: row_rect(r, to), ..Dimensions::default() };
                }
            }
            if let Some(rb) = row_mut(&mut children, row.path) {
                rb.dimensions = Dimensions { content: row_rect(r, r + 1), ..Dimensions::default() };
            }
        }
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
    fn in_item(&self, table: NodeId) -> bool {
        use Display::{Flex, Grid, InlineFlex, InlineGrid, TableCell};
        let style = |n: NodeId| self.styled.get(n).filter(|s| is_normal_flow(s) && s.width == Length::Auto);
        let ups = std::iter::successors(Some(table), |&n| style(n).and_then(|_| self.doc.parent(n)));
        let display = |n: NodeId| self.styled.get(n).map(|s| s.display);
        ups.skip(1).any(|n| matches!(display(n), Some(Flex | InlineFlex | Grid | InlineGrid | TableCell)))
    }

    /// Lay out `cell` at a content width `w` and a height `h` for what is in it.
    fn layout_cell(&self, cell: &mut LayoutBox, w: f32, h: Option<f32>) {
        let Cx { styled, doc, m, images, cache } = *self;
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
        cols: usize,
        h_space: f32,
        fixed: bool,
        table: NodeId,
        children: &mut [LayoutBox],
    ) -> Vec<Column> {
        let mut columns = vec![Column::default(); cols];
        let mut widths = col_widths(table, self.styled, self.doc);
        if self.styled.get(table).is_some_and(|s| s.direction == Direction::Rtl) {
            widths.resize(cols, Length::Auto);
            widths.reverse();
        }
        for (column, width) in columns.iter_mut().zip(widths) {
            match width {
                Length::Px(w) => (column.max, column.fixed) = (w, true),
                Length::Percent(p) => column.percent = Some(p),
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
            let mut min = (own.min + edges).max(px(&s.min_width).unwrap_or(0.0));
            let mut max = if asks.fixed { asks.max } else { own.max + edges };
            if let Some(most) = px(&s.max_width) {
                (min, max) = (min.min(most), max.min(most));
            }
            let asks = Column { min, max: max.max(min), ..asks };
            let span = &mut columns[c.col_start..c.col_end];
            if let [column] = span {
                column.min = column.min.max(asks.min);
                column.max = column.max.max(asks.max);
                column.fixed |= asks.fixed;
                column.percent = [column.percent, asks.percent].into_iter().flatten().reduce(f32::max);
                continue;
            }
            let inner = h_space * (span.len() - 1) as f32;
            let (mins, maxes) = (distribute(span, asks.min - inner), distribute(span, asks.max - inner));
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
                .map_or(0.0, |h| content_from_specified(h, c.style.box_sizing, edges));
            let h = self.cell_height(cell, w, false).max(own) + edges;
            let r = c.row_start;
            let by_baseline =
                !matches!(c.style.vertical_align, VerticalAlign::Top | VerticalAlign::Middle | VerticalAlign::Bottom);
            if by_baseline {
                let above = self.cell_height(cell, w, true).min(h);
                ascent[r] = ascent[r].max(above);
                if c.row_end == r + 1 {
                    descent[r] = descent[r].max(h - above);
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
        spanning.sort_by_key(|(c, _)| c.row_end - c.row_start);
        for (c, h) in spanning {
            let span = c.row_start..c.row_end;
            let extra = h - span_extent(&row_h, c.row_start, c.row_end, v_space);
            grow_rows(&mut row_h[span.clone()], &rows[span], extra);
        }
        (row_h, ascent)
    }

    /// The height of a cell's content at the content width `w`, or its first
    /// baseline from the top of its border box.
    fn cell_height(&self, cell: &LayoutBox, w: f32, baseline: bool) -> f32 {
        let kind = if baseline { MeasureKind::TableCellBaseline } else { MeasureKind::TableCellHeight };
        self.cache.measure(MeasureKey::of(cell, kind, w), || {
            let mut probe = LayoutBox { auto_height: true, ..cell.fresh() };
            self.layout_cell(&mut probe, w, None);
            if baseline {
                let style = style_of(self.styled, cell);
                first_baseline(&probe, &style, self.doc, self.styled, self.m)
            } else {
                // A scroll container as high as a part of the cell needs nothing.
                let scrolls = |c: &&LayoutBox| {
                    let s = style_of(self.styled, c);
                    matches!(s.height, Length::Percent(_))
                        && c.overflow(self.styled).scrolls()
                };
                let scrolled = probe.children.iter().filter(scrolls).map(|c| c.dimensions.margin_box().height);
                (probe.dimensions.content.height - scrolled.sum::<f32>()).max(0.0)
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
    let px = |l: &Length| resolve_or_zero(l, 0.0);
    px(&s.padding_left) + px(&s.padding_right) + s.border_left_width + s.border_right_width
}

fn v_edges(s: &ComputedStyle) -> f32 {
    let px = |l: &Length| resolve_or_zero(l, 0.0);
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

/// The rows of a table in the order they are laid out: the first header group
/// before the others, the first footer group after them.
fn collect_rows(children: &[LayoutBox], styled: &StyledTree, doc: &Document) -> Vec<Row> {
    let display = |b: &LayoutBox| {
        let s = style_of(styled, b);
        is_normal_flow(&s).then_some(s.display)
    };
    let first = |d| children.iter().position(|c| display(c) == Some(d));
    let (head, foot) = (first(Display::TableHeaderGroup), first(Display::TableFooterGroup));
    let between = (0..children.len()).filter(|i| Some(*i) != head && Some(*i) != foot);
    let mut rows = Vec::new();
    for i in head.into_iter().chain(between).chain(foot) {
        match display(&children[i]) {
            Some(Display::TableRow) => rows.push(row_of(&children[i], RowPath { group: None, row: i }, styled, doc)),
            Some(d) if d.is_row_group() => {
                for (row, rb) in children[i].children.iter().enumerate() {
                    if display(rb) == Some(Display::TableRow) {
                        rows.push(row_of(rb, RowPath { group: Some(i), row }, styled, doc));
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
    let height = style_of(styled, row).height.clone();
    let has = |h: &Length| !matches!(h, Length::Auto);
    let sized = has(&height) || cells.iter().any(|(_, s, _, rows)| *rows == 1 && has(&s.height));
    Row { path, height, sized, cells }
}

/// Place cells into an occupancy grid, row by row left-to-right, honouring
/// colspan/rowspan (§3.2); a cell does not leave its row group. Returns the
/// cells and the number of columns. E207-M5: `rtl`: the first column is the last one from
/// the left, as which all else counts them.
fn place_cells(rows: &[Row], rtl: bool) -> (Vec<Cell>, usize) {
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
                style: style.clone(),
            });
            col = col_end;
        }
    }
    let cols = taken.len();
    for c in placed.iter_mut().filter(|_| rtl) {
        (c.col_start, c.col_end) = (cols - c.col_end, cols - c.col_start);
    }
    (placed, cols)
}

/// Start of each track after the spacing before it.
fn offsets(sizes: &[f32], space: f32) -> Vec<f32> {
    let mut at = space;
    let start = |size: &f32| {
        let start = at;
        at += size + space;
        start
    };
    sizes.iter().map(start).collect()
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
    let weights: [&dyn Fn(&Column) -> f32; 4] = [
        &|c| if c.percent.is_none() && !c.fixed { c.max } else { 0.0 },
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
/// share what the others leave of `width`.
fn fixed_widths(columns: &mut [Column], width: f32) -> Vec<f32> {
    let open = columns.iter().filter(|c| !c.fixed && c.percent.is_none()).count();
    if open == 0 {
        return distribute(columns, width);
    }
    let size = |c: &Column| c.percent.map_or(0.0, |p| p / 100.0 * width) + c.max;
    let used: f32 = columns.iter().map(size).sum();
    let share = (width - used).max(0.0) / open as f32;
    columns.iter().map(|c| if c.fixed || c.percent.is_some() { size(c) } else { share }).collect()
}

/// E108-M7: of `extra` height, give the rows what their percentages of `table`
/// ask for; returns what is left.
fn grow_percent_rows(row_h: &mut [f32], rows: &[Row], cells: &[Cell], table: f32, extra: f32) -> f32 {
    if extra <= 0.0 {
        return 0.0;
    }
    let mut want: Vec<f32> = rows.iter().map(|r| percent_of(&r.height)).collect();
    for c in cells.iter().filter(|c| c.row_end == c.row_start + 1) {
        want[c.row_start] = want[c.row_start].max(percent_of(&c.style.height));
    }
    for (want, h) in want.iter_mut().zip(&*row_h) {
        *want = (*want / 100.0 * table - h).max(0.0);
    }
    let sum: f32 = want.iter().sum();
    if sum <= 0.0 {
        return extra;
    }
    let given = extra.min(sum);
    row_h.iter_mut().zip(want).for_each(|(h, want)| *h += want * given / sum);
    extra - given
}

fn percent_of(l: &Length) -> f32 {
    if let Length::Percent(p) = l { *p } else { 0.0 }
}

/// Give the rows `extra` height (CSS 2.1 §17.5.3): those without a height of
/// their own (all if none) in proportion to what they have, or equally when
/// they are all empty.
fn grow_rows(row_h: &mut [f32], rows: &[Row], extra: f32) {
    if extra <= 0.0 || rows.is_empty() {
        return;
    }
    let any_auto = rows.iter().any(|r| !r.sized);
    let grows = |r: usize| !any_auto || !rows[r].sized;
    let of = |r: usize, h: f32| if grows(r) { h } else { 0.0 };
    let sum: f32 = row_h.iter().enumerate().map(|(r, h)| of(r, *h)).sum();
    let count = (0..rows.len()).filter(|r| grows(*r)).count() as f32;
    for (_, h) in row_h.iter_mut().enumerate().filter(|(r, _)| grows(*r)) {
        *h += if sum > 0.0 { extra * *h / sum } else { extra / count };
    }
}

/// E40-M3: the columns of the table in document order, a `span` repeated: the
/// child of the table and the column in it, if it is a group with columns.
fn col_nodes(table: NodeId, styled: &StyledTree, doc: &Document) -> Vec<(NodeId, Option<NodeId>)> {
    let span = |n: NodeId| {
        let span = doc.get_attribute(n, "span").and_then(|s| s.trim().parse().ok());
        span.unwrap_or(1_usize).clamp(1, 1000)
    };
    let display = |n: NodeId| styled.get(n).map(|s| s.display);
    let is_col = |n: &NodeId| display(*n) == Some(Display::TableColumn);
    let mut out = Vec::new();
    for child in doc.children(table) {
        let cols: Vec<NodeId> = match display(child) {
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

/// The widths of those; a column falls back to its group's.
fn col_widths(table: NodeId, styled: &StyledTree, doc: &Document) -> Vec<Length> {
    let width = |n: NodeId| styled.get(n).map(|s| s.width.clone()).filter(|w| *w != Length::Auto);
    let of = |(group, col): (NodeId, Option<NodeId>)| col.and_then(width).or_else(|| width(group));
    col_nodes(table, styled, doc).into_iter().map(|c| of(c).unwrap_or(Length::Auto)).collect()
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

/// E108-M7: resolve the collapsed borders of the table `b` (§17.6.2): each of
/// its cells and the table itself get half of those at their edges
/// (`LayoutBox::borders`), and the table the lines to paint.
pub(crate) fn collapse_borders(b: &mut LayoutBox, style: &ComputedStyle, styled: &StyledTree, doc: &Document) -> EdgeSizes {
    let rows = collect_rows_uncollapsed(b, styled, doc);
    let rtl = style.direction == Direction::Rtl;
    let (cells, cols) = place_cells(&rows, rtl);
    let n = rows.len();
    // The edges above row `r` (below the last one) and before column `c`.
    let mut above: Vec<Vec<Edge>> = vec![vec![None; cols]; n + 1];
    let mut before: Vec<Vec<Edge>> = vec![vec![None; cols + 1]; n];
    let rank = |s: BorderStyle| match s {
        BorderStyle::None | BorderStyle::Hidden => 0,
        BorderStyle::Inset => 1,
        BorderStyle::Groove => 2,
        BorderStyle::Outset => 3,
        BorderStyle::Ridge => 4,
        BorderStyle::Dotted => 5,
        BorderStyle::Dashed => 6,
        BorderStyle::Solid => 7,
        BorderStyle::Double => 8,
    };
    let offer = |edge: &mut Edge, s: &ComputedStyle, side: usize| {
        let seen = s.visibility == Visibility::Visible;
        let width = [s.border_top_width, s.border_right_width, s.border_bottom_width, s.border_left_width][side];
        let style = s.border_style[side];
        let better = match edge {
            Some((_, BorderStyle::Hidden, _)) => false,
            _ if style == BorderStyle::Hidden => true,
            Some((w, b, _)) => width > *w || width == *w && rank(style) > rank(*b),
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
        let columns = col_nodes(b.style.node(), styled, doc);
        for of in [|c: &(NodeId, Option<NodeId>)| c.1, |c: &(NodeId, Option<NodeId>)| Some(c.0)] {
            let mut from = 0;
            for span in columns.chunk_by(|a, b| of(a).is_some() && of(a) == of(b)) {
                let to = (from + span.len()).min(cols);
                if let Some(s) = of(&span[0]).and_then(|n| styled.get(n)).filter(|_| from < to) {
                    around(s, (0, n), if rtl { (cols - to, cols - from) } else { (from, to) });
                }
                from = to;
            }
        }
        around(style, (0, n), (0, cols));
    }
    for e in above.iter_mut().chain(&mut before).flatten() {
        e.take_if(|e| e.1 == BorderStyle::Hidden);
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
    for l in lines {
        l.rect = if l.vertical {
            Rect { x: x(l.line) - l.width / 2.0, y: y(l.from), width: l.width, height: y(l.to) - y(l.from) }
        } else {
            let (from, to) = (x(l.from) - crossing(l.from, l.line), x(l.to) + crossing(l.to, l.line));
            Rect { x: from, y: y(l.line) - l.width / 2.0, width: to - from, height: l.width }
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
        let html = "<html><body><table>\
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
        let html = "<table><tr><td id=td style='height:120px'><div id=c style='height:100%'>\
                    </div></td></tr></table>";
        assert_eq!(content(html, "c").height, 120.0);
        assert_eq!(content(html, "td").height, 120.0);
        // A row height: the child fills the cell's content box (row minus padding).
        let html = "<table><tr style='height:120px'><td id=td style='padding:5px'>\
                    <div id=c style='height:100%'></div></td></tr></table>";
        assert_eq!(content(html, "c").height, 110.0);
        // An auto cell in an auto row: the percentage is auto.
        let html = "<table><tr><td id=td><div id=c style='height:100%'>x</div></td></tr></table>";
        assert_eq!(content(html, "c").height, content(html, "td").height);
    }

    // E108-M7
    #[test]
    fn a_cell_of_all_the_height_leaves_room_for_the_other_rows() {
        let html = "<table id=t style='height:100px;border-spacing:0'>\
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
