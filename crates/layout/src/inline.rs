//! Inline layout (§4): greedy word-wrap into `LineBox` children with `TextRun`
//! fragments. text-align Left/Center/Right honored (Justify → Left).

use starfish_dom::{Document, NodeId};
use starfish_style::{
    AlignItems,
    ClipShape, ComputedStyle, Direction, Display, HangingPunctuation, RunForm, Hyphens, Length, LineBreak, LineHeight, ListStylePosition, Overflow, OverflowWrap, Position,
    StyledTree, TabSize, TextAlign, TextJustify, TextOverflow, TextWrap, UnicodeBidi, VerticalAlign, WhiteSpace,
    TextSpacingTrim, WordBreak, WritingMode,
};

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use crate::block::{
    clamp_size, content_from_specified, layout_inline_block, place_float, relative_offset, resolve, resolve_or_zero,
};
use crate::boxtree::{is_normal_flow, is_out_of_flow, style_of, BoxKind, BoxStyleRef, LayoutBox};
use crate::breaks::{self, Rules};
use crate::cache::LayoutCache;
use crate::dimensions::{Dimensions, Rect};
use crate::float::FloatContext;
use crate::intrinsic::edge_base;
use crate::measure::{FontQuery, ImageSource, NaturalSize, LineMetrics, TextMeasurer};
use crate::turn::{self, Frame};

/// Used line-height in px for a style in a font (§4.3).
pub fn used_line_height(style: &ComputedStyle, lm: &LineMetrics) -> f32 {
    match style.line_height {
        LineHeight::Px(v) => v,
        LineHeight::Number(n) => n * style.font_size,
        LineHeight::Normal => lm.normal_line_height(),
    }
}

/// E237-M4: what hangs at the start of the first line, at the end of the last one and at the
/// end of any line (CSS Text 3 §8.2).
fn opens(c: char) -> bool {
    use unicode_properties::{GeneralCategory as C, UnicodeGeneralCategory};
    let of = |c: char| matches!(c.general_category(), C::OpenPunctuation | C::InitialPunctuation | C::FinalPunctuation);
    matches!(c, '"' | '\'' | '\u{3000}') || of(c)
}

fn closes(c: char) -> bool {
    use unicode_properties::{GeneralCategory as C, UnicodeGeneralCategory};
    let of = |c: char| matches!(c.general_category(), C::ClosePunctuation | C::InitialPunctuation | C::FinalPunctuation);
    matches!(c, '"' | '\'') || of(c)
}

fn stops(c: char) -> bool {
    ",.\u{60C}\u{6D4}、。，．﹐﹑﹒｡､".contains(c)
}

/// One placed item on a line, before it is committed to a `LineBox`.
#[derive(Clone)]
pub(crate) enum PlacedItem {
    /// A word fragment → becomes a `TextRun`.
    Word {
        text: String,
        style_ref: BoxStyleRef,
        /// The top of its content area from the line's (`Aligner::line`).
        y: f32,
        /// x relative to the inline container's content origin.
        x: f32,
        width: f32,
        /// Count of spaces logically before this word (for bidi re-x, §5).
        spaces_before: u16,
        /// Width of one inter-word space (incl. word-spacing) for this run.
        space_w: f32,
        /// E140-M2: see `LayoutBox::form`.
        form: RunForm,
        /// E159-M2: the element whose text the spaces before it are from.
        space_from: Option<NodeId>,
    },
    /// A pre-laid-out inline-block sub-box (its index into `atomics`).
    Atomic {
        atom: usize,
        /// Its margin-box height.
        height: f32,
        /// The top of its margin box from the line's.
        y: f32,
        /// x of the atom's margin-box left, relative to the content origin.
        x: f32,
        /// margin-box width (advance on the line).
        width: f32,
        space_from: Option<NodeId>,
    },
}

impl PlacedItem {
    fn width(&self) -> f32 {
        let (PlacedItem::Word { width, .. } | PlacedItem::Atomic { width, .. }) = self;
        *width
    }

    pub fn right_edge(&self) -> f32 {
        match self {
            PlacedItem::Word { x, width, .. } | PlacedItem::Atomic { x, width, .. } => x + width,
        }
    }
}

/// One line of an inline formatting context, its items placed.
struct Line {
    items: Vec<PlacedItem>,
    /// The band between the floats, from the container's content edge.
    start: f32,
    avail: f32,
    y: f32,
    height: f32,
    /// The root inline box's baseline from the line's top.
    baseline: f32,
    /// Ended by a forced break.
    forced: bool,
    /// The top of each decorated inline box's content area from the line's top.
    deco_ys: Vec<f32>,
    /// E218-M3: which of the collected items each of `items` is from.
    from: Vec<usize>,
}

/// A measurable inline item collected from the flattened inline subtree.
#[derive(Clone)]
pub(crate) enum CollectedItem {
    /// A word with the metadata needed to measure it and decide how many
    /// spaces precede it (0 = no gap; 1 = a collapsed space; >1 only in
    /// `pre`/`pre-wrap` where runs of spaces are preserved).
    Word {
        text: String,
        style_ref: BoxStyleRef,
        font_size: f32,
        /// Count of spaces immediately before this word (E6-M3 §2.3).
        spaces_before: u16,
        /// letter-spacing px for this run (E6-M3 §4).
        letter_spacing: f32,
        /// word-spacing px for this run (E6-M3 §4).
        word_spacing: f32,
        /// E108-M7: the run a collapsed space before this word is from, when
        /// not the word's own.
        space_from: Option<BoxStyleRef>,
        /// E140-M2: one fullwidth mark, half width beside its neighbour; E237-M6: and what it joins.
        form: RunForm,
        /// E237-M3: the space of `text-autospace` before it on a line, in ems.
        gap: f32,
    },
    /// A preserved hard line break (`\n` in pre/pre-wrap/pre-line, E6-M3 §2.3).
    ForcedBreak,
    /// A preserved tab (`\t` in pre/pre-wrap/break-spaces, E22-M1 tab-size).
    /// Advances the inline cursor to the next tab stop. Carries `font_size` so
    /// the `Number(n)` tab width can be resolved against the run's `'0'` advance.
    Tab {
        style_ref: BoxStyleRef,
        font_size: f32,
        letter_spacing: f32,
        word_spacing: f32,
    },
    /// A pre-laid-out inline-block; index into the side `atomics` Vec, plus its
    /// margin-box width / height.
    Atomic {
        atom: usize,
        width: f32,
        height: f32,
        /// The run the space before it is from.
        space_before: Option<BoxStyleRef>,
    },
}

/// E115-M3: `item` on a first line: the text of an element with a first-line
/// style (`StyledTree::derive_first_lines`) in that style.
fn first_line_item(item: &CollectedItem, styled: &StyledTree) -> CollectedItem {
    let on = |r: &BoxStyleRef| match r {
        BoxStyleRef::Node(id) | BoxStyleRef::Anonymous(id) => {
            let side = starfish_style::PseudoElement::FirstLine;
            let style = styled.pseudo_style(*id, side.clone())?;
            Some((BoxStyleRef::Generated { origin: *id, side }, style))
        }
        BoxStyleRef::Generated { .. } => None,
    };
    let mut item = item.clone();
    match &mut item {
        CollectedItem::Word {
            style_ref,
            font_size,
            letter_spacing,
            word_spacing,
            ..
        }
        | CollectedItem::Tab {
            style_ref,
            font_size,
            letter_spacing,
            word_spacing,
            ..
        } => {
            if let Some((r, s)) = on(style_ref) {
                *style_ref = r;
                (*font_size, *letter_spacing, *word_spacing) =
                    (s.font_size, s.letter_spacing, s.word_spacing);
            }
        }
        _ => {}
    }
    if let CollectedItem::Word {
        space_from: Some(f),
        ..
    } = &mut item
    {
        if let Some((r, _)) = on(f) {
            *f = r;
        }
    }
    item
}
/// E108-M7: for the text of a disc, circle or square marker in a font of this
/// ascent: how far it starts before an outside marker's item (less 7px) and its
/// size, both those of Chrome.
pub fn marker_symbol(text: &str, ascent: f32) -> Option<(f32, f32)> {
    let offset = (ascent.round() * 2.0 / 3.0).floor();
    matches!(text, "\u{2022}" | "\u{25E6}" | "\u{25AA}").then_some((offset, ((offset + 1.0) / 2.0).floor()))
}

/// E236-M5: the `unicode-bidi` and the direction of the marker with this style in `around`.
fn marker_way(r: &BoxStyleRef, styled: &StyledTree, around: &ComputedStyle) -> (UnicodeBidi, Direction) {
    match r {
        BoxStyleRef::Generated { side: starfish_style::PseudoElement::Marker, .. } => {
            let s = lookup_style(r, styled, around);
            (s.unicode_bidi, s.direction)
        }
        _ => (UnicodeBidi::Isolate, around.direction),
    }
}

/// The baseline of the first line in `b`, or that of the marker at its top.
pub(crate) fn marker_baseline(b: &LayoutBox, marker: &LayoutBox, (doc, styled): (&Document, &StyledTree), m: &dyn TextMeasurer) -> f32 {
    let top = || b.dimensions.content.y + style_line_metrics(&style_of(styled, marker), m).ascent;
    line_baseline(b, false, 1, doc, styled, m).unwrap_or_else(top)
}

/// Put an outside marker (§3.2) beside `line`, on the `baseline`, in a container with the
/// style `around`.
pub(crate) fn hang_marker(
    marker: &mut LayoutBox,
    (line, baseline): (Rect, f32),
    around: &ComputedStyle,
    (doc, styled): (&Document, &StyledTree),
    m: &dyn TextMeasurer,
    images: &dyn ImageSource,
) {
    let (text, style_ref) = (marker.text.clone().unwrap_or_default(), marker.style.clone());
    let style = lookup_style(&style_ref, styled, around);
    let rtl = around.direction == Direction::Rtl;
    let beside = |width: f32, gap: f32| if rtl { line.x + line.width + gap } else { line.x - width - gap };
    marker.children.clear();
    // E53-M1: an image as large as it is, or 1em square when that is not known.
    if style.marker_image() == Some(&*text) {
        let (width, height) = images.intrinsic_size(&text).unwrap_or((style.font_size, style.font_size));
        // (The gap is Chrome's.)
        marker.dimensions.content = Rect { x: beside(width, 7.0), y: baseline - height, width, height };
        let mut image = LayoutBox::new(BoxKind::Image, style_ref);
        (image.text, image.dimensions) = (Some(text), marker.dimensions);
        marker.children.push(image);
        return;
    }
    let feats = style.effective_font_features(); // E46-M2
    let q = font_query(style, &feats);
    let lm = m.line_metrics(&q);
    let symbol = marker_symbol(&text, lm.ascent);
    let width = symbol.map_or_else(|| m.measure(&text, &q), |s| s.1);
    let x = beside(width, symbol.map_or(0.0, |(offset, size)| offset + 7.0 - size));
    let (y, height) = (baseline - lm.ascent, lm.ascent + lm.descent);
    marker.dimensions.content = Rect { x, y, width, height };
    // E236-M5: the parts of a text that goes both ways, or the other.
    let way = marker_way(&style_ref, styled, around);
    if symbol.is_none() && (way.1 == Direction::Rtl || text.chars().any(|c| c >= '\u{590}')) {
        let style = ComputedStyle::initial();
        let bidi = crate::bidi::Bidi { doc, styled, m, container: style_ref.node(), style: &style, dir: way.1, marker: Some(way) };
        let (spaces_before, space_w, form, space_from) = (0, 0.0, RunForm::default(), None);
        let word = PlacedItem::Word { text, style_ref, y, x, width, spaces_before, space_w, form, space_from };
        marker.children.extend(bidi.reorder(vec![word], &[], x, (None, None)).into_iter().filter_map(|w| {
            let PlacedItem::Word { text, style_ref, x, width, .. } = w else { return None };
            let mut part = LayoutBox::new(BoxKind::Marker, style_ref);
            part.text = Some(text);
            part.dimensions.content = Rect { x, y, width, height };
            Some(part)
        }));
    }
}

/// Threaded state for `collect_items`.
struct Collector<'a> {
    doc: &'a Document,
    styled: &'a StyledTree,
    m: &'a dyn TextMeasurer,
    images: &'a dyn ImageSource,
    cache: &'a LayoutCache<'a>,
    /// Containing block for laying out inline-block sub-boxes.
    cb: Dimensions,
    out: Vec<CollectedItem>,
    /// Pre-laid-out inline-block sub-boxes, indexed by `CollectedItem::Atomic`.
    atomics: Vec<LayoutBox>,
    /// A collapsible space after the last item: the run it is from.
    pending_space: Option<BoxStyleRef>,
    /// A leading `Marker` child, pulled out of the flow.
    /// One to be hung beside the line (§3.2).
    marker: Option<LayoutBox>,
    /// E108-M7: where in `out` the marker is, with `list-style-position: inside`.
    inside_marker: Option<usize>,
    /// The texts of the markers that are words, those of inline list items among them.
    markers: Vec<String>,
    /// E88-M3: the decorated inline boxes met (see `collect_inline_box`).
    decos: Vec<BoxStyleRef>,
}

impl Collector<'_> {
    /// Add the laid out atomic inline `sub`.
    fn push_atomic(&mut self, sub: LayoutBox) {
        let mb = sub.dimensions.margin_box();
        let (width, height) = (mb.width, mb.height);
        self.out.push(CollectedItem::Atomic {
            atom: self.atomics.len(),
            width,
            height,
            space_before: std::mem::take(&mut self.pending_space),
        });
        self.atomics.push(sub);
    }
}

/// Whether a box with this specified `display` takes part in a line.
pub(crate) fn inline_level(display: Display) -> bool {
    matches!(
        display,
        Display::Inline
            | Display::InlineBlock
            | Display::InlineFlex
            | Display::InlineGrid
            | Display::InlineTable
    )
}

/// The part of the free space of a line that is left of its content.
pub(crate) fn align_fraction(align: TextAlign, dir: Direction) -> f32 {
    match align {
        TextAlign::Left => 0.0,
        TextAlign::Right => 1.0,
        TextAlign::Center => 0.5,
        // A line that is not justified stays at its start.
        TextAlign::End if dir == Direction::Rtl => 0.0,
        TextAlign::End => 1.0,
        _ if dir == Direction::Rtl => 1.0,
        _ => 0.0,
    }
}

/// Flatten the inline subtree into a flat list of items in document order,
/// carrying a per-item `space_before` flag. Plain inline boxes are flattened
/// into the flow (decorated ones add edge items, `collect_inline_box`);
/// inline-blocks are laid out as atoms; a leading marker is pulled aside.
fn collect_items(c: &mut Collector, b: &LayoutBox) {
    for child in &b.children {
        // E208-M2: what has no lines is as it is on the page.
        let replaced = matches!(
            child.kind,
            BoxKind::Image | BoxKind::Svg | BoxKind::Media | BoxKind::Canvas | BoxKind::Embed | BoxKind::FormControl
        );
        if replaced && !child.replaced_block && c.cache.frame.get() != Frame::Page {
            let mut sub = child.clone();
            sub.cb_height = Some(c.cb.content.width);
            // (A percentage of a width that is not known is `auto`.)
            let width = child.cb_height.unwrap_or(crate::intrinsic::MAX_PROBE);
            turn::within(&mut sub, Frame::Page, c.doc, c.cache, |sub, styled| {
                let cb = Dimensions { content: Rect { width, ..Rect::default() }, ..Dimensions::default() };
                let mut on_page = Collector {
                    doc: c.doc,
                    styled,
                    m: c.m,
                    images: c.images,
                    cache: c.cache,
                    cb,
                    out: Vec::new(),
                    atomics: Vec::new(),
                    pending_space: None,
                    marker: None,
                    inside_marker: None,
                    markers: Vec::new(),
                    decos: Vec::new(),
                };
                let mut host = LayoutBox::new(BoxKind::AnonymousBlock, sub.style.clone());
                host.children.push(sub.clone());
                collect_items(&mut on_page, &host);
                on_page.atomics.pop().into_iter().for_each(|a| *sub = a);
            });
            sub.cb_height = child.cb_height;
            c.push_atomic(sub);
            continue;
        }
        // E91-M3: an out-of-flow child of an inline box rides the line as a 0×0
        // atom, invisible to white-space collapsing; `layout_inline` places a
        // float, the commit gives an abs box its static position.
        if (child.kind == BoxKind::BlockContainer || child.replaced_block)
            && is_out_of_flow(&style_of(c.styled, child))
        {
            let mut sub = child.clone();
            sub.oof_on_line = true;
            c.atomics.push(sub);
            c.out.push(CollectedItem::Atomic {
                atom: c.atomics.len() - 1,
                width: 0.0,
                height: 0.0,
                space_before: None,
            });
            continue;
        }
        match child.kind {
            // E108-M7: an inside marker is a word. The room of a symbol is that
            // which browsers give it.
            BoxKind::Marker
                if b.kind == BoxKind::InlineBox
                    || style_of(c.styled, child).list_style_position == ListStylePosition::Inside =>
            {
                let style = style_of(c.styled, child);
                let text = child.text.clone().unwrap_or_default();
                // E215-M6
                if style.marker_image() == Some(&*text) {
                    let mut image = child.clone();
                    image.kind = BoxKind::Image;
                    let (w, h) = c.images.intrinsic_size(&text).unwrap_or_default();
                    (image.dimensions.content.width, image.dimensions.content.height) = (w, h);
                    c.push_atomic(image);
                    continue;
                }
                let mut letter_spacing = style.letter_spacing;
                if let Some((_, size)) = marker_symbol(&text, style_line_metrics(&style, c.m).ascent) {
                    letter_spacing += size + 1.0 + style.font_size - c.m.measure(&text, &font_query(&style, &[]));
                }
                if b.kind != BoxKind::InlineBox {
                    c.inside_marker = Some(c.out.len());
                }
                c.markers.push(text.clone());
                c.out.push(CollectedItem::Word {
                    text,
                    style_ref: child.style.clone(),
                    font_size: style.font_size,
                    spaces_before: 0,
                    letter_spacing,
                    word_spacing: style.word_spacing,
                    space_from: None,
                    form: RunForm::default(),
                    gap: 0.0,
                });
            }
            // Pull the marker aside (only the first one matters in practice).
            BoxKind::Marker if c.marker.is_none() => c.marker = Some(child.clone()),
            BoxKind::TextRun => {
                let mut style = style_of(c.styled, child);
                // E56-M2: `initial-letter` drop cap — scale this run's font-size
                // by the size (lines) so the glyph spans ~n lines. Only set on the
                // `::first-letter` run when `initial-letter` is declared.
                if let Some(scale) = child.initial_letter_scale {
                    style.to_mut().font_size *= scale;
                }
                let text = child.text.clone().unwrap_or_default();
                let ws = style.white_space;
                // Split on preserved `\n` into segments (only pre* modes ever
                // carry literal `\n`); a ForcedBreak separates segments.
                let segments: Vec<&str> = text.split('\n').collect();
                for (i, seg) in segments.iter().enumerate() {
                    if i > 0 {
                        c.out.push(CollectedItem::ForcedBreak);
                        c.pending_space = None;
                    }
                    collect_segment(c, child, &style, ws, seg);
                }
            }
            BoxKind::InlineBlock => {
                // Lay out the inline-block's own block to get its used size.
                let mut sub = child.clone();
                layout_inline_block(&mut sub, c.cb, c.styled, c.doc, c.m, c.images, c.cache);
                c.push_atomic(sub);
            }
            BoxKind::Image | BoxKind::Svg | BoxKind::Media | BoxKind::Canvas | BoxKind::Embed => {
                collect_replaced(c, child);
            }
            BoxKind::FormControl => {
                // Native text form control: an atomic replaced-style box sized
                // from cols/rows/size attrs (or the button label), with CSS
                // width/height overriding (E14-M1). Unlike <img>/<svg> it carries
                // a UA border+padding, so those dims are filled here for a correct
                // margin-box advance + paint geometry.
                let id = child.style.node();
                let style = style_of(c.styled, child);
                let cbw = c.cb.content.width;
                let feats = style.effective_font_features(); // E46-M2
                let q = FontQuery {
                    family: &style.font_family,
                    style: style.font_style,
                    weight: style.font_weight,
                    size: style.font_size,
                    letter_spacing: style.letter_spacing,
                    word_spacing: style.word_spacing,
                    features: &feats,
                    kerning: style.font_kerning,
                    variations: style.font_variations(), // E46-M3
                };
                let lm = c.m.line_metrics(&q);
                let ch = lm.avg_char_width;
                let line_h = used_line_height(&style, &lm);
                let em = style.font_size;
                let (content_w, content_h) = match crate::form::form_control_kind(c.doc, id) {
                    // E108-M7: as wide as Chrome's fields of a date.
                    Some(crate::form::FormControl::TextInput {
                        flavor: crate::form::TextFlavor::DateLike, ..
                    }) => {
                        let ty = c.doc.get_attribute(id, "type").unwrap_or_default();
                        let (ems, more) = match ty.to_ascii_lowercase().as_str() {
                            "time" => (5.85, 21.0),
                            "month" => (10.6, 9.0),
                            "week" => (10.0, 9.0),
                            "datetime-local" => (14.2, 17.0),
                            _ => (8.2, 11.0),
                        };
                        // (As wide as digits; with the button of the picker.)
                        let ems = ems * c.m.measure("0", &q) / 0.602;
                        let button = if ty.eq_ignore_ascii_case("time") { 1.05 * em + 6.0 } else { em + 4.0 };
                        (ems + more, button.max(line_h + 2.0))
                    }
                    Some(crate::form::FormControl::TextInput { .. }) => {
                        let cols = attr_count(c.doc, id, "size")
                            .filter(|&n| n >= 1)
                            .unwrap_or(20);
                        ((cols as f32 * ch + lm.max_char_width - ch).ceil(), line_h)
                    }
                    Some(crate::form::FormControl::TextArea) => {
                        let cols = attr_count(c.doc, id, "cols").unwrap_or(20);
                        let rows = attr_count(c.doc, id, "rows").unwrap_or(2);
                        // The room of a scroll bar.
                        ((cols as f32 * ch).ceil() + 15.0, rows as f32 * line_h)
                    }
                    Some(crate::form::FormControl::Button) => {
                        let label = crate::form::control_label(c.doc, id);
                        (c.m.measure(&label, &q), lm.normal_line_height())
                    }
                    // E14-M2: checkbox/radio are a fixed 13×13 (size/value ignored;
                    // CSS width/height still overrides via the common path below).
                    Some(crate::form::FormControl::Checkbox { .. })
                    | Some(crate::form::FormControl::Radio { .. }) => {
                        let size = if style.appearance_none { 0.0 } else { 13.0 };
                        (size, size)
                    }
                    // E14-M2: select fits its widest option's text + a dropdown
                    // arrow. E72-M1: a listbox (`size`>1 / `multiple`) is `rows`
                    // lines tall.
                    Some(crate::form::FormControl::Select) => {
                        // E142-M5: as if it were empty.
                        let empty = style.size_contained().0;
                        let mut text_w = empty.unwrap_or(0.0);
                        let rows = crate::form::select_listbox_rows_list(c.doc, id);
                        for row in rows.into_iter().filter(|_| empty.is_none()) {
                            let (text, pad) = match row {
                                crate::form::SelectRow::Group(label) => (label, 0.0),
                                crate::form::SelectRow::Option { id, indented, .. } => {
                                    let pad = if indented { em } else { 0.0 };
                                    (crate::form::select_option_label(c.doc, id), pad)
                                }
                            };
                            text_w = text_w.max(c.m.measure(&text, &q) + pad);
                        }
                        match crate::form::select_listbox_rows(c.doc, id) {
                            Some(rows) => {
                                let row_h = lm.normal_line_height().max(1.2 * em) + 1.0;
                                // (The room of a scroll bar.)
                                (text_w + 19.0, rows as f32 * row_h)
                            }
                            None => (text_w.ceil() + 20.0, lm.ascent + lm.descent + 2.0),
                        }
                    }
                    // E14-M3: color swatch / range slider (CSS width/height still
                    // overrides via the common path below).
                    Some(crate::form::FormControl::Color) => (50.0, 27.0),
                    Some(crate::form::FormControl::Range) if style.writing_mode.is_vertical() => (16.0, 129.0), // E178-M1
                    Some(crate::form::FormControl::Range) => (129.0, 16.0),
                    // E39-M1: <progress>/<meter> default to the UA ~160×16 bar
                    // (CSS width/height still overrides via the common path below).
                    Some(crate::form::FormControl::Progress { .. }) => (10.0 * em, em),
                    Some(crate::form::FormControl::Meter { .. }) => (5.0 * em, em),
                    // E72-M3: file input = a "Choose File" button (label + UA
                    // button padding+border, baked in here since the file input
                    // has no UA box chrome of its own) + a `ch` gap + the
                    // filename label. Height = one line + the button's vertical
                    // padding+border. Kept consistent with the painter.
                    Some(crate::form::FormControl::File) => {
                        let btn_w = c.m.measure(crate::form::FILE_BUTTON_LABEL, &q)
                            + crate::form::FILE_BUTTON_PAD_H * 2.0;
                        let label = crate::form::file_input_label(c.doc, id);
                        let label_w = c.m.measure(&label, &q);
                        (
                            (btn_w + ch + label_w).max((34.0 * c.m.measure("0", &q)).ceil()),
                            line_h.max(lm.normal_line_height() + crate::form::FILE_BUTTON_PAD_V * 2.0),
                        )
                    }
                    None => (0.0, 0.0),
                };
                // E159-M1: the size of these is that of the box `box-sizing` says.
                let (content_w, content_h) = match crate::form::form_control_kind(c.doc, id) {
                    Some(
                        crate::form::FormControl::Color
                        | crate::form::FormControl::Progress { .. }
                        | crate::form::FormControl::Meter { .. },
                    ) => {
                        let (h, v) = replaced_pb(&style, cbw);
                        (
                            content_from_specified(content_w, style.box_sizing, h),
                            content_from_specified(content_h, style.box_sizing, v),
                        )
                    }
                    _ => (content_w, content_h),
                };

                // CSS width/height (definite) override the intrinsic size like
                // <img>; box-sizing folds padding+border into a CSS dimension.
                let (pb_h, pb_v) = replaced_pb(&style, cbw);
                let w = resolve(&probe_width(&style.width, cbw), cbw)
                    .map(|v| content_from_specified(v, style.box_sizing, pb_h))
                    .unwrap_or(content_w);
                let h = match drop_percent(&style.height, child.cb_height) {
                    Length::Auto => content_h,
                    hh => resolve(&hh, cbw)
                        .map(|v| content_from_specified(v, style.box_sizing, pb_v))
                        .unwrap_or(content_h),
                };
                let w = clamp_replaced(
                    w.max(0.0),
                    &style.min_width,
                    &style.max_width,
                    cbw,
                    style.box_sizing,
                    pb_h,
                );
                let h = clamp_replaced(
                    h.max(0.0),
                    &drop_percent(&style.min_height, child.cb_height),
                    &drop_percent(&style.max_height, child.cb_height),
                    cbw,
                    style.box_sizing,
                    pb_v,
                );

                let cbw = edge_base(cbw);
                let mut sub = child.clone();
                sub.dimensions = Dimensions::default();
                sub.dimensions.content.width = w.max(0.0);
                sub.dimensions.content.height = h.max(0.0);
                // Form controls have a UA border + padding: fill those dims so the
                // margin-box advance + paint geometry are correct.
                sub.dimensions.border.left = style.border_left_width;
                sub.dimensions.border.right = style.border_right_width;
                sub.dimensions.border.top = style.border_top_width;
                sub.dimensions.border.bottom = style.border_bottom_width;
                sub.dimensions.padding.left = resolve_or_zero(&style.padding_left, cbw);
                sub.dimensions.padding.right = resolve_or_zero(&style.padding_right, cbw);
                sub.dimensions.padding.top = resolve_or_zero(&style.padding_top, cbw);
                sub.dimensions.padding.bottom = resolve_or_zero(&style.padding_bottom, cbw);
                sub.dimensions.margin.left = resolve_or_zero(&style.margin_left, cbw);
                sub.dimensions.margin.right = resolve_or_zero(&style.margin_right, cbw);
                sub.dimensions.margin.top = resolve_or_zero(&style.margin_top, cbw);
                sub.dimensions.margin.bottom = resolve_or_zero(&style.margin_bottom, cbw);

                c.push_atomic(sub);
            }
            BoxKind::InlineBox => collect_inline_box(c, child),
            _ => {}
        }
    }
}

/// E88-M3: an inline box (§4.2). A plain one is flattened into the flow. One
/// with a background, border or horizontal padding / margin is recorded in
/// `c.decos` (`nest_inline_decos` builds its fragment on each line), and its
/// start / end edge (margin + border + padding) becomes a zero-height `Atomic`
/// so it takes space on the line (`box-decoration-break: slice`).
fn collect_inline_box(c: &mut Collector, ib: &LayoutBox) {
    let style = style_of(c.styled, ib);
    let cbw = edge_base(c.cb.content.width);
    let px = |l: &Length| resolve_or_zero(l, cbw);
    let mut left = px(&style.margin_left) + style.border_left_width + px(&style.padding_left);
    let mut right = px(&style.margin_right) + style.border_right_width + px(&style.padding_right);
    // E90-M3: a part split around a block keeps only its outer edges.
    let rtl = style.direction == Direction::Rtl;
    if ib.split_edges.0 {
        left = 0.0;
    }
    if ib.split_edges.1 {
        right = 0.0;
    }
    let goes_on = if rtl { ib.split_edges.0 } else { ib.split_edges.1 };
    let visible = style.background_color.a != 0
        || !style.background_layers.is_empty()
        || !style.box_shadow.is_empty() // E138-M5
        || style.border_top_width > 0.0
        || style.border_bottom_width > 0.0
        // E116-M3: its outline is drawn around its fragments.
        || (!style.outline.style.is_none() && style.outline.width > 0.0)
        // E108-M7: the boxes in it are placed against it; E108-M6: `pin` moves it.
        || matches!(style.position, Position::Relative | Position::Sticky)
        || style.view_transition_named // E234-M5: its picture is of its boxes
        || style.anchor.as_ref().is_some_and(|a| !a.names.is_empty()); // E227-M2
    if !(visible || left != 0.0 || right != 0.0) {
        collect_items(c, ib);
        return;
    }
    if !c.decos.contains(&ib.style) {
        c.decos.push(ib.style.clone());
    }
    // The edge placeholder is an `InlineBox` leaf; margin.left marks a left one.
    let edge = |c: &mut Collector, w: f32, start: bool| {
        // E108-M7: a space the box ends with is in it, too.
        if w == 0.0 && (start || goes_on || c.pending_space.is_none()) {
            return;
        }
        let mut e = LayoutBox::new(BoxKind::InlineBox, ib.style.clone());
        e.cb_rtl = rtl;
        if start != rtl {
            e.dimensions.margin.left = w;
        } else {
            e.dimensions.margin.right = w;
        }
        c.atomics.push(e);
        c.out.push(CollectedItem::Atomic {
            atom: c.atomics.len() - 1,
            width: w,
            height: 0.0,
            space_before: c.pending_space.take(),
        });
    };
    let (first, last) = if rtl { (right, left) } else { (left, right) };
    edge(c, first, true);
    collect_items(c, ib);
    edge(c, last, false);
}

/// The run the spaces before `item` are from.
fn space_of_item(item: &CollectedItem) -> Option<&BoxStyleRef> {
    match item {
        CollectedItem::Word { spaces_before: 0, .. } => None,
        CollectedItem::Word { style_ref, space_from, .. } => Some(space_from.as_ref().unwrap_or(style_ref)),
        CollectedItem::Atomic { space_before, .. } => space_before.as_ref(),
        _ => None,
    }
}

pub(crate) fn is_edge(atomic: &LayoutBox) -> bool {
    atomic.kind == BoxKind::InlineBox
}

/// (E159-M3: `cb_rtl` is set on the edges of a box from right to left.)
fn is_start_edge(atomic: &LayoutBox) -> bool {
    let margin = atomic.dimensions.margin;
    is_edge(atomic) && if atomic.cb_rtl { margin.right != 0.0 } else { margin.left != 0.0 }
}

/// Whether an edge is on the left of its box; else on the right.
pub(crate) fn is_left_edge(atomic: &LayoutBox) -> bool {
    is_start_edge(atomic) != atomic.cb_rtl
}

/// E108-M7: how far over the end of a line counts as rounding.
const FITS: f32 = 1.0 / 64.0;

/// E151-M1: the same in a box `room` wide, where rounding grows with the numbers.
pub(crate) fn slack(room: f32) -> f32 {
    FITS.max(room.abs() * 1e-6)
}

/// E108-M7: after which of `items` a line may break (CSS Text §5): at a space,
/// around an atomic inline and between CJK characters, whatever inline boxes
/// start or end there; their edges stay with what is in them.
// shortcut: also before and after a soft hyphen's word.
fn break_opportunities<'a>(
    items: &[CollectedItem],
    atomics: &[LayoutBox],
    anywhere: &dyn Fn(&CollectedItem) -> bool,
    // E118-M5: a word's own `word-break` and `line-break`.
    text: &dyn Fn(&CollectedItem) -> Rules<'a>,
    // E120-M3: whether the `white-space` of a run (the block's for `None`)
    // lets a line wrap there.
    wraps: &dyn Fn(Option<&BoxStyleRef>) -> bool,
    doc: &Document,
) -> Vec<bool> {
    let edge = |i: &CollectedItem| matches!(i, CollectedItem::Atomic { atom, .. } if is_edge(&atomics[*atom]));
    // Takes no part, as a float.
    let clear = |i: &CollectedItem| {
        edge(i) || matches!(i, CollectedItem::Atomic { atom, .. } if atomics[*atom].oof_on_line)
    };
    let start = |i: &CollectedItem| {
        matches!(i, CollectedItem::Atomic { atom, .. } if is_start_edge(&atomics[*atom]))
    };
    let spaced = |i: &CollectedItem| match i {
        CollectedItem::Word { spaces_before, .. } => *spaces_before > 0,
        CollectedItem::Atomic { space_before, .. } => space_before.is_some(),
        _ => true,
    };
    let half = |i: &CollectedItem| matches!(i, CollectedItem::Word { form: RunForm { half: true, .. }, .. });
    // E217-M2: beside a ruby a line breaks as if it were its bases (CSS Ruby 1 §3.3).
    let base = |i: &CollectedItem, last: bool| match i {
        CollectedItem::Atomic { atom, .. } => crate::ruby::edge(&atomics[*atom], last),
        CollectedItem::Word { text, .. } => if last { text.chars().next_back() } else { text.chars().next() },
        _ => None,
    };
    let ruby = |i: &CollectedItem| matches!(i, CollectedItem::Atomic { atom, .. } if atomics[*atom].ruby_base.is_some());
    let between = |a: &CollectedItem, b: &CollectedItem| match (a, b) {
        _ if (ruby(a) || ruby(b)) && base(a, true).is_some() && base(b, false).is_some() => {
            let (p, c) = (base(a, true).unwrap(), base(b, false).unwrap());
            p.is_whitespace() || breaks::between(&p.to_string(), &c.to_string(), &Rules { line_break: LineBreak::Normal, ..text(a) })
        }
        // `line-break: anywhere`. (E140-M2: not beside a mark that is a word only because it
        // is half width.)
        _ if (anywhere(a) || anywhere(b)) && !half(a) && !half(b) => true,
        (CollectedItem::Word { text: ta, .. }, CollectedItem::Word { text: tb, .. }) => {
            let (Some(p), Some(c)) = (ta.chars().next_back(), tb.chars().next()) else { return true };
            let (ra, rb) = (text(a), text(b));
            let line_break = match (ra.line_break, rb.line_break) {
                (LineBreak::Strict, _) | (_, LineBreak::Strict) => LineBreak::Strict,
                (LineBreak::Loose, _) | (_, LineBreak::Loose) => LineBreak::Loose,
                _ => LineBreak::Normal,
            };
            let rules = Rules { line_break, all: ra.all || rb.all, keep: ra.keep || rb.keep, ..if rb.line_break == line_break { rb } else { ra } };
            // E211-M5: after such a space, not before it.
            if other_space(p) {
                let after = other_space(c) || c == ' ' || breaks::between(ta, tb, &Rules { all: true, ..rules });
                return !glues(p) && !glues(c) && after;
            }
            if other_space(c) && p != ' ' {
                return false;
            }
            p == '\u{ad}' || breaks::between(ta, tb, &rules)
        }
        // E211-M3: beside an atomic inline all but U+00A0 of these keep the line (CSS Text 3 §5.1).
        (CollectedItem::Word { text, .. }, _) => !text.ends_with(glues),
        (_, CollectedItem::Word { text, .. }) => !text.starts_with(glues),
        _ => true,
    };
    // E120-M3: a space wraps by the `white-space` of its run; elsewhere it is
    // enough that one side's does.
    let space_wraps = |i: &CollectedItem| match i {
        CollectedItem::Word {
            style_ref,
            space_from,
            ..
        } => wraps(Some(space_from.as_ref().unwrap_or(style_ref))),
        CollectedItem::Atomic { space_before, .. } => wraps(space_before.as_ref()),
        _ => wraps(None),
    };
    let run_wraps = |i: &CollectedItem| match i {
        CollectedItem::Word { style_ref, .. } => wraps(Some(style_ref)),
        // E237-M4: an atomic inline is in the text of its parent.
        CollectedItem::Atomic { atom, .. } => match atomics[*atom].style {
            BoxStyleRef::Node(n) => wraps(doc.composed_parent(n).map(BoxStyleRef::Node).as_ref()),
            _ => wraps(None),
        },
        _ => wraps(None),
    };
    // E237-M8: by the nearest box both are in (CSS Text 3 §5).
    let both_wrap = |a: &CollectedItem, b: &CollectedItem| {
        let of = |i: &CollectedItem| match i {
            CollectedItem::Word { style_ref: BoxStyleRef::Node(n), .. } => Some(*n),
            CollectedItem::Atomic { atom, .. } => match atomics[*atom].style {
                BoxStyleRef::Node(n) => doc.composed_parent(n),
                _ => None,
            },
            _ => None,
        };
        let (Some(a_in), Some(b_in)) = (of(a), of(b)) else { return run_wraps(a) || run_wraps(b) };
        let up = |n: NodeId| std::iter::successors(Some(n), |&n| doc.composed_parent(n));
        wraps(up(a_in).find(|&n| up(b_in).any(|m| m == n)).map(BoxStyleRef::Node).as_ref())
    };
    let node = |i: &CollectedItem| match i {
        CollectedItem::Word { style_ref, .. } => Some(style_ref.node()),
        CollectedItem::Atomic { atom, .. } => Some(atomics[*atom].style.node()),
        _ => None,
    };
    let in_box = |i: &CollectedItem, edge: &CollectedItem| {
        let up = std::iter::successors(node(i), |&n| doc.composed_parent(n));
        node(edge).is_none_or(|e| up.into_iter().any(|n| n == e))
    };
    let mut out = vec![false; items.len()];
    let (mut last, mut space) = (None, false);
    for (i, item) in items.iter().enumerate() {
        space |= spaced(item);
        if clear(item) {
            continue;
        }
        let at = |l: &usize| {
            let a = &items[*l];
            space && space_wraps(item) || between(a, item) && both_wrap(a, item)
        };
        if let Some(l) = last.filter(at) {
            // After the edges that end there and before those that start. (E237-M4: an empty box
            // before the space is before the break.)
            let first_start = (l + 1..i).find(|k| start(&items[*k]) && (!spaced(item) || in_box(item, &items[*k])));
            out[first_start.unwrap_or(i) - 1] = true;
        }
        (last, space) = (Some(i), false);
    }
    out
}

/// E95-M5: the decorating boxes drawing on a run styled by `r`, outermost
/// first, matching `ComputedStyle::decoration_boxes`: its nearest elements (the
/// run's own or ancestors) with their own `text-decoration-line`.
// shortcut: a `::before` / `::after` run is matched through its originating
// element; give generated boxes their own entry when one is decorated itself.
pub(crate) fn decorating_boxes(r: &BoxStyleRef, styled: &StyledTree, doc: &Document) -> Vec<NodeId> {
    let mut n = styled
        .get(r.node())
        .map_or(0, |s| s.decoration_boxes().as_slice().len());
    let mut out = Vec::new();
    let mut node = Some(r.node());
    while let (true, Some(id)) = (n > 0, node) {
        if styled
            .get(id)
            .is_some_and(|s| !s.text_decoration_line.is_none() && s.display != Display::Contents)
        {
            out.push(id);
            n -= 1;
        }
        node = doc.parent(id);
    }
    out.reverse();
    out
}

/// E88-M3: the decorated inline boxes (indices into `decos`, outermost first)
/// holding a line fragment styled by `r`: its own box, then its ancestors'.
// shortcut: found through DOM ancestors, so slotted content is outside its
// shadow-tree inline boxes; walk the flat tree when a page needs it.
fn deco_chain(r: &BoxStyleRef, decos: &[BoxStyleRef], doc: &Document) -> Vec<usize> {
    let mut chain: Vec<usize> = match r {
        BoxStyleRef::Generated { .. } => decos.iter().position(|d| d == r).into_iter().collect(),
        _ => Vec::new(),
    };
    let mut node = Some(r.node());
    while let Some(id) = node {
        chain.extend(decos.iter().position(|d| *d == BoxStyleRef::Node(id)));
        node = doc.parent(id);
    }
    chain.reverse();
    chain
}

/// E88-M3: wrap each run of a line's fragments inside decorated inline box
/// `chain[depth]` in an `InlineBox` fragment of that box (nested boxes nest):
/// its content area is the run's extent × the font's ascent + descent at the
/// line top (where glyphs are drawn), with vertical padding and border outside
/// it. The box's own edge placeholders (`collect_inline_box`) are dropped; a
/// start / end one gives this fragment its left / right padding, border and
/// margin (`box-decoration-break: slice`).
// shortcut: each fragment is painted as its own box, so background images and
// border-radius restart per line instead of slicing one unbroken box; size
// them over the whole box when a page needs it.
fn nest_inline_decos(
    kids: Vec<(LayoutBox, Vec<usize>)>,
    depth: usize,
    decos: &[BoxStyleRef],
    line_y: f32,
    deco_ys: &[f32],
    (styled, doc): (&StyledTree, &Document),
    m: &dyn TextMeasurer,
    cbw: f32,
) -> Vec<LayoutBox> {
    let cbw = edge_base(cbw);
    let inside = |n: NodeId, r: &BoxStyleRef| std::iter::successors(Some(n), |&n| doc.parent(n)).any(|n| n == r.node());
    let mut out = Vec::new();
    let mut kids = kids.into_iter().peekable();
    while let Some((kid, chain)) = kids.next() {
        let Some(&s) = chain.get(depth) else {
            out.push(kid);
            continue;
        };
        let mut run = vec![(kid, chain)];
        while let Some(k) = kids.next_if(|(_, ch)| ch.get(depth) == Some(&s)) {
            run.push(k);
        }
        let (mut start, mut end) = (None, None);
        // E159-M2: the space before the box, or the first in it.
        let mut space = run[0].0.space.take_if(|(n, _)| !inside(*n, &decos[s]));
        run.retain(|(k, ch)| {
            let own_edge = ch.len() == depth + 1 && k.kind == BoxKind::InlineBox;
            if own_edge {
                let mb = k.dimensions.margin_box();
                if is_left_edge(k) {
                    start = Some(mb.x + mb.width);
                } else {
                    end = Some(mb.x);
                }
            }
            !own_edge
        });
        let inner = nest_inline_decos(run, depth + 1, decos, line_y, deco_ys, (styled, doc), m, cbw);
        // (A box that is out of flow does not make it larger, but there is one around that.)
        let flows = inner.iter().any(|k| !k.oof_on_line);
        let extent = inner
            .iter()
            .filter(|k| !flows || !k.oof_on_line)
            .map(|k| (k.dimensions.margin_box(), k.space.map_or(0.0, |s| s.1)))
            .fold(None, |acc, (r, space)| {
                let (lo, hi) = acc.unwrap_or((r.x - space, r.x + r.width));
                Some((lo.min(r.x - space), hi.max(r.x + r.width)))
            });
        // An empty box still paints between its edges, or the one it has here.
        let Some((lo, hi)) = extent.or(start.or(end).zip(end.or(start))) else {
            continue;
        };
        let (lo, hi) = (start.map_or(lo, |s| lo.min(s)), end.map_or(hi, |end| hi.max(end)));
        let mut f = LayoutBox::new(BoxKind::InlineBox, decos[s].clone());
        let st = style_of(styled, &f);
        let px = |l: &Length| resolve_or_zero(l, cbw);
        let feats = st.effective_font_features();
        let lm = m.line_metrics(&FontQuery {
            family: &st.font_family,
            style: st.font_style,
            weight: st.font_weight,
            size: st.font_size,
            letter_spacing: st.letter_spacing,
            word_spacing: st.word_spacing,
            features: &feats,
            kerning: st.font_kerning,
            variations: st.font_variations(),
        });
        // E89-M6: move decorated inline box together with its vertical-align shift.
        let frag_y = line_y + deco_ys.get(s).copied().unwrap_or(0.0);
        let d = &mut f.dimensions;
        d.content = Rect {
            x: lo,
            y: frag_y,
            width: hi - lo,
            height: lm.ascent + lm.descent,
        };
        // E219-M3: `text-box-trim` makes it end at the `text-box-edge`.
        let trim = st.text_box_trim;
        if trim.start || trim.end {
            let ((over, under), lm) = (text_edges(&st, m), style_line_metrics(&st, m));
            let down = if trim.start { lm.ascent - over } else { 0.0 };
            let up = if trim.end { lm.descent - under } else { 0.0 };
            (d.content.y, d.content.height) = (d.content.y + down, d.content.height - down - up);
        }
        d.padding.top = px(&st.padding_top);
        d.padding.bottom = px(&st.padding_bottom);
        d.border.top = st.border_top_width;
        d.border.bottom = st.border_bottom_width;
        if start.is_some() {
            d.padding.left = px(&st.padding_left);
            d.border.left = st.border_left_width;
            d.margin.left = px(&st.margin_left);
        }
        if end.is_some() {
            d.padding.right = px(&st.padding_right);
            d.border.right = st.border_right_width;
            d.margin.right = px(&st.margin_right);
        }
        f.children = inner;
        f.space = space.take();
        out.push(f);
    }
    out
}

/// Collect the words of one text segment (no internal `\n`) under `ws`.
/// Collapsing modes (`normal`/`nowrap`/`pre-line`) split on `' '` and skip
/// empties (a collapsed space ⇒ `spaces_before = 1`). Preserving modes
/// (`pre`/`pre-wrap`) keep maximal space runs as the `spaces_before` count so
/// each space advances (E6-M3 §2.3).
fn collect_segment(
    c: &mut Collector,
    child: &LayoutBox,
    style: &starfish_style::ComputedStyle,
    ws: WhiteSpace,
    seg: &str,
) {
    // E88-M2: a word is pushed as its CJK break units, so the greedy breaker
    // can wrap between them (zero-width: only the first unit carries spaces).
    let mk_word = |c: &mut Collector, text: String, mut spaces: u16, from: Option<BoxStyleRef>| {
        let mut from = from.filter(|f| *f != child.style);
        let units = cjk_units(text, &rules_of(style, c.doc, child.style.node()));
        for unit in units.into_iter().flat_map(|u| space_units(u, ws)) {
            c.out.push(CollectedItem::Word {
                text: unit,
                style_ref: child.style.clone(),
                font_size: style.font_size,
                spaces_before: spaces,
                letter_spacing: style.letter_spacing,
                word_spacing: style.word_spacing,
                space_from: from.take(),
                form: RunForm::default(),
                gap: 0.0,
            });
            spaces = 0;
        }
    };

    if ws.collapses() {
        // Collapsing: a leading space sets a pending collapsed space, except at
        // the start of a line (nothing but edges of inline boxes and the marker
        // collected yet, or since a forced break) and after a space one of those edges took.
        let no_space = |c: &Collector| {
            for (at, i) in c.out.iter().enumerate().rev() {
                match i {
                    _ if c.inside_marker == Some(at) => {}
                    CollectedItem::ForcedBreak => return true,
                    CollectedItem::Atomic { atom, .. } if c.atomics[*atom].oof_on_line => {}
                    CollectedItem::Atomic { atom, space_before, .. } if is_edge(&c.atomics[*atom]) => {
                        if space_before.is_some() {
                            return true;
                        }
                    }
                    _ => return false,
                }
            }
            true
        };
        if seg.starts_with(' ') && !no_space(c) {
            // E237-M8: a collapsed one still lets the line wrap.
            // shortcut: it is then as wide as this one, not as the first.
            let wraps = |r: &BoxStyleRef| lets_wrap(lookup_style(r, c.styled, style));
            if c.pending_space.as_ref().is_none_or(|p| !wraps(p) && lets_wrap(style)) {
                c.pending_space = Some(child.style.clone());
            }
        }
        for word in seg.split(' ') {
            if word.is_empty() {
                continue;
            }
            let from = c.pending_space.replace(child.style.clone());
            mk_word(c, word.to_string(), from.is_some() as u16, from);
        }
        c.pending_space = c.pending_space.take().filter(|_| seg.ends_with(' ') && !no_space(c));
    } else {
        // Preserving (pre / pre-wrap): keep every space; count leading spaces as
        // the gap before the next word; a trailing all-space segment produces a
        // word with empty text carrying the spaces (keeps the run visible).
        let pending = c.pending_space.is_some() as u16;
        c.pending_space = None;
        let mut spaces: u16 = pending;
        let mut buf = String::new();
        let mut emitted = false;
        for ch in seg.chars() {
            if ch == ' ' && ws == WhiteSpace::BreakSpaces {
                // E211-M4: each is a word of its own, which takes room and ends a line.
                if !buf.is_empty() {
                    mk_word(c, std::mem::take(&mut buf), spaces, None);
                    spaces = 0;
                }
                mk_word(c, " ".into(), std::mem::take(&mut spaces), None);
                emitted = true;
            } else if ch == ' ' {
                if !buf.is_empty() {
                    mk_word(c, std::mem::take(&mut buf), spaces, None);
                    emitted = true;
                    spaces = 0;
                }
                spaces = spaces.saturating_add(1);
            } else if ch == '\t' {
                // Flush any pending word + spaces, then emit a tab stop. The tab
                // advance is resolved against the cursor in the greedy loop.
                if !buf.is_empty() {
                    mk_word(c, std::mem::take(&mut buf), spaces, None);
                    spaces = 0;
                } else if spaces > 0 {
                    mk_word(c, String::new(), spaces, None);
                    spaces = 0;
                }
                c.out.push(CollectedItem::Tab {
                    style_ref: child.style.clone(),
                    font_size: style.font_size,
                        letter_spacing: style.letter_spacing,
                    word_spacing: style.word_spacing,
                });
                emitted = true;
            } else {
                buf.push(ch);
            }
        }
        if !buf.is_empty() {
            mk_word(c, buf, spaces, None);
        } else if spaces > 0 && !emitted {
            // segment of only spaces (e.g. leading spaces before a \n): keep
            // them as an empty-text word so their advance shows.
            mk_word(c, String::new(), spaces, None);
        } else if spaces > 0 {
            // trailing spaces after the last word: attach to a final empty word.
            mk_word(c, String::new(), spaces, None);
        }
    }
}

/// E88-M2: split `word` at its CJK break opportunities: `keep-all` keeps CJK
/// letters together and
/// `break-all` is split char by char by the breaker. Non-CJK words stay whole.
// shortcut: `text-align: justify` stretches only spaces, not the gaps between
// these units; add inter-character gaps when justified CJK text is needed.
// E118-M3: `line-break: anywhere` splits every character, combining marks,
// joiners and variation selectors kept with the one before.
fn cjk_units(word: String, rules: &Rules) -> Vec<String> {
    let breakable = |c: char| is_cjk(c) || rules.line_break == LineBreak::Loose && breaks::inseparable(c);
    if rules.line_break == LineBreak::Anywhere && !word.is_empty() {
        return clusters(&word);
    }
    if rules.all || !word.chars().any(breakable) {
        return vec![word];
    }
    let mut units = Vec::new();
    let (mut start, mut prev) = (0, None);
    for (i, ch) in word.char_indices() {
        // (Elsewhere `word_pieces` breaks it, if it must.)
        if prev.is_some_and(|p| breakable(p) || breakable(ch)) && breaks::between(&word[start..i], &word[i..], rules) {
            units.push(word[start..i].to_string());
            start = i;
        }
        prev = Some(ch);
    }
    units.push(word[start..].to_string());
    units
}

/// E224-M1: how the text of `of`, styled `style`, breaks.
fn rules_of<'a>(style: &ComputedStyle, doc: &'a Document, of: NodeId) -> Rules<'a> {
    let (all, keep) = (style.word_break == WordBreak::BreakAll, style.word_break == WordBreak::KeepAll);
    Rules { line_break: style.line_break, all, keep, manual: style.word_break == WordBreak::Manual, of: (doc, of) }
}

/// E211-M8: what is one letter for the reader (UAX #29): marks, emoji sequences and
/// conjuncts are not parted.
// shortcut: without the prepended marks and Hangul made of jamo; use a segmenter when a
// page parts those.
pub fn clusters(word: &str) -> Vec<String> {
    use unicode_properties::{GeneralCategoryGroup, UnicodeGeneralCategory};
    let flag = |c: char| matches!(c, '\u{1F1E6}'..='\u{1F1FF}');
    let virama = |c: char| {
        matches!(c, '\u{94D}' | '\u{9CD}' | '\u{ACD}' | '\u{B4D}' | '\u{C4D}' | '\u{D4D}' | '\u{1039}' | '\u{17D2}')
    };
    let mut out: Vec<String> = Vec::new();
    for c in word.chars() {
        let mark = c.general_category_group() == GeneralCategoryGroup::Mark
            || matches!(c, '\u{200D}' | '\u{1F3FB}'..='\u{1F3FF}');
        let joins = |u: &&mut String| {
            let p = u.chars().next_back().unwrap();
            mark || p == '\u{200D}' && !c.is_alphanumeric()
                || virama(p) && c.is_alphabetic()
                || flag(p) && flag(c) && u.chars().count() == 1
        };
        match out.last_mut().filter(joins) {
            Some(u) => u.push(c),
            None => out.push(c.into()),
        }
    }
    out
}

/// E211-M5: the space separators beside U+0020 and U+00A0 (CSS Text 3 §4.3.2).
fn other_space(c: char) -> bool {
    matches!(c, '\u{1680}' | '\u{2000}'..='\u{200A}' | '\u{202F}' | '\u{205F}' | '\u{3000}')
}

/// E211-M5: whether `text` hangs at the end of a line, or preserved spaces with no text.
fn hangs(text: &str, ws: WhiteSpace) -> bool {
    text.chars().all(|c| other_space(c) || c == '\u{200B}')
        && !matches!(ws, WhiteSpace::Pre | WhiteSpace::BreakSpaces)
        && (!text.is_empty() || ws == WhiteSpace::PreWrap)
}

/// E211-M5: `unit` with its runs of [`other_space`] apart: they hang at the end of a line,
/// or with `break-spaces` each ends one.
fn space_units(unit: String, ws: WhiteSpace) -> Vec<String> {
    if ws == WhiteSpace::Pre || !unit.contains(other_space) {
        return vec![unit];
    }
    let mut out: Vec<String> = Vec::new();
    for c in unit.chars() {
        let same = |p: char| other_space(p) == other_space(c) && !(other_space(c) && ws == WhiteSpace::BreakSpaces);
        match out.last_mut().filter(|u| u.chars().next_back().is_some_and(same)) {
            Some(u) => u.push(c),
            None => out.push(c.into()),
        }
    }
    out
}

/// E88-M2: ideographs, kana, Hangul syllables, CJK symbols and fullwidth forms.
/// Conjoining Hangul jamo (U+1100…) are left out so they stay with their syllable.
pub(crate) fn is_cjk(c: char) -> bool {
    matches!(
        c,
        // radicals, CJK symbols & punctuation, kana, bopomofo, compatibility
        // jamo, enclosed / compatibility CJK, Ext A, unified ideographs
        '\u{2E80}'..='\u{9FFF}'
            | '\u{AC00}'..='\u{D7A3}' // Hangul syllables
            | '\u{F900}'..='\u{FAFF}' // compatibility ideographs
            | '\u{FE30}'..='\u{FE4F}' // compatibility forms
            | '\u{FE69}' // E140-M5: small dollar sign
            | '\u{FF00}'..='\u{FFEF}' // halfwidth and fullwidth forms
            | '\u{20000}'..='\u{3FFFF}' // ideograph extensions B…
    )
}

/// E211-M3: no line breaks beside it (UAX #14 GL, WJ and ZWJ), U+00A0 left out.
fn glues(c: char) -> bool {
    matches!(
        c,
        '\u{34F}' | '\u{F08}' | '\u{F0C}' | '\u{F12}' | '\u{180E}' | '\u{2007}' | '\u{200D}' | '\u{2011}'
            | '\u{202F}' | '\u{2060}' | '\u{FEFF}'
    )
}

/// E140-M2: what `text-spacing-trim` sees in a character (CSS Text 4 §8.6.3).
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Mark {
    Open,
    Close,
    /// Middle dots, and U+3000, which does the same to its neighbours.
    Middle,
    /// Opening / closing punctuation that is not fullwidth.
    NarrowOpen,
    NarrowClose,
    // By the language, see `Mark::of`:
    Dot,
    Colon,
    QuoteOpen,
    QuoteClose,
}

impl Mark {
    fn raw(c: char) -> Option<Mark> {
        Some(match c {
            '(' | '[' | '{' => Mark::NarrowOpen,
            ')' | ']' | '}' => Mark::NarrowClose,
            '\u{B7}' | '\u{2027}' | '\u{30FB}' | '\u{3000}' => Mark::Middle,
            '\u{2018}' | '\u{201C}' => Mark::QuoteOpen,
            '\u{2019}' | '\u{201D}' => Mark::QuoteClose,
            '、' | '。' | '，' | '．' => Mark::Dot,
            '：' | '；' => Mark::Colon,
            '〈' | '《' | '「' | '『' | '【' | '〔' | '〖' | '〘' | '〚' | '\u{301D}'
            | '（' | '［' | '｛' | '｟' => Mark::Open,
            '〉' | '》' | '」' | '』' | '】' | '〕' | '〗' | '〙' | '〛'
            | '\u{301E}' | '\u{301F}' | '）' | '］' | '｝' | '｠' => Mark::Close,
            _ => return None,
        })
    }

    /// `c` in the language of the run `r`: dots are centered in Traditional
    /// Chinese, colons are not in Simplified Chinese; quotes are fullwidth in both.
    // shortcut: by language, not by where the font draws them.
    pub(crate) fn of(c: char, r: &BoxStyleRef, doc: &Document) -> Option<Mark> {
        let raw = Mark::raw(c)?;
        if !matches!(raw, Mark::Dot | Mark::Colon | Mark::QuoteOpen | Mark::QuoteClose) {
            return Some(raw);
        }
        let lang = starfish_style::language(doc, r.node()).to_ascii_lowercase();
        let zh = lang == "zh" || lang.starts_with("zh-");
        let hant = zh && ["hant", "-tw", "-hk", "-mo"].iter().any(|t| lang.contains(t));
        Some(match raw {
            Mark::Dot if hant => Mark::Middle,
            Mark::Dot => Mark::Close,
            Mark::Colon if zh && !hant => Mark::Close,
            Mark::Colon => Mark::Middle,
            Mark::QuoteOpen if zh => Mark::Open,
            Mark::QuoteOpen => Mark::NarrowOpen,
            _ if zh => Mark::Close,
            _ => Mark::NarrowClose,
        })
    }
}

/// E140-M2: the `text-spacing-trim` of a run: `space-all` where the author chose
/// the widths of such glyphs with a font feature.
fn spacing_trim(s: &ComputedStyle) -> TextSpacingTrim {
    let widths = [b"halt", b"vhal", b"palt", b"vpal", b"hwid", b"pwid", b"chws", b"vchw"];
    let own = |f: &([u8; 4], u32)| f.1 != 0 && widths.contains(&&f.0);
    match s.effective_font_features().iter().any(own) {
        true => TextSpacingTrim::SpaceAll,
        false => s.text_spacing_trim,
    }
}

/// E140-M2: `items` with the marks that `text-spacing-trim` sets half width beside
/// their neighbour, wherever they are on a line, as words of their own (CSS Text 4
/// §8.6.2). `None` when no item has a fullwidth mark.
fn trim_adjacent(
    items: &[CollectedItem],
    atomics: &[LayoutBox],
    doc: &Document,
    trim: &dyn Fn(&CollectedItem) -> TextSpacingTrim,
) -> Option<Vec<CollectedItem>> {
    let marked = |i: &CollectedItem| {
        let mark = |c: char| !c.is_ascii() && Mark::raw(c).is_some();
        matches!(i, CollectedItem::Word { text, .. } if !text.is_ascii() && text.chars().any(mark))
    };
    if !items.iter().any(marked) {
        return None;
    }
    // Which mark of a pair is half width; a mark is (item, byte, character).
    type At = (usize, usize, char);
    let of = |m: At| match &items[m.0] {
        CollectedItem::Word { style_ref, font_size, .. } => {
            Mark::of(m.2, style_ref, doc).map(|k| (k, *font_size))
        }
        _ => None,
    };
    let pair = |p: At, n: At| {
        let ((a, size_a), (b, size_b)) = (of(p)?, of(n)?);
        let cut = match (a, b) {
            (Mark::Open | Mark::Middle | Mark::NarrowOpen, Mark::Open) => n,
            (Mark::Close, Mark::Open) if size_a >= size_b => n,
            (Mark::Close, Mark::Open | Mark::Close | Mark::Middle | Mark::NarrowClose) => p,
            _ => return None,
        };
        let trim = trim(&items[cut.0]);
        (!matches!(trim, TextSpacingTrim::SpaceAll | TextSpacingTrim::TrimAll)).then_some(cut)
    };
    let mut cuts: Vec<At> = Vec::new();
    let mut prev: Option<At> = None;
    for (i, item) in items.iter().enumerate() {
        let text = match item {
            CollectedItem::Word { text, spaces_before: 0, .. } => text,
            // The edges of inline boxes and out-of-flow boxes do not part marks.
            CollectedItem::Atomic { atom, space_before: None, .. }
                if is_edge(&atomics[*atom]) || atomics[*atom].oof_on_line =>
            {
                continue
            }
            CollectedItem::Word { text, .. } => {
                prev = None;
                text
            }
            _ => {
                prev = None;
                continue;
            }
        };
        let all = marked(item) && trim(item) == TextSpacingTrim::TrimAll;
        let fullwidth = |m: At| {
            m.2 != '\u{3000}' && matches!(of(m), Some((Mark::Open | Mark::Close | Mark::Middle, _)))
        };
        for (at, c) in text.char_indices() {
            let here = Mark::raw(c).map(|_| (i, at, c));
            match (prev, here) {
                (_, Some(n)) if all => cuts.extend(fullwidth(n).then_some(n)),
                (Some(p), Some(n)) => cuts.extend(pair(p, n)),
                _ => {}
            }
            prev = here;
        }
    }
    let mut cuts = cuts.into_iter().peekable();
    let mut out = Vec::with_capacity(items.len() + 2 * cuts.len());
    for (i, item) in items.iter().enumerate() {
        let CollectedItem::Word { text: all, .. } = item else {
            out.push(item.clone());
            continue;
        };
        let mut piece = |from: usize, to: usize, is_half: bool| {
            let mut item = item.clone();
            if let CollectedItem::Word { text, spaces_before, space_from, form, gap, .. } = &mut item {
                *text = all[from..to].to_string();
                form.half = is_half;
                if from > 0 {
                    (*spaces_before, *space_from, *gap) = (0, None, 0.0);
                }
            }
            out.push(item);
        };
        let mut from = 0;
        while let Some((_, at, c)) = cuts.next_if(|c| c.0 == i) {
            if at > from {
                piece(from, at, false);
            }
            from = at + c.len_utf8();
            piece(at, from, true);
        }
        if from < all.len() || from == 0 {
            piece(from, all.len(), false);
        }
    }
    Some(out)
}

/// E140-M2: set the first or `last` character of the word `line[at]`, a mark
/// `full` wide, half width: `to`.
fn halve(line: &mut Vec<PlacedItem>, at: usize, last: bool, (full, to): (f32, f32)) {
    let PlacedItem::Word { text, style_ref, y, x, width, form, .. } = &mut line[at] else { return };
    let mut chars = text.char_indices();
    let cut = if last { chars.next_back() } else { chars.nth(1) };
    let cut = cut.map_or(0, |c| c.0);
    if cut == 0 {
        (form.half, *width) = (true, *width - full + to);
        return;
    }
    let rest = text.split_off(cut);
    let others = *width - full;
    let own = if last { others } else { to };
    (form.half, *width) = (!last, own);
    let next = PlacedItem::Word {
        text: rest,
        style_ref: style_ref.clone(),
        y: *y,
        x: *x + own,
        width: if last { to } else { others },
        spaces_before: 0,
        space_w: 0.0,
        form: RunForm { half: last, ..RunForm::default() },
        space_from: None,
    };
    line.insert(at + 1, next);
}

/// E140-M5: the pieces of `word` that lines may break between, without its soft
/// hyphens; `true` where one ends in a soft hyphen (and `soft` ones count).
fn word_pieces(word: &str, soft: bool, rules: &Rules) -> Vec<(String, bool)> {
    let mut out = vec![(String::new(), false)];
    // (`break-all` is for a word of which not even one piece fits.)
    let rules = &Rules { all: false, ..*rules };
    for (i, c) in word.char_indices() {
        if c == '\u{ad}' {
            if soft {
                out.last_mut().unwrap().1 = true;
                out.push((String::new(), false));
            }
            continue;
        }
        // (`hyphens: none`: nothing ends at a soft hyphen.)
        let done = &word[..i];
        if !out.last().unwrap().0.is_empty() && !done.ends_with('\u{ad}') && breaks::between(done, &word[i..], rules) {
            out.push((String::new(), false));
        }
        out.last_mut().unwrap().0.push(c);
    }
    out
}

/// E140-M5: what a line that breaks at a soft hyphen ends in: U+2010 when the font
/// has it (CSS Text 3 §5.4).
fn hyphen_of<'a>(m: &dyn TextMeasurer, style: &'a ComputedStyle, q: &FontQuery) -> &'a str {
    match &style.hyphenate_character {
        Some(s) => s,
        None if m.fallback_metrics("\u{2010}", q).is_empty() => "\u{2010}",
        None => "-",
    }
}

/// E237-M7: what a hyphen cuts off still has the form that joins the rest of the word.
fn joined_end(start: &mut String) {
    if start.ends_with(starfish_style::is_cursive) {
        start.push('\u{200D}');
    }
}

/// E140-M5: the soft hyphen that ends the last word of `line` shows.
fn end_in_hyphen(
    line: &mut [PlacedItem],
    styled: &StyledTree,
    style: &ComputedStyle,
    m: &dyn TextMeasurer,
) {
    let word = line.iter_mut().rev().find(|i| matches!(i, PlacedItem::Word { .. }));
    if let Some(PlacedItem::Word { text, style_ref, width, form, .. }) = word {
        let style = lookup_style(style_ref, styled, style);
        let feats = style.run_features(*form);
        let q = font_query(style, &feats);
        joined_end(text);
        text.push_str(hyphen_of(m, style, &q));
        *width = m.measure(text, &q);
    }
}

/// E22-M1: whether the words of a run `s` break inside when they do not fit.
/// E140-M6: `overflow-wrap: break-word` does not make the min-content width
/// (`at_min`) smaller (CSS Text 3 §5.5).
fn breaks_inside(s: &ComputedStyle, at_min: bool) -> bool {
    matches!(s.word_break, WordBreak::BreakAll | WordBreak::BreakWord)
        || s.overflow_wrap == OverflowWrap::Anywhere
        || s.overflow_wrap == OverflowWrap::BreakWord && !at_min
}

/// Parse a positive-integer HTML attribute (`size`/`cols`/`rows`, E14-M1).
/// `None` if absent / invalid / non-positive.
fn attr_count(doc: &Document, id: NodeId, name: &str) -> Option<u32> {
    doc.get_attribute(id, name)
        .and_then(|v| v.trim().parse::<u32>().ok())
        .filter(|&n| n >= 1)
}

/// Parse an HTML presentational `width`/`height` attribute as a non-negative px
/// count (`"100"` or `"100px"`). `None` if absent / invalid / negative.
fn attr_px(doc: &Document, id: NodeId, name: &str) -> Option<f32> {
    doc.get_attribute(id, name)
        .and_then(|v| v.trim().trim_end_matches("px").parse::<f32>().ok())
        .filter(|v| v.is_finite() && *v >= 0.0)
}

/// E108-M7: what a replaced element is without CSS: its natural size, ratio
/// (width / height), and the size used when there is neither.
struct Natural {
    size: NaturalSize,
    default: (f32, f32),
}

fn natural_size(b: &LayoutBox, style: &ComputedStyle, doc: &Document, images: &dyn ImageSource) -> Natural {
    let id = b.style.node();
    let of_attrs = || {
        let (w, h) = (attr_px(doc, id, "width")?, attr_px(doc, id, "height")?);
        (w > 0.0 && h > 0.0).then_some(w / h)
    };
    let ratio = |(w, h): (f32, f32)| (w > 0.0 && h > 0.0).then_some(w / h);
    let image = || images.natural_size(b.text.as_deref()?);
    let none = NaturalSize::default();
    let (size, default) = match b.kind {
        BoxKind::Image => {
            let size = image().unwrap_or(none);
            // A `content: url()` image or a marker has no attributes of its own.
            let own = matches!(b.style, BoxStyleRef::Node(_));
            let ratio = size.ratio.or_else(|| of_attrs().filter(|_| own));
            let default = if image().is_some() { (300.0, 150.0) } else { (0.0, 0.0) };
            (NaturalSize { ratio, ..size }, default)
        }
        BoxKind::Svg => {
            let view_box = crate::boxtree::parse_view_box(doc.get_attribute(id, "viewBox"));
            // E108-M6: its absolute `width` / `height` are its natural size,
            // also when CSS sizes it otherwise, and give the ratio before the
            // `viewBox`.
            let ratio = of_attrs().or_else(|| view_box.and_then(|v| ratio((v.w, v.h))));
            let (width, height) = (attr_px(doc, id, "width"), attr_px(doc, id, "height"));
            (NaturalSize { width, height, ratio }, (300.0, 150.0))
        }
        BoxKind::Media if doc.tag_name(id) == Some("video") => {
            let size = image().unwrap_or(NaturalSize::of(300.0, 150.0));
            (NaturalSize { ratio: of_attrs().or(size.ratio), ..size }, (300.0, 150.0))
        }
        BoxKind::Media => (NaturalSize { width: Some(300.0), height: Some(54.0), ratio: None }, (300.0, 54.0)),
        BoxKind::Canvas => {
            // (A picture of a view transition has a size in fractions.)
            let side = |name| attr_px(doc, id, name).unwrap_or(0.0);
            let (w, h) = match doc.tag_name(id) {
                Some("canvas") => { let (w, h) = doc.canvas_size(id); (w as f32, h as f32) }
                _ => (side("width"), side("height")),
            };
            (NaturalSize::of(w, h), (300.0, 150.0))
        }
        _ => (none, (300.0, 150.0)),
    };
    let view = view_box(style, size);
    let size = view.map_or(size, |v| NaturalSize::of(v.width, v.height));
    // E215-M4: contained, it has no natural size, and no ratio but that of its attributes
    // (what the tests of `contain-intrinsic-size` want of a canvas is none).
    let size = match style.size_contained() {
        (None, None) => size,
        (w, h) => NaturalSize { width: w.or(size.width), height: h.or(size.height), ratio: of_attrs().filter(|_| b.kind != BoxKind::Canvas) },
    };
    Natural { size, default }
}

/// E215-M2: the part of what is `natural` large that `object-view-box` shows (CSS Images 4
/// §5.4), if any is left.
pub fn view_box(style: &ComputedStyle, natural: NaturalSize) -> Option<Rect> {
    let Some(ClipShape::Inset { top, right, bottom, left, .. }) = style.object_view_box.as_deref() else {
        return None;
    };
    let (w, h) = (natural.width?, natural.height?);
    let (x, y) = (left.resolve(w), top.resolve(h));
    let (width, height) = (w - x - right.resolve(w), h - y - bottom.resolve(h));
    (width > 0.0 && height > 0.0).then_some(Rect { x, y, width, height })
}

/// E108-M7: the ratio of width and height a replaced element keeps.
/// E119-M1: with `auto <ratio>`, its natural ratio comes first.
pub(crate) fn replaced_ratio(
    b: &LayoutBox,
    style: &ComputedStyle,
    doc: &Document,
    images: &dyn ImageSource,
) -> Option<f32> {
    let given = style.aspect_ratio.filter(|r| *r > 0.0);
    let natural = || natural_size(b, style, doc, images).size.ratio;
    if style.aspect_ratio_auto {
        natural().or(given)
    } else {
        given.or_else(natural)
    }
}

/// E135-M4: a replaced element's `width`: a percentage is `auto` for the
/// max-content size of what holds it, and of 0 for the min-content size (CSS
/// Sizing 3 §5.2.1, §5.2.2).
fn probe_width(l: &Length, cbw: f32) -> Length {
    match l {
        Length::Px(_) => l.clone(),
        _ if cbw >= 50_000.0 => Length::Auto,
        _ => l.clone(),
    }
}

/// E108-M7: the content size of a replaced element (CSS 2.1 §10.3.2, §10.4,
/// §10.6.2) styled `style` in a containing block `cbw` wide.
pub(crate) fn replaced_size(
    b: &LayoutBox,
    style: &ComputedStyle,
    cbw: f32,
    doc: &Document,
    images: &dyn ImageSource,
) -> (f32, f32) {
    // E221-M5: its content is as large as it is without the sizes of that axis.
    let keyword = |l: &[&Length]| l.iter().any(|l| matches!(l, Length::Content(_)));
    let (across, down) = ([&style.width, &style.min_width, &style.max_width], [&style.height, &style.min_height, &style.max_height]);
    if keyword(&across) || keyword(&down) {
        let (mut auto, mut s) = (style.clone(), style.clone());
        let (pb_h, pb_v) = match style.box_sizing {
            starfish_style::BoxSizing::BorderBox => replaced_pb(style, cbw),
            _ => (0.0, 0.0),
        };
        let wide = keyword(&across);
        let (size, free, pb) = match wide {
            true => ([&mut s.width, &mut s.min_width, &mut s.max_width], [&mut auto.width, &mut auto.min_width, &mut auto.max_width], pb_h),
            false => ([&mut s.height, &mut s.min_height, &mut s.max_height], [&mut auto.height, &mut auto.min_height, &mut auto.max_height], pb_v),
        };
        free.into_iter().for_each(|l| *l = Length::Auto);
        let (w, h) = replaced_size(b, &auto, cbw, doc, images);
        let content = Length::Px(if wide { w } else { h } + pb);
        size.into_iter().filter(|l| keyword(&[&**l])).for_each(|l| *l = content.clone());
        return replaced_size(b, &s, cbw, doc, images);
    }
    let Natural { mut size, default } = natural_size(b, style, doc, images);
    let mut ratio = replaced_ratio(b, style, doc, images);
    // E212-M6: an SVG document is as large as the window, unless it says else.
    if b.kind == BoxKind::Svg && doc.parent(b.style.node()) == Some(doc.root()) {
        ratio = ratio.filter(|_| size.width.is_some() && size.height.is_some());
        size.width = size.width.or(Some(cbw));
        size.height = size.height.or(b.cb_height);
    }
    let (pb_h, pb_v) = replaced_pb(style, cbw);
    let sizing = style.box_sizing;
    let on_height = |l: &Length| drop_percent(l, b.cb_height);
    let (min_h, max_h) = (on_height(&style.min_height), on_height(&style.max_height));
    let clamp_w = |v| clamp_size(v, &style.min_width, &style.max_width, cbw, sizing, pb_h);
    let clamp_h = |v| clamp_size(v, &min_h, &max_h, cbw, sizing, pb_v);
    let h = on_height(&style.height);
    let h = resolve(&h, cbw).map(|h| content_from_specified(h, sizing, pb_v));
    // shortcut: a ratio alone (`<svg viewBox>`) has no width to go back to and
    // keeps the percentage of the probe; upgrade with a 300px natural width.
    let w = match ratio.is_none() || h.or(size.width).or(size.height).is_some() {
        true => resolve(&probe_width(&style.width, cbw), cbw),
        false => resolve(&style.width, cbw),
    };
    let w = w.map(|w| content_from_specified(w, sizing, pb_h));
    // E108-M6: an `aspect-ratio` of a border-box box is that of its border box
    // (E119-M1: not with `auto`, nor a natural ratio).
    let given = style.aspect_ratio.is_some() && (!style.aspect_ratio_auto || size.ratio.is_none());
    let (bh, bv) = match given && sizing == starfish_style::BoxSizing::BorderBox {
        true => (pb_h, pb_v),
        false => (0.0, 0.0),
    };
    let h_of = |w: f32, r: f32| ((w + bh) / r - bv).max(0.0);
    match (w.map(|w| clamp_w(w.max(0.0))), h.map(|h| clamp_h(h.max(0.0))), ratio) {
        (Some(w), Some(h), _) => (w, h),
        (Some(w), None, Some(r)) => (w, clamp_h(h_of(w, r))),
        (Some(w), None, None) => (w, clamp_h(size.height.unwrap_or(default.1))),
        (None, Some(h), Some(r)) => (clamp_w(((h + bv) * r - bh).max(0.0)), h),
        (None, Some(h), None) => (clamp_w(size.width.unwrap_or(default.0)), h),
        (None, None, None) => {
            let (w, h) = (size.width.unwrap_or(default.0), size.height.unwrap_or(default.1));
            (clamp_w(w), clamp_h(h))
        }
        (None, None, Some(r)) => {
            let w = match size {
                NaturalSize { width: Some(w), .. } => w,
                NaturalSize { height: Some(h), .. } => h * r,
                // E108-M9: a ratio alone (`<svg viewBox>`) fills the line, and adds
                // nothing to the width of a box that is as wide as its content.
                _ if default.0 > 0.0 && cbw < 50_000.0 => {
                    let margins = [&style.margin_left, &style.margin_right].map(|m| resolve_or_zero(m, cbw));
                    (cbw - margins[0] - margins[1] - pb_h).max(0.0)
                }
                _ => 0.0,
            };
            // Both limits at the ratio, as far as they allow.
            let (min_w, max_w) = (clamp_w(0.0), clamp_w(f32::INFINITY));
            let (min_h, max_h) = (clamp_h(0.0), clamp_h(f32::INFINITY));
            let w = w.min(max_w).min(max_h * r).max(min_w).max(min_h * r);
            // shortcut: the limits above take the ratio of the content box.
            (w.min(max_w.max(min_w)), clamp_h(h_of(w, r)))
        }
    }
}

/// Lay out the replaced element `child` as an atomic inline.
fn collect_replaced(c: &mut Collector, child: &LayoutBox) {
    let style = style_of(c.styled, child);
    let cbw = c.cb.content.width;
    let mut sub = child.clone();
    sub.dimensions = Dimensions::default();
    let d = &mut sub.dimensions;
    (d.content.width, d.content.height) = replaced_size(child, &style, cbw, c.doc, c.images);
    let cbw = edge_base(cbw);
    d.margin.left = resolve_or_zero(&style.margin_left, cbw);
    d.margin.right = resolve_or_zero(&style.margin_right, cbw);
    d.margin.top = resolve_or_zero(&style.margin_top, cbw);
    d.margin.bottom = resolve_or_zero(&style.margin_bottom, cbw);
    set_replaced_pb(&mut sub, &style, cbw); // E92-M3
    c.push_atomic(sub);
}

/// Horizontal + vertical padding+border of a replaced element, used as the `pb`
/// for box-sizing / min-max clamping on each axis (E13-M1).
fn replaced_pb(s: &starfish_style::ComputedStyle, cbw: f32) -> (f32, f32) {
    let cbw = edge_base(cbw);
    let h = s.border_left_width
        + s.border_right_width
        + resolve_or_zero(&s.padding_left, cbw)
        + resolve_or_zero(&s.padding_right, cbw);
    let v = s.border_top_width
        + s.border_bottom_width
        + resolve_or_zero(&s.padding_top, cbw)
        + resolve_or_zero(&s.padding_bottom, cbw);
    (h, v)
}

/// E92-M3: an element's own replaced box takes its padding + border around the
/// content size on the line. A `content: url()` image (its pseudo's box carries
/// them) and a `list-style-image` marker borrow another box's style: skipped.
fn set_replaced_pb(sub: &mut LayoutBox, s: &starfish_style::ComputedStyle, cbw: f32) {
    if !matches!(sub.style, BoxStyleRef::Node(_)) {
        return;
    }
    let d = &mut sub.dimensions;
    d.border.left = s.border_left_width;
    d.border.right = s.border_right_width;
    d.border.top = s.border_top_width;
    d.border.bottom = s.border_bottom_width;
    d.padding.left = resolve_or_zero(&s.padding_left, cbw);
    d.padding.right = resolve_or_zero(&s.padding_right, cbw);
    d.padding.top = resolve_or_zero(&s.padding_top, cbw);
    d.padding.bottom = resolve_or_zero(&s.padding_bottom, cbw);
}

/// Clamp a replaced element's content size on one axis, guarded so the default
/// (min=Auto / max=Auto) path is the identity (E13-M1).
fn clamp_replaced(
    v: f32,
    min: &Length,
    max: &Length,
    cbw: f32,
    bs: starfish_style::BoxSizing,
    pb: f32,
) -> f32 {
    if matches!(min, Length::Auto) && matches!(max, Length::Auto) {
        return v;
    }
    clamp_size(v, min, max, cbw, bs, pb)
}

/// A percentage `min/max-height` (E90-M4: and `height`) resolves against the
/// containing block's HEIGHT: E93-M4: `cbh` (the box's `cb_height`) when it is
/// definite, else it acts as `Auto` (ignored). Percent `min/max-width` keeps
/// resolving against `cbw`, so this is only applied on the height axis.
pub(crate) fn drop_percent(l: &Length, cbh: Option<f32>) -> Length {
    match (l, cbh) {
        (Length::Px(_) | Length::Auto | Length::Content(_), _) => l.clone(),
        (l, h) => h.and_then(|h| resolve(l, h)).map_or(Length::Auto, Length::Px), // (E221-M3: `calc()` too.)
    }
}

/// E22-M2 justify: distribute `slack` px evenly across the line's gaps: those before an item
/// with a space there, and E237-M9 those [`widens`] finds. The accumulated shift is added to
/// what is after it (in visual order), so the last fragment's right edge reaches the line's
/// available extent. `false`: there is no gap.
/// (E211-M8: or before the first one, if the line, which begins at `start`, has preserved spaces there.)
fn justify_line<'a>(
    line: &mut Vec<PlacedItem>,
    (start, slack): (f32, f32),
    atomics: &[LayoutBox],
    style_of: &dyn Fn(&BoxStyleRef) -> &'a ComputedStyle,
    m: &dyn TextMeasurer,
) -> bool {
    if slack <= 0.0 {
        return true;
    }
    // E140-M7: what is before a preserved tab stays, for the tab stops to line up
    // (CSS Text 3 §6.4.1).
    let tab = |i: &PlacedItem| {
        matches!(i, PlacedItem::Word { text, width, spaces_before: 0, .. }
            if text.is_empty() && *width > 0.0)
    };
    let after = line.iter().rposition(tab).map_or(0, |i| i + 1);
    let leads = after == 0 && matches!(line.first(), Some(PlacedItem::Word { x, .. }) if *x > start + 0.01);
    let skips = |i: &PlacedItem| matches!(i, PlacedItem::Atomic { atom, .. } if atomics[*atom].oof_on_line || is_edge(&atomics[*atom]));
    // Each with how many gaps there are before it: several for preserved spaces.
    let mut out: Vec<(PlacedItem, f32)> = Vec::with_capacity(line.len());
    let mut before: Option<(Option<char>, TextJustify)> = None;
    for (at, item) in line.drain(..).enumerate() {
        if at < after || skips(&item) {
            out.push((item, 0.0));
            continue;
        }
        let (space, n) = match &item {
            PlacedItem::Word { space_from, spaces_before, .. } => (*space_from, (*spaces_before).max(1)),
            PlacedItem::Atomic { space_from, .. } => (*space_from, 1),
        };
        let spaced = space.is_some_and(|n| (before.is_some() || leads) && style_of(&BoxStyleRef::Node(n)).text_justify != TextJustify::None);
        let n = f32::from(n) + f32::from(before.is_some_and(|b| b.1 != TextJustify::None && b.0.is_some_and(is_separator)));
        let count = |gap: bool| if spaced { n } else { f32::from(gap) };
        let PlacedItem::Word { text, style_ref, x, form, .. } = &item else {
            let gap = space.is_none() && before.is_some_and(|b| b.0.is_some() && widens(b.0, None, b.1));
            before = Some((None, before.map_or(TextJustify::Auto, |b| b.1)));
            out.push((item, count(gap)));
            continue;
        };
        let (style, left) = (style_of(style_ref), *x);
        let how = style.text_justify;
        let mut cuts = vec![(0, count(space.is_none() && before.is_some_and(|b| widens(b.0, text.chars().next(), if b.1 == TextJustify::None { b.1 } else { how }))))];
        let after = text.char_indices().skip(1);
        cuts.extend(text.chars().zip(after).filter(|(a, (_, b))| widens(Some(*a), Some(*b), how)).map(|(_, (i, _))| (i, 1.0)));
        before = text.chars().next_back().map(|c| (Some(c), how)).or(before);
        let feats = style.run_features(*form);
        let q = font_query(style, &feats);
        for (n, &(from, gap)) in cuts.iter().enumerate() {
            let mut piece = item.clone();
            if let (PlacedItem::Word { text, x, width, spaces_before, space_from, .. }, true) = (&mut piece, cuts.len() > 1) {
                let to = cuts.get(n + 1).map_or(text.len(), |c| c.0);
                *x = left + m.measure(&text[..from], &q);
                *width = m.measure(&text[from..to], &q);
                *text = text[from..to].to_string();
                if n > 0 {
                    (*spaces_before, *space_from) = (0, None);
                }
            }
            out.push((piece, gap));
        }
    }
    let gaps: f32 = out.iter().map(|i| i.1).sum();
    let each = slack / gaps.max(1.0);
    let mut cum = 0.0f32;
    for (mut item, gap) in out {
        if gap > 0.0 {
            let extra = each * gap;
            cum += extra;
            // (Lines under the text go on over such a gap.)
            let space = matches!(&item, PlacedItem::Word { space_from: Some(_), .. } | PlacedItem::Atomic { space_from: Some(_), .. });
            if let Some(PlacedItem::Word { width, .. }) = line.last_mut().filter(|_| !space) {
                *width += extra;
            }
        }
        let (PlacedItem::Word { x, .. } | PlacedItem::Atomic { x, .. }) = &mut item;
        *x += cum;
        line.push(item);
    }
    gaps > 0.0
}

fn lets_wrap(s: &ComputedStyle) -> bool {
    s.white_space.wraps() && s.text_wrap != TextWrap::Nowrap
}

/// Whether `c` is a word separator, but the space (CSS Text 3 §6.4).
fn is_separator(c: char) -> bool {
    matches!(c, '\u{A0}' | '\u{1361}' | '\u{10100}' | '\u{10101}' | '\u{1039F}' | '\u{1091F}')
}

/// E237-M9: whether justifying widens what is between two characters, or one and an atomic
/// inline (`None`), without a space there (CSS Text 3 §6.4).
// shortcut: not within Hebrew and the like, whose text is turned here; upgrade when a page
// asks for `inter-character` there.
fn widens(a: Option<char>, b: Option<char>, how: TextJustify) -> bool {
    let ideograph = |c: char| {
        is_cjk(c) && !matches!(c, '\u{3130}'..='\u{318F}' | '\u{3200}'..='\u{321E}' | '\u{3260}'..='\u{327E}' | '\u{AC00}'..='\u{D7A3}' | '\u{FFA0}'..='\u{FFDC}')
    };
    let joins = |c: char| matches!(c, '\u{590}'..='\u{8FF}' | '\u{1800}'..='\u{18AF}' | '\u{A840}'..='\u{A87F}' | '\u{FB1D}'..='\u{FDFF}' | '\u{FE70}'..='\u{FEFF}' | '\u{10800}'..='\u{10FFF}' | '\u{1E800}'..='\u{1EFFF}');
    let any = |f: &dyn Fn(char) -> bool| a.is_some_and(f) || b.is_some_and(f);
    use unicode_properties::{GeneralCategory, GeneralCategoryGroup, UnicodeGeneralCategory};
    let on = |c: char| c.general_category_group() == GeneralCategoryGroup::Mark || c.general_category() == GeneralCategory::Format;
    match how {
        _ if b.is_some_and(on) || a == Some('\u{200D}') => false,
        TextJustify::None => false,
        TextJustify::InterWord => a.is_some_and(is_separator),
        TextJustify::Auto => a.is_some_and(is_separator) || any(&ideograph),
        TextJustify::InterCharacter => (a.is_some() || b.is_some()) && (a.is_some_and(is_separator) || !any(&joins)),
    }
}

/// E237-M9: `text-group-align` of a block container: the room all its lines have left goes to
/// one side of them, or both.
pub(crate) fn align_group(b: &mut LayoutBox, style: &ComputedStyle, styled: &StyledTree) {
    let rtl = style.direction == Direction::Rtl;
    let to = match style.text_group_align() {
        None => return,
        Some("start") => f32::from(rtl),
        Some("end") => f32::from(!rtl),
        Some("right") => 1.0,
        Some("center") => 0.5,
        _ => 0.0,
    };
    // The lines in its formatting context, each with what is in it.
    fn lines<'a>(b: &'a mut LayoutBox, styled: &StyledTree, out: &mut Vec<&'a mut LayoutBox>) {
        for c in &mut b.children {
            if c.kind == BoxKind::LineBox {
                out.push(c);
            } else if c.kind == BoxKind::AnonymousBlock || {
                let s = style_of(styled, c);
                c.kind == BoxKind::BlockContainer && !is_out_of_flow(&s) && s.display == Display::Block && !s.overflow.scrolls()
            } {
                lines(c, styled, out);
            }
        }
    }
    let mut all = Vec::new();
    lines(b, styled, &mut all);
    let room = |l: &LayoutBox| {
        let of = l.children.iter().filter(|c| !c.oof_on_line).map(|c| c.dimensions.margin_box());
        let (from, to) = of.fold((f32::INFINITY, f32::NEG_INFINITY), |a, r| (a.0.min(r.x), a.1.max(r.x + r.width)));
        let line = l.dimensions.content;
        (from <= to).then_some((from - line.x, line.x + line.width - to))
    };
    let Some(least) = all.iter().filter_map(|l| room(l)).map(|r| r.0 + r.1).reduce(f32::min).filter(|r| *r > 0.0) else { return };
    for l in all {
        let Some((before, after)) = room(l) else { continue };
        // (Its own alignment is in what is left.)
        let dx = least * (to - before / (before + after));
        l.children.iter_mut().filter(|c| !c.oof_on_line).for_each(|c| translate_box(c, dx, 0.0));
    }
}

/// E67-M1 balance lower bound: the widest single unbreakable item (word/atomic)
/// among the collected items, measured the same way the breaker measures words.
/// Wrapping at less than this would force an overflow and change the line count.
fn widest_item_width(
    items: &[CollectedItem],
    m: &dyn TextMeasurer,
    styled: &StyledTree,
    container_style: &starfish_style::ComputedStyle,
) -> f32 {
    let mut max_w = 0.0f32;
    for it in items {
        let w = match it {
            CollectedItem::Word {
                text,
                style_ref,
                font_size,
                letter_spacing,
                word_spacing,
                form,
                ..
            } => {
                let style = match style_ref {
                    BoxStyleRef::Node(id) | BoxStyleRef::Anonymous(id) => styled.get(*id),
                    BoxStyleRef::Generated { origin, side } => {
                        styled.pseudo_style(*origin, side.clone())
                    }
                };
                let style = style.unwrap_or(container_style);
                let feats = style.run_features(*form);
                let q = FontQuery {
                    family: &style.font_family,
                    style: style.font_style,
                    weight: style.font_weight,
                    size: *font_size,
                    letter_spacing: *letter_spacing,
                    word_spacing: *word_spacing,
                    features: &feats,
                    kerning: style.font_kerning,
                    variations: style.font_variations(),
                };
                m.measure(text, &q)
            }
            CollectedItem::Atomic { width, .. } => *width,
            CollectedItem::ForcedBreak | CollectedItem::Tab { .. } => 0.0,
        };
        max_w = max_w.max(w);
    }
    max_w
}

/// E108-M7: move a fragment of a line by its `offset`, its own and that of the
/// inline boxes around it; `moved`: how far it was moved with those.
fn move_relative(b: &mut LayoutBox, moved: (f32, f32), offset: &dyn Fn(&LayoutBox) -> (f32, f32)) {
    let to = offset(b);
    if to != moved {
        translate_box(b, to.0 - moved.0, to.1 - moved.1);
    }
    if b.kind == BoxKind::InlineBox {
        b.children.iter_mut().for_each(|c| move_relative(c, to, offset));
    }
}

/// Recursively translate a box subtree's absolute content origins by `(dx,dy)`.
pub(crate) fn translate_box(b: &mut LayoutBox, dx: f32, dy: f32) {
    b.dimensions.content.x += dx;
    b.dimensions.content.y += dy;
    for c in &mut b.children {
        translate_box(c, dx, dy);
    }
}

/// Lay out the inline-level children of `b` into `LineBox` children. Returns the
/// total height of all line boxes (consumed by the block as its content height
/// when `height: auto`).
#[allow(clippy::too_many_arguments)]
pub(crate) fn layout_inline(
    b: &mut LayoutBox,
    doc: &Document,
    styled: &StyledTree,
    m: &dyn TextMeasurer,
    images: &dyn ImageSource,
    floats: &mut FloatContext,
    cache: &LayoutCache,
) -> f32 {
    let container_style = style_of(styled, b);
    let origin = b.dimensions.content;
    let avail = origin.width;
    let align = container_style.text_align;

    let mut collector = Collector {
        doc,
        styled,
        m,
        images,
        cache,
        cb: b.dimensions,
        out: Vec::new(),
        atomics: Vec::new(),
        pending_space: None,
        marker: None,
        inside_marker: None,
        markers: Vec::new(),
        decos: Vec::new(),
    };
    collect_items(&mut collector, b);
    let items = std::mem::take(&mut collector.out);
    // E237-M5
    // E237-M6: whether a box that ends or begins between two texts is an isolate, or has an
    // edge with a width there: the cursive scripts go to the left, so what begins does so with
    // its right edge.
    // shortcut: not so Mongolian, whose letters are beside the other edge; for when a page
    // has such a box in one of its words.
    let apart = |a: &BoxStyleRef, c: &BoxStyleRef| {
        let up = |r: &BoxStyleRef| std::iter::successors(Some(r.node()), |&n| doc.composed_parent(n)).take_while(|n| *n != b.style.node()).collect::<Vec<_>>();
        let (ends, begins) = (up(a), up(c));
        let both = ends.iter().rev().zip(begins.iter().rev()).take_while(|(a, b)| a == b).count();
        let parts = |n: &NodeId, right: bool| styled.get(*n).is_some_and(|s| {
            let (margin, border, padding) = match right {
                true => (&s.margin_right, s.border_right_width, &s.padding_right),
                false => (&s.margin_left, s.border_left_width, &s.padding_left),
            };
            matches!(s.unicode_bidi, UnicodeBidi::Isolate | UnicodeBidi::IsolateOverride | UnicodeBidi::Plaintext)
                || border != 0.0 || resolve_or_zero(margin, avail) != 0.0 || resolve_or_zero(padding, avail) != 0.0
        });
        ends[..ends.len() - both].iter().any(|n| parts(n, false)) || begins[..begins.len() - both].iter().any(|n| parts(n, true))
    };
    let items = crate::autospace::join(items, &collector.atomics, &apart);
    let word_space = |r: &BoxStyleRef| lookup_style(r, styled, &container_style).word_space();
    let items = crate::autospace::separate(items, &collector.atomics, &word_space);
    // E237-M3
    let run_style = |r: &BoxStyleRef| lookup_style(r, styled, &container_style);
    let items = crate::autospace::part(items, collector.inside_marker, &collector.atomics, doc, &run_style);
    // E236-M5: a marker is apart from the text, unless its own style says something else.
    let marker_at = collector.inside_marker;
    let way = marker_at.and_then(|i| match &items[i] {
        CollectedItem::Word { style_ref, .. } => Some(marker_way(style_ref, styled, &container_style)),
        _ => None,
    });
    let texts = || items.iter().enumerate().filter(|i| Some(i.0) != marker_at).filter_map(|i| match i.1 {
        CollectedItem::Word { text, style_ref, .. } => Some((text.as_str(), style_ref)),
        _ => None,
    });
    let mut markers = std::mem::take(&mut collector.markers);
    let dir = match container_style.unicode_bidi {
        UnicodeBidi::Plaintext => crate::bidi::plaintext(&texts().map(|t| t.0).collect::<String>()),
        _ => container_style.direction,
    };
    let bidi = crate::bidi::Bidi { doc, styled, m, container: b.style.node(), style: &container_style, dir, marker: None };
    // Whether a line can have another order than that of its text.
    let turns = dir == Direction::Rtl
            || container_style.unicode_bidi == UnicodeBidi::BidiOverride
            || texts().any(|t| t.0.chars().any(|c| c >= '\u{590}'))
            || collector.atomics.iter().any(|a| a.cb_rtl)
            || way.is_some_and(|w| w.1 == Direction::Rtl)
            || markers.iter().any(|t| t.chars().any(|c| c >= '\u{590}'))
            || texts().fold((None, false), |(last, any), t| (Some(t.1), any || last != Some(t.1) && bidi.turns(t.1))).1;
    let mut atomics = std::mem::take(&mut collector.atomics);
    let marker = collector.marker.take();
    // E140-M2: `marks`: the last character of each item, when a mark not half
    // width already; empty when there is no fullwidth mark at all.
    let trim = |i: &CollectedItem| match i {
        CollectedItem::Word { style_ref, .. } => {
            spacing_trim(lookup_style(style_ref, styled, &container_style))
        }
        _ => TextSpacingTrim::SpaceAll,
    };
    let trimmed = trim_adjacent(&items, &atomics, doc, &trim);
    let last_mark = |i: &CollectedItem| match i {
        CollectedItem::Word { text, style_ref, form: RunForm { half: false, .. }, .. } => {
            let c = text.chars().next_back().filter(|c| Mark::raw(*c).is_some())?;
            Some((c, style_ref.clone()))
        }
        _ => None,
    };
    let marks: Vec<_> = trimmed.iter().flatten().map(last_mark).collect();
    let items = trimmed.unwrap_or(items);
    // The widths, full and half, of a fullwidth `kind` mark that ends a run `r`.
    let half_width = |c: char, r: &BoxStyleRef, kind: Mark| {
        let style = lookup_style(r, styled, &container_style);
        let trim = spacing_trim(style);
        let fixed = matches!(trim, TextSpacingTrim::SpaceAll | TextSpacingTrim::TrimAll);
        if fixed || Mark::of(c, r, doc) != Some(kind) {
            return None;
        }
        let mut buf = [0; 4];
        let text = &*c.encode_utf8(&mut buf);
        let width = |half| m.measure(text, &font_query(style, &style.run_features(RunForm { half, ..RunForm::default() })));
        Some((trim, (width(false), width(true))))
    };
    // E217-M4: an annotation wider than its base goes over the text beside the ruby.
    let of_run = |r: &BoxStyleRef| lookup_style(r, styled, &container_style).clone();
    let items = crate::ruby::overhang(items, &mut atomics, (dir, doc, styled), &of_run, m);
    let atomics_relative = atomics.iter().any(|a| style_of(styled, a).position == Position::Relative);
    let decos = std::mem::take(&mut collector.decos);
    // Provisional band height for float queries (§3.4): the container's used
    // line-height. Lines below a float return to full width.
    let aligner = Aligner::new(b.style.node(), &container_style, doc, styled, m, cache.frame.get() == Frame::Left);
    let list_item = b.kind == BoxKind::BlockContainer && container_style.list_item;
    let band_h = aligner.root.line_height;
    // The width of a space of the run `r`.
    let space_of = |r: &BoxStyleRef| {
        let style = lookup_style(r, styled, &container_style);
        m.measure(" ", &font_query(style, &style.effective_font_features()))
    };

    // E158-M3: what kerning puts between two items next to each other: `a` ends with a
    // character of the run in it, `b` is a word. Text is one across boxes, as long as
    // the font is.
    let b_style = b.style.clone();
    let kern = |a: Option<&(char, BoxStyleRef)>, b: &CollectedItem| -> f32 {
        let (Some((a, r)), CollectedItem::Word { text, style_ref, spaces_before, form: RunForm { half: false, .. }, .. }) = (a, b) else {
            return 0.0;
        };
        let Some(b) = text.chars().next() else { return 0.0 };
        let (old, style) = (lookup_style(r, styled, &container_style), lookup_style(style_ref, styled, &container_style));
        let feats = style.effective_font_features();
        let q = font_query(style, &feats);
        let isolate = |r: &BoxStyleRef, s: &ComputedStyle| *r != b_style && matches!(s.unicode_bidi, UnicodeBidi::Isolate | UnicodeBidi::IsolateOverride | UnicodeBidi::Plaintext);
        let same = r == style_ref || !isolate(r, old) && !isolate(style_ref, style) && {
            let feats = old.effective_font_features();
            let o = font_query(old, &feats);
            (o.family, o.style, o.weight, o.size) == (q.family, q.style, q.weight, q.size)
                && (o.kerning, o.features, o.variations) == (q.kerning, q.features, q.variations)
        };
        if same { m.kern(*a, *spaces_before > 0, b, &q) } else { 0.0 }
    };
    let end_of = |i: &CollectedItem| match i {
        CollectedItem::Word { text, style_ref, form: RunForm { half: false, .. }, .. } => Some((text.chars().next_back()?, style_ref.clone())),
        _ => None,
    };

    // E22-M2 text-indent: the first line starts that much later. `%` resolves against
    // the containing block's content inline-extent (`avail`). E211-M8: `each-line`: also one
    // after a forced break; `hanging`: all other lines in place of those.
    let text_indent = container_style.text_indent.resolve(avail);
    let (hanging, each_line) = container_style.text_indent_on;
    let text_indent_of = |line: usize, after_break: bool| {
        if (line == 0 || each_line && after_break) != hanging { text_indent } else { 0.0 }
    };
    // E237-M4: how wide the first or last character of an item is, if its `hanging-punctuation`
    // lets it hang.
    let hanging_width = |c: Option<char>, r: &BoxStyleRef, hangs: &dyn Fn(char, &HangingPunctuation) -> bool| {
        let style = lookup_style(r, styled, &container_style);
        let c = c.filter(|c| hangs(*c, &style.hanging_punctuation))?;
        Some(m.measure(c.encode_utf8(&mut [0; 4]), &font_query(style, &style.effective_font_features())))
    };
    let nothing = |i: &CollectedItem, atomics: &[LayoutBox]| matches!(i, CollectedItem::Atomic { atom, width, .. }
        if atomics[*atom].oof_on_line || *width == 0.0 && is_edge(&atomics[*atom]));
    let hangs_first = match items.iter().find(|i| !nothing(i, &atomics)) {
        Some(CollectedItem::Word { text, style_ref, spaces_before: 0, .. }) => {
            hanging_width(text.chars().next(), style_ref, &|c, h| h.first && opens(c)).unwrap_or(0.0)
        }
        _ => 0.0,
    };
    // At the end of the `last` line, or else of any; whether only when it does not fit.
    let hangs_last = |text: &str, r: &BoxStyleRef, last: bool| {
        let c = text.chars().next_back();
        hanging_width(c, r, &|c, h| last && h.last && closes(c)).map(|w| (w, false)).or_else(|| {
            let only_if = lookup_style(r, styled, &container_style).hanging_punctuation.end == Some(false);
            hanging_width(c, r, &|c, h| h.end.is_some() && stops(c)).map(|w| (w, only_if))
        })
    };
    let any_hangs = items.iter().any(|i| {
        let CollectedItem::Word { style_ref, .. } = i else { return false };
        lookup_style(style_ref, styled, &container_style).hanging_punctuation != HangingPunctuation::default()
    });
    let indent_of = |line: usize, after_break: bool| {
        text_indent_of(line, after_break) - if line == 0 { hangs_first } else { 0.0 }
    };

    // Soft-wrap is allowed only when the container's white-space wraps (§2.3)
    // and `text-wrap-mode` is not `nowrap` (E67-M3: text_wrap == Nowrap).
    // E211-M6: or that of an inline box in it (`may_break` tells where).
    let wraps = lets_wrap(&container_style)
        || items.iter().any(|i| {
            let run = match i {
                CollectedItem::Word { style_ref, .. } | CollectedItem::Tab { style_ref, .. } => Some(style_ref),
                _ => None,
            };
            [run, space_of_item(i)].into_iter().flatten().any(|r| lets_wrap(lookup_style(r, styled, &container_style)))
        });
    // E219-M2: the height, the baseline and the inline boxes of a line. `text-box-trim` makes
    // the first one begin further down: what is over that sticks out of it.
    let trims = crate::block::join_trim(b.trim, &container_style);
    let raise = |line: &mut [PlacedItem], baseline: &mut f32, deco_ys: &mut [f32], up: f32| {
        *baseline -= up;
        deco_ys.iter_mut().for_each(|y| *y -= up);
        for item in line {
            let (PlacedItem::Word { y, .. } | PlacedItem::Atomic { y, .. }) = item;
            *y -= up;
        }
    };
    let line_of = |line: &mut [PlacedItem], atomics: &[LayoutBox], breaks: bool, first: bool| {
        let (mut height, mut baseline, mut deco_ys) = aligner.line(line, atomics, &decos, breaks, list_item);
        if first && trims.start && height > 0.0 {
            let up = aligner.trim(height, baseline).0;
            height -= up;
            // (Lines of `vertical-lr` are turned over later.)
            if !aligner.mirrored {
                raise(line, &mut baseline, &mut deco_ys, up);
            }
        }
        (height, baseline, deco_ys)
    };
    // E22-M1 line-breaking controls.
    let block_feats = container_style.effective_font_features();
    let block_font = font_query(&container_style, &block_feats);
    let half_ch = m.measure("0", &block_font) / 2.0;

    // E108-M7: where a line may break, and the width of what is stuck to the end
    // of each item.
    let at_min = cache.at_min.get();
    let anywhere = |i: &CollectedItem| match i {
        CollectedItem::Word { style_ref, .. } => {
            let style = lookup_style(style_ref, styled, &container_style);
            style.line_break == LineBreak::Anywhere // E118-M3
        }
        _ => false,
    };
    let text = |i: &CollectedItem| match i {
        CollectedItem::Word { style_ref, .. } => {
            rules_of(lookup_style(style_ref, styled, &container_style), doc, style_ref.node())
        }
        _ => rules_of(&container_style, doc, doc.root()),
    };
    let ws_wraps = |r: Option<&BoxStyleRef>| {
        lets_wrap(r.map_or(&container_style, |r| lookup_style(r, styled, &container_style)))
    };
    let mut may_break = break_opportunities(&items, &atomics, &anywhere, &text, &ws_wraps, doc);
    // E211-M6: with `break-spaces` a tab stays with the text before it.
    for (i, pair) in items.windows(2).enumerate() {
        may_break[i] |= pair.iter().any(|i| matches!(i, CollectedItem::ForcedBreak));
        if let [CollectedItem::Word { text, .. }, CollectedItem::Tab { style_ref, .. }] = pair {
            let ws = lookup_style(style_ref, styled, &container_style).white_space;
            may_break[i] &= ws != WhiteSpace::BreakSpaces || text.ends_with(|c| c == ' ' || other_space(c));
        }
    }
    let mut stuck = vec![0.0_f32; items.len()];
    for i in (1..items.len()).rev().filter(|i| wraps && !may_break[*i - 1]) {
        let width = match &items[i] {
            // (E211-M5: what hangs.)
            CollectedItem::Word { text, style_ref, .. }
                if !text.is_empty() && stuck[i] == 0.0
                    && hangs(text, lookup_style(style_ref, styled, &container_style).white_space) => 0.0,
            CollectedItem::Word { text, style_ref, spaces_before, form, gap, font_size, .. } => {
                let style = lookup_style(style_ref, styled, &container_style);
                let space = if *spaces_before > 0 { space_of(style_ref) } else { 0.0 };
                m.measure(text, &font_query(style, &style.run_features(*form))) + space + gap * font_size
                    + kern(end_of(&items[i - 1]).as_ref(), &items[i])
            }
            // (The space a box ends with hangs.)
            CollectedItem::Atomic { width, .. } => *width,
            CollectedItem::Tab { .. } => half_ch,
            _ => 0.0,
        };
        stuck[i - 1] = width + stuck[i];
    }
    // E211-M8: a word that may break anywhere if nothing else can break the line lets it
    // break before and after itself, too.
    let last_resort = |i: &CollectedItem| match i {
        CollectedItem::Word { style_ref, .. } => breaks_inside(lookup_style(style_ref, styled, &container_style), at_min),
        _ => false,
    };
    let loose: Vec<bool> = items.windows(2).map(|p| last_resort(&p[0]) || last_resort(&p[1])).collect();

    // E140-M2: the widths of the closing mark at the end of what `item` cannot be
    // parted from, and the item that is.
    let end_mark = |item: usize| {
        let end = (item..marks.len()).find(|&k| k + 1 == marks.len() || may_break[k])?;
        let (c, r) = marks[end].as_ref()?;
        Some((end, half_width(*c, r, Mark::Close)?.1))
    };

    // E237-M4: how much of what each item cannot be parted from may hang at the end of a line.
    let mut may_hang: Vec<f32> = Vec::new();
    if any_hangs {
        may_hang.resize(items.len(), 0.0);
        let (mut own, mut open, mut last) = (0.0, true, true);
        for (i, item) in items.iter().enumerate().rev() {
            if i + 1 == items.len() || may_break[i] {
                (own, open) = (0.0, true);
            }
            if !nothing(item, &atomics) {
                if let (true, CollectedItem::Word { text, style_ref, .. }) = (open, item) {
                    own = hangs_last(text, style_ref, last).map_or(0.0, |h| h.0);
                }
                (open, last) = (false, false);
            }
            may_hang[i] = own;
        }
    }

    // E67-M1 text-wrap: balance. The greedy line breaker is factored into this
    // closure so it can be re-run against a narrower effective wrap width
    // `wrap_avail` (capping the usable inline extent) without changing behaviour:
    // called once with the real `avail` for the default/`wrap` path (byte-identical),
    // and repeatedly with candidate widths during the balance binary search.
    // `wrap_avail` substitutes the container `avail` used for fitting decisions;
    // float insets (`band`) apply relative to it — but balance only runs when there
    // are no insets, so it simply caps the width. Returns `(lines, line_y_end)`.
    // E115-M3: the number of items on the first line of the last
    // `break_lines`, the item being placed, and where the first line ends
    // when it is in its first-line styles.
    let first_end: std::cell::Cell<Option<usize>> = std::cell::Cell::new(None);
    let at = std::cell::Cell::new(0usize);
    let end_first = std::cell::Cell::new(None::<usize>);
    let first_only = std::cell::Cell::new(false); // E115-M5: stop once the first line is found
    // E133-M5: per line, the least it is down and the height of its band, where
    // `fit_lines` found that the first guess does not do.
    let spots = std::cell::RefCell::new(Vec::<(f32, f32)>::new());
    let spot = |i: usize| spots.borrow().get(i).copied().unwrap_or((0.0, band_h));
    // The insets of the floats in the band of height `h` at `y`.
    let insets = |floats: &FloatContext, y: f32, h: f32, width: f32| {
        floats.line_offsets(origin.y + y, h, origin.x, origin.x + width)
    };
    // E211-M7: `wrap_avail` is that of each paragraph (what a forced break ends); the last
    // one goes for those after it, too.
    let break_lines = |floats: &FloatContext,
                       atomics: &[LayoutBox],
                       wrap_avail: &[f32],
                       items: Vec<CollectedItem>|
     -> (Vec<Line>, f32) {
        first_end.set(None);
        let soft = std::cell::Cell::new(false); // E140-M2: the line starts after a soft wrap
        let from = std::cell::RefCell::new(Vec::new());
        // Greedy line breaking, float-aware. The available band `(start, avail)` is
        // recomputed from `floats` at each line's y. `start`/`cursor_x` are relative
        // to `origin.x`.
        let mut lines: Vec<Line> = Vec::new();
        let mut cur: Vec<PlacedItem> = Vec::new();
        let mut cursor_x;
        let mut line_y = 0.0f32;

        // Band for the current (in-progress) line.
        let paragraph = std::cell::Cell::new(0);
        let forced = std::cell::Cell::new(false); // the line before ended in a forced break
        let band = |line: usize, y: &mut f32| -> (f32, f32) {
            let wrap_avail = wrap_avail[paragraph.get().min(wrap_avail.len() - 1)];
            let (least, h) = spot(line);
            *y = y.max(least);
            let (left_inset, right_inset) = insets(floats, *y, h, wrap_avail);
            let line_avail = (wrap_avail - left_inset - right_inset).max(0.0);
            // E134-M5: the indent is at the start of the line, the right in `rtl`.
            let indent = indent_of(line, forced.get());
            let start = if container_style.direction == Direction::Rtl { 0.0 } else { indent };
            (left_inset + start, if indent == 0.0 { line_avail } else { (line_avail - indent).max(0.0) })
        };
        let (mut line_start, mut line_avail) = band(0, &mut line_y);

        cursor_x = line_start;

        // A per-space advance (incl. word-spacing) carried onto PlacedItem::Word.
        let mut commit_line = |cur: &mut Vec<PlacedItem>,
                               line_start: &mut f32,
                               line_avail: &mut f32,
                               line_y: &mut f32,
                               forced_end: bool| {
            if first_end.get().is_none() {
                first_end.set(Some(at.get()));
            }
            let mut items = std::mem::take(cur);
            let mut from = from.take();
            // E108-M7: the space at the end of the line hangs also in a box that
            // ends there.
            let is_end = |i: &PlacedItem| {
                matches!(i, PlacedItem::Atomic { atom, .. } if is_edge(&atomics[*atom]) && !is_start_edge(&atomics[*atom]))
            };
            let ends = items.iter().rev().take_while(|i| is_end(i)).count();
            // E140-M2: `trim-both`: a closing mark at the end of a line is half width.
            soft.set(!forced_end);
            if let Some(i) = (items.len() - ends).checked_sub(1).filter(|_| !marks.is_empty()) {
                let mark = match &items[i] {
                    PlacedItem::Word { text, style_ref, form: RunForm { half: false, .. }, .. } => {
                        text.chars().next_back().and_then(|c| half_width(c, style_ref, Mark::Close))
                    }
                    _ => None,
                };
                if let Some((TextSpacingTrim::TrimBoth, widths)) = mark {
                    halve(&mut items, i, true, widths);
                }
            }
            for i in (items.len() - ends).max(1)..items.len() {
                let right = items[i - 1].right_edge();
                if let PlacedItem::Atomic { x, .. } = &mut items[i] {
                    *x = right;
                }
            }
            let (height, baseline, deco_ys) = line_of(&mut items, atomics, forced_end, lines.is_empty());
            from.resize(items.len(), at.get());
            lines.push(Line {
                items,
                from,
                start: *line_start,
                avail: *line_avail,
                y: *line_y,
                height,
                baseline,
                forced: forced_end,
                deco_ys,
            });
            *line_y += height;
            paragraph.set(paragraph.get() + forced_end as usize);
            forced.set(forced_end);
            let (s, a) = band(lines.len(), line_y);
            *line_start = s;
            *line_avail = a;
        };

        let items_empty = items.is_empty();
        let count = items.len();
        let mut wrapped = false; // E115-M5: the line was just ended before this item
        let mut chain_w = 0.0f32;
        let mut ends_soft = false; // E140-M5: a soft hyphen is before this item
        let mut before: Option<(char, BoxStyleRef)> = None; // E158-M3: the last item, a word
        for (item_i, item) in items.into_iter().enumerate() {
        from.borrow_mut().resize(cur.len(), at.get());
        at.set(item_i);
        if first_only.get() && first_end.get().is_some() {
            break;
        }
        // E115-M5: the first line ends where it did in its first-line styles,
        // though the next item, in its own, would fit after it (a forced
        // break ends it anyway).
        let forced = matches!(item, CollectedItem::ForcedBreak);
        if end_first.get() == Some(item_i) && first_end.get().is_none() && !cur.is_empty() && !forced {
            commit_line(
                &mut cur,
                &mut line_start,
                &mut line_avail,
                &mut line_y,
                false,
            );
            cursor_x = line_start;
            wrapped = true;
        }
        // ForcedBreak: commit the current line unconditionally (even if empty).
        if matches!(item, CollectedItem::ForcedBreak) {
            commit_line(
                &mut cur,
                &mut line_start,
                &mut line_avail,
                &mut line_y,
                true,
            );
            cursor_x = line_start;
            continue;
        }

        // Tab: advance the cursor to the next tab stop (E22-M1 tab-size). Emitted
        // only in preserve white-space modes; rendered as an empty filler run so
        // the next word starts at the stop.
        if let CollectedItem::Tab { style_ref, .. } = &item
        {
            let style = match style_ref {
                BoxStyleRef::Node(id) | BoxStyleRef::Anonymous(id) => styled.get(*id),
                BoxStyleRef::Generated { origin, side } => styled.pseudo_style(*origin, side.clone()),
            };
            let style = style.unwrap_or(&container_style);
            // E211-M6: it goes by the spaces of the block, from the start of its content, and
            // is half a character wide or more (CSS Text 3 §4.2).
            let tab_w = match style.tab_size {
                TabSize::Number(n) => n * m.measure(" ", &block_font),
                TabSize::Px(p) => p,
            };
            let ltr = container_style.direction == Direction::Ltr;
            let next = |line_start: f32, from: f32| {
                let zero = if ltr { 0.0 } else { line_start };
                let stop = zero + ((from - zero + half_ch) / tab_w).ceil() * tab_w;
                if tab_w > 0.01 { stop } else { from }
            };
            let mut from = if cur.is_empty() { line_start } else { cursor_x };
            let mut stop = next(line_start, from);
            // With `break-spaces` it does not hang.
            let fits = stop <= line_start + line_avail + FITS;
            if wraps && !fits && !cur.is_empty() && may_break[item_i - 1] && style.white_space == WhiteSpace::BreakSpaces {
                commit_line(&mut cur, &mut line_start, &mut line_avail, &mut line_y, false);
                from = line_start;
                stop = next(line_start, from);
            }
            let width = stop - from;
            cur.push(PlacedItem::Word {
                text: String::new(),
                style_ref: style_ref.clone(),
                y: 0.0,
                x: from,
                width,
                spaces_before: 0,
                space_w: 0.0,
                form: RunForm::default(),
                space_from: None,
            });
            cursor_x = stop;
            continue;
        }

        let space_from = space_of_item(&item).map(BoxStyleRef::node);
        let (mut kerned, mut apart) = (kern(before.as_ref().filter(|_| !cur.is_empty()), &item), 0.0);
        if let CollectedItem::Word { gap, font_size, .. } = &item {
            // (Not at the start of a line.)
            let edge = |i: &PlacedItem| matches!(i, PlacedItem::Atomic { atom, .. } if is_edge(&atomics[*atom]) || atomics[*atom].oof_on_line);
            if *gap > 0.0 && !cur.iter().all(edge) {
                apart = gap * font_size;
                kerned += apart;
            }
        }
        before = end_of(&item).filter(|_| marker_at != Some(item_i)); // (A marker is an isolate.)
        let (width, space_w, sp_before, per_space): (f32, f32, u16, f32) = match &item
        {
            CollectedItem::Word {
                text: word,
                style_ref,
                font_size,
                spaces_before,
                letter_spacing,
                word_spacing,
                space_from,
                form,
                ..
            } => {
                let style = match style_ref {
                    BoxStyleRef::Node(id) | BoxStyleRef::Anonymous(id) => styled.get(*id),
                    BoxStyleRef::Generated { origin, side } => styled.pseudo_style(*origin, side.clone()),
                };
                let style = style.unwrap_or(&container_style);
                let feats = style.run_features(*form); // E46-M2
                let q = FontQuery {
                    family: &style.font_family,
                    style: style.font_style,
                    weight: style.font_weight,
                    size: *font_size,
                    letter_spacing: *letter_spacing,
                    word_spacing: *word_spacing,
                    features: &feats,
                    kerning: style.font_kerning,
                    variations: style.font_variations(), // E46-M3
                };
                let w = m.measure(word, &q);
                let per_space = match space_from {
                    _ if *spaces_before == 0 => 0.0,
                    Some(r) => space_of(r),
                    None => m.measure(" ", &q),
                };
                let count = *spaces_before as f32;
                let space_w = per_space * count + kerned;
                (w, space_w, *spaces_before, if count > 0.0 { space_w / count } else { 0.0 })
            }
            CollectedItem::Atomic { width, space_before, .. } => {
                let space_w = space_before.as_ref().map_or(0.0, space_of);
                (*width, space_w, space_before.is_some() as u16, space_w)
            }
            CollectedItem::ForcedBreak | CollectedItem::Tab { .. } => unreachable!(),
        };
        // E211-M8: the width of all it cannot be parted from.
        if item_i == 0 || may_break[item_i - 1] {
            chain_w = width + stuck[item_i];
        }

        // E22-M3, E140-M5: where a word may break (`word_pieces`), one that does not
        // fit is placed piece by piece: as many of them on a line as fit there.
        // The rendered text never has the soft hyphens of the word.
        if let CollectedItem::Word { text: word, style_ref, form, .. } = &item {
            let shown = std::mem::take(&mut ends_soft);
            let room = |cur: &[PlacedItem], cursor_x: f32, line_start: f32, line_avail: f32| {
                line_avail + FITS - if cur.is_empty() { 0.0 } else { cursor_x - line_start }
            };
            let needed = space_w + width + stuck[item_i];
            let soft = word.contains('\u{ad}');
            let wraps = wraps && !word.starts_with(other_space);
            // (All else is for such a word only: this runs for every word.)
            if soft || wraps && needed > room(&cur, cursor_x, line_start, line_avail) {
                let style = lookup_style(style_ref, styled, &container_style);
                let wraps = wraps && style.white_space.wraps();
                // E211-M8: `keep-all` gives way when nothing else can (CSS Text 3 §5.5).
                let mut gives = wraps && style.word_break == WordBreak::KeepAll && !at_min && width > line_avail + FITS;
                let mut pieces = match soft || wraps {
                    true => word_pieces(word, style.hyphens != Hyphens::None, &rules_of(style, doc, style_ref.node())),
                    false => Vec::new(),
                };
                gives &= pieces.len() == 1;
                if gives {
                    let units = cjk_units(word.clone(), &Rules { keep: false, ..rules_of(style, doc, style_ref.node()) });
                    pieces = units.into_iter().map(|u| (u, false)).collect();
                }
                let feats = style.run_features(*form);
                let q = font_query(style, &feats);
                // (A piece that fits on no line is for the breaks inside of words below.)
                let whole = |p: &(String, bool)| m.measure(&p.0, &q) <= line_avail + FITS;
                let hard = || !breaks_inside(style, at_min) || pieces.iter().all(whole);
                if soft || pieces.len() > 1 && hard() {
                    // At the start of a line that a soft wrap began, its space is gone.
                    let (mut space_w, mut sp_before) = (space_w, sp_before);
                    if cur.is_empty() && wrapped {
                        (space_w, sp_before) = (0.0, 0);
                    }
                    wrapped = false;
                    let glued = item_i > 0 && !may_break[item_i - 1];
                    let hyphen = |piece: &mut String| {
                        joined_end(piece);
                        piece.push_str(hyphen_of(m, style, &q));
                    };
                    let mut from = 0;
                    while from < pieces.len() {
                        let room = room(&cur, cursor_x, line_start, line_avail) - space_w;
                        let tail: String = pieces[from..].iter().map(|p| p.0.as_str()).collect();
                        let tail_w = m.measure(&tail, &q);
                        let mut best = (pieces.len(), tail, tail_w);
                        let mut fits = !wraps || tail_w + stuck[item_i] - may_hang.get(item_i).unwrap_or(&0.0) <= room;
                        if !fits {
                            let mut start = String::new();
                            for (k, (piece, soft)) in pieces.iter().enumerate().skip(from) {
                                if k + 1 == pieces.len() {
                                    break;
                                }
                                start.push_str(piece);
                                let mut shown = start.clone();
                                if *soft {
                                    hyphen(&mut shown);
                                }
                                let w = m.measure(&shown, &q);
                                if w > room && k > from {
                                    break;
                                }
                                fits = w <= room;
                                best = (k + 1, shown, w);
                            }
                        }
                        let movable = !cur.is_empty() && (from > 0 || !glued);
                        if movable && (!fits || gives && from == 0) {
                            if from == 0 && shown {
                                end_in_hyphen(&mut cur, styled, &container_style, m);
                            }
                            commit_line(
                                &mut cur,
                                &mut line_start,
                                &mut line_avail,
                                &mut line_y,
                                false,
                            );
                            cursor_x = line_start;
                            (space_w, sp_before) = (0.0, 0);
                            continue;
                        }
                        let (to, text, mut width) = best;
                        // E237-M6
                        let at = |n: usize| pieces[..n].iter().map(|p| p.0.len()).sum();
                        let whole: String = pieces.iter().map(|p| p.0.as_str()).collect();
                        let form = form.cut(&whole, at(from), at(to));
                        if form.beside != [None; 2] {
                            width = m.measure(&text, &font_query(style, &style.run_features(form)));
                        }
                        let x = if cur.is_empty() { line_start } else { cursor_x } + space_w;
                        if sp_before > 0 && !cur.is_empty() {
                            aligner.space_before(&item);
                        }
                        if !text.is_empty() {
                            cur.push(PlacedItem::Word {
                                text,
                                style_ref: style_ref.clone(),
                                y: 0.0,
                                x,
                                width,
                                spaces_before: sp_before,
                                space_w: if sp_before > 0 { per_space } else { 0.0 },
                                form,
                                space_from: space_from.filter(|_| sp_before > 0),
                            });
                        }
                        cursor_x = x + width;
                        (space_w, sp_before) = (0.0, 0);
                        from = to;
                        if from < pieces.len() {
                            commit_line(
                                &mut cur,
                                &mut line_start,
                                &mut line_avail,
                                &mut line_y,
                                false,
                            );
                            cursor_x = line_start;
                        }
                    }
                    ends_soft = pieces.len() > 1 && pieces.last().is_some_and(|p| p.0.is_empty());
                    continue;
                }
            }
            ends_soft = shown;
        }

        // Force mid-word breaking when the word doesn't fit (word-break:break-all or
        // overflow-wrap:break-word|anywhere). Normal/Normal keeps the old behaviour.
        // E118-M4: the word's own `word-break` / `overflow-wrap` (its inline
        // box's), not only the block's.
        let s = match &item {
            CollectedItem::Word { style_ref, .. } => {
                lookup_style(style_ref, styled, &container_style)
            }
            _ => &container_style,
        };
        let word_break = s.word_break;
        let item_wraps = s.white_space.wraps() || !matches!(item, CollectedItem::Word { .. });
        let force_break = wraps && item_wraps && breaks_inside(s, at_min);
        // E22-M1 mid-word breaking. Only Words split; atomics never do. Triggered
        // when the word doesn't fit and word-break/overflow-wrap permits it.
        // (E118-M2: not spaces alone, which hang below.)
        if force_break && !matches!(&item, CollectedItem::Word { text, .. } if text.is_empty() || text.starts_with(other_space)) {
            if let CollectedItem::Word {
                text: word,
                style_ref,
                font_size,
                spaces_before: _,
                letter_spacing,
                word_spacing,
                form,
                ..
            } = &item
            {
                let style = match style_ref {
                    BoxStyleRef::Node(id) | BoxStyleRef::Anonymous(id) => styled.get(*id),
                    BoxStyleRef::Generated { origin, side } => styled.pseudo_style(*origin, side.clone()),
                };
                let style = style.unwrap_or(&container_style);
                let feats = style.effective_font_features(); // E46-M2
                let q = FontQuery {
                    family: &style.font_family,
                    style: style.font_style,
                    weight: style.font_weight,
                    size: *font_size,
                    letter_spacing: *letter_spacing,
                    word_spacing: *word_spacing,
                    features: &feats,
                    kerning: style.font_kerning,
                    variations: style.font_variations(), // E46-M3
                };
                // overflow-wrap:break-word (word-break normal) only breaks as a
                // last resort: the word fits on no line by itself. break-all
                // breaks eagerly to fill the remaining space. (E118-M2: so does
                // `anywhere` only for min-content, css-text-3 §5.5.)
                let eager = word_break == WordBreak::BreakAll;
                let word_w = m.measure(word, &q);
                // E118-M4: preserved spaces a line starts with take room.
                let lead = cur.is_empty() && !wrapped && space_w > 0.0 && style.white_space == WhiteSpace::PreWrap;
                let sticks = if !eager && loose.get(item_i) == Some(&true) { 0.0 } else { stuck[item_i] };
                let one = word.chars().nth(1).is_none();
                let need_split = if eager || chain_w > word_w {
                    // Eager only kicks in when the whole word doesn't fit the
                    // remaining space on the current line (preserve the old
                    // whole-word behaviour while it still fits).
                    let remaining = line_start + line_avail + FITS
                        - if cur.is_empty() {
                            line_start + if lead { space_w } else { 0.0 }
                        } else {
                            cursor_x + space_w
                        };
                    // (E211-M6: with what it cannot be parted from, by its last character.)
                    word_w + if one { 0.0 } else { sticks } > remaining && (eager || chain_w > line_avail + FITS)
                } else {
                    // break-word: only when the word alone exceeds a full line.
                    word_w - may_hang.get(item_i).unwrap_or(&0.0) > line_avail + FITS
                };
                if need_split {
                    let chars = clusters(word);
                    // E108-M4: the break before the word comes first: a last
                    // resort split (or one that fits no character here) starts
                    // on a fresh line.
                    let mut space_w = space_w;
                    let fits_one = || {
                        // Preserved spaces alone (an empty word) hang here.
                        chars.first().is_none_or(|c| {
                            let w = m.measure(c, &q);
                            cursor_x + space_w + w <= line_start + line_avail + FITS
                        })
                    };
                    let mut sp_before = sp_before;
                    // (E211-M8: `break-all` alone goes on beside them.)
                    if lead && (!eager || !fits_one()) {
                        // E118-M4: they end a line of their own (as below).
                        cur.push(PlacedItem::Word {
                            text: String::new(),
                            style_ref: style_ref.clone(),
                            y: 0.0,
                            x: line_start + space_w,
                            width: 0.0,
                            spaces_before: sp_before,
                            space_w: per_space,
                            form: RunForm::default(),
                            space_from: space_from.filter(|_| sp_before > 0),
                        });
                    }
                    // (E118-M4: not where the line may not break, `may_break`.)
                    let glued = item_i > 0 && !may_break[item_i - 1];
                    let parts = !glued || !eager && loose[item_i - 1];
                    if !cur.is_empty() && parts && (!eager && !glued || !fits_one()) {
                        commit_line(
                            &mut cur,
                            &mut line_start,
                            &mut line_avail,
                            &mut line_y,
                            false,
                        );
                        cursor_x = line_start;
                        (space_w, sp_before) = (0.0, 0);
                    }
                    let mut idx = 0;
                    let mut first_piece = true;
                    while idx < chars.len() {
                        // Available width on the current line for this piece.
                        let leading = if cur.is_empty() {
                            // fresh line: piece starts at line_start (+ space only
                            // for the very first piece).
                            if first_piece {
                                space_w
                            } else {
                                0.0
                            }
                        } else {
                            cursor_x - line_start + if first_piece { space_w } else { 0.0 }
                        };
                        let budget = (line_avail + FITS - leading).max(0.0);
                        // Largest char prefix that fits `budget`; at least 1 char.
                        let mut take = 0usize;
                        let mut piece = String::new();
                        loop {
                            let cand = piece.clone() + &chars[idx + take];
                            let ends = idx + take + 1 == chars.len();
                            let cw = m.measure(&cand, &q) + if ends { sticks } else { 0.0 };
                            if cw > budget && take >= 1 {
                                break;
                            }
                            piece = cand;
                            take += 1;
                            if idx + take >= chars.len() {
                                break;
                            }
                        }
                        // E118-M3: not before what may not start a line (U+3000,
                        // closing punctuation, small kana) unless nothing else fits.
                        let rules = Rules { all: true, keep: false, ..rules_of(style, doc, style_ref.node()) };
                        let glued = |take: usize| idx + take < chars.len() && !breaks::between(&chars[idx + take - 1], &chars[idx + take], &rules);
                        while eager && take > 1 && glued(take) {
                            take -= 1;
                            piece.truncate(piece.len() - chars[idx + take].len());
                        }
                        // (When one character is all that fits, it takes what it is glued to.)
                        while eager && glued(take) {
                            piece.push_str(&chars[idx + take]);
                            take += 1;
                        }
                        if first_piece && sp_before > 0 && !cur.is_empty() {
                            aligner.space_before(&item);
                        }
                        let start: usize = chars[..idx].iter().map(|c| c.len()).sum();
                        let form = form.cut(word, start, start + piece.len());
                        let feats = style.run_features(form);
                        let piece_w = m.measure(&piece, &FontQuery { features: &feats, ..q });
                        let sp = if first_piece { space_w } else { 0.0 };
                        let spc = if first_piece { sp_before } else { 0 };
                        let x = if cur.is_empty() {
                            line_start + sp
                        } else {
                            cursor_x + sp
                        };
                        cur.push(PlacedItem::Word {
                            text: piece,
                            style_ref: style_ref.clone(),
                            y: 0.0,
                            x,
                            width: piece_w,
                            spaces_before: spc,
                            space_w: if first_piece { per_space } else { 0.0 },
                            form,
                            space_from: space_from.filter(|_| spc > 0),
                        });
                        cursor_x = x + piece_w;
                        idx += take;
                        first_piece = false;
                        // More chars remain → commit and continue on a fresh line.
                        if idx < chars.len() {
                            commit_line(
                                &mut cur,
                                &mut line_start,
                                &mut line_avail,
                                &mut line_y,
                                false,
                            );
                            cursor_x = line_start;
                        }
                    }
                    continue;
                }
            }
        }

        // Decide placement x (relative to origin.x).
        let eager = word_break == WordBreak::BreakAll;
        // (E118-M4: `break-all` breaks between words only where it may
        // split one, `may_break`.)
        let breaks = item_i == 0 || may_break[item_i - 1] || !eager && loose[item_i - 1] && chain_w > line_avail + FITS;
        // E108-M7: with what cannot be on another line.
        let ends_loose = !eager && chain_w > line_avail + FITS && loose.get(item_i) == Some(&true);
        let with_stuck = width + if ends_loose && item_i > 0 && !may_break[item_i - 1] { 0.0 } else { stuck[item_i] };
        // (E211-M8: a word that breaks as a last resort starts on a line of its own.)
        let needed = if force_break && with_stuck > line_avail && (eager || !may_break[item_i.max(1) - 1]) { width } else { with_stuck };
        // E118-M2: preserved spaces hang at the end of a line (`pre-wrap`):
        // spaces alone never wrap, and the spaces a line starts with end a
        // line of their own when what follows them does not fit after them.
        let (mut space_w, mut sp_before) = (space_w, sp_before);
        let mut hanging = false;
        if let CollectedItem::Word { text, style_ref, .. } = &item {
            let style = lookup_style(style_ref, styled, &container_style);
            let ws = style.white_space;
            // E118-M3: so do ideographic spaces at the end of a line, but
            // with `break-spaces`.
            hanging = wraps && hangs(text, ws) && (sp_before > 0 || !text.is_empty());
            let ends = cur.is_empty() && !wrapped && space_w + with_stuck > line_avail + FITS;
            if wraps && sp_before > 0 && ws == WhiteSpace::PreWrap && !hanging && ends {
                cur.push(PlacedItem::Word {
                    text: String::new(),
                    style_ref: style_ref.clone(),
                    y: 0.0,
                    x: line_start + space_w,
                    width: 0.0,
                    spaces_before: sp_before,
                    space_w: per_space,
                    form: RunForm::default(),
                    space_from: space_from.filter(|_| sp_before > 0),
                });
                commit_line(&mut cur, &mut line_start, &mut line_avail, &mut line_y, false);
                (space_w, sp_before) = (0.0, 0);
            }
        }
        let x = if cur.is_empty() {
            // (A space at the start of a wrapped line goes.)
            line_start + if std::mem::take(&mut wrapped) { 0.0 } else { space_w }
        } else if !wraps || !breaks || hanging || cursor_x + space_w + needed <= line_start + line_avail + FITS {
            cursor_x + space_w
        } else if any_hangs && cursor_x + space_w + with_stuck - may_hang.get(item_i).unwrap_or(&0.0) <= line_start + line_avail + FITS {
            cursor_x + space_w
        } else if end_mark(item_i).is_some_and(|(_, (full, half))| {
            cursor_x + space_w + with_stuck - full + half <= line_start + line_avail + FITS
        }) {
            // E140-M2: it fits when the closing mark at its end is half width.
            cursor_x + space_w
        } else {
            if ends_soft {
                end_in_hyphen(&mut cur, styled, &container_style, m);
            }
            // Wrap: commit the current line, advance y, recompute the band.
            commit_line(
                &mut cur,
                &mut line_start,
                &mut line_avail,
                &mut line_y,
                false,
            );
            line_start
        };
        // Without a space between them, it is the end of the word before that moves.
        if let Some(PlacedItem::Word { width, .. }) = cur.last_mut().filter(|_| sp_before == 0) {
            // (E237-M3: that of `text-autospace` stays where it is when the line is reordered.)
            *width += if turns { kerned - apart } else { kerned };
        }
        cursor_x = x + width;
        ends_soft &= nothing(&item, atomics);
        if sp_before > 0 && !cur.is_empty() {
            aligner.space_before(&item);
        }

        match item {
            CollectedItem::Word {
                text: word,
                style_ref,
                form,
                ..
            } => {
                let first = !marks.is_empty()
                    && cur.iter().all(|i| {
                        matches!(i, PlacedItem::Atomic { atom, .. }
                            if is_edge(&atomics[*atom]) || atomics[*atom].oof_on_line)
                    });
                let start = word.chars().next().filter(|_| first);
                let open = start.and_then(|c| half_width(c, &style_ref, Mark::Open));
                cur.push(PlacedItem::Word {
                    text: word,
                    style_ref,
                    y: 0.0,
                    x,
                    width,
                    spaces_before: sp_before,
                    space_w: per_space,
                    form,
                    space_from: space_from.filter(|_| sp_before > 0),
                });
                // E140-M2: the opening mark that starts a line and the closing one
                // that ends it (CSS Text 4 §8.6).
                if let Some((trim, (full, to))) = open {
                    let trims = match trim {
                        TextSpacingTrim::TrimStart | TextSpacingTrim::TrimBoth => true,
                        TextSpacingTrim::SpaceFirst => soft.get(),
                        _ => false,
                    };
                    match cur.last_mut() {
                        Some(PlacedItem::Word { form, width, .. }) if form.half && !trims => {
                            (form.half, *width) = (false, full);
                        }
                        _ if trims && !form.half => {
                            let at = cur.len() - 1;
                            halve(&mut cur, at, false, (full, to));
                        }
                        _ => {}
                    }
                }
                let right = |cur: &[PlacedItem]| cur.last().map_or(0.0, PlacedItem::right_edge);
                let end = line_start + line_avail + FITS;
                if wraps && right(&cur) > end {
                    let mark = end_mark(item_i).filter(|e| e.0 == item_i).map(|e| e.1);
                    if let Some(w) = mark.filter(|w| right(&cur) - w.0 + w.1 <= end) {
                        let at = cur.len() - 1;
                        halve(&mut cur, at, true, w);
                    }
                }
                cursor_x = right(&cur);
            }
            CollectedItem::Atomic { atom, height, .. } => {
                cur.push(PlacedItem::Atomic {
                    atom,
                    height,
                    y: 0.0,
                    x,
                    width,
                    space_from,
                });
            }
            CollectedItem::ForcedBreak | CollectedItem::Tab { .. } => unreachable!(),
        }
    }
        from.borrow_mut().resize(cur.len(), at.get());
        at.set(count);
        // (E108-M7: a marker makes a line, too.)
        if !cur.is_empty() || items_empty && marker.is_some() {
            commit_line(&mut cur, &mut line_start, &mut line_avail, &mut line_y, false);
        }
        (lines, line_y)
    };
    // E133-M5: `break_lines` with every line clear of the floats along all of
    // its height, and one whose content does not fit beside them below (§9.5).
    let fit_lines = |floats: &FloatContext, atomics: &[LayoutBox], items: &[CollectedItem]| {
        spots.borrow_mut().clear();
        let mut lowered = None;
        loop {
            let (lines, end) = break_lines(floats, atomics, &[avail], items.to_vec());
            let moved = lines.iter().enumerate().find_map(|(i, l)| {
                let (least, h) = spot(i);
                let (left, right) = insets(floats, l.y, h, avail);
                let (l2, r2) = insets(floats, l.y, l.height.max(h), avail);
                if l2 > left || r2 > right {
                    return Some((i, (least, l.height)));
                }
                // E212-M1: what made it so high may be on the next line now. (Once: it may
                // come back.)
                let low = l.height.max(band_h);
                if low < h && lowered != Some(i) {
                    let (l3, r3) = insets(floats, l.y, low, avail);
                    if l3 < left || r3 < right {
                        lowered = Some(i);
                        return Some((i, (least, low)));
                    }
                }
                let shows = |i: &&PlacedItem| match i {
                    // (E211-M5: what may hang does not have to fit.)
                    PlacedItem::Word { text, .. } => !text.chars().all(other_space),
                    PlacedItem::Atomic { .. } => true,
                };
                let ends = l.items.iter().filter(shows).map(|i| i.right_edge() - l.start);
                let beside = left > 0.0 || right > 0.0;
                let needed = ends.fold(0.0, f32::max);
                let room = (origin.x, origin.x + avail);
                let below = || floats.next_line(origin.y + l.y, l.height.max(h), room, needed);
                let too_wide = needed > l.avail + FITS;
                let below = if beside && too_wide { below()? } else { return None };
                // (`next_up`: the page coordinate can round to above the float's bottom.)
                wraps.then_some((i, ((below - origin.y).max(l.y.next_up()), band_h)))
            });
            let Some((i, to)) = moved else { return (lines, end) };
            let mut spots = spots.borrow_mut();
            spots.resize(i + 1, (0.0, band_h));
            spots[i] = to;
        }
    };

    // Run greedy once with the real container inline extent. This is the unchanged
    // default path for `text-wrap: wrap` (and every other value besides balance).
    // E91-M3: floats among the inline content join this block's float context
    // before the lines are broken around them. E93-M4: each at the top of the
    // line it occurs on (CSS 2.1 §9.5.1 rule 6) — found by breaking the lines
    // around the floats placed so far; the lines after it wrap around it.
    // E108-M7: one too wide for what is left beside the content before it goes
    // below that line.
    // E219-M2: one on the first line is as high as that would begin, one after the last line
    // where that ends now.
    let on_line = |i: &CollectedItem| !matches!(i, CollectedItem::Atomic { atom, .. } if atomics[*atom].oof_on_line);
    let root = &aligner.root.extents;
    let up = match root.first().filter(|_| trims.start && items.iter().any(on_line)) {
        Some((_, top, bottom)) => aligner.trim(bottom - top, -top).0,
        None => 0.0,
    };
    for i in 0..atomics.len() {
        let st = style_of(styled, &atomics[i]);
        if !atomics[i].oof_on_line || st.float == starfish_style::Float::None {
            continue;
        }
        let first = matches!(items.first(), Some(CollectedItem::Atomic { atom, .. }) if *atom == i);
        // The top of its line, what is left there, the line's bottom.
        let (y, room, below) = if first {
            (0.0 - up, f32::INFINITY, 0.0)
        } else {
            let on = |it: &PlacedItem| matches!(it, PlacedItem::Atomic { atom, .. } if *atom == i);
            let (lines, _) = fit_lines(floats, &atomics, &items);
            let found = lines.iter().enumerate().find_map(|(n, l)| Some((n, l, l.items.iter().position(on)?)));
            let last = lines.iter().rposition(|l| l.height > 0.0).filter(|_| trims.end);
            found.map_or((0.0, f32::INFINITY, 0.0), |(n, l, at)| {
                let trimmed = match last {
                    Some(last) if n > last => aligner.trim(lines[last].height, lines[last].baseline).1,
                    _ if n == 0 => up,
                    _ => 0.0,
                };
                let used = l.items[..at].iter().map(|i| i.right_edge() - l.start).fold(0.0, f32::max);
                // E133-M5: what the text after it may not break from counts, too.
                let here = |c: &CollectedItem| {
                    matches!(c, CollectedItem::Atomic { atom, .. } if *atom == i)
                };
                let after = items.iter().position(here).map_or(0.0, |at| stuck[at]);
                let room = if used > 0.0 { l.avail - used - after } else { f32::INFINITY };
                (l.y - trimmed, room, l.y + l.height)
            })
        };
        let before = floats.len();
        atomics[i].cb_rtl = container_style.direction == Direction::Rtl; // E141-M1
        for y in [y, below] {
            place_float(&mut atomics[i], &st, b.dimensions, y, styled, doc, m, images, floats, cache);
            let fits = atomics[i].dimensions.margin_box().width <= room + 0.01;
            if fits || y == below {
                break;
            }
            floats.truncate(before);
        }
    }
    // E115-M3: the first line in the first-line styles. Broken once with every
    // item in them, to find what fits on it; those items keep them.
    // shortcut: a word split across the end of the first line (soft hyphen,
    // `overflow-wrap`) keeps its own styles, and the line's strut is the
    // block's; split the word when a page needs it.
    let items = if b.first_line {
        let on_first: Vec<CollectedItem> =
            items.iter().map(|i| first_line_item(i, styled)).collect();
        first_only.set(true);
        fit_lines(floats, &atomics, &on_first);
        first_only.set(false);
        let k = first_end.get().unwrap_or(0);
        end_first.set(Some(k));
        on_first
            .into_iter()
            .take(k)
            .chain(items.into_iter().skip(k))
            .collect()
    } else {
        items
    };
    let (mut lines, mut line_y) = fit_lines(floats, &atomics, &items);

    // E218-M3: the lines `line-clamp` keeps, the last one with its `block-ellipsis` in place
    // of what does not fit before that.
    let clamp = b.clamp.clone();
    let keep = clamp.as_ref().map_or(usize::MAX, |c| c.lines);
    let end_of_clamp = clamp.as_ref().filter(|c| !at_min && !cache.at_max.get() && !c.ending.is_empty());
    let end_font = font_query(&container_style, &block_feats);
    let out_of_flow = |i: &PlacedItem| matches!(i, PlacedItem::Atomic { atom, .. } if atomics[*atom].oof_on_line);
    let cut = |mut lines: Vec<Line>, end: f32| -> (Vec<Line>, f32) {
        let drops = lines.len() > keep;
        if !drops && !clamp.as_ref().is_some_and(|c| c.more) || lines.is_empty() {
            return (lines, end);
        }
        let mut boxes: Vec<(PlacedItem, usize)> = Vec::new();
        for l in lines.drain(keep.min(lines.len())..) {
            boxes.extend(l.items.into_iter().zip(l.from).filter(|i| out_of_flow(&i.0)));
        }
        let only = lines.len() == 1;
        let Some(l) = lines.last_mut() else {
            // Nothing is left but what is not on the line.
            if !boxes.is_empty() {
                let (items, from) = boxes.into_iter().unzip();
                let (baseline, deco_ys) = (0.0, vec![0.0; decos.len()]);
                lines.push(Line { items, from, start: 0.0, avail, y: 0.0, height: 0.0, baseline, forced: false, deco_ys });
            }
            return (lines, 0.0);
        };
        if let Some(c) = end_of_clamp {
            let width = m.measure(&c.ending, &end_font);
            let most = l.start + l.avail + FITS - width;
            // What hangs at the end of the line does not do so before the ellipsis.
            let hung = |i: &PlacedItem| match i {
                PlacedItem::Word { text, style_ref, .. } => hangs(text, lookup_style(style_ref, styled, &container_style).white_space),
                PlacedItem::Atomic { .. } => false,
            };
            let mut n = l.items.len();
            let right = |l: &Line, n: usize| l.items[..n].iter().rfind(|i| !out_of_flow(i)).map_or(l.start, PlacedItem::right_edge);
            loop {
                while n > 0 && hung(&l.items[n - 1]) {
                    n -= 1;
                }
                if n == 0 || right(l, n) <= most {
                    break;
                }
                let breaks = |i: &usize| (l.from[i - 1]..l.from[*i]).any(|k| may_break[k]);
                let next = (1..n).rev().find(breaks).unwrap_or(0);
                // A word may break in itself at a soft hyphen.
                let x = right(l, next);
                let gap = l.items.get(next).map_or(0.0, |i| i.right_edge() - i.width() - x);
                let room = most - x - gap;
                let first = l.items[next..n].iter().position(|i| matches!(i, PlacedItem::Word { text, .. } if !text.is_empty()));
                let at = first.map_or(next, |i| i + next);
                let alone = !l.items[next..at.min(n)].iter().any(|i| i.width() > 0.0);
                if let (Some(PlacedItem::Word { text, style_ref, width, form, .. }), true) = (l.items.get_mut(at), alone) {
                    let style = lookup_style(style_ref, styled, &container_style);
                    let feats = style.run_features(*form);
                    let q = font_query(style, &feats);
                    let whole = match &items[l.from[at]] {
                        CollectedItem::Word { text: whole, .. } if whole.contains('\u{ad}') && style.white_space.wraps() => whole.as_str(),
                        _ => "",
                    };
                    let (mut start, mut found) = (String::new(), None);
                    for (piece, soft) in word_pieces(whole, style.hyphens != Hyphens::None, &rules_of(style, doc, style_ref.node())) {
                        start.push_str(&piece);
                        // (Not the end of a word that goes on from the line before.)
                        if !text.starts_with(&start) {
                            break;
                        }
                        let shown = if soft { start.clone() + hyphen_of(m, style, &q) } else { start.clone() };
                        let w = m.measure(&shown, &q);
                        found = (w <= room && !start.is_empty() && start != *text).then_some((shown, w)).or(found);
                    }
                    if let Some(f) = found {
                        (*text, *width) = f;
                        n = at + 1;
                        break;
                    }
                }
                n = next;
                if n == 0 && clamp.as_ref().is_some_and(|c| c.legacy) {
                    // A box that starts the line stays, as in browsers.
                    let first = l.items.iter().position(|i| !out_of_flow(i) && i.width() > 0.0);
                    n = first.filter(|&i| matches!(l.items[i], PlacedItem::Atomic { .. })).map_or(0, |i| i + 1);
                    break;
                }
            }
            let rest = l.items.split_off(n).into_iter().zip(l.from.split_off(n));
            let rest: Vec<_> = rest.filter(|i| out_of_flow(&i.0)).collect();
            boxes.splice(0..0, rest);
            let x = right(l, n);
            l.from.push(l.from.last().copied().unwrap_or(0));
            l.items.push(PlacedItem::Word {
                text: c.ending.to_string(),
                style_ref: b.style.clone(),
                y: 0.0,
                x,
                width,
                spaces_before: 0,
                space_w: 0.0,
                form: RunForm::default(),
                space_from: None,
            });
            (l.height, l.baseline, l.deco_ys) = line_of(&mut l.items, &atomics, false, only);
        }
        for (i, n) in boxes {
            l.items.push(i);
            l.from.push(n);
        }
        l.forced &= !drops;
        let end = l.y + l.height;
        (lines, end)
    };
    // How many of the items show.
    let end_of_lines = |lines: &[Line]| {
        lines.iter().take(keep).flat_map(|l| l.items.iter().zip(&l.from)).filter(|i| !out_of_flow(i.0)).map(|i| *i.1 + 1).max().unwrap_or(0)
    };
    let all_lines = lines.len();
    let before_point = lines.iter().take(keep).flat_map(|l| &l.from).max().map_or(0, |i| i + 1);

    // E67-M1/M2 text-wrap: balance & pretty share the same machinery: re-break a
    // small multi-line block by finding the smallest effective wrap width that
    // still yields the SAME number of lines as greedy. Both fall back to the
    // greedy result (above) unless there are 2..=CAP lines. E211-M7: each paragraph has
    // a width of its own.
    const BALANCE_LINE_CAP: usize = 10;
    let l = lines.len();
    let guards_ok = wraps && l >= 2 && l.min(keep) <= BALANCE_LINE_CAP;
    let mut paragraphs = vec![0];
    for l in &lines {
        *paragraphs.last_mut().unwrap() += 1;
        if l.forced {
            paragraphs.push(0);
        }
    }

    // Shared helper: binary-search the smallest wrap width that still produces
    // exactly `l` lines, then re-break at it. Returns the re-broken `(lines, y)`
    // only when the line count is unchanged (never MORE lines than greedy);
    // otherwise `None`, so the caller keeps the greedy result.
    let search_min_width = |l: usize| -> Option<(Vec<Line>, f32)> {
        // The narrowest the block can wrap to is the widest single unbreakable
        // item; below that, words overflow and the line count can only grow.
        // (E218-M3: but that may be after the clamp point.)
        let w_lo = if clamp.is_some() { 0.0 } else { widest_item_width(&items, m, styled, &container_style) };
        // Binary search the smallest width keeping exactly `l` lines. Line count
        // is monotonic non-increasing in width, so widths in `[lo, hi]` that yield
        // `l` lines form a prefix from `hi` downward; we shrink `hi` toward the
        // threshold. ~8 iterations / 0.5px precision is ample.
        let shows = |lines: Vec<Line>| -> usize {
            let n = lines.len();
            if clamp.is_none() { n } else { end_of_lines(&cut(lines, 0.0).0) }
        };
        let most = match clamp.is_some() {
            true => shows(break_lines(floats, &atomics, &[avail], items.clone()).0),
            false => l,
        };
        // As many lines at most, or all that showed still does.
        let fits = |lines: Vec<Line>| {
            let few = lines.len() <= l || l > keep;
            few && (clamp.is_none() || shows(lines) >= most)
        };
        let mut widths = vec![avail; paragraphs.len()];
        for p in (0..paragraphs.len()).filter(|&p| paragraphs[p] > 1) {
            let (mut lo, mut hi) = (w_lo.min(avail), avail);
            for _ in 0..8 {
                if hi - lo <= 0.5 {
                    break;
                }
                widths[p] = 0.5 * (lo + hi);
                let (cand, _) = break_lines(floats, &atomics, &widths, items.clone());
                if fits(cand) {
                    hi = widths[p];
                } else {
                    lo = widths[p];
                }
            }
            widths[p] = hi;
        }
        let (cand_lines, cand_y) = break_lines(floats, &atomics, &widths, items.clone());
        let same = cand_lines.len() == l || l > keep;
        let (mut cand_lines, cand_y) = cut(cand_lines, cand_y);
        // E134-M6: the lines are aligned in the whole width.
        let forced: Vec<bool> = cand_lines.iter().map(|l| l.forced).collect();
        for (i, line) in cand_lines.iter_mut().enumerate() {
            let (_, right) = insets(floats, line.y, band_h, avail);
            let rtl = container_style.direction == Direction::Rtl;
            let indent = if rtl { indent_of(i, i > 0 && forced[i - 1]) } else { 0.0 };
            line.avail = (avail - line.start - right - indent).max(0.0);
        }
        same.then_some((cand_lines, cand_y))
    };

    // Count word-bearing items on a line (non-empty Word fragments + Atomics),
    // ignoring trailing/empty placeholders. Used for orphan detection.
    let word_bearing_count = |line: &[PlacedItem]| -> usize {
        line.iter()
            .filter(|it| match it {
                PlacedItem::Word { text, .. } => !text.is_empty(),
                PlacedItem::Atomic { .. } => true,
            })
            .count()
    };
    // An orphan is a last line carrying exactly ONE word-bearing item that is a
    // `Word` (a lone short word). A trailing atomic doesn't count as an orphan.
    let is_orphan_last = |line: &[PlacedItem]| -> bool {
        word_bearing_count(line) == 1
            && line.iter().any(|it| matches!(it, PlacedItem::Word { text, .. } if !text.is_empty()))
            && !line.iter().any(|it| matches!(it, PlacedItem::Atomic { .. }))
    };

    if guards_ok && container_style.text_wrap == TextWrap::Balance {
        cache.balances.set(true); // E218-M2
    }
    let mut balanced = false;
    match container_style.text_wrap {
        // Balance always re-breaks multi-line blocks (when guards hold).
        TextWrap::Balance if guards_ok && !cache.greedy.get() => {
            if let Some((cand_lines, cand_y)) = search_min_width(l) {
                balanced = true;
                lines = cand_lines;
                line_y = cand_y;
            }
        }
        // Pretty re-breaks ONLY when greedy left an orphan (lone word) on the last
        // line — pretty is otherwise a no-op (byte-identical to wrap). It adopts
        // the re-broken result only if it still has `l` lines AND the orphan is
        // actually fixed (last line now carries >= 2 word items); otherwise it
        // keeps greedy so it never regresses.
        TextWrap::Pretty if guards_ok && clamp.is_none() && paragraphs.len() == 1 && lines.last().is_some_and(|l| is_orphan_last(&l.items)) => {
            if let Some((cand_lines, cand_y)) = search_min_width(l) {
                let fixed = cand_lines
                    .last()
                    .is_some_and(|l| word_bearing_count(&l.items) >= 2);
                if fixed {
                    lines = cand_lines;
                    line_y = cand_y;
                }
            }
        }
        _ => {}
    }
    if !balanced {
        (lines, line_y) = cut(lines, line_y);
    }
    // E219-M2: what is under the last line goes up by what is trimmed of it.
    if let Some(i) = lines.iter().rposition(|l| l.height > 0.0).filter(|_| trims.end) {
        let l = &mut lines[i];
        let down = aligner.trim(l.height, l.baseline).1;
        l.height -= down;
        if aligner.mirrored {
            raise(&mut l.items, &mut l.baseline, &mut l.deco_ys, down);
        }
        line_y -= down;
        lines[i + 1..].iter_mut().for_each(|l| l.y -= down);
    }
    let cut_off = all_lines > keep;
    // A float after the clamp point is not seen, nor is another box whose containing block is
    // an inline box after it.
    if cut_off || clamp.as_ref().is_some_and(|c| c.more) {
        let inside = |n: NodeId, of: NodeId| std::iter::successors(Some(n), |&n| doc.parent(n)).any(|n| n == of);
        let shown = end_of_lines(&lines);
        for (i, item) in items.iter().enumerate().skip(shown) {
            let CollectedItem::Atomic { atom, .. } = item else { continue };
            let sub = &atomics[*atom];
            if !sub.oof_on_line {
                continue;
            }
            let style = style_of(styled, sub);
            let mut up = std::iter::successors(doc.parent(sub.style.node()), |&n| doc.parent(n)).take_while(|&n| n != b.style.node());
            let holder = up.find(|&n| styled.get(n).is_some_and(|s| s.position != Position::Static));
            let begins = |of: NodeId| items[..shown].iter().any(|k| match k {
                CollectedItem::Word { style_ref, .. } => inside(style_ref.node(), of),
                CollectedItem::Atomic { atom, .. } => inside(atomics[*atom].style.node(), of),
                _ => false,
            });
            let after = match style.float {
                starfish_style::Float::None => style.position == Position::Absolute && holder.is_some_and(|h| !begins(h)),
                _ => i >= before_point,
            };
            if after {
                crate::clamp::hide(&mut atomics[*atom], (true, true), styled);
            }
        }
    }
    drop(items);
    if let Some(c) = &mut b.clamp {
        c.cut |= cut_off;
    }

    // Build LineBox children with absolute geometry.
    let mut line_boxes: Vec<LayoutBox> = Vec::new();
    // Where the decorated inline boxes are on each line.
    let mut line_deco_ys: Vec<Vec<f32>> = Vec::new();

    let n_lines = lines.len();
    let (align, last_align) = match (align, container_style.text_align_last) {
        (TextAlign::JustifyAll, _) => (TextAlign::Justify, TextAlign::Justify),
        (_, Some(last)) if last != TextAlign::MatchParent => (align, last),
        // (What is not justified stays at its start.)
        (TextAlign::Justify, _) => (align, TextAlign::Start),
        _ => (align, align),
    };
    // E208-M3: a paragraph goes on over its lines.
    let ends: Vec<_> = lines.iter().filter(|_| turns).map(|l| (bidi.strong(&l.items, false), bidi.strong(&l.items, true), l.forced)).collect();
    // And with `plaintext` each has its own direction.
    let mut dirs = vec![dir; lines.len()];
    if container_style.unicode_bidi == UnicodeBidi::Plaintext {
        let mut from = 0;
        for paragraph in lines.split_inclusive(|l| l.forced) {
            let marker = usize::from(from == 0 && way.is_some());
            let words = paragraph.iter().flat_map(|l| &l.items).skip(marker).filter_map(|i| match i {
                PlacedItem::Word { text, .. } => Some(text.as_str()),
                PlacedItem::Atomic { .. } => None,
            });
            let own = crate::bidi::plaintext(&words.collect::<String>());
            dirs[from..from + paragraph.len()].fill(own);
            from += paragraph.len();
        }
    }
    let mut after_break = false;
    for (idx, line) in lines.into_iter().enumerate() {
        let dir = dirs[idx];
        let bidi = crate::bidi::Bidi { dir, marker: way.filter(|_| idx == 0), ..bidi };
        let (l_start, l_avail, l_y, line_height) = (line.start, line.avail, line.y, line.height);
        let (forced_end, baseline, deco_ys, line) = (line.forced, line.baseline, line.deco_ys, line.items);
        // E108-M4: preserved spaces before its first word; no fragment has them.
        let lead = match line.first() {
            // (A soft wrap drops the spaces: the word is at the line's start.)
            Some(PlacedItem::Word { spaces_before, space_w, x, .. }) => {
                // E149-M2: a negative `word-spacing` can make them narrower than nothing.
                (x - l_start).clamp(0.0, (*spaces_before as f32 * space_w).max(0.0))
            }
            _ => 0.0,
        };
        let first_atom = match line.first() {
            Some(PlacedItem::Atomic { atom, .. }) => Some(*atom),
            _ => None,
        };
        // E211-M5: how much of what ends the line hangs, and how many items that is.
        // (The line that `line-clamp` cuts the rest off after is not the last one.)
        let last = idx + 1 == n_lines && !cut_off || forced_end;
        // E237-M8: a collapsible U+1680 goes away there, as a space does (not in the base of a ruby).
        let mut line = line;
        while b.kind != BoxKind::AnonymousBlock || styled.get(b.style.node()).is_none_or(|s| s.ruby.is_none()) {
            let end = line.iter().rposition(|i| !matches!(i, PlacedItem::Atomic { atom, .. } if is_edge(&atomics[*atom]) || atomics[*atom].oof_on_line));
            let ogham = |i: &usize| matches!(&line[*i], PlacedItem::Word { text, style_ref, .. } if !text.is_empty() && text.chars().all(|c| c == '\u{1680}')
                && lookup_style(style_ref, styled, &container_style).white_space.collapses());
            let Some(at) = end.filter(ogham) else { break };
            line.remove(at);
        }
        let right = |l: &[PlacedItem]| l.last().map_or(l_start, |i| i.right_edge());
        let trails = |i: &&PlacedItem| match i {
            PlacedItem::Word { text, style_ref, .. } => {
                hangs(text, lookup_style(style_ref, styled, &container_style).white_space)
            }
            PlacedItem::Atomic { atom, width, .. } => *width == 0.0 && is_edge(&atomics[*atom]),
        };
        let n_hang = line.iter().rev().take_while(trails).count();
        let kept = line.len() - n_hang;
        let mut hang = right(&line) - right(&line[..kept]);
        // Preserved spaces before a forced break only as far as they do not fit, and what is
        // before them only when none of them fits.
        if last && !at_min {
            let preserved = |i: &&PlacedItem| match i {
                PlacedItem::Word { style_ref, .. } => lookup_style(style_ref, styled, &container_style).white_space == WhiteSpace::PreWrap,
                PlacedItem::Atomic { .. } => true,
            };
            let n = line[kept..].iter().rev().take_while(preserved).count();
            let (end, before) = (l_start + l_avail, right(&line[..line.len() - n]));
            if before < right(&line) && before < end {
                hang = (right(&line) - end).max(0.0);
            }
        }
        // E237-M4
        let end = line[..kept].iter().rev().find(|i| !matches!(i, PlacedItem::Atomic { atom, width, .. }
            if atomics[*atom].oof_on_line || *width == 0.0 && is_edge(&atomics[*atom])));
        if let Some(PlacedItem::Word { text, style_ref, .. }) = end.filter(|_| any_hangs) {
            if let Some((w, only_if)) = hangs_last(text, style_ref, idx + 1 == n_lines) {
                if !only_if || right(&line[..kept]) > l_start + l_avail + FITS {
                    hang += w;
                }
            }
        }
        let mut line = if turns {
            // (Past the lines without a letter.)
            let before = ends[..idx].iter().rev().take_while(|e| !e.2).find_map(|e| e.1);
            let after = ends[idx + 1..].iter().zip(&ends[idx..]).take_while(|(_, e)| !e.2).find_map(|(e, _)| e.0);
            bidi.reorder(line, &atomics, l_start, (before, after))
        } else { line };

        // E22-M2 justify: widen inter-word gaps so the last fragment reaches the
        // line's right edge, when `text-justify != none`.
        // E211-M2: the last line, or one that ends in a forced break, has an alignment
        // of its own.
        let mut align = if last { last_align } else { align };
        let used = |line: &[PlacedItem]| {
            line.iter().map(|w| w.right_edge() - l_start).fold(0.0f32, f32::max) - hang
        };
        // (What hangs is at the left in a line from right to left.)
        let rtl = dir == Direction::Rtl && turns;
        if align == TextAlign::Justify {
            let slack = (l_avail - used(&line)).max(0.0);
            let (spaces, words) = match (hang > 0.0, rtl) {
                (false, _) => (0..0, 0..line.len()),
                (_, true) => (0..0, n_hang..line.len()),
                (_, false) => (kept..line.len(), 0..kept),
            };
            // (What has nothing to widen is in the middle when all lines are justified.)
            // (Nor does it move what is before a tab that hangs.)
            let tab = |i: &PlacedItem| matches!(i, PlacedItem::Word { text, width, .. } if text.is_empty() && *width > 0.0);
            if hang > 0.0 && !rtl && line[kept..].iter().any(tab) || {
                let mut rest = line.split_off(words.end);
                let mut own = line.split_off(words.start);
                let style_at = |r: &BoxStyleRef| lookup_style(r, styled, &container_style);
                let wide = justify_line(&mut own, (l_start + if rtl { hang } else { 0.0 }, slack), &atomics, &style_at, m);
                for item in rest.iter_mut().filter(|_| wide && !spaces.is_empty()) {
                    let (PlacedItem::Word { x, .. } | PlacedItem::Atomic { x, .. }) = item;
                    *x += slack;
                }
                line.extend(own.into_iter().chain(rest));
                wide
            } {
            } else if last_align == TextAlign::Justify {
                align = if container_style.text_justify == TextJustify::None { TextAlign::Start } else { TextAlign::Center };
            }
        }
        // text-align offset uses the line's used width relative to the line band.
        let offset = {
            let room = l_avail - used(&line);
            // (E236-M7: a line too long goes over the edge at its end.)
            let fraction = if room < 0.0 { f32::from(rtl) } else { align_fraction(align, dir) };
            room * fraction - if rtl { hang } else { 0.0 }
        };

        let phys = |ip: f32, adv: f32, cross: f32| -> Rect {
            Rect { x: origin.x + offset + ip, y: origin.y + l_y, width: adv, height: cross }
        };

        let mut lb = LayoutBox::new(BoxKind::LineBox, b.style.clone());
        // (E151-M7: with the `text-indent`, for the width it needs; a percentage is 0.)
        let indent = if text_indent_of(idx, after_break) != 0.0 { container_style.text_indent.resolve(0.0) } else { 0.0 };
        let indent = indent - if idx == 0 { hangs_first } else { 0.0 };
        after_break = forced_end;
        lb.lead = lead - hang + indent;
        lb.baseline = baseline;
        lb.trim_cut = b.trim_cut;
        if cache.clamps.get() > 0 || b.trim_cut != Default::default() {
            lb.spare = aligner.trim(line_height, baseline);
        }
        lb.dimensions.content = Rect {
            x: origin.x + l_start,
            y: origin.y + l_y,
            width: l_avail,
            height: line_height,
        };
        let mut edge = l_start; // the right of what is before
        for item in line {
            let (PlacedItem::Word { x, space_from, .. } | PlacedItem::Atomic { x, space_from, .. }) = &item;
            let gap = x - edge;
            let space = space_from.filter(|_| gap > 0.0).map(|n| (n, gap));
            edge = item.right_edge();
            match item {
                PlacedItem::Word {
                    text,
                    style_ref,
                    y,
                    x,
                    width,
                    form,
                    ..
                } => {
                    let pos = aligner.pos(&style_ref);
                    let cross = pos.ascent + pos.descent;
                    let marker = markers.iter().position(|m| *m == text).map(|i| markers.swap_remove(i)).is_some();
                    let kind = if marker { BoxKind::Marker } else { BoxKind::TextRun };
                    let mut frag = LayoutBox::new(kind, style_ref);
                    frag.text = Some(text);
                    frag.form = form;
                    frag.space = space;
                    let mut rect = phys(x, width, cross);
                    rect.y += y;
                    frag.dimensions.content = rect;
                    lb.children.push(frag);
                }
                PlacedItem::Atomic {
                    atom,
                    x,
                    width,
                    height,
                    y,
                    ..
                } => {
                    // Translate the pre-laid-out sub-box so its margin-box's
                    // top-left sits at the committed line position. The sub-box
                    // was laid out at the container's content origin (cb), so its
                    // current margin-box top-left is the delta source.
                    let mut sub = std::mem::replace(
                        &mut atomics[atom],
                        LayoutBox::new(BoxKind::InlineBlock, b.style.clone()),
                    );
                    sub.space = space;
                    let cur_mb = sub.dimensions.margin_box();
                    let mut target = phys(x, width, height);
                    if sub.oof_on_line {
                        // E91-M3: a float is already placed. An abs box's static
                        // position is its spot at the line top; a block-level
                        // one after content starts below the line (§10.6.4).
                        let st = style_of(styled, &sub);
                        if st.float != starfish_style::Float::None {
                            lb.children.push(sub);
                            continue;
                        }
                        let rtl = dir == Direction::Rtl;
                        if !inline_level(st.display) {
                            // E133-M1: at the start edge, wherever the line starts.
                            target.x = origin.x + if rtl { origin.width } else { 0.0 };
                            target.y += if first_atom != Some(atom) { line_height } else { 0.0 };
                        }
                        // E133-M1: in rtl its right edge is there.
                        sub.static_align = rtl.then_some((0.0, 0.0, [(1.0, None), (0.0, None)]));
                    } else {
                        target.y += y;
                    }
                    translate_box(&mut sub, target.x - cur_mb.x, target.y - cur_mb.y);
                    lb.children.push(sub);
                }
            }
        }

        line_boxes.push(lb);
        line_deco_ys.push(deco_ys);
    }
    // Hang the marker into the left gutter of the first line (§3.2).
    if let (Some(mut marker), Some(first)) = (marker, line_boxes.first_mut()) {
        // E108-M7: at the ends of the line, which a float can have moved.
        let at = (first.dimensions.content, first.dimensions.content.y + first.baseline);
        hang_marker(&mut marker, at, &container_style, (doc, styled), m, images);
        first.children.insert(0, marker);
    }

    // text-overflow: ellipsis (E16-M4). Gated post-pass: only an
    // overflow-clipped container with `ellipsis` truncates, each line whose
    // text overflows (E116-M3: every line, wrapping or not). Complete no-op
    // otherwise → all existing pages keep byte-identical fragments.
    if container_style.text_overflow == TextOverflow::Ellipsis
        // shortcut: not in a box with a scrollbar: scrolling there has to show the
        // text, and does not lay out again.
        && matches!(container_style.overflow.x, Overflow::Hidden | Overflow::Clip)
    {
        let limit = origin.x + avail;
        for (i, lb) in line_boxes.iter_mut().enumerate() {
            // Rightmost TextRun fragment's right edge.
            let max_right = lb
                .children
                .iter()
                .filter(|c| c.kind == BoxKind::TextRun)
                .map(|c| c.dimensions.content.x + c.dimensions.content.width)
                .fold(f32::NEG_INFINITY, f32::max);
            if max_right <= limit + 0.01 {
                continue;
            }
            // E116-M3: the ellipsis is the block's text (its first line's on
            // that line), whatever box the cut text is in.
            let first_line = (i == 0 && b.first_line)
                .then(|| b.style.node())
                .filter(|&n| styled.pseudo_style(n, starfish_style::PseudoElement::FirstLine).is_some());
            let style_ref = match first_line {
                Some(origin) => BoxStyleRef::Generated {
                    origin,
                    side: starfish_style::PseudoElement::FirstLine,
                },
                None => b.style.clone(),
            };
            apply_ellipsis(&mut lb.children, limit, style_ref, styled, m);
        }
    }

    // E94-M2: a text decoration spans the space between two adjacent runs of
    // the same decorating box (CSS Text Decoration §2) — not the line's
    // trailing space nor across an atomic inline (only `TextRun` neighbours).
    // E95-M5, E159-M2: per decorating box: each the space is in.
    for lb in &mut line_boxes {
        // The previous fragment's decorating boxes, if it is a `TextRun`.
        let mut prev: Vec<NodeId> = Vec::new();
        let mut start = 0.0;
        for i in 0..lb.children.len() {
            let k = &lb.children[i];
            if k.kind != BoxKind::TextRun {
                prev.clear();
                continue;
            }
            let a = lb.children[i.saturating_sub(1)].dimensions.content;
            // (E216-M3: before the first one, the spaces it keeps.)
            let gap = match i {
                0 => k.space.map_or(0.0, |s| s.1),
                _ => k.dimensions.content.x - (a.x + a.width),
            };
            let from = k.space.map_or(k.style.node(), |s| s.0);
            let holds = |d: &&NodeId| std::iter::successors(Some(from), |&n| doc.parent(n)).any(|n| n == **d);
            // Outer boxes cover whenever an inner one does: a prefix.
            let covered = prev.iter().take_while(holds).count();
            if covered > 0 && gap > 0.0 {
                lb.children[i - 1].deco_trail = gap;
                lb.children[i - 1].deco_trail_boxes = covered as u8;
            }
            let now = decorating_boxes(&lb.children[i].style, styled, doc);
            let lead = now.iter().take_while(holds).count();
            if lead > covered && gap > 0.0 {
                lb.children[i].deco_lead = (gap, covered as u8, lead as u8);
            }
            let x = lb.children[i].dimensions.content.x;
            if prev.is_empty() || now.first() != prev.first() {
                start = x;
            }
            lb.children[i].deco_start = x - start;
            prev = now;
        }
        // E216-M3: the spaces at the ends of the line.
        let (count, space) = (lb.children.len(), |c: char| c.is_whitespace());
        let mut blank = |i: &mut dyn Iterator<Item = usize>, left: bool| {
            let mut some = false;
            for i in i {
                let k = &mut lb.children[i];
                if is_edge(k) {
                    continue;
                }
                let Some(t) = k.text.as_ref().filter(|_| k.kind == BoxKind::TextRun) else { break };
                let own = if left { k.space.is_some() && i == 0 || t.starts_with(space) } else { t.ends_with(space) };
                *(if left { &mut k.deco_blank.0 } else { &mut k.deco_blank.1 }) = some || own;
                if !t.chars().all(space) {
                    break;
                }
                some = true;
            }
        };
        blank(&mut (0..count), true);
        blank(&mut (0..count).rev(), false);
        // E108-M9: the runs of one element, with nothing else between them;
        // E134-M3: also of more, that the same boxes decorate.
        let end = |k: &LayoutBox| k.dimensions.content.x + k.dimensions.content.width + k.deco_trail;
        let same = |a: &LayoutBox, b: &LayoutBox| {
            let text = a.kind == BoxKind::TextRun && b.kind == BoxKind::TextRun;
            let boxes = |k: &LayoutBox| decorating_boxes(&k.style, styled, doc);
            text && (b.dimensions.content.x - end(a)).abs() < 0.01
                && (a.style == b.style || !boxes(a).is_empty() && boxes(a) == boxes(b))
        };
        for runs in lb.children.chunk_by_mut(same).filter(|r| r.len() > 1) {
            let (from, to) = (runs[0].dimensions.content.x, end(&runs[runs.len() - 1]));
            for k in runs {
                k.deco_span = (k.dimensions.content.x - from, to - end(k));
            }
        }
    }

    // E88-M3: wrap the fragments of decorated inline boxes — after the passes
    // above, which work on a line's flat fragments.
    if !decos.is_empty() {
        for (li, lb) in line_boxes.iter_mut().enumerate() {
            let kids = std::mem::take(&mut lb.children)
                .into_iter()
                .map(|k| {
                    // E91-M3: a float does not stretch its inline ancestors' fragments.
                    let float =
                        k.oof_on_line && style_of(styled, &k).float != starfish_style::Float::None;
                    let chain = if float {
                        Vec::new()
                    } else {
                        deco_chain(&k.style, &decos, doc)
                    };
                    (k, chain)
                })
                .collect();
            let y = lb.dimensions.content.y;
            lb.children = nest_inline_decos(kids, 0, &decos, y, &line_deco_ys[li], (styled, doc), m, origin.width);
        }
    }

    if cache.frame.get() == Frame::Left {
        line_boxes.iter_mut().for_each(turn::mirror_line);
    }
    // E108-M7: `position: relative` moves the atomic inlines and inline boxes.
    let relative = |r: &BoxStyleRef| lookup_style(r, styled, &container_style).position == Position::Relative;
    if decos.iter().any(relative) || atomics_relative {
        let cb_h = b.children.first().and_then(|c| c.cb_height); // E141-M2: `b`'s own height
        let offset = |k: &LayoutBox| {
            let up = std::iter::successors(Some(k.style.node()), |&n| doc.parent(n));
            let inside = up.take_while(|&n| n != b.style.node()).filter_map(|n| styled.get(n));
            inside
                .map(|s| relative_offset(s, origin.width, cb_h, dir == Direction::Rtl))
                .fold((0.0, 0.0), |a, d| (a.0 + d.0, a.1 + d.1))
        };
        for k in line_boxes.iter_mut().flat_map(|l| &mut l.children) {
            move_relative(k, (0.0, 0.0), &offset);
        }
    }

    b.source = Some(std::mem::replace(&mut b.children, line_boxes));
    line_y
}

/// Truncate a line's TextRun fragments so the line ends with `…` (in
/// `ell_style`) at or before `limit` (E16-M4). The fragment straddling
/// `limit - …` is cut char-by-char to the longest prefix that fits and the
/// ellipsis placed after it, on the baseline; the fragments after it are
/// hidden. E116-M3: hidden, not dropped, and the cut one keeps its width:
/// the boxes keep their size (`offsetWidth`, `scrollWidth`) as in browsers;
/// the character or atomic inline that starts the line stays (CSS UI 4 §5.2).
fn apply_ellipsis(
    line: &mut Vec<LayoutBox>,
    limit: f32,
    ell_style: BoxStyleRef,
    styled: &StyledTree,
    m: &dyn TextMeasurer,
) {
    fn hide(b: &mut LayoutBox) {
        b.ellipsis_hidden = true;
        b.children.iter_mut().for_each(hide);
    }
    let initial = ComputedStyle::initial();
    let ell = lookup_style(&ell_style, styled, &initial);
    let ell_feats = ell.effective_font_features();
    let ell_q = font_query(ell, &ell_feats);
    let ell_w = m.measure("\u{2026}", &ell_q);
    let limit_x = limit - ell_w;
    let mut cut: Option<usize> = None;
    for i in 0..line.len() {
        let frag = &mut line[i];
        if cut.is_some() {
            hide(frag);
            continue;
        }
        let fx = frag.dimensions.content.x;
        if fx + frag.dimensions.content.width <= limit_x {
            continue;
        }
        let Some(text) = frag.text.clone() else {
            // An atomic inline crossing the limit is hidden whole, but the
            // one that starts the line.
            if i > 0 {
                hide(frag);
                cut = Some(i);
            } else {
                cut = Some(line.len());
            }
            continue;
        };
        let style = style_of(styled, frag);
        let feats = style.run_features(frag.form);
        let q = font_query(&style, &feats);
        let budget = (limit_x - fx).max(0.0);
        let mut prefix = String::new();
        for ch in text.chars() {
            let mut cand = prefix.clone();
            cand.push(ch);
            if m.measure(&cand, &q) > budget {
                break;
            }
            prefix = cand;
        }
        // E116-M3: the line's first character is clipped, not ellipsed.
        if i == 0 && prefix.is_empty() {
            prefix.extend(text.chars().next());
        }
        let end = fx + m.measure(&prefix, &q);
        let baseline = frag.dimensions.content.y + m.line_metrics(&q).ascent;
        frag.text = Some(prefix);
        let lm = m.line_metrics(&ell_q);
        let mut e = LayoutBox::new(BoxKind::TextRun, ell_style.clone());
        e.text = Some("\u{2026}".to_string());
        e.dimensions.content = Rect {
            x: end,
            y: baseline - lm.ascent,
            width: ell_w,
            height: lm.ascent + lm.descent,
        };
        cut = Some(i + 1);
        line.insert(i + 1, e);
        break;
    }
    // The rest after the ellipsis.
    if let Some(at) = cut {
        line.iter_mut().skip(at + 1).for_each(hide);
    }
}

/// E89-M6: which aligned subtree an item or inline box belongs to on a line
/// (CSS 2.1 §10.8.1). `Top` / `Bottom` start a new aligned subtree positioned
/// against the line box after the root-aligned boxes are laid out.
#[derive(Clone, PartialEq)]
enum AlignSubtree {
    Root,
    Top(BoxStyleRef),
    Bottom(BoxStyleRef),
}

/// E108-M7: an inline box; every `y` is relative to the baseline its aligned
/// subtree is measured from.
struct InlinePos {
    subtree: AlignSubtree,
    baseline: f32,
    ascent: f32,
    descent: f32,
    x_height: f32,
    font_size: f32,
    line_height: f32,
    /// What it and the inline boxes around it take, per subtree (top, bottom).
    /// E151-M15: `quirks`: what it takes alone, and that only where it has text of its
    /// own on the line (the line height calculation quirk, Quirks Mode §3.4).
    extents: Vec<(AlignSubtree, f32, f32)>,
    quirks: bool,
}

/// E89-M6, E108-M7: the vertical alignment of one inline formatting context
/// (CSS 2.1 §10.8).
struct Aligner<'a> {
    container: NodeId,
    style: &'a ComputedStyle,
    doc: &'a Document,
    styled: &'a StyledTree,
    m: &'a dyn TextMeasurer,
    root: Rc<InlinePos>,
    /// The inline boxes met so far, by node (pseudo-elements share theirs).
    known: RefCell<HashMap<NodeId, Vec<(BoxStyleRef, Rc<InlinePos>)>>>,
    /// E151-M15: the runs the spaces between the items of the current line are from.
    spaces: RefCell<Vec<BoxStyleRef>>,
    /// E208-M3: what is above the line is below it here (`turn::mirror_line`).
    mirrored: bool,
}

fn include(extents: &mut Vec<(AlignSubtree, f32, f32)>, subtree: &AlignSubtree, top: f32, bottom: f32) {
    match extents.iter_mut().find(|e| e.0 == *subtree) {
        Some(e) => (e.1, e.2) = (e.1.min(top), e.2.max(bottom)),
        None => extents.push((subtree.clone(), top, bottom)),
    }
}

/// What a line of `line_height` takes above its baseline: the ascent and half
/// the leading, in whole pixels as browsers do.
fn above_baseline(lm: &LineMetrics, line_height: f32) -> f32 {
    lm.ascent + ((line_height - lm.ascent - lm.descent) / 2.0).floor()
}

impl<'a> Aligner<'a> {
    fn new(
        container: NodeId,
        style: &'a ComputedStyle,
        doc: &'a Document,
        styled: &'a StyledTree,
        m: &'a dyn TextMeasurer,
        mirrored: bool,
    ) -> Self {
        let quirks = doc.mode() != starfish_dom::DocumentMode::NoQuirks;
        let root = Rc::new(InlinePos { quirks, ..Self::inline_box(None, None, style, m) });
        let spaces = RefCell::default();
        Aligner { container, style, doc, styled, m, root, known: RefCell::default(), spaces, mirrored }
    }

    /// The inline box styled `style`: `r` in `parent`, or the root.
    fn inline_box(
        r: Option<&BoxStyleRef>,
        parent: Option<&InlinePos>,
        style: &ComputedStyle,
        m: &dyn TextMeasurer,
    ) -> InlinePos {
        let lm = style_line_metrics(style, m);
        let line_height = used_line_height(style, &lm);
        let above = above_baseline(&lm, line_height);
        let below = line_height - above;
        let (subtree, baseline) = match parent.zip(r) {
            Some((p, r)) => Self::align(p, r, style, line_height, above, below),
            None => (AlignSubtree::Root, 0.0),
        };
        let quirks = parent.is_some_and(|p| p.quirks);
        let around = parent.filter(|_| !quirks);
        let mut extents = around.map_or(Vec::new(), |p| p.extents.clone());
        include(&mut extents, &subtree, baseline - above, baseline + below);
        InlinePos {
            subtree,
            baseline,
            ascent: lm.ascent,
            descent: lm.descent,
            x_height: lm.x_height,
            font_size: style.font_size,
            line_height,
            extents,
            quirks,
        }
    }

    /// The subtree and baseline of box `r` in `p`: it takes `above` and `below`
    /// its baseline.
    fn align(
        p: &InlinePos,
        r: &BoxStyleRef,
        style: &ComputedStyle,
        line_height: f32,
        above: f32,
        below: f32,
    ) -> (AlignSubtree, f32) {
        let base = match &style.vertical_align {
            VerticalAlign::Top => return (AlignSubtree::Top(r.clone()), 0.0),
            VerticalAlign::Bottom => return (AlignSubtree::Bottom(r.clone()), 0.0),
            VerticalAlign::Baseline => p.baseline,
            VerticalAlign::Sub => p.baseline + (p.font_size / 5.0).floor() + 1.0,
            VerticalAlign::Super => p.baseline - (p.font_size / 3.0).floor() - 1.0,
            VerticalAlign::TextTop => p.baseline - p.ascent + above,
            VerticalAlign::TextBottom => p.baseline + p.descent - below,
            VerticalAlign::Middle => p.baseline - p.x_height / 2.0 + (above - below) / 2.0,
            VerticalAlign::Length(len) => p.baseline - resolve_or_zero(len, line_height),
        };
        (p.subtree.clone(), base)
    }

    /// E151-M15: a space is before `item`, which goes on the line after others: text
    /// of the box it is from.
    fn space_before(&self, item: &CollectedItem) {
        let from = space_of_item(item);
        self.spaces.borrow_mut().extend(from.filter(|_| self.root.quirks).cloned());
    }

    /// The inline box of `r`, an element in this context or a pseudo-element.
    fn pos(&self, r: &BoxStyleRef) -> Rc<InlinePos> {
        let find = |r: &BoxStyleRef| {
            let known = self.known.borrow();
            known.get(&r.node())?.iter().find(|k| k.0 == *r).map(|k| k.1.clone())
        };
        if let Some(p) = find(r) {
            return p;
        }
        let chain = inline_ancestor_chain(r, self.container, self.styled, self.doc);
        let keep = |r: &BoxStyleRef, p: &Rc<InlinePos>| {
            self.known.borrow_mut().entry(r.node()).or_default().push((r.clone(), p.clone()));
        };
        let mut at = self.root.clone();
        for c in &chain {
            at = find(c).unwrap_or_else(|| {
                let style = lookup_style(c, self.styled, self.style);
                // E56-M2: a drop cap is in a bigger font than its style says.
                let big = style.initial_letter.filter(|_| matches!(c, BoxStyleRef::Generated { .. }));
                let big = big.map(|n| {
                    let mut big = style.clone();
                    big.font_size *= n;
                    big
                });
                let p = Rc::new(Self::inline_box(Some(c), Some(&at), big.as_ref().unwrap_or(style), self.m));
                keep(c, &p);
                p
            });
        }
        if chain.last() != Some(r) {
            keep(r, &at);
        }
        at
    }

    /// The inline box around the atomic inline `r`.
    fn parent_of(&self, r: &BoxStyleRef) -> Rc<InlinePos> {
        let chain = inline_ancestor_chain(r, self.container, self.styled, self.doc);
        match chain.len() {
            0 | 1 => self.root.clone(),
            n => self.pos(&chain[n - 2]),
        }
    }

    /// E219-M2: how much is trimmed of a line at its top and at its bottom.
    fn trim(&self, height: f32, baseline: f32) -> (f32, f32) {
        let (over, under) = text_edges(self.style, self.m);
        let (top, bottom) = (baseline - over, height - baseline - under);
        // (Lines of `vertical-lr` have what is under the text at their start.)
        if self.mirrored { (bottom, top) } else { (top, bottom) }
    }

    /// Set the `y` of each item. Returns the line's height, its baseline and
    /// the top of each inline box of `decos`.
    fn line(
        &self,
        items: &mut [PlacedItem],
        atomics: &[LayoutBox],
        decos: &[BoxStyleRef],
        breaks: bool, // it ends with a `<br>`, which is text
        list_item: bool, // these have a strut in quirks mode, too
    ) -> (f32, f32, Vec<f32>) {
        let mut extents = Vec::new();
        let out_of_flow = |i: &PlacedItem| matches!(i, PlacedItem::Atomic { atom, .. } if atomics[*atom].oof_on_line);
        // shortcut: with text on the line the `<br>` counts as in the box of that.
        let breaks = breaks && !items.iter().any(|i| matches!(i, PlacedItem::Word { .. }));
        let strut = match self.root.quirks {
            true => breaks || list_item,
            false => !items.iter().all(out_of_flow),
        };
        if items.is_empty() || strut {
            extents.clone_from(&self.root.extents);
        }
        // Where each item is in its subtree; `None`: not aligned.
        let mut last: Option<Rc<InlinePos>> = None;
        let mut join = |p: Rc<InlinePos>, extents: &mut Vec<_>| {
            if !last.as_ref().is_some_and(|l| Rc::ptr_eq(l, &p)) {
                p.extents.iter().for_each(|(s, top, bottom)| include(extents, s, *top, *bottom));
                last = Some(p);
            }
        };
        for space in self.spaces.take() {
            join(self.pos(&space), &mut extents);
        }
        let mut local: Vec<Option<(AlignSubtree, f32)>> = Vec::with_capacity(items.len());
        for item in items.iter() {
            local.push(match item {
                PlacedItem::Word { style_ref, text, .. } => {
                    let p = self.pos(style_ref);
                    let at = (p.subtree.clone(), p.baseline - p.ascent);
                    let style = lookup_style(style_ref, self.styled, self.style);
                    if style.line_height == LineHeight::Normal {
                        // Each font of the text counts (CSS 2.1 §10.6.1).
                        let features = style.effective_font_features();
                        let q = font_query(style, &features);
                        let others = !text.is_ascii() || self.m.has_ranges(&q);
                        let others = others.then(|| self.m.fallback_metrics(text, &q));
                        for mut lm in others.into_iter().flatten() {
                            centre(&mut lm, style);
                            let height = used_line_height(style, &lm);
                            let top = p.baseline - above_baseline(&lm, height);
                            include(&mut extents, &p.subtree, top, top + height);
                        }
                    }
                    // E216-M1
                    let marks = crate::ruby::marks_height(style, self.m);
                    if marks > 0.0 && text.chars().any(crate::takes_emphasis_mark) {
                        let (top, bottom) = (p.baseline - p.ascent, p.baseline + p.descent);
                        match style.text_emphasis_over {
                            true => include(&mut extents, &p.subtree, top - marks, bottom),
                            false => include(&mut extents, &p.subtree, top, bottom + marks),
                        }
                    }
                    join(p, &mut extents);
                    Some(at)
                }
                PlacedItem::Atomic { .. } if out_of_flow(item) => None,
                PlacedItem::Atomic { atom, height, .. } => {
                    let sub = &atomics[*atom];
                    if sub.kind == BoxKind::InlineBox {
                        join(self.pos(&sub.style), &mut extents); // an edge of it
                        None
                    } else {
                        let p = self.parent_of(&sub.style);
                        let style = lookup_style(&sub.style, self.styled, self.style);
                        let lh = used_line_height(style, &style_line_metrics(style, self.m));
                        let own = atomic_baseline_from_top(sub, style, self.doc, self.styled, self.m);
                        let own = own.map(|y| if self.mirrored { height - y } else { y });
                        // E208-M3: without a line of its own on it, a box has its middle on that
                        // of the line around it, unless all text lies on its side there.
                        let middle = self.style.writing_mode == WritingMode::Turned && !self.style.on_its_side();
                        let above = own.unwrap_or(if middle { height / 2.0 } else { *height });
                        let (subtree, base) = Self::align(&p, &sub.style, style, lh, above, height - above);
                        if !p.quirks {
                            join(p, &mut extents);
                        }
                        include(&mut extents, &subtree, base - above, base - above + height);
                        Some((subtree, base - above))
                    }
                }
            });
        }
        // The line holds the boxes aligned with the root, then grows for higher
        // `top` / `bottom` ones.
        let root = extents.iter().find(|e| e.0 == AlignSubtree::Root);
        let (mut line_top, mut line_bottom) = root.map_or((0.0, 0.0), |e| (e.1, e.2));
        for (subtree, top, bottom) in &extents {
            match subtree {
                AlignSubtree::Top(_) => line_bottom = line_bottom.max(line_top + bottom - top),
                AlignSubtree::Bottom(_) => line_top = line_top.min(line_bottom - (bottom - top)),
                AlignSubtree::Root => {}
            }
        }
        let height = line_bottom - line_top;
        let resolve = |subtree: &AlignSubtree, y: f32| {
            let (top, bottom) = extents.iter().find(|e| e.0 == *subtree).map_or((0.0, 0.0), |e| (e.1, e.2));
            match subtree {
                AlignSubtree::Root => y - line_top,
                AlignSubtree::Top(_) => y - top,
                AlignSubtree::Bottom(_) => y + height - bottom,
            }
        };
        for (item, at) in items.iter_mut().zip(&local) {
            let (PlacedItem::Word { y, .. } | PlacedItem::Atomic { y, .. }) = item;
            *y = at.as_ref().map_or(0.0, |(subtree, top)| resolve(subtree, *top));
        }
        let tops = decos.iter().map(|d| {
            let p = self.pos(d);
            resolve(&p.subtree, p.baseline - p.ascent)
        });
        (height, -line_top, tops.collect())
    }
}

/// E89-M6: resolve a `BoxStyleRef` to its `ComputedStyle`, falling back to the
/// container style.
pub(crate) fn lookup_style<'a>(
    style_ref: &BoxStyleRef,
    styled: &'a StyledTree,
    fallback: &'a ComputedStyle,
) -> &'a ComputedStyle {
    match style_ref {
        BoxStyleRef::Node(id) | BoxStyleRef::Anonymous(id) => styled.get(*id),
        BoxStyleRef::Generated { origin, side } => styled.pseudo_style(*origin, side.clone()),
    }
    .unwrap_or(fallback)
}

pub(crate) fn font_query<'a>(
    style: &'a ComputedStyle,
    features: &'a [([u8; 4], u32)],
) -> FontQuery<'a> {
    FontQuery {
        family: &style.font_family,
        style: style.font_style,
        weight: style.font_weight,
        size: style.font_size,
        letter_spacing: style.letter_spacing,
        word_spacing: style.word_spacing,
        features,
        kerning: style.font_kerning,
        variations: style.font_variations(),
    }
}

/// E89-M6: query `LineMetrics` for a `ComputedStyle`.
/// E208-M2: with the baseline of vertical lines, the middle of the text on them, unless that
/// lies on its side.
pub(crate) fn style_line_metrics(style: &ComputedStyle, m: &dyn TextMeasurer) -> LineMetrics {
    let mut lm = m.line_metrics(&font_query(style, &style.effective_font_features()));
    centre(&mut lm, style);
    lm
}

/// E219-M2: how far over and under the baseline of its lines the `text-box-edge` of `style` is.
fn text_edges(style: &ComputedStyle, m: &dyn TextMeasurer) -> (f32, f32) {
    use starfish_style::text_box::TextEdge;
    let own = m.line_metrics(&font_query(style, &style.effective_font_features()));
    let lm = style_line_metrics(style, m);
    let down = own.ascent - lm.ascent; // that of the letters, in vertical lines
    let (over, under) = style.text_box_edge.unwrap_or((TextEdge::Text, TextEdge::Text));
    let over = match over {
        TextEdge::Cap => own.cap_height - down,
        TextEdge::Ex => own.x_height - down,
        _ => lm.ascent,
    };
    (over, if under == TextEdge::Alphabetic { down } else { lm.descent })
}

fn centre(lm: &mut LineMetrics, style: &ComputedStyle) {
    if style.writing_mode == WritingMode::Turned && !style.on_its_side() {
        let height = lm.ascent + lm.descent;
        lm.descent = (height / 2.0).floor();
        lm.ascent = height - lm.descent;
    }
}

/// E89-M6: inline-level ancestor chain (outermost first) from `container_node`
/// (excluded) down to `r` (included), skipping `display: contents`.
// shortcut: walks DOM ancestors like E88-M3 `deco_chain`, so slotted shadow
// content is outside its shadow-tree inline boxes; walk the flat tree when
// needed.
fn inline_ancestor_chain(
    r: &BoxStyleRef,
    container_node: NodeId,
    styled: &StyledTree,
    doc: &Document,
) -> Vec<BoxStyleRef> {
    let mut chain = Vec::new();
    let mut cur = match r {
        BoxStyleRef::Generated { origin, .. } => {
            chain.push(r.clone());
            Some(*origin)
        }
        BoxStyleRef::Node(id) | BoxStyleRef::Anonymous(id) => Some(*id),
    };
    while let Some(id) = cur {
        if id == container_node {
            break;
        }
        // E108-M7: the text of a `display: contents` element has its font.
        let contents = |s: &ComputedStyle| s.display == Display::Contents;
        if *r == BoxStyleRef::Node(id) || !styled.get(id).is_some_and(contents) {
            chain.push(BoxStyleRef::Node(id));
        }
        cur = doc.parent(id);
    }
    // E108-M4: a list marker or `<details>` triangle is styled by an element
    // around the container: nothing between the two aligns it.
    if cur.is_none() {
        let mut up = doc.parent(container_node);
        while let Some(id) = up {
            if id == r.node() {
                return Vec::new();
            }
            up = doc.parent(id);
        }
    }
    chain.reverse();
    chain
}

/// E89-M6: baseline offset of an atomic inline from its margin-box top
/// (CSS 2.1 §10.8.1): that of its last line (the first one in a flex box, a
/// grid or a table), else its bottom margin edge.
fn atomic_baseline_from_top(
    sub: &LayoutBox,
    style: &ComputedStyle,
    doc: &Document,
    styled: &StyledTree,
    m: &dyn TextMeasurer,
) -> Option<f32> {
    let mb = sub.dimensions.margin_box();
    // E141-M6: the lines of a vertical box are not on that baseline.
    if style.writing_mode.is_vertical() && sub.kind == BoxKind::InlineBlock {
        return None;
    }
    // E131-M2: an anonymous inline-table has its parent's style; its first.
    let last = matches!(style.display, Display::InlineBlock | Display::Inline | Display::Block)
        && sub.part != Some(Display::InlineTable);
    // E151-M8: a button has that of its text whatever its `overflow`, without any
    // (an icon) the bottom of its content.
    let button = doc.tag_name(sub.style.node()) == Some("button");
    let button = button && sub.kind == BoxKind::InlineBlock;
    let found = match sub.kind {
        BoxKind::FormControl => control_baseline(sub, style, doc, m),
        BoxKind::InlineBlock if last && !style.overflow.visible() && !button => None,
        BoxKind::InlineBlock if sub.ruby_base.is_some() => {
            line_baseline(&sub.children[sub.ruby_base?], last, 1, doc, styled, m)
        }
        BoxKind::InlineBlock => line_baseline(sub, last, 1, doc, styled, m),
        _ => None,
    };
    let content = sub.dimensions.content;
    let found = found.or(button.then_some(content.y + content.height));
    found.map(|y| y - mb.y)
}

/// E108-M7: the first baseline of `b` from the top of its margin box, the
/// bottom of its border box if it has none.
pub(crate) fn first_baseline(
    b: &LayoutBox,
    style: &ComputedStyle,
    doc: &Document,
    styled: &StyledTree,
    m: &dyn TextMeasurer,
) -> f32 {
    item_baseline(b, style, false, (1, false), doc, styled, m)
}

/// E202-M3: the same, or the `last` baseline. E206-M2: that of its lines on the physical
/// axis `i`, from the left of its margin box where they are vertical (0). If it has none
/// there: the bottom or the left of its border box, or the middle (`central`).
pub(crate) fn item_baseline(
    b: &LayoutBox,
    style: &ComputedStyle,
    last: bool,
    (i, central): (usize, bool),
    doc: &Document,
    styled: &StyledTree,
    m: &dyn TextMeasurer,
) -> f32 {
    let (mb, edge) = (b.dimensions.margin_box(), b.dimensions.border_box());
    let found = match b.kind {
        BoxKind::FormControl if i == 1 => control_baseline(b, style, doc, m),
        _ => line_baseline(b, last, i, doc, styled, m),
    };
    let own = || match (i, central) {
        (0, true) => edge.x + edge.width / 2.0,
        (0, false) => edge.x,
        (_, true) => edge.y + edge.height / 2.0,
        (_, false) => edge.y + edge.height,
    };
    found.unwrap_or_else(own) - if i == 0 { mb.x } else { mb.y }
}

/// Where the text of a form control stands, or its bottom edge.
fn control_baseline(b: &LayoutBox, style: &ComputedStyle, doc: &Document, m: &dyn TextMeasurer) -> Option<f32> {
    use crate::form::FormControl as F;
    let c = b.dimensions.content;
    match crate::form::form_control_kind(doc, b.style.node())? {
        F::TextInput { .. } | F::Button | F::Select | F::File => {
            let lm = style_line_metrics(style, m);
            Some(c.y + (c.height - lm.ascent - lm.descent) / 2.0 + lm.ascent)
        }
        F::Checkbox { .. } | F::Radio { .. } | F::Range => Some(c.y + c.height),
        F::Color => Some(c.y + c.height - 6.0), // the padding around its swatch
        _ => None,
    }
}

/// The page y of the baseline of the first or `last` line in `b`; for `i` 0 the page x of
/// that of a vertical one.
// shortcut: the baseline of a vertical line is its middle; keep the one of its fonts when a
// page has several sizes on such a line.
fn line_baseline(b: &LayoutBox, last: bool, i: usize, doc: &Document, styled: &StyledTree, m: &dyn TextMeasurer) -> Option<f32> {
    let span = |r: Rect, i: usize| if i == 0 { (r.x, r.x + r.width) } else { (r.y, r.y + r.height) };
    let of = |child: &LayoutBox| match child.kind {
        // (Of boxes alone it is at the left where text lies on its side.)
        BoxKind::LineBox if i == 0 => Some(match style_of(styled, b).on_its_side() {
            true if !child.children.iter().any(|c| c.kind == BoxKind::TextRun) => {
                child.dimensions.content.x
            }
            // (E208-M3: where the line has it, from its first side.)
            _ if style_of(styled, b).writing_mode.from_right() => {
                let r = child.dimensions.content;
                r.x + r.width - child.baseline
            }
            _ => child.dimensions.content.x + child.baseline,
        }),
        BoxKind::LineBox => Some(child.dimensions.content.y + child.baseline),
        BoxKind::FormControl if i == 1 => control_baseline(child, &style_of(styled, child), doc, m),
        _ if is_out_of_flow(&style_of(styled, child)) => None,
        // E206-M2: a table has that of its rows.
        _ if style_of(styled, child).display == Display::TableCaption => None,
        // (That of a row is the same as its first and as its last.)
        _ => line_baseline(child, last && style_of(styled, child).display != Display::TableRow, i, doc, styled, m),
    };
    // E142-M5: layout containment: it has none (CSS Contain 2 §3.2). E218-M2: nor has what
    // `line-clamp` cuts off.
    if b.contained(styled).0 || b.seen_to == Some(f32::NEG_INFINITY) {
        return None;
    }
    let style = style_of(styled, b);
    if style.writing_mode.is_vertical() != (i == 0) {
        return None; // E141-M6
    }
    // E209-M3: that of the first row of a table, also where no cell is aligned by one: the
    // bottom of what its cells hold (§17.5.3), or its top.
    let rows = || b.children.iter().flat_map(|c| match style_of(styled, c).display.is_row_group() {
        true => &c.children[..],
        false => std::slice::from_ref(c),
    });
    let is_row = |c: &&LayoutBox| c.part.unwrap_or(style_of(styled, c).display) == Display::TableRow;
    let table = i == 1 && !last && b.is_table(styled);
    if let Some(row) = table.then(|| rows().find(is_row)).flatten() {
        let by_line = |c: &&LayoutBox| {
            let s = style_of(styled, c);
            !matches!(s.vertical_align, VerticalAlign::Top | VerticalAlign::Middle | VerticalAlign::Bottom)
        };
        let lines = row.children.iter().filter(by_line).filter_map(|c| line_baseline(c, false, i, doc, styled, m));
        let bottom = |c: &LayoutBox| c.dimensions.content.y + c.dimensions.content.height;
        let bottoms = || row.children.iter().map(bottom).reduce(f32::max);
        return lines.reduce(f32::max).or_else(bottoms).or(Some(row.dimensions.content.y));
    }
    // A scroll container's is in its border box (CSS Align 3 §9.1).
    let clamp = |at: f32| {
        let (from, to) = span(b.dimensions.border_box(), i);
        if b.overflow(styled).scrolls() { at.clamp(from, to) } else { at }
    };
    let flex = matches!(style.display, Display::Flex | Display::InlineFlex);
    if flex || matches!(style.display, Display::Grid | Display::InlineGrid) {
        // E108-M7: that of the item on the first line which is aligned by it, or
        // the first one; the bottom of its border box if it has none.
        let mut items: Vec<&LayoutBox> =
            b.children.iter().filter(|c| is_normal_flow(&style_of(styled, c))).collect();
        items.sort_by_key(|c| style_of(styled, c).order);
        // Those on one line are beside each other on this axis.
        let main = if flex { usize::from(!crate::flex::main_is_horizontal(&style)) } else { 1 - i };
        let side = |c: &LayoutBox, i: usize| span(c.dimensions.margin_box(), i);
        let beside = |a: &LayoutBox, c: &LayoutBox| {
            let (a, c) = (side(a, main), side(c, main));
            c.0 >= a.1 || a.0 >= c.1
        };
        let mut lines: Vec<Vec<&LayoutBox>> = Vec::new();
        for c in items {
            match lines.last_mut() {
                Some(line) if line.iter().all(|a| beside(a, c)) => line.push(c),
                _ => lines.push(vec![c]),
            }
        }
        // E206-M2: the first ones by the writing mode, whatever is reversed.
        // shortcut: the first in the source is taken for the one in the first
        // row; look at the placement when a grid puts another there.
        let axes = crate::grid::Axes::of(&style);
        let before = |a: &LayoutBox, c: &LayoutBox, i: usize| {
            let by = side(a, i).0.total_cmp(&side(c, i).0);
            if axes.far[i] { by.reverse() } else { by }
        };
        if flex {
            lines.sort_by(|a, c| before(a[0], c[0], 1 - main));
            lines.iter_mut().for_each(|l| l.sort_by(|a, c| before(a, c, main)));
        }
        // E213-M5: of lanes that are columns, of the first or the last item with one in each;
        // else of the items in the first or the last row.
        let lanes = crate::grid::lanes::grid_axis(&style);
        let mut items: Vec<&LayoutBox> = lines.iter().flatten().copied().filter(|_| lanes.is_some()).collect();
        if lanes == Some(0) && i == 1 {
            items.sort_by(|a, c| side(a, 1).0.total_cmp(&side(c, 1).0));
            if last {
                items.reverse();
            }
            let mut done = vec![false; items.iter().map(|c| c.lanes.1).max().unwrap_or(0)];
            let mut found: Option<f32> = None;
            for c in items {
                let tracks = c.lanes.0..c.lanes.1;
                let Some(at) = of(c).filter(|_| done[tracks.clone()].contains(&false)) else { continue };
                done[tracks].fill(true);
                found = Some(found.map_or(at, |f| if last { f.max(at) } else { f.min(at) }));
            }
            return found.map(clamp);
        }
        let row = if last { items.iter().map(|c| c.lanes.1).max() } else { items.iter().map(|c| c.lanes.0).min() };
        items.retain(|c| Some(if last { c.lanes.1 } else { c.lanes.0 }) == row);
        let line = if lanes.is_some() { Some(&items) } else if last { lines.last() } else { lines.first() }?;
        // (Along a column nothing is aligned by it.)
        let aligned = |to: AlignItems| {
            line.iter().filter(|_| main != i).find(|c| style_of(styled, c).align_self.or(style.align_items) == to)
        };
        use AlignItems::{Baseline, LastBaseline};
        let item = match last {
            true => aligned(LastBaseline).or(aligned(Baseline)).or(line.last())?,
            false => aligned(Baseline).or(aligned(LastBaseline)).or(line.first())?,
        };
        let edge = item.dimensions.border_box();
        // (That of upright text is its middle, also where layout has the page turned.)
        let central = matches!(style.writing_mode, WritingMode::Parallel(_)) && !style.on_its_side();
        let own = match i {
            0 => edge.x + edge.width / 2.0,
            _ if central => edge.y + edge.height / 2.0,
            _ => edge.y + edge.height,
        };
        return of(item).or(Some(own)).map(clamp);
    }
    if last {
        b.children.iter().rev().find_map(of).map(clamp)
    } else {
        b.children.iter().find_map(of).map(clamp)
    }
}

#[cfg(test)]
mod e89_tests {
    use super::*;
    use crate::{layout, DefaultMeasurer, NoImages};
    use starfish_html::parse;
    use starfish_style::style_tree;

    struct StubImages(Vec<(&'static str, f32, f32)>);
    impl ImageSource for StubImages {
        fn intrinsic_size(&self, src: &str) -> Option<(f32, f32)> {
            self.0
                .iter()
                .find(|(s, _, _)| *s == src)
                .map(|(_, w, h)| (*w, *h))
        }
    }

    fn run(html: &str, images: &dyn ImageSource) -> (Document, LayoutBox) {
        let doc = parse(html);
        let styled = style_tree(&doc, &[]);
        let tree = layout(&doc, &styled, 400.0, &DefaultMeasurer, images);
        (doc, tree)
    }

    fn find_text<'a>(b: &'a LayoutBox, needle: &str) -> Option<&'a LayoutBox> {
        if b.kind == BoxKind::TextRun && b.text.as_deref() == Some(needle) {
            return Some(b);
        }
        for c in &b.children {
            if let Some(found) = find_text(c, needle) {
                return Some(found);
            }
        }
        None
    }

    fn find_kind<'a>(b: &'a LayoutBox, kind: BoxKind) -> Option<&'a LayoutBox> {
        if b.kind == kind {
            return Some(b);
        }
        for c in &b.children {
            if let Some(found) = find_kind(c, kind) {
                return Some(found);
            }
        }
        None
    }

    fn find_by_id<'a>(doc: &Document, b: &'a LayoutBox, id_attr: &str) -> Option<&'a LayoutBox> {
        if b.kind != BoxKind::LineBox && doc.get_attribute(b.style.node(), "id") == Some(id_attr) {
            return Some(b);
        }
        for c in &b.children {
            if let Some(found) = find_by_id(doc, c, id_attr) {
                return Some(found);
            }
        }
        None
    }

    #[test]
    fn sup_raised_and_sub_lowered() {
        let (_, tree) = run(
            "<p style='margin:0;font-size:20px'>base <sup>up</sup> <sub>down</sub></p>",
            &NoImages,
        );
        let base = find_text(&tree, "base").expect("base text");
        let up = find_text(&tree, "up").expect("sup text");
        let down = find_text(&tree, "down").expect("sub text");

        assert!(
            up.dimensions.content.y < base.dimensions.content.y,
            "sup should be raised: up.y={} base.y={}",
            up.dimensions.content.y,
            base.dimensions.content.y
        );
        assert!(
            down.dimensions.content.y > base.dimensions.content.y,
            "sub should be lowered: down.y={} base.y={}",
            down.dimensions.content.y,
            base.dimensions.content.y
        );

        // Verify baseline deltas against DefaultMeasurer (ascent = 0.8 * font_size).
        let base_bl = base.dimensions.content.y + 0.8 * 20.0;
        let sup_fs = 20.0 * 0.8333;
        let up_bl = up.dimensions.content.y + 0.8 * sup_fs;
        let down_bl = down.dimensions.content.y + 0.8 * sup_fs;
        assert!(
            ((base_bl - up_bl) - 7.0).abs() < 0.2,
            "sup baseline raise expected 20 / 3 + 1, got {}",
            base_bl - up_bl
        );
        assert!(
            ((down_bl - base_bl) - 5.0).abs() < 0.2,
            "sub baseline lower expected 20 / 5 + 1, got {}",
            down_bl - base_bl
        );
    }

    #[test]
    fn img_vertical_align_middle_centered_on_x_height() {
        let imgs = StubImages(vec![("dot.png", 16.0, 16.0)]);
        let (_, tree) = run(
            "<p style='margin:0;font-size:20px'>text <img src='dot.png' style='vertical-align:middle'></p>",
            &imgs,
        );
        let text = find_text(&tree, "text").expect("text");
        let img = find_kind(&tree, BoxKind::Image).expect("img");

        let text_baseline = text.dimensions.content.y + 0.8 * 20.0;
        let x_height_mid = text_baseline - 0.25 * 20.0;
        let img_mid = img.dimensions.content.y + img.dimensions.content.height * 0.5;
        assert!(
            (img_mid - x_height_mid).abs() < 0.01,
            "img midpoint {img_mid} should match x-height mid {x_height_mid}"
        );
    }

    #[test]
    fn vertical_align_top_and_bottom_align_to_line_box() {
        let imgs = StubImages(vec![("a.png", 10.0, 10.0), ("b.png", 10.0, 10.0)]);
        let (doc, tree) = run(
            "<p style='margin:0;font-size:30px'>Tall \
             <img id='t' src='a.png' style='vertical-align:top'> \
             <img id='b' src='b.png' style='vertical-align:bottom'></p>",
            &imgs,
        );
        let line = find_kind(&tree, BoxKind::LineBox).expect("line box");
        let top_img = find_by_id(&doc, &tree, "t").expect("top img");
        let bot_img = find_by_id(&doc, &tree, "b").expect("bottom img");

        let line_top = line.dimensions.content.y;
        let line_bot = line_top + line.dimensions.content.height;
        assert!(
            (top_img.dimensions.content.y - line_top).abs() < 0.01,
            "top img y={} should equal line top {line_top}",
            top_img.dimensions.content.y
        );
        let bot_edge = bot_img.dimensions.content.y + bot_img.dimensions.content.height;
        assert!(
            (bot_edge - line_bot).abs() < 0.01,
            "bottom img bottom={bot_edge} should equal line bottom {line_bot}"
        );
    }

    #[test]
    fn raised_box_makes_line_taller() {
        let (_, plain) = run(
            "<p style='margin:0;font-size:16px'>hello world</p>",
            &NoImages,
        );
        let (_, raised) = run(
            "<p style='margin:0;font-size:16px'>hello <span style='vertical-align:12px'>world</span></p>",
            &NoImages,
        );
        let plain_line = find_kind(&plain, BoxKind::LineBox).expect("plain line");
        let raised_line = find_kind(&raised, BoxKind::LineBox).expect("raised line");

        let plain_h = plain_line.dimensions.content.height;
        let raised_h = raised_line.dimensions.content.height;
        assert!(
            raised_h > plain_h + 11.5,
            "raised line height {raised_h} should exceed plain {plain_h} by ~12px"
        );
    }

    #[test]
    fn nested_inline_ancestor_shifts_accumulate() {
        let (_, tree) = run(
            "<p style='margin:0;font-size:20px'>base <sup>one <sup>two</sup></sup></p>",
            &NoImages,
        );
        let base = find_text(&tree, "base").expect("base");
        let one = find_text(&tree, "one").expect("one");
        let two = find_text(&tree, "two").expect("two");

        assert!(one.dimensions.content.y < base.dimensions.content.y);
        assert!(
            two.dimensions.content.y < one.dimensions.content.y,
            "nested sup should be raised higher: two.y={} one.y={}",
            two.dimensions.content.y,
            one.dimensions.content.y
        );
    }

    #[test]
    fn text_top_and_text_bottom() {
        let (_, tree) = run(
            "<p style='margin:0;font-size:24px'>Base \
             <span style='font-size:12px;vertical-align:text-top'>top</span> \
             <span style='font-size:12px;vertical-align:text-bottom'>bot</span></p>",
            &NoImages,
        );
        let base = find_text(&tree, "Base").expect("base");
        let top = find_text(&tree, "top").expect("top");
        let bot = find_text(&tree, "bot").expect("bot");

        assert!(
            // (1: half its leading.)
            (top.dimensions.content.y - 1.0 - base.dimensions.content.y).abs() < 0.01,
            "text-top y={} should match parent font top {}",
            top.dimensions.content.y,
            base.dimensions.content.y
        );
        let parent_bottom = base.dimensions.content.y + 24.0 - 1.4; // the rest of its leading
        let bot_bottom = bot.dimensions.content.y + 12.0;
        assert!(
            (bot_bottom - parent_bottom).abs() < 0.01,
            "text-bottom bottom={bot_bottom} should match parent font bottom {parent_bottom}"
        );
    }

    #[test]
    fn inline_decoration_moves_with_vertical_align() {
        let (doc, tree) = run(
            "<p style='margin:0;font-size:20px'>H<sub id='s' style='background:#0ff'>2</sub>O</p>",
            &NoImages,
        );
        let h_run = find_text(&tree, "H").expect("H");
        let two_run = find_text(&tree, "2").expect("2");
        let deco = find_by_id(&doc, &tree, "s").expect("decorated sub InlineBox");

        assert_eq!(deco.kind, BoxKind::InlineBox);
        assert!(deco.dimensions.content.y > h_run.dimensions.content.y);
        assert!(
            (deco.dimensions.content.y - two_run.dimensions.content.y).abs() < 0.01,
            "deco y={} should match shifted text y={}",
            deco.dimensions.content.y,
            two_run.dimensions.content.y
        );
    }

    #[test]
    fn percentage_vertical_align_and_following_line_shift() {
        let (_, tree) = run(
            "<p style='margin:0;font-size:20px;line-height:20px;white-space:pre'>a <span style='vertical-align:50%'>b</span>\nc</p>",
            &NoImages,
        );
        let a = find_text(&tree, "a").expect("a");
        let b = find_text(&tree, "b").expect("b");
        let c = find_text(&tree, "c").expect("c");

        // 50% of 20px line-height = 10px raise.
        assert!(
            ((a.dimensions.content.y - b.dimensions.content.y) - 10.0).abs() < 0.01,
            "50% should raise by 10px: a.y={} b.y={}",
            a.dimensions.content.y,
            b.dimensions.content.y
        );
        // Line 1 grew from 20px to 30px, so line 2 ("c") starts 30px below line 1 top ("b").
        let line1_top = b.dimensions.content.y;
        assert!(
            ((c.dimensions.content.y - line1_top) - 30.0).abs() < 0.01,
            "second line should start 30px below first line top, got {}",
            c.dimensions.content.y - line1_top
        );
    }
}

#[cfg(test)]
mod e91_tests {
    use super::*;
    use crate::{layout, DefaultMeasurer};
    use starfish_html::parse;
    use starfish_style::style_tree;

    /// Every image decodes at 40×20.
    struct Img;
    impl ImageSource for Img {
        fn intrinsic_size(&self, _src: &str) -> Option<(f32, f32)> {
            Some((40.0, 20.0))
        }
    }

    fn run(html: &str) -> (Document, LayoutBox) {
        let doc = parse(html);
        let styled = style_tree(&doc, &[]);
        let tree = layout(&doc, &styled, 400.0, &DefaultMeasurer, &Img);
        (doc, tree)
    }

    fn find<'a>(b: &'a LayoutBox, f: &dyn Fn(&LayoutBox) -> bool) -> Option<&'a LayoutBox> {
        if f(b) {
            return Some(b);
        }
        b.children.iter().find_map(|c| find(c, f))
    }

    fn rect(doc: &Document, root: &LayoutBox, id: &str) -> Rect {
        find(root, &|b| {
            b.kind != BoxKind::LineBox && doc.get_attribute(b.style.node(), "id") == Some(id)
        })
        .unwrap_or_else(|| panic!("no box for #{id}"))
        .dimensions
        .border_box()
    }

    fn text_y(root: &LayoutBox, t: &str) -> f32 {
        find(root, &|b| {
            b.kind == BoxKind::TextRun && b.text.as_deref() == Some(t)
        })
        .unwrap_or_else(|| panic!("no text {t}"))
        .dimensions
        .content
        .y
    }

    const P: &str = "position:relative;margin:20px 0";
    const SQ: &str = "width:20px;height:20px";

    // E108-M7
    #[test]
    fn a_float_that_does_not_fit_goes_below_its_line() {
        let y = |text: &str| {
            let html = format!("<body style='margin:0'><div style='width:200px;font:20px/20px x;white-space:nowrap'>\
                {text}<b id=f style='float:right;width:60px;height:10px'></b></div>");
            let (_, root) = run(&html);
            find(&root, &|b| b.dimensions.content.width == 60.0).unwrap().dimensions.content.y
        };
        assert_eq!(y("ab"), 0.0);
        assert_eq!(y("abcdefghijklmnopqrst"), 20.0);
    }

    #[test]
    fn a_space_after_a_float_at_the_start_of_a_line_collapses() {
        let html = "<body style='margin:0'><div><i></i> <b style='float:left;width:80px;height:9px'></b> x</div>";
        let (_, root) = run(html);
        assert_eq!(find(&root, &|b| b.text.as_deref() == Some("x")).unwrap().dimensions.content.x, 80.0);
    }

    // E108-M7
    #[test]
    fn text_align_start_and_left_differ_in_rtl() {
        let x = |style: &str| {
            let (_, root) = run(&format!("<body style='margin:0'><div style='width:200px;{style}'>x</div>"));
            find(&root, &|b| b.kind == BoxKind::TextRun).unwrap().dimensions.content.x
        };
        let right = x("text-align:right");
        assert!(right > 100.0);
        for (ltr, rtl) in [("start", "end"), ("left", "left"), ("justify", "end")] {
            assert_eq!(x(&format!("text-align:{ltr}")), 0.0, "{ltr}");
            assert_eq!(x(&format!("direction:rtl;text-align:{rtl}")), 0.0, "rtl {rtl}");
        }
        for rtl in ["start", "right", "justify"] {
            assert_eq!(x(&format!("direction:rtl;text-align:{rtl}")), right, "rtl {rtl}");
        }
        assert_eq!(x("text-align:end"), right);
        assert_eq!(x("direction:rtl"), right);
    }

    #[test]
    fn abs_child_of_inline_box_sits_at_its_static_y() {
        let (doc, root) = run(&format!(
            "<body style=margin:0><div id=p style='{P}'>x<span>y<b id=a \
             style='position:absolute;left:50px;{SQ}'></b>z</span></div>"
        ));
        let p = rect(&doc, &root, "p");
        let a = rect(&doc, &root, "a");
        assert_eq!((a.x, a.y, a.width, a.height), (50.0, p.y, 20.0, 20.0));
        assert_eq!(text_y(&root, "z"), text_y(&root, "x"));
    }

    #[test]
    fn abs_block_split_out_of_inline_uses_the_positioned_block() {
        // A `<div>` would close a `<p>` here, so the container is a `<div>`.
        let (doc, root) = run(&format!(
            "<body style=margin:0><div id=p style='{P}'>x<span><div id=a \
             style='position:absolute;top:0;left:50px;{SQ}'></div></span></div>"
        ));
        assert_eq!(rect(&doc, &root, "a").y, rect(&doc, &root, "p").y);
    }

    #[test]
    fn float_child_of_inline_box_is_placed_at_the_right_edge() {
        let (doc, root) = run(&format!(
            "<body style=margin:0><div id=p style='{P}'>x<span>y<b id=f \
             style='float:right;{SQ}'></b>z</span></div>"
        ));
        let p = rect(&doc, &root, "p");
        let f = rect(&doc, &root, "f");
        assert_eq!((f.x, f.y, f.width, f.height), (380.0, p.y, 20.0, 20.0));
        assert_eq!(text_y(&root, "z"), text_y(&root, "x"));
    }

    #[test]
    fn li_with_block_split_out_of_a_link_keeps_its_marker() {
        let (_, root) = run("<ul><li><a href=#><div>card</div></a></li></ul>");
        let marker = find(&root, &|b| b.kind == BoxKind::Marker).expect("marker");
        assert_eq!(marker.dimensions.content.y, text_y(&root, "card"));
    }

    #[test]
    fn abs_replaced_child_of_a_link_leaves_the_line() {
        let (doc, root) = run(
            "<body style=margin:0><div style='position:relative;width:300px'>\
             <a href=#>x<img id=i src=a style='position:absolute;top:0;right:0'></a></div>",
        );
        let i = rect(&doc, &root, "i");
        assert_eq!((i.x, i.y, i.width, i.height), (260.0, 0.0, 40.0, 20.0));
        let line = find(&root, &|b| b.kind == BoxKind::LineBox).unwrap();
        assert!(line.dimensions.content.height < 20.0, "{line:?}");
    }
}

#[cfg(test)]
mod e92_tests {
    use super::*;
    use crate::{layout, DefaultMeasurer};
    use starfish_html::parse;
    use starfish_style::style_tree;

    /// Every image decodes at 10×10.
    struct Img;
    impl ImageSource for Img {
        fn intrinsic_size(&self, _src: &str) -> Option<(f32, f32)> {
            Some((10.0, 10.0))
        }
    }

    fn boxes(html: &str) -> (Document, LayoutBox) {
        let doc = parse(html);
        let styled = style_tree(&doc, &[]);
        let tree = layout(&doc, &styled, 400.0, &DefaultMeasurer, &Img);
        (doc, tree)
    }

    fn dims(doc: &Document, b: &LayoutBox, id: &str) -> Option<Dimensions> {
        if b.kind != BoxKind::LineBox && doc.get_attribute(b.style.node(), "id") == Some(id) {
            return Some(b.dimensions);
        }
        b.children.iter().find_map(|c| dims(doc, c, id))
    }

    const FRAME: &str = "width:40px;height:40px;border:3px solid blue;padding:5px";

    #[test]
    fn replaced_padding_and_border_take_space_on_the_line() {
        let (doc, root) = boxes(&format!(
            "<body style=margin:0><img id=i src=a style='{FRAME}'><img id=n src=a>\
             <svg id=s style='{FRAME}'></svg><canvas id=c style='{FRAME}'></canvas>\
             <img id=b src=a style='{FRAME};box-sizing:border-box'>"
        ));
        let d = |id| dims(&doc, &root, id).unwrap();
        let i = d("i");
        let bb = i.border_box();
        assert_eq!((bb.width, bb.height), (56.0, 56.0));
        assert_eq!((i.content.x - bb.x, i.content.y - bb.y), (8.0, 8.0));
        assert_eq!((i.content.width, i.content.height), (40.0, 40.0));
        // The next image starts after the 56 px border box.
        assert_eq!(d("n").border_box().x, bb.x + 56.0);
        for id in ["s", "c"] {
            assert_eq!(d(id).border_box().width, 56.0, "#{id}");
        }
        // border-box: the specified 40 px includes padding + border.
        let b = d("b");
        assert_eq!((b.border_box().width, b.content.width), (40.0, 24.0));
    }

    #[test]
    fn block_replaced_padding_and_border_take_space() {
        let (doc, root) = boxes(&format!(
            "<body style=margin:0><img id=i src=a style='display:block;{FRAME}'><div id=n>x</div>"
        ));
        let i = dims(&doc, &root, "i").unwrap();
        assert_eq!((i.border_box().width, i.border_box().height), (56.0, 56.0));
        assert_eq!((i.content.x, i.content.y), (8.0, 8.0));
        assert_eq!(dims(&doc, &root, "n").unwrap().content.y, 56.0);
    }
}

#[cfg(test)]
mod e93_tests {
    use super::*;
    use crate::{layout, DefaultMeasurer};
    use starfish_html::parse;
    use starfish_style::{style_tree, TextDecorationLine};

    /// Every image decodes at 40×20.
    struct Img;
    impl ImageSource for Img {
        fn intrinsic_size(&self, _src: &str) -> Option<(f32, f32)> {
            Some((40.0, 20.0))
        }
    }

    fn run(html: &str) -> (Document, StyledTree, LayoutBox) {
        let doc = parse(html);
        let styled = style_tree(&doc, &[]);
        let tree = layout(&doc, &styled, 400.0, &DefaultMeasurer, &Img);
        (doc, styled, tree)
    }

    fn find<'a>(b: &'a LayoutBox, f: &dyn Fn(&LayoutBox) -> bool) -> Option<&'a LayoutBox> {
        if f(b) {
            return Some(b);
        }
        b.children.iter().find_map(|c| find(c, f))
    }

    fn by_id<'a>(doc: &Document, root: &'a LayoutBox, id: &str) -> &'a LayoutBox {
        find(root, &|b| {
            b.kind != BoxKind::LineBox && doc.get_attribute(b.style.node(), "id") == Some(id)
        })
        .unwrap_or_else(|| panic!("no box for #{id}"))
    }

    fn text<'a>(root: &'a LayoutBox, t: &str) -> &'a LayoutBox {
        find(root, &|b| {
            b.kind == BoxKind::TextRun && b.text.as_deref() == Some(t)
        })
        .unwrap_or_else(|| panic!("no text {t}"))
    }

    #[test]
    fn float_in_inline_box_sits_on_its_line() {
        let words = "aaa bbb ccc ddd eee fff ggg hhh iii jjj kkk lll mmm nnn ".repeat(3);
        let (doc, _, root) = run(&format!(
            "<body style=margin:0><p id=p style=margin:0>{words}<span>x<b id=f \
             style=float:right;width:20px;height:20px></b></span> after</p>"
        ));
        let p = by_id(&doc, &root, "p");
        let lines: Vec<&LayoutBox> = p
            .children
            .iter()
            .filter(|l| l.kind == BoxKind::LineBox)
            .collect();
        let x_line = lines
            .iter()
            .position(|l| find(l, &|b| b.text.as_deref() == Some("x")).is_some())
            .unwrap();
        assert!(x_line >= 2, "x is on line {x_line}");
        let f = by_id(&doc, &root, "f").dimensions.border_box();
        assert_eq!(f.y, lines[x_line].dimensions.content.y);
        assert_eq!(f.x + f.width, 400.0);
        // The line it sits on ends left of it.
        let x = text(&root, "x").dimensions.border_box();
        assert!(x.x + x.width <= f.x);
    }

    #[test]
    fn li_with_block_first_child_gets_marker() {
        let (_, _, root) = run("<ul><li><div>x</div></li></ul><ul><li>\n<p>y</p></li></ul>");
        let marker_beside = |t: &str| {
            let y = text(&root, t).dimensions.content.y;
            find(&root, &|b| {
                b.kind == BoxKind::Marker && b.dimensions.content.y == y
            })
            .is_some()
        };
        assert!(marker_beside("x"), "no marker beside x");
        assert!(marker_beside("y"), "no marker beside y");
    }

    #[test]
    fn decoration_propagates_into_split_blocks() {
        let (_, styled, root) = run("<a href=#><div>t</div><div style=float:left>u</div></a>\
             <div style=text-decoration:line-through><p>v</p>\
             <span style=display:inline-block>w</span></div>");
        let deco = |t: &str| style_of(&styled, text(&root, t)).decorations_in_effect();
        assert!(deco("t").contains(TextDecorationLine::UNDERLINE));
        assert!(deco("u").is_none(), "a float stops propagation");
        assert!(deco("v").contains(TextDecorationLine::LINE_THROUGH));
        assert!(deco("w").is_none(), "an inline-block stops propagation");
    }

    #[test]
    fn replaced_percent_height_resolves_against_definite_cb() {
        let (doc, _, root) = run(
            "<div style=height:200px><img id=i src=a style=height:50%></div>\
             <div><img id=a src=a style=height:50%></div>",
        );
        let i = by_id(&doc, &root, "i").dimensions.content;
        assert_eq!((i.width, i.height), (200.0, 100.0));
        let a = by_id(&doc, &root, "a").dimensions.content;
        assert_eq!((a.width, a.height), (40.0, 20.0), "indefinite: auto");
    }
}

#[cfg(test)]
mod e107_tests {
    use super::*;
    use crate::{layout, DefaultMeasurer};
    use starfish_html::parse;
    use starfish_style::style_tree;

    struct NoImg;
    impl ImageSource for NoImg {
        fn intrinsic_size(&self, _src: &str) -> Option<(f32, f32)> {
            None
        }
    }

    /// Lays out `html`; the E107-M2 panics fired inside `layout`.
    fn lay(html: &str) -> LayoutBox {
        let doc = parse(html);
        let styled = style_tree(&doc, &[]);
        layout(&doc, &styled, 400.0, &DefaultMeasurer, &NoImg)
    }

    // Each test below panicked in `reorder_line` (`paragraphs[0]` of an empty
    // RTL line) before E107-M2.

    /// css/CSS2/linebox/crashtests/dir-change-simplifed-crash.html
    #[test]
    fn rtl_pre_line_blank_first_line() {
        lay("<body style='direction:rtl;white-space:pre-line'>&#x20;&#x20;&#xA;'123</body>");
    }

    /// css/css-text/white-space/trailing-space-rtl-001.html
    #[test]
    fn rtl_pre_wrap_blank_line_before_block() {
        lay("<body style='direction:rtl;white-space:pre-wrap'>\n<div>a <span>b</span> c </div>");
    }

    /// css/CSS2/text/text-align-white-space-005.xht
    #[test]
    fn rtl_pre_justify_empty_last_line() {
        lay("<div style='direction:rtl;white-space:pre;text-align:justify'>x y\n  </div>");
    }

    /// css/css-text/overflow-wrap/overflow-wrap-anywhere-004.html: a preserved
    /// space after a word that fills the line is an empty word to split.
    #[test]
    fn anywhere_with_a_trailing_preserved_space() {
        lay("<div style='width:40px;font-size:16px;white-space:pre-wrap;overflow-wrap:anywhere'> XXXXX </div>");
    }

    // E107-M7: `<br>` breaks the line; a trailing one adds no empty line.
    #[test]
    fn br_is_a_forced_break() {
        // Root height minus the body margins: the div's line count × one line.
        let base = lay("<div style='height:1px'></div>").dimensions.content.height - 1.0;
        let h = |html: &str| lay(html).dimensions.content.height - base;
        let one = h("<div>a</div>");
        let lines = |html: &str| (h(html) / one).round();
        assert_eq!(lines("<div>a<br>b</div>"), 2.0);
        assert_eq!(lines("<div>a<br><br>b</div>"), 3.0);
        assert_eq!(lines("<div>a<br></div>"), 1.0);
    }
}
