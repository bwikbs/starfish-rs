//! Flex layout (E2-M3): a parallel layout mode dispatched from `layout_block`
//! when a box's `display` is `flex` / `inline-flex`. See `docs/design/E2-M3.md`.
//!
//! The container's width/position is already resolved by `layout_block` before
//! `layout_flex` is called; this module lays out the in-flow children (flex
//! items) along a main axis with grow/shrink + cross-axis alignment, positions
//! them with absolute coordinates via `translate_box`, and returns the
//! container's content-box height.

use std::borrow::Cow;

use starfish_dom::Document;
use starfish_style::{
    AlignItems, AlignSelf, ComputedStyle, ContentSize, FlexWrap, JustifyContent, Length, Overflow, StyledTree,
};

use crate::block::{
    clamp_size, content_from_specified, content_sizes, layout_block, layout_block_at_used_width,
    layout_block_sized, resolve, resolve_or_zero, specified_content_height,
};
use crate::boxtree::{is_normal_flow, style_of, BoxStyleRef, LayoutBox};
use crate::cache::{LayoutCache, MeasureKey, MeasureKind};
use crate::dimensions::{Dimensions, Rect};
use crate::float::FloatContext;
use crate::inline::translate_box;
use crate::intrinsic::{content_widths, ContentWidths};
use crate::measure::{ImageSource, TextMeasurer};

/// Logical-axis helper. `row == true` means the main axis is horizontal.
#[derive(Clone, Copy)]
struct Axis {
    row: bool,
}

impl Axis {
    /// Outer (margin-box) main size of a laid-out box.
    fn outer_main(&self, d: &Dimensions) -> f32 {
        if self.row {
            d.margin_box().width
        } else {
            d.margin_box().height
        }
    }
    /// Outer (margin-box) cross size of a laid-out box.
    fn outer_cross(&self, d: &Dimensions) -> f32 {
        if self.row {
            d.margin_box().height
        } else {
            d.margin_box().width
        }
    }
}

/// Per-item working state.
struct FlexItem<'a> {
    /// Index into the container's `children` Vec.
    idx: usize,
    style: Cow<'a, ComputedStyle>, // E96-M6: borrowed, not cloned
    grow: f32,
    shrink: f32,
    /// Flex base (content) main size.
    base_main: f32,
    /// E89-M3: automatic minimum (content) main size (Flexbox §4.5); 0 when
    /// the main min size is explicit, `overflow != visible`, or the container
    /// is a definite-height column (E90-M2).
    auto_min: f32,
    /// Resolved (content) main size after grow/shrink.
    used_main: f32,
    align: AlignItems,
    /// True iff the item's cross-size property is auto (eligible for stretch).
    cross_auto: bool,
    /// Outer cross size after the item is laid out at its used main size.
    outer_cross: f32,
}

/// One flex line: indices into the `items` Vec.
struct FlexLine {
    items: Vec<usize>,
}

/// Lay out a flex container's in-flow children. Returns the container's
/// content-box height (cross extent for row, main extent for column).
#[allow(clippy::too_many_arguments)]
pub(crate) fn layout_flex(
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
    let dir = self_style.flex_direction;
    let axis = Axis { row: dir.is_row() };

    // gap *between items along main* / *between lines along cross*.
    let cbw = containing.content.width;
    let row_gap = resolve_or_zero(&self_style.row_gap, cbw);
    let col_gap = resolve_or_zero(&self_style.column_gap, cbw);
    let main_gap = if axis.row { col_gap } else { row_gap };
    let cross_gap = if axis.row { row_gap } else { col_gap };

    // Container content-box origin + definite main/cross size.
    let content_x = b.dimensions.content.x;
    let content_y = b.dimensions.content.y;
    let content_w = b.dimensions.content.width; // definite (block width algo)
                                                // Definite container height, if any (explicit `height`).
    // E95-M4: `def_h` (this container's flexed / stretched size as a flex
    // item, Flexbox §9.8) is definite too, so nested flex app shells resolve.
    let explicit_h = def_h.or_else(|| specified_content_height(b, self_style));

    let (main_size, cross_size_def): (f32, Option<f32>) = if axis.row {
        (content_w, explicit_h)
    } else {
        // Column: main is vertical (height if explicit, else content-driven),
        // cross is the content width (definite).
        (explicit_h.unwrap_or(0.0), Some(content_w))
    };
    let main_definite = axis.row || explicit_h.is_some();

    // --- Collect flex items (skip out-of-flow children). ---
    let mut items: Vec<FlexItem> = Vec::new();
    let children = std::mem::take(&mut b.children);
    let mut children = children;
    // E107-M2: lay out and paint in order-modified document order (Flexbox
    // §5.4): a stable sort by `order`; `b.children` keeps it, so paint follows.
    let keys: Vec<i32> = children.iter().map(|c| order_key(styled, c)).collect();
    if keys.iter().any(|&k| k != 0) {
        let mut keyed: Vec<(i32, LayoutBox)> = keys.into_iter().zip(children).collect();
        keyed.sort_by_key(|(k, _)| *k);
        children = keyed.into_iter().map(|(_, c)| c).collect();
    }
    for (idx, child) in children.iter_mut().enumerate() {
        let cstyle = style_of(styled, child);
        let cstyle = content_sizes(child, cstyle, content_w, styled, doc, m, images, cache);
        if !is_normal_flow(&cstyle) {
            continue; // float/abs/fixed are not flex items (M3 §6).
        }
        // E89-M3: resolve flex base main size and (for row items) automatic
        // minimum size (Flexbox §4.5).
        let pb = main_bp(&cstyle, &axis, content_w);
        // E90-M2: against an indefinite main size (auto-height column) only a
        // `px` basis / height is definite; a percentage one acts as `auto` /
        // `content` (Flexbox §9.2.3) instead of resolving against 0.
        let main_len = |l: &Length| {
            if main_definite || matches!(l, Length::Px(_)) {
                resolve(l, main_size)
            } else {
                None
            }
        };
        let definite_basis = if !matches!(cstyle.flex_basis, Length::Auto) {
            main_len(&cstyle.flex_basis)
                .map(|v| content_from_specified(v.max(0.0), cstyle.box_sizing, pb))
        } else {
            None
        };
        // E108-M4: a content size as the basis, whatever the width.
        let basis_size = match cstyle.flex_basis {
            Length::Content(k) => Some(k),
            _ => None,
        };
        let definite_main = main_len(if axis.row {
            &cstyle.width
        } else {
            &cstyle.height
        })
        .map(|v| content_from_specified(v.max(0.0), cstyle.box_sizing, pb));
        let needs_auto_min = cstyle.overflow == Overflow::Visible
            && if axis.row {
                matches!(cstyle.min_width, Length::Auto)
            } else {
                // E90-M2: column automatic minimum height (so `flex: 1`, whose
                // basis is `0px` here, keeps its content height).
                // shortcut: auto-height columns and auto-height items only (the
                // measured block height would include a set `height`); a
                // definite-height column still shrinks items below their
                // content. Upgrade when a measure that ignores `height` exists.
                !main_definite
                    && matches!(cstyle.min_height, Length::Auto)
                    && definite_main.is_none()
            };
        let row_cw = if axis.row
            && (definite_basis.is_none() && (definite_main.is_none() || basis_size.is_some())
                || needs_auto_min)
        {
            Some(item_content_widths(
                child, content_w, styled, doc, m, images, cache,
            ))
        } else {
            None
        };

        // Flex base size along the main axis.
        let base_main = if let Some(v) = definite_basis {
            v
        } else if let Some(v) = definite_main.filter(|_| basis_size.is_none()) {
            v
        } else if let Some(cw) = row_cw {
            // E89-M3: row `flex-basis: auto` with no definite width → max-content.
            match basis_size {
                Some(ContentSize::Min) => cw.min,
                Some(ContentSize::Fit) => cw.fit(main_size - pb),
                _ => cw.max,
            }
        } else {
            flex_base_main_column(child, content_w, styled, doc, m, images, cache)
        };

        // E89-M3: automatic minimum size (Flexbox §4.5): min-content width
        // (E90-M2: column: content height) capped by the definite main size
        // (if set) and the main max size (if set).
        let auto_min = if needs_auto_min {
            let mut mn = match row_cw {
                Some(cw) => cw.min,
                None if definite_basis.is_none() => base_main,
                None => flex_base_main_column(child, content_w, styled, doc, m, images, cache),
            };
            if let Some(spec) = definite_main {
                mn = mn.min(spec);
            }
            if let Some(mx) = main_len(if axis.row {
                &cstyle.max_width
            } else {
                &cstyle.max_height
            }) {
                mn = mn.min(content_from_specified(mx.max(0.0), cstyle.box_sizing, pb));
            }
            mn
        } else {
            0.0
        };

        let cross_auto = if axis.row {
            matches!(cstyle.height, Length::Auto)
        } else {
            matches!(cstyle.width, Length::Auto)
        };
        let align = match cstyle.align_self {
            // E95-M4: `normal` is `stretch` in flex.
            AlignSelf::Auto if self_style.align_items == AlignItems::Normal => AlignItems::Stretch,
            AlignSelf::Auto => self_style.align_items,
            AlignSelf::Normal | AlignSelf::Stretch => AlignItems::Stretch,
            AlignSelf::FlexStart => AlignItems::FlexStart,
            AlignSelf::FlexEnd => AlignItems::FlexEnd,
            AlignSelf::Center => AlignItems::Center,
            AlignSelf::Baseline => AlignItems::Baseline,
        };
        items.push(FlexItem {
            idx,
            grow: cstyle.flex_grow,
            shrink: cstyle.flex_shrink,
            base_main,
            auto_min,
            used_main: base_main,
            align,
            cross_auto,
            outer_cross: 0.0,
            style: cstyle,
        });
    }

    // Outer main size of an item = content main + main bpm + main margins.
    let item_outer_main =
        |it: &FlexItem| it.used_main + main_bpm_margin(&it.style, &axis, content_w);
    let item_base_outer =
        |it: &FlexItem| it.base_main + main_bpm_margin(&it.style, &axis, content_w);

    // --- Collect items into lines. ---
    let lines = collect_lines(
        &items,
        self_style.flex_wrap,
        main_size,
        main_definite,
        main_gap,
        &item_base_outer,
    );

    // min/max clamp on the item's main-axis used size (E13-M1). Single-pass: the
    // clamped value is not redistributed back into the line's free space
    // (documented limitation). Guard so default items are unchanged: only items
    // with a non-Auto main-axis min/max are touched. Basis (cbw) for the main
    // axis is the container content width for row, container main size for column.
    let main_basis = if axis.row { content_w } else { main_size };
    let clamp_main = |it: &FlexItem, v: f32| {
        let (min, max) = if axis.row {
            (&it.style.min_width, &it.style.max_width)
        } else {
            (&it.style.min_height, &it.style.max_height)
        };
        let mut v = v;
        if !matches!(min, Length::Auto) || !matches!(max, Length::Auto) {
            let pb = main_bp(&it.style, &axis, content_w);
            v = clamp_size(v, min, max, main_basis, it.style.box_sizing, pb);
        }
        // E89-M3: automatic minimum size floor (Flexbox §4.5) even when a line
        // did not shrink (e.g. `flex-basis: 0` with `flex-grow: 0`).
        if it.auto_min > 0.0 {
            v = v.max(it.auto_min);
        }
        v
    };

    // E90-M2: an auto-height column's used main size is the sum of its items'
    // hypothetical outer main sizes clamped by its own `min-height` /
    // `max-height` (Flexbox §9.2 step 4, §9.3); when the clamp bites, flexible
    // lengths and justify-content resolve against it (so `min-height: 100vh`
    // is shared out by `flex-grow`). Percentages are ignored, as in
    // `calculate_block_height`.
    // shortcut: line breaking still treats this size as indefinite (one line),
    // upgrade when a wrapping column with `max-height` is needed.
    let clamped_main = if main_definite
        || (matches!(self_style.min_height, Length::Auto)
            && matches!(self_style.max_height, Length::Auto))
    {
        None
    } else {
        let gaps = main_gap * (items.len().saturating_sub(1) as f32);
        let hyp: f32 = items
            .iter()
            .map(|it| clamp_main(it, it.base_main) + main_bpm_margin(&it.style, &axis, content_w))
            .sum::<f32>()
            + gaps;
        let px = |l: &Length| match l {
            Length::Percent(_) => Length::Auto,
            l => l.clone(),
        };
        let d = &b.dimensions;
        let pb_v = d.padding.top + d.padding.bottom + d.border.top + d.border.bottom;
        let used = clamp_size(
            hyp,
            &px(&self_style.min_height),
            &px(&self_style.max_height),
            0.0,
            self_style.box_sizing,
            pb_v,
        );
        (used != hyp).then_some(used)
    };
    let flex_main = clamped_main.unwrap_or(main_size);
    let flex_main_definite = main_definite || clamped_main.is_some();

    // --- Resolve flexible lengths per line. ---
    for line in &lines {
        let n = line.items.len();
        if n == 0 {
            continue;
        }
        let gaps = main_gap * (n.saturating_sub(1) as f32);
        let content_main: f32 = line.items.iter().map(|&i| item_base_outer(&items[i])).sum();
        // For an auto-height column container, the main size grows to fit; no
        // grow/shrink free space to distribute.
        let inner_main = if flex_main_definite {
            flex_main
        } else {
            content_main + gaps
        };
        let free = inner_main - gaps - content_main;
        resolve_flex_line(&mut items, line, free, main_gap);
    }

    for it in &mut items {
        it.used_main = clamp_main(it, it.used_main);
    }

    // --- Lay out each item at its used main size; read cross size. ---
    let col_main_def = |it: &FlexItem| (!axis.row && main_definite).then_some(it.used_main);
    for it in &mut items {
        let child = &mut children[it.idx];
        // E92-M2: an item stretched in a single-line container with a definite
        // cross size is definite for its children (Flexbox §9.8 rule 1).
        let stretch_h = explicit_h
            .filter(|_| {
                axis.row
                    && it.align == AlignItems::Stretch
                    && it.cross_auto
                    && self_style.flex_wrap == FlexWrap::Nowrap
            })
            .map(|h| (h - cross_bpm_margin(&it.style, &axis, content_w)).max(0.0));
        // E94-M6: in a definite-height column the post-flexing main size is
        // definite (Flexbox §9.8 rule 2).
        let def_h = stretch_h.or(col_main_def(it));
        layout_item(
            child,
            &it.style,
            &axis,
            content_w,
            it.used_main,
            def_h,
            styled,
            doc,
            m,
            images,
            cache,
        );
        it.outer_cross = axis.outer_cross(&child.dimensions);
    }

    // --- Line cross sizes. ---
    let mut line_cross: Vec<f32> = Vec::with_capacity(lines.len());
    for line in &lines {
        let c = line
            .items
            .iter()
            .map(|&i| items[i].outer_cross)
            .fold(0.0_f32, f32::max);
        line_cross.push(c);
    }
    // Container cross size: explicit (single line fills it) else sum of lines.
    let total_lines_cross: f32 =
        line_cross.iter().sum::<f32>() + cross_gap * (lines.len().saturating_sub(1) as f32);
    let container_cross = cross_size_def.unwrap_or(total_lines_cross);
    // A single definite-cross line stretches to the container cross size.
    if lines.len() == 1 {
        if let Some(cd) = cross_size_def {
            line_cross[0] = line_cross[0].max(cd);
        }
    }

    // --- Stretch items whose align is stretch and cross size is auto. ---
    for (li, line) in lines.iter().enumerate() {
        let lc = line_cross[li];
        for &i in &line.items {
            let it = &mut items[i];
            if it.align == AlignItems::Stretch && it.cross_auto {
                let child = &mut children[it.idx];
                stretch_item(
                    child,
                    &it.style,
                    &axis,
                    content_w,
                    it.used_main,
                    lc,
                    col_main_def(it),
                    styled,
                    doc,
                    m,
                    images,
                    cache,
                );
                it.outer_cross = axis.outer_cross(&child.dimensions);
            }
        }
    }

    // --- Position items: justify-content (main) + align (cross). ---
    let main_origin = if axis.row { content_x } else { content_y };
    let cross_origin = if axis.row { content_y } else { content_x };
    let mut line_cross_start = cross_origin;
    for (li, line) in lines.iter().enumerate() {
        let lc = line_cross[li];
        position_line(
            &mut children,
            &items,
            line,
            &axis,
            self_style.justify_content,
            dir.is_reverse(),
            main_origin,
            flex_main,
            flex_main_definite,
            main_gap,
            line_cross_start,
            lc,
        );
        line_cross_start += lc + cross_gap;
    }

    b.children = children;

    // Container content height (§3.9).
    if axis.row {
        container_cross
    } else {
        // Column: height = main extent = max line used main + gaps.
        let mut max_main = 0.0_f32;
        for line in &lines {
            let n = line.items.len();
            let gaps = main_gap * (n.saturating_sub(1) as f32);
            let sum: f32 = line.items.iter().map(|&i| item_outer_main(&items[i])).sum();
            max_main = max_main.max(sum + gaps);
        }
        explicit_h.or(clamped_main).unwrap_or(max_main)
    }
}

/// E107-M2: a flex container child's `order`. Anonymous items have the initial
/// 0; out-of-flow children paint as `order: 0` too (Flexbox §5.4).
fn order_key(styled: &StyledTree, child: &LayoutBox) -> i32 {
    if matches!(child.style, BoxStyleRef::Anonymous(_)) {
        return 0;
    }
    let s = style_of(styled, child);
    if !is_normal_flow(&s) {
        return 0;
    }
    s.order
}

/// Main-axis border+padding+margins of an item (added to its content main size
/// to get the outer/margin-box main size).
fn main_bpm_margin(s: &ComputedStyle, axis: &Axis, cbw: f32) -> f32 {
    if axis.row {
        s.border_left_width
            + s.border_right_width
            + resolve_or_zero(&s.padding_left, cbw)
            + resolve_or_zero(&s.padding_right, cbw)
            + resolve_or_zero(&s.margin_left, cbw)
            + resolve_or_zero(&s.margin_right, cbw)
    } else {
        s.border_top_width
            + s.border_bottom_width
            + resolve_or_zero(&s.padding_top, cbw)
            + resolve_or_zero(&s.padding_bottom, cbw)
            + resolve_or_zero(&s.margin_top, cbw)
            + resolve_or_zero(&s.margin_bottom, cbw)
    }
}

/// Main-axis border+padding (no margin) of an item — the `pb` for box-sizing on
/// the main axis (E13-M1).
fn main_bp(s: &ComputedStyle, axis: &Axis, cbw: f32) -> f32 {
    if axis.row {
        s.border_left_width
            + s.border_right_width
            + resolve_or_zero(&s.padding_left, cbw)
            + resolve_or_zero(&s.padding_right, cbw)
    } else {
        s.border_top_width
            + s.border_bottom_width
            + resolve_or_zero(&s.padding_top, cbw)
            + resolve_or_zero(&s.padding_bottom, cbw)
    }
}

/// E89-M3: intrinsic content widths (min, max) of a row flex item.
/// Uses `intrinsic::content_widths`, with a local workaround for replaced
/// boxes (`replaced_block`), which have no children so `content_widths` would
/// return 0.
#[allow(clippy::too_many_arguments)]
pub(crate) fn item_content_widths(
    child: &mut LayoutBox,
    cbw: f32,
    styled: &StyledTree,
    doc: &Document,
    m: &dyn TextMeasurer,
    images: &dyn ImageSource,
    cache: &LayoutCache,
) -> ContentWidths {
    if child.replaced_block {
        let cb = Dimensions {
            content: Rect {
                x: 0.0,
                y: 0.0,
                width: cbw,
                height: 0.0,
            },
            ..Dimensions::default()
        };
        let mut floats = FloatContext::default();
        layout_block(child, cb, styled, doc, m, images, &mut floats, cache);
        let w = child.dimensions.content.width;
        return ContentWidths { min: w, max: w };
    }
    if child.children.is_empty() {
        return ContentWidths { min: 0.0, max: 0.0 };
    }
    // E96-M6: `content_widths` probes its own lazy clone (E89-M7), only on a
    // cache miss, so `child` is never left laid out at a probe width.
    content_widths(child, styled, doc, m, images, cache)
}

/// Column flex base (content) main size when neither `flex-basis` nor `height`
/// is definite: lay the item out at the container width and read its content
/// height (memoized per `(node, FlexBaseMain, cbw)`, E12-M1).
#[allow(clippy::too_many_arguments)]
fn flex_base_main_column(
    child: &mut LayoutBox,
    cbw: f32,
    styled: &StyledTree,
    doc: &Document,
    m: &dyn TextMeasurer,
    images: &dyn ImageSource,
    cache: &LayoutCache,
) -> f32 {
    let key = MeasureKey::of(child, MeasureKind::FlexBaseMain, cbw);
    let compute = || {
        let child = &mut child.fresh();
        let cb = Dimensions {
            content: Rect {
                x: 0.0,
                y: 0.0,
                width: cbw,
                height: 0.0,
            },
            ..Dimensions::default()
        };
        let mut floats = FloatContext::default();
        layout_block(child, cb, styled, doc, m, images, &mut floats, cache);
        child.dimensions.content.height
    };
    cache.measure(key, compute)
}

/// Greedy line collection (§3.4).
fn collect_lines(
    items: &[FlexItem],
    wrap: FlexWrap,
    main_size: f32,
    main_definite: bool,
    main_gap: f32,
    item_base_outer: &dyn Fn(&FlexItem) -> f32,
) -> Vec<FlexLine> {
    if wrap == FlexWrap::Nowrap || !main_definite {
        // Single line with all items.
        return vec![FlexLine {
            items: (0..items.len()).collect(),
        }];
    }
    let mut lines: Vec<FlexLine> = Vec::new();
    let mut cur: Vec<usize> = Vec::new();
    let mut used = 0.0_f32;
    for (i, it) in items.iter().enumerate() {
        let w = item_base_outer(it);
        let gap = if cur.is_empty() { 0.0 } else { main_gap };
        if !cur.is_empty() && used + gap + w > main_size {
            lines.push(FlexLine {
                items: std::mem::take(&mut cur),
            });
            used = 0.0;
        }
        let gap = if cur.is_empty() { 0.0 } else { main_gap };
        used += gap + w;
        cur.push(i);
    }
    if !cur.is_empty() {
        lines.push(FlexLine { items: cur });
    }
    if lines.is_empty() {
        lines.push(FlexLine { items: Vec::new() });
    }
    lines
}

/// Distribute `free` main space across a line's items by grow (free>0) or scaled
/// shrink (free<0). Single pass, results clamped to >= 0 (§3.5).
fn resolve_flex_line(items: &mut [FlexItem], line: &FlexLine, free: f32, _main_gap: f32) {
    if line.items.is_empty() {
        return;
    }
    if free > 0.0 {
        let sum_grow: f32 = line.items.iter().map(|&i| items[i].grow).sum();
        if sum_grow > 0.0 {
            for &i in &line.items {
                let g = items[i].grow;
                items[i].used_main = items[i].base_main + free * (g / sum_grow);
            }
        }
    } else if free < 0.0 {
        // E89-M3: freeze items that hit their automatic minimum size (Flexbox
        // §9.7) and redistribute remaining deficit across unfrozen items.
        // shortcut: explicit min-width/max-width clamping is still single-pass
        // after this loop (E13-M1); fold explicit min/max into the freeze loop
        // if multi-item explicit min-width redistribution is needed.
        let mut frozen = vec![false; line.items.len()];
        let mut rem_free = free;
        loop {
            let sum_w: f32 = line
                .items
                .iter()
                .enumerate()
                .filter(|&(k, _)| !frozen[k])
                .map(|(_, &i)| items[i].shrink * items[i].base_main)
                .sum();
            if sum_w <= 0.0 || rem_free >= 0.0 {
                break;
            }
            let pass_free = rem_free;
            let mut any_frozen = false;
            for (k, &i) in line.items.iter().enumerate() {
                if frozen[k] {
                    continue;
                }
                let w = items[i].shrink * items[i].base_main;
                let delta = pass_free * (w / sum_w);
                let target = items[i].base_main + delta;
                if target < items[i].auto_min {
                    let clamped = items[i].auto_min;
                    let actual_delta = (clamped - items[i].base_main).min(0.0);
                    items[i].used_main = clamped;
                    rem_free -= actual_delta;
                    frozen[k] = true;
                    any_frozen = true;
                } else {
                    items[i].used_main = target;
                }
            }
            if !any_frozen {
                break;
            }
        }
    }
}

/// Lay out an item at its resolved main size, re-pinning margins tight (§3.6).
#[allow(clippy::too_many_arguments)]
fn layout_item(
    child: &mut LayoutBox,
    s: &ComputedStyle,
    axis: &Axis,
    cbw: f32,
    used_main: f32,
    def_h: Option<f32>,
    styled: &StyledTree,
    doc: &Document,
    m: &dyn TextMeasurer,
    images: &dyn ImageSource,
    cache: &LayoutCache,
) {
    if axis.row {
        // E91-M2: lay the item out at its used main size against the container
        // (its own percentages resolve against `cbw`, its children see `used_main`).
        let cb = Dimensions {
            content: Rect {
                x: 0.0,
                y: 0.0,
                width: cbw,
                height: 0.0,
            },
            ..Dimensions::default()
        };
        let mut floats = FloatContext::default();
        layout_block_at_used_width(
            child,
            cb,
            used_main,
            def_h,
            styled,
            doc,
            m,
            images,
            &mut floats,
            cache,
        );
        // Force the content width to the resolved main size (overrides the block
        // width algorithm's auto-fill / underflow handling) and pin margins.
        child.dimensions.content.width = used_main;
        child.dimensions.margin.left = resolve_or_zero(&s.margin_left, cbw);
        child.dimensions.margin.right = resolve_or_zero(&s.margin_right, cbw);
    } else {
        // Column: lay out at the container content width; force content height to
        // the resolved main size (E94-M6: `def_h`, its children's definite height).
        let cb = Dimensions {
            content: Rect {
                x: 0.0,
                y: 0.0,
                width: cbw,
                height: 0.0,
            },
            ..Dimensions::default()
        };
        let mut floats = FloatContext::default();
        layout_block_sized(
            child,
            cb,
            None,
            None,
            def_h,
            styled,
            doc,
            m,
            images,
            &mut floats,
            cache,
        );
        child.dimensions.content.height = used_main;
        child.dimensions.margin.left = resolve_or_zero(&s.margin_left, cbw);
        child.dimensions.margin.right = resolve_or_zero(&s.margin_right, cbw);
    }
}

/// Cross-axis border + padding + margins of an item.
fn cross_bpm_margin(s: &ComputedStyle, axis: &Axis, cbw: f32) -> f32 {
    if axis.row {
        // cross = vertical
        s.border_top_width
            + s.border_bottom_width
            + resolve_or_zero(&s.padding_top, cbw)
            + resolve_or_zero(&s.padding_bottom, cbw)
            + resolve_or_zero(&s.margin_top, cbw)
            + resolve_or_zero(&s.margin_bottom, cbw)
    } else {
        s.border_left_width
            + s.border_right_width
            + resolve_or_zero(&s.padding_left, cbw)
            + resolve_or_zero(&s.padding_right, cbw)
            + resolve_or_zero(&s.margin_left, cbw)
            + resolve_or_zero(&s.margin_right, cbw)
    }
}

/// Stretch an item's cross size so its outer cross fills the line cross (§3.6.4).
#[allow(clippy::too_many_arguments)]
fn stretch_item(
    child: &mut LayoutBox,
    s: &ComputedStyle,
    axis: &Axis,
    cbw: f32,
    used_main: f32,
    line_cross: f32,
    def_h: Option<f32>,
    styled: &StyledTree,
    doc: &Document,
    m: &dyn TextMeasurer,
    images: &dyn ImageSource,
    cache: &LayoutCache,
) {
    let content_cross = (line_cross - cross_bpm_margin(s, axis, cbw)).max(0.0);
    if axis.row {
        // Vertical stretch: just set the content height (no reflow needed).
        child.dimensions.content.height = content_cross;
    } else {
        // Horizontal stretch: re-run block layout at the new width so the item's
        // inline content reflows (E91-M2: at `content_cross`, percentages
        // against the container).
        let cb = Dimensions {
            content: Rect {
                x: 0.0,
                y: 0.0,
                width: cbw,
                height: 0.0,
            },
            ..Dimensions::default()
        };
        let mut floats = FloatContext::default();
        layout_block_at_used_width(
            child,
            cb,
            content_cross,
            def_h,
            styled,
            doc,
            m,
            images,
            &mut floats,
            cache,
        );
        child.dimensions.content.width = content_cross;
        child.dimensions.content.height = used_main;
        child.dimensions.margin.left = resolve_or_zero(&s.margin_left, cbw);
        child.dimensions.margin.right = resolve_or_zero(&s.margin_right, cbw);
    }
}

/// Place one line's items: justify-content along main, align along cross (§3.7/8).
#[allow(clippy::too_many_arguments)]
fn position_line(
    children: &mut [LayoutBox],
    items: &[FlexItem],
    line: &FlexLine,
    axis: &Axis,
    justify: JustifyContent,
    reverse: bool,
    main_origin: f32,
    main_size: f32,
    main_definite: bool,
    main_gap: f32,
    line_cross_start: f32,
    line_cross: f32,
) {
    let n = line.items.len();
    if n == 0 {
        return;
    }
    let gaps = main_gap * (n.saturating_sub(1) as f32);
    let used_total: f32 = line
        .items
        .iter()
        .map(|&i| axis.outer_main(&children[items[i].idx].dimensions))
        .sum();
    let leftover = if main_definite {
        (main_size - gaps - used_total).max(0.0)
    } else {
        0.0
    };

    // Reverse mirroring is measured against the main extent. For a definite main
    // axis (row width, or explicit column height) that's the container `main_size`.
    // For an indefinite main axis (auto-height column) `main_size` is 0, so mirror
    // against the line's used main content extent instead — otherwise reversed
    // items land at negative coordinates above the container.
    let main_extent = if main_definite {
        main_size
    } else {
        gaps + used_total
    };

    let (lead, between) = justify_offsets(justify, leftover, n);

    // Place items in DOM order. `cursor` is the offset from the *main-start*
    // edge. For reverse directions the main-start edge is the far (right/bottom)
    // edge, so we convert the start-offset to a physical coordinate by mirroring.
    let mut cursor = lead;
    for &i in &line.items {
        let it = &items[i];
        let child = &mut children[it.idx];
        let outer_main = axis.outer_main(&child.dimensions);
        let outer_cross = axis.outer_cross(&child.dimensions);

        let cross_pos = align_cross(it.align, line_cross, outer_cross);

        // Physical main-start coordinate of the item's margin box.
        let main_phys = if reverse {
            main_origin + main_extent - cursor - outer_main
        } else {
            main_origin + cursor
        };

        let (mx, my) = if axis.row {
            (main_phys, line_cross_start + cross_pos)
        } else {
            (line_cross_start + cross_pos, main_phys)
        };
        let cur = child.dimensions.margin_box();
        translate_box(child, mx - cur.x, my - cur.y);

        cursor += outer_main + main_gap + between;
    }
}

/// justify-content → (leading offset, extra spacing between items) (§3.7).
fn justify_offsets(justify: JustifyContent, leftover: f32, n: usize) -> (f32, f32) {
    let nf = n as f32;
    match justify {
        JustifyContent::Normal | JustifyContent::FlexStart => (0.0, 0.0),
        JustifyContent::FlexEnd => (leftover, 0.0),
        JustifyContent::Center => (leftover / 2.0, 0.0),
        JustifyContent::SpaceBetween => {
            if n > 1 {
                (0.0, leftover / (nf - 1.0))
            } else {
                (0.0, 0.0)
            }
        }
        JustifyContent::SpaceAround => {
            let between = leftover / nf;
            (between / 2.0, between)
        }
        JustifyContent::SpaceEvenly => {
            let between = leftover / (nf + 1.0);
            (between, between)
        }
    }
}

/// align-items/self → cross offset of an item within its line (§3.8).
fn align_cross(align: AlignItems, line_cross: f32, item_outer_cross: f32) -> f32 {
    let free = line_cross - item_outer_cross;
    match align {
        // Stretch already filled the item; treat as cross-start.
        AlignItems::Normal | AlignItems::Stretch | AlignItems::FlexStart | AlignItems::Baseline => {
            0.0
        }
        AlignItems::FlexEnd => free,
        AlignItems::Center => free / 2.0,
    }
}

#[cfg(test)]
mod e89_tests {
    use crate::boxtree::{BoxKind, BoxStyleRef, LayoutBox};
    use crate::measure::{NoImages, TextMeasurer};
    use crate::{layout, FontQuery};
    use starfish_css::parse_stylesheet;
    use starfish_dom::{Document, NodeId};
    use starfish_html::parse;
    use starfish_style::style_tree;

    /// 10 px per character.
    struct Fixed;
    impl TextMeasurer for Fixed {
        fn measure(&self, text: &str, _font: &FontQuery) -> f32 {
            text.chars().count() as f32 * 10.0
        }
    }

    fn find_id(doc: &Document, target: &str) -> NodeId {
        let mut stack = vec![doc.root()];
        while let Some(n) = stack.pop() {
            if doc.get_attribute(n, "id") == Some(target) {
                return n;
            }
            stack.extend(doc.children(n));
        }
        panic!("id={target:?} not found");
    }

    fn box_for<'a>(b: &'a LayoutBox, id: NodeId) -> Option<&'a LayoutBox> {
        if b.style == BoxStyleRef::Node(id) && b.kind != BoxKind::LineBox {
            return Some(b);
        }
        b.children.iter().find_map(|c| box_for(c, id))
    }

    fn run(html: &str, css: &str, vw: f32) -> (Document, LayoutBox) {
        let doc = parse(html);
        let styled = style_tree(&doc, &[parse_stylesheet(css)]);
        let root = layout(&doc, &styled, vw, &Fixed, &NoImages);
        (doc, root)
    }

    #[test]
    fn flex_wrap_ul_short_lis_stay_on_one_row_at_text_width() {
        let (doc, root) = run(
            "<html><body><ul id='u' style='display:flex;flex-wrap:wrap'>\
             <li id='a'>one</li><li id='b'>two</li><li id='c'>three</li>\
             </ul></body></html>",
            "body,ul,li{margin:0;padding:0;list-style:none}",
            400.0,
        );
        let a = box_for(&root, find_id(&doc, "a")).unwrap();
        let b = box_for(&root, find_id(&doc, "b")).unwrap();
        let c = box_for(&root, find_id(&doc, "c")).unwrap();
        // Text widths: "one"=30, "two"=30, "three"=50.
        assert_eq!(a.dimensions.content.width, 30.0);
        assert_eq!(b.dimensions.content.width, 30.0);
        assert_eq!(c.dimensions.content.width, 50.0);
        // All on one row (same y) and laid out side by side.
        assert_eq!(a.dimensions.content.y, b.dimensions.content.y);
        assert_eq!(b.dimensions.content.y, c.dimensions.content.y);
        assert_eq!(a.dimensions.content.x, 0.0);
        assert_eq!(b.dimensions.content.x, 30.0);
        assert_eq!(c.dimensions.content.x, 60.0);
    }

    #[test]
    fn justify_space_between_short_items_at_edges_natural_widths() {
        let (doc, root) = run(
            "<html><body><div id='f' style='display:flex;justify-content:space-between;width:300px'>\
             <div id='l'>left</div><div id='r'>right</div>\
             </div></body></html>",
            "body,div{margin:0}",
            400.0,
        );
        let l = box_for(&root, find_id(&doc, "l")).unwrap();
        let r = box_for(&root, find_id(&doc, "r")).unwrap();
        assert_eq!(l.dimensions.content.width, 40.0);
        assert_eq!(r.dimensions.content.width, 50.0);
        assert_eq!(l.dimensions.content.x, 0.0);
        assert_eq!(r.dimensions.content.x, 250.0);
    }

    #[test]
    fn nav_flex_inline_links_blockify_into_two_items() {
        let (doc, root) = run(
            "<html><body><nav id='n' style='display:flex;justify-content:space-between;width:200px'>\
             <a id='a' href='#'>Home</a> <a id='b' href='#'>About</a>\
             </nav></body></html>",
            "body,nav{margin:0}",
            400.0,
        );
        let nav = box_for(&root, find_id(&doc, "n")).unwrap();
        assert_eq!(nav.children.len(), 2);
        let a = box_for(&root, find_id(&doc, "a")).unwrap();
        let b = box_for(&root, find_id(&doc, "b")).unwrap();
        assert_eq!(a.kind, BoxKind::BlockContainer);
        assert_eq!(b.kind, BoxKind::BlockContainer);
        assert_eq!(a.dimensions.content.width, 40.0);
        assert_eq!(b.dimensions.content.width, 50.0);
        assert_eq!(a.dimensions.content.x, 0.0);
        assert_eq!(b.dimensions.content.x, 150.0);
    }

    #[test]
    fn item_never_shrinks_below_longest_word() {
        // Container 100px; item A has "a superlong" (max=110, min=90);
        // item B has "x y z" (max=50, min=10). A must not shrink below 90.
        let (doc, root) = run(
            "<html><body><div id='f' style='display:flex;width:100px'>\
             <div id='a'>a superlong</div><div id='b'>x y z</div>\
             </div></body></html>",
            "body,div{margin:0}",
            400.0,
        );
        let a = box_for(&root, find_id(&doc, "a")).unwrap();
        let b = box_for(&root, find_id(&doc, "b")).unwrap();
        assert_eq!(a.dimensions.content.width, 90.0);
        assert_eq!(b.dimensions.content.width, 10.0);
    }

    #[test]
    fn overflow_hidden_and_min_width_zero_allow_shrinking_below_min_content() {
        let (doc, root) = run(
            "<html><body>\
             <div style='display:flex;width:40px'><div id='oh' style='overflow:hidden'>superlong</div></div>\
             <div style='display:flex;width:40px'><div id='mz' style='min-width:0'>superlong</div></div>\
             </body></html>",
            "body,div{margin:0}",
            400.0,
        );
        let oh = box_for(&root, find_id(&doc, "oh")).unwrap();
        let mz = box_for(&root, find_id(&doc, "mz")).unwrap();
        assert_eq!(oh.dimensions.content.width, 40.0);
        assert_eq!(mz.dimensions.content.width, 40.0);
    }

    #[test]
    fn auto_min_size_capped_by_definite_width() {
        // Item has definite width 50px, text min-content 90px, container 40px.
        // Automatic minimum size = min(90, 50) = 50px, so it stays at 50px (not 90px).
        let (doc, root) = run(
            "<html><body><div style='display:flex;width:40px'>\
             <div id='a' style='width:50px'>superlong</div>\
             </div></body></html>",
            "body,div{margin:0}",
            400.0,
        );
        let a = box_for(&root, find_id(&doc, "a")).unwrap();
        assert_eq!(a.dimensions.content.width, 50.0);
    }

    /// E108-M4: `float` has no effect on a flex or grid item.
    #[test]
    fn a_floated_item_is_an_item() {
        for display in ["flex", "grid;grid-template-columns:1fr 1fr"] {
            let html = format!(
                "<div style='display:{display}'><p id=a style='float:left;width:50px;height:20px'>\
                 </p><p id=f>b</p></div>"
            );
            let doc = parse(&html);
            let styled = style_tree(&doc, &[]);
            let root = crate::layout_default(&doc, &styled, 400.0);
            let mut widths = Vec::new();
            root.walk(&mut |b| {
                if doc.get_attribute(b.style.node(), "id") == Some("a") {
                    widths.push((b.dimensions.content.width, b.dimensions.content.height));
                }
            });
            assert_eq!(widths, [(50.0, 20.0)], "{display}");
        }
    }

    #[test]
    fn mixed_block_inline_and_text_blockify_separately() {
        let (doc, root) = run(
            "<html><body><div id='f' style='display:flex;width:300px'>\
             <div id='d'>blk</div><span id='s'>inl</span> raw\
             </div></body></html>",
            "body,div{margin:0}",
            400.0,
        );
        let f = box_for(&root, find_id(&doc, "f")).unwrap();
        // 3 items: <div>, <span>, and anonymous wrapper for " raw".
        assert_eq!(f.children.len(), 3);
        let d = box_for(&root, find_id(&doc, "d")).unwrap();
        let s = box_for(&root, find_id(&doc, "s")).unwrap();
        assert_eq!(d.dimensions.content.width, 30.0);
        assert_eq!(s.dimensions.content.width, 30.0);
        assert_eq!(s.dimensions.content.x, 30.0);
    }

    #[test]
    fn padded_auto_width_flex_item_stays_single_line() {
        let (doc, root) = run(
            "<html><body><nav style='display:flex;width:300px'>\
             <a id='a' href='#' style='padding:0 15px;line-height:20px'>Home</a>\
             </nav></body></html>",
            "body,nav{margin:0}",
            400.0,
        );
        let a = box_for(&root, find_id(&doc, "a")).unwrap();
        assert_eq!(a.dimensions.content.width, 40.0);
        assert_eq!(a.dimensions.content.height, 20.0);
    }

    #[test]
    fn grid_inline_children_blockify_into_separate_cells() {
        let (doc, root) = run(
            "<html><body><div id='g' style='display:grid;grid-template-columns:100px 100px;width:200px'>\
             <a id='a' href='#'>One</a> <a id='b' href='#'>Two</a>\
             </div></body></html>",
            "body,div{margin:0}",
            400.0,
        );
        let a = box_for(&root, find_id(&doc, "a")).unwrap();
        let b = box_for(&root, find_id(&doc, "b")).unwrap();
        assert_eq!(a.dimensions.content.x, 0.0);
        assert_eq!(b.dimensions.content.x, 100.0);
    }
}

#[cfg(test)]
mod e90_tests {
    use crate::boxtree::{BoxKind, BoxStyleRef, LayoutBox};
    use crate::dimensions::Rect;
    use crate::measure::{NoImages, TextMeasurer};
    use crate::{layout, FontQuery};
    use starfish_css::parse_stylesheet;
    use starfish_dom::{Document, NodeId};
    use starfish_html::parse;
    use starfish_style::style_tree;

    /// 10 px per character.
    struct Fixed;
    impl TextMeasurer for Fixed {
        fn measure(&self, text: &str, _font: &FontQuery) -> f32 {
            text.chars().count() as f32 * 10.0
        }
    }

    fn find_id(doc: &Document, target: &str) -> NodeId {
        let mut stack = vec![doc.root()];
        while let Some(n) = stack.pop() {
            if doc.get_attribute(n, "id") == Some(target) {
                return n;
            }
            stack.extend(doc.children(n));
        }
        panic!("id={target:?} not found");
    }

    fn box_for(b: &LayoutBox, id: NodeId) -> Option<&LayoutBox> {
        if b.style == BoxStyleRef::Node(id) && b.kind != BoxKind::LineBox {
            return Some(b);
        }
        b.children.iter().find_map(|c| box_for(c, id))
    }

    /// Lay out `html` (with 20 px lines, no margins) and return the content
    /// rects of the elements with the given ids.
    fn rects(html: &str, ids: &[&str]) -> Vec<Rect> {
        let doc = parse(html);
        let css = "body,main,footer,div{margin:0;line-height:20px}";
        let styled = style_tree(&doc, &[parse_stylesheet(css)]);
        let root = layout(&doc, &styled, 400.0, &Fixed, &NoImages);
        ids.iter()
            .map(|id| {
                box_for(&root, find_id(&doc, id))
                    .unwrap()
                    .dimensions
                    .content
            })
            .collect()
    }

    #[test]
    fn sticky_footer_min_height_is_shared_by_flex_grow() {
        let r = rects(
            "<html><body id='b' style='display:flex;flex-direction:column;min-height:300px'>\
             <main id='m' style='flex:1'>content</main><footer id='f'>foot</footer>\
             </body></html>",
            &["b", "m", "f"],
        );
        assert_eq!(r[0].height, 300.0);
        assert_eq!((r[1].y, r[1].height), (0.0, 280.0));
        assert_eq!((r[2].y, r[2].height), (280.0, 20.0));
    }

    #[test]
    fn auto_height_column_flex_items_keep_content_heights() {
        // `flex: 1` (basis 0px) and a percentage basis against the indefinite
        // column height both size to content instead of collapsing to 0.
        let r = rects(
            "<html><body><div id='c' style='display:flex;flex-direction:column'>\
             <div id='a' style='flex:1'>aa</div>\
             <div id='p' style='flex-basis:50%'>bb</div><div id='z'>cc</div>\
             </div></body></html>",
            &["c", "a", "p", "z"],
        );
        assert_eq!(r[0].height, 60.0);
        assert_eq!((r[1].y, r[1].height), (0.0, 20.0));
        assert_eq!((r[2].y, r[2].height), (20.0, 20.0));
        assert_eq!((r[3].y, r[3].height), (40.0, 20.0));
    }

    #[test]
    fn auto_height_column_max_height_shrinks_items() {
        let r = rects(
            "<html><body><div id='c' style='display:flex;flex-direction:column;max-height:100px'>\
             <div id='a' style='height:80px'>a</div><div id='b' style='height:80px'>b</div>\
             </div></body></html>",
            &["c", "a", "b"],
        );
        assert_eq!(r[0].height, 100.0);
        assert_eq!((r[1].y, r[1].height), (0.0, 50.0));
        assert_eq!((r[2].y, r[2].height), (50.0, 50.0));
    }
}

#[cfg(test)]
mod e91_tests {
    use crate::boxtree::{BoxKind, BoxStyleRef, LayoutBox};
    use crate::dimensions::Dimensions;
    use crate::measure::{NoImages, TextMeasurer};
    use crate::{layout, FontQuery};
    use starfish_css::parse_stylesheet;
    use starfish_dom::{Document, NodeId};
    use starfish_html::parse;
    use starfish_style::style_tree;

    /// 10 px per character.
    struct Fixed;
    impl TextMeasurer for Fixed {
        fn measure(&self, text: &str, _font: &FontQuery) -> f32 {
            text.chars().count() as f32 * 10.0
        }
    }

    fn find_id(doc: &Document, target: &str) -> NodeId {
        let mut stack = vec![doc.root()];
        while let Some(n) = stack.pop() {
            if doc.get_attribute(n, "id") == Some(target) {
                return n;
            }
            stack.extend(doc.children(n));
        }
        panic!("id={target:?} not found");
    }

    fn box_for(b: &LayoutBox, id: NodeId) -> Option<&LayoutBox> {
        if b.style == BoxStyleRef::Node(id) && b.kind != BoxKind::LineBox {
            return Some(b);
        }
        b.children.iter().find_map(|c| box_for(c, id))
    }

    /// Lay out `html` at width 800 (20 px lines, no margins) and return the
    /// box dimensions of the elements with the given ids.
    fn dims(html: &str, ids: &[&str]) -> Vec<Dimensions> {
        let doc = parse(html);
        let css = "body,div,p{margin:0;line-height:20px}";
        let styled = style_tree(&doc, &[parse_stylesheet(css)]);
        let root = layout(&doc, &styled, 800.0, &Fixed, &NoImages);
        ids.iter()
            .map(|id| box_for(&root, find_id(&doc, id)).unwrap().dimensions)
            .collect()
    }

    #[test]
    fn percent_width_item_lays_children_out_at_its_used_width() {
        let d = dims(
            "<div style='display:flex;width:600px'><div style='width:60%'>left</div>\
             <div id='i' style='width:30%;padding-left:10%'>\
             <a id='a' style='display:inline-block;width:100%'>Get Started</a>\
             <p id='p'>Version</p></div></div>",
            &["i", "a", "p"],
        );
        assert_eq!(d[0].content.width, 180.0);
        assert_eq!(d[0].padding.left, 60.0); // against the container, not the item
        assert_eq!(d[1].content.width, 180.0);
        assert_eq!(d[2].content.width, 180.0);
    }

    #[test]
    fn shrunk_px_item_lays_children_out_at_its_used_width() {
        let d = dims(
            "<div style='display:flex;width:200px'>\
             <div id='i' style='width:300px;flex-shrink:1'><div id='c' style='width:100%'></div></div>\
             </div>",
            &["i", "c"],
        );
        assert_eq!(d[0].content.width, 200.0);
        assert_eq!(d[1].content.width, 200.0);
    }

    #[test]
    fn border_box_item_keeps_its_box_sizing_for_height() {
        let d = dims(
            "<div style='display:flex'><div id='i' style='width:50%;box-sizing:border-box;\
             padding:8px;min-height:50px'>x</div></div>",
            &["i"],
        );
        assert_eq!(d[0].content.width, 400.0 - 16.0);
        assert_eq!(d[0].content.height, 50.0 - 16.0);
    }

    #[test]
    fn percent_height_flex_container_resolves_against_definite_parent() {
        let d = dims(
            "<div style='height:300px'><div>x</div>\
             <div id='f' style='display:flex;height:100%'></div></div>",
            &["f"],
        );
        assert_eq!(d[0].content.height, 300.0);
    }

    #[test]
    fn stretched_row_item_gives_children_a_definite_height() {
        // Flexbox §9.8 rule 1: the item is stretched to the 200 px line.
        let d = dims(
            "<div style='display:flex;height:200px'><div id='i' style='padding:5px'>\
             <div id='f' style='display:flex;height:50%'></div></div></div>",
            &["i", "f"],
        );
        assert_eq!(d[0].content.height, 190.0);
        assert_eq!(d[1].content.height, 95.0);
    }
}

#[cfg(test)]
mod e94_tests {
    use crate::grid::e93_tests::content;

    #[test]
    fn stretched_row_item_is_definite_for_a_block_child() {
        let html = "<div style='display:flex;height:200px'><div>\
                    <div id=c style='height:50%'></div></div></div>";
        assert_eq!(content(html, "c").height, 100.0);
    }

    #[test]
    fn flexed_column_item_is_definite_for_its_children() {
        let html = "<div style='display:flex;flex-direction:column;height:300px'>\
                    <div style='height:100px'></div><div id=i style='flex:1'>\
                    <div id=c style='height:100%'></div></div></div>";
        assert_eq!(content(html, "i").height, 200.0);
        assert_eq!(content(html, "c").height, 200.0);
        // A non-stretched item too.
        let html = "<div style='display:flex;flex-direction:column;height:300px;\
                    align-items:flex-start'><div id=i style='flex:1'>\
                    <div id=c style='height:50%;width:10px'></div></div></div>";
        assert_eq!(content(html, "c").height, 150.0);
        // An auto-height column's items stay indefinite.
        let html = "<div style='display:flex;flex-direction:column'><div style='flex:1'>\
                    <div id=c style='height:100%'></div></div></div>";
        assert_eq!(content(html, "c").height, 0.0);
    }

    #[test]
    fn fixed_percent_height_and_insets_use_the_viewport() {
        let vh = starfish_style::Viewport::from_width(500.0).height;
        let html = "<div style='height:3000px'></div>\
                    <div id=f style='position:fixed;top:0;height:100%'></div>\
                    <div id=b style='position:fixed;bottom:0;height:10px'></div>\
                    <div id=t style='position:fixed;top:50%;height:10px'></div>";
        assert_eq!(content(html, "f").height, vh);
        assert_eq!(content(html, "b").y, vh - 10.0);
        assert_eq!(content(html, "t").y, vh / 2.0);
    }

    #[test]
    fn table_height_is_shared_by_auto_rows() {
        let html = "<table style='height:200px;border-spacing:0'>\
                    <tr id=r1><td id=c1 style='padding:0'><div style='height:20px'></div></td></tr>\
                    <tr id=r2><td style='padding:0'><div style='height:60px'></div></td></tr></table>";
        // Proportional to the rows' content heights; the cells stretch with them.
        assert_eq!(content(html, "r1").height, 50.0);
        assert_eq!(content(html, "r2").height, 150.0);
        assert_eq!(content(html, "c1").height, 50.0);
        // A row with a specified height keeps it; the auto row takes the rest.
        let html = "<table style='height:200px;border-spacing:0'>\
                    <tr id=r1 style='height:30px'><td>x</td></tr><tr id=r2><td>x</td></tr></table>";
        assert_eq!(content(html, "r1").height, 30.0);
        assert_eq!(content(html, "r2").height, 170.0);
    }

    #[test]
    fn grid_item_with_its_own_height_is_not_stretched() {
        let html = "<div style='display:grid;grid-template-rows:200px'>\
                    <div id=i style='height:40px'></div></div>";
        assert_eq!(content(html, "i").height, 40.0);
    }
}

#[cfg(test)]
mod e95_tests {
    use crate::grid::e93_tests::content;

    #[test]
    fn nested_flex_container_item_is_definite_for_its_items() {
        // Column in column (app shell).
        let html = "<div style='display:flex;flex-direction:column;height:300px'>\
                    <div style='flex:1;display:flex;flex-direction:column'>\
                    <div style='flex:1'><div id=t style='height:100%'></div></div></div></div>";
        assert_eq!(content(html, "t").height, 300.0);
        // Row in column: the flexed row's stretched items fill it.
        let html = "<div style='display:flex;flex-direction:column;height:300px'>\
                    <div style='height:100px'></div><div style='flex:1;display:flex'>\
                    <div><div id=t style='height:50%'></div></div></div></div>";
        assert_eq!(content(html, "t").height, 100.0);
        // Column in row: the stretched column's flexed items fill it.
        let html = "<div style='display:flex;height:300px'>\
                    <div style='display:flex;flex-direction:column'>\
                    <div style='height:100px'></div><div style='flex:1'>\
                    <div id=t style='height:100%'></div></div></div></div>";
        assert_eq!(content(html, "t").height, 200.0);
    }

    #[test]
    fn abs_box_without_positioned_ancestor_uses_the_viewport() {
        let vh = starfish_style::Viewport::from_width(500.0).height;
        let html = "<div style='height:3000px'></div>\
                    <div id=h style='position:absolute;top:0;height:50%'></div>\
                    <div id=b style='position:absolute;bottom:0;height:10px'></div>\
                    <div id=t style='position:absolute;top:50%;height:10px'></div>";
        assert_eq!(content(html, "h").height, vh / 2.0);
        assert_eq!(content(html, "b").y, vh - 10.0);
        assert_eq!(content(html, "t").y, vh / 2.0);
    }
}

#[cfg(test)]
mod e107_tests {
    use crate::boxtree::{BoxKind, BoxStyleRef, LayoutBox};
    use crate::grid::e93_tests::content;
    use starfish_css::parse_stylesheet;
    use starfish_html::parse;
    use starfish_style::style_tree;

    const ITEMS: &str = "<div id=a style='order:2;width:10px;height:5px'></div>\
                         <div id=p style='order:-5;position:absolute'></div>\
                         <div id=b style='width:20px;height:5px'></div>\
                         <div id=d style='width:5px;height:5px'></div>\
                         <div id=c style='order:-1;width:30px;height:5px'></div>";

    #[test]
    fn order_sorts_items_stably_along_the_main_axis() {
        let html = format!("<div style='display:flex'>{ITEMS}</div>");
        let x = |id| content(&html, id).x;
        assert_eq!([x("c"), x("b"), x("d"), x("a")], [0.0, 30.0, 50.0, 55.0]);
        // row-reverse: order-modified document order starts at the right edge.
        let html = format!("<div style='display:flex;flex-direction:row-reverse'>{ITEMS}</div>");
        let x = |id| content(&html, id).x;
        assert_eq!(
            [x("c"), x("b"), x("d"), x("a")],
            [470.0, 450.0, 445.0, 435.0]
        );
    }

    #[test]
    fn order_sets_paint_order_and_abs_children_count_as_zero() {
        let doc = parse(&format!("<div id=f style='display:flex'>{ITEMS}</div>"));
        let styled = style_tree(&doc, &[parse_stylesheet("body{margin:0}")]);
        let root = crate::layout(&doc, &styled, 500.0, &crate::DefaultMeasurer, &NoImg);
        fn find<'a>(doc: &starfish_dom::Document, b: &'a LayoutBox) -> Option<&'a LayoutBox> {
            if let BoxStyleRef::Node(n) = b.style {
                if b.kind != BoxKind::LineBox && doc.get_attribute(n, "id") == Some("f") {
                    return Some(b);
                }
            }
            b.children.iter().find_map(|c| find(doc, c))
        }
        let ids: Vec<&str> = find(&doc, &root)
            .unwrap()
            .children
            .iter()
            .filter_map(|c| match c.style {
                BoxStyleRef::Node(n) => doc.get_attribute(n, "id"),
                _ => None,
            })
            .collect();
        // Paint walks `children`: c (-1), then p (abs: 0) in DOM order with b, d.
        assert_eq!(ids, ["c", "p", "b", "d", "a"]);
    }

    struct NoImg;
    impl crate::measure::ImageSource for NoImg {
        fn intrinsic_size(&self, _src: &str) -> Option<(f32, f32)> {
            None
        }
    }
}
