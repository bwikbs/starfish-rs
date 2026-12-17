//! Inline layout (§4): greedy word-wrap into `LineBox` children with `TextRun`
//! fragments. text-align Left/Center/Right honored (Justify → Left).

use starfish_dom::{Document, NodeId, NodeKind};
use starfish_style::{
    Direction, Display, Hyphens, Length, LineHeight, Overflow, OverflowWrap, StyledTree, TabSize,
    TextAlign, TextJustify, TextOverflow, TextWrap, UnicodeBidi, VerticalAlign, WhiteSpace,
    WordBreak, WritingMode,
};
use unicode_bidi::{BidiInfo, Level};

use crate::block::{
    clamp_size, content_from_specified, layout_inline_block, place_float, resolve, resolve_or_zero,
};
use crate::boxtree::{is_out_of_flow, style_of, BoxKind, BoxStyleRef, LayoutBox};
use crate::cache::LayoutCache;
use crate::dimensions::{Dimensions, Rect};
use crate::float::FloatContext;
use crate::measure::{FontQuery, ImageSource, LineMetrics, TextMeasurer};

/// Used line-height in px for a style (§4.3).
fn used_line_height(font_size: f32, lh: LineHeight) -> f32 {
    match lh {
        LineHeight::Px(v) => v,
        LineHeight::Number(n) => n * font_size,
        LineHeight::Normal => 1.2 * font_size,
    }
}

/// E56-M3: opening punctuation that hangs into the start margin for
/// `hanging-punctuation: first` — ASCII/curly quotes and opening brackets.
fn is_hangable_opener(c: char) -> bool {
    matches!(
        c,
        '"' | '\'' | '\u{201C}' | '\u{2018}' | '(' | '[' | '{' | '\u{00AB}' | '\u{2039}'
    )
}

/// One placed item on a line, before it is committed to a `LineBox`.
enum PlacedItem {
    /// A word fragment → becomes a `TextRun`.
    Word {
        text: String,
        style_ref: BoxStyleRef,
        line_height: f32,
        /// x relative to the inline container's content origin.
        x: f32,
        width: f32,
        /// Count of spaces logically before this word (for bidi re-x, §5).
        spaces_before: u16,
        /// Width of one inter-word space (incl. word-spacing) for this run.
        space_w: f32,
    },
    /// A pre-laid-out inline-block sub-box (its index into `atomics`).
    Atomic {
        atom: usize,
        line_height: f32,
        /// x of the atom's margin-box left, relative to the content origin.
        x: f32,
        /// margin-box width (advance on the line).
        width: f32,
    },
}

impl PlacedItem {
    fn line_height(&self) -> f32 {
        match self {
            PlacedItem::Word { line_height, .. } | PlacedItem::Atomic { line_height, .. } => {
                *line_height
            }
        }
    }
    fn right_edge(&self) -> f32 {
        match self {
            PlacedItem::Word { x, width, .. } | PlacedItem::Atomic { x, width, .. } => x + width,
        }
    }
}

/// A measurable inline item collected from the flattened inline subtree.
#[derive(Clone)]
enum CollectedItem {
    /// A word with the metadata needed to measure it and decide how many
    /// spaces precede it (0 = no gap; 1 = a collapsed space; >1 only in
    /// `pre`/`pre-wrap` where runs of spaces are preserved).
    Word {
        text: String,
        style_ref: BoxStyleRef,
        font_size: f32,
        line_height: LineHeight,
        /// Count of spaces immediately before this word (E6-M3 §2.3).
        spaces_before: u16,
        /// letter-spacing px for this run (E6-M3 §4).
        letter_spacing: f32,
        /// word-spacing px for this run (E6-M3 §4).
        word_spacing: f32,
    },
    /// A preserved hard line break (`\n` in pre/pre-wrap/pre-line, E6-M3 §2.3).
    ForcedBreak,
    /// A preserved tab (`\t` in pre/pre-wrap/break-spaces, E22-M1 tab-size).
    /// Advances the inline cursor to the next tab stop. Carries `font_size` so
    /// the `Number(n)` tab width can be resolved against the run's `'0'` advance.
    Tab {
        style_ref: BoxStyleRef,
        font_size: f32,
        line_height: LineHeight,
        letter_spacing: f32,
        word_spacing: f32,
    },
    /// A pre-laid-out inline-block; index into the side `atomics` Vec, plus its
    /// margin-box width / height.
    Atomic {
        atom: usize,
        width: f32,
        height: f32,
        space_before: bool,
    },
}

/// A marker pulled out of the word stream, to be hung in the gutter (§3.2).
struct PulledMarker {
    text: String,
    style_ref: BoxStyleRef,
    /// E53-M1: this marker is a `list-style-image` (its `text` is the image
    /// url); hang it as an `Image` fragment sized to the image, not glyphs.
    image: bool,
}

/// Threaded state for `collect_items`.
struct Collector<'a> {
    doc: &'a Document,
    styled: &'a StyledTree,
    m: &'a dyn TextMeasurer,
    images: &'a dyn ImageSource,
    cache: &'a LayoutCache,
    /// Containing block for laying out inline-block sub-boxes.
    cb: Dimensions,
    out: Vec<CollectedItem>,
    /// Pre-laid-out inline-block sub-boxes, indexed by `CollectedItem::Atomic`.
    atomics: Vec<LayoutBox>,
    pending_space: bool,
    /// A leading `Marker` child, pulled out of the flow.
    marker: Option<PulledMarker>,
    /// E88-M3: the decorated inline boxes met (see `collect_inline_box`).
    decos: Vec<BoxStyleRef>,
}

/// Flatten the inline subtree into a flat list of items in document order,
/// carrying a per-item `space_before` flag. Plain inline boxes are flattened
/// into the flow (decorated ones add edge items, `collect_inline_box`);
/// inline-blocks are laid out as atoms; a leading marker is pulled aside.
fn collect_items(c: &mut Collector, b: &LayoutBox) {
    for child in &b.children {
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
                space_before: false,
            });
            continue;
        }
        match child.kind {
            // A `LineBox` here is the artifact of a PRIOR inline pass over this
            // same box (e.g. a table cell / flex|grid item re-laid-out by its
            // container's measure → final passes). Inline layout would otherwise
            // be non-idempotent: the original `TextRun "a b"` was already split
            // into word fragments whose inter-word space lives only as the x-gap
            // between them, so naively re-collecting them would drop the space.
            // Re-flatten the stale line back into its words, recovering each
            // word's leading space from that positional gap (§4 idempotence).
            BoxKind::LineBox => collect_stale_line(c, child),
            // Pull the marker aside (only the first one matters in practice).
            BoxKind::Marker if c.marker.is_none() => {
                let text = child.text.clone().unwrap_or_default();
                // E53-M1: an image marker carries the `list-style-image` url as
                // its text (set by make_marker only when the image decoded), so
                // `text == list_style_image` uniquely flags the image case.
                let image = style_of(c.styled, child)
                    .list_style_image
                    .as_deref()
                    .is_some_and(|u| u == text);
                c.marker = Some(PulledMarker {
                    text,
                    style_ref: child.style.clone(),
                    image,
                });
            }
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
                        c.pending_space = false;
                    }
                    collect_segment(c, child, &style, ws, seg);
                }
            }
            BoxKind::InlineBlock => {
                // Lay out the inline-block's own block to get its used size.
                let mut sub = child.clone();
                layout_inline_block(&mut sub, c.cb, c.styled, c.doc, c.m, c.images, c.cache);
                let mb = sub.dimensions.margin_box();
                let atom = c.atomics.len();
                c.atomics.push(sub);
                c.out.push(CollectedItem::Atomic {
                    atom,
                    width: mb.width,
                    height: mb.height,
                    space_before: c.pending_space,
                });
                c.pending_space = false;
            }
            BoxKind::Image => {
                // Replaced element: a leaf box sized from intrinsic/attrs, placed
                // on the line like an atomic inline (§5/§6.1). No child layout.
                let id = child.style.node();
                let style = style_of(c.styled, child);
                let cbw = c.cb.content.width;
                let src = child.text.clone().unwrap_or_default();
                let intrinsic = c.images.intrinsic_size(&src);
                // box-sizing folds padding+border into a CSS width/height; the
                // HTML width/height attr fallback is always content-box (E13-M1).
                let (pb_h, pb_v) = replaced_pb(&style, cbw);
                // CSS width/height (definite) override the HTML attrs.
                let attr_w = resolve(&style.width, cbw)
                    .map(|w| content_from_specified(w, style.box_sizing, pb_h))
                    .or_else(|| attr_px(c.doc, id, "width"));
                let attr_h = match drop_percent(&style.height, child.cb_height) {
                    Length::Auto => attr_px(c.doc, id, "height"),
                    h => {
                        resolve(&h, cbw).map(|v| content_from_specified(v, style.box_sizing, pb_v))
                    }
                };
                let (w, h) = replaced_size(intrinsic, attr_w, attr_h);
                // min/max clamp each axis independently (aspect ratio NOT
                // preserved — documented). Guarded so default images are
                // unchanged (max=Auto→∞, min=Auto→0).
                let w = clamp_replaced(
                    w,
                    &style.min_width,
                    &style.max_width,
                    cbw,
                    style.box_sizing,
                    pb_h,
                );
                let h = clamp_replaced(
                    h,
                    &drop_percent(&style.min_height, child.cb_height),
                    &drop_percent(&style.max_height, child.cb_height),
                    cbw,
                    style.box_sizing,
                    pb_v,
                );

                let mut sub = child.clone();
                sub.dimensions = Dimensions::default();
                sub.dimensions.content.width = w;
                sub.dimensions.content.height = h;
                sub.dimensions.margin.left = resolve_or_zero(&style.margin_left, cbw);
                sub.dimensions.margin.right = resolve_or_zero(&style.margin_right, cbw);
                sub.dimensions.margin.top = resolve_or_zero(&style.margin_top, cbw);
                sub.dimensions.margin.bottom = resolve_or_zero(&style.margin_bottom, cbw);
                set_replaced_pb(&mut sub, &style, cbw); // E92-M3

                let mb = sub.dimensions.margin_box();
                let atom = c.atomics.len();
                c.atomics.push(sub);
                c.out.push(CollectedItem::Atomic {
                    atom,
                    width: mb.width,
                    height: mb.height,
                    space_before: c.pending_space,
                });
                c.pending_space = false;
            }
            BoxKind::Svg => {
                // Inline replaced <svg>: sized from width/height attrs, else the
                // viewBox, else the CSS replaced default (E9-M1 §3.2). No child
                // layout — the painter walks the DOM subtree.
                let id = child.style.node();
                let style = style_of(c.styled, child);
                let cbw = c.cb.content.width;
                let (iw, ih) = svg_intrinsic_size(c.doc, id);
                let (pb_h, pb_v) = replaced_pb(&style, cbw);
                // CSS width/height (definite) override the attrs, like <img>.
                let w = resolve(&style.width, cbw)
                    .map(|v| content_from_specified(v, style.box_sizing, pb_h))
                    .unwrap_or(iw);
                let h = match drop_percent(&style.height, child.cb_height) {
                    Length::Auto => ih,
                    hh => resolve(&hh, cbw)
                        .map(|v| content_from_specified(v, style.box_sizing, pb_v))
                        .unwrap_or(ih),
                };
                // min/max clamp each axis (guarded; default svgs unchanged).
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

                let mut sub = child.clone();
                sub.dimensions = Dimensions::default();
                sub.dimensions.content.width = w.max(0.0);
                sub.dimensions.content.height = h.max(0.0);
                sub.dimensions.margin.left = resolve_or_zero(&style.margin_left, cbw);
                sub.dimensions.margin.right = resolve_or_zero(&style.margin_right, cbw);
                sub.dimensions.margin.top = resolve_or_zero(&style.margin_top, cbw);
                sub.dimensions.margin.bottom = resolve_or_zero(&style.margin_bottom, cbw);
                set_replaced_pb(&mut sub, &style, cbw); // E92-M3

                let mb = sub.dimensions.margin_box();
                let atom = c.atomics.len();
                c.atomics.push(sub);
                c.out.push(CollectedItem::Atomic {
                    atom,
                    width: mb.width,
                    height: mb.height,
                    space_before: c.pending_space,
                });
                c.pending_space = false;
            }
            BoxKind::Media => {
                // <video>/<audio> (E15-M3): an atomic replaced-style box. The
                // intrinsic size is the poster's (if present), else a replaced
                // default (video 300×150, audio 300×54). CSS width/height + HTML
                // width/height attrs override, like <img>. Always produces a box
                // (the placeholder is shown — it never collapses).
                let id = child.style.node();
                let style = style_of(c.styled, child);
                let cbw = c.cb.content.width;
                let is_video = c.doc.tag_name(id) == Some("video");
                let default = if is_video {
                    (300.0, 150.0)
                } else {
                    (300.0, 54.0)
                };
                // E61-M3: a <video> with BOTH width+height attrs has an
                // intrinsic aspect-ratio; that ratio takes priority over the
                // poster/default so a CSS-sized single axis derives the other.
                // CSS `aspect-ratio` (E18) wins over the attr ratio. With only
                // one (or no) attr we keep the poster/default intrinsic.
                let attr_dims = match (attr_px(c.doc, id, "width"), attr_px(c.doc, id, "height")) {
                    (Some(w), Some(h)) if w > 0.0 && h > 0.0 => Some((w, h)),
                    _ => None,
                };
                let ratio_dims = style.aspect_ratio.map(|r| (r, 1.0)).or(attr_dims);
                let intrinsic = ratio_dims.or_else(|| {
                    child
                        .text
                        .as_deref()
                        .and_then(|poster| c.images.intrinsic_size(poster))
                });
                let intrinsic = intrinsic.or(Some(default));
                let (pb_h, pb_v) = replaced_pb(&style, cbw);
                // E61-M3: when a CSS axis is auto but the intrinsic ratio is
                // known from attrs/CSS aspect-ratio, let that axis derive from
                // the ratio instead of being pinned by the HTML attr.
                let derive = ratio_dims.is_some();
                let attr_w = match resolve(&style.width, cbw) {
                    Some(w) => Some(content_from_specified(w, style.box_sizing, pb_h)),
                    None if derive
                        && !matches!(
                            drop_percent(&style.height, child.cb_height),
                            Length::Auto
                        ) =>
                    {
                        None
                    }
                    None => attr_px(c.doc, id, "width"),
                };
                let attr_h = match drop_percent(&style.height, child.cb_height) {
                    Length::Auto if derive && attr_w.is_some() && resolve(&style.width, cbw).is_some() => {
                        None
                    }
                    Length::Auto => attr_px(c.doc, id, "height"),
                    h => {
                        resolve(&h, cbw).map(|v| content_from_specified(v, style.box_sizing, pb_v))
                    }
                };
                let (w, h) = replaced_size(intrinsic, attr_w, attr_h);
                let w = clamp_replaced(
                    w,
                    &style.min_width,
                    &style.max_width,
                    cbw,
                    style.box_sizing,
                    pb_h,
                );
                let h = clamp_replaced(
                    h,
                    &drop_percent(&style.min_height, child.cb_height),
                    &drop_percent(&style.max_height, child.cb_height),
                    cbw,
                    style.box_sizing,
                    pb_v,
                );

                let mut sub = child.clone();
                sub.dimensions = Dimensions::default();
                sub.dimensions.content.width = w.max(0.0);
                sub.dimensions.content.height = h.max(0.0);
                sub.dimensions.margin.left = resolve_or_zero(&style.margin_left, cbw);
                sub.dimensions.margin.right = resolve_or_zero(&style.margin_right, cbw);
                sub.dimensions.margin.top = resolve_or_zero(&style.margin_top, cbw);
                sub.dimensions.margin.bottom = resolve_or_zero(&style.margin_bottom, cbw);
                set_replaced_pb(&mut sub, &style, cbw); // E92-M3

                let mb = sub.dimensions.margin_box();
                let atom = c.atomics.len();
                c.atomics.push(sub);
                c.out.push(CollectedItem::Atomic {
                    atom,
                    width: mb.width,
                    height: mb.height,
                    space_before: c.pending_space,
                });
                c.pending_space = false;
            }
            // E61-M2: <iframe>/<embed>/<object> (Embed) size exactly like
            // <canvas> — a replaced box defaulting to 300×150, with width/height
            // attrs and CSS overriding. No child layout.
            BoxKind::Canvas | BoxKind::Embed => {
                // <canvas> (E20-M1): an atomic replaced-style box. The intrinsic
                // size is the width/height attrs, else the replaced default
                // 300×150. CSS width/height + HTML width/height attrs override,
                // like <img>/<video>. No child layout.
                let id = child.style.node();
                let style = style_of(c.styled, child);
                let cbw = c.cb.content.width;
                let intrinsic = Some((
                    attr_px(c.doc, id, "width").unwrap_or(300.0),
                    attr_px(c.doc, id, "height").unwrap_or(150.0),
                ));
                let (pb_h, pb_v) = replaced_pb(&style, cbw);
                let attr_w = resolve(&style.width, cbw)
                    .map(|w| content_from_specified(w, style.box_sizing, pb_h))
                    .or_else(|| attr_px(c.doc, id, "width"));
                let attr_h = match drop_percent(&style.height, child.cb_height) {
                    Length::Auto => attr_px(c.doc, id, "height"),
                    h => {
                        resolve(&h, cbw).map(|v| content_from_specified(v, style.box_sizing, pb_v))
                    }
                };
                let (w, h) = replaced_size(intrinsic, attr_w, attr_h);
                let w = clamp_replaced(
                    w,
                    &style.min_width,
                    &style.max_width,
                    cbw,
                    style.box_sizing,
                    pb_h,
                );
                let h = clamp_replaced(
                    h,
                    &drop_percent(&style.min_height, child.cb_height),
                    &drop_percent(&style.max_height, child.cb_height),
                    cbw,
                    style.box_sizing,
                    pb_v,
                );

                let mut sub = child.clone();
                sub.dimensions = Dimensions::default();
                sub.dimensions.content.width = w.max(0.0);
                sub.dimensions.content.height = h.max(0.0);
                sub.dimensions.margin.left = resolve_or_zero(&style.margin_left, cbw);
                sub.dimensions.margin.right = resolve_or_zero(&style.margin_right, cbw);
                sub.dimensions.margin.top = resolve_or_zero(&style.margin_top, cbw);
                sub.dimensions.margin.bottom = resolve_or_zero(&style.margin_bottom, cbw);
                set_replaced_pb(&mut sub, &style, cbw); // E92-M3

                let mb = sub.dimensions.margin_box();
                let atom = c.atomics.len();
                c.atomics.push(sub);
                c.out.push(CollectedItem::Atomic {
                    atom,
                    width: mb.width,
                    height: mb.height,
                    space_before: c.pending_space,
                });
                c.pending_space = false;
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
                let ch = c.m.measure("0", &q).max(1.0);
                let line_h = style.font_size * 1.2;
                let (content_w, content_h) = match crate::form::form_control_kind(c.doc, id) {
                    Some(crate::form::FormControl::TextInput { .. }) => {
                        let cols = attr_count(c.doc, id, "size")
                            .filter(|&n| n >= 1)
                            .unwrap_or(20);
                        (cols as f32 * ch, line_h)
                    }
                    Some(crate::form::FormControl::TextArea) => {
                        let cols = attr_count(c.doc, id, "cols").unwrap_or(20);
                        let rows = attr_count(c.doc, id, "rows").unwrap_or(2);
                        (cols as f32 * ch, rows as f32 * line_h)
                    }
                    Some(crate::form::FormControl::Button) => {
                        let label = crate::form::control_label(c.doc, id);
                        (c.m.measure(&label, &q), line_h)
                    }
                    // E14-M2: checkbox/radio are a fixed 13×13 (size/value ignored;
                    // CSS width/height still overrides via the common path below).
                    Some(crate::form::FormControl::Checkbox { .. })
                    | Some(crate::form::FormControl::Radio { .. }) => (13.0, 13.0),
                    // E14-M2: select fits its selected option's text + a dropdown
                    // arrow (font-size wide) + a `ch` gap between them. E72-M1: a
                    // listbox (`size`>1 / `multiple`) is `rows` lines tall; the
                    // closed single-line dropdown keeps its `line_h` height.
                    Some(crate::form::FormControl::Select) => {
                        let text = crate::form::selected_option_text(c.doc, id);
                        let text_w = c.m.measure(&text, &q);
                        let arrow_w = style.font_size;
                        match crate::form::select_listbox_rows(c.doc, id) {
                            Some(rows) => {
                                let row_h = used_line_height(style.font_size, style.line_height);
                                (text_w + arrow_w + ch, rows as f32 * row_h)
                            }
                            None => (text_w + arrow_w + ch, line_h),
                        }
                    }
                    // E14-M3: color swatch / range slider (CSS width/height still
                    // overrides via the common path below).
                    Some(crate::form::FormControl::Color) => (style.font_size * 2.0, 13.0),
                    Some(crate::form::FormControl::Range) => (style.font_size * 12.0, 13.0),
                    // E39-M1: <progress>/<meter> default to the UA ~160×16 bar
                    // (CSS width/height still overrides via the common path below).
                    Some(crate::form::FormControl::Progress { .. })
                    | Some(crate::form::FormControl::Meter { .. }) => (160.0, 16.0),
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
                            btn_w + ch + label_w,
                            line_h + crate::form::FILE_BUTTON_PAD_V * 2.0,
                        )
                    }
                    None => (0.0, 0.0),
                };

                // CSS width/height (definite) override the intrinsic size like
                // <img>; box-sizing folds padding+border into a CSS dimension.
                let (pb_h, pb_v) = replaced_pb(&style, cbw);
                let w = resolve(&style.width, cbw)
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

                let mb = sub.dimensions.margin_box();
                let atom = c.atomics.len();
                c.atomics.push(sub);
                c.out.push(CollectedItem::Atomic {
                    atom,
                    width: mb.width,
                    height: mb.height,
                    space_before: c.pending_space,
                });
                c.pending_space = false;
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
// shortcut: as between any two items, a line may break between an edge and its
// word, and a line holding an edge is not bidi-reordered or justified; glue
// edges to their words once the breaker has no-break items.
fn collect_inline_box(c: &mut Collector, ib: &LayoutBox) {
    let style = style_of(c.styled, ib);
    let cbw = c.cb.content.width;
    let px = |l: &Length| resolve_or_zero(l, cbw);
    let mut left = px(&style.margin_left) + style.border_left_width + px(&style.padding_left);
    let mut right = px(&style.margin_right) + style.border_right_width + px(&style.padding_right);
    // E90-M3: a part split around a block keeps only its outer edges.
    if ib.split_edges.0 {
        left = 0.0;
    }
    if ib.split_edges.1 {
        right = 0.0;
    }
    let visible = style.background_color.a != 0
        || !style.background_layers.is_empty()
        || style.border_top_width > 0.0
        || style.border_bottom_width > 0.0;
    // shortcut: horizontal writing modes only; add vertical when a page needs it.
    if style.writing_mode.is_vertical() || !(visible || left != 0.0 || right != 0.0) {
        collect_items(c, ib);
        return;
    }
    // A fragment from a prior pass over this box (`collect_stale_line`) has
    // geometry and only its own line's edges; a fresh inline box has none.
    let stale = ib.dimensions != Dimensions::default();
    if stale {
        let d = ib.dimensions;
        left = d.margin.left + d.border.left + d.padding.left;
        right = d.margin.right + d.border.right + d.padding.right;
    }
    if !c.decos.contains(&ib.style) {
        c.decos.push(ib.style.clone());
    }
    // The edge placeholder is an `InlineBox` leaf; margin.left marks a start.
    let edge = |c: &mut Collector, w: f32, start: bool| {
        if w == 0.0 {
            return;
        }
        let mut e = LayoutBox::new(BoxKind::InlineBox, ib.style.clone());
        if start {
            e.dimensions.margin.left = w;
        } else {
            e.dimensions.margin.right = w;
        }
        c.atomics.push(e);
        c.out.push(CollectedItem::Atomic {
            atom: c.atomics.len() - 1,
            width: w,
            height: 0.0,
            space_before: false,
        });
    };
    let at = c.out.len();
    let line_start = matches!(c.out.last(), None | Some(CollectedItem::ForcedBreak));
    edge(c, left, true);
    if stale {
        collect_stale_line(c, ib);
    } else {
        collect_items(c, ib);
    }
    // A collapsible space after a start edge at a line start is removed too.
    if line_start && left != 0.0 && style.white_space.collapses() {
        if let Some(CollectedItem::Word { spaces_before, .. }) = c.out.get_mut(at + 1) {
            *spaces_before = 0;
        }
    }
    edge(c, right, false);
}

/// E95-M5: the decorating boxes drawing on a run styled by `r`, outermost
/// first, matching `ComputedStyle::decoration_boxes`: its nearest elements (the
/// run's own or ancestors) with their own `text-decoration-line`.
// shortcut: a `::before` / `::after` run is matched through its originating
// element; give generated boxes their own entry when one is decorated itself.
fn decorating_boxes(r: &BoxStyleRef, styled: &StyledTree, doc: &Document) -> Vec<NodeId> {
    let mut n = styled
        .get(r.node())
        .map_or(0, |s| s.decoration_boxes().as_slice().len());
    let mut out = Vec::new();
    let mut node = Some(r.node());
    while let (true, Some(id)) = (n > 0, node) {
        if styled
            .get(id)
            .is_some_and(|s| !s.text_decoration_line.is_none())
        {
            out.push(id);
            n -= 1;
        }
        node = doc.parent(id);
    }
    out.reverse();
    out
}

/// E95-M5: the space after `d`'s last word is inside `d`: its last non-empty
/// text ends in white space (a collapsed run keeps its first space, so it is
/// `d`'s even when more follows outside).
fn ends_in_space(doc: &Document, d: NodeId) -> bool {
    let mut cur = doc.last_child(d);
    while let Some(id) = cur {
        if let NodeKind::Text(t) = doc.kind(id) {
            if let Some(ch) = t.chars().next_back() {
                return ch.is_ascii_whitespace();
            }
        }
        // Mirrored pre-order: text leaves come in reverse document order.
        cur = doc.last_child(id);
        let mut n = id;
        while cur.is_none() {
            cur = doc.prev_sibling(n);
            if cur.is_none() {
                let Some(p) = doc.parent(n).filter(|&p| p != d) else {
                    return false;
                };
                n = p;
            }
        }
    }
    false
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
    deco_ys: Option<&[Option<f32>]>,
    styled: &StyledTree,
    m: &dyn TextMeasurer,
    cbw: f32,
) -> Vec<LayoutBox> {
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
        run.retain(|(k, ch)| {
            let own_edge = ch.len() == depth + 1 && k.kind == BoxKind::InlineBox;
            if own_edge {
                let mb = k.dimensions.margin_box();
                if k.dimensions.margin.left != 0.0 {
                    start = Some(mb.x + mb.width);
                } else {
                    end = Some(mb.x);
                }
            }
            !own_edge
        });
        let inner = nest_inline_decos(run, depth + 1, decos, line_y, deco_ys, styled, m, cbw);
        let extent = inner
            .iter()
            .map(|k| k.dimensions.margin_box())
            .fold(None, |acc, r| {
                let (lo, hi) = acc.unwrap_or((r.x, r.x + r.width));
                Some((lo.min(r.x), hi.max(r.x + r.width)))
            });
        // An empty box still paints between its two edges.
        let Some((lo, hi)) = extent.or(start.zip(end)) else {
            continue;
        };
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
        let frag_y = deco_ys
            .and_then(|ys| ys.get(s).copied().flatten())
            .map(|dy| line_y + dy)
            .unwrap_or(line_y);
        let d = &mut f.dimensions;
        d.content = Rect {
            x: lo,
            y: frag_y,
            width: hi - lo,
            height: lm.ascent + lm.descent,
        };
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
        out.push(f);
    }
    out
}

/// Re-flatten a stale `LineBox` (produced by a previous inline pass over this
/// box) back into the item stream so that re-running inline layout is
/// idempotent. Each fragment becomes a fresh `CollectedItem`; the inter-word
/// space that the prior pass encoded only as the x-gap between two fragments is
/// recovered as a `spaces_before` of 1 whenever a positive gap is present.
///
/// `pending_space` from a preceding sibling carries onto the first fragment.
/// Within the line, the gap is measured against the previous fragment's right
/// edge (after the first fragment, spacing is intrinsic to the gap, so the
/// running `pending_space` is reset and recomputed per fragment).
fn collect_stale_line(c: &mut Collector, line: &LayoutBox) {
    c.pending_space |= line.after_space;
    let mut prev_right: Option<f32> = None;
    for frag in &line.children {
        // E91-M3: an out-of-flow box is no gap and no edge for the next word.
        if frag.oof_on_line {
            collect_items(c, &one_child(frag));
            continue;
        }
        // Leading gap: from a preceding sibling (pending_space) for the first
        // fragment, else from the positional gap to the previous fragment.
        let has_gap = match prev_right {
            None => c.pending_space,
            // E88-M3: an inline box fragment's own edges are not a gap.
            Some(r) if frag.kind == BoxKind::InlineBox => frag.dimensions.margin_box().x - r > 0.01,
            Some(r) => frag.dimensions.content.x - r > 0.01,
        };
        c.pending_space = has_gap;
        match frag.kind {
            BoxKind::TextRun => {
                let style = style_of(c.styled, frag);
                let text = frag.text.clone().unwrap_or_default();
                let ws = style.white_space;
                let segments: Vec<&str> = text.split('\n').collect();
                for (i, seg) in segments.iter().enumerate() {
                    if i > 0 {
                        c.out.push(CollectedItem::ForcedBreak);
                        c.pending_space = false;
                    }
                    collect_segment(c, frag, &style, ws, seg);
                }
            }
            // Atomics / markers nested in a stale line re-collect via the normal
            // path (a one-element borrow keeps the existing handling).
            _ => collect_items(c, &one_child(frag)),
        }
        let mb = frag.dimensions.margin_box();
        prev_right = Some(mb.x + mb.width);
    }
}

/// Wrap a single box so it can be fed back through `collect_items` (which
/// iterates `b.children`). Avoids duplicating the atomic/inline-block handling.
fn one_child(child: &LayoutBox) -> LayoutBox {
    let mut holder = LayoutBox::new(BoxKind::InlineBox, child.style.clone());
    holder.children.push(child.clone());
    holder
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
    let mk_word = |c: &mut Collector, text: String, mut spaces: u16| {
        for unit in cjk_units(text, style.word_break) {
            c.out.push(CollectedItem::Word {
                text: unit,
                style_ref: child.style.clone(),
                font_size: style.font_size,
                line_height: style.line_height,
                spaces_before: spaces,
                letter_spacing: style.letter_spacing,
                word_spacing: style.word_spacing,
            });
            spaces = 0;
        }
    };

    if ws.collapses() {
        // Collapsing: a leading space sets a pending collapsed space, except at
        // the start of a line (nothing collected yet, or right after a forced
        // break), where a collapsible space is removed.
        let line_start =
            |c: &Collector| matches!(c.out.last(), None | Some(CollectedItem::ForcedBreak));
        if seg.starts_with(' ') && !line_start(c) {
            c.pending_space = true;
        }
        for word in seg.split(' ') {
            if word.is_empty() {
                continue;
            }
            let spaces = if c.pending_space { 1 } else { 0 };
            mk_word(c, word.to_string(), spaces);
            c.pending_space = true;
        }
        c.pending_space = seg.ends_with(' ') && !line_start(c);
    } else {
        // Preserving (pre / pre-wrap): keep every space; count leading spaces as
        // the gap before the next word; a trailing all-space segment produces a
        // word with empty text carrying the spaces (keeps the run visible).
        let pending = if c.pending_space { 1u16 } else { 0 };
        c.pending_space = false;
        let mut spaces: u16 = pending;
        let mut buf = String::new();
        let mut emitted = false;
        for ch in seg.chars() {
            if ch == ' ' {
                if !buf.is_empty() {
                    mk_word(c, std::mem::take(&mut buf), spaces);
                    emitted = true;
                    spaces = 0;
                }
                spaces = spaces.saturating_add(1);
            } else if ch == '\t' {
                // Flush any pending word + spaces, then emit a tab stop. The tab
                // advance is resolved against the cursor in the greedy loop.
                if !buf.is_empty() {
                    mk_word(c, std::mem::take(&mut buf), spaces);
                    spaces = 0;
                } else if spaces > 0 {
                    mk_word(c, String::new(), spaces);
                    spaces = 0;
                }
                c.out.push(CollectedItem::Tab {
                    style_ref: child.style.clone(),
                    font_size: style.font_size,
                    line_height: style.line_height,
                    letter_spacing: style.letter_spacing,
                    word_spacing: style.word_spacing,
                });
                emitted = true;
            } else {
                buf.push(ch);
            }
        }
        if !buf.is_empty() {
            mk_word(c, buf, spaces);
        } else if spaces > 0 && !emitted {
            // segment of only spaces (e.g. leading spaces before a \n): keep
            // them as an empty-text word so their advance shows.
            mk_word(c, String::new(), spaces);
        } else if spaces > 0 {
            // trailing spaces after the last word: attach to a final empty word.
            mk_word(c, String::new(), spaces);
        }
    }
}

/// E88-M2: split `word` at its CJK break opportunities. Only `word-break:
/// normal` splits: `keep-all` keeps CJK runs whole (breaks at spaces only) and
/// `break-all` is split char by char by the breaker. Non-CJK words stay whole.
// shortcut: `text-align: justify` stretches only spaces, not the gaps between
// these units; add inter-character gaps (kept out of `collect_stale_line`'s
// space recovery) when justified CJK text is needed.
fn cjk_units(word: String, word_break: WordBreak) -> Vec<String> {
    if !matches!(word_break, WordBreak::Normal | WordBreak::BreakWord) || !word.chars().any(is_cjk) {
        return vec![word];
    }
    let mut units = Vec::new();
    let mut start = 0;
    let mut prev: Option<char> = None;
    for (i, ch) in word.char_indices() {
        if prev.is_some_and(|p| cjk_break(p, ch)) {
            units.push(word[start..i].to_string());
            start = i;
        }
        prev = Some(ch);
    }
    units.push(word[start..].to_string());
    units
}

/// E88-M2: a line may break between `p` and `c` — two CJK characters, or a CJK
/// character next to a letter / digit (UAX #14 ID) — unless kinsoku forbids
/// it. Other punctuation next to CJK text glues to it.
fn cjk_break(p: char, c: char) -> bool {
    (is_cjk(p) || is_cjk(c))
        && (is_cjk(p) || p.is_alphanumeric())
        && (is_cjk(c) || c.is_alphanumeric())
        && !cjk_no_break_before(c)
        && !cjk_no_break_after(p)
}

/// E88-M2: ideographs, kana, Hangul syllables, CJK symbols and fullwidth forms.
/// Conjoining Hangul jamo (U+1100…) are left out so they stay with their syllable.
fn is_cjk(c: char) -> bool {
    matches!(
        c,
        // radicals, CJK symbols & punctuation, kana, bopomofo, compatibility
        // jamo, enclosed / compatibility CJK, Ext A, unified ideographs
        '\u{2E80}'..='\u{9FFF}'
            | '\u{AC00}'..='\u{D7A3}' // Hangul syllables
            | '\u{F900}'..='\u{FAFF}' // compatibility ideographs
            | '\u{FE30}'..='\u{FE4F}' // compatibility forms
            | '\u{FF00}'..='\u{FFEF}' // halfwidth and fullwidth forms
            | '\u{20000}'..='\u{3FFFF}' // ideograph extensions B…
    )
}

/// E88-M2 kinsoku: never starts a line — closing punctuation, small kana, the
/// prolonged sound mark, iteration marks, voiced sound marks.
// shortcut: a hand-picked subset of UAX #14 CL/CP/IS/EX/NS/CJ (halfwidth forms
// left out); use the full class table if `line-break: strict/loose` is needed.
fn cjk_no_break_before(c: char) -> bool {
    matches!(
        c,
        '、' | '。' | '，' | '．' | '：' | '；' | '！' | '？'
            | '」' | '』' | '）' | '〕' | '］' | '｝' | '】' | '》' | '〉' | '〗' | '〙'
            | 'ー' | '々' | '〻' | 'ゝ' | 'ゞ' | 'ヽ' | 'ヾ' | '・' | '\u{3099}'..='\u{309C}'
            | 'ぁ' | 'ぃ' | 'ぅ' | 'ぇ' | 'ぉ' | 'っ' | 'ゃ' | 'ゅ' | 'ょ' | 'ゎ' | 'ゕ' | 'ゖ'
            | 'ァ' | 'ィ' | 'ゥ' | 'ェ' | 'ォ' | 'ッ' | 'ャ' | 'ュ' | 'ョ' | 'ヮ' | 'ヵ' | 'ヶ'
            | '\u{31F0}'..='\u{31FF}' // small katakana extensions
    )
}

/// E88-M2 kinsoku: never ends a line — opening punctuation (UAX #14 OP subset).
fn cjk_no_break_after(c: char) -> bool {
    matches!(
        c,
        '「' | '『' | '（' | '〔' | '［' | '｛' | '【' | '《' | '〈' | '〖' | '〘'
    )
}

/// The `<svg>` intrinsic content size (E9-M1 §3.2): `width`/`height` attrs
/// (px/unitless) win; a missing dimension is derived from the `viewBox` aspect
/// ratio; with neither, the CSS replaced-element default 300×150 applies.
fn svg_intrinsic_size(doc: &Document, id: NodeId) -> (f32, f32) {
    let w = attr_px(doc, id, "width");
    let h = attr_px(doc, id, "height");
    let vb = crate::boxtree::parse_view_box(doc.get_attribute(id, "viewBox"));
    match (w, h) {
        (Some(w), Some(h)) => (w, h),
        (Some(w), None) => (w, vb.map(|v| w * v.h / v.w).unwrap_or(150.0)),
        (None, Some(h)) => (vb.map(|v| h * v.w / v.h).unwrap_or(300.0), h),
        (None, None) => vb.map(|v| (v.w, v.h)).unwrap_or((300.0, 150.0)),
    }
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

/// Resolve an `<img>`'s used content size (CSS replaced-element sizing, M4
/// subset, §5). `intrinsic` is the decoded `(w,h)` or `None` for a broken image.
/// `attr_w`/`attr_h` are the resolved width/height (CSS or HTML attr), each in px.
fn replaced_size(
    intrinsic: Option<(f32, f32)>,
    attr_w: Option<f32>,
    attr_h: Option<f32>,
) -> (f32, f32) {
    match (attr_w, attr_h, intrinsic) {
        // both given → use them verbatim
        (Some(w), Some(h), _) => (w.max(0.0), h.max(0.0)),
        // one given + usable intrinsic → scale preserving aspect ratio
        (Some(w), None, Some((iw, ih))) if iw > 0.0 => (w.max(0.0), (w * ih / iw).max(0.0)),
        (None, Some(h), Some((iw, ih))) if ih > 0.0 => ((h * iw / ih).max(0.0), h.max(0.0)),
        // one given, no usable intrinsic → square placeholder
        (Some(w), None, _) => (w.max(0.0), w.max(0.0)),
        (None, Some(h), _) => (h.max(0.0), h.max(0.0)),
        // neither given + decoded → intrinsic size
        (None, None, Some((iw, ih))) => (iw, ih),
        // neither given + broken → zero box (collapses)
        (None, None, None) => (0.0, 0.0),
    }
}

/// Horizontal + vertical padding+border of a replaced element, used as the `pb`
/// for box-sizing / min-max clamping on each axis (E13-M1).
fn replaced_pb(s: &starfish_style::ComputedStyle, cbw: f32) -> (f32, f32) {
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
fn drop_percent(l: &Length, cbh: Option<f32>) -> Length {
    match (l, cbh) {
        (Length::Percent(p), Some(h)) => Length::Px(p / 100.0 * h),
        (Length::Percent(_), None) => Length::Auto,
        _ => l.clone(),
    }
}

/// E64-M2: resolve a word's `unicode-bidi: isolate` membership. Returns
/// `Some(direction)` (the isolate element's own resolved `direction`, inherited
/// onto the word's style) when the word's own style is `Isolate`, else `None`.
fn isolate_dir_of(
    item: &PlacedItem,
    styled: &StyledTree,
    container_style: &starfish_style::ComputedStyle,
) -> Option<Direction> {
    let PlacedItem::Word { style_ref, .. } = item else {
        return None;
    };
    let style = match style_ref {
        BoxStyleRef::Node(id) | BoxStyleRef::Anonymous(id) => styled.get(*id),
        BoxStyleRef::Generated { origin, side } => styled.pseudo_style(*origin, side.clone()),
    };
    let style = style.unwrap_or(container_style);
    (style.unicode_bidi == UnicodeBidi::Isolate).then_some(style.direction)
}

/// E64-M2 isolate path: build the parent paragraph treating each maximal
/// contiguous isolate run as ONE neutral U+FFFC object, reorder the parent, then
/// order each isolate run internally by its own direction and splice the visual
/// word indices back. `word_idx[k]` is the index into `line` of the k-th word;
/// `word_iso[k]` is its isolate direction (or `None`). Returns the relaid line.
fn reorder_line_isolate(
    line: Vec<PlacedItem>,
    l_start: f32,
    base: Level,
    word_idx: &[usize],
    word_iso: &[Option<Direction>],
) -> Vec<PlacedItem> {
    // Group consecutive words: each group is either a single non-isolate word or
    // a run of isolate words sharing a direction. `groups[g]` = the word indices
    // (positions in `word_idx`) it contains; `group_dir[g]` = Some(dir) if isolate.
    let mut groups: Vec<Vec<usize>> = Vec::new();
    let mut group_dir: Vec<Option<Direction>> = Vec::new();
    for k in 0..word_idx.len() {
        match word_iso[k] {
            None => {
                groups.push(vec![k]);
                group_dir.push(None);
            }
            Some(d) => {
                if let Some(last) = group_dir.last() {
                    if *last == Some(d) {
                        groups.last_mut().unwrap().push(k);
                        continue;
                    }
                }
                groups.push(vec![k]);
                group_dir.push(Some(d));
            }
        }
    }

    // Parent logical string: one group = one token. Non-isolate → the word text;
    // isolate group → a single U+FFFC (treated as a neutral object by the parent).
    let mut logical = String::new();
    let mut ranges: Vec<(usize, usize)> = Vec::new(); // (char_start, char_len) per group token
    let mut char_pos = 0usize;
    for (g, words) in groups.iter().enumerate() {
        if g > 0 {
            logical.push(' ');
            char_pos += 1;
        }
        let start = char_pos;
        if group_dir[g].is_some() {
            logical.push('\u{FFFC}');
            char_pos += 1;
        } else {
            if let PlacedItem::Word { text, .. } = &line[word_idx[words[0]]] {
                let len = text.chars().count();
                logical.push_str(text);
                char_pos += len;
            }
        }
        ranges.push((start, char_pos - start));
    }

    let info = BidiInfo::new(&logical, Some(base));
    let para = &info.paragraphs[0];
    let (levels, runs) = info.visual_runs(para, para.range.clone());
    let char_starts = byte_to_char_index(&logical);

    // Visual order of GROUP tokens.
    let mut group_order: Vec<usize> = Vec::with_capacity(groups.len());
    for run in &runs {
        let run_rtl = levels[run.start].is_rtl();
        let run_cs = char_starts[run.start];
        let run_ce = char_starts[run.end];
        let mut in_run: Vec<usize> = Vec::new();
        for (gi, &(cs, len)) in ranges.iter().enumerate() {
            if cs >= run_cs && cs + len <= run_ce {
                in_run.push(gi);
            }
        }
        if run_rtl {
            in_run.reverse();
        }
        group_order.extend(in_run);
    }
    if group_order.len() != groups.len() {
        return line;
    }

    // Expand each group into its visual word order: non-isolate emits its word;
    // an isolate group reorders its own words by a sub-BidiInfo at its direction.
    let mut visual_words: Vec<usize> = Vec::with_capacity(word_idx.len());
    for &g in &group_order {
        match group_dir[g] {
            None => visual_words.push(word_idx[groups[g][0]]),
            Some(d) => {
                let inner = order_isolate_group(&line, word_idx, &groups[g], d);
                visual_words.extend(inner);
            }
        }
    }
    if visual_words.len() != word_idx.len() {
        return line;
    }

    relay_in_order(line, &visual_words, l_start)
}

/// E64-M2: order one isolate group's words by its own `direction`, returning
/// indices into `line` in visual L→R order.
fn order_isolate_group(
    line: &[PlacedItem],
    word_idx: &[usize],
    group: &[usize],
    dir: Direction,
) -> Vec<usize> {
    let base = if dir == Direction::Rtl {
        Level::rtl()
    } else {
        Level::ltr()
    };
    let mut logical = String::new();
    let mut ranges: Vec<(usize, usize)> = Vec::new();
    let mut char_pos = 0usize;
    for (j, &k) in group.iter().enumerate() {
        if j > 0 {
            logical.push(' ');
            char_pos += 1;
        }
        let start = char_pos;
        if let PlacedItem::Word { text, .. } = &line[word_idx[k]] {
            let len = text.chars().count();
            logical.push_str(text);
            char_pos += len;
        }
        ranges.push((start, char_pos - start));
    }
    let info = BidiInfo::new(&logical, Some(base));
    let para = &info.paragraphs[0];
    let (levels, runs) = info.visual_runs(para, para.range.clone());
    let char_starts = byte_to_char_index(&logical);
    let mut order: Vec<usize> = Vec::with_capacity(group.len());
    for run in &runs {
        let run_rtl = levels[run.start].is_rtl();
        let run_cs = char_starts[run.start];
        let run_ce = char_starts[run.end];
        let mut in_run: Vec<usize> = Vec::new();
        for (gi, &(cs, len)) in ranges.iter().enumerate() {
            if cs >= run_cs && cs + len <= run_ce {
                in_run.push(gi);
            }
        }
        if run_rtl {
            in_run.reverse();
        }
        order.extend(in_run);
    }
    if order.len() != group.len() {
        // Fallback: logical order.
        return group.iter().map(|&k| word_idx[k]).collect();
    }
    order.into_iter().map(|gi| word_idx[group[gi]]).collect()
}

/// Build a byte→char index map for `s`: `idx[b]` is the char count before byte
/// `b`. Length is `s.len()+1`.
fn byte_to_char_index(s: &str) -> Vec<usize> {
    let mut v = Vec::with_capacity(s.len() + 1);
    for (ci, (bi, _)) in s.char_indices().enumerate() {
        while v.len() <= bi {
            v.push(ci);
        }
    }
    while v.len() <= s.len() {
        v.push(s.chars().count());
    }
    v
}

/// Reorder one line's items into visual left-to-right order per the bidi
/// algorithm (E6-M3 §5). Returns the items with recomputed visual `x`.
///
/// Pragmatic subset: only `PlacedItem::Word`s reorder; if the line contains any
/// atomic inline it keeps its logical order (atoms are neutral, §7) but an RTL
/// base still right-aligns via text-align. Pure-LTR lines (LTR base, no strong
/// RTL char) are returned unchanged (fast path → byte-identical to pre-M3).
fn reorder_line(
    line: Vec<PlacedItem>,
    l_start: f32,
    dir: Direction,
    bidi_override: bool,
    styled: &StyledTree,
    container_style: &starfish_style::ComputedStyle,
) -> Vec<PlacedItem> {
    // Atomics present → don't attempt word reordering (subset). LTR base keeps
    // logical order; RTL base relies on text-align for the right edge.
    if line.iter().any(|i| matches!(i, PlacedItem::Atomic { .. })) {
        return line;
    }

    let base = if dir == Direction::Rtl {
        Level::rtl()
    } else {
        Level::ltr()
    };

    // bidi-override: force the whole line to the base direction (§5.3). For an
    // RTL base that means reverse the whole visual order; LTR base = unchanged.
    if bidi_override {
        if dir == Direction::Rtl {
            return relay_visual(line, l_start, true);
        }
        return line;
    }

    // E64-M2 `unicode-bidi: isolate` (e.g. `<bdi>`): a maximal contiguous run of
    // words whose own style is `Isolate` is treated by the surrounding paragraph
    // as a single neutral object (a U+FFFC placeholder), so the parent bidi does
    // NOT reorder across the boundary; the isolated run is then ordered
    // internally by its OWN direction and spliced back. Subset: two adjacent
    // isolate elements with the same direction merge into one group, and the
    // group's direction is taken from the first isolated word's resolved
    // `direction` (inherited from the isolate element). Only activates when at
    // least one isolate word is present, so non-isolate lines stay byte-identical.
    let word_idx: Vec<usize> = line
        .iter()
        .enumerate()
        .filter_map(|(i, it)| matches!(it, PlacedItem::Word { .. }).then_some(i))
        .collect();
    let word_iso: Vec<Option<Direction>> = word_idx
        .iter()
        .map(|&i| isolate_dir_of(&line[i], styled, container_style))
        .collect();
    if word_iso.iter().any(Option::is_some) {
        return reorder_line_isolate(line, l_start, base, &word_idx, &word_iso);
    }

    // Build the logical string + per-word char ranges (words joined by a single
    // separator space, matching the inter-word gap model).
    let mut logical = String::new();
    let mut ranges: Vec<(usize, usize)> = Vec::new(); // (char_start, char_len) per word
    let mut char_pos = 0usize;
    for (i, item) in line.iter().enumerate() {
        if let PlacedItem::Word { text, .. } = item {
            if i > 0 {
                logical.push(' ');
                char_pos += 1;
            }
            let len = text.chars().count();
            ranges.push((char_pos, len));
            logical.push_str(text);
            char_pos += len;
        }
    }

    // E96-M6: no char below U+0590 is strong RTL / AN or an explicit embedding,
    // so an LTR line of them has no odd level: skip the bidi analysis.
    if dir == Direction::Ltr && logical.chars().all(|c| c < '\u{590}') {
        return line;
    }
    // E107-M2: a blank line (preserved line break or an empty word under
    // `pre*`) has no text, so bidi finds no paragraph and nothing reorders.
    if logical.is_empty() {
        return line;
    }
    let info = BidiInfo::new(&logical, Some(base));
    if !info.has_rtl() && dir == Direction::Ltr {
        // Pure-LTR fast path: nothing reorders.
        return line;
    }
    let para = &info.paragraphs[0];
    let (levels, runs) = info.visual_runs(para, para.range.clone());

    // Map each visual run (byte range) to the words it covers, in visual order.
    // Build a byte→char index for the logical string.
    let char_starts: Vec<usize> = {
        let mut v = Vec::with_capacity(logical.len() + 1);
        for (ci, (bi, _)) in logical.char_indices().enumerate() {
            while v.len() <= bi {
                v.push(ci);
            }
        }
        while v.len() <= logical.len() {
            v.push(logical.chars().count());
        }
        v
    };

    // Reconstruct: walk visual runs L→R, gather covered words (reverse word order
    // within an RTL run), append to the visual order. The word TEXT stays in
    // LOGICAL order — shaping (measure + paint) infers RTL from the chars and
    // emits glyphs in visual order itself (E10-M2), so no char pre-reversal here.
    let words: Vec<PlacedItem> = line;
    // index words by their logical position for O(1) take.
    let mut visual_indices: Vec<usize> = Vec::with_capacity(words.len());
    for run in &runs {
        let run_rtl = levels[run.start].is_rtl();
        let run_cs = char_starts[run.start];
        let run_ce = char_starts[run.end];
        // words whose char range lies within [run_cs, run_ce).
        let mut in_run: Vec<usize> = Vec::new();
        for (wi, &(cs, len)) in ranges.iter().enumerate() {
            if cs >= run_cs && cs + len <= run_ce {
                in_run.push(wi);
            }
        }
        if run_rtl {
            in_run.reverse();
        }
        visual_indices.extend(in_run);
    }
    // Any words not captured by a run (shouldn't happen) keep logical order.
    if visual_indices.len() != ranges.len() {
        return words;
    }

    // Re-place the words at their visual order positions, advancing L→R from the
    // line start. The first visual word gets no leading space.
    relay_in_order(words, &visual_indices, l_start)
}

/// Lay the given words out L→R in `order` (indices into `words`), starting at
/// `l_start`, advancing by each word's width plus the inter-word gap. The very
/// first visual word drops its leading space (line edge).
///
/// The inter-word gap belongs to the LOGICAL boundary between two words, not to
/// whichever word lands in a given visual slot. `spaces_before`/`space_w` are
/// recorded against the word that logically *follows* the space. So for two
/// visually-adjacent words the gap between them is taken from the logically
/// *later* of the pair (the one that owns that boundary's space). For an LTR run
/// this is just each word's own `spaces_before` (unchanged); for a reversed RTL
/// run it keeps the space on the correct boundary instead of dropping it.
fn relay_in_order(words: Vec<PlacedItem>, order: &[usize], l_start: f32) -> Vec<PlacedItem> {
    // Per logical-word space metadata, captured before draining the slots so the
    // gap for a boundary can be read from the logically-later neighbour.
    let space_info: Vec<(u16, f32)> = words
        .iter()
        .map(|it| match it {
            PlacedItem::Word {
                spaces_before,
                space_w,
                ..
            } => (*spaces_before, *space_w),
            _ => (0, 0.0),
        })
        .collect();
    let mut slots: Vec<Option<PlacedItem>> = words.into_iter().map(Some).collect();
    let mut out: Vec<PlacedItem> = Vec::with_capacity(order.len());
    let mut cursor = l_start;
    for (pos, &wi) in order.iter().enumerate() {
        let Some(item) = slots[wi].take() else {
            continue;
        };
        if let PlacedItem::Word {
            text,
            style_ref,
            line_height,
            width,
            spaces_before,
            space_w,
            ..
        } = item
        {
            let gap = if pos == 0 {
                0.0
            } else {
                // Gap between this word and the previous visual word lives on the
                // boundary owned by the logically-later of the two.
                let prev = order[pos - 1];
                let (sb, sw) = space_info[wi.max(prev)];
                sw * sb as f32
            };
            let x = cursor + gap;
            cursor = x + width;
            out.push(PlacedItem::Word {
                text,
                style_ref,
                line_height,
                x,
                width,
                spaces_before,
                space_w,
            });
        }
    }
    out
}

/// bidi-override relayout: optionally reverse the run/word order, then lay out
/// L→R (used for the whole-line forced override, §5.3). Word TEXT stays LOGICAL;
/// shaping infers direction and emits glyphs in visual order (E10-M2).
fn relay_visual(line: Vec<PlacedItem>, l_start: f32, reverse_order: bool) -> Vec<PlacedItem> {
    let order: Vec<usize> = if reverse_order {
        (0..line.len()).rev().collect()
    } else {
        (0..line.len()).collect()
    };
    relay_in_order(line, &order, l_start)
}

/// E22-M2 justify: distribute `slack` px evenly across the line's inter-word
/// gaps. A gap is a `Word` (not the first item) that has at least one preceding
/// space (`spaces_before > 0`) with a positive per-space width. The accumulated
/// shift is added to that word and every item after it (in visual order), so the
/// last fragment's right edge reaches the line's available extent.
fn justify_line(line: &mut [PlacedItem], slack: f32) {
    if slack <= 0.0 {
        return;
    }
    let gap_count = line
        .iter()
        .enumerate()
        .filter(|(i, item)| {
            *i > 0
                && matches!(
                    item,
                    PlacedItem::Word {
                        spaces_before,
                        space_w,
                        ..
                    } if *spaces_before > 0 && *space_w > 0.0
                )
        })
        .count();
    if gap_count == 0 {
        return;
    }
    let extra = slack / gap_count as f32;
    let mut cum = 0.0f32;
    for (i, item) in line.iter_mut().enumerate() {
        if i > 0 {
            if let PlacedItem::Word {
                spaces_before,
                space_w,
                ..
            } = item
            {
                if *spaces_before > 0 && *space_w > 0.0 {
                    cum += extra;
                }
            }
        }
        match item {
            PlacedItem::Word { x, .. } | PlacedItem::Atomic { x, .. } => *x += cum,
        }
    }
}

/// E67-M1 balance guard: true when the first line's band has no float inset
/// (the full inline extent `avail` is usable). Vertical mode always qualifies
/// (no float insets). Balancing across float-narrowed bands is a non-goal.
fn band_inset_free(
    vertical: bool,
    floats: &FloatContext,
    origin: Rect,
    band_h: f32,
    avail: f32,
) -> bool {
    if vertical {
        return true;
    }
    let left = floats.left_offset(origin.y, band_h, origin.x);
    let right = floats.right_offset(origin.y, band_h, origin.x + avail);
    left == 0.0 && right == 0.0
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
                ..
            } => {
                let style = match style_ref {
                    BoxStyleRef::Node(id) | BoxStyleRef::Anonymous(id) => styled.get(*id),
                    BoxStyleRef::Generated { origin, side } => {
                        styled.pseudo_style(*origin, side.clone())
                    }
                };
                let style = style.unwrap_or(container_style);
                let feats = style.effective_font_features();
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
    // E18-M3 vertical writing modes: the inline axis runs along Y, the block axis
    // (line stacking) along X. The wrap measure is the container's inline extent:
    // height in vertical, width in horizontal. A 0-height vertical container can't
    // wrap → a single overflowing column (documented MVP limit).
    let vertical = container_style.writing_mode.is_vertical();
    let avail = if vertical {
        origin.height
    } else {
        origin.width
    };
    let dir = container_style.direction;
    let bidi_override = container_style.unicode_bidi == UnicodeBidi::BidiOverride;
    // RTL base remaps the default (initial `Left`) text-align to the right start
    // edge (§5.5). Explicit center/right/justify are honored verbatim. In vertical
    // mode, text-align MVP is treated as start (slack distribution skipped below).
    let align = match (container_style.text_align, dir) {
        (TextAlign::Left, Direction::Rtl) => TextAlign::Right,
        (other, _) => other,
    };

    let mut collector = Collector {
        doc,
        styled,
        m,
        images,
        cache,
        cb: b.dimensions,
        out: Vec::new(),
        atomics: Vec::new(),
        pending_space: false,
        marker: None,
        decos: Vec::new(),
    };
    collect_items(&mut collector, b);
    let items = std::mem::take(&mut collector.out);
    let mut atomics = std::mem::take(&mut collector.atomics);
    let marker = collector.marker.take();
    let decos = std::mem::take(&mut collector.decos);
    // Provisional band height for float queries (§3.4): the container's used
    // line-height. Lines below a float return to full width.
    let band_h = used_line_height(container_style.font_size, container_style.line_height);

    // E22-M2 text-indent: applies to the first line only. `%` resolves against
    // the containing block's content inline-extent (`avail`). When non-zero, push
    // the first line's start in (and shrink its available width) by the indent;
    // every subsequent line is re-banded by `commit_line` without the indent.
    let text_indent = match container_style.text_indent {
        starfish_style::LengthPct::Px(v) => v,
        starfish_style::LengthPct::Percent(p) => p / 100.0 * avail,
    };

    // Soft-wrap is allowed only when the container's white-space wraps (§2.3)
    // and `text-wrap-mode` is not `nowrap` (E67-M3: text_wrap == Nowrap).
    let wraps = container_style.white_space.wraps() && container_style.text_wrap != TextWrap::Nowrap;
    // E22-M1 line-breaking controls.
    let word_break = container_style.word_break;
    let overflow_wrap = container_style.overflow_wrap;
    let tab_size = container_style.tab_size;
    // E22-M3 hyphens. `Auto` behaves like `Manual` (no dictionary): only soft
    // hyphens (U+00AD) are break opportunities. `None` suppresses the break but
    // the soft hyphen is still invisible.
    let hyphens = container_style.hyphens;
    // Force mid-word breaking when the word doesn't fit (word-break:break-all or
    // overflow-wrap:break-word|anywhere). Normal/Normal keeps the old behaviour.
    let force_break = wraps
        && (matches!(word_break, WordBreak::BreakAll | WordBreak::BreakWord)
            || matches!(
                overflow_wrap,
                OverflowWrap::BreakWord | OverflowWrap::Anywhere
            ));

    // E67-M1 text-wrap: balance. The greedy line breaker is factored into this
    // closure so it can be re-run against a narrower effective wrap width
    // `wrap_avail` (capping the usable inline extent) without changing behaviour:
    // called once with the real `avail` for the default/`wrap` path (byte-identical),
    // and repeatedly with candidate widths during the balance binary search.
    // `wrap_avail` substitutes the container `avail` used for fitting decisions;
    // float insets (`band`) apply relative to it — but balance only runs when there
    // are no insets, so it simply caps the width. Returns `(lines, line_y_end)`.
    let break_lines = |floats: &FloatContext,
                       wrap_avail: f32,
                       items: Vec<CollectedItem>|
     -> (Vec<(Vec<PlacedItem>, f32, f32, f32, bool)>, f32) {
        // Greedy line breaking, float-aware. The available band `(start, avail)` is
        // recomputed from `floats` at each line's y. `start`/`cursor_x` are relative
        // to `origin.x`.
        let mut lines: Vec<(Vec<PlacedItem>, f32, f32, f32, bool)> = Vec::new(); // (items, line_start, line_avail, line_y, forced_end)
        let mut cur: Vec<PlacedItem> = Vec::new();
        let mut cursor_x = 0.0f32;
        let mut line_y = 0.0f32;

        // Band for the current (in-progress) line. In vertical mode floats are
        // deferred, so the band is the full inline extent with no insets.
        let band = |y: f32| -> (f32, f32) {
            if vertical {
                return (0.0, wrap_avail);
            }
            let abs_y = origin.y + y;
            let left_inset = floats.left_offset(abs_y, band_h, origin.x);
            let right_inset = floats.right_offset(abs_y, band_h, origin.x + wrap_avail);
            let line_avail = (wrap_avail - left_inset - right_inset).max(0.0);
            (left_inset, line_avail)
        };
        let (mut line_start, mut line_avail) = band(line_y);

        // text-indent: first line only (see above).
        if text_indent != 0.0 {
            line_start += text_indent;
            line_avail = (line_avail - text_indent).max(0.0);
            cursor_x = line_start;
        }

        // A per-space advance (incl. word-spacing) carried onto PlacedItem::Word.
        let mut commit_line = |cur: &mut Vec<PlacedItem>,
                               line_start: &mut f32,
                               line_avail: &mut f32,
                               line_y: &mut f32,
                               forced_end: bool| {
            let line_height = cur.iter().map(|w| w.line_height()).fold(0.0f32, f32::max);
            // an empty forced-break line still advances by the container LH.
            let lh = if cur.is_empty() { band_h } else { line_height };
            lines.push((
                std::mem::take(cur),
                *line_start,
                *line_avail,
                *line_y,
                forced_end,
            ));
            *line_y += lh;
            let (s, a) = band(*line_y);
            *line_start = s;
            *line_avail = a;
        };

        for item in items {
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
        if let CollectedItem::Tab {
            style_ref,
            font_size,
            line_height: lh,
            letter_spacing,
            word_spacing,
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
            let tab_w = match tab_size {
                TabSize::Number(n) => n * m.measure("0", &q).max(1.0),
                TabSize::Px(p) => p,
            }
            .max(1.0);
            let from = if cur.is_empty() { line_start } else { cursor_x };
            let rel = (from - line_start).max(0.0);
            // Next strictly-greater multiple of tab_w from line_start.
            let next = ((rel / tab_w).floor() + 1.0) * tab_w;
            let stop = line_start + next;
            let width = stop - from;
            cur.push(PlacedItem::Word {
                text: String::new(),
                style_ref: style_ref.clone(),
                line_height: used_line_height(*font_size, *lh),
                x: from,
                width,
                spaces_before: 0,
                space_w: 0.0,
            });
            cursor_x = stop;
            continue;
        }

        let (width, line_h, space_w, sp_before, per_space): (f32, f32, f32, u16, f32) = match &item
        {
            CollectedItem::Word {
                text: word,
                style_ref,
                font_size,
                line_height: lh,
                spaces_before,
                letter_spacing,
                word_spacing,
            } => {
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
                let w = m.measure(word, &q);
                let per_space = if *spaces_before > 0 {
                    m.measure(" ", &q)
                } else {
                    0.0
                };
                let space_w = per_space * (*spaces_before as f32);
                let line_h = used_line_height(*font_size, *lh);
                (w, line_h, space_w, *spaces_before, per_space)
            }
            CollectedItem::Atomic {
                width,
                height,
                space_before,
                ..
            } => {
                let space_w = if *space_before {
                    0.5 * container_style.font_size
                } else {
                    0.0
                };
                (
                    *width,
                    *height,
                    space_w,
                    *space_before as u16,
                    0.5 * container_style.font_size,
                )
            }
            CollectedItem::ForcedBreak | CollectedItem::Tab { .. } => unreachable!(),
        };

        // E22-M3 soft hyphen (U+00AD). Gate on byte-identity: only words that
        // actually contain a soft hyphen enter this path; everything else is
        // untouched. The rendered text always strips U+00AD (it is zero-width /
        // invisible) regardless of the `hyphens` value. When `hyphens != None`
        // and the container wraps, a soft hyphen is a preferred break point: the
        // largest stripped prefix whose `prefix + '-'` fits the remaining width is
        // emitted with a trailing visible hyphen, then the tail is re-processed.
        if let CollectedItem::Word {
            text: word,
            style_ref,
            font_size,
            ..
        } = &item
        {
            if word.contains('\u{00ad}') {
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
                    letter_spacing: style.letter_spacing,
                    word_spacing: style.word_spacing,
                    features: &feats,
                    kerning: style.font_kerning,
                    variations: style.font_variations(), // E46-M3
                };
                // Segments between soft hyphens (already stripped of U+00AD).
                let segs: Vec<String> = word.split('\u{00ad}').map(|s| s.to_string()).collect();
                // Re-processable units: (segment index range start, leading space).
                // First emitted piece carries the original spaces_before/space_w.
                let mut seg_start = 0usize;
                let mut first = true;
                while seg_start < segs.len() {
                    let tail: String = segs[seg_start..].concat();
                    let tail_w = m.measure(&tail, &q);
                    let sp = if first { space_w } else { 0.0 };
                    let spc = if first { sp_before } else { 0 };
                    let psp = if first { per_space } else { 0.0 };
                    // Try a soft-hyphen break only when wrapping is on, hyphens are
                    // enabled, the current line is non-empty, and the whole tail
                    // doesn't fit the line's remaining space.
                    let remaining = line_start + line_avail
                        - if cur.is_empty() {
                            line_start
                        } else {
                            cursor_x + sp
                        };
                    let want_break =
                        wraps && hyphens != Hyphens::None && !cur.is_empty() && tail_w > remaining;
                    if want_break {
                        // Largest k (>=1) so that segs[seg_start..seg_start+k] +
                        // '-' fits `remaining`.
                        let mut chosen: Option<(usize, String, f32)> = None;
                        for k in 1..(segs.len() - seg_start) {
                            let mut piece = segs[seg_start..seg_start + k].concat();
                            piece.push('-');
                            let pw = m.measure(&piece, &q);
                            if pw <= remaining {
                                chosen = Some((k, piece, pw));
                            } else {
                                break;
                            }
                        }
                        if let Some((k, piece, pw)) = chosen {
                            let x = cursor_x + sp;
                            cur.push(PlacedItem::Word {
                                text: piece,
                                style_ref: style_ref.clone(),
                                line_height: line_h,
                                x,
                                width: pw,
                                spaces_before: spc,
                                space_w: psp,
                            });
                            commit_line(
                                &mut cur,
                                &mut line_start,
                                &mut line_avail,
                                &mut line_y,
                                false,
                            );
                            cursor_x = line_start;
                            seg_start += k;
                            first = false;
                            continue;
                        }
                        // No soft hyphen fits → wrap the whole tail to a fresh line.
                        commit_line(
                            &mut cur,
                            &mut line_start,
                            &mut line_avail,
                            &mut line_y,
                            false,
                        );
                        let x = line_start;
                        cur.push(PlacedItem::Word {
                            text: tail,
                            style_ref: style_ref.clone(),
                            line_height: line_h,
                            x,
                            width: tail_w,
                            spaces_before: spc,
                            space_w: psp,
                        });
                        cursor_x = x + tail_w;
                        break;
                    }
                    // No break wanted: place the whole stripped tail here (wrapping
                    // it as a unit if it doesn't fit and the line is non-empty).
                    let x = if cur.is_empty() {
                        line_start + sp
                    } else if !wraps || cursor_x + sp + tail_w <= line_start + line_avail {
                        cursor_x + sp
                    } else {
                        commit_line(
                            &mut cur,
                            &mut line_start,
                            &mut line_avail,
                            &mut line_y,
                            false,
                        );
                        line_start
                    };
                    cur.push(PlacedItem::Word {
                        text: tail,
                        style_ref: style_ref.clone(),
                        line_height: line_h,
                        x,
                        width: tail_w,
                        spaces_before: spc,
                        space_w: psp,
                    });
                    cursor_x = x + tail_w;
                    break;
                }
                continue;
            }
        }

        // E22-M1 mid-word breaking. Only Words split; atomics never do. Triggered
        // when the word doesn't fit and word-break/overflow-wrap permits it.
        if force_break {
            if let CollectedItem::Word {
                text: word,
                style_ref,
                font_size,
                line_height: lh,
                spaces_before: _,
                letter_spacing,
                word_spacing,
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
                let line_h = used_line_height(*font_size, *lh);
                // overflow-wrap:break-word (word-break normal) only breaks as a
                // last resort: the word fits on no line by itself. break-all and
                // anywhere break eagerly to fill the remaining space.
                let eager =
                    word_break == WordBreak::BreakAll || overflow_wrap == OverflowWrap::Anywhere;
                let full_line = line_avail;
                let word_w = m.measure(word, &q);
                let need_split = if eager {
                    // Eager only kicks in when the whole word doesn't fit the
                    // remaining space on the current line (preserve the old
                    // whole-word behaviour while it still fits).
                    let remaining = line_start + line_avail
                        - if cur.is_empty() {
                            line_start
                        } else {
                            cursor_x + space_w
                        };
                    word_w > remaining
                } else {
                    // break-word: only when the word alone exceeds a full line.
                    word_w > full_line
                };
                if need_split {
                    let chars: Vec<char> = word.chars().collect();
                    // E108-M4: the break before the word comes first: a last
                    // resort split (or one that fits no character here) starts
                    // on a fresh line.
                    let mut space_w = space_w;
                    let fits_one = || {
                        // Preserved spaces alone (an empty word) hang here.
                        chars.first().is_none_or(|c| {
                            let w = m.measure(&c.to_string(), &q);
                            cursor_x + space_w + w <= line_start + line_avail
                        })
                    };
                    if !cur.is_empty() && (!eager || !fits_one()) {
                        commit_line(
                            &mut cur,
                            &mut line_start,
                            &mut line_avail,
                            &mut line_y,
                            false,
                        );
                        cursor_x = line_start;
                        space_w = 0.0;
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
                        let budget = (full_line - leading).max(0.0);
                        // Largest char prefix that fits `budget`; at least 1 char.
                        let mut take = 0usize;
                        let mut piece = String::new();
                        loop {
                            let next_ch = chars[idx + take];
                            let mut cand = piece.clone();
                            cand.push(next_ch);
                            let cw = m.measure(&cand, &q);
                            if cw > budget && take >= 1 {
                                break;
                            }
                            piece = cand;
                            take += 1;
                            if idx + take >= chars.len() {
                                break;
                            }
                        }
                        let piece_w = m.measure(&piece, &q);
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
                            line_height: line_h,
                            x,
                            width: piece_w,
                            spaces_before: spc,
                            space_w: if first_piece { per_space } else { 0.0 },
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
        let x = if cur.is_empty() {
            line_start + space_w
        } else if !wraps || cursor_x + space_w + width <= line_start + line_avail {
            cursor_x + space_w
        } else {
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
        cursor_x = x + width;

        match item {
            CollectedItem::Word {
                text: word,
                style_ref,
                ..
            } => {
                cur.push(PlacedItem::Word {
                    text: word,
                    style_ref,
                    line_height: line_h,
                    x,
                    width,
                    spaces_before: sp_before,
                    space_w: per_space,
                });
            }
            CollectedItem::Atomic { atom, .. } => {
                cur.push(PlacedItem::Atomic {
                    atom,
                    line_height: line_h,
                    x,
                    width,
                });
            }
            CollectedItem::ForcedBreak | CollectedItem::Tab { .. } => unreachable!(),
        }
    }
        if !cur.is_empty() {
            let line_height = cur.iter().map(|w| w.line_height()).fold(0.0f32, f32::max);
            lines.push((cur, line_start, line_avail, line_y, false));
            line_y += line_height;
        }
        (lines, line_y)
    };

    // Run greedy once with the real container inline extent. This is the unchanged
    // default path for `text-wrap: wrap` (and every other value besides balance).
    // E91-M3: floats among the inline content join this block's float context
    // before the lines are broken around them. E93-M4: each at the top of the
    // line it occurs on (CSS 2.1 §9.5.1 rule 6) — found by breaking the lines
    // around the floats placed so far; the lines after it wrap around it.
    // shortcut: a float is placed after its line is broken, so it narrows that
    // line instead of dropping below when it does not fit beside the content
    // before it; break and place in one pass when a page needs it.
    for i in 0..atomics.len() {
        let st = style_of(styled, &atomics[i]);
        if !atomics[i].oof_on_line || st.float == starfish_style::Float::None {
            continue;
        }
        let first = matches!(items.first(), Some(CollectedItem::Atomic { atom, .. }) if *atom == i);
        let y = if vertical || first {
            0.0
        } else {
            let on = |it: &PlacedItem| matches!(it, PlacedItem::Atomic { atom, .. } if *atom == i);
            let (lines, _) = break_lines(floats, avail, items.clone());
            lines
                .iter()
                .find(|l| l.0.iter().any(on))
                .map_or(0.0, |l| l.3)
        };
        place_float(
            &mut atomics[i],
            &st,
            b.dimensions,
            y,
            styled,
            doc,
            m,
            images,
            floats,
            cache,
        );
    }
    let (mut lines, mut line_y) = break_lines(floats, avail, items.clone());

    // E67-M1/M2 text-wrap: balance & pretty share the same machinery: re-break a
    // small multi-line block by finding the smallest effective wrap width that
    // still yields the SAME number of lines as greedy. Both fall back to the
    // greedy result (above) unless ALL of these hold: horizontal writing mode, no
    // float insets on the first line, no text-indent, 2..=CAP lines, and no forced
    // break before the last line.
    const BALANCE_LINE_CAP: usize = 10;
    let l = lines.len();
    let first_band = band_inset_free(vertical, floats, origin, band_h, avail);
    let has_early_forced = lines
        .iter()
        .take(l.saturating_sub(1))
        .any(|(_, _, _, _, forced)| *forced);
    let guards_ok =
        !vertical && first_band && text_indent == 0.0 && (2..=BALANCE_LINE_CAP).contains(&l) && !has_early_forced;

    // Shared helper: binary-search the smallest wrap width that still produces
    // exactly `l` lines, then re-break at it. Returns the re-broken `(lines, y)`
    // only when the line count is unchanged (never MORE lines than greedy);
    // otherwise `None`, so the caller keeps the greedy result.
    let search_min_width = |l: usize| -> Option<(Vec<(Vec<PlacedItem>, f32, f32, f32, bool)>, f32)> {
        // The narrowest the block can wrap to is the widest single unbreakable
        // item; below that, words overflow and the line count can only grow.
        let w_lo = widest_item_width(&items, m, styled, &container_style);
        let mut lo = w_lo.min(avail);
        let mut hi = avail;
        // Binary search the smallest width keeping exactly `l` lines. Line count
        // is monotonic non-increasing in width, so widths in `[lo, hi]` that yield
        // `l` lines form a prefix from `hi` downward; we shrink `hi` toward the
        // threshold. ~8 iterations / 0.5px precision is ample.
        for _ in 0..8 {
            if hi - lo <= 0.5 {
                break;
            }
            let mid = 0.5 * (lo + hi);
            let (cand, _) = break_lines(floats, mid, items.clone());
            if cand.len() <= l {
                hi = mid;
            } else {
                lo = mid;
            }
        }
        let (cand_lines, cand_y) = break_lines(floats, hi, items.clone());
        (cand_lines.len() == l).then_some((cand_lines, cand_y))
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

    match container_style.text_wrap {
        // Balance always re-breaks multi-line blocks (when guards hold).
        TextWrap::Balance if guards_ok => {
            if let Some((cand_lines, cand_y)) = search_min_width(l) {
                lines = cand_lines;
                line_y = cand_y;
            }
        }
        // Pretty re-breaks ONLY when greedy left an orphan (lone word) on the last
        // line — pretty is otherwise a no-op (byte-identical to wrap). It adopts
        // the re-broken result only if it still has `l` lines AND the orphan is
        // actually fixed (last line now carries >= 2 word items); otherwise it
        // keeps greedy so it never regresses.
        TextWrap::Pretty if guards_ok && lines.last().is_some_and(|(line, ..)| is_orphan_last(line)) => {
            if let Some((cand_lines, cand_y)) = search_min_width(l) {
                let fixed = cand_lines
                    .last()
                    .is_some_and(|(line, ..)| word_bearing_count(line) >= 2);
                if fixed {
                    lines = cand_lines;
                    line_y = cand_y;
                }
            }
        }
        _ => {}
    }
    drop(items);

    // E22-M3 -webkit-line-clamp: keep at most `n` lines; the rest are dropped and
    // the returned block height shrinks to the bottom of the nth kept line. The
    // nth line gets a trailing ellipsis applied after geometry is built (below).
    // Skipped in vertical mode (MVP). No-op when line_clamp is None.
    let clamp_idx = match container_style.line_clamp {
        Some(n) if !vertical && n >= 1 && lines.len() > n as usize => {
            let keep = n as usize;
            lines.truncate(keep);
            // Recompute the block height: top of the nth line + its own height.
            let (line, _, _, l_y, _) = &lines[keep - 1];
            let lh = if line.is_empty() {
                band_h
            } else {
                line.iter().map(|w| w.line_height()).fold(0.0f32, f32::max)
            };
            line_y = l_y + lh;
            Some(keep - 1)
        }
        _ => None,
    };

    // Build LineBox children with absolute geometry.
    let mut line_boxes: Vec<LayoutBox> = Vec::new();
    // E89-M6: per-line vertical-align y-offsets for decorated inline boxes
    // (`None` on the baseline-only fast path).
    let mut line_deco_ys: Vec<Option<Vec<Option<f32>>>> = Vec::new();
    // E89-M6: cumulative y delta from lines that grew/shrank due to vertical-align.
    // Stays 0.0 on baseline-only blocks so `l_y + y_delta == l_y` bit-for-bit.
    let mut y_delta = 0.0f32;
    let container_node = b.style.node();

    // vertical-rl mirror reference: the right edge of the block-axis extent. Use
    // the larger of the container's content width and the total line stack so it
    // works for both definite-width and auto-width vertical containers.
    let vrl = vertical && container_style.writing_mode == WritingMode::VerticalRl;
    let block_right = origin.x + origin.width.max(line_y);

    let n_lines = lines.len();
    let text_justify = container_style.text_justify;
    for (idx, (line, l_start, l_avail, l_y, forced_end)) in lines.into_iter().enumerate() {
        let after_space = idx > 0
            && matches!(line.first(), Some(PlacedItem::Word { spaces_before, .. }) if *spaces_before > 0);
        // bidi: reorder this line's words into visual L→R order when it has any
        // strong-RTL content or an RTL base/override (§5). Pure-LTR lines are a
        // no-op (positions unchanged). Disabled in vertical mode (no-op).
        let mut line = if vertical {
            line
        } else {
            reorder_line(line, l_start, dir, bidi_override, styled, &container_style)
        };

        // E22-M2 justify: widen inter-word gaps so the last fragment reaches the
        // line's right edge. Only for `text-align:justify`, non-last lines (a line
        // ended by a forced break is "last"), when `text-justify != none`, and
        // when the line has no atomic items (subset — atomics don't stretch).
        // Vertical mode keeps natural spacing (offset stays 0, no justify).
        if !vertical && align == TextAlign::Justify && text_justify != TextJustify::None {
            let is_last_line = idx + 1 == n_lines || forced_end;
            // E91-M3: an out-of-flow box on the line does not stop justification.
            let has_atomic = line.iter().any(
                |i| matches!(i, PlacedItem::Atomic { atom, .. } if !atomics[*atom].oof_on_line),
            );
            if !is_last_line && !has_atomic {
                let used_width = line
                    .iter()
                    .map(|w| w.right_edge() - l_start)
                    .fold(0.0f32, f32::max);
                let slack = (l_avail - used_width).max(0.0);
                justify_line(&mut line, slack);
            }
        }
        let orig_line_height = line.iter().map(|w| w.line_height()).fold(0.0f32, f32::max);

        // E89-M6: CSS 2.1 §10.8.1 vertical-align. Baseline-only lines return
        // `None` (fast path → byte-identical).
        // shortcut: horizontal writing modes only; add vertical when a page needs it.
        // shortcut: float bands are queried in break_lines before vertical-align line-height growth.
        let valign = if vertical {
            None
        } else {
            align_line_vertical(
                &line,
                &atomics,
                container_node,
                &container_style,
                &decos,
                doc,
                styled,
                m,
            )
        };
        let eff_l_y = l_y + y_delta;
        let (item_ys, line_height, deco_ys) = match valign {
            Some((ys, h, dys)) => {
                let orig_adv = if line.is_empty() {
                    band_h
                } else {
                    orig_line_height
                };
                y_delta += h - orig_adv;
                (Some(ys), h, (!decos.is_empty()).then_some(dys))
            }
            None => (None, orig_line_height, None),
        };

        // text-align offset uses the line's used width relative to the line band.
        // Vertical mode treats align as start (skip slack distribution, MVP §3).
        let offset = if vertical {
            0.0
        } else {
            let used_width = line
                .iter()
                .map(|w| w.right_edge() - l_start)
                .fold(0.0f32, f32::max);
            let slack = (l_avail - used_width).max(0.0);
            match align {
                TextAlign::Right => slack,
                TextAlign::Center => slack / 2.0,
                TextAlign::Left | TextAlign::Justify => 0.0,
            }
        };

        // Map a logical (inline-pos `ip`, inline-advance `adv`, cross-size `cross`)
        // tuple to a physical Rect, given the line's cross offset `l_y`.
        // horizontal: (x = origin.x+offset+ip, y = origin.y+l_y, w = adv, h = cross)
        // vertical:   the inline axis is Y, the cross (line) axis is X.
        let phys = |ip: f32, adv: f32, cross: f32| -> Rect {
            if vertical {
                // Block-axis (X) position of this line's left edge.
                let lx = if vrl {
                    block_right - (l_y + cross)
                } else {
                    origin.x + l_y
                };
                Rect {
                    x: lx,
                    y: origin.y + offset + ip,
                    width: cross,
                    height: adv,
                }
            } else {
                Rect {
                    x: origin.x + offset + ip,
                    y: origin.y + eff_l_y,
                    width: adv,
                    height: cross,
                }
            }
        };

        let mut lb = LayoutBox::new(BoxKind::LineBox, b.style.clone());
        lb.after_space = after_space;
        lb.dimensions.content = if vertical {
            let lx = if vrl {
                block_right - (l_y + line_height)
            } else {
                origin.x + l_y
            };
            Rect {
                x: lx,
                y: origin.y,
                width: line_height,
                height: l_avail,
            }
        } else {
            Rect {
                x: origin.x + l_start,
                y: origin.y + eff_l_y,
                width: l_avail,
                height: line_height,
            }
        };

        for (item_i, item) in line.into_iter().enumerate() {
            let dy = item_ys
                .as_ref()
                .and_then(|ys| ys.get(item_i).copied())
                .unwrap_or(0.0);
            match item {
                PlacedItem::Word {
                    text,
                    style_ref,
                    line_height: lh,
                    x,
                    width,
                    ..
                } => {
                    let mut frag = LayoutBox::new(BoxKind::TextRun, style_ref);
                    frag.text = Some(text);
                    let mut rect = phys(x, width, lh);
                    rect.y += dy;
                    frag.dimensions.content = rect;
                    lb.children.push(frag);
                }
                PlacedItem::Atomic {
                    atom,
                    x,
                    width,
                    line_height: lh,
                } => {
                    // Translate the pre-laid-out sub-box so its margin-box's
                    // top-left sits at the committed line position. The sub-box
                    // was laid out at the container's content origin (cb), so its
                    // current margin-box top-left is the delta source.
                    let mut sub = std::mem::replace(
                        &mut atomics[atom],
                        LayoutBox::new(BoxKind::InlineBlock, b.style.clone()),
                    );
                    let cur_mb = sub.dimensions.margin_box();
                    let mut target = phys(x, width, lh);
                    if sub.oof_on_line {
                        // E91-M3: a float is already placed. An abs box's static
                        // position is its spot at the line top; a block-level
                        // one after content starts below the line (§10.6.4).
                        let st = style_of(styled, &sub);
                        if st.float != starfish_style::Float::None {
                            lb.children.push(sub);
                            continue;
                        }
                        let inline_level = matches!(
                            st.display,
                            Display::Inline
                                | Display::InlineBlock
                                | Display::InlineFlex
                                | Display::InlineGrid
                                | Display::InlineTable
                        );
                        if !vertical && !inline_level && item_i > 0 {
                            target.x = origin.x;
                            target.y += line_height;
                        }
                    } else {
                        target.y += dy;
                    }
                    translate_box(&mut sub, target.x - cur_mb.x, target.y - cur_mb.y);
                    lb.children.push(sub);
                }
            }
        }

        line_boxes.push(lb);
        line_deco_ys.push(deco_ys);
    }
    line_y += y_delta;

    // Hang the marker into the left gutter of the first line (§3.2). Vertical mode
    // keeps this horizontal-only (skipped — documented MVP limit).
    if let (false, Some(pm)) = (vertical, marker) {
        if let Some(first) = line_boxes.first_mut() {
            let style = match &pm.style_ref {
                BoxStyleRef::Node(id) | BoxStyleRef::Anonymous(id) => styled.get(*id),
                BoxStyleRef::Generated { origin, side } => styled.pseudo_style(*origin, side.clone()),
            };
            let style = style.unwrap_or(&container_style);
            let font_size = style.font_size;
            let feats = style.effective_font_features(); // E46-M2
            let q = FontQuery {
                family: &style.font_family,
                style: style.font_style,
                weight: style.font_weight,
                size: font_size,
                letter_spacing: style.letter_spacing,
                word_spacing: style.word_spacing,
                features: &feats,
                kerning: style.font_kerning,
                variations: style.font_variations(), // E46-M3
            };
            let gap = 0.5 * font_size;
            // E53-M1: an image marker hangs an `Image` fragment sized to the
            // image's intrinsic size (default ~1em square if intrinsic size is
            // unknown), placed in the gutter like the text marker.
            let frag = if pm.image {
                let (mw, mh) = images.intrinsic_size(&pm.text).unwrap_or((font_size, font_size));
                let mut f = LayoutBox::new(BoxKind::Image, pm.style_ref);
                f.text = Some(pm.text);
                f.dimensions.content = Rect {
                    x: origin.x - mw - gap,
                    y: first.dimensions.content.y,
                    width: mw,
                    height: mh,
                };
                f
            } else {
                let mw = m.measure(&pm.text, &q);
                let mut f = LayoutBox::new(BoxKind::Marker, pm.style_ref);
                f.text = Some(pm.text);
                f.dimensions.content = Rect {
                    x: origin.x - mw - gap,
                    y: first.dimensions.content.y,
                    width: mw,
                    height: first.dimensions.content.height,
                };
                f
            };
            first.children.insert(0, frag);
        }
    }

    // E56-M3 hanging-punctuation: first — when the FIRST line begins with an
    // opening punctuation char (quote/bracket), shift that first TextRun fragment
    // LEFT by the leading char's advance so the quote hangs into the start margin.
    // MVP: one-glyph shift of the first fragment only (the quote moves to negative
    // x; the fragment's remaining text shifts with it). Horizontal LTR only.
    // Complete no-op when the property is off → existing fragments byte-identical.
    if !vertical && container_style.hanging_punctuation_first {
        if let Some(first_line) = line_boxes.first_mut() {
            if let Some(frag) = first_line
                .children
                .iter_mut()
                .find(|c| c.kind == BoxKind::TextRun)
            {
                let lead = frag.text.as_deref().and_then(|t| t.chars().next());
                if let Some(ch) = lead.filter(|c| is_hangable_opener(*c)) {
                    let style = match &frag.style {
                        BoxStyleRef::Node(id) | BoxStyleRef::Anonymous(id) => styled.get(*id),
                        BoxStyleRef::Generated { origin, side } => {
                            styled.pseudo_style(*origin, side.clone())
                        }
                    };
                    let style = style.unwrap_or(&container_style);
                    let feats = style.effective_font_features();
                    let q = FontQuery {
                        family: &style.font_family,
                        style: style.font_style,
                        weight: style.font_weight,
                        size: style.font_size,
                        letter_spacing: style.letter_spacing,
                        word_spacing: style.word_spacing,
                        features: &feats,
                        kerning: style.font_kerning,
                        variations: style.font_variations(),
                    };
                    let adv = m.measure(&ch.to_string(), &q);
                    frag.dimensions.content.x -= adv;
                }
            }
        }
    }

    // text-overflow: ellipsis (E16-M4). Gated post-pass: only a non-wrapping,
    // overflow-clipped container with `ellipsis` truncates. Single-line (nowrap)
    // so only the first line box is processed. Complete no-op otherwise → all
    // existing pages keep byte-identical fragments.
    if !vertical
        && container_style.text_overflow == TextOverflow::Ellipsis
        && !container_style.white_space.wraps()
        && matches!(container_style.overflow, Overflow::Hidden | Overflow::Clip)
    {
        if let Some(first) = line_boxes.first_mut() {
            let feats = container_style.effective_font_features(); // E46-M2
            let q = FontQuery {
                family: &container_style.font_family,
                style: container_style.font_style,
                weight: container_style.font_weight,
                size: container_style.font_size,
                letter_spacing: container_style.letter_spacing,
                word_spacing: container_style.word_spacing,
                features: &feats,
                kerning: container_style.font_kerning,
                variations: container_style.font_variations(), // E46-M3
            };
            let ell_w = m.measure("\u{2026}", &q);
            let limit = origin.x + avail;
            // Rightmost TextRun fragment's right edge.
            let max_right = first
                .children
                .iter()
                .filter(|c| c.kind == BoxKind::TextRun)
                .map(|c| c.dimensions.content.x + c.dimensions.content.width)
                .fold(f32::NEG_INFINITY, f32::max);
            if max_right > limit + 0.01 {
                let limit_x = limit - ell_w;
                apply_ellipsis(&mut first.children, limit_x, &q, m);
            }
        }
    }

    // E22-M3 -webkit-line-clamp ellipsis: the nth kept line ends with `…`. This is
    // independent of text-overflow/overflow/nowrap (line-clamp itself triggers it).
    if let Some(ci) = clamp_idx {
        if let Some(lb) = line_boxes.get_mut(ci) {
            let feats = container_style.effective_font_features(); // E46-M2
            let q = FontQuery {
                family: &container_style.font_family,
                style: container_style.font_style,
                weight: container_style.font_weight,
                size: container_style.font_size,
                letter_spacing: container_style.letter_spacing,
                word_spacing: container_style.word_spacing,
                features: &feats,
                kerning: container_style.font_kerning,
                variations: container_style.font_variations(), // E46-M3
            };
            let ell_w = m.measure("\u{2026}", &q);
            let limit_x = origin.x + avail - ell_w;
            clamp_ellipsize(&mut lb.children, limit_x, &q, m);
        }
    }

    // E94-M2: a text decoration spans the space between two adjacent runs of
    // the same decorating box (CSS Text Decoration §2) — not the line's
    // trailing space nor across an atomic inline (only `TextRun` neighbours).
    // E95-M5: per decorating box: one holding the next run too (`<p underline>
    // <a>x</a> <a>y`), or whose own trailing space it is (`<u>a </u>b`).
    // shortcut: a space starting a box after a run outside it (`a<u> b</u>`)
    // is not covered; check the text before the box when a page needs it.
    if !vertical {
        for lb in &mut line_boxes {
            // The previous fragment's decorating boxes, if it is a `TextRun`.
            let mut prev: Vec<NodeId> = Vec::new();
            for i in 0..lb.children.len() {
                let k = &lb.children[i];
                if k.kind != BoxKind::TextRun {
                    prev.clear();
                    continue;
                }
                let a = lb.children[i.saturating_sub(1)].dimensions.content;
                let gap = k.dimensions.content.x - (a.x + a.width);
                if !prev.is_empty() && gap > 0.0 {
                    let next = k.style.node();
                    let holds = |d: NodeId| {
                        let mut n = Some(next);
                        while let Some(id) = n.filter(|&id| id != d) {
                            n = doc.parent(id);
                        }
                        n.is_some()
                    };
                    // Outer boxes cover whenever an inner one does: a prefix.
                    let covered = prev
                        .iter()
                        .take_while(|&&d| holds(d) || ends_in_space(doc, d))
                        .count();
                    if covered > 0 {
                        lb.children[i - 1].deco_trail = gap;
                        lb.children[i - 1].deco_trail_boxes = covered as u8;
                    }
                }
                prev = decorating_boxes(&lb.children[i].style, styled, doc);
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
            let dys = line_deco_ys.get(li).and_then(|o| o.as_deref());
            lb.children = nest_inline_decos(kids, 0, &decos, y, dys, styled, m, origin.width);
        }
    }

    b.children = line_boxes;
    line_y
}

/// Append a `…` to the nth clamped line (E22-M3). If the line's rightmost TextRun
/// overflows `limit_x`, reuse `apply_ellipsis` (truncate the crossing fragment and
/// append `…`). Otherwise the line fits — append `…` to the last text fragment and
/// grow its width so the ellipsis still signals "more".
fn clamp_ellipsize(line: &mut Vec<LayoutBox>, limit_x: f32, q: &FontQuery, m: &dyn TextMeasurer) {
    let max_right = line
        .iter()
        .filter(|c| c.kind == BoxKind::TextRun)
        .map(|c| c.dimensions.content.x + c.dimensions.content.width)
        .fold(f32::NEG_INFINITY, f32::max);
    if max_right > limit_x + 0.01 {
        apply_ellipsis(line, limit_x, q, m);
        return;
    }
    // Line fits: append `…` to the last text fragment in place.
    if let Some(frag) = line
        .iter_mut()
        .rev()
        .find(|c| c.kind == BoxKind::TextRun && c.text.is_some())
    {
        let mut t = frag.text.take().unwrap();
        t.push('\u{2026}');
        frag.dimensions.content.width = m.measure(&t, q);
        frag.text = Some(t);
    }
}

/// Truncate a single line's TextRun fragments so the line ends with `…` at or
/// before `limit_x` (E16-M4). Fragments fully past `limit_x` are dropped; the
/// fragment straddling it is cut char-by-char to the longest prefix that fits
/// `limit_x - frag.x`, then `…` is appended. Atomic inline boxes past the limit
/// are dropped whole (never split). Word/text fragments only.
fn apply_ellipsis(line: &mut Vec<LayoutBox>, limit_x: f32, q: &FontQuery, m: &dyn TextMeasurer) {
    let mut truncated = false;
    line.retain_mut(|frag| {
        if truncated {
            // Everything after the cut fragment is dropped (markers sit in the
            // left gutter at x < origin.x, so they never reach here).
            return false;
        }
        let fx = frag.dimensions.content.x;
        let fright = fx + frag.dimensions.content.width;
        if fright <= limit_x {
            // Entirely before the limit — kept as-is.
            return true;
        }
        // This fragment crosses limit_x: truncate text fragments, drop atomics.
        truncated = true;
        let Some(text) = frag.text.as_ref() else {
            // Atomic inline box crossing the limit → dropped whole.
            return false;
        };
        let budget = (limit_x - fx).max(0.0);
        let mut prefix = String::new();
        for ch in text.chars() {
            let mut cand = prefix.clone();
            cand.push(ch);
            if m.measure(&cand, q) > budget {
                break;
            }
            prefix = cand;
        }
        prefix.push('\u{2026}');
        frag.dimensions.content.width = m.measure(&prefix, q);
        frag.text = Some(prefix);
        true
    });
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

/// E89-M6: resolve a `BoxStyleRef` to its `ComputedStyle`, falling back to the
/// container style.
fn lookup_style<'a>(
    style_ref: &BoxStyleRef,
    styled: &'a StyledTree,
    fallback: &'a starfish_style::ComputedStyle,
) -> &'a starfish_style::ComputedStyle {
    match style_ref {
        BoxStyleRef::Node(id) | BoxStyleRef::Anonymous(id) => styled.get(*id),
        BoxStyleRef::Generated { origin, side } => styled.pseudo_style(*origin, side.clone()),
    }
    .unwrap_or(fallback)
}

/// E89-M6: query `LineMetrics` for a `ComputedStyle`.
fn style_line_metrics(style: &starfish_style::ComputedStyle, m: &dyn TextMeasurer) -> LineMetrics {
    let feats = style.effective_font_features();
    m.line_metrics(&FontQuery {
        family: &style.font_family,
        style: style.font_style,
        weight: style.font_weight,
        size: style.font_size,
        letter_spacing: style.letter_spacing,
        word_spacing: style.word_spacing,
        features: &feats,
        kerning: style.font_kerning,
        variations: style.font_variations(),
    })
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
        if styled
            .get(id)
            .is_none_or(|s| s.display != Display::Contents)
        {
            chain.push(BoxStyleRef::Node(id));
        }
        cur = doc.parent(id);
    }
    chain.reverse();
    chain
}

/// E89-M6: baseline offset of an atomic inline from its margin-box top
/// (CSS 2.1 §10.8.1). Replaced elements and overflow-clipped or line-less
/// inline-blocks use their bottom margin edge; an inline-block with
/// `overflow: visible` and in-flow line boxes uses the baseline of its last
/// line box.
fn atomic_baseline_from_top(
    sub: &LayoutBox,
    style: &starfish_style::ComputedStyle,
    styled: &StyledTree,
    m: &dyn TextMeasurer,
) -> f32 {
    let mb = sub.dimensions.margin_box();
    if sub.kind != BoxKind::InlineBlock || style.overflow != Overflow::Visible {
        return mb.height;
    }
    last_line_baseline_y(sub, styled, m)
        .map(|by| by - mb.y)
        .unwrap_or(mb.height)
}

fn last_line_baseline_y(b: &LayoutBox, styled: &StyledTree, m: &dyn TextMeasurer) -> Option<f32> {
    for child in b.children.iter().rev() {
        match child.kind {
            BoxKind::LineBox => {
                if let Some(tr) = first_text_run(child) {
                    let st = style_of(styled, tr);
                    let lm = style_line_metrics(&st, m);
                    return Some(tr.dimensions.content.y + lm.ascent);
                }
                let st = style_of(styled, child);
                let lm = style_line_metrics(&st, m);
                return Some(child.dimensions.content.y + lm.ascent);
            }
            BoxKind::BlockContainer | BoxKind::AnonymousBlock => {
                if let Some(y) = last_line_baseline_y(child, styled, m) {
                    return Some(y);
                }
            }
            _ => {}
        }
    }
    None
}

fn first_text_run(b: &LayoutBox) -> Option<&LayoutBox> {
    for child in &b.children {
        if child.kind == BoxKind::TextRun {
            return Some(child);
        }
        if child.kind == BoxKind::InlineBox {
            if let Some(tr) = first_text_run(child) {
                return Some(tr);
            }
        }
    }
    None
}

/// E89-M6: CSS 2.1 §10.8.1 vertical alignment for one horizontal line.
///
/// Returns `None` when every item (and every inline ancestor) on the line has
/// `vertical-align: baseline` so baseline-only lines stay byte-identical.
/// Otherwise returns `(item_ys, line_height, deco_ys)` where every `y` is
/// relative to the line box top.
#[allow(clippy::too_many_arguments)]
fn align_line_vertical(
    line: &[PlacedItem],
    atomics: &[LayoutBox],
    container_node: NodeId,
    container_style: &starfish_style::ComputedStyle,
    decos: &[BoxStyleRef],
    doc: &Document,
    styled: &StyledTree,
    m: &dyn TextMeasurer,
) -> Option<(Vec<f32>, f32, Vec<Option<f32>>)> {
    if line.is_empty() {
        return None;
    }

    // Build each item's inline ancestor chain and detect the baseline-only fast path.
    let mut chains: Vec<(Vec<BoxStyleRef>, bool)> = Vec::with_capacity(line.len());
    let mut any_non_baseline = false;
    for item in line {
        let (style_ref, is_real_atomic) = match item {
            PlacedItem::Word { style_ref, .. } => (style_ref, false),
            PlacedItem::Atomic { atom, .. } => {
                let sub = &atomics[*atom];
                // E91-M3: an out-of-flow box is not aligned (0×0 on the baseline).
                if sub.oof_on_line {
                    chains.push((Vec::new(), false));
                    continue;
                }
                (&sub.style, sub.kind != BoxKind::InlineBox)
            }
        };
        let chain = inline_ancestor_chain(style_ref, container_node, styled, doc);
        if !any_non_baseline {
            any_non_baseline = chain.iter().any(|r| {
                lookup_style(r, styled, container_style).vertical_align != VerticalAlign::Baseline
            });
        }
        chains.push((chain, is_real_atomic));
    }
    if !any_non_baseline {
        return None;
    }

    let root_lm = style_line_metrics(container_style, m);
    let root_lh = used_line_height(container_style.font_size, container_style.line_height);
    let mut deco_local: Vec<Option<(AlignSubtree, f32)>> = vec![None; decos.len()];
    let mut item_local: Vec<(AlignSubtree, f32, f32)> = Vec::with_capacity(line.len());

    for (item, (chain, is_real_atomic)) in line.iter().zip(chains.iter()) {
        if chain.is_empty() {
            let (top, bot) = match item {
                PlacedItem::Word { line_height, .. } => {
                    (-root_lm.ascent, -root_lm.ascent + *line_height)
                }
                PlacedItem::Atomic { line_height, .. } => (-*line_height, 0.0),
            };
            item_local.push((AlignSubtree::Root, top, bot));
            continue;
        }

        let mut subtree = AlignSubtree::Root;
        let mut p_base = 0.0f32;
        let mut p_fs = container_style.font_size;
        let mut p_asc = root_lm.ascent;
        let mut p_desc = root_lm.descent;

        for (idx, r) in chain.iter().enumerate() {
            let is_last = idx + 1 == chain.len();
            let st = lookup_style(r, styled, container_style);
            let own_lh = used_line_height(st.font_size, st.line_height);

            if is_last && *is_real_atomic {
                let PlacedItem::Atomic { atom, .. } = item else {
                    unreachable!();
                };
                let sub = &atomics[*atom];
                let h = item.line_height();
                let base_from_top = atomic_baseline_from_top(sub, st, styled, m);
                let top = match &st.vertical_align {
                    VerticalAlign::Baseline => p_base - base_from_top,
                    VerticalAlign::Sub => (p_base + 0.2 * p_fs) - base_from_top,
                    VerticalAlign::Super => (p_base - 0.34 * p_fs) - base_from_top,
                    VerticalAlign::TextTop => p_base - p_asc,
                    VerticalAlign::TextBottom => p_base + p_desc - h,
                    VerticalAlign::Middle => (p_base - 0.25 * p_fs) - 0.5 * h,
                    VerticalAlign::Length(len) => {
                        let delta = resolve_or_zero(len, own_lh);
                        (p_base - delta) - base_from_top
                    }
                    VerticalAlign::Top => {
                        subtree = AlignSubtree::Top(r.clone());
                        -base_from_top
                    }
                    VerticalAlign::Bottom => {
                        subtree = AlignSubtree::Bottom(r.clone());
                        -base_from_top
                    }
                };
                item_local.push((subtree.clone(), top, top + h));
            } else {
                let lm = style_line_metrics(st, m);
                let content_h = lm.ascent + lm.descent;
                let (base, top) = match &st.vertical_align {
                    VerticalAlign::Baseline => (p_base, p_base - lm.ascent),
                    VerticalAlign::Sub => {
                        let b = p_base + 0.2 * p_fs;
                        (b, b - lm.ascent)
                    }
                    VerticalAlign::Super => {
                        let b = p_base - 0.34 * p_fs;
                        (b, b - lm.ascent)
                    }
                    VerticalAlign::TextTop => {
                        let t = p_base - p_asc;
                        (t + lm.ascent, t)
                    }
                    VerticalAlign::TextBottom => {
                        let t = p_base + p_desc - content_h;
                        (t + lm.ascent, t)
                    }
                    VerticalAlign::Middle => {
                        let t = (p_base - 0.25 * p_fs) - 0.5 * content_h;
                        (t + lm.ascent, t)
                    }
                    VerticalAlign::Length(len) => {
                        let delta = resolve_or_zero(len, own_lh);
                        let b = p_base - delta;
                        (b, b - lm.ascent)
                    }
                    VerticalAlign::Top => {
                        subtree = AlignSubtree::Top(r.clone());
                        (0.0, -lm.ascent)
                    }
                    VerticalAlign::Bottom => {
                        subtree = AlignSubtree::Bottom(r.clone());
                        (0.0, -lm.ascent)
                    }
                };

                if !decos.is_empty() {
                    if let Some(di) = decos.iter().position(|d| d == r) {
                        deco_local[di] = Some((subtree.clone(), top));
                    }
                }

                p_base = base;
                p_fs = st.font_size;
                p_asc = lm.ascent;
                p_desc = lm.descent;

                if is_last {
                    let box_lh = match item {
                        PlacedItem::Word { line_height, .. } => *line_height,
                        PlacedItem::Atomic { .. } => own_lh,
                    };
                    item_local.push((subtree.clone(), top, top + box_lh));
                }
            }
        }
    }

    // Aggregate per-subtree vertical extents.
    let mut root_bounds: Option<(f32, f32)> = None;
    let mut subtrees: Vec<(AlignSubtree, f32, f32)> = Vec::new();
    for (st, top, bot) in &item_local {
        if *st == AlignSubtree::Root {
            root_bounds = Some(match root_bounds {
                None => (*top, *bot),
                Some((lo, hi)) => (lo.min(*top), hi.max(*bot)),
            });
        } else if let Some((_, lo, hi)) = subtrees.iter_mut().find(|(s, _, _)| s == st) {
            *lo = lo.min(*top);
            *hi = hi.max(*bot);
        } else {
            subtrees.push((st.clone(), *top, *bot));
        }
    }

    // Include the root strut whenever any root-aligned box is on the line
    // (CSS 2.1 §10.8.1), so a lone raised/lowered inline box still grows the line.
    if let Some((lo, hi)) = root_bounds.as_mut() {
        let strut_top = -root_lm.ascent;
        let strut_bot = strut_top + root_lh;
        *lo = lo.min(strut_top);
        *hi = hi.max(strut_bot);
    }

    // Expand the line box to accommodate any taller `top` / `bottom` subtrees.
    let (mut line_top, mut line_bot) = root_bounds.unwrap_or((0.0, 0.0));
    for (st, lo, hi) in &subtrees {
        let sub_h = hi - lo;
        if sub_h > line_bot - line_top {
            match st {
                AlignSubtree::Top(_) => line_bot = line_top + sub_h,
                AlignSubtree::Bottom(_) => line_top = line_bot - sub_h,
                AlignSubtree::Root => {}
            }
        }
    }
    let line_height = (line_bot - line_top).max(0.0);

    let resolve_y = |st: &AlignSubtree, local_top: f32| -> f32 {
        match st {
            AlignSubtree::Root => local_top - line_top,
            AlignSubtree::Top(_) => {
                let lo = subtrees
                    .iter()
                    .find(|(s, _, _)| s == st)
                    .map(|(_, lo, _)| *lo)
                    .unwrap_or(0.0);
                local_top - lo
            }
            AlignSubtree::Bottom(_) => {
                let hi = subtrees
                    .iter()
                    .find(|(s, _, _)| s == st)
                    .map(|(_, _, hi)| *hi)
                    .unwrap_or(0.0);
                local_top + (line_height - hi)
            }
        }
    };

    let item_ys = item_local
        .iter()
        .map(|(st, top, _)| resolve_y(st, *top))
        .collect();
    let deco_ys = deco_local
        .iter()
        .map(|entry| entry.as_ref().map(|(st, top)| resolve_y(st, *top)))
        .collect();

    Some((item_ys, line_height, deco_ys))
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
            ((base_bl - up_bl) - 0.34 * 20.0).abs() < 0.2,
            "sup baseline raise expected ~6.8, got {}",
            base_bl - up_bl
        );
        assert!(
            ((down_bl - base_bl) - 0.2 * 20.0).abs() < 0.2,
            "sub baseline lower expected ~4.0, got {}",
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
            (top.dimensions.content.y - base.dimensions.content.y).abs() < 0.01,
            "text-top y={} should match parent font top {}",
            top.dimensions.content.y,
            base.dimensions.content.y
        );
        let parent_bottom = base.dimensions.content.y + 24.0;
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
        let base = lay("<div></div>").dimensions.content.height;
        let h = |html: &str| lay(html).dimensions.content.height - base;
        let one = h("<div>a</div>");
        let lines = |html: &str| (h(html) / one).round();
        assert_eq!(lines("<div>a<br>b</div>"), 2.0);
        assert_eq!(lines("<div>a<br><br>b</div>"), 3.0);
        assert_eq!(lines("<div>a<br></div>"), 1.0);
    }
}
