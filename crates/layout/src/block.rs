//! Block layout (§3): width, position, children, height. Margins: `margins.rs`.
//! Extended for M2 with float placement, `clear`, and `position:relative`.

use std::collections::HashMap;

use starfish_dom::Document;
use starfish_style::{
    AnchorSideKw, BorderCollapse, BoxSizing, Clear, ComputedStyle, ContentSize, ContentVisibility,
    Direction, Display, Length, Position, VerticalAlign,
};

use crate::boxtree::{is_normal_flow, rides_line, style_of, BoxKind, BoxStyleRef, LayoutBox};
use crate::cache::{same_bits, LayoutCache, MeasureKey, MeasureKind};
use crate::dimensions::{Dimensions, Rect};
use crate::float::{ClearSides, FloatContext, FloatSide};
use crate::shape::Outline;
use crate::grid::Axes;
use crate::inline::{align_fraction, drop_percent, layout_inline, slack, translate_box};
use crate::intrinsic::{content_widths, edge_base};
use crate::margins::{independent, leading, takes_a_line, Collapse, Strut};
use crate::measure::{ImageSource, TextMeasurer};
use starfish_style::text_box::TextBoxTrim;
use starfish_style::{AlignItems, AlignSelf, Float, JustifyContent, StyledTree};
use std::borrow::Cow;

/// Resolve a `Length` against the containing-block width. `Auto` → `None`.
pub(crate) fn resolve(len: &Length, cb_width: f32) -> Option<f32> {
    match len {
        Length::Px(v) => Some(*v),
        Length::Percent(p) => Some(p / 100.0 * cb_width),
        Length::Auto | Length::Content(_) => None,
        // calc() linear form (E13-M2): px + percent% of the containing block.
        Length::Calc { px, percent } => Some(px + percent / 100.0 * cb_width),
        // Math-function tree (E24-M1): resolved against the same basis.
        Length::Math(m) => Some(m.resolve(cb_width)),
    }
}

/// Resolve a `Length` used as a definite value (`Auto` → 0).
pub(crate) fn resolve_or_zero(len: &Length, cb_width: f32) -> f32 {
    resolve(len, cb_width).unwrap_or(0.0)
}

/// box-sizing-aware: convert a specified (border-box-if-border-box) size to a
/// CONTENT size. For `content-box` this is the identity (E13-M1).
pub(crate) fn content_from_specified(spec: f32, bs: BoxSizing, pb: f32) -> f32 {
    match bs {
        BoxSizing::ContentBox => spec.max(0.0), // (E221-M3: a `calc()` can be less.)
        BoxSizing::BorderBox => (spec - pb).max(0.0),
    }
}

/// E119-M1: `style`'s `aspect-ratio`, and whether it sizes the border box
/// (`box-sizing: border-box` without `auto`) rather than the content box.
pub(crate) fn box_ratio(style: &ComputedStyle) -> Option<(f32, bool)> {
    let r = style.aspect_ratio.filter(|r| *r > 0.0)?;
    let border = style.box_sizing == BoxSizing::BorderBox && !style.aspect_ratio_auto;
    Some((r, border))
}

/// E119-M1: the content height `aspect-ratio` gives a content width `w`;
/// `pb_h` / `pb_v` are the padding + border across / down.
pub(crate) fn ratio_height(style: &ComputedStyle, w: f32, pb_h: f32, pb_v: f32) -> Option<f32> {
    let (r, border) = box_ratio(style)?;
    Some(if border {
        ((w + pb_h) / r - pb_v).max(0.0)
    } else {
        w / r
    })
}

/// E119-M1: the content width `aspect-ratio` gives a content height `h`.
pub(crate) fn ratio_width(style: &ComputedStyle, h: f32, pb_h: f32, pb_v: f32) -> Option<f32> {
    let (r, border) = box_ratio(style)?;
    Some(if border {
        ((h + pb_v) * r - pb_h).max(0.0)
    } else {
        h * r
    })
}

/// E119-M2: an `auto` width with an `aspect-ratio` and no definite height
/// is clamped by the min / max-height transferred through the ratio too
/// (CSS Sizing 4 §5.1); the box's own min / max-width wins over them.
pub(crate) fn transfer_min_max(style: &mut Cow<'_, ComputedStyle>, cbw: f32, cb_h: Option<f32>) {
    if !matches!(style.width, Length::Auto | Length::Content(_))
        || box_ratio(style).is_none()
        || specified_height(style, cb_h).is_some()
    {
        return;
    }
    let pb_h = resolve_or_zero(&style.padding_left, cbw)
        + resolve_or_zero(&style.padding_right, cbw)
        + style.border_left_width
        + style.border_right_width;
    let pb_v = resolve_or_zero(&style.padding_top, cbw)
        + resolve_or_zero(&style.padding_bottom, cbw)
        + style.border_top_width
        + style.border_bottom_width;
    let border = style.box_sizing == BoxSizing::BorderBox;
    // A min / max-height as the width it gives, in `box-sizing` terms.
    let to_width = |l: &Length| {
        let h = match (l, cb_h) {
            (Length::Auto | Length::Content(_), _) | (Length::Percent(_), None) => return None,
            (l, cb_h) => resolve(l, cb_h.unwrap_or(0.0))?,
        };
        let h = content_from_specified(h, style.box_sizing, pb_v);
        let w = ratio_width(style, h, pb_h, pb_v)?;
        Some(if border { w + pb_h } else { w })
    };
    let (min, max) = (to_width(&style.min_height), to_width(&style.max_height));
    let own = |l: &Length| resolve(l, cbw);
    let (own_min, own_max) = (own(&style.min_width), own(&style.max_width));
    if let Some(max) = max {
        let max = max.max(own_min.unwrap_or(0.0));
        style.to_mut().max_width = Length::Px(own_max.map_or(max, |m| m.min(max)));
    }
    if let Some(min) = min {
        let min = min.min(own_max.unwrap_or(f32::INFINITY));
        style.to_mut().min_width = Length::Px(own_min.map_or(min, |m| m.max(min)));
    }
}

/// E108-M4: the definite content height `b`'s `height` gives, if any. A
/// percentage resolves against the containing block height layout passed down
/// (E91-M2 / E92-M2), else acts as `auto`.
pub(crate) fn specified_content_height(b: &LayoutBox, style: &ComputedStyle) -> Option<f32> {
    let h = match &style.height {
        Length::Px(v) => *v,
        Length::Auto | Length::Content(_) => return None,
        h => resolve(h, b.cb_height?)?,
    };
    let d = &b.dimensions;
    let pb = d.padding.top + d.padding.bottom + d.border.top + d.border.bottom;
    Some(content_from_specified(h, style.box_sizing, pb))
}

/// Clamp a CONTENT size to `[min, max]`. `min=Auto` → 0 (no lower bound);
/// `max=Auto` → no upper bound (+∞). `min`/`max` resolve against `cb_basis` like
/// width; both are box-sizing values so they are converted to content first.
/// (E13-M1)
pub(crate) fn clamp_size(
    content: f32,
    min: &Length,
    max: &Length,
    cb_basis: f32,
    bs: BoxSizing,
    pb: f32,
) -> f32 {
    let mut v = content;
    if let Some(mx) = resolve(max, cb_basis) {
        // max=Auto → None → no upper bound.
        v = v.min(content_from_specified(mx, bs, pb));
    }
    let min_c = match resolve(min, cb_basis) {
        // min=Auto → None → 0.
        Some(mn) => content_from_specified(mn, bs, pb),
        None => 0.0,
    };
    // CSS: if min > max, min wins (max applied first, then min via `.max`).
    v.max(min_c)
}

/// Lay out a block-level box (`BlockContainer` / `AnonymousBlock`) within its
/// containing block's content geometry.
#[allow(clippy::too_many_arguments)]
pub(crate) fn layout_block(
    b: &mut LayoutBox,
    containing: Dimensions,
    styled: &StyledTree,
    doc: &Document,
    m: &dyn TextMeasurer,
    images: &dyn ImageSource,
    floats: &mut FloatContext,
    cache: &LayoutCache,
) {
    layout_block_at_width(b, containing, None, styled, doc, m, images, floats, cache);
}

/// `layout_block` with `fit` (a shrink-to-fit width, E89-M2) in place of the
/// fill width an auto `width` would take; `min-width` / `max-width` still clamp
/// it, and margins and padding still resolve against `containing`.
#[allow(clippy::too_many_arguments)]
fn layout_block_at_width(
    b: &mut LayoutBox,
    containing: Dimensions,
    fit: Option<f32>,
    styled: &StyledTree,
    doc: &Document,
    m: &dyn TextMeasurer,
    images: &dyn ImageSource,
    floats: &mut FloatContext,
    cache: &LayoutCache,
) {
    layout_block_sized(
        b, containing, fit, None, None, styled, doc, m, images, floats, cache,
    );
}

/// E133-M2: in a rtl containing block the left margin gives way (§10.3.3).
fn give_way(b: &mut LayoutBox, style: &ComputedStyle, containing: Dimensions) {
    if b.cb_rtl {
        let right = resolve_or_zero(&style.margin_right, containing.content.width);
        let margin = &mut b.dimensions.margin;
        if margin.right < right || style.margin_right != Length::Auto {
            (margin.left, margin.right) = (margin.left + margin.right - right, right);
        }
    }
}

/// E208-M2: [`layout_block_sized`] of a box whose lines go another way than those around it:
/// its content is laid out in the frame `to`, and the box then placed as one of that size.
// A frame of its own (see `replaced_used_size`).
#[inline(never)]
#[allow(clippy::too_many_arguments)]
fn layout_turned(
    b: &mut LayoutBox,
    mut style: Cow<'_, ComputedStyle>,
    to: crate::turn::Frame,
    containing: Dimensions,
    (fit, used_w, def_h): (Option<f32>, Option<f32>, Option<f32>),
    doc: &Document,
    m: &dyn TextMeasurer,
    images: &dyn ImageSource,
    cache: &LayoutCache,
) {
    use crate::turn::Frame;
    let cbw = containing.content.width;
    let known = cbw > 0.0 && cbw < crate::intrinsic::MAX_PROBE / 2.0;
    let from = cache.frame.get();
    let limits = cache.room.get();
    let crosses = (from == Frame::Page) != (to == Frame::Page);
    let edges = edges_across(&style, cbw);
    // To know how wide its content makes it a grid is not stretched.
    let grid = matches!(style.display, Display::Grid | Display::InlineGrid);
    let measured = grid && style.width == Length::Auto && (cache.at_min.get() || cache.at_max.get());
    // A flex container with lines along those around it fills them.
    let used_w = used_w.filter(|_| !measured).or(fit).or_else(|| {
        let page = style_of(cache.page.filter(|_| to == Frame::Page)?, b);
        let flex = style.display == Display::Flex && style.width == Length::Auto && !b.replaced_block;
        let fills = known && flex && page.writing_mode.is_vertical() && is_normal_flow(&style);
        fills.then(|| {
            let margins = resolve_or_zero(&style.margin_left, cbw) + resolve_or_zero(&style.margin_right, cbw);
            clamp_size((cbw - edges - margins).max(0.0), &style.min_width, &style.max_width, cbw, style.box_sizing, edges)
        })
    });
    let (cb_height, flags) = (b.cb_height, (b.probe, b.auto_height));
    crate::turn::within(b, to, doc, cache, |b, styled| {
        b.static_align = None; // (Of a float that was still to be placed.)
        let lay = |b: &mut LayoutBox, cbw: f32, fit, used_w, def_h| {
            let content = Rect { width: cbw, ..Rect::default() };
            let cb = Dimensions { content, ..Dimensions::default() };
            let mut floats = FloatContext::default();
            layout_block_sized(b, cb, fit, used_w, def_h, styled, doc, m, images, &mut floats, cache);
        };
        if !crosses {
            return lay(b, cbw, fit, used_w, def_h);
        }
        // E208-M4: it has the least of what the containing block or else the scroll container
        // may be high, and the window (CSS Writing Modes 4 §7.3.1).
        let window = if to == Frame::Page { cache.viewport.0 } else { cache.viewport.1 };
        let most = limits.0.or(limits.1).map_or(window, |h| h.min(window));
        let room = cb_height.unwrap_or(most);
        b.edge_base = Some(edge_base(cbw));
        b.cb_height = Some(cbw).filter(|_| known);
        (b.probe, b.auto_height) = (flags.1, flags.0);
        let fit = match def_h {
            Some(_) => None,
            None => {
                let mut s = style_of(styled, b);
                set_edges(b, &mut s);
                // (A cell has the height it asks for, or more.)
                let cell = s.display == Display::TableCell;
                let asked = match s.width {
                    Length::Px(w) if cell => Some(content_from_specified(w, s.box_sizing, edges_across(&s, room))),
                    _ => None,
                };
                if flags.1 {
                    s.to_mut().width = Length::Auto; // (A measure of what is in it.)
                }
                let fit = asked.or_else(|| shrink_to_fit(b, &s, room.min(most), 0.0, styled, doc, m, images, cache));
                // (Others see to these when they are placed.)
                fit.map(|w| match cell {
                    true => clamp_size(w, &s.min_width, &s.max_width, room, s.box_sizing, edges_across(&s, room)),
                    false => w,
                })
            }
        };
        lay(b, room, fit, def_h, used_w);
        if let Some(h) = used_w {
            // What `vertical-align` does in a cell.
            let share = match style.vertical_align {
                _ if style.display != Display::TableCell => 0.0,
                VerticalAlign::Middle => 0.5,
                VerticalAlign::Bottom => 1.0,
                _ => 0.0,
            };
            let down = (h - crate::table::cell_content_height(b, styled)).max(0.0) * share;
            b.children.iter_mut().for_each(|c| translate_box(c, 0.0, down));
            b.dimensions.content.height = h;
        }
    });
    b.edge_base = None;
    b.cb_height = cb_height;
    (b.probe, b.auto_height) = flags;

    let content = b.dimensions.content;
    let s = style.to_mut();
    (s.width, s.height, s.box_sizing) = (Length::Px(content.width), Length::Px(content.height), BoxSizing::ContentBox);
    (s.min_width, s.max_width, s.min_height, s.max_height) = (Length::Auto, Length::Auto, Length::Auto, Length::Auto);
    calculate_block_width(b, &style, containing, None);
    give_way(b, &style, containing);
    justify_in(b, &style, containing);
    calculate_block_position(b, &style, containing);
    let at = b.dimensions.content;
    let (dx, dy) = relative_offset(&style, cbw, b.cb_height, b.cb_rtl);
    b.children.iter_mut().for_each(|c| translate_box(c, at.x - content.x + dx, at.y - content.y + dy));
    (b.dimensions.content.x, b.dimensions.content.y) = (at.x + dx, at.y + dy);
}

/// E208-M4: the margins and paddings of `b` in pixels where `edge_base` is what they are of.
fn set_edges(b: &LayoutBox, style: &mut Cow<'_, ComputedStyle>) {
    let Some(base) = b.edge_base else { return };
    let s = style.to_mut();
    for l in [
        &mut s.margin_top, &mut s.margin_right, &mut s.margin_bottom, &mut s.margin_left,
        &mut s.padding_top, &mut s.padding_right, &mut s.padding_bottom, &mut s.padding_left,
    ] {
        *l = resolve(l, base).map_or(Length::Auto, Length::Px);
    }
}

/// The padding and border of `s` across, in a containing block `cbw` wide.
fn edges_across(s: &ComputedStyle, cbw: f32) -> f32 {
    let base = edge_base(cbw);
    s.border_left_width + s.border_right_width + resolve_or_zero(&s.padding_left, base) + resolve_or_zero(&s.padding_right, base)
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn layout_block_sized(
    b: &mut LayoutBox,
    containing: Dimensions,
    fit: Option<f32>,
    used_w: Option<f32>,
    def_h: Option<f32>,
    styled: &StyledTree,
    doc: &Document,
    m: &dyn TextMeasurer,
    images: &dyn ImageSource,
    floats: &mut FloatContext,
    cache: &LayoutCache,
) {
    // E108-M4: a box laid out before starts as a new one does.
    if let Some(source) = b.source.take() {
        b.children = source;
    }
    b.dimensions = Dimensions::default();
    let mut style = style_of(styled, b);
    // E108-M4: the shrink-to-fit width the caller found is the fit-content one.
    if fit.is_some() && style.width == Length::Content(ContentSize::Fit) {
        style.to_mut().width = Length::Auto;
    }
    // E108-M7: the collapsed borders of a table are on its cells by halves.
    let table = matches!(style.display, Display::Table | Display::InlineTable);
    if table && style.border_collapse == BorderCollapse::Collapse {
        b.borders = Some(crate::table::collapse_borders(b, &style, styled, doc));
        let s = style.to_mut();
        (s.padding_top, s.padding_right) = (Length::Px(0.0), Length::Px(0.0));
        (s.padding_bottom, s.padding_left) = (Length::Px(0.0), Length::Px(0.0));
    }
    if let Some(e) = b.borders {
        crate::table::set_borders(style.to_mut(), e);
    }
    set_edges(b, &mut style);
    // E108-M7: a button is as wide as its content, also as a block.
    let button = doc.tag_name(b.style.node()) == Some("button") && matches!(b.style, BoxStyleRef::Node(_));
    if button && fit.is_none() && used_w.is_none() && style.width == Length::Auto {
        style.to_mut().width = Length::Content(ContentSize::Fit);
    }
    let used_w = used_w.or_else(|| {
        let cbw = containing.content.width;
        let edges = |l: &Length| resolve_or_zero(l, cbw);
        let fills = b.justify.is_some_and(|a| a.fill) && style.width == Length::Auto;
        let outer = edges(&style.margin_left) + edges(&style.margin_right) + edges(&style.padding_left)
            + edges(&style.padding_right) + style.border_left_width + style.border_right_width;
        fills.then_some((cbw - outer).max(0.0))
    });
    if let Some(to) = crate::turn::other_frame(b, &style_of(styled, b), cache) {
        layout_turned(b, style, to, containing, (fit, used_w, def_h), doc, m, images, cache);
        return;
    }
    if used_w.is_none() {
        let cbw = containing.content.width;
        transfer_min_max(&mut style, cbw, b.cb_height);
        style = content_sizes(b, style, cbw, def_h, styled, doc, m, images, cache);
        // E119-M1: a width an `aspect-ratio` gives from the height is at least
        // the content's min-content width (the automatic minimum, CSS Sizing 4
        // §5.2), unless the box scrolls. (Not in the probe that measures it.)
        let from_height = fit.is_none()
            && !b.probe
            && style.width == Length::Auto
            && style.min_width == Length::Auto
            && !style.overflow.scrolls()
            && box_ratio(&style).is_some()
            && specified_height(&style, b.cb_height).is_some();
        if from_height {
            let pb_h = match style.box_sizing {
                BoxSizing::ContentBox => 0.0,
                BoxSizing::BorderBox => {
                    resolve_or_zero(&style.padding_left, cbw)
                        + resolve_or_zero(&style.padding_right, cbw)
                        + style.border_left_width
                        + style.border_right_width
                }
            };
            // (A definite max-width caps it.)
            let max = resolve(&style.max_width, cbw).unwrap_or(f32::INFINITY);
            let min = content_widths(b, None, styled, doc, m, images, cache).min;
            style.to_mut().min_width = Length::Px((min + pb_h).min(max));
        }
    }
    // In the block axis the content's size is what `auto` gives. E135-M3: a
    // limit of it bounds a height that is not (`content_limits`).
    // E108-M7: `auto_height` is a measure of the content.
    let limits = [&style.min_height, &style.max_height].map(|l| matches!(l, Length::Content(_)));
    let keyword = |l: &Length| matches!(l, Length::Content(_)) || b.auto_height;
    // E119-M4: the box's own `min-height: auto`, kept through that.
    let min_h_auto = style.min_height == Length::Auto;
    if [&style.height, &style.min_height, &style.max_height].into_iter().any(keyword) {
        let s = style.to_mut();
        for l in [&mut s.height, &mut s.min_height, &mut s.max_height] {
            if keyword(l) {
                *l = Length::Auto;
            }
        }
    }
    // E88-M5: a block-level replaced box keeps its replaced used size as a fixed
    // content width / height; the block rules then place it (auto margins
    // centre, vertical margins apply) with no line box around it.
    if b.replaced_block {
        let (w, h) = replaced_used_size(b, &style, used_w, containing, styled, doc, m, images, cache);
        let style = style.to_mut(); // E96-M6
        style.display = Display::Block;
        style.width = Length::Px(w);
        style.height = Length::Px(h);
        style.box_sizing = BoxSizing::ContentBox;
        style.min_width = Length::Auto;
        style.max_width = Length::Auto;
        style.min_height = Length::Auto;
        style.max_height = Length::Auto;
    }
    if let Some(w) = used_w {
        // `box-sizing` stays (it also governs the height), so a border-box
        // width folds the horizontal padding + border back in.
        let pb_h = match style.box_sizing {
            BoxSizing::ContentBox => 0.0,
            BoxSizing::BorderBox => {
                let cbw = containing.content.width;
                resolve_or_zero(&style.padding_left, cbw)
                    + resolve_or_zero(&style.padding_right, cbw)
                    + style.border_left_width
                    + style.border_right_width
            }
        };
        let style = style.to_mut(); // E96-M6
        style.width = Length::Px(w + pb_h);
        style.min_width = Length::Auto;
        style.max_width = Length::Auto;
    }
    // E203-M2: a box that `justify-self` puts somewhere is as wide as its content.
    if b.justify.is_some() && fit.is_none() && used_w.is_none() && style.width == Length::Auto {
        style.to_mut().width = Length::Content(ContentSize::Fit);
        style = content_sizes(b, style, containing.content.width, def_h, styled, doc, m, images, cache);
    }
    calculate_block_width(b, &style, containing, fit);
    give_way(b, &style, containing);
    // E203-M2 (a box of vertical lines is as wide as they are, which is not known here).
    let vertical = style.writing_mode.is_vertical();
    if !vertical {
        justify_in(b, &style, containing);
    }
    // (A table is as high as its rows need, whatever its limits.)
    if limits != [false; 2] && !b.auto_height && !b.replaced_block && !table {
        content_limits(b, style.to_mut(), limits, containing, styled, doc, m, images, cache);
    }
    let legend = take_legend(b, style.to_mut(), styled, doc, m, images, cache);
    let def_h = def_h.map(|h| (h - b.legend_extra()).max(0.0)); // E151-M18
    if b.replaced_block {
        // The right margin does not absorb the underflow, so this leaf's margin
        // box stays tight for intrinsic measures (`max_content_right`).
        // shortcut: auto-margin centring still offsets that measure (as for
        // centred block text); upgrade when intrinsic sizing treats auto margins as 0.
        b.dimensions.margin.right = resolve_or_zero(&style.margin_right, containing.content.width);
    }
    calculate_block_position(b, &style, containing);
    // E138-M8: `scrollbar-gutter` has no effect here: the scrollbars are overlays,
    // which take no space (CSS Overflow 3 §3.3).
    // E92-M2: this box's definite content height (`def_h` when the caller fixes
    // it), known before its children lay out, is their containing block height
    // (§10.5); an anonymous block is skipped over (§10.1).
    let own_h = match def_h {
        Some(h) => Some(h),
        None if matches!(b.style, BoxStyleRef::Anonymous(_)) => b.cb_height,
        // E119-M1: so is the height an `aspect-ratio` gives.
        None => definite_height(&style, b.cb_height, pb_v(b)).or_else(|| {
            let d = &b.dimensions;
            let pb_h = d.padding.left + d.padding.right + d.border.left + d.border.right;
            let h = ratio_height(&style, d.content.width, pb_h, pb_v(b))?;
            Some(clamp_height(h, &style, b.cb_height, pb_v(b)))
        }),
    };
    // E93-M7: grid / table set their items' and cells' `cb_height` themselves
    // (grid area, cell slot — E93-M2), not from the container's own height.
    let grid_or_table = matches!(
        style.display,
        Display::Grid | Display::InlineGrid | Display::Table | Display::InlineTable
    );
    pass_cb_height(&mut b.children, if grid_or_table { None } else { own_h });
    let room = cache.room.get();
    if !matches!(b.style, BoxStyleRef::Anonymous(_)) {
        let limit = || Some(clamp_height(f32::INFINITY, &style, b.cb_height, pb_v(b))).filter(|h| h.is_finite());
        let most = own_h.or_else(limit);
        cache.room.set((most, if style.overflow.scrolls() { most } else { room.1 }));
    }
    // E31-M1: `content-visibility: hidden` skips the subtree's layout + paint
    // (its children are dropped); its used size collapses to the explicit size
    // (or 0). Same size collapse for `contain: size`.
    let hidden = style.content_visibility == ContentVisibility::Hidden;
    if hidden {
        b.children.clear();
    }
    if hidden {
        // No child/height phase; size handled below.
    } else if matches!(style.display, Display::Flex | Display::InlineFlex) {
        // Flex container: the flex algorithm replaces the children+height phase.
        // E95-M4: a flexed / stretched size fixed by the caller is this flex
        // container's own definite height for its items.
        let h =
            crate::flex::layout_flex(b, &style, def_h, styled, doc, m, images, cache);
        b.dimensions.content.height = h;
    } else if matches!(style.display, Display::Grid | Display::InlineGrid) {
        // Grid container: the grid algorithm replaces the children+height phase.
        // E215-M4: into the height it has with nothing in it.
        let def_h = def_h.or_else(|| {
            let h = style.contain_intrinsic[1].and(style.size_contained().1).filter(|_| own_h.is_none())?;
            Some(clamp_height(h, &style, b.cb_height, pb_v(b)))
        });
        let h = crate::grid::layout_grid(b, &style, def_h, styled, doc, m, images, cache);
        b.dimensions.content.height = h;
    } else if matches!(style.display, Display::Table | Display::InlineTable) {
        // Table container: the table algorithm replaces the children+height phase.
        let h = crate::table::layout_table(b, containing, &style, def_h, styled, doc, m, images, cache);
        b.dimensions.content.height = h;
    } else if style.is_multicol()
        && !b.children.is_empty()
    {
        // Multi-column container (E18-M2).
        let around = cache.column_height.replace(own_h);
        let h = crate::multicol::layout_multicol(b, own_h, &style, styled, doc, m, images, cache);
        cache.column_height.set(around);
        b.dimensions.content.height = h;
    } else {
        // E218-M2
        let limit = own_h.or_else(|| Some(clamp_height(f32::INFINITY, &style, b.cb_height, pb_v(b))).filter(|h| h.is_finite()));
        crate::clamp::lay(b, &style, limit, (styled, doc, cache), &mut |b| {
            layout_block_children(b, &style, containing, styled, doc, m, images, floats, cache);
        });
    }
    cache.room.set(room);
    if let Some((at, legend)) = legend {
        put_legend(b, at, legend);
    }
    if let Some(h) = style.size_contained().1 {
        b.dimensions.content.height = h; // E142-M5: as if it were empty
    }
    let natural = b.dimensions.content.height;
    // (A table has seen to its height, which is at least what its rows need.)
    if !matches!(style.display, Display::Table | Display::InlineTable) {
        calculate_block_height(b, &style, min_h_auto);
    }
    if b.dimensions.content.height != natural {
        // E108-M7: a height of its own keeps the children's margins inside.
        let own = Strut::of(b.dimensions.margin.bottom);
        if let Some(c) = &mut b.collapse {
            c.bottom = own;
        }
    }
    if button && matches!(style.display, Display::Block | Display::Inline | Display::InlineBlock | Display::FlowRoot) {
        // Its content is in the middle of it.
        let free = def_h.unwrap_or(b.dimensions.content.height) - natural;
        for child in b.children.iter_mut().filter(|_| free > 0.0) {
            translate_box(child, 0.0, free / 2.0);
        }
    }
    // E203-M3: `align-content` of a block container moves all that is in it.
    // shortcut: not in a table cell, which has its `vertical-align`.
    let blocks = matches!(style.display, Display::Block | Display::Inline | Display::InlineBlock | Display::FlowRoot | Display::TableCaption);
    if blocks && !b.replaced_block && b.kind != BoxKind::AnonymousBlock && style.align_content != JustifyContent::Normal {
        let height = def_h.unwrap_or(b.dimensions.content.height);
        // (What is cut into columns stays where it is, as CSS Align 3 §5.1.1 lets it.)
        let cut = cache.column_height.get().is_some_and(|h| height > h);
        let safe = style.align_content_safe != Some(false);
        let dy = if cut { 0.0 } else { content_shift(style.align_content, safe, height - natural) };
        b.children.iter_mut().filter(|_| dy != 0.0).for_each(|c| translate_box(c, 0.0, dy));
    }
    place_static_children(b, &style, styled);
    if vertical {
        let dx = justify_in(b, &style, containing);
        translate_box(b, dx, 0.0);
    }

    // position:relative — reserve space in flow (already done), then translate
    // the whole subtree by the resolved offset (§4.1). position:sticky does NOT
    // match here: a one-shot render has scroll offset 0, so a sticky box is never
    // scrolled past and stays at its in-flow (static) position with insets ignored
    // (E16-M4).
    let (dx, dy) = relative_offset(&style, containing.content.width, b.cb_height, b.cb_rtl);
    if dx != 0.0 || dy != 0.0 {
        translate_box(b, dx, dy);
    }
}

/// E132-M1: the static position of the abs / fixed children of a flex or
/// grid container, now that its size is known: as the sole item of the
/// container (Flexbox §4.1: its content box, `justify-content` and
/// `align-self`) or of a grid area on its content edges (Grid §10.2:
/// `justify-self` and `align-self`).
/// E141-M4: the alignment is on the axes of the container's writing mode, whose
/// ends `direction: rtl` and `vertical-rl` put at the left. In a grid that is
/// its containing block a child is in the area its lines name.
fn place_static_children(b: &mut LayoutBox, s: &ComputedStyle, styled: &StyledTree) {
    use starfish_style::{FlexDirection, FlexWrap};
    let flex = matches!(s.display, Display::Flex | Display::InlineFlex);
    let grid = matches!(s.display, Display::Grid | Display::InlineGrid);
    if !(flex || grid) {
        return;
    }
    let d = b.dimensions;
    let holds = b.holds(styled).0;
    // E202-M3: on the physical axis `i`.
    let axes = Axes::of(s);
    let of = |c: &ComputedStyle, own: AlignSelf, def: AlignItems, i: usize| {
        let side = match own.or(def) {
            // E206-M2: alone on its line.
            AlignItems::Baseline if flex => crate::flex::cross_side(AlignItems::Start, c, s),
            AlignItems::LastBaseline if flex => crate::flex::cross_side(AlignItems::End, c, s),
            a if flex => crate::flex::cross_side(a, c, s),
            a => crate::grid::own_side(a, c, axes, i),
        };
        match side {
            AlignItems::FlexEnd | AlignItems::LastBaseline => (1.0, false),
            AlignItems::Center => (0.5, false),
            AlignItems::SafeEnd => (1.0, true),
            AlignItems::SafeCenter => (0.5, true),
            _ => (0.0, false),
        }
    };
    let vertical = s.writing_mode.is_vertical();
    let mirrored = [s.starts_far(), s.writing_mode.from_right()];
    for c in &mut b.children {
        let cs = style_of(styled, c);
        if !matches!(cs.position, Position::Absolute | Position::Fixed) {
            continue;
        }
        // On the inline axis, then on the block axis.
        let f = if flex {
            let main = match crate::flex::from_start(s, true, 0.0) {
                JustifyContent::FlexEnd => (1.0, false),
                JustifyContent::SafeEnd => (1.0, true),
                // (E206-M1: `space-*` fall back to `center`, which is not `safe` here.)
                JustifyContent::Center | JustifyContent::SpaceAround | JustifyContent::SpaceEvenly => (0.5, false),
                JustifyContent::SafeCenter => (0.5, true),
                _ => (0.0, false),
            };
            use FlexDirection::{ColumnReverse, RowReverse};
            let reverse = matches!(s.flex_direction, RowReverse | ColumnReverse);
            let main = if reverse { (1.0 - main.0, main.1) } else { main };
            let cross = of(&cs, cs.align_self, s.align_items, usize::from(crate::flex::main_is_horizontal(s)));
            let wrap_reverse = s.flex_wrap == FlexWrap::WrapReverse;
            let cross = if wrap_reverse { (1.0 - cross.0, cross.1) } else { cross };
            match s.flex_direction {
                FlexDirection::Row | FlexDirection::RowReverse => [main, cross],
                _ => [cross, main],
            }
        } else {
            [
                of(&cs, cs.justify_self, s.justify_items, usize::from(vertical)),
                of(&cs, cs.align_self, s.align_items, usize::from(!vertical)),
            ]
        };
        let physical = |i: usize| {
            let (at, safe) = f[i];
            let start = f32::from(u8::from(mirrored[i]));
            (if mirrored[i] { 1.0 - at } else { at }, safe.then_some(start))
        };
        let inline = usize::from(vertical);
        let f = [physical(inline), physical(1 - inline)];
        let area = match holds && grid {
            true => grid_area(d.padding_box(), c.grid_area.unwrap_or_default().0), // E201-M4
            false => d.content,
        };
        c.oof_on_line = true;
        c.dimensions = Dimensions::default();
        (c.dimensions.content.x, c.dimensions.content.y) = (area.x, area.y);
        c.static_align = Some((area.width, area.height, f));
    }
}

/// E203-M1: where a box is put on one axis of the page: the part of the free space that
/// goes before it, whether that is `safe` or `unsafe`, and whether the axis starts at the
/// right or the bottom.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Align {
    part: f32,
    safe: Option<bool>,
    far: bool,
    /// E203-M2: `stretch` of a box whose lines run across those of its container.
    fill: bool,
}

impl Align {
    /// `a` of the box styled `s` on the axis `i`; `None` for `normal` and `stretch`.
    fn of(a: AlignItems, safe: Option<bool>, s: &ComputedStyle, axes: Axes, i: usize) -> Option<Align> {
        let (part, safe) = match crate::grid::own_side(a, s, axes, i) {
            AlignItems::Normal | AlignItems::Stretch => return None,
            AlignItems::FlexEnd | AlignItems::LastBaseline => (1.0, safe),
            AlignItems::SafeEnd => (1.0, Some(true)),
            AlignItems::Center => (0.5, safe),
            AlignItems::SafeCenter => (0.5, Some(true)),
            _ => (0.0, safe),
        };
        let far = axes.far[i];
        Some(Align { part: if far { 1.0 - part } else { part }, safe, far, fill: false })
    }

    /// E203-M2: `justify-self` of the box `b` in the flow of the block container styled
    /// `parent`, whose lines run along the axis `i`.
    fn in_flow(
        b: &LayoutBox,
        s: &ComputedStyle,
        parent: &ComputedStyle,
        i: usize,
        (doc, styled): (&Document, &StyledTree),
        cache: &LayoutCache,
    ) -> Option<Align> {
        let element = is_positionable_kind(b) && matches!(b.style, BoxStyleRef::Node(_));
        let table = matches!(s.display, Display::Table | Display::InlineTable);
        if !element || table || s.float != Float::None {
            return None;
        }
        // (An inline box around it has no `justify-items` for it.)
        let node = doc.parent(b.style.node());
        let inline = node.and_then(|n| styled.get(n)).is_some_and(|s| s.display == Display::Inline);
        let items = if inline { AlignItems::Normal } else { parent.justify_items };
        let axes = Axes::of(parent);
        let own = s.justify_self.or(items);
        if own == AlignItems::Stretch && s.writing_mode.is_vertical() != axes.vertical {
            return Some(Align { part: 0.0, safe: None, far: false, fill: true });
        }
        Align::of(crate::turn::on_page(own, i, cache), s.justify_self_safe, s, axes, i)
    }

    fn shift(self, free: f32) -> f32 {
        match self.safe {
            Some(true) if free < 0.0 => if self.far { free } else { 0.0 },
            _ => free * self.part,
        }
    }

    /// The start of an absolutely positioned box `size` long between the insets `area` in
    /// the containing block `cb`: one that is neither `safe` nor `unsafe` leaves the two
    /// together only at the end (CSS Align 3 §4.4.1).
    fn place(self, area: (f32, f32), cb: (f32, f32), size: f32) -> f32 {
        let free = area.1 - area.0 - size;
        let at = area.0 + self.shift(free);
        if free >= 0.0 || self.safe.is_some() {
            return at;
        }
        let (from, to) = (area.0.min(cb.0), area.1.max(cb.1) - size);
        if self.far { at.max(from).min(to) } else { at.min(to).max(from) }
    }
}

/// E203-M3: how far `align-content` moves the content of a block container down, which
/// leaves it `free` space. It is `safe` unless it says otherwise.
fn content_shift(a: JustifyContent, safe: bool, free: f32) -> f32 {
    let free = if safe { free.max(0.0) } else { free };
    match a {
        JustifyContent::FlexEnd | JustifyContent::End | JustifyContent::SafeEnd => free,
        JustifyContent::Center => free / 2.0,
        JustifyContent::SafeCenter | JustifyContent::SpaceAround | JustifyContent::SpaceEvenly => free.max(0.0) / 2.0,
        _ => 0.0,
    }
}

/// E203-M2: moves the left margin of `b`, a box in the flow, to where `justify-self` puts
/// it, and returns how far that is.
fn justify_in(b: &mut LayoutBox, s: &ComputedStyle, containing: Dimensions) -> f32 {
    let auto = s.margin_left == Length::Auto || s.margin_right == Length::Auto;
    let Some(a) = b.justify.filter(|_| !auto) else { return 0.0 };
    let cbw = containing.content.width;
    let (left, right) = (resolve_or_zero(&s.margin_left, cbw), resolve_or_zero(&s.margin_right, cbw));
    let free = cbw - left - right - b.dimensions.border_box().width;
    let to = left + a.shift(free);
    let dx = to - b.dimensions.margin.left;
    b.dimensions.margin.right = cbw - to - b.dimensions.border_box().width;
    b.dimensions.margin.left = to;
    dx
}

/// E141-M4: the area `edges` (`LayoutBox::grid_area`) of a grid with the padding box `pad`.
fn grid_area(pad: Rect, [x, y]: crate::grid::AreaEdges) -> Rect {
    let span = |(start, end): (Option<f32>, Option<f32>), from: f32, size: f32| {
        let start = from + start.unwrap_or(0.0);
        (start, (from + end.unwrap_or(size) - start).max(0.0))
    };
    let (x, width) = span(x, pad.x, pad.width);
    let (y, height) = span(y, pad.y, pad.height);
    Rect { x, y, width, height }
}

/// E133-M2: the part of `free` that goes to the left of a box with these
/// margins (§10.3.3, §10.3.7): `auto` ones take it, else the one at the end edge.
fn share_left(left: &Length, right: &Length, rtl: bool, free: f32) -> f32 {
    match (*left == Length::Auto, *right == Length::Auto) {
        (true, true) if free >= 0.0 => 0.5,
        (true, false) => 1.0,
        (false, true) => 0.0,
        _ if rtl => 1.0,
        _ => 0.0,
    }
}

/// How far `position: relative` moves a box in a containing block `cbw` wide.
/// E93-M2: `top` / `bottom` percentages resolve against its definite height,
/// else act as `auto` (CSS 2.1 §9.4.3) — not against the running y cursor.
/// E133-M2: `right` wins over `left` in a containing block with `direction: rtl`.
pub(crate) fn relative_offset(
    style: &ComputedStyle,
    cbw: f32,
    cb_h: Option<f32>,
    rtl: bool,
) -> (f32, f32) {
    if style.position != Position::Relative {
        return (0.0, 0.0);
    }
    let x = match rtl {
        true => -rel_offset(&style.right, &style.left, Some(cbw)),
        false => rel_offset(&style.left, &style.right, Some(cbw)),
    };
    (x, rel_offset(&style.top, &style.bottom, cb_h))
}

/// E108-M4: `b`'s `style` with lengths in place of `min-content`,
/// `max-content` and `fit-content` in its width properties, in a containing
/// block `cbw` wide. They act as `auto` on a replaced box or a table (both
/// size themselves) and in a vertical writing mode. `def_h` is the content
/// height the caller fixes (E135-M4).
#[allow(clippy::too_many_arguments)]
pub(crate) fn content_sizes<'a>(
    b: &mut LayoutBox,
    mut style: Cow<'a, ComputedStyle>,
    cbw: f32,
    def_h: Option<f32>,
    styled: &StyledTree,
    doc: &Document,
    m: &dyn TextMeasurer,
    images: &dyn ImageSource,
    cache: &LayoutCache,
) -> Cow<'a, ComputedStyle> {
    let auto = b.replaced_block
        || matches!(style.display, Display::Table | Display::InlineTable)
        || style.writing_mode.is_vertical();
    if b.probe && !auto {
        let s = style.to_mut();
        (s.width, s.min_width, s.max_width) = (Length::Auto, Length::Auto, Length::Auto);
        return style;
    }
    // E151-M17: for its max-content width a line does not wrap at the `max-width`
    // (`intrinsic::contribution` limits what comes out of a block).
    let wide = cache.at_max.get() && cbw > crate::intrinsic::MAX_PROBE / 2.0;
    let wide = wide && b.kind == BoxKind::BlockContainer;
    if wide && !auto && style.width == Length::Auto && matches!(style.max_width, Length::Px(_)) {
        style.to_mut().max_width = Length::Auto;
    }
    let keyword = |l: &Length| matches!(l, Length::Content(_));
    if ![&style.width, &style.min_width, &style.max_width].into_iter().any(keyword) {
        return style;
    }
    let pb = style.border_left_width
        + style.border_right_width
        + resolve_or_zero(&style.padding_left, cbw)
        + resolve_or_zero(&style.padding_right, cbw);
    let margins =
        resolve_or_zero(&style.margin_left, cbw) + resolve_or_zero(&style.margin_right, cbw);
    let outer = if style.box_sizing == BoxSizing::BorderBox { pb } else { 0.0 };
    // E119-M2: a definite height gives a box with an `aspect-ratio` its
    // content sizes, no smaller than its content's min-content size.
    let pb_v = resolve_or_zero(&style.padding_top, cbw)
        + resolve_or_zero(&style.padding_bottom, cbw)
        + style.border_top_width
        + style.border_bottom_width;
    let own_h = definite_height(&style, b.cb_height, pb_v);
    let ratio_w =
        box_ratio(&style).and(own_h).and_then(|h| ratio_width(&style, h, pb, pb_v));
    let def_h = def_h.or(own_h);
    let widths = (!auto).then(|| content_widths(b, def_h, styled, doc, m, images, cache));
    let widths = match (ratio_w, widths) {
        (Some(r), Some(w)) => {
            let r = r.max(w.min);
            Some(crate::intrinsic::ContentWidths { min: r, max: r })
        }
        (_, w) => w,
    };
    let s = style.to_mut();
    for l in [&mut s.width, &mut s.min_width, &mut s.max_width] {
        let Length::Content(k) = l else { continue };
        *l = widths.map_or(Length::Auto, |w| {
            let w = match k {
                ContentSize::Min => w.min,
                ContentSize::Max => w.max,
                ContentSize::Fit | ContentSize::Stretch => w.fit(cbw - margins - pb),
            };
            Length::Px(w + outer)
        });
    }
    style
}

/// E135-M3: `min-content`, `max-content` and `fit-content` as a `min-height` /
/// `max-height` (`limits`) of `b`: the height of its content at its width
/// (CSS Sizing 3 §5.1), which bounds a definite height or a ratio's.
#[allow(clippy::too_many_arguments)]
fn content_limits(
    b: &LayoutBox,
    s: &mut ComputedStyle,
    limits: [bool; 2],
    containing: Dimensions,
    styled: &StyledTree,
    doc: &Document,
    m: &dyn TextMeasurer,
    images: &dyn ImageSource,
    cache: &LayoutCache,
) {
    if specified_height(s, b.cb_height).is_none() && box_ratio(s).is_none() {
        return;
    }
    let cbw = containing.content.width;
    let w = b.dimensions.content.width;
    let h = cache.measure(MeasureKey::of(b, MeasureKind::FlexContentHeightAt, w), || {
        let mut probe = LayoutBox { auto_height: true, ..b.fresh() };
        let mut floats = FloatContext::default();
        layout_block_sized(
            &mut probe, containing, None, Some(w), None, styled, doc, m, images, &mut floats, cache,
        );
        probe.dimensions.content.height
    });
    let h = match s.box_sizing {
        BoxSizing::ContentBox => h,
        BoxSizing::BorderBox => {
            h + resolve_or_zero(&s.padding_top, cbw)
                + resolve_or_zero(&s.padding_bottom, cbw)
                + s.border_top_width
                + s.border_bottom_width
        }
    };
    for (l, limit) in [&mut s.min_height, &mut s.max_height].into_iter().zip(limits) {
        if limit {
            *l = Length::Px(h);
        }
    }
}

/// E88-M5: the used content size of a replaced box. E108-M7: `used_w` is a
/// width the container has set, which the height follows.
// A frame of its own: boxes nest deeply, and a style is large.
#[inline(never)]
#[allow(clippy::too_many_arguments)]
fn replaced_used_size(
    b: &LayoutBox,
    style: &ComputedStyle,
    used_w: Option<f32>,
    containing: Dimensions,
    styled: &StyledTree,
    doc: &Document,
    m: &dyn TextMeasurer,
    images: &dyn ImageSource,
    cache: &LayoutCache,
) -> (f32, f32) {
    let cbw = containing.content.width;
    if b.kind != BoxKind::FormControl {
        let Some(w) = used_w else {
            return crate::inline::replaced_size(b, style, cbw, doc, images);
        };
        let mut s = style.clone();
        let pad = [&s.padding_left, &s.padding_right].map(|l| resolve_or_zero(l, cbw));
        let edges = pad[0] + pad[1] + s.border_left_width + s.border_right_width;
        let outer = if s.box_sizing == BoxSizing::BorderBox { edges } else { 0.0 };
        (s.width, s.min_width, s.max_width) = (Length::Px(w + outer), Length::Auto, Length::Auto);
        return crate::inline::replaced_size(b, &s, cbw, doc, images);
    }
    // A form control: laid out alone by the inline pass (the same sizing as
    // on a line) and read back.
    let node = b.style.node();
    let mut host = LayoutBox::new(BoxKind::AnonymousBlock, BoxStyleRef::Anonymous(node));
    host.dimensions.content.width = containing.content.width;
    host.children.push(LayoutBox {
        replaced_block: false,
        ..b.clone()
    });
    let mut floats = FloatContext::default();
    layout_inline(&mut host, doc, styled, m, images, &mut floats, cache);
    let frag = host.children.first().and_then(|l| l.children.first());
    let c = frag.map(|r| r.dimensions.content).unwrap_or_default();
    (c.width, c.height)
}

/// CSS relative offset: `left`/`top` wins if set, else `-right`/`-bottom`, else 0.
/// E93-M2: with no definite `basis` only px offsets apply (percentages → auto).
fn rel_offset(start: &Length, end: &Length, basis: Option<f32>) -> f32 {
    let r = |l: &Length| match (l, basis) {
        (Length::Px(v), _) => Some(*v),
        (l, Some(cb)) => resolve(l, cb),
        _ => None,
    };
    match (r(start), r(end)) {
        (Some(s), _) => s,
        (None, Some(e)) => -e,
        (None, None) => 0.0,
    }
}

/// Run block layout on an inline-block sub-box to get its used size (§3.1 Step
/// A). Its content origin is fixed up later when it's committed to a line. An
/// auto width shrinks to fit (E89-M2; this also wraps a `<ruby>` around its
/// widest row, E56-M1).
///
/// The width algorithm absorbs the containing block's underflow into the right
/// (or auto) margins — correct for a block, but for an *atomic inline* we want a
/// tight margin-box. So we re-resolve the element's specified horizontal margins
/// (auto → 0) and overwrite the computed ones, collapsing the spurious fill.
pub(crate) fn layout_inline_block(
    b: &mut LayoutBox,
    cb: Dimensions,
    styled: &StyledTree,
    doc: &Document,
    m: &dyn TextMeasurer,
    images: &dyn ImageSource,
    cache: &LayoutCache,
) {
    let style = style_of(styled, b);
    let cbw = cb.content.width;
    let fit = shrink_to_fit(b, &style, cbw, 0.0, styled, doc, m, images, cache);
    // An inline-block establishes its own BFC: fresh float context (§3.2).
    let mut local_floats = FloatContext::default();
    layout_block_at_width(b, cb, fit, styled, doc, m, images, &mut local_floats, cache);
    b.dimensions.margin.left = resolve_or_zero(&style.margin_left, edge_base(cbw));
    b.dimensions.margin.right = resolve_or_zero(&style.margin_right, edge_base(cbw));
    if let Some(base) = b.ruby_base {
        crate::ruby::annotate(b, base, styled, cache.frame.get() == crate::turn::Frame::Left, m);
    }
}

/// E89-M2: the shrink-to-fit content width (CSS 2.1 §10.3.5, §10.3.7, §10.3.9)
/// of a float, inline-block or abs-pos box `b` with `width: auto`: its content's
/// `fit(available)`, available = `cbw` − `insets` − its own margins, border and
/// padding. `None` when the box sizes itself (a definite width, a replaced box,
/// a table). Leaves `b` laid out at a probe width: lay it out again.
#[allow(clippy::too_many_arguments)]
fn shrink_to_fit(
    b: &mut LayoutBox,
    s: &ComputedStyle,
    cbw: f32,
    insets: f32,
    styled: &StyledTree,
    doc: &Document,
    m: &dyn TextMeasurer,
    images: &dyn ImageSource,
    cache: &LayoutCache,
) -> Option<f32> {
    // A box in a vertical writing mode comes out as wide as its content.
    if !matches!(s.width, Length::Auto | Length::Content(ContentSize::Fit))
        || b.replaced_block
        || matches!(s.display, Display::Table | Display::InlineTable)
        || s.writing_mode.is_vertical()
        || (box_ratio(s).is_some() && specified_height(s, b.cb_height).is_some())
    {
        return None;
    }
    let edges = s.border_left_width
        + s.border_right_width
        + resolve_or_zero(&s.padding_left, cbw)
        + resolve_or_zero(&s.padding_right, cbw)
        + resolve_or_zero(&s.margin_left, cbw)
        + resolve_or_zero(&s.margin_right, cbw);
    // E135-M4: a percentage padding is of `cbw`, not of a probe's width.
    let pb_v = s.border_top_width
        + s.border_bottom_width
        + resolve_or_zero(&s.padding_top, cbw)
        + resolve_or_zero(&s.padding_bottom, cbw);
    let def_h = definite_height(s, b.cb_height, pb_v);
    Some(content_widths(b, def_h, styled, doc, m, images, cache).fit(cbw - insets - edges))
}

/// §3.2 width resolution (content-box, no box-sizing). `fit` replaces the fill
/// width of an auto `width` (E89-M2 shrink-to-fit).
fn calculate_block_width(
    b: &mut LayoutBox,
    style: &ComputedStyle,
    containing: Dimensions,
    fit: Option<f32>,
) {
    let cb = containing.content.width;

    let width = &style.width;
    let base = edge_base(cb);
    let margin_l = resolve(&style.margin_left, base);
    let margin_r = resolve(&style.margin_right, base);
    let border_l = style.border_left_width;
    let border_r = style.border_right_width;
    let padding_l = resolve_or_zero(&style.padding_left, base);
    let padding_r = resolve_or_zero(&style.padding_right, base);

    // box-sizing: a border-box width folds horizontal padding+border into the
    // specified width (content shrinks). Auto width is untouched (E13-M1).
    let pb_h = padding_l + padding_r + border_l + border_r;
    let width_resolved =
        resolve(width, cb).map(|w| content_from_specified(w, style.box_sizing, pb_h));

    // Sum of all non-auto parts (auto width/margins count as 0).
    let total = margin_l.unwrap_or(0.0)
        + border_l
        + padding_l
        + width_resolved.unwrap_or(0.0)
        + padding_r
        + border_r
        + margin_r.unwrap_or(0.0);

    let width_is_auto = width_resolved.is_none();

    // Margins for a fixed content width `w`: auto margins absorb the underflow
    // (both auto → centred). Overconstrained (too wide): auto margins drop to 0
    // and the right margin takes the negative underflow.
    let fixed_margins = |w: f32| {
        let underflow = cb
            - (margin_l.unwrap_or(0.0)
                + border_l
                + padding_l
                + w
                + padding_r
                + border_r
                + margin_r.unwrap_or(0.0));
        match (margin_l, margin_r) {
            _ if underflow < 0.0 => (margin_l.unwrap_or(0.0), margin_r.unwrap_or(0.0) + underflow),
            (None, None) => (underflow / 2.0, underflow / 2.0),
            (None, Some(mr)) => (underflow, mr),
            (Some(ml), None) => (ml, underflow),
            (Some(ml), Some(mr)) => (ml, mr + underflow),
        }
    };

    let underflow = cb - total;
    let fill = fit.unwrap_or(underflow.max(0.0));

    let (used_width, used_ml, used_mr) = if width_is_auto {
        // Auto width fills available space; auto margins → 0. Exception
        // (E18-M1): width auto + definite height + `aspect-ratio` ⇒ derive
        // the width from the height instead of filling (E119-M1: a percentage
        // of a definite height too, after min / max-height). The min/max-width
        // clamp below still applies.
        let pb_v = resolve_or_zero(&style.padding_top, cb)
            + resolve_or_zero(&style.padding_bottom, cb)
            + style.border_top_width
            + style.border_bottom_width;
        let w = box_ratio(style)
            .and_then(|_| definite_height(style, b.cb_height, pb_v))
            .and_then(|h| ratio_width(style, h, pb_h, pb_v));
        match w {
            // E119-M3: as a definite width, `auto` margins share what it leaves.
            Some(w) => {
                let (ml, mr) = fixed_margins(w);
                (w, ml, mr)
            }
            None => (fill, margin_l.unwrap_or(0.0), margin_r.unwrap_or(0.0)),
        }
    } else {
        let w = width_resolved.unwrap();
        let (ml, mr) = fixed_margins(w);
        (w, ml, mr)
    };

    // min/max-width clamp (E13-M1). Only enter the clamp path when a constraint
    // is actually set, so default pages stay byte-identical. A clamp that changes
    // the width re-runs the margin rules with it as a fixed width (CSS 2.1 §10.4),
    // so `max-width` + `margin: auto` centres.
    let (used_width, used_ml, used_mr) =
        if !matches!(style.max_width, Length::Auto) || !matches!(style.min_width, Length::Auto) {
            let clamped = clamp_size(
                used_width,
                &style.min_width,
                &style.max_width,
                cb,
                style.box_sizing,
                pb_h,
            );
            if clamped != used_width {
                let (ml, mr) = fixed_margins(clamped);
                (clamped, ml, mr)
            } else {
                (used_width, used_ml, used_mr)
            }
        } else {
            (used_width, used_ml, used_mr)
        };

    b.dimensions.content.width = used_width;
    b.dimensions.margin.left = used_ml;
    b.dimensions.margin.right = used_mr;
    b.dimensions.border.left = border_l;
    b.dimensions.border.right = border_r;
    b.dimensions.padding.left = padding_l;
    b.dimensions.padding.right = padding_r;
}

/// §3.3 position. `containing.content.height` is the running y-cursor.
/// E108-M7: take the `<legend>` (the first child that is one) out of the
/// `<fieldset>` `b`, laid out: it stands on the top border, which makes room for
/// it (HTML §15.3.13). Returns its index, too.
fn take_legend(
    b: &mut LayoutBox,
    style: &mut ComputedStyle,
    styled: &StyledTree,
    doc: &Document,
    m: &dyn TextMeasurer,
    images: &dyn ImageSource,
    cache: &LayoutCache,
) -> Option<(usize, Box<LayoutBox>)> {
    b.legend = None;
    let tag = |b: &LayoutBox| match b.style {
        BoxStyleRef::Node(n) => doc.tag_name(n),
        _ => None,
    };
    if tag(b) != Some("fieldset") {
        return None;
    }
    let is_legend = |c: &LayoutBox| tag(c) == Some("legend") && is_normal_flow(&style_of(styled, c));
    let at = b.children.iter().position(is_legend)?;
    let mut legend = Box::new(b.children.remove(at)); // (a smaller stack frame for all blocks)
    layout_inline_block(&mut legend, b.dimensions, styled, doc, m, images, cache);
    let size = legend.dimensions.margin_box();
    let extra = (size.height - style.border_top_width).max(0.0);
    style.border_top_width += extra;
    b.legend = Some((extra, b.dimensions.border.left + b.dimensions.padding.left, size.width));
    Some((at, legend))
}

#[inline(never)]
fn put_legend(b: &mut LayoutBox, at: usize, mut legend: Box<LayoutBox>) {
    let (d, mb) = (b.dimensions.border_box(), legend.dimensions.margin_box());
    // In the middle of a border higher than it.
    let free = (b.dimensions.border.top - mb.height) / 2.0;
    translate_box(&mut legend, b.dimensions.content.x - mb.x, d.y + free - mb.y);
    b.children.insert(at, *legend);
}

fn calculate_block_position(b: &mut LayoutBox, style: &ComputedStyle, containing: Dimensions) {
    let cb = containing.content.width;
    let d = &mut b.dimensions;

    d.margin.top = resolve_or_zero(&style.margin_top, cb);
    d.margin.bottom = resolve_or_zero(&style.margin_bottom, cb);
    d.padding.top = resolve_or_zero(&style.padding_top, cb);
    d.padding.bottom = resolve_or_zero(&style.padding_bottom, cb);
    d.border.top = style.border_top_width;
    d.border.bottom = style.border_bottom_width;

    d.content.x = containing.content.x + d.margin.left + d.border.left + d.padding.left;
    d.content.y = containing.content.y
        + containing.content.height
        + d.margin.top
        + d.border.top
        + d.padding.top;
}

/// E146-M3: whether a box was `before` and is `now` as high at the same place (`at`), so
/// that those after it stay where they are.
// A frame of its own (see `replaced_used_size`).
#[inline(never)]
fn same_end(before: &Dimensions, was_at: f32, now: &Dimensions, at: f32) -> bool {
    let ends = |d: &Dimensions, at: f32| {
        [at, d.border_box().height, d.margin.top, d.margin.bottom].map(f32::to_bits)
    };
    ends(before, was_at) == ends(now, at)
        && (before.border_box().height != 0.0 || same_bits(before, now))
}

/// §3.4 children. Block children stack with the running-height trick; inline
/// children are flowed via `layout_inline` (now float-aware). Out-of-flow
/// children (floats / abs / fixed) are diverted (§3.3/§4).
#[allow(clippy::too_many_arguments)]
pub(crate) fn layout_block_children(
    b: &mut LayoutBox,
    self_style: &ComputedStyle,
    _containing: Dimensions,
    styled: &StyledTree,
    doc: &Document,
    m: &dyn TextMeasurer,
    images: &dyn ImageSource,
    floats: &mut FloatContext,
    cache: &LayoutCache,
) {
    // A box that lays its content out on its own has a float context of its
    // own (§3.2). E108-M7: only the children loop below says one does not.
    let own_bottom = Strut::of(b.dimensions.margin.bottom);
    if let Some(c) = &mut b.collapse {
        c.bottom = own_bottom;
    }
    let mut local_floats;
    let child_floats: &mut FloatContext = if b.collapse.is_none() {
        local_floats = FloatContext::default();
        &mut local_floats
    } else {
        floats
    };
    // E34-M2: such a box is as high as its floats reach.
    let encloses = b.collapse.is_none();
    let top = b.dimensions.content.y;
    let cut = b.clamp.as_ref().is_some_and(|c| c.cut);
    let enclosed = move |cut: bool, floats: &FloatContext, h: f32| match encloses && !cut {
        true => h.max(floats.clearance_y(ClearSides::Both, top) - top),
        false => h,
    };

    // E108-M4: out-of-flow boxes next to inline-level ones are part of the lines.
    let has_block_child = !b.children.iter().any(LayoutBox::is_inline_level)
        || b.children.iter().any(|c| !c.is_inline_level() && !rides_line(c, styled));

    if !has_block_child && !b.children.is_empty() {
        // All-inline content → inline layout. The return is the content height.
        let ext = layout_inline(b, doc, styled, m, images, child_floats, cache);
        let cut = b.clamp.as_ref().is_some_and(|c| c.cut);
        b.dimensions.content.height = enclosed(cut, child_floats, ext);
        return;
    }

    let d = b.dimensions;
    // E108-M7: the margins not yet passed, and where they start. Those at the
    // top edge are above it already: it was placed below them.
    let edges = (b.dimensions.border, b.dimensions.padding);
    let open_top = edges.0.top == 0.0 && edges.1.top == 0.0;
    let mut pending = b.collapse.filter(|_| open_top).map_or(Strut::default(), |c| c.top);
    let mut y = -pending.sum();
    // E103-M4: the boxes these children were in the frame before, to take
    // in place of a layout where no damage reaches (docs/design/E103-M4.md).
    let reuse = cache.reuse.as_ref();
    let mut prevs = reuse.and_then(|r| r.children_of(b, self_style));
    // Take the children out so we can index `styled`/`floats` mutably alongside.
    let mut children = std::mem::take(&mut b.children);
    trim_children(b, self_style, &mut children, (styled, doc));
    let rtl = self_style.direction == Direction::Rtl;
    for child in &mut children {
        let cstyle = style_of(styled, child);
        let prev = reuse.zip(prevs.as_mut().and_then(Iterator::next)); // E103-M4
        let holds_damage = reuse.is_some_and(|r| r.dirty.contains(&child.style.node()));

        // position:absolute / fixed — skip entirely in normal flow (phase 1);
        // E108-M4: only leave it at its static position.
        if matches!(cstyle.position, Position::Absolute | Position::Fixed) {
            // E146-M3: it had a place among the others before.
            if let Some((r, p)) = &prev {
                r.sync.set(r.sync.get() && p.oof_on_line);
            }
            let (left, width) = (d.content.x, d.content.width);
            let at = d.content.y + y + pending.sum();
            // E133-M1: an inline-level box where it would start an empty line,
            // beside the floats; in rtl its right edge is there.
            let x = if crate::inline::inline_level(cstyle.display) {
                let (l, r) = child_floats.line_offsets(at, 0.0, left, left + width);
                let align = align_fraction(self_style.text_align, self_style.direction);
                l + (width - l - r).max(0.0) * align
            } else if rtl {
                width
            } else {
                0.0
            };
            child.oof_on_line = true;
            child.static_align = rtl.then_some((0.0, 0.0, [(1.0, None), (0.0, None)]));
            child.dimensions = Dimensions::default();
            child.dimensions.content.x = left + x;
            child.dimensions.content.y = at;
            continue;
        }

        child.cb_rtl = rtl;
        child.justify = Align::in_flow(child, &cstyle, self_style, 0, (doc, styled), cache);

        // float — place out of flow; does not advance the y-cursor (§3.3).
        if cstyle.float != Float::None {
            // E103-M4: a float no damage reaches lands where it did (its
            // content has a float context of its own); one that holds damage
            // may land anywhere.
            // shortcut: after a float that holds damage nothing is taken
            // until a box around it comes out as it was; upgrade by
            // comparing the float placed with the one before.
            match prev {
                Some((r, _)) if holds_damage => r.sync.set(false),
                Some((r, p)) if r.sync.get() && p.settled && p.cb_height == child.cb_height => {
                    *child = p;
                    #[cfg(test)]
                    crate::cache::REUSED_BOXES.with(|c| c.set(c.get() + 1));
                    let side = float_side(cstyle.float, rtl);
                    let mb = unmoved_margin_box(child, &cstyle, d.content.width);
                    let at = (mb, d.content.width);
                    child_floats.add(side, mb, Outline::of(child, &cstyle, at, cache.frame.get(), images, m));
                    continue;
                }
                _ => {}
            }
            // E89-M7: pass `d` (this box's content area), not `containing` (its parent).
            place_float(
                child,
                &cstyle,
                d,
                y + pending.sum(),
                styled,
                doc,
                m,
                images,
                child_floats,
                cache,
            );
            continue;
        }

        debug_assert!(is_normal_flow(&cstyle));

        // E108-M7: the top border edge, below the margins that meet there.
        let cbw = d.content.width;
        let alone = independent(child, &cstyle, styled, doc);
        let below = |clear: Clear, at: f32| {
            let Some(sides) = clear_sides(clear, rtl) else { return at };
            child_floats.clearance_y(sides, d.content.y + at) - d.content.y
        };
        let here = y + pending.sum();
        let lead = leading(child, &cstyle, cbw, styled, doc, &|c| below(c, here) > here);
        let mut above = pending.join(lead.top);
        let mut at = y + above.sum();
        // clear — down below the relevant floats (§9.5.2), which parts the
        // margins.
        let floor = below(cstyle.clear, at);
        let cleared = floor > at;
        if cleared {
            (at, above) = (floor, lead.top);
            (y, pending) = (at - above.sum(), Strut::default());
        }
        // E108-M6: at the top edge, a box with its own flow that does not fit
        // beside the floats there goes right below them, its margins dropped:
        // they would have taken the floats down with them (clearance, as
        // Chrome does; `margins::leading` leaves them out of this box's).
        let top_edge = b.collapse.is_some() && here.abs() < 0.01;
        let lay = &mut |_, _| (0.0, 0.0);
        let mut fits = || beside_floats(d, here, &cstyle, rtl, child_floats, lay) <= here;
        // (E151-M14: not one that is already below them by its own clearance.)
        if alone && top_edge && !cleared && !fits() {
            (at, above) = (here, Strut::default());
            (y, pending) = (here, Strut::default());
        }
        let lay = |child: &mut LayoutBox, floats: &mut FloatContext| {
            let mut lay_at = |mut cb: Dimensions, at: f32, floats: &mut FloatContext| {
                cb.content.height = at - resolve_or_zero(&cstyle.margin_top, cbw);
                layout_block(child, cb, styled, doc, m, images, floats, cache);
                let size = child.dimensions.border_box();
                (size.width, size.height)
            };
            if !alone {
                lay_at(d, at, floats);
                return at;
            }
            // (Its own floats are not placed in `floats`.)
            let mut own = FloatContext::default();
            beside_floats(d, at, &cstyle, rtl, floats, &mut |cb, at| lay_at(cb, at, &mut own))
        };
        child.collapse = (!alone).then(|| Collapse { top: above, through: lead.through, ..Default::default() });

        // E103-M4: in step with the frame before (same cursor, same floats),
        // a box no damage reaches is the box it was, and places the floats
        // it placed. One that holds damage is laid out again, and keeps the
        // flow in step when it comes out as high at the same place and with the
        // same floats placed (E146-M3: its width is nothing to those after it).
        let placed = child_floats.len();
        match prev {
            Some((r, p))
                if !holds_damage
                    && r.sync.get()
                    && p.flow.is_some()
                    && p.settled
                    && p.cb_height == child.cb_height
                    && p.trim == child.trim // E219-M2
                    && p.margins_off == child.margins_off // E220-M2
                    && p.collapse.map(|c| c.top) == child.collapse.map(|c| c.top) =>
            {
                *child = p;
                #[cfg(test)]
                crate::cache::REUSED_BOXES.with(|c| c.set(c.get() + 1));
                child_floats.extend(child.flow.as_deref().unwrap_or_default());
                at = child.flow_top;
            }
            Some((r, mut p)) => {
                let (was, before, flow) = (r.sync.get(), p.dimensions, p.flow.take().map(Some));
                let was_at = p.flow_top;
                let margins = p.collapse; // E108-M7
                if holds_damage {
                    *r.pending.borrow_mut() = Some((&*child as *const LayoutBox, p));
                }
                at = lay(child, child_floats);
                r.pending.take();
                child.flow = Some(child_floats.since(placed));
                let same = same_end(&before, was_at, &child.dimensions, at)
                    && margins == child.collapse
                    && flow.is_some_and(|f| format!("{f:?}") == format!("{:?}", child.flow));
                r.sync.set(was && (!holds_damage || same));
            }
            None => {
                at = lay(child, child_floats);
                child.flow = Some(child_floats.since(placed));
            }
        }
        child.flow_top = at;
        let height = child.dimensions.border_box().height;
        if lead.through && height == 0.0 {
            pending = pending.join(lead.all);
        } else {
            y = at + height;
            let own = Strut::of(child.dimensions.margin.bottom);
            pending = child.collapse.map_or(own, |c| c.bottom);
        }
    }
    b.children = children;
    // E108-M7: the margins still open at the bottom edge leave the box when
    // nothing parts them from its own.
    let open_bottom = edges.0.bottom == 0.0
        && edges.1.bottom == 0.0
        && specified_height(self_style, b.cb_height).is_none();
    let height = match &mut b.collapse {
        Some(c) if open_bottom => {
            c.bottom = pending.join(own_bottom);
            y
        }
        _ => y + pending.sum(),
    };
    b.dimensions.content.height = enclosed(cut, child_floats, height.max(0.0));
}

/// E219-M2: say which of the `children` of a block `b` have the lines that its `text-box-trim`,
/// or that of those around it, is for (CSS Inline 3 §5.2): the first and the last one in the
/// flow.
fn trim_children(b: &LayoutBox, style: &ComputedStyle, children: &mut [LayoutBox], (styled, doc): (&StyledTree, &Document)) {
    let trim = join_trim(b.trim, style);
    // (What an inline box split around a block leaves of itself may have no line, and a `<br>`
    // that clears is behind its own.)
    let flows = |c: &LayoutBox| match c.kind {
        BoxKind::AnonymousBlock => c.children.iter().any(|k| takes_a_line(k, styled) || k.kind == BoxKind::InlineBox && k.split_edges == (false, false)),
        _ => is_normal_flow(&style_of(styled, c)) && (!c.children.is_empty() || doc.tag_name(c.style.node()) != Some("br")),
    };
    let (first, last) = match trim.start || trim.end {
        true => (children.iter().position(flows), children.iter().rposition(flows)),
        false => (None, None),
    };
    for (i, c) in children.iter_mut().enumerate() {
        let here = TextBoxTrim { start: trim.start && first == Some(i), end: trim.end && last == Some(i) };
        pass_trim(c, here, b.trim_cut, styled);
    }
}

/// `trim` is for the lines of the block `c`, but for a side with a border or padding, and `cut`
/// for those at the ends of columns.
pub(crate) fn pass_trim(c: &mut LayoutBox, trim: TextBoxTrim, cut: TextBoxTrim, styled: &StyledTree) {
    (c.trim, c.trim_cut) = Default::default();
    if [trim, cut] == [TextBoxTrim::default(); 2] {
        return;
    }
    let s = style_of(styled, c);
    if !is_normal_flow(&s) {
        return;
    }
    let own = s.text_box_trim;
    let blocks = matches!(s.display, Display::Block | Display::FlowRoot) || c.kind == BoxKind::AnonymousBlock;
    let open = |border: f32, padding: &Length| blocks && border == 0.0 && resolve_or_zero(padding, 1.0) == 0.0;
    // E219-M4: a box with a trim of its own has it where it starts and ends.
    // shortcut: with `box-decoration-break: clone` it is for each column; upgrade with that.
    let (trim, cut) = (
        TextBoxTrim {
            start: trim.start && open(s.border_top_width, &s.padding_top),
            end: trim.end && open(s.border_bottom_width, &s.padding_bottom),
        },
        TextBoxTrim {
            start: blocks && cut.start && !own.start,
            end: blocks && cut.end && !own.end,
        },
    );
    drop(s);
    (c.trim, c.trim_cut) = (trim, cut);
}

pub(crate) fn join_trim(around: TextBoxTrim, style: &ComputedStyle) -> TextBoxTrim {
    let own = style.text_box_trim;
    TextBoxTrim { start: around.start || own.start, end: around.end || own.end }
}

/// E108-M7: a box that lays its content out on its own stays clear of the
/// floats (§9.5): `lay` it out in what is left beside them of the containing
/// block `d`, with its top border edge at `at` or below the floats it does not
/// fit beside, and return that edge. E133-M4: `lay` returns the size of its
/// border box, which the floats must leave room for along all of its height.
fn beside_floats(
    d: Dimensions,
    at: f32,
    s: &ComputedStyle,
    rtl: bool,
    floats: &FloatContext,
    lay: &mut dyn FnMut(Dimensions, f32) -> (f32, f32),
) -> f32 {
    let (left, width) = (d.content.x, d.content.width);
    let margin = |l: &Length| resolve_or_zero(l, width);
    let (ml, mr) = (margin(&s.margin_left), margin(&s.margin_right));
    let pb = s.border_left_width + s.border_right_width + margin(&s.padding_left) + margin(&s.padding_right);
    let own = resolve(&s.width, width).map(|w| content_from_specified(w, s.box_sizing, pb) + pb);
    // Down the page in its own coordinates: in others, rounding can lead back
    // to the same float for ever.
    let top = d.content.y + at;
    let (mut y, mut h) = (top, 1.0);
    loop {
        let at = if y == top { at } else { y - d.content.y };
        let right = left + width;
        let offsets = |h| (floats.left_offset(y, h, left), floats.right_offset(y, h, right));
        let (l, r) = offsets(h);
        let free = l == 0.0 && r == 0.0;
        let room = width - l.max(ml) - r.max(mr);
        if free || room > 0.0 && own.is_none_or(|w| w <= room + 0.01) {
            let mut cb = d;
            if !free {
                let (by_l, by_r) = ((l - ml).max(0.0), (r - mr).max(0.0));
                if own.is_none() {
                    cb.content.x += by_l;
                    cb.content.width -= by_l + by_r;
                } else {
                    // What its margins share is less by both.
                    let share = share_left(&s.margin_left, &s.margin_right, rtl, 0.0);
                    cb.content.x += by_l - (by_l + by_r) * share;
                }
            }
            let (w, height) = lay(cb, at);
            let (l2, r2) = offsets(height.max(1.0));
            if l2 > l || r2 > r {
                h = height;
                continue;
            }
            if free || w <= room + 0.01 {
                return at;
            }
        }
        match floats.next_bottom(y) {
            Some(next) => (y, h) = (next, 1.0),
            None => return at,
        }
    }
}

/// Place a floated box against its containing block's left/right float stack at
/// the current y-cursor, dropping down when it doesn't fit (§3.3).
#[allow(clippy::too_many_arguments)]
pub(crate) fn place_float(
    child: &mut LayoutBox,
    cstyle: &ComputedStyle,
    containing: Dimensions,
    cur_rel_y: f32,
    styled: &StyledTree,
    doc: &Document,
    m: &dyn TextMeasurer,
    images: &dyn ImageSource,
    floats: &mut FloatContext,
    cache: &LayoutCache,
) {
    let side = float_side(cstyle.float, child.cb_rtl);
    let cb_left = containing.content.x;
    let cb_right = cb_left + containing.content.width;

    // Lay out the float subtree at a provisional origin to fill its dimensions;
    // an auto width shrinks to fit (E89-M2).
    let cbw = containing.content.width;
    let fit = shrink_to_fit(child, cstyle, cbw, 0.0, styled, doc, m, images, cache);
    let mut prov = containing;
    prov.content.height = cur_rel_y;
    layout_block_at_width(child, prov, fit, styled, doc, m, images, floats, cache);
    // A block absorbs CB underflow into its right margin to fill the line; a
    // float wants a tight margin-box, so re-pin the specified margins (auto→0).
    child.dimensions.margin.left = resolve_or_zero(&cstyle.margin_left, cbw);
    child.dimensions.margin.right = resolve_or_zero(&cstyle.margin_right, cbw);

    let fw = child.dimensions.margin_box().width;
    let fh = child.dimensions.margin_box().height;

    // Drop-down search for a y-band where the float fits beside existing floats.
    // E108-M4: no float is above an earlier one.
    let mut y = floats.lowest_top(containing.content.y + cur_rel_y);
    // E133-M3: nor above the bottom of those it clears (§9.5.2).
    if let Some(sides) = clear_sides(cstyle.clear, child.cb_rtl) {
        y = floats.clearance_y(sides, y);
    }
    loop {
        let left_inset = floats.left_offset(y, fh, cb_left);
        let right_inset = floats.right_offset(y, fh, cb_right);
        let avail = (cb_right - right_inset) - (cb_left + left_inset);
        // E133-M3: with no float before it on its side it may stick out of the
        // containing block, but not into one of the other side (§9.5.1 rules 3, 7).
        let meets = match side {
            FloatSide::Left => left_inset.max(floats.right_offset(y, fh, cb_left + fw)),
            FloatSide::Right => right_inset.max(floats.left_offset(y, fh, cb_right - fw)),
        };
        // Parts of a whole (3 × 33.3333%) may add up to a bit more.
        let fits = fw <= avail + slack(cb_right) || meets <= slack(cb_right);
        // Drop below the nearest float bottom and retry; with no lower band,
        // place at current y overflowing.
        if let Some(next) = floats.next_bottom(y).filter(|_| !fits) {
            y = next;
            continue;
        }
        let x = match side {
            FloatSide::Left => cb_left + left_inset,
            FloatSide::Right => (cb_right - right_inset) - fw,
        };
        let cur_mb = unmoved_margin_box(child, cstyle, cbw);
        translate_box(child, x - cur_mb.x, y - cur_mb.y);
        let mb = unmoved_margin_box(child, cstyle, cbw);
        floats.add(side, mb, Outline::of(child, cstyle, (mb, cbw), cache.frame.get(), images, m));
        return;
    }
}

/// E141-M1: the margin box of a float in a containing block `cbw` wide, before
/// `position: relative` moves it.
fn unmoved_margin_box(b: &LayoutBox, s: &ComputedStyle, cbw: f32) -> Rect {
    let (dx, dy) = relative_offset(s, cbw, b.cb_height, b.cb_rtl);
    let mb = b.dimensions.margin_box();
    Rect { x: mb.x - dx, y: mb.y - dy, ..mb }
}

/// E141-M1: the side a box floats to; `rtl`: its containing block's direction.
pub(crate) fn float_side(float: Float, rtl: bool) -> FloatSide {
    match float {
        Float::Right => FloatSide::Right,
        Float::InlineStart if rtl => FloatSide::Right,
        Float::InlineEnd if !rtl => FloatSide::Right,
        _ => FloatSide::Left,
    }
}

fn clear_sides(clear: Clear, rtl: bool) -> Option<ClearSides> {
    match clear {
        Clear::Left => Some(ClearSides::Left),
        Clear::Right => Some(ClearSides::Right),
        Clear::InlineStart if rtl => Some(ClearSides::Right), // E141-M1
        Clear::InlineEnd if !rtl => Some(ClearSides::Right),
        Clear::InlineStart | Clear::InlineEnd => Some(ClearSides::Left),
        Clear::Both => Some(ClearSides::Both),
        Clear::None => None,
    }
}

/// E92-M2: vertical padding + border of a laid-out box.
pub(crate) fn pb_v(b: &LayoutBox) -> f32 {
    let d = &b.dimensions;
    d.padding.top + d.padding.bottom + d.border.top + d.border.bottom
}

/// E92-M2: the specified `height` against a containing block `cb_h` high: a
/// percentage / `calc()` / math tree needs a definite `cb_h`, else (like
/// `auto`) `None` (§10.5).
pub(crate) fn specified_height(style: &ComputedStyle, cb_h: Option<f32>) -> Option<f32> {
    match &style.height {
        Length::Px(v) => Some(*v),
        Length::Auto | Length::Content(_) => None,
        h => resolve(h, cb_h?),
    }
}

/// E92-M2: the definite content height of a box (one that does not depend on
/// its content), min/max-height applied; `None` when it depends on content.
pub(crate) fn definite_height(style: &ComputedStyle, cb_h: Option<f32>, pb_v: f32) -> Option<f32> {
    let h = content_from_specified(specified_height(style, cb_h)?, style.box_sizing, pb_v);
    Some(clamp_height(h, style, cb_h, pb_v))
}

/// min/max-height clamp of a content height (E13-M1). Only acts when a
/// constraint is set, so default pages stay byte-identical. E92-M2: a
/// percentage resolves against a definite `cb_h`, else acts as `0` / `none`; with no `cb_h`
/// that in a `calc()` is 0 in `min-height`, and `max-height` is `none`.
pub(crate) fn clamp_height(h: f32, style: &ComputedStyle, cb_h: Option<f32>, pb_v: f32) -> f32 {
    if matches!(style.max_height, Length::Auto) && matches!(style.min_height, Length::Auto) {
        return h;
    }
    let min = match (&style.min_height, cb_h) {
        (Length::Percent(_), None) => Length::Auto,
        (l, _) => l.clone(),
    };
    clamp_size(
        h,
        &min,
        &drop_percent(&style.max_height, cb_h),
        cb_h.unwrap_or(0.0),
        style.box_sizing,
        pb_v,
    )
}

/// E92-M2: give `children` (and the boxes on their lines / in their inline
/// boxes, whose containing block is the same block) the containing block
/// height `h`.
fn pass_cb_height(children: &mut [LayoutBox], h: Option<f32>) {
    for c in children {
        c.cb_height = h;
        if c.kind == BoxKind::InlineBox {
            pass_cb_height(&mut c.children, h);
        }
    }
}

/// §3.5 height. Auto → keep accumulated child/inline height; explicit → used.
/// box-sizing folds vertical padding+border into a Px height; min/max-height
/// clamp the content height (E13-M1). E92-M2: percentages resolve against
/// `b.cb_height` when it is definite.
fn calculate_block_height(b: &mut LayoutBox, style: &ComputedStyle, min_h_auto: bool) {
    let pb_v = pb_v(b);
    match specified_height(style, b.cb_height) {
        Some(v) => b.dimensions.content.height = content_from_specified(v, style.box_sizing, pb_v),
        // Auto, or a percentage / calc() / math tree against an indefinite CB.
        None => {
            // content.height already holds the accumulated child/inline height.
            // `aspect-ratio` (E18-M1): height auto ⇒ derive it from the used
            // width (E119-M1: an `auto` width too), before the min/max clamp so
            // an explicit max-height still caps it. With `min-height: auto` and
            // no scrolling, content taller than that grows the box (the
            // automatic content-based minimum, CSS Sizing 4 §5.2).
            let pb_h = b.dimensions.padding.left
                + b.dimensions.padding.right
                + b.dimensions.border.left
                + b.dimensions.border.right;
            if let Some(h) = ratio_height(style, b.dimensions.content.width, pb_h, pb_v) {
                let content = b.dimensions.content.height;
                let auto_min = min_h_auto && !style.overflow.scrolls();
                b.dimensions.content.height = if auto_min { h.max(content) } else { h };
            }
        }
    }
    b.dimensions.content.height =
        clamp_height(b.dimensions.content.height, style, b.cb_height, pb_v);
}

/// A box is positionable iff it is a genuine element-generated box (line,
/// anonymous, text and marker boxes borrow the container's style ref and never
/// carry their own positioning). E90-M4: so is a block-level replaced box (an
/// inline-level one is placed by its line).
pub(crate) fn is_positionable_kind(b: &LayoutBox) -> bool {
    b.replaced_block
        || matches!(
            b.kind,
            BoxKind::BlockContainer | BoxKind::InlineBlock | BoxKind::InlineBox
        )
}

/// Phase 2 (§4.2): re-walk the tree positioning abs/fixed boxes against the
/// nearest positioned ancestor's padding box (`abs_cb`) or, for `fixed`, the
/// nearest transformed one's (`fixed_cb`) or the viewport.
#[allow(clippy::too_many_arguments)]
pub(crate) fn layout_absolutes(
    b: &mut LayoutBox,
    abs_cb: (Rect, Axes),
    viewport: Rect,
    fixed_cb: Option<(Rect, Axes)>,
    styled: &StyledTree,
    doc: &Document,
    m: &dyn TextMeasurer,
    images: &dyn ImageSource,
    cache: &LayoutCache,
    anchors: &HashMap<String, Rect>,
) -> [bool; 3] {
    // E103-M4: returns whether an abs box in this subtree is placed against
    // `abs_cb`, a fixed one against `fixed_cb` (E108-M7), and whether a box in
    // it names or reads an anchor. A box with none of these is `settled`: in a subtree taken from the frame before, every
    // abs / fixed box is where this pass would put it.
    if b.settled {
        return [false; 3];
    }
    b.fill = b.fill.filter(|_| is_normal_flow(&style_of(styled, b))); // (That of the last layout.)
    let style = style_of(styled, b);
    // Only genuine element boxes carry positioning; line/anonymous/text boxes
    // borrow the container's style ref and must be ignored here.
    let positionable = is_positionable_kind(b);
    let is_abs = positionable && style.position == Position::Absolute;
    let is_fixed = positionable && style.position == Position::Fixed;
    let mut reads = [false; 3];

    let node = b.style.node();
    if (is_abs || is_fixed) && matches!(b.style, BoxStyleRef::Node(_)) && (doc.is_popover_open(node) || doc.is_modal(node)) {
        // E209-M10: its static position is the start of the initial containing block
        // (CSS Position 4 §3.1).
        let html = doc.children(doc.root()).iter().find_map(|&n| styled.get(n));
        let (mb, axes) = (b.dimensions.margin_box(), html.map_or_else(Axes::default, Axes::of));
        translate_box(b, viewport.x - mb.x, viewport.y - mb.y);
        b.oof_on_line = true;
        let far = axes.far.map(|far| (f32::from(u8::from(far)), None));
        b.static_align = Some((viewport.width, viewport.height, far));
    }
    match style.position {
        Position::Absolute if positionable => {
            layout_abs_box(b, abs_cb, &style, styled, doc, m, images, cache, anchors)
        }
        Position::Fixed if positionable => {
            let cb = fixed_cb.unwrap_or((viewport, Axes::default()));
            layout_abs_box(b, cb, &style, styled, doc, m, images, cache, anchors)
        }
        _ => {}
    }

    if b.seen_to == Some(f32::NEG_INFINITY) {
        b.children.iter_mut().for_each(|c| crate::clamp::hide(c, (true, true), styled)); // E218-M2
    }

    // The CB this box provides to its abs descendants: its own padding box iff
    // it is positioned or transformed, else inherit the incoming one.
    let (holds_abs, holds_fixed) = b.holds(styled);
    let pad = b.dimensions.padding_box();
    let own = (pad, Axes::of(&style)); // E133-M2
    let child_abs_cb = if holds_abs { own } else { abs_cb };
    let child_fixed_cb = if holds_fixed { Some(own) } else { fixed_cb };
    for c in &mut b.children {
        let cb = c.grid_area.map_or(child_abs_cb, |(a, frame)| {
            (frame.rect_back(grid_area(frame.rect(child_abs_cb.0), a)), child_abs_cb.1)
        });
        let inner = layout_absolutes(
            c, cb, viewport, child_fixed_cb, styled, doc, m, images, cache, anchors,
        );
        (0..3).for_each(|i| reads[i] |= inner[i]);
    }
    reads[0] = is_abs || (reads[0] && !holds_abs);
    reads[1] = (is_fixed && fixed_cb.is_some()) || (reads[1] && !holds_fixed);
    reads[2] |= positionable && style.anchor.is_some();
    b.settled = reads == [false; 3];
    reads
}

/// E221-M4: what is around the size of a box styled `s` on each axis: its margins and, without
/// `border-box`, its borders and padding.
pub(crate) fn around(s: &ComputedStyle, cbw: f32) -> [f32; 2] {
    let of = |margins: [&Length; 2], padding: [&Length; 2], borders: f32| {
        let sum = |l: [&Length; 2]| resolve_or_zero(l[0], cbw) + resolve_or_zero(l[1], cbw);
        sum(margins) + if s.box_sizing == BoxSizing::ContentBox { sum(padding) + borders } else { 0.0 }
    };
    [
        of([&s.margin_left, &s.margin_right], [&s.padding_left, &s.padding_right], s.border_left_width + s.border_right_width),
        of([&s.margin_top, &s.margin_bottom], [&s.padding_top, &s.padding_bottom], s.border_top_width + s.border_bottom_width),
    ]
}

/// Size + position one absolutely/fixed box against containing-block rect `cb`. E208-M2: one
/// with vertical lines in a frame of its own.
#[allow(clippy::too_many_arguments)]
fn layout_abs_box(
    b: &mut LayoutBox,
    (cb, axes): (Rect, Axes),
    s: &ComputedStyle,
    styled: &StyledTree,
    doc: &Document,
    m: &dyn TextMeasurer,
    images: &dyn ImageSource,
    cache: &LayoutCache,
    anchors: &HashMap<String, Rect>,
) {
    // shortcut: anchors are where they are on the page, so is a box that asks for one, which
    // does not shrink to what is between its insets; turn them too when a page needs it.
    match crate::turn::other_frame(b, s, cache).filter(|_| s.anchor.is_none()) {
        Some(to) => {
            let cb = crate::turn::from_page(to, cb, axes);
            crate::turn::within(b, to, doc, cache, |b, styled| {
                let s = style_of(styled, b);
                layout_abs_box_here(b, cb, &s, styled, doc, m, images, cache, anchors);
                b.static_align = None; // (It is there now.)
            });
        }
        None => layout_abs_box_here(b, (cb, axes), s, styled, doc, m, images, cache, anchors),
    }
    if cache.frame.get() != crate::turn::Frame::Page {
        b.static_align = None;
    }
}

#[allow(clippy::too_many_arguments)]
fn layout_abs_box_here(
    b: &mut LayoutBox,
    (cb, axes): (Rect, Axes),
    s: &ComputedStyle,
    styled: &StyledTree,
    doc: &Document,
    m: &dyn TextMeasurer,
    images: &dyn ImageSource,
    cache: &LayoutCache,
    anchors: &HashMap<String, Rect>,
) {
    let cbw = cb.width;
    let cbh = cb.height;
    // E221-M4: `stretch` is up to the insets, or from the static position to the far edge.
    let filled;
    let s = match s.stretches() {
        true => {
            let at = b.dimensions.margin_box();
            let align = b.static_align.unwrap_or_default();
            let size = |from: &Length, to: &Length, of: f32, at: f32, around: f32| {
                let (from, to) = (resolve(from, of), resolve(to, of));
                let start = from.unwrap_or(if to.is_none() && b.oof_on_line { at.max(0.0) } else { 0.0 });
                Some((of - start - to.unwrap_or(0.0) - around).max(0.0))
            };
            // (At the end of its static area it grows the other way.)
            let x = if align.2[0].0 == 1.0 { cb.x + cb.width - at.x - align.0 } else { at.x - cb.x };
            let y = if align.2[1].0 == 1.0 { cb.y + cb.height - at.y - align.1 } else { at.y - cb.y };
            let around = around(s, cbw);
            b.fill = Some([size(&s.left, &s.right, cbw, x, around[0]), size(&s.top, &s.bottom, cbh, y, around[1])]);
            filled = style_of(styled, b);
            &*filled
        }
        false => s,
    };
    // E203-M1: `justify-self` and `align-self` between two insets, on the horizontal and
    // the vertical axis; `None` where the box fills what is between them.
    // shortcut: not for a box with a `position-area`, whose insets stand for its area.
    let areas = s.anchor.as_ref().is_some_and(|a| a.position_area.is_some());
    let aligned_on = |i: usize| {
        let (own, safe) = match i == usize::from(axes.vertical) {
            true => (s.justify_self, s.justify_self_safe),
            false => (s.align_self, s.align_self_safe),
        };
        let own = crate::turn::on_page(own.or(AlignItems::Normal), i, cache);
        Align::of(own, safe, s, axes, i).filter(|_| !areas)
    };
    let own_align = [aligned_on(0), aligned_on(1)];
    // E91-M3: a box on a line or among blocks (E108-M4) sits at its static
    // position (its margin-box origin there) when an axis has no inset.
    let static_pos = b.oof_on_line.then(|| {
        let mb = b.dimensions.margin_box();
        (mb.x, mb.y)
    });
    // E132-M1: aligned in its area once its size is known.
    let (area_w, area_h, aligned) = b.static_align.unwrap_or_default();
    // E132-M2: `safe` is `start` where the box overflows the area.
    let shift = |free: f32, (f, safe): (f32, Option<f32>)| match safe {
        Some(start) if free < 0.0 => free * start,
        _ => free * f,
    };

    // E71-M1: per-side `anchor()` insets, resolved against the referenced
    // anchor's border box (page space) and converted to insets relative to `cb`.
    // `eff_*` = the anchor-derived inset when present, else the normal `Length`.
    // When no `anchor()` is set anywhere, these are all `None` ⇒ the resolution
    // below is byte-identical to the previous `resolve(&s.left, …)` path.
    let (a_top, a_right, a_bottom, a_left) = anchor_insets(s, cb, anchors, s.anchor.as_ref().and_then(|a| a.position_area));

    // E71-M3: `width`/`height: anchor-size(...)` overrides the used size with the
    // referenced anchor's border-box dimension (MVP: used directly as the used
    // CONTENT size, ignoring box-sizing nuance). `None` ⇒ normal resolution.
    let anchor_size_w = anchor_size(s, anchors, false);
    let anchor_size_h = anchor_size(s, anchors, true);

    // E92-M2 (E119-M3: known before the width, which a ratio may take from
    // the height).
    b.cb_height = Some(cbh);
    // E119-M3: an `aspect-ratio` sizes the axis left `auto` from the other:
    // the height (not the insets) once the width is known, the width from a
    // definite height.
    let ratio = !b.replaced_block && box_ratio(s).is_some();
    let ratio_w = ratio && specified_height(s, Some(cbh)).is_some();

    // E209-M10: a table is as large as its rows, also between two insets.
    let table = matches!(s.display, Display::Table | Display::InlineTable);

    // E92-M2: percentages of the height resolve against the padding box (§10.5),
    // and an auto height with `top` and `bottom` set fills it (§10.6.4) and is
    // definite for the children.
    let inset_h = match (
        a_top.or(resolve(&s.top, cbh)),
        a_bottom.or(resolve(&s.bottom, cbh)),
    ) {
        (Some(t), Some(bo))
            if matches!(s.height, Length::Auto)
                && !b.replaced_block
                && !table
                && anchor_size_h.is_none()
                && own_align[1].is_none()
                && (!ratio || own_align[0].is_some() && s.align_self == AlignSelf::Stretch) =>
        {
            let pb_v = s.border_top_width
                + s.border_bottom_width
                + resolve_or_zero(&s.padding_top, cbw)
                + resolve_or_zero(&s.padding_bottom, cbw);
            let m_v = resolve_or_zero(&s.margin_top, cbw) + resolve_or_zero(&s.margin_bottom, cbw);
            Some(clamp_height(
                (cbh - t - bo - m_v - pb_v).max(0.0),
                s,
                Some(cbh),
                pb_v,
            ))
        }
        _ => None,
    };
    // E135-M4: that height is the one its content is measured in for a width.
    let sized = inset_h.map(|h| {
        let mut t = s.clone();
        (t.height, t.box_sizing) = (Length::Px(h), BoxSizing::ContentBox);
        (t.min_height, t.max_height) = (Length::Auto, Length::Auto);
        t
    });
    let fit_style = sized.as_ref().unwrap_or(s);

    // --- width ---
    // The content width an auto `width` takes (a definite `width` goes through
    // the block width rules, box-sizing and min/max included, E13-M1).
    let auto_w = if anchor_size_w.is_some() {
        anchor_size_w
    } else if resolve(&s.width, cbw).is_some() || ratio_w {
        None
    } else {
        match (
            a_left.or(resolve(&s.left, cbw)),
            a_right.or(resolve(&s.right, cbw)),
        ) {
            // E108-M4: only an auto width fills.
            (Some(l), Some(r)) if s.width != Length::Auto || own_align[0].is_some() || table => {
                shrink_to_fit(b, fit_style, cbw, l + r, styled, doc, m, images, cache)
            }
            (Some(l), Some(r)) => {
                let bpm = s.border_left_width
                    + s.border_right_width
                    + resolve_or_zero(&s.padding_left, cbw)
                    + resolve_or_zero(&s.padding_right, cbw)
                    + resolve_or_zero(&s.margin_left, cbw)
                    + resolve_or_zero(&s.margin_right, cbw);
                Some((cbw - l - r - bpm).max(0.0))
            }
            // E89-M2: shrink-to-fit (§10.3.7), less the inset that is set.
            // shortcut: with neither inset set, a child of a flex / grid
            // container or a table takes the containing block's left edge as
            // its static position; upgrade by leaving it where they would.
            (l, r) => shrink_to_fit(
                b,
                fit_style,
                cbw,
                // E133-M1: at the end of its static area it grows to the left.
                l.or(r).unwrap_or(static_pos.map_or(0.0, |(sx, _)| match aligned[0].0 {
                    1.0 => cb.x + cb.width - sx - area_w,
                    _ => sx - cb.x,
                })),
                styled,
                doc,
                m,
                images,
                cache,
            ),
        }
    };

    // Lay the box's own block out at that width against the real containing
    // block (percentage margins / padding resolve against it).
    let containing = Dimensions {
        content: Rect {
            x: cb.x,
            y: cb.y,
            width: cbw,
            height: 0.0,
        },
        ..Dimensions::default()
    };
    let mut local_floats = FloatContext::default(); // abs box is its own BFC
    // E203-M1: a box of vertical lines, which has the width of these otherwise.
    let fills = s.writing_mode.is_vertical()
        && s.width == Length::Auto
        && own_align[0].is_none()
        && !b.replaced_block
        && a_left.or(resolve(&s.left, cbw)).is_some()
        && a_right.or(resolve(&s.right, cbw)).is_some();
    layout_block_sized(
        b,
        containing,
        auto_w.filter(|_| !fills),
        auto_w.filter(|_| fills),
        inset_h,
        styled,
        doc,
        m,
        images,
        &mut local_floats,
        cache,
    );
    // The block rules give the underflow to a margin; insets place this box.
    b.dimensions.margin.left = resolve_or_zero(&s.margin_left, cbw);
    b.dimensions.margin.right = resolve_or_zero(&s.margin_right, cbw);
    // E90-M4: a replaced box was sized by its line rules (an auto width / height
    // is the intrinsic size, §10.3.8, §10.6.5), where a percentage height acts
    // as auto; here it resolves against the padding-box height (§10.5), and an
    // auto width follows the intrinsic ratio (form controls and iframes have none).
    if b.replaced_block && !matches!(s.height, Length::Px(_) | Length::Auto | Length::Content(_)) {
        let d = &mut b.dimensions;
        let pb_v = d.padding.top + d.padding.bottom + d.border.top + d.border.bottom;
        let pb_h = d.padding.left + d.padding.right + d.border.left + d.border.right;
        let h = content_from_specified(resolve_or_zero(&s.height, cbh), s.box_sizing, pb_v);
        let h = clamp_size(h, &s.min_height, &s.max_height, cbh, s.box_sizing, pb_v);
        let ratio = !matches!(b.kind, BoxKind::FormControl | BoxKind::Embed);
        if ratio && matches!(s.width, Length::Auto) && d.content.height > 0.0 {
            let w = d.content.width * h / d.content.height;
            d.content.width = clamp_size(w, &s.min_width, &s.max_width, cbw, s.box_sizing, pb_h);
        }
        d.content.height = h;
    }
    if let Some(h) = inset_h {
        b.dimensions.content.height = h;
    }
    // E71-M3: `height: anchor-size(...)` forces the content height.
    if let Some(h) = anchor_size_h {
        b.dimensions.content.height = h;
    }

    // --- position (by the margin-box top-left) ---
    // Place the box for a given set of `(top,right,bottom,left)` insets.
    let mb = b.dimensions.margin_box();
    let place = |t: Option<f32>, r: Option<f32>, bo: Option<f32>, l: Option<f32>| -> (f32, f32) {
        let x = match (l.or(resolve(&s.left, cbw)), r.or(resolve(&s.right, cbw))) {
            (Some(l), _) => cb.x + l,
            (None, Some(r)) => cb.x + cb.width - r - mb.width,
            // E91-M3, E132-M1
            (None, None) => {
                static_pos.map_or(cb.x, |(sx, _)| sx + shift(area_w - mb.width, aligned[0]))
            }
        };
        let y = match (t.or(resolve(&s.top, cbh)), bo.or(resolve(&s.bottom, cbh))) {
            (Some(t), _) => cb.y + t,
            (None, Some(b_off)) => cb.y + cb.height - b_off - mb.height,
            // E91-M3, E132-M1
            (None, None) => {
                static_pos.map_or(cb.y, |(_, sy)| sy + shift(area_h - mb.height, aligned[1]))
            }
        };
        (x, y)
    };
    let (mut x, mut y) = place(a_top, a_right, a_bottom, a_left);
    // E108-M4: between two insets `auto` margins share what the box leaves
    // (§10.3.7, §10.6.4); it keeps its start edge when it is wider than that.
    // E133-M2: that is the right one in `direction: rtl`.
    let shift = |inset: (Option<f32>, Option<f32>), margin: (&Length, &Length), free: f32| {
        let auto = |l: &Length| matches!(l, Length::Auto);
        let (Some(a), Some(b)) = inset else { return 0.0 };
        match (auto(margin.0), auto(margin.1)) {
            (true, true) => (free - a - b) / 2.0,
            (true, false) => free - a - b,
            _ => 0.0,
        }
    };
    let inset_x = (a_left.or(resolve(&s.left, cbw)), a_right.or(resolve(&s.right, cbw)));
    let inset_y = (a_top.or(resolve(&s.top, cbh)), a_bottom.or(resolve(&s.bottom, cbh)));
    if let (Some(l), Some(r)) = inset_x {
        let free = cbw - mb.width - l - r;
        x += free * share_left(&s.margin_left, &s.margin_right, axes.far[0], free);
    }
    // E208-M2: down a vertical containing block these are the rules of its lines.
    match inset_y {
        (Some(t), Some(bo)) if axes.vertical => {
            let free = cbh - mb.height - t - bo;
            y += free * share_left(&s.margin_top, &s.margin_bottom, axes.far[1], free);
        }
        _ => y += shift(inset_y, (&s.margin_top, &s.margin_bottom), cbh - mb.height),
    }
    // (`auto` margins leave no space to align in.)
    let auto = |l: &Length| matches!(l, Length::Auto);
    let between = |i: usize, inset: (Option<f32>, Option<f32>), margins: [&Length; 2]| match (own_align[i], inset) {
        (Some(a), (Some(from), Some(to))) if !margins.into_iter().any(auto) => Some((a, from, to)),
        _ => None,
    };
    if let Some((a, l, r)) = between(0, inset_x, [&s.margin_left, &s.margin_right]) {
        x = a.place((cb.x + l, cb.x + cbw - r), (cb.x, cb.x + cbw), mb.width);
    }
    if let Some((a, t, bo)) = between(1, inset_y, [&s.margin_top, &s.margin_bottom]) {
        y = a.place((cb.y + t, cb.y + cbh - bo), (cb.y, cb.y + cbh), mb.height);
    }

    // E71-M3: position-try flip-on-overflow (MVP). When flipping is enabled and
    // the first placement overflows the containing block on an axis, recompute
    // the `position-area` insets with that axis's band inverted (Start↔End) and
    // adopt the new placement (a single, non-looping retry).
    if let Some(ad) = s.anchor.as_ref() {
        if (ad.try_flip_block || ad.try_flip_inline) && ad.position_area.is_some() {
            let pa = ad.position_area.unwrap();
            let mb = b.dimensions.margin_box();
            let over_top = y < cb.y;
            let over_bottom = y + mb.height > cb.y + cb.height;
            let over_left = x < cb.x;
            let over_right = x + mb.width > cb.x + cb.width;
            let flip_block = ad.try_flip_block && (over_top || over_bottom);
            let flip_inline = ad.try_flip_inline && (over_left || over_right);
            if flip_block || flip_inline {
                let flip = |bnd: starfish_style::AreaBand| match bnd {
                    starfish_style::AreaBand::Start => starfish_style::AreaBand::End,
                    starfish_style::AreaBand::End => starfish_style::AreaBand::Start,
                    starfish_style::AreaBand::Center => starfish_style::AreaBand::Center,
                };
                let flipped = starfish_style::PositionArea {
                    row: if flip_block { flip(pa.row) } else { pa.row },
                    col: if flip_inline { flip(pa.col) } else { pa.col },
                };
                let (ft, fr, fb, fl) = anchor_insets(s, cb, anchors, Some(flipped));
                let (nx, ny) = place(ft, fr, fb, fl);
                x = nx;
                y = ny;
            }
        }
    }

    let cur = b.dimensions.margin_box();
    translate_box(b, x - cur.x, y - cur.y);
}

/// E71-M3: resolve `width`/`height: anchor-size(...)` to the referenced anchor's
/// border-box dimension (used directly as the used content size — MVP, no
/// box-sizing adjustment). `is_height` selects `size_h` vs `size_w`. `None` when
/// no `anchor-size()` is set or the referenced anchor isn't found.
fn anchor_size(s: &ComputedStyle, anchors: &HashMap<String, Rect>, is_height: bool) -> Option<f32> {
    use starfish_style::AnchorDim;
    let a = s.anchor.as_ref()?;
    let sref = if is_height {
        a.size_h.as_ref()?
    } else {
        a.size_w.as_ref()?
    };
    let name = sref.anchor.as_ref().or(a.default_anchor.as_ref())?;
    let r = anchors.get(name).copied()?;
    let want_height = matches!(
        sref.dim,
        AnchorDim::Height | AnchorDim::Block | AnchorDim::SelfBlock
    );
    Some(if want_height { r.height } else { r.width })
}

/// E71-M1: resolve the `anchor()` insets for `[top, right, bottom, left]` of an
/// abs box against the referenced anchor's border box `r` (page space). Each
/// result is the USED inset relative to the containing block `cb`; `None` when
/// no `anchor()` is set for that side (or its anchor name isn't found). With no
/// anchor state this returns all-`None` and the caller falls back to the normal
/// `Length` resolution — byte-identical to a box without anchoring.
fn anchor_insets(
    s: &ComputedStyle,
    cb: Rect,
    anchors: &HashMap<String, Rect>,
    // E71-M3: the `position-area` to apply (lets the flip retry pass an inverted
    // area). Normally `s.anchor.position_area`; `None` ⇒ no region placement.
    position_area: Option<starfish_style::PositionArea>,
) -> (Option<f32>, Option<f32>, Option<f32>, Option<f32>) {
    let Some(a) = s.anchor.as_ref() else {
        return (None, None, None, None);
    };
    // Look up the anchor rect for side `idx`: its own `anchor` name or the
    // box's `position-anchor` default.
    let rect_for = |idx: usize| -> Option<Rect> {
        let side = a.sides[idx].as_ref()?;
        let name = side.anchor.as_ref().or(a.default_anchor.as_ref())?;
        anchors.get(name).copied()
    };
    // Absolute coordinate along the relevant axis for a side keyword.
    // `lo`/`size` = the anchor box's start edge and extent on that axis.
    let coord = |kw: AnchorSideKw, lo: f32, size: f32| -> f32 {
        match kw {
            AnchorSideKw::Top | AnchorSideKw::Left | AnchorSideKw::Start => lo,
            AnchorSideKw::Bottom | AnchorSideKw::Right | AnchorSideKw::End => lo + size,
            AnchorSideKw::Center => lo + size / 2.0,
            AnchorSideKw::Percent(p) => lo + p / 100.0 * size,
        }
    };

    // top (idx 0): vertical axis → used top inset = anchor_y_abs - cb.y.
    let top = rect_for(0).map(|r| {
        let kw = a.sides[0].as_ref().unwrap().side;
        coord(kw, r.y, r.height) - cb.y
    });
    // right (idx 1): horizontal axis → box right edge at anchor_x → inset from cb's right.
    let right = rect_for(1).map(|r| {
        let kw = a.sides[1].as_ref().unwrap().side;
        (cb.x + cb.width) - coord(kw, r.x, r.width)
    });
    // bottom (idx 2): vertical axis → box bottom edge at anchor_y → inset from cb's bottom.
    let bottom = rect_for(2).map(|r| {
        let kw = a.sides[2].as_ref().unwrap().side;
        (cb.y + cb.height) - coord(kw, r.y, r.height)
    });
    // left (idx 3): horizontal axis → used left inset = anchor_x_abs - cb.x.
    let left = rect_for(3).map(|r| {
        let kw = a.sides[3].as_ref().unwrap().side;
        coord(kw, r.x, r.width) - cb.x
    });

    // E71-M2: `position-area` drives the position when set. It references the
    // `position-anchor` default; if that anchor's rect is found, it overrides
    // the per-axis insets above (MVP: it sets the two relevant edges and leaves
    // the others `None`). When unset, the `anchor()` insets pass through.
    if let (Some(pa), Some(name)) = (position_area.as_ref(), a.default_anchor.as_ref()) {
        if let Some(r) = anchors.get(name).copied() {
            let (pt, pr, pb, pl) = position_area_insets(*pa, cb, r);
            return (pt, pr, pb, pl);
        }
    }
    (top, right, bottom, left)
}

/// E71-M2: compute the used `(top, right, bottom, left)` insets that place an
/// abs box in the `position-area` region around the anchor rect `r` (page
/// space), relative to the containing block `cb`. Each axis is independent:
/// - Block (row): `Start` ⇒ box ABOVE the anchor (bottom edge at `r.y`) → set
///   the `bottom` inset; `End` ⇒ BELOW (top edge at `r.y+r.height`) → set the
///   `top` inset; `Center` ⇒ align block-start to `r.y` → set the `top` inset.
/// - Inline (col): `Start` ⇒ box to the LEFT (right edge at `r.x`) → set the
///   `right` inset; `End` ⇒ to the RIGHT (left edge at `r.x+r.width`) → set the
///   `left` inset; `Center` ⇒ align to `r.x` → set the `left` inset.
fn position_area_insets(
    pa: starfish_style::PositionArea,
    cb: Rect,
    r: Rect,
) -> (Option<f32>, Option<f32>, Option<f32>, Option<f32>) {
    use starfish_style::AreaBand;
    let (mut top, mut right, mut bottom, mut left) = (None, None, None, None);
    match pa.row {
        // ABOVE: box bottom edge at anchor top (r.y) → bottom inset from cb.
        AreaBand::Start => bottom = Some((cb.y + cb.height) - r.y),
        // BELOW: box top edge at anchor bottom (r.y + r.height) → top inset.
        AreaBand::End => top = Some((r.y + r.height) - cb.y),
        // CENTER (MVP): align box top to anchor top (r.y) → top inset.
        AreaBand::Center => top = Some(r.y - cb.y),
    }
    match pa.col {
        // LEFT: box right edge at anchor left (r.x) → right inset from cb.
        AreaBand::Start => right = Some((cb.x + cb.width) - r.x),
        // RIGHT: box left edge at anchor right (r.x + r.width) → left inset.
        AreaBand::End => left = Some((r.x + r.width) - cb.x),
        // CENTER (MVP): align box left to anchor left (r.x) → left inset.
        AreaBand::Center => left = Some(r.x - cb.x),
    }
    (top, right, bottom, left)
}

#[cfg(test)]
mod e89_tests {
    use crate::boxtree::{BoxKind, BoxStyleRef, LayoutBox};
    use crate::dimensions::Dimensions;
    use crate::measure::{NoImages, TextMeasurer};
    use starfish_css::parse_stylesheet;
    use starfish_dom::{Document, NodeId};
    use starfish_html::parse;
    use starfish_style::style_tree;

    /// 10 px per character for deterministic geometry assertions.
    struct Fixed;
    impl TextMeasurer for Fixed {
        fn measure(&self, text: &str, _font: &crate::FontQuery) -> f32 {
            text.chars().count() as f32 * 10.0
        }
    }

    fn run(html: &str, css: &str, vw: f32) -> (Document, LayoutBox) {
        let doc = parse(html);
        let styled = style_tree(&doc, &[parse_stylesheet(css)]);
        let root = crate::layout(&doc, &styled, vw, &Fixed, &NoImages);
        (doc, root)
    }

    fn find_by_id<'a>(doc: &Document, root: &'a LayoutBox, id: &str) -> &'a LayoutBox {
        let mut stack = vec![doc.root()];
        let target: NodeId = std::iter::from_fn(|| {
            let n = stack.pop()?;
            stack.extend(doc.children(n));
            Some(n)
        })
        .find(|&n| doc.get_attribute(n, "id") == Some(id))
        .unwrap_or_else(|| panic!("no element with id={id}"));

        fn walk<'a>(b: &'a LayoutBox, target: NodeId) -> Option<&'a LayoutBox> {
            if b.style == BoxStyleRef::Node(target) && b.kind != BoxKind::LineBox {
                return Some(b);
            }
            b.children.iter().find_map(|c| walk(c, target))
        }
        walk(root, target).unwrap_or_else(|| panic!("no layout box for id={id}"))
    }

    fn dims(doc: &Document, root: &LayoutBox, id: &str) -> Dimensions {
        find_by_id(doc, root, id).dimensions
    }

    #[test]
    fn two_left_floats_sit_side_by_side_at_text_width() {
        let (doc, root) = run(
            "<div><div id=a>float A</div><div id=b>float B</div></div>",
            "body{margin:0} #a,#b{float:left}",
            500.0,
        );
        let a = dims(&doc, &root, "a").margin_box();
        let b = dims(&doc, &root, "b").margin_box();
        assert_eq!(a.width, 70.0);
        assert_eq!(b.width, 70.0);
        assert_eq!(a.y, b.y, "floats should sit on the same row");
        assert_eq!(a.x, 0.0);
        assert_eq!(b.x, 70.0);
    }

    #[test]
    fn inline_block_hugs_block_child() {
        let (doc, root) = run(
            "<div><span id=ib><div>ib block</div></span> after</div>",
            "body{margin:0} #ib{display:inline-block}",
            500.0,
        );
        let ib = dims(&doc, &root, "ib");
        assert_eq!(ib.content.width, 80.0);
        assert_eq!(ib.margin_box().width, 80.0);
    }

    #[test]
    fn abs_pos_right_zero_hugs_text_at_right_edge() {
        let (doc, root) = run(
            "<div id=cb><div id=r>abs right</div><div id=f>fixed</div></div>",
            "body{margin:0} #cb{position:relative;width:400px;height:40px} #r{position:absolute;right:0;top:0} #f{position:fixed;right:10px;top:0}",
            500.0,
        );
        let r = dims(&doc, &root, "r").margin_box();
        assert_eq!(r.width, 90.0);
        assert_eq!(r.x, 310.0);
        assert_eq!(r.x + r.width, 400.0);

        // Fixed positioned box shrinks to fit against viewport width (500px).
        let f = dims(&doc, &root, "f").margin_box();
        assert_eq!(f.width, 50.0);
        assert_eq!(f.x, 440.0);
    }

    #[test]
    fn float_with_long_paragraph_fills_line() {
        let (doc, root) = run(
            "<div><div id=f>one two three four five six seven eight nine ten</div></div>",
            "body{margin:0} #f{float:left;padding:0 10px}",
            200.0,
        );
        let f = dims(&doc, &root, "f");
        // 48 chars = 480px > available (200 - 20 = 180px), so it wraps and fills 180px content.
        assert_eq!(f.content.width, 180.0);
        assert_eq!(f.margin_box().width, 200.0);
    }

    #[test]
    fn shrink_to_fit_clamps_min_max_and_resolves_percent_edges() {
        let (doc, root) = run(
            "<div id=cb>\
                <div id=minf>hi</div>\
                <div id=maxf>abcdefghij</div>\
                <div id=pctf>hi</div>\
                <div id=deff>hi</div>\
                <div id=both>hi</div>\
             </div>",
            "body{margin:0} #cb{position:relative;width:400px}\
             #minf{float:left;min-width:100px}\
             #maxf{float:left;max-width:60px}\
             #pctf{float:left;padding-left:10%;margin-left:5%}\
             #deff{float:left;width:50%}\
             #both{position:absolute;left:20px;right:30px}",
            400.0,
        );
        assert_eq!(dims(&doc, &root, "minf").content.width, 100.0);
        assert_eq!(dims(&doc, &root, "maxf").content.width, 60.0);

        // Percent padding/margin resolve against real CB width (400px), not probe width.
        let pctf = dims(&doc, &root, "pctf");
        assert_eq!(pctf.content.width, 20.0);
        assert_eq!(pctf.padding.left, 40.0);
        assert_eq!(pctf.margin.left, 20.0);

        // Definite percentage width stays 50% of 400px.
        assert_eq!(dims(&doc, &root, "deff").content.width, 200.0);

        // Both left and right set on abs-pos stretches between insets.
        let both = dims(&doc, &root, "both");
        assert_eq!(both.content.width, 350.0);
    }
}

#[cfg(test)]
mod e90_tests {
    use crate::boxtree::{BoxKind, BoxStyleRef, LayoutBox};
    use crate::dimensions::Dimensions;
    use crate::measure::{ImageSource, TextMeasurer};
    use starfish_css::parse_stylesheet;
    use starfish_dom::{Document, NodeId};
    use starfish_html::parse;
    use starfish_style::style_tree;

    struct Fixed;
    impl TextMeasurer for Fixed {
        fn measure(&self, text: &str, _font: &crate::FontQuery) -> f32 {
            text.chars().count() as f32 * 10.0
        }
    }

    /// Every image decodes at 40×20.
    struct Img;
    impl ImageSource for Img {
        fn intrinsic_size(&self, _src: &str) -> Option<(f32, f32)> {
            Some((40.0, 20.0))
        }
    }

    fn run(html: &str, css: &str) -> (Document, LayoutBox) {
        let doc = parse(html);
        let styled = style_tree(&doc, &[parse_stylesheet(css)]);
        let root = crate::layout(&doc, &styled, 500.0, &Fixed, &Img);
        (doc, root)
    }

    fn dims(doc: &Document, root: &LayoutBox, id: &str) -> Dimensions {
        let mut stack = vec![doc.root()];
        let target: NodeId = std::iter::from_fn(|| {
            let n = stack.pop()?;
            stack.extend(doc.children(n));
            Some(n)
        })
        .find(|&n| doc.get_attribute(n, "id") == Some(id))
        .unwrap_or_else(|| panic!("no element with id={id}"));
        fn walk(b: &LayoutBox, target: NodeId) -> Option<&LayoutBox> {
            if b.style == BoxStyleRef::Node(target) && b.kind != BoxKind::LineBox {
                return Some(b);
            }
            b.children.iter().find_map(|c| walk(c, target))
        }
        walk(root, target)
            .unwrap_or_else(|| panic!("no layout box for id={id}"))
            .dimensions
    }

    #[test]
    fn abs_checkbox_covers_relative_parent_without_flow_space() {
        let (doc, root) = run(
            "<div id=p><input id=c type=checkbox><label>menu</label></div><p id=n>next</p>",
            "body,p{margin:0} #p{position:relative;width:200px}\
             #c{position:absolute;top:0;left:0;width:100%;height:100%;margin:0}",
        );
        let p = dims(&doc, &root, "p");
        let c = dims(&doc, &root, "c").border_box();
        assert!(p.content.height > 0.0 && p.content.height < 30.0, "{p:?}");
        assert_eq!(c, p.padding_box());
        assert_eq!(dims(&doc, &root, "n").margin_box().y, p.margin_box().height);
    }

    // E108-M7
    #[test]
    fn a_transformed_box_holds_absolute_and_fixed_boxes() {
        for (style, holds) in [
            ("", false),
            ("transform: scale(1)", true),
            ("translate: 1px", true),
            ("filter: blur(1px)", true),
            ("contain: paint", true),
            ("opacity: .5", false),
        ] {
            let css = format!(
                "body{{margin:0}} #h{{margin:30px;{style}}} #a,#f{{left:5px;top:5px}} \
                 #a{{position:absolute}} #f{{position:fixed}}"
            );
            let (doc, root) = run("<div id=h><p><b id=a></b><b id=f></b></p></div>", &css);
            let at = if holds { 35.0 } else { 5.0 };
            for id in ["a", "f"] {
                let c = dims(&doc, &root, id).content;
                assert_eq!((c.x, c.y), (at, at), "{id}: {style}");
            }
        }
    }

    #[test]
    fn abs_img_fills_containing_block_and_auto_size_is_intrinsic() {
        let (doc, root) = run(
            "<div id=q><img id=i src=a><img id=j src=b><img id=v src=c></div><p id=n>next</p>",
            "body,p{margin:0} #q{position:relative;width:200px;height:100px;padding:5px}\
             #i{position:absolute;top:0;left:0;width:100%;height:100%}\
             #j{position:absolute;top:10px;right:10px}\
             #v{position:absolute;top:0;left:0;height:50%}",
        );
        let q = dims(&doc, &root, "q").padding_box();
        assert_eq!(dims(&doc, &root, "i").border_box(), q);
        let j = dims(&doc, &root, "j").content;
        assert_eq!((j.width, j.height), (40.0, 20.0));
        assert_eq!((j.x, j.y), (q.x + q.width - 10.0 - 40.0, 10.0));
        // A percentage height against the padding box; the auto width keeps the ratio.
        let v = dims(&doc, &root, "v").content;
        assert_eq!((v.width, v.height), (110.0, 55.0));
        assert_eq!(dims(&doc, &root, "n").margin_box().y, 110.0);
    }

    /// E135-M4: the width a replaced element with percentages gives its
    /// shrink-to-fit container (an image is 40x20 here).
    #[test]
    fn replaced_percentages_in_a_shrink_to_fit_width() {
        let w = |outer: &str, img: &str| {
            let html = format!(
                "<div style='position:relative;width:200px;height:100px'>\
                 <div id=c style='{outer}'><img src=a style='{img}'></div></div>"
            );
            let (doc, root) = run(&html, "body{margin:0} img{display:block}");
            dims(&doc, &root, "c").content.width
        };
        // The height two insets give is definite: 100px of it is 200px across.
        assert_eq!(w("position:absolute;top:0;bottom:50px", "height:100%"), 100.0);
        // A percentage padding is of the container's width (50px), here.
        let bb = "float:left;box-sizing:border-box;height:100%;padding-top:25%";
        assert_eq!(w(bb, "height:100%"), 100.0);
        // A percentage width is `auto` for the max-content size.
        assert_eq!(w("float:left", "width:100%"), 40.0);
        assert_eq!(w("float:left;height:50px", "width:100%;height:100%"), 100.0);
        assert_eq!(w("width:min-content", "width:100%"), 0.0);
    }

    #[test]
    fn in_flow_percent_height_in_auto_height_parent_is_auto() {
        let (doc, root) = run(
            "<div id=r><input id=f type=checkbox><input id=t><input id=t0></div>",
            "body{margin:0} #r{width:200px} input{margin:0}\
             #f{width:100%;height:100%} #t{height:100%}",
        );
        let f = dims(&doc, &root, "f").content;
        assert_eq!((f.width, f.height), (200.0, 13.0));
        assert_eq!(
            dims(&doc, &root, "t").content.height,
            dims(&doc, &root, "t0").content.height
        );
    }

    #[test]
    fn floated_replaced_elements_leave_the_line() {
        let (doc, root) = run(
            "<div><img id=k src=a><input id=t type=checkbox>text</div>",
            "body{margin:0} div{width:300px} #k{float:right} #t{float:left;margin:0}",
        );
        let k = dims(&doc, &root, "k").margin_box();
        assert_eq!((k.x, k.y, k.width), (260.0, 0.0, 40.0));
        let t = dims(&doc, &root, "t").margin_box();
        assert_eq!((t.x, t.y), (0.0, 0.0));
    }
}

#[cfg(test)]
mod e92_tests {
    use crate::boxtree::{BoxKind, BoxStyleRef, LayoutBox};
    use crate::dimensions::Dimensions;
    use crate::measure::{NoImages, TextMeasurer};
    use starfish_css::parse_stylesheet;
    use starfish_dom::{Document, NodeId};
    use starfish_html::parse;
    use starfish_style::{style_tree, Viewport};

    struct Fixed;
    impl TextMeasurer for Fixed {
        fn measure(&self, text: &str, _font: &crate::FontQuery) -> f32 {
            text.chars().count() as f32 * 10.0
        }
    }

    fn run(html: &str, css: &str) -> (Document, LayoutBox) {
        let doc = parse(html);
        let styled = style_tree(&doc, &[parse_stylesheet(css)]);
        let root = crate::layout(&doc, &styled, 500.0, &Fixed, &NoImages);
        (doc, root)
    }

    fn dims(doc: &Document, root: &LayoutBox, id: &str) -> Dimensions {
        let mut stack = vec![doc.root()];
        let target: NodeId = std::iter::from_fn(|| {
            let n = stack.pop()?;
            stack.extend(doc.children(n));
            Some(n)
        })
        .find(|&n| doc.get_attribute(n, "id") == Some(id))
        .unwrap_or_else(|| panic!("no element with id={id}"));
        fn walk(b: &LayoutBox, target: NodeId) -> Option<&LayoutBox> {
            if b.style == BoxStyleRef::Node(target) && b.kind != BoxKind::LineBox {
                return Some(b);
            }
            b.children.iter().find_map(|c| walk(c, target))
        }
        walk(root, target)
            .unwrap_or_else(|| panic!("no layout box for id={id}"))
            .dimensions
    }

    fn height(html: &str, css: &str, id: &str) -> f32 {
        let (doc, root) = run(html, css);
        dims(&doc, &root, id).content.height
    }

    #[test]
    fn percent_height_of_px_parent_resolves() {
        let h = |inner: &str| {
            height(
                &format!("<div style='height:300px'>x<div id=c style='{inner}'>y</div></div>"),
                "",
                "c",
            )
        };
        assert_eq!(h("height:100%"), 300.0);
        assert_eq!(h("height:calc(50% + 10px)"), 160.0);
        assert_eq!(h("height:50%;box-sizing:border-box;padding:5px"), 140.0);
        // A percentage of a percentage of a definite height.
        assert_eq!(
            height(
                "<div style='height:200px'><div style='height:50%'><div id=c style='height:50%'>\
                 </div></div></div>",
                "",
                "c",
            ),
            50.0
        );
    }

    #[test]
    fn html_body_full_height_is_the_vh_viewport() {
        let vh = Viewport::from_width(500.0).height;
        let (doc, root) = run(
            "<body><div id=c style='height:50%'></div></body>",
            "html,body{height:100%;margin:0}",
        );
        assert_eq!(dims(&doc, &root, "c").content.height, vh / 2.0);
        assert_eq!(root.dimensions.content.height, vh);
        // Content taller than the definite root still extends the page.
        let css = "html,body{height:100%;margin:0}";
        let (doc, root) = run("<body><div style='height:2000px'></div></body>", css);
        let styled = style_tree(&doc, &[parse_stylesheet(css)]);
        assert_eq!(root.page_extent(&styled, (0.0, 0.0)).1, 2000.0);
    }

    /// E108-M4: `min-content`, `max-content` and `fit-content` widths.
    #[test]
    fn content_sizing_keywords() {
        // "ab cdef": min-content 40, max-content 70.
        let css = "body{margin:0} div{font-size:10px}";
        let at = |body: &str| {
            let (doc, root) = run(body, css);
            let c = dims(&doc, &root, "c").content;
            (c.x, c.width)
        };
        let block = |style: &str, w: f32| {
            at(&format!("<div style='width:{w}px'><div id=c style='{style}'>ab cdef</div></div>"))
        };
        assert_eq!(block("width:min-content", 300.0).1, 40.0);
        assert_eq!(block("width:max-content", 50.0).1, 70.0);
        assert_eq!(block("width:fit-content", 300.0).1, 70.0);
        assert_eq!(block("width:fit-content", 50.0).1, 50.0);
        assert_eq!(block("width:fit-content", 20.0).1, 40.0);
        assert_eq!(block("width:10px;min-width:min-content", 300.0).1, 40.0);
        assert_eq!(block("max-width:max-content", 300.0).1, 70.0);
        assert_eq!(block("width:max-content;box-sizing:border-box;padding:5px", 300.0).1, 70.0);
        assert_eq!(block("width:fit-content;margin:0 auto", 170.0), (50.0, 70.0));
        let flex = |style: &str| {
            at(&format!("<div style='display:flex'><div id=c style='{style}'>ab cdef</div></div>"))
        };
        assert_eq!(flex("width:min-content").1, 40.0);
        assert_eq!(flex("width:200px;flex-basis:max-content").1, 70.0);
        let grid = "<div style='display:grid;grid-template-columns:50px'>\
                    <div id=c style='width:max-content'>ab cdef</div></div>";
        assert_eq!(at(grid).1, 70.0);
        // A modal dialog's box: centred at its content's size.
        let (doc, root) = run(
            "<div id=c style='position:absolute;inset:0;margin:auto;width:fit-content;\
             height:fit-content'>ab cdef<p style='margin:0;height:20px'></p></div>",
            css,
        );
        let c = dims(&doc, &root, "c").content;
        assert_eq!((c.x, c.width), (215.0, 70.0));
        assert_eq!(c.y, (Viewport::from_width(500.0).height - c.height) / 2.0);
    }

    /// E135-M3: the same as limits of a definite height.
    #[test]
    fn content_sizing_keywords_limit_a_height() {
        let h = |style: &str| {
            let p = "<p style='margin:0;height:30px'></p>";
            let html = format!("<div id=c style='{style}'>{p}</div>");
            let (doc, root) = run(&html, "body{margin:0}");
            dims(&doc, &root, "c").content.height
        };
        for k in ["min-content", "max-content", "fit-content"] {
            assert_eq!(h(&format!("height:10px;min-height:{k}")), 30.0);
            assert_eq!(h(&format!("height:90px;max-height:{k}")), 30.0);
            assert_eq!(h(&format!("height:50px;min-height:{k}")), 50.0);
            assert_eq!(h(&format!("max-height:{k}")), 30.0);
        }
        let bb = "box-sizing:border-box;padding:5px 0;";
        assert_eq!(h(&format!("{bb}height:90px;max-height:max-content")), 30.0);
        assert_eq!(h("display:flex;height:90px;max-height:max-content"), 30.0);
        let grid = "display:grid;grid-template-rows:40px;";
        assert_eq!(h(&format!("{grid}height:0;min-height:max-content")), 40.0);
        assert_eq!(h("position:absolute;height:90px;max-height:min-content"), 30.0);
    }

    /// E108-M4: a float or an abs box between words does not end their line.
    #[test]
    fn out_of_flow_boxes_do_not_end_the_line() {
        let css = "body{margin:0} div{font-size:10px;line-height:10px} \
                   i{float:right;width:20px;height:5px} b{position:absolute;width:5px;height:5px}";
        let (doc, root) = run("<div id=c>ab<i id=f></i><b id=p></b> cd</div>", css);
        assert_eq!(dims(&doc, &root, "c").content.height, 10.0);
        assert_eq!((dims(&doc, &root, "f").content.x, dims(&doc, &root, "f").content.y), (480.0, 0.0));
        assert_eq!((dims(&doc, &root, "p").content.x, dims(&doc, &root, "p").content.y), (20.0, 0.0));
    }

    /// E108-M4: `::before` / `::after` make boxes of their own `display`.
    #[test]
    fn pseudo_elements_are_laid_out_by_their_display() {
        let css = "body{margin:0} div,li{font-size:10px;line-height:10px} i{float:left;height:30px} \
                   .fix::after{content:'';display:block;clear:both} \
                   .bar::before{content:'';display:block;height:7px} \
                   #li::before{content:'';position:absolute;width:5px;height:5px}";
        let (doc, root) = run(
            "<div id=f class=fix><i>a</i></div><div id=t class=fix>a<i>b</i></div>\
             <div id=b class=bar>a<span id=s>b</span></div><ul><li id=li>a</li></ul>",
            css,
        );
        let height = |id| dims(&doc, &root, id).content.height;
        assert_eq!([height("f"), height("t"), height("b"), height("li")], [30.0, 30.0, 17.0, 10.0]);
        assert_eq!(dims(&doc, &root, "s").content.y, 67.0);
    }

    /// E108-M4: an abs box among blocks, in or out of its containing block.
    #[test]
    fn abs_box_among_blocks_keeps_its_static_position() {
        let (doc, root) = run(
            "<body><div style='height:30px'></div><div id=a></div><div id=b></div>\
             <div style='position:relative;padding:5px'><p></p><div id=c></div></div></body>",
            "body{margin:10px} p{margin:0;height:7px} \
             div[id]{position:absolute;width:4px;height:4px} #b{top:3px}",
        );
        let at = |id| (dims(&doc, &root, id).content.x, dims(&doc, &root, id).content.y);
        assert_eq!([at("a"), at("b"), at("c")], [(10.0, 40.0), (10.0, 3.0), (15.0, 52.0)]);
    }

    /// E133-M1: an inline-level one where a line would start: beside the floats,
    /// by `text-align`; in rtl its right edge is at the static position.
    #[test]
    fn abs_box_takes_its_static_position_from_floats_alignment_and_direction() {
        let at = |css: &str, display: &str| {
            let html = format!(
                "<body><div style='{css}'><p></p><div style='float:left;width:30px;height:9px'>\
                 </div><div id=a style='display:{display}'></div></div></body>"
            );
            let css = "body{margin:0} p{margin:0;height:7px} #a{position:absolute;width:10px}";
            let (doc, root) = run(&html, css);
            dims(&doc, &root, "a").content.x
        };
        assert_eq!(at("width:100px", "inline"), 30.0);
        assert_eq!(at("width:100px;text-align:center", "inline-block"), 65.0);
        assert_eq!(at("width:100px;text-align:center", "block"), 0.0);
        assert_eq!(at("width:100px;direction:rtl", "inline"), 90.0);
        assert_eq!(at("width:100px;direction:rtl;text-align:left", "inline"), 20.0);
        assert_eq!(at("width:100px;direction:rtl;text-align:left", "block"), 90.0);
        let (doc, root) = run(
            "<body style='width:100px;direction:rtl'>x<div id=a>y</div></body>",
            "body{margin:0} #a{position:absolute}",
        );
        let a = dims(&doc, &root, "a").content;
        // (E208-M2: the direction of the body is the page's, which has it at the right.)
        assert_eq!(a.x + a.width, 500.0);
    }

    /// E133-M2: over-constrained boxes keep their right edge in `direction: rtl`.
    #[test]
    fn the_left_side_gives_way_in_a_rtl_containing_block() {
        let x = |css: &str| {
            let html = format!("<body><div id=p><div id=a style='{css}'></div></div></body>");
            let css = "body{margin:0} #p{width:100px;position:relative;direction:rtl} \
                       #a{width:20px;height:5px;direction:ltr}";
            let (doc, root) = run(&html, css);
            dims(&doc, &root, "a").content.x
        };
        assert_eq!(x(""), 80.0);
        assert_eq!(x("margin:0 7px"), 73.0);
        assert_eq!(x("margin:0 auto"), 40.0);
        assert_eq!(x("margin:0 auto 0 5px"), 5.0);
        assert_eq!(x("width:120px"), -20.0);
        assert_eq!(x("display:table"), 80.0);
        assert_eq!(x("position:relative;left:3px;right:1px"), 79.0);
        assert_eq!(x("position:absolute;left:10px;right:10px"), 70.0);
        assert_eq!(x("position:absolute;left:45px;right:45px;margin:0 auto"), 35.0);
    }

    /// E133-M3: `clear` moves a float down; one too wide for its containing
    /// block goes down only for a float it would run into.
    #[test]
    fn floats_clear_and_stick_out() {
        let at = |html: &str| {
            let css = "body{margin:0;width:200px} i{float:left;width:10px;height:10px}";
            let (doc, root) = run(&format!("<body>{html}</body>"), css);
            let c = dims(&doc, &root, "a").content;
            (c.x, c.y)
        };
        assert_eq!(at("<i></i><i id=a style='clear:left'></i>"), (0.0, 10.0));
        assert_eq!(at("<i></i><i id=a style='clear:right'></i>"), (10.0, 0.0));
        let wide = |w: u32| {
            at(&format!(
                "<i style='float:right'></i>\
                 <div style='width:150px'><i id=a style='width:{w}px'></i></div>"
            ))
        };
        assert_eq!(wide(190), (0.0, 0.0));
        assert_eq!(wide(191), (0.0, 10.0));
    }

    /// E133-M4: a box with a flow of its own is clear of the floats along all
    /// of its height, and goes below them when it comes out too wide.
    #[test]
    fn a_box_with_its_own_flow_fits_beside_floats_at_its_height() {
        let at = |css: &str| {
            let html = format!(
                "<body><i></i><i style='clear:left;width:50px'></i>\
                 <div id=a style='overflow:hidden;{css}'><p></p></div></body>"
            );
            let css = "body{margin:0;width:100px} i{float:left;width:10px;height:10px} \
                       p{margin:0;width:60px;height:4px}";
            let (doc, root) = run(&html, css);
            let c = dims(&doc, &root, "a").content;
            (c.x, c.y, c.width)
        };
        assert_eq!(at("height:10px"), (10.0, 0.0, 90.0));
        assert_eq!(at("height:11px"), (50.0, 0.0, 50.0));
        assert_eq!(at("height:11px;width:60px"), (0.0, 20.0, 60.0));
        assert_eq!(at("display:table;height:11px"), (0.0, 20.0, 60.0));
        assert_eq!(at("height:11px;width:20px;margin:0 auto"), (65.0, 0.0, 20.0));
        assert_eq!(at("height:20px;margin-top:-10px;width:60px"), (10.0, -10.0, 60.0));
    }

    /// E133-M5: so is a line, and one with nothing narrow enough goes below.
    #[test]
    fn a_line_fits_beside_floats_at_its_height() {
        let at = |w: u32, h: u32| {
            let html = format!(
                "<body><i></i><i style='clear:left;width:50px'></i>\
                 <b></b><b id=a style='width:{w}px;height:{h}px'></b></body>"
            );
            let css = "body{margin:0;width:100px;line-height:5px} b{display:inline-block} \
                       i{float:left;width:10px;height:10px} b{vertical-align:top}";
            let (doc, root) = run(&html, css);
            let c = dims(&doc, &root, "a").content;
            (c.x, c.y)
        };
        assert_eq!(at(90, 10), (10.0, 0.0));
        assert_eq!(at(50, 11), (50.0, 0.0));
        assert_eq!(at(60, 11), (0.0, 20.0));
        assert_eq!(at(120, 5), (0.0, 20.0));
    }

    #[test]
    fn min_max_height_percentages_resolve_against_a_definite_parent() {
        let css = "#p{height:200px}";
        assert_eq!(
            height(
                "<div id=p><div id=c style='min-height:50%'></div></div>",
                css,
                "c"
            ),
            100.0
        );
        assert_eq!(
            height(
                "<div id=p><div id=c style='max-height:25%'><div style='height:90px'></div>\
                 </div></div>",
                css,
                "c"
            ),
            50.0
        );
        // An auto-height parent: `min-height` acts as 0 and the box stays content-high.
        assert_eq!(
            height(
                "<div><div id=c style='min-height:50%'></div></div>",
                "",
                "c"
            ),
            0.0
        );
    }

    #[test]
    fn inline_block_and_float_percent_heights_resolve() {
        let css = "#p{height:120px}";
        let html = "<div id=p><span><b id=i style='display:inline-block;height:100%'></b></span>\
                    <i id=f style='float:left;height:50%'></i></div>";
        assert_eq!(height(html, css, "i"), 120.0);
        assert_eq!(height(html, css, "f"), 60.0);
    }

    #[test]
    fn abs_percent_and_inset_heights_resolve_against_the_padding_box() {
        let (doc, root) = run(
            "<div id=p><div id=a></div><div id=b><div id=c style='height:100%'></div></div></div>",
            "body{margin:0} #p{position:relative;height:100px;padding:10px}\
             #a{position:absolute;height:50%} #b{position:absolute;top:10px;bottom:20px}",
        );
        assert_eq!(dims(&doc, &root, "a").content.height, 60.0);
        assert_eq!(dims(&doc, &root, "b").content.height, 90.0);
        assert_eq!(dims(&doc, &root, "c").content.height, 90.0);
    }
}

#[cfg(test)]
mod e203_tests {
    use super::{Align, content_shift};
    use starfish_style::JustifyContent;

    /// E203-M2, -M3
    #[test]
    fn blocks_are_aligned() {
        let content = crate::grid::e93_tests::content;
        let x = |css: &str, parent: &str| {
            let r = content(&format!("<div style='width:100px;{parent}'><p id=a style='margin:0 10px;{css}'><b style='display:block;width:20px;height:5px'></b></p></div>"), "a");
            (r.x, r.width)
        };
        assert_eq!(x("", ""), (10.0, 80.0));
        assert_eq!(x("justify-self:center", ""), (40.0, 20.0));
        assert_eq!(x("justify-self:self-end;width:30px", ""), (60.0, 30.0));
        assert_eq!(x("justify-self:start", "direction:rtl"), (70.0, 20.0));
        assert_eq!(x("", "justify-items:right"), (70.0, 20.0));
        assert_eq!(x("justify-self:end;width:200px", "").0, -110.0);
        assert_eq!(x("justify-self:safe end;width:200px", "").0, 10.0);
        let html = "<div style='height:50px;align-content:end'><p id=a style='margin:4px 0;height:10px'></p></div>";
        assert_eq!(content(html, "a").y, 36.0);
        let html = "<div style='position:relative;height:50px'><p id=a style='position:absolute;inset:0;margin:0;place-self:center end;width:9px'><b style='display:block;height:10px'></b></p></div>";
        assert_eq!((content(html, "a").x, content(html, "a").y, content(html, "a").height), (491.0, 20.0, 10.0));
    }

    /// CSS Align 3 §4.4.1: between insets a box that does not fit takes the room outside
    /// of them, then keeps its start.
    #[test]
    fn a_box_too_long_for_its_insets() {
        let center = Align { part: 0.5, safe: None, far: false, fill: false };
        let at = |a: Align, size| a.place((20.0, 90.0), (0.0, 100.0), size);
        assert_eq!([20.0, 80.0, 95.0, 120.0].map(|s| at(center, s)), [45.0, 15.0, 5.0, 0.0]);
        assert_eq!(at(Align { far: true, ..center }, 120.0), -20.0);
        assert_eq!(at(Align { safe: Some(true), ..center }, 120.0), 20.0);
        assert_eq!(at(Align { safe: Some(false), ..center }, 120.0), -5.0);
        assert_eq!([true, false].map(|safe| content_shift(JustifyContent::Center, safe, -10.0)), [0.0, -5.0]);
    }
}
