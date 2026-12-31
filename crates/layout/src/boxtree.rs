//! Box tree model + generation (§1.2, §2): `BoxKind`, `BoxStyleRef`,
//! `LayoutBox`, whitespace collapsing, and the anonymous-block rule.

use std::borrow::Cow;
use std::cell::RefCell;
use std::collections::HashMap;

use starfish_dom::{Document, NodeKind};
use starfish_style::{
    ComputedStyle, Content, Direction, Display, Float, Length, ListStylePosition, ListStyleType, NodeId, Position,
    PseudoElement, StyledTree, TextTransform, Viewport, Visibility, WhiteSpace, WritingMode,
};

use crate::dimensions::{Dimensions, EdgeSizes};

/// A box is out of flow if it floats or is absolutely/fixed positioned.
pub(crate) fn is_out_of_flow(s: &ComputedStyle) -> bool {
    s.float != Float::None || matches!(s.position, Position::Absolute | Position::Fixed)
}

/// A box participates in normal flow stacking iff it is not out of flow.
pub(crate) fn is_normal_flow(s: &ComputedStyle) -> bool {
    !is_out_of_flow(s)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BoxKind {
    /// Block-level box doing block layout (block children) or inline layout
    /// (inline children).
    BlockContainer,
    /// Inline-level box from a `display:inline` element.
    InlineBox,
    /// Atomic inline from a `display:inline-block` element; runs block layout
    /// internally, occupies its margin-box width as one unit on the line (§2.1).
    InlineBlock,
    /// Synthesized block wrapping a run of inline-level siblings (§2.3).
    AnonymousBlock,
    /// A run of text; carries the collapsed string + the parent element style.
    TextRun,
    /// One line produced by inline layout; children are its fragments.
    LineBox,
    /// List-item marker (bullet / ordinal); carries `text` like a `TextRun` but
    /// is never text-decorated (§3.2).
    Marker,
    /// A replaced element (`<img>`). Inline-level unless `replaced_block`
    /// (E88-M5), as are the other replaced kinds below; carries the raw `src`
    /// in `text` and its used size in `dimensions`; no children (E2-M4).
    Image,
    /// An inline replaced `<svg>` root. Carries the svg element's `NodeId` in
    /// `style`; its used size is in `dimensions`. Its DOM children are NOT
    /// turned into LayoutBoxes — the SVG painter walks the DOM subtree directly
    /// (E9-M1).
    Svg,
    /// A native text form control (`<input>` text-like, `<textarea>`,
    /// `<button>`). An atomic replaced-style box: carries the element's `NodeId`
    /// in `style`, no children built. The displayed text is resolved from the DOM
    /// at sizing (inline.rs) / paint (display.rs) time (E14-M1).
    FormControl,
    /// A `<video>`/`<audio>` element (E15-M3). An atomic inline replaced-style
    /// box with no children built: carries the `<video poster>` url in `text`
    /// (audio → `None`). Paints the poster image or a placeholder box.
    Media,
    /// A `<canvas>` element (E20-M1). An atomic inline replaced-style box with no
    /// children built: carries the canvas `NodeId` in `style`; its used size is in
    /// `dimensions` (HTML width/height attrs, default 300×150). Paint replays the
    /// recorded 2D ops into a backing pixmap and composites it into this box.
    Canvas,
    /// E61-M2: an `<iframe>`/`<embed>`/`<object>` element. An atomic inline
    /// replaced-style box with no children built (no cross-document loading):
    /// carries the `src` (iframe/embed) / `data` (object) URL label in `text`;
    /// its used size is the width/height attrs / CSS (default 300×150). Paint
    /// draws a bordered placeholder with the URL label centered.
    Embed,
}

/// A parsed SVG `viewBox="minX minY width height"` (E9-M1 §4).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ViewBox {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

/// Parse a `viewBox` attribute. `None` unless it is exactly four finite numbers
/// with a positive width and height (E9-M1 §4).
pub fn parse_view_box(s: Option<&str>) -> Option<ViewBox> {
    let s = s?;
    let n: Vec<f32> = s
        .split([',', ' ', '\t', '\n', '\r'])
        .filter(|t| !t.is_empty())
        .filter_map(|t| t.parse::<f32>().ok())
        .collect();
    if n.len() == 4 && n.iter().all(|v| v.is_finite()) && n[2] > 0.0 && n[3] > 0.0 {
        Some(ViewBox {
            x: n[0],
            y: n[1],
            w: n[2],
            h: n[3],
        })
    } else {
        None
    }
}

/// Back-reference to style. Elements point at their styled `NodeId`; anonymous
/// and line boxes inherit the containing block's style for font/color defaults.
#[derive(Debug, Clone, PartialEq)]
pub enum BoxStyleRef {
    /// A styled element: look up `styled.computed(node)`.
    Node(NodeId),
    /// Anonymous box: no DOM node. Inherit font/color from this element's style.
    Anonymous(NodeId),
    /// A `::before`/`::after` generated box: resolve via `styled.pseudo_style`
    /// keyed by the originating element + side (E7-M2).
    Generated { origin: NodeId, side: PseudoElement },
}

impl BoxStyleRef {
    /// The `NodeId` backing this ref (real element for `Node`, the inheriting
    /// element for `Anonymous`, the originating element for `Generated`).
    pub fn node(&self) -> NodeId {
        match self {
            BoxStyleRef::Node(id)
            | BoxStyleRef::Anonymous(id)
            | BoxStyleRef::Generated { origin: id, .. } => *id,
        }
    }
}

/// E160-M1: how an `<img>` without its picture is laid out: as an `inline-block` or a
/// block with its text in it, as in other browsers.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Missing {
    /// Its `width`, `height` and their limits count (they do not when it is `inline`).
    pub sized: bool,
    /// An icon of 16px is at its start.
    pub icon: bool,
}

/// The size of that icon.
const ICON: f32 = 16.0;

/// Turn the images of the tree that have no picture, and no size to stand empty with,
/// into boxes with their text. (Not when the tree is built: a picture may come, or go,
/// with nothing else changed.)
pub(crate) fn missing_images(b: &mut LayoutBox, doc: &Document, styled: &StyledTree, images: &dyn crate::ImageSource) {
    b.children.iter_mut().for_each(|c| missing_images(c, doc, styled, images));
    let BoxStyleRef::Node(id) = b.style else { return };
    if b.kind != BoxKind::Image || doc.tag_name(id) != Some("img") {
        return;
    }
    let Some(s) = styled.get(id) else { return };
    let marker = b.text.is_some() && s.list_style_image.as_deref() == b.text.as_deref();
    if marker || b.text.as_deref().is_some_and(|src| !images.missing(src)) {
        return;
    }
    let alt = doc.get_attribute(id, "alt");
    let text = alt.or_else(|| doc.get_attribute(id, "title")).unwrap_or("");
    if alt.is_none_or(str::is_empty) {
        let set = |l: &Length| !matches!(l, Length::Auto | Length::Content(_));
        let (w, h) = (set(&s.width), set(&s.height));
        let ratio = (w || h) && crate::inline::replaced_ratio(b, s, doc, images).is_some();
        if w && h || ratio || text.is_empty() && b.text.is_none() {
            return;
        }
    }
    if !text.is_empty() {
        let mut run = LayoutBox::new(BoxKind::TextRun, BoxStyleRef::Anonymous(id));
        run.text = Some(process_text(text, s.white_space));
        b.children = vec![run];
    }
    let icon = !text.is_empty() || alt.is_none() && doc.get_attribute(id, "src") != Some("");
    let sized = b.replaced_block || s.display != Display::Inline;
    b.missing = Some(Missing { sized, icon });
    b.kind = if b.replaced_block { BoxKind::BlockContainer } else { BoxKind::InlineBlock };
    (b.text, b.replaced_block) = (None, false);
}

impl Missing {
    /// The style `s` of the `<img>` as its box, with text or not, is laid out in it.
    fn style(self, s: &ComputedStyle, text: bool) -> ComputedStyle {
        let mut s = s.clone();
        // Its text is in lines, whatever it is.
        s.display = match s.display {
            Display::InlineFlex | Display::InlineGrid => Display::InlineBlock,
            Display::Flex | Display::Grid => Display::Block,
            display => display,
        };
        if !self.sized {
            s.box_sizing = starfish_style::BoxSizing::ContentBox;
            s.aspect_ratio = None;
            for l in [&mut s.width, &mut s.min_width, &mut s.max_width, &mut s.height, &mut s.min_height, &mut s.max_height] {
                *l = Length::Auto;
            }
        }
        if self.icon && text {
            s.text_indent = starfish_style::LengthPct::Px(ICON);
        } else if self.icon {
            // shortcut: with `box-sizing: border-box` the padding is in the 16px of a
            // block; add it when a page is found that shows it.
            for (size, min) in [(&s.width, &mut s.min_width), (&s.height, &mut s.min_height)] {
                if *size == Length::Auto {
                    *min = Length::Px(ICON);
                }
            }
        }
        s
    }
}

#[derive(Debug, Clone)]
pub struct LayoutBox {
    pub kind: BoxKind,
    pub style: BoxStyleRef,
    /// Text payload — `Some` iff `kind == TextRun`.
    pub text: Option<String>,
    pub dimensions: Dimensions,
    pub children: Vec<LayoutBox>,
    /// E31-M3: when this box is a subgrid, the parent grid's spanned column
    /// widths injected before layout, and (E108-M6) the gap between them and
    /// the names of the lines. `None` for a normal box.
    pub subgrid_cols: Option<crate::grid::SubTracks>,
    /// E201-M1: of a grid: its columns and rows as laid out.
    pub grid_tracks: Option<std::rc::Rc<[crate::grid::AxisTracks; 2]>>,
    /// E141-M3: the same of its rows.
    pub subgrid_rows: Option<crate::grid::SubTracks>,
    /// E56-M2: `initial-letter` drop-cap multiplier for a `::first-letter` run —
    /// the run's font-size is scaled by this factor (≈ size in lines). `None` =
    /// normal first-letter run.
    pub initial_letter_scale: Option<f32>,
    /// E88-M5: a replaced box (`Image`, `Svg`, …) whose `display` is
    /// block-level — laid out as a block box in normal flow, not on a line.
    pub replaced_block: bool,
    /// E115-M3: this block's inline content holds the first line of a block
    /// with `::first-line` (its own or an ancestor's): `layout_inline` lays
    /// that line out in the first-line styles.
    pub first_line: bool,
    /// E90-M3: whether this part of an inline box split around a block
    /// (`push_split`) drops its (left, right) edge — only the first part keeps
    /// the start edge and only the last the end edge.
    pub split_edges: (bool, bool),
    /// E91-M3: an out-of-flow box carried on a line by the inline pass (it was
    /// a child of an inline box): a float it placed, or an abs / fixed box whose
    /// margin-box origin is its static position (E108-M4: that one also among
    /// the children of a block).
    pub oof_on_line: bool,
    /// E132-M1: an abs / fixed child of a flex or grid container: the size of
    /// the area its static position is aligned in (from its margin-box origin)
    /// and where in it on each axis (0 left / top, 0.5 center, 1 right / bottom;
    /// E141-M4: when `safe`, the start edge, for one larger than the area).
    pub static_align: Option<(f32, f32, [(f32, Option<f32>); 2])>,
    /// E141-M4: an abs child of a grid with lines: the edges of its area from the
    /// grid's content box, (left, right) then (top, bottom); `None`: the
    /// padding edge; E208-M2: in the frame the grid was laid out in.
    pub(crate) grid_area: Option<(crate::grid::AreaEdges, crate::turn::Frame)>,
    /// E116-M3: past a line's `text-overflow` ellipsis: laid out, not painted
    /// (nor hit or selected).
    pub ellipsis_hidden: bool,
    /// E140-M2: on a `TextRun`: a fullwidth mark that `text-spacing-trim` sets
    /// half width (`ComputedStyle::run_features`).
    pub half: bool,
    /// E159-M2: the space on the line before this: the element whose text it is from,
    /// and how wide.
    pub space: Option<(NodeId, f32)>,
    /// E108-M4: the inline-level children its `LineBox`es were made from, for
    /// laying the box out again; only while a layout runs.
    pub(crate) source: Option<Vec<LayoutBox>>,
    /// E108-M4: on a grid item, the columns `start..end` it is in.
    pub(crate) grid_cols: Option<(usize, usize)>,
    /// E213-M5: on an item of grid lanes, the tracks it is in (Grid 3 §6.5).
    pub(crate) lanes: (usize, usize),
    /// E108-M4: laid out only to measure its content (`content_widths`): its
    /// own width properties act as `auto` / none.
    pub(crate) probe: bool,
    /// E108-M7: laid out only for the height of its content: its `height`,
    /// `min-height` and `max-height` are `auto`.
    pub(crate) auto_height: bool,
    /// E108-M7: the `display` of an anonymous part of a table.
    pub(crate) part: Option<Display>,
    /// E160-M1: an `<img>` without its picture that shows its text or an icon.
    pub missing: Option<Missing>,
    /// E108-M7: in a table with collapsed borders, the half of them this table
    /// or cell lays out with, in place of its style's.
    pub(crate) borders: Option<EdgeSizes>,
    /// E208-M4: what percentages of its margins and paddings are of, where that is not the
    /// width of its containing block, as in a box with lines across those around it.
    pub(crate) edge_base: Option<f32>,
    /// E108-M7: the borders to paint in place of the box's own: those of a
    /// table with collapsed borders (its cells have none), relative to its grid.
    pub border_lines: Option<Vec<crate::BorderLine>>,
    /// E209-M1: the columns of a table: groups first.
    pub columns: Vec<crate::ColumnBox>,
    /// E209-M2: a table cell that a collapsed column or row makes smaller than its content.
    pub(crate) cut: bool,
    /// E142-M3, E214-M2: the lines in its gaps.
    pub gap_lines: Vec<crate::GapLine>,
    /// E142-M3: a multi-column box laid out in rows that end where the columns
    /// around it do.
    pub(crate) in_rows: bool,
    /// E108-M7: the sizes of a table's captions above and below its grid (or beside it),
    /// which its backgrounds and borders leave out.
    pub(crate) captions: EdgeSizes,
    /// E108-M7: on a `<fieldset>`, its `<legend>`: how much higher that is than
    /// the border it stands on, and where the gap in the border is from the
    /// left border edge (start, width).
    pub legend: Option<(f32, f32, f32)>,
    /// E92-M2: the definite height of this box's containing block (CSS 2.1
    /// §10.5), set by the box laying it out; `None` = indefinite (percentage
    /// heights act as `auto`).
    pub cb_height: Option<f32>,
    /// E133-M2: an in-flow child of a block with `direction: rtl`.
    pub(crate) cb_rtl: bool,
    /// E203-M2: `justify-self` of a box in the flow: which part of the free space goes to
    /// its left, and whether it is `safe` or `unsafe`.
    pub(crate) justify: Option<crate::block::Align>,
    /// E94-M2: a `TextRun`'s text decorations also cover this much past its
    /// content box: the gap to the next run of the same decorating box on its
    /// line (CSS Text Decoration §2), set by the inline pass.
    pub deco_trail: f32,
    /// E95-M5: how many of the run's decorating boxes (outermost first, as in
    /// `ComputedStyle::decoration_boxes`) draw over `deco_trail`.
    pub deco_trail_boxes: u8,
    /// E159-M2: the space before the run that decorating boxes start with: how wide,
    /// and the first and the end of them (as in `deco_trail_boxes`).
    pub deco_lead: (f32, u8, u8),
    /// E108-M9: how far before and after the run (and its `deco_trail`) the text
    /// of the same element goes on: one line of dashes or waves is under all of it.
    pub deco_span: (f32, f32),
    /// How far before the run its outermost decorating box starts on the line:
    /// waves go on from there.
    pub deco_start: f32,
    /// E216-M1: on a `TextRun`, how far its emphasis marks are from it: ruby is between.
    pub mark_gap: f32,
    /// E216-M3: whether what is before and after the text of a `TextRun` on its line is space
    /// (some, also of its own).
    pub deco_blank: (bool, bool),
    /// E216-M3: see `deco::insets`.
    pub deco_ends: Option<crate::DecoEnds>,
    /// E216-M1: a column of ruby, and which child its base is.
    pub(crate) ruby_base: Option<usize>,
    /// E108-M4: on a `LineBox`, the width of the preserved spaces it starts with.
    pub(crate) lead: f32,
    /// E108-M7: on a `LineBox`, the baseline from its top.
    pub(crate) baseline: f32,
    /// E108-M7: on a block whose margins collapse with its children's, the
    /// margins at its edges; `None` when it lays its content out on its own.
    pub(crate) collapse: Option<crate::margins::Collapse>,
    /// E108-M4: on the root box and the `<body>`'s: the root element (see
    /// [`LayoutBox::overflow`]).
    pub(crate) window: Option<NodeId>,
    /// E103-M3: on the root [`crate::relayout`] returns, the box tree as it
    /// was before layout, for the next `relayout` to patch.
    pub(crate) unlaid: Option<Box<crate::cache::Unlaid>>,
    /// E108-M8: on the root, the boxes [`crate::pin`] moved, as they were.
    pub(crate) pins: Option<Box<crate::pin::Pins>>,
    /// E108-M6: how far [`crate::pin`] moved this sticky box; what it
    /// overflows is counted where it was.
    pub(crate) stuck: (f32, f32),
    /// E103-M4: on a box laid out as an in-flow child by a block's children
    /// loop, the floats its layout placed in the float context it was given.
    pub(crate) flow: Option<Box<[crate::float::PlacedFloat]>>,
    /// E133-M4: on such a box, how far below the top of its parent's content its
    /// top border edge was put.
    pub(crate) flow_top: f32,
    /// E103-M4: no absolutely / fixed positioned box in this subtree reads
    /// anything outside it (set by `layout_absolutes`, which then has
    /// nothing to do in it the next time).
    pub(crate) settled: bool,
}

impl LayoutBox {
    /// E108-M7: the box its background and borders are painted on: without the
    /// captions of a table, from the middle of the legend of a fieldset.
    pub fn painted_dimensions(&self) -> Dimensions {
        let mut d = self.dimensions;
        if let Some((extra, ..)) = self.legend {
            d.border.top -= extra;
            d.padding.top += extra / 2.0;
        }
        let c = self.captions;
        (d.content.x, d.content.y) = (d.content.x + c.left, d.content.y + c.top);
        d.content.width -= c.left + c.right;
        d.content.height -= c.top + c.bottom;
        d
    }

    /// E151-M18: how much higher than its own border the legend of a fieldset makes the
    /// top one, which a container that knows only the style takes for content.
    pub(crate) fn legend_extra(&self) -> f32 {
        self.legend.map_or(0.0, |l| l.0)
    }

    pub fn new(kind: BoxKind, style: BoxStyleRef) -> LayoutBox {
        LayoutBox {
            kind,
            style,
            text: None,
            dimensions: Dimensions::default(),
            children: Vec::new(),
            subgrid_cols: None,
            grid_tracks: None,
            subgrid_rows: None,
            initial_letter_scale: None, // E56-M2
            replaced_block: false,      // E88-M5
            first_line: false,          // E115-M3
            split_edges: (false, false),
            oof_on_line: false, // E91-M3
            static_align: None, // E132-M1
            grid_area: None,    // E141-M4
            ellipsis_hidden: false,
            half: false,
            space: None,
            source: None,
            cb_height: None,    // E92-M2
            cb_rtl: false,      // E133-M2
            justify: None,
            deco_trail: 0.0,    // E94-M2
            lead: 0.0,          // E108-M4
            baseline: 0.0,
            collapse: None,
            deco_trail_boxes: 0, // E95-M5
            deco_lead: (0.0, 0, 0),
            deco_span: (0.0, 0.0),
            deco_start: 0.0,
            mark_gap: 0.0,
            deco_blank: (false, false),
            deco_ends: None,
            ruby_base: None,
            unlaid: None,        // E103-M3
            pins: None,
            stuck: (0.0, 0.0),
            probe: false,        // E108-M4
            auto_height: false,
            part: None,
            missing: None,
            borders: None,
            edge_base: None,
            border_lines: None,
            columns: Vec::new(),
            cut: false,
            gap_lines: Vec::new(),
            in_rows: false,
            captions: EdgeSizes::default(),
            legend: None,
            grid_cols: None,     // E108-M4
            lanes: (0, 0),
            window: None,        // E108-M4
            flow: None,          // E103-M4
            flow_top: 0.0, // E133-M4
            settled: false,      // E103-M4
        }
    }

    /// E108-M4: the box as it was built, to measure: what its layout gives is
    /// then the same however often the box was laid out (a box no layout
    /// reaches, like the text in a table without cells, stays where it was
    /// moved to).
    pub(crate) fn fresh(&self) -> LayoutBox {
        let children = self.source.as_ref().unwrap_or(&self.children);
        LayoutBox {
            text: self.text.clone(),
            children: children.iter().map(LayoutBox::fresh).collect(),
            subgrid_cols: self.subgrid_cols.clone(),
            grid_tracks: self.grid_tracks.clone(),
            subgrid_rows: self.subgrid_rows.clone(),
            initial_letter_scale: self.initial_letter_scale,
            replaced_block: self.replaced_block,
            first_line: self.first_line,
            split_edges: self.split_edges,
            cb_height: self.cb_height,
            part: self.part,
            missing: self.missing,
            borders: self.borders,
            ..LayoutBox::new(self.kind, self.style.clone())
        }
    }

    /// True if this box is inline-level (participates in inline flow).
    pub(crate) fn is_inline_level(&self) -> bool {
        !self.replaced_block
            && matches!(
                self.kind,
                BoxKind::InlineBox
                    | BoxKind::InlineBlock
                    | BoxKind::TextRun
                    | BoxKind::Marker
                    | BoxKind::Image
                    | BoxKind::Svg
                    | BoxKind::FormControl
                    | BoxKind::Media
                    | BoxKind::Canvas
                    | BoxKind::Embed // E61-M2
            )
    }
}

/// Collapse runs of ASCII whitespace to a single U+0020 space. Leading/trailing
/// whitespace collapses to a single leading/trailing space, and whitespace-only
/// text to `" "` (kept here; build_children drops it next to blocks and inline
/// layout drops it at line edges).
pub(crate) fn collapse_ws(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut in_ws = false;
    let mut broken = false; // E211-M9: with a segment break in it
    for (i, c) in s.char_indices() {
        if c.is_ascii_whitespace() {
            in_ws = true;
            broken |= c == '\n';
        } else {
            if in_ws && !(broken && break_goes(&out, &s[i..])) {
                out.push(' ');
            }
            (in_ws, broken) = (false, false);
            out.push(c);
        }
    }
    if in_ws {
        out.push(' ');
    }
    out
}

/// E211-M9: whether a segment break between `a` and `b` goes without a space: beside a zero
/// width space, or between two wide characters but Hangul (CSS Text 3 §4.1.3).
// shortcut: within one text node; look at what is around it when a page has CJK text
// broken at the edge of an element.
fn break_goes(a: &str, b: &str) -> bool {
    let shown = |c: &char| {
        !matches!(c, '\u{AD}' | '\u{200C}'..='\u{200F}' | '\u{FE00}'..='\u{FE0F}' | '\u{E0100}'..='\u{E01EF}')
    };
    let wide = |c: char| {
        crate::inline::is_cjk(c)
            && !matches!(c, '\u{3130}'..='\u{318F}' | '\u{3200}'..='\u{321E}' | '\u{3260}'..='\u{327E}'
                | '\u{AC00}'..='\u{D7A3}' | '\u{FFA0}'..='\u{FFDC}')
    };
    match (a.chars().rev().find(shown), b.chars().find(shown)) {
        (Some(a), Some(b)) => a == '\u{200B}' || b == '\u{200B}' || wide(a) && wide(b),
        _ => false,
    }
}

/// Transform raw text-node content per `white-space` (E6-M3 §2). A preserved
/// `\n` is kept literal in the returned string; inline.rs splits on it for
/// forced breaks. Collapsing modes match the old `collapse_ws` behaviour.
fn process_text(raw: &str, ws: WhiteSpace) -> String {
    match ws {
        WhiteSpace::Normal | WhiteSpace::Nowrap => collapse_ws(raw),
        WhiteSpace::Pre | WhiteSpace::PreWrap | WhiteSpace::BreakSpaces => preserve_ws(raw),
        WhiteSpace::PreLine => collapse_ws_keep_newlines(raw),
    }
}

/// `pre`/`pre-wrap`/`break-spaces`: keep all whitespace verbatim, but normalize
/// `\r\n`/`\r` → `\n`. `\t` is PRESERVED (E22-M1 tab-size); inline layout
/// advances a preserved tab to the next tab stop.
fn preserve_ws(raw: &str) -> String {
    raw.replace("\r\n", "\n").replace('\r', "\n")
}

/// `pre-line`: collapse space runs but keep `\n` as a literal segment break.
/// Spaces are collapsed per `\n`-delimited segment; a space adjacent to a
/// segment break collapses away (edge spaces trimmed), matching `pre-line`'s
/// "collapse spaces, preserve newlines" behaviour (E6-M3 §2.2).
fn collapse_ws_keep_newlines(raw: &str) -> String {
    let normalized = raw.replace("\r\n", "\n").replace('\r', "\n");
    let last = normalized.matches('\n').count();
    // E120-M3: only the spaces next to a break go, not those at the text's ends.
    normalized
        .split('\n')
        .enumerate()
        .map(|(i, seg)| {
            let seg = collapse_ws(seg);
            let seg = if i > 0 { seg.trim_start() } else { &seg };
            if i < last { seg.trim_end() } else { seg }.to_string()
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Apply `text-transform` to a whole string in language `lang` (Unicode-correct;
/// length may change).
// shortcut: only Turkish and Azeri have case rules of their own here; Dutch
// `ij`, Greek accents and Lithuanian dots when a page needs them.
pub fn transform_text(s: &str, tt: TextTransform, lang: &str) -> String {
    transform_run(s, tt, lang, false)
}

/// E134-M1: [`transform_text`] on `s`, all or part of the DOM text node `id`,
/// with the style and language of its parent. A word that starts in an earlier
/// inline text node is not capitalized again.
pub fn transform_node_text(doc: &Document, styled: &StyledTree, id: NodeId, s: &str) -> String {
    let parent = doc.parent(id);
    let tt = parent.and_then(|p| styled.get(p)).map_or(TextTransform::None, |s| s.text_transform);
    let lang = parent.map_or("", |p| starfish_style::language(doc, p));
    let in_word = tt == TextTransform::Capitalize && in_word_before(doc, styled, id);
    transform_run(s, tt, lang, in_word)
}

fn transform_run(s: &str, tt: TextTransform, lang: &str, in_word: bool) -> String {
    // Not in a script other than theirs: `tr-Cyrl` (CSS Text 3, appendix E).
    let mut tags = lang.split('-');
    let turkic = tags.next().is_some_and(|l| ["tr", "az"].iter().any(|t| l.eq_ignore_ascii_case(t)))
        && tags.next().is_none_or(|t| t.len() != 4 || t.eq_ignore_ascii_case("latn"));
    match tt {
        TextTransform::None => s.to_string(),
        TextTransform::Uppercase if turkic => s.replace('i', "\u{130}").to_uppercase(),
        TextTransform::Uppercase => s.to_uppercase(),
        TextTransform::Lowercase if turkic => {
            let dotted = s.replace("I\u{307}", "i").replace('\u{130}', "i");
            dotted.replace('I', "\u{131}").to_lowercase()
        }
        TextTransform::Lowercase => s.to_lowercase(),
        TextTransform::Capitalize => capitalize(s, turkic, in_word),
    }
}

/// A typographic letter unit (CSS Text 3 §1.3): a letter or number; a symbol
/// with case (ⓐ) too.
fn is_letter_unit(c: char) -> bool {
    use unicode_properties::{GeneralCategoryGroup as G, UnicodeGeneralCategory};
    matches!(c.general_category_group(), G::Letter | G::Number) || c.is_alphabetic()
}

/// Whether `text-emphasis` marks `c`: not white space, controls, unassigned
/// code points (E105-M3b), nor, E134-M4, punctuation but for a few symbols
/// (CSS Text Decoration 3 §3.4).
pub fn takes_emphasis_mark(c: char) -> bool {
    use unicode_properties::{GeneralCategoryGroup as G, UnicodeGeneralCategory};
    match c.general_category_group() {
        G::Separator | G::Other => false,
        G::Punctuation => "#%‰‱٪؉؊&⁊@§¶⁋⁓〽﹟＃﹪％﹠＆﹫＠".contains(c),
        _ => true,
    }
}

/// Titlecase the first letter unit of each whitespace-delimited word; leave the
/// rest as authored (CSS `capitalize` does not lowercase the tail). `in_word`:
/// `s` continues a word that has its first letter already.
fn capitalize(s: &str, turkic: bool, mut in_word: bool) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        if ch.is_whitespace() {
            in_word = false;
            out.push(ch);
        } else if !in_word && is_letter_unit(ch) {
            in_word = true;
            match ch {
                'i' if turkic => out.push('\u{130}'),
                _ => push_titlecase(ch, &mut out),
            }
        } else {
            out.push(ch);
        }
    }
    out
}

/// E134-M1: the titlecase of `c`, which for a few letters is not the uppercase
/// (`char::to_titlecase` is unstable).
fn push_titlecase(c: char, out: &mut String) {
    match c {
        '\u{1c4}'..='\u{1c6}' => out.push('\u{1c5}'), // dž
        '\u{1c7}'..='\u{1c9}' => out.push('\u{1c8}'), // lj
        '\u{1ca}'..='\u{1cc}' => out.push('\u{1cb}'), // nj
        '\u{1f1}'..='\u{1f3}' => out.push('\u{1f2}'), // dz
        // Greek with iota subscript, and Georgian, which has no titlecase.
        '\u{1f80}'..='\u{1faf}' => out.extend(char::from_u32(c as u32 | 8)),
        '\u{1fb3}' | '\u{1fc3}' | '\u{1ff3}' => out.extend(char::from_u32(c as u32 + 9)),
        '\u{1fbc}' | '\u{1fcc}' | '\u{1ffc}' | '\u{10d0}'..='\u{10ff}' => out.push(c),
        _ => {
            // `ß` is `Ss`, but `ŉ` is `ʼN`.
            let mut upper = c.to_uppercase();
            let first = upper.next().unwrap_or(c);
            out.push(first);
            for rest in upper {
                match first.is_uppercase() {
                    true => out.extend(rest.to_lowercase()),
                    false => out.push(rest),
                }
            }
        }
    }
}

/// E134-M1: whether the text before the text node `id` in its inline
/// formatting context ends inside a word that has a letter unit.
// shortcut: generated content is not looked at; from the box tree when needed.
fn in_word_before(doc: &Document, styled: &StyledTree, id: NodeId) -> bool {
    let inline = |s: &ComputedStyle| matches!(s.display, Display::Inline | Display::Contents);
    let mut n = id;
    loop {
        while doc.prev_sibling(n).is_none() {
            let within = |s: &ComputedStyle| inline(s) && !is_out_of_flow(s);
            let up = doc.parent(n).filter(|&p| styled.get(p).is_some_and(within));
            let Some(p) = up else { return false };
            n = p;
        }
        n = doc.prev_sibling(n).unwrap_or(n);
        // Down to the last leaf in it.
        loop {
            match doc.kind(n) {
                NodeKind::Text(t) => {
                    let ends = t.chars().rev().find(|&c| c.is_whitespace() || is_letter_unit(c));
                    if let Some(c) = ends {
                        return !c.is_whitespace();
                    }
                }
                NodeKind::Element(e) => match styled.get(n) {
                    Some(s) if s.display == Display::None || is_out_of_flow(s) => {}
                    Some(s) if e.name == "br" || !inline(s) => return false,
                    _ => {
                        if let Some(last) = doc.last_child(n) {
                            n = last;
                            continue;
                        }
                    }
                },
                _ => {}
            }
            break;
        }
    }
}

/// Generate the box for one DOM node (and its subtree). `None` if the node
/// produces no box (display:none element, non-text non-element, or dropped
/// whitespace-only text).
fn build_node(
    doc: &Document,
    styled: &StyledTree,
    id: NodeId,
    parent_elem: NodeId,
    vp: Viewport,
    images: &dyn crate::ImageSource, // E53-M1: list-style-image availability
) -> Option<LayoutBox> {
    match doc.kind(id) {
        NodeKind::Text(raw) => {
            // Text inherits the parent element's white-space / text-transform.
            let ps = styled.get(parent_elem);
            let ws = ps.map(|s| s.white_space).unwrap_or(WhiteSpace::Normal);
            let text = transform_node_text(doc, styled, id, &process_text(raw, ws));
            // Drop a run that processed to nothing (empty in any mode).
            if text.is_empty() {
                return None;
            }
            let mut b = LayoutBox::new(BoxKind::TextRun, BoxStyleRef::Node(parent_elem));
            b.text = Some(text);
            Some(b)
        }
        NodeKind::Element(_) => {
            // E36-M1: <details> disclosure widget. Always shows its <summary>
            // (or a synthesized "Details" label) with a disclosure triangle
            // marker; shows its other children only when `open` is present.
            if doc.tag_name(id) == Some("details") {
                let display = styled.get(id).map(|s| s.display).unwrap_or(Display::Block);
                if display == Display::None {
                    return None;
                }
                return Some(build_details(doc, styled, id, vp, images));
            }
            // E56-M1: <ruby> annotation. Stacks the <rt> annotation row above the
            // base content row inside an atomic inline-block (rt first → on top).
            if doc.tag_name(id) == Some("ruby") {
                let display = styled.get(id).map(|s| s.display).unwrap_or(Display::InlineBlock);
                if display == Display::None {
                    return None;
                }
                return Some(build_ruby(doc, styled, id, vp, images));
            }
            // E107-M7: `<br>` is a forced line break: a text run holding one
            // preserved `\n`, which inline collection turns into a ForcedBreak.
            // E108-M4: whatever its `display`, as in browsers.
            if doc.tag_name(id) == Some("br")
                && styled.get(id).is_some_and(|s| s.display != Display::None)
            {
                let mut b = LayoutBox::new(BoxKind::TextRun, BoxStyleRef::Node(id));
                b.text = Some("\n".to_string());
                return Some(b);
            }
            // E211-M6: `<wbr>` is a zero width space, whatever its `display`.
            if doc.tag_name(id) == Some("wbr")
                && styled.get(id).is_some_and(|s| s.display != Display::None)
            {
                let mut b = LayoutBox::new(BoxKind::TextRun, BoxStyleRef::Node(id));
                b.text = Some("\u{200B}".to_string());
                return Some(b);
            }
            // E215-M6: `content: url()` of an element, once that is there.
            let content = styled.get(id).filter(|s| s.display != Display::None).map(|s| &s.content);
            if let Some(Content::Url(src)) = content.filter(|_| doc.parent(id) != Some(doc.root())) {
                if images.natural_size(src).is_some() {
                    let mut b = replaced_box(BoxKind::Image, id, styled);
                    b.text = Some(src.clone());
                    return Some(b);
                }
            }
            // Replaced element: <img> with a src → a leaf Image box (no children).
            if doc.is_image(id) {
                let display = styled.get(id).map(|s| s.display).unwrap_or(Display::Inline);
                if display == Display::None {
                    return None;
                }
                // E15-M2: responsive source selection (srcset/sizes/<picture>);
                // a plain `<img src=x>` resolves to `x` exactly as the raw
                // `get_attribute("src")` did. E108-M7: without one, an empty box.
                let mut b = replaced_box(BoxKind::Image, id, styled);
                let src = crate::responsive::image_key(doc, id, vp); // E145-M7
                // E108-M9
                b.text = src.map(|s| styled.get(id).map_or(s.clone(), |st| st.image_src(s)));
                return Some(b);
            }
            // Replaced element: <svg> → a leaf Svg box (no children built; the
            // SVG painter walks the DOM subtree directly, E9-M1 §3.1).
            if doc.tag_name(id) == Some("svg") {
                let display = styled.get(id).map(|s| s.display).unwrap_or(Display::Inline);
                if display == Display::None {
                    return None;
                }
                return Some(replaced_box(BoxKind::Svg, id, styled));
            }
            // Replaced media: <video>/<audio> → a leaf Media box (no children
            // built; the painter draws the poster or a placeholder, E15-M3).
            // `<video poster>` is carried in `text` (audio → None).
            if matches!(doc.tag_name(id), Some("video") | Some("audio")) {
                let display = styled.get(id).map(|s| s.display).unwrap_or(Display::Inline);
                if display == Display::None {
                    return None;
                }
                let mut b = replaced_box(BoxKind::Media, id, styled);
                if doc.tag_name(id) == Some("video") {
                    b.text = doc.get_attribute(id, "poster").map(str::to_string);
                }
                return Some(b);
            }
            // Replaced element: <canvas> → a leaf Canvas box (no children built;
            // paint replays the recorded 2D ops into a backing pixmap, E20-M1).
            if doc.tag_name(id) == Some("canvas") {
                let display = styled.get(id).map(|s| s.display).unwrap_or(Display::Inline);
                if display == Display::None {
                    return None;
                }
                return Some(replaced_box(BoxKind::Canvas, id, styled));
            }
            // E61-M2: replaced embedded content (`<iframe>`/`<embed>`/`<object>`)
            // → a leaf Embed box (no children built; no cross-document loading).
            // The painter draws a bordered placeholder with the URL label. The
            // label is `src` for iframe/embed, `data` for object (carried in
            // `text`). E99-M2: an `<iframe>` box shows its child document
            // instead (`paint/src/frames.rs`); layout is unchanged.
            if matches!(doc.tag_name(id), Some("iframe") | Some("embed") | Some("object")) {
                let display = styled.get(id).map(|s| s.display).unwrap_or(Display::Inline);
                if display == Display::None {
                    return None;
                }
                // E215-M3: (it has no size while the image is on its way, as an `<img>`).
                if let Some(src) = crate::responsive::embedded_image(doc, id) {
                    // (Those respect the orientation of the file whatever the style says.)
                    if !images.missing(src) {
                        let mut b = replaced_box(BoxKind::Image, id, styled);
                        b.text = Some(src.to_string());
                        return Some(b);
                    }
                }
                let attr = if doc.tag_name(id) == Some("object") {
                    "data"
                } else {
                    "src"
                };
                let mut b = replaced_box(BoxKind::Embed, id, styled);
                b.text = doc.get_attribute(id, attr).map(str::to_string);
                return Some(b);
            }
            // Native form control (`<input>` / `<textarea>` / `<button>` /
            // `<select>` / …): a leaf atomic replaced-style box, no children
            // built (E14-M1). hidden/image inputs return None from
            // form_control_kind, so they keep their default inline-block path.
            // E108-M7: a `<button>` lays its content out, like any other box.
            let button = doc.tag_name(id) == Some("button");
            if !button && crate::form::form_control_kind(doc, id).is_some() {
                let display = styled.get(id).map(|s| s.display).unwrap_or(Display::Inline);
                if display == Display::None {
                    return None;
                }
                return Some(replaced_box(BoxKind::FormControl, id, styled));
            }
            let style = styled.get(id);
            let display = style.map(|s| s.display).unwrap_or(Display::Inline);
            let mut kind = style.map_or(Some(BoxKind::InlineBox), box_kind)?;
            if button && kind == BoxKind::InlineBox {
                kind = BoxKind::InlineBlock;
            }
            let mut b = LayoutBox::new(kind, BoxStyleRef::Node(id));
            b.children = build_children(doc, styled, id, vp, images);
            // E35-M3: `::first-letter` splits the first typographic letter of this
            // block's first in-flow text into its own pseudo-styled run. Only for
            // block-level containers (the pseudo's host); no rule → no split →
            // byte-identical. Done before marker/::before/::after are prepended.
            // E115-M2: block containers only — not flex, grid or table
            // containers; inline-blocks and table cells too.
            if matches!(kind, BoxKind::BlockContainer | BoxKind::InlineBlock)
                && matches!(
                    display,
                    Display::Block
                        | Display::InlineBlock
                        | Display::FlowRoot
                        | Display::TableCell
                        | Display::TableCaption
                )
                && styled.pseudo(id, PseudoElement::FirstLetter).is_some()
            {
                apply_first_letter(&mut b.children, id, styled);
            }
            // E115-M3: the box whose lines hold this element's first line,
            // when it has first-line styles (`StyledTree::derive_first_lines`
            // gives them to the first in-flow block too, which marks itself).
            if matches!(kind, BoxKind::BlockContainer | BoxKind::InlineBlock)
                && styled.pseudo(id, PseudoElement::FirstLine).is_some()
            {
                let block = |c: &LayoutBox| {
                    c.kind == BoxKind::AnonymousBlock
                        || !c.is_inline_level() && !is_out_of_flow(&style_of(styled, c))
                };
                match b.children.iter().position(block) {
                    Some(i) if b.children[i].kind == BoxKind::AnonymousBlock => {
                        b.children[i].first_line = true
                    }
                    Some(_) => {}
                    None => b.first_line = true,
                }
            }
            // Flex/grid container: turn its in-flow children into items —
            // whitespace-only runs dropped, inline-level runs wrapped in
            // anonymous blocks so each becomes a block-level item (§2).
            if matches!(
                display,
                Display::Flex | Display::InlineFlex | Display::Grid | Display::InlineGrid
            ) {
                b.children = flexify_children(std::mem::take(&mut b.children), id);
            }
            // List-item marker: a synthetic Marker box on its first line.
            if is_list_item(styled, id) {
                if let Some(marker) = make_marker(doc, styled, id, images) {
                    insert_marker(id, &mut b.children, marker, styled, doc);
                }
            }
            Some(b)
        }
        _ => None,
    }
}

/// The box an element or a pseudo-element with style `s` generates.
fn box_kind(s: &ComputedStyle) -> Option<BoxKind> {
    Some(match s.display {
        Display::None => return None,
        // float/abs/fixed blockify to a block-level container (§2).
        _ if is_out_of_flow(s) => BoxKind::BlockContainer,
        Display::Block => BoxKind::BlockContainer,
        // A block-level flex container is a BlockContainer laid out by
        // the flex algorithm (dispatched on display in block.rs, §2).
        Display::Flex => BoxKind::BlockContainer,
        // A block-level grid container is a BlockContainer laid out by
        // the grid algorithm (dispatched on display in block.rs).
        Display::Grid => BoxKind::BlockContainer,
        Display::Inline => BoxKind::InlineBox,
        Display::InlineBlock => BoxKind::InlineBlock,
        // An inline-flex container is an atomic inline (inline-block)
        // laid out internally by the flex algorithm (§2).
        Display::InlineFlex => BoxKind::InlineBlock,
        // An inline-grid container is likewise an atomic inline laid out
        // internally by the grid algorithm.
        Display::InlineGrid => BoxKind::InlineBlock,
        // A block-level table container is a BlockContainer laid out by
        // the table algorithm (dispatched on display in block.rs, E7-M3).
        Display::Table => BoxKind::BlockContainer,
        // An inline-table is an atomic inline laid out by the table algo.
        Display::InlineTable => BoxKind::InlineBlock,
        // Internal table structure boxes are block containers; the table
        // algorithm walks them and positions their cells directly.
        Display::TableRowGroup | Display::TableHeaderGroup | Display::TableFooterGroup => BoxKind::BlockContainer,
        Display::TableCaption => BoxKind::BlockContainer,
        // E108-M7: only their widths are used.
        Display::TableColumn | Display::TableColumnGroup => return None,
        Display::TableRow => BoxKind::BlockContainer,
        Display::TableCell => BoxKind::BlockContainer,
        // E34-M1: `display:contents` is spliced away in build_children;
        // reaching here means it slipped through (e.g. the root element
        // is contents) — fall back to a block container, not a broken box.
        Display::Contents => BoxKind::BlockContainer,
        // E34-M2: `display:flow-root` is a block-level container laid
        // out by the block algorithm; it always establishes a new BFC
        // (handled in block.rs::layout_block_children).
        Display::FlowRoot => BoxKind::BlockContainer,
    })
}

/// E88-M5: a leaf replaced box for element `id`, block-level when its
/// `display` is, or when it floats or is abs/fixed (E90-M4: blockified and
/// taken out of flow like any box). An in-flow block-level one inside an inline
/// box is split out of it (E90-M3 `push_split`); an out-of-flow one inside an
/// inline box is carried on its line by the inline pass (E91-M3).
fn replaced_box(kind: BoxKind, id: NodeId, styled: &StyledTree) -> LayoutBox {
    let mut b = LayoutBox::new(kind, BoxStyleRef::Node(id));
    b.replaced_block = styled.get(id).is_some_and(|s| {
        is_out_of_flow(s)
            || matches!(
                s.display,
                Display::Block | Display::Flex | Display::Grid | Display::Table | Display::FlowRoot
            )
    });
    b
}

// E36-M1: build the box for a `<details>` disclosure widget: its summary (the
// first `<summary>` element child — E108-M7: a list item — or a synthesized
// "Details" label) and, when the `open` attribute is present, the rest.
fn build_details(
    doc: &Document,
    styled: &StyledTree,
    id: NodeId,
    vp: Viewport,
    images: &dyn crate::ImageSource, // E53-M1
) -> LayoutBox {
    let is_open = doc.get_attribute(id, "open").is_some();
    let summary_child = doc
        .composed_children(id)
        .into_iter()
        .find(|&c| doc.tag_name(c) == Some("summary"));
    let mut b = LayoutBox::new(BoxKind::BlockContainer, BoxStyleRef::Node(id));
    match summary_child {
        Some(s) => b.children.extend(build_node(doc, styled, s, id, vp, images)),
        None => {
            let mut anon = LayoutBox::new(BoxKind::BlockContainer, BoxStyleRef::Anonymous(id));
            let mut label = LayoutBox::new(BoxKind::TextRun, BoxStyleRef::Anonymous(id));
            label.text = Some(if is_open { "\u{25BC} Details" } else { "\u{25B6} Details" }.to_string());
            anon.children.push(label);
            b.children.push(anon);
        }
    }

    // The remaining (non-summary) children render only when `open`.
    if is_open {
        for child in doc.composed_children(id) {
            if Some(child) == summary_child {
                continue;
            }
            // Drop whitespace-only text between block siblings (mirrors
            // build_children's collapsing for the common-case flow).
            if let NodeKind::Text(t) = doc.kind(child) {
                let ws = styled
                    .get(id)
                    .map(|s| s.white_space)
                    .unwrap_or(WhiteSpace::Normal);
                if ws.collapses() {
                    let collapsed = collapse_ws(t);
                    if collapsed.is_empty() || collapsed == " " {
                        let prev_inline =
                            b.children.last().map(|c| c.is_inline_level()).unwrap_or(false);
                        if collapsed.is_empty() || !prev_inline {
                            continue;
                        }
                    }
                }
            }
            if let Some(cb) = build_node(doc, styled, child, id, vp, images) {
                b.children.push(cb);
            }
        }
        b.children = wrap_anonymous_blocks(std::mem::take(&mut b.children), id, styled);
    }
    b
}

// E56-M1: build the box for a `<ruby>` annotation: rows of an atomic
// inline-block, the `<rt>` annotation first (rendered on top, smaller via the UA
// `rt{font-size:50%}` rule), then the base content. The rows inherit the ruby's
// `text-align:center`, so each centers over the wider row's column; the
// inline-block shrink-wraps to that width. `<rp>` fallback parens are dropped.
// E141-M5: with more than one base the ruby is an inline box of such columns: a
// base and the annotation at its place in the `<rt>`s that follow, or in each
// `<rtc>` (one further up for each); an `<rtc>` without `<rt>` is over them all.
// What floats in any of them is beside the ruby.
fn build_ruby(
    doc: &Document,
    styled: &StyledTree,
    id: NodeId,
    vp: Viewport,
    images: &dyn crate::ImageSource,
) -> LayoutBox {
    let tag = |n: NodeId| doc.tag_name(n);
    let build = |n: NodeId| build_node(doc, styled, n, id, vp, images);
    let mut out: Vec<LayoutBox> = Vec::new();
    // The bases and rows of annotations up to the next base after them, then the
    // annotations over all of these.
    type Rows = Vec<Vec<LayoutBox>>;
    let (mut bases, mut rows) = (Rows::new(), Rows::new());
    let mut over: Vec<LayoutBox> = Vec::new();
    let below = styled.get(id).is_some_and(|s| s.ruby_under() != (s.writing_mode == WritingMode::VerticalLr));
    let column = |rows: Vec<LayoutBox>, mut base: Vec<LayoutBox>| {
        let mut column = LayoutBox::new(BoxKind::InlineBlock, BoxStyleRef::Anonymous(id));
        column.children = rows;
        // An annotation that says the same as its base is not shown (§2.3.2), nor
        // is a collapsed one.
        let text = text_in(&base);
        for row in &mut column.children {
            let gone = style_of(styled, row).visibility == Visibility::Collapse;
            if gone || !text.is_empty() && text_in(&row.children) == text {
                row.children.clear();
            }
        }
        if base.is_empty() {
            // (It has the height of a line all the same.)
            let mut blank = LayoutBox::new(BoxKind::TextRun, BoxStyleRef::Anonymous(id));
            blank.text = Some("\u{200b}".to_string());
            base.push(blank);
        }
        let mut last = LayoutBox::new(BoxKind::AnonymousBlock, BoxStyleRef::Anonymous(id));
        last.children = base;
        // E216-M1: in `vertical-lr` lines go on to the right, where `over` is.
        let at = if below { 0 } else { column.children.len() };
        if below {
            column.children.reverse();
        }
        column.children.insert(at, last);
        column.ruby_base = Some(at);
        column
    };
    let mut end = |bases: &mut Rows, rows: &mut Rows, over: &mut Vec<LayoutBox>| {
        let [mut bases, rows] = [bases, rows].map(std::mem::take);
        let over = std::mem::take(over);
        let mut parts: Vec<LayoutBox> = if rows.is_empty() {
            bases.into_iter().flatten().collect()
        } else {
            let n = rows.iter().map(Vec::len).fold(bases.len(), usize::max);
            bases.resize_with(n, Vec::new);
            let mut rows: Vec<_> = rows.into_iter().rev().map(Vec::into_iter).collect();
            let mut next = || rows.iter_mut().filter_map(Iterator::next).collect();
            bases.into_iter().map(|base| column(next(), base)).collect()
        };
        if !over.is_empty() {
            parts = vec![column(over.into_iter().rev().collect(), parts)];
        }
        out.extend(parts);
    };
    let flat = |c: NodeId| {
        let parts = if tag(c) == Some("rbc") { doc.composed_children(c) } else { Vec::new() };
        let many = parts.iter().filter(|&&c| tag(c) == Some("rb")).count() > 1;
        if many { parts } else { vec![c] }
    };
    // Whether a `<rt>` goes on with a row, other content with a base.
    let (mut in_row, mut in_base) = (false, false);
    let mut space = None; // white space between two bases
    for child in doc.composed_children(id).into_iter().flat_map(flat) {
        match tag(child) {
            Some("rp") => {} // parenthesis fallback: not rendered
            Some("rt") => {
                if !std::mem::replace(&mut in_row, true) {
                    rows.push(Vec::new());
                }
                rows.last_mut().into_iter().for_each(|row| row.extend(build(child)));
            }
            Some("rtc") => {
                in_row = false;
                let rts = doc.composed_children(child).into_iter();
                let row: Vec<_> = rts.filter(|&c| tag(c) == Some("rt")).filter_map(build).collect();
                match row.is_empty() {
                    true => over.extend(build(child)),
                    false => rows.push(row),
                }
            }
            of => {
                let Some(mut b) = build(child) else { continue };
                inlinize(&mut b, styled);
                let annotated = !rows.is_empty() || !over.is_empty();
                let blank = b.text.as_ref().is_some_and(|t| t.trim().is_empty());
                if blank && b.kind == BoxKind::TextRun {
                    space = Some(b).filter(|_| !annotated && !bases.is_empty());
                    continue;
                }
                if annotated {
                    end(&mut bases, &mut rows, &mut over);
                    (in_row, in_base) = (false, false);
                }
                if let (Some(space), Some(base)) = (space.take(), bases.last_mut()) {
                    base.push(space);
                }
                let own = of == Some("rb");
                match bases.last_mut().filter(|_| in_base && !own) {
                    Some(base) => base.push(b),
                    None => bases.push(vec![b]),
                }
                in_base = !own;
            }
        }
    }
    end(&mut bases, &mut rows, &mut over);
    let mut floats = Vec::new();
    take_floats(&mut out, styled, &mut floats);
    out.splice(0..0, floats);
    let is_column = |b: &LayoutBox| b.style == BoxStyleRef::Anonymous(id) && b.text.is_none();
    let one = matches!(&out[..], [b] if is_column(b));
    let kind = if one { BoxKind::InlineBlock } else { BoxKind::InlineBox };
    let mut b = LayoutBox::new(kind, BoxStyleRef::Node(id));
    if one {
        let column = out.remove(0);
        (b.children, b.ruby_base) = (column.children, column.ruby_base);
    } else {
        b.children = out;
    }
    b
}

/// E141-M5: the text of `boxes` and what is in them.
fn text_in(boxes: &[LayoutBox]) -> String {
    let own = |b: &LayoutBox| b.text.clone().unwrap_or_default() + &text_in(&b.children);
    boxes.iter().map(own).collect()
}

/// E141-M5: move the floats in `boxes`, a ruby's, to `out`.
fn take_floats(boxes: &mut Vec<LayoutBox>, styled: &StyledTree, out: &mut Vec<LayoutBox>) {
    let mut at = 0;
    while at < boxes.len() {
        let b = &mut boxes[at];
        if matches!(b.style, BoxStyleRef::Node(_)) && b.kind != BoxKind::TextRun {
            let s = style_of(styled, b);
            let abs = matches!(s.position, Position::Absolute | Position::Fixed);
            if s.float != Float::None && !abs {
                out.push(boxes.remove(at));
                continue;
            }
        }
        take_floats(&mut b.children, styled, out);
        at += 1;
    }
}

/// E141-M5: a block in a ruby base is on its line (CSS Ruby §2.1.2).
fn inlinize(b: &mut LayoutBox, styled: &StyledTree) {
    match b.kind {
        BoxKind::InlineBox => b.children.iter_mut().for_each(|c| inlinize(c, styled)),
        BoxKind::BlockContainer if is_normal_flow(&style_of(styled, b)) => {
            b.kind = BoxKind::InlineBlock;
        }
        _ => {}
    }
}

/// Build the generated box for `id`'s `::before`/`::after` (E136-M4: what is in
/// it when it is `display: contents`), or nothing if
/// no pseudo was generated (no side-table entry) or the pseudo is `display:none`
/// (E7-M2). The box is of its `display` (E108-M4) and carries a single `TextRun`
/// with the content string; an empty string still yields a box (for bg/border).
fn make_pseudo(styled: &StyledTree, id: NodeId, side: PseudoElement) -> Vec<LayoutBox> {
    let entry = styled.pseudo(id, side.clone());
    let Some((kind, (pstyle, text))) = entry.and_then(|e| Some((box_kind(&e.0)?, e))) else {
        return Vec::new();
    };
    let boxes = |gen: LayoutBox| match pstyle.display {
        Display::Contents => gen.children,
        _ => vec![gen],
    };
    let mut gen = LayoutBox::new(
        kind,
        BoxStyleRef::Generated {
            origin: id,
            side: side.clone(),
        },
    );
    // E53-M2: `content: url(...)` → the pseudo wraps an image replaced box whose
    // src is the (already quote-stripped) url carried in `text`.
    if matches!(pstyle.content, Content::Url(_)) {
        let mut img = LayoutBox::new(
            BoxKind::Image,
            BoxStyleRef::Generated {
                origin: id,
                side,
            },
        );
        img.text = Some(text.clone());
        gen.children.push(img);
        return boxes(gen);
    }
    if !text.is_empty() {
        let mut run = LayoutBox::new(
            BoxKind::TextRun,
            BoxStyleRef::Generated { origin: id, side },
        );
        // E120-M3: `white-space` applies to generated text (a `\A` too).
        run.text = Some(process_text(text, pstyle.white_space));
        gen.children.push(run);
    }
    if matches!(pstyle.display, Display::Flex | Display::Grid | Display::InlineFlex | Display::InlineGrid) {
        gen.children = flexify_children(gen.children, id);
    }
    boxes(gen)
}

// E35-M3: split the first typographic letter of a block's first in-flow text
// into its own `TextRun` styled by the `::first-letter` pseudo. Walks `children`
// in document order, descending into inline boxes, to find the first `TextRun`
// with a non-whitespace char; skips leading whitespace-only runs and
// Marker/replaced boxes. Returns `true` once a split has been performed so the
// recursion stops. E115-M1: the span of `first_letter_span`. Bounded
// recursion via `depth`.
fn apply_first_letter(children: &mut Vec<LayoutBox>, origin: NodeId, styled: &StyledTree) {
    // E56-M2: if the first-letter pseudo declares `initial-letter: <n>`, the
    // generated run is a drop cap — its font is scaled by `n` so the glyph spans
    // ~n lines. `None` (no `initial-letter`) leaves the run untouched (E35).
    let pstyle = styled.pseudo_style(origin, PseudoElement::FirstLetter);
    let scale = pstyle.and_then(|s| s.initial_letter);
    // E115-M2: a floated first letter is a block, else an inline box (its
    // background, border and padding); its text is a run inside.
    let kind = match pstyle.map(|s| s.float) {
        Some(f) if f != Float::None => BoxKind::BlockContainer,
        _ => BoxKind::InlineBox,
    };
    first_letter_walk(children, origin, 0, scale, kind, styled);
}

fn first_letter_walk(
    children: &mut Vec<LayoutBox>,
    origin: NodeId,
    depth: usize,
    scale: Option<f32>, // E56-M2: drop-cap font multiplier, if any
    kind: BoxKind,
    styled: &StyledTree,
) -> bool {
    if depth > 32 {
        return false;
    }
    let mut i = 0;
    while i < children.len() {
        match children[i].kind {
            BoxKind::TextRun => {
                let text = children[i].text.clone().unwrap_or_default();
                // E115-M1: no letter in this run (white space, or punctuation
                // alone): look further, as Chrome does.
                let span = first_letter_span(&text);
                // E115-M2: a preserved line break (`<br>`, `pre`) before any
                // letter ends the first line: no first letter
                // (`first-letter-selector-005`).
                if text[..span.map_or(text.len(), |s| s.0)].contains('\n') {
                    return true;
                }
                let Some((start, end)) = span else {
                    i += 1;
                    continue;
                };
                let (lead, first, rest) =
                    (&text[..start], text[start..end].to_string(), &text[end..]);
                let side = PseudoElement::FirstLetter;
                let mut run = LayoutBox::new(
                    BoxKind::TextRun,
                    BoxStyleRef::Generated {
                        origin,
                        side: side.clone(),
                    },
                );
                run.text = Some(first);
                run.initial_letter_scale = scale; // E56-M2
                let mut fl = LayoutBox::new(kind, BoxStyleRef::Generated { origin, side });
                fl.children.push(run);
                // The run splits into [leading white space][letter][rest], each
                // part present only when not empty.
                let mut parts = Vec::with_capacity(3);
                if !lead.is_empty() {
                    let mut l = children[i].clone();
                    l.text = Some(lead.to_string());
                    parts.push(l);
                }
                parts.push(fl);
                if !rest.is_empty() {
                    let mut r = children[i].clone();
                    r.text = Some(rest.to_string());
                    parts.push(r);
                }
                children.splice(i..=i, parts);
                return true;
            }
            // E115-M2: a first letter made for an element inside (its own
            // `::first-letter`) ends the search.
            _ if matches!(
                children[i].style,
                BoxStyleRef::Generated {
                    side: PseudoElement::FirstLetter,
                    ..
                }
            ) =>
            {
                return true;
            }
            // Markers and out-of-flow boxes are not on the line: skip them.
            BoxKind::Marker => i += 1,
            k if k != BoxKind::AnonymousBlock
                && is_out_of_flow(&style_of(styled, &children[i])) =>
            {
                i += 1
            }
            // Descend into inline structure, and (E115-M2) into the in-flow
            // block that holds the first line.
            BoxKind::InlineBox | BoxKind::AnonymousBlock | BoxKind::BlockContainer => {
                if first_letter_walk(
                    &mut children[i].children,
                    origin,
                    depth + 1,
                    scale,
                    kind,
                    styled,
                ) {
                    return true;
                }
                i += 1;
            }
            // E115-M2: an image or another atomic inline before any letter:
            // there is no first letter (`first-letter-selector-002`).
            _ if children[i].is_inline_level() => return true,
            _ => i += 1,
        }
    }
    false
}

/// E115-M1: the byte span of the `::first-letter` text in `text`: after
/// leading white space, any punctuation (Ps, Pe, Pi, Pf, Po), one letter with
/// its combining marks, then any punctuation; the punctuation alone when it
/// ends the text; `None` for white space only, or punctuation then a space
/// (Chrome's `FirstLetterLength`).
// shortcut: a letter is one char plus its marks, not a full grapheme cluster
// (emoji ZWJ sequences, Hangul jamo); use a segmenter when a test needs it.
fn first_letter_span(text: &str) -> Option<(usize, usize)> {
    use unicode_properties::{GeneralCategory as G, UnicodeGeneralCategory};
    let punct = |c: char| {
        matches!(
            c.general_category(),
            G::OpenPunctuation
                | G::ClosePunctuation
                | G::InitialPunctuation
                | G::FinalPunctuation
                | G::OtherPunctuation
        )
    };
    let mark = |c: char| {
        matches!(
            c.general_category(),
            G::NonspacingMark | G::SpacingMark | G::EnclosingMark
        )
    };
    let space = |c: char| c.is_whitespace() && c != '\u{a0}';
    let mut it = text.char_indices().peekable();
    while it.next_if(|&(_, c)| space(c)).is_some() {}
    let start = it.peek()?.0;
    while it.next_if(|&(_, c)| punct(c)).is_some() {}
    // Punctuation that ends the run is the whole first letter
    // (`first-letter-with-span`: `<span>"</span>abc`).
    if it.peek().is_none() {
        return (start < text.len()).then_some((start, text.len()));
    }
    it.next_if(|&(_, c)| !space(c))?;
    while it.next_if(|&(_, c)| mark(c) || punct(c)).is_some() {}
    Some((start, it.peek().map_or(text.len(), |&(b, _)| b)))
}

/// Whether an element has a list marker.
pub(crate) fn is_list_item(styled: &StyledTree, id: NodeId) -> bool {
    styled.get(id).is_some_and(|s| s.list_item)
}

/// Put list item `li`'s marker first on its first line: before its children when
/// they are all inline-level, else into its first block — one split out of an
/// inline child (E91-M3, `<li><a><div>`) or E93-M4 its own (`<li><div>`) —
/// down to the first plain block running inline layout. E108-M7: an inside
/// marker before a block has a line of its own.
// shortcut: a first block that is not a plain block (flex, table, a
// nested list item) gets no marker; hang it beside that box when pages need it.
fn insert_marker(
    li: NodeId,
    children: &mut Vec<LayoutBox>,
    marker: LayoutBox,
    styled: &StyledTree,
    doc: &Document,
) {
    let inside = style_of(styled, &marker).list_style_position == ListStylePosition::Inside;
    let mut children = children;
    loop {
        if children.iter().all(LayoutBox::is_inline_level) {
            children.insert(0, marker);
            return;
        }
        // E151-M2: not in a block without a line, unless there are only such.
        let place = |c: &LayoutBox| !(rides_line(c, styled) || !inside && blank(c));
        let first = children.iter().position(|c| place(c) && (inside || !no_line(c, styled)));
        let Some(at) = first.or_else(|| children.iter().position(place)) else { return };
        let first = &children[at];
        let plain_block = match first.kind {
            BoxKind::AnonymousBlock => first.part.is_none(),
            BoxKind::BlockContainer if !inside => {
                let s = style_of(styled, first);
                // E151-M2: (the marker of a `<summary>` is inside, beside this one).
                let summary = || doc.tag_name(first.style.node()) == Some("summary");
                s.display == Display::Block && (!s.list_item || summary())
            }
            _ => false,
        };
        if plain_block {
            children = &mut children[at].children;
        } else if inside {
            let mut line = LayoutBox::new(BoxKind::AnonymousBlock, BoxStyleRef::Anonymous(li));
            line.children.push(marker);
            children.insert(0, line);
            return;
        } else {
            return;
        }
    }
}

/// E151-M2: a block with nothing in it that makes a line.
fn no_line(b: &LayoutBox, styled: &StyledTree) -> bool {
    let block = b.kind == BoxKind::BlockContainer && !b.replaced_block;
    let inside = |c: &LayoutBox| blank(c) || no_line(c, styled);
    block && !is_list_item(styled, b.style.node()) && b.children.iter().all(inside)
}

/// E108-M7: an anonymous block of nothing but white space and empty inline boxes.
// shortcut: one with an edge to show (a border) counts, too.
fn blank(b: &LayoutBox) -> bool {
    match b.kind {
        BoxKind::AnonymousBlock | BoxKind::InlineBox => b.children.iter().all(blank),
        BoxKind::TextRun => b.text.as_deref().is_none_or(|t| t.trim().is_empty()),
        _ => false,
    }
}

/// Build the marker box (text payload), or `None` if `list-style-type: none`.
fn make_marker(
    doc: &Document,
    styled: &StyledTree,
    li: NodeId,
    images: &dyn crate::ImageSource, // E53-M1
) -> Option<LayoutBox> {
    let st = styled.get(li)?;
    // E53-M1: `list-style-image: url(...)` uses the image as the marker when it
    // decoded; an absent/undecodable image falls through to the text marker. The
    // marker keeps `BoxKind::Marker` (so it's still hung in the gutter) but its
    // `text` carries the url — equal to `list_style_image`, which is how the
    // inline pass recognizes an image marker and sizes/paints it as an image.
    if let Some(src) = &st.list_style_image {
        if images.intrinsic_size(src).is_some() {
            let mut m = LayoutBox::new(BoxKind::Marker, BoxStyleRef::Node(li));
            m.text = Some(src.to_string());
            return Some(m);
        }
    }
    // E42-M3: a custom `@counter-style` named by `list-style-type` formats the
    // ordinal with its symbols + prefix/suffix, overriding the built-in keyword.
    let label = if let Some(cs) = &st.list_style_custom {
        cs.format_marker(ordinal_of(doc, styled, li))
    } else {
        match st.list_style_type {
            ListStyleType::None => return None,
            ListStyleType::Disc => "\u{2022}".to_string(), // •
            ListStyleType::Circle => "\u{25E6}".to_string(), // ◦
            ListStyleType::Square => "\u{25AA}".to_string(), // ▪
            // Of those the fonts have the black ones.
            ListStyleType::DisclosureOpen => "\u{25BC} ".to_string(), // ▼
            ListStyleType::DisclosureClosed if st.direction == Direction::Rtl => " \u{25C0}".to_string(),
            ListStyleType::DisclosureClosed => "\u{25B6} ".to_string(), // ▶
            ListStyleType::Counter(kind) => {
                format!("{}.", starfish_style::format_counter(ordinal_of(doc, styled, li), kind))
            }
        }
    };
    // E35-M1: a `::marker` rule on this list item styles the marker box (read via
    // BoxStyleRef::Generated → styled.pseudo_style) and, with a `content` string,
    // replaces the bullet/ordinal text. No `::marker` rule → byte-identical path.
    let (style_ref, text) = match styled.pseudo(li, PseudoElement::Marker) {
        Some((_, content)) => {
            let text = if content.is_empty() {
                label
            } else {
                content.clone()
            };
            (
                BoxStyleRef::Generated {
                    origin: li,
                    side: PseudoElement::Marker,
                },
                text,
            )
        }
        None => (BoxStyleRef::Node(li), label),
    };
    let mut m = LayoutBox::new(BoxKind::Marker, style_ref);
    m.text = Some(text);
    Some(m)
}

/// E143-M7: the list items of `owner` in tree order: also those in elements
/// between them and it, but not those of a list in there.
fn list_items(doc: &Document, styled: &StyledTree, owner: NodeId, out: &mut Vec<NodeId>) {
    for c in doc.children(owner) {
        if is_list_item(styled, c) {
            out.push(c);
        } else if !is_list(doc, c) && styled.get(c).is_some_and(|s| s.display != Display::None) {
            list_items(doc, styled, c, out);
        }
    }
}

fn is_list(doc: &Document, id: NodeId) -> bool {
    matches!(doc.tag_name(id), Some("ol" | "ul" | "menu"))
}

/// The numbers of the items of a list, and the last one.
type Numbers = (HashMap<NodeId, i32>, i32);

thread_local! {
    /// E146-M9: by list, those a build of boxes has asked for: `None` between two.
    static NUMBERS: RefCell<Option<HashMap<NodeId, Numbers>>> = const { RefCell::new(None) };
}

#[cfg(test)]
thread_local! {
    /// How many lists were numbered.
    pub(crate) static NUMBERED: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// Keeps the numbers of the lists while it lives: neither the document nor the styles
/// change then.
struct KeepNumbers;

impl KeepNumbers {
    fn new() -> KeepNumbers {
        NUMBERS.set(Some(HashMap::new()));
        KeepNumbers
    }
}

impl Drop for KeepNumbers {
    fn drop(&mut self) {
        NUMBERS.set(None);
    }
}

/// The number of list item `li` in its list ([`numbers_of`]).
// shortcut: only the markers know that counter, `content: counter(list-item)` does
// not; and an item inside another one (a `<summary>`) does not count for those after.
fn ordinal_of(doc: &Document, styled: &StyledTree, li: NodeId) -> i32 {
    // E143-M7: its list owner, else its parent.
    let list = std::iter::successors(doc.parent(li), |&n| doc.parent(n)).find(|&n| is_list(doc, n));
    let Some(parent) = list.or_else(|| doc.parent(li)) else {
        return 1;
    };
    // E151-M2: inside another item it counts on from that one's number.
    let around = std::iter::successors(doc.parent(li), |&n| doc.parent(n));
    let mut around = around.take_while(|&n| n != parent);
    if let Some(outer) = around.find(|&n| is_list_item(styled, n)) {
        return ordinal_of(doc, styled, outer).saturating_add(step(doc, styled, parent, li));
    }
    let of = |(numbers, last): &Numbers| *numbers.get(&li).unwrap_or(last);
    let known = NUMBERS.with_borrow(|kept| Some(of(kept.as_ref()?.get(&parent)?)));
    known.unwrap_or_else(|| {
        let numbers = numbers_of(doc, styled, parent);
        let n = of(&numbers);
        NUMBERS.with_borrow_mut(|kept| kept.as_mut().map(|k| k.insert(parent, numbers)));
        n
    })
}

fn is_reversed(doc: &Document, list: NodeId) -> bool {
    doc.tag_name(list) == Some("ol") && doc.get_attribute(list, "reversed").is_some()
}

/// The sum of what `of` says of the counter `list-item`.
fn own(of: &[(String, i32)]) -> Option<i32> {
    of.iter().filter(|c| c.0 == "list-item").map(|c| c.1).reduce(i32::saturating_add)
}

/// By how much `item` of `list` changes the counter.
fn step(doc: &Document, styled: &StyledTree, list: NodeId, item: NodeId) -> i32 {
    let set = styled.get(item).and_then(|s| own(&s.counter_increment));
    set.unwrap_or(if is_reversed(doc, list) { -1 } else { 1 })
}

/// The numbers of the items of `parent`: the counter `list-item`, which every item
/// changes by 1 (HTML §4.4.5: `start` and `reversed` of an `<ol>`, `value` of an
/// `<li>`; CSS Lists 3 §4.6).
fn numbers_of(doc: &Document, styled: &StyledTree, parent: NodeId) -> Numbers {
    #[cfg(test)]
    NUMBERED.set(NUMBERED.get() + 1);
    let number = |n, name| doc.get_attribute(n, name).and_then(|v| v.trim().parse::<i32>().ok());
    let ol = doc.tag_name(parent) == Some("ol");
    let reversed = is_reversed(doc, parent);
    let mut items = Vec::new();
    list_items(doc, styled, parent, &mut items);
    let step = |n| step(doc, styled, parent, n);
    let value = |n| {
        let attribute = number(n, "value").filter(|_| doc.tag_name(n) == Some("li"));
        styled.get(n).and_then(|s| own(&s.counter_set)).or(attribute)
    };
    // What a reversed list starts with, to end at its last step.
    let from_end = || {
        let (mut sum, mut last) = (0_i32, 0);
        for &c in &items {
            last = if step(c) != 0 { -step(c) } else { last };
            if let Some(v) = value(c) {
                sum = sum.saturating_add(v);
                break;
            }
            sum = sum.saturating_add(-step(c));
        }
        sum.saturating_add(last)
    };
    let start = number(parent, "start").filter(|_| ol);
    let start = start.map(|v| v.saturating_sub(if reversed { -1 } else { 1 }));
    let reset = styled.get(parent).and_then(|s| own(&s.counter_reset));
    let mut n = reset.or(start).unwrap_or_else(|| if reversed { from_end() } else { 0 });
    let mut numbers = HashMap::with_capacity(items.len());
    for &c in &items {
        n = value(c).unwrap_or_else(|| n.saturating_add(step(c)));
        numbers.insert(c, n);
    }
    (numbers, n)
}

/// Generate child boxes for an element, applying whitespace dropping between
/// block siblings and the anonymous-block wrapping rule.
fn build_children(
    doc: &Document,
    styled: &StyledTree,
    elem: NodeId,
    vp: Viewport,
    images: &dyn crate::ImageSource, // E53-M1
) -> Vec<LayoutBox> {
    let mut raw = Vec::new();
    let display = styled.get(elem).map_or(Display::Inline, |s| s.display);
    push_children(&mut raw, doc, styled, elem, display, vp, images);
    if !holds_items(display) && doc.tag_name(elem) != Some("ruby") {
        raw = fix_tables(raw, display, elem, styled);
    }
    wrap_anonymous_blocks(raw, elem, styled)
}

fn holds_items(display: Display) -> bool {
    matches!(
        display,
        Display::Flex | Display::InlineFlex | Display::Grid | Display::InlineGrid
    )
}

/// E136-M4: append the boxes of the children of `elem` to `raw`, those of a box
/// of `display`: `elem`'s own, or the one a `display: contents` element is in.
fn push_children(
    raw: &mut Vec<LayoutBox>,
    doc: &Document,
    styled: &StyledTree,
    elem: NodeId,
    display: Display,
    vp: Viewport,
    images: &dyn crate::ImageSource,
) {
    // E7-M2 / E108-M4: the pseudo-elements are the first and the last child.
    raw.extend(make_pseudo(styled, elem, PseudoElement::Before));
    // E90-M3: flex / grid items are blockified (`flexify_children`), not split.
    let split = !holds_items(display);
    // E33-M2: composed-tree walk. A shadow host iterates its shadow tree and a
    // `<slot>` iterates its assigned light children (or fallback content when
    // empty), while still passing `elem` as `parent_elem` so text inherits its
    // white-space. A non-shadow, non-slot element has `composed_children ==
    // children` → byte-identical.
    for child in doc.composed_children(elem) {
        // E34-M1: `display:contents` element generates no box — splice its own
        // children directly into this flow at its position. The recursion
        // passes `child` as parent_elem (inheritance/white-space
        // flow through) and itself flattens nested contents and slot redirection.
        if let Some(tag) = doc.tag_name(child) {
            if styled.get(child).map(|s| s.display) == Some(Display::Contents) {
                if !is_unboxable(tag) {
                    push_children(raw, doc, styled, child, display, vp, images);
                }
                continue;
            }
        }
        // Drop a whitespace-only text node that is not adjacent to inline
        // content (i.e. its collapsed form is a lone space and the previous
        // generated box is block-level or absent — it sits between blocks).
        if let NodeKind::Text(t) = doc.kind(child) {
            // ws collapsing/dropping only applies in collapsing modes; pre*
            // text nodes keep their (structural) whitespace.
            let ws = styled
                .get(elem)
                .map(|s| s.white_space)
                .unwrap_or(WhiteSpace::Normal);
            if ws.collapses() {
                let collapsed = collapse_ws(t);
                if collapsed.is_empty() {
                    continue;
                }
                if collapsed == " " {
                    let mut before = raw.iter().rev().filter(|b| !rides_line(b, styled));
                    let prev_inline = before.next().is_some_and(LayoutBox::is_inline_level);
                    // E118-M4: inside an inline box it is inline content
                    // (`a<span> </span>b`); the line drops it at a line's edges.
                    if !prev_inline && display != Display::Inline {
                        // whitespace-only text between/around block siblings → drop
                        continue;
                    }
                }
            }
        }
        if let Some(b) = build_node(doc, styled, child, elem, vp, images) {
            if split {
                push_split(raw, b, styled);
            } else {
                raw.push(b);
            }
            // E209-M8: what is after a `<br>` with a `clear` is below the floats.
            let clears = |s: &&ComputedStyle| s.clear != starfish_style::Clear::None;
            if doc.tag_name(child) == Some("br") && styled.get(child).filter(clears).is_some() {
                raw.push(LayoutBox::new(BoxKind::BlockContainer, BoxStyleRef::Node(child)));
            }
        }
    }

    raw.extend(make_pseudo(styled, elem, PseudoElement::After));
}

/// E136-M4: whether `display: contents` on the element is `none`: the browser
/// draws it, not its children (CSS Display 3, appendix B).
pub(crate) fn is_unboxable(tag: &str) -> bool {
    matches!(
        tag,
        "br" | "wbr" | "meter" | "progress" | "canvas" | "embed" | "object" | "audio" | "iframe"
            | "img" | "video" | "frame" | "frameset" | "input" | "textarea" | "select" | "svg"
    )
}

/// E108-M7: the anonymous boxes around the parts of a table (CSS 2.1 §17.2.1)
/// among the children of `elem`, a box of `display`: a table has rows, row
/// groups and captions, a group rows, a row cells; elsewhere parts without a
/// table get one.
fn fix_tables(
    children: Vec<LayoutBox>,
    display: Display,
    elem: NodeId,
    styled: &StyledTree,
) -> Vec<LayoutBox> {
    use Display::{InlineTable, Table, TableCaption, TableCell, TableRow};
    let is_part = |d: Display| d.is_row_group() || matches!(d, TableRow | TableCell | TableCaption);
    let display_of = |c: &LayoutBox| match c.kind {
        BoxKind::BlockContainer => style_of(styled, c).display,
        _ => Display::Inline,
    };
    let in_table = matches!(display, Table | InlineTable) || display == TableRow || display.is_row_group();
    if !in_table && !children.iter().any(|c| is_part(display_of(c))) {
        return children;
    }
    let wrapper = match display {
        Table | InlineTable => TableRow,
        d if d.is_row_group() => TableRow,
        TableRow => TableCell,
        // E131-M1: an inline-table in an inline box (§17.2.1 rule 3).
        Display::Inline => InlineTable,
        _ => Table,
    };
    let proper = |c: &LayoutBox| {
        let d = display_of(c);
        let position = || style_of(styled, c).position;
        let out = !c.is_inline_level() && matches!(position(), Position::Absolute | Position::Fixed);
        out || match display {
            Table | InlineTable => d.is_row_group() || matches!(d, TableRow | TableCaption),
            g if g.is_row_group() => d == TableRow,
            TableRow => d == TableCell,
            _ => !is_part(d),
        }
    };
    let blank = |c: &LayoutBox| c.kind == BoxKind::TextRun && c.text.as_deref().is_none_or(|t| t.trim().is_empty());
    let wrap = |run: &mut Vec<LayoutBox>, out: &mut Vec<LayoutBox>| {
        let end = run.iter().rposition(|c| !blank(c)).map_or(0, |i| i + 1);
        // E209-M9: beside content it is a part of it, which counts in `white-space: pre`.
        let end = if in_table && end > 0 { run.len() } else { end };
        let rest = run.split_off(end);
        if !run.is_empty() {
            let kind = match wrapper {
                InlineTable => BoxKind::InlineBlock,
                _ => BoxKind::BlockContainer,
            };
            let mut b = LayoutBox::new(kind, BoxStyleRef::Anonymous(elem));
            b.part = Some(wrapper);
            let inner = fix_tables(std::mem::take(run), wrapper, elem, styled);
            b.children = wrap_anonymous_blocks(inner, elem, styled);
            out.push(b);
        }
        if !in_table {
            out.extend(rest);
        }
    };
    let (mut out, mut run) = (Vec::new(), Vec::new());
    for c in children {
        // White space between two parts is in neither.
        if !proper(&c) || blank(&c) && (in_table || !run.is_empty()) {
            run.push(c);
        } else {
            wrap(&mut run, &mut out);
            out.push(c);
        }
    }
    wrap(&mut run, &mut out);
    out
}

/// E108-M4: a float or an abs / fixed box, which an inline run may hold.
pub(crate) fn rides_line(c: &LayoutBox, styled: &StyledTree) -> bool {
    !c.is_inline_level() && is_out_of_flow(&style_of(styled, c))
}

/// E90-M3: block-in-inline (CSS 2.1 §9.2.1.1). An inline box holding in-flow
/// block-level boxes is pushed as its parts: each run of its inline content
/// becomes a part of the box (same style ref, so its styling applies), each
/// block a sibling between them. Nested inline boxes were already split by
/// their own `build_children`, so their blocks are `b`'s children. The
/// anonymous blocks `wrap_anonymous_blocks` put around `b`'s inline runs are
/// unwrapped — also when only out-of-flow boxes caused them, whose inline
/// content the inline pass would otherwise drop. E108-M7: the first and the
/// last part are there even when empty, as they may have an edge to show.
fn push_split(out: &mut Vec<LayoutBox>, b: LayoutBox, styled: &StyledTree) {
    if b.kind != BoxKind::InlineBox || b.children.iter().all(LayoutBox::is_inline_level) {
        out.push(b);
        return;
    }
    let in_flow_block = |c: &LayoutBox| {
        !c.is_inline_level() && is_normal_flow(&style_of(styled, c))
    };
    let rtl = style_of(styled, &b).direction == Direction::Rtl;
    let edges = |(start, end): (bool, bool)| if rtl { (end, start) } else { (start, end) };
    let mut part = LayoutBox::new(BoxKind::InlineBox, b.style.clone());
    part.split_edges = edges((false, true));
    let mut first = true;
    for c in b.children {
        if c.kind == BoxKind::AnonymousBlock {
            part.children.extend(c.children);
        } else if in_flow_block(&c) {
            let mut next = LayoutBox::new(BoxKind::InlineBox, b.style.clone());
            next.split_edges = (true, true);
            let done = std::mem::replace(&mut part, next);
            if std::mem::take(&mut first) || !done.children.is_empty() {
                out.push(done);
            }
            out.push(c);
        } else {
            part.children.push(c);
        }
    }
    part.split_edges = edges((!first, false));
    out.push(part);
}

/// Apply §2.3: if children mix block- and inline-level boxes, wrap each maximal
/// run of inline-level children in an `AnonymousBlock`. If all inline or all
/// block, return unchanged. E108-M4: an out-of-flow box after inline content
/// belongs to its run (it does not end the line).
fn wrap_anonymous_blocks(
    children: Vec<LayoutBox>,
    elem: NodeId,
    styled: &StyledTree,
) -> Vec<LayoutBox> {
    let has_block = children.iter().any(|c| !c.is_inline_level());
    let has_inline = children.iter().any(|c| c.is_inline_level());
    if !(has_block && has_inline) {
        return children;
    }

    let mut out: Vec<LayoutBox> = Vec::new();
    let mut run: Vec<LayoutBox> = Vec::new();
    for c in children {
        if c.is_inline_level() || (!run.is_empty() && rides_line(&c, styled)) {
            run.push(c);
        } else {
            flush_run(&mut run, &mut out, elem);
            out.push(c);
        }
    }
    flush_run(&mut run, &mut out, elem);
    out
}

/// Turn a flex/grid container's raw children into items (E89-M3, CSS Display 3
/// §2.7, Flexbox §4): every in-flow child element is blockified into its own
/// item (inline → block, inline-block/inline-flex/inline-grid/inline-table →
/// block form, replaced elements as block-level replaced boxes); only
/// contiguous text runs are wrapped in an anonymous item, and whitespace-only
/// text runs are dropped. Out-of-flow children pass through and are skipped by
/// the flex/grid algorithm via their style.
fn flexify_children(children: Vec<LayoutBox>, elem: NodeId) -> Vec<LayoutBox> {
    // E89-M3: `build_children` runs `wrap_anonymous_blocks` when a container
    // mixes block and inline children; unwrap those anonymous wrappers so each
    // inline element child becomes its own flex/grid item rather than merging
    // into one anonymous block.
    let mut flat: Vec<LayoutBox> = Vec::with_capacity(children.len());
    for c in children {
        if c.kind == BoxKind::AnonymousBlock {
            flat.extend(c.children);
        } else {
            flat.push(c);
        }
    }

    let mut out: Vec<LayoutBox> = Vec::new();
    let mut run: Vec<LayoutBox> = Vec::new();
    let flush_text = |run: &mut Vec<LayoutBox>, out: &mut Vec<LayoutBox>| {
        // A whitespace-only run is not rendered in a flex/grid container, nor
        // (E141-M7) one that `white-space: pre` keeps.
        let blank = |t: &str| t.chars().all(|c| matches!(c, ' ' | '\t' | '\n' | '\r' | '\u{c}'));
        if run.iter().all(|r| r.text.as_deref().is_none_or(blank)) {
            run.clear();
            return;
        }
        flush_run(run, out, elem);
    };

    for mut c in flat {
        match c.kind {
            BoxKind::TextRun => {
                run.push(c);
            }
            // E89-M3: blockify inline / inline-block / inline-flex /
            // inline-grid / inline-table elements into block-level items.
            BoxKind::InlineBox | BoxKind::InlineBlock => {
                flush_text(&mut run, &mut out);
                c.kind = BoxKind::BlockContainer;
                out.push(c);
            }
            // E89-M3: blockify replaced elements as themselves so `layout_block`
            // sizes them via `replaced_used_size` (E88-M5).
            BoxKind::Image
            | BoxKind::Svg
            | BoxKind::FormControl
            | BoxKind::Media
            | BoxKind::Canvas
            | BoxKind::Embed => {
                flush_text(&mut run, &mut out);
                c.replaced_block = true;
                out.push(c);
            }
            _ => {
                flush_text(&mut run, &mut out);
                out.push(c);
            }
        }
    }
    flush_text(&mut run, &mut out);
    out
}

fn flush_run(run: &mut Vec<LayoutBox>, out: &mut Vec<LayoutBox>, elem: NodeId) {
    if run.is_empty() {
        return;
    }
    let mut anon = LayoutBox::new(BoxKind::AnonymousBlock, BoxStyleRef::Anonymous(elem));
    anon.children = std::mem::take(run);
    out.push(anon);
}

/// Build the root box tree from `root_element`. The root element is forced to a
/// `BlockContainer` (the initial containing block is block).
pub(crate) fn build_box_tree(
    doc: &Document,
    styled: &StyledTree,
    root_element: NodeId,
    vp: Viewport,
    images: &dyn crate::ImageSource, // E53-M1
) -> LayoutBox {
    let _numbers = KeepNumbers::new(); // E146-M9
    // E117-M4: an SVG document's `<svg>` is a block-level replaced box in
    // the initial containing block.
    if doc.tag_name(root_element) == Some("svg") {
        let mut root = LayoutBox::new(
            BoxKind::BlockContainer,
            BoxStyleRef::Anonymous(root_element),
        );
        let mut svg = replaced_box(BoxKind::Svg, root_element, styled);
        svg.replaced_block = true;
        root.children = vec![svg];
        return root;
    }
    let mut root = LayoutBox::new(BoxKind::BlockContainer, BoxStyleRef::Node(root_element));
    root.children = build_children(doc, styled, root_element, vp, images);
    root
}

/// E103-M3: bring `root` — what `build_box_tree` returned for an earlier
/// state of `doc` / `styled` — up to date, building again only the block
/// boxes that hold the damage. `None` when the whole tree must be built
/// (`root` is then left partly patched). E103-M4: else the elements whose
/// block box was built again (or a superset of them). E108-M4: and those
/// with other boxes than before, themselves or in them.
///
/// A changed node, or an element with `Rebuild` damage, makes its parent's
/// child list stale. The box built again is the nearest ancestor-or-self of
/// that parent that has a `BlockContainer` of its own: its box is exactly
/// what `build_node` returns, and its parent treats a block box the same
/// whatever is inside (whitespace dropping, anonymous wrapping, inline
/// splitting, flex / grid items). Two cases put an ancestor's boxes inside
/// a block's and move the rebuild up: a list item's marker (it goes into
/// the first block of the item, however deep) and a `<summary>`, whose place
/// its `<details>` decides.
pub(crate) fn patch_box_tree(
    root: &mut LayoutBox,
    damage: crate::LayoutDamage<'_>,
    doc: &Document,
    styled: &StyledTree,
    root_element: NodeId,
    vp: Viewport,
    images: &dyn crate::ImageSource,
) -> Option<(std::collections::HashSet<NodeId>, std::collections::HashSet<NodeId>)> {
    use std::collections::HashSet;
    let _numbers = KeepNumbers::new(); // E146-M9
    if doc.has_manual_slots() || damage.nodes.contains(&doc.root()) {
        return None;
    }
    // E155-M2: the element whose child boxes may be others when `n` is another node. In
    // a shadow tree a slot may have come or gone with it: what the host has in it shows
    // somewhere else then.
    let around = |&n: &NodeId| {
        let parent = doc.parent(n)?;
        if !doc.has_shadow_trees() {
            return Some(parent);
        }
        let host = doc.enclosing_shadow_root(n).and_then(|sr| doc.parent(sr));
        let filled = |h: &NodeId| doc.first_child(*h).is_some();
        let own = Some(parent).filter(|&p| doc.shadow_root(p).is_some());
        host.filter(filled).or(own).or_else(|| doc.composed_parent(n))
    };
    let hidden = |n: NodeId| styled.get(n).is_some_and(|s| s.display == Display::None);
    // The elements whose child boxes are stale.
    // E103-M4: a changed node that is `display: none` counts too. It has no
    // box, but it can be listed for its sibling links alone: the one sign
    // that a node between hidden siblings left its parent (found by longer
    // random runs; the stale box stayed in the tree).
    let nodes = damage.nodes.iter();
    let rebuilt = damage.styles.iter().filter(|d| d.1 == starfish_style::RestyleDamage::Rebuild);
    let starts: HashSet<NodeId> =
        nodes.filter_map(around).chain(rebuilt.filter_map(|d| doc.composed_parent(d.0))).collect();
    let mut built = HashSet::new(); // E103-M4
    let mut reshaped = HashSet::new();
    if starts.is_empty() {
        return Some((built, reshaped));
    }
    // The elements with a block box of their own.
    let mut blocks = vec![false; doc.node_count() as usize];
    root.walk(&mut |b| {
        if let (BoxKind::BlockContainer, BoxStyleRef::Node(id)) = (b.kind, &b.style) {
            blocks[id.index() as usize] = true;
        }
    });
    loop {
        // E146-M7: `seen`: by a climb that looked for a list, and by any.
        let (mut roots, mut seen) = (HashSet::new(), [HashSet::new(), HashSet::new()]);
        'start: for &start in &starts {
            let (mut cur, mut found) = (start, None);
            // A change outside of an item may count for those after it, wherever
            // in the list they are (`ordinal_of`).
            let mut listed = false;
            while cur != doc.root() {
                // Nothing under a `display: none` element has a box (E146-M7: but
                // under the root element, which has one always).
                if hidden(cur) && cur != root_element {
                    continue 'start;
                }
                // Above a node an earlier climb passed, that climb's block
                // (or the list item above both) covers this one's.
                let new = seen[usize::from(listed)].insert(cur);
                if (!new || listed && seen[0].contains(&cur)) && found.is_some() {
                    break;
                }
                let mut list = !listed && is_list(doc, cur);
                listed |= list || is_list_item(styled, cur);
                // (Items in no list are those of their parent.)
                list |= !listed
                    && std::iter::successors(doc.first_child(cur), |&c| doc.next_sibling(c))
                        .any(|c| is_list_item(styled, c));
                // E146-M3: nor is a block below that the place of a first letter or
                // a ruby's rows, which are made of all that is in them.
                let letter = styled.pseudo(cur, PseudoElement::FirstLetter).is_some();
                let ruby = doc.tag_name(cur) == Some("ruby");
                if is_list_item(styled, cur) || list || letter || ruby {
                    found = None;
                }
                if found.is_none()
                    && blocks[cur.index() as usize]
                    && doc.tag_name(cur) != Some("summary")
                {
                    found = Some(cur);
                }
                match doc.composed_parent(cur) {
                    Some(p) => cur = p,
                    None => continue 'start, // not in the document: no box
                }
            }
            match found {
                // The root element's box is `build_box_tree`'s own.
                Some(b) if b != root_element => roots.insert(b),
                _ => return None,
            };
        }
        let mut other = HashSet::new();
        match patch_blocks(root, &roots, doc, styled, vp, images, &mut reshaped, &mut other) {
            Ok(()) => {
                built.extend(other);
                return Some((built, reshaped));
            }
            // Not a block as `build_node` makes it (a blockified flex / grid
            // item, a box that is gone): the rebuild moves up.
            Err(id) => blocks[id.index() as usize] = false,
        }
        // E103-M4: a round that failed has replaced some boxes already.
        built.extend(&roots);
    }
}

/// Replace the block boxes of `roots` under `b` (outermost first) with new
/// ones; `Err` names an element whose new box is not the same kind of box.
/// The elements in them with other boxes than before go to `reshaped`; those to
/// lay out again to `other`.
#[allow(clippy::too_many_arguments)]
fn patch_blocks(
    b: &mut LayoutBox,
    roots: &std::collections::HashSet<NodeId>,
    doc: &Document,
    styled: &StyledTree,
    vp: Viewport,
    images: &dyn crate::ImageSource,
    reshaped: &mut std::collections::HashSet<NodeId>,
    other: &mut std::collections::HashSet<NodeId>,
) -> Result<(), NodeId> {
    for c in &mut b.children {
        match c.style {
            BoxStyleRef::Node(id) if c.kind == BoxKind::BlockContainer && roots.contains(&id) => {
                match build_node(doc, styled, id, id, vp, images) {
                    Some(new)
                        if new.kind == c.kind && new.style == c.style && !new.replaced_block =>
                    {
                        let (mut was, mut now) = Default::default();
                        shape(c, &mut was);
                        shape(&new, &mut now);
                        reshaped.extend(now.iter().filter(|(n, s)| was.get(n) != Some(s)).map(|e| *e.0));
                        relaid(c, &new, &was, &now, other);
                        *c = new
                    }
                    _ => return Err(id),
                }
            }
            _ => patch_blocks(c, roots, doc, styled, vp, images, reshaped, other)?,
        }
    }
    Ok(())
}

/// E146-M3: a block box that is built again as `new`, `old` before: the elements
/// that must be laid out again go to `out`. It is one itself unless both hold
/// blocks of elements alone: then the children that changed, and those after a
/// child that is new or gone (`Reuse::children_of` pairs them up to there).
fn relaid(
    old: &LayoutBox,
    new: &LayoutBox,
    was: &std::collections::HashMap<NodeId, u64>,
    now: &std::collections::HashMap<NodeId, u64>,
    out: &mut std::collections::HashSet<NodeId>,
) {
    let node = new.style.node();
    if was.get(&node) == now.get(&node) {
        return;
    }
    let block = |c: &LayoutBox| {
        c.kind == BoxKind::BlockContainer && matches!(c.style, BoxStyleRef::Node(_))
    };
    let blocks = |b: &LayoutBox| b.children.iter().all(block);
    let own = |b: &LayoutBox| (b.replaced_block, b.first_line, b.split_edges);
    let some = !old.children.is_empty() && !new.children.is_empty();
    if !(some && blocks(old) && blocks(new) && own(old) == own(new)) {
        out.insert(node);
        return;
    }
    let pairs = old.children.iter().zip(&new.children);
    let alike = |a: &LayoutBox, b: &LayoutBox| {
        a.style == b.style && a.replaced_block == b.replaced_block
    };
    let same = pairs.take_while(|(a, b)| alike(a, b));
    let mut count = 0;
    for (a, b) in same {
        relaid(a, b, was, now, out);
        count += 1;
    }
    // Where only the last ones are gone the one before them is laid out again: `out`
    // has to lead to the parent.
    let gone = old.children.len() > count;
    let at = new.children.get(count).or(new.children.last().filter(|_| gone));
    out.extend(at.map(|c| c.style.node()));
}

/// E108-M4: a hash of the boxes of `b`, as built; `out` gets those of the
/// elements in it.
fn shape(b: &LayoutBox, out: &mut std::collections::HashMap<NodeId, u64>) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    (
        b.kind as u8,
        b.style.node(),
        &b.text,
        b.replaced_block,
        b.split_edges,
        b.first_line,
    )
        .hash(&mut h);
    b.part.map(|d| d as u8).hash(&mut h);
    std::mem::discriminant(&b.style).hash(&mut h);
    if let BoxStyleRef::Generated { side, .. } = &b.style {
        std::mem::discriminant(side).hash(&mut h);
    }
    b.initial_letter_scale.map(f32::to_bits).hash(&mut h);
    b.children.len().hash(&mut h);
    for c in &b.children {
        shape(c, out).hash(&mut h);
    }
    let own = h.finish();
    if let BoxStyleRef::Node(id) = b.style {
        // The parts of a split inline box together.
        let all = out.entry(id).or_default();
        *all = all.rotate_left(1) ^ own;
    }
    own
}

/// Resolve a box's `ComputedStyle` for layout, falling back to `initial()` for
/// boxes whose node isn't styled (anonymous wrappers, or robustness).
/// E96-M6: borrows the styled tree's style (a full clone per call was a large
/// share of layout); callers that edit it use `Cow::to_mut`.
pub(crate) fn style_of<'a>(styled: &'a StyledTree, b: &LayoutBox) -> Cow<'a, ComputedStyle> {
    match &b.style {
        BoxStyleRef::Node(id) if b.missing.is_some() => {
            let of = |s: &ComputedStyle| b.missing.map(|m| m.style(s, !b.children.is_empty()));
            Cow::Owned(styled.get(*id).and_then(of).unwrap_or_else(ComputedStyle::initial))
        }
        BoxStyleRef::Node(id) => styled
            .get(*id)
            .map_or_else(|| Cow::Owned(ComputedStyle::initial()), Cow::Borrowed),
        // Anonymous boxes have no box-model properties of their own, but
        // inherit from their parent (`text-align`, `line-height`, …).
        BoxStyleRef::Anonymous(id) => Cow::Owned(
            styled
                .get(*id)
                .map_or_else(ComputedStyle::initial, |s| {
                    let bidi = s.unicode_bidi;
                    let mut s = ComputedStyle::inherit_from(s);
                    // (What a block says of its lines goes for those in an anonymous one.)
                    s.unicode_bidi = bidi;
                    s.display = b.part.unwrap_or(s.display); // E108-M7
                    s
                }),
        ),
        BoxStyleRef::Generated { origin, side } => styled
            .pseudo_style(*origin, side.clone())
            .map_or_else(|| Cow::Owned(ComputedStyle::initial()), Cow::Borrowed),
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn first_letter_takes_punctuation_around_one_letter() {
        // E115-M1.
        fn span(t: &str) -> Option<&str> {
            first_letter_span(t).map(|(a, b)| &t[a..b])
        }
        assert_eq!(span(")T)est"), Some(")T)"));
        assert_eq!(span("  \u{ab}\u{bf}T!!est"), Some("\u{ab}\u{bf}T!!"));
        assert_eq!(span("e\u{301}t\u{301}"), Some("e\u{301}"));
        assert_eq!(span("-Test"), Some("-")); // Pd is a letter unit here
        assert_eq!(span("( Test"), None);
        assert_eq!(span("\"\""), Some("\"\""));
        assert_eq!(span("   "), None);
    }
    use super::*;

    #[test]
    fn collapse_internal_and_edges() {
        assert_eq!(collapse_ws("a   b\n\tc"), "a b c");
        assert_eq!(collapse_ws("  hi  "), " hi ");
        assert_eq!(collapse_ws(" \n\t "), " ");
        assert_eq!(collapse_ws(""), "");
        assert_eq!(collapse_ws("word"), "word");
    }

    // --- E6-M3: white-space-aware processing + text-transform ---

    #[test]
    fn process_text_pre_keeps_newline_and_spaces() {
        let out = process_text("a\n b", WhiteSpace::Pre);
        assert!(out.contains('\n'), "pre keeps \\n: {out:?}");
        assert!(out.contains(" b"), "pre keeps leading space: {out:?}");
    }

    #[test]
    fn process_text_normal_collapses() {
        assert_eq!(process_text("a\n b", WhiteSpace::Normal), "a b");
    }

    #[test]
    fn process_text_pre_line_collapses_spaces_keeps_newline() {
        assert_eq!(process_text("a   \n  b", WhiteSpace::PreLine), "a\nb");
    }

    #[test]
    fn process_text_pre_keeps_tab() {
        // E22-M1: tabs are preserved through to inline layout (tab-size).
        assert_eq!(process_text("a\tb", WhiteSpace::Pre), "a\tb");
    }

    #[test]
    fn transform_text_cases() {
        assert_eq!(transform_text("héllo", TextTransform::Uppercase, ""), "HÉLLO");
        assert_eq!(transform_text("ABC", TextTransform::Lowercase, ""), "abc");
        assert_eq!(
            transform_text("two words", TextTransform::Capitalize, ""),
            "Two Words"
        );
        assert_eq!(transform_text("keep", TextTransform::None, ""), "keep");
    }

    #[test]
    fn transform_text_titlecase_letters_and_turkish() {
        // E134-M1: punctuation is not a word's first letter; titlecase forms.
        let cap = |s: &str| transform_text(s, TextTransform::Capitalize, "en");
        assert_eq!(cap("({«trans- 1st ǆe ßa"), "({«Trans- 1st ǅe Ssa");
        assert_eq!(cap("ᾀa ŉa ⓐa"), "ᾈa ʼNa Ⓐa");
        assert_eq!(transform_text("iı", TextTransform::Uppercase, "tr"), "İI");
        assert_eq!(transform_text("İI\u{307}I", TextTransform::Lowercase, "az-Latn"), "iiı");
        assert_eq!(transform_text("ix", TextTransform::Capitalize, "TR"), "İx");
        assert_eq!(transform_text("I", TextTransform::Lowercase, "tr-Cyrl"), "i");
    }

    #[test]
    fn capitalize_looks_at_the_text_before() {
        // E134-M1: `T<span>his`: the word has its first letter already.
        let html = "<p>T<b>his is</b>n't (<b>one</b><br><b>two</b>\
                    <i style='float:left'>x</i><b>y</b>";
        let doc = starfish_html::parse(html);
        let css = "p { text-transform: capitalize }";
        let sheet = starfish_css::parse_stylesheet(css);
        let styled = starfish_style::style_tree(&doc, &[sheet]);
        let mut out = String::new();
        let mut stack = vec![doc.root()];
        while let Some(n) = stack.pop() {
            stack.extend(doc.children(n).into_iter().rev());
            if let NodeKind::Text(t) = doc.kind(n) {
                out += &transform_node_text(&doc, &styled, n, t);
            }
        }
        assert_eq!(out, "This Isn't (OneTwoXy");
    }
}

#[cfg(test)]
mod e90_tests {
    use super::*;
    use crate::measure::{NoImages, TextMeasurer};
    use starfish_css::parse_stylesheet;
    use starfish_html::parse;
    use starfish_style::style_tree;

    /// 10 px per character.
    struct Fixed;
    impl TextMeasurer for Fixed {
        fn measure(&self, text: &str, _font: &crate::FontQuery) -> f32 {
            text.chars().count() as f32 * 10.0
        }
    }

    fn run(html: &str) -> (Document, StyledTree, LayoutBox) {
        let doc = parse(html);
        let styled = style_tree(&doc, &[parse_stylesheet("body{margin:0}")]);
        let root = crate::layout(&doc, &styled, 400.0, &Fixed, &NoImages);
        (doc, styled, root)
    }

    fn id(doc: &Document, want: &str) -> NodeId {
        let mut stack = vec![doc.root()];
        while let Some(n) = stack.pop() {
            if doc.get_attribute(n, "id") == Some(want) {
                return n;
            }
            stack.extend(doc.children(n));
        }
        panic!("no #{want}");
    }

    /// Every box styled by element `n` (line boxes borrow their container's).
    fn boxes(root: &LayoutBox, n: NodeId) -> Vec<LayoutBox> {
        let mut out = Vec::new();
        root.walk(&mut |b| {
            if b.style == BoxStyleRef::Node(n) && b.kind != BoxKind::LineBox {
                out.push(b.clone());
            }
        });
        out
    }

    /// The text fragment `t`.
    fn word(root: &LayoutBox, t: &str) -> LayoutBox {
        let mut out = None;
        root.walk(&mut |b| {
            if out.is_none() && b.kind == BoxKind::TextRun && b.text.as_deref() == Some(t) {
                out = Some(b.clone());
            }
        });
        out.unwrap_or_else(|| panic!("no run {t:?}"))
    }

    #[test]
    fn block_in_link_is_laid_out() {
        let (doc, _, root) =
            run("<a href=#><div id=d style='width:10px;height:10px;background:#999'></div></a>");
        let d = boxes(&root, id(&doc, "d"))[0].dimensions.border_box();
        assert_eq!((d.width, d.height), (10.0, 10.0));
    }

    #[test]
    fn inline_is_split_around_its_block() {
        let (_, styled, root) = run("<span style='color:red'>a<div>b</div>c</span>");
        let runs = ["a", "b", "c"].map(|t| word(&root, t));
        assert!(runs[0].dimensions.content.y < runs[1].dimensions.content.y);
        assert!(runs[1].dimensions.content.y < runs[2].dimensions.content.y);
        for r in &runs {
            let c = style_of(&styled, r).color;
            assert_eq!((c.r, c.g, c.b, c.a), (255, 0, 0, 255));
        }
    }

    #[test]
    fn block_replaced_child_of_a_link_is_split_out() {
        // E90-M8: `<a><img style=display:block>` (logo / card links) leaves the line.
        let (doc, _, root) = run(
            "x<a href=#><canvas id=c style='display:block;width:40px;height:40px'></canvas></a>",
        );
        let c = boxes(&root, id(&doc, "c"))[0].dimensions.border_box();
        assert_eq!((c.x, c.width, c.height), (0.0, 40.0, 40.0));
        assert!(c.y >= word(&root, "x").dimensions.content.height);
    }

    #[test]
    fn nested_inlines_split_recursively() {
        let (doc, _, root) = run("<b><i id=i>x<div id=d>y</div>z</i></b>");
        let body = &root.children[0];
        let kinds: Vec<BoxKind> = body.children.iter().map(|c| c.kind).collect();
        use BoxKind::{AnonymousBlock as A, BlockContainer as B};
        assert_eq!(kinds, [A, B, A]);
        assert_eq!(body.children[1].style, BoxStyleRef::Node(id(&doc, "d")));
        // `x` and `z` stay in the `<i>` (inside the `<b>`).
        for t in ["x", "z"] {
            assert_eq!(word(&root, t).style, BoxStyleRef::Node(id(&doc, "i")));
        }
        assert!(word(&root, "z").dimensions.content.y > word(&root, "y").dimensions.content.y);
    }

    #[test]
    fn split_inline_has_start_edge_first_and_end_edge_last() {
        // 4px padding: on the left of `aa` only, on the right of `cc` only.
        let (doc, _, root) = run(
            "<span id=s style='padding:0 4px;background:#ff0'>aa<div>bb</div>mm<div>dd</div>cc</span>",
        );
        assert_eq!(word(&root, "aa").dimensions.content.x, 4.0);
        assert_eq!(word(&root, "mm").dimensions.content.x, 0.0);
        assert_eq!(word(&root, "cc").dimensions.content.x, 0.0);
        let widths: Vec<f32> = boxes(&root, id(&doc, "s"))
            .iter()
            .filter(|f| f.kind == BoxKind::InlineBox)
            .map(|f| f.dimensions.border_box().width)
            .collect();
        assert_eq!(widths, [24.0, 20.0, 24.0]);
    }

    #[test]
    fn inline_text_around_a_float_is_kept() {
        let (_, _, root) = run("<span>x<span style='float:left'>f</span>y</span>");
        assert_eq!(
            word(&root, "x").dimensions.content.y,
            word(&root, "y").dimensions.content.y
        );
    }

    #[test]
    fn flex_item_inline_is_not_split() {
        let (doc, _, root) = run("<div id=f style='display:flex'><a>t<div>b</div></a></div>");
        assert_eq!(boxes(&root, id(&doc, "f"))[0].children.len(), 1);
    }
}

#[cfg(test)]
mod e96_tests {
    use super::*;
    use starfish_css::parse_stylesheet;
    use starfish_html::parse;
    use starfish_style::style_tree;

    #[test]
    fn style_of_borrows_an_element_style() {
        let doc = parse("<p>x</p>");
        let styled = style_tree(&doc, &[parse_stylesheet("p{margin:3px}")]);
        let root = crate::layout_default(&doc, &styled, 400.0);
        assert!(matches!(style_of(&styled, &root), Cow::Borrowed(_)));
        let anon = LayoutBox::new(
            BoxKind::AnonymousBlock,
            BoxStyleRef::Anonymous(root.style.node()),
        );
        assert!(matches!(style_of(&styled, &anon), Cow::Owned(_)));
    }
}
