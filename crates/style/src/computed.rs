//! `ComputedStyle` and its typed value enums. See M3 design §1.

use std::rc::Rc;

pub use starfish_css::Rgba;

/// Computed length for box-model sizing/spacing. `em`/`rem` are resolved to
/// `Px` at compute time.
#[derive(Debug, Clone, PartialEq)]
pub enum Length {
    Px(f32),
    /// `50%` → `Percent(50.0)`; resolved against the containing block in M4.
    Percent(f32),
    Auto,
    /// `calc()` reduced to its linear form `px + percent% * cb` (E13-M2). Only
    /// produced when both a px and a percent part are present; pure-px / pure-%
    /// calc() normalizes back to `Px`/`Percent` (so non-calc pages are unchanged).
    Calc {
        px: f32,
        percent: f32,
    },
    /// An unfoldable math-function tree (E24-M1): `min`/`max`/`clamp` mixing px
    /// and %, resolved against the containing block at layout time. Pure-px /
    /// pure-% math folds to `Px`/`Percent` at parse, so this variant only
    /// survives when the comparison depends on the basis.
    Math(std::rc::Rc<crate::calc::MathExpr>),
    /// E108-M4: the size of the box's content; only in `width`, `height`,
    /// their `min-` / `max-` forms and `flex-basis`.
    Content(ContentSize),
}

/// E213-M1: `grid-lanes-direction`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct LanesDirection {
    /// Whether the lanes are rows; `None`: `normal`.
    pub rows: Option<bool>,
    /// The items stack from the end.
    pub fill_reverse: bool,
    /// The last lane comes first.
    pub track_reverse: bool,
}

/// E213-M1: `fit-tolerance`.
#[derive(Debug, Clone, PartialEq)]
pub enum FitTolerance {
    /// `1em`
    Normal,
    Infinite,
    Within(LengthPct),
}

/// E108-M4: `min-content`, `max-content`, `fit-content`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ContentSize {
    Min,
    Max,
    Fit,
    /// E221-M2: `stretch`: as much as there is room for.
    Stretch,
}

/// `vertical-align` (E89-M1). Initial `Baseline`; NOT inherited. Applies to
/// inline-level boxes (line layout) and table cells (cell content alignment;
/// `Sub` / `Super` / `TextTop` / `TextBottom` / lengths act as `Baseline` there).
#[derive(Debug, Clone, PartialEq)]
pub enum VerticalAlign {
    Baseline,
    Sub,
    Super,
    TextTop,
    TextBottom,
    Middle,
    Top,
    Bottom,
    /// `<length>` / `<percentage>` (of the box's own `line-height`): raise the
    /// baseline by this much (negative lowers).
    Length(Length),
}

/// `box-sizing`. Initial ContentBox; NOT inherited (E13-M1).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BoxSizing {
    ContentBox,
    BorderBox,
}

/// `object-fit` (E15-M1). How a replaced element's content is fitted into its
/// content box. Initial `Fill`; NOT inherited.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ObjectFit {
    Fill,
    Contain,
    Cover,
    None,
    ScaleDown,
    /// E215-M8: `cover scale-down`
    CoverScaleDown,
}

/// `image-rendering` (E15-M1). Selects the blit sampler: `Smooth` = bilinear,
/// everything else (incl. `Auto`) = nearest. Initial `Auto`; INHERITED.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImageRendering {
    Auto,
    Smooth,
    HighQuality,
    Pixelated,
    CrispEdges,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Display {
    Block,
    Inline,
    InlineBlock,
    Flex,
    InlineFlex,
    Grid,
    InlineGrid,
    /// block-level table container (E7-M3).
    Table,
    /// atomic-inline table container (E7-M3).
    InlineTable,
    /// tbody (E7-M3).
    TableRowGroup,
    /// thead, tfoot, caption, col, colgroup (E108-M7).
    TableHeaderGroup,
    TableFooterGroup,
    TableCaption,
    TableColumn,
    TableColumnGroup,
    /// tr (E7-M3).
    TableRow,
    /// td / th (E7-M3).
    TableCell,
    /// generates no box; children splice into the parent flow (E34-M1).
    Contents,
    /// block container that always establishes a new block formatting context
    /// (contains its floats) (E34-M2).
    FlowRoot,
    None,
}

impl Display {
    /// E108-M7: a group of table rows.
    pub fn is_row_group(self) -> bool {
        matches!(self, Display::TableRowGroup | Display::TableHeaderGroup | Display::TableFooterGroup)
    }
}

/// E217-M1: which part of a ruby a box is (CSS Ruby 1 §2.1). Its `display` is `Inline` for a
/// ruby and what is on its line, `Block` for annotations and a `block ruby`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RubyPart {
    Ruby,
    Base,
    Text,
    BaseContainer,
    TextContainer,
}

impl RubyPart {
    pub(crate) const NAMES: [(&'static str, Display, RubyPart); 5] = [
        ("ruby", Display::Inline, RubyPart::Ruby),
        ("ruby-base", Display::Inline, RubyPart::Base),
        ("ruby-text", Display::Block, RubyPart::Text),
        ("ruby-base-container", Display::Inline, RubyPart::BaseContainer),
        ("ruby-text-container", Display::Block, RubyPart::TextContainer),
    ];
}

/// `border-collapse`. Initial `Separate`; INHERITED. M3 implements only
/// `Separate`; `Collapse` is parsed but falls back to the separate model.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BorderCollapse {
    Separate,
    Collapse,
}

/// `table-layout` (E40-M2). Initial `Auto` (content-based sizing); NOT inherited
/// — it applies to the table box. `Fixed` takes column widths from the first row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TableLayout {
    Auto,
    Fixed,
}

/// `caption-side` (E40-M3). Initial `Top`; INHERITED per spec. Selects whether a
/// table `<caption>` stacks above or below the table grid.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CaptionSide {
    Top,
    Bottom,
}

/// One explicit track size in a `grid-template-columns`/`-rows` list (E5-M1).
/// `minmax()`/`fit-content()`/`min-content`/`max-content` deferred.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum TrackSize {
    /// Fixed length, e.g. `100px` (`em`/`rem` folded to px at compute).
    Px(f32),
    /// `<percentage>` of the grid container's content size on that axis.
    Percent(f32),
    /// E108-M7: a `calc()` of both.
    Calc { px: f32, percent: f32 },
    /// Flexible `<flex>` track, e.g. `1fr`.
    Fr(f32),
    /// `auto` — sized to the max content size of items in the track.
    Auto,
    /// `minmax(<min>, <max>)` (E50-M1). The track is floored at `min` and grows
    /// toward `max`: a fixed max clamps it, an fr/auto max lets it share free
    /// space. Both sub-sizes are inline (`Copy`), so `TrackSize` stays `Copy`.
    MinMax(MinMaxSize, MinMaxSize), // E50-M1
    /// `min-content` — sized to the column's widest item's min-content (longest
    /// unbreakable) width. // E50-M2
    MinContent, // E50-M2
    /// `max-content` — sized to the column's widest item's max-content width.
    /// // E50-M2
    MaxContent, // E50-M2
    /// `fit-content(<len>)`: `max(min-content, min(max-content, len))`. // E50-M2
    /// E151-M4: the limit is a length, a percentage or a `calc()` of both.
    FitContent(MinMaxSize), // E50-M2
}

/// E141-M3: how many sets of line names follow `subgrid`, without those in its
/// `repeat(auto-fill)`: how many sets come before it and are in it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SubgridLines {
    pub sets: usize,
    pub repeat: Option<(usize, usize)>,
}

/// `repeat(auto-fill|auto-fit, <track>)` (E50-M3). The repeat count depends on
/// the container size, so it can't be expanded at parse time; we store the
/// repeated tracks + kind and expand it at layout time.
#[derive(Debug, Clone, PartialEq)]
pub struct GridAutoRepeat {
    // E50-M3
    pub kind: AutoRepeatKind,
    pub tracks: Vec<TrackSize>,
    /// E108-M7: how many tracks of the list come before it.
    pub at: usize,
}

/// `auto-fill` vs `auto-fit` (E50-M3). Both generate as many tracks as fit;
/// `auto-fit` additionally collapses tracks that received no item to 0 width.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AutoRepeatKind {
    // E50-M3
    AutoFill,
    AutoFit,
}

/// One bound (min or max) inside `minmax()` (E50-M1). A `Copy` sub-enum so
/// `TrackSize` stays `Copy`. `min-content`/`max-content` are deferred (E50-M2).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum MinMaxSize {
    // E50-M1
    /// Fixed length, e.g. `100px`.
    Px(f32),
    /// `<percentage>` of the grid container's content size on that axis.
    Percent(f32),
    Calc { px: f32, percent: f32 }, // E108-M7
    /// Flexible `<flex>`, e.g. `1fr`.
    Fr(f32),
    /// `auto`.
    Auto,
    /// `min-content`. // E50-M2
    MinContent, // E50-M2
    /// `max-content`. // E50-M2
    MaxContent, // E50-M2
}

/// One end (start or end) of a grid item's placement on one axis (E5-M1).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GridPlacement {
    /// `auto` — line chosen by placement/auto-flow.
    Auto,
    /// An explicit 1-based line number. Negative counts from the end line
    /// (`-1` = last line). `0` is normalized to `Auto` at parse time.
    Line(i32),
    /// `span N` — spans N tracks from the opposite, resolved edge (N ≥ 1).
    Span(u32),
    /// E108-M7: the `nth` line called `name`, or over `nth` of them (`span`).
    /// (`nth` 0: no number was given.)
    Named { name: crate::grid::LineName, nth: i32, span: bool },
}

/// A resolved placement for one axis: the `start` and `end` lines (E5-M1).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GridLine {
    pub start: GridPlacement,
    pub end: GridPlacement,
}

impl GridLine {
    pub const AUTO: GridLine = GridLine {
        start: GridPlacement::Auto,
        end: GridPlacement::Auto,
    };
}

/// `flex-direction`. Initial `Row`; NOT inherited.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FlexDirection {
    Row,
    RowReverse,
    Column,
    ColumnReverse,
}

impl FlexDirection {
    /// True if the main axis is horizontal.
    pub fn is_row(self) -> bool {
        matches!(self, FlexDirection::Row | FlexDirection::RowReverse)
    }
    /// True if items are placed against the main-end (reverse order).
    pub fn is_reverse(self) -> bool {
        matches!(
            self,
            FlexDirection::RowReverse | FlexDirection::ColumnReverse
        )
    }
}

/// `flex-wrap`. Initial `Nowrap`; NOT inherited.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FlexWrap {
    Nowrap,
    Wrap,
    WrapReverse, // E108-M7
}

/// `justify-content` (main-axis distribution). Initial `FlexStart`; NOT inherited.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JustifyContent {
    /// E108-M4: also `stretch`: in grid the `auto` tracks share the free space;
    /// `FlexStart` elsewhere.
    Normal,
    FlexStart,
    FlexEnd,
    /// E206-M1: by the writing mode, whatever `flex-direction` and `flex-wrap` reverse.
    Start,
    End,
    Left,
    Right,
    Center,
    /// E132-M2: `safe`: `start` where the content overflows.
    SafeEnd,
    SafeCenter,
    SpaceBetween,
    SpaceAround,
    SpaceEvenly,
}

/// `align-items` (default cross-axis alignment of items). Initial `Normal`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AlignItems {
    /// E95-M4: `normal` — `stretch` in flex; in grid `stretch`, but `start`
    /// for replaced items / items with an aspect ratio (Grid §6.2).
    Normal,
    Stretch,
    FlexStart,
    FlexEnd,
    Start, // E206-M1: these as in `JustifyContent`
    End,
    Center,
    SafeEnd, // E132-M2
    SafeCenter,
    Baseline,
    LastBaseline, // E202-M3
    /// E202-M3: the start and the end by the writing mode of the item, not of the container.
    SelfStart,
    SelfEnd,
    /// E202-M3: those of a line of the container, in `justify-*` only.
    Left,
    Right,
    /// E227-M2: `center` but for a box with an anchor.
    AnchorCenter,
}

/// `align-self` (per-item override of `align-items`). Initial `Auto`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AlignSelf {
    Auto,
    Normal, // E95-M4
    Stretch,
    FlexStart,
    FlexEnd,
    Start, // E206-M1: these as in `JustifyContent`
    End,
    Center,
    SafeEnd, // E132-M2
    SafeCenter,
    Baseline,
    LastBaseline, // E202-M3: these as in `AlignItems`
    SelfStart,
    SelfEnd,
    Left,
    Right,
    AnchorCenter,
}

impl AlignSelf {
    /// E202-M3: the alignment of an item in a container with `items` for all.
    pub fn or(self, items: AlignItems) -> AlignItems {
        match self {
            AlignSelf::Auto => items,
            AlignSelf::Normal => AlignItems::Normal,
            AlignSelf::Stretch => AlignItems::Stretch,
            AlignSelf::FlexStart => AlignItems::FlexStart,
            AlignSelf::FlexEnd => AlignItems::FlexEnd,
            AlignSelf::Start => AlignItems::Start,
            AlignSelf::End => AlignItems::End,
            AlignSelf::Center => AlignItems::Center,
            AlignSelf::SafeEnd => AlignItems::SafeEnd,
            AlignSelf::SafeCenter => AlignItems::SafeCenter,
            AlignSelf::Baseline => AlignItems::Baseline,
            AlignSelf::LastBaseline => AlignItems::LastBaseline,
            AlignSelf::SelfStart => AlignItems::SelfStart,
            AlignSelf::SelfEnd => AlignItems::SelfEnd,
            AlignSelf::AnchorCenter => AlignItems::AnchorCenter,
            AlignSelf::Left => AlignItems::Left,
            AlignSelf::Right => AlignItems::Right,
        }
    }
}

/// `position`. Initial `Static`; NOT inherited.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Position {
    Static,
    Relative,
    Absolute,
    Fixed,
    /// `sticky` (E16-M4). One-shot render has scroll offset 0, so a sticky box is
    /// never "scrolled past" → it resolves to its in-flow (static) position;
    /// top/right/bottom/left insets are ignored. Real scroll tracking is out of
    /// scope (ROADMAP non-goals).
    Sticky,
}

/// `float`. Initial `None`; NOT inherited.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Float {
    None,
    Left,
    Right,
    /// E141-M1: by the direction of the containing block.
    InlineStart,
    InlineEnd,
}

/// `clear`. Initial `None`; NOT inherited.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Clear {
    None,
    Left,
    Right,
    Both,
    InlineStart, // E141-M1
    InlineEnd,
}

/// `column-span` (E66-M2). Initial `None`; NOT inherited. `All` makes a block
/// child of a multicol container span all columns.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ColumnSpan {
    None,
    All,
}

/// `column-wrap` (CSS Multicol 2 §4.4).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ColumnWrap {
    #[default]
    Auto,
    Nowrap,
    Wrap,
}

/// `column-fill` (E66-M3). Initial `Balance`; NOT inherited. `Balance` (default)
/// distributes content evenly across columns; `Auto` fills each column to the
/// container's definite content height in order before moving to the next.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ColumnFill {
    Balance,
    Auto,
}

/// E142-M3: `break-before`, `break-after` and `break-inside` (CSS Break 3 §3).
/// Initial `Auto`; NOT inherited.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Break {
    Auto,
    Avoid,
    AvoidColumn,
    AvoidPage,
    AvoidRegion,
    Always,
    All,
    Column,
    Page,
    Left,
    Right,
    Recto,
    Verso,
    Region,
}

impl Break {
    /// Whether no column may end there.
    pub fn avoids_column(self) -> bool {
        matches!(self, Break::Avoid | Break::AvoidColumn)
    }

    /// Whether a column has to end there.
    pub fn forces_column(self) -> bool {
        matches!(self, Break::Always | Break::All | Break::Column)
    }
}

/// `overflow` (E13-M4). Initial `Visible`; NOT inherited. `scroll`/`auto` clip
/// their content like `hidden`/`clip` and paint an overlay scrollbar when the
/// content overflows vertically (E37-M1; see `properties::overflow_of`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Overflow {
    Visible,
    Hidden,
    Clip,
    // E37-M1: scroll/auto clip content (like hidden) + paint an overlay scrollbar.
    Scroll,
    Auto,
}

/// E108-M8: `overflow-x` and `overflow-y`. When one of them scrolls both do: a
/// computed style has no `visible` or `clip` next to another value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Overflows {
    pub x: Overflow,
    pub y: Overflow,
}

impl Overflows {
    pub const VISIBLE: Overflows = Overflows { x: Overflow::Visible, y: Overflow::Visible };

    /// Whether nothing is cut off.
    pub fn visible(self) -> bool {
        self == Overflows::VISIBLE
    }

    /// Whether it is a scroll container, also one just scripts scroll.
    pub fn scrolls(self) -> bool {
        self.axes().contains(&true)
    }

    /// E207-M4: whether it scrolls horizontally, and vertically.
    pub fn axes(self) -> [bool; 2] {
        [self.x, self.y].map(|o| !matches!(o, Overflow::Visible | Overflow::Clip))
    }

    /// What it computes to.
    pub(crate) fn computed(self) -> Overflows {
        // E207-M4: `clip` stays: nothing scrolls that way (CSS Overflow 3 §3.1).
        let next_to = |o| if o == Overflow::Visible { Overflow::Auto } else { o };
        if self.scrolls() { Overflows { x: next_to(self.x), y: next_to(self.y) } } else { self }
    }
}

/// `scrollbar-width` (E37-M3). Initial `Auto`; NOT inherited. `Thin` paints a
/// narrower overlay scrollbar; `None` hides it (no paint).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScrollbarWidth {
    Auto,
    Thin,
    None,
}

/// `scrollbar-gutter` (E60-M1). Initial `Auto`; NOT inherited. On a scroll
/// container (overflow scroll/auto/hidden) `Stable` reserves a scrollbar-width
/// gutter on the inline-end edge even when not overflowing; `StableBothEdges`
/// reserves on both edges — narrowing the content box. 1 byte.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScrollbarGutter {
    // E60-M1
    Auto,
    Stable,
    StableBothEdges,
}

/// `text-overflow` (E16-M4). Initial `Clip`; NOT inherited. `Ellipsis` truncates
/// the line at layout time (only when the line can't wrap and overflow is
/// clipped); paint is unchanged.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextOverflow {
    Clip,
    Ellipsis,
}

/// `hyphens` (E22-M3). Initial `Manual`; inherited. `Auto` behaves like
/// `Manual` (no dictionary): soft hyphens (U+00AD) are honored as break
/// opportunities, but words are never auto-hyphenated.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Hyphens {
    None,
    Manual,
    Auto,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BorderStyle {
    None,
    /// E108-M9: none, nor another border where those of a table meet.
    Hidden,
    Solid,
    Dashed,
    Dotted,
    Double,
    // E108-M9
    Groove,
    Ridge,
    Inset,
    Outset,
}

impl BorderStyle {
    /// `none` or `hidden`.
    pub fn is_none(self) -> bool {
        matches!(self, BorderStyle::None | BorderStyle::Hidden)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextAlign {
    Start,
    End,
    Left,
    Right,
    Center,
    Justify,
    /// E211-M2: the last lines too.
    JustifyAll,
    /// E211-M2: only as declared, and in `text-align-last` (where it does nothing).
    MatchParent,
}

/// `text-justify`. Initial `Auto`; INHERITED (E22-M2). `Auto`/`InterWord` both
/// distribute slack via inter-word gaps; `None` disables justification.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextJustify {
    Auto,
    InterWord,
    /// E237-M1
    InterCharacter,
    None,
}

/// `direction`. Initial `Ltr`; INHERITED. Sets the inline base direction (E6-M3).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    Ltr,
    Rtl,
}

/// `unicode-bidi` (E6-M3, E159-M3). Initial `Normal`; NOT inherited.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnicodeBidi {
    Normal,
    Embed,
    BidiOverride,
    Isolate,
    IsolateOverride,
    Plaintext,
}

/// `writing-mode` (E18-M3). Initial `HorizontalTb`; INHERITED.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WritingMode {
    HorizontalTb,
    VerticalRl,
    VerticalLr,
    SidewaysRl,
    SidewaysLr,
    /// E208-M2: never a computed value: that of a vertical box while layout has the page
    /// turned so that its lines run from left to right.
    Turned,
    /// The same for a box in one of those with lines the same way, for which layout turns the
    /// page once more; whether its first line is the lowest there.
    Parallel(bool),
}

impl WritingMode {
    /// True for the vertical modes (block axis runs horizontally).
    pub fn is_vertical(self) -> bool {
        !matches!(self, WritingMode::HorizontalTb | WritingMode::Turned | WritingMode::Parallel(_))
    }

    /// Whether the first line is at the right.
    pub fn from_right(self) -> bool {
        matches!(self, WritingMode::VerticalRl | WritingMode::SidewaysRl)
    }
}

/// A `clip-path` geometry-box reference (E70-M2). Selects which box rect the
/// shape resolves against; `None` on the style means the CSS default `border-box`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClipGeometryBox {
    BorderBox,
    PaddingBox,
    ContentBox,
    MarginBox,
    /// E212-M5: those of an SVG element, and what they are of a box: `of_box`.
    FillBox,
    StrokeBox,
    ViewBox,
}

impl ClipGeometryBox {
    pub fn of_box(self) -> ClipGeometryBox {
        match self {
            ClipGeometryBox::FillBox => ClipGeometryBox::ContentBox,
            ClipGeometryBox::StrokeBox | ClipGeometryBox::ViewBox => ClipGeometryBox::BorderBox,
            b => b,
        }
    }
}

/// A `clip-path` basic shape (E32-M1). Lengths/percentages resolve against the
/// box at paint time; percentages are relative to the border-box size.
#[derive(Debug, Clone, PartialEq)]
pub enum ClipShape {
    /// `inset(top right bottom left [round …])` (margins inward from each edge),
    /// and what `rect()` and `xywh()` stand for (CSS Shapes 1 §3.1).
    Inset {
        top: LengthPct,
        right: LengthPct,
        bottom: LengthPct,
        left: LengthPct,
        round: Option<Box<Corners>>,
    },
    /// `circle(r at cx cy)`; `r` default closest-side.
    Circle {
        r: ClipRadius,
        cx: LengthPct,
        cy: LengthPct,
    },
    /// `ellipse(rx ry at cx cy)`.
    Ellipse {
        rx: ClipRadius,
        ry: ClipRadius,
        cx: LengthPct,
        cy: LengthPct,
    },
    /// `polygon(x1 y1, x2 y2, …)`.
    Polygon(Vec<(LengthPct, LengthPct)>),
    /// `path("<svg-path-data>")` (E70-M1). Stores the raw path-data string;
    /// the paint crate parses it (the style crate must not depend on `PathOp`).
    /// Coordinates are path-local: (0,0) maps to the box's border-box top-left.
    Path(String),
    /// E108-M9: a `polygon()` or `path()` filled by the even-odd rule.
    EvenOdd(Box<ClipShape>),
    /// E138-M3: `url(#id)` of a `<clipPath>` (only in `clip-path`).
    Url(String),
    /// E138-M4: `shape()`, from its `from` point on.
    Shape(Vec<ShapeCmd>),
    /// E138-M10: between two shapes, this far: their paths are mixed when the
    /// size of the box is known.
    Mix(Box<(ClipShape, ClipShape, f32)>),
}

/// E212-M2: what `shape-outside` takes for the shape of a float.
#[derive(Debug, Clone, PartialEq)]
pub enum ShapeOutside {
    /// One of its boxes, with the corners it has.
    Area(ClipGeometryBox),
    Shape(ClipShape, ClipGeometryBox),
    /// Where the image, in its content box, is opaque enough.
    Image(BgImage),
}

/// E138-M4: a command of `shape()` (CSS Shapes 2 §3.1): `by` (else `to`) `end`.
#[derive(Debug, Clone, PartialEq)]
pub struct ShapeCmd {
    pub kind: ShapeKind,
    pub by: bool,
    pub end: (LengthPct, LengthPct),
}

/// What `ShapeCmd` draws. The curves have at most two control points; without
/// all of its own, a `Smooth` one goes on as the one before it.
#[derive(Debug, Clone, PartialEq)]
pub enum ShapeKind {
    Move,
    Line,
    HLine,
    VLine,
    Curve(Vec<ShapeControl>),
    Smooth(Vec<ShapeControl>),
    /// The angle in degrees; without a second radius both are the first.
    Arc { radii: (LengthPct, Option<LengthPct>), rotate: f32, large: bool, cw: bool },
    Close,
}

/// A control point, and from where.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ShapeControl {
    pub at: (LengthPct, LengthPct),
    pub from: ShapeFrom,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShapeFrom {
    Start,
    End,
    Origin,
}

/// E108-M9: `round …` of a basic shape, as `border-radius` (px, percent, and
/// both again for the vertical radii if those differ).
#[derive(Debug, Clone, PartialEq)]
pub struct Corners {
    pub px: [f32; 4],
    pub pct: [f32; 4],
    pub v: Option<Box<[[f32; 4]; 2]>>,
}

/// A `circle`/`ellipse` radius (E32-M1).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ClipRadius {
    Length(LengthPct),
    ClosestSide,
    FarthestSide,
    ClosestCorner,
    FarthestCorner,
}

impl ClipRadius {
    /// Of a circle around `(cx, cy)` in a box of this size (CSS Shapes 1 §3.1).
    pub fn circle(self, (w, h): (f32, f32), (cx, cy): (f32, f32)) -> f32 {
        let (x, y) = (cx.abs().min((w - cx).abs()), cy.abs().min((h - cy).abs()));
        let (far_x, far_y) = (cx.abs().max((w - cx).abs()), cy.abs().max((h - cy).abs()));
        match self {
            ClipRadius::Length(l) => l.resolve(w.hypot(h) / std::f32::consts::SQRT_2),
            ClipRadius::ClosestSide => x.min(y),
            ClipRadius::FarthestSide => far_x.max(far_y),
            ClipRadius::ClosestCorner => x.hypot(y),
            ClipRadius::FarthestCorner => far_x.hypot(far_y),
        }
    }

    /// Of an ellipse on the axis `len` long, its centre at `c`.
    pub fn axis(self, len: f32, c: f32) -> f32 {
        let (near, far) = (c.abs().min((len - c).abs()), c.abs().max((len - c).abs()));
        match self {
            ClipRadius::Length(l) => l.resolve(len),
            ClipRadius::ClosestSide => near,
            ClipRadius::FarthestSide => far,
            ClipRadius::ClosestCorner => near * std::f32::consts::SQRT_2,
            ClipRadius::FarthestCorner => far * std::f32::consts::SQRT_2,
        }
    }
}

/// `content-visibility` (E31-M1). `Auto` is treated as `Visible` (no
/// viewport-intersection model).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ContentVisibility {
    #[default]
    Visible,
    Hidden,
    Auto,
}

/// `container-type` (E25-M1): whether the element establishes a query container,
/// and on which axes its size can be queried.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ContainerType {
    /// Not a query container (`normal`).
    #[default]
    Normal,
    /// `inline-size`: a query container sized on the inline axis only.
    InlineSize,
    /// `size`: a query container sized on both axes.
    Size,
}

/// `text-orientation` (E18-M3). Initial `Mixed`; INHERITED. In this MVP `Mixed`
/// is treated like `Sideways` (rotated runs); `Upright` stacks single chars.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextOrientation {
    Mixed,
    Upright,
    Sideways,
}

/// `pointer-events` (E51-M3). Initial `Auto`; INHERITED. `None`: the element is not
/// a target for pointer events; those after it are for the shapes of an SVG (E156-M3).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PointerEvents {
    // E51-M3
    Auto,
    None,
    BoundingBox,
    Visiblepainted,
    Visiblefill,
    Visiblestroke,
    Visible,
    Painted,
    Fill,
    Stroke,
    All,
}

/// E107-M5: the `cursor` keywords, in [`ComputedStyle::cursor`] index order.
pub const CURSOR_KEYWORDS: &[&str] = &[
    "auto",
    "default",
    "none",
    "context-menu",
    "help",
    "pointer",
    "progress",
    "wait",
    "cell",
    "crosshair",
    "text",
    "vertical-text",
    "alias",
    "copy",
    "move",
    "no-drop",
    "not-allowed",
    "grab",
    "grabbing",
    "all-scroll",
    "col-resize",
    "row-resize",
    "n-resize",
    "e-resize",
    "s-resize",
    "w-resize",
    "ne-resize",
    "nw-resize",
    "se-resize",
    "sw-resize",
    "ew-resize",
    "ns-resize",
    "nesw-resize",
    "nwse-resize",
    "zoom-in",
    "zoom-out",
];

/// E107-M5: the `user-select` keywords, in [`ComputedStyle::user_select`]
/// index order.
pub const USER_SELECT_KEYWORDS: &[&str] = &["auto", "text", "none", "contain", "all"];

/// `visibility` (E83-M3). Initial `Visible`; INHERITED. Anything but `Visible`
/// paints nothing of its own and is not hit-tested, but keeps its layout space.
// shortcut: `Collapse` is treated as `Hidden` — table row/column collapsing is
// not implemented; upgrade when tables need it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Visibility {
    Visible,
    Hidden,
    Collapse,
}

/// `text-transform`. Initial `None`; INHERITED (E6-M3).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextTransform {
    None,
    Uppercase,
    Lowercase,
    Capitalize,
    /// E237-M2
    MathAuto,
}

/// E237-M4: `hanging-punctuation`. Initial: none; INHERITED.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct HangingPunctuation {
    pub first: bool,
    pub last: bool,
    /// `force-end` (`true`) or `allow-end`
    pub end: Option<bool>,
}

/// `white-space`. Initial `Normal`; INHERITED (E6-M3).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WhiteSpace {
    Normal,
    Pre,
    Nowrap,
    PreWrap,
    PreLine,
    BreakSpaces,
}

impl WhiteSpace {
    /// Whitespace runs (incl. newlines, except a preserved `\n`) collapse to one
    /// space. True for normal / nowrap / pre-line.
    pub fn collapses(self) -> bool {
        matches!(
            self,
            WhiteSpace::Normal | WhiteSpace::Nowrap | WhiteSpace::PreLine
        )
    }
    /// Segment breaks (`\n`) are preserved as forced line breaks. True for
    /// pre / pre-wrap / pre-line / break-spaces.
    pub fn preserves_newlines(self) -> bool {
        matches!(
            self,
            WhiteSpace::Pre | WhiteSpace::PreWrap | WhiteSpace::PreLine | WhiteSpace::BreakSpaces
        )
    }
    /// The line may wrap at soft break opportunities (spaces). True for
    /// normal / pre-wrap / pre-line / break-spaces.
    pub fn wraps(self) -> bool {
        matches!(
            self,
            WhiteSpace::Normal
                | WhiteSpace::PreWrap
                | WhiteSpace::PreLine
                | WhiteSpace::BreakSpaces
        )
    }
}

/// `text-wrap`. Initial `Wrap`; INHERITED (E56-M3).
/// `balance`/`pretty` are stored but behave as `wrap` (MVP).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextWrap {
    Wrap,
    Nowrap,
    Balance,
    Pretty,
}

/// E109-M4: `line-break`. Initial `Auto`; INHERITED. Only `loose` changes
/// breaking (CJK kinsoku); `normal` / `strict` behave as `auto`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LineBreak {
    Auto,
    Loose,
    Normal,
    Strict,
    Anywhere,
}

/// E140-M2: `text-spacing-trim` (CSS Text 4 §8.6). Initial `Normal`; INHERITED.
/// `auto` is laid out as `normal`.
// shortcut: not the values that name one position (`space-start`, `trim-adjacent`,
// `allow-end`…); no browser has them yet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextSpacingTrim {
    Normal,
    Auto,
    SpaceAll,
    SpaceFirst,
    TrimStart,
    TrimBoth,
    TrimAll,
}

/// E140-M2: the keywords of `font-variant-east-asian` and the features they turn
/// on, in the order they are serialized; one of the first six, one of the next two.
pub(crate) const EAST_ASIAN: [(&str, &[u8; 4]); 9] = [
    ("jis78", b"jp78"),
    ("jis83", b"jp83"),
    ("jis90", b"jp90"),
    ("jis04", b"jp04"),
    ("simplified", b"smpl"),
    ("traditional", b"trad"),
    ("full-width", b"fwid"),
    ("proportional-width", b"pwid"),
    ("ruby", b"ruby"),
];

/// `word-break`. Initial `Normal`; INHERITED (E22-M1).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WordBreak {
    Normal,
    BreakAll,
    KeepAll,
    /// E237-M1: no breaks within a word of a script that has no spaces.
    Manual,
    /// Legacy: `normal` with `overflow-wrap: anywhere` (Text 3 §5.2).
    BreakWord,
}

/// `overflow-wrap` (alias `word-wrap`). Initial `Normal`; INHERITED (E22-M1).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OverflowWrap {
    Normal,
    BreakWord,
    Anywhere,
}

/// `tab-size`. Initial `Number(8.0)`; INHERITED (E22-M1). `Number(n)` is `n`
/// advance widths of `'0'`; `Px(p)` is an absolute length.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum TabSize {
    Number(f32),
    Px(f32),
}

/// `font-weight`, normalized to a numeric weight. `normal`→400, `bold`→700.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FontWeight(pub u16);

/// E149-M2: what a font is asked for besides the axes of `font-variation-settings`
/// (no page can write a tag with a zero): it goes to the font along with them.
/// `font-stretch`, in percent, when it is not 100.
pub const FONT_STRETCH: [u8; 4] = *b"\0wid";
/// The angle of `font-style: oblique <angle>`, in degrees.
pub const FONT_SLANT: [u8; 4] = *b"\0sla";
/// `font-size-adjust`: how high an "x" is, by the font size; -1: `from-font`.
pub const SIZE_ADJUST: [u8; 4] = *b"\0adj";
/// 1: `font-optical-sizing: none`.
pub const NO_OPTICAL_SIZE: [u8; 4] = *b"\0ops";
/// 1: `font-synthesis-style: none`.
pub const NO_OBLIQUE: [u8; 4] = *b"\0syn";
/// E152-M1: 1: `font-synthesis-weight: none`.
pub const NO_BOLD: [u8; 4] = *b"\0nbo";
/// 1: `font-synthesis-small-caps: none`.
pub const NO_SMALL_CAPS: [u8; 4] = *b"\0nsc";
/// E149-M1: a feature: capitals to draw smaller when the font has no small ones;
/// 1: those of small letters, 2: all.
pub const SMALL_CAPS: [u8; 4] = *b"\0cap";

/// E237-M6: as features of a run: the letter before and after it that its own join.
pub const BESIDE: [[u8; 4]; 2] = [*b"\0bef", *b"\0aft"];

/// What is special about the shape of a text run, but for its style.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct RunForm {
    /// E140-M2: a fullwidth mark that `text-spacing-trim` sets half width.
    pub half: bool,
    /// E237-M6: the letters of a cursive script before and after it in the text, in another
    /// box or on another line: it has the forms that join those.
    pub beside: [Option<char>; 2],
}

/// E237-M6: whether `c` is of a script whose letters join (CSS Text 3, appendix D).
pub fn is_cursive(c: char) -> bool {
    matches!(c, '\u{600}'..='\u{74F}' | '\u{750}'..='\u{77F}' | '\u{7C0}'..='\u{7FF}' | '\u{840}'..='\u{8FF}'
        | '\u{1800}'..='\u{18AF}' | '\u{A840}'..='\u{A87F}' | '\u{FB50}'..='\u{FDFF}' | '\u{FE70}'..='\u{FEFC}'
        | '\u{10AC0}'..='\u{10AFF}' | '\u{10B80}'..='\u{10BAF}' | '\u{10D00}'..='\u{10D3F}' | '\u{10F30}'..='\u{10FFF}'
        | '\u{1E900}'..='\u{1E95F}')
}

impl RunForm {
    /// The form of the part `from..to` of a `text` in this one.
    pub fn cut(self, text: &str, from: usize, to: usize) -> RunForm {
        if text.is_ascii() {
            return self;
        }
        // Past the marks on a letter.
        let joins = |c: &char| is_cursive(*c) && c.is_alphabetic() || *c == '\u{200D}';
        let on = |c: &char| !c.is_alphabetic() && is_cursive(*c) && !c.is_numeric() && !c.is_ascii_punctuation();
        let before = text[..from].chars().rev().find(|c| !on(c)).filter(joins);
        let after = text[to..].chars().find(|c| !on(c)).filter(joins);
        let beside = [if from > 0 { before } else { self.beside[0] }, if to < text.len() { after } else { self.beside[1] }];
        RunForm { beside, ..self }
    }

    /// Say so in the features `to`.
    pub fn tell(self, to: &mut Vec<([u8; 4], u32)>) {
        to.extend(BESIDE.into_iter().zip(self.beside).filter_map(|(tag, c)| Some((tag, c? as u32))));
    }
}

/// `font-style`. Initial `Normal`; inherited. `oblique <angle>` folds to
/// `Oblique` (the angle is not modeled). Matched like italic at font selection.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FontStyle {
    Normal,
    Italic,
    Oblique,
}

/// `font-kerning` (E46-M1). Initial `Auto`; inherited. `None` disables the
/// OpenType `kern` feature during shaping; `Auto`/`Normal` leave it enabled
/// (the shaper's default). 1 byte so it doesn't grow `ComputedStyle`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FontKerning {
    Auto,
    Normal,
    None,
}

/// `font-variant-caps` (E46-M2). Initial `Normal`; INHERITED. Maps to OpenType
/// case features during shaping. 1 byte so it doesn't grow `ComputedStyle`.
/// MVP keywords; `Unicase`/`TitlingCaps` deferred.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FontVariantCaps {
    Normal,
    /// `smcp`
    SmallCaps,
    /// `smcp` + `c2sc`
    AllSmallCaps,
    /// `pcap`
    PetiteCaps,
    /// `pcap` + `c2pc`
    AllPetiteCaps,
    /// `unic`
    // shortcut: not made up when the font has none of these two; draw the capitals smaller
    // for `unicase` when a page uses it.
    Unicase,
    /// `titl`
    TitlingCaps,
}

/// `font-variant-ligatures` (E46-M2). Initial `Normal`; INHERITED. Maps to the
/// `liga`/`clig`/`dlig` features. The variants here are mutually exclusive (MVP:
/// one value at a time; the full grammar combines several but a single keyword
/// covers the roadmap cases). 1 byte.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FontVariantLigatures {
    Normal,
    /// `none`: liga 0, clig 0, dlig 0
    None,
    /// `common-ligatures`: liga 1, clig 1
    Common,
    /// `no-common-ligatures`: liga 0, clig 0
    NoCommon,
    /// `discretionary-ligatures`: dlig 1
    Discretionary,
    /// `no-discretionary-ligatures`: dlig 0
    NoDiscretionary,
}

/// `font-variant-numeric` (E46-M2). Initial `Normal`; INHERITED. Maps to the
/// figure features. MVP: one keyword at a time (the four roadmap cases). 1 byte.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FontVariantNumeric {
    Normal,
    /// `tabular-nums` → `tnum`
    Tabular,
    /// `proportional-nums` → `pnum`
    Proportional,
    /// `oldstyle-nums` → `onum`
    Oldstyle,
    /// `lining-nums` → `lnum`
    Lining,
}

/// `text-decoration-line`. A bitset so underline+overline can combine.
/// `NONE` is the empty set. Stored as a small `u8` wrapper (no external dep).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TextDecorationLine(u8);

impl TextDecorationLine {
    pub const NONE: TextDecorationLine = TextDecorationLine(0);
    pub const UNDERLINE: TextDecorationLine = TextDecorationLine(1);
    pub const OVERLINE: TextDecorationLine = TextDecorationLine(2);
    pub const LINE_THROUGH: TextDecorationLine = TextDecorationLine(4);

    pub fn contains(self, f: TextDecorationLine) -> bool {
        self.0 & f.0 != 0
    }
    pub fn insert(&mut self, f: TextDecorationLine) {
        self.0 |= f.0;
    }
    pub fn is_none(self) -> bool {
        self.0 == 0
    }
}

/// E94-M2: decoration lines with the color / style / thickness (px, `auto`
/// resolved) they are drawn in — a box's own (`own_decoration`) or the set it
/// inherits from its decorating ancestors (`text_decoration_propagated`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DecorationPaint {
    pub line: TextDecorationLine,
    pub color: Rgba,
    pub style: TextDecorationStyle,
    pub thickness: f32,
    /// E134-M3: `thickness` is `auto`: of `font_size`.
    pub auto: bool,
    /// E216-M3: `text-decoration-inset`; and if the thickness and the place are the font's.
    pub inset: [f32; 2],
    pub from_font: (bool, bool),
    /// E108-M9: `text-underline-offset` and `-position` of that box.
    pub offset: Option<f32>,
    pub position: UnderlinePosition,
    /// How far its baseline is below that of the text, which is raised.
    pub shift: f32,
    pub font_size: f32,
}

/// `text-decoration-thickness: auto` (E41-M2): a tenth of the font size.
fn auto_thickness(font_size: f32) -> f32 {
    (font_size / 10.0).max(1.0)
}

/// `text-underline-position` (E108-M9). `Left`, `Right`: of vertical text.
// shortcut: `under` with a side is that side; a pair when a page needs it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum UnderlinePosition {
    #[default]
    Auto,
    Under,
    Left,
    Right,
}

impl DecorationPaint {
    pub const NONE: DecorationPaint = DecorationPaint {
        line: TextDecorationLine::NONE,
        color: BLACK,
        style: TextDecorationStyle::Solid,
        thickness: 1.0,
        auto: false,
        inset: [0.0; 2],
        from_font: (false, false),
        offset: None,
        position: UnderlinePosition::Auto,
        shift: 0.0,
        font_size: 0.0,
    };
}

/// E95-M5: the decorating boxes drawing on a box's text, outermost first —
/// each box's own lines in its own values (CSS Text Decoration §2). Inline and
/// `Copy` so inheriting / comparing styles stays cheap.
// shortcut: at most 4 boxes (past that the outermost is dropped); grow the
// array when a page nests more decorating boxes.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DecorationBoxes {
    len: u8,
    /// E108-M9: the font size of the box they are propagated from.
    font_size: f32,
    // Slots past `len` stay `NONE`, so the derived `PartialEq` is exact.
    boxes: [DecorationPaint; 4],
}

impl DecorationBoxes {
    pub const NONE: DecorationBoxes = DecorationBoxes {
        len: 0,
        font_size: 0.0,
        boxes: [DecorationPaint::NONE; 4],
    };

    pub fn as_slice(&self) -> &[DecorationPaint] {
        &self.boxes[..self.len as usize]
    }

    /// Every line drawn by any of the boxes.
    pub fn lines(&self) -> TextDecorationLine {
        TextDecorationLine(self.as_slice().iter().fold(0, |a, d| a | d.line.0))
    }

    fn push(&mut self, d: DecorationPaint) {
        if self.len as usize == self.boxes.len() {
            self.boxes.rotate_left(1);
            self.len -= 1;
        }
        self.boxes[self.len as usize] = d;
        self.len += 1;
    }
}

/// `text-emphasis-style` (E41-M3). A mark drawn over/under each base character.
/// `filled` = solid fill, else a stroked/open outline. INHERITED per spec.
#[derive(Debug, Clone, PartialEq)]
pub struct EmphasisMark {
    pub filled: bool,
    pub shape: EmphasisShape,
}

impl EmphasisMark {
    /// E216-M1: the character it is (CSS Text Decoration 4 §3.1).
    pub fn text(&self, vertical: bool) -> &str {
        let [filled, open] = match &self.shape {
            EmphasisShape::Str(s) => return s,
            EmphasisShape::Auto if vertical => ["\u{FE45}", "\u{FE46}"],
            EmphasisShape::Dot => ["\u{2022}", "\u{25E6}"],
            EmphasisShape::Auto | EmphasisShape::Circle => ["\u{25CF}", "\u{25CB}"],
            EmphasisShape::DoubleCircle => ["\u{25C9}", "\u{25CE}"],
            EmphasisShape::Triangle => ["\u{25B2}", "\u{25B3}"],
            EmphasisShape::Sesame => ["\u{FE45}", "\u{FE46}"],
        };
        if self.filled { filled } else { open }
    }
}

/// `border-image-slice` (E68-M1): the four 9-slice offsets into the source
/// image. Each side is either a px count (`percent[k] == false`) or a fraction
/// of the relevant image dimension (`percent[k] == true`; the stored value is
/// the fraction, e.g. `0.1` for `10%`). `fill` = keep the middle region (parsed
/// but not painted until M2). Order of `percent`: top, right, bottom, left.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct BorderImageSlice {
    pub top: f32,
    pub right: f32,
    pub bottom: f32,
    pub left: f32,
    pub percent: [bool; 4],
    pub fill: bool,
}

/// `border-image-repeat` (E68-M2). How an edge slice is tiled into its edge
/// region. `Space` is parsed but painted as `Repeat` (MVP). Initial `Stretch`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum BorderImageRepeat {
    #[default]
    Stretch,
    Repeat,
    Round,
    Space,
}

/// `border-image-width` (E68-M2). One side's dest border thickness. `Number(n)`
/// is `n` × the corresponding used `border-width`; `Length(px)` an absolute px;
/// `Percent(f)` a fraction of the border-box width (left/right sides) or height
/// (top/bottom sides); `Auto` uses the slice's natural (resolved) px size.
/// Initial `Number(1.0)` per CSS (`border-image-width: 1`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum BorderImageWidth {
    Auto,
    Number(f32),
    Length(f32),
    Percent(f32),
    /// E200-M2: px and a fraction, added.
    Calc(f32, f32),
}

/// `border-image` (E68-M1; E68-M2 adds `repeat`/`width`; E68-M3 adds `outset`
/// + gradient source). Boxed on `ComputedStyle`. Carries the
/// `border-image-source`, the `border-image-slice`, the `border-image-repeat`
/// (`[horizontal, vertical]` — index 0 tiles the top/bottom edges, index 1 the
/// left/right edges), the `border-image-width` (`[top, right, bottom, left]`),
/// and the `border-image-outset` (`[top, right, bottom, left]`, px).
#[derive(Debug, Clone, PartialEq)]
pub struct BorderImage {
    /// `None`: `none`.
    pub source: Option<BgImage>,
    pub slice: BorderImageSlice,
    /// [horizontal, vertical]. Initial `[Stretch, Stretch]`.
    pub repeat: [BorderImageRepeat; 2],
    /// top/right/bottom/left. Initial `[Number(1.0); 4]`.
    pub width: [BorderImageWidth; 4],
    /// top/right/bottom/left (E68-M3): `Number`s and `Length`s.
    pub outset: [BorderImageWidth; 4],
}

/// CSS Motion Path `offset-path` value (E69-M1). M3 adds `Ray{..}`/`Shape(..)`.
#[derive(Debug, Clone, PartialEq)]
pub enum OffsetPathValue {
    None,
    /// `path("<svg-path-data>")` — the raw path data string.
    Path(String),
    /// `ray(<angle>)` (E69-M3) — a ray from the box's static position in the CSS
    /// gradient-angle direction (0deg = up, 90deg = right, clockwise). `angle` is
    /// radians. The optional size/`contain`/position keywords are ignored (MVP).
    Ray { angle: f32 },
    /// `circle()`/`ellipse()`/`inset()`/`polygon()` (E69-M3) — a basic shape whose
    /// perimeter is the motion path (resolved against the box's border box).
    Shape(ClipShape),
}

/// CSS Motion Path `offset-anchor` value (E69-M3). The point OF THE BOX that
/// rides the path. `Auto` = the box's `transform-origin` (MVP: box center,
/// matching M1/M2). `Position` resolves against the box size (x against width,
/// y against height), relative to the box top-left.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum OffsetAnchor {
    Auto,
    Position(LengthPct, LengthPct),
}

/// CSS Motion Path `offset-rotate` value (E69-M2). `Auto(extra)` = path tangent
/// plus `extra` radians (`auto`/`reverse`/`auto <angle>`); `Fixed(rad)` = a fixed
/// angle ignoring the tangent (`<angle>` alone).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum OffsetRotate {
    /// tangent + this many radians.
    Auto(f32),
    /// fixed angle in radians (no tangent).
    Fixed(f32),
}

/// CSS Motion Path (E69-M1) — `offset-path` + `offset-distance`. Boxed on
/// `ComputedStyle` so this rare feature doesn't grow the (stack-bounded) style.
/// M2 adds `rotate`; M3 adds `anchor`.
#[derive(Debug, Clone, PartialEq)]
pub struct OffsetPath {
    pub path: OffsetPathValue,
    /// `offset-distance` along the path. Initial `Px(0.0)`.
    pub distance: LengthPct,
    /// `offset-rotate` orientation. Initial `auto` → `Auto(0.0)`.
    pub rotate: OffsetRotate,
    /// `offset-anchor` (E69-M3) — which box point rides the path. Initial `Auto`
    /// (= box center, matching M1/M2).
    pub anchor: OffsetAnchor,
}

impl Default for OffsetPath {
    fn default() -> OffsetPath {
        OffsetPath {
            path: OffsetPathValue::None,
            distance: LengthPct::Px(0.0),
            rotate: OffsetRotate::Auto(0.0),
            anchor: OffsetAnchor::Auto,
        }
    }
}

impl Default for BorderImage {
    fn default() -> BorderImage {
        BorderImage {
            source: None,
            slice: BorderImageSlice {
                top: 1.0,
                right: 1.0,
                bottom: 1.0,
                left: 1.0,
                percent: [true; 4],
                fill: false,
            },
            repeat: [BorderImageRepeat::Stretch; 2],
            width: [BorderImageWidth::Number(1.0); 4],
            outset: [BorderImageWidth::Number(0.0); 4],
        }
    }
}

/// `text-emphasis-style` shape (E41-M3). `Str` carries an arbitrary string
/// (drawn small, centered) instead of a predefined mark.
#[derive(Debug, Clone, PartialEq)]
pub enum EmphasisShape {
    /// A circle, in vertical text a sesame.
    Auto,
    Dot,
    Circle,
    DoubleCircle,
    Triangle,
    Sesame,
    Str(String),
}

/// `text-decoration-style` (E41-M1). Initial `Solid`. NOT inherited.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextDecorationStyle {
    Solid,
    Double,
    Dotted,
    Dashed,
    Wavy,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ListStyleType {
    /// E236-M1: a `<counter-style>`.
    Style(Rc<crate::counter_style::CounterStyle>),
    /// E108-M7: a string is the marker of every item.
    Text(Rc<str>),
    None,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ListStylePosition {
    Outside,
    Inside,
}

/// One background image source (E16-M2). A `url(...)` raster/SVG image, or a
/// CSS `linear-gradient(...)`/`radial-gradient(...)`/`conic-gradient(...)`.
/// (`none`/unknown sources don't produce a layer.)
#[derive(Debug, Clone, PartialEq)]
pub enum BgImage {
    Url(String),
    Gradient(LinearGradient),
    /// `radial-gradient(...)` (E16-M3).
    Radial(RadialGradient),
    /// `conic-gradient(...)` (E16-M3).
    Conic(ConicGradient),
    /// E48-M3: `cross-fade()`: the sum of its images, each at its weight (E215-M5: of any
    /// number of them; the weights add up to 1 at most).
    CrossFade(Vec<(BgImage, f32)>),
}

/// `background-size` (E16-M2). `Explicit` carries one axis spec per axis.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum BgSize {
    Auto,
    Cover,
    Contain,
    Explicit(BgSizeAxis, BgSizeAxis),
}

/// One axis of an explicit `background-size` (E16-M2).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum BgSizeAxis {
    Auto,
    Length(LengthPct),
}

/// `background-repeat` (E16-M2). The two-keyword form folds to these.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BgRepeat {
    Repeat,
    NoRepeat,
    RepeatX,
    RepeatY,
    /// E93-M5: `space` / `round` on both axes (CSS Backgrounds §3.4).
    Space,
    Round,
}

/// Geometry box for `background-origin`/`background-clip` (E47-M1) and those of
/// masks. `origin` resolves position/percent-size; `clip` bounds the paint.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BgGeometryBox {
    BorderBox,
    PaddingBox,
    ContentBox,
    // E47-M2: `background-clip: text` (also `-webkit-background-clip: text`).
    // Not a rect — the background is clipped to the element's text glyphs.
    Text,
    /// Of a mask only.
    NoClip,
}

/// `background-attachment` (E47-M2). Per-layer. `Scroll`/`Local` position the
/// background against the element (one-shot has no scroll, so they are
/// equivalent here); `Fixed` positions it against the viewport origin (0,0).
/// Initial `Scroll`. 1 byte to keep `BackgroundLayer` small.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BgAttachment {
    Scroll,
    Local,
    Fixed,
}

/// One comma-separated background layer (E16-M2). Layers paint back-to-front
/// (last layer is bottom-most), above the single `background_color`.
///
/// E47-M1: `origin` (background-origin) is the box the image's position +
/// percentage size resolve against; `clip` (background-clip) bounds the painted
/// area.
#[derive(Debug, Clone, PartialEq)]
pub struct BackgroundLayer {
    pub image: BgImage,
    pub size: BgSize,
    pub position: (LengthPct, LengthPct),
    pub repeat: BgRepeat,
    // E47-M1
    pub origin: BgGeometryBox,
    pub clip: BgGeometryBox,
    // E47-M2
    pub attachment: BgAttachment,
}

impl BackgroundLayer {
    /// A layer with the initial values.
    pub fn new(image: BgImage) -> BackgroundLayer {
        BackgroundLayer {
            image,
            size: BgSize::Auto,
            position: (LengthPct::Percent(0.0), LengthPct::Percent(0.0)),
            repeat: BgRepeat::Repeat,
            origin: BgGeometryBox::PaddingBox,
            clip: BgGeometryBox::BorderBox,
            attachment: BgAttachment::Scroll,
        }
    }
}

/// E108-M7: the `background-*` lists as declared, which the layers of
/// whatever `background-image` wins take their values from.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct BackgroundLists {
    pub size: Vec<BgSize>,
    pub position: Vec<(LengthPct, LengthPct)>,
    pub repeat: Vec<BgRepeat>,
    pub origin: Vec<BgGeometryBox>,
    pub clip: Vec<BgGeometryBox>,
    pub attachment: Vec<BgAttachment>,
}

impl BackgroundLists {
    pub(crate) fn push(&mut self, l: &BackgroundLayer) {
        self.size.push(l.size);
        self.position.push(l.position);
        self.repeat.push(l.repeat);
        self.origin.push(l.origin);
        self.clip.push(l.clip);
        self.attachment.push(l.attachment);
    }
}

/// `mask-mode` (E21-M3). `Alpha` uses the source's alpha channel as coverage;
/// `Luminance` uses its luminance (× alpha). Initial `Alpha`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MaskMode {
    Alpha,
    Luminance,
}

/// `mask-composite`: how a layer is put together with those below it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MaskComposite {
    Add,
    Subtract,
    Intersect,
    Exclude,
}

/// A computed `mask` layer (E21-M3): placed as a background's (E108-M9).
#[derive(Debug, Clone, PartialEq)]
pub struct MaskSpec {
    pub layer: BackgroundLayer,
    pub mode: MaskMode,
    pub composite: MaskComposite,
}

impl MaskSpec {
    /// A layer with the initial values.
    pub(crate) fn new(image: BgImage) -> MaskSpec {
        let layer = BackgroundLayer { origin: BgGeometryBox::BorderBox, ..BackgroundLayer::new(image) };
        MaskSpec { layer, mode: MaskMode::Alpha, composite: MaskComposite::Add }
    }
}

/// E108-M9: the `mask-*` lists as declared (see `BackgroundLists`).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct MaskLists {
    pub layer: BackgroundLists,
    pub mode: Vec<MaskMode>,
    pub composite: Vec<MaskComposite>,
}

/// A parsed `linear-gradient(...)`. `angle_deg` is in CSS degrees (0deg = to
/// top, 90deg = to right, growing clockwise). `stops` has ≥ 2 entries. (E2-M5
/// §1.1)
#[derive(Debug, Clone, PartialEq)]
pub struct LinearGradient {
    pub angle_deg: f32,
    /// E108-M9: `to top right` as (1, -1): the angle depends on the box.
    pub corner: Option<(f32, f32)>,
    pub stops: Vec<GradientStop>,
    /// E48-M1: `repeating-linear-gradient(...)` tiles the stop pattern.
    pub repeating: bool,
    /// E108-M9: `in oklab`
    pub mix: starfish_css::ColorMix,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GradientStop {
    pub color: Rgba,
    /// E149-M3: the colour itself when it is outside of sRGB, where `color` ends.
    pub wide: Option<starfish_css::WideColor>,
    /// Stop position; `None` = auto-spaced.
    pub pos: Option<GradientStopPos>,
    /// E108-M9: where, between the stop before and this one, their colours are
    /// mixed half and half.
    pub hint: Option<GradientStopPos>,
}

/// E49-M2: a gradient color-stop position. `Frac` is a fraction (a `%` stop, a
/// part of the turn, or an SVG offset) resolved at parse; `Px` is an absolute
/// px length normalized against the gradient extent (line length / radius) at
/// paint time.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum GradientStopPos {
    /// 0..1 fraction along the gradient line / radius / turn.
    Frac(f32),
    /// Absolute px, divided by the gradient extent at paint time.
    Px(f32),
    /// E108-M9: the sum of both.
    Calc { px: f32, frac: f32 },
}

/// A parsed `radial-gradient(...)`.
#[derive(Debug, Clone, PartialEq)]
pub struct RadialGradient {
    pub size: RadialSize,
    pub position: (LengthPct, LengthPct),
    pub stops: Vec<GradientStop>,
    /// E48-M1: `repeating-radial-gradient(...)` tiles the stop pattern.
    pub repeating: bool,
    pub mix: starfish_css::ColorMix,
}

/// E108-M9: how far a radial gradient reaches from its centre.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum RadialSize {
    /// To a side or a corner, the farthest or the closest one.
    To { circle: bool, far: bool, corner: bool },
    Radii(LengthPct, LengthPct),
}

/// A parsed `conic-gradient(...)`: `from_deg` 0 = up, growing clockwise; the
/// positions of the stops are parts of the turn.
#[derive(Debug, Clone, PartialEq)]
pub struct ConicGradient {
    pub from_deg: f32,
    pub position: (LengthPct, LengthPct),
    pub stops: Vec<GradientStop>,
    /// E48-M1: `repeating-conic-gradient(...)` repeats the wedge fan over the
    /// last stop's turn-fraction period.
    pub repeating: bool,
    pub mix: starfish_css::ColorMix,
}

/// One `box-shadow` layer (E2-M5 §3.1; E95-M3 adds `inset`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BoxShadow {
    pub offset_x: f32,
    pub offset_y: f32,
    /// ≥ 0.
    pub blur: f32,
    pub spread: f32,
    pub color: Rgba,
    /// E95-M3: drawn inside the padding box instead of outside the border box.
    pub inset: bool,
}

/// One `text-shadow` layer (offset + blur + color), no spread. INHERITED;
/// initial absent (E16-M3).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TextShadow {
    pub offset_x: f32,
    pub offset_y: f32,
    /// ≥ 0.
    pub blur: f32,
    pub color: Rgba,
}

/// `outline` (E16-M3). NOT inherited; initial `{width:0, style:None, color:black,
/// offset:0}`. The stroke grows OUTWARD from the border box (offset by `offset`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Outline {
    pub width: f32,
    pub style: BorderStyle,
    pub color: Rgba,
    pub offset: f32,
    /// E116-M3: `outline-style: auto`, drawn as `solid` (`style`) but kept
    /// for its computed value.
    pub auto: bool,
}

/// A `<length-percentage>` that must survive to paint time (a `%` resolves
/// against the box size, unknown in `style`). Used by `transform`'s translate
/// and by `transform-origin`. (`em`/`rem` already folded to px at parse.) (E5-M3)
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum LengthPct {
    Px(f32),
    /// `50%` → `Percent(50.0)`.
    Percent(f32),
    /// E108-M9: `calc(50% + 10px)`, or a length from the right or bottom edge.
    Calc { px: f32, percent: f32 },
}

impl LengthPct {
    /// In px, where 100% is `basis`.
    pub fn resolve(self, basis: f32) -> f32 {
        let (px, percent) = self.parts();
        px + percent / 100.0 * basis
    }

    /// The px and the percentage it adds up.
    pub fn parts(self) -> (f32, f32) {
        match self {
            LengthPct::Px(v) => (v, 0.0),
            LengthPct::Percent(p) => (0.0, p),
            LengthPct::Calc { px, percent } => (px, percent),
        }
    }
}

/// One parsed 2D transform function (E5-M3). Angles are normalized to RADIANS
/// at parse time; scales are unitless f32; translate keeps px/% (the `%`
/// resolves against the border-box at paint). `matrix` stores a,b,c,d,e,f.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum TransformFn {
    /// x, y.
    Translate(LengthPct, LengthPct),
    /// sx, sy.
    Scale(f32, f32),
    /// radians, clockwise.
    Rotate(f32),
    /// ax, ay in radians.
    Skew(f32, f32),
    /// a, b, c, d, e, f.
    Matrix([f32; 6]),
    /// E148-M1: a function that leaves the plane.
    Space(crate::SpaceFn),
}

/// The individual `translate`/`rotate`/`scale` transform properties (E45-M1).
/// Each is `None` when unset; the whole struct is boxed in `ComputedStyle`.
/// Composed into the effective transform in spec order (translate, rotate,
/// scale) before the `transform` property's functions.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct IndividualTransform {
    /// `translate: <x> [<y>]` — y defaults to 0.
    pub translate: Option<(LengthPct, LengthPct)>,
    /// `rotate: <angle>` — radians, clockwise.
    pub rotate: Option<f32>,
    /// `scale: <sx> [<sy>]` — sy defaults to sx.
    pub scale: Option<(f32, f32)>,
    /// E148-M1: their third values; `None`: 0, the z axis, 1.
    pub translate_z: Option<f32>,
    pub rotate_axis: Option<[f32; 3]>,
    pub scale_z: Option<f32>,
}

/// One parsed `filter` function (E21-M1). Lengths are folded to px and angles to
/// radians at parse time. Amounts are unitless fractions (`%` → /100).
#[derive(Debug, Clone, PartialEq)]
pub enum FilterFn {
    /// Gaussian blur standard deviation in px (≥ 0).
    Blur(f32),
    /// `brightness(b)` — linear scale (no clamp; may exceed 1).
    Brightness(f32),
    /// `contrast(k)` — pivot-0.5 scale (no clamp).
    Contrast(f32),
    /// `grayscale(x)` — lerp toward luminance, x in 0..1.
    Grayscale(f32),
    /// `sepia(x)` — lerp toward the sepia matrix, x in 0..1.
    Sepia(f32),
    /// `invert(x)` — lerp toward the inverse, x in 0..1.
    Invert(f32),
    /// `saturate(s)` — saturation scale (no clamp).
    Saturate(f32),
    /// `hue-rotate(θ)` — hue rotation in radians.
    HueRotate(f32),
    /// `opacity(o)` — multiply alpha, o in 0..1.
    Opacity(f32),
    /// `drop-shadow(dx dy blur color)` — offsets/blur in px, blur ≥ 0.
    DropShadow {
        dx: f32,
        dy: f32,
        blur: f32,
        color: Rgba,
    },
    /// E100-M2: `url(#f)` — an SVG `<filter>` reference, resolved by the
    /// painter.
    Url(String),
}

/// CSS blend mode (E21-M2). Drives `mix-blend-mode` (composite a box's layer with
/// the backdrop) and `background-blend-mode` (blend background layers with each
/// other). Initial `Normal` (= source-over, no blending). NOT inherited.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum BlendMode {
    #[default]
    Normal,
    Multiply,
    Screen,
    Overlay,
    Darken,
    Lighten,
    ColorDodge,
    ColorBurn,
    HardLight,
    SoftLight,
    Difference,
    Exclusion,
    Hue,
    Saturation,
    Color,
    Luminosity,
    /// E215-M5: the sum of both (Compositing 1 §10.1, only `mix-blend-mode`).
    PlusLighter,
}

/// `isolation` (E32-M3). `Isolate` forces a new stacking context / offscreen
/// group so a descendant's `mix-blend-mode` blends only within this subtree,
/// not against the backdrop outside it. Initial `Auto`. NOT inherited.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Isolation {
    Auto,
    Isolate,
}

/// `content` (E7-M2). On a `::before`/`::after` pseudo it determines whether a
/// generated box is created and its text. `attr()` is resolved at style time, so
/// `Text` already holds the final string. NOT inherited; initial `Normal`.
#[derive(Debug, Clone, PartialEq)]
pub enum Content {
    /// `normal` (and the initial value): no generated box on a pseudo.
    Normal,
    /// `none`: no generated box.
    None,
    /// A resolved text string (may be empty: `content:""` → an empty box).
    Text(String),
    /// E53-M2: `content: url(...)` → the pseudo is an image replaced box whose
    /// source is this (quote-stripped) url.
    Url(String),
}

/// E236-M2: the parts of a `content` value, and of the alternative after its `/`.
#[derive(Debug, Clone, PartialEq)]
pub struct ContentParts {
    pub shown: Vec<crate::counters::ContentPart>,
    pub alt: Option<Vec<crate::counters::ContentPart>>,
}

/// `line-height`. Resolved to px against the element's own font-size in M4.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum LineHeight {
    /// ~1.2 × font-size; M4 picks the factor.
    Normal,
    /// Unitless multiplier of font-size.
    Number(f32),
    /// Absolute length (em/rem already folded to px).
    Px(f32),
}

/// `animation-timing-function` (E17-M1). Named presets are folded to their
/// cubic-bezier control points at parse time.
// E59-M2: `LinearPoints` carries a boxed slice, so `Easing` is no longer `Copy`
// (only `Clone`).
#[derive(Debug, Clone, PartialEq)]
pub enum Easing {
    Linear,
    /// Control points `(x1, y1, x2, y2)` of a cubic Bézier in `[0,1]²` (x).
    CubicBezier(f32, f32, f32, f32),
    /// `steps(n, jump-term)`.
    Steps(u32, JumpTerm),
    /// `linear(...)` piecewise-linear easing: `(input, output)` control points
    /// sorted by `input` (E59-M2).
    LinearPoints(Box<[(f32, f32)]>),
}

/// The `steps()` jump term (E17-M1, extended E59-M2). `start`/`end` are the
/// `jump-start`/`jump-end` aliases.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JumpTerm {
    Start,
    End,
    /// `jump-both`: a step at both endpoints (E59-M2).
    Both,
    /// `jump-none`: no step at either endpoint (E59-M2).
    None,
}

/// `animation-direction` (E17-M1). Initial `Normal`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AnimDirection {
    Normal,
    Reverse,
    Alternate,
    AlternateReverse,
}

/// `animation-fill-mode` (E17-M1). Initial `None`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AnimFillMode {
    None,
    Forwards,
    Backwards,
    Both,
}

/// A resolved CSS animation (E17-M1): the longhands folded together. `name` ""
/// means "no animation" (the default).
#[derive(Debug, Clone, PartialEq)]
pub struct Animation {
    pub name: String,
    pub duration_s: f32,
    pub timing: Easing,
    pub delay_s: f32,
    /// `f32::INFINITY` for `infinite`.
    pub iteration_count: f32,
    pub direction: AnimDirection,
    pub fill_mode: AnimFillMode,
    /// `animation-play-state` (E139-M1).
    pub paused: bool,
    /// `animation-composition` (E139-M3).
    pub composite: crate::animate::Composite,
    /// E229-M3: the shadow tree its name is of, `None`: the document.
    pub tree: Option<starfish_dom::NodeId>,
}

/// Which property a [`Transition`] watches (E17-M3).
#[derive(Debug, Clone, PartialEq)]
pub enum TransitionProp {
    /// `transition-property: all` — every transitionable property.
    All,
    /// A single property name (lowercased ident).
    Name(String),
}

/// A resolved CSS transition (E17-M3): the longhands for one property folded
/// together. Sampled one-shot from a `from` style to the current `to` style.
#[derive(Debug, Clone, PartialEq)]
pub struct Transition {
    pub property: TransitionProp,
    pub duration_s: f32,
    pub timing: Easing,
    pub delay_s: f32,
    /// `transition-behavior: allow-discrete` (E139-M2).
    pub discrete: bool,
}

impl Default for Animation {
    fn default() -> Animation {
        Animation {
            name: String::new(),
            duration_s: 0.0,
            timing: Easing::CubicBezier(0.25, 0.1, 0.25, 1.0), // `ease`
            delay_s: 0.0,
            iteration_count: 1.0,
            direction: AnimDirection::Normal,
            fill_mode: AnimFillMode::None,
            paused: false,
            composite: Default::default(),
            tree: None,
        }
    }
}

impl Easing {
    /// Evaluate the easing's output progress at input progress `t` in `[0,1]`.
    /// `Steps`/`LinearPoints` need the endpoints to flow through their own
    /// formula (the output at `t=0`/`t=1` is not necessarily `0`/`1`), so only
    /// the continuous easings short-circuit there. E59-M2
    pub fn eval(&self, t: f32) -> f32 {
        match self {
            Easing::Linear => t.clamp(0.0, 1.0),
            Easing::CubicBezier(x1, y1, x2, y2) => {
                if t <= 0.0 {
                    return 0.0;
                }
                if t >= 1.0 {
                    return 1.0;
                }
                let s = solve_bezier_x(*x1, *x2, t);
                bezier_axis(*y1, *y2, s)
            }
            Easing::Steps(n, term) => {
                let t = t.clamp(0.0, 1.0);
                let n = (*n).max(1) as f32;
                // Per CSS Easing L1, `steps()` partitions [0,1] into `n` steps;
                // each jump term picks which step boundaries hold a value.
                let v = match term {
                    // floor(t*n)/n, with the t=1 output pinned to 1.
                    JumpTerm::End => {
                        if t >= 1.0 {
                            1.0
                        } else {
                            (t * n).floor() / n
                        }
                    }
                    // ceil(t*n)/n, with the t=0 output pinned to 1/n.
                    JumpTerm::Start => {
                        if t <= 0.0 {
                            1.0 / n
                        } else {
                            (t * n).ceil() / n
                        }
                    }
                    // n+1 stops including both ends: floor(t*n)/(n+1) generally,
                    // jumping at t=0 (→1/(n+1)) and reaching 1 at t=1.
                    JumpTerm::Both => {
                        if t >= 1.0 {
                            1.0
                        } else {
                            ((t * n).floor() + 1.0) / (n + 1.0)
                        }
                    }
                    // n stops, no jump at the ends: floor(t*n)/(n-1) (with n==1
                    // degenerating to a constant 0 until t=1).
                    JumpTerm::None => {
                        if n <= 1.0 {
                            if t >= 1.0 { 1.0 } else { 0.0 }
                        } else if t >= 1.0 {
                            1.0
                        } else {
                            (t * n).floor() / (n - 1.0)
                        }
                    }
                };
                v.clamp(0.0, 1.0)
            }
            Easing::LinearPoints(pts) => eval_linear_points(pts, t),
        }
    }
}

/// Piecewise-linear interpolation through the `(input, output)` control points
/// (assumed sorted by `input`). `t` is clamped to the point domain; outside the
/// first/last input the nearest output is held. E59-M2
fn eval_linear_points(pts: &[(f32, f32)], t: f32) -> f32 {
    match pts {
        [] => t,
        [(_, only)] => *only,
        _ => {
            let first = pts[0];
            let last = pts[pts.len() - 1];
            if t <= first.0 {
                return first.1;
            }
            if t >= last.0 {
                return last.1;
            }
            for w in pts.windows(2) {
                let (a, b) = (w[0], w[1]);
                if t >= a.0 && t <= b.0 {
                    let span = b.0 - a.0;
                    if span <= 0.0 {
                        return b.1;
                    }
                    let frac = (t - a.0) / span;
                    return a.1 + frac * (b.1 - a.1);
                }
            }
            last.1
        }
    }
}

/// One axis of a cubic Bézier with fixed endpoints `0` and `1`: B(s) =
/// 3(1-s)²s·p1 + 3(1-s)s²·p2 + s³.
fn bezier_axis(p1: f32, p2: f32, s: f32) -> f32 {
    // (E200-M2: in f64, a control point may be near the biggest f32.)
    let [p1, p2, s] = [p1, p2, s].map(f64::from);
    let mt = 1.0 - s;
    let v = 3.0 * mt * mt * s * p1 + 3.0 * mt * s * s * p2 + s * s * s;
    v.clamp(f32::MIN.into(), f32::MAX.into()) as f32
}

/// Solve `x(s) = t` for `s` in `[0,1]`: Newton's method seeded at `s=t`
/// (≤8 iters), falling back to bisection (~20 iters, tol 1e-6).
fn solve_bezier_x(x1: f32, x2: f32, t: f32) -> f32 {
    let mut s = t;
    for _ in 0..8 {
        let x = bezier_axis(x1, x2, s) - t;
        if x.abs() < 1e-6 {
            return s;
        }
        // dx/ds
        let mt = 1.0 - s;
        let d = 3.0 * mt * mt * x1 + 6.0 * mt * s * (x2 - x1) + 3.0 * s * s * (1.0 - x2);
        if d.abs() < 1e-6 {
            break;
        }
        s -= x / d;
    }
    // Bisection fallback.
    let (mut lo, mut hi) = (0.0f32, 1.0f32);
    let mut s = t;
    for _ in 0..20 {
        let x = bezier_axis(x1, x2, s);
        if (x - t).abs() < 1e-6 {
            return s;
        }
        if x < t {
            lo = s;
        } else {
            hi = s;
        }
        s = (lo + hi) / 2.0;
    }
    s
}

/// Parse-and-store-only scroll-snap / scroll-behavior values (E37-M3). Boxed
/// together (E51-M3) so the three rare strings cost one pointer in
/// `ComputedStyle` instead of three. `None` entries = the property was unset.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ScrollSnap {
    // E37-M3
    pub snap_type: Option<Box<str>>,
    pub snap_align: Option<Box<str>>,
    pub behavior: Option<Box<str>>,
    /// E226-M1: `scroll-snap-stop: always`.
    pub always: bool,
}

/// `scroll-padding` / `scroll-margin` per-side values (E60-M2). Boxed together so
/// the 8 rare lengths cost one pointer in `ComputedStyle` (8 bytes; `None` in the
/// common case = all zero/auto) instead of overflowing the deep-nest stack
/// budget. Sides are [top, right, bottom, left]. `padding` keeps `%` (resolved at
/// snap time); `margin` is length-only (em/rem already folded to px). NOT
/// inherited. Used by M3 snap geometry.
#[derive(Debug, Clone, PartialEq)]
pub struct ScrollInset {
    // E60-M2
    pub padding: [LengthPct; 4],
    pub margin: [f32; 4],
}

impl Default for ScrollInset {
    fn default() -> Self {
        // E60-M2: `scroll-padding: auto` and the unset default both = 0.
        ScrollInset {
            padding: [LengthPct::Px(0.0); 4],
            margin: [0.0; 4],
        }
    }
}

/// Resolved, typed values for the layout-sufficient property subset (§1.2).
#[derive(Debug, Clone, PartialEq)]
pub struct ComputedStyle {
    // box generation
    pub display: Display,

    // box dimensions
    pub width: Length,
    pub height: Length,

    // `aspect-ratio` (E18-M1) as a width/height ratio. NOT inherited; initial
    // `auto` ⇒ `None`.
    pub aspect_ratio: Option<f32>,
    // E119-M1: `auto` came with the ratio (`auto 16/9`): a natural ratio wins,
    // and the ratio sizes the content box whatever `box-sizing`.
    pub aspect_ratio_auto: bool,
    /// E122-M3: `will-change` names a property that would make the box a
    /// containing block (`transform`, `filter`…): it is one now.
    pub will_change_cb: bool,
    /// E138-M1: it names one that would make the box a Backdrop Root (`opacity`,
    /// `mask`…): it is a group now.
    pub will_change_root: bool,
    /// E149-M5: `color-scheme` is dark here — INHERITED.
    pub dark: bool,
    /// What `color-scheme: normal` is on this page — INHERITED.
    pub(crate) normal_dark: bool,
    /// It has a `view-transition-name`, which makes it one too.
    pub view_transition_named: bool,
    /// E234-M3: its `view-transition-name`, and `-class`, are from a style sheet in a shadow tree.
    pub view_transition_inside: [bool; 2],

    // box-sizing + min/max constraints (E13-M1). NOT inherited. `min_*` Auto ⇒ 0
    // (no lower bound); `max_*` Auto ⇒ no upper bound (+∞).
    pub box_sizing: BoxSizing,
    /// E89-M1. NOT inherited.
    pub vertical_align: VerticalAlign,
    pub min_width: Length,
    pub min_height: Length,
    pub max_width: Length,
    pub max_height: Length,

    // margin (TRBL)
    pub margin_top: Length,
    pub margin_right: Length,
    pub margin_bottom: Length,
    pub margin_left: Length,

    // padding (TRBL)
    pub padding_top: Length,
    pub padding_right: Length,
    pub padding_bottom: Length,
    pub padding_left: Length,

    // border (TRBL widths; style + color per side as [top, right, bottom, left], E87-M2)
    pub border_top_width: f32,
    pub border_right_width: f32,
    pub border_bottom_width: f32,
    pub border_left_width: f32,
    pub border_style: [BorderStyle; 4],
    pub border_color: [Rgba; 4],
    /// E139-M8: the sides whose colour is `currentcolor`: it follows `color`.
    pub border_current: [bool; 4],

    // color / background (E16-M2)
    pub color: Rgba,
    /// The single solid background color (paints at the bottom of the stack).
    /// Initial `transparent`; NOT inherited.
    pub background_color: Rgba,
    /// `background-image` layers, source order (index 0 = top-most). Empty in
    /// the common no-image case. NOT inherited.
    pub background_layers: Vec<BackgroundLayer>,
    /// E108-M7: what the layers are made with; `None`: the initial values.
    pub background_lists: Option<Box<BackgroundLists>>,
    /// E47-M1: the `background-clip` the solid `background_color` is clipped to
    /// (per spec the last clip value; applies even with no image layers). NOT
    /// inherited; initial `BorderBox` (byte-identical with pre-E47).
    pub background_color_clip: BgGeometryBox,

    // visual effects (E2-M5)
    /// Corner radii in px: TL, TR, BR, BL. All-zero = sharp corners.
    pub border_radius: [f32; 4],
    /// E92-M3: `%` corner radii (TL, TR, BR, BL), resolved by the painter against
    /// the border box and added to `border_radius`. All-zero when none.
    pub border_radius_pct: [f32; 4],
    /// E96-M5: the vertical `[px, %]` radii of `border-radius: a / b` when they
    /// differ from the horizontal ones; `None` = same as horizontal.
    pub border_radius_v: Option<Box<[[f32; 4]; 2]>>,
    /// E95-M3: every `box-shadow` layer in source order (index 0 = top-most).
    /// Empty = `none`.
    pub box_shadow: Vec<BoxShadow>,
    /// `text-shadow` (E16-M3). INHERITED; initial `none` (empty). E96-M5: every
    /// layer in source order (index 0 = top-most).
    pub text_shadow: Vec<TextShadow>,
    /// `outline` (E16-M3). NOT inherited; initial zero-width `None` style.
    pub outline: Outline,
    /// 0..1; 1.0 = fully opaque (no offscreen layer).
    pub opacity: f32,

    // transforms (E5-M3) — paint-time only, NOT inherited.
    /// Empty = `none` (no transform, fast path).
    pub transform: Vec<TransformFn>,
    /// The pivot. Initial `(Percent(50), Percent(50))` = center.
    pub transform_origin: (LengthPct, LengthPct),
    /// Individual `translate`/`rotate`/`scale` properties (E45-M1). `None` when
    /// all three are unset (the common case). Boxed so the (rare) individual
    /// transforms don't grow `ComputedStyle` beyond one pointer — the struct is
    /// cloned per node and held by the recursive layout, so deeply-nested tables
    /// are sensitive to its size (mirrors `text_emphasis`).
    pub individual_transform: Option<Box<IndividualTransform>>,
    /// E148-M1: `perspective`, the third value of `transform-origin`, …
    pub space: Option<Box<crate::Space>>,
    /// E148-M4: `transform` / `transform-origin` are declared, which SVG content
    /// asks: they win over the attribute, and over an origin of 0 0.
    pub transform_declared: bool,
    pub transform_origin_declared: bool,
    /// `backface-visibility: hidden` (E45-M3) — a box turned so far that its back
    /// faces the viewer is not painted. `false` = `visible` (default). NOT inherited.
    pub backface_visibility_hidden: bool,
    /// `transform-style: preserve-3d` (E45-M3; E148-M2: see `preserves_3d`).
    /// `false` = `flat` (default). NOT inherited.
    pub transform_style_preserve3d: bool,
    /// `filter` (E21-M1) — paint-time only, NOT inherited. Empty = `none` (fast
    /// path, no offscreen layer). Functions apply in source order.
    pub filter: Vec<FilterFn>,
    /// `mix-blend-mode` (E21-M2) — how the box's layer composites with the
    /// backdrop. Initial `Normal` (source-over, no offscreen layer). NOT inherited.
    pub mix_blend_mode: BlendMode,
    /// `isolation` (E32-M3). `Isolate` forces a new stacking context / offscreen
    /// group so a descendant's `mix-blend-mode` blends only within this subtree,
    /// not against the backdrop outside it. Initial `Auto`. NOT inherited.
    pub isolation: Isolation,
    /// `z-index` (E54-M1). `None` = `auto`; `Some(i)` = an explicit integer
    /// (negative allowed). NOT inherited; initial `auto`. The painter sorts the
    /// positioned bucket by `z_index.unwrap_or(0)` (stable, so ties/`auto` keep
    /// tree order).
    pub z_index: Option<i32>, // E54-M1
    /// `background-blend-mode` (E21-M2) — one mode per background layer (source
    /// order), blending the layers with each other + the bg color. Initial empty
    /// (no blending). NOT inherited.
    pub background_blend_mode: Vec<BlendMode>,
    /// `mask-image` (E21-M3 / E47-M3) — paint-time only, NOT inherited. Empty = no
    /// mask (fast path, no offscreen layer). When non-empty, forces an offscreen
    /// layer; the layers' coverage is composited (E47-M3: multi-layer, union/MAX).
    /// On the heap to keep `ComputedStyle` small (helps the stack limit).
    pub mask: Vec<MaskSpec>,
    pub mask_lists: Option<Box<MaskLists>>,
    /// `backdrop-filter` (E21-M3) — paint-time only, NOT inherited. Empty = none
    /// (no backdrop snapshot). Functions apply in source order to the backdrop.
    pub backdrop_filter: Vec<FilterFn>,

    // replaced-content fitting (E15-M1).
    /// `object-fit`; initial `Fill`, NOT inherited.
    pub object_fit: ObjectFit,
    /// `object-position`; initial `(Percent(50), Percent(50))` = center, NOT
    /// inherited. Resolved against the free space at fit time.
    pub object_position: (LengthPct, LengthPct),
    /// E215-M2: `object-view-box`, always an `inset()`; `None` = `none`, NOT inherited.
    pub object_view_box: Option<Box<ClipShape>>,
    /// `image-rendering`; initial `Auto`, INHERITED. Drives the blit sampler.
    pub image_rendering: ImageRendering,
    /// E108-M9: `image-orientation: none`, INHERITED. The URLs of the style's
    /// images then end in [`AS_STORED`].
    pub image_orientation_none: bool,
    /// E164-M1: a declaration here says `inherit`: any property of the parent counts.
    pub(crate) takes_parent: bool,

    // text / font
    pub font_size: f32,
    /// E108-M7: the font size comes from an absolute length, so that a change
    /// to or from `monospace` leaves it (see `cascade::monospace_size`).
    pub(crate) font_size_absolute: bool,
    pub font_weight: FontWeight,
    pub font_style: FontStyle,
    pub line_height: LineHeight,
    pub text_align: TextAlign,
    /// `text-align-last`; initial `None` (`auto`), INHERITED (E211-M2).
    pub text_align_last: Option<TextAlign>,
    /// E220-M1: `margin-trim`, NOT inherited.
    pub margin_trim: crate::margin_trim::MarginTrim,
    /// E219-M1: `text-box-trim`, NOT inherited, and `text-box-edge`, which is.
    pub text_box_trim: crate::text_box::TextBoxTrim,
    pub text_box_edge: crate::text_box::TextBoxEdge,
    /// `text-indent`; initial `Px(0)`, INHERITED (E22-M2). Applies to the first
    /// line; `%` resolves against the containing block's content width.
    pub text_indent: LengthPct,
    /// E211-M8: `hanging` and `each-line` of `text-indent`.
    pub text_indent_on: (bool, bool),
    /// `text-justify`; initial `Auto`, INHERITED (E22-M2).
    pub text_justify: TextJustify,
    pub font_family: Vec<String>,
    /// `font-feature-settings` (E46-M1) — INHERITED. `None` = `normal` (no
    /// explicit features). Boxed so the (rare) feature list doesn't grow
    /// `ComputedStyle`, which is held on the recursive layout stack. Each entry
    /// is an OpenType tag (4 bytes) + its value (0 = off, 1 = on, or arbitrary).
    #[allow(clippy::type_complexity)] // E46-M1: boxed to keep ComputedStyle small
    pub font_feature_settings: Option<Box<Vec<([u8; 4], u32)>>>,
    /// `font-kerning` (E46-M1) — INHERITED. `None` disables `kern`. 1 byte.
    pub font_kerning: FontKerning,
    /// `font-variant-caps` (E46-M2) — INHERITED. 1 byte. Maps to case features.
    pub font_variant_caps: FontVariantCaps,
    /// `font-variant-ligatures` (E46-M2) — INHERITED. 1 byte.
    pub font_variant_ligatures: FontVariantLigatures,
    /// `font-variant-numeric` (E46-M2) — INHERITED. 1 byte.
    pub font_variant_numeric: FontVariantNumeric,
    /// E140-M2: `font-variant-east-asian` — INHERITED. Bit i: `EAST_ASIAN[i]`.
    pub(crate) font_variant_east_asian: u16,
    /// `font-variation-settings` (E46-M3) — INHERITED. `None` = `normal` (no
    /// explicit variation axes). Boxed so the (rare) axis list doesn't grow
    /// `ComputedStyle`, which is held on the recursive layout stack. Each entry
    /// is a variable-font axis tag (4 bytes) + its float coordinate (e.g.
    /// `("wght", 700.0)`).
    #[allow(clippy::type_complexity)] // E46-M3: boxed to keep ComputedStyle small
    pub font_variation_settings: Option<Box<Vec<([u8; 4], f32)>>>,

    // writing mode (E18-M3) — INHERITED. Default `HorizontalTb` keeps every
    // gated layout/paint branch on its existing (horizontal) else-path.
    pub writing_mode: WritingMode,
    pub text_orientation: TextOrientation,

    // container queries (E25-M1) — NOT inherited. `container_type` establishes a
    // query container; `container_name` lets `@container <name>` target it.
    pub container_type: ContainerType,
    /// E225-M1: `scroll-state` in it.
    pub container_scroll: bool,
    /// E227-M6: `anchored` in it.
    pub container_anchored: bool,
    pub container_name: Option<String>,

    /// clip-path (E32-M1) — NOT inherited.
    pub clip_path: Option<ClipShape>,
    /// E108-M9: `clip: rect()` in px from the top left of the border box (top,
    /// right, bottom, left; `None`: `auto`), of absolutely positioned boxes.
    pub clip: Option<Box<[Option<f32>; 4]>>,

    /// clip-path `<geometry-box>` reference (E70-M2) — NOT inherited.
    /// `None` = CSS default `border-box`.
    pub clip_geometry_box: Option<ClipGeometryBox>,

    /// shape-outside (E65-M1) — NOT inherited. Boxed to keep `ComputedStyle`
    /// small (recursive style/layout stack-depth limit).
    pub shape_outside: Option<Box<ShapeOutside>>,

    /// shape-margin (E65-M3) — NOT inherited; inflates the
    /// `shape-outside` exclusion outward (no effect without a shape).
    pub shape_margin: LengthPct,
    pub shape_image_threshold: f32,

    /// `border-image` (E68-M1) — NOT inherited. Boxed so the (rare) border-image
    /// spec doesn't grow `ComputedStyle` (recursive style/layout stack-depth
    /// limit). `None` = no border-image. Built up by the `border-image-source`
    /// and `border-image-slice` longhands; an empty `source` simply won't paint.
    pub border_image: Option<Box<BorderImage>>,

    /// CSS Motion Path (E69-M1) — `offset-path` + `offset-distance`. NOT
    /// inherited. Boxed so this rare feature only grows `ComputedStyle` by one
    /// pointer (recursive style/layout stack-depth limit). `None` = no motion
    /// path → byte-identical to a box without `offset-*`.
    pub offset: Option<Box<OffsetPath>>,

    /// CSS Anchor Positioning (E71-M1) — `anchor-name` / `position-anchor` /
    /// `anchor()` insets. NOT inherited. Boxed so this rare feature only grows
    /// `ComputedStyle` by one pointer (recursive style/layout stack-depth
    /// limit). `None` = no anchor state → byte-identical to a box without it.
    pub anchor: Option<Box<crate::anchor::AnchorData>>,
    /// E137-M1: the SVG properties declared on it (see [`crate::svg`]).
    pub(crate) svg: crate::svg::SvgProps,
    /// E200-M1: what only `getComputedStyle` reads (see [`crate::kept`]).
    pub(crate) kept: crate::kept::Kept,

    // containment (E31-M1) — NOT inherited.
    pub content_visibility: ContentVisibility,
    pub contain_size: bool,
    /// E215-M4: the lengths of `contain-intrinsic-width` and `-height` (kept.rs has their text).
    pub contain_intrinsic: [Option<f32>; 2],
    /// E142-M5: `contain: inline-size`.
    pub contain_inline_size: bool,
    pub contain_layout: bool,
    pub contain_paint: bool,
    /// E208-M2 (it has no effect of its own yet).
    pub contain_style: bool,
    /// E142-M1: `overflow-clip-margin`: the box the clip starts from, and how
    /// far out of it the edge is. NOT inherited.
    pub overflow_clip_margin: (BgGeometryBox, f32),

    // bidi / spaced / transformed text (E6-M3)
    pub direction: Direction,
    pub unicode_bidi: UnicodeBidi,
    /// extra px after each char; inherited, initial 0.
    pub letter_spacing: f32,
    /// extra px at each U+0020 space; inherited, initial 0.
    pub word_spacing: f32,
    /// E56-M2: `initial-letter` size in lines for a `::first-letter` drop cap;
    /// `None` = normal. NOT inherited (applies to the first-letter pseudo).
    pub initial_letter: Option<f32>,
    pub text_transform: TextTransform,
    /// E237-M2: `full-width` and `full-size-kana` of `text-transform`.
    pub text_forms: [bool; 2],
    pub white_space: WhiteSpace,
    pub word_break: WordBreak,
    pub line_break: LineBreak, // E109-M4
    pub text_spacing_trim: TextSpacingTrim, // E140-M2
    pub overflow_wrap: OverflowWrap,
    pub tab_size: TabSize,
    /// `hyphens` (E22-M3). Inherited; initial `Manual`.
    pub hyphens: Hyphens,
    /// `hyphenate-character`; initial `None` (`auto`), INHERITED (E211-M8).
    pub hyphenate_character: Option<std::rc::Rc<str>>,
    /// E56-M3: `hanging-punctuation: first`. Inherited; initial `false`.
    pub hanging_punctuation: HangingPunctuation,
    /// E56-M3: `text-wrap`. Inherited; initial `Wrap`.
    pub text_wrap: TextWrap,

    // text decoration (M1)
    pub text_decoration_line: TextDecorationLine,
    /// E93-M4: decoration lines propagated from decorating ancestors (CSS Text
    /// Decoration §3) — not a property; see `decorations_in_effect`.
    /// E95-M5: one entry per decorating ancestor, in its own values.
    pub text_decoration_propagated: DecorationBoxes,
    /// `text-decoration-color` (E41-M1). `None` = use the element's `color`.
    pub text_decoration_color: Option<Rgba>,
    /// `text-decoration-style` (E41-M1). NOT inherited; initial `Solid`.
    pub text_decoration_style: TextDecorationStyle,
    /// `text-decoration-thickness` (E41-M2). NOT inherited; `None` = `auto` =
    /// a tenth of the font size; whole pixels else, at least one.
    pub text_decoration_thickness: Option<f32>,
    /// `text-underline-offset` (E41-M2). Inherited; `None` = `auto`. Positive moves
    /// the underline down.
    pub text_underline_offset: Option<f32>,
    /// E108-M9: inherited, like `text-decoration-skip-ink` (not `none`).
    pub text_underline_position: UnderlinePosition,
    pub text_decoration_skip_ink: bool,
    /// `text-emphasis-style` (E41-M3). INHERITED; initial `None` (no marks).
    /// Boxed so the (rare) emphasis spec doesn't grow `ComputedStyle` — the
    /// struct is cloned per node and held on the stack by the recursive layout,
    /// so deeply-nested tables are sensitive to its size.
    pub text_emphasis: Option<Box<EmphasisMark>>,
    /// `text-emphasis-color` (E41-M3). INHERITED; `None` = use the element's
    /// `color`.
    pub text_emphasis_color: Option<Rgba>,
    /// `text-emphasis-position` (E41-M3). INHERITED; `true` = over (initial),
    /// `false` = under.
    pub text_emphasis_over: bool,
    /// E216-M1: the side in vertical text.
    pub text_emphasis_right: bool,
    /// `accent-color` (E51-M1). INHERITED; `None` = `auto` (UA default colors),
    /// `Some` tints the accented fill of form controls (checked checkbox/radio,
    /// range fill, progress/meter fill).
    pub accent_color: Option<Rgba>, // E51-M1
    /// `appearance: none` (E51-M2). NOT inherited; `false` = `auto` (default, keep
    /// the UA control chrome). When `true`, the painter suppresses the UA chrome
    /// (tick/dot/dropdown triangle/range track+thumb/etc.) so the control renders
    /// as a plain box styled only by author CSS. 1 byte.
    pub appearance_none: bool, // E51-M2
    /// E116-M1: the winning declaration of an appearance-disabling property
    /// (a background or border one) is an author one, not `revert`: a widget
    /// then takes the used appearance `none` (CSS UI 4 §7.1.1). Not inherited;
    /// computed `appearance` keeps its value.
    pub appearance_fallback: bool,
    /// E116-M3: `appearance: textfield`: a search field looks like a text one.
    pub appearance_textfield: bool,

    // list (M1)
    /// E108-M7: `display: list-item` (`display` is `Block`): the box has a marker.
    pub list_item: bool,
    /// E217-M1
    pub ruby: Option<RubyPart>,
    pub list_style_type: ListStyleType,
    pub list_style_position: ListStylePosition,

    // out-of-flow / positioning (M2)
    pub position: Position,
    pub float: Float,
    pub clear: Clear,
    /// `overflow` (E13-M4). NOT inherited; initial `Visible`.
    pub overflow: Overflows,
    /// `text-overflow` (E16-M4). NOT inherited; initial `Clip`.
    pub text_overflow: TextOverflow,
    /// `scrollbar-width` (E37-M3). NOT inherited; initial `Auto`.
    pub scrollbar_width: ScrollbarWidth,
    /// `scrollbar-gutter` (E60-M1). NOT inherited; initial `Auto`. 1 byte.
    pub scrollbar_gutter: ScrollbarGutter,
    /// `scrollbar-color` (E37-M3). NOT inherited; initial `None` (default greys).
    /// `Some((thumb, track))` recolors the overlay scrollbar.
    pub scrollbar_color: Option<(Rgba, Rgba)>,
    /// `caret-color` (E51-M3). INHERITED; `None` = `auto` (UA picks the caret
    /// color, typically `currentColor`). Parse-and-store only — no caret is
    /// painted in a static render. Placed in `scrollbar_color`'s alignment
    /// padding so it doesn't grow `ComputedStyle` (the struct is held on the
    /// recursive layout stack; deeply-nested tables are size-sensitive).
    pub caret_color: Option<Rgba>, // E51-M3
    pub pointer_events: PointerEvents, // E51-M3
    pub visibility: Visibility, // E83-M3
    /// E107-M5: `cursor` keyword, an index into [`CURSOR_KEYWORDS`] (a `url()`
    /// list keeps only its fallback keyword). INHERITED; initial `auto` (0).
    /// Parse-and-store only (1 byte, in the padding next to `visibility`).
    pub cursor: u8,
    /// E107-M5: `user-select`, an index into [`USER_SELECT_KEYWORDS`]. NOT
    /// inherited; initial `auto` (0). Parse-and-store only.
    pub user_select: u8,
    pub touch_action: crate::TouchAction, // E177-M2; not inherited
    /// `scroll-snap-*` / `scroll-behavior` (E37-M3). Parse-and-store only; snap
    /// geometry / smooth-scroll are deferred. E51-M3: the three formerly-separate
    /// `Option<Box<str>>` fields (48 bytes total) are folded into one boxed
    /// struct (`None` in the common case = 8 bytes) to reclaim room for the
    /// E51-M3 `caret_color` without growing `ComputedStyle` past its stack
    /// budget (it is cloned per box in deep layout recursion).
    pub scroll_snap: Option<Box<ScrollSnap>>,
    /// `scroll-padding` / `scroll-margin` (E60-M2). NOT inherited; initial all
    /// zero/auto ⇒ `None` (8 bytes; boxed to stay within the deep-nest stack
    /// budget). Read via [`ComputedStyle::scroll_padding`] /
    /// [`ComputedStyle::scroll_margin`], which return zeros when `None`.
    pub scroll_inset: Option<Box<ScrollInset>>,
    /// E218-M1: see [`ComputedStyle::clamps`]. NOT inherited.
    pub line_clamp: crate::clamp::LineClamp,
    /// E125-M1: `display: -webkit-box` / `-webkit-inline-box` (a flex or
    /// inline-flex `display` here), and `-webkit-box-orient: vertical`.
    pub webkit_box: bool,
    pub box_orient_vertical: bool,
    pub top: Length,
    pub right: Length,
    pub bottom: Length,
    pub left: Length,

    // flex container (M3)
    pub flex_direction: FlexDirection,
    pub flex_wrap: FlexWrap,
    /// E107-M1: `order` (flex / grid items; parsed by E107-M5, used by
    /// E107-M2 in flex layout). Initial 0.
    pub order: i32,
    pub justify_content: JustifyContent,
    pub align_items: AlignItems,

    // flex item (M3)
    pub align_self: AlignSelf,
    pub flex_grow: f32,
    pub flex_shrink: f32,
    pub flex_basis: Length,

    // gap (M3) — applies to flex and grid containers
    pub row_gap: Length,
    pub column_gap: Length,

    // multi-column (E18-M2) — NOT inherited. Reuse `column_gap` for the gap.
    /// `column-count`; initial `None` (auto).
    pub column_count: Option<u32>,
    /// `column-width`; initial `None` (auto).
    pub column_width: Option<Length>,
    /// E214-M1: the lines in the gaps, and apart from them, as they move nothing, their
    /// colours; `None`: as they are initially.
    pub(crate) gap_rules: Option<std::rc::Rc<crate::gap_rules::GapRules>>,
    pub(crate) rule_colors: Option<std::rc::Rc<crate::gap_rules::RuleColors>>,
    /// E214-M4: `column-height`; `None`: `auto`.
    pub column_height: Option<Length>,
    pub column_wrap: ColumnWrap,
    /// `column-span`; initial `None`. E66-M2.
    pub column_span: ColumnSpan,
    /// `column-fill`; initial `Balance`. E66-M3.
    pub column_fill: ColumnFill,
    /// E142-M3: before, after, inside.
    pub breaks: (Break, Break, Break),
    /// E142-M3: the least lines of a block before a break in it and after it:
    /// INHERITED, initial 2.
    pub orphans: u32,
    pub widows: u32,

    // grid container (E5-M1)
    pub grid_template_columns: Vec<TrackSize>,
    pub grid_template_rows: Vec<TrackSize>,
    /// `repeat(auto-fill|auto-fit, <track>)` for columns/rows (E50-M3). When
    /// present, the auto-repeat tracks are expanded to fill the container at
    /// layout time, in their place among the `grid_template_*` tracks.
    /// `None` for the common (non-auto-repeat) case, keeping pages identical.
    pub grid_template_columns_autorepeat: Option<GridAutoRepeat>, // E50-M3
    pub grid_template_rows_autorepeat: Option<GridAutoRepeat>,    // E50-M3
    /// E108-M7: the `[name]`s in `grid-template-columns` / `-rows`.
    pub grid_column_names: Vec<crate::grid::NamedLine>,
    pub grid_row_names: Vec<crate::grid::NamedLine>,
    /// `grid-auto-flow: ... dense` (E50-M3): auto-placement backfills earlier
    /// holes instead of only advancing a cursor. Initial `false` (sparse).
    pub grid_auto_flow_dense: bool, // E50-M3
    /// E108-M4: `grid-auto-flow: column`: auto-placement fills columns, adding
    /// new ones as needed.
    pub grid_auto_flow_column: bool,
    /// E108-M4: `grid-auto-columns` / `grid-auto-rows`: the sizes the implicit
    /// tracks take in turn; empty = `auto`.
    pub grid_auto_columns: Vec<TrackSize>,
    pub grid_auto_rows: Vec<TrackSize>,
    /// E213-M1: `display: grid-lanes`, with `display` a grid: tracks on one axis, along
    /// which the items stack.
    pub grid_lanes: bool,
    pub grid_lanes_direction: LanesDirection,
    pub grid_lanes_dense: bool,
    /// How much further a lane may be filled than the least filled one to count the same.
    pub fit_tolerance: FitTolerance,
    /// `grid-template-columns: subgrid` (E31-M3): this grid adopts its parent
    /// grid's column tracks (spanned by its placement) instead of its own.
    pub subgrid_columns: Option<SubgridLines>,
    pub subgrid_rows: Option<SubgridLines>, // E141-M3

    // grid item (E5-M1)
    pub grid_column: GridLine,
    pub grid_row: GridLine,

    // grid alignment + areas (E5-M2) — reuse the flex enums.
    /// inline-axis container default; initial `Normal` (E95-M4).
    pub justify_items: AlignItems,
    /// inline-axis per-item; `Auto` → `justify_items`.
    pub justify_self: AlignSelf,
    /// E203-M1: whether `align-self`, `justify-self` and `align-content` say `safe` or `unsafe`.
    pub align_content_safe: Option<bool>,
    pub justify_content_safe: Option<bool>, // E206-M1
    pub align_self_safe: Option<bool>,
    pub justify_self_safe: Option<bool>,
    /// row-track distribution; initial `FlexStart` (= grid `start`).
    pub align_content: JustifyContent,
    /// rows of cell names; `"."` = empty cell. Empty = none.
    pub grid_template_areas: Vec<Vec<String>>,

    // generated content (E7-M2) — NOT inherited; only consumed on ::before/::after.
    pub content: Content,
    /// E105-M5: `content: … / <alternative text>`.
    pub content_alt: Option<Box<str>>,
    /// E236-M2: what it is made of, if that is not one string.
    pub content_parts: Option<Rc<ContentParts>>,

    // animation (E17-M1) — NOT inherited; initial empty (no animation). Only
    // populated when an `animation-*` property is set, so non-animated pages keep
    // an empty Vec here. E59-M1: a comma-list of animations (`a 1s, b 2s`),
    // sampled in order so a later one wins on a shared property.
    // E59-M1
    pub animation: Vec<Animation>,

    // transitions (E17-M3) — NOT inherited; initial empty (no transition). Only
    // populated when a `transition-*` property is set, so non-transition pages
    // keep an empty Vec here (byte-identical StyledTree).
    pub transitions: Vec<Transition>,

    // CSS counters (E16-M1) — NOT inherited. `(name, value)` pairs in source
    // order; applied to the live counter stack during the style walk.
    pub counter_reset: Vec<crate::counters::CounterReset>,
    pub counter_increment: Vec<(String, i64)>,
    pub counter_set: Vec<(String, i64)>, // E105-M5

    // table (E7-M3) — INHERITED.
    /// Horizontal + vertical spacing between/around cell borders, in px. Only
    /// meaningful in the `Separate` model. Field initial `(0,0)`; UA sheet sets
    /// tables to `2px`.
    pub border_spacing: (f32, f32),
    /// `Separate` (M3) or `Collapse` (deferred → treated as separate).
    pub border_collapse: BorderCollapse,
    // E40-M2: `table-layout`. NOT inherited — applies to the table box.
    /// `Auto` (content-based, default) or `Fixed` (first-row column widths).
    pub table_layout: TableLayout,
    // E40-M3: `caption-side`. INHERITED — read on the caption's own style.
    /// `Top` (default) places the caption above the grid, `Bottom` below it.
    pub caption_side: CaptionSide,
    /// `empty-cells: hide`. INHERITED (E108-M7).
    pub hide_empty_cells: bool,

    // custom properties (E13-M2) — INHERITED. `--name` → its raw component
    // values. Shared via `Rc` so inheritance is a cheap pointer clone; an empty
    // map (the common case) keeps non-`var()` pages byte-identical.
    pub(crate) custom_props: std::rc::Rc<crate::custom::CustomProps>,

    // E53-M1: `list-style-image: url(...)` — the marker image url (None = `none`,
    // the default). Boxed to keep `ComputedStyle` small (near the layout stack
    // limit). Inherited like the other list-style-*.
    pub list_style_image: Option<Box<str>>,

    // E53-M3: `quotes` — the (open, close) quote-mark pairs by nesting level, used
    // by `content: open-quote`/`close-quote`. INHERITED. Boxed (8 bytes — a thin
    // pointer) to keep `ComputedStyle` small. Representation:
    //   `None`             → `auto` / unset: the UA default pairs are used.
    //   `Some(empty Vec)`  → `quotes: none`: open-/close-quote emit nothing.
    //   `Some(non-empty)`  → explicit pairs, outermost level first.
    pub quotes: Option<Box<Vec<(String, String)>>>,
}

const TRANSPARENT: Rgba = Rgba {
    r: 0,
    g: 0,
    b: 0,
    a: 0,
};
const BLACK: Rgba = Rgba {
    r: 0,
    g: 0,
    b: 0,
    a: 255,
};

/// E103-M1: what a change of an element's computed style costs the next
/// frame, ordered: a later variant includes the work of the earlier ones.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug, Default)]
pub enum RestyleDamage {
    /// The styles are equal.
    #[default]
    None,
    /// Only painting differs (`color`, `opacity`, `transform`…): the box
    /// tree and every box's dimensions stay as they are.
    Repaint,
    /// Sizes or positions may differ: the element's boxes are laid out again.
    Reflow,
    /// The boxes the element generates may differ (`display`, `content`,
    /// `position`, `float`, text shaping inputs…): its box subtree is rebuilt.
    Rebuild,
}

/// E103-M2: the properties only painting reads: layout (`starfish_layout`)
/// reads none of them. `background-color` is one too while it stays (or
/// stays not) transparent — see `ComputedStyle::damage`.
// Hit testing reads some (`transform`, `visibility`, `pointer-events`,
// `z-index`, `clip-path`): a paint-only frame must rebuild its hit lists.
pub const REPAINT_FIELDS: &[&str] = &[
    "color", "background_color_clip", "background_lists", "mask_lists", "border_color", "border_radius", "border_radius_pct",
    "border_current", // E139-M8
    "border_radius_v", "box_shadow", "text_shadow", "outline", "opacity", "transform",
    "transform_origin", "individual_transform", "backface_visibility_hidden",
    "space", "transform_declared", "transform_origin_declared", // E148-M1
    "transform_style_preserve3d", "filter", "mix_blend_mode", "isolation", "z_index",
    "background_blend_mode", "backdrop_filter", "image_rendering", "text_decoration_color",
    "text_decoration_style", "text_decoration_thickness", "text_underline_offset",
    "text_underline_position", "text_decoration_skip_ink",
    "text_emphasis_color", "accent_color", "scrollbar_color", "caret_color", "pointer_events",
    "visibility", "cursor", "user_select", "touch_action", "rule_colors", "clip_path", "clip",
    "clip_geometry_box", "appearance_fallback", // E116-M1
    "svg", // E137-M1
    "kept", // E200-M1
    "takes_parent", // E164-M1
];

/// E103-M2: the properties a box's size, position or line breaking reads,
/// and that `build_box_tree` does not: the box tree stays, the boxes are
/// laid out again. `background-image` is here for its images (decoded
/// before layout); the box tree's own inputs (`display`, `position`,
/// `float`, `clear`, `content`, `white-space`, `text-transform`, the list
/// styles, `initial-letter`) and everything not listed are a `Rebuild`.
pub const REFLOW_FIELDS: &[&str] = &[
    "width", "height", "aspect_ratio", "aspect_ratio_auto", "box_sizing", "vertical_align", "min_width",
    "min_height", "max_width", "max_height", "margin_top", "margin_right", "margin_bottom",
    "margin_left", "margin_trim", "padding_top", "padding_right", "padding_bottom", "padding_left",
    "border_top_width", "border_right_width", "border_bottom_width", "border_left_width",
    "border_style", "background_color", "background_layers", "object_fit", "object_position", "object_view_box",
    "font_size", "font_size_absolute", "font_weight", "font_style", "line_height", "text_align", "text_align_last", "text_box_trim", "text_box_edge", "text_indent", "text_indent_on",
    "text_justify", "font_family", "font_feature_settings", "font_kerning", "font_variant_caps",
    "font_variant_ligatures", "font_variant_numeric", "font_variation_settings",
    "letter_spacing", "word_spacing", "word_break", "line_break", "overflow_wrap", "tab_size", "hyphens", "hyphenate_character",
    "font_variant_east_asian", "text_spacing_trim",
    "hanging_punctuation", "text_wrap", "text_decoration_line",
    "text_decoration_propagated", "text_emphasis", "text_emphasis_over", "text_emphasis_right", "text_overflow",
    "scrollbar_width", "scrollbar_gutter", "line_clamp", "top", "right", "bottom", "left",
    "order", "justify_content", "align_items", "align_self", "flex_grow", "flex_shrink",
    "flex_basis", "row_gap", "column_gap", "gap_rules", "justify_items", "justify_self",
    "align_self_safe", "justify_self_safe", "align_content_safe", "justify_content_safe",
    "align_content", "border_spacing",
];

/// E108-M9: at the end of the URL of an image that is drawn as it is stored, not
/// turned as its EXIF data says.
pub const AS_STORED: &str = "#starfish-as-stored";

/// E215-M6: at the end of the URL of an image of an `image-set()` (before [`AS_STORED`] and
/// what tells of CORS), with its resolution after it if that is not `1x`.
pub const DENSITY: &str = "#starfish-density=";

impl ComputedStyle {
    /// E227-M2: whether a box with this style, if absolutely positioned, asks for an anchor.
    pub fn asks_anchor(&self) -> bool {
        let centered = self.align_self == AlignSelf::AnchorCenter || self.justify_self == AlignSelf::AnchorCenter;
        centered || self.anchor.as_ref().is_some_and(|a| a.asks())
    }

    /// Whether a block with this style is a multi-column container.
    pub fn is_multicol(&self) -> bool {
        self.column_count.is_some() || self.column_width.is_some() || self.column_height.is_some()
    }

    /// E214-M4: whether columns that do not fit go on in a row below.
    pub fn columns_wrap(&self) -> bool {
        match self.column_wrap {
            ColumnWrap::Auto => self.column_height.is_some(),
            wrap => wrap == ColumnWrap::Wrap,
        }
    }

    /// E108-M9: `src` as an image of this style.
    pub fn image_src(&self, src: String) -> String {
        match (self.image_orientation_none, src.strip_suffix(AS_STORED)) {
            (true, None) => src + AS_STORED,
            (false, Some(s)) => s.to_string(),
            _ => src,
        }
    }

    /// E103-M2: copy the named fields (of `REPAINT_FIELDS` / `REFLOW_FIELDS`)
    /// from `old`.
    fn take(&mut self, old: &ComputedStyle, fields: &[&str]) {
        for &f in fields {
            match f {
                "color" => self.color.clone_from(&old.color),
                "background_lists" => self.background_lists.clone_from(&old.background_lists),
                "mask_lists" => self.mask_lists.clone_from(&old.mask_lists),
                "background_color_clip" => self.background_color_clip.clone_from(&old.background_color_clip),
                "border_color" => self.border_color.clone_from(&old.border_color),
                "border_current" => self.border_current = old.border_current,
                "border_radius" => self.border_radius.clone_from(&old.border_radius),
                "border_radius_pct" => self.border_radius_pct.clone_from(&old.border_radius_pct),
                "border_radius_v" => self.border_radius_v.clone_from(&old.border_radius_v),
                "box_shadow" => self.box_shadow.clone_from(&old.box_shadow),
                "text_shadow" => self.text_shadow.clone_from(&old.text_shadow),
                "outline" => self.outline.clone_from(&old.outline),
                "opacity" => self.opacity.clone_from(&old.opacity),
                "transform" => self.transform.clone_from(&old.transform),
                "transform_origin" => self.transform_origin.clone_from(&old.transform_origin),
                "individual_transform" => self.individual_transform.clone_from(&old.individual_transform),
                "space" => self.space.clone_from(&old.space),
                "transform_declared" => self.transform_declared = old.transform_declared,
                "transform_origin_declared" => {
                    self.transform_origin_declared = old.transform_origin_declared
                }
                "backface_visibility_hidden" => self.backface_visibility_hidden.clone_from(&old.backface_visibility_hidden),
                "transform_style_preserve3d" => self.transform_style_preserve3d.clone_from(&old.transform_style_preserve3d),
                "filter" => self.filter.clone_from(&old.filter),
                "mix_blend_mode" => self.mix_blend_mode.clone_from(&old.mix_blend_mode),
                "isolation" => self.isolation.clone_from(&old.isolation),
                "z_index" => self.z_index.clone_from(&old.z_index),
                "background_blend_mode" => self.background_blend_mode.clone_from(&old.background_blend_mode),
                "backdrop_filter" => self.backdrop_filter.clone_from(&old.backdrop_filter),
                "takes_parent" => self.takes_parent = old.takes_parent,
                "image_rendering" => self.image_rendering.clone_from(&old.image_rendering),
                "text_decoration_color" => self.text_decoration_color.clone_from(&old.text_decoration_color),
                "text_decoration_style" => self.text_decoration_style.clone_from(&old.text_decoration_style),
                "text_decoration_thickness" => self.text_decoration_thickness.clone_from(&old.text_decoration_thickness),
                "text_underline_offset" => self.text_underline_offset.clone_from(&old.text_underline_offset),
                "text_underline_position" => self.text_underline_position = old.text_underline_position,
                "text_decoration_skip_ink" => self.text_decoration_skip_ink = old.text_decoration_skip_ink,
                "text_emphasis_color" => self.text_emphasis_color.clone_from(&old.text_emphasis_color),
                "accent_color" => self.accent_color.clone_from(&old.accent_color),
                "appearance_fallback" => self.appearance_fallback = old.appearance_fallback,
                "scrollbar_color" => self.scrollbar_color.clone_from(&old.scrollbar_color),
                "caret_color" => self.caret_color.clone_from(&old.caret_color),
                "pointer_events" => self.pointer_events.clone_from(&old.pointer_events),
                "visibility" => self.visibility.clone_from(&old.visibility),
                "cursor" => self.cursor.clone_from(&old.cursor),
                "user_select" => self.user_select.clone_from(&old.user_select),
                "touch_action" => self.touch_action = old.touch_action,
                "rule_colors" => self.rule_colors.clone_from(&old.rule_colors),
                "clip_path" => self.clip_path.clone_from(&old.clip_path),
                "clip" => self.clip.clone_from(&old.clip),
                "svg" => self.svg.clone_from(&old.svg),
                "kept" => self.kept.clone_from(&old.kept),
                "clip_geometry_box" => self.clip_geometry_box.clone_from(&old.clip_geometry_box),
                "width" => self.width.clone_from(&old.width),
                "height" => self.height.clone_from(&old.height),
                "aspect_ratio" => self.aspect_ratio.clone_from(&old.aspect_ratio),
                "aspect_ratio_auto" => self.aspect_ratio_auto = old.aspect_ratio_auto,
                "box_sizing" => self.box_sizing.clone_from(&old.box_sizing),
                "vertical_align" => self.vertical_align.clone_from(&old.vertical_align),
                "min_width" => self.min_width.clone_from(&old.min_width),
                "min_height" => self.min_height.clone_from(&old.min_height),
                "max_width" => self.max_width.clone_from(&old.max_width),
                "max_height" => self.max_height.clone_from(&old.max_height),
                "margin_top" => self.margin_top.clone_from(&old.margin_top),
                "margin_right" => self.margin_right.clone_from(&old.margin_right),
                "margin_bottom" => self.margin_bottom.clone_from(&old.margin_bottom),
                "margin_left" => self.margin_left.clone_from(&old.margin_left),
                "padding_top" => self.padding_top.clone_from(&old.padding_top),
                "padding_right" => self.padding_right.clone_from(&old.padding_right),
                "padding_bottom" => self.padding_bottom.clone_from(&old.padding_bottom),
                "padding_left" => self.padding_left.clone_from(&old.padding_left),
                "border_top_width" => self.border_top_width.clone_from(&old.border_top_width),
                "border_right_width" => self.border_right_width.clone_from(&old.border_right_width),
                "border_bottom_width" => self.border_bottom_width.clone_from(&old.border_bottom_width),
                "border_left_width" => self.border_left_width.clone_from(&old.border_left_width),
                "border_style" => self.border_style.clone_from(&old.border_style),
                "background_color" => self.background_color.clone_from(&old.background_color),
                "background_layers" => self.background_layers.clone_from(&old.background_layers),
                "object_fit" => self.object_fit.clone_from(&old.object_fit),
                "object_view_box" => self.object_view_box.clone_from(&old.object_view_box),
                "object_position" => self.object_position.clone_from(&old.object_position),
                "font_size" => self.font_size.clone_from(&old.font_size),
                "font_size_absolute" => self.font_size_absolute = old.font_size_absolute,
                "font_weight" => self.font_weight.clone_from(&old.font_weight),
                "font_style" => self.font_style.clone_from(&old.font_style),
                "line_height" => self.line_height.clone_from(&old.line_height),
                "text_align" => self.text_align.clone_from(&old.text_align),
                "text_align_last" => self.text_align_last.clone_from(&old.text_align_last),
                "margin_trim" => self.margin_trim = old.margin_trim,
                "text_box_trim" => self.text_box_trim = old.text_box_trim,
                "text_box_edge" => self.text_box_edge = old.text_box_edge,
                "text_indent" => self.text_indent.clone_from(&old.text_indent),
                "text_indent_on" => self.text_indent_on.clone_from(&old.text_indent_on),
                "text_justify" => self.text_justify.clone_from(&old.text_justify),
                "font_family" => self.font_family.clone_from(&old.font_family),
                "font_feature_settings" => self.font_feature_settings.clone_from(&old.font_feature_settings),
                "font_kerning" => self.font_kerning.clone_from(&old.font_kerning),
                "font_variant_caps" => self.font_variant_caps.clone_from(&old.font_variant_caps),
                "font_variant_ligatures" => self.font_variant_ligatures.clone_from(&old.font_variant_ligatures),
                "font_variant_numeric" => self.font_variant_numeric.clone_from(&old.font_variant_numeric),
                "font_variant_east_asian" => {
                    self.font_variant_east_asian = old.font_variant_east_asian;
                }
                "font_variation_settings" => self.font_variation_settings.clone_from(&old.font_variation_settings),
                "letter_spacing" => self.letter_spacing.clone_from(&old.letter_spacing),
                "word_spacing" => self.word_spacing.clone_from(&old.word_spacing),
                "word_break" => self.word_break.clone_from(&old.word_break),
                "line_break" => self.line_break.clone_from(&old.line_break),
                "text_spacing_trim" => self.text_spacing_trim = old.text_spacing_trim,
                "overflow_wrap" => self.overflow_wrap.clone_from(&old.overflow_wrap),
                "tab_size" => self.tab_size.clone_from(&old.tab_size),
                "hyphens" => self.hyphens.clone_from(&old.hyphens),
                "hyphenate_character" => self.hyphenate_character.clone_from(&old.hyphenate_character),
                "hanging_punctuation" => self.hanging_punctuation.clone_from(&old.hanging_punctuation),
                "text_wrap" => self.text_wrap.clone_from(&old.text_wrap),
                "text_decoration_line" => self.text_decoration_line.clone_from(&old.text_decoration_line),
                "text_decoration_propagated" => self.text_decoration_propagated.clone_from(&old.text_decoration_propagated),
                "text_emphasis" => self.text_emphasis.clone_from(&old.text_emphasis),
                "text_emphasis_over" => self.text_emphasis_over.clone_from(&old.text_emphasis_over),
                "text_emphasis_right" => self.text_emphasis_right = old.text_emphasis_right,
                "text_overflow" => self.text_overflow.clone_from(&old.text_overflow),
                "scrollbar_width" => self.scrollbar_width.clone_from(&old.scrollbar_width),
                "scrollbar_gutter" => self.scrollbar_gutter.clone_from(&old.scrollbar_gutter),
                "line_clamp" => self.line_clamp.clone_from(&old.line_clamp),
                "top" => self.top.clone_from(&old.top),
                "right" => self.right.clone_from(&old.right),
                "bottom" => self.bottom.clone_from(&old.bottom),
                "left" => self.left.clone_from(&old.left),
                "order" => self.order.clone_from(&old.order),
                "justify_content" => self.justify_content.clone_from(&old.justify_content),
                "align_items" => self.align_items.clone_from(&old.align_items),
                "align_self" => self.align_self.clone_from(&old.align_self),
                "flex_grow" => self.flex_grow.clone_from(&old.flex_grow),
                "flex_shrink" => self.flex_shrink.clone_from(&old.flex_shrink),
                "flex_basis" => self.flex_basis.clone_from(&old.flex_basis),
                "row_gap" => self.row_gap.clone_from(&old.row_gap),
                "column_gap" => self.column_gap.clone_from(&old.column_gap),
                "gap_rules" => self.gap_rules.clone_from(&old.gap_rules),
                "justify_items" => self.justify_items.clone_from(&old.justify_items),
                "justify_self" => self.justify_self.clone_from(&old.justify_self),
                "justify_content_safe" => self.justify_content_safe = old.justify_content_safe,
                "align_content_safe" => self.align_content_safe = old.align_content_safe,
                "align_self_safe" => self.align_self_safe = old.align_self_safe,
                "justify_self_safe" => self.justify_self_safe = old.justify_self_safe,
                "align_content" => self.align_content.clone_from(&old.align_content),
                "border_spacing" => self.border_spacing.clone_from(&old.border_spacing),
                _ => unreachable!("unclassified field {f}"),
            }
        }
    }
}

impl ComputedStyle {
    /// E125-M1, E218-M1: what a block keeps of its content (CSS Overflow 4 §4):
    /// `line-clamp`, or `-webkit-line-clamp` on a vertical `-webkit-box`.
    pub fn clamps(&self) -> Option<&crate::clamp::LineClamp> {
        use crate::clamp::Continue;
        let legacy_ok = self.webkit_box && self.box_orient_vertical;
        let on = match self.line_clamp.how {
            Continue::Normal => false,
            Continue::Legacy => legacy_ok,
            Continue::Collapse | Continue::Discard => true,
        };
        on.then_some(&self.line_clamp)
    }

    /// E208-M5: the direction its lines have: upright letters go down (CSS Writing Modes 4 §5.1).
    pub fn lines_direction(&self) -> Direction {
        let vertical = matches!(self.writing_mode, WritingMode::VerticalRl | WritingMode::VerticalLr);
        match self.text_orientation {
            TextOrientation::Upright if vertical => Direction::Ltr,
            _ => self.direction,
        }
    }

    /// E208-M5: whether its lines start at the right or, vertical ones, at the bottom.
    pub fn starts_far(&self) -> bool {
        (self.lines_direction() == Direction::Rtl) != (self.writing_mode == WritingMode::SidewaysLr)
    }

    /// E216-M1: whether emphasis marks are on the side of its lines where text has its top.
    pub fn marks_above(&self) -> bool {
        match self.writing_mode {
            WritingMode::SidewaysLr => !self.text_emphasis_right,
            w if w.is_vertical() => self.text_emphasis_right,
            _ => self.text_emphasis_over,
        }
    }

    /// E208-M5: whether all text on its vertical lines lies on its side.
    pub fn on_its_side(&self) -> bool {
        matches!(self.writing_mode, WritingMode::SidewaysRl | WritingMode::SidewaysLr)
            || self.text_orientation == TextOrientation::Sideways
    }

    /// E142-M5: the width and the height of the content of the box of this style where what
    /// is in it has no part in that (CSS Contain 2 §3.1, 3 §3): not on a table or its parts.
    /// E215-M4: `contain-intrinsic-size`, or nothing (CSS Sizing 4 §5.2).
    // shortcut: `auto` does not remember the size the box had before; keep that with the box
    // when `content-visibility: auto` leaves boxes out.
    pub fn size_contained(&self) -> (Option<f32>, Option<f32>) {
        let table = matches!(
            self.display,
            Display::Table | Display::InlineTable | Display::TableRow | Display::TableCell
        );
        if table || self.display.is_row_group() {
            return (None, None);
        }
        let hidden = self.content_visibility == ContentVisibility::Hidden;
        let both = self.contain_size || hidden || self.container_type == ContainerType::Size;
        let inline =
            both || self.contain_inline_size || self.container_type == ContainerType::InlineSize;
        let (width, height) = if self.writing_mode.is_vertical() { (both, inline) } else { (inline, both) };
        let [w, h] = self.contain_intrinsic.map(|v| v.unwrap_or(0.0));
        (width.then_some(w), height.then_some(h))
    }

    /// E142-M5: `contain` has a value: on the root or the `<body>`, nothing of the
    /// `<body>` goes to the canvas and the window (CSS Contain 2 §2).
    pub fn contains(&self) -> bool {
        self.contain_size || self.contain_inline_size || self.contain_layout || self.contain_paint || self.contain_style
    }

    /// `perspective` (E148-M1).
    pub fn perspective(&self) -> Option<f32> {
        self.space.as_ref()?.perspective
    }

    /// E148-M2: what is in the box is in the same space as the box itself: with
    /// `transform-style: preserve-3d`, unless something draws the box and what is
    /// in it as one picture (CSS Transforms 2 §4.1, "grouping").
    pub fn preserves_3d(&self) -> bool {
        self.transform_style_preserve3d
            && self.opacity >= 1.0
            && self.filter.is_empty()
            && self.backdrop_filter.is_empty()
            && self.clip_path.is_none()
            && self.clip.is_none()
            && self.mask.is_empty()
            && self.mix_blend_mode == BlendMode::Normal
            && self.isolation == Isolation::Auto
            && !self.contain_paint
            && !self.will_change_root
            && !self.view_transition_named
    }

    /// E108-M7: the box of this style, unless an inline one, is the containing
    /// block of the `position: fixed` boxes in it, and of the absolute ones.
    pub fn holds_fixed(&self) -> bool {
        let moved = !self.transform.is_empty() || self.individual_transform.is_some() || self.offset.is_some();
        let filtered = !self.filter.is_empty() || !self.backdrop_filter.is_empty();
        // E148-M2: CSS Transforms 2 §4.2, §8.
        let moved = moved || self.transform_style_preserve3d || self.perspective().is_some();
        moved || filtered || self.contain_layout || self.contain_paint || self.will_change_cb
    }

    /// E164-M1: whether a child that says `inherit` nowhere gets the same style from this
    /// parent as from `old`: all that `cascade` reads of a parent.
    pub(crate) fn passes_on_as(&self, old: &ComputedStyle) -> bool {
        let items = |s: &ComputedStyle| {
            matches!(s.display, Display::Flex | Display::InlineFlex | Display::Grid | Display::InlineGrid)
        };
        items(self) == items(old)
            && self.custom_props == old.custom_props
            && self.inherit_from() == old.inherit_from()
    }

    /// E103-M1: the damage of going from `old` to this style.
    // E103-M2: by property. A copy of this style with the paint-only fields
    // taken from `old` equals `old` when nothing else differs (`Repaint`);
    // with the layout-only fields taken too, `Reflow`; whatever is left — a
    // field in neither list, so every field added later — is a `Rebuild`.
    pub fn damage(&self, old: &ComputedStyle) -> RestyleDamage {
        if self == old {
            return RestyleDamage::None;
        }
        // E108-M7: out-of-flow boxes in it get another containing block.
        if self.holds_fixed() != old.holds_fixed() {
            return RestyleDamage::Rebuild;
        }
        // E206-M4: a collapsed flex item or annotation takes no room.
        let collapsed = |s: &ComputedStyle| s.visibility == Visibility::Collapse;
        if collapsed(self) != collapsed(old) {
            return RestyleDamage::Rebuild;
        }
        let mut s = self.clone();
        s.take(old, REPAINT_FIELDS);
        // The inline pass asks whether an inline box has a background at all.
        if (self.background_color.a != 0) == (old.background_color.a != 0) {
            s.background_color = old.background_color;
        }
        // E138-M5: it asks the same about a shadow.
        let shadowed = |s: &ComputedStyle| !s.box_shadow.is_empty();
        if self.display == Display::Inline && shadowed(self) != shadowed(old) {
            s.box_shadow.clone_from(&self.box_shadow);
        }
        // E103-M6: of the decorations it reads whether the element draws a
        // line and how many boxes decorate it (the trails), not which.
        if self.text_decoration_line.is_none() == old.text_decoration_line.is_none() {
            s.text_decoration_line = old.text_decoration_line;
        }
        let trails = |s: &ComputedStyle| s.text_decoration_propagated.as_slice().len();
        if trails(self) == trails(old) {
            s.text_decoration_propagated.clone_from(&old.text_decoration_propagated);
        }
        if s == *old {
            // E227-M5: what is anchored to a box goes by where that is shown.
            // shortcut: also where no box is anchored to it; ask the layout when a page that has
            // anchors animates much else.
            let warps = |s: &ComputedStyle| (s.transform.clone(), s.individual_transform.clone(), s.transform_origin);
            if crate::anchor::seen() && warps(self) != warps(old) {
                return RestyleDamage::Reflow;
            }
            return RestyleDamage::Repaint;
        }
        s.take(old, REFLOW_FIELDS);
        if s == *old {
            return RestyleDamage::Reflow;
        }
        RestyleDamage::Rebuild
    }

    /// E93-M4: the decoration lines drawn on this element's own text: its
    /// `text-decoration-line` plus those propagated from its ancestors, which
    /// stop at out-of-flow boxes and atomic inlines (CSS Text Decoration §3).
    pub fn decorations_in_effect(&self) -> TextDecorationLine {
        self.decoration_boxes().lines()
    }

    /// E95-M5: the decorating boxes drawing on this element's own text,
    /// outermost first: the propagated ones (unless blocked, see
    /// `decorations_in_effect`), then itself when it has its own lines.
    pub fn decoration_boxes(&self) -> DecorationBoxes {
        let blocked = self.float != Float::None
            || matches!(self.position, Position::Absolute | Position::Fixed)
            || matches!(
                self.display,
                Display::InlineBlock
                    | Display::InlineTable
                    | Display::InlineFlex
                    | Display::InlineGrid
            );
        let mut boxes = if blocked {
            DecorationBoxes::NONE
        } else {
            self.text_decoration_propagated
        };
        // E108-M9: raised text stays above the line of the box around it.
        // shortcut: not by a percentage, nor to the top or bottom of the line,
        // which layout knows; from there when a page underlines such text.
        let shift = match (self.display, &self.vertical_align) {
            (Display::Inline, VerticalAlign::Sub) => -(boxes.font_size / 5.0).floor() - 1.0,
            (Display::Inline, VerticalAlign::Super) => (boxes.font_size / 3.0).floor() + 1.0,
            (Display::Inline, VerticalAlign::Length(Length::Px(px))) => *px,
            _ => 0.0,
        };
        for b in &mut boxes.boxes[..boxes.len as usize] {
            b.shift += shift;
            // E134-M3: in a block they are the lines of an inline box around
            // its text (CSS Text Decoration §2), in the block's font size.
            if !matches!(self.display, Display::Inline | Display::Contents) {
                b.font_size = self.font_size;
                if b.auto {
                    b.thickness = auto_thickness(self.font_size);
                }
            }
        }
        if !self.text_decoration_line.is_none() && self.display != Display::Contents {
            boxes.push(self.own_decoration());
        }
        boxes
    }

    /// E94-M2: this element's own decoration lines and the values they are
    /// drawn in (E41-M1/M2: color defaults to `color`, thickness `auto` to
    /// a tenth of the font size, at least 1px).
    pub fn own_decoration(&self) -> DecorationPaint {
        DecorationPaint {
            line: self.text_decoration_line,
            color: self.text_decoration_color.unwrap_or(self.color),
            style: self.text_decoration_style,
            thickness: self
                .text_decoration_thickness
                .map_or(auto_thickness(self.font_size), |t| t.floor().max(1.0)),
            auto: self.text_decoration_thickness.is_none(),
            inset: self.decoration_inset(),
            from_font: self.lines_from_font(),
            offset: self.text_underline_offset,
            position: self.text_underline_position,
            shift: 0.0,
            font_size: self.font_size,
        }
    }

    /// E60-M2: `scroll-padding` per side [top, right, bottom, left] as
    /// `LengthPct` (`%` resolved at snap time). Zeros when unset/`auto`.
    pub fn scroll_padding(&self) -> [LengthPct; 4] {
        match &self.scroll_inset {
            Some(b) => b.padding,
            None => [LengthPct::Px(0.0); 4],
        }
    }

    /// E60-M2: `scroll-margin` per side [top, right, bottom, left] in px
    /// (em/rem already folded). Zeros when unset.
    pub fn scroll_margin(&self) -> [f32; 4] {
        match &self.scroll_inset {
            Some(b) => b.margin,
            None => [0.0; 4],
        }
    }

    /// E46-M1: the `font-feature-settings` list as a borrowed slice (empty for
    /// `normal`). Lets `FontQuery` borrow without unwrapping the `Option<Box<_>>`.
    pub fn font_features(&self) -> &[([u8; 4], u32)] {
        match &self.font_feature_settings {
            Some(b) => b,
            None => &[],
        }
    }

    /// E46-M3: the `font-variation-settings` axis list as a borrowed slice
    /// (empty for `normal`). Lets `FontQuery` borrow without unwrapping the
    /// `Option<Box<_>>`.
    pub fn font_variations(&self) -> &[([u8; 4], f32)] {
        match &self.font_variation_settings {
            Some(b) => b,
            None => &[],
        }
    }

    /// E149-M2: an entry of `font_variations` that is not an axis: `FONT_STRETCH` …
    pub(crate) fn font_extra(&self, tag: [u8; 4]) -> Option<f32> {
        self.font_variations().iter().find(|v| v.0 == tag).map(|v| v.1)
    }

    pub(crate) fn set_font_extra(&mut self, tag: [u8; 4], value: Option<f32>) {
        let mut all = self.font_variations().to_vec();
        all.retain(|v| v.0 != tag);
        all.extend(value.map(|v| (tag, v)));
        self.font_variation_settings = (!all.is_empty()).then(|| Box::new(all));
    }

    /// E149-M2: the axes of `font-variation-settings`, in place of those there are.
    pub(crate) fn set_font_axes(&mut self, axes: &[([u8; 4], f32)]) {
        let (own, axis) = (self.font_variations(), |v: &&([u8; 4], f32)| v.0[0] != 0);
        let extra = own.iter().filter(|v| !axis(v));
        let all: Vec<_> = axes.iter().filter(axis).chain(extra).copied().collect();
        self.font_variation_settings = (!all.is_empty()).then(|| Box::new(all));
    }

    /// E46-M2: the effective OpenType feature list fed to shaping, merging the
    /// `font-variant-*` longhands with `font-feature-settings`. Variant-derived
    /// pairs are pushed FIRST and the explicit `font-feature-settings` pairs
    /// LAST, so on a tag conflict `font-feature-settings` wins (rustybuzz/
    /// HarfBuzz applies later features last → last-added overrides). With all
    /// variants `Normal` and no settings the result is empty → byte-identical to
    /// the old `font_features()` slice (shaping unchanged).
    pub fn effective_font_features(&self) -> Vec<([u8; 4], u32)> {
        let settings = self.font_features();
        // Fast/common path: nothing to merge.
        if settings.is_empty() && !self.has_font_variant() {
            return Vec::new();
        }
        let mut out: Vec<([u8; 4], u32)> = Vec::new();
        // Variant features first (lowest precedence).
        match self.font_variant_caps {
            FontVariantCaps::Normal => {}
            FontVariantCaps::SmallCaps => out.push((*b"smcp", 1)),
            FontVariantCaps::AllSmallCaps => {
                out.push((*b"smcp", 1));
                out.push((*b"c2sc", 1));
            }
            FontVariantCaps::PetiteCaps => out.push((*b"pcap", 1)),
            FontVariantCaps::AllPetiteCaps => {
                out.push((*b"pcap", 1));
                out.push((*b"c2pc", 1));
            }
            FontVariantCaps::Unicase => out.push((*b"unic", 1)),
            FontVariantCaps::TitlingCaps => out.push((*b"titl", 1)),
        }
        // E149-M1
        let made = self.font_extra(NO_SMALL_CAPS).is_none();
        use FontVariantCaps::{AllPetiteCaps, AllSmallCaps, PetiteCaps, SmallCaps};
        let small = [SmallCaps, AllSmallCaps, PetiteCaps, AllPetiteCaps];
        if small.contains(&self.font_variant_caps) && made {
            let all = matches!(self.font_variant_caps, AllSmallCaps | AllPetiteCaps);
            out.push((SMALL_CAPS, 1 + u32::from(all)));
        }
        match self.font_variant_ligatures {
            FontVariantLigatures::Normal => {}
            FontVariantLigatures::None => {
                out.push((*b"liga", 0));
                out.push((*b"clig", 0));
                out.push((*b"dlig", 0));
            }
            FontVariantLigatures::Common => {
                out.push((*b"liga", 1));
                out.push((*b"clig", 1));
            }
            FontVariantLigatures::NoCommon => {
                out.push((*b"liga", 0));
                out.push((*b"clig", 0));
            }
            FontVariantLigatures::Discretionary => out.push((*b"dlig", 1)),
            FontVariantLigatures::NoDiscretionary => out.push((*b"dlig", 0)),
        }
        match self.font_variant_numeric {
            FontVariantNumeric::Normal => {}
            FontVariantNumeric::Tabular => out.push((*b"tnum", 1)),
            FontVariantNumeric::Proportional => out.push((*b"pnum", 1)),
            FontVariantNumeric::Oldstyle => out.push((*b"onum", 1)),
            FontVariantNumeric::Lining => out.push((*b"lnum", 1)),
        }
        let on = |i: &usize| self.font_variant_east_asian & 1 << i != 0;
        out.extend((0..EAST_ASIAN.len()).filter(on).map(|i| (*EAST_ASIAN[i].1, 1)));
        // font-feature-settings last → authoritative on a tag conflict.
        out.extend_from_slice(settings);
        out
    }

    /// E140-M2: the features of a text run in the form `form`.
    pub fn run_features(&self, form: RunForm) -> Vec<([u8; 4], u32)> {
        let mut out = self.effective_font_features();
        if form.half {
            out.extend([(*b"halt", 1), (*b"vhal", 1)]);
        }
        form.tell(&mut out);
        out
    }

    /// E46-M2: whether any `font-variant-*` longhand departs from `Normal`.
    fn has_font_variant(&self) -> bool {
        self.font_variant_caps != FontVariantCaps::Normal
            || self.font_variant_ligatures != FontVariantLigatures::Normal
            || self.font_variant_numeric != FontVariantNumeric::Normal
            || self.font_variant_east_asian != 0
    }

    /// The all-initial style. Doubles as the synthetic parent of the root.
    pub fn initial() -> ComputedStyle {
        ComputedStyle {
            display: Display::Inline,
            width: Length::Auto,
            height: Length::Auto,
            aspect_ratio: None,
            aspect_ratio_auto: false,
            will_change_cb: false,
            will_change_root: false,
            dark: false,
            normal_dark: false,
            view_transition_named: false,
            view_transition_inside: [false; 2],
            box_sizing: BoxSizing::ContentBox,
            vertical_align: VerticalAlign::Baseline,
            min_width: Length::Auto,
            min_height: Length::Auto,
            max_width: Length::Auto,
            max_height: Length::Auto,
            margin_top: Length::Px(0.0),
            margin_right: Length::Px(0.0),
            margin_bottom: Length::Px(0.0),
            margin_left: Length::Px(0.0),
            padding_top: Length::Px(0.0),
            padding_right: Length::Px(0.0),
            padding_bottom: Length::Px(0.0),
            padding_left: Length::Px(0.0),
            border_top_width: 0.0,
            border_right_width: 0.0,
            border_bottom_width: 0.0,
            border_left_width: 0.0,
            border_style: [BorderStyle::None; 4],
            border_color: [BLACK; 4], // currentColor = initial color
            border_current: [true; 4],
            color: BLACK,
            background_color: TRANSPARENT,
            background_layers: Vec::new(),
            background_lists: None,
            mask_lists: None,
            background_color_clip: BgGeometryBox::BorderBox, // E47-M1

            border_radius: [0.0; 4],
            border_radius_pct: [0.0; 4],
            border_radius_v: None,
            box_shadow: Vec::new(),
            text_shadow: Vec::new(),
            outline: Outline {
                width: 0.0,
                style: BorderStyle::None,
                color: BLACK,
                offset: 0.0,
                auto: false,
            },
            opacity: 1.0,
            transform: Vec::new(),
            transform_origin: (LengthPct::Percent(50.0), LengthPct::Percent(50.0)),
            individual_transform: None,            // E45-M1
            space: None,                           // E148-M1
            transform_declared: false,
            transform_origin_declared: false,
            backface_visibility_hidden: false,     // E45-M3
            transform_style_preserve3d: false,     // E45-M3
            filter: Vec::new(),
            mix_blend_mode: BlendMode::Normal,
            isolation: Isolation::Auto,
            z_index: None, // E54-M1
            background_blend_mode: Vec::new(),
            mask: Vec::new(),
            backdrop_filter: Vec::new(),
            object_fit: ObjectFit::Fill,
            object_position: (LengthPct::Percent(50.0), LengthPct::Percent(50.0)),
            object_view_box: None,
            image_rendering: ImageRendering::Auto,
            image_orientation_none: false,
            font_size: 16.0,
            font_size_absolute: false,
            takes_parent: false,
            font_weight: FontWeight(400),
            font_style: FontStyle::Normal,
            line_height: LineHeight::Normal,
            text_align: TextAlign::Start,
            text_align_last: None,
            margin_trim: Default::default(),
            text_box_trim: Default::default(),
            text_box_edge: None,
            text_indent: LengthPct::Px(0.0),
            text_indent_on: (false, false),
            text_justify: TextJustify::Auto,
            font_family: Vec::new(),
            font_feature_settings: None, // E46-M1: `normal`
            font_kerning: FontKerning::Auto, // E46-M1
            font_variant_caps: FontVariantCaps::Normal, // E46-M2
            font_variant_ligatures: FontVariantLigatures::Normal, // E46-M2
            font_variant_numeric: FontVariantNumeric::Normal, // E46-M2
            font_variant_east_asian: 0,
            font_variation_settings: None,                    // E46-M3: `normal`
            writing_mode: WritingMode::HorizontalTb,
            text_orientation: TextOrientation::Mixed,
            direction: Direction::Ltr,
            unicode_bidi: UnicodeBidi::Normal,
            letter_spacing: 0.0,
            word_spacing: 0.0,
            initial_letter: None, // E56-M2
            text_transform: TextTransform::None,
            text_forms: [false; 2],
            white_space: WhiteSpace::Normal,
            word_break: WordBreak::Normal,
            line_break: LineBreak::Auto,
            text_spacing_trim: TextSpacingTrim::Normal,
            overflow_wrap: OverflowWrap::Normal,
            tab_size: TabSize::Number(8.0),
            hyphens: Hyphens::Manual,
            hyphenate_character: None,
            hanging_punctuation: HangingPunctuation::default(), // E56-M3
            text_wrap: TextWrap::Wrap,        // E56-M3
            text_decoration_line: TextDecorationLine::NONE,
            text_decoration_propagated: DecorationBoxes::NONE,
            text_decoration_color: None, // E41-M1: default = element's `color`
            text_decoration_style: TextDecorationStyle::Solid, // E41-M1
            text_decoration_thickness: None, // E41-M2: auto = derived default
            text_underline_offset: None,     // E41-M2: auto
            text_underline_position: UnderlinePosition::Auto,
            text_decoration_skip_ink: true,
            text_emphasis: None,             // E41-M3: no marks
            text_emphasis_color: None,       // E41-M3: default = element's color
            text_emphasis_over: true,        // E41-M3: initial position over
            text_emphasis_right: true,
            accent_color: None,              // E51-M1: auto = UA default colors
            appearance_none: false,          // E51-M2: auto = keep UA chrome
            appearance_fallback: false,      // E116-M1
            appearance_textfield: false,     // E116-M3
            caret_color: None,               // E51-M3: auto
            pointer_events: PointerEvents::Auto, // E51-M3
            visibility: Visibility::Visible,     // E83-M3
            cursor: 0,                           // E107-M5: auto
            user_select: 0,                      // E107-M5: auto
            touch_action: crate::TouchAction::AUTO,
            list_item: false,
            ruby: None,
            list_style_type: ListStyleType::Style(crate::counter_style::CounterStyle::disc()),
            list_style_position: ListStylePosition::Outside,
            position: Position::Static,
            float: Float::None,
            clear: Clear::None,
            overflow: Overflows::VISIBLE,
            text_overflow: TextOverflow::Clip,
            // E37-M3
            scrollbar_width: ScrollbarWidth::Auto,
            scrollbar_gutter: ScrollbarGutter::Auto, // E60-M1
            scrollbar_color: None,
            scroll_snap: None,
            scroll_inset: None, // E60-M2
            line_clamp: crate::clamp::LineClamp::INITIAL,
            webkit_box: false,
            box_orient_vertical: false,
            top: Length::Auto,
            right: Length::Auto,
            bottom: Length::Auto,
            left: Length::Auto,
            flex_direction: FlexDirection::Row,
            flex_wrap: FlexWrap::Nowrap,
            order: 0,
            justify_content: JustifyContent::Normal,
            align_items: AlignItems::Normal,
            align_self: AlignSelf::Auto,
            flex_grow: 0.0,
            flex_shrink: 1.0,
            flex_basis: Length::Auto,
            row_gap: Length::Auto, // `normal`
            column_gap: Length::Auto,
            column_count: None,
            column_width: None,
            gap_rules: None,
            rule_colors: None,
            column_height: None,
            column_wrap: ColumnWrap::Auto,
            column_span: ColumnSpan::None,
            column_fill: ColumnFill::Balance,
            breaks: (Break::Auto, Break::Auto, Break::Auto),
            orphans: 2,
            widows: 2,
            grid_template_columns: Vec::new(),
            grid_template_rows: Vec::new(),
            grid_template_columns_autorepeat: None, // E50-M3
            grid_template_rows_autorepeat: None,    // E50-M3
            grid_column_names: Vec::new(),
            grid_row_names: Vec::new(),
            grid_auto_flow_dense: false,            // E50-M3
            grid_auto_flow_column: false,           // E108-M4
            grid_auto_columns: Vec::new(),
            grid_auto_rows: Vec::new(),
            grid_lanes: false,
            grid_lanes_direction: LanesDirection::default(),
            grid_lanes_dense: false,
            fit_tolerance: FitTolerance::Normal,
            subgrid_columns: None,
            subgrid_rows: None,
            grid_column: GridLine::AUTO,
            grid_row: GridLine::AUTO,
            justify_items: AlignItems::Normal,
            justify_self: AlignSelf::Auto,
            align_content_safe: None,
            justify_content_safe: None,
            align_self_safe: None,
            justify_self_safe: None,
            align_content: JustifyContent::Normal,
            grid_template_areas: Vec::new(),
            content: Content::Normal,
            content_alt: None,
            content_parts: None,
            animation: Vec::new(), // E59-M1
            transitions: Vec::new(),
            counter_reset: Vec::new(),
            counter_increment: Vec::new(),
            counter_set: Vec::new(),
            border_spacing: (0.0, 0.0),
            border_collapse: BorderCollapse::Separate,
            table_layout: TableLayout::Auto, // E40-M2
            caption_side: CaptionSide::Top,  // E40-M3
            hide_empty_cells: false,
            custom_props: Default::default(),
            // E42-M3
            list_style_image: None, // E53-M1
            quotes: None,           // E53-M3 (None = auto / UA-default pairs)
            container_type: ContainerType::Normal,
            container_scroll: false,
            container_anchored: false,
            container_name: None,
            clip_path: None,
            clip: None,
            clip_geometry_box: None,
            shape_outside: None,
            shape_margin: LengthPct::Px(0.0),
            shape_image_threshold: 0.0,
            content_visibility: ContentVisibility::Visible,
            contain_size: false,
            contain_intrinsic: [None; 2],
            contain_inline_size: false,
            contain_layout: false,
            contain_paint: false,
            contain_style: false,
            overflow_clip_margin: (BgGeometryBox::PaddingBox, 0.0),
            border_image: None, // E68-M1
            offset: None,       // E69-M1
            svg: None,          // E137-M1
            kept: None,         // E200-M1
            anchor: None,       // E71-M1
        }
    }

    /// Produce a fresh child style: inherited properties copied from `self`,
    /// everything else reset to initial. The cascade then overwrites onto this.
    /// E236-M7: the image that stands for the marker: the `content` of a `::marker`, or the
    /// `list-style-image`.
    pub fn marker_image(&self) -> Option<&str> {
        match &self.content {
            Content::Url(src) => Some(src),
            _ => self.list_style_image.as_deref(),
        }
    }

    /// E236-M4: what the `::marker` of this list item starts with (CSS Lists 3, the UA sheet).
    pub fn marker_base(&self) -> ComputedStyle {
        ComputedStyle {
            unicode_bidi: UnicodeBidi::Isolate,
            font_variant_numeric: FontVariantNumeric::Tabular,
            text_transform: TextTransform::None,
            text_forms: [false; 2],
            text_indent: ComputedStyle::initial().text_indent,
            ..self.inherit_from()
        }
    }

    pub fn inherit_from(&self) -> ComputedStyle {
        let mut child = ComputedStyle::initial();
        // Inherited set (§1.3): color, font_size, font_weight, line_height,
        // text_align, font_family.
        child.color = self.color;
        child.font_size = self.font_size;
        child.font_size_absolute = self.font_size_absolute;
        child.font_weight = self.font_weight;
        child.font_style = self.font_style;
        child.line_height = self.line_height;
        child.text_align = self.text_align;
        child.text_align_last = self.text_align_last;
        child.text_box_edge = self.text_box_edge;
        child.text_indent = self.text_indent;
        child.text_indent_on = self.text_indent_on;
        child.text_justify = self.text_justify;
        child.font_family = self.font_family.clone();
        // E46-M1 font-feature-settings + font-kerning are inherited.
        child.font_feature_settings = self.font_feature_settings.clone();
        child.font_kerning = self.font_kerning;
        (child.dark, child.normal_dark) = (self.dark, self.normal_dark);
        // E46-M2 font-variant-* longhands are inherited.
        child.font_variant_caps = self.font_variant_caps;
        child.font_variant_ligatures = self.font_variant_ligatures;
        child.font_variant_numeric = self.font_variant_numeric;
        child.font_variant_east_asian = self.font_variant_east_asian;
        // E46-M3 font-variation-settings is inherited.
        child.font_variation_settings = self.font_variation_settings.clone();
        // E18-M3 writing-mode + text-orientation are inherited.
        child.writing_mode = self.writing_mode;
        child.text_orientation = self.text_orientation;
        // E6-M3 inherited text props (unicode_bidi is NOT inherited).
        child.direction = self.direction;
        child.letter_spacing = self.letter_spacing;
        child.word_spacing = self.word_spacing;
        child.text_transform = self.text_transform;
        child.text_forms = self.text_forms;
        child.white_space = self.white_space;
        // E22-M1 line-breaking controls are inherited.
        child.word_break = self.word_break;
        child.line_break = self.line_break;
        child.text_spacing_trim = self.text_spacing_trim;
        child.overflow_wrap = self.overflow_wrap;
        child.tab_size = self.tab_size;
        (child.orphans, child.widows) = (self.orphans, self.widows); // E142-M3
        // E22-M3 hyphens is inherited (line-clamp is NOT).
        child.hyphens = self.hyphens;
        child.hyphenate_character.clone_from(&self.hyphenate_character);
        // E56-M3 hanging-punctuation and text-wrap are inherited.
        child.hanging_punctuation = self.hanging_punctuation;
        child.text_wrap = self.text_wrap;
        // E16-M3 text-shadow is inherited (outline is NOT).
        child.text_shadow.clone_from(&self.text_shadow);
        // E41-M3 text-emphasis is inherited (per spec); text-decoration-* are NOT.
        // E93-M4: but the decorations in effect propagate to the children (not
        // from a hidden box: they are its own, unpainted, E83-M3).
        if self.visibility == Visibility::Visible {
            // E95-M5: each decorating box in its own values.
            child.text_decoration_propagated = self.decoration_boxes();
            if child.text_decoration_propagated.len > 0 {
                child.text_decoration_propagated.font_size = self.font_size;
            }
        }
        child.text_underline_offset = self.text_underline_offset;
        child.text_underline_position = self.text_underline_position;
        child.text_decoration_skip_ink = self.text_decoration_skip_ink;
        child.text_emphasis = self.text_emphasis.clone();
        child.text_emphasis_color = self.text_emphasis_color;
        child.text_emphasis_over = self.text_emphasis_over;
        child.text_emphasis_right = self.text_emphasis_right;
        // E51-M1 accent-color is inherited.
        child.accent_color = self.accent_color;
        // E51-M3 caret-color + pointer-events are inherited (appearance is NOT).
        child.caret_color = self.caret_color;
        child.pointer_events = self.pointer_events;
        child.visibility = self.visibility; // E83-M3
        // E107-M5: cursor is inherited (user-select is NOT).
        child.cursor = self.cursor;
        // list-style-* are inherited; text-decoration-line is NOT (§1.3).
        child.list_style_type = self.list_style_type.clone();
        child.list_style_position = self.list_style_position;
        // E42-M3: the custom counter style inherits with list-style-type.
        // E53-M1: list-style-image inherits like the other list-style-* props.
        child.list_style_image = self.list_style_image.clone();
        // E53-M3: quotes is inherited.
        child.quotes = self.quotes.clone();
        // E7-M3 table props are inherited.
        child.border_spacing = self.border_spacing;
        child.border_collapse = self.border_collapse;
        // E40-M3 caption-side is inherited.
        child.caption_side = self.caption_side;
        child.hide_empty_cells = self.hide_empty_cells;
        // E13-M2 custom properties are inherited (cheap Rc clone).
        child.custom_props = self.custom_props.passed_on(); // E151-M6
        // E15-M1 image-rendering is inherited; object-fit/position are NOT.
        child.image_rendering = self.image_rendering;
        child.image_orientation_none = self.image_orientation_none;
        child.kept = crate::kept::inherited(&self.kept); // E200-M1
        child
    }
}
